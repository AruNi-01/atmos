import type { AgentOccupancy, AgentToolType } from "./events";
import type { TerminalProgramStatus } from "./terminal";

export type AgentSessionSurface = "terminal" | "chat";

export type AgentSessionGroupKey = "permission" | "attention" | "running" | "done";

export type AgentSessionTool = AgentToolType;

export type AgentSessionStatusSnapshot = {
  program_status?: TerminalProgramStatus | null;
  session_id: string;
  context_id: string | null;
  surface: AgentSessionSurface;
  surface_id: string | null;
  tool: AgentSessionTool | null;
  /** Chat provider id or registered terminal agent id for a reporting program. */
  provider_id?: string | null;
  /** Current live occupancy. An unread permission in the inbox can outlive its request. */
  state?: AgentOccupancy | null;
  group_key: AgentSessionGroupKey;
  updated_at: string;
  project_path: string | null;
  /** Chat title. Empty for terminal rows. */
  title?: string | null;
};

export type AgentSessionStatusCounts = {
  permission: number;
  attention: number;
  running: number;
  done: number;
};

export type AgentSessionStatusListRequest = {
  limit?: number | null;
  cursor?: string | null;
  /** Bucket. Blank means every bucket. `idle` is an alias of `done`. */
  group_key?: string | null;
  /** Exact workspace id. Blank means every workspace. */
  context_id?: string | null;
  /** Enabled agent ids. Empty means every agent. Narrows the page and totals. */
  provider_ids?: string[] | null;
  /** Filter sheet: enabled agents only, without scanning the session list. */
  agents_only?: boolean | null;
};

export type SessionAgentOption = {
  id: string;
  label: string;
};

export type AgentSessionStatusListResponse = {
  sessions: AgentSessionStatusSnapshot[];
  next_cursor: string | null;
  total: number;
  counts: AgentSessionStatusCounts;
  /** Enabled terminal agents. Independent of the current page and provider filter. */
  agents?: SessionAgentOption[] | null;
};

export type AgentSessionArchiveRequest = {
  session_id: string;
};
