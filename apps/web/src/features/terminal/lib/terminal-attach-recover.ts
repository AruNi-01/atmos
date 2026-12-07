import type { ComputerQueryScope } from "@/api/query/query-scope";

/**
 * Attach failed because that tmux *window* is gone, while the workspace
 * session is still there.
 *
 * Only this case auto-recovers with create (same name; backend attach-if-exists).
 * `can't find session` must NOT recover: refresh/reload intentionally attaches
 * first and retries, so a lagging session is not mistaken for a missing one
 * and a second empty shell is not minted next to a live agent.
 */
export function isRecoverableTerminalAttachMiss(error: string): boolean {
  const text = error.toLowerCase();
  if (text.includes("can't find session") || text.includes("cannot find session")) {
    return false;
  }
  if (text.includes("tmux window with name") && text.includes("not found")) {
    return true;
  }
  if (text.includes("tmux window does not exist")) {
    return true;
  }
  return false;
}

/** A failed index check or an unavailable tmux server cannot prove the expected window is gone. */
export function isRetiredTerminalWindow(error: string, expectedId?: string): boolean {
  return Boolean(
    expectedId && error.endsWith(`tmux window ${expectedId} is absent from this workspace`),
  );
}

export async function findReplacementTerminalWindow(
  workspace: string,
  name: string,
  retired: string,
  scope: ComputerQueryScope,
): Promise<string | undefined> {
  const { isComputerQueryScopeCurrent, wsRequestForComputerScope } =
    await import("@/api/ws/request");
  const { candidates } = await wsRequestForComputerScope(scope, "terminal_workspace_candidates", {
    workspace_id: workspace,
  });
  if (!isComputerQueryScopeCurrent(scope)) return;
  const ids = new Set(
    candidates
      .filter((row) => row.workspace_id === workspace && row.tmux_window_name === name)
      .map((row) => row.tmux_window_id),
  );
  const [id] = ids;
  return ids.size === 1 && id && id !== retired ? id : undefined;
}
