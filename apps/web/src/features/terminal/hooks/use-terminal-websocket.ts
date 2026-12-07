"use client";

import { getComputerQueryScope, type ComputerQueryScope } from "@/api/query/query-scope";
import { isComputerQueryScopeCurrent } from "@/api/ws/request";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  WsTerminalRequest,
  WsTerminalResponse,
  TerminalSize,
  TerminalSnapshot,
} from "../types/index";

import {
  beginTerminalProgramAttach,
  getAttachedTerminalWindow,
  retireMissingTerminalWindow,
} from "../lib/terminal-server-title";
import {
  findReplacementTerminalWindow,
  isRetiredTerminalWindow,
} from "../lib/terminal-attach-recover";
import { terminalReattachUrl } from "../lib/terminal-ws-url";

type PhysicalTarget = { id: string; verify?: true };

interface UseTerminalWebSocketOptions {
  programWindowName?: string;
  url: string;
  sessionId: string;
  onOutput: (data: string | Uint8Array) => void;
  onConnected?: () => void;
  onDisconnected?: () => void;
  onError?: (error?: string) => void;
  onAttached?: (snapshot?: TerminalSnapshot | null) => void;
  reconnectAttempts?: number;
  reconnectDelay?: number;
  workspaceId?: string;
}

interface UseTerminalWebSocketReturn {
  isConnected: boolean;
  isReconnecting: boolean;
  sendInput: (data: string) => void;
  sendEnter: () => void;
  sendTerminalReport: (data: string) => void;
  sendResize: (size: TerminalSize) => void;
  sendCreate: (workspaceId: string) => void;
  sendAttach: (workspaceId: string, tmuxWindowName: string) => void;
  sendDestroy: () => void;
  /** Connect to WebSocket. Pass urlOverride to use a different URL (e.g. with cols/rows). */
  connect: (urlOverride?: string) => void;
  disconnect: (retrySameAttachment?: boolean) => void;
}

export function useTerminalWebSocket({
  url,
  sessionId,
  programWindowName,
  onOutput,
  onConnected,
  onDisconnected,
  onError,
  onAttached,
  reconnectAttempts = 3,
  reconnectDelay = 1000,
  workspaceId,
}: UseTerminalWebSocketOptions): UseTerminalWebSocketReturn {
  const wsRef = useRef<WebSocket | null>(null);
  const connectRef = useRef<
    ((urlOverride?: string, target?: PhysicalTarget, retryCount?: number) => void) | null
  >(null);
  const bindingView = useRef({});
  const releaseBinding = useRef<(() => void) | undefined>(undefined);
  // Retry keeps the intended physical window. Only a verified absence permits a new lookup.
  const recovery = useRef<
    { id: string; scope: ComputerQueryScope; absentError?: string } | undefined
  >(undefined);
  const attempt = useRef(0);
  const reconnectTimeoutRef = useRef<NodeJS.Timeout | null>(null);
  /** Once disconnect() is called, this ref prevents any further reconnection
   *  attempts even from stale onclose handlers of previous WebSocket instances. */
  const disconnectedRef = useRef(false);
  const [isConnected, setIsConnected] = useState(false);
  const [isReconnecting, setIsReconnecting] = useState(false);

  const clearReconnectTimeout = useCallback(() => {
    if (reconnectTimeoutRef.current) {
      clearTimeout(reconnectTimeoutRef.current);
      reconnectTimeoutRef.current = null;
    }
  }, []);

  const sendMessage = useCallback(
    (message: WsTerminalRequest) => {
      if (wsRef.current?.readyState === WebSocket.OPEN) {
        wsRef.current.send(JSON.stringify(message));
      }
    },
    [sessionId],
  );

  const sendInput = useCallback(
    (data: string) => {
      sendMessage({
        type: "terminal_input",
        session_id: sessionId,
        data,
      });
    },
    [sessionId, sendMessage],
  );

  const sendEnter = useCallback(() => {
    sendMessage({
      type: "terminal_enter",
      session_id: sessionId,
    });
  }, [sessionId, sendMessage]);

  const sendTerminalReport = useCallback(
    (data: string) => {
      sendMessage({
        type: "terminal_report",
        session_id: sessionId,
        data,
      });
    },
    [sessionId, sendMessage],
  );

  const sendResize = useCallback(
    (size: TerminalSize) => {
      sendMessage({
        type: "terminal_resize",
        session_id: sessionId,
        cols: size.cols,
        rows: size.rows,
      });
    },
    [sessionId, sendMessage],
  );

  const sendCreate = useCallback(
    (workspaceId: string) => {
      sendMessage({
        type: "terminal_create",
        workspace_id: workspaceId,
      });
    },
    [sendMessage],
  );

  const sendAttach = useCallback(
    (workspaceId: string, tmuxWindowName: string) => {
      sendMessage({
        type: "terminal_attach",
        workspace_id: workspaceId,
        tmux_window_name: tmuxWindowName,
      });
    },
    [sendMessage],
  );

  const sendDestroy = useCallback(() => {
    sendMessage({
      type: "terminal_destroy",
      session_id: sessionId,
    });
  }, [sessionId, sendMessage]);

  const disconnect = useCallback(
    (retrySameAttachment = false) => {
      attempt.current++;
      if (!retrySameAttachment) {
        releaseBinding.current?.();
        releaseBinding.current = undefined;
        recovery.current = undefined;
      }
      // Mark as permanently disconnected - prevents all future reconnection
      // attempts, even from stale onclose handlers of previous WebSocket instances
      disconnectedRef.current = true;
      clearReconnectTimeout();
      if (wsRef.current) {
        wsRef.current.close();
        wsRef.current = null;
      }
      setIsConnected(false);
      setIsReconnecting(false);
    },
    [clearReconnectTimeout],
  );

  // Store the effective URL for reconnections (may include cols/rows from initial connect)
  const effectiveUrlRef = useRef(url);

  const connect = useCallback(
    (urlOverride?: string, target?: PhysicalTarget, retryCount = 0) => {
      // Guard against both OPEN and CONNECTING states to prevent duplicate connections.
      // In desktop (Tauri) mode, getRuntimeApiConfig() is async (~50ms IPC round-trip).
      // React Strict Mode double-mounts the component, launching two async IIFEs. Both
      // complete after the cleanup runs (which only nulls wsRef when no socket exists yet),
      // so both call connect() — the second one sees the first socket still CONNECTING and
      // would create a second connection, causing every PTY character to arrive twice.
      if (
        wsRef.current &&
        (wsRef.current.readyState === WebSocket.OPEN ||
          wsRef.current.readyState === WebSocket.CONNECTING)
      ) {
        return;
      }

      // If a URL override is provided (e.g. with cols/rows), store it for reconnections
      const connectUrl = urlOverride || effectiveUrlRef.current;
      if (urlOverride) {
        effectiveUrlRef.current = urlOverride;
      }

      try {
        // Reset disconnected flag since connect() is always an intentional call.
        // The flag only prevents stale onclose handlers from triggering reconnection.
        disconnectedRef.current = false;
        const started = ++attempt.current;
        const previous = recovery.current;
        if (urlOverride && !target) recovery.current = undefined;
        if (previous && !target && !urlOverride) {
          if (!isComputerQueryScopeCurrent(previous.scope)) {
            recovery.current = undefined;
            return;
          }
          if (previous.absentError && programWindowName && workspaceId) {
            void findReplacementTerminalWindow(
              workspaceId,
              programWindowName,
              previous.id,
              previous.scope,
            )
              .catch(() => undefined)
              .then((id) => {
                if (started !== attempt.current || disconnectedRef.current) return;
                if (!isComputerQueryScopeCurrent(previous.scope)) {
                  recovery.current = undefined;
                  return;
                }
                if (id) connectRef.current?.(undefined, { id });
                else onError?.(previous.absentError);
              });
            return;
          }
          target = { id: previous.id, verify: true };
        }
        const ownWindow =
          workspaceId && programWindowName
            ? getAttachedTerminalWindow(workspaceId, programWindowName, bindingView.current)
            : undefined;
        const explicitWindow = new URL(connectUrl).searchParams.get("tmux_window_id");
        const boundWindow =
          target?.id ??
          (urlOverride ? (explicitWindow ?? ownWindow) : (ownWindow ?? explicitWindow)) ??
          (workspaceId &&
            programWindowName &&
            getAttachedTerminalWindow(workspaceId, programWindowName));
        const scope = getComputerQueryScope();
        if (target) recovery.current = { id: target.id, scope };
        const ws = new WebSocket(terminalReattachUrl(connectUrl, boundWindow, !urlOverride));
        ws.binaryType = "arraybuffer";
        wsRef.current = ws;
        const finishAttach =
          workspaceId && programWindowName
            ? beginTerminalProgramAttach(workspaceId, programWindowName, bindingView.current)
            : undefined;
        releaseBinding.current = finishAttach;
        let invalidatedWindow: string | undefined;
        let attached = false;
        let reportedAttachError = false;
        let fatal = false;
        const reportError = (error?: string) => {
          if (target && !attached) {
            if (reportedAttachError) return;
            reportedAttachError = true;
          }
          onError?.(error);
        };

        ws.onopen = () => {
          setIsConnected(true);
          setIsReconnecting(false);
          onConnected?.();
        };

        ws.onmessage = (event) => {
          if (wsRef.current !== ws || invalidatedWindow || fatal) return;
          if (target && !isComputerQueryScopeCurrent(scope)) {
            disconnect();
            return;
          }
          if (typeof event.data !== "string") {
            const bytes = readBinaryMessage(event.data);
            if (bytes?.length) {
              onOutput(bytes);
            } else if (typeof Blob !== "undefined" && event.data instanceof Blob) {
              void event.data.arrayBuffer().then((buffer) => {
                const blobBytes = new Uint8Array(buffer);
                if (blobBytes.length) {
                  onOutput(blobBytes);
                }
              });
            }
            return;
          }

          try {
            const message: WsTerminalResponse = JSON.parse(event.data);

            switch (message.type) {
              case "terminal_output":
                if (message.session_id === sessionId) {
                  onOutput(message.data);
                }
                break;
              case "terminal_created":
              case "terminal_attached":
                if (wsRef.current === ws && message.session_id === sessionId) {
                  if (target && target.id !== message.tmux_window_id) {
                    invalidatedWindow = target.id;
                    ws.close();
                    break;
                  }
                  const result = finishAttach?.(
                    message.program_status,
                    message.revision,
                    message.tmux_window_id,
                  );
                  if (result === "verify-window" && message.tmux_window_id) {
                    // This socket opened before a physical miss. Its ACK might
                    // be queued from the old tmux server or from a host retry.
                    invalidatedWindow = message.tmux_window_id;
                    recovery.current = { id: invalidatedWindow, scope };
                    ws.close();
                    break;
                  }
                  recovery.current = undefined;
                  attached = true;
                  retryCount = 0;
                  onAttached?.(message.snapshot);
                }
                break;
              case "terminal_closed":
                if (message.session_id === sessionId) {
                  // Session closed (detached) - could reconnect
                  disconnect();
                }
                break;
              case "terminal_destroyed":
                if (message.session_id === sessionId) {
                  // Session destroyed - no reconnect possible
                  disconnect();
                }
                break;
              case "terminal_error":
                if (boundWindow && isRetiredTerminalWindow(message.error, boundWindow)) {
                  recovery.current = { id: boundWindow, absentError: message.error, scope };
                  if (workspaceId && programWindowName && isComputerQueryScopeCurrent(scope)) {
                    retireMissingTerminalWindow(workspaceId, programWindowName, boundWindow);
                  }
                  if (!target || target.verify) {
                    finishAttach?.();
                    wsRef.current = null;
                    ws.close();
                    setIsConnected(false);
                    connectRef.current?.();
                    break;
                  }
                }
                // Host attach/create failures have already exhausted the host's retries.
                fatal = true;
                clearReconnectTimeout();
                reportError(message.error);
                break;
            }
          } catch {
            // Handle non-JSON messages (raw terminal output)
            onOutput(event.data);
          }
        };

        ws.onclose = () => {
          if (wsRef.current !== ws) return;
          if (
            !workspaceId ||
            !programWindowName ||
            !getAttachedTerminalWindow(workspaceId, programWindowName, bindingView.current)
          ) {
            finishAttach?.();
          }
          setIsConnected(false);
          onDisconnected?.();

          // Do NOT reconnect if disconnect() was called (permanent teardown)
          if (disconnectedRef.current) {
            setIsReconnecting(false);
            return;
          }

          const pendingTarget = attached ? undefined : target;
          const verify =
            invalidatedWindow && !pendingTarget
              ? { id: invalidatedWindow, verify: true as const }
              : undefined;
          const nextTarget = verify ?? pendingTarget;
          if (nextTarget && !isComputerQueryScopeCurrent(scope)) {
            setIsReconnecting(false);
            return;
          }

          // A transport drop can retry the same target. A rejected proof, host
          // error, or exhausted retry budget needs an explicit user action.
          if (
            fatal ||
            (pendingTarget && invalidatedWindow) ||
            (!verify && retryCount >= reconnectAttempts)
          ) {
            setIsReconnecting(false);
            if (pendingTarget && wsRef.current === ws) reportError();
            return;
          }
          const nextCount = verify ? 0 : retryCount + 1;
          setIsReconnecting(true);
          reconnectTimeoutRef.current = setTimeout(
            () => {
              if (wsRef.current !== ws || disconnectedRef.current) return;
              if (nextTarget && !isComputerQueryScopeCurrent(scope)) {
                setIsReconnecting(false);
                return;
              }
              connectRef.current?.(undefined, nextTarget, nextCount);
            },
            reconnectDelay * Math.max(nextCount, 1),
          );
        };

        ws.onerror = () => {
          // Ignore errors from sockets we intentionally closed/replaced during
          // terminal teardown or remounts. These are expected and should not
          // surface as user-facing errors in the parent dialog.
          if (
            disconnectedRef.current ||
            wsRef.current !== ws ||
            (target && !isComputerQueryScopeCurrent(scope))
          ) {
            return;
          }
          // The close event reports an unconfirmed target after any host error.
          if (!target || attached) reportError("WebSocket connection error");
        };
      } catch (err) {
        onError?.(`Failed to connect: ${err}`);
      }
    },
    [
      url,
      programWindowName,
      sessionId,
      onOutput,
      onConnected,
      onDisconnected,
      onError,
      onAttached,
      workspaceId,
      reconnectAttempts,
      reconnectDelay,
      clearReconnectTimeout,
      disconnect,
    ],
  );

  useEffect(() => {
    connectRef.current = connect;
  }, [connect]);

  // Release the verified ID even if this mount ends between socket retries.
  useEffect(() => () => disconnect(), [disconnect]);

  return {
    isConnected,
    isReconnecting,
    sendInput,
    sendEnter,
    sendTerminalReport,
    sendResize,
    sendCreate,
    sendAttach,
    sendDestroy,
    connect,
    disconnect,
  };
}

function readBinaryMessage(data: unknown): Uint8Array | null {
  if (data instanceof ArrayBuffer) {
    return new Uint8Array(data);
  }

  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }

  return null;
}
