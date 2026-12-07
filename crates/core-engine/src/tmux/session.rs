use std::process::Command;

use tracing::{debug, info, warn};

use crate::error::{EngineError, Result};

use super::locale::apply_utf8_env;
use super::{TmuxEngine, TmuxPaneProcess, TmuxSessionInfo, TmuxWindowInfo};

/// Owns the isolated session allocated for one terminal connection.
#[must_use = "the isolated tmux session is released on drop"]
pub struct TmuxClientSession {
    tmux: TmuxEngine,
    name: String,
    session_id: String,
    generation: String,
}

impl TmuxClientSession {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for TmuxClientSession {
    fn drop(&mut self) {
        // Numeric IDs are immutable within a server but restart at $0 on
        // replacement. Evaluate the generation and kill in the same server.
        let condition = format!("#{{==:#{{pid}}:#{{start_time}},{}}}", self.generation);
        let release = format!("kill-session -t {}", self.session_id);
        let _ = self.tmux.run_tmux(&[
            "if-shell",
            "-F",
            "-t",
            &self.session_id,
            &condition,
            &release,
        ]);
    }
}

/// Parse `tmux list-panes -a -F '#{session_name}\t#{window_index}\t#{pane_pid}'`.
/// Unparseable lines are skipped so a single bad pane cannot fail the batch.
pub fn parse_pane_processes(raw: &str) -> Vec<TmuxPaneProcess> {
    raw.lines().filter_map(parse_pane_process_line).collect()
}

fn parse_pane_process_line(line: &str) -> Option<TmuxPaneProcess> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() {
        return None;
    }
    let mut parts = line.split('\t');
    let session_name = parts.next()?.trim();
    let window_index = parts.next()?.trim().parse::<u32>().ok()?;
    let pane_pid = parts.next()?.trim().parse::<u32>().ok()?;
    if session_name.is_empty() || pane_pid == 0 {
        return None;
    }
    Some(TmuxPaneProcess {
        session_name: session_name.to_string(),
        window_index,
        pane_pid,
    })
}

pub(super) fn session_name_from_workspace_id(workspace_id: &str) -> String {
    // tmux treats `:` as the session:window separator. Standalone automations
    // use synthetic ids like `automation:{guid}`; leaving the colon in the
    // session name makes `has-session` miss and `new-session` collide.
    workspace_id.replace(['-', ':'], "_")
}

pub(super) fn parse_all_windows(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (session_name, window_name) = line.split_once('\t')?;
            let session_name = session_name.trim();
            let window_name = window_name.trim();
            if session_name.is_empty() || window_name.is_empty() {
                return None;
            }
            Some((session_name.to_string(), window_name.to_string()))
        })
        .collect()
}

pub(super) fn parse_workspace_id_from_session_name(session_name: &str) -> String {
    session_name.replace('_', "-")
}

pub(super) fn session_name_from_names(project_name: &str, workspace_name: &str) -> String {
    let project = sanitize_session_component(project_name);
    let workspace = sanitize_session_component(workspace_name);

    if workspace.starts_with(&project)
        && (workspace.len() == project.len() || workspace.as_bytes()[project.len()] == b'_')
    {
        workspace
    } else {
        format!("{}_{}", project, workspace)
    }
}

/// First candidate that already exists as a live tmux session.
/// Callers pass candidates in priority order (canonical name first).
pub fn preferred_existing_session_name(
    candidates: &[String],
    existing_names: impl IntoIterator<Item = impl AsRef<str>>,
) -> Option<&str> {
    let existing: std::collections::HashSet<String> = existing_names
        .into_iter()
        .map(|name| name.as_ref().to_string())
        .collect();
    candidates
        .iter()
        .find(|candidate| existing.contains(*candidate))
        .map(String::as_str)
}

pub(super) fn parse_tmux_window_list(output: &str) -> Vec<TmuxWindowInfo> {
    output.lines().filter_map(parse_tmux_window).collect()
}

fn parse_tmux_window(line: &str) -> Option<TmuxWindowInfo> {
    let mut fields = line.splitn(5, '\t');
    Some(TmuxWindowInfo {
        id: fields.next()?.to_owned(),
        index: fields.next()?.parse().ok()?,
        active: fields.next()? == "1",
        panes: fields.next()?.parse().ok()?,
        name: fields.next()?.to_owned(),
    })
}

fn sanitize_session_component(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

impl TmuxEngine {
    /// Create a new tmux session for a workspace
    /// Returns the session name
    ///
    /// If `shell_command` is provided, it is used as the initial command for the first
    /// window ("1"), enabling shim injection for dynamic terminal titles.
    pub fn create_session(
        &self,
        workspace_id: &str,
        cwd: Option<&str>,
        shell_command: Option<&[String]>,
        env_vars: Option<&[(&str, &str)]>,
    ) -> Result<String> {
        let session_name = self.session_name(workspace_id);
        self.create_session_internal(&session_name, cwd, shell_command, env_vars)
    }

    /// Create a new tmux session with human-readable names
    /// Format: {project_name}_{workspace_name}
    pub fn create_session_with_names(
        &self,
        project_name: &str,
        workspace_name: &str,
        cwd: Option<&str>,
        shell_command: Option<&[String]>,
        env_vars: Option<&[(&str, &str)]>,
    ) -> Result<String> {
        let session_name = self.session_name_from_names(project_name, workspace_name);
        self.create_session_internal(&session_name, cwd, shell_command, env_vars)
    }

    /// Create/open a tmux session by an already-resolved stable name.
    ///
    /// Used when the service layer has already canonicalized the session name
    /// (e.g. from DB project/workspace names) and must not re-derive it from
    /// potentially display-name based frontend params.
    pub fn create_named_session(
        &self,
        session_name: &str,
        cwd: Option<&str>,
        shell_command: Option<&[String]>,
        env_vars: Option<&[(&str, &str)]>,
    ) -> Result<String> {
        self.create_session_internal(session_name, cwd, shell_command, env_vars)
    }

    fn append_pane_command(args: &mut Vec<String>, command: Option<&[String]>) {
        #[cfg(unix)]
        if let Some(bridge) = super::program_status::pane_command_prefix() {
            args.extend(bridge);
        }
        if let Some(command) = command {
            args.extend_from_slice(command);
        }
    }

    /// Internal function to create tmux session
    fn create_session_internal(
        &self,
        session_name: &str,
        cwd: Option<&str>,
        shell_command: Option<&[String]>,
        env_vars: Option<&[(&str, &str)]>,
    ) -> Result<String> {
        if self.session_exists(session_name)? {
            self.ensure_standard_config();
            info!("Tmux session already exists: {}", session_name);
            return Ok(session_name.to_string());
        }

        let mut args: Vec<String> = vec![
            "new-session".to_string(),
            "-d".to_string(),
            "-s".to_string(),
            session_name.to_string(),
            "-n".to_string(),
            "1".to_string(),
            "-x".to_string(),
            "120".to_string(),
            "-y".to_string(),
            "30".to_string(),
        ];

        if let Some(dir) = cwd {
            args.push("-c".to_string());
            args.push(dir.to_string());
        }

        if let Some(vars) = env_vars {
            for (key, value) in vars {
                args.push("-e".to_string());
                args.push(format!("{}={}", key, value));
            }
        }

        Self::append_pane_command(&mut args, shell_command);

        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        self.run_tmux(&args_refs)?;
        self.ensure_standard_config();

        // Mark session as atmos-managed via tmux user option
        let _ = self.run_tmux(&["set-option", "-t", session_name, "@atmos_managed", "true"]);

        info!("Created tmux session: {} (with window '1')", session_name);
        Ok(session_name.to_string())
    }

    /// Create a grouped session that shares windows with a target session
    /// but has its own independent view (active window).
    pub fn create_grouped_session(&self, target_session: &str, new_session: &str) -> Result<()> {
        if self.session_exists(new_session)? {
            return Ok(());
        }

        self.run_tmux(&["new-session", "-d", "-t", target_session, "-s", new_session])?;

        debug!(
            "Created grouped tmux session '{}' linked to '{}'",
            new_session, target_session
        );
        Ok(())
    }

    /// Create a per-client session containing only one linked master window.
    ///
    /// This keeps each browser/control client from participating in the sizing
    /// of every tmux window in the workspace. The linked window remains owned by
    /// the master session; killing the client session only removes this view.
    pub fn create_window_client_session(
        &self,
        target_session: &str,
        window_index: u32,
        new_session: &str,
        expected_generation: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TmuxClientSession> {
        let cols = cols.to_string();
        let rows = rows.to_string();
        let created = self.run_tmux(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{session_id}\t#{pid}:#{start_time}",
            "-s",
            new_session,
            "-n",
            "__atmos_placeholder__",
            "-x",
            &cols,
            "-y",
            &rows,
        ])?;
        let (session_id, generation) = created.split_once('\t').ok_or_else(|| {
            EngineError::Tmux("tmux did not report the allocated client session".into())
        })?;
        let client = TmuxClientSession {
            tmux: self.clone(),
            name: new_session.to_owned(),
            session_id: session_id.to_owned(),
            generation: generation.to_owned(),
        };
        if generation != expected_generation {
            return Err(EngineError::Tmux(
                "tmux server changed while creating the terminal client".into(),
            ));
        }

        let source = format!("={target_session}:{window_index}");
        let target = format!("={new_session}:0");
        self.run_tmux(&["link-window", "-k", "-s", &source, "-t", &target])?;
        self.run_tmux(&["select-window", "-t", &target])?;

        debug!(
            "Created tmux client session '{}' linked to '{}'",
            new_session, source
        );
        Ok(client)
    }

    /// Select a specific window in a session
    pub fn select_window(&self, session_name: &str, window_index: u32) -> Result<()> {
        let target = format!("{}:{}", session_name, window_index);
        self.run_tmux(&["select-window", "-t", &target])?;
        Ok(())
    }

    /// Create a new window in a session
    /// Returns the window index
    ///
    /// If `shell_command` is provided, it is used as the shell command for the
    /// new window instead of the default shell. This enables shim injection
    /// for dynamic terminal titles.
    pub fn create_window(
        &self,
        session_name: &str,
        window_name: &str,
        cwd: Option<&str>,
        shell_command: Option<&[String]>,
        env_vars: Option<&[(&str, &str)]>,
    ) -> Result<u32> {
        if !self.session_exists(session_name)? {
            info!("Session {} does not exist, creating it first", session_name);
            let mut session_args: Vec<String> = vec![
                "new-session".to_string(),
                "-d".to_string(),
                "-s".to_string(),
                session_name.to_string(),
                "-n".to_string(),
                "1".to_string(),
                "-x".to_string(),
                "120".to_string(),
                "-y".to_string(),
                "30".to_string(),
            ];
            if let Some(dir) = cwd {
                session_args.push("-c".to_string());
                session_args.push(dir.to_string());
            }
            Self::append_pane_command(&mut session_args, shell_command);
            let session_args_refs: Vec<&str> = session_args.iter().map(|s| s.as_str()).collect();
            self.run_tmux(&session_args_refs)?;
            self.ensure_standard_config();
        }

        self.ensure_standard_config();

        let mut args: Vec<String> = vec![
            "new-window".to_string(),
            "-t".to_string(),
            session_name.to_string(),
            "-n".to_string(),
            window_name.to_string(),
            "-P".to_string(),
            "-F".to_string(),
            "#{window_index}".to_string(),
        ];
        if let Some(dir) = cwd {
            args.push("-c".to_string());
            args.push(dir.to_string());
        }
        if let Some(vars) = env_vars {
            for (key, value) in vars {
                args.push("-e".to_string());
                args.push(format!("{}={}", key, value));
            }
            debug!(
                "Tmux new-window with env vars: {:?}",
                vars.iter()
                    .map(|(k, v)| format!("{}={}", k, v))
                    .collect::<Vec<_>>()
            );
        }
        Self::append_pane_command(&mut args, shell_command);

        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = self.run_tmux(&args_refs)?;

        if output.is_empty() {
            warn!("new-window returned empty output, trying to get window list");
            let windows = self.list_windows(session_name)?;
            if let Some(last_window) = windows.last() {
                info!("Using last window index: {}", last_window.index);
                return Ok(last_window.index);
            }
            return Err(EngineError::Tmux(
                "Failed to create window: no window index returned and no windows found"
                    .to_string(),
            ));
        }

        let index = output.parse::<u32>().map_err(|e| {
            EngineError::Tmux(format!("Failed to parse window index '{}': {}", output, e))
        })?;

        info!(
            "Created tmux window: {}:{} (index: {})",
            session_name, window_name, index
        );
        Ok(index)
    }

    /// Kill a specific window
    pub fn kill_window(&self, session_name: &str, window_index: u32) -> Result<()> {
        let target = format!("{}:{}", session_name, window_index);

        match self.run_tmux(&["kill-window", "-t", &target]) {
            Ok(_) => {
                info!("Killed tmux window: {}", target);
                Ok(())
            }
            Err(e) => {
                warn!("Failed to kill window {}: {}", target, e);
                Ok(())
            }
        }
    }

    /// Kill the entire tmux server (all sessions)
    pub fn kill_server(&self) -> Result<()> {
        match self.run_tmux(&["kill-server"]) {
            Ok(_) => {
                info!("Killed tmux server");
                Ok(())
            }
            Err(e) => {
                warn!("Failed to kill tmux server: {}", e);
                Ok(())
            }
        }
    }

    pub fn kill_session(&self, session_name: &str) -> Result<()> {
        match self.run_tmux(&["kill-session", "-t", session_name]) {
            Ok(_) => {
                info!("Killed tmux session: {}", session_name);
                Ok(())
            }
            Err(e) => {
                warn!("Failed to kill session {}: {}", session_name, e);
                Ok(())
            }
        }
    }

    pub fn server_generation(&self) -> Option<String> {
        let generation = self
            .run_tmux(&["display-message", "-p", "#{pid}:#{start_time}"])
            .ok()?;
        let (pid, start) = generation.split_once(':')?;
        (pid.parse::<u32>().is_ok() && start.parse::<u64>().is_ok()).then_some(generation)
    }

    /// Get the tmux server PID (if running)
    pub fn get_server_pid(&self) -> Option<u32> {
        self.run_tmux(&["display-message", "-p", "#{pid}"])
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }

    /// Get the tmux server start time as epoch seconds (if running)
    pub fn get_server_start_time(&self) -> Option<u64> {
        self.run_tmux(&["display-message", "-p", "#{start_time}"])
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }

    /// List all sessions
    pub fn list_sessions(&self) -> Result<Vec<TmuxSessionInfo>> {
        let output = self.run_tmux(&[
            "list-sessions",
            "-F",
            "#{session_name}|#{session_windows}|#{session_created_string}|#{session_attached}",
        ])?;

        if output.is_empty() {
            return Ok(vec![]);
        }

        let sessions = output
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() >= 4 {
                    Some(TmuxSessionInfo {
                        name: parts[0].to_string(),
                        windows: parts[1].parse().unwrap_or(0),
                        created: parts[2].to_string(),
                        attached: parts[3] == "1",
                    })
                } else {
                    None
                }
            })
            .collect();

        Ok(sessions)
    }

    /// List every parseable pane root in one `list-panes -a` call.
    ///
    /// Returns [`EngineError::Tmux`] when tmux is missing or the server cannot
    /// be queried. Callers degrade rather than treating this as a host-sample failure.
    pub fn list_pane_processes(&self) -> Result<Vec<TmuxPaneProcess>> {
        let output = self.run_tmux(&[
            "list-panes",
            "-a",
            "-F",
            "#{session_name}\t#{window_index}\t#{pane_pid}",
        ])?;
        Ok(parse_pane_processes(&output))
    }

    /// Every window on this tmux server, as `(session_name, window_name)`.
    /// An idle server with no sessions is an empty list.
    pub fn list_windows_all(&self) -> Result<Vec<(String, String)>> {
        let output = self.run_tmux(&[
            "list-windows",
            "-a",
            "-F",
            "#{session_name}\t#{window_name}",
        ])?;
        Ok(parse_all_windows(&output))
    }

    /// Resolve links to one server-wide window in one inventory. An empty list
    /// is authoritative only when tmux successfully reported its windows.
    pub fn window_links(&self, window_id: &str) -> Result<Vec<(String, TmuxWindowInfo)>> {
        let raw = self.run_tmux_raw(&[
            "list-windows", "-a", "-F",
            "#{session_name}\t#{window_id}\t#{window_index}\t#{window_active}\t#{window_panes}\t#{window_name}",
        ])?;
        let mut links = Vec::new();
        for line in raw.lines() {
            let (master, window) = line
                .split_once('\t')
                .and_then(|(master, fields)| Some((master, parse_tmux_window(fields)?)))
                .ok_or_else(|| EngineError::Tmux("invalid tmux window inventory".into()))?;
            if window.id == window_id {
                links.push((master.to_owned(), window));
            }
        }
        Ok(links)
    }

    /// List windows in a session
    pub fn list_windows(&self, session_name: &str) -> Result<Vec<TmuxWindowInfo>> {
        let output = self.run_tmux(&[
            "list-windows",
            "-t",
            &format!("={session_name}:"),
            "-F",
            "#{window_id}\t#{window_index}\t#{window_active}\t#{window_panes}\t#{window_name}",
        ])?;

        Ok(parse_tmux_window_list(&output))
    }

    /// Check if a session exists
    pub fn session_exists(&self, session_name: &str) -> Result<bool> {
        self.ensure_socket_dir()?;

        let mut cmd = Command::new("tmux");
        cmd.arg("-u")
            .arg("-f")
            .arg("/dev/null")
            .arg("-S")
            .arg(self.socket_arg())
            .args(["has-session", "-t", session_name]);
        apply_utf8_env(&mut cmd);

        let output = cmd
            .output()
            .map_err(|e| EngineError::Tmux(format!("Failed to execute tmux: {}", e)))?;

        Ok(output.status.success())
    }

    /// Check if a window exists in a session
    pub fn window_exists(&self, session_name: &str, window_index: u32) -> Result<bool> {
        let windows = self.list_windows(session_name)?;
        Ok(windows.iter().any(|w| w.index == window_index))
    }

    /// Generate session name from workspace ID
    pub(super) fn session_name(&self, workspace_id: &str) -> String {
        session_name_from_workspace_id(workspace_id)
    }

    /// Generate session name from project and workspace names
    /// Format: {project_name}_{workspace_name} (sanitized for tmux)
    pub fn session_name_from_names(&self, project_name: &str, workspace_name: &str) -> String {
        session_name_from_names(project_name, workspace_name)
    }

    /// Parse a workspace ID out of a session name.
    ///
    /// This is the inverse of [`Self::session_name`] (which replaces `-` with
    /// `_`). It is **not** the inverse of [`Self::session_name_from_names`] —
    /// that function is lossy because workspace/project names may contain
    /// underscores. Callers that need the canonical workspace lookup should go
    /// through `WorkspaceService::resolve_tmux_session_name`.
    pub fn parse_workspace_id(&self, session_name: &str) -> Option<String> {
        Some(parse_workspace_id_from_session_name(session_name))
    }

    /// Find a window index by its name in a session
    pub fn find_window_index_by_name(
        &self,
        session_name: &str,
        window_name: &str,
    ) -> Result<Option<u32>> {
        let windows = self.list_windows(session_name)?;
        Ok(windows
            .iter()
            .find(|w| w.name == window_name)
            .map(|w| w.index))
    }

    /// List all Atmos-managed sessions
    /// Note: All sessions on the isolated tmux socket are Atmos-managed
    pub fn list_atmos_sessions(&self) -> Result<Vec<TmuxSessionInfo>> {
        let all_sessions = self.list_sessions()?;
        let mut result = vec![];

        for session in all_sessions {
            // Check tmux user option @atmos_managed
            match self.run_tmux(&["show-option", "-t", &session.name, "-qv", "@atmos_managed"]) {
                Ok(output) if output.trim() == "true" => {
                    result.push(session);
                }
                _ => {
                    // Fallback: also match sessions with known atmos prefixes
                    // (for backward compatibility with existing sessions)
                    if session.name.starts_with("atmos_client_") {
                        result.push(session);
                    }
                }
            }
        }

        Ok(result)
    }

    /// Clean up orphaned sessions (sessions for workspaces that no longer exist)
    pub fn cleanup_orphaned_sessions(&self, valid_workspace_ids: &[String]) -> Result<Vec<String>> {
        let sessions = self.list_atmos_sessions()?;
        let mut cleaned = vec![];

        for session in sessions {
            if let Some(workspace_id) = self.parse_workspace_id(&session.name) {
                if !valid_workspace_ids.contains(&workspace_id) {
                    self.kill_session(&session.name)?;
                    cleaned.push(session.name);
                }
            }
        }

        if !cleaned.is_empty() {
            info!("Cleaned up {} orphaned tmux sessions", cleaned.len());
        }

        Ok(cleaned)
    }

    /// Rename a window
    pub fn rename_window(
        &self,
        session_name: &str,
        window_index: u32,
        new_name: &str,
    ) -> Result<()> {
        let target = format!("{}:{}", session_name, window_index);
        self.run_tmux(&["rename-window", "-t", &target, new_name])?;
        debug!("Renamed window {} to {}", target, new_name);
        Ok(())
    }

    /// Get the session name for a workspace
    pub fn get_session_name(&self, workspace_id: &str) -> String {
        self.session_name(workspace_id)
    }

    /// Get the session name from project and workspace names
    pub fn get_session_name_from_names(&self, project_name: &str, workspace_name: &str) -> String {
        self.session_name_from_names(project_name, workspace_name)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        parse_all_windows, parse_pane_processes, parse_tmux_window_list,
        parse_workspace_id_from_session_name, preferred_existing_session_name,
        session_name_from_names, session_name_from_workspace_id,
    };

    #[test]
    fn test_parse_all_windows() {
        let parsed = parse_all_windows("proj_ws\tclaude\n\nonly-session\n\tblank\nproj_ws\t1\n");
        assert_eq!(
            parsed,
            vec![
                ("proj_ws".to_string(), "claude".to_string()),
                ("proj_ws".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn test_session_name_generation() {
        assert_eq!(session_name_from_workspace_id("abc-def-123"), "abc_def_123");
        assert_eq!(
            session_name_from_workspace_id("automation:c637f166-6b43-4086-abee-dae7876951a6"),
            "automation_c637f166_6b43_4086_abee_dae7876951a6"
        );
        assert_eq!(session_name_from_names("myproj", "myws"), "myproj_myws");

        assert_eq!(
            session_name_from_names("kepano-obsidian", "kepano-obsidian/exeggutor"),
            "kepano-obsidian_exeggutor"
        );

        // Project name `atmos` + workspace `atmos/logysk` collapses to a
        // single `atmos_logysk` (the workspace already starts with the
        // project), not an `atmos_` prefix on top of `atmos_logysk`.
        assert_eq!(
            session_name_from_names("atmos", "atmos/logysk"),
            "atmos_logysk"
        );

        assert_eq!(session_name_from_names("atmos", "other"), "atmos_other");

        assert_eq!(session_name_from_names("atmos", "mankey"), "atmos_mankey");
    }

    #[test]
    fn parse_tmux_window_list_skips_empty_and_keeps_rows() {
        assert!(parse_tmux_window_list("").is_empty());
        let window = &parse_tmux_window_list("@9\t1\t1\t1\ttopic|name")[0];
        assert_eq!(
            (&*window.id, window.index, &*window.name),
            ("@9", 1, "topic|name")
        );
    }

    #[test]
    fn preferred_existing_session_name_keeps_candidate_order() {
        let candidates = vec![
            "atmos_Main".to_string(),
            "13c75c87_516a_40ab_b7b8_bda46c0e3e3e".to_string(),
        ];
        assert_eq!(
            preferred_existing_session_name(&candidates, ["atmos_Main", "other"]),
            Some("atmos_Main")
        );
        assert_eq!(
            preferred_existing_session_name(&candidates, ["13c75c87_516a_40ab_b7b8_bda46c0e3e3e"]),
            Some("13c75c87_516a_40ab_b7b8_bda46c0e3e3e")
        );
        assert_eq!(
            preferred_existing_session_name(&candidates, ["unrelated"]),
            None
        );
    }

    #[test]
    fn test_parse_workspace_id() {
        assert_eq!(
            parse_workspace_id_from_session_name("abc_def_123"),
            "abc-def-123".to_string()
        );
    }

    #[test]
    fn parse_pane_processes_keeps_valid_rows_and_skips_junk() {
        let raw = [
            "proj_main\t1\t4242",
            "proj_main\t2\t4243",
            "",
            "bad-line",
            "proj_main\tnot-a-number\t1",
            "\t3\t99",
            "empty_pid\t4\t0",
            "other_ws\t8\t1001",
        ]
        .join("\n");

        assert_eq!(
            parse_pane_processes(&raw),
            vec![
                super::TmuxPaneProcess {
                    session_name: "proj_main".into(),
                    window_index: 1,
                    pane_pid: 4242,
                },
                super::TmuxPaneProcess {
                    session_name: "proj_main".into(),
                    window_index: 2,
                    pane_pid: 4243,
                },
                super::TmuxPaneProcess {
                    session_name: "other_ws".into(),
                    window_index: 8,
                    pane_pid: 1001,
                },
            ]
        );
    }

    #[test]
    fn parse_pane_processes_empty_output_is_empty() {
        assert!(parse_pane_processes("").is_empty());
        assert!(parse_pane_processes("\n\n").is_empty());
    }
}
