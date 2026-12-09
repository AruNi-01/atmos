import type { AgentMessage, AgentPart } from "@atmos/api-types/ws/dto/agent-chat";

type FoldedAgentPart = AgentPart & {
  part_id?: string;
  ordinal?: number;
  closed_at?: string | null;
};

function foldedAgentPart(part: AgentPart): FoldedAgentPart {
  return part as FoldedAgentPart;
}

function snapshotPartKey(part: AgentPart): string | undefined {
  switch (part.type) {
    case "text":
      return part.message_id ? `text:${part.message_id}` : undefined;
    case "thinking":
    case "tool_call":
      return part.tool_call_id ? `${part.type}:${part.tool_call_id}` : undefined;
    default:
      return undefined;
  }
}

/** A disk row and a live snapshot can name the same reply after different parts. */
export function shouldAdoptSnapshotAssistant(
  current: AgentMessage,
  incoming: AgentMessage,
): boolean {
  if (current.role !== "assistant" || incoming.role !== "assistant" || current.id === incoming.id)
    return false;
  const id = current.id.trim();
  if (id === "assistant" || id.startsWith("assistant:")) return true;
  if (!current.parts.some((part) => part.type === "text" || part.type === "thinking")) return true;
  const keys = new Set(current.parts.map(snapshotPartKey));
  return incoming.parts.some((part) => {
    const key = snapshotPartKey(part);
    return key !== undefined && keys.has(key);
  });
}

/** Live text/thinking follows explicit `closed_at === null` from the fold, not omitted fields. */
export function foldedPartIsOpen(part: AgentPart): boolean {
  if (part.type !== "text" && part.type !== "thinking") return false;
  return foldedAgentPart(part).closed_at === null;
}

/** Display-buffer the last open answer text; earlier open blocks keep caret only. */
export function foldedPartIsStreamingDisplayTail(
  part: AgentPart,
  parts: readonly AgentPart[],
): boolean {
  if (part.type !== "text" || !foldedPartIsOpen(part)) return false;
  for (let index = parts.length - 1; index >= 0; index -= 1) {
    const item = parts[index];
    if (item?.type === "text" && foldedPartIsOpen(item)) {
      return item === part;
    }
  }
  return false;
}
