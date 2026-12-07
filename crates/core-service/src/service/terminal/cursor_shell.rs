use super::TerminalService;
use crate::service::agent_status::{AgentStatusService, CursorShellTools};
use core_engine::tmux::cursor_approval::cursor_shell_approval_visible;
use std::{sync::Arc, time::Duration};

impl TerminalService {
    pub(crate) fn watch_cursor_shell(
        &self,
        pane: &str,
        tools: Option<Arc<CursorShellTools>>,
        status: &Arc<AgentStatusService>,
    ) {
        let Some((workspace, window)) = pane.split_once(':') else {
            return;
        };
        let Some(tools) = tools else {
            self.titles.cursor_screen_watch(workspace, window, false);
            return;
        };
        // Install the token before retiring the old receiver. Its concurrent
        // close must not erase a still-pending call's proof of a native menu.
        let Some(mut watch) = status.arm_cursor_shell(pane, tools.clone()) else {
            self.titles.cursor_screen_watch(workspace, window, false);
            return;
        };
        let Some((physical, mut output)) = self.titles.cursor_screen_watch(workspace, window, true)
        else {
            status.project_cursor_shell(pane, &tools, None, true);
            return;
        };
        let engine = self.tmux_engine.clone();
        let status = status.clone();
        let pane = pane.to_owned();
        tokio::spawn(async move {
            let mut confirming_disappearance = false;
            loop {
                // Coalesce redraws, including sustained animation, into a single
                // capture per pane. The one-off second look tolerates resize clears.
                tokio::time::sleep(Duration::from_millis(150)).await;
                if output.has_changed().is_err() {
                    break;
                }
                output.borrow_and_update();
                let engine = engine.clone();
                let target = physical.clone();
                let candidates = tools.clone();
                let confirmed = watch.confirmed.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    let screen = engine.cursor_shell_approval_screen(&target)?;
                    let mut matches = candidates.commands.iter().filter(|(id, command)| {
                        cursor_shell_approval_visible(&screen, command, confirmed.contains(*id))
                    });
                    // Equal commands from distinct calls cannot identify a single native decision.
                    let first = matches.next().map(|(id, _)| id.clone());
                    core_engine::error::Result::Ok(first.filter(|_| matches.next().is_none()))
                })
                .await;
                let Ok(Ok(next)) = snapshot else { break };
                if output.has_changed().is_err() {
                    break;
                }
                if watch.visible_call.is_some() && next.is_none() && !confirming_disappearance {
                    confirming_disappearance = true;
                    continue;
                }
                confirming_disappearance = false;
                if !status.project_cursor_shell(&pane, &tools, next.as_deref(), false) {
                    return;
                }
                if let Some(id) = &next {
                    watch.confirmed.insert(id.clone());
                }
                watch.visible_call = next;
                if output.changed().await.is_err() {
                    break;
                }
            }
            status.project_cursor_shell(&pane, &tools, None, true);
        });
    }
}
