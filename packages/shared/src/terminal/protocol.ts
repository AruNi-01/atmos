/** OSC 7501 projection on the terminal stream's opening frame. */
type TerminalStreamProgramStatus = {
  app?: string | null;
  state: "idle" | "working" | "blocked" | "done" | "error";
  kind?: "permission" | "question" | "auth" | null;
};

export type TerminalSize = {
  cols: number;
  rows: number;
};

export type TerminalSnapshot = TerminalSize & {
  data: string;
  cursor_x: number;
  cursor_y: number;
  alternate: boolean;
  /**
   * Re-enable TUI mouse tracking after reattach hydration.
   * Set by the backend when:
   * - current pane flags / live stream show active DEC mouse modes (preferred), or
   * - pane is on the alternate screen / known inline mouse TUI (fallback).
   * An explicit false preserves disabled reporting, even on alternate screen.
   * Older servers omit this; clients fall back to `alternate`.
   */
  restore_mouse_tracking?: boolean;
  /**
   * Exact DECSET sequence to restore mouse modes after hydrate.
   * When present, prefer over the client default so hover (`1003`) and
   * encoding match what the TUI actually enabled.
   */
  mouse_tracking_sequence?: string | null;
};

export type TerminalOpenMessage = {
  type: "terminal_open";
  session_id: string;
  workspace_id: string;
  attach?: boolean;
  tmux_window_name?: string;
  tmux_window_index?: number;
  tmux_window_id?: string;
  cwd?: string;
  project_name?: string;
  workspace_name?: string;
  terminal_name?: string;
  cols?: number;
  rows?: number;
};

export type TerminalClientMessage =
  | TerminalOpenMessage
  | { type: "terminal_input"; session_id: string; data: string }
  | { type: "terminal_report"; session_id: string; data: string }
  | { type: "terminal_resize"; session_id: string; cols: number; rows: number }
  | { type: "terminal_close"; session_id: string }
  | { type: "terminal_destroy"; session_id: string };

export type TerminalServerMessage =
  | {
      type: "terminal_created";
      session_id: string;
      workspace_id: string;
      snapshot?: TerminalSnapshot | null;
      tmux_window_id?: string | null;
      revision?: number | null;
      program_status?: TerminalStreamProgramStatus | null;
    }
  | {
      type: "terminal_attached";
      session_id: string;
      workspace_id: string;
      snapshot?: TerminalSnapshot | null;
      tmux_window_id?: string | null;
      revision?: number | null;
      program_status?: TerminalStreamProgramStatus | null;
    }
  | { type: "terminal_output"; session_id: string; data_b64: string }
  | { type: "terminal_closed"; session_id: string }
  | { type: "terminal_destroyed"; session_id: string }
  | { type: "terminal_error"; session_id?: string; error: string };

export type TerminalRendererEvent =
  | { type: "write_b64"; session_id: string; chunks: string[] }
  | { type: "terminal_error"; session_id?: string; error: string }
  | { type: "terminal_closed"; session_id: string };
