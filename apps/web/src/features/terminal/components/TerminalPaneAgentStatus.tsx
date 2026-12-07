"use client";

import { TerminalProgramIndicator } from "./TerminalProgramIndicator";
import {
  paneProgramIndicator,
  useTerminalProgramStatuses,
} from "../store/terminal-program-status-store";
import { AgentAttentionIndicator } from "@/features/agent/components/AgentAttentionIndicator";
import { hasCompletedHookForPane } from "@/features/agent/store/agent-status-idle";
import { AgentStatusIndicator } from "@/features/agent/components/AgentStatusIndicator";
import { useAgentAttentionStore } from "@/features/agent/store/agent-attention-store";
import { AGENT_STATE, useAgentStatusStore } from "@/features/agent/store/agent-status-store";

/**
 * Live agent-hook status + sticky need-attention for one terminal pane.
 * Shared by center-stage terminal panes and canvas terminal cards — both must
 * pass the same stable pane id (`{contextId}:{tmuxWindowName}`).
 */
export function TerminalPaneAgentStatus({
  paneId,
  compact = false,
}: {
  paneId: string;
  compact?: boolean;
  /** Kept for call-site compatibility; status is pane-scoped only. */
  contextId: string;
}) {
  // Only show status for this specific pane – do NOT fall back to context-level
  // state, which would cause all windows in the same workspace to show RUNNING
  // whenever any one of them has an agent active.
  const paneState = useAgentStatusStore((s) => s.getAgentStateForPaneId(paneId));
  const hookCompleted = useAgentStatusStore((s) => hasCompletedHookForPane(s.sessions, paneId));
  const reportedDone = useAgentStatusStore(
    (s) => s.sessions.get(paneId)?.program_status?.state === "done",
  );
  const attentionReason = useAgentAttentionStore((s) => s.panes.get(paneId)?.reason ?? null);

  const status = useTerminalProgramStatuses((statuses) => statuses.get(paneId));
  const program = paneProgramIndicator(
    status,
    paneState,
    attentionReason,
    hookCompleted,
    reportedDone,
  );
  if (program) return <TerminalProgramIndicator status={program} compact={compact} />;

  if (paneState !== AGENT_STATE.IDLE) {
    return (
      <AgentStatusIndicator
        state={paneState}
        variant={compact ? "compact" : "full"}
        placement={compact ? "center_terminal" : "terminal_panel"}
        className="shrink-0"
      />
    );
  }

  if (attentionReason) {
    return (
      <AgentAttentionIndicator
        reason={attentionReason}
        className="shrink-0"
        size={compact ? 12 : 14}
      />
    );
  }

  return null;
}
