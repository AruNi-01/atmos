import { create } from "zustand";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";

type PaneProgram = TerminalProgramStatus & { oscTitle?: string };

/** The host replays these records before terminal layouts or PTYs necessarily mount. */
export const useTerminalProgramStatuses = create<ReadonlyMap<string, PaneProgram>>(() => new Map());

// A cleared pane still needs its revision to reject earlier reports from either socket.
const revisions = new Map<string, number>();
const pendingAttaches = new Map<string, { sawMainReport: boolean }>();

export function clearTerminalProgramStatuses() {
  pendingAttaches.clear();
  revisions.clear();
  useTerminalProgramStatuses.setState(new Map(), true);
}

function acceptRevision(paneId: string, revision: number | undefined): boolean {
  const previous = revisions.get(paneId);
  if (revision === undefined) return previous === undefined;
  if (previous !== undefined && revision < previous) return false;
  revisions.set(paneId, revision);
  return true;
}

export function beginTerminalProgramAttach(paneId: string) {
  const ticket = { sawMainReport: false };
  pendingAttaches.set(paneId, ticket);
  return (status?: TerminalProgramStatus | null, revision?: number) => {
    if (pendingAttaches.get(paneId) !== ticket) return;
    pendingAttaches.delete(paneId);
    // Older hosts send no ordering token. Keep their main-socket update if
    // one arrived during the attach, but still restore a standalone PTY.
    if (status === undefined || (revision === undefined && ticket.sawMainReport)) return;
    if (!acceptRevision(paneId, revision)) return;
    const previous = useTerminalProgramStatuses.getState().get(paneId);
    updatePaneProgramStatus(
      paneId,
      status && {
        ...status,
        oscTitle: previous?.app === status.app ? previous?.oscTitle : undefined,
      },
    );
  };
}

/** Equal host revisions may add titles to the status-only PTY reply. */
export function setTerminalProgramStatus(
  paneId: string,
  status: PaneProgram | null | undefined,
  revision?: number,
): boolean {
  if (!acceptRevision(paneId, revision)) return false;
  if (status !== undefined) {
    const ticket = pendingAttaches.get(paneId);
    if (ticket) ticket.sawMainReport = true;
    updatePaneProgramStatus(paneId, status);
  }
  return true;
}

function updatePaneProgramStatus(paneId: string, status: PaneProgram | null) {
  useTerminalProgramStatuses.setState((current) => {
    const previous = current.get(paneId);
    if (
      previous?.app === status?.app &&
      previous?.state === status?.state &&
      previous?.kind === status?.kind &&
      previous?.oscTitle === status?.oscTitle
    )
      return current;
    const next = new Map(current);
    if (status) next.set(paneId, status);
    else next.delete(paneId);
    return next;
  }, true);
}

/** Reconcile the PTY report with the current hook owner and its attention latch. */
export function paneProgramIndicator(
  report: TerminalProgramStatus | undefined,
  hookState: "idle" | "running" | "permission_request",
  attention: "permission_request" | "task_complete" | null,
  hookCompleted: boolean,
  reportedDone: boolean,
): TerminalProgramStatus | undefined {
  if (hookState === "permission_request") {
    return report?.state === "blocked" && report.kind === "permission" ? report : undefined;
  }
  if (hookState === "running") {
    return report?.state === "working" || report?.state === "blocked" ? report : undefined;
  }
  if (report?.state === "done" && reportedDone) return report;
  if (report && report.state !== "idle" && report.state !== "done") return report;
  if (hookCompleted && attention !== "permission_request") return { state: "done" };
  return attention ? undefined : report;
}
