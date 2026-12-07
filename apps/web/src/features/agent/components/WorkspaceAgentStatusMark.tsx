"use client";

import React from "react";
import { cn } from "@workspace/ui";
import { TerminalProgramIndicator } from "@/features/terminal/components/TerminalProgramIndicator";
import { AgentAttentionIndicator } from "@/features/agent/components/AgentAttentionIndicator";
import { AgentStatusIndicator } from "@/features/agent/components/AgentStatusIndicator";
import {
  useProjectAgentStatusRollup,
  useWorkspaceAgentStatus,
} from "@/features/agent/hooks/use-workspace-agent-status";
import type { AgentIndicatorPlacement } from "@/features/agent/lib/agent-activity-indicator-styles";
import type { WorkspaceAgentStatusView } from "@/features/agent/lib/workspace-agent-status";

export type WorkspaceAgentStatusMarkProps = {
  /** Workspace or project context GUID. */
  contextId: string;
  /**
   * Running-glyph placement. List surfaces (sidebar / kanban / search) share
   * `left_sidebar` so one settings control covers them all.
   */
  placement?: AgentIndicatorPlacement;
  /** Attention bell size (px). */
  size?: number;
  className?: string;
};

export function AgentStatusMarkView({
  view,
  placement = "left_sidebar",
  size = 12,
  className,
}: {
  view: WorkspaceAgentStatusView;
  placement?: AgentIndicatorPlacement;
  size?: number;
  className?: string;
}) {
  return <>{renderStatusView(view, placement, size, className)}</>;
}

function renderStatusView(
  view: WorkspaceAgentStatusView,
  placement: AgentIndicatorPlacement,
  size: number,
  className: string | undefined,
): React.ReactNode {
  if (view.kind === "none") return null;
  if (view.kind === "program")
    return <TerminalProgramIndicator status={view.status} compact className={className} />;

  if (view.kind === "attention") {
    return (
      <AgentAttentionIndicator
        reason={view.reason}
        className={cn("shrink-0", className)}
        size={size}
      />
    );
  }

  return (
    <AgentStatusIndicator
      state={view.state}
      variant="compact"
      placement={placement}
      className={cn("shrink-0", className)}
    />
  );
}

/**
 * Compact agent status mark for workspace/project list rows.
 * Subscribes to hooks + attention stores; renders nothing when idle.
 */
export function WorkspaceAgentStatusMark({
  contextId,
  placement = "left_sidebar",
  size = 12,
  className,
}: WorkspaceAgentStatusMarkProps) {
  const { view } = useWorkspaceAgentStatus(contextId);
  return (
    <AgentStatusMarkView view={view} placement={placement} size={size} className={className} />
  );
}

/**
 * Project-row variant. Pass `rollupChildren` only when workspace rows are hidden.
 */
export function ProjectAgentStatusMark({
  projectId,
  workspaceIds,
  rollupChildren = false,
  placement = "left_sidebar",
  size = 12,
  className,
}: {
  projectId: string;
  workspaceIds: readonly string[];
  /** When true, include child workspace occupancy and attention. */
  rollupChildren?: boolean;
  placement?: AgentIndicatorPlacement;
  size?: number;
  className?: string;
}) {
  const { view } = useProjectAgentStatusRollup(projectId, workspaceIds, {
    rollupChildren,
  });
  return <>{renderStatusView(view, placement, size, className)}</>;
}
