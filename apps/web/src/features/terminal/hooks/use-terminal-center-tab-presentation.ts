"use client";

import { useMemo, useRef, useSyncExternalStore } from "react";
import { hostIdFromCenterKey } from "@/app-shell/center-space/center-space";
import {
  readCachedTerminalTitles,
  resolveCachedPaneTitles,
  subscribeToCachedTerminalTitles,
} from "../lib/terminal-dynamic-title-cache";
import { useShallow } from "zustand/react/shallow";
import {
  FIXED_TERMINAL_TAB_VALUE,
  useTerminalStore,
} from "@/features/terminal/store/use-terminal-store";
import {
  getScopeKey,
  namespacedTmuxWindowName,
  stableAgentPaneId,
  getTerminalWorkspaceScopeKey,
  getWorkspaceTerminalTabs,
} from "@/features/terminal/store/terminal-store-helpers";
import {
  resolveTerminalCenterTabPresentation,
  pickRepresentativeTerminalPaneId,
  type TerminalCenterTabPresentation,
} from "@/features/terminal/lib/terminal-center-tab-presentation";
import type { TerminalPaneAgent, TerminalPaneProps } from "@/features/terminal/types/index";
import { useTerminalProgramStatuses } from "../store/terminal-program-status-store";
import { useCodeAgentCustomQuery } from "@/features/settings/hooks/use-settings-bootstrap-query";
import { BUILTIN_TERMINAL_TITLE_AGENTS } from "../lib/builtin-terminal-title-agents";
import { useContestedCliOwners } from "./use-contested-cli-owners";

const EMPTY_AGENTS: TerminalPaneAgent[] = [];
const EMPTY_PANES: Record<string, TerminalPaneProps> = {};

/**
 * Live center-stage terminal tab title + agent icon, driven by the representative pane.
 * Custom titles replace the text while retaining the selected pane’s icon.
 *
 * OSC titles are **stabilized** for the center tab: Grok-style realtime prefixes
 * (spinner / activity) are stripped to the fixed session name, and once a session
 * topic is known, pure realtime updates no longer change the tab text (pane
 * toolbars still follow live OSC). Agent name is shown only when there is no
 * session/cwd/command title yet (avoids an icon-only tab).
 *
 * When `customTitle` is omitted, the hook reads the tab's stored `customTitle` so
 * tab-group popovers stay correct without re-threading the prop.
 */
export function useTerminalCenterTabPresentation(options: {
  contextId: string;
  tabId: string;
  fallbackTitle: string;
  /** Explicit override; omit to read from the terminal store. */
  customTitle?: string | null;
  configuredAgents?: TerminalPaneAgent[];
}): TerminalCenterTabPresentation {
  const {
    contextId,
    tabId,
    fallbackTitle,
    customTitle: customTitleProp,
    configuredAgents = EMPTY_AGENTS,
  } = options;
  const contestedOwners = useContestedCliOwners();
  const terminalTabId = tabId || FIXED_TERMINAL_TAB_VALUE;
  /** Sticky session topics per pane so realtime OSC churn does not resize the tab. */
  const stickySessionOscByPaneRef = useRef(new Map<string, string>());

  const live = useTerminalStore(
    useShallow((s) => {
      if (!contextId) {
        return {
          panes: EMPTY_PANES,
          hasLivePanes: false,
          layout: null as null,
          lastActivePaneId: null as string | null,
          maximizedPaneId: null as string | null,
          storeCustomTitle: undefined as string | undefined,
          storeFallbackTitle: fallbackTitle,
        };
      }
      const scopeKey = getScopeKey(contextId, terminalTabId);
      const tab = getWorkspaceTerminalTabs(s, contextId).find(
        (entry) => entry.id === terminalTabId,
      );
      const livePanes = s.workspacePanes[scopeKey];
      const hasLivePanes = Boolean(livePanes && Object.keys(livePanes).length > 0);
      const persisted =
        s.persistedTerminalLayouts[
          getTerminalWorkspaceScopeKey(contextId, s.workspaceContexts[contextId] ?? false)
        ];
      const persistedTab = persisted?.tabs.find((entry) => entry.id === terminalTabId);
      return {
        // Inactive/unmounted tabs may not be live-hydrated yet; the persisted
        // cwd/command title is enough for the tab strip.
        panes: hasLivePanes
          ? livePanes!
          : ((persistedTab?.panes as Record<string, TerminalPaneProps> | undefined) ?? EMPTY_PANES),
        hasLivePanes,
        layout: s.workspaceLayouts[scopeKey] ?? persistedTab?.layout ?? null,
        lastActivePaneId: s.workspaceActivePaneIds[scopeKey] ?? persistedTab?.activePaneId ?? null,
        maximizedPaneId:
          s.workspaceMaximizedIds?.[scopeKey] ?? persistedTab?.maximizedTerminalId ?? null,
        storeCustomTitle: tab?.customTitle ?? persistedTab?.customTitle,
        storeFallbackTitle: tab?.title ?? persistedTab?.title ?? fallbackTitle,
      };
    }),
  );

  const representativeId = pickRepresentativeTerminalPaneId(live);
  const pane = representativeId ? live.panes[representativeId] : undefined;
  const windowName = pane && namespacedTmuxWindowName(contextId, pane.tmuxWindowName || pane.label);
  const hostId = hostIdFromCenterKey(contextId);
  const cached = useSyncExternalStore(
    subscribeToCachedTerminalTitles,
    () => (live.hasLivePanes ? undefined : readCachedTerminalTitles(hostId, windowName)),
    () => undefined,
  );
  const scopedCache = useSyncExternalStore(
    subscribeToCachedTerminalTitles,
    () =>
      !live.hasLivePanes && contextId !== hostId
        ? readCachedTerminalTitles(contextId, windowName)
        : undefined,
    () => undefined,
  );
  const program = useTerminalProgramStatuses((statuses) =>
    windowName ? statuses.get(stableAgentPaneId(contextId, windowName)) : undefined,
  );
  const reportedApp = program ? (program.app ?? null) : undefined;
  const custom = useCodeAgentCustomQuery({
    enabled: Boolean(windowName) && !configuredAgents.length,
  });
  const agents = useMemo(
    () =>
      configuredAgents.length || !custom.data?.agents
        ? configuredAgents
        : custom.data.agents.map((agent) => ({
            id: agent.id,
            label: agent.label,
            command: agent.cmd,
            iconType: BUILTIN_TERMINAL_TITLE_AGENTS.some((item) => item.id === agent.id)
              ? ("built-in" as const)
              : ("custom" as const),
          })),
    [configuredAgents, custom.data?.agents],
  );

  const customTitle = customTitleProp !== undefined ? customTitleProp : live.storeCustomTitle;
  const resolvedFallback = live.storeFallbackTitle || fallbackTitle;

  return useMemo(() => {
    const presentation = resolveTerminalCenterTabPresentation({
      fallbackTitle: resolvedFallback,
      customTitle,
      panes:
        !live.hasLivePanes && (cached || scopedCache) && representativeId
          ? {
              ...live.panes,
              [representativeId]: {
                ...live.panes[representativeId]!,
                ...resolveCachedPaneTitles(cached, scopedCache, live.panes[representativeId]),
              },
            }
          : live.panes,
      layout: live.layout,
      lastActivePaneId: live.lastActivePaneId,
      maximizedPaneId: live.maximizedPaneId,
      configuredAgents: agents,
      reportedApp,
      contestedOwners,
      previousSessionOscByPaneId: stickySessionOscByPaneRef.current,
    });

    // Persist sticky session topic for the representative pane.
    if (presentation.sourcePaneId) {
      if (presentation.sessionOscTitle) {
        stickySessionOscByPaneRef.current.set(
          presentation.sourcePaneId,
          presentation.sessionOscTitle,
        );
      } else {
        stickySessionOscByPaneRef.current.delete(presentation.sourcePaneId);
      }
    }

    return presentation;
  }, [
    resolvedFallback,
    customTitle,
    live.panes,
    live.hasLivePanes,
    representativeId,
    cached,
    scopedCache,
    live.layout,
    live.lastActivePaneId,
    live.maximizedPaneId,
    agents,
    reportedApp,
    contestedOwners,
  ]);
}
