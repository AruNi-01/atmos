use serde_json::Value;
use tracing::debug;

use super::{extract_cwd, resolve_session_id};
use crate::service::agent_status::{
    AgentOccupancy, AgentStatusContext, AgentStatusService, AgentToolType, OccupancyUpdateKind,
};

pub(super) fn permission_replied_state(payload: &Value) -> Option<AgentOccupancy> {
    let response = payload
        .get("properties")
        .and_then(|v| v.as_object())
        .and_then(|properties| {
            properties
                .get("reply")
                .or_else(|| properties.get("response"))
                .or_else(|| properties.get("decision"))
                .or_else(|| properties.get("outcome"))
        })
        .and_then(|v| v.as_str())?;

    match response {
        "once" | "always" | "allow_once" | "allow_always" | "granted" | "grant" => {
            Some(AgentOccupancy::Running)
        }
        "reject" | "reject_once" | "reject_always" | "denied" | "deny" => {
            Some(AgentOccupancy::Idle)
        }
        _ => None,
    }
}

pub(super) fn handle_event(
    service: &AgentStatusService,
    payload: &Value,
    ctx: &AgentStatusContext,
) {
    handle_provider_event(service, payload, ctx, AgentToolType::Opencode);
}

pub(super) fn handle_provider_event(
    service: &AgentStatusService,
    payload: &Value,
    ctx: &AgentStatusContext,
    tool: AgentToolType,
) {
    let event_type = payload
        .get("type")
        .or_else(|| payload.get("hook_event_name"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let session_id = resolve_session_id(payload, tool, ctx);
    let project_path = extract_cwd(payload).map(String::from);

    debug!(
        "opencode hook event: type={} session_id={} payload_keys={:?}",
        event_type,
        session_id,
        payload
            .as_object()
            .map(|o| o.keys().collect::<Vec<_>>())
            .unwrap_or_default()
    );

    match event_type {
        "agent.completed" if tool == AgentToolType::Kilocode => {
            service.update_state(
                &session_id,
                tool,
                AgentOccupancy::Idle,
                project_path,
                ctx,
                OccupancyUpdateKind::CompletedTurn,
            );
        }
        "session.idle"
            if tool == AgentToolType::Kilocode
                && service
                    .sessions
                    .read()
                    .get(&session_id)
                    .is_some_and(|row| row.hook_completed) => {}
        "session.created" | "session.idle" | "session.error" => {
            service.update_state(
                &session_id,
                tool,
                AgentOccupancy::Idle,
                project_path,
                ctx,
                if event_type == "session.created" {
                    OccupancyUpdateKind::NewTurn
                } else if tool == AgentToolType::Kilocode {
                    OccupancyUpdateKind::QuietIdle
                } else {
                    OccupancyUpdateKind::TerminalIdle
                },
            );
        }
        "chat.message" | "UserPromptSubmit" => {
            service.update_state(
                &session_id,
                tool,
                AgentOccupancy::Running,
                project_path,
                ctx,
                OccupancyUpdateKind::NewTurn,
            );
        }
        // The plugin normalizes a native request into a blocking hook. Its
        // receiver projects permission above this running state until answered.
        "PermissionRequest"
        | "agent.running"
        | "message.part.delta"
        | "message.part.updated"
        | "message.updated"
        | "tool.execute.before"
        | "tool.execute.after" => {
            let current = service.sessions.read().get(&session_id).map(|s| s.state);
            if current != Some(AgentOccupancy::Running) {
                service.update_state(
                    &session_id,
                    tool,
                    AgentOccupancy::Running,
                    project_path,
                    ctx,
                    OccupancyUpdateKind::Progress,
                );
            }
        }
        "permission.asked" | "permission.updated" | "question.asked" => {
            service.update_state(
                &session_id,
                tool,
                AgentOccupancy::PermissionRequest,
                project_path,
                ctx,
                OccupancyUpdateKind::Permission,
            );
        }
        "permission.replied"
        | "permission.v2.replied"
        | "question.replied"
        | "question.v2.replied"
        | "question.rejected"
        | "question.v2.rejected" => {
            if let Some(id) = payload
                .pointer("/properties/requestID")
                .or_else(|| payload.pointer("/properties/permissionID"))
                .and_then(Value::as_str)
            {
                service.finish_native_hook_wait(&session_id, id);
            }
            // Kilo also forwards replies from child sessions. A denied child tool
            // cannot finish the lead turn while the agent continues working.
            if tool == AgentToolType::Kilocode {
                let awaiting = service
                    .sessions
                    .read()
                    .get(&session_id)
                    .is_some_and(|row| row.state == AgentOccupancy::PermissionRequest);
                if awaiting {
                    service.update_state(
                        &session_id,
                        tool,
                        AgentOccupancy::Running,
                        project_path,
                        ctx,
                        OccupancyUpdateKind::Progress,
                    );
                }
                return;
            }
            let next_state = match event_type {
                "question.replied" | "question.v2.replied" => Some(AgentOccupancy::Running),
                "question.rejected" | "question.v2.rejected" => Some(AgentOccupancy::Idle),
                _ => permission_replied_state(payload),
            };
            if let Some(next_state) = next_state {
                let kind = if next_state == AgentOccupancy::Idle {
                    OccupancyUpdateKind::TerminalIdle
                } else {
                    OccupancyUpdateKind::Progress
                };
                service.update_state(&session_id, tool, next_state, project_path, ctx, kind);
            }
        }
        _ => {
            // session.updated, session.status, session.diff, etc. — ignored
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kilo_child_denial_releases_only_that_wait_and_preserves_the_lead_turn() {
        use crate::service::agent_hooks::AgentHooksService;
        use crate::service::agent_status::HookPermissionOpen;
        use std::sync::Arc;
        let status = Arc::new(AgentStatusService::new());
        let hooks = AgentHooksService::new(status.clone());
        let ctx = AgentStatusContext {
            pane_id: Some("ws:kilo".into()),
            ..Default::default()
        };
        hooks.handle_kilo_event(
            &serde_json::json!({"type":"chat.message","prompt":"lead"}),
            &ctx,
        );
        let request = serde_json::json!({"hook_event_name":"PermissionRequest","session_id":"child","tool_use_id":"child-request","tool_name":"bash"});
        hooks.handle_kilo_event(&request, &ctx);
        let Some(HookPermissionOpen::Wait(mut wait)) =
            hooks.open_permission_wait(&request, AgentToolType::Kilocode, &ctx)
        else {
            panic!("missing child wait");
        };
        hooks.handle_kilo_event(&serde_json::json!({"type":"permission.replied","properties":{"sessionID":"child","requestID":"child-request","reply":"reject"}}), &ctx);
        assert!(matches!(
            wait.rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert_eq!(status.get_all_sessions()[0].state, AgentOccupancy::Running);
        let activity = &status.get_all_activity()[0];
        assert!(activity.pending_permission.is_none());
        assert!(activity.turns[0].ended_at.is_none());
        assert!(!status.get_all_sessions()[0].hook_completed);
    }

    #[test]
    fn kilo_only_marks_finished_assistant_turns_complete() {
        let service = AgentStatusService::new();
        let ctx = AgentStatusContext {
            pane_id: Some("ws:kilo".into()),
            ..Default::default()
        };
        let tool = AgentToolType::Kilocode;
        for (event, state, completed) in [
            ("session.created", AgentOccupancy::Idle, false),
            ("chat.message", AgentOccupancy::Running, false),
            ("agent.completed", AgentOccupancy::Idle, true),
            ("session.idle", AgentOccupancy::Idle, true),
            ("chat.message", AgentOccupancy::Running, false),
            ("session.error", AgentOccupancy::Idle, false),
            ("session.idle", AgentOccupancy::Idle, false),
        ] {
            handle_provider_event(
                &service,
                &serde_json::json!({"type":event, "properties":{"sessionID":"s"}}),
                &ctx,
                tool,
            );
            let row = &service.get_all_sessions()[0];
            assert_eq!(
                (row.tool, row.state, row.hook_completed),
                (tool, state, completed),
                "{event}"
            );
        }
    }

    #[test]
    fn opencode_permission_events_request_permission() {
        let service = AgentStatusService::new();
        let payload = serde_json::json!({
            "type": "permission.asked",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &payload, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].tool, AgentToolType::Opencode);
        assert_eq!(sessions[0].state, AgentOccupancy::PermissionRequest);
    }

    #[test]
    fn opencode_question_asked_sets_permission_request() {
        let service = AgentStatusService::new();
        let payload = serde_json::json!({
            "type": "question.asked",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &payload, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::PermissionRequest);
    }

    #[test]
    fn opencode_idle_events_set_idle() {
        let service = AgentStatusService::new();
        let running = serde_json::json!({
            "type": "tool.execute.before",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });
        let idle = serde_json::json!({
            "type": "session.idle",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });

        handle_event(&service, &running, &AgentStatusContext::default());
        handle_event(&service, &idle, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }

    #[test]
    fn opencode_permission_replied_with_grant_sets_running() {
        let service = AgentStatusService::new();
        let asked = serde_json::json!({
            "type": "permission.asked",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });
        let replied = serde_json::json!({
            "type": "permission.replied",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
            "properties": {
                "response": "once",
            }
        });

        handle_event(&service, &asked, &AgentStatusContext::default());
        handle_event(&service, &replied, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn opencode_permission_replied_with_reject_sets_idle() {
        let service = AgentStatusService::new();
        let asked = serde_json::json!({
            "type": "permission.asked",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
        });
        let replied = serde_json::json!({
            "type": "permission.replied",
            "session_id": "opencode-session",
            "cwd": "/tmp/project",
            "properties": {
                "response": "reject",
            }
        });

        handle_event(&service, &asked, &AgentStatusContext::default());
        handle_event(&service, &replied, &AgentStatusContext::default());

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
    }
}
