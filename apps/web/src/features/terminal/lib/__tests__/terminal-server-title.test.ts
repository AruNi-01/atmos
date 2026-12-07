import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { makeCenterSpaceKey } from "@/app-shell/center-space/center-space";
import {
  paneProgramIndicator,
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
import {
  applyServerTerminalTitle,
  beginTerminalProgramAttach,
  clearTerminalProgramStatuses,
  getAttachedTerminalWindow,
  retireMissingTerminalWindow,
} from "../terminal-server-title";
import { terminalReattachUrl } from "../terminal-ws-url";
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
  beginTerminalProgramAttach("restore", "7")(done);
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
  beginTerminalProgramAttach("restore", "7")(undefined);
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
  const stale = beginTerminalProgramAttach("restore", "7");
  applyServerTerminalTitle({
    workspace_id: "restore",
    tmux_window_name: "7",
    session_id: "old",
    program_status: null,
  });
  stale(done);
  expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
  const previous = beginTerminalProgramAttach("restore", "7");
  const current = beginTerminalProgramAttach("restore", "7");
  previous(done);
  current({ state: "working" });
  expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("working");
  beginTerminalProgramAttach("restore", "7")(null);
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
      const attach = beginTerminalProgramAttach("ws-1", "1");
      if (first === "main") main(10, working);
      attach(done, 12);
      if (first === "pty") main(10, working);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
      main(12, done);
      expect(useTerminalProgramStatuses.getState().get(pane)?.oscTitle).toBe("Topic");
    });

    it(`keeps a newer live report over a delayed PTY snapshot (${first} first)`, () => {
      const attach = beginTerminalProgramAttach("ws-1", "1");
      if (first === "main") main(13, done);
      attach(working, 12);
      if (first === "pty") main(13, done);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
      main(10, working);
      expect(useTerminalProgramStatuses.getState().get(pane)?.state).toBe("done");
    });

    it(`does not resurrect an explicit clear from either socket (${first} first)`, () => {
      const attach = beginTerminalProgramAttach("ws-1", "1");
      if (first === "main") main(15, null);
      attach(working, 14);
      if (first === "pty") main(15, null);
      main(10, working);
      expect(useTerminalProgramStatuses.getState().has(pane)).toBe(false);
      expect(readCachedOscTitle("ws-1", "1")).toBeUndefined();

      const clearedAttach = beginTerminalProgramAttach("ws-1", "1");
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

describe("same-name physical tmux windows", () => {
  const state = () => useTerminalProgramStatuses.getState().get("ws-1:1");
  const pane = () => useTerminalStore.getState().workspacePanes["ws-1"]?.["ws-1"];
  const own = { app: "pi", state: "blocked", kind: "permission" } as const;
  const other = { app: "codex", state: "done" } as const;
  const begin = () => beginTerminalProgramAttach("ws-1", "1");
  const send = (
    id: string,
    revision: number,
    status: typeof own | typeof other | null,
    name = "1",
  ) => {
    applyServerTerminalTitle({
      workspace_id: "ws-1",
      tmux_window_name: name,
      tmux_window_index: 3,
      tmux_window_id: id,
      revision,
      session_id: "reporter",
      program_status: status,
      osc_title: status ? `Topic ${id}` : null,
      session_title: status ? `Topic ${id}` : null,
      dynamic_title: status?.app ?? null,
    });
  };

  for (const order of ["replay first", "attach first"]) {
    it(`keeps the attached owner's status, title, user label and cache (${order})`, () => {
      const current = pane()!;
      useTerminalStore.setState((s) => ({
        workspacePanes: {
          ...s.workspacePanes,
          "ws-1": { "ws-1": { ...current, customLabel: "Release" } },
        },
      }));
      const attach = begin();
      if (order === "replay first") {
        send("@other", 99, other);
        send("@own", 13, own);
        expect(state()).toBeUndefined();
        expect(readCachedOscTitle("ws-1", "1")).not.toBe("Topic @other");
      }
      attach(own, 12, "@own");
      if (order === "attach first") {
        send("@other", 99, other);
        send("@own", 13, own);
      }
      send("@other", 101, null);
      expect(state()).toMatchObject(own);
      expect(pane()).toMatchObject({ oscTitle: "Topic @own", customLabel: "Release" });
      expect(readCachedDynamicTitle("ws-1", "1")).toBe("pi");
      clearTerminalProgramStatuses(true);
      send("@other", 102, other);
      send("@own", 8, other);
      expect(state()).toMatchObject(own);
      expect(pane()?.oscTitle).toBe("Topic @own");
      send("@own", 14, null);
      send("@other", 103, other);
      expect(state()).toBeUndefined();
      expect(pane()?.oscTitle).toBeUndefined();
      expect(pane()?.customLabel).toBe("Release");
    });
  }

  for (const canceled of [true, false]) {
    it(`reconciles newer buffered observations when a provisional attachment ${canceled ? "closes" : "binds"}`, () => {
      send("@own", 1, other);
      const attach = begin();
      send("@own", 4, own);
      if (canceled) attach();
      else attach(other, 3, "@own");
      expect(state()).toMatchObject(own);
      expect(pane()?.oscTitle).toBe("Topic @own");
    });
  }

  it("clears provisional state if an unconfirmed PTY closes with two possible owners", () => {
    send("@other", 5, other);
    const attach = begin();
    send("@own", 7, own);
    attach();
    expect(state()).toBeUndefined();
    expect(pane()?.oscTitle).toBeUndefined();
    expect(readCachedOscTitle("ws-1", "1")).toBeUndefined();
  });

  it("tracks a verified owner's native rename across direct attach, old-name clearing and reuse", () => {
    const attach = begin();
    send("@own", 12, null);
    send("@own", 13, own, "renamed");
    attach(other, 11, "@own");
    expect(state()).toMatchObject(own);
    expect(useTerminalProgramStatuses.getState().has("ws-1:renamed")).toBe(false);
    expect(readCachedOscTitle("ws-1", "renamed")).toBeUndefined();
    send("@own", 12, null);
    send("@other", 20, other);
    expect(pane()?.oscTitle).toBe("Topic @own");
    send("@own", 15, other, "renamed");
    expect(state()).toMatchObject(other);
    expect(useTerminalProgramStatuses.getState().has("ws-1:renamed")).toBe(false);
    expect(readCachedOscTitle("ws-1", "renamed")).toBeUndefined();
    attach();
    expect(getAttachedTerminalWindow("ws-1", "1")).toBeUndefined();
    expect(state()?.oscTitle).toBe("Topic @other");
    expect(useTerminalProgramStatuses.getState().get("ws-1:renamed")?.oscTitle).toBe("Topic @own");
  });

  it("distinguishes an empty old-host window from one with omitted title fields", () => {
    send("@1", 2, own);
    const clear = {
      workspace_id: "ws-1",
      tmux_window_name: "1",
      tmux_window_id: "@2",
      session_id: "old",
      osc_title: null,
      dynamic_title: null,
      session_title: null,
    };
    applyServerTerminalTitle(clear);
    expect(state()).toMatchObject(own);
    expect(pane()?.oscTitle).toBe("Topic @1");
    applyServerTerminalTitle({ ...clear, session_title: undefined, dynamic_title: "codex" });
    expect(state()).toBeUndefined();
  });
  it("drops a provisional sibling title when the PTY identifies a different window", () => {
    send("@other", 90, other);
    expect(pane()?.oscTitle).toBe("Topic @other");
    const outdated = begin();
    const actual = begin();
    outdated(other, 105, "@other");
    actual(own, 12, "@own");
    expect(getAttachedTerminalWindow("ws-1", "1")).toBe("@own");
    expect(state()).toEqual(own);
    expect(readCachedOscTitle("ws-1", "1")).toBeUndefined();
    expect(pane()?.oscTitle).toBeUndefined();
    send("@other", 106, other);
    expect(state()).toEqual(own);
    send("@own", 12, own);
    expect(state()?.oscTitle).toBe("Topic @own");
  });

  it("keeps ambiguous early replay out of hydration and recovers a remaining owner after a clear", () => {
    useTerminalStore.setState({ workspacePanes: {} });
    send("@other", 30, other);
    send("@own", 14, own);
    expect(state()).toBeUndefined();
    const saved = {
      id: "tab",
      title: "Tab",
      closable: true,
      layout: "p",
      panes: {
        p: {
          id: "p",
          label: "1",
          customLabel: "My terminal",
          tmuxWindowName: "1",
          oscTitle: "Stale",
        },
      },
    };
    const hydrate = () => hydratePersistedTab("ws-1", saved, new Set())?.panes.p;
    expect(hydrate()?.oscTitle).toBeUndefined();
    expect(hydrate()?.customLabel).toBe("My terminal");
    send("@other", 31, null);
    send("@other", 29, other);
    expect(state()).toMatchObject(own);
    expect(hydrate()?.oscTitle).toBe("Topic @own");
  });

  for (const first of ["center", "canvas"]) {
    it(`preserves concurrent views on one physical window when ${first} acknowledges and closes first`, () => {
      const center = {};
      const canvas = {};
      const open = (view: object) => beginTerminalProgramAttach("ws-1", "1", view);
      const tasks = { center: open(center), canvas: open(canvas) };
      const survivor = first === "center" ? "canvas" : "center";
      tasks[first](other, 10, "@own");
      tasks[survivor](own, 12, "@own");
      send("@other", 80, other);
      expect(state()).toMatchObject(own);
      tasks[first]();
      expect(getAttachedTerminalWindow("ws-1", "1")).toBe("@own");
      const stale = tasks[survivor];
      const retry = open(survivor === "canvas" ? canvas : center);
      stale();
      stale(other, 90, "@other");
      send("@own", 15, own);
      retry(other, 11, "@own");
      expect(state()).toMatchObject(own);
      expect(pane()?.oscTitle).toBe("Topic @own");
      retry();
      expect(getAttachedTerminalWindow("ws-1", "1")).toBeUndefined();
      expect(state()).toBeUndefined();
    });
  }

  it("releases a view on the new native name while another view still follows the original alias", () => {
    const center = beginTerminalProgramAttach("ws-1", "1", {});
    center(own, 10, "@own");
    send("@own", 13, own, "renamed");
    const canvas = beginTerminalProgramAttach("ws-1", "renamed", {});
    canvas(own, 13, "@own");
    expect(useTerminalProgramStatuses.getState().get("ws-1:renamed")).toMatchObject(own);
    canvas();
    expect(useTerminalProgramStatuses.getState().has("ws-1:renamed")).toBe(false);
    expect(readCachedOscTitle("ws-1", "renamed")).toBeUndefined();
    expect(state()).toMatchObject(own);
    center();
    expect(state()).toBeUndefined();
    expect(useTerminalProgramStatuses.getState().get("ws-1:renamed")).toMatchObject(own);
  });

  it("isolates confirmed conflicting windows until a surviving view can restore its own latest report", () => {
    const center = beginTerminalProgramAttach("ws-1", "1", {});
    const canvas = beginTerminalProgramAttach("ws-1", "1", {});
    send("@own", 9, other);
    center(own, 12, "@own");
    canvas(other, 90, "@other");
    expect(state()).toBeUndefined();
    expect(pane()?.oscTitle).toBeUndefined();
    send("@other", 95, other);
    send("@own", 10, other);
    expect(state()).toBeUndefined();
    canvas();
    expect(state()).toMatchObject(own);
    expect(pane()?.oscTitle).toBe("Topic @own");
    send("@other", 101, other);
    expect(state()).toMatchObject(own);
    center();
  });

  it("retires a superseded same-name snapshot when the replacement closes, allowing fresh reports", () => {
    const original = begin();
    original(other, 4, "@old");
    send("@old", 6, other);
    const next = begin();
    next(own, 14, "@new");
    send("@old", 12, other);
    next();
    send("@old", 14, other);
    expect(state()).toMatchObject(own);
    expect(pane()?.oscTitle).toBeUndefined();
    send("@unrelated", 3, other);
    expect(pane()?.oscTitle).toBe("Topic @unrelated");
    send("@unrelated", 15, null);
    send("@old", 16, own);
    expect(pane()?.oscTitle).toBe("Topic @old");
  });

  it("retains a verified sibling on its native alias during replacement until it releases the missing window", () => {
    const center = begin();
    center(other, 7, "@old");
    send("@old", 8, other, "renamed");
    const canvas = beginTerminalProgramAttach("ws-1", "renamed", {});
    canvas(other, 8, "@old");
    retireMissingTerminalWindow("ws-1", "1", "@old");
    center();
    const next = begin();
    next(own, 20, "@new");
    next();
    expect(state()).toMatchObject(own);
    canvas(other, 8, "@old");
    expect(getAttachedTerminalWindow("ws-1", "renamed")).toBe("@old");
    expect(useTerminalProgramStatuses.getState().get("ws-1:renamed")).toMatchObject(other);
    canvas();
    send("@old", 33, other, "renamed");
    expect(useTerminalProgramStatuses.getState().has("ws-1:renamed")).toBe(false);
    expect(state()).toMatchObject(own);
  });

  it("requires new owner proof after a verified disappearance, even for a queued newer revision or new alias", () => {
    const old = begin();
    old(other, 5, "@old");
    send("@old", 10, other);
    const pending = beginTerminalProgramAttach("ws-1", "pending", {});
    retireMissingTerminalWindow("ws-1", "1", "@old");
    old();
    const next = begin();
    next(own, 7, "@new");
    send("@old", 12, other);
    send("@old", 16, other, "another-name");
    pending(other, 19, "@old");
    next();
    expect(state()).toMatchObject(own);
    expect(useTerminalProgramStatuses.getState().has("ws-1:another-name")).toBe(false);
    expect(getAttachedTerminalWindow("ws-1", "pending")).toBeUndefined();
    const reused = beginTerminalProgramAttach("ws-1", "another-name", {});
    reused(own, 22, "@old");
    send("@old", 23, own, "another-name");
    expect(useTerminalProgramStatuses.getState().get("ws-1:another-name")?.oscTitle).toBe(
      "Topic @old",
    );
  });

  for (const order of ["before opening", "before the ACK", "after the ACK"]) {
    it(`restores the reused owner's versioned title when replay arrives ${order}`, () => {
      const old = begin();
      old(other, 7, "@reused");
      const pendingAlias = beginTerminalProgramAttach("ws-1", "old-alias", {});
      retireMissingTerminalWindow("ws-1", "1", "@reused");
      old();
      const report = () => send("@reused", 24, own, "new-name");
      if (order === "before opening") report();
      const fresh = begin();
      if (order === "before the ACK") report();
      expect(state()).toBeUndefined();
      expect(readCachedOscTitle("ws-1", "new-name")).toBeUndefined();
      fresh(own, 24, "@reused");
      if (order === "after the ACK") report();
      pendingAlias(other, 15, "@reused");
      expect(getAttachedTerminalWindow("ws-1", "old-alias")).toBeUndefined();
      expect(pane()?.oscTitle).toBe("Topic @reused");
      expect(pane()?.dynamicTitle).toBe("pi");
      expect(state()).toMatchObject({ ...own, oscTitle: "Topic @reused" });
      expect(readCachedOscTitle("ws-1", "new-name")).toBeUndefined();
    });
  }

  it("never caches a delayed old incarnation under another alias after the reused window is confirmed", () => {
    const old = begin();
    old(other, 7, "@reused");
    retireMissingTerminalWindow("ws-1", "1", "@reused");
    old();
    const first = beginTerminalProgramAttach("ws-1", "first", {});
    first(own, 30, "@reused");
    send("@reused", 12, other, "prior");
    const second = beginTerminalProgramAttach("ws-1", "second", {});
    second(own, 30, "@reused");
    expect(readCachedOscTitle("ws-1", "first")).toBeUndefined();
    expect(readCachedOscTitle("ws-1", "second")).toBeUndefined();
    first();
    second();
    send("@reused", 29, other, "prior");
    expect(readCachedOscTitle("ws-1", "prior")).toBeUndefined();
    send("@reused", 30, own, "actual");
    expect(readCachedOscTitle("ws-1", "actual")).toBe("Topic @reused");
  });

  it("keeps orphan and failed replays private and selects only a row confirmed by the reused owner's ACK", () => {
    const old = begin();
    old(other, 5, "@old");
    retireMissingTerminalWindow("ws-1", "1", "@old");
    old();
    const failed = begin();
    send("@old", 18, other);
    failed();
    failed(other, 18, "@old");
    const superseded = begin();
    const unrelated = begin();
    superseded(other, 18, "@old");
    unrelated(own, 7, "@different");
    expect(state()).toEqual(own);
    expect(pane()?.oscTitle).toBeUndefined();
    unrelated();
    const fresh = begin();
    fresh(own, 21, "@old");
    expect(pane()?.oscTitle).toBeUndefined();
    expect(state()).toEqual(own);
    retireMissingTerminalWindow("ws-1", "1", "@old");
    fresh();
    const newer = begin();
    send("@old", 30, own);
    send("@old", 27, other);
    newer(other, 29, "@old");
    expect(state()).toMatchObject(own);
    expect(pane()?.oscTitle).toBe("Topic @old");
  });

  it("requires comparable revisions on both the withheld replay and its owner proof", () => {
    const frame = {
      workspace_id: "ws-1",
      tmux_window_name: "1",
      tmux_window_id: "@old",
      session_id: "old",
      osc_title: "Unproven topic",
      program_status: other,
    };
    const first = begin();
    first(other, 5, "@old");
    for (const versionedReplay of [true, false]) {
      retireMissingTerminalWindow("ws-1", "1", "@old");
      const next = begin();
      applyServerTerminalTitle({ ...frame, revision: versionedReplay ? 11 : undefined });
      next(own, versionedReplay ? undefined : 12, "@old");
      expect(state()).toMatchObject(own);
      expect(pane()?.oscTitle).toBeUndefined();
    }
  });

  it("drops cached state of a missing window when a surviving view crosses a main reconnect", () => {
    const view = begin();
    view(other, 9, "@old");
    send("@old", 10, other);
    retireMissingTerminalWindow("ws-1", "1", "@old");
    clearTerminalProgramStatuses(true);
    view();
    expect(state()).toBeUndefined();
    expect(pane()?.oscTitle).toBeUndefined();
    send("@old", 12, own);
    expect(state()).toMatchObject(own);
  });

  it("keeps ordinary detaches replayable and accepts a reused window ID on a new host connection", () => {
    const detach = begin();
    detach(other, 5, "@old");
    send("@old", 6, other);
    detach();
    expect(pane()?.oscTitle).toBe("Topic @old");
    const old = begin();
    old(other, 6, "@old");
    const next = begin();
    next(own, 12, "@new");
    clearTerminalProgramStatuses(true);
    send("@old", 6, own);
    next();
    expect(state()).toMatchObject(own);
    expect(pane()?.oscTitle).toBe("Topic @old");
  });

  it("pins retry by physical ID without carrying it into an explicit new window or a switched host", () => {
    const base = "ws://localhost/ws/terminal/s?cols=80";
    const attach = begin();
    attach(own, 4, "@12");
    const id = getAttachedTerminalWindow("ws-1", "1");
    const explicit = base + "&terminal_name=1";
    expect(terminalReattachUrl(explicit, id)).toBe(explicit);
    for (const url of [explicit, base + "&tmux_window_name=1"]) {
      const params = new URL(terminalReattachUrl(url, id, true)).searchParams;
      expect(params.get("tmux_window_id")).toBe("@12");
      expect(params.get("tmux_window_name")).toBe("1");
      expect(params.get("cols")).toBe("80");
    }
    clearTerminalProgramStatuses();
    expect(getAttachedTerminalWindow("ws-1", "1")).toBeUndefined();
    attach(own, 5, "@12");
    expect(state()).toBeUndefined();
  });
});
