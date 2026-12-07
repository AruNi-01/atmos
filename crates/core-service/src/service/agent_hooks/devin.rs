use serde_json::Value;

use super::{extract_cwd, resolve_session_id};
use crate::service::agent_status::{
    AgentOccupancy, AgentStatusContext, AgentStatusService, AgentToolType, OccupancyUpdateKind,
};

pub(super) fn handle_event(
    service: &AgentStatusService,
    payload: &Value,
    ctx: &AgentStatusContext,
) {
    use AgentOccupancy::{Idle, PermissionRequest, Running};
    use OccupancyUpdateKind::{CompletedTurn, NewTurn, Permission, Progress, QuietIdle};
    let (state, kind) = match payload["hook_event_name"].as_str() {
        Some("SessionStart") => (Idle, NewTurn),
        Some("UserPromptSubmit") => (Running, NewTurn),
        Some("PreToolUse" | "PostToolUse") => (Running, Progress),
        Some("PermissionRequest") => (PermissionRequest, Permission),
        Some("Stop") => (Idle, CompletedTurn),
        Some("SessionEnd") => (Idle, QuietIdle),
        _ => return,
    };
    let tool = AgentToolType::Devin;
    let pane = resolve_session_id(payload, tool, ctx);
    service.update_state(
        &pane,
        tool,
        state,
        extract_cwd(payload).map(str::to_owned),
        ctx,
        kind,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::agent_hooks::AgentHooksService;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn native_permission_is_advisory_and_a_successful_turn_ends_on_stop() {
        let service = Arc::new(AgentStatusService::new());
        let hooks = AgentHooksService::new(service.clone());
        let ctx = AgentStatusContext {
            pane_id: Some("ws:p".into()),
            ..Default::default()
        };
        for (name, state, completed) in [
            ("SessionStart", AgentOccupancy::Idle, false),
            ("UserPromptSubmit", AgentOccupancy::Running, false),
            ("PreToolUse", AgentOccupancy::Running, false),
            (
                "PermissionRequest",
                AgentOccupancy::PermissionRequest,
                false,
            ),
            ("PostToolUse", AgentOccupancy::Running, false),
            ("Stop", AgentOccupancy::Idle, true),
            ("SessionEnd", AgentOccupancy::Idle, false),
        ] {
            let event = json!({"hook_event_name":name, "tool_name":"exec","tool_use_id":"call","session_id":"native","prompt_id":"turn", "last_assistant_message":"ready"});
            hooks.handle_devin_event(&event, &ctx);
            assert!(hooks
                .open_permission_wait(&event, AgentToolType::Devin, &ctx)
                .is_none());
            let row = &service.get_all_sessions()[0];
            assert_eq!(
                (row.tool, row.state, row.hook_completed),
                (AgentToolType::Devin, state, completed)
            );
            assert!(service
                .get_all_activity()
                .iter()
                .all(|activity| activity.pending_permission.is_none()));
        }
    }
}
