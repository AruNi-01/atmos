import { create } from "zustand";
import type { TerminalProgramStatus } from "@atmos/api-types/ws/dto/terminal";

type PaneProgram = TerminalProgramStatus & { oscTitle?: string };

/** The host replays these records before terminal layouts or PTYs necessarily mount. */
export const useTerminalProgramStatuses = create<ReadonlyMap<string, PaneProgram>>(() => new Map());

export function setTerminalProgramStatus(paneId: string, status: PaneProgram | null) {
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
