"use client";

import { create } from "zustand";
import { GIT_HISTORY_TAB_VALUE } from "../types";

type GitHistoryCenterTabStore = {
  visibleByContext: Record<string, boolean>;
  selectedCommitByContext: Record<string, string | null>;
  repositoryByContext: Record<string, string>;
  setRepository: (contextId: string, repoPath: string) => void;
  open: (contextId: string) => void;
  close: (contextId: string) => void;
  isOpen: (contextId: string) => boolean;
  selectCommit: (contextId: string, hash: string | null) => void;
};

export const useGitHistoryCenterTabStore = create<GitHistoryCenterTabStore>((set, get) => ({
  visibleByContext: {},
  selectedCommitByContext: {},
  repositoryByContext: {},
  setRepository: (contextId, repoPath) => {
    set((state) => ({
      repositoryByContext: { ...state.repositoryByContext, [contextId]: repoPath },
      selectedCommitByContext: { ...state.selectedCommitByContext, [contextId]: null },
    }));
  },
  open: (contextId) => {
    if (!contextId) return;
    set((state) => {
      if (state.visibleByContext[contextId]) return state;
      return {
        visibleByContext: { ...state.visibleByContext, [contextId]: true },
      };
    });
  },
  close: (contextId) => {
    if (!contextId) return;
    set((state) => {
      const repositoryByContext = { ...state.repositoryByContext };
      delete repositoryByContext[contextId];
      return {
        visibleByContext: { ...state.visibleByContext, [contextId]: false },
        repositoryByContext,
      };
    });
  },
  isOpen: (contextId) => Boolean(get().visibleByContext[contextId]),
  selectCommit: (contextId, hash) => {
    if (!contextId) return;
    set((state) => {
      if ((state.selectedCommitByContext[contextId] ?? null) === hash) {
        return state;
      }
      return {
        selectedCommitByContext: {
          ...state.selectedCommitByContext,
          [contextId]: hash,
        },
      };
    });
  },
}));

export function isGitHistoryTabValue(value: string | null | undefined): boolean {
  return value === GIT_HISTORY_TAB_VALUE;
}
