import type { WsSession } from "@atmos/api-client/ws";
import {
  applyServerTerminalTitle,
  clearTerminalProgramStatuses,
} from "../lib/terminal-server-title";

const observed = new WeakSet<WsSession>();

/** Install before connect so opening snapshots reach even unmounted panes. */
export function observeServerTerminalTitles(session: WsSession) {
  if (observed.has(session)) return;
  session.onNotification("terminal_title_updated", applyServerTerminalTitle);
  let connected = false;
  session.onState((state) => {
    if (state === "closed") clearTerminalProgramStatuses();
    else if (connected && state !== "connected") clearTerminalProgramStatuses(true);
    connected = state === "connected";
  });
  observed.add(session);
}
