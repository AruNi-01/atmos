"use client";

import { useQuery } from "@tanstack/react-query";
import { create } from "zustand";
import type { DiscoveredGitRepository } from "@atmos/api-types/ws/dto/git";
import { wsQueryOptions } from "@/api/query/computer-query-options";
import { queryKeys } from "@/api/query/query-keys";
import { useComputerQueryScope } from "@/api/query/query-scope";
import { wsRequestForComputerScope } from "@/api/ws/request";
import { useWebSocketStore } from "@/features/connection/hooks/use-websocket";
import { instKey, readJson, writeJson } from "@/shared/lib/browser-store";
import { selectChangesRepository } from "@/features/git/lib/changes-repository-selection";
import { useGitStatusQuery } from "@/features/git/hooks/use-git-status-query";

const EMPTY_REPOSITORIES: DiscoveredGitRepository[] = [];
const useRepositoryChoices = create<Record<string, string>>(() => ({}));

export function useChangesRepositories(rootPath: string | null, contextId: string) {
  const scope = useComputerQueryScope();
  const connectionState = useWebSocketStore((state) => state.connectionState);
  const key = instKey(
    scope.activeInstanceId,
    `changes-repository:${JSON.stringify([contextId, rootPath])}`,
  );
  const choice = useRepositoryChoices((state) => state[key]);
  const query = useQuery(
    wsQueryOptions({
      connectionState,
      scope,
      enabled: Boolean(rootPath),
      queryKey: [...queryKeys.computer.root(scope), "gitDiscovery", rootPath],
      queryFn: () =>
        wsRequestForComputerScope(
          scope,
          "git_discover_repositories",
          { root_path: rootPath! },
          20_000,
        ),
      staleTime: 30_000,
      retry: false,
    }),
  );

  // A workbench can connect to a Server that predates repository discovery.
  const rootStatus = useGitStatusQuery(query.isError ? rootPath : null);
  const repositories =
    query.data?.repositories ??
    (rootPath && rootStatus.data
      ? [
          {
            path: rootPath,
            relative_path: "",
            name: rootPath.split(/[\\/]/).filter(Boolean).at(-1) ?? rootPath,
            branch: rootStatus.data.current_branch,
            detached_head: null,
          },
        ]
      : EMPTY_REPOSITORIES);
  const selectedRepoPath = selectChangesRepository(
    repositories,
    choice ?? (query.data ? readJson<string | null>(key, null) : null),
  );
  const selectRepository = (path: string) => {
    if (!repositories.some((repo) => repo.path === path)) return;
    useRepositoryChoices.setState({ [key]: path });
    writeJson(key, path);
  };
  return {
    repositories,
    selectedRepoPath,
    selectRepository,
    state: !rootPath
      ? null
      : connectionState !== "connected" && !query.data
        ? ("disconnected" as const)
        : query.isPending
          ? ("checking" as const)
          : query.isError
            ? ("failed" as const)
            : query.data?.complete === false
              ? ("incomplete" as const)
              : null,
    refresh: query.refetch,
  };
}
