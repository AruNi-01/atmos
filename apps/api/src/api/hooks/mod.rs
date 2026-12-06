use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use std::time::Duration;

use core_service::service::agent_hooks::{
    antigravity_hook_passthrough, prepare_gemini_hook, terminal_hook_context, AtmosContext,
};
use core_service::{hook_permission_response, AgentToolType, HookPermissionOpen};
use serde_json::Value;
use tokio::time::timeout;

use crate::app_state::AppState;

fn extract_atmos_context(headers: &HeaderMap) -> AtmosContext {
    let ctx = AtmosContext {
        context_id: headers
            .get("x-atmos-context")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(String::from),
        pane_id: headers
            .get("x-atmos-pane")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(String::from),
        terminal_kind: headers
            .get("x-atmos-terminal-kind")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(String::from),
        side_chat_id: headers
            .get("x-atmos-side-chat-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(String::from),
        source_pane_id: headers
            .get("x-atmos-source-pane")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(String::from),
        hook_version: headers
            .get("x-atmos-hook-version")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u32>().ok()),
        ..AtmosContext::default()
    };
    terminal_hook_context(ctx)
}

/// Some vendor lifecycle payloads omit the event discriminator. Keep their
/// session metadata and recover only the missing event from the installed hook.
fn with_hook_event(mut payload: Value, headers: &HeaderMap) -> Value {
    if let Some(object) = payload.as_object_mut() {
        let has_event = object
            .get("hook_event_name")
            .and_then(Value::as_str)
            .is_some_and(|event| !event.trim().is_empty());
        if !has_event {
            if let Some(event) = headers
                .get("x-atmos-hook-event")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|event| !event.is_empty())
            {
                object.insert("hook_event_name".into(), Value::String(event.into()));
            }
        }
    }
    payload
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/claude-code", post(handle_claude_code_hook))
        .route("/codex", post(handle_codex_hook))
        .route("/cursor", post(handle_cursor_hook))
        .route("/gemini", post(handle_gemini_hook))
        .route("/antigravity", post(handle_antigravity_hook))
        .route("/factory-droid", post(handle_factory_droid_hook))
        .route("/kiro", post(handle_kiro_hook))
        .route("/devin", post(handle_devin_hook))
        .route("/kilo", post(handle_kilo_hook))
        .route("/opencode", post(handle_opencode_hook))
        .route("/ampcode", post(handle_ampcode_hook))
        .route("/pi", post(handle_pi_hook))
        .route("/hermes", post(handle_hermes_hook))
        .route("/grok-build", post(handle_grok_build_hook))
        .route("/cli-identity", get(cli_identity))
        .route("/install", post(install_hooks))
        .route("/uninstall", post(uninstall_hooks))
        .route("/status", get(hooks_status))
        .route("/{tool}/install", post(install_hook))
        .route("/{tool}/uninstall", post(uninstall_hook))
        .route("/refresh-projects", post(refresh_project_paths))
}

async fn handle_claude_code_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_claude_code_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::ClaudeCode, &ctx).await
}

async fn handle_codex_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state.agent_hooks_service.handle_codex_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Codex, &ctx).await
}

async fn handle_gemini_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = prepare_gemini_hook(with_hook_event(payload, &headers));
    state
        .agent_hooks_service
        .handle_gemini_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Gemini, &ctx).await
}

async fn handle_antigravity_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_antigravity_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Antigravity, &ctx).await
}

async fn handle_pi_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state.agent_hooks_service.handle_pi_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Pi, &ctx).await
}

async fn permission_hook_body(
    state: &AppState,
    payload: &Value,
    tool: AgentToolType,
    ctx: &AtmosContext,
) -> Json<Value> {
    let Some(open) = state
        .agent_hooks_service
        .open_permission_wait(payload, tool, ctx)
    else {
        return Json(if tool == AgentToolType::Antigravity {
            antigravity_hook_passthrough(payload)
        } else {
            serde_json::json!({ "ok": true })
        });
    };
    let wait = match open {
        HookPermissionOpen::Immediate(body) => return Json(body),
        HookPermissionOpen::Wait(wait) => wait,
    };
    let decision = match timeout(Duration::from_secs(600), wait.rx).await {
        Ok(Ok(decision)) => decision,
        _ if tool == AgentToolType::Antigravity => {
            return Json(antigravity_hook_passthrough(payload))
        }
        _ => return Json(serde_json::json!({})),
    };
    Json(hook_permission_response(tool, &wait.tool_input, &decision))
}

async fn handle_devin_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state.agent_hooks_service.handle_devin_event(&payload, &ctx);
    Json(serde_json::json!({}))
}

async fn handle_kilo_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state.agent_hooks_service.handle_kilo_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Kilocode, &ctx).await
}

async fn handle_opencode_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_opencode_event(&payload, &ctx);
    permission_hook_body(&state, &payload, AgentToolType::Opencode, &ctx).await
}

async fn handle_ampcode_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_ampcode_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn handle_hermes_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_hermes_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn handle_grok_build_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_grok_build_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn cli_identity(
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    let command = query
        .get("command")
        .cloned()
        .unwrap_or_else(|| "agent".to_string());
    let probe_command = command.clone();
    let (owner, resolved_path) = match tokio::task::spawn_blocking(move || {
        core_service::service::cli_identity::resolve_command_identity(&probe_command)
    })
    .await
    {
        Ok(result) => (result.owner.as_str(), result.resolved_path),
        Err(_) => ("unknown", None),
    };
    Json(serde_json::json!({
        "command": command,
        "owner": owner,
        "resolved_path": resolved_path,
    }))
}

async fn handle_cursor_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_cursor_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn handle_factory_droid_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state
        .agent_hooks_service
        .handle_factory_droid_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn handle_kiro_hook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let ctx = extract_atmos_context(&headers);
    let payload = with_hook_event(payload, &headers);
    state.agent_hooks_service.handle_kiro_event(&payload, &ctx);
    Json(serde_json::json!({ "ok": true }))
}

async fn install_hooks(State(state): State<AppState>) -> Json<Value> {
    let port = state.api_port.load(std::sync::atomic::Ordering::SeqCst);
    let report = core_engine::agent_hooks::install_all_hooks(port);
    Json(serde_json::to_value(report).unwrap_or_default())
}

async fn uninstall_hooks() -> Json<Value> {
    let report = core_engine::agent_hooks::uninstall_all_hooks();
    Json(serde_json::to_value(report).unwrap_or_default())
}

async fn install_hook(
    State(state): State<AppState>,
    Path(tool): Path<String>,
) -> impl IntoResponse {
    let port = state.api_port.load(std::sync::atomic::Ordering::SeqCst);
    match core_engine::agent_hooks::install_hook(&tool, port) {
        Some(status) => (
            StatusCode::OK,
            Json(serde_json::to_value(status).unwrap_or_default()),
        ),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "unknown tool" })),
        ),
    }
}

async fn uninstall_hook(Path(tool): Path<String>) -> impl IntoResponse {
    match core_engine::agent_hooks::uninstall_hook(&tool) {
        Some(status) => (
            StatusCode::OK,
            Json(serde_json::to_value(status).unwrap_or_default()),
        ),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "unknown tool" })),
        ),
    }
}

async fn hooks_status() -> Json<Value> {
    let report = core_engine::agent_hooks::check_all_hooks();
    Json(serde_json::to_value(report).unwrap_or_default())
}

async fn refresh_project_paths(State(state): State<AppState>) -> Json<Value> {
    match state.project_service.list_projects().await {
        Ok(projects) => {
            let paths: Vec<String> = projects.into_iter().map(|p| p.main_file_path).collect();
            let count = paths.len();
            state.agent_status_service.set_known_project_paths(paths);
            Json(serde_json::json!({ "ok": true, "count": count }))
        }
        Err(e) => Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_event_header_preserves_native_session_payload() {
        let mut headers = HeaderMap::new();
        headers.insert("x-atmos-hook-event", "SessionStart".parse().unwrap());
        let original = serde_json::json!({
            "session_id": "native-2", "cwd": "/tmp/shared-project", "extra": {"kept": true},
        });
        let payload = with_hook_event(original.clone(), &headers);
        assert_eq!(payload["hook_event_name"], "SessionStart");
        for key in ["session_id", "cwd", "extra"] {
            assert_eq!(payload[key], original[key]);
        }
    }

    #[test]
    fn lifecycle_event_header_does_not_replace_vendor_event() {
        let mut headers = HeaderMap::new();
        headers.insert("x-atmos-hook-event", "SessionStart".parse().unwrap());
        let payload = serde_json::json!({"hook_event_name": "Stop", "session_id": "native-2"});
        assert_eq!(with_hook_event(payload.clone(), &headers), payload);
        assert_eq!(with_hook_event(Value::Null, &headers), Value::Null);
    }

    #[test]
    fn lifecycle_payload_without_header_is_unchanged() {
        let payload =
            serde_json::json!({"type": "session.idle", "properties": {"sessionID": "s2"}});
        assert_eq!(with_hook_event(payload.clone(), &HeaderMap::new()), payload);
    }

    #[test]
    fn lifecycle_payloads_keep_same_directory_panes_and_native_sessions_separate() {
        use core_service::{AgentHooksService, AgentStatusService};
        use std::sync::Arc;

        type Handler = fn(&AgentHooksService, &Value, &AtmosContext);
        let handlers: [(Handler, &str); 5] = [
            (AgentHooksService::handle_claude_code_event, "SessionStart"),
            (AgentHooksService::handle_codex_event, "SessionStart"),
            (AgentHooksService::handle_gemini_event, "SessionStart"),
            (
                AgentHooksService::handle_factory_droid_event,
                "SessionStart",
            ),
            (AgentHooksService::handle_kiro_event, "agentSpawn"),
        ];
        for (handle, event) in handlers {
            let status = Arc::new(AgentStatusService::new());
            let hooks = AgentHooksService::new(Arc::clone(&status));
            for (pane, native) in [("ws:1", "native-1"), ("ws:2", "native-2")] {
                let mut headers = HeaderMap::new();
                headers.insert("x-atmos-context", "ws".parse().unwrap());
                headers.insert("x-atmos-pane", pane.parse().unwrap());
                headers.insert("x-atmos-hook-event", event.parse().unwrap());
                let payload = with_hook_event(
                    serde_json::json!({"session_id": native, "cwd": "/tmp/same-project"}),
                    &headers,
                );
                handle(&hooks, &payload, &extract_atmos_context(&headers));
            }
            let sessions = status.get_all_sessions();
            assert_eq!(sessions.len(), 2, "{event}");
            let activities = status.get_all_activity();
            for (pane, native) in [("ws:1", "native-1"), ("ws:2", "native-2")] {
                let row = sessions.iter().find(|row| row.session_id == pane).unwrap();
                assert_eq!(row.pane_id.as_deref(), Some(pane));
                assert_eq!(row.project_path.as_deref(), Some("/tmp/same-project"));
                let activity = activities
                    .iter()
                    .find(|row| row.session_id == pane)
                    .unwrap();
                assert_eq!(activity.native_session_id.as_deref(), Some(native));
            }
        }
    }

    #[test]
    fn concurrent_gemini_calls_without_ids_can_each_be_answered() {
        use core_service::{AgentHooksService, AgentOccupancy, AgentStatusService};
        use serde_json::json;
        use std::sync::Arc;

        let status = Arc::new(AgentStatusService::new());
        let hooks = AgentHooksService::new(status.clone());
        let mut headers = HeaderMap::new();
        headers.insert("x-atmos-pane", "ws:gemini".parse().unwrap());
        let ctx = extract_atmos_context(&headers);
        let input = json!({
            "hook_event_name": "BeforeTool",
            "tool_name": "list_directory",
            "tool_input": {"dir_path":"."},
            "timestamp": "2026-12-06T01:00:00.000Z"
        });
        let arm = || {
            let payload = prepare_gemini_hook(with_hook_event(input.clone(), &headers));
            hooks.handle_gemini_event(&payload, &ctx);
            let Some(HookPermissionOpen::Wait(wait)) =
                hooks.open_permission_wait(&payload, AgentToolType::Gemini, &ctx)
            else {
                panic!("missing Gemini decision callback");
            };
            assert_eq!(
                status.get_all_activity()[0]
                    .pending_permission
                    .as_ref()
                    .unwrap()
                    .request_id,
                wait.request_id
            );
            wait
        };
        let mut first = arm();
        let mut second = arm();
        assert_ne!(first.request_id, second.request_id);
        let info = json!({"hook_event_name":"Notification", "notification_type":"ToolPermission"});
        assert_eq!(prepare_gemini_hook(info.clone()), info);
        hooks.handle_gemini_event(&info, &ctx);
        assert!(hooks
            .open_permission_wait(&info, AgentToolType::Gemini, &ctx)
            .is_none());

        assert!(status.respond_hook_permission("ws:gemini", &second.request_id, "deny"));
        assert!(!second.rx.try_recv().unwrap().allow);
        assert!(matches!(
            first.rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(
            status.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        assert_eq!(
            status.get_all_activity()[0]
                .pending_permission
                .as_ref()
                .unwrap()
                .request_id,
            first.request_id
        );
        assert!(status.respond_hook_permission("ws:gemini", &first.request_id, "allow_once"));
        assert!(first.rx.try_recv().unwrap().allow);
        assert!(status.get_all_activity()[0].pending_permission.is_none());

        let mut identified = input;
        identified["tool_call_id"] = json!("vendor-id");
        assert_eq!(prepare_gemini_hook(identified.clone()), identified);
    }

    #[test]
    fn extracts_hook_version_and_side_chat_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-atmos-hook-version", "2".parse().unwrap());
        headers.insert("x-atmos-terminal-kind", "side_chat".parse().unwrap());
        headers.insert("x-atmos-side-chat-id", "side-123".parse().unwrap());
        headers.insert("x-atmos-source-pane", "pane-123".parse().unwrap());

        let ctx = extract_atmos_context(&headers);

        assert_eq!(ctx.hook_version, Some(2));
        assert_eq!(ctx.terminal_kind.as_deref(), Some("side_chat"));
        assert_eq!(ctx.side_chat_id.as_deref(), Some("side-123"));
        assert_eq!(ctx.source_pane_id.as_deref(), Some("pane-123"));
    }

    #[test]
    fn ignores_invalid_hook_version_header() {
        let mut headers = HeaderMap::new();
        headers.insert("x-atmos-hook-version", "not-a-version".parse().unwrap());

        let ctx = extract_atmos_context(&headers);

        assert_eq!(ctx.hook_version, None);
    }

    #[tokio::test]
    async fn s11_cli_identity_endpoint_returns_unknown_for_uncontested_command() {
        let query = std::collections::HashMap::from([(
            "command".to_string(),
            "not-a-contested-command".to_string(),
        )]);
        let Json(body) = cli_identity(axum::extract::Query(query)).await;

        assert_eq!(body["command"], "not-a-contested-command");
        assert_eq!(body["owner"], "unknown");
        assert!(body["resolved_path"].is_null());
    }
}
