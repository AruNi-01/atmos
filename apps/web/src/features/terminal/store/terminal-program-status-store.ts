import { create } from "zustand";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";

type PaneProgram = TerminalProgramStatus & { oscTitle?: string };

/** The host replays these records before terminal layouts or PTYs necessarily mount. */
export const useTerminalProgramStatuses = create<ReadonlyMap<string, PaneProgram>>(() => new Map());

// The two sockets can deliver replies in different orders. Hold a ticket only
// while a PTY attach is outstanding, and invalidate it on any newer live report.
const pendingAttaches = new Map<string, symbol>();

export function clearTerminalProgramStatuses() {
  pendingAttaches.clear();
  useTerminalProgramStatuses.setState(new Map(), true);
}

export function beginTerminalProgramAttach(paneId: string) {
  const ticket = Symbol();
  pendingAttaches.set(paneId, ticket);
  return (status?: TerminalProgramStatus | null) => {
    if (pendingAttaches.get(paneId) !== ticket) return;
    pendingAttaches.delete(paneId);
    if (status !== undefined) {
      const previous = useTerminalProgramStatuses.getState().get(paneId);
      updatePaneProgramStatus(
        paneId,
        status && {
          ...status,
          oscTitle: previous?.app === status.app ? previous?.oscTitle : undefined,
        },
      );
    }
  };
}

export function setTerminalProgramStatus(paneId: string, status: PaneProgram | null) {
  pendingAttaches.delete(paneId);
  updatePaneProgramStatus(paneId, status);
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
