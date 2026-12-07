import type { TerminalTitleUpdatedNotification } from "@atmos/api-types/ws/dto/events";
import { paneTitlePatch, sameWindowLocations } from "@/api/terminal-pane-snapshots";
import type { TerminalWorkspaceCandidate } from "@/api/types";
import type { MobileTerminalEntry } from "@/stores/terminal-store";

export function createMobileTerminalSessionId(workspaceId: string) {
  const bytes = cryptographicRandomBytes(5);
  const suffix = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return `${workspaceId}:mobile:${Date.now().toString(36)}:${suffix}`;
}

/** Hermes does not expose Web Crypto. expo-crypto uses the native CSPRNG there. */
function cryptographicRandomBytes(byteLength: number): Uint8Array {
  const webCrypto = globalThis.crypto;
  if (webCrypto && typeof webCrypto.getRandomValues === "function") {
    const bytes = new Uint8Array(byteLength);
    webCrypto.getRandomValues(bytes);
    return bytes;
  }

  const { getRandomBytes } = require("expo-crypto") as typeof import("expo-crypto");
  return getRandomBytes(byteLength);
}

export function createDefaultTerminalEntry(workspaceId: string): MobileTerminalEntry {
  const id = `${workspaceId}:default`;
  return {
    id,
    workspaceId,
    label: "Default terminal",
    sessionId: createMobileTerminalSessionId(workspaceId),
    isNew: true,
  };
}

export function sortTerminalEntries(entries: MobileTerminalEntry[]): MobileTerminalEntry[] {
  return [...entries].sort((left, right) => {
    const leftNew = left.isNew ? 1 : 0;
    const rightNew = right.isNew ? 1 : 0;
    if (leftNew !== rightNew) return leftNew - rightNew;

    const leftHasIndex = left.tmuxWindowIndex != null;
    const rightHasIndex = right.tmuxWindowIndex != null;
    if (leftHasIndex && rightHasIndex && left.tmuxWindowIndex !== right.tmuxWindowIndex) {
      return left.tmuxWindowIndex! - right.tmuxWindowIndex!;
    }
    if (leftHasIndex !== rightHasIndex) {
      return leftHasIndex ? -1 : 1;
    }

    const labelCmp = left.label.localeCompare(right.label);
    if (labelCmp !== 0) return labelCmp;
    return left.id.localeCompare(right.id);
  });
}

export function mergeTerminalCandidateEntries(
  workspaceId: string,
  candidates: TerminalWorkspaceCandidate[],
  existingEntries: MobileTerminalEntry[],
  activeEntryId?: string | null,
): MobileTerminalEntry[] {
  const existingById = new Map(existingEntries.map((entry) => [entry.id, entry]));
  const retained = new Set(
    candidates
      .filter((candidate) => {
        const prior = existingById.get(candidate.id);
        return prior && (candidate.tmux_window_id ?? undefined) === prior.tmuxWindowId;
      })
      .map((candidate) => candidate.id),
  );
  const replaced = new Set<string>();
  const serverEntries = candidates.map((candidate) => {
    let existingEntry = retained.has(candidate.id) ? existingById.get(candidate.id) : undefined;
    if (!existingEntry && candidate.active && candidate.session_id) {
      // Active inventory echoes the requesting client's own PTY id. A detached
      // tmux index, or another client's active session, cannot establish this.
      existingEntry = existingEntries.find(
        (entry) =>
          entry.sessionId === candidate.session_id &&
          !retained.has(entry.id) &&
          !replaced.has(entry.id) &&
          (!entry.tmuxWindowId || entry.tmuxWindowId === candidate.tmux_window_id),
      );
      if (existingEntry) {
        replaced.add(existingEntry.id);
        // Keep the pending create callback mounted until it consumes its ACK
        // and sends any requested launch command exactly once.
        if (existingEntry.isNew) return existingEntry;
      }
    }
    if (!existingEntry && candidate.tmux_window_name) {
      const prior = existingEntries.filter(
        (entry) =>
          !retained.has(entry.id) &&
          !replaced.has(entry.id) &&
          !entry.isNew &&
          (entry.tmuxWindowName === candidate.tmux_window_name ||
            (candidate.tmux_window_id && entry.tmuxWindowId === candidate.tmux_window_id)),
      );
      const next = candidates.filter((row) => row.tmux_window_name === candidate.tmux_window_name);
      // Prefer incontrovertible physical identity. Older hosts can confirm a move only
      // when one previously known index is replaced by one unambiguous new window.
      const physical = prior.filter(
        (entry) => candidate.tmux_window_id && entry.tmuxWindowId === candidate.tmux_window_id,
      );
      if (physical.length) {
        existingEntry = physical.find((entry) => entry.id === activeEntryId) ?? physical[0];
      } else if (
        !candidate.tmux_window_id &&
        prior.length === 1 &&
        next.length === 1 &&
        !prior[0]?.tmuxWindowId &&
        prior[0]?.tmuxWindowIndex != null &&
        candidate.tmux_window_index != null &&
        prior[0].tmuxWindowIndex !== candidate.tmux_window_index &&
        existingEntries.filter((entry) => entry.tmuxWindowName === candidate.tmux_window_name)
          .length === 1
      )
        existingEntry = prior[0];
      if (existingEntry) replaced.add(existingEntry.id);
    }
    // Versioned rows are complete host snapshots; absent title fields clear old topics.
    const legacyTitles = candidate.revision === undefined ? existingEntry : undefined;

    return {
      id: candidate.id,
      fromCandidate: true,
      workspaceId: candidate.workspace_id || workspaceId,
      label: candidate.label,
      sessionId: existingEntry?.sessionId ?? createMobileTerminalSessionId(workspaceId),
      tmuxWindowName: candidate.tmux_window_name ?? undefined,
      tmuxWindowId: candidate.tmux_window_id ?? undefined,
      tmuxSession: candidate.tmux_session ?? undefined,
      tmuxWindowIndex: candidate.tmux_window_index ?? undefined,
      dynamicTitle:
        candidate.dynamic_title === undefined
          ? legacyTitles?.dynamicTitle
          : cleanTitle(candidate.dynamic_title),
      oscTitle:
        candidate.osc_title === undefined
          ? legacyTitles?.oscTitle
          : cleanTitle(candidate.osc_title),
      sessionOscTitle:
        candidate.session_title === undefined
          ? legacyTitles?.sessionOscTitle
          : cleanTitle(candidate.session_title),
      programStatus: candidate.program_status ?? undefined,
      isNew: false,
    };
  });

  const serverIds = new Set(serverEntries.map((entry) => entry.id));
  const localEntries = existingEntries.filter(
    (entry) =>
      !isDefaultTerminalEntry(entry, workspaceId) &&
      !entry.fromCandidate &&
      !serverIds.has(entry.id) &&
      !replaced.has(entry.id),
  );

  if (serverEntries.length || localEntries.length)
    return sortTerminalEntries([...serverEntries, ...localEntries]);
  const defaultEntry = existingEntries.find((entry) => isDefaultTerminalEntry(entry, workspaceId));
  return [defaultEntry ?? createDefaultTerminalEntry(workspaceId)];
}

/**
 * Select the pane for a session row.
 * The row may pass the candidate id, or the status id `{workspaceId}:{window}`.
 */
export function matchingTerminalEntryId(
  entries: ReadonlyArray<{ id: string; tmuxWindowName?: string | null; workspaceId?: string }>,
  requestedId: string | null | undefined,
): string | null {
  const requested = requestedId?.trim() ?? "";
  if (!requested) return null;
  const direct = entries.find((entry) => entry.id === requested);
  if (direct) return direct.id;
  const byWindow = entries.find((entry) => {
    const windowName = entry.tmuxWindowName?.trim() ?? "";
    const workspaceId = entry.workspaceId?.trim() ?? "";
    return (
      windowName.length > 0 &&
      workspaceId.length > 0 &&
      requested === `${workspaceId}:${windowName}`
    );
  });
  return byWindow?.id ?? null;
}

export function nextActiveTerminalEntryId(
  entries: MobileTerminalEntry[],
  currentActiveId: string | null | undefined,
  previousSessionId?: string,
): string | null {
  if (previousSessionId) {
    const moved = entries.find((entry) => entry.sessionId === previousSessionId);
    if (moved) return moved.id;
  }

  if (currentActiveId && entries.some((entry) => entry.id === currentActiveId)) {
    return currentActiveId;
  }

  if (entries.length > 0) {
    return entries[0]!.id;
  }

  return null;
}

export function resolveActiveTerminalEntry(
  entries: MobileTerminalEntry[],
  activeEntryId: string | null | undefined,
): MobileTerminalEntry | null {
  const nextActiveId = nextActiveTerminalEntryId(entries, activeEntryId);
  return nextActiveId ? (entries.find((entry) => entry.id === nextActiveId) ?? null) : null;
}

export type TerminalGroupItem = {
  detail?: string;
  id: string;
  label: string;
};

export function tabItemsFromEntries(
  entries: MobileTerminalEntry[],
  titleFor?: (entry: MobileTerminalEntry) => string,
): TerminalGroupItem[] {
  const labels = entries.map((entry) => titleFor?.(entry) ?? entry.label);
  const labelCounts = new Map<string, number>();
  for (const label of labels) {
    labelCounts.set(label, (labelCounts.get(label) ?? 0) + 1);
  }

  return entries.map((entry, index) => {
    const label = labels[index]!;
    return {
      detail: drawerDetail(entry, (labelCounts.get(label) ?? 0) > 1),
      id: entry.id,
      label,
    };
  });
}

function drawerDetail(entry: MobileTerminalEntry, duplicateLabel: boolean): string | undefined {
  if (entry.isNew) return "New";
  if (!duplicateLabel) return undefined;
  const windowLabel = entry.tmuxWindowIndex != null ? `Window ${entry.tmuxWindowIndex}` : undefined;
  const tail = entry.id.split(":").pop();
  if (windowLabel && tail && tail !== String(entry.tmuxWindowIndex)) {
    return `${windowLabel} · ${tail}`;
  }
  return windowLabel ?? (tail && tail !== entry.label ? tail : undefined);
}

function cleanTitle(value: string | null | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed ? trimmed : undefined;
}

export function serverTitleMatchesEntry(
  entry: Pick<MobileTerminalEntry, "tmuxWindowName" | "workspaceId">,
  update: { tmux_window_name?: string | null; workspace_id?: string | null },
): boolean {
  const windowName = update.tmux_window_name?.trim() ?? "";
  if (!windowName || entry.workspaceId !== update.workspace_id) return false;
  return entry.tmuxWindowName === windowName;
}

export function applyServerTerminalTitle(
  entries: MobileTerminalEntry[],
  update: Partial<TerminalTitleUpdatedNotification>,
  ambiguousWindow = false,
): MobileTerminalEntry[] {
  const titles = paneTitlePatch(update);
  // Retained UI entries can identify an ambiguous name before the first
  // candidate inventory has arrived on a fresh connection.
  const matching = entries.filter(
    (entry) =>
      serverTitleMatchesEntry(entry, update) &&
      (update.tmux_window_id
        ? entry.tmuxWindowId === update.tmux_window_id
        : update.tmux_window_index == null ||
          entry.tmuxWindowIndex == null ||
          entry.tmuxWindowIndex === update.tmux_window_index),
  );
  if (
    !update.tmux_window_id &&
    (!sameWindowLocations(
      matching.map((entry) => ({
        id: entry.id,
        tmux_window_name: entry.tmuxWindowName,
        tmux_window_index: entry.tmuxWindowIndex,
        tmux_session: entry.tmuxSession,
        tmux_window_id: entry.tmuxWindowId,
      })),
    ) ||
      (ambiguousWindow && update.tmux_window_index == null))
  )
    return entries;
  const targets = new Set(matching);
  return entries.map((entry) => {
    if (!targets.has(entry)) return entry;
    return {
      ...entry,
      ...("dynamic_title" in titles && { dynamicTitle: cleanTitle(titles.dynamic_title) }),
      ...("osc_title" in titles && { oscTitle: cleanTitle(titles.osc_title) }),
      ...("session_title" in titles && { sessionOscTitle: cleanTitle(titles.session_title) }),
      ...("program_status" in titles && { programStatus: titles.program_status ?? undefined }),
    };
  });
}

function isDefaultTerminalEntry(entry: MobileTerminalEntry, workspaceId: string) {
  return entry.id === `${workspaceId}:default` && entry.isNew;
}

/** Same visible string as the web terminal toolbar, without the agent icon. */
export function terminalNavigationTitle(input: {
  agentLabel?: string;
  displayTitle: string;
  oscSuffix: string;
  primaryTitle: string;
}): string {
  const primary = input.primaryTitle.trim();
  const osc = input.oscSuffix.trim();
  if (primary && osc) return `${primary} | ${osc}`;
  if (osc) return osc;
  const text = input.displayTitle.trim() || primary || input.agentLabel?.trim() || "";
  return text || "Terminal";
}
