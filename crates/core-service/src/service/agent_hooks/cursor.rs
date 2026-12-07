use serde_json::Value;
use std::sync::Arc;
use tracing::debug;

use super::{extract_cwd, lead_native_session_id, resolve_session_id};
use crate::service::agent_status::{
    AgentOccupancy, AgentStatusContext, AgentStatusService, AgentToolType, CursorShellTools,
    OccupancyUpdateKind,
};

pub(super) fn replaces_shell_watch(payload: &Value) -> bool {
    matches!(
        payload["hook_event_name"].as_str(),
        Some(
            "sessionStart"
                | "beforeSubmitPrompt"
                | "preToolUse"
                | "postToolUse"
                | "postToolUseFailure"
                | "stop"
                | "afterAgentResponse"
                | "sessionEnd"
        )
    )
}

pub(super) fn shell_tool(payload: &Value) -> Option<Arc<CursorShellTools>> {
    if payload["hook_event_name"] != "preToolUse" || payload["tool_name"] != "Shell" {
        return None;
    }
    let session = lead_native_session_id(payload, AgentToolType::Cursor)?;
    let call = payload["tool_use_id"].as_str()?.trim();
    let command = payload.pointer("/tool_input/command")?.as_str()?.trim();
    if call.is_empty() || command.is_empty() {
        return None;
    }
    Some(Arc::new(CursorShellTools {
        session: session.to_owned(),
        turn: payload["generation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        commands: [(call.to_owned(), command.to_owned())].into(),
    }))
}

pub(super) enum Scope {
    Current,
    ParallelTool(Option<Arc<CursorShellTools>>),
    Stale,
}

pub(super) fn scope(
    status: &AgentStatusService,
    payload: &Value,
    ctx: &AgentStatusContext,
) -> Scope {
    let event = payload["hook_event_name"].as_str().unwrap_or_default();
    let Some(pane) = &ctx.pane_id else {
        return Scope::Current;
    };
    let sessions = status.sessions.read();
    let Some(watch) = sessions.get(pane).and_then(|row| row.cursor_shell.as_ref()) else {
        return Scope::Current;
    };
    let tools = &watch.tools;
    // sessionEnd carries a session-wide generation ID distinct from the last tool.
    if matches!(event, "beforeSubmitPrompt" | "sessionStart" | "sessionEnd") {
        return Scope::Current;
    }
    if lead_native_session_id(payload, AgentToolType::Cursor).is_some_and(|id| id != tools.session)
        || payload["generation_id"]
            .as_str()
            .is_some_and(|id| !tools.turn.is_empty() && id != tools.turn)
    {
        return Scope::Stale;
    }
    match event {
        "preToolUse" => {
            let Some(new) = shell_tool(payload) else {
                return Scope::ParallelTool(None);
            };
            let mut updated = (**tools).clone();
            updated.commands.extend(new.commands.clone());
            Scope::ParallelTool(Some(Arc::new(updated)))
        }
        "beforeShellExecution" => Scope::ParallelTool(None),
        "postToolUse" | "postToolUseFailure" => {
            let Some(id) = payload["tool_use_id"].as_str() else {
                return Scope::ParallelTool(None);
            };
            if !tools.commands.contains_key(id) {
                return Scope::ParallelTool(None);
            }
            if tools.commands.len() == 1 {
                return Scope::Current;
            }
            let mut updated = (**tools).clone();
            updated.commands.remove(id);
            Scope::ParallelTool(Some(Arc::new(updated)))
        }
        _ => Scope::Current,
    }
}

pub(super) fn handle_event(
    service: &AgentStatusService,
    payload: &Value,
    ctx: &AgentStatusContext,
) -> bool {
    let hook_event = payload
        .get("hook_event_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let session_id = resolve_session_id(payload, AgentToolType::Cursor, ctx);
    let project_path = extract_cwd(payload).map(String::from);

    debug!(
        "Cursor hook event: {} session_id={}",
        hook_event, session_id
    );

    let existing = service
        .sessions
        .read()
        .get(&session_id)
        .map(|row| (row.tool, row.state));
    if let Some((tool, state)) = existing {
        if tool != AgentToolType::Cursor && state != AgentOccupancy::Idle {
            debug!(
                "Skipping Cursor event for session {} actively owned by {}",
                session_id, tool
            );
            return false;
        }
    }

    if matches!(existing, Some((AgentToolType::Cursor, _)))
        && matches!(hook_event, "sessionStart" | "sessionEnd" | "stop")
    {
        let native = lead_native_session_id(payload, AgentToolType::Cursor);
        let current = service.native_session_id(&session_id, AgentToolType::Cursor);
        if let (Some(native), Some(current)) = (native, current) {
            // Cursor starts asynchronously. This session may already be working or finished.
            // A previous CLI may also finish sending its exit hook after a new one starts.
            match hook_event {
                "sessionStart" if native == current => return false,
                "sessionEnd" | "stop" if native != current => return false,
                _ => {}
            }
        }
    }

    match hook_event {
        "sessionStart" => {
            service.update_state(
                &session_id,
                AgentToolType::Cursor,
                AgentOccupancy::Idle,
                project_path,
                ctx,
                OccupancyUpdateKind::NewTurn,
            );
        }
        "beforeSubmitPrompt" => {
            service.update_state(
                &session_id,
                AgentToolType::Cursor,
                AgentOccupancy::Running,
                project_path,
                ctx,
                OccupancyUpdateKind::NewTurn,
            );
        }
        "preToolUse" | "postToolUse" | "postToolUseFailure" | "beforeShellExecution" => {
            service.update_state(
                &session_id,
                AgentToolType::Cursor,
                AgentOccupancy::Running,
                project_path,
                ctx,
                OccupancyUpdateKind::Progress,
            );
        }
        // Cursor stop carries the terminal outcome. An aborted turn and a process exit clear it.
        "afterAgentResponse" | "stop" | "sessionEnd" => {
            service.update_state(
                &session_id,
                AgentToolType::Cursor,
                AgentOccupancy::Idle,
                project_path,
                ctx,
                match (hook_event, payload["status"].as_str()) {
                    ("stop", Some("completed")) => OccupancyUpdateKind::CompletedTurn,
                    _ => OccupancyUpdateKind::ForcedIdle,
                },
            );
        }
        _ => {
            debug!("Unhandled Cursor hook event: {}", hook_event);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_frame_is_bound_to_one_pending_shell_call_and_never_opens_a_reply() {
        use crate::service::agent_hooks::AgentHooksService;
        use serde_json::json;
        let service = Arc::new(AgentStatusService::new());
        let hooks = AgentHooksService::new(service.clone());
        let ctx = AgentStatusContext {
            pane_id: Some("ws:cursor".into()),
            ..Default::default()
        };
        let event = |name, id, tool| json!({"hook_event_name":name,"session_id":"session","generation_id":"turn","tool_use_id":id,"tool_name":tool,"tool_input":{"command":"sleep 3"}});
        let shell = event("preToolUse", "a", "Shell");
        let a = shell_tool(&shell).unwrap();
        assert_eq!(a.commands["a"], "sleep 3");
        assert!(shell_tool(&event("preToolUse", "b", "Read")).is_none());
        hooks.handle_cursor_event(&shell, &ctx);
        assert!(service.arm_cursor_shell("ws:cursor", a.clone()).is_some());
        assert!(!service.project_cursor_shell("ws:other", &a, Some("a"), false));
        assert!(service.project_cursor_shell("ws:cursor", &a, Some("a"), false));
        let state = || service.get_all_sessions()[0].state;
        assert_eq!(state(), AgentOccupancy::PermissionRequest);
        assert!(service.get_all_activity()[0].pending_permission.is_none());
        assert!(!service.respond_hook_permission("ws:cursor", "a", "allow"));
        hooks.handle_cursor_event(&event("postToolUse", "parallel", "Read"), &ctx);
        assert_eq!(state(), AgentOccupancy::PermissionRequest);
        for name in ["postToolUse", "postToolUseFailure"] {
            hooks.handle_cursor_event(
                &json!({"hook_event_name":name, "session_id":"session", "tool_name":"Shell"}),
                &ctx,
            );
            assert_eq!(state(), AgentOccupancy::PermissionRequest);
            assert!(service.project_cursor_shell("ws:cursor", &a, Some("a"), false));
        }
        for (name, native, turn) in [
            ("postToolUse", "old-session", "old-turn"),
            ("stop", "session", "old-turn"),
            ("afterAgentResponse", "session", "old-turn"),
        ] {
            hooks.handle_cursor_event(&json!({"hook_event_name":name,"session_id":native,"generation_id":turn,"status":"completed","tool_name":"Read","tool_use_id":"old"}), &ctx);
            assert_eq!(state(), AgentOccupancy::PermissionRequest);
            assert_eq!(
                service.get_all_activity()[0].native_session_id.as_deref(),
                Some("session")
            );
        }
        hooks.handle_cursor_event(&event("preToolUse", "parallel-read", "Read"), &ctx);
        assert_eq!(state(), AgentOccupancy::PermissionRequest);
        service.test_backdate_session("ws:cursor", "2000-01-01T00:00:00Z");
        assert!(service.project_cursor_shell("ws:cursor", &a, Some("a"), false));
        assert_eq!(
            service.get_all_sessions()[0].timestamp,
            "2000-01-01T00:00:00Z"
        );
        service.clear_stale_active_older_than(1);
        assert_eq!(state(), AgentOccupancy::PermissionRequest);
        assert!(service.project_cursor_shell("ws:cursor", &a, None, false));
        service.test_backdate_session("ws:cursor", "2000-01-01T00:00:00Z");
        assert!(service.project_cursor_shell("ws:cursor", &a, None, false));
        service.clear_stale_active_older_than(1);
        assert_eq!(state(), AgentOccupancy::Running);

        let mut parallel = event("preToolUse", "b", "Shell");
        parallel["tool_input"]["command"] = json!("echo b");
        let Scope::ParallelTool(Some(both)) = scope(&service, &parallel, &ctx) else {
            panic!("missing both tools");
        };
        assert_eq!(both.commands.len(), 2);
        let current = service.arm_cursor_shell("ws:cursor", both.clone()).unwrap();
        assert!(current.confirmed.contains("a")); // resize did not erase proof for the editor
        assert!(!current.confirmed.contains("b"));
        assert!(!service.project_cursor_shell("ws:cursor", &a, None, true));
        assert!(!service.project_cursor_shell("ws:cursor", &a, Some("a"), false));
        assert!(service.project_cursor_shell("ws:cursor", &both, Some("a"), false));
        let Scope::ParallelTool(Some(b)) =
            scope(&service, &event("postToolUse", "a", "Shell"), &ctx)
        else {
            panic!("remaining parallel shell");
        };
        assert_eq!(b.commands.keys().collect::<Vec<_>>(), ["b"]);
        let current = service.arm_cursor_shell("ws:cursor", b.clone()).unwrap();
        assert!(current.visible_call.is_none() && current.confirmed.is_empty());
        assert_eq!(state(), AgentOccupancy::Running);
        hooks.handle_cursor_event(
            &json!({"hook_event_name":"stop","session_id":"session","status":"aborted"}),
            &ctx,
        );
        assert!(!service.project_cursor_shell("ws:cursor", &b, Some("b"), false));
        assert!(!service.project_cursor_shell("ws:cursor", &b, None, true));
        assert_eq!(state(), AgentOccupancy::Idle);
        assert!(!service.get_all_sessions()[0].hook_completed);
    }

    #[test]
    fn cursor_session_start_sets_idle() {
        let service = AgentStatusService::new();
        let payload = serde_json::json!({
            "hook_event_name": "sessionStart",
            "chat_id": "cursor-conv-1",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &payload, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].tool, AgentToolType::Cursor);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }

    #[test]
    fn late_cursor_start_preserves_the_same_turn_and_new_processes_reset_the_pane() {
        use crate::service::agent_hooks::AgentHooksService;
        use serde_json::json;
        use std::sync::Arc;

        let service = Arc::new(AgentStatusService::new());
        let hooks = AgentHooksService::new(service.clone());
        let ctx = AgentStatusContext {
            pane_id: Some("ws:cursor".into()),
            ..Default::default()
        };
        let event = |name, native, extras: Value| {
            let mut payload = json!({"hook_event_name": name, "conversation_id": native});
            payload
                .as_object_mut()
                .unwrap()
                .extend(extras.as_object().unwrap().clone());
            hooks.handle_cursor_event(&payload, &ctx);
        };
        let state = || {
            let row = &service.get_all_sessions()[0];
            (row.state, row.hook_completed)
        };

        event("beforeSubmitPrompt", "first", json!({"prompt":"test"}));
        event("sessionStart", "first", json!({}));
        assert_eq!(state(), (AgentOccupancy::Running, false));
        assert!(service.get_all_activity()[0].turns[0].ended_at.is_none());
        event("stop", "first", json!({"status":"completed"}));
        event("sessionStart", "first", json!({}));
        assert_eq!(state(), (AgentOccupancy::Idle, true));

        event("sessionStart", "second", json!({}));
        assert_eq!(state(), (AgentOccupancy::Idle, false));
        event("beforeSubmitPrompt", "second", json!({"prompt":"continue"}));
        event("sessionEnd", "first", json!({}));
        event("stop", "first", json!({"status":"completed"}));
        assert_eq!(state(), (AgentOccupancy::Running, false));
        event("sessionEnd", "second", json!({}));
        assert_eq!(state(), (AgentOccupancy::Idle, false));
    }

    #[test]
    fn cursor_pre_tool_use_sets_running() {
        let service = AgentStatusService::new();
        let payload = serde_json::json!({
            "hook_event_name": "preToolUse",
            "chat_id": "cursor-conv-1",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &payload, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].tool, AgentToolType::Cursor);
        assert_eq!(sessions[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn cursor_stop_sets_idle() {
        let service = AgentStatusService::new();
        let running = serde_json::json!({
            "hook_event_name": "preToolUse",
            "chat_id": "cursor-conv-1",
            "cwd": "/tmp/project",
        });
        let stop = serde_json::json!({
            "hook_event_name": "stop",
            "chat_id": "cursor-conv-1",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &running, &AgentStatusContext::default());
        handle_event(&service, &stop, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }

    #[test]
    fn cursor_only_marks_a_successful_stop_completed() {
        use serde_json::json;
        let service = AgentStatusService::new();
        for status in ["completed", "aborted", "error"] {
            handle_event(
                &service,
                &json!({"hook_event_name":"stop","status":status}),
                &Default::default(),
            );
            assert_eq!(
                service.get_all_sessions()[0].hook_completed,
                status == "completed"
            );
        }
    }

    #[test]
    fn cursor_after_agent_response_sets_idle() {
        let service = AgentStatusService::new();
        let running = serde_json::json!({
            "hook_event_name": "beforeSubmitPrompt",
            "chat_id": "cursor-conv-2",
            "cwd": "/tmp/project",
        });
        let after = serde_json::json!({
            "hook_event_name": "afterAgentResponse",
            "chat_id": "cursor-conv-2",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &running, &AgentStatusContext::default());
        handle_event(&service, &after, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }

    #[test]
    fn cursor_session_end_sets_idle() {
        let service = AgentStatusService::new();
        let running = serde_json::json!({
            "hook_event_name": "preToolUse",
            "chat_id": "cursor-conv-2",
            "cwd": "/tmp/project",
        });
        let end = serde_json::json!({
            "hook_event_name": "sessionEnd",
            "chat_id": "cursor-conv-2",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &running, &AgentStatusContext::default());
        handle_event(&service, &end, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }
}
