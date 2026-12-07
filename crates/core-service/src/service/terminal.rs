//! Terminal Service - PTY session management with tmux persistence
//!
//! This service handles creating, managing, and destroying terminal sessions
//! that connect to tmux for persistence and communicate over WebSocket.
//!
//! Design:
//! - Each terminal session maps to a tmux window
//! - PTY operations run in dedicated threads, communicating via channels
//! - Closing a session detaches the PTY but keeps the tmux window alive

use crate::error::{Result, ServiceError};
use core_engine::{TmuxEngine, TmuxPaneProcess, TmuxPaneSnapshot, TmuxWindowAtmosMetadata};
use infra::db::repo::{ProjectRepo, WorkspaceRepo};
use sea_orm::DatabaseConnection;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Instant;
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::{debug, error, info, warn};

mod cursor_shell;
mod management;
mod mouse_mode_watch;
mod program_status;
mod run_log_tee;
mod runtime;
mod text_capture;
mod title_hub;
mod types;

use mouse_mode_watch::MouseModeWatchRegistry;
pub use program_status::{ProgramBlockKind, ProgramState, TerminalProgramStatus};
use run_log_tee::is_run_window_name as run_window_name_matches;
pub use run_log_tee::{is_run_window_name, latest_log_path, RunLogTee};
use runtime::{run_control_mode_tmux_session, run_simple_pty_session};
pub use text_capture::{
    process_captured_pane_text, select_transcript, strip_ansi_and_controls, TranscriptBudget,
};
pub use title_hub::TerminalTitleUpdate;
use title_hub::{title_hub, TitleHub, TitleIdentity};
pub(crate) use title_hub::{ProgramIdentity, TerminalStatusEvent, TerminalStatusSnapshot};
pub use types::{
    AttachSessionParams, CapturePanePlainTextParams, CaptureSideContextParams,
    CapturedPanePlainText, CapturedSideContext, CreateSessionParams, CreateSimpleSessionParams,
    SessionDetail, SessionType, TerminalCandidateSource, TerminalKind, TerminalMessage,
    TerminalResourceRoot, TerminalResponse, TerminalSideChatRecord, TerminalSideChatStatus,
    UpsertTerminalSideChatParams, WorkspaceTerminalCandidate,
};
use types::{SessionCommand, SessionHandle};

const MIN_BROWSER_COLS: u16 = 20;
const MIN_BROWSER_ROWS: u16 = 8;
const HYDRATION_COMPLETE_MESSAGE: &str = "atmos-hydration-complete";

fn is_usable_browser_size(cols: u16, rows: u16) -> bool {
    cols >= MIN_BROWSER_COLS && rows >= MIN_BROWSER_ROWS
}

fn absorb_session_windows(
    ids: &mut HashSet<String>,
    by_session: &HashMap<String, Vec<String>>,
    session_name: &str,
    context_id: &str,
) -> usize {
    let Some(windows) = by_session.get(session_name) else {
        return 0;
    };
    let mut added = 0usize;
    for window_name in windows {
        let pane_id = format!("{context_id}:{window_name}");
        if ids.insert(pane_id) {
            added += 1;
        }
    }
    added
}

fn validate_side_chat_id(value: &str) -> Result<()> {
    let len = value.len();
    if !(6..=96).contains(&len) {
        return Err(ServiceError::Validation(
            "side_chat_id length must be between 6 and 96 bytes".to_string(),
        ));
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
    {
        return Err(ServiceError::Validation(
            "side_chat_id must use URL-safe ASCII characters".to_string(),
        ));
    }
    Ok(())
}

/// Terminal service managing all PTY sessions with tmux persistence
/// This struct is Send + Sync safe
pub struct TerminalService {
    sessions: Arc<Mutex<HashMap<String, SessionHandle>>>,
    tmux_engine: Arc<TmuxEngine>,
    default_cols: u16,
    default_rows: u16,
    /// Per-workspace locks to prevent concurrent session creation race conditions
    /// Key: tmux_session_name (derived from workspace), Value: lock for that session
    creation_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// Directory where shell shim scripts are installed (for dynamic title injection)
    shims_dir: Option<PathBuf>,
    db: Option<Arc<DatabaseConnection>>,
    /// Optional agent-hooks service so pane destroy can clear hook sessions.
    agent_hooks: std::sync::RwLock<Option<Arc<super::agent_status::AgentStatusService>>>,
    /// Session observers for DEC mouse modes, titles and program status, including detached panes.
    mouse_mode_watches: Arc<MouseModeWatchRegistry>,
    /// APP-055: project-local Run terminal log tee (single writer).
    run_log_tee: Arc<RunLogTee>,
    /// Latest shim / OSC titles, debounced and broadcast to every client.
    titles: TitleHub,
}

impl Default for TerminalService {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalService {
    /// Create a new terminal service
    pub fn new() -> Self {
        Self::new_internal(None, None)
    }

    pub fn new_with_db(db: Arc<DatabaseConnection>) -> Self {
        Self::new_internal(None, Some(db))
    }

    /// APP-055: rotate/open latest Run log and write a start header.
    pub fn run_log_start(
        &self,
        project_root: &str,
        window_name: &str,
        command: Option<&str>,
    ) -> Result<String> {
        let root = PathBuf::from(project_root.trim());
        if root.as_os_str().is_empty() {
            return Err(ServiceError::Validation(
                "project_root is required".to_string(),
            ));
        }
        let path = self
            .run_log_tee
            .start_run(&root, window_name, command, Some(project_root))
            .map_err(|e| ServiceError::Processing(format!("Failed to start run log: {}", e)))?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// APP-055: resolve preferred latest Run log under project root (if any).
    pub fn run_log_resolve_latest(
        &self,
        project_root: &str,
        preferred_window: Option<&str>,
    ) -> Option<run_log_tee::ResolvedRunLog> {
        let root = PathBuf::from(project_root.trim());
        if root.as_os_str().is_empty() {
            return None;
        }
        RunLogTee::resolve_latest(&root, preferred_window)
    }

    fn maybe_bridge_run_log_output(
        &self,
        output_tx: mpsc::UnboundedSender<Vec<u8>>,
        project_root: Option<String>,
        window_name: Option<String>,
    ) -> mpsc::UnboundedSender<Vec<u8>> {
        let Some(root) = project_root.filter(|r| !r.trim().is_empty()) else {
            return output_tx;
        };
        let Some(window) = window_name.filter(|w| run_window_name_matches(w)) else {
            return output_tx;
        };
        let tee = Arc::clone(&self.run_log_tee);
        let (bridged_tx, mut bridged_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            let root_path = PathBuf::from(&root);
            while let Some(data) = bridged_rx.recv().await {
                tee.append(&root_path, &window, &data);
                if output_tx.send(data).is_err() {
                    break;
                }
            }
        });
        bridged_tx
    }

    /// Live pane title and program updates for the main WebSocket.
    pub fn subscribe_title_events(&self) -> tokio::sync::broadcast::Receiver<TerminalTitleUpdate> {
        self.titles.subscribe()
    }

    pub(crate) fn program_status_feed(
        &self,
    ) -> (
        TerminalStatusSnapshot,
        tokio::sync::broadcast::Receiver<TerminalStatusEvent>,
    ) {
        self.titles.status_feed()
    }

    pub(crate) fn acknowledge_foreground_end(&self, pane: &str, at: chrono::DateTime<chrono::Utc>) {
        self.titles.acknowledge_foreground_end(pane, at);
    }

    pub async fn program_status_for_session(
        &self,
        session_id: &str,
    ) -> (Option<TerminalProgramStatus>, Option<u64>, Option<String>) {
        let sessions = self.sessions.lock().await;
        let Some(handle) = sessions.get(session_id) else {
            return (None, None, None);
        };
        let Some(window) = handle.terminal_name.as_deref() else {
            return (None, None, None);
        };
        let (row, revision) = self.titles.snapshot_for_target(
            &handle.workspace_id,
            window,
            handle.tmux_window_index,
            handle.tmux_pane_id.as_deref(),
            handle.tmux_window_id.as_deref(),
        );
        (
            row.and_then(|row| row.program_status),
            Some(revision),
            handle.tmux_window_id.clone(),
        )
    }

    pub(crate) fn observe_hook_ambiguity(
        &self,
        status: &Arc<super::agent_status::AgentStatusService>,
    ) {
        self.titles.observe_hook_ambiguity(status);
    }

    pub(crate) fn with_hook_ambiguity<T>(
        &self,
        pane: &str,
        ambiguous: bool,
        apply: impl FnOnce() -> T,
    ) -> Option<T> {
        self.titles.with_hook_ambiguity(pane, ambiguous, apply)
    }

    fn verify_title_generation(&self) -> bool {
        self.titles
            .verify_server_generation(None, || self.tmux_engine.server_generation())
    }

    pub fn list_terminal_titles(&self) -> Vec<TerminalTitleUpdate> {
        let verified = self.verify_title_generation();
        self.titles
            .list()
            .into_iter()
            .filter(|row| verified || row.tmux_window_id.is_none())
            .collect()
    }

    /// Panes whose dynamic title is a path or a non-agent command.
    /// The window is still open; the agent has exited back to a shell.
    pub fn shell_agent_pane_ids(&self, commands: &HashSet<String>) -> HashSet<String> {
        let mut ids = HashSet::new();
        if commands.is_empty() {
            return ids;
        }
        for title in self.titles.list() {
            let workspace_id = title.workspace_id.trim();
            let window_name = title.tmux_window_name.trim();
            if title.program_status.is_some()
                || self
                    .titles
                    .is_ambiguous(&format!("{workspace_id}:{window_name}"))
            {
                continue;
            }
            let Some(dynamic) = title.dynamic_title.as_deref() else {
                continue;
            };
            if workspace_id.is_empty() || window_name.is_empty() {
                continue;
            }
            if title_hub::dynamic_title_runs_agent(dynamic, commands) == Some(false) {
                ids.insert(format!("{workspace_id}:{window_name}"));
            }
        }
        ids
    }

    /// Stable pane ids (`{context}:{window}`) for tmux windows that still exist.
    /// `Ok(None)` means the inventory could not be trusted, so callers must not
    /// treat every terminal session as closed.
    pub async fn list_open_stable_pane_ids(&self) -> Result<Option<HashSet<String>>> {
        if self.tmux_engine.get_server_pid().is_none() {
            return Ok(None);
        }
        let listed = match self.tmux_engine.list_windows_all() {
            Ok(windows) => windows,
            Err(error) => {
                debug!("open terminal inventory skipped: {error}");
                return Ok(None);
            }
        };
        let Some(db) = self.db.as_ref() else {
            return Ok(None);
        };
        let mut by_session: HashMap<String, Vec<String>> = HashMap::new();
        for (session_name, window_name) in &listed {
            by_session
                .entry(session_name.clone())
                .or_default()
                .push(window_name.clone());
        }
        let projects = match ProjectRepo::new(db).list().await {
            Ok(projects) => projects,
            Err(error) => {
                debug!("open terminal inventory skipped: {error}");
                return Ok(None);
            }
        };
        let workspace_repo = WorkspaceRepo::new(db);
        let mut ids = HashSet::new();
        let mut matched = 0usize;
        for project in &projects {
            matched += absorb_session_windows(
                &mut ids,
                &by_session,
                &self.tmux_engine.get_session_name(&project.guid),
                &project.guid,
            );
            let workspaces = match workspace_repo.list_by_project(&project.guid).await {
                Ok(workspaces) => workspaces,
                Err(error) => {
                    debug!("open terminal inventory skipped: {error}");
                    return Ok(None);
                }
            };
            for workspace in &workspaces {
                for session_name in [
                    self.tmux_engine.get_session_name(&workspace.guid),
                    self.tmux_engine
                        .get_session_name_from_names(&project.name, &workspace.name),
                ] {
                    matched += absorb_session_windows(
                        &mut ids,
                        &by_session,
                        &session_name,
                        &workspace.guid,
                    );
                }
            }
        }
        if !listed.is_empty() && matched == 0 {
            debug!("open terminal inventory matched no workspace windows");
            return Ok(None);
        }
        Ok(Some(ids))
    }

    fn terminal_title_snapshot(
        &self,
        workspace: &str,
        window: &str,
        window_index: Option<u32>,
        window_id: Option<&str>,
    ) -> (Option<TerminalTitleUpdate>, u64) {
        self.titles
            .snapshot_for_target(workspace, window, window_index, None, window_id)
    }

    fn observe_terminal_output(
        &self,
        output_tx: mpsc::UnboundedSender<Vec<u8>>,
        identity: TitleIdentity,
        tmux_pane_id: Option<&str>,
    ) -> Result<mpsc::UnboundedSender<Vec<u8>>> {
        let simple_pty = tmux_pane_id.is_none();
        let stream_id = tmux_pane_id.unwrap_or(&identity.session_id).to_owned();
        let mut stream = self
            .titles
            .try_begin_stream(identity, &stream_id)
            .ok_or_else(|| {
                ServiceError::Processing(
                    "tmux server changed while observing terminal output".into(),
                )
            })?;
        let (bridged_tx, mut bridged_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(data) = bridged_rx.recv().await {
                stream.observe(&data);
                if output_tx.send(data).is_err() {
                    break;
                }
            }
            if simple_pty {
                stream.retire();
            }
        });
        Ok(bridged_tx)
    }

    pub fn set_agent_status_service(&self, service: Arc<super::agent_status::AgentStatusService>) {
        *self.agent_hooks.write().expect("agent_hooks lock") = Some(service);
    }

    pub(super) fn clear_agent_hooks_for_pane(&self, workspace_id: &str, terminal_name: &str) {
        if workspace_id.is_empty() || terminal_name.is_empty() {
            return;
        }
        let stable_pane_id = format!("{}:{}", workspace_id, terminal_name);
        if let Ok(guard) = self.agent_hooks.read() {
            if let Some(hooks) = guard.as_ref() {
                hooks.clear_sessions_for_stable_pane(&stable_pane_id);
            }
        }
        self.titles.forget(workspace_id, terminal_name);
    }

    /// Create terminal service with custom TmuxEngine
    pub fn with_tmux_engine(tmux_engine: Arc<TmuxEngine>) -> Self {
        Self::new_internal(Some(tmux_engine), None)
    }

    pub fn with_tmux_engine_and_db(
        tmux_engine: Arc<TmuxEngine>,
        db: Arc<DatabaseConnection>,
    ) -> Self {
        Self::new_internal(Some(tmux_engine), Some(db))
    }

    fn new_internal(
        tmux_engine: Option<Arc<TmuxEngine>>,
        db: Option<Arc<DatabaseConnection>>,
    ) -> Self {
        // Install shell shims for dynamic terminal titles
        let shims_dir = match core_engine::shims::ensure_installed() {
            Ok(dir) => Some(dir),
            Err(e) => {
                warn!(
                    "Failed to install shell shims (dynamic titles disabled): {}",
                    e
                );
                None
            }
        };

        let tmux_engine = tmux_engine.unwrap_or_else(|| Arc::new(TmuxEngine::new()));
        let titles = title_hub(&tmux_engine);
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            tmux_engine,
            default_cols: 120,
            default_rows: 30,
            creation_locks: Arc::new(Mutex::new(HashMap::new())),
            shims_dir,
            db,
            agent_hooks: std::sync::RwLock::new(None),
            mouse_mode_watches: Arc::new(MouseModeWatchRegistry::new(titles.clone())),
            run_log_tee: Arc::new(RunLogTee::new()),
            titles,
        }
    }

    /// Get the TmuxEngine reference
    pub fn tmux_engine(&self) -> Arc<TmuxEngine> {
        self.tmux_engine.clone()
    }

    /// Best-effort batched pane roots for resource attribution.
    ///
    /// Returns `None` when tmux is missing or the server cannot be queried so
    /// host snapshots can still succeed with `partial` attribution.
    pub fn list_pane_processes_best_effort(&self) -> Option<Vec<TmuxPaneProcess>> {
        match self.tmux_engine.list_pane_processes() {
            Ok(panes) => Some(panes),
            Err(error) => {
                debug!(%error, "tmux list_pane_processes unavailable");
                None
            }
        }
    }

    /// Get or create a lock for a specific tmux session
    /// This ensures only one session creation happens at a time per workspace
    /// Also performs cleanup of stale locks as a safety net (for error paths that skip release_creation_lock)
    async fn get_creation_lock(&self, tmux_session_name: &str) -> Arc<Mutex<()>> {
        let mut locks = self.creation_locks.lock().await;

        // Safety net cleanup: remove locks that are no longer in use (only HashMap holds a reference)
        // This handles cases where release_creation_lock was not called (e.g., early error return)
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);

        locks
            .entry(tmux_session_name.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Release the creation lock for a specific tmux session
    /// This removes the lock from the HashMap to free memory
    async fn release_creation_lock(&self, tmux_session_name: &str) {
        let mut locks = self.creation_locks.lock().await;
        // Only remove if no other thread is holding a reference to this lock
        if let Some(lock) = locks.get(tmux_session_name) {
            // strong_count == 1 means only HashMap holds it (our local clone was dropped)
            // But we need to check after dropping our reference, so we check for <= 2
            // (HashMap + possibly one active user who is about to release)
            if Arc::strong_count(lock) <= 2 {
                locks.remove(tmux_session_name);
                debug!(
                    "Cleaned up creation lock for tmux session: {}",
                    tmux_session_name
                );
            }
        }
    }

    /// Check if tmux is available
    pub fn is_tmux_available(&self) -> bool {
        TmuxEngine::check_installed()
    }

    /// Get tmux version info
    pub fn get_tmux_version(&self) -> Result<core_engine::TmuxVersion> {
        TmuxEngine::get_version().map_err(|e| ServiceError::Processing(e.to_string()))
    }

    async fn database_master(&self, workspace: &str) -> Option<String> {
        let db = self.db.as_ref()?;
        let host = workspace
            .split_once("::space::")
            .map_or(workspace, |(host, _)| host);
        let projects = ProjectRepo::new(db);
        let (project, name) =
            if let Some(workspace) = WorkspaceRepo::new(db).find_by_guid(host).await.ok()? {
                (
                    projects
                        .find_by_guid(&workspace.project_guid)
                        .await
                        .ok()??,
                    workspace.name,
                )
            } else {
                (projects.find_by_guid(host).await.ok()??, "Main".to_owned())
            };
        Some(
            self.tmux_engine
                .get_session_name_from_names(&project.name, &name),
        )
    }

    async fn workspace_master_names(
        &self,
        workspace_id: &str,
        standalone_names: Option<(&str, &str)>,
    ) -> Vec<String> {
        let canonical = if self.db.is_some() {
            self.database_master(workspace_id).await
        } else {
            // Only a standalone host has no repository-backed naming authority.
            standalone_names
                .map(|(project, name)| self.tmux_engine.get_session_name_from_names(project, name))
        };
        let mut names: Vec<_> = canonical.into_iter().collect();
        names.push(self.tmux_engine.get_session_name(workspace_id));
        names.dedup();
        names
    }

    /// Known master links for this workspace, including the older workspace-ID
    /// name and masters still serving a detached or active client.
    async fn workspace_tmux_masters(&self, workspace: &str) -> Vec<String> {
        let mut masters = self.workspace_master_names(workspace, None).await;
        masters.extend(self.mouse_mode_watches.observed_masters(workspace));
        masters.extend(
            self.sessions
                .lock()
                .await
                .values()
                .filter(|h| h.workspace_id == workspace)
                .filter_map(|h| h.tmux_session.clone()),
        );
        masters.sort();
        masters.dedup();
        masters
    }

    /// Resolve the stable master tmux session for a workspace.
    ///
    /// Prefer the canonical `{project.name}_{workspace.name}` form from the DB
    /// so transient frontend display names (or missing query params during early
    /// hydration) cannot create a second empty session and lose the live TUI
    /// agent that is still running in the real session.
    async fn resolve_tmux_session_name(
        &self,
        workspace_id: &str,
        project_name: Option<&str>,
        workspace_name: Option<&str>,
    ) -> String {
        let candidates = self
            .workspace_master_names(workspace_id, project_name.zip(workspace_name))
            .await;

        if let Ok(sessions) = self.tmux_engine.list_sessions() {
            for candidate in &candidates {
                if sessions.iter().any(|session| session.name == *candidate) {
                    if Some(candidate) != candidates.first() {
                        info!(
                            "Resolved workspace {} to existing tmux session {} (preferred candidate was {:?})",
                            workspace_id,
                            candidate,
                            candidates.first()
                        );
                    }
                    return candidate.clone();
                }
            }
        }

        candidates
            .into_iter()
            .next()
            .unwrap_or_else(|| self.tmux_engine.get_session_name(workspace_id))
    }

    /// Detect the best available tmux installation plan for the current API host.
    pub fn get_tmux_install_plan(&self) -> core_engine::TmuxInstallPlan {
        TmuxEngine::detect_install_plan()
    }

    /// Create a new terminal session with tmux persistence
    /// Returns a receiver for terminal output
    pub async fn create_session(
        &self,
        params: CreateSessionParams,
    ) -> Result<(mpsc::UnboundedReceiver<Vec<u8>>, Option<TmuxPaneSnapshot>)> {
        let CreateSessionParams {
            session_id,
            workspace_id,
            shell,
            cols,
            rows,
            project_name,
            workspace_name,
            window_name,
            cwd,
            terminal_kind,
            side_chat_id,
            source_pane_id,
            source_tmux_window_name,
            origin,
            run_guid,
            automation_guid,
            initial_input,
        } = params;
        let cols = cols.unwrap_or(self.default_cols);
        let rows = rows.unwrap_or(self.default_rows);

        if terminal_kind == TerminalKind::SideChat {
            let side_chat_id = side_chat_id.as_deref().ok_or_else(|| {
                ServiceError::Validation("side_chat_id is required for side chat terminals".into())
            })?;
            validate_side_chat_id(side_chat_id)?;
            if source_tmux_window_name
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                return Err(ServiceError::Validation(
                    "source_tmux_window_name is required for side chat terminals".into(),
                ));
            }
        }

        // Compute tmux session name (without creating it yet) so we can acquire lock first
        let tmux_session_name = self
            .resolve_tmux_session_name(
                &workspace_id,
                project_name.as_deref(),
                workspace_name.as_deref(),
            )
            .await;

        // Acquire per-workspace creation lock BEFORE creating session to prevent race conditions
        // This ensures only one session/window creation happens at a time per workspace
        let creation_lock = self.get_creation_lock(&tmux_session_name).await;
        let _guard = creation_lock.lock().await;

        // NOW check if session_id is already active in our service (while holding workspace lock)
        // If so, just attach to it. This handles duplicate mount calls (e.g. React Strict Mode)
        {
            let sessions = self.sessions.lock().await;
            if let Some(_handle) = sessions.get(&session_id) {
                info!(
                    "Session {} already active, reusing existing handle",
                    session_id
                );
                drop(sessions);
                // Use internal attach to avoid deadlock since we already hold the guard
                let res = match self
                    .attach_session_internal(
                        session_id.clone(),
                        workspace_id.clone(),
                        tmux_session_name.clone(),
                        None,
                        None,
                        window_name.clone(),
                        Some(cols),
                        Some(rows),
                        project_name.clone(),
                        workspace_name.clone(),
                        cwd.clone(),
                    )
                    .await
                {
                    Ok((rx, snapshot)) => Ok((rx, snapshot)),
                    Err(e) => Err(ServiceError::Processing(format!(
                        "Failed to attach to existing session {}: {}",
                        session_id, e
                    ))),
                };

                // Clean up lock from HashMap before returning
                self.release_creation_lock(&tmux_session_name).await;
                return res;
            }
        }

        info!(
            "Creating terminal session: {} for workspace: {} ({}x{})",
            session_id, workspace_id, cols, rows
        );

        debug!(
            "Acquired creation lock for tmux session: {}",
            tmux_session_name
        );

        // Build shell command with shim injection (for both session and window creation)
        let shell_command = self
            .shims_dir
            .as_ref()
            .and_then(|dir| core_engine::shims::build_shell_command(dir, shell.as_deref()));

        // Now create or get tmux session for this workspace (protected by lock)
        // Pass shell_command so the first window "1" also gets shim injection.
        // Pass ATMOS env vars so the default window "1" gets them too — otherwise
        // the "window already exists → attach" shortcut below would skip injection.
        let default_window_pane_id = format!("{}:1", workspace_id);
        // Always export side-chat identity keys (empty on normal panes) so agent
        // hook runners that require referenced env vars (notably Grok Build)
        // still execute Atmos status hooks.
        //
        // Disable Grok's Claude/Cursor *compat hooks* via process env only
        // (precedence: env > config.toml). Does not edit ~/.grok/config.toml, so
        // non-Atmos Grok still honors the user's global compat settings. Native
        // ~/.grok/hooks/* (including atmos-hooks) still load.
        let session_env_vars: Vec<(&str, &str)> = vec![
            ("ATMOS_MANAGED", "1"),
            ("ATMOS_CONTEXT_ID", &workspace_id),
            ("ATMOS_PANE_ID", &default_window_pane_id),
            ("ATMOS_TERMINAL_KIND", ""),
            ("ATMOS_SIDE_CHAT_ID", ""),
            ("ATMOS_SOURCE_PANE_ID", ""),
            ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
            ("GROK_CURSOR_HOOKS_ENABLED", "0"),
            // Codex hooks cell is reserved/inert today; set for forward-compat.
            ("GROK_CODEX_HOOKS_ENABLED", "0"),
        ];
        // Always open the already-resolved stable session name. Do not re-derive
        // from potentially display-name based frontend params.
        let tmux_session = self
            .tmux_engine
            .create_named_session(
                &tmux_session_name,
                cwd.as_deref(),
                shell_command.as_deref(),
                Some(&session_env_vars),
            )
            .map_err(|e| {
                ServiceError::Processing(format!("Failed to create tmux session: {}", e))
            })?;

        // Create a new tmux window for this terminal pane
        // If a window_name is provided and already exists in tmux, ATTACH to it instead of creating a new one
        // This prevents duplicate window creation during React Strict Mode double-mounts or page refreshes
        let existing_windows = self
            .tmux_engine
            .list_windows(&tmux_session)
            .unwrap_or_default();
        let existing_names: std::collections::HashSet<String> =
            existing_windows.iter().map(|w| w.name.clone()).collect();

        debug!(
            "Existing windows for session '{}': {:?}",
            tmux_session, existing_names
        );

        // Check if we should attach to an existing window instead of creating a new one
        if let Some(ref name) = window_name {
            if existing_names.contains(name) {
                // Window with this name already exists - attach to it instead of creating a duplicate
                info!(
                    "Window '{}' already exists in session '{}', attaching instead of creating",
                    name, tmux_session
                );

                // Use internal attach to avoid deadlock since we already hold the guard
                let result = self
                    .attach_session_internal(
                        session_id.clone(),
                        workspace_id.clone(),
                        tmux_session.clone(),
                        None,
                        None,
                        Some(name.clone()),
                        Some(cols),
                        Some(rows),
                        project_name.clone(),
                        workspace_name.clone(),
                        cwd.clone(),
                    )
                    .await;

                // Clean up lock from HashMap
                self.release_creation_lock(&tmux_session).await;

                return match result {
                    Ok((rx, snapshot)) => Ok((rx, snapshot)),
                    Err(e) => Err(ServiceError::Processing(format!(
                        "Failed to attach to existing window '{}': {}",
                        name, e
                    ))),
                };
            }
        }

        let final_window_name = if let Some(name) = window_name {
            // Window doesn't exist, use the provided name
            name
        } else {
            // Auto-increment: use next available number
            let mut num = existing_windows.len() + 1;
            while existing_names.contains(&num.to_string()) {
                num += 1;
            }
            num.to_string()
        };

        info!(
            "Assigning tmux window: {} for session: {}",
            final_window_name, session_id
        );

        // Use a stable pane ID based on workspace_id + window_name so that
        // ATMOS_PANE_ID remains consistent across page reloads / reconnects.
        // The frontend session_id is a per-connection UUID that changes on every
        // reconnect, making it useless as a stable hook key.
        let stable_pane_id = format!("{}:{}", workspace_id, final_window_name);
        let computed_source_pane_id = source_tmux_window_name
            .as_ref()
            .map(|name| format!("{}:{}", workspace_id, name));
        let source_pane_id_value = source_pane_id
            .as_deref()
            .or(computed_source_pane_id.as_deref());
        // Always export side-chat keys; empty on normal panes. Grok Build treats
        // bare `$VAR` in hook commands as required and skips the hook if unset.
        let terminal_kind_value = if terminal_kind == TerminalKind::SideChat {
            "side_chat"
        } else {
            ""
        };
        let side_chat_id_value = if terminal_kind == TerminalKind::SideChat {
            side_chat_id.as_deref().unwrap_or("")
        } else {
            ""
        };
        let source_pane_env_value = if terminal_kind == TerminalKind::SideChat {
            source_pane_id_value.unwrap_or("")
        } else {
            ""
        };
        let atmos_env_vars: Vec<(&str, &str)> = vec![
            ("ATMOS_MANAGED", "1"),
            ("ATMOS_CONTEXT_ID", &workspace_id),
            ("ATMOS_PANE_ID", &stable_pane_id),
            ("ATMOS_TERMINAL_KIND", terminal_kind_value),
            ("ATMOS_SIDE_CHAT_ID", side_chat_id_value),
            ("ATMOS_SOURCE_PANE_ID", source_pane_env_value),
            // Session-scoped only: suppress Grok foreign-vendor hook scan
            // without mutating ~/.grok/config.toml (see session_env_vars above).
            ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
            ("GROK_CURSOR_HOOKS_ENABLED", "0"),
            ("GROK_CODEX_HOOKS_ENABLED", "0"),
        ];
        let window_index = self
            .tmux_engine
            .create_window(
                &tmux_session,
                &final_window_name,
                cwd.as_deref(),
                shell_command.as_deref(),
                Some(&atmos_env_vars),
            )
            .map_err(|e| {
                ServiceError::Processing(format!("Failed to create tmux window: {}", e))
            })?;

        if terminal_kind == TerminalKind::SideChat || origin.as_deref() == Some("automation") {
            let metadata = TmuxWindowAtmosMetadata {
                terminal_kind: if terminal_kind == TerminalKind::SideChat {
                    Some("side_chat".to_string())
                } else {
                    None
                },
                side_chat_id: side_chat_id.clone(),
                context_id: Some(workspace_id.clone()),
                source_pane_id: source_pane_id_value.map(ToOwned::to_owned),
                source_tmux_window_name: source_tmux_window_name.clone(),
                origin: origin.clone(),
                run_guid: run_guid.clone(),
                automation_guid: automation_guid.clone(),
            };
            if let Err(error) =
                self.tmux_engine
                    .set_window_atmos_metadata(&tmux_session, window_index, &metadata)
            {
                warn!(
                    "Failed to set tmux metadata for {}:{}: {}",
                    tmux_session, window_index, error
                );
            }
        }

        // Now attach to this tmux window via tmux control mode.
        // We keep the guard until AFTER attach_to_tmux_window completes, which inserts into self.sessions
        // This ensures a subsequent request for the same session_id will see it in the map
        let result = self
            .attach_to_tmux_window(
                session_id.clone(),
                workspace_id,
                tmux_session.clone(),
                window_index,
                None,
                cols,
                rows,
                false,
                project_name,
                workspace_name,
                Some(final_window_name),
                cwd,
                terminal_kind,
                side_chat_id,
                source_pane_id_value.map(ToOwned::to_owned),
                source_tmux_window_name,
            )
            .await;
        let snapshot = match result.as_ref() {
            Ok((_, control_client_name)) => {
                self.capture_snapshot_after_attach(&session_id, control_client_name)
                    .await
            }
            Err(_) => None,
        };

        // Clean up lock from HashMap
        self.release_creation_lock(&tmux_session).await;

        if let Some(input) = initial_input.as_deref().filter(|value| !value.is_empty()) {
            if result.is_ok() {
                if let Err(error) = self.send_input(&session_id, input).await {
                    warn!("Failed to send initial terminal input: {error}");
                } else if let Err(error) = self.send_enter(&session_id).await {
                    warn!("Failed to send initial terminal enter: {error}");
                }
            }
        }

        result.map(|(rx, _)| (rx, snapshot))
    }

    /// Create a new simple terminal session (NO tmux persistence)
    /// Returns a receiver for terminal output
    pub async fn create_simple_session(
        &self,
        params: CreateSimpleSessionParams,
    ) -> Result<mpsc::UnboundedReceiver<Vec<u8>>> {
        let CreateSimpleSessionParams {
            session_id,
            workspace_id,
            shell,
            cols,
            rows,
            cwd,
            project_name,
            workspace_name,
            terminal_name,
        } = params;
        let cols = cols.unwrap_or(self.default_cols);
        let rows = rows.unwrap_or(self.default_rows);

        {
            let sessions = self.sessions.lock().await;
            if sessions.contains_key(&session_id) {
                return Err(ServiceError::Processing(format!(
                    "Session {} already active",
                    session_id
                )));
            }
        }

        info!(
            "Creating simple terminal session (no tmux): {} for workspace: {} ({}x{})",
            session_id, workspace_id, cols, rows
        );

        // Channel for sending commands to the PTY thread
        let (command_tx, command_rx) = mpsc::unbounded_channel::<SessionCommand>();

        // Channel for receiving PTY output
        let (raw_output_tx, output_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let output_tx = self.observe_terminal_output(
            raw_output_tx,
            TitleIdentity {
                workspace_id: workspace_id.clone(),
                tmux_window_name: terminal_name.clone().unwrap_or_default(),
                tmux_window_index: None,
                tmux_window_id: None,
                server_generation: None,
                session_id: session_id.clone(),
            },
            None,
        )?;
        let output_tx =
            self.maybe_bridge_run_log_output(output_tx, cwd.clone(), terminal_name.clone());

        // Channel for receiving initialization result
        let (init_tx, init_rx) = oneshot::channel::<Result<Option<u32>>>();

        let session_id_clone = session_id.clone();
        let cwd_for_handle = cwd.clone();
        let shims_dir = self.shims_dir.clone();

        // Spawn a dedicated thread for PTY operations
        thread::spawn(move || {
            run_simple_pty_session(
                session_id_clone,
                shell,
                cols,
                rows,
                cwd,
                shims_dir,
                command_rx,
                output_tx,
                init_tx,
            );
        });

        // Wait for initialization result
        match init_rx.await {
            Ok(Ok(simple_root_pid)) => {
                // Store session handle with metadata
                let handle = SessionHandle {
                    command_tx,
                    workspace_id: workspace_id.clone(),
                    tmux_session: None,
                    tmux_window_index: None,
                    tmux_window_id: None,
                    tmux_pane_id: None,
                    client_session: None,
                    session_type: SessionType::Simple,
                    project_name,
                    workspace_name,
                    terminal_name,
                    cwd: cwd_for_handle,
                    terminal_kind: TerminalKind::Standard,
                    side_chat_id: None,
                    source_pane_id: None,
                    source_tmux_window_name: None,
                    created_at: Instant::now(),
                    simple_root_pid,
                };

                self.sessions
                    .lock()
                    .await
                    .insert(session_id.clone(), handle);
                info!("Simple terminal session created: {}", session_id);
                Ok(output_rx)
            }
            Ok(Err(e)) => {
                error!("Failed to create simple terminal session: {}", e);
                Err(e)
            }
            Err(_) => {
                error!("PTY thread failed to respond");
                Err(ServiceError::Processing(
                    "PTY initialization failed".to_string(),
                ))
            }
        }
    }

    /// Attach to an existing tmux window (for reconnection)
    pub async fn attach_session(
        &self,
        params: AttachSessionParams,
    ) -> Result<(mpsc::UnboundedReceiver<Vec<u8>>, Option<TmuxPaneSnapshot>)> {
        let AttachSessionParams {
            session_id,
            workspace_id,
            tmux_window_index,
            tmux_window_name,
            tmux_window_id,
            cols,
            rows,
            project_name,
            workspace_name,
            cwd,
        } = params;
        let (tmux_session_name, tmux_window_index, tmux_window_name) =
            if let Some(id) = tmux_window_id.as_deref() {
                let (master, window) = self.resolve_workspace_window(&workspace_id, id).await?;
                (master, Some(window.index), Some(window.name))
            } else {
                (
                    self.resolve_tmux_session_name(
                        &workspace_id,
                        project_name.as_deref(),
                        workspace_name.as_deref(),
                    )
                    .await,
                    tmux_window_index,
                    tmux_window_name,
                )
            };

        // Acquire workspace lock to prevent race conditions during attachment
        let creation_lock = self.get_creation_lock(&tmux_session_name).await;
        let _guard = creation_lock.lock().await;

        let result = self
            .attach_session_internal(
                session_id,
                workspace_id,
                tmux_session_name.clone(),
                tmux_window_id,
                tmux_window_index,
                tmux_window_name,
                cols,
                rows,
                project_name,
                workspace_name,
                cwd,
            )
            .await;

        // Clean up lock from HashMap
        self.release_creation_lock(&tmux_session_name).await;

        result
    }

    /// A window ID is server-wide. Only accept links in this workspace's master sessions.
    async fn resolve_workspace_window(
        &self,
        workspace: &str,
        window_id: &str,
    ) -> Result<(String, core_engine::tmux::TmuxWindowInfo)> {
        let masters = self.workspace_tmux_masters(workspace).await;
        let links = self.tmux_engine.window_links(window_id)?;
        if links.is_empty() {
            return Err(ServiceError::NotFound(format!(
                "tmux window {window_id} is absent from this workspace"
            )));
        }
        links
            .into_iter()
            .find(|(owner, _)| masters.contains(owner))
            .ok_or_else(|| {
                ServiceError::NotFound("tmux window has no link in this workspace".into())
            })
    }

    /// Internal version of attach_session that doesn't acquire the workspace lock
    #[allow(clippy::too_many_arguments)]
    async fn attach_session_internal(
        &self,
        session_id: String,
        workspace_id: String,
        tmux_session: String,
        expected_window_id: Option<String>,
        tmux_window_index: Option<u32>,
        tmux_window_name: Option<String>,
        cols: Option<u16>,
        rows: Option<u16>,
        project_name: Option<String>,
        workspace_name: Option<String>,
        cwd: Option<String>,
    ) -> Result<(mpsc::UnboundedReceiver<Vec<u8>>, Option<TmuxPaneSnapshot>)> {
        let cols = cols.unwrap_or(self.default_cols);
        let rows = rows.unwrap_or(self.default_rows);

        self.tmux_engine.ensure_standard_config();

        // Save window name for metadata before it gets consumed
        let terminal_name = tmux_window_name.clone();

        // Determine the actual window index to attach to
        let final_window_index = if let Some(idx) = tmux_window_index {
            idx
        } else if let Some(name) = tmux_window_name {
            self.tmux_engine
                .find_window_index_by_name(&tmux_session, &name)?
                .ok_or_else(|| {
                    ServiceError::NotFound(format!("Tmux window with name '{}' not found", name))
                })?
        } else {
            return Err(ServiceError::Validation(
                "Neither tmux window index nor name provided for attachment".to_string(),
            ));
        };

        // Check if window exists
        if !self
            .tmux_engine
            .window_exists(&tmux_session, final_window_index)
            .map_err(|e| ServiceError::Processing(format!("Failed to check window: {}", e)))?
        {
            return Err(ServiceError::NotFound(format!(
                "Tmux window does not exist at index {}",
                final_window_index
            )));
        }

        // NOTE: We intentionally do NOT evict existing sessions for the same tmux window
        // here. Previously this was done to handle page-refresh races, but it also
        // wrongly kicks legitimate simultaneous clients (e.g. tunnel connector while local
        // browser is open). Since each connection now gets its own grouped session name
        // (per-connection session_id), there is no tmux-level conflict between clients.
        // Stale sessions from crashed/disconnected clients are cleaned up by:
        //   - close_session() when the WebSocket closes cleanly
        //   - cleanup_stale_client_sessions() on startup

        info!(
            "Attaching to existing tmux window: {}:{} for session {}",
            tmux_session, final_window_index, session_id
        );

        let (rx, control_client_name) = self
            .attach_to_tmux_window(
                session_id.clone(),
                workspace_id,
                tmux_session.clone(),
                final_window_index,
                expected_window_id,
                cols,
                rows,
                true,
                project_name,
                workspace_name,
                terminal_name,
                cwd,
                TerminalKind::Standard,
                None,
                None,
                None,
            )
            .await?;
        let snapshot = self
            .capture_snapshot_after_attach(&session_id, &control_client_name)
            .await;

        Ok((rx, snapshot))
    }

    /// Internal: Attach PTY to a tmux window
    #[allow(clippy::too_many_arguments)]
    async fn attach_to_tmux_window(
        &self,
        session_id: String,
        workspace_id: String,
        tmux_session: String,
        window_index: u32,
        expected_window_id: Option<String>,
        cols: u16,
        rows: u16,
        _is_attach: bool,
        // Metadata for terminal manager
        project_name: Option<String>,
        workspace_name: Option<String>,
        terminal_name: Option<String>,
        cwd: Option<String>,
        terminal_kind: TerminalKind,
        side_chat_id: Option<String>,
        source_pane_id: Option<String>,
        source_tmux_window_name: Option<String>,
    ) -> Result<(mpsc::UnboundedReceiver<Vec<u8>>, String)> {
        // Each WebSocket connection gets its own tmux client session, named after
        // the ephemeral session_id UUID assigned by the frontend.
        //
        // WHY per-connection (not per-window):
        // Using a window-stable name caused multiple simultaneous clients (e.g. local
        // browser + tunnel connector) to share the same grouped session. tmux only allows
        // one terminal attached to a session at a time, so the second attach would
        // detach the first, showing "[detached (from session ...)]" to the user.
        //
        // WHY link only the target window:
        // A grouped session contains every master window, so a control client for
        // one tab can still participate in tmux sizing decisions for other tabs.
        // Full-screen TUIs such as opencode are very sensitive to those geometry
        // changes. Link only the target master window into this client session so
        // each browser tab affects only the pane it is displaying.
        //
        // PTY cleanup: stale grouped sessions from disconnected clients are cleaned up
        // by evict_conflicting_tmux_window_sessions() on reconnect, and by
        // cleanup_stale_client_sessions() on startup (both key on atmos_client_ prefix).
        //
        // Format: atmos_client_{tmux_session}_w{window_index}_{session_id_prefix}
        //
        // {tmux_session} + _w{window_index} — human-readable context (which workspace/window).
        // {session_id_prefix}               — first 8 chars of UUID, unique per connection.
        let session_id_prefix = &session_id[..8.min(session_id.len())];
        let client_session_name = format!(
            "atmos_client_{}_w{}_{}",
            tmux_session.replace(':', "_"),
            window_index,
            session_id_prefix.replace('-', "_"),
        );

        let metadata = self.tmux_engine.run_tmux_pub(&[
            "display-message",
            "-p",
            "-t",
            &format!("={tmux_session}:{window_index}.0"),
            "#{pane_id}\t#{window_id}\t#{pid}:#{start_time}\t#{window_name}",
        ])?;
        let mut fields = metadata.splitn(4, '\t');
        let pane_id = fields.next().unwrap_or_default().to_owned();
        let window_id = fields.next().unwrap_or_default().to_owned();
        if pane_id.is_empty()
            || window_id.is_empty()
            || expected_window_id
                .as_ref()
                .is_some_and(|id| *id != window_id)
        {
            return Err(ServiceError::NotFound(
                "tmux window is no longer at this index".into(),
            ));
        }
        let generation = fields.next().unwrap_or_default();
        if !self
            .titles
            .verify_server_generation(Some(generation), || self.tmux_engine.server_generation())
        {
            return Err(ServiceError::Processing(
                "tmux server changed while attaching".into(),
            ));
        }
        let terminal_name = fields
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or(terminal_name);
        let identity = TitleIdentity {
            workspace_id: workspace_id.clone(),
            tmux_window_name: terminal_name.clone().unwrap_or_default(),
            tmux_window_index: Some(window_index),
            tmux_window_id: Some(window_id.clone()),
            server_generation: Some(generation.to_owned()),
            session_id: session_id.clone(),
        };
        let watches = self.mouse_mode_watches.clone();
        let engine = self.tmux_engine.clone();
        let watch_session = tmux_session.clone();
        let watch_pane = pane_id.clone();
        let watch_identity = identity.clone();
        let observing = tokio::task::spawn_blocking(move || {
            watches.ensure_for_pane(
                engine,
                &watch_session,
                window_index,
                watch_pane,
                watch_identity,
            )
        })
        .await
        .is_ok_and(|result| result.is_ok());
        let (control_cols, control_rows) = if is_usable_browser_size(cols, rows) {
            (cols, rows)
        } else {
            let (pane_cols, pane_rows) = self
                .tmux_engine
                .get_pane_size(&tmux_session, window_index)
                .map_err(|e| {
                    ServiceError::Processing(format!("Failed to get tmux pane size: {}", e))
                })?;
            (pane_cols.max(120), pane_rows.max(30))
        };

        // Create an isolated one-window client session for this control client.
        self.tmux_engine
            .create_window_client_session(
                &tmux_session,
                window_index,
                &client_session_name,
                control_cols,
                control_rows,
            )
            .map_err(|e| {
                ServiceError::Processing(format!("Failed to create tmux client session: {}", e))
            })?;

        // Read the physical window from the client's actual link. Refuse an
        // index that was recycled between selecting the pane and linking it.
        let linked = self.tmux_engine.run_tmux_pub(&[
            "display-message",
            "-p",
            "-t",
            &format!("={client_session_name}:0.0"),
            "#{pane_id}\t#{window_id}\t#{pid}:#{start_time}",
        ]);
        let window_id = match linked.as_deref().ok().and_then(|ids| {
            let mut ids = ids.split('\t');
            Some((ids.next()?, ids.next()?, ids.next()?))
        }) {
            Some((pane, window, server))
                if pane == pane_id && window == window_id && server == generation =>
            {
                window.to_owned()
            }
            Some((_, _, server)) if server != generation => {
                return Err(ServiceError::Processing(
                    "tmux server changed while linking terminal".into(),
                ));
            }
            _ => {
                let _ = self.tmux_engine.kill_session(&client_session_name);
                return Err(ServiceError::NotFound(format!(
                    "tmux pane {pane_id} is no longer linked"
                )));
            }
        };
        let cols_string = control_cols.to_string();
        let rows_string = control_rows.to_string();
        self.tmux_engine
            .run_tmux_pub(&[
                "resize-window",
                "-t",
                &window_id,
                "-x",
                &cols_string,
                "-y",
                &rows_string,
            ])
            .map_err(|e| {
                ServiceError::Processing(format!("Failed to pin tmux window size: {}", e))
            })?;
        let socket_path = self.tmux_engine.socket_file_path();

        // Channel for sending commands to the PTY thread
        let (command_tx, command_rx) = mpsc::unbounded_channel::<SessionCommand>();

        // Channel for receiving PTY output
        let (raw_output_tx, output_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        // APP-055: bridge live output into project-local run logs for run-* windows.
        let output_tx = if observing {
            raw_output_tx
        } else {
            warn!("Using attached terminal stream for metadata in {tmux_session}:{window_index}");
            self.observe_terminal_output(raw_output_tx, identity.clone(), Some(&pane_id))?
        };
        let output_tx =
            self.maybe_bridge_run_log_output(output_tx, cwd.clone(), terminal_name.clone());
        // Keep a clone so we can inject a synthetic title OSC after init
        let title_tx = output_tx.clone();

        // Channel for receiving initialization result
        let (init_tx, init_rx) = oneshot::channel::<Result<String>>();

        let session_id_clone = session_id.clone();
        let client_session_clone = client_session_name.clone();
        let pane_id_clone = pane_id.clone();
        let mouse_fallback = (!observing).then(|| self.tmux_engine.clone());

        // Spawn a dedicated thread for tmux control mode I/O.
        thread::spawn(move || {
            run_control_mode_tmux_session(
                session_id_clone,
                client_session_clone,
                pane_id_clone,
                mouse_fallback,
                socket_path,
                control_cols,
                control_rows,
                command_rx,
                output_tx,
                init_tx,
            );
        });

        // Wait for initialization result
        match init_rx.await {
            Ok(Ok(control_client_name)) => {
                // Inject synthetic OSC 9998 (reattach title only — not shell 9999).
                // Query tmux for the current pane state (command + cwd).
                self.inject_initial_title(&client_session_name, 0, &pane_id, &title_tx, &identity);

                // Store session handle with metadata
                let handle = SessionHandle {
                    command_tx,
                    workspace_id: workspace_id.clone(),
                    tmux_session: Some(tmux_session),
                    tmux_window_index: Some(window_index),
                    tmux_window_id: Some(window_id),
                    tmux_pane_id: Some(pane_id),
                    client_session: Some(client_session_name),
                    session_type: SessionType::Tmux,
                    project_name,
                    workspace_name,
                    terminal_name,
                    cwd,
                    terminal_kind,
                    side_chat_id,
                    source_pane_id,
                    source_tmux_window_name,
                    created_at: Instant::now(),
                    simple_root_pid: None,
                };

                self.sessions
                    .lock()
                    .await
                    .insert(session_id.clone(), handle);
                info!(
                    "Terminal session created/attached: {} (window index: {})",
                    session_id, window_index
                );
                Ok((output_rx, control_client_name))
            }
            Ok(Err(e)) => {
                error!("Failed to create terminal session: {}", e);
                Err(e)
            }
            Err(_) => {
                error!("PTY thread failed to respond");
                Err(ServiceError::Processing(
                    "PTY initialization failed".to_string(),
                ))
            }
        }
    }

    /// Inject a synthetic **OSC 9998** title so the frontend gets an immediate
    /// dynamic title on connect/reconnect without waiting for user interaction.
    ///
    /// Uses OSC **9998** (not the shell shim's 9999). The web client treats 9998
    /// as title-only and never clears DEC mouse modes. Sharing 9999 with the
    /// shell shim caused reattach races: snapshot restored TUI mouse, then a
    /// synthetic CMD_END wiped it and left 100% local xterm scrollback (APP-054).
    ///
    /// Queries tmux for the pane's current foreground command and working directory,
    /// then decides whether to send CMD_START (program running) or CMD_END (shell idle).
    fn inject_initial_title(
        &self,
        tmux_session: &str,
        window_index: u32,
        pane_id: &str,
        output_tx: &mpsc::UnboundedSender<Vec<u8>>,
        identity: &TitleIdentity,
    ) {
        let current_cmd = match self
            .tmux_engine
            .get_pane_current_command(tmux_session, window_index)
        {
            Ok(cmd) => cmd,
            Err(e) => {
                debug!("Could not query pane command for initial title: {}", e);
                return;
            }
        };

        // OSC 9998 = reattach synthetic title (must not share 9999 with shell shim).
        let running = !core_engine::is_shell_command(&current_cmd);
        let fallback = if running {
            current_cmd
        } else {
            // Shell is idle at prompt — show the current working directory
            match self
                .tmux_engine
                .get_pane_current_path(tmux_session, window_index)
            {
                Ok(path) if !path.is_empty() => path,
                _ => return, // Can't determine path, skip
            }
        };
        let Some(osc) = self
            .titles
            .reattach_title(identity, pane_id, running, &fallback)
        else {
            return;
        };
        if let Err(e) = output_tx.send(osc) {
            debug!("Failed to inject initial title OSC: {}", e);
        } else {
            debug!(
                "Injected reattach title OSC 9998 for {}:{}",
                tmux_session, window_index
            );
        }
    }

    async fn capture_snapshot_after_attach(
        &self,
        session_id: &str,
        control_client_name: &str,
    ) -> Option<TmuxPaneSnapshot> {
        let client_session = self
            .sessions
            .lock()
            .await
            .get(session_id)?
            .client_session
            .clone()?;
        // A client only links its own physical window at index zero, even after the master slot is recycled.
        let tmux_session = client_session.as_str();
        let window_index = 0;
        if self
            .tmux_engine
            .is_pane_alternate_screen(tmux_session, window_index)
            .unwrap_or(false)
        {
            // Full-screen TUIs often redraw shortly after SIGWINCH from the
            // control client resize. Give that redraw one frame before taking
            // the hydration snapshot, otherwise reconnect can replay a
            // half-updated popup/menu.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        match self.tmux_engine.capture_pane_snapshot_with_marker(
            tmux_session,
            window_index,
            Some(10000),
            control_client_name,
            HYDRATION_COMPLETE_MESSAGE,
        ) {
            Ok(snapshot) => return Some(snapshot),
            Err(error) => warn!(
                "Failed to capture ordered terminal hydration snapshot for {}: {}",
                session_id, error
            ),
        }

        // Degraded fallback: never leave the terminal output gate closed if the
        // control client disappeared while attaching.
        let snapshot = self
            .tmux_engine
            .capture_pane_snapshot(tmux_session, window_index, Some(10000))
            .ok();
        self.release_hydration_output(session_id).await;
        snapshot
    }

    async fn release_hydration_output(&self, session_id: &str) {
        let command_tx = self
            .sessions
            .lock()
            .await
            .get(session_id)
            .map(|handle| handle.command_tx.clone());
        if let Some(command_tx) = command_tx {
            if command_tx.send(SessionCommand::HydrationComplete).is_err() {
                debug!(
                    "Failed to release terminal hydration output gate for {}",
                    session_id
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_terminal_service_creation() {
        let service = TerminalService::new();
        assert_eq!(service.session_count().await, 0);
    }

    #[tokio::test]
    async fn test_session_list_empty() {
        let service = TerminalService::new();
        assert!(service.list_sessions().await.is_empty());
        assert!(service.list_resource_roots().await.is_empty());
    }

    #[test]
    fn test_tmux_check() {
        let service = TerminalService::new();
        let available = service.is_tmux_available();
        println!("tmux available: {}", available);
    }

    #[tokio::test]
    async fn resolve_tmux_session_name_prefers_existing_named_session() {
        let service = TerminalService::new();
        // Without DB/live sessions this falls back to the provided names.
        let resolved = service
            .resolve_tmux_session_name("ws-guid", Some("Atmos"), Some("Main"))
            .await;
        assert_eq!(
            resolved,
            service
                .tmux_engine
                .get_session_name_from_names("Atmos", "Main")
        );
    }

    #[tokio::test]
    async fn resolve_tmux_session_name_falls_back_to_workspace_id() {
        let service = TerminalService::new();
        let resolved = service
            .resolve_tmux_session_name("13c75c87-516a-40ab-b7b8-bda46c0e3e3e", None, None)
            .await;
        assert_eq!(
            resolved,
            service
                .tmux_engine
                .get_session_name("13c75c87-516a-40ab-b7b8-bda46c0e3e3e")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn simple_pty_captures_nonzero_root_pid_without_session_detail_leak() {
        let shell = ["/bin/sh", "/usr/bin/sh"]
            .into_iter()
            .find(|path| std::path::Path::new(path).exists())
            .expect("safe unix shell");
        let service = TerminalService::new();
        let session_id = "s4-simple-pty";
        let _output = service
            .create_simple_session(CreateSimpleSessionParams {
                session_id: session_id.to_string(),
                workspace_id: "ws-s4".to_string(),
                shell: Some(shell.to_string()),
                cols: Some(80),
                rows: Some(24),
                cwd: None,
                project_name: None,
                workspace_name: None,
                terminal_name: Some("s4".to_string()),
            })
            .await
            .expect("create simple session");

        let roots = service.list_resource_roots().await;
        let root = roots
            .iter()
            .find(|root| root.session_id == session_id)
            .expect("resource root");
        let pid = root.simple_root_pid.expect("simple root pid");
        assert!(pid > 0, "simple_root_pid must be captured");

        let details = service.list_session_details().await;
        let detail = details
            .iter()
            .find(|detail| detail.session_id == session_id)
            .expect("session detail");
        let json = serde_json::to_string(detail).expect("session detail serializes");
        assert!(
            !json.contains(&pid.to_string()),
            "SessionDetail must not expose the simple PTY pid: {json}"
        );
        assert!(
            !json.to_ascii_lowercase().contains("pid"),
            "SessionDetail JSON must not grow a pid field: {json}"
        );

        service.close_session(session_id).await.expect("close");
        assert!(!service.session_exists(session_id).await);
        assert_eq!(service.session_count().await, 0);
        assert!(service.list_resource_roots().await.is_empty());
    }
}
