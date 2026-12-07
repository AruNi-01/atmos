import type { QueryClient } from "@tanstack/react-query";
import type { TerminalTitleUpdatedNotification } from "@atmos/api-types/ws/dto/events";
import type { TerminalWorkspaceCandidate } from "@/api/types";
import type { MobileWsClient } from "@/api/mobile-ws-client";
import { paneTitlePatch, terminalPaneSnapshots } from "@/api/terminal-pane-snapshots";
import { wsActions } from "@/api/ws-actions";
import {
  applyServerTerminalTitle,
  mergeTerminalCandidateEntries,
} from "@/features/terminal/terminal-selection";
import { useTerminalStore } from "@/stores/terminal-store";

// Unversioned reports cannot prove an index is still retired. Allow the next
// report to recheck after the normal candidate-cache freshness interval.
const LEGACY_MISS_TTL_MS = 15_000;

function terminalTitleUpdate(message: unknown): TerminalTitleUpdatedNotification | null {
  if (!message || typeof message !== "object") return null;
  const envelope = message as { type?: unknown; payload?: { event?: unknown; data?: unknown } };
  if (envelope.type !== "notification" || envelope.payload?.event !== "terminal_title_updated") {
    return null;
  }
  const data = envelope.payload.data;
  if (!data || typeof data !== "object") return null;
  const update = data as TerminalTitleUpdatedNotification;
  if (!update.workspace_id || !update.tmux_window_name) return null;
  return update;
}

export function observeTerminalTitleUpdates(
  client: MobileWsClient,
  queries: QueryClient,
  getServerId: () => string | null,
  now = Date.now,
) {
  type LocationCheck = {
    update: TerminalTitleUpdatedNotification;
    pending: boolean;
    missingSince?: number;
    afterRequest?: ReturnType<typeof paneTitlePatch>;
  };
  const checks = new WeakMap<
    ReturnType<typeof terminalPaneSnapshots>,
    Map<string, LocationCheck>
  >();
  let active = true;

  const unsubscribe = client.subscribeMessages((message) => {
    const update = terminalTitleUpdate(message);
    if (!update) return;
    const snapshots = terminalPaneSnapshots(client);
    const workspace = update.workspace_id;
    const server = getServerId();
    const publish = () => {
      for (const prefix of ["terminal-candidates", "workspace-terminal-candidates"]) {
        queries.setQueriesData<{ candidates: TerminalWorkspaceCandidate[] }>(
          { queryKey: [prefix, server, workspace] },
          (current) =>
            current && {
              ...current,
              candidates: snapshots.currentCandidates(workspace, current.candidates),
            },
        );
      }
      queries.setQueriesData<{ byWorkspaceId: Record<string, TerminalWorkspaceCandidate[]> }>(
        { queryKey: ["session-terminal-candidates", server] },
        (current) => {
          const rows = current?.byWorkspaceId[workspace];
          return rows && current
            ? {
                ...current,
                byWorkspaceId: {
                  ...current.byWorkspaceId,
                  [workspace]: snapshots.currentCandidates(workspace, rows),
                },
              }
            : current;
        },
      );
    };
    if (snapshots.receive(update)) {
      const store = useTerminalStore.getState();
      const entries = store.entriesByWorkspaceId[workspace];
      if (entries)
        store.setEntries(
          workspace,
          applyServerTerminalTitle(
            entries,
            update,
            snapshots.isAmbiguous(workspace, update.tmux_window_name),
          ),
        );
      publish();
      return;
    }
    if (!snapshots.needsInventory(update)) return;
    // One in-flight lookup per unexpected physical location. A replay already
    // checked against this host connection does not start another lookup.
    const byLocation = checks.get(snapshots) ?? new Map<string, LocationCheck>();
    checks.set(snapshots, byLocation);
    const key = JSON.stringify([
      workspace,
      update.tmux_window_name,
      update.tmux_window_id,
      update.tmux_window_index,
    ]);
    const check = byLocation.get(key);
    if (check) {
      if (
        update.revision !== undefined &&
        check.update.revision !== undefined &&
        update.revision <= check.update.revision
      )
        return;
      if (
        update.revision === undefined &&
        check.missingSince !== undefined &&
        now() - check.missingSince < LEGACY_MISS_TTL_MS &&
        update.session_id === check.update.session_id &&
        JSON.stringify(paneTitlePatch(update)) === JSON.stringify(paneTitlePatch(check.update))
      )
        return;
      if (check.pending) {
        if (update.revision === undefined && check.update.revision !== undefined) return;
        const patch = paneTitlePatch(update);
        check.update = { ...check.update, ...patch };
        check.afterRequest = { ...check.afterRequest, ...patch };
        return;
      }
    }
    const next: LocationCheck = { update, pending: true };
    byLocation.set(key, next);
    void wsActions
      .terminalWorkspaceCandidates(client, { workspace_id: workspace })
      .then(({ candidates }) => {
        if (!active || snapshots !== terminalPaneSnapshots(client) || server !== getServerId())
          return;
        const report = next.update;
        if (snapshots.confirmLiveReport(report, next.afterRequest)) byLocation.delete(key);
        else next.missingSince = now();
        const store = useTerminalStore.getState();
        const entries = store.entriesByWorkspaceId[workspace];
        if (entries?.length)
          store.setEntries(
            workspace,
            mergeTerminalCandidateEntries(
              workspace,
              snapshots.currentCandidates(workspace, candidates),
              entries,
              store.activeEntryIdByWorkspaceId[workspace],
            ),
          );
        publish();
      })
      .catch(() => byLocation.delete(key))
      .finally(() => {
        next.pending = false;
      });
  });
  return () => {
    active = false;
    unsubscribe();
  };
}
