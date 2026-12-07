import { useEffect, useMemo, useState } from "react";
import { wsActions } from "@/api/ws-actions";
import { useMobileWs } from "@/providers/MobileWsProvider";
import { observePaneHookPermission } from "./pane-hook-permission";

/** A real hook approval can remain open while the CLI reports a different state. */
export function usePaneHookPermission(workspaceId: string, paneId: string | null) {
  const { client, state } = useMobileWs();
  // Each pane selection and connection has its own observation. Reopening the
  // same pane must wait for a new live event or snapshot.
  const scope = useMemo(
    () =>
      client && state === "open" && paneId
        ? { client, workspaceId, paneId, token: Symbol() }
        : null,
    [client, state, workspaceId, paneId],
  );
  const [pending, setPending] = useState<symbol | null>(null);
  useEffect(() => {
    if (!scope) return;
    const { client, workspaceId, paneId, token } = scope;
    return observePaneHookPermission(
      paneId,
      (listener) => client.subscribeMessages(listener),
      (cursor) =>
        wsActions.agentSessionStatusList(client, {
          context_id: workspaceId,
          group_key: "permission",
          cursor,
        }),
      (isPending) => setPending(isPending ? token : null),
    );
  }, [scope]);
  return scope !== null && pending === scope.token;
}
