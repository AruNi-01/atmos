"use client";

import React, { useMemo, useState } from "react";
import { useTranslations } from "next-intl";
import { Check, Button, ScrollArea } from "@workspace/ui";
import { FileDiff, FolderOpen, GitBranch } from "lucide-react";
import { cn } from "@/shared/lib/utils";
import { useGitStore } from "@/features/git/store/use-git-store";
import {
  useGitChangedFilesQuery,
  invalidateGitQueries,
  GIT_WORKTREE_PARAMS,
} from "@/features/git/hooks/use-git-changed-files-query";
import { useGitStatusQuery } from "@/features/git/hooks/use-git-status-query";
import {
  computeCompareParams,
  selectCompareChangedFiles,
  EMPTY_CHANGED_FILES,
  collectStageAllPaths,
} from "@/features/git/lib/git-query-options";
import { useOpenGitHistoryCenterTab } from "@/features/git/hooks/use-open-git-history-center-tab";
import { useGitHistoryCenterTabStore } from "@/features/git/store/use-git-history-center-tab";
import {
  buildDiffGroupPath,
  getDiffGroupKind,
  getDiffGroupRepository,
} from "@/features/diff/lib/diff-editor-paths";
import type { ChangesRepositoryPicker } from "@/features/git/components/ChangesRepositoryCards";
import { useEditorStore } from "@/features/editor/store/use-editor-store";
import { activateCenterChromeTab } from "@/app-shell/center-stage-activate";
import type { GitChangedFile } from "@/api/ws-api";
import { useSidebarUiPrefs } from "@/shared/stores/use-ui-pref-hooks";
import { ChangeSection } from "@/app-shell/sidebar/ChangeSection";
import { ChangesToolbar, type ChangesDiffScope } from "@/app-shell/sidebar/ChangesToolbar";
import { CommitActionsContainer } from "@/app-shell/sidebar/CommitActionsContainer";
import type { Project, Workspace } from "@/shared/types/domain";

function sumChangeCounts(files: GitChangedFile[]) {
  return files.reduce(
    (totals, file) => ({
      additions: totals.additions + file.additions,
      deletions: totals.deletions + file.deletions,
    }),
    { additions: 0, deletions: 0 },
  );
}

export function ChangesPanel({
  contextId,
  currentProject,
  currentProjectPath,
  currentWorkspace,
  projectId,
  workspaceId,
  activeDiffGroupPath,
  repositories,
  onSelectRepository,
}: ChangesRepositoryPicker & {
  contextId: string | null;
  currentProject?: Project;
  currentProjectPath: string | null;
  currentWorkspace?: Workspace;
  projectId: string | null;
  workspaceId: string | null;
  activeDiffGroupPath?: string;
}) {
  const t = useTranslations("AppShell.chrome");
  const { openGitHistoryTab } = useOpenGitHistoryCenterTab();
  const [sidebarUi] = useSidebarUiPrefs();
  const changesFileViewMode = sidebarUi.changesFileViewMode;

  const {
    stageFiles,
    unstageFiles,
    discardUnstagedChanges,
    discardUntrackedFiles,
    unstageAll,
    discardAllUnstaged,
    discardAllUntracked,
    fetchChanges,
    isLoading: isMutating,
  } = useGitStore();

  const worktreeQuery = useGitChangedFilesQuery(currentProjectPath, GIT_WORKTREE_PARAMS);
  const statusQuery = useGitStatusQuery(currentProjectPath);
  const defaultBranch = statusQuery.data?.default_branch ?? null;
  const initialGroup = activeDiffGroupPath ? getDiffGroupKind(activeDiffGroupPath) : null;
  const initialRepository = activeDiffGroupPath
    ? getDiffGroupRepository(activeDiffGroupPath)
    : null;
  const [scope, setScope] = useState<ChangesDiffScope | null>(() => {
    if (initialGroup === "untracked") return "unstaged";
    if (initialGroup === "compared") return "branch";
    if (initialGroup === "commit" && !initialRepository?.commitRef) return null;
    return initialGroup;
  });
  const [selectedCommitHash, setSelectedCommitHash] = useState(
    initialRepository?.commitRef ?? null,
  );
  const [baseBranch, setBaseBranch] = useState(initialRepository?.baseBranch ?? null);
  const [changesScopeMenuOpen, setChangesScopeMenuOpen] = useState(false);
  const branchParams = computeCompareParams("branch", defaultBranch, null);
  const compareParams = selectedCommitHash
    ? computeCompareParams("ref", null, selectedCommitHash)
    : baseBranch
      ? computeCompareParams("default-branch", baseBranch, null)
      : branchParams;
  const compareQuery = useGitChangedFilesQuery(currentProjectPath, compareParams);
  const branchRecommendationQuery = useGitChangedFilesQuery(currentProjectPath, branchParams);

  const stagedFiles = worktreeQuery.data?.staged_files ?? EMPTY_CHANGED_FILES;
  const unstagedFiles = worktreeQuery.data?.unstaged_files ?? EMPTY_CHANGED_FILES;
  const untrackedFiles = worktreeQuery.data?.untracked_files ?? EMPTY_CHANGED_FILES;
  const preferredChangesScope: Exclude<ChangesDiffScope, "commit"> =
    unstagedFiles.length > 0 || untrackedFiles.length > 0
      ? "unstaged"
      : stagedFiles.length > 0
        ? "staged"
        : "branch";
  const { files: compareFiles, compareRef } = selectCompareChangedFiles(compareQuery.data);
  const { files: branchRecommendationFiles } = selectCompareChangedFiles(
    branchRecommendationQuery.data,
  );
  const gitStatus = statusQuery.data ?? null;
  const isLoading = isMutating || worktreeQuery.isLoading || compareQuery.isLoading;
  const currentBranch = statusQuery.data?.current_branch ?? null;
  const changesScope = scope ?? preferredChangesScope;

  const displayedComparedFiles = compareFiles;
  const displayedStagedFiles = stagedFiles;
  const displayedUnstagedFiles = unstagedFiles;
  const displayedUntrackedFiles = untrackedFiles;
  const selectedCommitLabel = selectedCommitHash?.slice(0, 7) ?? null;
  const emptyCompareLabel = changesScope === "commit" ? null : compareRef;
  const hasDisplayedChanges =
    changesScope === "branch" || changesScope === "commit"
      ? displayedComparedFiles.length > 0
      : changesScope === "staged"
        ? displayedStagedFiles.length > 0
        : displayedUnstagedFiles.length > 0 || displayedUntrackedFiles.length > 0;
  const changeScopeRecommendations = useMemo(() => {
    if (changesScope === "commit") return [];

    const candidates: Array<{
      scope: Exclude<ChangesDiffScope, "commit">;
      files: GitChangedFile[];
    }> = [
      { scope: "branch", files: branchRecommendationFiles },
      { scope: "staged", files: displayedStagedFiles },
      {
        scope: "unstaged",
        files: [...displayedUnstagedFiles, ...displayedUntrackedFiles],
      },
    ];

    return candidates
      .filter(({ scope, files }) => scope !== changesScope && files.length > 0)
      .map(({ scope, files }) => ({
        scope,
        ...sumChangeCounts(files),
      }));
  }, [
    branchRecommendationFiles,
    changesScope,
    displayedStagedFiles,
    displayedUnstagedFiles,
    displayedUntrackedFiles,
  ]);
  const isEmptyStateLoading =
    isLoading ||
    (changesScope !== "branch" && changesScope !== "commit" && branchRecommendationQuery.isLoading);

  const handleSelectChangesScope = (nextScope: Exclude<ChangesDiffScope, "commit">) => {
    setScope(nextScope);
    setSelectedCommitHash(null);
    setBaseBranch(null);
    setChangesScopeMenuOpen(false);
    if (contextId) useGitHistoryCenterTabStore.getState().selectCommit(contextId, null);
    if (nextScope === "branch" && currentProjectPath) {
      void invalidateGitQueries(currentProjectPath);
    }
  };

  const handleSelectCommitScope = (commitHash: string) => {
    if (!contextId || !currentProjectPath || !commitHash.trim()) return;
    const groupPath = buildDiffGroupPath("commit", {
      repoPath: currentProjectPath,
      commitRef: commitHash.trim(),
    });
    setChangesScopeMenuOpen(false);
    void useEditorStore.getState().openFile(groupPath, contextId, { preview: false });
    activateCenterChromeTab(contextId, groupPath, { placement: "focused" });
  };

  if (!currentProjectPath) {
    return (
      <div className="flex h-full flex-col items-center justify-center text-muted-foreground/50">
        <FolderOpen className="mb-2 size-8 opacity-20" />
        <span className="text-center text-xs">{t("changes.noContext")}</span>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-9 shrink-0 bg-background/50 backdrop-blur-sm">
        <ChangesToolbar
          scope={changesScope}
          selectedCommitHash={selectedCommitHash}
          stagedCount={displayedStagedFiles.length}
          unstagedCount={displayedUnstagedFiles.length}
          untrackedCount={displayedUntrackedFiles.length}
          open={changesScopeMenuOpen}
          isBusy={isMutating}
          repoPath={currentProjectPath}
          branchKey={currentBranch}
          repositories={repositories}
          onSelectRepository={onSelectRepository}
          onOpenChange={setChangesScopeMenuOpen}
          onSelectScope={handleSelectChangesScope}
          onSelectCommit={handleSelectCommitScope}
          onOpenHistory={() => openGitHistoryTab(selectedCommitHash, currentProjectPath)}
          onStageAll={() =>
            stageFiles(collectStageAllPaths(unstagedFiles, untrackedFiles), currentProjectPath)
          }
          onUnstageAll={() =>
            unstageAll(
              stagedFiles.map((file) => file.path),
              currentProjectPath,
            )
          }
          onDiscardTracked={() =>
            discardAllUnstaged(
              unstagedFiles.map((file) => file.path),
              currentProjectPath,
            )
          }
          onTrashUntracked={() =>
            discardAllUntracked(
              untrackedFiles.map((file) => file.path),
              currentProjectPath,
            )
          }
        />
      </div>

      <div className="min-h-0 flex-1">
        <ScrollArea scrollFade className="h-full" viewportClassName="p-2">
          <div
            className={cn(
              !hasDisplayedChanges &&
                !isEmptyStateLoading &&
                "flex min-h-full items-center justify-center",
            )}
          >
            {!hasDisplayedChanges && !isEmptyStateLoading ? (
              <div
                className={cn(
                  "flex min-h-40 w-full flex-col justify-center gap-2",
                  changeScopeRecommendations.length > 0
                    ? "px-1"
                    : "items-center text-muted-foreground/50",
                )}
              >
                <div
                  className={cn(
                    "flex gap-2",
                    changeScopeRecommendations.length > 0
                      ? "items-center px-2 text-muted-foreground/60"
                      : "flex-col items-center",
                  )}
                >
                  {changeScopeRecommendations.length === 0 ? (
                    <Check className="mb-2 size-8 opacity-20" />
                  ) : null}
                  <span className="text-xs">
                    {changesScope === "commit" && selectedCommitLabel
                      ? t("changes.noCommitChanges", {
                          commit: selectedCommitLabel,
                        })
                      : emptyCompareLabel
                        ? t("changes.noChangesAgainst", {
                            compareRef: emptyCompareLabel,
                          })
                        : t("changes.noChangesDetected")}
                  </span>
                </div>

                {changeScopeRecommendations.length > 0 ? (
                  <div className="flex flex-col gap-0.5">
                    {changeScopeRecommendations.map((recommendation) => {
                      const label =
                        recommendation.scope === "branch"
                          ? t("changes.branchChanges")
                          : recommendation.scope === "staged"
                            ? t("changes.stagedChanges")
                            : t("changes.unstagedChanges");
                      const ScopeIcon = recommendation.scope === "branch" ? GitBranch : FileDiff;

                      return (
                        <button
                          key={recommendation.scope}
                          type="button"
                          onClick={() => handleSelectChangesScope(recommendation.scope)}
                          className="group flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left hover:bg-sidebar-accent/50 focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-none"
                        >
                          <ScopeIcon className="size-3.5 shrink-0 text-muted-foreground/70 group-hover:text-foreground" />
                          <span className="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground group-hover:text-foreground">
                            {label}
                          </span>
                          <span className="flex shrink-0 items-center gap-1.5 font-mono text-[11px] font-medium tabular-nums">
                            {recommendation.additions > 0 ? (
                              <span className="text-emerald-500">+{recommendation.additions}</span>
                            ) : null}
                            {recommendation.deletions > 0 ? (
                              <span className="text-red-500">-{recommendation.deletions}</span>
                            ) : null}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                ) : null}

                {changesScope === "branch" && !compareRef && gitStatus?.default_branch ? (
                  <Button
                    size="sm"
                    variant="outline"
                    className="h-7 self-center px-2 text-[11px]"
                    onClick={() => {
                      setBaseBranch(gitStatus.default_branch);
                      void fetchChanges(currentProjectPath).catch(() => {
                        // Local refs still support comparison when the remote is unavailable.
                      });
                    }}
                  >
                    {t("changes.compareWithDefaultBranch", {
                      branch: gitStatus.default_branch,
                    })}
                  </Button>
                ) : null}
              </div>
            ) : changesScope === "branch" || changesScope === "commit" ? (
              <ChangeSection
                kind={changesScope === "commit" ? "commit" : "branch"}
                title={
                  changesScope === "commit" && selectedCommitLabel
                    ? t("changes.commitChanges", {
                        commit: selectedCommitLabel,
                      })
                    : t("changes.branchChanges")
                }
                files={displayedComparedFiles}
                diffGroupPath={buildDiffGroupPath(changesScope, {
                  repoPath: currentProjectPath,
                  commitRef: selectedCommitHash,
                  baseBranch,
                })}
                workspaceId={workspaceId}
                contextId={contextId}
                viewMode={changesFileViewMode}
                hideHeader
              />
            ) : changesScope === "staged" ? (
              <ChangeSection
                kind="staged"
                title={t("changes.stagedChanges")}
                files={displayedStagedFiles}
                diffGroupPath={buildDiffGroupPath("staged", { repoPath: currentProjectPath })}
                workspaceId={workspaceId}
                contextId={contextId}
                viewMode={changesFileViewMode}
                hideHeader
                onUnstage={(files) => unstageFiles(files, currentProjectPath)}
              />
            ) : (
              <>
                <ChangeSection
                  kind="unstaged"
                  title={t("changes.unstagedChanges")}
                  files={displayedUnstagedFiles}
                  diffGroupPath={buildDiffGroupPath("unstaged", { repoPath: currentProjectPath })}
                  workspaceId={workspaceId}
                  contextId={contextId}
                  viewMode={changesFileViewMode}
                  hideHeader
                  onStage={(files) => stageFiles(files, currentProjectPath)}
                  onDiscard={(files) => discardUnstagedChanges(files, currentProjectPath)}
                />
                <ChangeSection
                  kind="untracked"
                  title={t("changes.untrackedChanges")}
                  files={displayedUntrackedFiles}
                  diffGroupPath={buildDiffGroupPath("untracked", { repoPath: currentProjectPath })}
                  workspaceId={workspaceId}
                  contextId={contextId}
                  viewMode={changesFileViewMode}
                  hideHeader
                  onStage={(files) => stageFiles(files, currentProjectPath)}
                  onDiscard={(files) => discardUntrackedFiles(files, currentProjectPath)}
                />
              </>
            )}
          </div>
        </ScrollArea>
      </div>

      <CommitActionsContainer
        currentProjectPath={currentProjectPath}
        currentProject={currentProject}
        currentWorkspace={currentWorkspace}
        workspaceId={workspaceId}
        projectId={projectId}
      />
    </div>
  );
}
