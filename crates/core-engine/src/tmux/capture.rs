use crate::error::Result;

use super::{
    resolve_mouse_tracking_restore, MouseModeState, TmuxEngine, TmuxPaneCapturePage,
    TmuxPaneSnapshot,
};

const PANE_METADATA_FORMAT: &str = concat!(
    "#{cursor_x}|#{cursor_y}|#{pane_width}|#{pane_height}|#{alternate_on}|",
    "#{mouse_standard_flag}|#{mouse_button_flag}|#{mouse_all_flag}|",
    "#{mouse_utf8_flag}|#{mouse_sgr_flag}"
);

#[derive(Debug, Clone)]
pub(super) struct PaneMetadata {
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub cols: u32,
    pub rows: u32,
    pub alternate: bool,
    pub mouse_modes: Option<MouseModeState>,
}

pub(super) fn parse_pane_metadata(raw: &str) -> PaneMetadata {
    let parts = raw.split('|').collect::<Vec<_>>();
    let parse_part = |idx: usize| -> u32 {
        parts
            .get(idx)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0)
    };

    PaneMetadata {
        cursor_x: parse_part(0),
        cursor_y: parse_part(1),
        cols: parse_part(2),
        rows: parse_part(3),
        alternate: parts.get(4).is_some_and(|value| value.trim() == "1"),
        mouse_modes: parts
            .get(5..)
            .and_then(|flags| MouseModeState::from_tmux_flags(&flags.join("|"))),
    }
}

pub(super) fn capture_segment_bounds(
    skip_from_bottom: i32,
    take: i32,
    alternate: bool,
) -> (String, String) {
    let take = take.max(1);
    let skip = skip_from_bottom.max(0);

    if alternate {
        ("0".to_string(), "-".to_string())
    } else if skip == 0 {
        (format!("-{}", take), "-".to_string())
    } else {
        (
            format!("-{}", skip.saturating_add(take)),
            format!("-{}", skip.saturating_add(1)),
        )
    }
}

pub(super) fn trim_single_trailing_newline(content: &mut String) {
    if content.ends_with('\n') {
        content.pop();
    }
}

pub(super) fn count_returned_lines(data: &str) -> u32 {
    if data.is_empty() {
        0
    } else {
        data.matches('\n').count() as u32 + 1
    }
}

fn append_hydration_marker(args: &mut Vec<String>, marker: Option<(&str, &str)>) {
    let Some((client_name, message)) = marker else {
        return;
    };
    args.extend([
        ";".to_string(),
        "display-message".to_string(),
        "-c".to_string(),
        client_name.to_string(),
        "--".to_string(),
        message.to_string(),
    ]);
}

impl TmuxEngine {
    fn snapshot_mouse_modes(
        &self,
        session_name: &str,
        window_index: u32,
        current: Option<MouseModeState>,
    ) -> Option<MouseModeState> {
        let observed = self
            .get_pane_mouse_tracking(session_name, window_index)
            .ok()
            .flatten();
        match current {
            Some(current) => Some(current.with_observed_details(observed)),
            None => observed,
        }
    }

    /// Capture pane content (scrollback + visible) for reconnection.
    ///
    /// Uses `-e` to preserve ANSI escape sequences (colors, formatting) and
    /// `-N` to preserve trailing spaces. The trailing spaces matter for TUIs:
    /// many of them paint panels by writing background-coloured spaces all the
    /// way to the end of a row.
    /// Returns both scrollback history and visible pane content as a single
    /// string, used by the frontend to restore terminal state after reconnect.
    pub fn capture_pane(
        &self,
        session_name: &str,
        window_index: u32,
        lines: Option<i32>,
        alternate: bool,
    ) -> Result<String> {
        self.capture_pane_with_marker(session_name, window_index, lines, alternate, None)
    }

    fn capture_pane_with_marker(
        &self,
        session_name: &str,
        window_index: u32,
        lines: Option<i32>,
        alternate: bool,
        marker: Option<(&str, &str)>,
    ) -> Result<String> {
        if alternate {
            return self.capture_pane_segment_with_marker(
                session_name,
                window_index,
                0,
                lines.unwrap_or(1),
                true,
                marker,
            );
        }
        if let Some(take) = lines {
            return self.capture_pane_segment_with_marker(
                session_name,
                window_index,
                0,
                take,
                false,
                marker,
            );
        }

        let target = format!("{}:{}.0", session_name, window_index);
        let mut args = vec![
            "capture-pane".to_string(),
            "-t".to_string(),
            target,
            "-p".to_string(),
            "-e".to_string(),
            "-N".to_string(),
            "-S".to_string(),
            "-".to_string(),
            "-E".to_string(),
            "-".to_string(),
        ];
        append_hydration_marker(&mut args, marker);
        let arg_refs = args.iter().map(String::as_str).collect::<Vec<_>>();
        let mut content = self.run_tmux_raw(&arg_refs)?;
        trim_single_trailing_newline(&mut content);
        Ok(content)
    }

    /// Capture a slice of scrollback counting from the bottom of the pane history.
    ///
    /// `skip_from_bottom` — lines already consumed (0 = newest page).
    /// `take` — max lines to read older than the skip boundary.
    pub fn capture_pane_segment(
        &self,
        session_name: &str,
        window_index: u32,
        skip_from_bottom: i32,
        take: i32,
        alternate: bool,
    ) -> Result<String> {
        self.capture_pane_segment_with_marker(
            session_name,
            window_index,
            skip_from_bottom,
            take,
            alternate,
            None,
        )
    }

    fn capture_pane_segment_with_marker(
        &self,
        session_name: &str,
        window_index: u32,
        skip_from_bottom: i32,
        take: i32,
        alternate: bool,
        marker: Option<(&str, &str)>,
    ) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        let take = take.max(1);
        let skip = skip_from_bottom.max(0);
        let (start_line, end_line) = capture_segment_bounds(skip, take, alternate);

        let mut args = vec![
            "capture-pane".to_string(),
            "-t".to_string(),
            target,
            "-p".to_string(),
            "-e".to_string(),
            "-N".to_string(),
            "-S".to_string(),
            start_line,
            "-E".to_string(),
            end_line,
        ];
        append_hydration_marker(&mut args, marker);
        let arg_refs = args.iter().map(String::as_str).collect::<Vec<_>>();

        let mut content = self.run_tmux_raw(&arg_refs)?;
        trim_single_trailing_newline(&mut content);

        Ok(content)
    }

    /// Capture plain pane text for prompt/context use.
    ///
    /// This intentionally avoids `-e` so ANSI control sequences and styling are
    /// not fed into agent prompts. The caller remains responsible for byte
    /// budgeting the returned UTF-8 text.
    pub fn capture_pane_text(
        &self,
        session_name: &str,
        window_index: u32,
        approximate_lines: i32,
    ) -> Result<String> {
        let target = format!("{}:{}.0", session_name, window_index);
        let lines = approximate_lines.clamp(1, 50_000);
        let start_line = format!("-{}", lines);
        let args = vec![
            "capture-pane",
            "-t",
            &target,
            "-p",
            "-N",
            "-S",
            &start_line,
            "-E",
            "-",
        ];
        let mut content = self.run_tmux_raw(&args)?;
        trim_single_trailing_newline(&mut content);
        Ok(content)
    }

    /// Scrollback depth for a pane (lines retained by tmux).
    pub fn get_pane_history_size(&self, session_name: &str, window_index: u32) -> Result<u32> {
        let target = format!("{}:{}.0", session_name, window_index);
        let raw = self.run_tmux(&["display-message", "-t", &target, "-p", "#{history_size}"])?;
        Ok(raw.trim().parse::<u32>().unwrap_or(0))
    }

    /// Paginated pane capture with scrollback cursor metadata.
    pub fn capture_pane_page(
        &self,
        session_name: &str,
        window_index: u32,
        skip_from_bottom: i32,
        take_lines: i32,
    ) -> Result<TmuxPaneCapturePage> {
        let target = format!("{}:{}.0", session_name, window_index);
        let metadata =
            self.run_tmux(&["display-message", "-t", &target, "-p", PANE_METADATA_FORMAT])?;
        let metadata = parse_pane_metadata(&metadata);
        let take = take_lines.max(1);
        let skip = skip_from_bottom.max(0);

        let data = if metadata.alternate {
            self.capture_pane_segment(
                session_name,
                window_index,
                0,
                metadata.rows.max(1) as i32,
                true,
            )?
        } else {
            self.capture_pane_segment(session_name, window_index, skip, take, false)?
        };

        let lines_returned = count_returned_lines(&data);

        let history_size = self
            .get_pane_history_size(session_name, window_index)
            .unwrap_or(0);
        let consumed = skip.saturating_add(lines_returned as i32);
        let has_more_older = !metadata.alternate
            && lines_returned > 0
            && lines_returned >= take as u32
            && (history_size == 0 || consumed < history_size as i32);
        let current_command = self
            .get_pane_current_command(session_name, window_index)
            .unwrap_or_default();
        // Pane flags are current even if an app changed modes while no client
        // was observing, or the persisted stream observation is stale.
        let observed =
            self.snapshot_mouse_modes(session_name, window_index, metadata.mouse_modes.clone());
        let (restore_mouse_tracking, mouse_tracking_sequence) =
            resolve_mouse_tracking_restore(observed, metadata.alternate, &current_command);

        Ok(TmuxPaneCapturePage {
            snapshot: TmuxPaneSnapshot {
                data,
                cursor_x: metadata.cursor_x,
                cursor_y: metadata.cursor_y,
                cols: metadata.cols,
                rows: metadata.rows,
                alternate: metadata.alternate,
                restore_mouse_tracking,
                mouse_tracking_sequence,
            },
            skip_from_bottom: skip,
            lines_returned,
            has_more_older,
            next_skip_from_bottom: if has_more_older { Some(consumed) } else { None },
        })
    }

    /// Check whether the pane currently owns tmux's alternate screen.
    pub fn is_pane_alternate_screen(&self, session_name: &str, window_index: u32) -> Result<bool> {
        let target = format!("{}:{}.0", session_name, window_index);
        let raw = self.run_tmux(&["display-message", "-t", &target, "-p", "#{alternate_on}"])?;
        Ok(raw.trim() == "1")
    }

    /// Capture pane content and cursor metadata for initial hydration.
    pub fn capture_pane_snapshot(
        &self,
        session_name: &str,
        window_index: u32,
        lines: Option<i32>,
    ) -> Result<TmuxPaneSnapshot> {
        self.capture_pane_snapshot_internal(session_name, window_index, lines, None)
    }

    /// Capture a hydration snapshot and then emit a message to a control client
    /// in the same tmux command queue. The message is the ordered boundary
    /// between snapshot state and subsequent live `%output` notifications.
    pub fn capture_pane_snapshot_with_marker(
        &self,
        session_name: &str,
        window_index: u32,
        lines: Option<i32>,
        client_name: &str,
        message: &str,
    ) -> Result<TmuxPaneSnapshot> {
        self.capture_pane_snapshot_internal(
            session_name,
            window_index,
            lines,
            Some((client_name, message)),
        )
    }

    fn capture_pane_snapshot_internal(
        &self,
        session_name: &str,
        window_index: u32,
        lines: Option<i32>,
        marker: Option<(&str, &str)>,
    ) -> Result<TmuxPaneSnapshot> {
        let target = format!("{}:{}.0", session_name, window_index);
        let metadata =
            self.run_tmux(&["display-message", "-t", &target, "-p", PANE_METADATA_FORMAT])?;
        let metadata = parse_pane_metadata(&metadata);
        let current_command = self
            .get_pane_current_command(session_name, window_index)
            .unwrap_or_default();
        let observed =
            self.snapshot_mouse_modes(session_name, window_index, metadata.mouse_modes.clone());
        let (restore_mouse_tracking, mouse_tracking_sequence) =
            resolve_mouse_tracking_restore(observed, metadata.alternate, &current_command);

        // Viewport-only when the pane is a TUI that will own the wheel (alt-screen
        // or inline mouse TUI). Dumping tmux history for those apps re-hydrates
        // stale TUI frames into xterm scrollback on every refresh (APP-054).
        let viewport_only = metadata.alternate || restore_mouse_tracking;
        let capture_lines = if viewport_only {
            Some(metadata.rows.max(1) as i32)
        } else {
            lines
        };
        let data = self.capture_pane_with_marker(
            session_name,
            window_index,
            capture_lines,
            metadata.alternate,
            marker,
        )?;

        Ok(TmuxPaneSnapshot {
            data,
            cursor_x: metadata.cursor_x,
            cursor_y: metadata.cursor_y,
            cols: metadata.cols,
            rows: metadata.rows,
            alternate: metadata.alternate,
            restore_mouse_tracking,
            mouse_tracking_sequence,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{append_hydration_marker, parse_pane_metadata};
    use crate::tmux::{MouseEventMode, MouseFormat};

    #[test]
    fn metadata_reads_mouse_modes_independently_of_alternate_screen() {
        let fullscreen = parse_pane_metadata("3|4|120|40|1|0|0|1|0|1\n");
        assert!(fullscreen.alternate);
        assert_eq!((fullscreen.cols, fullscreen.rows), (120, 40));
        let mouse = fullscreen.mouse_modes.unwrap();
        assert_eq!(mouse.event, MouseEventMode::Any);
        assert_eq!(mouse.format, MouseFormat::Sgr);

        let inline = parse_pane_metadata("3|4|120|40|0|0|1|0|0|1");
        assert!(!inline.alternate);
        assert_eq!(inline.mouse_modes.unwrap().event, MouseEventMode::Button);

        let keyboard_only = parse_pane_metadata("3|4|120|40|1|0|0|0|0|0");
        assert!(!keyboard_only.mouse_modes.unwrap().is_active());
    }

    #[test]
    fn metadata_without_supported_mouse_flags_leaves_state_unknown() {
        assert!(parse_pane_metadata("3|4|120|40|1").mouse_modes.is_none());
        assert!(parse_pane_metadata("3|4|120|40|1|||||")
            .mouse_modes
            .is_none());
    }

    #[test]
    fn snapshots_follow_live_modes_instead_of_stale_observations() {
        use std::time::{Duration, Instant};

        use crate::tmux::{MouseModeState, TmuxEngine};

        if !TmuxEngine::check_installed()
            || !std::process::Command::new("python3")
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success())
        {
            return;
        }
        // Short socket paths also work with macOS's Unix socket path limit.
        let dir = tempfile::Builder::new()
            .prefix("atms")
            .tempdir_in("/tmp")
            .unwrap();
        let engine = TmuxEngine::with_socket_dir(dir.path().to_owned());
        struct ServerGuard(TmuxEngine);
        impl Drop for ServerGuard {
            fn drop(&mut self) {
                let _ = self.0.run_tmux_pub(&["kill-server"]);
            }
        }
        let _guard = ServerGuard(engine.clone());
        engine
            .run_tmux_pub(&["new-session", "-d", "-s", "modes", "sleep", "30"])
            .unwrap();
        engine.ensure_standard_config();
        assert_eq!(
            engine
                .run_tmux_pub(&["display-message", "-p", "#{mouse}"])
                .unwrap(),
            "1",
            "apps probing tmux must see mouse support"
        );

        let script = dir.path().join("modes.py");
        std::fs::write(
            &script,
            r#"
import os, tty
tty.setraw(0)
def render(data):
    os.write(1, data)
render(b"\x1b[?1049h\x1b[?1003h\x1b[?1006hfullscreen-ready")
while True:
    key = os.read(0, 1)
    if key == b"i":
        render(b"\x1b[?1003l\x1b[?1006l\x1b[?1049linline-ready\r\n")
    elif key == b"k":
        render(b"\x1b[?1049hkeyboard-ready")
    elif key == b"f":
        render(b"\x1b[?1003h\x1b[?1006hmouse-ready")
"#,
        )
        .unwrap();
        let index = engine
            .create_window(
                "modes",
                "app",
                None,
                Some(&["python3".to_owned(), script.to_string_lossy().into_owned()]),
                None,
            )
            .unwrap();
        let snapshot_when = |marker: &str| {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                // tmux reads mode flags and screen content separately. Wait for
                // the fixture's completed write before sampling either of them.
                if engine
                    .capture_pane_text("modes", index, 24)
                    .unwrap()
                    .contains(marker)
                {
                    break engine.capture_pane_snapshot("modes", index, None).unwrap();
                }
                assert!(Instant::now() < deadline, "pane never rendered {marker}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let fullscreen = snapshot_when("fullscreen-ready");
        assert!(fullscreen.alternate);
        assert!(fullscreen.restore_mouse_tracking);
        assert!(fullscreen
            .mouse_tracking_sequence
            .unwrap()
            .contains("?1003h"));

        let mut stale_active = MouseModeState::default();
        stale_active.observe_bytes(b"\x1b[?1003h\x1b[?1006h");
        engine
            .set_pane_mouse_tracking("modes", index, &stale_active)
            .unwrap();
        engine.send_text_to_window("modes", index, "i").unwrap();
        let inline = snapshot_when("inline-ready");
        assert!(!inline.alternate);
        assert!(!inline.restore_mouse_tracking);
        assert!(inline.mouse_tracking_sequence.is_none());

        engine.send_text_to_window("modes", index, "k").unwrap();
        let keyboard = snapshot_when("keyboard-ready");
        assert!(keyboard.alternate);
        assert!(!keyboard.restore_mouse_tracking);

        engine
            .set_pane_mouse_tracking("modes", index, &MouseModeState::default())
            .unwrap();
        engine.send_text_to_window("modes", index, "f").unwrap();
        assert!(snapshot_when("mouse-ready").restore_mouse_tracking);
        assert!(
            engine
                .capture_pane_page("modes", index, 0, 100)
                .unwrap()
                .snapshot
                .restore_mouse_tracking
        );
    }

    #[test]
    fn capture_marker_runs_after_capture_in_same_tmux_command_queue() {
        let mut args = vec!["capture-pane".to_string()];
        append_hydration_marker(&mut args, Some(("client-42", "atmos-hydration-complete")));
        assert_eq!(
            args,
            [
                "capture-pane",
                ";",
                "display-message",
                "-c",
                "client-42",
                "--",
                "atmos-hydration-complete",
            ]
        );
    }
}
