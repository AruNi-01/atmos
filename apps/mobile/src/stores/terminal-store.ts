import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";
import { create } from "zustand";
import { nextActiveTerminalEntryId } from "@/features/terminal/terminal-selection";

export type MobileTerminalEntry = {
  id: string;
  workspaceId: string;
  label: string;
  tmuxWindowName?: string;
  tmuxWindowId?: string;
  fromCandidate?: boolean;
  tmuxSession?: string;
  tmuxWindowIndex?: number;
  sessionId?: string;
  agentLabel?: string;
  programStatus?: TerminalProgramStatus;
  dynamicTitle?: string;
  /** Native OSC 0/2 title; transient display-only (APP-047). */
  oscTitle?: string;
  /** Sticky session topic from the broadcast title, matching the web center tab. */
  sessionOscTitle?: string;
  isNew?: boolean;
  /** Typed into the shell once, after this new terminal is created. */
  pendingLaunchCommand?: string;
};

type TerminalState = {
  entriesByWorkspaceId: Record<string, MobileTerminalEntry[]>;
  activeEntryIdByWorkspaceId: Record<string, string | null>;
  setEntries: (workspaceId: string, entries: MobileTerminalEntry[]) => void;
  setActiveEntry: (workspaceId: string, entryId: string | null) => void;
  addEntry: (entry: MobileTerminalEntry) => void;
  updateEntry: (workspaceId: string, entryId: string, patch: Partial<MobileTerminalEntry>) => void;
  clearAll: () => void;
};

export const useTerminalStore = create<TerminalState>((set) => ({
  entriesByWorkspaceId: {},
  activeEntryIdByWorkspaceId: {},
  setEntries: (workspaceId, entries) =>
    set((state) => ({
      entriesByWorkspaceId: {
        ...state.entriesByWorkspaceId,
        [workspaceId]: entries,
      },
      activeEntryIdByWorkspaceId: {
        ...state.activeEntryIdByWorkspaceId,
        [workspaceId]: nextActiveTerminalEntryId(
          entries,
          state.activeEntryIdByWorkspaceId[workspaceId],
          state.entriesByWorkspaceId[workspaceId]?.find(
            (entry) => entry.id === state.activeEntryIdByWorkspaceId[workspaceId],
          )?.sessionId,
        ),
      },
    })),
  setActiveEntry: (workspaceId, entryId) =>
    set((state) => ({
      activeEntryIdByWorkspaceId: {
        ...state.activeEntryIdByWorkspaceId,
        [workspaceId]: entryId,
      },
    })),
  addEntry: (entry) =>
    set((state) => {
      const existing = state.entriesByWorkspaceId[entry.workspaceId] ?? [];
      return {
        entriesByWorkspaceId: {
          ...state.entriesByWorkspaceId,
          [entry.workspaceId]: [...existing, entry],
        },
        activeEntryIdByWorkspaceId: {
          ...state.activeEntryIdByWorkspaceId,
          [entry.workspaceId]: entry.id,
        },
      };
    }),
  updateEntry: (workspaceId, entryId, patch) =>
    set((state) => {
      const existing = state.entriesByWorkspaceId[workspaceId] ?? [];
      return {
        entriesByWorkspaceId: {
          ...state.entriesByWorkspaceId,
          [workspaceId]: existing.map((entry) =>
            entry.id === entryId ? { ...entry, ...patch } : entry,
          ),
        },
      };
    }),
  clearAll: () =>
    set({
      entriesByWorkspaceId: {},
      activeEntryIdByWorkspaceId: {},
    }),
}));

/** A reconnect or late acknowledgement must address the currently selected PTY. */
export function selectedTerminalForConnection(
  workspaceId: string,
  entryId: string,
  sessionId: string,
) {
  const state = useTerminalStore.getState();
  if (state.activeEntryIdByWorkspaceId[workspaceId] !== entryId) return;
  return state.entriesByWorkspaceId[workspaceId]?.find(
    (entry) => entry.id === entryId && (entry.sessionId ?? entry.id) === sessionId,
  );
}
