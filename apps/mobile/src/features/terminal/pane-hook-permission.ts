import type { AgentSessionStatusListResponse } from "@atmos/api-types/ws/dto/agent-status";
import type { AgentStatusChangedNotification } from "@atmos/api-types/ws/dto/events";

type PermissionPage = Pick<AgentSessionStatusListResponse, "sessions" | "next_cursor">;

/** Observe one selection on one connection. Live updates take precedence over its inbox snapshot. */
export function observePaneHookPermission(
  paneId: string,
  subscribe: (listener: (message: unknown) => void) => () => void,
  pageAt: (cursor: string | null) => Promise<PermissionPage>,
  setPending: (pending: boolean) => void,
): () => void {
  let active = true;
  let restoring = true;
  const pending = new Set<string>();
  const newer = new Set<string>();
  const unsubscribe = subscribe((message) => {
    const envelope = message as {
      type?: string;
      payload?: {
        event?: string;
        data?: Partial<AgentStatusChangedNotification> & { session_ids?: string[] };
      };
    };
    const data = envelope?.payload?.data;
    if (!active || envelope?.type !== "notification" || !data) return;
    if (envelope.payload?.event === "agent_status_cleared") {
      for (const id of data.session_ids ?? []) {
        if (restoring) newer.add(id);
        pending.delete(id);
      }
    } else if (
      envelope.payload?.event === "agent_status_changed" &&
      data.surface !== "chat" &&
      (data.pane_id ?? data.surface_id ?? data.session_id) === paneId
    ) {
      const id = data.session_id ?? paneId;
      if (restoring) newer.add(id);
      if (data.state === "permission_request") pending.add(id);
      else pending.delete(id);
    } else {
      return;
    }
    setPending(pending.size > 0);
  });
  async function restore() {
    let cursor: string | null = null;
    do {
      const page = await pageAt(cursor);
      if (!active) return;
      for (const row of page.sessions) {
        if (
          row.surface === "terminal" &&
          (row.surface_id ?? row.session_id) === paneId &&
          row.state === "permission_request" &&
          !newer.has(row.session_id)
        ) {
          pending.add(row.session_id);
        }
      }
      setPending(pending.size > 0);
      cursor = page.next_cursor;
    } while (cursor);
  }
  void restore()
    .catch(() => {
      // Live events still work when the host cannot return the inbox.
    })
    .finally(() => {
      restoring = false;
      newer.clear();
    });
  return () => {
    active = false;
    unsubscribe();
  };
}
