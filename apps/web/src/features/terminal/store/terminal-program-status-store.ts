import { create } from "zustand";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";

type PaneProgram = TerminalProgramStatus & { oscTitle?: string };

/** The host replays these records before terminal layouts or PTYs necessarily mount. */
export const useTerminalProgramStatuses = create<ReadonlyMap<string, PaneProgram>>(() => new Map());

export function updatePaneProgramStatus(paneId: string, status: PaneProgram | null) {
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
