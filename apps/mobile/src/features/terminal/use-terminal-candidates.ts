import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import type { MobileWsClient, MobileWsState } from "@/api/mobile-ws-client";
import { terminalPaneSnapshots } from "@/api/terminal-pane-snapshots";
import { wsActions } from "@/api/ws-actions";
import type { MobileTerminalEntry } from "@/stores/terminal-store";
import { mergeTerminalCandidateEntries } from "@/features/terminal/terminal-selection";

type UseTerminalCandidatesOptions = {
  activeEntryId?: string | null;
  appWsClient: MobileWsClient | null;
  appWsState: MobileWsState;
  entries: MobileTerminalEntry[];
  projectName?: string | null;
  selectedServerId: string | null;
  setEntries: (workspaceId: string, entries: MobileTerminalEntry[]) => void;
  workspaceId: string;
  workspaceName: string;
};

export function useTerminalCandidates({
  activeEntryId,
  appWsClient,
  appWsState,
  entries,
  projectName,
  selectedServerId,
  setEntries,
  workspaceId,
  workspaceName,
}: UseTerminalCandidatesOptions) {
  const candidates = useQuery({
    queryKey: [
      "terminal-candidates",
      selectedServerId,
      workspaceId,
      projectName,
      workspaceName,
      appWsState,
    ],
    enabled: Boolean(appWsClient && appWsState === "open"),
    queryFn: () =>
      wsActions.terminalWorkspaceCandidates(appWsClient!, {
        workspace_id: workspaceId,
        project_name: projectName ?? null,
        workspace_name: workspaceName,
      }),
  });

  useEffect(() => {
    if (!candidates.isSuccess) return;

    const serverEntries = mergeTerminalCandidateEntries(
      workspaceId,
      appWsClient
        ? terminalPaneSnapshots(appWsClient).currentCandidates(
            workspaceId,
            candidates.data.candidates,
          )
        : candidates.data.candidates,
      entries,
      activeEntryId,
    );
    if (!sameTerminalEntries(entries, serverEntries)) {
      setEntries(workspaceId, serverEntries);
    }
  }, [
    activeEntryId,
    appWsClient,
    candidates.data,
    candidates.isSuccess,
    entries,
    setEntries,
    workspaceId,
  ]);

  return candidates;
}

function sameTerminalEntries(left: MobileTerminalEntry[], right: MobileTerminalEntry[]) {
  if (left.length !== right.length) return false;
  return left.every((entry, index) => {
    const next = right[index];
    return (
      entry.id === next.id &&
      entry.fromCandidate === next.fromCandidate &&
      entry.label === next.label &&
      entry.sessionId === next.sessionId &&
      entry.tmuxWindowName === next.tmuxWindowName &&
      entry.tmuxWindowId === next.tmuxWindowId &&
      entry.tmuxSession === next.tmuxSession &&
      entry.tmuxWindowIndex === next.tmuxWindowIndex &&
      entry.dynamicTitle === next.dynamicTitle &&
      entry.oscTitle === next.oscTitle &&
      entry.sessionOscTitle === next.sessionOscTitle &&
      entry.programStatus?.app === next.programStatus?.app &&
      entry.programStatus?.state === next.programStatus?.state &&
      entry.programStatus?.kind === next.programStatus?.kind &&
      entry.isNew === next.isNew
    );
  });
}
