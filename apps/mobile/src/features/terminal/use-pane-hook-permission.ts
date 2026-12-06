import { useEffect, useState } from "react";
import type { AgentStatusChangedNotification } from "@atmos/api-types/ws/dto/events";
import { wsActions } from "@/api/ws-actions";
import { useMobileWs } from "@/providers/MobileWsProvider";

/** A real hook approval can remain open while the CLI reports a different state. */
export function usePaneHookPermission(workspaceId: string, paneId: string | null) {
  const { client, state } = useMobileWs();
  const [pendingPane, setPendingPane] = useState<string | null>(null);
  useEffect(() => {
    if (!client || state !== "open" || !paneId) return;
    let active = true;
    let live = false;
    const unsubscribe = client.subscribeMessages((message) => {
      const envelope = message as {
        type?: string;
        payload?: {
          event?: string;
          data?: Partial<AgentStatusChangedNotification> & { session_ids?: string[] };
        };
      };
      if (envelope?.type !== "notification") return;
      const data = envelope.payload?.data;
      if (!data) return;
      if (
        envelope.payload?.event === "agent_status_changed" &&
        (data.pane_id === paneId || data.session_id === paneId)
      ) {
        live = true;
        setPendingPane(data.state === "permission_request" ? paneId : null);
      } else if (
        envelope.payload?.event === "agent_status_cleared" &&
        data.session_ids?.includes(paneId)
      ) {
        live = true;
        setPendingPane(null);
      }
    });
    async function restore() {
      let cursor: string | null = null;
      do {
        const page = await wsActions.agentSessionStatusList(client!, {
          context_id: workspaceId,
          group_key: "permission",
          cursor,
        });
        if (!active || live) return;
        if (page.sessions.some((row) => row.session_id === paneId || row.surface_id === paneId)) {
          setPendingPane(paneId);
          return;
        }
        cursor = page.next_cursor;
      } while (cursor);
      setPendingPane(null);
    }
    void restore().catch(() => {});
    return () => {
      active = false;
      unsubscribe();
    };
  }, [client, state, workspaceId, paneId]);
  return state === "open" && Boolean(paneId && pendingPane === paneId);
}
