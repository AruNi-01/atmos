"use client";

import { useEffect } from "react";
import {
  detectCodeLanguage,
  normalizeCodeLanguage,
  preloadCodeLanguages,
} from "@/shared/lib/code-language";
import { useEditorStore, type OpenFile } from "@/features/editor/store/use-editor-store";

const MAX_RECENT_LANGUAGES = 6;

function getRecentWorkspaceLanguages(
  openFiles: OpenFile[],
  activeFilePath: string | null,
): string[] {
  const prioritizedFiles = [...openFiles].sort((left, right) => {
    if (left.path === activeFilePath) return -1;
    if (right.path === activeFilePath) return 1;

    const leftRecency = Math.max(left.lastFocusedAt ?? 0, left.lastOpenedAt ?? 0);
    const rightRecency = Math.max(right.lastFocusedAt ?? 0, right.lastOpenedAt ?? 0);

    if (rightRecency !== leftRecency) {
      return rightRecency - leftRecency;
    }

    return (right.lastFocusedAt ?? 0) - (left.lastFocusedAt ?? 0);
  });

  const recentLanguages: string[] = [];
  const seen = new Set<string>();

  for (const file of prioritizedFiles) {
    const language = normalizeCodeLanguage(file.language || detectCodeLanguage(file.path));
    if (language === "plaintext" || seen.has(language)) continue;

    seen.add(language);
    recentLanguages.push(language);

    if (recentLanguages.length >= MAX_RECENT_LANGUAGES) {
      break;
    }
  }

  return recentLanguages;
}

export function usePrewarmCodeLanguages() {
  const currentWorkspaceId = useEditorStore((state) => state.currentWorkspaceId);
  const currentWorkspace = useEditorStore((state) =>
    currentWorkspaceId ? state.workspaceStates[currentWorkspaceId] : undefined,
  );

  useEffect(() => {
    const recentLanguages = getRecentWorkspaceLanguages(
      currentWorkspace?.openFiles || [],
      currentWorkspace?.activeFilePath || null,
    );

    if (recentLanguages.length === 0) return;
    void preloadCodeLanguages(recentLanguages);
  }, [currentWorkspace?.activeFilePath, currentWorkspace?.openFiles]);
}
