"use client";
import { reportedAgentLabel } from "@atmos/shared/terminal";

import type { CSSProperties, ReactNode } from "react";
import {
  Handle,
  Position,
  type Edge,
  type EdgeProps,
  type Node,
  type NodeProps,
} from "@xyflow/react";
import { ChevronRight, FolderGit2, GitBranch, Monitor } from "lucide-react";
import { createContext, useContext, useLayoutEffect, useRef, useState } from "react";
import { useTranslations } from "next-intl";
import { MatrixOrb, Popover, PopoverContent, PopoverTrigger, cn } from "@workspace/ui";
import type { AgentPendingPermission, AgentTodoItem } from "@atmos/api-types/ws/dto/events";
import { observerStaggerMs } from "@/features/agent/lib/observer-graph-motion";
import { observerWirePath } from "@/features/agent/lib/observer-wire-motion";
import "./observer-flow.css";
import { AgentIcon } from "@/features/agent/components/AgentIcon";
import { visibleProgramStatus } from "@/features/agent/lib/workspace-agent-status";
import { TerminalProgramIndicator } from "@/features/terminal/components/TerminalProgramIndicator";
import { FooterAgentStatusMark } from "@/features/agent/components/FooterAgentStatusIcon";
import { footerBucketForAgentState } from "@/features/agent/lib/footer-agent-overview";
import { AgentPermissionCard } from "@/features/agent/components/AgentPermissionCard";
import type { PendingPermission } from "@/features/agent/lib/chat-helpers";
import { agentChatApi } from "@/api/ws/agent-chat-api";
import { agentStatusApi } from "@/api/rest-api";
import { useObserverTerminalStore } from "./ObserverTerminalDrawer";
import { AGENT_TOOL_ICON_IDS, AGENT_TOOL_LABELS } from "@/features/agent/store/agent-status-store";
import type { AttentionReason } from "@/features/agent/store/agent-attention-store";
import {
  observerCardCanFold,
  observerCardLastActiveAt,
  observerLastActiveBucket,
  observerLeadPrompt,
  observerLiveHeadline,
  observerNodeTitle,
  type ObserverGraphNode,
} from "@/features/agent/lib/agent-observer-graph";

const ObserverNowContext = createContext<number | null>(null);

/** Shared clock so card labels and the idle filter tick together. */
export function ObserverNowProvider({ now, children }: { now: number; children: ReactNode }) {
  return <ObserverNowContext.Provider value={now}>{children}</ObserverNowContext.Provider>;
}

function useObserverNow(): number {
  return useContext(ObserverNowContext) ?? Date.now();
}

export type ObserverPresence = "live" | "exit";

export type ObserverFlowData = {
  node: ObserverGraphNode;
  collapsed: boolean;
  presence: ObserverPresence;
  onToggle: () => void;
  sessionTitle?: string;
  attentionReason?: AttentionReason | null;
  boxHeight?: number;
  onHeight?: (id: string, height: number) => void;
};

export type ObserverEdgeData = {
  kind: "owns" | "spawn";
  presence: ObserverPresence;
};

type Tone = {
  shell: string;
  kicker: string;
  handle: string;
  well: string;
};

function occupancyOf(node: ObserverGraphNode): string | undefined {
  return node.occupancy ?? node.session?.state ?? node.activity?.last_state;
}

function agentStatusBucket(node: ObserverGraphNode, attentionReason?: AttentionReason | null) {
  if (node.kind !== "agent" && node.kind !== "subagent") return null;
  return footerBucketForAgentState({
    agentState: occupancyOf(node),
    programStatus: node.session?.program_status,
    attentionReason,
  });
}

function agentTitle(node: ObserverGraphNode): string {
  if (node.kind === "agent" && node.session?.tool) {
    return (
      (node.session.program_status && reportedAgentLabel(node.session.provider_id)) ||
      (node.session.tool === "agent" && node.session.program_status?.app) ||
      AGENT_TOOL_LABELS[node.session.tool] ||
      node.label
    );
  }
  return node.label;
}

function kindTone(node: ObserverGraphNode): Tone {
  const state = occupancyOf(node);
  if (node.kind === "subagent") {
    if (state === "permission_request") {
      return {
        shell: "border-warning/50 bg-warning/12",
        kicker: "text-warning",
        handle: "var(--warning)",
        well: "bg-background",
      };
    }
    return {
      shell:
        state === "running" ? "border-success/45 bg-success/12" : "border-success/28 bg-success/8",
      kicker: "text-success",
      handle: "var(--success)",
      well: "bg-background",
    };
  }
  if (node.kind === "agent") {
    if (state === "permission_request") {
      return {
        shell: "border-warning/50 bg-warning/12",
        kicker: "text-warning",
        handle: "var(--warning)",
        well: "bg-background",
      };
    }
    if (state === "running") {
      return {
        shell: "border-info/45 bg-info/12",
        kicker: "text-info",
        handle: "var(--info)",
        well: "bg-background",
      };
    }
    return {
      shell: "border-border bg-muted/20",
      kicker: "text-muted-foreground",
      handle: "color-mix(in oklch, var(--muted-foreground) 80%, transparent)",
      well: "bg-background",
    };
  }
  return {
    shell: "border-border bg-card",
    kicker: "text-muted-foreground",
    handle: "color-mix(in oklch, var(--muted-foreground) 70%, transparent)",
    well: "bg-background",
  };
}

function KindGlyph({ node }: { node: ObserverGraphNode }) {
  const running = occupancyOf(node) === "running";
  if (node.kind === "atmos") {
    return <Monitor className="size-3.5" />;
  }
  if (node.kind === "project") {
    return <FolderGit2 className="size-3.5" />;
  }
  if (node.kind === "workspace") {
    return <GitBranch className="size-3.5" />;
  }
  if (node.kind === "subagent") {
    return <MatrixOrb state={running ? "thinking" : "idle"} size={16} seed={node.id} aria-hidden />;
  }
  const tool = node.session?.tool ?? node.activity?.tool;
  if (tool) {
    return (
      <AgentIcon
        registryId={
          (node.session?.program_status && node.session.provider_id) ||
          AGENT_TOOL_ICON_IDS[tool] ||
          tool
        }
        name={agentTitle(node)}
        size={16}
      />
    );
  }
  return <MatrixOrb state={running ? "thinking" : "idle"} size={16} seed={node.id} aria-hidden />;
}

function ObserverNodeCard({
  data,
  selected,
  collapsed,
  presence,
  sessionTitle,
  attentionReason,
  onToggle,
  boxHeight,
  onHeight,
}: {
  data: ObserverGraphNode;
  selected: boolean;
  collapsed: boolean;
  presence: ObserverPresence;
  sessionTitle?: string;
  attentionReason?: AttentionReason | null;
  onToggle: () => void;
  boxHeight?: number;
  onHeight?: (id: string, height: number) => void;
}) {
  const t = useTranslations("AgentObserver");
  const tone = kindTone(data);
  const state = occupancyOf(data);
  const name = agentTitle(data);
  const resolvedTitle = observerNodeTitle(data, sessionTitle);
  const headline =
    data.kind === "atmos"
      ? t("kindComputer")
      : data.kind === "project"
        ? t("kindProject")
        : data.kind === "workspace"
          ? t("kindWorkspace")
          : data.kind === "agent" && resolvedTitle === data.label
            ? name
            : resolvedTitle;
  const leadPrompt =
    data.kind === "agent"
      ? observerLeadPrompt(data.latestPrompt, sessionTitle, name)
      : data.latestPrompt;
  const wellTitle = observerLiveHeadline({
    occupancy: state,
    liveKind: data.liveKind,
    currentToolLine: data.currentToolLine,
    latestPrompt: leadPrompt,
    fallback: name,
    pendingPermission: data.pendingPermission,
    labels: {
      thinking: t("stateThinking"),
      streaming: t("stateStreaming"),
      working: t("stateWorking"),
    },
  });
  // Subagent title is type · description. The well is the live event, including
  // the last tool after the child goes idle. With no tool yet, keep Generating
  // or the prompt. Lead cards stay on the headline.
  const subagentEvent =
    data.kind === "subagent" &&
    state !== "permission_request" &&
    data.liveKind !== "permission" &&
    data.liveKind !== "thinking" &&
    data.liveKind !== "streaming" &&
    data.currentToolLine &&
    data.currentToolLine !== data.latestPrompt
      ? data.currentToolLine
      : null;
  const shownWell = subagentEvent ?? wellTitle;
  const permission = data.pendingPermission;
  const needsPermission = state === "permission_request" || data.liveKind === "permission";
  const attention =
    needsPermission || attentionReason === "permission_request"
      ? "permission_request"
      : attentionReason === "task_complete"
        ? "task_complete"
        : null;
  const canToggle = observerCardCanFold(data);
  const folded = collapsed;
  const exiting = presence === "exit";
  const cardRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const card = cardRef.current;
    const body = bodyRef.current;
    if (!card || !body || !onHeight) return;
    const publish = () => {
      const style = getComputedStyle(card);
      const extra =
        parseFloat(style.paddingTop) +
        parseFloat(style.paddingBottom) +
        parseFloat(style.borderTopWidth) +
        parseFloat(style.borderBottomWidth);
      onHeight(data.id, Math.round(body.scrollHeight + extra));
    };
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(body);
    return () => observer.disconnect();
  }, [data, onHeight]);
  const program = visibleProgramStatus(data?.session);
  const statusBucket = agentStatusBucket(data, attentionReason);
  const caption = [
    data.chat ? t("chat") : data.sideChat ? t("sideChat") : null,
    data.kind === "agent" && data.turnCount > 0 ? t("turns", { count: data.turnCount }) : null,
    data.kind === "agent" && data.childCount > 0 ? t("children", { count: data.childCount }) : null,
    data.todoSummary,
    data.kind !== "agent" && data.kind !== "subagent"
      ? t("members", { count: data.childCount })
      : null,
  ].filter(Boolean);
  const now = useObserverNow();
  const lastActiveAt = observerCardLastActiveAt(data);
  const lastActiveBucket = observerLastActiveBucket(lastActiveAt, now);
  const lastActiveLabel = !lastActiveBucket
    ? null
    : lastActiveBucket.kind === "justNow"
      ? t("lastActiveJustNow")
      : lastActiveBucket.kind === "minutes"
        ? t("lastActiveMinutes", { count: lastActiveBucket.count })
        : lastActiveBucket.kind === "hours"
          ? t("lastActiveHours", { count: lastActiveBucket.count })
          : t("lastActiveDays", { count: lastActiveBucket.count });

  const handleStyle = {
    width: 8,
    height: 8,
    minWidth: 8,
    minHeight: 8,
    opacity: 0,
    pointerEvents: "none",
    border: "none",
    background: "transparent",
  } as const;

  return (
    <div className={cn("observer-card-shell relative w-[288px]", exiting && "pointer-events-none")}>
      {/* Outside the scaled card so the first handle measure stays on the real edge. */}
      <Handle type="target" position={Position.Left} isConnectable={false} style={handleStyle} />
      <div
        className={cn(
          "observer-card w-full rounded-xl border px-3 pt-2.5 pb-3",
          tone.shell,
          attention === "permission_request" &&
            "agent-attention-ring-card agent-attention-ring-permission",
          attention === "task_complete" &&
            "agent-attention-ring-card agent-attention-ring-complete",
          selected && "ring-1 ring-foreground/25",
          exiting && "is-exiting",
        )}
        ref={cardRef}
        data-presence={presence}
        style={
          {
            "--observer-stagger": `${observerStaggerMs(data.depth)}ms`,
            ...(boxHeight != null ? { height: boxHeight, overflow: "hidden" } : null),
          } as CSSProperties
        }
      >
        <div ref={bodyRef}>
          <div className="observer-card-header flex items-center gap-2">
            <span
              className={cn(
                "observer-kind-glyph flex size-6 shrink-0 items-center justify-center",
                tone.kicker,
              )}
            >
              <KindGlyph node={data} />
            </span>
            <div
              className={cn(
                "min-w-0 flex-1 truncate text-[13px] leading-none font-medium",
                tone.kicker,
              )}
              title={headline}
            >
              {headline}
            </div>
            {canToggle ? (
              <div className="flex shrink-0 items-center gap-0.5">
                <span
                  className={cn(
                    "min-w-[1.25rem] text-right text-[11px] font-medium text-muted-foreground tabular-nums",
                    !(folded && data.descendantCount > 0) && "invisible",
                  )}
                >
                  {data.descendantCount}
                </span>
                <button
                  type="button"
                  aria-label={t(folded ? "expand" : "fold")}
                  className="nodrag nopan flex size-6 items-center justify-center rounded-md text-muted-foreground hover:bg-background/80 hover:text-foreground"
                  onClick={(event) => {
                    event.stopPropagation();
                    onToggle();
                  }}
                >
                  <ChevronRight
                    className={cn("size-3.5 transition-transform", folded && "rotate-90")}
                  />
                </button>
              </div>
            ) : null}
          </div>

          <div className={cn("mt-2.5 rounded-lg px-2.5 py-2", tone.well)}>
            {needsPermission && permission ? (
              <ObserverPermissionLine node={data} permission={permission} label={wellTitle} />
            ) : (
              <div className="truncate text-[13px] leading-5 font-medium" title={shownWell}>
                {shownWell}
              </div>
            )}
            {statusBucket || caption.length > 0 || lastActiveLabel ? (
              <div className="mt-0.5 flex min-w-0 items-center gap-1 text-[11px] leading-4 text-muted-foreground">
                {program ? (
                  <TerminalProgramIndicator status={program} />
                ) : statusBucket ? (
                  <FooterAgentStatusMark bucket={statusBucket} />
                ) : null}
                {caption.length > 0 ? (
                  <span className="min-w-0 truncate" title={caption.join(" · ")}>
                    {statusBucket ? "· " : ""}
                    {caption.join(" · ")}
                  </span>
                ) : null}
                {lastActiveLabel ? (
                  <time
                    className="ml-auto shrink-0 tabular-nums"
                    dateTime={lastActiveAt}
                    title={lastActiveAt ? new Date(lastActiveAt).toLocaleString() : undefined}
                  >
                    {lastActiveLabel}
                  </time>
                ) : null}
              </div>
            ) : null}
            {data.todos.length > 0 ? <ObserverTodos todos={data.todos} /> : null}
            {data.visibleTurns.length > 0 ? (
              <ol className="mt-2 max-h-32 space-y-1 overflow-y-auto border-t border-border/60 pt-2 text-[11px] text-muted-foreground">
                {data.visibleTurns.map((turn) => (
                  <li key={turn.turn_id} className="truncate">
                    {turn.prompt || t("emptyPrompt")}
                  </li>
                ))}
                {data.extraTurns > 0 ? <li>{t("moreTurns", { count: data.extraTurns })}</li> : null}
              </ol>
            ) : null}
          </div>
        </div>
      </div>

      <Handle type="source" position={Position.Right} isConnectable={false} style={handleStyle} />
    </div>
  );
}

function currentTodo(todos: AgentTodoItem[]): AgentTodoItem | undefined {
  const active = todos.find((todo) => {
    const status = todo.status.trim().toLowerCase();
    return status === "in_progress" || status === "in-progress";
  });
  if (active) return active;
  return (
    todos.find((todo) => {
      const status = todo.status.trim().toLowerCase();
      return status !== "completed" && status !== "cancelled" && status !== "canceled";
    }) ?? todos[0]
  );
}

function ObserverTodos({ todos }: { todos: AgentTodoItem[] }) {
  const t = useTranslations("AgentObserver");
  const [open, setOpen] = useState(false);
  const current = currentTodo(todos);
  if (!current) return null;
  return (
    <div className="nodrag nopan mt-2 border-t border-border/60 pt-2">
      <button
        type="button"
        className="flex w-full min-w-0 items-start gap-1.5 text-left"
        aria-expanded={open}
        onClick={(event) => {
          event.stopPropagation();
          setOpen((value) => !value);
        }}
      >
        <ChevronRight
          className={cn(
            "mt-0.5 size-3 shrink-0 text-muted-foreground transition-transform",
            open && "rotate-90",
          )}
        />
        <span
          className="min-w-0 flex-1 truncate text-[12px] leading-4 text-foreground"
          title={current.content}
        >
          {current.content}
        </span>
      </button>
      {open ? (
        <ul className="mt-1 max-h-28 space-y-1 overflow-y-auto pl-4">
          {todos.map((todo, index) => {
            const done =
              todo.status === "completed" ||
              todo.status === "cancelled" ||
              todo.status === "canceled";
            return (
              <li
                key={`${todo.content}-${index}`}
                className={cn(
                  "truncate text-[11px] leading-4",
                  done ? "text-muted-foreground line-through" : "text-foreground",
                )}
                title={todo.content}
              >
                {todo.content}
              </li>
            );
          })}
        </ul>
      ) : (
        <span className="sr-only">{t("currentTask")}</span>
      )}
    </div>
  );
}

const PANEL_REPLY_TOOLS = new Set([
  "claude-code",
  "codex",
  "gemini",
  "antigravity",
  "pi",
  "opencode",
]);

function canReplyFromPanel(node: ObserverGraphNode): boolean {
  const sessionId = node.session?.session_id ?? node.activity?.session_id ?? "";
  if (node.chat || node.session?.surface === "chat" || sessionId.startsWith("chat:")) {
    return true;
  }
  const tool = node.session?.tool ?? node.activity?.tool;
  return Boolean(tool && PANEL_REPLY_TOOLS.has(tool));
}

function toPendingPermission(permission: AgentPendingPermission): PendingPermission {
  return {
    request_id: permission.request_id,
    tool: permission.tool,
    description: permission.description,
    content_markdown: permission.content_markdown ?? undefined,
    plan_todos: permission.plan_todos?.map((todo) => ({
      id: todo.id,
      content: todo.content,
      status: todo.status ?? undefined,
    })),
    risk_level: "unknown",
    options: (permission.options ?? []).map((option) => ({
      option_id: option.option_id,
      name: option.name,
      kind: option.kind,
    })),
    questions: permission.questions?.map((question) => ({
      id: question.id,
      prompt: question.prompt,
      options: question.options,
    })),
  };
}

function ObserverPermissionLine({
  node,
  permission,
  label,
}: {
  node: ObserverGraphNode;
  permission: AgentPendingPermission;
  label: string;
}) {
  const [open, setOpen] = useState(false);
  const card = toPendingPermission(permission);
  const openTerminal = useObserverTerminalStore((state) => state.open);
  const sessionId = node.session?.session_id ?? node.activity?.session_id;
  if (!canReplyFromPanel(node)) {
    return (
      <button
        type="button"
        className="nodrag nopan block w-full truncate text-left text-[13px] leading-5 font-medium text-foreground"
        title={label}
        onClick={(event) => {
          event.stopPropagation();
          if (node.session) openTerminal(node.session);
        }}
      >
        {label}
      </button>
    );
  }
  const chat =
    node.chat || node.session?.surface === "chat" || Boolean(sessionId?.startsWith("chat:"));
  const chatId = chat
    ? (node.session?.surface_id ?? node.activity?.surface_id ?? sessionId?.replace(/^chat:/, ""))
    : undefined;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="nodrag nopan block w-full truncate text-left text-[13px] leading-5 font-medium text-foreground"
          title={label}
          onClick={(event) => event.stopPropagation()}
        >
          {label}
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        side="bottom"
        className="nodrag nopan nowheel w-[360px] p-2"
        onClick={(event) => event.stopPropagation()}
      >
        <AgentPermissionCard
          permission={card}
          markdown={permission.content_markdown ?? null}
          onRespond={(optionId) => {
            if (chatId) {
              void agentChatApi.permissionRespond(chatId, permission.request_id, optionId);
              setOpen(false);
              return;
            }
            if (!sessionId) return;
            void agentStatusApi
              .respondPermission({
                sessionId,
                requestId: permission.request_id,
                optionId,
              })
              .then((result) => {
                if (result.accepted) setOpen(false);
              });
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

function ObserverFlowNode({ data, selected }: NodeProps<Node<ObserverFlowData>>) {
  return (
    <ObserverNodeCard
      data={data.node}
      selected={selected}
      collapsed={data.collapsed}
      presence={data.presence}
      sessionTitle={data.sessionTitle}
      attentionReason={data.attentionReason}
      onToggle={data.onToggle}
      boxHeight={data.boxHeight}
      onHeight={data.onHeight}
    />
  );
}

const WIRE_CAP_GAP = 8;

function wireCapX(x: number, position: Position | undefined, fallback: Position): number {
  const side = position ?? fallback;
  if (side === Position.Left) return x - WIRE_CAP_GAP;
  if (side === Position.Right) return x + WIRE_CAP_GAP;
  return x;
}

function ObserverWireCap({ cx, cy, fill }: { cx: number; cy: number; fill: string }) {
  return (
    <circle
      cx={cx}
      cy={cy}
      r={4}
      fill={fill}
      stroke="var(--background)"
      strokeWidth={2}
      className="observer-edge-cap"
    />
  );
}

function ObserverFlowEdge({
  id,
  sourceX,
  sourceY,
  targetX,
  targetY,
  sourcePosition,
  targetPosition,
  data,
}: EdgeProps<Edge<ObserverEdgeData>>) {
  const spawn = data?.kind === "spawn";
  const x1 = wireCapX(sourceX, sourcePosition, Position.Right);
  const x2 = wireCapX(targetX, targetPosition, Position.Left);
  const edgePath = observerWirePath(x1, sourceY, x2, targetY);
  const stroke = spawn
    ? "color-mix(in oklch, var(--success) 70%, transparent)"
    : "color-mix(in oklch, var(--muted-foreground) 55%, transparent)";
  return (
    <>
      <path
        id={id}
        d={edgePath}
        fill="none"
        className={cn("react-flow__edge-path observer-edge-stroke", spawn && "observer-edge-spawn")}
        style={{ stroke, strokeWidth: 1 }}
      />
      <ObserverWireCap cx={x1} cy={sourceY} fill={stroke} />
      <ObserverWireCap cx={x2} cy={targetY} fill={stroke} />
      <path d={edgePath} fill="none" strokeWidth={20} className="react-flow__edge-interaction" />
    </>
  );
}

export const OBSERVER_NODE_TYPES = { observer: ObserverFlowNode };
export const OBSERVER_EDGE_TYPES = { observer: ObserverFlowEdge };
export { agentStatusBucket, occupancyOf, agentTitle };
