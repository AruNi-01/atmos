import { reportedAgentLabel, resolveReportedProgramAgent } from "@atmos/shared/terminal";
import type { AgentOccupancy } from "@atmos/api-types/ws/dto/events";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";
import { MOBILE_TERMINAL_AGENTS } from "../terminal/mobile-terminal-agents";
import type { SessionPrState } from "./pick-branch-pr";

export const SESSION_BUCKETS = ["permission", "attention", "running", "done"] as const;

export type SessionBucket = (typeof SESSION_BUCKETS)[number];

export const SESSION_BUCKET_LABEL: Record<SessionBucket, string> = {
  permission: "Need permission",
  attention: "Need attention",
  running: "Running",
  done: "Done",
};

const RECENT_LIMIT = 8;

export type SessionInboxCard = {
  bucket: SessionBucket;
  label: string;
  count: number;
};

export type SessionInboxCandidate = {
  id: string;
  workspaceId: string;
  label?: string | null;
  sessionId?: string | null;
  tmuxWindowName?: string | null;
  sessionTitle?: string | null;
  dynamicTitle?: string | null;
  projectName?: string | null;
  workspaceName?: string | null;
  branch?: string | null;
};

export type SessionInboxSnapshot = {
  program_status?: TerminalProgramStatus | null;
  provider_id?: string | null;
  session_id: string;
  surface: string;
  group_key: string;
  state?: AgentOccupancy | null;
  updated_at: string;
  context_id?: string | null;
  surface_id?: string | null;
  tool?: string | null;
  /** Chat title from the status snapshot. Terminal rows leave this empty. */
  title?: string | null;
};

export type SessionInboxWorkspace = {
  id: string;
  projectName?: string | null;
  workspaceName?: string | null;
  branch?: string | null;
};

export type SessionInboxProject = {
  id: string;
  name: string;
};

export type SessionInboxRow = {
  programStatus?: TerminalProgramStatus;
  id: string;
  bucket: SessionBucket;
  title: string;
  /** Chat title is still loading. The row shows a skeleton instead of a placeholder word. */
  titlePending?: boolean;
  updatedAt: string | null;
  projectName: string | null;
  /** Stable project id for a project-scoped session. */
  projectId?: string | null;
  workspaceName: string | null;
  branch: string | null;
  /** Staged plus unstaged line additions for this row's workspace. */
  additions?: number;
  /** Staged plus unstaged line deletions for this row's workspace. */
  deletions?: number;
  prState: SessionPrState | null;
  projectScoped: boolean;
  workspaceId: string | null;
  terminalCandidateId: string | null;
  /** Terminal panes open the terminal. Chat snapshots open that chat. */
  kind: "terminal" | "chat";
  /** Agent id for the row icon. Null until the session reports a tool. */
  agentId: string | null;
  chatId: string | null;
  /** Catalog key for `agent_session_archive`. Null when the pane never reported status. */
  archiveSessionId: string | null;
};

export type SessionInboxInput = {
  candidates: SessionInboxCandidate[];
  snapshots: SessionInboxSnapshot[];
  workspaces?: SessionInboxWorkspace[];
  projects?: SessionInboxProject[];
  archivedWorkspaceIds?: string[];
  /** Saved chat titles keyed by chat id. */
  chatTitles?: Readonly<Record<string, string>>;
  /** Chat provider ids keyed by chat id, used when the status snapshot has no tool. */
  chatProviders?: Readonly<Record<string, string>>;
  /** True until the chat-title request has settled. Missing titles stay blank, not "Chat". */
  chatTitlesPending?: boolean;
};

export type SessionWorkspaceRecord = {
  id: string;
  projectName: string | null;
  /** Set for a project-scoped session so same-named projects stay distinct. */
  projectId: string | null;
  workspaceName: string | null;
  branch: string;
  localPath: string;
  githubOwner: string | null;
  githubRepo: string | null;
};

type SessionBootstrapLike = {
  projects?: ReadonlyArray<{
    guid: string;
    name: string;
    is_deleted?: boolean;
  }>;
  workspaces_by_project?: Record<
    string,
    ReadonlyArray<{
      guid: string;
      project_guid?: string;
      name: string;
      display_name?: string | null;
      branch?: string | null;
      local_path?: string | null;
      is_archived?: boolean;
      is_deleted?: boolean;
      github_pr?: { owner?: string | null; repo?: string | null } | null;
    }>
  >;
};

export function isSessionBucket(value: string): value is SessionBucket {
  return (SESSION_BUCKETS as readonly string[]).includes(value);
}

export function sessionBucketTitle(value: string): string {
  return isSessionBucket(value) ? SESSION_BUCKET_LABEL[value] : "Session";
}

export function sessionWorkspaceSources(bootstrap: SessionBootstrapLike | null | undefined): {
  active: SessionWorkspaceRecord[];
  archivedIds: string[];
  projects: SessionInboxProject[];
} {
  if (!bootstrap) return { active: [], archivedIds: [], projects: [] };

  const projectNameById = new Map(
    (bootstrap.projects ?? []).map((project) => [project.guid, project.name]),
  );
  const projects = (bootstrap.projects ?? [])
    .filter((project) => !project.is_deleted)
    .map((project) => ({ id: project.guid, name: project.name }));
  const active: SessionWorkspaceRecord[] = [];
  const archivedIds: string[] = [];

  for (const [projectId, workspaces] of Object.entries(bootstrap.workspaces_by_project ?? {})) {
    for (const workspace of workspaces ?? []) {
      if (workspace.is_archived) {
        archivedIds.push(workspace.guid);
        continue;
      }
      if (workspace.is_deleted) continue;
      const projectKey = workspace.project_guid || projectId;
      active.push({
        id: workspace.guid,
        projectId: workspace.project_guid || projectId,
        projectName: projectNameById.get(projectKey) ?? projectNameById.get(projectId) ?? null,
        workspaceName: clean(workspace.display_name) ?? clean(workspace.name),
        branch: workspace.branch ?? "",
        localPath: workspace.local_path ?? "",
        githubOwner: clean(workspace.github_pr?.owner),
        githubRepo: clean(workspace.github_pr?.repo),
      });
    }
  }

  return { active, archivedIds, projects };
}

export function joinSessionRows(input: SessionInboxInput): SessionInboxRow[] {
  const archived = new Set(input.archivedWorkspaceIds ?? []);
  const workspaceById = new Map(
    (input.workspaces ?? []).map((workspace) => [workspace.id, workspace]),
  );
  const projectById = new Map((input.projects ?? []).map((project) => [project.id, project]));
  const candidateByPane = new Map<string, SessionInboxCandidate>();
  const candidateBySession = new Map<string, SessionInboxCandidate>();

  for (const candidate of input.candidates) {
    if (archived.has(candidate.workspaceId)) continue;
    const pane = paneKey(candidate);
    if (pane && !candidateByPane.has(pane)) candidateByPane.set(pane, candidate);
    const sessionId = clean(candidate.sessionId);
    if (sessionId && !candidateBySession.has(sessionId))
      candidateBySession.set(sessionId, candidate);
  }

  const rows: SessionInboxRow[] = [];
  const snapshots = [...input.snapshots].sort((left, right) =>
    left.session_id.localeCompare(right.session_id),
  );

  for (const snapshot of snapshots) {
    if (snapshot.surface !== "terminal" && snapshot.surface !== "chat") continue;
    const sessionId = clean(snapshot.session_id);
    if (!sessionId) continue;
    const contextId = clean(snapshot.context_id);
    if (contextId && archived.has(contextId)) continue;

    if (snapshot.surface === "chat") {
      const chatId =
        clean(snapshot.surface_id) ??
        (sessionId.startsWith("chat:") ? clean(sessionId.slice("chat:".length)) : null);
      const workspace = contextId ? workspaceById.get(contextId) : undefined;
      // context_id is the workspace guid, or the project guid for a main-checkout chat.
      const project = !workspace && contextId ? projectById.get(contextId) : undefined;
      if (!chatId || (!workspace && !project)) continue;
      const knownTitle = input.chatTitles?.[chatId]?.trim() || clean(snapshot.title) || "";
      rows.push({
        id: sessionId,
        bucket: asBucket(snapshot.group_key),
        title: knownTitle,
        titlePending: knownTitle.length === 0 && input.chatTitlesPending === true,
        updatedAt: snapshot.updated_at,
        projectName: clean(workspace?.projectName) ?? clean(project?.name),
        projectId: project?.id ?? null,
        workspaceName: clean(workspace?.workspaceName),
        branch: clean(workspace?.branch),
        prState: null,
        projectScoped: !workspace,
        workspaceId: workspace?.id ?? null,
        terminalCandidateId: null,
        kind: "chat",
        agentId: clean(snapshot.tool) ?? clean(input.chatProviders?.[chatId]),
        chatId,
        archiveSessionId: sessionId,
      });
      continue;
    }

    const surfaceId = clean(snapshot.surface_id);
    const candidate =
      candidateBySession.get(sessionId) ??
      candidateByPane.get(sessionId) ??
      (surfaceId
        ? (candidateBySession.get(surfaceId) ?? candidateByPane.get(surfaceId))
        : undefined);
    const workspaceFromContext = contextId ? workspaceById.get(contextId) : undefined;
    const project = !workspaceFromContext && contextId ? projectById.get(contextId) : undefined;
    const workspaceId = candidate?.workspaceId ?? workspaceFromContext?.id ?? null;
    if (workspaceId && archived.has(workspaceId)) continue;
    const workspace = workspaceId ? workspaceById.get(workspaceId) : undefined;
    if (!candidate && !workspace && !project) continue;
    const openId = candidate?.id ?? sessionId;
    const reportedId =
      snapshot.program_status &&
      (clean(snapshot.provider_id) ?? clean(snapshot.program_status.app));
    const agentLabel = reportedId
      ? (reportedAgentLabel(reportedId) ??
        resolveReportedProgramAgent(reportedId, MOBILE_TERMINAL_AGENTS)?.label ??
        clean(snapshot.program_status?.app) ??
        reportedId)
      : undefined;
    rows.push({
      id: openId,
      ...(snapshot.program_status && {
        programStatus:
          snapshot.state === "permission_request"
            ? { ...snapshot.program_status, state: "blocked" as const, kind: "permission" as const }
            : snapshot.program_status,
      }),
      bucket: asBucket(snapshot.group_key),
      title: terminalRowTitle(sessionId, candidate, agentLabel),
      updatedAt: snapshot.updated_at,
      projectName:
        clean(candidate?.projectName) ?? clean(workspace?.projectName) ?? clean(project?.name),
      projectId: project?.id ?? null,
      workspaceName: clean(candidate?.workspaceName) ?? clean(workspace?.workspaceName),
      branch: clean(candidate?.branch) ?? clean(workspace?.branch),
      prState: null,
      projectScoped: Boolean(project) && !workspace,
      workspaceId,
      terminalCandidateId: openId,
      kind: "terminal",
      agentId: (snapshot.program_status && clean(snapshot.provider_id)) || clean(snapshot.tool),
      chatId: null,
      archiveSessionId: sessionId,
    });
  }

  return rows;
}

export function sessionInboxCards(rows: SessionInboxRow[]): SessionInboxCard[] {
  return SESSION_BUCKETS.map((bucket) => ({
    bucket,
    label: SESSION_BUCKET_LABEL[bucket],
    count: rows.filter((row) => row.bucket === bucket).length,
  }));
}

export function recentSessionRows(
  rows: SessionInboxRow[],
  limit = RECENT_LIMIT,
): SessionInboxRow[] {
  return rows
    .filter(hasTimedRow)
    .sort((left, right) => {
      const delta = updatedAtMillis(right.updatedAt) - updatedAtMillis(left.updatedAt);
      if (delta !== 0) return delta;
      return right.id.localeCompare(left.id);
    })
    .slice(0, limit);
}

export function filterSessionRows(
  rows: SessionInboxRow[],
  bucket: SessionBucket,
): SessionInboxRow[] {
  return rows.filter((row) => row.bucket === bucket);
}

/** Newest activity first. Ties break on id so a page stays in one order. */
export function sortSessionRowsByRecency(rows: readonly SessionInboxRow[]): SessionInboxRow[] {
  return [...rows].sort((left, right) => {
    const delta = updatedAtMillis(right.updatedAt ?? "") - updatedAtMillis(left.updatedAt ?? "");
    if (delta !== 0) return delta;
    return right.id.localeCompare(left.id);
  });
}

/** Catalog id used for pin, archive, and delete. */
export function sessionPinId(row: SessionInboxRow): string {
  return row.archiveSessionId ?? row.id;
}

/** Pinned rows keep the saved order. Everyone else stays in the original order. */
export function orderPinnedRows<T>(
  rows: readonly T[],
  pinnedIds: readonly string[],
  idOf: (row: T) => string,
): T[] {
  if (pinnedIds.length === 0 || rows.length === 0) return [...rows];
  const byId = new Map<string, T>();
  for (const row of rows) byId.set(idOf(row), row);
  const pinned = new Set<string>();
  const ordered: T[] = [];
  for (const id of pinnedIds) {
    const row = byId.get(id);
    if (!row || pinned.has(id)) continue;
    pinned.add(id);
    ordered.push(row);
  }
  if (pinned.size === 0) return [...rows];
  for (const row of rows) {
    if (pinned.has(idOf(row))) continue;
    ordered.push(row);
  }
  return ordered;
}

export function buildSessionInbox(input: SessionInboxInput) {
  const rows = joinSessionRows(input);
  return {
    rows,
    cards: sessionInboxCards(rows),
    recent: recentSessionRows(rows),
  };
}

function asBucket(value: string): SessionBucket {
  return isSessionBucket(value) ? value : "done";
}

function terminalRowTitle(
  sessionId: string,
  candidate: SessionInboxCandidate | undefined,
  agentLabel?: string,
): string {
  if (candidate) {
    const titled = candidateTitle(candidate);
    if (titled !== "Terminal") return titled;
  }
  const windowName = windowNameFromSessionId(sessionId);
  if (windowName && !/^\d+$/.test(windowName)) return windowName;
  return agentLabel || "Terminal";
}

function windowNameFromSessionId(sessionId: string): string {
  const colon = sessionId.indexOf(":");
  if (colon < 0) return sessionId.trim();
  return sessionId.slice(colon + 1).trim();
}

function candidateTitle(candidate: SessionInboxCandidate): string {
  return (
    clean(candidate.sessionTitle) ??
    clean(candidate.dynamicTitle) ??
    readableWindowLabel(candidate.label) ??
    readableWindowLabel(candidate.tmuxWindowName) ??
    "Terminal"
  );
}

function readableWindowLabel(value: string | null | undefined): string | null {
  const label = clean(value);
  if (!label || /^\d+$/.test(label)) return null;
  if (/^[0-9a-f-]{16,}$/i.test(label)) return null;
  return label;
}

function paneKey(candidate: SessionInboxCandidate): string | null {
  const workspaceId = clean(candidate.workspaceId);
  const windowName = clean(candidate.tmuxWindowName);
  if (!workspaceId || !windowName) return null;
  return `${workspaceId}:${windowName}`;
}

function clean(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function hasTimedRow(row: SessionInboxRow): row is SessionInboxRow & { updatedAt: string } {
  return typeof row.updatedAt === "string" && row.updatedAt.trim().length > 0;
}

function updatedAtMillis(value: string): number {
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : 0;
}
