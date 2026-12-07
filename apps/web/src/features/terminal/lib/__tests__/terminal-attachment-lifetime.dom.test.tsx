import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { useWebSocketStore } from "@/features/connection/hooks/use-websocket";
import { useTerminalWebSocket } from "../../hooks/use-terminal-websocket";
import { clearTerminalProgramStatuses, getAttachedTerminalWindow } from "../terminal-server-title";

class TestSocket {
  static OPEN = 1;
  static CONNECTING = 0;
  static sockets: TestSocket[] = [];
  readyState = TestSocket.OPEN;
  onmessage?: (event: { data: string }) => void;
  onclose?: () => void;
  constructor(readonly url: string) {
    TestSocket.sockets.push(this);
  }
  close() {
    this.readyState = 3;
  }
  drop() {
    this.close();
    this.onclose?.();
  }
  receive(data: Record<string, unknown>) {
    this.onmessage?.({ data: JSON.stringify({ session_id: "sess", ...data }) });
  }
  get id() {
    return new URL(this.url).searchParams.get("tmux_window_id");
  }
}

test("a live PTY retry stays pinned; permanent closure, missing window and a superseded lookup respect the attachment lifetime", async () => {
  clearTerminalProgramStatuses();
  const dom = new Window({ url: "http://localhost/" });
  const globals = {
    window: dom,
    document: dom.document,
    WebSocket: TestSocket,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
  const original = Object.fromEntries(
    Object.keys(globals).map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]),
  );
  Object.assign(globalThis, globals);
  const candidate = (id: string, workspace = "w", name = "pane") => ({
    workspace_id: workspace,
    tmux_window_name: name,
    tmux_window_id: id,
  });
  let candidates = [
    candidate("@2"),
    candidate("@2"),
    candidate("@7", "other"),
    candidate("@8", "w", "sibling"),
  ];
  let pending: Promise<void> | undefined;
  const before = useWebSocketStore.getState();
  const requests: unknown[] = [];
  const send = async (action: string, data: unknown) => {
    requests.push([action, data]);
    await pending;
    return { candidates };
  };
  useWebSocketStore.setState({ connectionState: "connected", send: send as typeof before.send });
  let controls: ReturnType<typeof useTerminalWebSocket>;
  const errors: string[] = [];
  function Pane() {
    const current = useTerminalWebSocket({
      url: "ws://localhost/ws/terminal/sess?workspace_id=w&tmux_window_name=pane",
      sessionId: "sess",
      workspaceId: "w",
      programWindowName: "pane",
      onOutput: () => {},
      onError: (e) => errors.push(e),
      reconnectDelay: 1,
    });
    useEffect(() => {
      controls = current;
    });
    return null;
  }
  const root = createRoot(dom.document.createElement("div") as unknown as HTMLElement);
  const socket = () => TestSocket.sockets.at(-1)!;
  const ack = (id: string) =>
    socket().receive({
      type: "terminal_attached",
      tmux_window_id: id,
      revision: 10,
      program_status: { state: "working" },
    });
  const missing = (id: string) =>
    socket().receive({
      type: "terminal_error",
      error: `Failed to attach: tmux window ${id} is absent from this workspace`,
    });
  const tick = () => new Promise((resolve) => setTimeout(resolve, 10));
  try {
    await act(async () => root.render(<Pane />));
    await act(async () => {
      controls.connect();
      ack("@1");
      socket().drop();
      await tick();
    });
    expect(socket().id).toBe("@1");
    const oldSocket = socket();
    await act(async () => {
      ack("@1");
      controls.disconnect();
      controls.connect();
      oldSocket.onclose?.();
    });
    expect(socket().id).toBeNull();
    expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
    await act(async () => {
      ack("@1");
      socket().drop();
      await tick();
      missing("@1");
      await tick();
    });
    expect(socket().id).toBe("@2");
    expect(requests).toEqual([["terminal_workspace_candidates", { workspace_id: "w" }]]);
    await act(async () => {
      ack("@2");
      socket().drop();
      await tick();
    });
    expect(socket().id).toBe("@2");
    candidates = [candidate("@3"), candidate("@4")];
    const count = TestSocket.sockets.length;
    await act(async () => {
      missing("@2");
      await tick();
    });
    expect(TestSocket.sockets.length).toBe(count);
    expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
    expect(errors.at(-1)).toContain("@2 is absent");
    let finish!: () => void;
    pending = new Promise<void>((resolve) => {
      finish = resolve;
    });
    await act(async () => {
      controls.disconnect(true);
      controls.connect();
      await tick();
    });
    candidates = [candidate("@5")];
    await act(async () => root.render(null));
    await act(async () => {
      finish();
      await tick();
    });
    expect(TestSocket.sockets.length).toBe(count);
    await act(async () => root.render(<Pane />));
    await act(async () => {
      controls.connect();
      ack("@6");
      socket().drop();
      root.render(null);
    });
    expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
  } finally {
    await act(async () => root.unmount());
    useWebSocketStore.setState(before, true);
    clearTerminalProgramStatuses();
    TestSocket.sockets = [];
    for (const [key, descriptor] of Object.entries(original)) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
    await dom.close();
  }
});
