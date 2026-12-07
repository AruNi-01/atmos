"use client";

import React from "react";
import { useTranslations } from "next-intl";
import {
  Button,
  Check,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
  Loader2,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  toastManager,
} from "@workspace/ui";
import { ChevronDown, SlidersHorizontal } from "lucide-react";

import type { ChangesRepositoryPicker } from "@/features/git/components/ChangesRepositoryCards";
import { useGitLogInfinite } from "@/features/git/hooks/use-git-log-infinite";
import { useSidebarUiPrefs } from "@/shared/stores/use-ui-pref-hooks";
import { cn } from "@/shared/lib/utils";

export type ChangesDiffScope = "branch" | "unstaged" | "staged" | "commit";

interface ChangesScopeMenuProps {
  scope: ChangesDiffScope;
  selectedCommitHash: string | null;
  stagedCount: number;
  unstagedCount: number;
  untrackedCount: number;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelectScope: (scope: Exclude<ChangesDiffScope, "commit">) => void;
  onSelectCommit?: (commitHash: string) => void;
  repoPath?: string | null;
  branchKey?: string | null;
  onOpenHistory?: () => void;
}

interface ChangesToolbarProps extends ChangesScopeMenuProps, Partial<ChangesRepositoryPicker> {
  className?: string;
  isBusy?: boolean;
  onStageAll?: () => Promise<void> | void;
  onUnstageAll?: () => Promise<void> | void;
  onDiscardTracked?: () => Promise<void> | void;
  onTrashUntracked?: () => Promise<void> | void;
}

function formatCommitScopeLabel(fallbackHash: string | null) {
  return fallbackHash ? fallbackHash.slice(0, 7) : null;
}

function ChangesScopeMenu({
  scope,
  selectedCommitHash,
  stagedCount,
  unstagedCount,
  untrackedCount,
  open,
  onOpenChange,
  onSelectScope,
  onSelectCommit,
  repoPath = null,
  branchKey = null,
  onOpenHistory,
}: ChangesScopeMenuProps) {
  const t = useTranslations("AppShell.chrome");
  const commitLogEnabled = Boolean(onSelectCommit) && open && Boolean(repoPath);
  const commitLog = useGitLogInfinite({
    repoPath,
    branchKey,
    enabled: commitLogEnabled,
  });
  const label =
    scope === "commit"
      ? (formatCommitScopeLabel(selectedCommitHash) ?? t("changes.scope.commit"))
      : scope === "branch"
        ? t("changes.scope.branch")
        : scope === "staged"
          ? t("changes.scope.staged")
          : t("changes.scope.unstaged");

  const renderTrailingCheck = (checked: boolean) =>
    checked ? <Check className="size-3.5 shrink-0" /> : null;
  const renderCountBadge = (count: number) =>
    count > 0 ? (
      <span className="rounded-full bg-muted px-2 py-0.5 text-xs font-medium text-muted-foreground tabular-nums">
        {count}
      </span>
    ) : null;

  const loadMoreCommits = React.useCallback(() => {
    if (!commitLog.hasNextPage || commitLog.isFetchingNextPage) return;
    void commitLog.fetchNextPage();
  }, [commitLog]);

  const handleCommitListScroll = React.useCallback(
    (event: React.UIEvent<HTMLDivElement>) => {
      const el = event.currentTarget;
      if (el.scrollHeight - el.scrollTop - el.clientHeight > 48) return;
      loadMoreCommits();
    },
    [loadMoreCommits],
  );

  return (
    <DropdownMenu open={open} onOpenChange={onOpenChange}>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          title={t("changes.selectScope")}
          aria-label={t("changes.selectScope")}
          className="max-w-[45%] min-w-0 justify-start gap-1 rounded-md px-2 text-xs text-muted-foreground shadow-none hover:bg-sidebar-accent hover:text-foreground"
        >
          <span className="truncate">{label}</span>
          <ChevronDown className="size-3 shrink-0" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-48">
        <DropdownMenuItem className="cursor-pointer" onSelect={() => onSelectScope("unstaged")}>
          <span>{t("changes.scope.unstaged")}</span>
          {renderCountBadge(unstagedCount + untrackedCount)}
          <span className="flex-1" />
          {renderTrailingCheck(scope === "unstaged")}
        </DropdownMenuItem>
        <DropdownMenuItem className="cursor-pointer" onSelect={() => onSelectScope("staged")}>
          <span>{t("changes.scope.staged")}</span>
          {renderCountBadge(stagedCount)}
          <span className="flex-1" />
          {renderTrailingCheck(scope === "staged")}
        </DropdownMenuItem>
        {onSelectCommit ? (
          <DropdownMenuSub>
            <DropdownMenuSubTrigger
              className={cn(
                "group/commit-scope cursor-pointer",
                scope === "commit" &&
                  "[&>svg:last-child]:hidden hover:[&>svg:last-child]:block data-[state=open]:[&>svg:last-child]:block",
              )}
            >
              <span className="flex-1">{t("changes.scope.commit")}</span>
              {scope === "commit" ? (
                <Check className="size-3.5 shrink-0 group-hover/commit-scope:hidden group-data-[state=open]/commit-scope:hidden" />
              ) : null}
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent
              className="max-h-72 w-80 overflow-y-auto"
              onScroll={handleCommitListScroll}
            >
              {commitLog.isLoading && commitLog.commits.length === 0 ? (
                <DropdownMenuItem disabled>{t("changes.loadingCommits")}</DropdownMenuItem>
              ) : commitLog.commits.length === 0 ? (
                <DropdownMenuItem disabled>{t("changes.noCommitsOnBranch")}</DropdownMenuItem>
              ) : (
                <>
                  {commitLog.commits.map((commit) => (
                    <Tooltip key={commit.hash}>
                      <TooltipTrigger asChild>
                        <DropdownMenuItem
                          className="min-w-0 cursor-pointer"
                          onSelect={() => onSelectCommit(commit.hash)}
                        >
                          <span className="w-14 shrink-0 font-mono text-[11px] text-muted-foreground">
                            {commit.short_hash}
                          </span>
                          <span className="min-w-0 flex-1 truncate">{commit.subject}</span>
                          {renderTrailingCheck(
                            scope === "commit" && selectedCommitHash === commit.hash,
                          )}
                        </DropdownMenuItem>
                      </TooltipTrigger>
                      <TooltipContent side="left" className="z-100 max-w-sm text-xs break-words">
                        {`${commit.short_hash}  ${commit.subject}`}
                      </TooltipContent>
                    </Tooltip>
                  ))}
                  {commitLog.isFetchingNextPage ? (
                    <DropdownMenuItem disabled>
                      <Loader2 className="mr-2 size-3.5 animate-spin" />
                      {t("changes.loadingCommits")}
                    </DropdownMenuItem>
                  ) : null}
                </>
              )}
            </DropdownMenuSubContent>
          </DropdownMenuSub>
        ) : null}
        <DropdownMenuItem className="cursor-pointer" onSelect={() => onSelectScope("branch")}>
          <span className="flex-1">{t("changes.scope.branch")}</span>
          {renderTrailingCheck(scope === "branch")}
        </DropdownMenuItem>
        {onOpenHistory ? (
          <DropdownMenuItem className="cursor-pointer" onSelect={onOpenHistory}>
            <span className="flex-1">{t("changes.history")}</span>
          </DropdownMenuItem>
        ) : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export function ChangesToolbar({
  className,
  isBusy = false,
  onOpenChange,
  onOpenHistory,
  onSelectCommit,
  onSelectScope,
  onStageAll,
  onUnstageAll,
  onDiscardTracked,
  onTrashUntracked,
  open,
  repoPath,
  repositories = [],
  onSelectRepository,
  branchKey,
  scope,
  selectedCommitHash,
  stagedCount,
  unstagedCount,
  untrackedCount,
}: ChangesToolbarProps) {
  const t = useTranslations("AppShell.chrome");
  const [sidebarUi, setSidebarUi] = useSidebarUiPrefs();
  const viewMode = sidebarUi.changesFileViewMode;
  const [isRunningAction, setIsRunningAction] = React.useState(false);
  const [confirmingActionKey, setConfirmingActionKey] = React.useState<string | null>(null);
  const actionsBusy = isBusy || isRunningAction;
  const confirmingTrash = confirmingActionKey === "toolbar-bulk-trash";
  const canStageAll =
    scope === "unstaged" && unstagedCount + untrackedCount > 0 && Boolean(onStageAll);
  const canUnstageAll = scope === "staged" && stagedCount > 0 && Boolean(onUnstageAll);
  const canDiscardTracked = scope === "unstaged" && unstagedCount > 0 && Boolean(onDiscardTracked);
  const canTrashUntracked = scope === "unstaged" && untrackedCount > 0 && Boolean(onTrashUntracked);
  const primaryAction = scope === "staged" ? onUnstageAll : onStageAll;
  const primaryEnabled = scope === "staged" ? canUnstageAll : canStageAll;
  const primaryLabel =
    scope === "staged" ? t("changes.actions.unstageAll") : t("changes.actions.stageAll");

  const runAction = React.useCallback(
    async (action: (() => Promise<void> | void) | undefined) => {
      if (!action || actionsBusy) return;

      setIsRunningAction(true);
      try {
        await action();
      } catch (error) {
        toastManager.add({
          title: t("changes.actions.failedTitle"),
          description:
            error instanceof Error ? error.message : t("changes.actions.failedDescription"),
          type: "error",
        });
      } finally {
        setIsRunningAction(false);
      }
    },
    [actionsBusy, t],
  );

  return (
    <div
      className={cn(
        "flex h-full w-full min-w-0 items-center justify-between gap-2 px-3",
        className,
      )}
    >
      <ChangesScopeMenu
        scope={scope}
        selectedCommitHash={selectedCommitHash}
        stagedCount={stagedCount}
        unstagedCount={unstagedCount}
        untrackedCount={untrackedCount}
        open={open}
        onOpenChange={onOpenChange}
        onSelectScope={onSelectScope}
        onSelectCommit={onSelectCommit}
        repoPath={repoPath}
        branchKey={branchKey}
        onOpenHistory={onOpenHistory}
      />

      <div className="flex shrink-0 items-center gap-1">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("changes.view.settings")}
              title={t("changes.view.settings")}
              className="text-muted-foreground shadow-none hover:bg-sidebar-accent hover:text-foreground"
            >
              <SlidersHorizontal className="size-3.5" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-56">
            {repositories.length > 0 ? (
              <>
                <DropdownMenuLabel className="px-2 py-1 text-xs font-medium text-muted-foreground">
                  {t("changes.repositories.section")}
                </DropdownMenuLabel>
                <DropdownMenuGroup className="max-h-48 overflow-y-auto">
                  {repositories.map((repo) => (
                    <DropdownMenuItem
                      key={repo.path}
                      role="menuitemradio"
                      aria-checked={repo.path === repoPath}
                      className="cursor-pointer"
                      title={repo.path}
                      onSelect={() => onSelectRepository?.(repo.path)}
                    >
                      <span className="min-w-0 flex-1 truncate">
                        {repo.relative_path || repo.name}
                      </span>
                      {repo.path === repoPath ? <Check className="size-3.5 shrink-0" /> : null}
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuGroup>
                <DropdownMenuSeparator />
              </>
            ) : null}
            <DropdownMenuLabel className="px-2 py-1 text-xs font-medium text-muted-foreground">
              {t("changes.view.section")}
            </DropdownMenuLabel>
            <DropdownMenuItem
              className="cursor-pointer"
              onSelect={() => setSidebarUi({ changesFileViewMode: "list" })}
            >
              <span className="flex-1">{t("changes.view.list")}</span>
              {viewMode === "list" ? <Check className="size-3.5 shrink-0" /> : null}
            </DropdownMenuItem>
            <DropdownMenuItem
              className="cursor-pointer"
              onSelect={() => setSidebarUi({ changesFileViewMode: "tree" })}
            >
              <span className="flex-1">{t("changes.view.tree")}</span>
              {viewMode === "tree" ? <Check className="size-3.5 shrink-0" /> : null}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <div className="flex items-stretch">
          <Button
            type="button"
            size="xs"
            disabled={!primaryEnabled || actionsBusy}
            onClick={() => void runAction(primaryAction)}
            className="rounded-r-none border-r-primary-foreground/20 px-2.5"
          >
            {primaryLabel}
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                size="icon-xs"
                disabled={actionsBusy}
                aria-label={t("changes.actions.moreActions")}
                title={t("changes.actions.moreActions")}
                className="rounded-l-none border-l-0"
              >
                <ChevronDown className="size-3" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-56">
              <DropdownMenuItem
                disabled={!canStageAll || actionsBusy}
                onSelect={() => void runAction(onStageAll)}
              >
                {t("changes.actions.stageAll")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={!canUnstageAll || actionsBusy}
                onSelect={() => void runAction(onUnstageAll)}
              >
                {t("changes.actions.unstageAll")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                variant="destructive"
                disabled={!canDiscardTracked || actionsBusy}
                onSelect={() => setConfirmingActionKey("toolbar-bulk-discard")}
              >
                {t("changes.actions.discardTracked")}
              </DropdownMenuItem>
              <DropdownMenuItem
                variant="destructive"
                disabled={!canTrashUntracked || actionsBusy}
                onSelect={() => setConfirmingActionKey("toolbar-bulk-trash")}
              >
                {t("changes.actions.trashUntracked")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>
      <Dialog
        open={confirmingActionKey !== null}
        onOpenChange={(open) => {
          if (actionsBusy) return;
          if (!open) setConfirmingActionKey(null);
        }}
      >
        <DialogContent className="w-[min(92vw,420px)]" showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>
              {confirmingTrash
                ? t("changeSection.deleteAllUntrackedTitle")
                : t("changeSection.discardAllUnstagedTitle")}
            </DialogTitle>
            <DialogDescription>
              {confirmingTrash
                ? t("changeSection.deleteAllUntrackedDescription")
                : t("changeSection.discardAllUnstagedDescription")}
            </DialogDescription>
          </DialogHeader>
          <div className="flex items-center justify-end gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={actionsBusy}
              onClick={() => setConfirmingActionKey(null)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              size="sm"
              disabled={actionsBusy}
              onClick={() => {
                const action = confirmingTrash ? onTrashUntracked : onDiscardTracked;
                void runAction(action).then(() => setConfirmingActionKey(null));
              }}
            >
              {actionsBusy && confirmingActionKey ? (
                <Loader2 className="mr-2 size-4 animate-spin" />
              ) : null}
              {t("common.confirm")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}
