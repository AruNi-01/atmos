// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { expect, test } from "bun:test";
import type { TerminalWorkspaceCandidate } from "@atmos/api-types/ws/dto/terminal";
import type { MobileWsClient } from "./mobile-ws-client";
import { resetTerminalPaneSnapshots, terminalPaneSnapshots } from "./terminal-pane-snapshots";
import { wsActions } from "./ws-actions";
import {
  applyServerTerminalTitle,
  mergeTerminalCandidateEntries,
} from "../features/terminal/terminal-selection";

const working: TerminalWorkspaceCandidate = {
  id: "candidate",
  workspace_id: "ws",
  tmux_window_name: "7",
  active: true,
  label: "My terminal",
  revision: 6,
  dynamic_title: "pi",
  osc_title: "First topic",
  session_title: "First topic",
  program_status: { app: "pi", state: "working" },
};

function host() {
  const pending: Array<(page: { candidates: TerminalWorkspaceCandidate[] }) => void> = [];
  const client = {
    request: () => new Promise((resolve) => pending.push(resolve)),
  } as unknown as MobileWsClient;
  return {
    client,
    fetch: () => wsActions.terminalWorkspaceCandidates(client, { workspace_id: "ws" }),
    reply: (candidate: TerminalWorkspaceCandidate, index = 0) =>
      pending.splice(index, 1)[0]!({ candidates: [candidate] }),
  };
}

test("a newer live report or clear wins over a late list page, including a closed workspace", async () => {
  const conn = host();
  const snapshots = terminalPaneSnapshots(conn.client);
  const waiting = {
    ...working,
    revision: 8,
    program_status: { app: "pi", state: "blocked", kind: "permission" },
  } as const;
  const first = conn.fetch();
  expect(snapshots.receive(waiting)).toBe(true);
  conn.reply(working);
  expect((await first).candidates[0]?.program_status).toEqual(waiting.program_status);

  // Later an empty record supersedes the pending report. An old list retains
  // its session id and label, but can no longer put the old topic on the pane.
  const clear = {
    ...working,
    revision: 9,
    dynamic_title: null,
    osc_title: null,
    session_title: null,
    program_status: null,
  };
  const second = conn.fetch();
  snapshots.receive(clear);
  conn.reply(waiting);
  const { candidates } = await second;
  expect(candidates[0]?.label).toBe(working.label);
  expect(candidates[0]?.program_status).toBeNull();
  const before = mergeTerminalCandidateEntries("ws", [working], []);
  const [entry] = mergeTerminalCandidateEntries("ws", candidates, before);
  expect(entry?.programStatus).toBeUndefined();
  expect(entry?.oscTitle).toBeUndefined();
  expect(entry?.sessionOscTitle).toBeUndefined();
  expect(entry?.dynamicTitle).toBeUndefined();
  expect(entry?.sessionId).toBe(before[0]?.sessionId);
  expect(snapshots.receive(waiting)).toBe(false);

  // The later candidate can also arrive first, before a delayed main replay.
  const third = conn.fetch();
  conn.reply({ ...waiting, revision: 10 });
  await third;
  expect(snapshots.receive(clear)).toBe(false);
  expect(snapshots.currentCandidates("ws", [working])[0]?.program_status).toEqual(
    waiting.program_status,
  );
});

test("reconnect retires outstanding responses; another host and older hosts establish their own state", async () => {
  const a = host();
  const b = host();
  terminalPaneSnapshots(a.client).receive({ ...working, revision: 100 });
  const stale = a.fetch();
  resetTerminalPaneSnapshots(a.client);
  a.reply(working);
  await expect(stale).rejects.toThrow("Terminal connection changed");

  const resumed = a.fetch();
  a.reply({ ...working, revision: 1, program_status: { app: "pi", state: "done" } });
  const latest = (await resumed).candidates;
  expect(latest[0]?.program_status?.state).toBe("done");
  expect(terminalPaneSnapshots(a.client).currentCandidates("ws", [working])[0]?.revision).toBe(1);
  const otherHost = b.fetch();
  b.reply({ ...working, revision: undefined });
  expect((await otherHost).candidates[0]?.program_status?.state).toBe("working");

  // Old hosts omit title/revision fields on partial candidates.
  const [legacy] = mergeTerminalCandidateEntries(
    "ws",
    [{ ...working, revision: undefined, osc_title: undefined }],
    mergeTerminalCandidateEntries("ws", [working], []),
  );
  expect(legacy?.oscTitle).toBe("First topic");
});

test("older hosts preserve a live approval and clear across delayed candidate pages", async () => {
  const conn = host();
  const legacy = { ...working, revision: undefined };
  const snapshots = terminalPaneSnapshots(conn.client);
  const request = conn.fetch();
  const permission = { app: "pi", state: "blocked", kind: "permission" } as const;
  expect(snapshots.receive({ ...legacy, program_status: permission })).toBe(true);
  conn.reply(legacy);
  expect((await request).candidates[0]?.program_status).toEqual(permission);

  const delayed = conn.fetch();
  snapshots.receive({ ...legacy, osc_title: null, program_status: null });
  conn.reply(legacy);
  const { candidates } = await delayed;
  expect(candidates[0]?.program_status).toBeNull();
  expect(candidates[0]?.osc_title).toBeNull();
  const before = mergeTerminalCandidateEntries("ws", [legacy], []);
  expect(mergeTerminalCandidateEntries("ws", candidates, before)[0]?.oscTitle).toBeUndefined();

  // A request begun after that notification can observe subsequent activity.
  const fresh = conn.fetch();
  conn.reply(legacy);
  expect((await fresh).candidates[0]?.program_status?.state).toBe("working");
  resetTerminalPaneSnapshots(conn.client);
  const cold = conn.fetch();
  conn.reply(legacy);
  expect((await cold).candidates[0]?.osc_title).toBe(legacy.osc_title);
});

test("two legacy requests resolving out of order keep the later result and its sparse metadata", async () => {
  const conn = host();
  const legacy = { ...working, revision: undefined };
  const snapshots = terminalPaneSnapshots(conn.client);
  snapshots.receive(legacy);
  const slow = conn.fetch();
  const fast = conn.fetch();
  const sparse = {
    ...legacy,
    session_title: undefined,
    dynamic_title: undefined,
    osc_title: null,
    program_status: undefined,
  };
  conn.reply(sparse, 1);
  const newest = (await fast).candidates[0]!;
  expect(newest).toMatchObject({
    session_title: "First topic",
    dynamic_title: "pi",
    osc_title: null,
    program_status: legacy.program_status,
  });
  conn.reply(legacy);
  expect((await slow).candidates[0]).toEqual(newest);

  const live = { workspace_id: "ws", tmux_window_name: "7", dynamic_title: "Changed" };
  snapshots.receive(live);
  const [cached] = snapshots.currentCandidates("ws", [legacy]);
  expect(cached).toMatchObject({
    dynamic_title: "Changed",
    session_title: "First topic",
    osc_title: null,
    program_status: legacy.program_status,
  });
  const [visible] = applyServerTerminalTitle(
    mergeTerminalCandidateEntries("ws", [newest], []),
    live,
  );
  expect(visible).toMatchObject({
    dynamicTitle: "Changed",
    sessionOscTitle: "First topic",
    programStatus: legacy.program_status,
  });
  const [cleared] = applyServerTerminalTitle([visible!], { ...live, revision: 10 });
  expect(cleared?.sessionOscTitle).toBeUndefined();
  expect(cleared?.programStatus).toBeUndefined();
});

test("same-name windows with different indices keep independent owner revisions and metadata", () => {
  const snapshots = terminalPaneSnapshots(host().client);
  const owner = { ...working, id: "attached", tmux_window_index: 1, session_id: "pty1" };
  const sibling = {
    ...working,
    id: "other",
    tmux_window_index: 2,
    revision: 15,
    program_status: null,
    session_title: undefined,
  };
  const alias = { ...owner, id: "second-attachment", session_id: "pty2" };
  const rows = [sibling, owner, alias];
  snapshots.receiveCandidates("ws", rows, snapshots.beginRequest());
  const waiting = {
    ...owner,
    revision: 8,
    program_status: { state: "blocked", kind: "permission" } as const,
  };
  expect(snapshots.receive(waiting)).toBe(true);
  expect(snapshots.receive({ ...waiting, tmux_window_index: undefined, revision: 20 })).toBe(false);
  const applied = snapshots.currentCandidates("ws", rows);
  expect(applied.map((r) => r.program_status)).toEqual([
    null,
    waiting.program_status,
    waiting.program_status,
  ]);
  const visible = applyServerTerminalTitle(
    mergeTerminalCandidateEntries("ws", rows, []),
    { ...waiting, tmux_window_name: "7" },
    snapshots.isAmbiguous("ws", "7"),
  );
  expect(visible.find((e) => e.id === sibling.id)?.programStatus).toBeUndefined();
  expect(visible.find((e) => e.id === owner.id)?.programStatus).toEqual(waiting.program_status);

  const old = snapshots.beginRequest();
  const remaining = snapshots.receiveCandidates("ws", [owner], snapshots.beginRequest());
  expect(remaining[0]?.program_status).toEqual(waiting.program_status);
  expect(snapshots.receiveCandidates("ws", rows, old)).toEqual(remaining);
  // With no physical ambiguity a reattached client's new index and UUID retain the logical pane.
  const reindexed = { ...owner, tmux_window_index: 4, session_id: "another-pty" };
  expect(
    snapshots.receiveCandidates("ws", [reindexed], snapshots.beginRequest())[0]?.program_status,
  ).toEqual(waiting.program_status);
});

test("pre-inventory reports from two same-name windows stay independent across a sibling retirement", () => {
  const snapshots = terminalPaneSnapshots(host().client);
  const firstList = snapshots.beginRequest();
  const left = { ...working, id: "left", tmux_window_index: 1, revision: 11 };
  const right = { ...working, id: "right", tmux_window_index: 2, revision: 20 };
  snapshots.receive(right);
  const waiting = { state: "blocked", kind: "permission" } as const;
  snapshots.receive({ ...left, revision: 19, program_status: waiting });
  const existing = mergeTerminalCandidateEntries("ws", [left, right], []);
  const replay = {
    workspace_id: "ws",
    tmux_window_name: "7",
    tmux_window_index: 1,
    program_status: waiting,
  };
  const updated = applyServerTerminalTitle(existing, replay);
  expect(updated.find((entry) => entry.id === "right")?.programStatus).toEqual(
    working.program_status,
  );
  expect(updated.find((entry) => entry.id === "left")?.programStatus).toEqual(waiting);
  expect(applyServerTerminalTitle(existing, { ...replay, tmux_window_index: undefined })).toEqual(
    existing,
  );
  const rows = snapshots.receiveCandidates("ws", [left, right], firstList);
  expect(rows[0]?.program_status).toEqual(waiting);
  expect(rows[1]?.program_status).toEqual(right.program_status);

  // An older inventory plus a late live notification for the removed sibling
  // must not re-open it or project its higher revision onto the survivor.
  const stale = snapshots.beginRequest();
  const latest = snapshots.receiveCandidates("ws", [left], snapshots.beginRequest());
  expect(snapshots.receive({ ...right, revision: 23, program_status: { state: "done" } })).toBe(
    false,
  );
  expect(snapshots.receiveCandidates("ws", [left, right], stale)).toEqual(latest);
  expect(snapshots.currentCandidates("ws", [left, right])).toEqual(latest);
  expect(snapshots.currentCandidates("ws", [left])[0]?.program_status).toEqual(waiting);
  const returned = {
    ...right,
    revision: 21,
    program_status: { app: "codex", state: "idle" } as const,
  };
  const restored = snapshots.receiveCandidates("ws", [returned, left], snapshots.beginRequest());
  expect(restored[0]).toMatchObject({ revision: 21, program_status: returned.program_status });
  expect(restored[1]?.program_status).toEqual(waiting);
  snapshots.receiveCandidates("ws", [left], snapshots.beginRequest());
  // Legacy snapshots can omit the index while the name remains unambiguous.
  const missingIndex = { ...left, tmux_window_index: undefined };
  expect(
    snapshots.receiveCandidates("ws", [missingIndex], snapshots.beginRequest())[0]?.program_status,
  ).toEqual(waiting);
  // An indexed torn-down window can genuinely be reused for a different program.
  const replaced = { ...left, revision: 30, program_status: null };
  expect(
    snapshots.receiveCandidates("ws", [replaced], snapshots.beginRequest())[0]?.program_status,
  ).toBeNull();
});

test("unaddressable same-name candidates keep their own data in the cache and retained screen", () => {
  // Older hosts supply neither @id nor the reporter's master session. Both a
  // pair with unknown indices and two different masters at index 1 are ambiguous.
  for (const index of [null, 1]) {
    const snapshots = terminalPaneSnapshots(host().client);
    const left = { ...working, id: "left", tmux_session: "canonical", tmux_window_index: index };
    const right = {
      ...left,
      id: "right",
      tmux_session: "legacy",
      revision: 10,
      osc_title: "Right topic",
      program_status: { app: "codex", state: "idle" } as const,
    };
    const rows = [left, right];
    const retained = mergeTerminalCandidateEntries("ws", rows, []);
    const unidentified = {
      workspace_id: "ws",
      tmux_window_name: "7",
      tmux_window_index: index,
      revision: 20,
      osc_title: null,
      program_status: null,
    };
    expect(applyServerTerminalTitle(retained, unidentified)).toEqual(retained);
    expect(snapshots.receiveCandidates("ws", rows, snapshots.beginRequest())).toEqual(rows);
    expect(snapshots.receive(unidentified)).toBe(false);
    expect(snapshots.currentCandidates("ws", rows)).toEqual(rows);
  }
});
