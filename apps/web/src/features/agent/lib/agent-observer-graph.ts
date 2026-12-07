import type {
  AgentActivity,
  AgentChildActivity,
  AgentLiveKind,
  AgentPendingPermission,
  AgentTodoItem,
  AgentTurn,
} from "@atmos/api-types/ws/dto/events";
import { childToolLine, isLeakedChildTurn } from "@/features/agent/lib/observer-conversation";
import type { AgentStatusRecord } from "@/features/agent/store/agent-status-store";
import type { Project } from "@/shared/types/domain";

export type ObserverNodeKind = "atmos" | "project" | "workspace" | "agent" | "subagent";

export type ObserverGraphNode = {
  id: string;
  parentId: string | null;
  kind: ObserverNodeKind;
  label: string;
  session?: AgentStatusRecord;
  activity?: AgentActivity;
  latestPrompt?: string;
  currentToolLine?: string;
  liveKind?: AgentLiveKind;
  pendingPermission?: AgentPendingPermission;
  todos: AgentTodoItem[];
  turnCount: number;
  visibleTurns: AgentTurn[];
  extraTurns: number;
  childCount: number;
  descendantCount: number;
  depth: number;
  todoSummary?: string;
  sideChat: boolean;
  chat: boolean;
  occupancy?: string;
  child?: AgentChildActivity;
  /** Subagent type, when the snapshot has one. Separate from `description`. */
  agentType?: string;
  /** Subagent description, when the snapshot has one. */
  description?: string;
};

export type ObserverGraphEdge = {
  id: string;
  source: string;
  target: string;
  kind: "owns" | "spawn";
  animated: boolean;
};

export type ObserverGraph = {
  nodes: ObserverGraphNode[];
  edges: ObserverGraphEdge[];
  /** Visible nodes plus cards hidden by a folded parent. Heights stay cached for expand. */
  knownIds: string[];
};

/** Any card with children can fold, including a subagent that spawned another. */
export function observerCardCanFold(
  node: Pick<ObserverGraphNode, "kind" | "descendantCount">,
): boolean {
  return node.descendantCount > 0;
}

/** A two-finger trackpad tap is a secondary click, then WebKit often emits a primary click. */
export const TRACKPAD_SECONDARY_CLICK_WINDOW_MS = 500;

export function isLeakedTrackpadClick(
  event: { button?: number; ctrlKey?: boolean },
  secondaryAt: number,
  now: number,
): boolean {
  if ((event.button ?? 0) !== 0) return true;
  if (event.ctrlKey) return true;
  return secondaryAt > 0 && now - secondaryAt < TRACKPAD_SECONDARY_CLICK_WINDOW_MS;
}

/** Finished agent cards can leave the graph. Computer, project, and workspace stay. */
export function observerCardCanRemove(
  node: Pick<ObserverGraphNode, "kind" | "occupancy" | "liveKind">,
): boolean {
  if (node.kind !== "agent") return false;
  if (node.occupancy === "running" || node.occupancy === "permission_request") return false;
  if (node.liveKind && node.liveKind !== "idle") return false;
  return true;
}

/** Default Agent Observer card idle timeout. Matches Agent State idle cleanup. */
export const OBSERVER_SESSION_TIMEOUT_MINS_DEFAULT = 30;

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

export type ObserverLastActiveBucket =
  | { kind: "justNow" }
  | { kind: "minutes"; count: number }
  | { kind: "hours"; count: number }
  | { kind: "days"; count: number };

function stampMs(value: string | null | undefined): number | null {
  if (!value) return null;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}

/**
 * A lead leaves the observer once its own clock is older than `timeoutMins`.
 * Activity `last_event_at` wins when it parses. Otherwise the occupancy
 * timestamp is the clock. No parseable stamp keeps the card. Timeout <= 0
 * never expires. Subagents are not checked on their own.
 */
export function observerMemberExpired(
  session: { timestamp?: string | null } | undefined,
  activity: { last_event_at?: string | null } | undefined,
  timeoutMins: number,
  now: number,
): boolean {
  if (!Number.isFinite(timeoutMins) || timeoutMins <= 0 || !Number.isFinite(now)) return false;
  const activityStamp = stampMs(activity?.last_event_at);
  const sessionStamp = stampMs(session?.timestamp);
  const last = activityStamp ?? sessionStamp;
  if (last == null) return false;
  return now - last > timeoutMins * MINUTE_MS;
}

/** Clock shown on an agent or subagent card. Group cards have none. */
export function observerCardLastActiveAt(
  node: Pick<ObserverGraphNode, "kind" | "activity" | "session" | "child">,
): string | undefined {
  if (node.kind === "subagent") {
    return (
      node.child?.last_event_at ||
      node.activity?.last_event_at ||
      node.session?.timestamp ||
      undefined
    );
  }
  if (node.kind === "agent") {
    return node.activity?.last_event_at || node.session?.timestamp || undefined;
  }
  return undefined;
}

export function observerLastActiveBucket(
  iso: string | undefined,
  now: number,
): ObserverLastActiveBucket | null {
  const ms = stampMs(iso);
  if (ms == null || !Number.isFinite(now)) return null;
  const delta = Math.max(0, now - ms);
  if (delta < MINUTE_MS) return { kind: "justNow" };
  if (delta < HOUR_MS) return { kind: "minutes", count: Math.floor(delta / MINUTE_MS) };
  if (delta < DAY_MS) return { kind: "hours", count: Math.floor(delta / HOUR_MS) };
  return { kind: "days", count: Math.floor(delta / DAY_MS) };
}

const VISIBLE_TURNS = 8;

function formatToolLine(tool: { name: string; detail?: string | null }): string {
  const detail = tool.detail?.trim();
  return detail ? `${tool.name} ${detail}` : tool.name;
}

export function toolLineText(activity: AgentActivity | undefined): string | undefined {
  if (!activity) return undefined;
  if (activity.current_tool) return formatToolLine(activity.current_tool);
  const tools = activity.turns?.length
    ? (activity.turns[activity.turns.length - 1]?.tools ?? [])
    : [];
  const pending = [...tools].reverse().find((tool) => tool.state === "pending");
  if (pending) return formatToolLine(pending);
  const todo = (activity.todos ?? []).find((item) => {
    const status = item.status.trim().toLowerCase();
    return status === "in_progress" || status === "in-progress" || status === "pending";
  });
  const todoText = todo?.content?.trim();
  return todoText || undefined;
}

export function latestTurnPrompt(activity: AgentActivity | undefined): string | undefined {
  const turn = activity?.turns?.length ? activity.turns[activity.turns.length - 1] : undefined;
  const prompt = turn?.prompt?.trim();
  return prompt || undefined;
}

export function todoSummary(activity: AgentActivity | undefined): string | undefined {
  const todos = activity?.todos ?? [];
  if (!todos.length) return undefined;
  const done = todos.filter((t) => t.status === "completed" || t.status === "cancelled").length;
  return `${done}/${todos.length}`;
}

export function sessionFromActivity(activity: AgentActivity): AgentStatusRecord {
  return {
    session_id: activity.session_id,
    tool: activity.tool,
    state: activity.last_state,
    timestamp: activity.last_event_at,
    project_path: activity.project_path,
    context_id: activity.context_id,
    pane_id: activity.pane_id,
    terminal_kind: activity.terminal_kind,
    side_chat_id: activity.side_chat_id,
    source_pane_id: activity.source_pane_id,
    surface: activity.surface,
    surface_id: activity.surface_id,
    space_id: activity.space_id,
    provider_id: activity.provider_id,
  };
}

function resolveParentIds(
  session: { context_id?: string | null; project_path?: string | null },
  projects: Project[],
): { projectId: string; workspaceId: string | null } {
  const contextId = session.context_id?.trim() || "";
  for (const project of projects) {
    const workspace = project.workspaces.find((w) => w.id === contextId);
    if (workspace) {
      return { projectId: project.id, workspaceId: workspace.id };
    }
  }
  for (const project of projects) {
    if (project.id === contextId) {
      return { projectId: project.id, workspaceId: null };
    }
  }
  const path = session.project_path?.trim() || "";
  if (path) {
    for (const project of projects) {
      const root = project.mainFilePath?.replace(/\/$/, "") ?? "";
      if (root && (path === root || path.startsWith(`${root}/`))) {
        return { projectId: project.id, workspaceId: null };
      }
    }
  }
  return { projectId: "unassigned", workspaceId: null };
}

export function buildObserverGraph({
  projects,
  sessions,
  activity,
  collapsedIds,
  expandedAgentIds,
  computerName,
  sessionTimeoutMins,
  now = Date.now(),
}: {
  projects: Project[];
  sessions: Iterable<AgentStatusRecord>;
  activity: Iterable<AgentActivity>;
  collapsedIds: Set<string>;
  expandedAgentIds: Set<string>;
  computerName?: string;
  /** Minutes without activity before a lead card leaves. Omit to keep every member. */
  sessionTimeoutMins?: number;
  /** Epoch milliseconds for the inactivity check. */
  now?: number;
}): ObserverGraph {
  const sessionMap = new Map<string, AgentStatusRecord>();
  for (const session of sessions) {
    sessionMap.set(session.session_id, session);
  }
  const activityMap = new Map<string, AgentActivity>();
  for (const record of activity) {
    activityMap.set(record.session_id, record);
  }

  const memberIds = new Set<string>();
  for (const id of sessionMap.keys()) memberIds.add(id);
  for (const [id, record] of activityMap) {
    if ((record.turns?.length ?? 0) >= 1) memberIds.add(id);
  }

  const nodes: ObserverGraphNode[] = [
    {
      id: "atmos",
      parentId: null,
      kind: "atmos",
      label: computerName?.trim() || "Atmos",
      todos: [],
      turnCount: 0,
      visibleTurns: [],
      extraTurns: 0,
      childCount: 0,
      descendantCount: 0,
      depth: 0,
      sideChat: false,
      chat: false,
    },
  ];
  const edges: ObserverGraphEdge[] = [];
  const projectIds = new Set<string>();
  const workspaceIds = new Set<string>();

  const members: Array<{
    sessionId: string;
    session?: AgentStatusRecord;
    activity?: AgentActivity;
    projectId: string;
    workspaceId: string | null;
  }> = [];

  for (const sessionId of memberIds) {
    const session = sessionMap.get(sessionId);
    const record = activityMap.get(sessionId);
    if (
      !session?.program_status &&
      sessionTimeoutMins != null &&
      observerMemberExpired(session, record, sessionTimeoutMins, now)
    ) {
      continue;
    }
    const bind = session ?? (record ? sessionFromActivity(record) : null);
    if (!bind) continue;
    const parent = resolveParentIds(bind, projects);
    members.push({
      sessionId,
      session,
      activity: record,
      projectId: parent.projectId,
      workspaceId: parent.workspaceId,
    });
  }

  const projectLabel = (id: string) => {
    if (id === "unassigned") return "Unassigned";
    return projects.find((p) => p.id === id)?.name ?? id;
  };
  const workspaceLabel = (id: string) => {
    for (const project of projects) {
      const workspace = project.workspaces.find((w) => w.id === id);
      if (workspace) return workspace.branch || workspace.name || id;
    }
    return id;
  };

  for (const member of members) {
    const projectNodeId = `project:${member.projectId}`;
    if (!projectIds.has(member.projectId)) {
      projectIds.add(member.projectId);
      nodes.push({
        id: projectNodeId,
        parentId: "atmos",
        kind: "project",
        label: projectLabel(member.projectId),
        todos: [],
        turnCount: 0,
        visibleTurns: [],
        extraTurns: 0,
        childCount: 0,
        descendantCount: 0,
        depth: 1,
        sideChat: false,
        chat: false,
      });
      edges.push({
        id: `e-atmos-${projectNodeId}`,
        source: "atmos",
        target: projectNodeId,
        kind: "owns",
        animated: false,
      });
    }
    let parentId = projectNodeId;
    if (member.workspaceId) {
      const workspaceNodeId = `workspace:${member.workspaceId}`;
      if (!workspaceIds.has(member.workspaceId)) {
        workspaceIds.add(member.workspaceId);
        nodes.push({
          id: workspaceNodeId,
          parentId: projectNodeId,
          kind: "workspace",
          label: workspaceLabel(member.workspaceId),
          todos: [],
          turnCount: 0,
          visibleTurns: [],
          extraTurns: 0,
          childCount: 0,
          descendantCount: 0,
          depth: 2,
          sideChat: false,
          chat: false,
        });
        edges.push({
          id: `e-${projectNodeId}-${workspaceNodeId}`,
          source: projectNodeId,
          target: workspaceNodeId,
          kind: "owns",
          animated: false,
        });
      }
      parentId = workspaceNodeId;
    }

    const agentId = `agent:${member.sessionId}`;
    const record = member.activity;
    const children = dedupeNamedChildren(record?.children ?? []);
    const reported = sessionState(member.session, record);
    const childLive = children.some(
      (child) => child.state === "running" || child.state === "permission_request",
    );
    const leadRunning = childLive && reported !== "permission_request";
    const turns = (record?.turns ?? []).filter((turn) => !isLeakedChildTurn(turn, children));
    const visibleTurns = [...turns].reverse().slice(0, VISIBLE_TURNS);
    const extraTurns = Math.max(0, turns.length - VISIBLE_TURNS) + (record?.turns_omitted ?? 0);
    const session = member.session ?? (record ? sessionFromActivity(record) : undefined);
    const sideChat = Boolean(session?.side_chat_id || session?.terminal_kind === "side_chat");
    const chat = session?.surface === "chat" || Boolean(session?.session_id?.startsWith("chat:"));
    nodes.push({
      id: agentId,
      parentId,
      kind: "agent",
      label: session?.tool ?? record?.tool ?? member.sessionId,
      session,
      activity: record,
      latestPrompt: turns.at(-1)?.prompt.trim() || undefined,
      currentToolLine: toolLineText(record),
      liveKind:
        leadRunning && (record?.live_kind == null || record.live_kind === "idle")
          ? "working"
          : record?.live_kind,
      pendingPermission:
        reported === "permission_request" ? (record?.pending_permission ?? undefined) : undefined,
      todos: record?.todos ?? [],
      turnCount: turns.length,
      visibleTurns: expandedAgentIds.has(agentId) ? visibleTurns : [],
      extraTurns: expandedAgentIds.has(agentId) ? extraTurns : 0,
      childCount: children.length,
      descendantCount: children.length,
      depth: parentId.startsWith("workspace:") ? 3 : 2,
      todoSummary: todoSummary(record),
      sideChat,
      chat,
      occupancy: leadRunning ? "running" : reported,
    });
    edges.push({
      id: `e-${parentId}-${agentId}`,
      source: parentId,
      target: agentId,
      kind: "owns",
      animated: false,
    });

    const childrenByChildId = new Map(children.map((child) => [child.child_id, child]));
    const baseChildDepth = parentId.startsWith("workspace:") ? 4 : 3;
    for (const child of children) {
      const childId = `child:${member.sessionId}:${child.child_id}`;
      const spawnParentId = subagentParentId(member.sessionId, agentId, child, childrenByChildId);
      nodes.push({
        id: childId,
        parentId: spawnParentId,
        kind: "subagent",
        label: child.name || child.child_id,
        session,
        activity: record,
        currentToolLine: childToolLine(child),
        latestPrompt: child.prompt?.trim() || undefined,
        liveKind: child.live_kind,
        pendingPermission:
          child.state === "permission_request"
            ? (record?.pending_permission ?? undefined)
            : undefined,
        todos: [],
        turnCount: 0,
        visibleTurns: [],
        extraTurns: 0,
        childCount: 0,
        descendantCount: 0,
        depth: baseChildDepth + subagentNestDepth(child, childrenByChildId),
        sideChat: false,
        chat: false,
        occupancy: child.state,
        child,
        agentType: child.agent_type?.trim() || undefined,
        description: child.description?.trim() || undefined,
      });
      edges.push({
        id: `e-${spawnParentId}-${childId}`,
        source: spawnParentId,
        target: childId,
        kind: "spawn",
        animated: false,
      });
    }
  }

  const childrenById = new Map<string, string[]>();
  const parentById = new Map<string, string | null>();
  for (const node of nodes) {
    parentById.set(node.id, node.parentId);
    if (!node.parentId) continue;
    const list = childrenById.get(node.parentId) ?? [];
    list.push(node.id);
    childrenById.set(node.parentId, list);
  }

  function descendantCountOf(id: string): number {
    const kids = childrenById.get(id) ?? [];
    let total = kids.length;
    for (const kid of kids) total += descendantCountOf(kid);
    return total;
  }

  function hiddenByCollapse(id: string): boolean {
    let parent = parentById.get(id) ?? null;
    while (parent) {
      if (collapsedIds.has(parent)) return true;
      parent = parentById.get(parent) ?? null;
    }
    return false;
  }

  for (const node of nodes) {
    node.childCount = (childrenById.get(node.id) ?? []).length;
    node.descendantCount = descendantCountOf(node.id);
  }

  const visibleNodes = nodes.filter((node) => !hiddenByCollapse(node.id));
  const visibleIds = new Set(visibleNodes.map((node) => node.id));
  const visibleEdges = edges.filter(
    (edge) => visibleIds.has(edge.source) && visibleIds.has(edge.target),
  );

  return {
    nodes: visibleNodes,
    edges: visibleEdges,
    knownIds: nodes.map((node) => node.id),
  };
}

export function observerNodeHeight(
  node: Pick<
    ObserverGraphNode,
    "id" | "kind" | "visibleTurns" | "extraTurns" | "todos" | "agentType" | "description"
  >,
  expandedAgentIds?: ReadonlySet<string>,
): number {
  if (node.kind === "subagent") return 128;
  if (node.kind === "agent") {
    const extra = expandedAgentIds?.has(node.id)
      ? Math.min(node.visibleTurns.length, 6) * 22 + (node.extraTurns > 0 ? 18 : 0)
      : 0;
    const todos = node.todos.length > 0 ? 28 : 0;
    return 136 + extra + todos;
  }
  return 112;
}

/** Keep React Flow's measured box when a layout pass replaces the node object. */
export function preserveMeasuredNodes<
  T extends { id: string; measured?: { width?: number; height?: number } },
>(current: readonly T[], next: readonly T[]): T[] {
  if (current.length === 0) return next as T[];
  const measuredById = new Map<string, { width: number; height: number }>();
  for (const node of current) {
    const width = node.measured?.width;
    const height = node.measured?.height;
    if (width != null && width > 0 && height != null && height > 0) {
      measuredById.set(node.id, { width, height });
    }
  }
  if (measuredById.size === 0) return next as T[];
  return next.map((node) => {
    const width = node.measured?.width;
    const height = node.measured?.height;
    if (width != null && width > 0 && height != null && height > 0) return node;
    const measured = measuredById.get(node.id);
    if (!measured) return node;
    return { ...node, measured };
  });
}

export function layoutObserverGraph(
  graph: ObserverGraph,
  expandedAgentIds: Set<string>,
  measuredHeights?: ReadonlyMap<string, number>,
): Map<string, { x: number; y: number }> {
  const children = new Map<string, string[]>();
  for (const node of graph.nodes) {
    if (!node.parentId) continue;
    const list = children.get(node.parentId) ?? [];
    list.push(node.id);
    children.set(node.parentId, list);
  }
  const byId = new Map(graph.nodes.map((node) => [node.id, node]));
  const positions = new Map<string, { x: number; y: number }>();
  const NODE_WIDTH = 288;
  const GAP_X = 96;
  const GAP_Y = 48;

  function height(id: string): number {
    const measured = measuredHeights?.get(id);
    if (measured != null && measured > 0) return measured;
    const node = byId.get(id);
    if (!node) return 108;
    return observerNodeHeight(node, expandedAgentIds);
  }

  function subtreeHeight(id: string): number {
    const kids = children.get(id) ?? [];
    if (!kids.length) return height(id);
    const sum = kids.reduce((acc, kid) => acc + subtreeHeight(kid), 0) + GAP_Y * (kids.length - 1);
    return Math.max(height(id), sum);
  }

  function place(id: string, x: number, y: number) {
    const tall = subtreeHeight(id);
    const h = height(id);
    positions.set(id, { x, y: y + tall / 2 - h / 2 });
    const kids = children.get(id) ?? [];
    let cursor = y;
    const childX = x + NODE_WIDTH + GAP_X;
    for (const kid of kids) {
      const kidH = subtreeHeight(kid);
      place(kid, childX, cursor);
      cursor += kidH + GAP_Y;
    }
  }

  place("atmos", 0, 0);
  return positions;
}

export function observerLayoutShiftToAnchor(
  layout: Map<string, { x: number; y: number }>,
  nodeId: string,
  keep: { x: number; y: number },
): { x: number; y: number } {
  const pos = layout.get(nodeId);
  if (!pos) return { x: 0, y: 0 };
  return { x: keep.x - pos.x, y: keep.y - pos.y };
}

export function applyObserverLayoutShift(
  layout: Map<string, { x: number; y: number }>,
  shift: { x: number; y: number },
): Map<string, { x: number; y: number }> {
  if (shift.x === 0 && shift.y === 0) return layout;
  const next = new Map<string, { x: number; y: number }>();
  for (const [id, pos] of layout) {
    next.set(id, { x: pos.x + shift.x, y: pos.y + shift.y });
  }
  return next;
}

function sessionState(
  session: { state?: string } | undefined,
  record: AgentActivity | undefined,
): string | undefined {
  return session?.state ?? record?.last_state;
}

function subagentParentId(
  sessionId: string,
  agentId: string,
  child: AgentChildActivity,
  byId: ReadonlyMap<string, AgentChildActivity>,
): string {
  const parent = child.parent_child_id?.trim();
  if (!parent || parent === child.child_id || !byId.has(parent)) return agentId;
  return `child:${sessionId}:${parent}`;
}

function subagentNestDepth(
  child: AgentChildActivity,
  byId: ReadonlyMap<string, AgentChildActivity>,
): number {
  let depth = 0;
  let parent = child.parent_child_id?.trim();
  const seen = new Set<string>([child.child_id]);
  while (parent && byId.has(parent) && !seen.has(parent)) {
    seen.add(parent);
    depth += 1;
    if (depth > 8) break;
    parent = byId.get(parent)?.parent_child_id?.trim();
  }
  return depth;
}

/** Identity is the child id. A shared type or description does not merge cards. */
export function dedupeNamedChildren(children: AgentChildActivity[]): AgentChildActivity[] {
  return children;
}

export function permissionActionLine(
  permission: AgentPendingPermission | undefined,
): string | undefined {
  if (!permission) return undefined;
  const question = permission.questions?.find((item) => item.prompt.trim())?.prompt.trim();
  if (question) return question;
  const description = permission.description.trim();
  if (description && description !== permission.tool) return description;
  const tool = permission.tool.trim();
  return tool || undefined;
}

/**
 * Idle lead card body. The turn prompt wins. A chat whose turn never stored
 * the text still has that message as its session title. The agent name is not
 * a prompt.
 */
export function observerLeadPrompt(
  latestPrompt: string | undefined,
  sessionTitle: string | undefined,
  agentName: string,
): string | undefined {
  const prompt = latestPrompt?.trim();
  if (prompt) return prompt;
  const title = sessionTitle?.trim();
  if (!title || title === agentName.trim()) return undefined;
  return title;
}

export function observerLiveHeadline(input: {
  occupancy?: string;
  liveKind?: AgentLiveKind;
  currentToolLine?: string;
  latestPrompt?: string;
  fallback: string;
  pendingPermission?: AgentPendingPermission;
  labels: { thinking: string; streaming: string; working: string };
}): string {
  const permission = permissionActionLine(input.pendingPermission);
  if (input.occupancy === "permission_request" || input.liveKind === "permission") {
    return permission || input.currentToolLine || input.labels.working;
  }
  if (input.liveKind === "thinking") return input.labels.thinking;
  if (input.liveKind === "streaming") return input.labels.streaming;
  if (input.liveKind === "tool" && input.currentToolLine) return input.currentToolLine;
  const running = input.occupancy === "running" || input.liveKind === "working";
  if (running && !input.liveKind && input.currentToolLine) return input.currentToolLine;
  if (input.liveKind === "tool") return input.currentToolLine || input.labels.working;
  if (running) return input.labels.working;
  return input.latestPrompt || input.fallback;
}

/** Card title is type · description. A live tool name must not replace it. */
export function subagentCardTitle(
  node: Pick<ObserverGraphNode, "label" | "agentType" | "description" | "child">,
): string {
  const type = node.agentType?.trim() || "";
  const description = node.description?.trim() || "";
  if (type && description && type.toLowerCase() !== description.toLowerCase()) {
    return `${type} · ${description}`;
  }
  if (type) return type;
  if (description) return description;
  return node.child?.name?.trim() || node.label;
}

export function observerNodeTitle(node: ObserverGraphNode, sessionTitle?: string | null): string {
  if (node.kind === "agent") {
    const titled = sessionTitle?.trim();
    if (titled) return titled;
    return node.label;
  }
  if (node.kind === "subagent") return subagentCardTitle(node);
  return node.label;
}
