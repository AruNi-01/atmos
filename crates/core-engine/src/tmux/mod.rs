//! Tmux Engine - Terminal session persistence layer
//!
//! This module provides a high-level interface for managing tmux sessions,
//! enabling terminal persistence across WebSocket disconnections.
//!
//! # Architecture
//! - Each Atmos workspace maps to a tmux session
//! - Each terminal pane maps to a tmux window
//! - Uses a custom socket path (~/.atmos/tmux.sock) for isolation

mod capture;
pub mod control;
pub mod cursor_approval;
mod install;
mod locale;
mod mouse_modes;
#[cfg(unix)]
pub mod program_status;
mod session;
mod types;

use std::path::PathBuf;
use std::process::Command;
use tracing::debug;

use crate::error::{EngineError, Result};
use locale::apply_utf8_env;

pub use install::tmux_bin_for_engine;
pub use mouse_modes::{
    resolve_mouse_tracking_restore, MouseEventMode, MouseFormat, MouseModeState,
    ATMOS_MOUSE_TRACKING_OPTION, DEFAULT_TUI_MOUSE_RESTORE,
};
pub use session::{parse_pane_processes, preferred_existing_session_name, TmuxClientSession};
pub use types::{
    is_inline_mouse_tui_command, is_shell_command, pane_command_basename,
    should_restore_tui_mouse_tracking, TmuxInstallPlan, TmuxPaneCapturePage, TmuxPaneProcess,
    TmuxPaneSnapshot, TmuxSessionInfo, TmuxVersion, TmuxWindowAtmosMetadata, TmuxWindowInfo,
};

/// Default socket path for Atmos tmux server
const TMUX_SOCKET_NAME: &str = "atmos";

/// TmuxEngine handles all tmux operations
#[derive(Debug, Clone)]
pub struct TmuxEngine {
    socket_path: PathBuf,
}

impl Default for TmuxEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TmuxEngine {
    /// Create a new TmuxEngine with default socket path
    pub fn new() -> Self {
        let socket_dir = dirs::home_dir()
            .map(|h| h.join(".atmos"))
            .unwrap_or_else(|| PathBuf::from("/tmp/.atmos"));

        Self {
            socket_path: socket_dir,
        }
    }

    /// Create TmuxEngine with custom socket directory
    pub fn with_socket_dir(socket_dir: PathBuf) -> Self {
        Self {
            socket_path: socket_dir,
        }
    }

    /// Get the full socket file path (public for diagnostics)
    pub fn socket_file_path(&self) -> String {
        self.socket_arg()
    }

    /// Get the full socket path
    fn socket_arg(&self) -> String {
        self.socket_path
            .join(format!("{}.sock", TMUX_SOCKET_NAME))
            .to_string_lossy()
            .to_string()
    }

    /// Ensure the socket directory exists
    fn ensure_socket_dir(&self) -> Result<()> {
        if !self.socket_path.exists() {
            std::fs::create_dir_all(&self.socket_path).map_err(|e| {
                EngineError::Tmux(format!(
                    "Failed to create socket directory {:?}: {}",
                    self.socket_path, e
                ))
            })?;
        }
        Ok(())
    }

    /// Execute an arbitrary tmux command (public API for service layer).
    ///
    /// Prefer using dedicated methods (create_window, send_keys, etc.) when available.
    /// This is exposed for one-off commands like `send-keys -X cancel` that don't
    /// warrant their own dedicated method.
    pub fn run_tmux_pub(&self, args: &[&str]) -> Result<String> {
        self.run_tmux(args)
    }

    /// Execute a tmux command and return output
    fn run_tmux(&self, args: &[&str]) -> Result<String> {
        self.run_tmux_output(args)
            .map(|stdout| stdout.trim().to_string())
    }

    /// Execute a tmux command and return raw stdout without trimming.
    fn run_tmux_raw(&self, args: &[&str]) -> Result<String> {
        self.run_tmux_output(args)
    }

    fn run_tmux_output(&self, args: &[&str]) -> Result<String> {
        self.ensure_socket_dir()?;

        // Prefer Homebrew absolute path when GUI-launched PATH omits it.
        let mut cmd = Command::new(install::tmux_bin_for_engine());
        cmd.arg("-u")
            .arg("-f")
            .arg("/dev/null") // Isolate from local ~/.tmux.conf
            .arg("-S")
            .arg(self.socket_arg())
            .args(args);
        apply_utf8_env(&mut cmd);

        let output = cmd
            .output()
            .map_err(|e| EngineError::Tmux(format!("Failed to execute tmux: {}", e)))?;

        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).to_string())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            // Some "errors" are expected (e.g., "no server running" when listing empty sessions)
            if stderr.contains("no server running") || stderr.contains("no sessions") {
                Ok(String::new())
            } else {
                Err(EngineError::Tmux(format!("tmux error: {}", stderr)))
            }
        }
    }

    /// Get the PTY device path for a specific window's pane
    pub fn get_pane_tty(&self, session_name: &str, window_index: u32) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        let tty = self.run_tmux(&[
            "display-message",
            "-t",
            &target,
            "-p",
            "#{?#{==:#{pane_pid},#{@atmos_pty_pid}},#{@atmos_inner_tty},#{pane_tty}}",
        ])?;

        if tty.is_empty() {
            return Err(EngineError::Tmux(format!("No TTY found for {}", target)));
        }

        debug!("Got PTY for {}: {}", target, tty);
        Ok(tty)
    }

    /// Get the current foreground command running in a pane.
    pub fn get_pane_current_command(
        &self,
        session_name: &str,
        window_index: u32,
    ) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        self.pane_foreground(&target, false)
    }

    /// Get the current working directory of a pane.
    pub fn get_pane_current_path(&self, session_name: &str, window_index: u32) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        self.pane_foreground(&target, true)
    }

    fn pane_foreground(&self, target: &str, cwd: bool) -> Result<String> {
        let format = if cwd {
            "#{?#{==:#{pane_pid},#{@atmos_pty_pid}},#{@atmos_inner_tty},}\t#{pane_current_path}"
        } else {
            "#{?#{==:#{pane_pid},#{@atmos_pty_pid}},#{@atmos_inner_tty},}\t#{pane_current_command}"
        };
        let value = self.run_tmux_raw(&["display-message", "-t", target, "-p", format])?;
        let value = value.trim_end_matches(['\r', '\n']);
        let (tty, original) = value.split_once('\t').unwrap_or(("", value));
        #[cfg(unix)]
        if !tty.is_empty() {
            if let Some(value) = program_status::foreground(tty, cwd) {
                return Ok(value);
            }
        }
        Ok(original.to_string())
    }

    /// Send keys (input) to a specific window
    pub fn send_keys(&self, session_name: &str, window_index: u32, keys: &str) -> Result<()> {
        let target = format!("{}:{}", session_name, window_index);
        self.run_tmux(&["send-keys", "-t", &target, "-l", keys])?;
        Ok(())
    }

    /// Send raw text bytes to a specific window using tmux hex input.
    ///
    /// This avoids interpolating arbitrary text through shell command strings.
    pub fn send_text_to_window(
        &self,
        session_name: &str,
        window_index: u32,
        text: &str,
    ) -> Result<()> {
        let pane_id = self.get_pane_id(session_name, window_index)?;
        for chunk in text.as_bytes().chunks(64) {
            let hex_args = chunk
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>();
            let mut args = vec![
                "send-keys".to_string(),
                "-t".to_string(),
                pane_id.clone(),
                "-H".to_string(),
            ];
            args.extend(hex_args);
            let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
            self.run_tmux(&refs)?;
        }
        Ok(())
    }

    /// Send tmux key names (`Escape`, `C-c`, …) to a window's first pane.
    ///
    /// Do not pass `-l`: these are key names, not literal text. Use
    /// [`Self::send_keys`] / [`Self::send_text_to_window`] for typed input.
    pub fn send_named_keys(
        &self,
        session_name: &str,
        window_index: u32,
        keys: &[&str],
    ) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let target = format!("{}:{}", session_name, window_index);
        let mut args = Vec::with_capacity(3 + keys.len());
        args.push("send-keys");
        args.push("-t");
        args.push(&target);
        args.extend(keys.iter().copied());
        self.run_tmux(&args)?;
        Ok(())
    }

    /// Send Ctrl-C to a specific window's first pane.
    pub fn interrupt_window(&self, session_name: &str, window_index: u32) -> Result<()> {
        self.send_named_keys(session_name, window_index, &["C-c"])
    }

    /// Return an existing window by name, or create it when missing.
    pub fn ensure_window_named(
        &self,
        session_name: &str,
        cwd: Option<&str>,
        window_name: &str,
    ) -> Result<u32> {
        if let Some(index) = self.find_window_index_by_name(session_name, window_name)? {
            return Ok(index);
        }
        self.create_window(session_name, window_name, cwd, None, None)
    }

    /// Return the stable tmux pane id (for example `%0`) for a window's first pane.
    pub fn get_pane_id(&self, session_name: &str, window_index: u32) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        self.run_tmux(&["display-message", "-t", &target, "-p", "#{pane_id}"])
    }

    /// Return the current pane grid size for a window's first pane.
    pub fn get_pane_size(&self, session_name: &str, window_index: u32) -> Result<(u16, u16)> {
        let target = format!("{}:{}.0", session_name, window_index);
        let output = self.run_tmux(&[
            "display-message",
            "-t",
            &target,
            "-p",
            "#{pane_width}|#{pane_height}",
        ])?;
        let mut parts = output.split('|');
        let cols = parts
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(120);
        let rows = parts
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(30);
        Ok((cols, rows))
    }

    /// Resize a window's pane
    pub fn resize_pane(
        &self,
        session_name: &str,
        window_index: u32,
        cols: u16,
        rows: u16,
    ) -> Result<()> {
        let target = format!("{}:{}.0", session_name, window_index);

        self.run_tmux(&[
            "resize-pane",
            "-t",
            &target,
            "-x",
            &cols.to_string(),
            "-y",
            &rows.to_string(),
        ])?;

        debug!("Resized pane {} to {}x{}", target, cols, rows);
        Ok(())
    }

    pub fn set_window_user_option(
        &self,
        session_name: &str,
        window_index: u32,
        key: &str,
        value: &str,
    ) -> Result<()> {
        let target = format!("{}:{}", session_name, window_index);
        self.run_tmux(&["set-window-option", "-t", &target, key, value])?;
        Ok(())
    }

    pub fn set_window_atmos_metadata(
        &self,
        session_name: &str,
        window_index: u32,
        metadata: &TmuxWindowAtmosMetadata,
    ) -> Result<()> {
        let values = [
            ("@atmos_terminal_kind", metadata.terminal_kind.as_deref()),
            ("@atmos_side_chat_id", metadata.side_chat_id.as_deref()),
            ("@atmos_context_id", metadata.context_id.as_deref()),
            ("@atmos_source_pane_id", metadata.source_pane_id.as_deref()),
            (
                "@atmos_source_tmux_window_name",
                metadata.source_tmux_window_name.as_deref(),
            ),
            ("@atmos_origin", metadata.origin.as_deref()),
            ("@atmos_run_guid", metadata.run_guid.as_deref()),
            (
                "@atmos_automation_guid",
                metadata.automation_guid.as_deref(),
            ),
        ];

        for (key, value) in values {
            if let Some(value) = value {
                self.set_window_user_option(session_name, window_index, key, value)?;
            }
        }

        Ok(())
    }

    pub fn get_window_atmos_metadata(
        &self,
        session_name: &str,
        window_index: u32,
    ) -> Result<TmuxWindowAtmosMetadata> {
        let target = format!("{}:{}", session_name, window_index);
        let raw = self.run_tmux(&[
            "display-message",
            "-t",
            &target,
            "-p",
            "#{@atmos_terminal_kind}\t#{@atmos_side_chat_id}\t#{@atmos_context_id}\t#{@atmos_source_pane_id}\t#{@atmos_source_tmux_window_name}\t#{@atmos_origin}\t#{@atmos_run_guid}\t#{@atmos_automation_guid}",
        ])?;
        let mut parts = raw.split('\t').map(|part| {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        });

        Ok(TmuxWindowAtmosMetadata {
            terminal_kind: parts.next().flatten(),
            side_chat_id: parts.next().flatten(),
            context_id: parts.next().flatten(),
            source_pane_id: parts.next().flatten(),
            source_tmux_window_name: parts.next().flatten(),
            origin: parts.next().flatten(),
            run_guid: parts.next().flatten(),
            automation_guid: parts.next().flatten(),
        })
    }

    /// Read observed mouse-tracking state persisted on a pane (`@atmos_mouse_tracking`).
    ///
    /// `None` means never observed (use alt-screen / inline-TUI heuristic).
    pub fn get_pane_mouse_tracking(
        &self,
        session_name: &str,
        window_index: u32,
    ) -> Result<Option<MouseModeState>> {
        let target = format!("{}:{}.0", session_name, window_index);
        let raw = self.run_tmux(&[
            "display-message",
            "-t",
            &target,
            "-p",
            &format!("#{{{ATMOS_MOUSE_TRACKING_OPTION}}}"),
        ])?;
        Ok(MouseModeState::decode_persist(raw.trim()))
    }

    /// Persist observed mouse-tracking state on a pane for reattach restore.
    pub fn set_pane_mouse_tracking(
        &self,
        session_name: &str,
        window_index: u32,
        state: &MouseModeState,
    ) -> Result<()> {
        let target = format!("{}:{}.0", session_name, window_index);
        self.run_tmux(&[
            "set-option",
            "-pt",
            &target,
            ATMOS_MOUSE_TRACKING_OPTION,
            &state.encode_persist(),
        ])?;
        Ok(())
    }

    /// Persist mouse-tracking by stable pane id (control-mode reader path).
    pub fn set_pane_mouse_tracking_by_id(
        &self,
        pane_id: &str,
        state: &MouseModeState,
    ) -> Result<()> {
        self.run_tmux(&[
            "set-option",
            "-pt",
            pane_id,
            ATMOS_MOUSE_TRACKING_OPTION,
            &state.encode_persist(),
        ])?;
        Ok(())
    }

    /// Load mouse-tracking by stable pane id (control-mode reader seed).
    pub fn get_pane_mouse_tracking_by_id(&self, pane_id: &str) -> Result<Option<MouseModeState>> {
        let raw = self.run_tmux(&[
            "display-message",
            "-t",
            pane_id,
            "-p",
            &format!("#{{{ATMOS_MOUSE_TRACKING_OPTION}}}"),
        ])?;
        Ok(MouseModeState::decode_persist(raw.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_name_generation() {
        // Sessions live on the isolated `~/.atmos/tmux.sock` socket, so the
        // session name itself no longer carries an `atmos_` prefix. When a
        // project happens to be literally named "atmos" the resulting session
        // name still starts with "atmos_" — that's the project name, not a
        // legacy prefix.
        let engine = TmuxEngine::new();
        assert_eq!(engine.session_name("abc-def-123"), "abc_def_123");
        assert_eq!(
            engine.session_name("automation:c637f166-6b43-4086-abee-dae7876951a6"),
            "automation_c637f166_6b43_4086_abee_dae7876951a6"
        );
    }

    #[test]
    fn test_check_installed() {
        let installed = TmuxEngine::check_installed();
        println!("tmux installed: {}", installed);
    }

    #[test]
    fn named_keys_are_tmux_key_names_not_literal_text() {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn send_named_keys").expect("send_named_keys");
        let end = src
            .find("pub fn interrupt_window")
            .expect("interrupt_window");
        let block = &src[start..end];
        assert!(!block.contains("\"-l\""));
        assert!(block.contains("\"send-keys\""));
        assert!(src.contains("send_named_keys(session_name, window_index, &[\"C-c\"])"));
    }

    #[test]
    fn list_pane_processes_returns_tmux_error_or_empty_when_server_is_absent() {
        let socket_dir = std::env::temp_dir().join(format!(
            "atmos-tmux-pane-roots-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        let engine = TmuxEngine::with_socket_dir(socket_dir);
        match engine.list_pane_processes() {
            Ok(panes) => assert!(
                panes.is_empty(),
                "an isolated socket with no tmux server should not invent pane roots"
            ),
            Err(EngineError::Tmux(_)) => {}
            Err(other) => {
                panic!("tmux unavailability must surface as EngineError::Tmux, got {other}")
            }
        }
    }

    #[test]
    fn send_named_keys_delivers_escape_double_escape_and_ctrl_c() {
        if !TmuxEngine::check_installed() {
            return;
        }
        if std::process::Command::new("python3")
            .arg("-c")
            .arg("import tty,termios")
            .status()
            .map(|status| !status.success())
            .unwrap_or(true)
        {
            return;
        }

        assert_eq!(record_named_keys(&["Escape"], 1), vec![0x1b]);
        assert_eq!(
            record_named_keys(&["Escape", "Escape"], 2),
            vec![0x1b, 0x1b]
        );
        assert_eq!(record_named_keys(&["C-c"], 1), vec![0x03]);
    }

    fn record_named_keys(keys: &[&str], byte_count: usize) -> Vec<u8> {
        // Unix domain sockets on macOS cap the path around 104 bytes.
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let stamp = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let socket_dir = std::env::temp_dir().join(format!("ank{}-{stamp}", std::process::id()));
        let pane_dir = std::env::temp_dir().join(format!("ankp{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&socket_dir).expect("socket dir");
        std::fs::create_dir_all(&pane_dir).expect("pane dir");
        let script = pane_dir.join("record.py");
        let output = pane_dir.join("keys.bin");
        let ready = pane_dir.join("ready");
        std::fs::write(
            &script,
            r#"
import os, sys, tty, termios
path = sys.argv[1]
ready = sys.argv[2]
n = int(sys.argv[3])
fd = sys.stdin.fileno()
old = termios.tcgetattr(fd)
tty.setraw(fd)
open(ready, "w").write("1")
try:
    buf = b""
    while len(buf) < n:
        chunk = os.read(fd, n - len(buf))
        if not chunk:
            break
        buf += chunk
finally:
    termios.tcsetattr(fd, termios.TCSADRAIN, old)
open(path, "wb").write(buf)
"#,
        )
        .expect("write recorder");

        let engine = TmuxEngine::with_socket_dir(socket_dir);
        let workspace_id = format!("keys-{}", byte_count);
        let pane_cwd = pane_dir.to_str().expect("pane cwd");
        let session_name = engine
            .create_session(
                &workspace_id,
                Some(pane_cwd),
                Some(&[
                    "python3".to_string(),
                    "-u".to_string(),
                    script.to_string_lossy().into_owned(),
                    output.to_string_lossy().into_owned(),
                    ready.to_string_lossy().into_owned(),
                    byte_count.to_string(),
                ]),
                None,
            )
            .expect("create isolated tmux session");
        let windows = engine
            .list_windows(&session_name)
            .expect("list windows after create");
        let index = windows
            .first()
            .unwrap_or_else(|| panic!("expected a window in {session_name}"))
            .index;
        let ready_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ready.exists() {
            if std::time::Instant::now() >= ready_deadline {
                let _ = engine.kill_session(&session_name);
                panic!("recorder did not enter raw mode before send-keys");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        engine
            .send_named_keys(&session_name, index, keys)
            .unwrap_or_else(|error| panic!("send_named_keys {keys:?}: {error}"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let bytes = loop {
            if let Ok(buf) = std::fs::read(&output) {
                if buf.len() >= byte_count {
                    break buf;
                }
            }
            if std::time::Instant::now() >= deadline {
                let _ = engine.kill_session(&session_name);
                panic!(
                    "recorder timed out waiting for {byte_count} bytes from {keys:?}; got {:?}",
                    std::fs::read(&output).ok()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let _ = engine.kill_session(&session_name);
        bytes
    }
}
