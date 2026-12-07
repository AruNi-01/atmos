use std::collections::HashMap;

use parking_lot::Mutex;
use serde_json::Value;
use tracing::debug;

use super::{extract_cwd, resolve_session_id};
use crate::service::agent_status::{
    AgentOccupancy, AgentStatusContext, AgentStatusService, AgentToolType, OccupancyUpdateKind,
};

#[derive(PartialEq, Eq)]
struct NativeApproval {
    session: String,
    turn: String,
    call: String,
}

impl NativeApproval {
    fn from_payload(payload: &Value) -> Self {
        let extra = &payload["extra"];
        fn string(v: &Value) -> Option<&str> {
            v.as_str().filter(|s| !s.is_empty())
        }
        Self {
            session: string(&extra["session_key"])
                .or_else(|| string(&payload["session_id"]))
                .unwrap_or_default()
                .into(),
            turn: string(&extra["turn_id"]).unwrap_or_default().into(),
            call: string(&extra["tool_call_id"])
                .or_else(|| string(&extra["command"]))
                .unwrap_or_default()
                .into(),
        }
    }
}

#[derive(Default)]
pub(super) struct NativeApprovals(Mutex<HashMap<String, Vec<NativeApproval>>>);

pub(super) fn handle_event(
    service: &AgentStatusService,
    approvals: &NativeApprovals,
    payload: &Value,
    ctx: &AgentStatusContext,
) {
    let hook_event = payload
        .get("hook_event_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let session_id = resolve_session_id(payload, AgentToolType::Hermes, ctx);
    let project_path = extract_cwd(payload).map(String::from);

    debug!(
        "Hermes hook event: {} session_id={}",
        hook_event, session_id
    );

    if let Some(existing) = service.sessions.read().get(&session_id) {
        if existing.tool != AgentToolType::Hermes && existing.state != AgentOccupancy::Idle {
            debug!(
                "Skipping Hermes event for session {} actively owned by {}",
                session_id, existing.tool
            );
            return;
        }
    }

    use AgentOccupancy::{Idle, PermissionRequest, Running};
    use OccupancyUpdateKind::{
        CompletedTurn, ForcedIdle, NewTurn, Permission, Progress, TerminalIdle,
    };
    // Parallel tools may complete while a different tool is still awaiting its native answer.
    let mut by_pane = approvals.0.lock();
    let mut update = match hook_event {
        "on_session_start" => {
            by_pane.remove(&session_id);
            (Idle, NewTurn)
        }
        "pre_llm_call" => (Running, NewTurn),
        "pre_tool_call" | "post_tool_call" => (Running, Progress),
        "pre_approval_request" => {
            by_pane
                .entry(session_id.clone())
                .or_default()
                .push(NativeApproval::from_payload(payload));
            (PermissionRequest, Permission)
        }
        "post_approval_response" => {
            let request = NativeApproval::from_payload(payload);
            let Some(pending) = by_pane.get_mut(&session_id) else {
                return;
            };
            let Some(index) = pending.iter().position(|other| other == &request) else {
                return;
            };
            pending.swap_remove(index);
            (Running, Progress)
        }
        // Current Hermes sends the actual outcome immediately afterwards on
        // on_session_end. Older integrations may only send post_llm_call.
        "post_llm_call"
            if payload
                .pointer("/extra/turn_id")
                .and_then(Value::as_str)
                .is_some() =>
        {
            return
        }
        "post_llm_call" => (Idle, TerminalIdle),
        "on_session_end" => {
            let request = NativeApproval::from_payload(payload);
            if let Some(pending) = by_pane.get_mut(&session_id) {
                pending.retain(|other| {
                    if !request.turn.is_empty() {
                        other.turn != request.turn
                    } else {
                        !request.session.is_empty() && other.session != request.session
                    }
                });
            }
            let successful = payload.pointer("/extra/completed") == Some(&Value::Bool(true))
                && payload.pointer("/extra/interrupted") != Some(&Value::Bool(true));
            (
                Idle,
                if successful {
                    CompletedTurn
                } else {
                    ForcedIdle
                },
            )
        }
        _ => return,
    };
    if let Some(pending) = by_pane.get(&session_id) {
        if pending.is_empty() {
            by_pane.remove(&session_id);
        } else {
            update = (PermissionRequest, Permission);
        }
    }
    service.update_state(
        &session_id,
        AgentToolType::Hermes,
        update.0,
        project_path,
        ctx,
        update.1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermes_pre_tool_call_sets_running() {
        let service = AgentStatusService::new();
        let payload = serde_json::json!({
            "hook_event_name": "pre_tool_call",
            "session_id": "hermes-session",
            "cwd": "/tmp/project",
        });

        handle_event(
            &service,
            &NativeApprovals::default(),
            &payload,
            &AgentStatusContext::default(),
        );

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].tool, AgentToolType::Hermes);
        assert_eq!(sessions[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn native_parallel_prompts_remain_pending_until_each_one_resolves() {
        use serde_json::json;
        let service = AgentStatusService::new();
        let approvals = NativeApprovals::default();
        let ctx = AgentStatusContext {
            pane_id: Some("ws:pane".into()),
            ..Default::default()
        };
        let send = |event: &str, call: &str| {
            handle_event(
                &service,
                &approvals,
                &json!({"hook_event_name":event,"extra":{"session_key":"lead","turn_id":"t","tool_call_id":call,"command":"touch marker"}}),
                &ctx,
            );
        };
        send("pre_approval_request", "a");
        send("pre_approval_request", "b");
        send("post_approval_response", "a");
        send("post_tool_call", "a");
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        send("post_approval_response", "b");
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        for (completed, interrupted) in [(true, false), (false, false), (true, true)] {
            handle_event(
                &service,
                &approvals,
                &json!({"hook_event_name":"on_session_end","extra":{"completed":completed,"interrupted":interrupted}}),
                &ctx,
            );
            assert_eq!(
                service.get_all_sessions()[0].hook_completed,
                completed && !interrupted
            );
        }
    }

    #[test]
    fn hermes_post_llm_call_sets_idle() {
        let service = AgentStatusService::new();
        let running = serde_json::json!({
            "hook_event_name": "pre_llm_call",
            "session_id": "hermes-session",
            "cwd": "/tmp/project",
        });
        let idle = serde_json::json!({
            "hook_event_name": "post_llm_call",
            "session_id": "hermes-session",
            "cwd": "/tmp/project",
        });

        let ctx = AgentStatusContext {
            pane_id: Some("ws:hermes".into()),
            ..Default::default()
        };
        handle_event(&service, &NativeApprovals::default(), &running, &ctx);
        handle_event(&service, &NativeApprovals::default(), &idle, &ctx);

        let sessions = service.get_all_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].state, AgentOccupancy::Idle);
        assert_eq!(
            service.get_all_attention()[0].reason,
            crate::service::agent_status::AgentAttentionReason::TaskComplete
        );
        assert!(!sessions[0].hook_completed);
    }
}
