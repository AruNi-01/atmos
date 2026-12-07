use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use super::{AgentOccupancy, AgentStatusService, AgentSurface, AgentToolType};

/// Pending Shell hooks from one native turn. The Arc is the generation token
/// for this exact set. Neither the commands nor the viewport go on the wire.
#[derive(Debug, Clone)]
pub(crate) struct CursorShellTools {
    pub session: String,
    pub turn: String,
    pub commands: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CursorShellWatch {
    pub tools: Arc<CursorShellTools>,
    pub visible_call: Option<String>,
    pub confirmed: HashSet<String>,
}

impl AgentStatusService {
    pub(crate) fn arm_cursor_shell(
        &self,
        pane: &str,
        tools: Arc<CursorShellTools>,
    ) -> Option<CursorShellWatch> {
        let mut sessions = self.sessions.write();
        let row = sessions.get_mut(pane)?;
        if row.tool != AgentToolType::Cursor
            || row.surface != AgentSurface::Terminal
            || (row.state != AgentOccupancy::Running && row.cursor_shell.is_none())
            || row.program_status.is_some()
            || self.has_hook_wait(pane)
        {
            return None;
        }
        let visible_call = row.cursor_shell.as_ref().and_then(|old| {
            let id = old.visible_call.as_ref()?;
            (old.tools.commands.get(id) == tools.commands.get(id)
                && tools.commands.contains_key(id))
            .then(|| id.clone())
        });
        if row.state == AgentOccupancy::PermissionRequest && visible_call.is_none() {
            row.state = AgentOccupancy::Running;
            row.timestamp = chrono::Utc::now().to_rfc3339();
            self.broadcast_state_update(row.clone());
        }
        let confirmed = row
            .cursor_shell
            .as_ref()
            .map(|old| {
                old.confirmed
                    .iter()
                    .filter(|id| {
                        tools
                            .commands
                            .get(*id)
                            .is_some_and(|cmd| old.tools.commands.get(*id) == Some(cmd))
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let watch = CursorShellWatch {
            tools,
            visible_call,
            confirmed,
        };
        row.cursor_shell = Some(watch.clone());
        Some(watch)
    }

    /// Compare under the lock that replaces a row on a real hook or OSC. An
    /// observation never synthesizes a request, decision or notification.
    pub(crate) fn project_cursor_shell(
        &self,
        pane: &str,
        tools: &Arc<CursorShellTools>,
        visible: Option<&str>,
        finished: bool,
    ) -> bool {
        let mut sessions = self.sessions.write();
        let Some(row) = sessions.get_mut(pane) else {
            return false;
        };
        let Some(watch) = row.cursor_shell.as_mut() else {
            return false;
        };
        if !Arc::ptr_eq(&watch.tools, tools) || self.has_hook_wait(pane) {
            return false;
        }
        if let Some(id) = visible {
            watch.confirmed.insert(id.to_owned());
        }
        watch.visible_call = visible.map(str::to_owned);
        if finished {
            row.cursor_shell = None;
        }
        let next = if visible.is_some() {
            AgentOccupancy::PermissionRequest
        } else {
            AgentOccupancy::Running
        };
        // Live output keeps a running tool active. Leave an unchanged approval's
        // timestamp at the original decision and ignore watcher teardown as activity.
        if !finished && (next == AgentOccupancy::Running || row.state != next) {
            row.timestamp = chrono::Utc::now().to_rfc3339();
        }
        if row.state != next {
            row.state = next;
            self.broadcast_state_update(row.clone());
        }
        true
    }
}
