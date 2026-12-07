// @ts-expect-error bun:test is available at runtime but not in tsconfig types
import { expect, test } from "bun:test";
import type { AgentSessionStatusSnapshot } from "@atmos/api-types/ws/dto/agent-status";
import { observePaneHookPermission } from "./pane-hook-permission";

function permissionRow(
  overrides: Partial<AgentSessionStatusSnapshot> = {},
): AgentSessionStatusSnapshot {
  return {
    session_id: "hook-id",
    surface_id: "ws:7",
    surface: "terminal",
    state: "permission_request",
    group_key: "permission",
    context_id: "ws",
    project_path: null,
    tool: "cursor",
    updated_at: "",
    ...overrides,
  };
}

function host() {
  const listeners = new Set<(message: unknown) => void>();
  const pages: Array<
    (page: { sessions: AgentSessionStatusSnapshot[]; next_cursor: string | null }) => void
  > = [];
  const cursors: Array<string | null> = [];
  const changes: boolean[] = [];
  return {
    changes,
    cursors,
    open: (pane: string) =>
      observePaneHookPermission(
        pane,
        (listener) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
        (cursor) => {
          cursors.push(cursor);
          return new Promise((resolve) => pages.push(resolve));
        },
        (pending) => changes.push(pending),
      ),
    async reply(
      index: number,
      sessions: AgentSessionStatusSnapshot[],
      next_cursor: string | null = null,
    ) {
      pages[index]!({ sessions, next_cursor });
      await Promise.resolve();
    },
    event(event: string, data: unknown) {
      for (const listener of listeners)
        listener({ type: "notification", payload: { event, data } });
    },
  };
}

test("restore only currently open requests on the selected terminal", async () => {
  const conn = host();
  const close = conn.open("ws:7");
  await conn.reply(
    0,
    [
      permissionRow({ state: "running" }),
      permissionRow({ state: undefined }),
      permissionRow({ surface: "chat" }),
      permissionRow({ surface_id: "ws:8", session_id: "ws:7" }),
    ],
    "next",
  );
  expect(conn.changes).toEqual([false]);
  expect(conn.cursors).toEqual([null, "next"]);
  await conn.reply(1, [permissionRow()]);
  expect(conn.changes.at(-1)).toBe(true);
  expect(conn.cursors).toEqual([null, "next"]);
  conn.event("agent_status_cleared", { session_ids: ["hook-id"] });
  expect(conn.changes.at(-1)).toBe(false);
  close();
});

test("revisiting and reconnecting ignore old pages and live answers beat a racing snapshot", async () => {
  const conn = host();
  let close = conn.open("ws:7");
  await conn.reply(0, [permissionRow()], "next");
  expect(conn.changes).toEqual([true]);
  close();
  close = conn.open("ws:8");
  close();
  close = conn.open("ws:7");
  conn.changes.length = 0;
  await conn.reply(1, [permissionRow()], "retired-next");
  await conn.reply(2, [permissionRow({ surface_id: "ws:8" })], "other-pane-next");
  expect(conn.changes).toEqual([]);
  expect(conn.cursors).toEqual([null, "next", null, null]);
  conn.event("agent_status_changed", { pane_id: "ws:7", session_id: "hook-id", state: "running" });
  await conn.reply(3, [permissionRow()]);
  expect(conn.changes).toEqual([false, false]);
  close();
  close = conn.open("ws:7");
  conn.event("agent_status_cleared", { session_ids: ["hook-id"] });
  await conn.reply(4, [permissionRow(), permissionRow({ session_id: "other-hook-id" })]);
  expect(conn.cursors).toEqual([null, "next", null, null, null]);
  expect(conn.changes.at(-1)).toBe(true);
  conn.event("agent_status_cleared", { session_ids: ["other-hook-id"] });
  expect(conn.changes.at(-1)).toBe(false);
  close();
});
