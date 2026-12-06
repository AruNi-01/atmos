import type { TerminalTitleUpdatedNotification } from "@atmos/api-types/ws/dto/events";
import { useWebSocketStore } from "@/features/connection/hooks/use-websocket";
import {
  readCachedDynamicTitle,
  readCachedOscTitle,
  writeCachedServerTitles,
} from "@/features/terminal/lib/terminal-dynamic-title-cache";
import {
  setTerminalProgramStatus,
  useTerminalProgramStatuses,
} from "@/features/terminal/store/terminal-program-status-store";
import {
  mergeServerTerminalTitle,
  titlesFromServerSnapshot,
  stableAgentPaneId,
} from "@/features/terminal/store/terminal-store-helpers";
import { useTerminalStore } from "@/features/terminal/store/use-terminal-store";

function windowMatches(paneWindow: string, serverWindow: string): boolean {
  return paneWindow === serverWindow;
}

function matchingPaneTitles(
  workspacePanes: Record<
    string,
    | Record<
        string,
        {
          workspaceId?: string;
          tmuxWindowName?: string;
          label?: string;
          dynamicTitle?: string;
          oscTitle?: string;
        }
      >
    | undefined
  >,
  update: TerminalTitleUpdatedNotification,
): Array<{ dynamicTitle?: string; oscTitle?: string }> {
  const workspaceId = update.workspace_id?.trim() ?? "";
  const windowName = update.tmux_window_name?.trim() ?? "";
  const found: Array<{ dynamicTitle?: string; oscTitle?: string }> = [];
  for (const panes of Object.values(workspacePanes)) {
    if (!panes) continue;
    for (const pane of Object.values(panes)) {
      if (pane.workspaceId !== workspaceId) continue;
      const paneWindow = pane.tmuxWindowName || pane.label || "";
      if (!windowMatches(paneWindow, windowName)) continue;
      found.push({ dynamicTitle: pane.dynamicTitle, oscTitle: pane.oscTitle });
    }
  }
  return found;
}

/** Apply one computer-owned title snapshot to every matching pane. */
export function applyServerTerminalTitle(update: TerminalTitleUpdatedNotification) {
  const workspaceId = update.workspace_id?.trim() ?? "";
  const windowName = update.tmux_window_name?.trim() ?? "";
  if (!workspaceId || !windowName) return;

  const fullSnapshot =
    update.dynamic_title !== undefined &&
    update.osc_title !== undefined &&
    update.session_title !== undefined;
  const snapshot = fullSnapshot ? titlesFromServerSnapshot(update) : undefined;
  const cachedPrevious = {
    dynamicTitle: readCachedDynamicTitle(workspaceId, windowName),
    oscTitle: readCachedOscTitle(workspaceId, windowName),
  };
  const livePanes = snapshot
    ? []
    : matchingPaneTitles(useTerminalStore.getState().workspacePanes, update);
  // A sparse legacy update may arrive while only the cache knows the new command.
  const legacyBase =
    livePanes.find((pane) => pane.oscTitle && !mergeServerTerminalTitle(pane, update).oscTitle) ??
    livePanes[0] ??
    cachedPrevious;
  const cached = snapshot ?? mergeServerTerminalTitle(legacyBase, update);
  if (update.program_status !== undefined) {
    setTerminalProgramStatus(
      stableAgentPaneId(workspaceId, windowName),
      update.program_status && {
        ...update.program_status,
        oscTitle: cached.oscTitle,
      },
    );
  }
  writeCachedServerTitles(workspaceId, windowName, cached, fullSnapshot);

  useTerminalStore.setState((state) => {
    let changed = false;
    const workspacePanes = { ...state.workspacePanes };
    for (const [scopeKey, panes] of Object.entries(workspacePanes)) {
      if (!panes) continue;
      let scopeChanged = false;
      const nextPanes = { ...panes };
      for (const [paneId, pane] of Object.entries(panes)) {
        if (pane.workspaceId !== workspaceId) continue;
        const paneWindow = pane.tmuxWindowName || pane.label || "";
        if (!windowMatches(paneWindow, windowName)) continue;
        const next = snapshot ?? mergeServerTerminalTitle(pane, update);
        if (pane.dynamicTitle === next.dynamicTitle && pane.oscTitle === next.oscTitle) continue;
        nextPanes[paneId] = {
          ...pane,
          dynamicTitle: next.dynamicTitle,
          oscTitle: next.oscTitle,
        };
        scopeChanged = true;
      }
      if (!scopeChanged) continue;
      workspacePanes[scopeKey] = nextPanes;
      changed = true;
    }
    return changed ? { workspacePanes } : state;
  });
}

let unsubscribe: (() => void) | null = null;

export function initServerTerminalTitles() {
  if (unsubscribe) return;
  useWebSocketStore.subscribe((next, previous) => {
    if (previous.connectionState === "connected" && next.connectionState !== "connected") {
      useTerminalProgramStatuses.setState(new Map(), true);
    }
  });
  unsubscribe = useWebSocketStore.getState().onEvent("terminal_title_updated", (payload) => {
    applyServerTerminalTitle(payload);
  });
}
