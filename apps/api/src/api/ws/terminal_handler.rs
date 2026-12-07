//! Terminal WebSocket handler for PTY communication with tmux persistence
//!
//! This handler manages WebSocket connections for terminal sessions,
//! bridging the frontend xterm.js with backend tmux-backed PTY.
//!
//! Key features:
//! - Create new terminal sessions (creates tmux window)
//! - Attach to existing sessions (reconnect to tmux window)
//! - Close sessions without destroying (detach, keeps tmux window)
//! - Destroy sessions completely (kills tmux window)

use axum::{
    extract::{
        ws::{Message, WebSocket},
        Path, State, WebSocketUpgrade,
    },
    response::Response,
};
use core_engine::GitEngine;
use core_service::{
    AttachSessionParams, CreateSessionParams, CreateSimpleSessionParams, TerminalKind,
    TerminalResponse, TerminalService,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::app_state::AppState;

/// Terminal query parameters
#[derive(Debug, Deserialize)]
pub struct TerminalWsQuery {
    pub workspace_id: Option<String>,
    pub shell: Option<String>,
    /// Optional: tmux window index for reconnection (numeric)
    pub tmux_window: Option<u32>,
    /// Optional: tmux window name for reconnection (string, will be parsed to u32)
    pub tmux_window_name: Option<String>,
    pub tmux_window_id: Option<String>,
    /// If true, attach to existing session instead of creating new
    pub attach: Option<bool>,
    /// Optional: project name for human-readable session naming
    pub project_name: Option<String>,
    /// Optional: workspace name for human-readable session naming
    pub workspace_name: Option<String>,
    /// Optional: terminal/window name (e.g., "Claude", "Codex", or auto-incremented number)
    pub terminal_name: Option<String>,
    /// Optional: mode (e.g., "shell" to skip tmux persistence)
    pub mode: Option<String>,
    /// Optional: working directory
    pub cwd: Option<String>,
    /// Optional: initial terminal columns (from frontend fitAddon)
    pub cols: Option<u16>,
    /// Optional: initial terminal rows (from frontend fitAddon)
    pub rows: Option<u16>,
    /// Optional: terminal kind, e.g. side_chat for APP-030 side terminals
    pub terminal_kind: Option<TerminalKind>,
    /// Optional: stable side chat id for side_chat terminals
    pub side_chat_id: Option<String>,
    /// Optional: stable source pane id for side_chat terminals
    pub source_pane_id: Option<String>,
    /// Optional: source tmux window name for side_chat terminals
    pub source_tmux_window_name: Option<String>,
}

/// Terminal message from client
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)]
enum ClientTerminalMessage {
    TerminalCreate {
        #[allow(dead_code)]
        workspace_id: String,
        #[allow(dead_code)]
        shell: Option<String>,
    },
    TerminalAttach {
        workspace_id: String,
        tmux_window: u32,
    },
    TerminalInput {
        data: String,
    },
    TerminalEnter {
        #[allow(dead_code)]
        session_id: Option<String>,
    },
    TerminalReport {
        data: String,
    },
    TerminalResize {
        cols: u16,
        rows: u16,
    },
    TerminalClose,
    TerminalDestroy,
}

/// All session-level configuration extracted from query parameters.
pub struct TerminalSessionConfig {
    pub session_id: String,
    pub workspace_id: String,
    pub shell: Option<String>,
    pub tmux_window: Option<u32>,
    pub tmux_window_name: Option<String>,
    pub tmux_window_id: Option<String>,
    pub attach_requested: bool,
    pub project_name: Option<String>,
    pub workspace_name: Option<String>,
    pub terminal_name: Option<String>,
    pub mode: Option<String>,
    pub cwd: Option<String>,
    pub initial_cols: Option<u16>,
    pub initial_rows: Option<u16>,
    pub terminal_kind: TerminalKind,
    pub side_chat_id: Option<String>,
    pub source_pane_id: Option<String>,
    pub source_tmux_window_name: Option<String>,
}

/// Terminal WebSocket upgrade handler
pub async fn terminal_ws_handler(
    Path(session_id): Path<String>,
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<TerminalWsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let workspace_id = query
        .workspace_id
        .clone()
        .unwrap_or_else(|| "default".to_string());

    let attach = query.attach.unwrap_or(false)
        || query.tmux_window.is_some()
        || query.tmux_window_name.is_some()
        || query.tmux_window_id.is_some();

    info!(
        "Terminal WebSocket upgrade request for session: {} (workspace: {}, attach: {}, tmux_window: {:?}, cwd: {:?})",
        session_id, workspace_id, attach, query.tmux_window, query.cwd
    );

    let config = TerminalSessionConfig {
        session_id,
        workspace_id,
        shell: query.shell,
        tmux_window: query.tmux_window,
        tmux_window_name: query.tmux_window_name,
        tmux_window_id: query.tmux_window_id,
        attach_requested: attach,
        project_name: query.project_name,
        workspace_name: query.workspace_name,
        terminal_name: query.terminal_name,
        mode: query.mode,
        cwd: query.cwd,
        initial_cols: query.cols,
        initial_rows: query.rows,
        terminal_kind: query.terminal_kind.unwrap_or_default(),
        side_chat_id: query.side_chat_id,
        source_pane_id: query.source_pane_id,
        source_tmux_window_name: query.source_tmux_window_name,
    };

    ws.on_upgrade(move |socket| handle_terminal_socket(socket, config, state))
}

/// Handle the terminal WebSocket connection
async fn handle_terminal_socket(socket: WebSocket, config: TerminalSessionConfig, state: AppState) {
    let (mut ws_sender, mut ws_receiver) = socket.split();

    let TerminalSessionConfig {
        session_id,
        workspace_id,
        shell,
        tmux_window,
        tmux_window_name,
        tmux_window_id,
        attach_requested,
        project_name,
        workspace_name,
        terminal_name,
        mode,
        cwd,
        initial_cols,
        initial_rows,
        terminal_kind,
        side_chat_id,
        source_pane_id,
        source_tmux_window_name,
    } = config;

    let mut actually_attached = false;

    info!(
        "Terminal WebSocket connected for session: {} (workspace: {})",
        session_id, workspace_id
    );

    let terminal_service = state.terminal_service.clone();
    let requested_tmux_window_name = tmux_window_name.clone();

    let cwd = if let Some(path) = cwd {
        Some(path)
    } else if let Some(ref ws) = workspace_name {
        let git_engine = GitEngine::new();
        match git_engine.get_worktree_path(ws) {
            Ok(path) => {
                let exists = path.exists();
                info!("Worktree path for {}: {:?}, exists: {}", ws, path, exists);
                if exists {
                    Some(path.to_string_lossy().to_string())
                } else {
                    None
                }
            }
            Err(e) => {
                warn!("Failed to get worktree path for {}: {}", ws, e);
                None
            }
        }
    } else {
        info!("No cwd or workspace_name provided, using default cwd");
        None
    };

    info!("Terminal session cwd: {:?}", cwd);

    let (output_rx, snapshot) = if mode.as_deref() == Some("shell") {
        match terminal_service
            .create_simple_session(CreateSimpleSessionParams {
                session_id: session_id.clone(),
                workspace_id: workspace_id.clone(),
                shell,
                cols: initial_cols,
                rows: initial_rows,
                cwd: cwd.clone(),
                project_name: project_name.clone(),
                workspace_name: workspace_name.clone(),
                terminal_name: terminal_name.clone(),
            })
            .await
        {
            Ok(rx) => (rx, None),
            Err(e) => {
                error!("Failed to create simple terminal session: {}", e);
                let error_response = TerminalResponse::TerminalError {
                    session_id: Some(session_id),
                    error: e.to_string(),
                };
                let _ = ws_sender
                    .send(Message::Text(
                        serde_json::to_string(&error_response).unwrap().into(),
                    ))
                    .await;
                return;
            }
        }
    } else if attach_requested
        && (tmux_window.is_some() || tmux_window_name.is_some() || tmux_window_id.is_some())
    {
        // Retry attach a couple times before failing. After app restart, tmux /
        // session resolution can briefly lag; silent create would orphan a live
        // TUI agent, but hard-failing on the first attempt is also too brittle.
        const ATTACH_MAX_ATTEMPTS: u8 = 3;
        let mut last_error = None;
        let mut attached_result = None;
        for attempt in 1..=ATTACH_MAX_ATTEMPTS {
            match terminal_service
                .attach_session(AttachSessionParams {
                    session_id: session_id.clone(),
                    workspace_id: workspace_id.clone(),
                    tmux_window_index: tmux_window,
                    tmux_window_name: tmux_window_name.clone(),
                    tmux_window_id: tmux_window_id.clone(),
                    cols: initial_cols,
                    rows: initial_rows,
                    project_name: project_name.clone(),
                    workspace_name: workspace_name.clone(),
                    cwd: cwd.clone(),
                })
                .await
            {
                Ok((rx, snapshot)) => {
                    if attempt > 1 {
                        info!(
                            "Attached terminal session {} on attempt {}/{}",
                            session_id, attempt, ATTACH_MAX_ATTEMPTS
                        );
                    }
                    attached_result = Some((rx, snapshot));
                    break;
                }
                Err(e) => {
                    warn!(
                        "Attach attempt {}/{} failed for session {} window {:?}/{:?}: {}",
                        attempt,
                        ATTACH_MAX_ATTEMPTS,
                        session_id,
                        tmux_window,
                        requested_tmux_window_name,
                        e
                    );
                    last_error = Some(e);
                    if attempt < ATTACH_MAX_ATTEMPTS {
                        tokio::time::sleep(std::time::Duration::from_millis(150 * attempt as u64))
                            .await;
                    }
                }
            }
        }

        match attached_result {
            Some((rx, snapshot)) => {
                actually_attached = true;
                (rx, snapshot)
            }
            None => {
                let e = last_error
                    .map(|err| err.to_string())
                    .unwrap_or_else(|| "unknown attach failure".to_string());
                error!(
                    "Failed to attach terminal session {} to window {:?}/{:?} after {} attempts: {}",
                    session_id,
                    tmux_window,
                    requested_tmux_window_name,
                    ATTACH_MAX_ATTEMPTS,
                    e
                );
                let error_response = TerminalResponse::TerminalError {
                    session_id: Some(session_id),
                    error: format!(
                        "Failed to attach existing terminal session after {} attempts: {}",
                        ATTACH_MAX_ATTEMPTS, e
                    ),
                };
                let _ = ws_sender
                    .send(Message::Text(
                        serde_json::to_string(&error_response).unwrap().into(),
                    ))
                    .await;
                return;
            }
        }
    } else {
        match terminal_service
            .create_session(CreateSessionParams {
                session_id: session_id.clone(),
                workspace_id: workspace_id.clone(),
                shell,
                cols: initial_cols,
                rows: initial_rows,
                project_name,
                workspace_name,
                window_name: terminal_name,
                cwd,
                terminal_kind,
                side_chat_id,
                source_pane_id,
                source_tmux_window_name,
                origin: None,
                run_guid: None,
                automation_guid: None,
                initial_input: None,
            })
            .await
        {
            Ok((rx, snapshot)) => (rx, snapshot),
            Err(e) => {
                error!("Failed to create terminal session: {}", e);
                let error_response = TerminalResponse::TerminalError {
                    session_id: Some(session_id),
                    error: e.to_string(),
                };
                let _ = ws_sender
                    .send(Message::Text(
                        serde_json::to_string(&error_response).unwrap().into(),
                    ))
                    .await;
                return;
            }
        }
    };

    // Send appropriate response based on whether we actually attached or created
    let (program_status, revision, tmux_window_id) = terminal_service
        .program_status_for_session(&session_id)
        .await;
    if actually_attached {
        let attached_response = TerminalResponse::TerminalAttached {
            program_status,
            revision,
            tmux_window_id,
            session_id: session_id.clone(),
            workspace_id: workspace_id.clone(),
            snapshot: snapshot.clone(),
        };
        if let Ok(json) = serde_json::to_string(&attached_response) {
            let _ = ws_sender.send(Message::Text(json.into())).await;
        }
    } else {
        let created_response = TerminalResponse::TerminalCreated {
            program_status,
            revision,
            tmux_window_id,
            session_id: session_id.clone(),
            workspace_id: workspace_id.clone(),
            snapshot: snapshot.clone(),
        };
        if let Ok(json) = serde_json::to_string(&created_response) {
            let _ = ws_sender.send(Message::Text(json.into())).await;
        }
    }

    // Create channel for WebSocket outgoing messages.
    let (ws_tx, mut ws_rx) = mpsc::unbounded_channel::<Message>();

    // Task: Forward terminal output to WebSocket as binary frames. Terminal
    // streams are byte protocols, not UTF-8 text; forcing them through JSON
    // can drop 8-bit control bytes used by full-screen TUIs.
    let session_id_output = session_id.clone();
    let ws_tx_clone = ws_tx.clone();
    let output_task = tokio::spawn(async move {
        let mut output_rx = output_rx;
        while let Some(data) = output_rx.recv().await {
            if data.is_empty() {
                continue;
            }

            if ws_tx_clone.send(Message::Binary(data.into())).is_err() {
                debug!(
                    "WebSocket channel closed for session: {}",
                    session_id_output
                );
                break;
            }
        }
    });

    // Task: Send messages from channel to WebSocket
    let session_id_send = session_id.clone();
    let send_task = tokio::spawn(async move {
        while let Some(msg) = ws_rx.recv().await {
            if ws_sender.send(msg).await.is_err() {
                warn!(
                    "Failed to send to WebSocket for session: {}",
                    session_id_send
                );
                break;
            }
        }
    });

    // Track if user requested destroy
    let destroy_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let destroy_requested_clone = destroy_requested.clone();

    // Main loop: Handle incoming WebSocket messages
    let terminal_service_clone = terminal_service.clone();
    let session_id_recv = session_id.clone();
    let workspace_id_recv = workspace_id.clone();
    while let Some(result) = ws_receiver.next().await {
        match result {
            Ok(msg) => {
                let should_continue = handle_terminal_message(
                    msg,
                    &session_id_recv,
                    &workspace_id_recv,
                    &terminal_service_clone,
                    &ws_tx,
                    &destroy_requested_clone,
                )
                .await;
                if !should_continue {
                    break;
                }
            }
            Err(e) => {
                error!("WebSocket error for session {}: {}", session_id_recv, e);
                break;
            }
        }
    }

    // Cleanup
    output_task.abort();
    send_task.abort();

    // Close the terminal session (detach only - keeps tmux window)
    // If destroy was requested, the handler already called destroy_session
    let destroy_req = destroy_requested.load(std::sync::atomic::Ordering::SeqCst);
    if !destroy_req {
        if let Err(e) = terminal_service.close_session(&session_id).await {
            // Don't warn if session doesn't exist (may have been destroyed)
            debug!("Note: closing terminal session {}: {}", session_id, e);
        }
    }
    info!("Terminal WebSocket closed for session: {}", session_id);
}

/// Handle incoming terminal WebSocket message
async fn handle_terminal_message(
    msg: Message,
    session_id: &str,
    workspace_id: &str,
    terminal_service: &Arc<TerminalService>,
    ws_tx: &mpsc::UnboundedSender<Message>,
    destroy_requested: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> bool {
    match msg {
        Message::Text(text) => {
            let text_str: &str = text.as_ref();

            // Try to parse as JSON message
            if let Ok(terminal_msg) = serde_json::from_str::<ClientTerminalMessage>(text_str) {
                match terminal_msg {
                    ClientTerminalMessage::TerminalCreate { .. } => {
                        // Session already created on connect, just confirm
                        let (program_status, revision, tmux_window_id) = terminal_service
                            .program_status_for_session(session_id)
                            .await;
                        let created_response = TerminalResponse::TerminalCreated {
                            program_status,
                            revision,
                            tmux_window_id,
                            session_id: session_id.to_string(),
                            workspace_id: workspace_id.to_string(),
                            snapshot: None,
                        };
                        if let Ok(json) = serde_json::to_string(&created_response) {
                            let _ = ws_tx.send(Message::Text(json.into()));
                        }
                    }
                    ClientTerminalMessage::TerminalAttach {
                        workspace_id: ws_id,
                        tmux_window,
                    } => {
                        // For mid-session attach requests (rare case)
                        // The primary attach flow is through query params on connect
                        debug!(
                            "Mid-session attach request for workspace {} window {}",
                            ws_id, tmux_window
                        );
                        // Just confirm the current session
                        let (program_status, revision, tmux_window_id) = terminal_service
                            .program_status_for_session(session_id)
                            .await;
                        let attached_response = TerminalResponse::TerminalAttached {
                            program_status,
                            revision,
                            tmux_window_id,
                            session_id: session_id.to_string(),
                            workspace_id: ws_id,
                            snapshot: None,
                        };
                        if let Ok(json) = serde_json::to_string(&attached_response) {
                            let _ = ws_tx.send(Message::Text(json.into()));
                        }
                    }
                    ClientTerminalMessage::TerminalInput { data } => {
                        if let Err(e) = terminal_service.send_input(session_id, &data).await {
                            error!("Failed to send input to session {}: {}", session_id, e);
                            let error_response = TerminalResponse::TerminalError {
                                session_id: Some(session_id.to_string()),
                                error: e.to_string(),
                            };
                            if let Ok(json) = serde_json::to_string(&error_response) {
                                let _ = ws_tx.send(Message::Text(json.into()));
                            }
                        }
                    }
                    ClientTerminalMessage::TerminalEnter { .. } => {
                        if let Err(e) = terminal_service.send_enter(session_id).await {
                            error!("Failed to send Enter to session {}: {}", session_id, e);
                            let error_response = TerminalResponse::TerminalError {
                                session_id: Some(session_id.to_string()),
                                error: e.to_string(),
                            };
                            if let Ok(json) = serde_json::to_string(&error_response) {
                                let _ = ws_tx.send(Message::Text(json.into()));
                            }
                        }
                    }
                    ClientTerminalMessage::TerminalReport { data } => {
                        if let Err(e) = terminal_service
                            .send_terminal_report(session_id, &data)
                            .await
                        {
                            error!(
                                "Failed to send terminal report to session {}: {}",
                                session_id, e
                            );
                            let error_response = TerminalResponse::TerminalError {
                                session_id: Some(session_id.to_string()),
                                error: e.to_string(),
                            };
                            if let Ok(json) = serde_json::to_string(&error_response) {
                                let _ = ws_tx.send(Message::Text(json.into()));
                            }
                        }
                    }
                    ClientTerminalMessage::TerminalResize { cols, rows } => {
                        if let Err(e) = terminal_service.resize(session_id, cols, rows).await {
                            error!("Failed to resize session {}: {}", session_id, e);
                        }
                    }
                    ClientTerminalMessage::TerminalClose => {
                        // Client requested close (detach only)
                        let close_response = TerminalResponse::TerminalClosed {
                            session_id: session_id.to_string(),
                        };
                        if let Ok(json) = serde_json::to_string(&close_response) {
                            let _ = ws_tx.send(Message::Text(json.into()));
                        }
                        return false;
                    }
                    ClientTerminalMessage::TerminalDestroy => {
                        // Client requested destroy (kill tmux window)
                        destroy_requested.store(true, std::sync::atomic::Ordering::SeqCst);
                        if let Err(e) = terminal_service.destroy_session(session_id).await {
                            warn!("Failed to destroy session {}: {}", session_id, e);
                        }
                        let destroy_response = TerminalResponse::TerminalDestroyed {
                            session_id: session_id.to_string(),
                        };
                        if let Ok(json) = serde_json::to_string(&destroy_response) {
                            let _ = ws_tx.send(Message::Text(json.into()));
                        }
                        return false;
                    }
                }
            } else {
                // Treat as raw terminal input if not valid JSON
                if let Err(e) = terminal_service.send_input(session_id, text_str).await {
                    error!("Failed to send raw input to session {}: {}", session_id, e);
                }
            }
            true
        }
        Message::Binary(data) => {
            // Handle binary data as raw terminal input
            let text = String::from_utf8_lossy(&data);
            if let Err(e) = terminal_service.send_input(session_id, &text).await {
                error!(
                    "Failed to send binary input to session {}: {}",
                    session_id, e
                );
            }
            true
        }
        Message::Ping(_) => {
            debug!("Received ping from session: {}", session_id);
            true
        }
        Message::Pong(_) => {
            debug!("Received pong from session: {}", session_id);
            true
        }
        Message::Close(_) => {
            info!("Received close frame for session: {}", session_id);
            false
        }
    }
}
