import type { TerminalWorkspaceCandidate } from "@atmos/api-types/ws/dto/terminal";
import type { MobileWsClient } from "./mobile-ws-client";

type PaneTitles = Pick<
  TerminalWorkspaceCandidate,
  "revision" | "osc_title" | "dynamic_title" | "session_title" | "program_status"
>;
type PaneSnapshot = PaneTitles &
  Pick<
    TerminalWorkspaceCandidate,
    "workspace_id" | "tmux_window_name" | "tmux_window_index" | "tmux_window_id"
  >;
type Stored = { titles: PaneTitles; order: number };
type Pane = Map<number | null, Stored>;

type WindowLocation = Pick<
  TerminalWorkspaceCandidate,
  "id" | "tmux_window_name" | "tmux_window_id" | "tmux_window_index" | "tmux_session"
>;

/** Multiple connections can point at one addressed window. Unindexed rows have no such proof. */
export function sameWindowLocations(rows: WindowLocation[]) {
  return (
    new Set(
      rows.map(
        (row) =>
          row.tmux_window_id ??
          (row.tmux_window_index == null
            ? `row:${row.id}`
            : `index:${row.tmux_session ?? ""}:${row.tmux_window_index}`),
      ),
    ).size <= 1
  );
}

const connections = new WeakMap<MobileWsClient, TerminalPaneSnapshots>();

function singleIndex(indices?: Set<number>) {
  return indices?.size === 1 ? indices.values().next().value : undefined;
}

function supersedes(next: Stored, current?: Stored) {
  if (!current) return true;
  const revision = next.titles.revision;
  const prior = current.titles.revision;
  if (revision === undefined) return prior === undefined && next.order >= current.order;
  return prior === undefined || revision >= prior;
}

/** Omitted legacy fields are patches. A versioned host always sends a complete snapshot. */
export function paneTitlePatch(row: PaneTitles): PaneTitles {
  const full = row.revision !== undefined;
  return {
    ...(full && { revision: row.revision }),
    ...((full || row.dynamic_title !== undefined) && { dynamic_title: row.dynamic_title }),
    ...((full || row.osc_title !== undefined) && { osc_title: row.osc_title }),
    ...((full || row.session_title !== undefined) && { session_title: row.session_title }),
    ...((full || row.program_status !== undefined) && { program_status: row.program_status }),
  };
}

/** A candidate request and a live report can finish in either order on the same connection. */
class TerminalPaneSnapshots {
  private sequence = 0;
  private readonly inventories = new Map<
    string,
    { order: number; rows: TerminalWorkspaceCandidate[]; indices: Map<string, Set<number>> }
  >();
  private readonly panes = new Map<string, Pane>();
  private readonly physical = new Map<string, Stored>();

  beginRequest() {
    return ++this.sequence;
  }

  receiveCandidates(workspace: string, rows: TerminalWorkspaceCandidate[], start: number) {
    const previous = this.inventories.get(workspace);
    if (previous && start < previous.order) {
      // A racing request may still carry a higher host revision for a retained pane.
      // Its older inventory cannot reintroduce a closed window or a retired attachment.
      const retained = new Map(previous.rows.map((row) => [row.id, row]));
      for (const row of rows) {
        const latest = retained.get(row.id);
        if (
          row.revision !== undefined &&
          latest &&
          latest.tmux_window_name === row.tmux_window_name &&
          latest.tmux_window_index === row.tmux_window_index &&
          latest.tmux_window_id === row.tmux_window_id
        )
          this.receive(row, start);
      }
      return this.currentCandidates(workspace, previous.rows);
    }
    const indices = new Map<string, Set<number>>();
    for (const { tmux_window_name: name, tmux_window_index: index } of rows) {
      if (!name) continue;
      const set = indices.get(name) ?? new Set<number>();
      if (index != null) set.add(index);
      indices.set(name, set);
    }
    for (const name of new Set([...(previous?.indices.keys() ?? []), ...indices.keys()])) {
      const pane = this.panes.get(`${workspace}\0${name}`);
      if (!pane) continue;
      const old = previous?.indices.get(name);
      const surviving = indices.get(name);
      const index = singleIndex(surviving);
      // A uniquely named window keeps its state when reindexed. On an initial
      // inventory, associate pre-inventory name-only reports only if unambiguous.
      if (surviving && surviving.size <= 1 && (old?.size ?? 0) <= 1) {
        const inherited = pane.get(singleIndex(old) ?? null);
        if (inherited && supersedes(inherited, pane.get(index ?? null)))
          pane.set(index ?? null, inherited);
      }
      for (const [known, record] of pane) {
        if (record.order > start) continue;
        const retained = known === null ? surviving?.size === 0 : surviving?.has(known);
        if (!retained) pane.delete(known);
      }
    }
    const ids = new Set(rows.map((row) => row.tmux_window_id));
    for (const row of previous?.rows ?? []) {
      if (!row.tmux_window_id || ids.has(row.tmux_window_id)) continue;
      const key = `${workspace}\0${row.tmux_window_id}`;
      const record = this.physical.get(key);
      if (record && record.order <= start) this.physical.delete(key);
    }
    this.inventories.set(workspace, { order: start, rows, indices });
    for (const row of rows) this.receive(row, start);
    return this.currentCandidates(workspace, rows);
  }

  isAmbiguous(workspace: string, name: string) {
    const known = this.inventories.get(workspace)?.indices.get(name);
    if (known?.size) return known.size > 1;
    const pane = this.panes.get(`${workspace}\0${name}`);
    return pane ? pane.size - Number(pane.has(null)) > 1 : false;
  }

  /** A possibly moved window needs a new host inventory before projecting its report. */
  needsInventory(row: PaneSnapshot) {
    const inventory = this.inventories.get(row.workspace_id);
    if (!inventory || (!row.tmux_window_id && row.tmux_window_index == null)) return false;
    return !inventory.rows.some(
      (candidate) =>
        candidate.tmux_window_name === row.tmux_window_name &&
        (!row.tmux_window_id || candidate.tmux_window_id === row.tmux_window_id) &&
        (row.tmux_window_index == null ||
          candidate.tmux_window_index == null ||
          candidate.tmux_window_index === row.tmux_window_index),
    );
  }

  confirmLiveReport(row: PaneSnapshot, afterRequest?: PaneTitles) {
    if (this.needsInventory(row)) return false;
    const rows = this.possibleWindows(row);
    const target = rows.find((candidate) =>
      row.tmux_window_id
        ? candidate.tmux_window_id === row.tmux_window_id
        : candidate.tmux_window_index === row.tmux_window_index,
    );
    if (!target || (!row.tmux_window_id && !sameWindowLocations(rows))) return false;
    // A legacy list fetched after this report may omit optional fields. Merge
    // from the wire row, before projecting either source onto the existing UI.
    this.receive(
      row.revision === undefined ? { ...row, ...paneTitlePatch(target), ...afterRequest } : row,
    );
    return true;
  }

  private possibleWindows(row: PaneSnapshot) {
    return (
      this.inventories
        .get(row.workspace_id)
        ?.rows.filter(
          (candidate) =>
            candidate.tmux_window_name === row.tmux_window_name &&
            (row.tmux_window_index == null ||
              candidate.tmux_window_index == null ||
              candidate.tmux_window_index === row.tmux_window_index),
        ) ?? []
    );
  }

  receive(row: PaneSnapshot, requestStart?: number) {
    const name = row.tmux_window_name;
    if (!name) return true;
    if (requestStart === undefined && this.needsInventory(row)) return false;
    const possible = row.tmux_window_id ? [] : this.possibleWindows(row);
    if (!sameWindowLocations(possible)) return false;
    const physicalId = row.tmux_window_id ?? possible[0]?.tmux_window_id;
    const physicalKey = physicalId && `${row.workspace_id}\0${physicalId}`;
    const key = `${row.workspace_id}\0${name}`;
    const pane: Pane = this.panes.get(key) ?? new Map();
    const known = this.inventories.get(row.workspace_id)?.indices.get(name);
    const index = row.tmux_window_index ?? singleIndex(known) ?? null;
    if (!physicalKey && index === null && this.isAmbiguous(row.workspace_id, name)) return false;
    const current = physicalKey ? this.physical.get(physicalKey) : pane.get(index);
    const next = {
      titles: { ...current?.titles, ...paneTitlePatch(row) },
      order: requestStart ?? ++this.sequence,
    };
    // A legacy patch cannot inherit an ordering token it did not report.
    if (row.revision === undefined && current?.titles.revision !== undefined) return false;
    if (!supersedes(next, current)) return false;
    if (physicalKey) {
      this.physical.set(physicalKey, next);
      return true;
    }
    pane.set(index, next);
    this.panes.set(key, pane);
    return true;
  }

  currentCandidates(workspaceId: string, fallback: TerminalWorkspaceCandidate[]) {
    const candidates = this.inventories.get(workspaceId)?.rows ?? fallback;
    return candidates.map((candidate) => {
      const {
        workspace_id: workspace,
        tmux_window_name: name,
        tmux_window_index: index,
      } = candidate;
      if (!name) return candidate;
      if (candidate.tmux_window_id) {
        const current = this.physical.get(`${workspace}\0${candidate.tmux_window_id}`);
        return current ? { ...candidate, ...current.titles } : candidate;
      }
      const matching = candidates.filter(
        (other) =>
          other.tmux_window_name === name &&
          (index == null || other.tmux_window_index == null || other.tmux_window_index === index),
      );
      if (!sameWindowLocations(matching)) return candidate;
      const pane = this.panes.get(`${workspace}\0${name}`);
      const known = this.inventories.get(workspace)?.indices.get(name);
      if (index == null && this.isAmbiguous(workspace, name)) return candidate;
      const current = pane?.get(index ?? singleIndex(known) ?? null);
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
