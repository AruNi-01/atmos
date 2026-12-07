import type { TerminalWorkspaceCandidate } from "@atmos/api-types/ws/dto/terminal";
import type { MobileWsClient } from "./mobile-ws-client";

type PaneTitles = Pick<
  TerminalWorkspaceCandidate,
  "revision" | "osc_title" | "dynamic_title" | "session_title" | "program_status"
>;
type PaneSnapshot = PaneTitles &
  Pick<TerminalWorkspaceCandidate, "workspace_id" | "tmux_window_name">;

const connections = new WeakMap<MobileWsClient, TerminalPaneSnapshots>();

/** A candidate request and a live report can finish in either order on the same connection. */
class TerminalPaneSnapshots {
  private liveSequence = 0;
  private readonly panes = new Map<string, { titles: PaneTitles; lastLive: number }>();

  get requestStart() {
    return this.liveSequence;
  }

  receive(row: PaneSnapshot, requestStart?: number) {
    if (!row.tmux_window_name) return true;
    const key = `${row.workspace_id}\0${row.tmux_window_name}`;
    const current = this.panes.get(key);
    if (row.revision === undefined) {
      if (current?.titles.revision !== undefined) return false;
      // Older hosts supply no revision. A request started before the latest
      // notification cannot be used to undo that pane's live state.
      if (requestStart !== undefined && current && requestStart < current.lastLive) return false;
    } else if (current?.titles.revision !== undefined && row.revision < current.titles.revision) {
      return false;
    }
    const titles: PaneTitles = {
      revision: row.revision,
      dynamic_title: row.dynamic_title,
      osc_title: row.osc_title,
      session_title: row.session_title,
    };
    if (
      row.program_status !== undefined ||
      row.revision !== undefined ||
      requestStart !== undefined
    ) {
      titles.program_status = row.program_status;
    } else if (current?.titles.program_status !== undefined) {
      titles.program_status = current.titles.program_status;
    }
    const lastLive = requestStart === undefined ? ++this.liveSequence : (current?.lastLive ?? 0);
    this.panes.set(key, { titles, lastLive });
    return true;
  }

  /** Cached candidates retain launch/location metadata but must not replay retired pane fields. */
  applyTo(candidates: TerminalWorkspaceCandidate[]) {
    return candidates.map((candidate) => {
      const current =
        candidate.tmux_window_name &&
        this.panes.get(`${candidate.workspace_id}\0${candidate.tmux_window_name}`);
      return current ? { ...candidate, ...current.titles } : candidate;
    });
  }
}

export function terminalPaneSnapshots(client: MobileWsClient) {
  let current = connections.get(client);
  if (!current) {
    current = new TerminalPaneSnapshots();
    connections.set(client, current);
  }
  return current;
}

export function resetTerminalPaneSnapshots(client: MobileWsClient) {
  connections.delete(client);
}
