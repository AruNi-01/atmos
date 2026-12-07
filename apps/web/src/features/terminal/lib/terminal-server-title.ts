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
type DirectReport = { status: TerminalProgramStatus | null; revision?: number };
type Attachment = {
  invalidWindows?: Set<string>;
  windowId?: string;
  received: boolean;
  legacyUpdate: boolean;
};
const defaultView = {};
type MissingWindow = { replay?: TitleUpdate };
type PaneFeed = {
  workspace: string;
  name: string;
  windows: Map<string, TitleUpdate>;
  attachments: Map<object, Attachment>;
  direct: Map<string, DirectReport>;
  retired: Map<string, number | MissingWindow>;
  reusedAt?: Map<string, number>;
  displayed?: string;
  revision?: number;
};
const feeds = new Map<string, PaneFeed>();

function feedFor(workspace: string, name: string): PaneFeed {
  const paneId = stableAgentPaneId(workspace, name);
  let feed = feeds.get(paneId);
  if (!feed) {
    feed = {
      workspace,
      name,
      windows: new Map(),
      attachments: new Map(),
      direct: new Map(),
      retired: new Map(),
    };
    feeds.set(paneId, feed);
  }
  return feed;
}

/** A main-socket reconnect can leave the terminal's independent PTY socket open. */
export function clearTerminalProgramStatuses(keepAttached = false) {
  const statuses = new Map(useTerminalProgramStatuses.getState());
  for (const [paneId, feed] of feeds) {
    if (keepAttached && feed.attachments.size) {
      // A new main connection replays the current host, which can reuse physical IDs after restart.
      for (const [id, marker] of feed.retired) {
        if (typeof marker === "object") {
          if (feed.displayed === id) statuses.delete(paneId);
          forgetWindowSnapshot(feed, id);
        }
      }
      feed.retired.clear();
      feed.reusedAt = undefined;
      continue;
    }
    feeds.delete(paneId);
    statuses.delete(paneId);
  }
  useTerminalProgramStatuses.setState(keepAttached ? statuses : new Map(), true);
}

function boundWindows(feed: PaneFeed) {
  return new Set(
    [...feed.attachments.values()].map((attachment) => attachment.windowId).filter((id) => !!id),
  );
}

export function getAttachedTerminalWindow(workspace: string, name: string, view?: object) {
  const feed = feeds.get(stableAgentPaneId(workspace, name));
  if (!feed) return;
  if (view) return feed.attachments.get(view)?.windowId;
  const ids = boundWindows(feed);
  return ids.size === 1 ? ids.values().next().value : undefined;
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
    publishTitle({ ...snapshot, tmux_window_name: feed.name });
  } else if (!changed) return;
  else if (context) {
    clearTitles(context);
  } else {
    updatePaneProgramStatus(paneId, null);
  }
}

function restoreDirect(feed: PaneFeed, paneId: string, direct?: DirectReport) {
  if (!direct) return;
  if (!isCurrent(direct.revision, feed.revision)) return;
  feed.revision = direct.revision;
  const previous = useTerminalProgramStatuses.getState().get(paneId);
  const status = direct.status;
  updatePaneProgramStatus(
    paneId,
    status && {
      ...status,
      oscTitle: previous?.app === status.app ? previous?.oscTitle : undefined,
    },
  );
}

/** Center and canvas can hold independent PTYs on the same logical pane. */
function reconcileAttachments(feed: PaneFeed, paneId: string) {
  const ids = boundWindows(feed);
  const context = { workspace_id: feed.workspace, tmux_window_name: feed.name, session_id: "" };
  if (ids.size > 1) {
    feed.displayed = undefined;
    feed.revision = undefined;
    clearTitles(context);
    return;
  }
  const id = ids.values().next().value;
  if (id) {
    selectWindow(feed, paneId, id, feed.displayed || feed.windows.size ? context : undefined);
    restoreDirect(feed, paneId, feed.direct.get(id));
    return;
  }
  if ([...feed.attachments.values()].some((ticket) => !ticket.received)) return;
  const latest = feed.windows.values().next().value;
  if (latest) showUnbound(feed, paneId, latest);
}

function markReplaced(feed: PaneFeed, id: string, revision?: number) {
  const prior = feed.retired.get(id);
  if (typeof prior === "object") return;
  feed.retired.set(
    id,
    Math.max(
      revision ?? 0,
      prior ?? 0,
      feed.windows.get(id)?.revision ?? 0,
      feed.direct.get(id)?.revision ?? 0,
    ),
  );
}

function physicalWindowHistory(workspace: string, id: string) {
  for (const feed of feeds.values()) {
    if (feed.workspace !== workspace) continue;
    const marker = feed.retired.get(id);
    if (typeof marker === "object") return marker;
    const revision = feed.reusedAt?.get(id);
    if (revision !== undefined) return revision;
  }
}

/** A physical miss outranks any queued row, whose revision can predate the inventory read. */
export function retireMissingTerminalWindow(workspace: string, name: string, id: string) {
  const marker: MissingWindow = {};
  for (const [paneId, feed] of feeds) {
    if (feed.workspace !== workspace) continue;
    feed.reusedAt?.delete(id);
    // An in-flight PTY can still deliver its pre-miss ACK after another view
    // has already verified the reused window and lifted this marker.
    for (const ticket of feed.attachments.values()) {
      if (!ticket.received) (ticket.invalidWindows ??= new Set()).add(id);
    }
    if (
      feed.name !== name &&
      !feed.windows.has(id) &&
      !feed.retired.has(id) &&
      !boundWindows(feed).has(id)
    )
      continue;
    feed.retired.set(id, marker);
    releaseWindow(feed, id);
    reconcileAttachments(feed, paneId);
  }
}

function forgetWindowSnapshot(feed: PaneFeed, id: string) {
  feed.windows.delete(id);
  feed.direct.delete(id);
  if (feed.displayed !== id) return;
  clearTitles({ workspace_id: feed.workspace, tmux_window_name: feed.name, session_id: "" });
  feed.displayed = undefined;
  feed.revision = undefined;
}

function releaseWindow(feed: PaneFeed, id?: string) {
  if (!id || boundWindows(feed).has(id)) return;
  feed.direct.delete(id);
  const latest = feed.windows.get(id);
  const claimedElsewhere = [...feeds.values()].some(
    (peer) => peer !== feed && peer.workspace === feed.workspace && boundWindows(peer).has(id),
  );
  const retired = feed.retired.has(id);
  if (!retired && !claimedElsewhere && (!latest || latest.tmux_window_name === feed.name)) return;
  forgetWindowSnapshot(feed, id);
  if (latest && !retired && !claimedElsewhere) applyServerTerminalTitle(latest);
}

function adoptWindowReplay(feed: PaneFeed, id: string) {
  // A native rename can precede the direct reply. Match its replay by the verified ID.
  for (const source of feeds.values()) {
    if (source === feed || source.workspace !== feed.workspace) continue;
    const latest = source.windows.get(id);
    if (!latest) continue;
    if (isCurrent(latest.revision, feed.windows.get(id)?.revision)) feed.windows.set(id, latest);
    if (source.attachments.size) continue;
    source.windows.delete(id);
    if (source.displayed === id) {
      clearTitles({ ...latest, tmux_window_name: source.name });
      source.displayed = undefined;
      source.revision = undefined;
    }
    reconcileAttachments(source, stableAgentPaneId(source.workspace, source.name));
  }
}

export function beginTerminalProgramAttach(
  workspace: string,
  name: string,
  view: object = defaultView,
) {
  const paneId = stableAgentPaneId(workspace, name);
  const feed = feedFor(workspace, name);
  // A retry supersedes only this view's previous callback and retains its verified window.
  const ticket: Attachment = {
    windowId: feed.attachments.get(view)?.windowId,
    received: false,
    legacyUpdate: false,
  };
  feed.attachments.set(view, ticket);
  return (status?: TerminalProgramStatus | null, revision?: number, windowId?: string | null) => {
    if (feed.attachments.get(view) !== ticket || feeds.get(paneId) !== feed) return;
    const detached = status === undefined && !windowId;
    if (!detached && ticket.received) return;
    const history = windowId ? physicalWindowHistory(workspace, windowId) : undefined;
    const missing = typeof history === "object" ? history : undefined;
    const invalidated = windowId && ticket.invalidWindows?.has(windowId);
    if (detached || invalidated) {
      feed.attachments.delete(view);
      releaseWindow(feed, ticket.windowId);
      reconcileAttachments(feed, paneId);
      if (invalidated) return "verify-window";
      return;
    }
    ticket.received = true;
    ticket.invalidWindows = undefined;
    const replay = missing?.replay;
    if (windowId && missing) {
      // A connection started after the host confirmed absence can verify a reused ID.
      for (const peer of feeds.values()) {
        if (peer.workspace !== workspace || peer.retired.get(windowId) !== missing) continue;
        peer.retired.delete(windowId);
        forgetWindowSnapshot(peer, windowId);
      }
      if (revision !== undefined) (feed.reusedAt ??= new Map()).set(windowId, revision);
    }
    const prior = ticket.windowId;
    ticket.windowId = windowId ?? undefined;
    if (prior && prior !== ticket.windowId) {
      const nativeName = feed.windows.get(prior)?.tmux_window_name;
      if (
        ticket.windowId &&
        !boundWindows(feed).has(prior) &&
        (!nativeName || nativeName === name)
      ) {
        markReplaced(feed, prior, revision);
      }
      releaseWindow(feed, prior);
    }
    const direct =
      status !== undefined && (revision !== undefined || !ticket.legacyUpdate)
        ? { status, revision }
        : undefined;
    if (ticket.windowId) {
      feed.retired.delete(ticket.windowId);
      adoptWindowReplay(feed, ticket.windowId);
      if (direct && isCurrent(revision, feed.direct.get(ticket.windowId)?.revision)) {
        feed.direct.set(ticket.windowId, direct);
      }
    }
    reconcileAttachments(feed, paneId);
    if (!ticket.windowId && !boundWindows(feed).size) restoreDirect(feed, paneId, direct);
    // This ACK and the replay now refer to the same physical window. Its new
    // incarnation's row revision bounds every title queued from the old server.
    if (revision !== undefined && replay?.revision !== undefined && replay.revision >= revision) {
      applyServerTerminalTitle(replay);
    }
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
  const id = update.tmux_window_id;
  if (id) {
    const history = physicalWindowHistory(workspace, id);
    // Filter before any alias can cache an old incarnation's title for a later mount.
    if (typeof history === "number" && !isCurrent(update.revision, history)) return;
    if (typeof history === "object") {
      // One withheld frame per confirmed miss, even when no view has mounted yet.
      if (update.revision !== undefined && isCurrent(update.revision, history.replay?.revision))
        history.replay = update;
      return;
    }
    for (const feed of feeds.values()) {
      if (feed.workspace !== workspace || !boundWindows(feed).has(id)) continue;
      bound = true;
      receivePaneTitle(feed, update);
    }
  }
  // Another PTY may be attaching under the native name. Buffer its frame until its ACK.
  const named = feeds.get(stableAgentPaneId(workspace, name));
  if (!bound || (id && named && !boundWindows(named).has(id) && named.attachments.size)) {
    receivePaneTitle(named ?? feedFor(workspace, name), update);
  }
}

function receivePaneTitle(feed: PaneFeed, update: TitleUpdate) {
  const paneId = stableAgentPaneId(feed.workspace, feed.name);
  const id = update.tmux_window_id;
  const owners = boundWindows(feed);
  if (id) {
    const retired = feed.retired.get(id);
    if (typeof retired === "number") {
      if (update.revision !== undefined && update.revision > retired) feed.retired.delete(id);
      else if (!owners.has(id)) return;
    }
    if (!isCurrent(update.revision, feed.windows.get(id)?.revision)) return;
    feed.windows.set(id, update);
    if (
      update.program_status !== undefined &&
      isCurrent(update.revision, feed.direct.get(id)?.revision)
    ) {
      feed.direct.delete(id);
    }
    if (owners.size > 1 || (owners.size && !owners.has(id))) return;
    if (!owners.size) {
      reconcileAttachments(feed, paneId);
      return;
    }
  } else if (owners.size || feed.windows.size) {
    return;
  }
  if (!isCurrent(update.revision, feed.revision)) return;
  feed.revision = update.revision;
  if (update.program_status !== undefined) {
    for (const ticket of feed.attachments.values()) ticket.legacyUpdate = true;
  }
  publishTitle({ ...update, tmux_window_name: feed.name });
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
