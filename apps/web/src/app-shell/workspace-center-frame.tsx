"use client";

/**
 * Per-workspace center frame (APP-043 / IMP-011).
 *
 * Host maps many Active∪Warm frames; only this memoized leaf should re-render when
 * *its* paint/url/mount identity changes. Warm siblings skip React work on hops.
 */

import React from "react";
import dynamic from "next/dynamic";
import { useTranslations } from "next-intl";
import { Loader2 } from "@workspace/ui";
import { ReviewContextProvider } from "@/features/diff/components/review/ReviewContextProvider";
import { OverviewTab } from "@/features/workspace/components/OverviewTab";
import {
  EDITOR_REVIEW_DIFF_PREFIX,
  getEditorSourcePath,
  getReviewGroupRevisionGuid,
  isConflictResolveEditorPath,
  isConflictResolveReadOnlyPath,
  isDiffEditorPath,
  isReviewGroupEditorPath,
  useEditorStore,
  type OpenFile,
} from "@/features/editor/store/use-editor-store";
import {
  FIXED_TERMINAL_TAB_VALUE,
  type TerminalCenterTab,
  useTerminalStore,
} from "@/features/terminal/store/use-terminal-store";
import { getConflictResolveRepoPath } from "@/features/editor/store/editor-store-paths";
import {
  getDiffGroupRepository,
  isDiffGroupEditorPath,
} from "@/features/diff/lib/diff-editor-paths";
import { useChangesRepositories } from "@/features/git/hooks/use-changes-repositories";
import { ChangesDiscoverySkeleton } from "@/features/git/components/ChangesDiscoverySkeleton";
import { useGitHistoryCenterTabStore } from "@/features/git/store/use-git-history-center-tab";
import { activateCenterChromeTab } from "@/app-shell/center-stage-activate";
import { useGithubCenterTabsStore } from "@/features/github/store/use-github-center-tabs";
import { useBrowserCenterTabsStore } from "@/features/browser/store/use-browser-center-tabs";
import {
  EMPTY_AGENT_CHAT_TABS,
  useAgentChatCenterTabsStore,
} from "@/features/agent/store/use-agent-chat-center-tabs";
import { AgentChatWorkspace } from "@/features/agent/components/AgentChatWorkspace";
import {
  browserMountKey,
  editorMountKey,
  isFramePanelVisible,
  isKeyMounted,
  lightMountKey,
  browserKeepAlivePanelClass,
  githubKeepAlivePanelClass,
  lightSurfacePanelClass,
  namedTerminalMountKey,
  resolveFrameActiveTab,
  terminalKeepAlivePanelClass,
  terminalMountKey,
} from "@/app-shell/workspace-surface-policies";
import { DiscardableHeavySurface } from "@/app-shell/discardable-github-surface";
import { GithubKeptSurface } from "@/app-shell/keep-alive-center-views";
import { GitCommitKeptSurface } from "@/app-shell/keep-alive-git-commit-view";
import { useGitCommitCenterTabsStore } from "@/features/git/store/use-git-commit-center-tabs";
import {
  readCenterStageLastTab,
  recordCenterFileRecents,
  useCenterExplorerLayout,
} from "@/shared/stores/use-ui-pref-hooks";
import { centerKeepAlivePanelStyle } from "@/app-shell/center-pane/center-keep-alive-panel-style";
import { paneHiddenByCenterFullscreen } from "@/app-shell/center-stage-fullscreen";
import { shouldWithholdUnmeasuredPaneTerminal } from "@/app-shell/center-pane/use-center-pane-slot-boxes";
import { CENTER_STAGE_RADIUS_CSS } from "@/app-shell/sidebar-layout-constants";
import { cn } from "@/shared/lib/utils";
import { hostIdFromCenterKey, isExtraCenterSpaceKey } from "@/app-shell/center-space/center-space";
import { isStandaloneAutomationScope } from "@/features/automations/lib/automation-run-landing";
import { GallerySpaceEmptyLauncher } from "@/app-shell/center-pane/CenterPaneEmptyState";
import { layoutIsEmptyLauncher } from "@/app-shell/center-pane/center-pane-layout";
import { useCenterPaneLayoutStore } from "@/app-shell/center-pane/center-pane-layout-store";
import { CenterExplorerLanding } from "@/app-shell/CenterExplorerLanding";
import { CenterExplorerSidecar } from "@/app-shell/CenterExplorerSidecar";
import {
  applyExplorerInsetToPanelStyle,
  changesExplorerFoldScopeId,
  collectExplorerSidecarHostPaneIds,
  explorerSidecarStyle,
  isCenterExplorerSinglePaneLayout,
  isChangesExplorerSurfaceTab,
  isFileExplorerSurfaceTab,
  paneActiveTabId,
  regularEditorFilePaths,
  resolveExplorerSlotBox,
  stabilizeExplorerHostPaneIds,
  type CenterExplorerKind,
} from "@/app-shell/center-explorer-layout";
import { fileRecentsFromOpenFiles } from "@/app-shell/center-explorer-landing";
import {
  registerMdLiveTerminalGrid,
  unregisterMdLiveTerminalGrid,
} from "@/features/md-live/lib/md-live-terminal-bridge";
import type { TerminalGridHandle } from "@/features/terminal/components/TerminalGrid";
import {
  workspaceCenterFramePropsAreEqual,
  type TerminalQuickOpenAgent,
  type WorkspaceCenterFrameProps,
} from "@/app-shell/workspace-center-frame-equality";

export type { TerminalQuickOpenAgent, WorkspaceCenterFrameProps };
export { workspaceCenterFramePropsAreEqual };

function publishMdLiveTerminalGrid(
  previous: TerminalGridHandle | null,
  next: TerminalGridHandle | null,
): void {
  if (next) {
    registerMdLiveTerminalGrid(next);
    return;
  }
  if (previous) unregisterMdLiveTerminalGrid(previous);
}

function TerminalGridLoadingFallback() {
  return (
    <div className="flex h-full items-center justify-center">
      <div className="flex flex-col items-center gap-3">
        <Loader2 className="size-6 animate-spin text-muted-foreground" />
      </div>
    </div>
  );
}

const ChangesCodeView = dynamic(
  () => import("@/features/diff/components/ChangesCodeView").then((m) => m.ChangesCodeView),
  { ssr: false },
);
const DiffViewer = dynamic(
  () => import("@/features/diff/components/DiffViewer").then((m) => m.DiffViewer),
  { ssr: false },
);
const ReviewCodeView = dynamic(
  () => import("@/features/diff/components/ReviewCodeView").then((m) => m.ReviewCodeView),
  { ssr: false },
);
const GitConflictResolver = dynamic(
  () => import("@/features/diff/components/GitConflictResolver").then((m) => m.GitConflictResolver),
  { ssr: false },
);
const FileViewer = dynamic(() => import("@/features/editor/components/FileViewer"), {
  ssr: false,
  loading: () => (
    <div className="flex h-full items-center justify-center">
      <Loader2 className="size-6 animate-spin text-muted-foreground" />
    </div>
  ),
});
const TerminalGrid = dynamic(
  () => import("@/features/terminal/components/TerminalGrid").then((mod) => mod.TerminalGrid),
  {
    ssr: false,
    loading: () => <TerminalGridLoadingFallback />,
  },
);
const BrowserPanel = dynamic(
  () => import("@/features/browser/components/BrowserPanel").then((mod) => mod.BrowserPanel),
  { ssr: false },
);
const SimulatorPanel = dynamic(
  () => import("@/features/simulator").then((mod) => mod.SimulatorPanel),
  { ssr: false },
);
const GitHistoryPanel = dynamic(
  () => import("@/features/git/components/GitHistoryPanel").then((mod) => mod.GitHistoryPanel),
  { ssr: false },
);
const ChangesPanel = dynamic(
  () => import("@/features/git/components/ChangesPanel").then((mod) => mod.ChangesPanel),
  { ssr: false },
);
const ReviewCenterPanel = dynamic(
  () => import("@/features/diff/components/ReviewCenterPanel").then((mod) => mod.ReviewCenterPanel),
  { ssr: false },
);
const GithubHubPanel = dynamic(
  () => import("@/features/github/components/GithubHubPanel").then((mod) => mod.GithubHubPanel),
  { ssr: false },
);
const PtDesignHostStage = dynamic(
  () => import("@/features/pt-design/PtDesignHostStage").then((mod) => mod.PtDesignHostStage),
  { ssr: false },
);
const RunScript = dynamic(
  () => import("@/features/browser/components/RunScript").then((mod) => mod.RunScript),
  { ssr: false },
);
const FileTreePanel = dynamic(
  () => import("@/features/files/components/FileTreePanel").then((mod) => mod.FileTreePanel),
  { ssr: false },
);

const KeptChangesCodeView = React.memo(ChangesCodeView);
const KeptDiffViewer = React.memo(DiffViewer);
const KeptReviewCodeView = React.memo(ReviewCodeView);
const KeptGitConflictResolver = React.memo(GitConflictResolver);
const KeptFileViewer = React.memo(FileViewer);
const KeptOverviewTab = React.memo(OverviewTab);
const KeptSimulatorPanel = React.memo(SimulatorPanel);
const KeptGitHistoryPanel = React.memo(GitHistoryPanel);
const KeptChangesPanel = React.memo(ChangesPanel);
const KeptReviewCenterPanel = React.memo(ReviewCenterPanel);
const KeptGithubHubPanel = React.memo(GithubHubPanel);
const KeptPtDesignHostStage = React.memo(PtDesignHostStage);
const KeptRunScript = React.memo(RunScript);
const KeptFileTreePanel = React.memo(FileTreePanel);

export const EMPTY_MOUNTED_TAB_IDS: string[] = [];
const EMPTY_OPEN_FILES: OpenFile[] = [];

function hostPaneIdsForTab(
  tabId: string,
  tabHostPaneIds: Readonly<Record<string, readonly string[]>> | null | undefined,
  tabToPaneId: Readonly<Record<string, string>> | null | undefined,
): Array<string | undefined> {
  const hosts = tabHostPaneIds?.[tabId];
  if (hosts && hosts.length > 0) return [...hosts];
  const owner = tabToPaneId?.[tabId];
  if (owner) return [owner];
  // Overlay always passes pane maps; files/changes may not be keyed yet on the
  // first paint. Fall back to root so explorers still mount (empty [] hid them).
  return [undefined];
}

function EditorSurfaceLoadingFallback() {
  return (
    <div className="flex h-full w-full items-center justify-center bg-background">
      <Loader2 className="size-6 animate-spin text-muted-foreground" />
    </div>
  );
}

/**
 * First paint of a newly opened file is a spinner. CodeMirror / md-live stay
 * off that commit so a deferred tab switch cannot init them behind Agent Chat.
 * After the first reveal, the viewer stays mounted for keep-alive hops.
 */
function KeepAliveFileViewer({
  visible,
  ...props
}: { visible: boolean } & React.ComponentProps<typeof KeptFileViewer>) {
  const [mounted, setMounted] = React.useState(false);
  React.useEffect(() => {
    if (!visible || mounted) return;
    const frame = window.requestAnimationFrame(() => setMounted(true));
    return () => window.cancelAnimationFrame(frame);
  }, [mounted, visible]);
  if (!mounted) {
    return visible ? <EditorSurfaceLoadingFallback /> : null;
  }
  return <KeptFileViewer {...props} />;
}

function WorkspaceCenterFrameImpl({
  contextId,
  isActiveContext,
  isUrlSyncedActive,
  galleryPreview = false,
  mountPlan,
  mountedTabIds,
  fallbackTerminalTitle,
  activeValue,
  activeTabIds,
  tabToPaneId,
  tabHostPaneIds,
  paneActiveTabById,
  paneSlotBoxes,
  fullscreenPaneId,
  visibleTerminalTabs,
  openFiles,
  githubTabs,
  gitCommitTabs,
  browserTabs,
  currentView,
  currentProject,
  currentWorkspace,
  currentBranch,
  currentRepoPath,
  reviewTarget,
  projectWikiTabVisible,
  codeReviewTabVisible,
  simulatorTabVisible,
  gitHistoryTabVisible,
  changesTabVisible,
  reviewTabVisible,
  runTabVisible,
  githubHubTabVisible,
  filesTabVisible,
  ptDesignTabVisible,
  terminalQuickOpenAgents,
  terminalGridRef,
  terminalGridRefs,
  projectWikiTerminalGridRef,
  codeReviewTerminalGridRef,
  handleCreateTerminalCenterTab,
  handleTerminalPaneClosed,
  handleCloseGithubTab,
  handleCloseGitCommitTab,
  onGithubPullRequestChanged,
}: WorkspaceCenterFrameProps) {
  const tChanges = useTranslations("AppShell.chrome.changes.repositories");
  const [explorerLayout, explorerLayoutActions] = useCenterExplorerLayout();
  // The empty launcher lives only in the one live mosaic. A gallery card whose
  // space has no tabs would otherwise be a black slab.
  const galleryPaneLayout = useCenterPaneLayoutStore((s) =>
    galleryPreview ? (s.byContext[contextId] ?? null) : null,
  );
  // Warm path: read identity stores locally so host churn does not rebuild props.
  const storeTerminalTabs = useTerminalStore((s) => s.workspaceTerminalTabs[contextId]);
  const isProjectContext = useTerminalStore((s) => s.workspaceContexts[contextId] ?? false);
  // Prefer stable openFiles array refs from workspaceStates (not getOpenFiles wrapper).
  const storeOpenFiles = useEditorStore((s) => s.workspaceStates[contextId]?.openFiles);
  const storeGithubTabs = useGithubCenterTabsStore((s) => s.tabsByContext[contextId]);
  const storeGitCommitTabs = useGitCommitCenterTabsStore((s) => s.tabsByContext[contextId]);
  const storeBrowserTabs = useBrowserCenterTabsStore((s) => s.tabsByContext[contextId]);

  const baseTabs = isUrlSyncedActive ? (visibleTerminalTabs ?? []) : (storeTerminalTabs ?? []);

  const tabIds = new Set(baseTabs.map((tab) => tab.id));
  const tabs: TerminalCenterTab[] = [...baseTabs];
  for (const tabId of mountedTabIds) {
    if (tabIds.has(tabId)) continue;
    tabs.push({
      id: tabId,
      title: fallbackTerminalTitle,
      closable: true,
    });
    tabIds.add(tabId);
  }

  // Spaces of one workspace share the host repo. A gallery card is a warm
  // frame, so without this it paints "No repository selected" and a changes
  // landing that is only the Graph History row.
  const paintIdentity = isUrlSyncedActive || galleryPreview;
  const showGalleryLauncher =
    galleryPreview &&
    (layoutIsEmptyLauncher(galleryPaneLayout) ||
      (galleryPaneLayout == null && isExtraCenterSpaceKey(contextId)));
  const isProject = paintIdentity ? currentView === "project" : isProjectContext;
  const lastTab = readCenterStageLastTab(contextId);
  const contextOpenFiles = isUrlSyncedActive
    ? (openFiles ?? EMPTY_OPEN_FILES)
    : (storeOpenFiles ?? EMPTY_OPEN_FILES);
  const explorerRootPath = paintIdentity
    ? (currentWorkspace?.localPath ?? currentProject?.mainFilePath ?? null)
    : null;

  React.useEffect(() => {
    recordCenterFileRecents(contextId, fileRecentsFromOpenFiles(contextOpenFiles));
  }, [contextId, contextOpenFiles]);
  const contextGithubTabs = isUrlSyncedActive ? (githubTabs ?? []) : (storeGithubTabs ?? []);
  const contextGitCommitTabs = isUrlSyncedActive
    ? (gitCommitTabs ?? [])
    : (storeGitCommitTabs ?? []);
  const contextBrowserTabs = isUrlSyncedActive ? (browserTabs ?? []) : (storeBrowserTabs ?? []);
  const contextAgentChatTabs = useAgentChatCenterTabsStore(
    (state) => state.tabsByContext[contextId] ?? EMPTY_AGENT_CHAT_TABS,
  );

  const validTabs = [
    ...tabs.map((tab) => tab.id),
    ...contextOpenFiles.map((f) => f.path),
    ...contextGithubTabs.map((tab) => tab.value),
    ...contextGitCommitTabs.map((tab) => tab.value),
    ...contextBrowserTabs.map((tab) => tab.value),
    ...contextAgentChatTabs.map((tab) => tab.value),
    "overview",
    "wiki",
    "project-wiki",
    "code-review",
    "simulator",
    "git-history",
    "changes",
    "review",
    "run",
    "github",
    "files",
    "pt-design",
  ];
  const frameActiveTab = resolveFrameActiveTab({
    isActiveFrame: isActiveContext,
    urlOrEditorTab: isUrlSyncedActive ? activeValue : null,
    lastCenterTab: lastTab,
    fallbackTab: tabs[0]?.id ?? "",
    validTabs,
  });

  // Multi-pane: keep every pane-active surface visible/mounted, including warm
  // frames. Slot geometry is only applied when this frame is URL-synced so
  // active-context boxes cannot paint a warm workspace incorrectly.
  const multiActiveTabIds = activeTabIds ?? null;

  const retainSurface = (tabId: string, urlVisible: boolean) => {
    if (isUrlSyncedActive) return urlVisible;
    if (multiActiveTabIds?.includes(tabId)) return true;
    return frameActiveTab === tabId;
  };

  const paneOwner = (tabId: string) => tabToPaneId?.[tabId];
  const interactivePaneClass = (visible: boolean) =>
    multiActiveTabIds && visible && isActiveContext ? "pointer-events-auto" : undefined;

  const panelVisible = React.useCallback(
    (panelTabId: string, paneId?: string) => {
      if (paneActiveTabById) {
        const owner = paneId ?? tabToPaneId?.[panelTabId];
        return Boolean(owner && paneActiveTabById[owner] === panelTabId);
      }
      return isFramePanelVisible({
        isActiveFrame: isActiveContext,
        frameActiveTab,
        frameActiveTabIds: multiActiveTabIds,
        panelTabId,
      });
    },
    [frameActiveTab, isActiveContext, multiActiveTabIds, paneActiveTabById, tabToPaneId],
  );

  const panelStyle = React.useCallback(
    (panelTabId: string, visible: boolean, paneId?: string) =>
      multiActiveTabIds
        ? centerKeepAlivePanelStyle(
            visible,
            paneId ?? tabToPaneId?.[panelTabId],
            paneSlotBoxes,
            fullscreenPaneId,
          )
        : undefined,
    [fullscreenPaneId, multiActiveTabIds, paneSlotBoxes, tabToPaneId],
  );

  const hostedPaneIds = (tabId: string) => hostPaneIdsForTab(tabId, tabHostPaneIds, tabToPaneId);

  const regularFilePathSet = React.useMemo(
    () => new Set(regularEditorFilePaths(contextOpenFiles)),
    [contextOpenFiles],
  );
  const explorerSinglePane = isCenterExplorerSinglePaneLayout({
    paneActiveTabById,
    multiActiveTabIds,
    paneSlotBoxes,
  });
  // A preview without pane geometry can use the validated root selection.
  const rootExplorerTab =
    (isUrlSyncedActive || galleryPreview) && panelVisible(frameActiveTab) ? frameActiveTab : null;
  const explorerHostInput = {
    paneActiveTabById,
    paneSlotBoxes,
    frameActiveTab: rootExplorerTab,
    singlePane: explorerSinglePane,
  };
  const fileExplorerHostPaneIds = stabilizeExplorerHostPaneIds(
    collectExplorerSidecarHostPaneIds({
      ...explorerHostInput,
      isSurfaceTab: (tabId) => isFileExplorerSurfaceTab(tabId, regularFilePathSet),
    }),
    { singlePane: explorerSinglePane },
  );
  const changesExplorerHostPaneIds = stabilizeExplorerHostPaneIds(
    collectExplorerSidecarHostPaneIds({
      ...explorerHostInput,
      isSurfaceTab: isChangesExplorerSurfaceTab,
    }),
    { singlePane: explorerSinglePane },
  );

  const historyRepository = useGitHistoryCenterTabStore(
    (state) => state.repositoryByContext[contextId],
  );
  const activeConflictRepoPath = [frameActiveTab, ...(multiActiveTabIds ?? [])].some(
    (tab) => tab && getConflictResolveRepoPath(tab),
  );
  const changesRootPath =
    paintIdentity &&
    (changesExplorerHostPaneIds.length > 0 || historyRepository || activeConflictRepoPath)
      ? currentView === "workspace"
        ? (currentWorkspace?.localPath ?? null)
        : (currentProject?.mainFilePath ?? null)
      : null;
  const discovery = useChangesRepositories(changesRootPath, hostIdFromCenterKey(contextId));
  const { repositories, selectedRepoPath, selectRepository } = discovery;
  const pickRepository = (path: string) => {
    selectRepository(path);
    if (historyRepository && historyRepository !== path) {
      useGitHistoryCenterTabStore.getState().setRepository(contextId, path);
    }
  };
  const findRepository = (path: string) =>
    repositories.find(
      (repo) => repo.path === path || (path === changesRootPath && !repo.relative_path),
    )?.path;
  const repoForDiffGroup = (path: string) => {
    const repo = getDiffGroupRepository(path);
    return repo ? (findRepository(repo.repoPath) ?? null) : (currentRepoPath ?? null);
  };
  const missingRepository =
    discovery.state === "checking" ? (
      <ChangesDiscoverySkeleton surface="diff" />
    ) : (
      <div
        className="flex flex-1 items-center justify-center text-xs text-muted-foreground"
        role="status"
      >
        {tChanges(discovery.state ?? "notAvailable")}
      </div>
    );

  const explorerInsetForPane = React.useCallback(
    (paneId: string | undefined, kind: CenterExplorerKind) => {
      const activeTab = paneActiveTabId({
        paneId,
        paneActiveTabById,
        frameActiveTab: rootExplorerTab,
      });
      if (kind === "files") {
        if (explorerLayout.filesCollapsed) return 0;
        return isFileExplorerSurfaceTab(activeTab, regularFilePathSet)
          ? explorerLayout.filesWidth
          : 0;
      }
      const foldScopeId = changesExplorerFoldScopeId(activeTab);
      if (!foldScopeId) return 0;
      const changesLayout = explorerLayoutActions.changesForScope(foldScopeId);
      if (changesLayout.collapsed) return 0;
      return isChangesExplorerSurfaceTab(activeTab) ? changesLayout.width : 0;
    },
    [
      explorerLayout.filesCollapsed,
      explorerLayout.filesWidth,
      explorerLayoutActions,
      paneActiveTabById,
      regularFilePathSet,
      rootExplorerTab,
    ],
  );

  const panelStyleWithExplorer = React.useCallback(
    (panelTabId: string, visible: boolean, paneId: string | undefined, kind: CenterExplorerKind) =>
      applyExplorerInsetToPanelStyle(
        panelStyle(panelTabId, visible, paneId),
        explorerInsetForPane(paneId ?? tabToPaneId?.[panelTabId], kind),
      ),
    [explorerInsetForPane, panelStyle, tabToPaneId],
  );

  const planReady = mountPlan.mounted.length > 0;
  const keptGithubTabValuesRef = React.useRef<Set<string>>(new Set());
  {
    const openGithubTabValues = new Set(contextGithubTabs.map((tab) => tab.value));
    for (const value of [...keptGithubTabValuesRef.current]) {
      if (!openGithubTabValues.has(value)) {
        keptGithubTabValuesRef.current.delete(value);
      }
    }
  }
  const keptGitCommitTabValuesRef = React.useRef<Set<string>>(new Set());
  {
    const openGitCommitTabValues = new Set(contextGitCommitTabs.map((tab) => tab.value));
    for (const value of [...keptGitCommitTabValuesRef.current]) {
      if (!openGitCommitTabValues.has(value)) {
        keptGitCommitTabValuesRef.current.delete(value);
      }
    }
  }

  return (
    <div
      data-workspace-frame={contextId}
      data-tier={isActiveContext ? "active" : "warm"}
      data-url-synced={isUrlSyncedActive ? "true" : "false"}
      // Outer shell is the only Active/Warm paint gate (IMP-010).
      // Use data-tier opacity stacking (globals.css) — never display:none /
      // content-visibility:hidden / visibility:hidden, which blank warm xterm WebGL on hop.
      aria-hidden={!isActiveContext}
      inert={!isActiveContext ? true : undefined}
      className={cn(
        "absolute inset-0 flex min-h-0 min-w-0 flex-col",
        multiActiveTabIds && "pointer-events-none",
      )}
    >
      {showGalleryLauncher ? (
        <GallerySpaceEmptyLauncher hideGitChrome={isStandaloneAutomationScope(contextId)} />
      ) : null}
      {tabs
        .filter((tab) => {
          const isMultiActive = Boolean(multiActiveTabIds?.includes(tab.id));
          const isRetained =
            mountedTabIds.includes(tab.id) || tab.id === frameActiveTab || isMultiActive;
          if (!isRetained) return false;
          if (
            shouldWithholdUnmeasuredPaneTerminal({
              applySlotGeometry: isUrlSyncedActive,
              isPaneActive: isMultiActive,
              slotBox: paneSlotBoxes?.[tabToPaneId?.[tab.id] ?? ""],
            })
          ) {
            return false;
          }
          // Gallery cards are warm, so the mount plan would drop the page that
          // was on screen and the card paints as a black frame.
          if ((isActiveContext || galleryPreview) && (tab.id === frameActiveTab || isMultiActive))
            return true;
          if (!planReady) {
            return isActiveContext || tab.id === frameActiveTab || isMultiActive;
          }
          return isKeyMounted(mountPlan, terminalMountKey(contextId, tab.id));
        })
        .map((tab) => (
          <div
            key={`${contextId}-${tab.id}`}
            data-center-pane-owner={paneOwner(tab.id)}
            className={cn(
              terminalKeepAlivePanelClass(panelVisible(tab.id)),
              interactivePaneClass(panelVisible(tab.id)),
            )}
            style={panelStyle(tab.id, panelVisible(tab.id))}
          >
            <div className="h-full w-full">
              <TerminalGrid
                ref={
                  isUrlSyncedActive
                    ? (instance) => {
                        if (tab.id === FIXED_TERMINAL_TAB_VALUE) {
                          const previous = terminalGridRef?.current ?? null;
                          if (terminalGridRef) terminalGridRef.current = instance;
                          publishMdLiveTerminalGrid(previous, instance);
                          return;
                        }
                        const previous = terminalGridRefs?.current?.[tab.id] ?? null;
                        if (terminalGridRefs?.current) {
                          terminalGridRefs.current[tab.id] = instance;
                        }
                        publishMdLiveTerminalGrid(previous, instance);
                      }
                    : undefined
                }
                workspaceId={contextId}
                terminalTabId={tab.id === FIXED_TERMINAL_TAB_VALUE ? undefined : tab.id}
                quickOpenAgents={isUrlSyncedActive ? terminalQuickOpenAgents : undefined}
                className="h-full"
                isProjectContext={isProject}
                // Only the active frame + this tab should fit/measure (IMP-014).
                isSurfaceActive={isActiveContext && panelVisible(tab.id)}
                onNewTerminalTab={isUrlSyncedActive ? handleCreateTerminalCenterTab : undefined}
                onTerminalPaneClosed={isUrlSyncedActive ? handleTerminalPaneClosed : undefined}
              />
            </div>
          </div>
        ))}

      {retainSurface("project-wiki", projectWikiTabVisible) &&
        (!planReady ||
          isKeyMounted(mountPlan, namedTerminalMountKey(contextId, "project-wiki")) ||
          frameActiveTab === "project-wiki" ||
          Boolean(multiActiveTabIds?.includes("project-wiki"))) && (
          <div
            data-center-pane-owner={paneOwner("project-wiki")}
            className={cn(
              terminalKeepAlivePanelClass(panelVisible("project-wiki")),
              interactivePaneClass(panelVisible("project-wiki")),
            )}
            style={panelStyle("project-wiki", panelVisible("project-wiki"))}
          >
            <TerminalGrid
              ref={isUrlSyncedActive ? projectWikiTerminalGridRef : undefined}
              workspaceId={contextId}
              scope="project-wiki"
              toolbarActions={{ split: false, maximize: false, close: false }}
              className="h-full"
              isSurfaceActive={isActiveContext && panelVisible("project-wiki")}
              onNewTerminalTab={isUrlSyncedActive ? handleCreateTerminalCenterTab : undefined}
            />
          </div>
        )}

      {retainSurface("code-review", codeReviewTabVisible) &&
        (!planReady ||
          isKeyMounted(mountPlan, namedTerminalMountKey(contextId, "code-review")) ||
          frameActiveTab === "code-review" ||
          Boolean(multiActiveTabIds?.includes("code-review"))) && (
          <div
            data-center-pane-owner={paneOwner("code-review")}
            className={cn(
              terminalKeepAlivePanelClass(panelVisible("code-review")),
              interactivePaneClass(panelVisible("code-review")),
            )}
            style={panelStyle("code-review", panelVisible("code-review"))}
          >
            <TerminalGrid
              ref={isUrlSyncedActive ? codeReviewTerminalGridRef : undefined}
              workspaceId={contextId}
              scope="code-review"
              toolbarActions={{ split: false, maximize: false, close: false }}
              className="h-full"
              isSurfaceActive={isActiveContext && panelVisible("code-review")}
              onNewTerminalTab={isUrlSyncedActive ? handleCreateTerminalCenterTab : undefined}
            />
          </div>
        )}

      {(frameActiveTab === "overview" ||
        Boolean(multiActiveTabIds?.includes("overview")) ||
        (isUrlSyncedActive &&
          (!planReady || isKeyMounted(mountPlan, lightMountKey(contextId, "overview"))))) &&
        hostedPaneIds("overview").map((paneId) => {
          const visible = panelVisible("overview", paneId);
          return (
            <div
              key={`${contextId}-overview-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("overview")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("overview", visible, paneId)}
            >
              <KeptOverviewTab
                contextId={hostIdFromCenterKey(contextId)}
                editorContextId={contextId}
                projectId={paintIdentity ? currentProject?.id : undefined}
                projectName={paintIdentity ? currentProject?.name : undefined}
                projectPath={paintIdentity ? currentProject?.mainFilePath : undefined}
                workspaceName={
                  paintIdentity
                    ? (currentWorkspace?.displayName ?? currentWorkspace?.name)
                    : undefined
                }
                workspacePath={paintIdentity ? currentWorkspace?.localPath : undefined}
                gitBranch={paintIdentity ? (currentBranch ?? undefined) : undefined}
                createdAt={paintIdentity ? currentWorkspace?.createdAt : undefined}
                isProjectOnly={paintIdentity ? !currentWorkspace : false}
                githubIssue={paintIdentity ? currentWorkspace?.githubIssue : undefined}
                priority={paintIdentity ? currentWorkspace?.priority : undefined}
                workflowStatus={paintIdentity ? currentWorkspace?.workflowStatus : undefined}
                labels={paintIdentity ? currentWorkspace?.labels : undefined}
                active={isActiveContext}
              />
            </div>
          );
        })}

      {contextOpenFiles.map((file) => {
        if (planReady && !isKeyMounted(mountPlan, editorMountKey(contextId, file.path))) {
          if (!(isUrlSyncedActive && activeValue === file.path)) {
            if (
              !(
                (isActiveContext || galleryPreview) &&
                (frameActiveTab === file.path || multiActiveTabIds?.includes(file.path))
              )
            ) {
              return null;
            }
          }
        }
        // Not TabsPanel: mosaic hosts this outside <Tabs.Root> (Base UI #64).
        const diffRepoPath = isDiffGroupEditorPath(file.path) ? repoForDiffGroup(file.path) : null;
        const conflictRepoPath = getConflictResolveRepoPath(file.path);
        const conflictRepository = conflictRepoPath ? findRepository(conflictRepoPath) : undefined;
        return hostedPaneIds(file.path).map((paneId) => {
          const visible = panelVisible(file.path, paneId);
          return (
            <div
              key={`${contextId}:${file.path}:${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner(file.path)}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={
                isDiffGroupEditorPath(file.path)
                  ? panelStyleWithExplorer(file.path, visible, paneId, "changes")
                  : isDiffEditorPath(file.path) || isConflictResolveEditorPath(file.path)
                    ? panelStyle(file.path, visible, paneId)
                    : panelStyleWithExplorer(file.path, visible, paneId, "files")
              }
            >
              {isDiffGroupEditorPath(file.path) && paintIdentity ? (
                diffRepoPath ? (
                  <KeptChangesCodeView
                    repoPath={diffRepoPath}
                    groupPath={file.path}
                    contextId={contextId}
                    showChangesExplorerToggle
                  />
                ) : (
                  missingRepository
                )
              ) : isReviewGroupEditorPath(file.path) && paintIdentity ? (
                <ReviewContextProvider
                  target={reviewTarget ?? null}
                  filePath=""
                  fileSnapshotGuid={null}
                  revisionGuid={getReviewGroupRevisionGuid(file.path)}
                >
                  <KeptReviewCodeView groupPath={file.path} contextId={contextId} />
                </ReviewContextProvider>
              ) : file.path.startsWith(EDITOR_REVIEW_DIFF_PREFIX) &&
                currentRepoPath &&
                paintIdentity ? (
                <ReviewContextProvider
                  target={reviewTarget ?? null}
                  filePath={getEditorSourcePath(file.path)}
                  fileSnapshotGuid={
                    file.path.slice(EDITOR_REVIEW_DIFF_PREFIX.length).split("/")[0] || null
                  }
                >
                  <KeptDiffViewer
                    repoPath={currentRepoPath}
                    filePath={getEditorSourcePath(file.path)}
                    originalPath={file.path}
                    contextId={contextId}
                  />
                </ReviewContextProvider>
              ) : isConflictResolveEditorPath(file.path) && paintIdentity ? (
                conflictRepoPath && !conflictRepository ? (
                  missingRepository
                ) : (
                  <KeptGitConflictResolver
                    repoPath={conflictRepository}
                    readOnly={isConflictResolveReadOnlyPath(file.path)}
                    focusPath={getEditorSourcePath(file.path)}
                    editorPath={file.path}
                  />
                )
              ) : (
                <KeepAliveFileViewer
                  visible={visible}
                  file={file}
                  className="flex-1"
                  contextId={contextId}
                  surfaceActive={isActiveContext}
                  showFilesExplorerToggle
                />
              )}
            </div>
          );
        });
      })}

      {contextGitCommitTabs.map((tab) => {
        const hosts = hostedPaneIds(tab.value);
        const commitVisible = hosts.some((paneId) => panelVisible(tab.value, paneId));
        if (commitVisible) keptGitCommitTabValuesRef.current.add(tab.value);
        const shouldMount = commitVisible || keptGitCommitTabValuesRef.current.has(tab.value);
        if (!shouldMount) return null;
        return hosts.map((paneId) => {
          const paneVisible = panelVisible(tab.value, paneId);
          return (
            <div
              key={`${contextId}-${tab.value}-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner(tab.value)}
              aria-hidden={!paneVisible}
              inert={!paneVisible ? true : undefined}
              className={cn(
                githubKeepAlivePanelClass(paneVisible),
                interactivePaneClass(paneVisible),
              )}
              style={panelStyle(tab.value, paneVisible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && paneVisible}>
                <GitCommitKeptSurface
                  tab={tab}
                  active={isActiveContext}
                  onCloseTab={isUrlSyncedActive ? handleCloseGitCommitTab : undefined}
                />
              </DiscardableHeavySurface>
            </div>
          );
        });
      })}

      {contextGithubTabs.map((tab) => {
        const hosts = hostedPaneIds(tab.value);
        const githubVisible = hosts.some((paneId) => panelVisible(tab.value, paneId));
        if (githubVisible) keptGithubTabValuesRef.current.add(tab.value);
        const shouldMount = githubVisible || keptGithubTabValuesRef.current.has(tab.value);
        if (!shouldMount) return null;
        return hosts.map((paneId) => {
          const paneVisible = panelVisible(tab.value, paneId);
          return (
            <div
              key={`${contextId}-${tab.value}-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner(tab.value)}
              aria-hidden={!paneVisible}
              inert={!paneVisible ? true : undefined}
              className={cn(
                githubKeepAlivePanelClass(paneVisible),
                interactivePaneClass(paneVisible),
              )}
              style={panelStyle(tab.value, paneVisible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && paneVisible}>
                <GithubKeptSurface
                  tab={tab}
                  active={isActiveContext}
                  onPullRequestChanged={isUrlSyncedActive ? onGithubPullRequestChanged : undefined}
                  onCloseTab={isUrlSyncedActive ? handleCloseGithubTab : undefined}
                />
              </DiscardableHeavySurface>
            </div>
          );
        });
      })}

      {contextBrowserTabs.map((tab) => {
        if (
          planReady &&
          !isKeyMounted(mountPlan, browserMountKey(contextId, tab.value)) &&
          !(
            (isActiveContext || galleryPreview) &&
            (frameActiveTab === tab.value || multiActiveTabIds?.includes(tab.value))
          )
        ) {
          return null;
        }
        const browserVisible = panelVisible(tab.value);
        return (
          <div
            key={`${contextId}-${tab.value}`}
            data-center-pane-owner={paneOwner(tab.value)}
            aria-hidden={!browserVisible}
            inert={!browserVisible ? true : undefined}
            className={cn(
              browserKeepAlivePanelClass(browserVisible),
              interactivePaneClass(browserVisible),
            )}
            style={panelStyle(tab.value, browserVisible)}
          >
            <BrowserPanel
              workspaceId={
                paintIdentity && currentView === "workspace" ? (currentWorkspace?.id ?? null) : null
              }
              projectId={paintIdentity ? currentProject?.id : undefined}
              isActive={isActiveContext && browserVisible}
              keepGuestPainted={galleryPreview && browserVisible}
              browserContextId={tab.browserContextId}
              allowStandaloneWindow
              allowMaximize
              keepInactiveTabsMounted
              syncUrlQueryParam={false}
              centerPaneOwnerId={paneOwner(tab.value)}
            />
          </div>
        );
      })}

      {contextAgentChatTabs.map((tab) => {
        const visible = panelVisible(tab.value);
        return (
          <div
            key={`${contextId}-${tab.value}`}
            data-agent-chat-tab={tab.value}
            data-center-pane-owner={paneOwner(tab.value)}
            aria-hidden={!visible}
            inert={!visible ? true : undefined}
            className={cn(
              lightSurfacePanelClass(visible),
              // Chat scrolls inside the transcript. The shell's overflow-auto
              // would add a second bar and resize it on every visibility hop.
              "!overflow-hidden",
              interactivePaneClass(visible),
            )}
            style={panelStyle(tab.value, visible)}
          >
            <AgentChatWorkspace
              variant="center"
              instanceKey={tab.value}
              paintContextId={contextId}
              surfaceVisible={visible}
              chatId={tab.chatId}
              resumeTranscript={tab.hasMessages}
              onChatStarted={(chatId, meta) => {
                useAgentChatCenterTabsStore.getState().bindChat({
                  contextId,
                  value: tab.value,
                  chatId,
                  title: meta?.title,
                  cwd: meta?.cwd,
                  providerId: meta?.providerId,
                  hasMessages: meta?.hasMessages,
                });
              }}
              onChatUpdated={(chatId, meta) => {
                useAgentChatCenterTabsStore.getState().patchChat({
                  contextId,
                  chatId,
                  title: meta.title,
                  providerId: meta.providerId,
                  cwd: meta.cwd,
                  hasMessages: meta.hasMessages,
                });
              }}
              onOpenChat={(chatId) => {
                if (!chatId) return;
                useAgentChatCenterTabsStore.getState().bindChat({
                  contextId,
                  value: tab.value,
                  chatId,
                });
              }}
            />
          </div>
        );
      })}

      {retainSurface("simulator", simulatorTabVisible) &&
        hostedPaneIds("simulator").map((paneId) => {
          const visible = panelVisible("simulator", paneId);
          return (
            <div
              key={`${contextId}-simulator-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("simulator")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("simulator", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptSimulatorPanel workspaceId={contextId} active={isActiveContext} />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("git-history", gitHistoryTabVisible) &&
        hostedPaneIds("git-history").map((paneId) => {
          const visible = panelVisible("git-history", paneId);
          return (
            <div
              key={`${contextId}-git-history-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("git-history")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("git-history", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptGitHistoryPanel
                  contextId={contextId}
                  key={historyRepository ?? currentRepoPath}
                  repoPath={
                    paintIdentity
                      ? historyRepository
                        ? (findRepository(historyRepository) ?? null)
                        : (currentRepoPath ?? null)
                      : null
                  }
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("changes", changesTabVisible) &&
        hostedPaneIds("changes").map((paneId) => {
          const visible = panelVisible("changes", paneId);
          return (
            <div
              key={`${contextId}-changes-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("changes")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyleWithExplorer("changes", visible, paneId, "changes")}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <CenterExplorerLanding
                  kind="changes"
                  contextId={contextId}
                  repoPath={selectedRepoPath}
                  repositoryPicker={{
                    repositories,
                    onSelectRepository: pickRepository,
                    state: discovery.state,
                    refresh: () => void discovery.refresh(),
                  }}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("review", reviewTabVisible) &&
        hostedPaneIds("review").map((paneId) => {
          const visible = panelVisible("review", paneId);
          return (
            <div
              key={`${contextId}-review-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("review")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("review", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptReviewCenterPanel
                  filePath=""
                  contextId={contextId}
                  reviewTarget={paintIdentity ? (reviewTarget ?? null) : null}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("run", runTabVisible) &&
        hostedPaneIds("run").map((paneId) => {
          const visible = panelVisible("run", paneId);
          return (
            <div
              key={`${contextId}-run-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("run")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("run", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptRunScript
                  workspaceId={paintIdentity ? contextId : null}
                  projectId={paintIdentity ? currentProject?.id : undefined}
                  isActive={isActiveContext}
                  projectName={paintIdentity ? currentProject?.name : undefined}
                  workspaceName={paintIdentity ? currentWorkspace?.name : undefined}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("github", githubHubTabVisible) &&
        hostedPaneIds("github").map((paneId) => {
          const visible = panelVisible("github", paneId);
          return (
            <div
              key={`${contextId}-github-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("github")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("github", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptGithubHubPanel
                  currentProjectPath={paintIdentity ? (currentRepoPath ?? null) : null}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("files", filesTabVisible) &&
        hostedPaneIds("files").map((paneId) => {
          const visible = panelVisible("files", paneId);
          return (
            <div
              key={`${contextId}-files-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("files")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyleWithExplorer("files", visible, paneId, "files")}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <CenterExplorerLanding
                  kind="files"
                  contextId={contextId}
                  rootPath={explorerRootPath}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {retainSurface("pt-design", ptDesignTabVisible) &&
        hostedPaneIds("pt-design").map((paneId) => {
          const visible = panelVisible("pt-design", paneId);
          return (
            <div
              key={`${contextId}-pt-design-${paneId ?? "root"}`}
              data-center-pane-owner={paneId ?? paneOwner("pt-design")}
              aria-hidden={!visible}
              inert={!visible ? true : undefined}
              className={cn(lightSurfacePanelClass(visible), interactivePaneClass(visible))}
              style={panelStyle("pt-design", visible, paneId)}
            >
              <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && visible}>
                <KeptPtDesignHostStage
                  contextId={contextId}
                  isProject={isProject}
                  active={paintIdentity && visible}
                />
              </DiscardableHeavySurface>
            </div>
          );
        })}

      {fileExplorerHostPaneIds.map((paneId) => {
        const activeTab = paneActiveTabId({
          paneId,
          paneActiveTabById,
          frameActiveTab: rootExplorerTab,
        });
        const showing = isFileExplorerSurfaceTab(activeTab, regularFilePathSet);
        if (!showing) return null;
        const hiddenByFullscreen = paneHiddenByCenterFullscreen(fullscreenPaneId, paneId);
        const surfaceActive = showing && !hiddenByFullscreen;
        const takingSpace = surfaceActive && !explorerLayout.filesCollapsed;
        return (
          <CenterExplorerSidecar
            // Single-pane: stable key so pane-id catch-up never remounts the rail.
            key={
              explorerSinglePane
                ? `${contextId}-files-explorer`
                : `${contextId}-files-explorer-${paneId ?? "root"}`
            }
            kind="files"
            width={explorerLayout.filesWidth}
            surfaceActive={surfaceActive}
            collapsed={explorerLayout.filesCollapsed}
            interactive={Boolean(showing && isActiveContext)}
            onWidthChange={(next) => explorerLayoutActions.setWidth("files", next)}
            onCollapse={() => explorerLayoutActions.setCollapsed("files", true)}
            onExpand={() => explorerLayoutActions.setCollapsed("files", false)}
            style={explorerSidecarStyle({
              singlePane: explorerSinglePane,
              box: resolveExplorerSlotBox(paneId, paneSlotBoxes),
              width: explorerLayout.filesWidth,
              takingSpace,
              radius: CENTER_STAGE_RADIUS_CSS,
            })}
          >
            <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && showing}>
              <KeptFileTreePanel
                projectName={paintIdentity ? currentProject?.name : undefined}
                rootPath={
                  paintIdentity
                    ? (currentWorkspace?.localPath ?? currentProject?.mainFilePath ?? null)
                    : undefined
                }
                currentProjectPath={
                  paintIdentity ? (currentRepoPath ?? currentWorkspace?.localPath ?? null) : null
                }
                contextId={contextId}
                revealEnabled={isActiveContext}
              />
            </DiscardableHeavySurface>
          </CenterExplorerSidecar>
        );
      })}

      {changesExplorerHostPaneIds.map((paneId) => {
        const activeTab = paneActiveTabId({
          paneId,
          paneActiveTabById,
          frameActiveTab: rootExplorerTab,
        });
        const foldScopeId = changesExplorerFoldScopeId(activeTab);
        if (!foldScopeId) return null;
        const showing = activeTab === foldScopeId;
        const activeDiffGroupPath =
          activeTab && isDiffGroupEditorPath(activeTab) ? activeTab : undefined;
        const panelRepoPath = activeDiffGroupPath
          ? repoForDiffGroup(activeDiffGroupPath)
          : selectedRepoPath;
        if (!showing) return null;
        const hiddenByFullscreen = paneHiddenByCenterFullscreen(fullscreenPaneId, paneId);
        const surfaceActive = showing && !hiddenByFullscreen;
        const changesLayout = explorerLayoutActions.changesForScope(foldScopeId);
        const takingSpace = surfaceActive && !changesLayout.collapsed;
        return (
          <CenterExplorerSidecar
            key={
              explorerSinglePane
                ? `${contextId}-changes-explorer-${foldScopeId}`
                : `${contextId}-changes-explorer-${foldScopeId}-${paneId ?? "root"}`
            }
            kind="changes"
            width={changesLayout.width}
            surfaceActive={surfaceActive}
            collapsed={changesLayout.collapsed}
            interactive={Boolean(showing && isActiveContext)}
            onWidthChange={(next) => explorerLayoutActions.setWidth("changes", next, foldScopeId)}
            onCollapse={() => explorerLayoutActions.setCollapsed("changes", true, foldScopeId)}
            onExpand={() => explorerLayoutActions.setCollapsed("changes", false, foldScopeId)}
            style={explorerSidecarStyle({
              singlePane: explorerSinglePane,
              box: resolveExplorerSlotBox(paneId, paneSlotBoxes),
              width: changesLayout.width,
              takingSpace,
              radius: CENTER_STAGE_RADIUS_CSS,
            })}
          >
            <DiscardableHeavySurface active={(isActiveContext || galleryPreview) && showing}>
              {discovery.state === "checking" && !panelRepoPath ? (
                <ChangesDiscoverySkeleton surface="sidebar" />
              ) : (
                <KeptChangesPanel
                  key={JSON.stringify([panelRepoPath, activeDiffGroupPath])}
                  contextId={contextId}
                  currentProject={paintIdentity ? currentProject : undefined}
                  currentProjectPath={paintIdentity ? panelRepoPath : null}
                  activeDiffGroupPath={activeDiffGroupPath}
                  repositories={repositories}
                  onSelectRepository={(path) => {
                    pickRepository(path);
                    if (activeDiffGroupPath) {
                      activateCenterChromeTab(contextId, "changes", { placement: "focused" });
                    }
                  }}
                  currentWorkspace={paintIdentity ? currentWorkspace : undefined}
                  projectId={paintIdentity ? (currentProject?.id ?? null) : null}
                  workspaceId={
                    paintIdentity && currentView === "workspace"
                      ? (currentWorkspace?.id ?? null)
                      : null
                  }
                />
              )}
            </DiscardableHeavySurface>
          </CenterExplorerSidecar>
        );
      })}
    </div>
  );
}

export const WorkspaceCenterFrame = React.memo(
  WorkspaceCenterFrameImpl,
  workspaceCenterFramePropsAreEqual,
);
WorkspaceCenterFrame.displayName = "WorkspaceCenterFrame";
