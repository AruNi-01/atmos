import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { makeCenterSpaceKey } from "@/app-shell/center-space/center-space";
import {
  beginTerminalProgramAttach,
  clearTerminalProgramStatuses,
  paneProgramIndicator,
  setTerminalProgramStatus,
  useTerminalProgramStatuses,
} from "../../store/terminal-program-status-store";
import { useTerminalStore } from "../../store/use-terminal-store";
import type { TerminalPaneProps } from "../../types/index";
import {
  readCachedDynamicTitle,
  readCachedOscTitle,
  resetCachedDynamicTitlesForTests,
  writeCachedDynamicTitle,
  writeCachedOscTitle,
} from "../terminal-dynamic-title-cache";
import { applyServerTerminalTitle } from "../terminal-server-title";
import { hydratePersistedTab } from "../../store/terminal-store-helpers";

const initialState = useTerminalStore.getInitialState();
const owners = [
  { scope: makeCenterSpaceKey("ws-1", "space-b"), workspace: "ws-1", window: "cs__space-b__1" },
  { scope: makeCenterSpaceKey("ws-1", "space-c"), workspace: "ws-1", window: "cs__space-c__1" },
  { scope: "ws-1", workspace: "ws-1", window: "1" },
  { scope: "ws-2", workspace: "ws-2", window: "1" },
];

beforeEach(() => {
  clearTerminalProgramStatuses();
  resetCachedDynamicTitlesForTests();
  useTerminalStore.setState(initialState, true);
  const workspacePanes: Record<string, Record<string, TerminalPaneProps>> = {};
  for (const owner of owners) {
    const pane: TerminalPaneProps = {
      id: owner.scope,
      label: "1",
      sessionId: `session-${owner.scope}`,
      workspaceId: owner.workspace,
      tmuxWindowName: owner.window,
      dynamicTitle: "grok",
      oscTitle: `Topic for ${owner.scope}`,
    };
    workspacePanes[owner.scope] = { [pane.id]: pane };
    writeCachedDynamicTitle(owner.workspace, owner.window, pane.dynamicTitle);
    writeCachedOscTitle(owner.workspace, owner.window, pane.oscTitle);
  }
  useTerminalStore.setState({ workspacePanes });
});

afterEach(() => {
  useTerminalStore.setState(initialState, true);
  resetCachedDynamicTitlesForTests();
});

describe("applyServerTerminalTitle space isolation", () => {
  for (const owner of owners) {
    it(`updates only ${owner.workspace}/${owner.window} panes and cache`, () => {
      const previous = useTerminalStore.getState().workspacePanes;
      applyServerTerminalTitle({
        workspace_id: owner.workspace,
        tmux_window_name: owner.window,
        session_id: `session-${owner.scope}`,
        dynamic_title: "new-command",
        session_title: "Updated topic",
      });

      const next = useTerminalStore.getState().workspacePanes;
      for (const candidate of owners) {
        const matches = candidate === owner;
        const dynamicTitle = matches ? "new-command" : "grok";
        const oscTitle = matches ? "Updated topic" : `Topic for ${candidate.scope}`;
        expect(next[candidate.scope]?.[candidate.scope]?.dynamicTitle).toBe(dynamicTitle);
        expect(next[candidate.scope]?.[candidate.scope]?.oscTitle).toBe(oscTitle);
        expect(readCachedDynamicTitle(candidate.workspace, candidate.window)).toBe(dynamicTitle);
        expect(readCachedOscTitle(candidate.workspace, candidate.window)).toBe(oscTitle);
        if (!matches) expect(next[candidate.scope]).toBe(previous[candidate.scope]);
      }
    });
  }

  it("uses the exact owner's topic when replaying a title without a new topic", () => {
    applyServerTerminalTitle({
      workspace_id: "ws-1",
      tmux_window_name: "1",
      session_id: "session-ws-1",
      dynamic_title: "grok",
      session_title: null,
    });

    for (const owner of owners) {
      expect(readCachedDynamicTitle(owner.workspace, owner.window)).toBe("grok");
      expect(readCachedOscTitle(owner.workspace, owner.window)).toBe(`Topic for ${owner.scope}`);
      expect(useTerminalStore.getState().workspacePanes[owner.scope]?.[owner.scope]?.oscTitle).toBe(
        `Topic for ${owner.scope}`,
      );
    }
  });
});

it("replays program status before layout mount and clears only the stable pane it owns", () => {
  useTerminalStore.setState({ workspacePanes: {} });
  const message = {
    workspace_id: "ws-1",
    tmux_window_name: "1",
    session_id: "initial",
    session_title: "Draft",
  };
  const program = { app: "pi", state: "blocked", kind: "question" } as const;
  applyServerTerminalTitle({ ...message, program_status: program });
  applyServerTerminalTitle({ ...message, workspace_id: "ws-2", program_status: program });
  expect(useTerminalProgramStatuses.getState().get("ws-1:1")).toEqual({
    ...program,
    oscTitle: "Draft",
  });
  applyServerTerminalTitle({
    ...message,
    session_id: "new-attach",
    program_status: { app: "pi", state: "done" },
  });
  expect(useTerminalProgramStatuses.getState().get("ws-1:1")?.kind).toBeUndefined();
  applyServerTerminalTitle({ ...message, program_status: null });
  expect(useTerminalProgramStatuses.getState().has("ws-1:1")).toBe(false);
  expect(useTerminalProgramStatuses.getState().get("ws-2:1")?.state).toBe("blocked");
  useTerminalProgramStatuses.setState(new Map(), true);
});

it("retires the cached topic and foreground command when a reporting pane is destroyed", () => {
  const update = {
    workspace_id: "ws-1",
    tmux_window_name: "1",
    session_id: "session",
    program_status: null,
    osc_title: null,
    dynamic_title: null,
    session_title: null,
  };
  applyServerTerminalTitle(update);
  expect(readCachedOscTitle("ws-1", "1")).toBeUndefined();
  expect(readCachedDynamicTitle("ws-1", "1")).toBeUndefined();
  expect(useTerminalStore.getState().workspacePanes["ws-1"]?.["ws-1"]?.oscTitle).toBeUndefined();
});

it("restores a fallback CLI's last OSC from an early replay in the matching center space", () => {
  useTerminalStore.setState({ workspacePanes: {} });
  const owner = owners[0]!;
  const msg = {
    workspace_id: owner.workspace,
    tmux_window_name: owner.window,
    session_id: "s",
    dynamic_title: "opencode",
    program_status: null,
  };
  const title = "OC | Review; notes";
  applyServerTerminalTitle({ ...msg, osc_title: title, session_title: title });
  expect(readCachedOscTitle(owner.workspace, owner.window)).toBe(title);
  const saved = {
    id: "terminal",
    title: "Term",
    closable: true,
    layout: "p",
    panes: { p: { id: "p", label: "1", workspaceId: owner.workspace, tmuxWindowName: "1" } },
  };
  const restored = hydratePersistedTab(owner.scope, saved, new Set());
  expect(restored?.panes.p).toMatchObject({
    tmuxWindowName: owner.window,
    dynamicTitle: "opencode",
    oscTitle: title,
  });
  applyServerTerminalTitle({ ...msg, osc_title: null, session_title: null });
  expect(readCachedOscTitle(owner.workspace, owner.window)).toBeUndefined();
  expect(hydratePersistedTab(owner.scope, saved, new Set())?.panes.p?.oscTitle).toBeUndefined();
});

it("keeps host clears authoritative over legacy pane fields during layout hydration", () => {
  useTerminalStore.setState({ workspacePanes: {} });
  const owner = owners[0]!;
  const windowName = "cs__space-b__9";
  const legacyPane = {
    id: "p",
    label: "9",
    tmuxWindowName: "9",
    dynamicTitle: "grok",
    oscTitle: "Old conversation",
  };
  const layout = {
    id: "terminal",
    title: "Term",
    closable: true,
    layout: "p",
    panes: { p: legacyPane },
  };
  const hydrate = () => hydratePersistedTab(owner.scope, layout, new Set())?.panes.p;
  // A paint-scoped legacy cache can outlive migration to the host workspace key.
  writeCachedOscTitle(owner.scope, windowName, "Old conversation");
  expect(hydrate()?.dynamicTitle).toBe("grok");
  expect(hydrate()?.oscTitle).toBe("Old conversation");

  const msg = {
    workspace_id: owner.workspace,
    tmux_window_name: windowName,
    session_id: "s",
    program_status: null,
    session_title: null,
    osc_title: null,
  };
  for (const dynamic_title of [".../repo", null]) {
    applyServerTerminalTitle({ ...msg, dynamic_title });
    expect(hydrate()?.oscTitle).toBeUndefined();
    expect(hydrate()?.dynamicTitle).toBe(dynamic_title ?? undefined);
    expect(readCachedOscTitle(owner.workspace, windowName)).toBeUndefined();
  }
});

it("restores a direct attach without replacing newer live reports or explicit clears", () => {
  const pane = "restore:7";
  clearTerminalProgramStatuses();
  const done = { app: "pi", state: "done" } as const;
  beginTerminalProgramAttach(pane)(done);
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
  beginTerminalProgramAttach(pane)(undefined);
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
  const stale = beginTerminalProgramAttach(pane);
  setTerminalProgramStatus(pane, null);
  stale(done);
  expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
  const previous = beginTerminalProgramAttach(pane);
  const current = beginTerminalProgramAttach(pane);
  previous(done);
  current({ state: "working" });
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("working");
  beginTerminalProgramAttach(pane)(null);
  expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
});

describe("ordering across the main and direct PTY sockets", () => {
  const pane = "ws-1:1";
  const working = { app: "pi", state: "working" } as const;
  const done = { app: "pi", state: "done" } as const;
  function main(revision: number, program_status: typeof working | typeof done | null) {
    applyServerTerminalTitle({
      workspace_id: "ws-1",
      tmux_window_name: "1",
      session_id: "main",
      revision,
      program_status,
      session_title: program_status ? "Topic" : null,
      osc_title: null,
      dynamic_title: null,
    });
  }

  for (const first of ["main", "pty"]) {
    it(`restores a newer PTY snapshot over an old reconnect replay (${first} first)`, () => {
      const attach = beginTerminalProgramAttach(pane);
      if (first === "main") main(10, working);
      attach(done, 12);
      if (first === "pty") main(10, working);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
      main(12, done);
      expect(useTerminalProgramStatuses.getState().get(pane)?.oscTitle).toBe("Topic");
    });

    it(`keeps a newer live report over a delayed PTY snapshot (${first} first)`, () => {
      const attach = beginTerminalProgramAttach(pane);
      if (first === "main") main(13, done);
      attach(working, 12);
      if (first === "pty") main(13, done);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
      main(10, working);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
    });

    it(`does not resurrect an explicit clear from either socket (${first} first)`, () => {
      const attach = beginTerminalProgramAttach(pane);
      if (first === "main") main(15, null);
      attach(working, 14);
      if (first === "pty") main(15, null);
      main(10, working);
      expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
      expect(readCachedOscTitle("ws-1", "1")).toBeUndefined();

      const clearedAttach = beginTerminalProgramAttach(pane);
      if (first === "main") main(16, done);
      clearedAttach(null, 19);
      if (first === "pty") main(16, done);
      expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
      main(20, working);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("working");
    });
  }
});

it("keeps live hook decisions and completion attention on the selected pane", () => {
  const done = { state: "done" } as const;
  expect(paneProgramIndicator(done, "idle", "task_complete", false, true)).toEqual(done);
  expect(paneProgramIndicator(done, "idle", "task_complete", false, false)).toBeUndefined();
  expect(paneProgramIndicator({ state: "error" }, "running", null, false, false)).toBeUndefined();
  expect(paneProgramIndicator(done, "permission_request", null, false, true)).toBeUndefined();
  expect(paneProgramIndicator({ state: "idle" }, "idle", null, true, false)).toEqual(done);
});

it("merges live, extra-space cache and legacy layout titles one field at a time", () => {
  const owner = owners[0]!;
  const target = "cs__space-b__8";
  const saved = {
    id: "p",
    label: "8",
    tmuxWindowName: "8",
    dynamicTitle: "old",
    oscTitle: "Saved",
  };
  const layout = {
    id: "terminal",
    title: "Term",
    closable: true,
    layout: "p",
    panes: { p: saved },
  };
  writeCachedOscTitle(owner.scope, target, "Scoped topic");
  const live = {
    id: "p",
    label: "8",
    workspaceId: owner.workspace,
    sessionId: "s",
    dynamicTitle: "new",
  };
  expect(hydratePersistedTab(owner.scope, layout, new Set(), { p: live })?.panes.p).toMatchObject({
    dynamicTitle: "new",
    oscTitle: "Scoped topic",
  });
});
