// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { expect, test } from "bun:test";
import type { TerminalWorkspaceCandidate } from "@atmos/api-types/ws/dto/terminal";
import type { MobileWsClient } from "./mobile-ws-client";
import { resetTerminalPaneSnapshots, terminalPaneSnapshots } from "./terminal-pane-snapshots";
import { wsActions } from "./ws-actions";
import { mergeTerminalCandidateEntries } from "../features/terminal/terminal-selection";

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
  let reply: (page: { candidates: TerminalWorkspaceCandidate[] }) => void = () => {
    throw new Error("No pending candidate request");
  };
  const client = {
    request: () =>
      new Promise((resolve) => {
        reply = resolve;
      }),
  } as unknown as MobileWsClient;
  return {
    client,
    fetch: () => wsActions.terminalWorkspaceCandidates(client, { workspace_id: "ws" }),
    reply: (candidate: TerminalWorkspaceCandidate) => reply({ candidates: [candidate] }),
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
  expect(snapshots.applyTo([working])[0]?.program_status).toEqual(waiting.program_status);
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
  expect(terminalPaneSnapshots(a.client).applyTo([working])[0]?.revision).toBe(1);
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
