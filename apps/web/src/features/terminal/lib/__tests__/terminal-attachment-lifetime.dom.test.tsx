import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useEffect, useState } from "react";
import { NextIntlClientProvider } from "next-intl";
import zh from "../../../../../messages/zh.json";
import { TerminalChrome } from "../../components/TerminalChrome";
import { createRoot, type Root } from "react-dom/client";
import { useConnectionStore } from "@/features/connection/store/connection-store";
import { useWebSocketStore } from "@/features/connection/hooks/use-websocket";
import { useTerminalWebSocket } from "../../hooks/use-terminal-websocket";
import {
  applyServerTerminalTitle,
  clearTerminalProgramStatuses,
  getAttachedTerminalWindow,
  retireMissingTerminalWindow,
} from "../terminal-server-title";
import { useTerminalProgramStatuses } from "../../store/terminal-program-status-store";

const progress = new EventTarget();

function until(event: "socket" | "request" | "error", action: () => void) {
  return new Promise<void>((resolve) => {
    progress.addEventListener(event, () => resolve(), { once: true });
    action();
  });
}

class TestSocket {
  static OPEN = 1;
  static CONNECTING = 0;
  static sockets: TestSocket[] = [];
  readyState = TestSocket.OPEN;
  onmessage?: (event: { data: string }) => void;
  onopen?: () => void;
  onclose?: () => void;
  onerror?: () => void;
  constructor(readonly url: string) {
    TestSocket.sockets.push(this);
    progress.dispatchEvent(new Event("socket"));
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

function domTest(name: string, run: (root: Root, container: HTMLElement) => Promise<void>) {
  test(name, async () => {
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
    const container = dom.document.createElement("div") as unknown as HTMLElement;
    const root = createRoot(container);
    try {
      await run(root, container);
    } finally {
      await act(async () => root.unmount());
      clearTerminalProgramStatuses();
      TestSocket.sockets = [];
      for (const [key, descriptor] of Object.entries(original)) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      }
      await dom.close();
    }
  });
}

domTest(
  "a live PTY retry stays pinned; permanent closure, missing window and a superseded lookup respect the attachment lifetime",
  async (root) => {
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
    const previousConnection = useConnectionStore.getState();
    const requests: unknown[] = [];
    const send = async (action: string, data: unknown) => {
      requests.push([action, data]);
      progress.dispatchEvent(new Event("request"));
      await pending;
      return { candidates };
    };
    useWebSocketStore.setState({ connectionState: "connected", send: send as typeof before.send });
    let controls: ReturnType<typeof useTerminalWebSocket>;
    const errors: Array<string | undefined> = [];
    function Pane() {
      const current = useTerminalWebSocket({
        url: "ws://localhost/ws/terminal/sess?workspace_id=w&tmux_window_name=pane",
        sessionId: "sess",
        workspaceId: "w",
        programWindowName: "pane",
        onOutput: () => {},
        onError: (e) => {
          errors.push(e);
          progress.dispatchEvent(new Event("error"));
        },
        reconnectDelay: 1,
      });
      useEffect(() => {
        controls = current;
      });
      return null;
    }
    const socket = () => TestSocket.sockets.at(-1)!;
    const ack = (id: string, revision = 10) =>
      socket().receive({
        type: "terminal_attached",
        tmux_window_id: id,
        revision,
        program_status: { state: "working" },
      });
    const missing = (id: string) =>
      socket().receive({
        type: "terminal_error",
        error: `Failed to attach: tmux window ${id} is absent from this workspace`,
      });
    const reconnect = () => until("socket", () => socket().drop());
    try {
      await act(async () => root.render(<Pane />));
      await act(async () => {
        controls.connect();
        ack("@1");
        await reconnect();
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
        applyServerTerminalTitle({
          workspace_id: "w",
          tmux_window_name: "pane",
          tmux_window_id: "@1",
          session_id: "main",
          revision: 10,
          program_status: { app: "codex", state: "done" },
          osc_title: "Retired topic",
        });
        await reconnect();
        await until("socket", () => missing("@1"));
      });
      expect(socket().id).toBe("@2");
      expect(requests).toEqual([["terminal_workspace_candidates", { workspace_id: "w" }]]);
      await act(async () => {
        ack("@2");
        controls.disconnect();
        applyServerTerminalTitle({
          workspace_id: "w",
          tmux_window_name: "pane",
          tmux_window_id: "@1",
          session_id: "main",
          revision: 19,
          program_status: { app: "codex", state: "done" },
          osc_title: "Retired topic",
        });
      });
      expect(useTerminalProgramStatuses.getState().get("w:pane")).toMatchObject({
        state: "working",
      });
      await act(async () => {
        controls.connect(
          "ws://localhost/ws/terminal/sess?workspace_id=w&tmux_window_name=pane&tmux_window_id=@1",
        );
        applyServerTerminalTitle({
          workspace_id: "w",
          tmux_window_name: "pane",
          tmux_window_id: "@1",
          session_id: "sess",
          revision: 24,
          program_status: { state: "working" },
          osc_title: "New server topic",
          session_title: "New server topic",
          dynamic_title: "pi",
        });
        expect(useTerminalProgramStatuses.getState().get("w:pane")?.oscTitle).toBeUndefined();
        ack("@1", 24);
      });
      expect(socket().id).toBe("@1");
      expect(useTerminalProgramStatuses.getState().get("w:pane")?.oscTitle).toBe(
        "New server topic",
      );
      await act(async () => {
        controls.disconnect();
      });
      await act(async () => {
        controls.connect();
        ack("@2");
        await reconnect();
      });
      expect(socket().id).toBe("@2");
      candidates = [candidate("@3"), candidate("@4")];
      const count = TestSocket.sockets.length;
      await act(async () => {
        await until("error", () => missing("@2"));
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
        await until("request", () => controls.connect());
      });
      candidates = [candidate("@5")];
      await act(async () => root.render(null));
      await act(async () => {
        finish();
        await pending;
      });
      expect(TestSocket.sockets.length).toBe(count);
      for (const reject of [false, true]) {
        await act(async () => root.render(<Pane />));
        const response = Promise.withResolvers<void>();
        pending = response.promise;
        await act(async () => {
          controls.connect();
          ack("@6");
          await reconnect();
          await until("request", () => missing("@6"));
        });
        const socketCount = TestSocket.sockets.length;
        const errorCount = errors.length;
        await act(async () => {
          // Keep the old hook mounted while its already-dispatched request settles.
          useConnectionStore.getState().bumpConnectionEpoch();
          if (reject) response.reject(new Error("old connection closed"));
          else response.resolve();
          await response.promise.catch(() => {});
        });
        expect(TestSocket.sockets.length).toBe(socketCount);
        expect(errors).toHaveLength(errorCount);
        await act(async () => root.render(null));
      }
      await act(async () => root.render(<Pane />));
      await act(async () => {
        controls.connect();
        ack("@6");
        socket().drop();
        root.render(null);
      });
      expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
    } finally {
      useWebSocketStore.setState(before, true);
      useConnectionStore.setState(previousConnection, true);
    }
  },
);

domTest(
  "concurrent center and canvas sockets retry their own windows and release only their own binding",
  async (root) => {
    const controls = new Map<string, ReturnType<typeof useTerminalWebSocket>>();
    const url = "ws://localhost/ws/terminal/sess?workspace_id=w&tmux_window_name=pane";
    function View({ name }: { name: string }) {
      const socket = useTerminalWebSocket({
        sessionId: name,
        workspaceId: "w",
        programWindowName: "pane",
        url,
        onOutput: () => {},
        reconnectDelay: 1,
      });
      useEffect(() => {
        controls.set(name, socket);
      });
      return null;
    }
    const views = (canvas: boolean) => (
      <>
        <View name="center" />
        {canvas && <View name="canvas" />}
      </>
    );
    const open = (name: string, id?: string) => {
      controls.get(name)!.connect(id ? url + "&tmux_window_id=" + id : url);
      return TestSocket.sockets.at(-1)!;
    };
    const ack = (socket: TestSocket, view: string, id: string) =>
      socket.receive({
        type: "terminal_attached",
        session_id: view,
        tmux_window_id: id,
        revision: 10,
        program_status: { state: "working", app: "pi" },
      });
    await act(async () => root.render(views(true)));
    let center!: TestSocket;
    let canvas!: TestSocket;
    await act(async () => {
      center = open("center");
      canvas = open("canvas");
      ack(center, "center", "@1");
    });
    await act(async () => root.render(views(false)));
    expect(getAttachedTerminalWindow("w", "pane")).toBe("@1");
    await act(async () => root.render(views(true)));
    await act(async () => {
      canvas = open("canvas", "@2");
      ack(canvas, "canvas", "@2");
    });
    expect(canvas.id).toBe("@2");
    expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
    await act(async () => {
      await until("socket", () => center.drop());
    });
    center = TestSocket.sockets.at(-1)!;
    expect(center.id).toBe("@1");
    await act(async () => {
      await until("socket", () => canvas.drop());
    });
    canvas = TestSocket.sockets.at(-1)!;
    expect(canvas.id).toBe("@2");
    await act(async () => {
      ack(canvas, "canvas", "@2");
      ack(center, "center", "@1");
    });
    await act(async () => root.render(views(false)));
    expect(getAttachedTerminalWindow("w", "pane")).toBe("@1");
    await act(async () => root.render(null));
    expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
  },
);

for (const outcome of [
  "same revision",
  "new revision",
  "absent",
  "unique replacement",
  "replacement failed",
  "replacement reconnects",
  "replacement retries exhausted",
  "manual transport retry",
  "manual confirmed absent",
  "new after failure",
  "host switch after failure",
  "different window",
  "scope change",
  "invalidated again",
  "early close",
  "close after scope change",
  "unmount",
]) {
  domTest(
    `a pre-miss PTY ACK after main reconnect requires one exact window check (${outcome})`,
    async (root, container) => {
      const before = useConnectionStore.getState();
      const wsBefore = useWebSocketStore.getState();
      const exhausted =
        outcome === "replacement retries exhausted" || outcome === "manual transport retry";
      const retryTransport = outcome === "replacement reconnects" || exhausted;
      const unique =
        outcome === "unique replacement" || outcome === "replacement failed" || retryTransport;
      const rejected = [
        "invalidated again",
        "manual confirmed absent",
        "new after failure",
        "host switch after failure",
      ].includes(outcome);
      const manualWindow = exhausted ? "@9" : rejected ? "@2" : undefined;
      let candidates = (unique ? ["@9", "@9"] : ["@8", "@9"]).map((id) => ({
        workspace_id: "w",
        tmux_window_name: "pane",
        tmux_window_id: id,
      }));
      const requests: unknown[] = [];
      const send = async (action: string, data: unknown) => {
        requests.push([action, data]);
        return { candidates };
      };
      useWebSocketStore.setState({
        connectionState: "connected",
        send: send as typeof wsBefore.send,
      });
      const errors: Array<string | undefined> = [];
      const views: string[] = [];
      let controls!: ReturnType<typeof useTerminalWebSocket>;
      function Pane() {
        const [failed, setFailed] = useState(false);
        const current = useTerminalWebSocket({
          url: "ws://localhost/ws/terminal/sess?workspace_id=w&tmux_window_name=pane",
          sessionId: "sess",
          workspaceId: "w",
          programWindowName: "pane",
          onOutput: () => {},
          onAttached: () => {
            views.push("attached");
          },
          onError: (error) => {
            errors.push(error);
            setFailed(true);
            progress.dispatchEvent(new Event("error"));
          },
          reconnectDelay: 1,
          reconnectAttempts: retryTransport ? 2 : 0,
        });
        useEffect(() => {
          controls = current;
        });
        if (failed && manualWindow) {
          return (
            <NextIntlClientProvider
              locale="zh"
              timeZone="UTC"
              messages={{ Terminal: { chrome: zh.Terminal.chrome } }}
            >
              <TerminalChrome
                uiStatus="error"
                sessionId="sess"
                workspaceId="w"
                isConnected={false}
                onRetry={() => {
                  setFailed(false);
                  current.disconnect(true);
                  current.connect();
                }}
                onCreateNew={() => {
                  setFailed(false);
                  current.disconnect();
                  current.connect(
                    "ws://localhost/ws/terminal/sess?workspace_id=w&terminal_name=pane",
                  );
                }}
                containerRef={{ current: null }}
                currentTheme={{}}
                isDark={false}
                isSearchVisible={false}
                closeSearch={() => {}}
                onOpenSearch={() => {}}
                searchInputRef={{ current: null }}
                terminalSearchInputId="search"
                searchQuery=""
                searchStats={{ current: 0, total: 0 }}
                searchHasMatch={null}
                handleSearchQueryChange={() => {}}
                runSearch={() => false}
                showScrollDown={false}
                onScrollToBottom={() => {}}
                onPointerModifierStateChange={() => {}}
              />
            </NextIntlClientProvider>
          );
        }
        return null;
      }
      const row = (id: string, revision: number, name = "pane") =>
        applyServerTerminalTitle({
          workspace_id: "w",
          tmux_window_name: name,
          tmux_window_id: id,
          session_id: "sess",
          revision,
          program_status: { state: "blocked", kind: "permission", app: "pi" },
          osc_title: "Review " + id,
          session_title: "Review " + id,
          dynamic_title: "pi",
        });
      const ack = (socket: TestSocket, id: string, revision: number, state: string) =>
        socket.receive({
          type: "terminal_attached",
          tmux_window_id: id,
          revision,
          program_status:
            state === "blocked" ? { app: "pi", state, kind: "permission" } : { app: "pi", state },
        });
      try {
        await act(async () => root.render(<Pane />));
        await act(async () => controls.connect());
        const old = TestSocket.sockets[0]!;
        await act(async () => {
          retireMissingTerminalWindow("w", "pane", "@2");
          clearTerminalProgramStatuses(true);
          row("@2", 21);
          row("@3", 24);
          ack(old, "@2", outcome === "same revision" ? 21 : 12, "done");
        });
        expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
        expect(useTerminalProgramStatuses.getState().get("w:pane")).toBeUndefined();
        expect(views).toBeEmpty();
        expect(old.readyState).toBe(3);
        await act(async () => {
          await until("socket", () => old.drop());
        });
        const proof = TestSocket.sockets.at(-1)!;
        expect(proof.id).toBe("@2");
        await act(async () => {
          if (outcome === "scope change") useConnectionStore.getState().bumpConnectionEpoch();
          if (rejected) retireMissingTerminalWindow("w", "pane", "@2");
          const absent = () =>
            proof.receive({
              type: "terminal_error",
              error: "tmux window @2 is absent from this workspace",
            });
          if (unique) {
            await until("socket", absent);
            let replacement = TestSocket.sockets.at(-1)!;
            expect(replacement.id).toBe("@9");
            if (retryTransport) {
              for (let retry = 0; retry < 2; retry++) {
                replacement.onopen?.();
                replacement.onerror?.();
                await until("socket", () => replacement.drop());
                replacement = TestSocket.sockets.at(-1)!;
                expect(replacement.id).toBe("@9");
                expect(errors).toBeEmpty();
                expect(views).toBeEmpty();
              }
              replacement.onopen?.();
            }
            if (exhausted) {
              replacement.onerror?.();
              replacement.drop();
            } else if (outcome === "replacement failed") {
              replacement.receive({
                type: "terminal_error",
                error: "tmux window @9 is absent from this workspace",
              });
              replacement.onerror?.();
              replacement.drop();
            } else ack(replacement, "@9", 36, "working");
          } else if (outcome === "absent" || outcome === "scope change") {
            if (outcome === "absent") await until("error", absent);
            else absent();
            proof.drop();
          } else if (
            outcome === "early close" ||
            outcome === "close after scope change" ||
            outcome === "unmount"
          ) {
            if (outcome === "unmount") await act(async () => root.render(null));
            if (outcome === "close after scope change")
              useConnectionStore.getState().bumpConnectionEpoch();
            proof.onerror?.();
            proof.drop();
          } else {
            ack(proof, outcome === "different window" ? "@3" : "@2", 21, "blocked");
            if (rejected || outcome === "different window") proof.drop();
          }
        });
        if (outcome === "same revision" || outcome === "new revision") {
          expect(getAttachedTerminalWindow("w", "pane")).toBe("@2");
          expect(useTerminalProgramStatuses.getState().get("w:pane")).toMatchObject({
            state: "blocked",
            oscTitle: "Review @2",
          });
          expect(views).toEqual(["attached"]);
        } else if (outcome === "unique replacement" || outcome === "replacement reconnects") {
          expect(getAttachedTerminalWindow("w", "pane")).toBe("@9");
          expect(views).toEqual(["attached"]);
        } else {
          expect(getAttachedTerminalWindow("w", "pane")).toBeUndefined();
          expect(views).toBeEmpty();
        }
        const fallbackError =
          rejected || exhausted || outcome === "different window" || outcome === "early close";
        expect(errors).toEqual(
          fallbackError
            ? [undefined]
            : outcome === "absent"
              ? ["tmux window @2 is absent from this workspace"]
              : outcome === "replacement failed"
                ? ["tmux window @9 is absent from this workspace"]
                : [],
        );
        const lookup = ["terminal_workspace_candidates", { workspace_id: "w" }];
        expect(requests).toEqual(unique || outcome === "absent" ? [lookup] : []);
        expect(TestSocket.sockets).toHaveLength(retryTransport ? 5 : unique ? 3 : 2);
        if (manualWindow) {
          const labels = zh.Terminal.chrome;
          const buttons = [...container.querySelectorAll("button")];
          expect(container.textContent).toContain(labels.status.restoreFailed);
          expect(buttons.map((button) => button.textContent)).toEqual([
            labels.actions.new,
            labels.actions.retry,
          ]);
          // The intended window has moved, and another window now owns its old name.
          row(manualWindow, 33, "renamed");
          row("@17", 34);
          candidates = [
            { workspace_id: "w", tmux_window_name: "renamed", tmux_window_id: manualWindow },
            { workspace_id: "w", tmux_window_name: "pane", tmux_window_id: "@17" },
          ];
          let expectedWindow: string = manualWindow;
          let extraSockets = 1;
          if (outcome === "host switch after failure") {
            useConnectionStore.getState().bumpConnectionEpoch();
            await act(async () => buttons[1]!.click());
            expect(TestSocket.sockets).toHaveLength(2);
            expect(requests).toBeEmpty();
            expect(views).toBeEmpty();
            return;
          }
          await act(async () => {
            const create = outcome === "new after failure";
            await until("socket", () => buttons[create ? 0 : 1]!.click());
            let fresh = TestSocket.sockets.at(-1)!;
            expect(fresh.id).toBe(create ? null : manualWindow);
            if (create) {
              expect(new URL(fresh.url).searchParams.get("terminal_name")).toBe("pane");
              expectedWindow = "@20";
            } else if (outcome === "manual transport retry") {
              fresh.onopen?.();
              await until("socket", () => fresh.drop());
              fresh = TestSocket.sockets.at(-1)!;
              expect(fresh.id).toBe(manualWindow);
              extraSockets++;
            } else if (outcome === "manual confirmed absent") {
              expect(requests).toBeEmpty();
              candidates = candidates.filter((row) => row.tmux_window_id !== manualWindow);
              await until("socket", () =>
                fresh.receive({
                  type: "terminal_error",
                  error: `tmux window ${manualWindow} is absent from this workspace`,
                }),
              );
              fresh = TestSocket.sockets.at(-1)!;
              expectedWindow = "@17";
              expect(fresh.id).toBe(expectedWindow);
              extraSockets++;
            }
            ack(fresh, expectedWindow, 37, "working");
          });
          expect(getAttachedTerminalWindow("w", "pane")).toBe(expectedWindow);
          expect(useTerminalProgramStatuses.getState().get("w:pane")?.state).toBe("working");
          expect(views).toEqual(["attached"]);
          expect(errors).toHaveLength(1);
          expect(requests).toEqual(
            exhausted || outcome === "manual confirmed absent" ? [lookup] : [],
          );
          expect(TestSocket.sockets).toHaveLength((exhausted ? 5 : 2) + extraSockets);
        }
      } finally {
        useWebSocketStore.setState(wsBefore, true);
        useConnectionStore.setState(before, true);
      }
    },
  );
}
