// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { expect, test } from "bun:test";
import { QueryClient } from "@tanstack/react-query";
import type { TerminalWorkspaceCandidate as Candidate } from "@atmos/api-types/ws/dto/terminal";
import type { MobileWsClient } from "@/api/mobile-ws-client";
import { resetTerminalPaneSnapshots, terminalPaneSnapshots } from "@/api/terminal-pane-snapshots";
import { mergeTerminalCandidateEntries } from "@/features/terminal/terminal-selection";
import { selectedTerminalForConnection, useTerminalStore } from "@/stores/terminal-store";
import { observeTerminalTitleUpdates } from "./terminal-title-updates";

const owner: Candidate = {
  id: "old",
  workspace_id: "ws",
  tmux_window_name: "same",
  tmux_window_index: 1,
  tmux_window_id: "@3",
  tmux_session: "master",
  active: true,
  label: "same",
  program_status: { app: "pi", state: "working" },
  osc_title: "old",
  revision: 6,
};
const waiting = { app: "pi", state: "blocked", kind: "permission" } as const;
const done = { app: "pi", state: "done" } as const;
const terminalKey = ["terminal-candidates", "srv", "ws"];
const inboxKey = ["session-terminal-candidates", "srv", "ws"];

function setup(rows: Candidate[]) {
  let listener: ((message: unknown) => void) | undefined;
  const reads: Array<(value: { candidates: Candidate[] }) => void> = [];
  const client = {
    subscribeMessages(fn: typeof listener) {
      listener = fn;
      return () => {
        listener = undefined;
      };
    },
    request: () => new Promise((resolve) => reads.push(resolve)),
  } as unknown as MobileWsClient;
  const snapshots = terminalPaneSnapshots(client);
  snapshots.receiveCandidates("ws", rows, snapshots.beginRequest());
  const queries = new QueryClient();
  queries.setQueryData(terminalKey, { candidates: rows });
  queries.setQueryData(inboxKey, { byWorkspaceId: { ws: rows } });
  const store = useTerminalStore.getState();
  store.clearAll();
  store.setEntries("ws", mergeTerminalCandidateEntries("ws", rows, []));
  store.setActiveEntry("ws", rows[0]!.id);
  let time = 0;
  const stop = observeTerminalTitleUpdates(
    client,
    queries,
    () => "srv",
    () => time,
  );
  return {
    queries,
    client,
    store,
    reads,
    advance(ms: number) {
      time += ms;
    },
    emit: (row: Partial<Candidate>) =>
      listener?.({
        type: "notification",
        payload: {
          event: "terminal_title_updated",
          data: { workspace_id: "ws", tmux_window_name: "same", ...row },
        },
      }),
    async resolve(rows: Candidate[], i = 0) {
      reads[i]!({ candidates: rows });
      await new Promise((resolve) => setTimeout(resolve, 0));
    },
    visible: () => useTerminalStore.getState().entriesByWorkspaceId.ws ?? [],
    selected: () => useTerminalStore.getState().activeEntryIdByWorkspaceId.ws,
    close() {
      stop();
      queries.clear();
      store.clearAll();
    },
  };
}

test("a live rebind automatically refreshes the open terminal, retains selection and updates the inbox", async () => {
  const alias = { ...owner, id: "same-window-second-connection", session_id: "alternate" };
  const h = setup([owner, alias]);
  h.store.setActiveEntry("ws", alias.id);
  const oldSession = h.visible().find((entry) => entry.id === alias.id)?.sessionId;
  const moved = { ...owner, id: "new-attachment", tmux_window_index: 4 };
  h.emit({ ...moved, revision: 8, program_status: waiting });
  h.emit({ ...moved, revision: 9, program_status: done });
  expect(h.reads.length).toBe(1);
  await h.resolve([{ ...moved, revision: 7 }]);
  expect(h.visible()).toHaveLength(1);
  expect(h.visible()[0]).toMatchObject({
    id: moved.id,
    sessionId: oldSession,
    tmuxWindowIndex: 4,
    tmuxWindowId: "@3",
    programStatus: done,
  });
  expect(h.selected()).toBe(moved.id);
  expect(
    h.queries.getQueryData<{ byWorkspaceId: Record<string, Candidate[]> }>(inboxKey)?.byWorkspaceId
      .ws?.[0]?.program_status,
  ).toEqual(done);
  h.close();
});

test("reconnect reads the selected PTY immediately and retires a physically unidentified replacement", () => {
  const h = setup([owner]);
  const attached = h.visible()[0]!;
  const current = () => selectedTerminalForConnection("ws", attached.id, attached.sessionId!);
  h.store.updateEntry("ws", attached.id, { tmuxWindowId: "@99", tmuxWindowIndex: 8 });
  expect(current()).toMatchObject({ tmuxWindowId: "@99", tmuxWindowIndex: 8 });
  // Switching to an older host at the same address cannot establish physical continuity.
  const legacy = { ...owner, tmux_window_id: undefined, revision: undefined, osc_title: undefined };
  const replaced = mergeTerminalCandidateEntries("ws", [legacy], h.visible());
  h.store.setEntries("ws", replaced);
  expect(current()).toBeUndefined();
  expect(replaced[0]?.oscTitle).toBeUndefined();
  expect(replaced[0]?.sessionId).not.toBe(attached.sessionId);
  expect(mergeTerminalCandidateEntries("ws", [legacy], replaced)[0]?.sessionId).toBe(
    replaced[0]?.sessionId,
  );
  h.close();
});

test("a modern host reusing an old unverified candidate ID starts a new mobile PTY", () => {
  const legacy = { ...owner, active: false, tmux_window_id: undefined, revision: undefined };
  const h = setup([legacy]);
  const previous = h.visible()[0]!;
  const next = { ...owner, active: false, osc_title: undefined, program_status: null };
  const entries = mergeTerminalCandidateEntries("ws", [next], h.visible());
  h.store.setEntries("ws", entries);
  expect(h.selected()).toBe(next.id);
  expect(entries[0]?.tmuxWindowId).toBe(next.tmux_window_id);
  expect(entries[0]?.sessionId).not.toBe(previous.sessionId);
  expect(entries[0]?.oscTitle).toBeUndefined();
  expect(selectedTerminalForConnection("ws", previous.id, previous.sessionId!)).toBeUndefined();
  h.close();
});

test("inventory that echoes the mobile PTY preserves the pending create and its confirmed selection", () => {
  const h = setup([owner]);
  const local = {
    id: "ws:new",
    workspaceId: "ws",
    sessionId: "ws:mobile:random",
    label: "local",
    isNew: true,
    pendingLaunchCommand: "pi",
  };
  h.store.addEntry(local);
  const created = {
    ...owner,
    id: "session:ws:mobile:random",
    session_id: local.sessionId,
    tmux_window_id: "@24",
  };
  h.store.setEntries("ws", mergeTerminalCandidateEntries("ws", [owner, created], h.visible()));
  expect(h.visible()).toHaveLength(2);
  expect(selectedTerminalForConnection("ws", local.id, local.sessionId)).toEqual(local);
  h.store.updateEntry("ws", local.id, {
    tmuxWindowId: "@24",
    isNew: false,
    pendingLaunchCommand: undefined,
  });
  h.store.setEntries("ws", mergeTerminalCandidateEntries("ws", [created, owner], h.visible()));
  expect(h.selected()).toBe(created.id);
  expect(selectedTerminalForConnection("ws", created.id, local.sessionId)).toMatchObject({
    tmuxWindowId: "@24",
    isNew: false,
  });
  h.close();
});

test("identical legacy reports reuse a negative lookup and can discover a later genuine move", async () => {
  const legacy = { ...owner, revision: undefined, tmux_window_id: undefined };
  const moved = { ...legacy, tmux_window_index: 6 };
  const h = setup([legacy]);
  h.emit(moved);
  await h.resolve([legacy]);
  h.emit(moved);
  h.emit(moved);
  expect(h.reads).toHaveLength(1);
  h.emit({ ...moved, program_status: waiting });
  expect(h.reads).toHaveLength(2);
  await h.resolve([legacy], 1);
  h.advance(16_000);
  h.emit({ ...moved, program_status: waiting });
  expect(h.reads).toHaveLength(3);
  await h.resolve([{ ...moved, program_status: undefined }], 2);
  expect(h.visible()[0]).toMatchObject({ tmuxWindowIndex: 6, programStatus: waiting });
  h.close();
});

test("a new same-name sibling is discovered without relabeling the selected physical window", async () => {
  const h = setup([owner]);
  const newRow = {
    ...owner,
    id: "new-sibling",
    tmux_session: "legacy-master",
    tmux_window_id: "@17",
    program_status: { app: "codex", state: "idle" } as const,
  };
  h.emit({ ...newRow, revision: 12, program_status: waiting });
  expect(h.visible()[0]?.programStatus).toEqual(owner.program_status);
  await h.resolve([owner, newRow]);
  expect(h.selected()).toBe(owner.id);
  expect(h.visible().find((e) => e.id === owner.id)?.programStatus).toEqual(owner.program_status);
  expect(h.visible().find((e) => e.id === newRow.id)?.programStatus).toEqual(waiting);
  h.close();
});

test("swapping or reusing detached candidate IDs follows the physical window and retires old PTYs", async () => {
  const sibling = { ...owner, id: "tmux:master:2", tmux_window_index: 2, tmux_window_id: "@7" };
  const first = { ...owner, id: "tmux:master:1" };
  const h = setup([first, sibling]);
  const session = h.visible().find((entry) => entry.id === first.id)?.sessionId;
  const moved = { ...first, id: sibling.id, tmux_window_index: 2 };
  const swapped = { ...sibling, id: first.id, tmux_window_index: 1 };
  h.emit({ ...moved, revision: 7, program_status: waiting });
  await h.resolve([swapped, moved]);
  expect(h.selected()).toBe(moved.id);
  expect(h.visible().find((entry) => entry.id === moved.id)).toMatchObject({
    tmuxWindowId: first.tmux_window_id,
    sessionId: session,
    programStatus: waiting,
  });
  const replacement = { ...moved, tmux_window_id: "@42", revision: 9 };
  h.emit(replacement);
  await h.resolve([swapped, replacement], 1);
  expect(h.visible().find((entry) => entry.id === replacement.id)?.sessionId).not.toBe(session);
  h.close();
});

test("a retired window's replay is checked once and does not carry into its replacement", async () => {
  const h = setup([owner]);
  const retired = {
    ...owner,
    id: "retired",
    tmux_window_index: 2,
    tmux_window_id: "@18",
    revision: 40,
    program_status: done,
  };
  h.emit(retired);
  await h.resolve([owner]);
  h.emit(retired);
  expect(h.reads.length).toBe(1);
  const replacement = {
    ...retired,
    tmux_window_id: "@30",
    program_status: owner.program_status,
    revision: 26,
  };
  const snapshots = terminalPaneSnapshots(h.client);
  const restored = snapshots.receiveCandidates(
    "ws",
    [owner, replacement],
    snapshots.beginRequest(),
  );
  expect(restored.find((r) => r.id === replacement.id)?.program_status).toEqual(
    owner.program_status,
  );
  h.emit({ ...owner, tmux_window_index: 9, revision: 50 });
  resetTerminalPaneSnapshots(h.client);
  await h.resolve([{ ...owner, tmux_window_index: 9 }], 1);
  expect(h.visible()[0]?.tmuxWindowIndex).toBe(1);
  h.close();
});

test("a legacy reindex refresh uses sparse inventory fields and scoped mobile selection", async () => {
  const legacy = { ...owner, revision: undefined, tmux_window_id: undefined };
  const h = setup([legacy]);
  h.emit({ ...legacy, tmux_window_index: 4, program_status: waiting, osc_title: "new topic" });
  await h.resolve([
    {
      ...legacy,
      id: "another",
      tmux_window_index: 4,
      program_status: undefined,
      osc_title: undefined,
    },
  ]);
  expect(h.visible()).toHaveLength(1);
  expect(h.visible()[0]).toMatchObject({
    id: "another",
    tmuxWindowIndex: 4,
    programStatus: waiting,
    oscTitle: "new topic",
  });
  h.close();
});

test("a legacy new indexed sibling keeps newer reports received during discovery", async () => {
  const legacy = { ...owner, revision: undefined, tmux_window_id: undefined };
  const sibling = { ...legacy, id: "sibling", tmux_window_index: 4 };
  const h = setup([legacy]);
  h.emit({ ...sibling, program_status: waiting, osc_title: "approval" });
  h.emit({ tmux_window_index: 4, program_status: done });
  expect(h.reads).toHaveLength(1);
  await h.resolve([legacy, { ...sibling, program_status: waiting, osc_title: "new topic" }]);
  expect(h.visible().find((entry) => entry.id === sibling.id)).toMatchObject({
    programStatus: done,
    oscTitle: "new topic",
  });
  expect(h.visible().find((entry) => entry.id === owner.id)?.programStatus).toEqual(
    legacy.program_status,
  );
  h.close();
});

test("removing the last server window retires its active PTY and retains one default", async () => {
  const h = setup([owner]);
  const before = h.visible()[0]!;
  h.emit({ ...owner, tmux_window_index: 5, program_status: waiting });
  await h.resolve([]);
  const [empty] = h.visible();
  expect(empty).toMatchObject({ id: "ws:default", isNew: true });
  expect(empty?.programStatus).toBeUndefined();
  expect(empty?.sessionId).not.toBe(before.sessionId);
  expect(h.selected()).toBe(empty?.id);
  expect(mergeTerminalCandidateEntries("ws", [], h.visible())[0]).toBe(empty);
  h.close();
});
