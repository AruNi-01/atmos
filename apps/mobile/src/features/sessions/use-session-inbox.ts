import { useCallback, useEffect, useMemo, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useFocusEffect, useIsFocused } from "expo-router";
import type { MobileWsClient } from "@/api/mobile-ws-client";
import { terminalPaneSnapshots } from "@/api/terminal-pane-snapshots";
import type { TerminalWorkspaceCandidate } from "@/api/types";
import { wsActions } from "@/api/ws-actions";
import { LIST_PAGE_SIZE } from "@/features/lists/list-page";
import { useWorkspaceListGitStatus } from "@/features/workspaces/use-workspace-list-git-status";
import { useMobileWs } from "@/providers/MobileWsProvider";
import { useSessionStore } from "@/stores/session-store";
import {
  branchPrTarget,
  branchPrsFromPayload,
  pickBranchPr,
  type BranchPrLike,
  type SessionPrState,
} from "./pick-branch-pr";
import {
  freshChatTitleLookup,
  missingChatTitleKey,
  planChatTitleLookup,
  settleChatTitleLookup,
} from "./chat-title-lookup";
import {
  joinSessionRows,
  recentSessionRows,
  sessionInboxCards,
  sessionWorkspaceSources,
  SESSION_BUCKETS,
  SESSION_BUCKET_LABEL,
  type SessionBucket,
  type SessionInboxCandidate,
  type SessionInboxCard,
  type SessionInboxProject,
  type SessionWorkspaceRecord,
} from "./session-inbox";
import { filterDefaultHiddenAgentChatItems } from "@atmos/api-types/ws/dto/agent-chat";
import type { AgentSessionStatusCounts } from "@atmos/api-types/ws/dto/agent-status";
import { agentSessionStatusQueryKey } from "./session-status-page";
import { useAgentSessionStatusList } from "./use-agent-session-status-list";
import {
  bucketCandidateSessionKey,
  bucketCandidateStaleTime,
  useBucketCandidateLoad,
} from "./use-bucket-candidate-load";
import { useSessionRowActions } from "./use-session-row-actions";
import { useSessionInboxStore } from "@/stores/session-inbox-store";

const SESSION_STATUS_EVENTS = new Set([
  "agent_status_changed",
  "agent_status_cleared",
  "agent_attention_raised",
  "agent_attention_cleared",
  "agent_attention_summary_updated",
  "agent_attention_summary_cleared",
  "terminal_title_updated",
]);

type CandidateLoad = {
  byWorkspaceId: Record<string, TerminalWorkspaceCandidate[]>;
  failedWorkspaceIds: string[];
};

type GitRemote = {
  github_owner: string | null;
  github_repo: string | null;
};

type PrTarget = {
  id: string;
  owner: string;
  repo: string;
  branch: string;
};

const CANDIDATE_STALE_MS = 60_000;
const INACTIVE_SOURCES: {
  active: SessionWorkspaceRecord[];
  archivedIds: string[];
  projects: SessionInboxProject[];
} = { active: [], archivedIds: [], projects: [] };
const INACTIVE_PR_PLAN: { targets: PrTarget[]; byWorkspaceId: Map<string, string> } = {
  targets: [],
  byWorkspaceId: new Map(),
};

export type SessionInboxOptions = {
  /** False skips joins and network work so the destination can paint a skeleton. */
  active?: boolean;
  /** Set on a bucket screen. Home omits it and keeps the unfiltered page of 100. */
  groupKey?: SessionBucket | null;
};

export function useSessionInbox(options: SessionInboxOptions = {}) {
  const active = options.active !== false;
  const groupKey = options.groupKey ?? null;
  const queryClient = useQueryClient();
  const focused = useIsFocused();
  const { client, state: wsState } = useMobileWs();
  const hasDeviceCredential = useSessionStore((state) => state.hasDeviceCredential);
  const selectedServerId = useSessionStore((state) => state.selectedServerId);
  const connected = hasDeviceCredential && wsState === "open";
  const agentIds = useSessionInboxStore((state) => state.agentIds);

  const bootstrapQuery = useQuery({
    queryKey: ["workspace-bootstrap", selectedServerId, wsState],
    enabled: Boolean(active && client && connected),
    queryFn: () => wsActions.projectWorkspaceBootstrap(client!),
  });

  const sources = useMemo(
    () => (active ? sessionWorkspaceSources(bootstrapQuery.data) : INACTIVE_SOURCES),
    [active, bootstrapQuery.data],
  );
  const gitPaths = useMemo(
    () =>
      active
        ? sources.active
            .map((workspace) => workspace.localPath.trim())
            .filter((path) => path.length > 0)
        : [],
    [active, sources.active],
  );
  const gitByPath = useWorkspaceListGitStatus(gitPaths);
  const workspaceKey = sources.active.map((workspace) => workspace.id).join("\n");

  const candidatesQuery = useQuery({
    queryKey: ["session-terminal-candidates", selectedServerId, workspaceKey],
    enabled: Boolean(
      active && groupKey == null && client && connected && focused && bootstrapQuery.isSuccess,
    ),
    staleTime: CANDIDATE_STALE_MS,
    queryFn: () => loadSessionCandidates(client!, sources.active),
  });

  const gitTargets = useMemo(
    () =>
      active
        ? sources.active.filter((workspace) => !workspace.githubOwner || !workspace.githubRepo)
        : [],
    [active, sources.active],
  );
  const gitKey = gitTargets.map((workspace) => `${workspace.id}:${workspace.localPath}`).join("\n");

  const gitQuery = useQuery({
    queryKey: ["session-git-status", selectedServerId, gitKey],
    enabled: Boolean(active && client && connected && focused && gitTargets.length > 0),
    staleTime: 60_000,
    queryFn: () => loadSessionGitStatus(client!, gitTargets),
  });

  const prPlan = useMemo(
    () => (active ? buildPrTargets(sources.active, gitQuery.data) : INACTIVE_PR_PLAN),
    [active, gitQuery.data, sources.active],
  );
  const prKey = prPlan.targets.map((target) => target.id).join("\n");

  const prQuery = useQuery({
    queryKey: ["session-branch-prs", selectedServerId, prKey],
    enabled: Boolean(active && client && connected && focused && prPlan.targets.length > 0),
    staleTime: 60_000,
    queryFn: () => loadSessionBranchPrs(client!, prPlan.targets),
  });

  const statusQuery = useAgentSessionStatusList(
    groupKey
      ? { enabled: active, groupKey, limit: LIST_PAGE_SIZE, providerIds: agentIds }
      : { enabled: active, providerIds: agentIds },
  );
  const bucketSessionKey = useMemo(
    () =>
      bucketCandidateSessionKey(
        groupKey != null,
        statusQuery.sessions.map((session) => session.session_id),
      ),
    [groupKey, statusQuery.sessions],
  );
  const loadedBucketSessionKey = useRef("");
  const loadBucketCandidates = useCallback(() => {
    if (!client || groupKey == null) return;
    const staleTime = bucketCandidateStaleTime({
      freshMs: CANDIDATE_STALE_MS,
      previousSessionKey: loadedBucketSessionKey.current,
      sessionKey: bucketSessionKey,
    });
    loadedBucketSessionKey.current = bucketSessionKey;
    void queryClient.fetchQuery({
      queryKey: ["session-terminal-candidates", selectedServerId, workspaceKey],
      staleTime,
      queryFn: () => loadSessionCandidates(client, sources.active),
    });
  }, [
    bucketSessionKey,
    client,
    groupKey,
    queryClient,
    selectedServerId,
    sources.active,
    workspaceKey,
  ]);
  useBucketCandidateLoad({
    isBucket: groupKey != null,
    load: loadBucketCandidates,
    ready: Boolean(active && client && connected && bootstrapQuery.isSuccess),
    reloadKey: workspaceKey,
    sessionKey: bucketSessionKey,
  });

  const chatTitleQuery = useQuery({
    queryKey: ["session-chat-titles", selectedServerId],
    enabled: Boolean(active && client && connected && focused),
    staleTime: CANDIDATE_STALE_MS,
    queryFn: () => loadSessionChatTitles(client!),
  });

  useFocusEffect(
    useCallback(() => {
      if (!client || !connected) return;
      if (groupKey) {
        void queryClient.invalidateQueries({
          queryKey: agentSessionStatusQueryKey({
            serverId: selectedServerId,
            groupKey,
            limit: LIST_PAGE_SIZE,
          }),
        });
        return;
      }
      void queryClient.invalidateQueries({
        queryKey: ["agent-session-status-list", selectedServerId],
      });
      void queryClient.invalidateQueries({
        queryKey: ["session-terminal-candidates", selectedServerId],
      });
    }, [client, connected, groupKey, queryClient, selectedServerId]),
  );

  useEffect(() => {
    if (!client || !focused || !connected || !active) return;
    const statusKey = agentSessionStatusQueryKey({
      serverId: selectedServerId,
      groupKey,
      limit: groupKey ? LIST_PAGE_SIZE : undefined,
    });
    const unsubscribe = client.subscribeMessages((message) => {
      if (!isSessionInboxNotification(message)) return;
      void queryClient.invalidateQueries({ queryKey: statusKey });
      if (groupKey) return;
      void queryClient.invalidateQueries({
        queryKey: ["session-terminal-candidates", selectedServerId],
      });
    });
    return () => {
      unsubscribe();
    };
  }, [active, client, connected, focused, groupKey, queryClient, selectedServerId]);

  const model = useMemo(() => {
    if (!active) {
      return {
        rows: [],
        cards: sessionInboxCards([]),
        recent: [],
      };
    }
    if (connected && (statusQuery.isLoading || bootstrapQuery.isLoading)) {
      return {
        rows: [],
        cards: sessionInboxCards([]),
        recent: [],
      };
    }

    const failed = new Set(candidatesQuery.data?.failedWorkspaceIds ?? []);
    const candidates: SessionInboxCandidate[] = [];
    if (candidatesQuery.isSuccess && candidatesQuery.data) {
      for (const workspace of sources.active) {
        if (failed.has(workspace.id)) continue;
        for (const candidate of candidatesQuery.data.byWorkspaceId[workspace.id] ?? []) {
          candidates.push({
            id: candidate.id,
            workspaceId: candidate.workspace_id || workspace.id,
            label: candidate.label,
            sessionId: candidate.session_id,
            tmuxWindowName: candidate.tmux_window_name,
            sessionTitle: candidate.session_title,
            dynamicTitle: candidate.dynamic_title,
            projectName: workspace.projectName,
            workspaceName: workspace.workspaceName,
            branch: workspace.branch,
          });
        }
      }
    }

    const joined = joinSessionRows({
      candidates,
      snapshots: statusQuery.sessions,
      workspaces: sources.active,
      projects: sources.projects,
      archivedWorkspaceIds: sources.archivedIds,
      chatTitles: chatTitleQuery.data?.titles,
      chatProviders: chatTitleQuery.data?.providers,
      chatTitlesPending: !chatTitleQuery.isSuccess,
    });
    const prByWorkspace = prStateByWorkspace(sources.active, prPlan.byWorkspaceId, prQuery.data);
    const workspaceById = new Map(sources.active.map((workspace) => [workspace.id, workspace]));
    const rows = joined.map((row) => {
      const workspace = row.workspaceId ? workspaceById.get(row.workspaceId) : undefined;
      const stat = workspace ? gitByPath.get(workspace.localPath.trim()) : undefined;
      return {
        ...row,
        additions: stat?.additions ?? 0,
        branch: row.branch || stat?.branch || workspace?.branch || null,
        deletions: stat?.deletions ?? 0,
        prState: row.workspaceId ? (prByWorkspace.get(row.workspaceId) ?? null) : null,
      };
    });

    return {
      rows,
      cards: statusQuery.counts ? cardsFromCounts(statusQuery.counts) : sessionInboxCards(rows),
      recent: recentSessionRows(rows),
    };
  }, [
    active,
    candidatesQuery.data,
    candidatesQuery.isSuccess,
    connected,
    bootstrapQuery.isPending,
    prPlan.byWorkspaceId,
    prQuery.data,
    sources,
    chatTitleQuery.data,
    chatTitleQuery.isSuccess,
    gitByPath,
    statusQuery.counts,
    statusQuery.isLoading,
    statusQuery.sessions,
  ]);

  const statusError = statusQuery.isFetchNextPageError ? null : statusQuery.error;
  const error =
    (statusError instanceof Error ? statusError.message : null) ??
    (bootstrapQuery.error instanceof Error ? bootstrapQuery.error.message : null) ??
    (candidatesQuery.data && candidatesQuery.data.failedWorkspaceIds.length > 0
      ? "Some terminals could not be loaded."
      : null);

  const { archiveChat, deleteChat, pinnedIds, togglePin } = useSessionRowActions();

  const refresh = useCallback(async () => {
    if (!client || !connected) return;
    const statusKey = agentSessionStatusQueryKey({
      serverId: selectedServerId,
      groupKey,
      limit: groupKey ? LIST_PAGE_SIZE : undefined,
      providerIds: agentIds,
    });
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["workspace-bootstrap", selectedServerId] }),
      queryClient.invalidateQueries({ queryKey: statusKey }),
      queryClient.invalidateQueries({
        queryKey: ["session-terminal-candidates", selectedServerId],
      }),
      queryClient.invalidateQueries({ queryKey: ["session-git-status", selectedServerId] }),
      queryClient.invalidateQueries({ queryKey: ["session-branch-prs", selectedServerId] }),
      queryClient.invalidateQueries({ queryKey: ["workspace-sidebar-sessions", selectedServerId] }),
    ]);
  }, [agentIds, client, connected, groupKey, queryClient, selectedServerId]);

  return {
    agents: statusQuery.agents,
    archiveChat,
    connected,
    deleteChat,
    error,
    fetchNextPage: statusQuery.fetchNextPage,
    fetchNextPageFailed: statusQuery.isFetchNextPageError,
    hasNextPage: active && statusQuery.hasNextPage,
    isFetchingNextPage: statusQuery.isFetchingNextPage,
    isLoading: !active || (connected && (statusQuery.isLoading || bootstrapQuery.isLoading)),
    pageCount: statusQuery.pageCount,
    pinnedIds,
    refresh,
    retryNextPage: statusQuery.retryNextPage,
    togglePin,
    ...model,
  };
}

function prStateByWorkspace(
  workspaces: SessionWorkspaceRecord[],
  targetByWorkspaceId: Map<string, string>,
  lists: Record<string, BranchPrLike[] | null> | undefined,
): Map<string, SessionPrState | null> {
  const prByWorkspace = new Map<string, SessionPrState | null>();
  if (!lists) return prByWorkspace;
  for (const workspace of workspaces) {
    const targetId = targetByWorkspaceId.get(workspace.id);
    if (!targetId) continue;
    const prs = lists[targetId];
    if (prs == null) {
      prByWorkspace.set(workspace.id, null);
      continue;
    }
    prByWorkspace.set(workspace.id, pickBranchPr(prs, workspace.branch)?.prState ?? null);
  }
  return prByWorkspace;
}

function buildPrTargets(
  workspaces: SessionWorkspaceRecord[],
  gitStatus: Record<string, GitRemote | null> | undefined,
): { targets: PrTarget[]; byWorkspaceId: Map<string, string> } {
  const targets: PrTarget[] = [];
  const seen = new Set<string>();
  const byWorkspaceId = new Map<string, string>();

  for (const workspace of workspaces) {
    const git = gitStatus?.[workspace.id];
    const target = branchPrTarget({
      branch: workspace.branch,
      storedOwner: workspace.githubOwner,
      storedRepo: workspace.githubRepo,
      gitOwner: git?.github_owner,
      gitRepo: git?.github_repo,
    });
    if (!target) continue;
    const id = `${target.owner}\n${target.repo}\n${target.branch}`;
    byWorkspaceId.set(workspace.id, id);
    if (seen.has(id)) continue;
    seen.add(id);
    targets.push({ id, ...target });
  }

  return { targets, byWorkspaceId };
}

async function loadSessionCandidates(
  client: MobileWsClient,
  workspaces: SessionWorkspaceRecord[],
): Promise<CandidateLoad> {
  const snapshots = terminalPaneSnapshots(client);
  const byWorkspaceId: Record<string, TerminalWorkspaceCandidate[]> = {};
  const failedWorkspaceIds: string[] = [];
  await Promise.all(
    workspaces.map(async (workspace) => {
      try {
        const response = await wsActions.terminalWorkspaceCandidates(client, {
          workspace_id: workspace.id,
          project_name: workspace.projectName,
          workspace_name: workspace.workspaceName,
        });
        byWorkspaceId[workspace.id] = response.candidates;
      } catch {
        failedWorkspaceIds.push(workspace.id);
      }
    }),
  );
  if (snapshots !== terminalPaneSnapshots(client)) throw new Error("Terminal connection changed");
  for (const [workspace, candidates] of Object.entries(byWorkspaceId)) {
    byWorkspaceId[workspace] = snapshots.currentCandidates(workspace, candidates);
  }
  return { byWorkspaceId, failedWorkspaceIds };
}

async function loadSessionGitStatus(
  client: MobileWsClient,
  workspaces: SessionWorkspaceRecord[],
): Promise<Record<string, GitRemote | null>> {
  const entries = await Promise.all(
    workspaces.map(async (workspace) => {
      if (!workspace.localPath) return [workspace.id, null] as const;
      try {
        const status = await wsActions.gitGetStatus(client, workspace.localPath);
        return [
          workspace.id,
          { github_owner: status.github_owner, github_repo: status.github_repo },
        ] as const;
      } catch {
        return [workspace.id, null] as const;
      }
    }),
  );
  return Object.fromEntries(entries);
}

const CHAT_TITLE_PAGE = 100;
const CHAT_TITLE_PAGES = 20;

async function loadSessionChatTitles(
  client: MobileWsClient,
): Promise<{ providers: Record<string, string>; titles: Record<string, string> }> {
  const providers: Record<string, string> = {};
  const titles: Record<string, string> = {};
  let cursor: string | null = null;
  for (let page = 0; page < CHAT_TITLE_PAGES; page += 1) {
    const response = await wsActions.agentChatList(client, {
      all: true,
      cursor,
      limit: CHAT_TITLE_PAGE,
    });
    const batch = response.items ?? [];
    for (const item of filterDefaultHiddenAgentChatItems(batch)) {
      titles[item.id] = item.deleted ? "" : (item.title?.trim() ?? "");
      const provider = item.provider_id?.trim() ?? "";
      if (provider && !item.deleted) providers[item.id] = provider;
    }
    if (batch.length < CHAT_TITLE_PAGE) break;
    const lastId = batch[batch.length - 1]?.id ?? null;
    if (!lastId || lastId === cursor) break;
    cursor = lastId;
  }
  return { providers, titles };
}

async function loadSessionBranchPrs(
  client: MobileWsClient,
  targets: PrTarget[],
): Promise<Record<string, BranchPrLike[] | null>> {
  const entries = await Promise.all(
    targets.map(async (target) => {
      try {
        const response = await wsActions.githubPrList(client, {
          owner: target.owner,
          repo: target.repo,
          branch: target.branch,
          state: "all",
        });
        return [target.id, branchPrsFromPayload(response)] as const;
      } catch {
        return [target.id, null] as const;
      }
    }),
  );
  return Object.fromEntries(entries);
}

function chatSessionId(session: {
  surface?: string;
  surface_id?: string | null;
  session_id: string;
}): string {
  if (session.surface !== "chat") return "";
  const surfaceId = session.surface_id?.trim();
  if (surfaceId) return surfaceId;
  return session.session_id.startsWith("chat:") ? session.session_id.slice("chat:".length) : "";
}

function cardsFromCounts(counts: AgentSessionStatusCounts): SessionInboxCard[] {
  return SESSION_BUCKETS.map((bucket) => ({
    bucket,
    label: SESSION_BUCKET_LABEL[bucket],
    count: counts[bucket],
  }));
}

function isSessionInboxNotification(message: unknown): boolean {
  if (!message || typeof message !== "object") return false;
  const envelope = message as { type?: unknown; payload?: { event?: unknown } };
  if (envelope.type !== "notification") return false;
  const event = envelope.payload?.event;
  return typeof event === "string" && SESSION_STATUS_EVENTS.has(event);
}
