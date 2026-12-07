//! Project the current terminal program onto the same stable pane row used by
//! hooks. Only registered agents participate in the Agent surfaces.
use std::collections::HashSet;
use std::sync::Arc;

use chrono::Utc;
use tokio::sync::broadcast;

use super::{
    agent_notify_intent, provider_to_tool, AgentOccupancy, AgentStatusContext, AgentStatusRecord,
    AgentStatusService, AgentSurface, AgentToolType, OccupancyUpdateKind, WorkspaceAgentGroupKey,
};
use crate::service::automation::{
    enabled_session_agents, reported_agent_label, reported_terminal_agent_id, SessionAgentOption,
};
use crate::service::terminal::{
    ProgramBlockKind, ProgramIdentity, ProgramState, TerminalProgramStatus, TerminalService,
    TerminalStatusEvent, TerminalStatusSnapshot, TerminalTitleUpdate,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Release {
    Cleared,
    NonAgent,
    WaitEnded,
}

fn occupancy(report: &TerminalProgramStatus, hook_wait: bool) -> AgentOccupancy {
    if hook_wait
        || (report.state == ProgramState::Blocked
            && report.kind == Some(ProgramBlockKind::Permission))
    {
        AgentOccupancy::PermissionRequest
    } else if report.state == ProgramState::Working {
        AgentOccupancy::Running
    } else {
        AgentOccupancy::Idle
    }
}

impl AgentStatusRecord {
    pub(super) fn group_key(
        &self,
        reason: Option<super::AgentAttentionReason>,
    ) -> WorkspaceAgentGroupKey {
        let coarse = super::resolve_workspace_agent_group_key(self.state, reason);
        if coarse == WorkspaceAgentGroupKey::Done
            && self.program_status.as_ref().is_some_and(|status| {
                matches!(status.state, ProgramState::Error | ProgramState::Blocked)
            })
        {
            return WorkspaceAgentGroupKey::Attention;
        }
        coarse
    }
}

impl AgentStatusService {
    /// Filter choices include registered reporters actually present in a pane,
    /// even when Atmos does not offer a launcher for that program.
    pub fn session_agent_options(&self) -> crate::Result<Vec<SessionAgentOption>> {
        let mut options = enabled_session_agents()?;
        let observed: HashSet<String> = self
            .sessions
            .read()
            .values()
            .filter(|row| row.program_status.is_some())
            .filter_map(|row| row.provider_id.clone())
            .collect();
        for id in observed {
            if !options.iter().any(|option| option.id == id) {
                options.push(SessionAgentOption {
                    label: reported_agent_label(&id).to_owned(),
                    id,
                });
            }
        }
        options.sort_by_cached_key(|option| (option.label.to_lowercase(), option.id.clone()));
        Ok(options)
    }

    /// Let hooks enrich the location of their own row while OSC owns its
    /// occupancy. Hook traffic from an old foreground agent cannot relabel it.
    pub(super) fn bind_program_hook(
        &self,
        session_id: &str,
        tool: AgentToolType,
        project_path: Option<&String>,
        ctx: &AgentStatusContext,
    ) -> bool {
        if self.non_agent_programs.read().contains(session_id) {
            return true;
        }
        let updated = {
            let mut sessions = self.sessions.write();
            let Some(row) = sessions
                .get_mut(session_id)
                .filter(|r| r.program_status.is_some() || r.held_for_hook_wait)
            else {
                return false;
            };
            if row.tool != tool {
                return true;
            }
            let mut changed = false;
            for (current, supplied) in [
                (&mut row.project_path, project_path),
                (&mut row.terminal_kind, ctx.terminal_kind.as_ref()),
                (&mut row.side_chat_id, ctx.side_chat_id.as_ref()),
                (&mut row.source_pane_id, ctx.source_pane_id.as_ref()),
                (&mut row.space_id, ctx.space_id.as_ref()),
            ] {
                if supplied.is_some() && current.as_ref() != supplied {
                    *current = supplied.cloned();
                    changed = true;
                }
            }
            if ctx.hook_version.is_some() && row.hook_version != ctx.hook_version {
                row.hook_version = ctx.hook_version;
                changed = true;
            }
            changed.then(|| row.clone())
        };
        if let Some(row) = updated {
            self.broadcast_state_update(row);
        }
        true
    }

    /// Both local and Relay use this host. Install the receiver before reading
    /// the snapshot, so a change during initial hydration is still observed.
    pub fn observe_terminal_programs(self: &Arc<Self>, terminal: Arc<TerminalService>) {
        terminal.observe_hook_ambiguity(self);
        let (snapshot, mut rx) = terminal.program_status_feed();
        self.restore_status_snapshot(snapshot);
        let service = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(TerminalStatusEvent::Program(row)) => service.apply_program(&row, true),
                    Ok(TerminalStatusEvent::Rebound(row)) => service.apply_program(&row, false),
                    Ok(TerminalStatusEvent::OwnershipWatermark(revision)) => {
                        service.prune_hook_ownership_revisions(revision);
                    }
                    Ok(TerminalStatusEvent::ForegroundEnded { pane, at }) => {
                        service.retire_hook_foreground(&pane, at);
                        terminal.acknowledge_foreground_end(&pane, at);
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (snapshot, fresh) = terminal.program_status_feed();
                        rx = fresh;
                        service.restore_status_snapshot(snapshot);
                    }
                }
            }
        });
    }

    fn restore_status_snapshot(&self, snapshot: TerminalStatusSnapshot) {
        self.restore_programs(snapshot.titles);
        for (pane, at) in snapshot.foreground_ends {
            self.retire_hook_foreground(&pane, at);
        }
        // The receiver subscribed under the snapshot's lock. Even if it previously
        // lagged past a marker, no later program event can predate this snapshot.
        self.prune_hook_ownership_revisions(snapshot.revision);
    }

    fn prune_hook_ownership_revisions(&self, watermark: u64) {
        self.hook_ownership_revisions
            .lock()
            .retain(|_, floor| *floor > watermark);
    }

    /// Called synchronously under the same membership lock used by incoming hooks.
    pub(crate) fn set_hook_ambiguity(&self, pane: &str, active: bool, revision: u64) {
        let mut floors = self.hook_ownership_revisions.lock();
        floors.insert(pane.to_owned(), revision);
        if !active {
            return;
        }
        self.hook_permission_stash
            .lock()
            .retain(|(id, _), _| id != pane);
        self.hook_permission_tx
            .lock()
            .retain(|(id, _), _| id != pane);
        // Only rows keyed by the ambiguous terminal lose ownership. A side chat
        // may reference this source pane while retaining its own physical session.
        self.remove_session(pane);
        let ids = [pane.to_owned()];
        self.clear_attention_and_summaries_matching_ids(&ids);
        self.forget_catalog_ids(&ids);
        self.non_agent_programs.write().remove(pane);
    }

    fn restore_programs(&self, snapshot: Vec<TerminalTitleUpdate>) {
        let mut missing: HashSet<String> = self
            .sessions
            .read()
            .iter()
            .filter(|(_, session)| session.program_status.is_some())
            .map(|(pane, _)| pane.clone())
            .collect();
        missing.extend(self.non_agent_programs.read().iter().cloned());
        for row in snapshot {
            missing.remove(&format!("{}:{}", row.workspace_id, row.tmux_window_name));
            self.apply_program(&row, false);
        }
        for pane in missing {
            self.release_program(&pane, Release::Cleared);
        }
    }

    /// A shell preexec/precmd or tmux pane replacement retires the previous hook turn.
    /// Reattach hints and title updates cannot establish that a CLI exited.
    fn retire_hook_foreground(&self, pane: &str, at: chrono::DateTime<Utc>) {
        let mut sessions = self.sessions.write();
        let Some(session) = sessions.get(pane) else {
            return;
        };
        if session.program_status.is_some()
            || session.surface != AgentSurface::Terminal
            || chrono::DateTime::parse_from_rfc3339(&session.timestamp).is_ok_and(|time| time > at)
        {
            return;
        }
        sessions.remove(pane);
        self.hook_permission_stash
            .lock()
            .retain(|(owner, _), _| owner != pane);
        self.hook_permission_tx
            .lock()
            .retain(|(owner, _), _| owner != pane);
        self.clear_child_tracking(pane);
        self.suppress_running_until.write().remove(pane);
        self.force_closed_sessions.write().remove(pane);
        let ids = [pane.to_owned()];
        self.drop_activity(&ids);
        self.clear_attention_and_summaries_matching_ids(&ids);
        self.forget_catalog_ids(&ids);
        self.broadcast_sessions_cleared(ids.to_vec());
    }

    fn release_program(&self, pane: &str, reason: Release) {
        let non_agent = reason == Release::NonAgent;
        let first_unknown = if non_agent {
            self.non_agent_programs.write().insert(pane.to_owned())
        } else {
            if reason == Release::Cleared {
                self.non_agent_programs.write().remove(pane);
            }
            false
        };
        let waiting = self.has_hook_wait(pane);
        let released = {
            let mut sessions = self.sessions.write();
            let row = sessions.get_mut(pane);
            if reason == Release::WaitEnded && row.as_ref().is_none_or(|r| !r.held_for_hook_wait) {
                return;
            }
            if !non_agent
                && row
                    .as_ref()
                    .is_none_or(|r| r.program_status.is_none() && !r.held_for_hook_wait)
            {
                return;
            }
            match row {
                Some(row) if waiting => {
                    row.state = AgentOccupancy::PermissionRequest;
                    row.program_status = None;
                    row.held_for_hook_wait = true;
                    row.provider_id = None;
                    Some(row.clone())
                }
                None if !first_unknown => return,
                _ => {
                    sessions.remove(pane);
                    None
                }
            }
        };
        if let Some(row) = released {
            self.broadcast_state_update(row);
        } else {
            self.clear_child_tracking(pane);
            if non_agent {
                self.drop_activity(&[pane.to_owned()]);
            } else {
                self.close_activity_turn(pane);
            }
            self.broadcast_sessions_cleared(vec![pane.to_owned()]);
            self.clear_attention_for_pane(pane);
            self.forget_catalog_ids(&[pane.to_owned()]);
        }
    }

    fn apply_program(&self, row: &TerminalTitleUpdate, live: bool) {
        if row.workspace_id.is_empty() || row.tmux_window_name.is_empty() {
            return;
        }
        let pane = format!("{}:{}", row.workspace_id, row.tmux_window_name);
        // Membership changes synchronously, while its earlier OSC event can still
        // be queued. Serialize the projection with the ownership change so that
        // neither can restore a retired row after its replacement has been accepted.
        let mut floors = self.hook_ownership_revisions.lock();
        if floors
            .get(&pane)
            .is_some_and(|floor| row.revision <= *floor)
        {
            return;
        }
        floors.remove(&pane);
        let Some(report) = row.program_status.as_ref() else {
            self.release_program(&pane, Release::Cleared);
            return;
        };
        // The host retains the reporter identity separately from the raw OSC
        // record. A real shell launcher can identify an otherwise anonymous CLI.
        let (app, reported) = match (report.app.as_deref(), &row.program_identity) {
            (Some(app), _) => (Some(app), true),
            (_, Some(ProgramIdentity::Reporter(app))) => (Some(app.as_str()), true),
            (_, Some(ProgramIdentity::Foreground(command))) => {
                // The shell title can include a runtime's first argument. Only
                // the executable can corroborate an anonymous report.
                let path = std::path::Path::new(command);
                let executable = if path.is_absolute() {
                    path.file_name().and_then(|part| part.to_str())
                } else if command.contains(char::is_whitespace) {
                    None
                } else {
                    command.rsplit(['/', '\\']).next()
                };
                (executable, false)
            }
            (None, None) => (None, false),
        };
        let provider = app.and_then(|app| {
            self.sessions
                .read()
                .get(&pane)
                .and_then(|session| {
                    (session.program_status.as_ref()?.app.as_deref() == Some(app))
                        .then(|| session.provider_id.clone())
                        .flatten()
                })
                .or_else(|| reported_terminal_agent_id(app))
        });
        let Some(provider) = provider else {
            self.release_program(
                &pane,
                if reported {
                    Release::NonAgent
                } else {
                    Release::Cleared
                },
            );
            return;
        };
        self.non_agent_programs.write().remove(&pane);
        let tool = provider_to_tool(&provider);
        let waiting = self.has_hook_wait(&pane);
        let (previous, next) = {
            let mut sessions = self.sessions.write();
            let previous = sessions.get(&pane);
            let state = occupancy(report, waiting);
            if previous.is_some_and(|row| {
                row.program_status.as_ref() == Some(report)
                    && row.state == state
                    && row.provider_id.as_ref() == Some(&provider)
            }) {
                return;
            }
            let same = previous.filter(|s| {
                s.tool == tool
                    && (s.program_status.is_none() || s.provider_id.as_ref() == Some(&provider))
            });
            let next = AgentStatusRecord {
                session_id: pane.clone(),
                tool,
                state,
                timestamp: Utc::now().to_rfc3339(),
                context_id: Some(row.workspace_id.clone()),
                pane_id: Some(pane.clone()),
                hook_completed: false,
                program_status: Some(report.clone()),
                held_for_hook_wait: false,
                underlying_hook_state: None,
                cursor_shell: None,
                provider_id: Some(provider),
                project_path: same.and_then(|s| s.project_path.clone()),
                terminal_kind: same.and_then(|s| s.terminal_kind.clone()),
                side_chat_id: same.and_then(|s| s.side_chat_id.clone()),
                source_pane_id: same.and_then(|s| s.source_pane_id.clone()),
                hook_version: same.and_then(|s| s.hook_version),
                surface: AgentSurface::Terminal,
                surface_id: None,
                space_id: same.and_then(|s| s.space_id.clone()),
            };
            (sessions.insert(pane.clone(), next.clone()), next)
        };
        let same_agent = previous.as_ref().filter(|s| {
            s.tool == next.tool && (s.program_status.is_none() || s.provider_id == next.provider_id)
        });
        if previous.is_some() && same_agent.is_none() {
            self.clear_attention_for_pane(&pane);
            self.drop_activity(std::slice::from_ref(&pane));
        }
        let done_edge = report.state == ProgramState::Done
            && same_agent.is_some_and(|s| {
                s.program_status
                    .as_ref()
                    .is_some_and(|r| r.state != ProgramState::Done)
            });
        self.publish_program(&next, same_agent.map(|s| s.state), live, done_edge);
    }

    pub(super) fn has_hook_wait(&self, pane: &str) -> bool {
        self.hook_permission_tx
            .lock()
            .values()
            .any(|w| w.session_id == pane && !w.tx.is_closed())
    }

    /// An actual hook reply can be required while a CLI still reports working.
    /// When the answer arrives, reproject the latest report, not an old hook.
    pub(super) fn refresh_hook_permission(&self, pane: &str) {
        let waiting = self.has_hook_wait(pane);
        if !waiting && self.non_agent_programs.read().contains(pane) {
            self.release_program(pane, Release::NonAgent);
            return;
        }
        if !waiting
            && self
                .sessions
                .read()
                .get(pane)
                .is_some_and(|row| row.held_for_hook_wait)
        {
            self.release_program(pane, Release::WaitEnded);
            return;
        }
        let (previous, next) = {
            let mut sessions = self.sessions.write();
            let Some(row) = sessions.get_mut(pane) else {
                return;
            };
            let waiting = self.has_hook_wait(pane);
            let state = if let Some(report) = row.program_status.as_ref() {
                occupancy(report, waiting)
            } else if waiting {
                let underlying = if row.cursor_shell.take().is_some() {
                    AgentOccupancy::Running
                } else {
                    row.state
                };
                row.underlying_hook_state.get_or_insert(underlying);
                AgentOccupancy::PermissionRequest
            } else if let Some(underlying) = row.underlying_hook_state.take() {
                underlying
            } else {
                return;
            };
            if state == row.state {
                return;
            }
            let previous = row.state;
            row.state = state;
            row.timestamp = Utc::now().to_rfc3339();
            (previous, row.clone())
        };
        self.publish_program(&next, Some(previous), true, false);
    }

    fn publish_program(
        &self,
        next: &AgentStatusRecord,
        previous: Option<AgentOccupancy>,
        live: bool,
        done_edge: bool,
    ) {
        self.broadcast_state_update(next.clone());
        // Only an explicit done edge means completion. Idle, input, auth,
        // error and initial snapshots must never produce a task-complete ping.
        let kind = match (next.state, next.program_status.as_ref().map(|r| r.state)) {
            (AgentOccupancy::PermissionRequest, _) => OccupancyUpdateKind::Permission,
            (AgentOccupancy::Idle, Some(ProgramState::Done)) if done_edge => {
                OccupancyUpdateKind::ProgramDone
            }
            (AgentOccupancy::Idle, Some(ProgramState::Done)) => OccupancyUpdateKind::TerminalIdle,
            (AgentOccupancy::Idle, _) => OccupancyUpdateKind::QuietIdle,
            _ => OccupancyUpdateKind::Progress,
        };
        if !live
            && previous == Some(AgentOccupancy::PermissionRequest)
            && next.state != AgentOccupancy::PermissionRequest
        {
            self.clear_attention_for_pane(&next.session_id);
        }
        if live && (previous != Some(next.state) || kind == OccupancyUpdateKind::ProgramDone) {
            self.maybe_raise_attention(previous, next, kind);
            if let Some(reason) = agent_notify_intent(previous, next.state, kind) {
                let notification = self.notification_service.read().clone();
                if let Some(notification) = notification {
                    notification.on_agent_notify_intent(next, reason);
                }
            }
        }
        self.sync_inbox_catalog(&next.session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::agent_status::{AgentAttentionReason, AgentStatusContext, AgentToolType};

    const PANE: &str = "workspace:1";

    fn report(
        app: &str,
        state: ProgramState,
        kind: Option<ProgramBlockKind>,
    ) -> TerminalTitleUpdate {
        TerminalTitleUpdate {
            revision: 0,
            workspace_id: "workspace".into(),
            tmux_window_name: "1".into(),
            tmux_window_index: Some(1),
            tmux_window_id: None,
            session_id: "ephemeral-client-session".into(),
            osc_title: None,
            dynamic_title: None,
            session_title: None,
            program_identity: None,
            program_status: Some(TerminalProgramStatus {
                app: Some(app.into()),
                state,
                kind,
            }),
        }
    }

    fn hook(service: &AgentStatusService, tool: AgentToolType) {
        service.update_state(
            PANE,
            tool,
            AgentOccupancy::Running,
            Some("/work".into()),
            &AgentStatusContext {
                pane_id: Some(PANE.into()),
                context_id: Some("workspace".into()),
                hook_version: Some(2),
                ..Default::default()
            },
            OccupancyUpdateKind::NewTurn,
        );
    }

    fn permission(id: &str) -> agent::AgentPermissionRequest {
        serde_json::from_value(
            serde_json::json!({"request_id": id, "tool": "Bash", "description": id}),
        )
        .unwrap()
    }

    #[test]
    fn ownership_watermarks_retire_idle_and_closed_names_after_queued_events() {
        let status = AgentStatusService::new();
        status.set_hook_ambiguity(PANE, false, 7);
        status.set_hook_ambiguity("workspace:closed", false, 9);
        status.set_hook_ambiguity("workspace:closed", true, 11);
        status.prune_hook_ownership_revisions(9);
        assert!(!status.hook_ownership_revisions.lock().contains_key(PANE));
        let mut queued = report("codex", ProgramState::Working, None);
        queued.tmux_window_name = "closed".into();
        queued.revision = 10;
        status.apply_program(&queued, true);
        assert!(status.get_all_sessions().is_empty());
        status.restore_status_snapshot(TerminalStatusSnapshot {
            titles: Vec::new(),
            foreground_ends: Default::default(),
            revision: 10,
        });
        assert_eq!(status.hook_ownership_revisions.lock().len(), 1);
        // Recovery from a lagged feed also advances past a lost barrier, even
        // if this closed name will never produce another OSC update.
        status.restore_status_snapshot(TerminalStatusSnapshot {
            titles: Vec::new(),
            foreground_ends: Default::default(),
            revision: 11,
        });
        assert!(status.hook_ownership_revisions.lock().is_empty());
    }

    #[test]
    fn ambiguous_terminal_retires_only_its_own_wait_activity_and_queued_program() {
        let service = Arc::new(AgentStatusService::new());
        let side = "workspace:side";
        for id in [PANE, side] {
            let context = AgentStatusContext {
                pane_id: Some(id.to_owned()),
                source_pane_id: (id == side).then(|| PANE.to_owned()),
                context_id: Some("workspace".to_owned()),
                ..Default::default()
            };
            service.update_state(
                id,
                AgentToolType::Opencode,
                AgentOccupancy::PermissionRequest,
                None,
                &context,
                OccupancyUpdateKind::Permission,
            );
            let request = permission("native");
            service.observe_host(
                id,
                AgentToolType::Opencode,
                &agent::AgentEvent::PermissionRequested {
                    request: request.clone(),
                },
                &context,
            );
            service.stash_hook_permission(id, &request, serde_json::json!({}));
        }
        let mut prior = service.open_permission_wait(PANE, "native").unwrap();
        let mut independent = service.open_permission_wait(side, "native").unwrap();
        service.set_hook_ambiguity(PANE, true, 10);
        assert_eq!(
            prior.rx.try_recv().unwrap_err(),
            tokio::sync::oneshot::error::TryRecvError::Closed
        );
        assert_eq!(service.get_all_sessions().len(), 1);
        assert_eq!(service.get_all_sessions()[0].session_id, side);
        assert_eq!(service.get_all_activity().len(), 1);
        assert_eq!(service.get_all_activity()[0].session_id, side);
        assert_eq!(service.get_all_attention()[0].session_id, side);
        service.set_hook_ambiguity(PANE, false, 12);
        hook(&service, AgentToolType::Cursor);
        let mut old = report("codex", ProgramState::Working, None);
        old.revision = 10;
        service.apply_program(&old, true);
        assert_eq!(service.sessions.read()[PANE].tool, AgentToolType::Cursor);
        old.revision = 13;
        service.apply_program(&old, false);
        assert_eq!(service.sessions.read()[PANE].tool, AgentToolType::Codex);
        assert!(service.respond_hook_permission(side, "native", "allow_once"));
        assert!(independent.rx.try_recv().unwrap().allow);
    }

    #[test]
    fn actionable_wait_and_protocol_each_supersede_cursor_screen_observation() {
        let service = Arc::new(AgentStatusService::new());
        hook(&service, AgentToolType::Cursor);
        let call = Arc::new(super::super::CursorShellTools {
            session: "s".into(),
            turn: "t".into(),
            commands: [("a".into(), "sleep 3".into())].into(),
        });
        assert!(service.arm_cursor_shell(PANE, call.clone()).is_some());
        service.project_cursor_shell(PANE, &call, Some("a"), false);
        service.stash_hook_permission(PANE, &permission("real"), serde_json::json!({}));
        let mut wait = service.open_permission_wait(PANE, "real").unwrap();
        assert!(!service.project_cursor_shell(PANE, &call, None, true));
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        assert!(service.respond_hook_permission(PANE, "real", "allow"));
        assert!(wait.rx.try_recv().unwrap().allow);
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        assert!(service.arm_cursor_shell(PANE, call.clone()).is_some());
        service.apply_program(&report("codex", ProgramState::Working, None), true);
        assert!(!service.project_cursor_shell(PANE, &call, Some("a"), false));
        assert_eq!(service.get_all_sessions()[0].tool, AgentToolType::Codex);
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn remaining_parallel_permission_stays_actionable() {
        let service = Arc::new(AgentStatusService::new());
        service.apply_program(&report("claude", ProgramState::Working, None), true);
        let mut waits = vec![];
        for id in ["one", "two"] {
            let request = permission(id);
            service.observe_host(
                PANE,
                AgentToolType::ClaudeCode,
                &agent::AgentEvent::PermissionRequested {
                    request: request.clone(),
                },
                &AgentStatusContext::default(),
            );
            service.stash_hook_permission(PANE, &request, serde_json::json!({}));
            waits.push(service.open_permission_wait(PANE, id).unwrap());
        }
        assert!(service.respond_hook_permission(PANE, "two", "allow_once"));
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        assert_eq!(
            service.get_all_activity()[0]
                .pending_permission
                .as_ref()
                .unwrap()
                .request_id,
            "one"
        );
        assert!(service.respond_hook_permission(PANE, "one", "allow_once"));
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        assert!(service.get_all_activity()[0].pending_permission.is_none());
        assert!(waits
            .iter_mut()
            .all(|wait| wait.rx.try_recv().unwrap().allow));
    }

    #[test]
    fn protocol_and_hooks_share_one_row_and_preserve_a_real_approval() {
        let service = Arc::new(AgentStatusService::new());
        let mut update = report("claude-code", ProgramState::Idle, None);
        service.apply_program(&update, false);
        hook(&service, AgentToolType::ClaudeCode);
        let rows = service.get_all_sessions();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].provider_id.as_deref(), Some("claude"));
        assert_eq!(rows[0].project_path.as_deref(), Some("/work"));
        assert_eq!(rows[0].state, AgentOccupancy::Idle);
        assert_eq!(rows[0].hook_version, Some(2));
        service.stash_hook_permission(PANE, &permission("request"), serde_json::json!({}));
        let mut wait = service.open_permission_wait(PANE, "request").unwrap();
        update.program_status.as_mut().unwrap().state = ProgramState::Working;
        service.apply_program(&update, true);
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        assert!(service.respond_hook_permission(PANE, "request", "allow"));
        assert!(wait.rx.try_recv().unwrap().allow);
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        assert!(service.get_all_attention().is_empty());
        update.program_status = None;
        service.apply_program(&update, true);
        assert!(service.get_all_sessions().is_empty());
        hook(&service, AgentToolType::Codex);
        assert_eq!(service.get_all_sessions()[0].tool, AgentToolType::Codex);
    }

    #[test]
    fn expired_hook_approval_resumes_program_without_another_report() {
        let service = Arc::new(AgentStatusService::new());
        service.apply_program(&report("codex", ProgramState::Working, None), true);
        service.stash_hook_permission(PANE, &permission("expired"), serde_json::json!({}));
        let wait = service.open_permission_wait(PANE, "expired").unwrap();
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        // The HTTP timeout consumes and drops the receiver before returning.
        drop(wait.rx);
        drop(wait._cleanup);
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        assert!(service.get_all_attention().is_empty());
        assert!(!service.respond_hook_permission(PANE, "expired", "allow_once"));
    }

    #[test]
    fn approval_outliving_its_program_releases_temporary_row_on_timeout_or_reply() {
        for expire in [true, false] {
            let service = Arc::new(AgentStatusService::new());
            let mut row = report("codex", ProgramState::Working, None);
            service.apply_program(&row, true);
            service.stash_hook_permission(PANE, &permission("pending"), serde_json::json!({}));
            let wait = service.open_permission_wait(PANE, "pending").unwrap();
            row.program_status = None;
            service.apply_program(&row, true);
            assert!(service.get_all_sessions()[0].held_for_hook_wait);
            if expire {
                drop(wait);
            } else {
                assert!(service.respond_hook_permission(PANE, "pending", "allow_once"));
            }
            assert!(service.get_all_sessions().is_empty());
            assert!(service.get_all_attention().is_empty());
        }
    }

    #[test]
    fn waits_and_errors_group_as_attention_without_completion_or_ttl() {
        let service = AgentStatusService::new();
        for (state, kind) in [
            (ProgramState::Blocked, Some(ProgramBlockKind::Question)),
            (ProgramState::Blocked, Some(ProgramBlockKind::Auth)),
            (ProgramState::Blocked, None),
            (ProgramState::Error, None),
        ] {
            service.apply_program(
                &report("pi-coding-agent", ProgramState::Working, None),
                true,
            );
            service.test_backdate_session(PANE, "2000-01-01T00:00:00Z");
            service.clear_stale_active_older_than(1);
            assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
            service.apply_program(&report("pi-coding-agent", state, kind), true);
            service.clear_idle_sessions();
            service.test_backdate_session(PANE, "2000-01-01T00:00:00Z");
            service.clear_idle_older_than(1);
            assert_eq!(service.get_all_sessions()[0].tool, AgentToolType::Pi);
            assert_eq!(
                service.list_workspace_agent_groups()[0].group_key,
                WorkspaceAgentGroupKey::Attention
            );
            assert!(service.get_all_attention().is_empty());
        }
        service.apply_program(&report("pi", ProgramState::Working, None), true);
        service.apply_program(&report("pi", ProgramState::Idle, None), true);
        assert!(service.get_all_attention().is_empty());
        service.apply_program(&report("pi", ProgramState::Working, None), true);
        service.apply_program(&report("pi", ProgramState::Done, None), true);
        assert_eq!(
            service.get_all_attention()[0].reason,
            AgentAttentionReason::TaskComplete
        );
    }

    #[test]
    fn anonymous_completion_keeps_known_provider_and_alerts_once_on_a_live_edge() {
        for (state, kind) in [
            (ProgramState::Idle, None),
            (ProgramState::Blocked, Some(ProgramBlockKind::Question)),
            (ProgramState::Blocked, Some(ProgramBlockKind::Auth)),
        ] {
            let service = AgentStatusService::new();
            let active = report("pi", state, kind);
            service.apply_program(&active, false);
            let ctx = AgentStatusContext {
                space_id: Some("space".into()),
                ..Default::default()
            };
            assert!(service.bind_program_hook(PANE, AgentToolType::Pi, None, &ctx));
            let mut done = report("pi", ProgramState::Done, None);
            done.program_status.as_mut().unwrap().app = None;
            done.program_identity = Some(ProgramIdentity::Reporter("pi".into()));
            service.apply_program(&done, true);
            let row = &service.get_all_sessions()[0];
            assert_eq!(row.provider_id.as_deref(), Some("pi"));
            assert_eq!(row.space_id.as_deref(), Some("space"));
            assert!(row.program_status.as_ref().unwrap().app.is_none());
            assert_eq!(
                service.get_all_attention()[0].reason,
                AgentAttentionReason::TaskComplete
            );
            service.clear_attention_for_pane(PANE);
            service.apply_program(&done, true);
            service.apply_program(&active, false);
            service.apply_program(&done, false);
            assert!(service.get_all_attention().is_empty());
            done.program_status = None;
            service.apply_program(&done, true);
            let mut anonymous = active;
            anonymous.program_status.as_mut().unwrap().app = None;
            service.apply_program(&anonymous, true);
            assert!(service.get_all_sessions().is_empty());
            hook(&service, AgentToolType::Cursor);
            assert_eq!(service.get_all_sessions()[0].tool, AgentToolType::Cursor);
        }
    }

    #[test]
    fn unknown_program_retires_old_hook_and_allows_a_new_agent_after_clear() {
        let service = AgentStatusService::new();
        hook(&service, AgentToolType::ClaudeCode);
        let mut update = report("my-editor", ProgramState::Working, None);
        service.apply_program(&update, true);
        hook(&service, AgentToolType::ClaudeCode);
        assert!(service.get_all_sessions().is_empty());
        update.program_status = None;
        service.apply_program(&update, true);
        hook(&service, AgentToolType::Pi);
        assert_eq!(service.get_all_sessions()[0].tool, AgentToolType::Pi);

        service.apply_program(&report("kilo", ProgramState::Working, None), true);
        let rows = service.get_all_sessions();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].provider_id.as_deref(), Some("kilocode"));
        assert_eq!(rows[0].tool, AgentToolType::Kilocode);
    }

    #[test]
    fn completed_hook_turn_survives_reconnect_and_expires_when_the_command_exits() {
        let service = AgentStatusService::new();
        let ctx = AgentStatusContext {
            pane_id: Some(PANE.to_owned()),
            ..Default::default()
        };
        service.update_state(
            PANE,
            AgentToolType::Kilocode,
            AgentOccupancy::Idle,
            None,
            &ctx,
            OccupancyUpdateKind::CompletedTurn,
        );
        service.test_backdate_session(PANE, "2000-01-01T00:00:00Z");
        service.clear_idle_older_than(1);
        let mut row = report("kilo", ProgramState::Idle, None);
        row.program_status = None;
        service.restore_programs(vec![row]);
        let current = &service.get_all_sessions()[0];
        assert!(current.hook_completed);
        assert_eq!(
            serde_json::to_value(current).unwrap()["hook_completed"],
            true
        );
        service.retire_hook_foreground(PANE, Utc::now());
        assert!(service.get_all_sessions().is_empty());
    }

    #[test]
    fn shell_exit_retires_work_and_armed_approvals_but_leaves_newer_turns_alone() {
        let status = Arc::new(AgentStatusService::new());
        let older = Utc::now();
        hook(&status, AgentToolType::Kilocode);
        status.retire_hook_foreground(PANE, older);
        assert_eq!(status.get_all_sessions()[0].state, AgentOccupancy::Running);
        status.retire_hook_foreground(PANE, Utc::now());
        assert!(status.get_all_sessions().is_empty());

        hook(&status, AgentToolType::Kilocode);
        let request = permission("req");
        status.stash_hook_permission(PANE, &request, serde_json::json!({}));
        let mut wait = status.open_permission_wait(PANE, "req").unwrap();
        assert_eq!(
            status.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        status.retire_hook_foreground(PANE, Utc::now());
        assert!(status.get_all_sessions().is_empty());
        assert!(!status.respond_hook_permission(PANE, "req", "allow_once"));
        assert!(matches!(
            wait.rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(status.get_all_attention().is_empty());
    }

    #[test]
    fn catalog_reporter_is_filterable_without_an_atmos_launcher() {
        let service = AgentStatusService::new();
        service.apply_program(&report("crush", ProgramState::Working, None), true);
        let rows = service.get_all_sessions();
        assert_eq!(rows[0].tool, AgentToolType::Agent);
        assert_eq!(rows[0].provider_id.as_deref(), Some("crush"));
        assert!(service
            .session_agent_options()
            .unwrap()
            .iter()
            .any(|agent| agent.id == "crush" && agent.label == "Crush"));
    }

    #[test]
    fn restoration_and_repeated_reports_are_quiet() {
        let service = AgentStatusService::new();
        let mut rx = service.subscribe_events();
        let row = report(
            "codex",
            ProgramState::Blocked,
            Some(ProgramBlockKind::Permission),
        );
        service.restore_programs(vec![row.clone()]);
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );
        assert!(service.get_all_attention().is_empty());
        assert!(rx.try_recv().is_ok());
        service.apply_program(&row, true);
        assert!(rx.try_recv().is_err());
        service.restore_programs(Vec::new());
        assert!(service.get_all_sessions().is_empty());
    }
}
