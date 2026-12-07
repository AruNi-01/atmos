import type { TerminalTitleUpdatedNotification } from "@atmos/api-types/ws/dto/events";
import {
  readCachedDynamicTitle,
  readCachedOscTitle,
  writeCachedServerTitles,
} from "@/features/terminal/lib/terminal-dynamic-title-cache";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";
import {
  useTerminalProgramStatuses,
  updatePaneProgramStatus,
} from "@/features/terminal/store/terminal-program-status-store";
import {
  mergeServerTerminalTitle,
  titlesFromServerSnapshot,
  stableAgentPaneId,
} from "@/features/terminal/store/terminal-store-helpers";
import { useTerminalStore } from "@/features/terminal/store/use-terminal-store";

type TitleUpdate = TerminalTitleUpdatedNotification;
type PaneFeed = {
  workspace: string;
  name: string;
  windows: Map<string, TitleUpdate>;
  attached?: string;
  renamed?: TitleUpdate;
  displayed?: string;
  revision?: number;
  ticket?: { received: boolean; legacyUpdate: boolean };
};
const feeds = new Map<string, PaneFeed>();

function feedFor(workspace: string, name: string): PaneFeed {
  const paneId = stableAgentPaneId(workspace, name);
  let feed = feeds.get(paneId);
  if (!feed) {
    feed = { workspace, name, windows: new Map() };
    feeds.set(paneId, feed);
  }
  return feed;
}

/** A main-socket reconnect can leave the terminal's independent PTY socket open. */
export function clearTerminalProgramStatuses(keepAttached = false) {
  const statuses = new Map(useTerminalProgramStatuses.getState());
  for (const [paneId, feed] of feeds) {
    if (keepAttached && (feed.ticket || feed.attached)) {
      if (feed.ticket) continue;
      feed.windows.clear();
    } else {
      feeds.delete(paneId);
    }
    statuses.delete(paneId);
  }
  useTerminalProgramStatuses.setState(keepAttached ? statuses : new Map(), true);
}

export function getAttachedTerminalWindow(workspace: string, name: string): string | undefined {
  return feeds.get(stableAgentPaneId(workspace, name))?.attached;
}

function isCurrent(revision?: number, prior?: number): boolean {
  return prior === undefined || (revision !== undefined && revision >= prior);
}

/** Clear inferred titles from a previously displayed sibling, including the hydration cache. */
function clearTitles(context: TitleUpdate) {
  publishTitle({
    ...context,
    dynamic_title: null,
    osc_title: null,
    session_title: null,
    program_status: null,
  });
}

function selectWindow(feed: PaneFeed, paneId: string, id: string, context?: TitleUpdate) {
  const changed = feed.displayed !== id;
  if (changed) {
    feed.displayed = id;
    feed.revision = undefined;
  }
  const snapshot = feed.windows.get(id);
  if (snapshot && isCurrent(snapshot.revision, feed.revision)) {
    feed.revision = snapshot.revision;
    publishTitle(snapshot);
  } else if (!changed) return;
  else if (context) {
    clearTitles(context);
  } else {
    updatePaneProgramStatus(paneId, null);
  }
}

export function beginTerminalProgramAttach(workspace: string, name: string) {
  const paneId = stableAgentPaneId(workspace, name);
  const feed = feedFor(workspace, name);
  const ticket = { received: false, legacyUpdate: false };
  feed.ticket = ticket;
  return (status?: TerminalProgramStatus | null, revision?: number, windowId?: string | null) => {
    if (feed.ticket !== ticket || feeds.get(paneId) !== feed) return;
    if (status === undefined && !windowId) {
      feed.ticket = undefined;
      const renamed = feed.renamed;
      if (renamed && feed.attached) {
        feed.windows.delete(feed.attached);
        clearTitles({ ...renamed, tmux_window_name: name });
        feed.displayed = undefined;
        feed.revision = undefined;
      }
      feed.attached = undefined;
      feed.renamed = undefined;
      if (renamed) applyServerTerminalTitle(renamed);
      const latest = feed.windows.values().next().value;
      if (latest) showUnbound(feed, paneId, latest);
      return;
    }
    if (ticket.received) return;
    ticket.received = true;
    if (windowId) {
      if (windowId !== feed.attached) feed.renamed = undefined;
      feed.attached = windowId;
      // A native rename can precede the direct reply. Match its replay by the verified ID.
      for (const source of feeds.values()) {
        if (source === feed || source.workspace !== workspace) continue;
        const latest = source.windows.get(windowId);
        if (latest && isCurrent(latest.revision, feed.windows.get(windowId)?.revision)) {
          feed.renamed = latest;
          feed.windows.set(windowId, { ...latest, tmux_window_name: name });
        }
        // A replay may have provisionally displayed the renamed key before this ACK.
        if (latest && !source.attached && !source.ticket) {
          source.windows.delete(windowId);
          if (source.displayed === windowId) {
            clearTitles(latest);
            source.displayed = undefined;
            source.revision = undefined;
          }
          const remaining = source.windows.values().next().value;
          if (remaining) showUnbound(source, stableAgentPaneId(workspace, source.name), remaining);
        }
      }
      const previous =
        feed.displayed || feed.windows.size
          ? { workspace_id: workspace, tmux_window_name: name, session_id: "" }
          : undefined;
      selectWindow(feed, paneId, windowId, previous);
    }
    // Hosts predating revisions retain a live update received during this attach.
    if (status === undefined || (revision === undefined && ticket.legacyUpdate)) return;
    if (!isCurrent(revision, feed.revision)) return;
    feed.revision = revision;
    const previous = useTerminalProgramStatuses.getState().get(paneId);
    updatePaneProgramStatus(
      paneId,
      status && {
        ...status,
        oscTitle: previous?.app === status.app ? previous?.oscTitle : undefined,
      },
    );
  };
}

function emptySnapshot(update: TitleUpdate): boolean {
  return (
    update.program_status == null &&
    update.dynamic_title === null &&
    update.osc_title === null &&
    update.session_title === null
  );
}

function showUnbound(feed: PaneFeed, paneId: string, update: TitleUpdate) {
  const live = [...feed.windows.values()].filter((value) => !emptySnapshot(value));
  if (live.length > 1) {
    feed.displayed = undefined;
    feed.revision = undefined;
    clearTitles(update);
    return;
  }
  selectWindow(feed, paneId, (live[0] ?? update).tmux_window_id!);
}

export function applyServerTerminalTitle(update: TitleUpdate) {
  const workspace = update.workspace_id?.trim();
  const name = update.tmux_window_name?.trim();
  if (!workspace || !name) return;
  let bound = false;
  if (update.tmux_window_id) {
    for (const feed of feeds.values()) {
      if (feed.workspace !== workspace || feed.attached !== update.tmux_window_id) continue;
      bound = true;
      if (isCurrent(update.revision, feed.windows.get(update.tmux_window_id)?.revision))
        feed.renamed = feed.name === name ? undefined : update;
      receivePaneTitle(
        feed,
        feed.name === name ? update : { ...update, tmux_window_name: feed.name },
      );
    }
  }
  // Another PTY may be attaching under the native name. Buffer its frame until its ACK.
  const named = feeds.get(stableAgentPaneId(workspace, name));
  if (!bound || (named?.ticket && !named.attached)) {
    receivePaneTitle(named ?? feedFor(workspace, name), update);
  }
}

function receivePaneTitle(feed: PaneFeed, update: TitleUpdate) {
  const paneId = stableAgentPaneId(feed.workspace, feed.name);
  const id = update.tmux_window_id;
  if (id) {
    if (!isCurrent(update.revision, feed.windows.get(id)?.revision)) return;
    feed.windows.set(id, update);
    if (feed.attached && feed.attached !== id) return;
    // The direct reply identifies the physical window selected by the user's attach.
    if (!feed.attached) {
      if (!feed.ticket || feed.ticket.received) showUnbound(feed, paneId, update);
      return;
    }
  } else if (feed.attached || feed.windows.size) {
    return;
  }
  if (!isCurrent(update.revision, feed.revision)) return;
  feed.revision = update.revision;
  if (feed.ticket && update.program_status !== undefined) feed.ticket.legacyUpdate = true;
  publishTitle(update);
}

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
function publishTitle(update: TerminalTitleUpdatedNotification) {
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
    updatePaneProgramStatus(
      stableAgentPaneId(workspaceId, windowName),
      update.program_status && { ...update.program_status, oscTitle: cached.oscTitle },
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
