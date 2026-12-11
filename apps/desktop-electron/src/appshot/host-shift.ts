/**
 * AppShot dual-shift under Atmos Desktop Use host identity.
 *
 * When the control engine is installed, dual-shift is injected into the host
 * serve process (DYLD_INSERT) so Accessibility for **Atmos Desktop Use** covers
 * both capture and the Left⇧+Right⇧ shortcut — no separate Atmos grant.
 *
 * Socket protocol: Unix socket NDJSON at ~/.atmos/desktop-use/appshot-shift.sock
 *   {"t":"captured",...} / {"t":"need_grant","missing":[...]} /
 *   {"t":"ignored","reason"} / {"t":"ready","ax","tap"} /
 *   {"t":"digit","digit":3-6}. Legacy {"t":"chord"} means the inject dylib
 *   is stale — restart Desktop Use, do not recapture from Electron.
 */

import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createConnection, type Socket } from "node:net";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { app } from "electron";
import { injectRestartMarker, replaceInjectIfChanged } from "../desktop-use/host-branding.js";
import { mainLog } from "../main-log.js";
import {
  parseHostShiftLine,
  type HostShiftCapturedPayload,
  type HostShiftParsedLine,
} from "./host-shift-protocol.js";

export type HostShiftHandle = { stop: () => void; mode: "host-inject" };
export type { HostShiftCapturedPayload, HostShiftParsedLine };
export { parseHostShiftLine };

let staleChordRestartAt = 0;

/** Old inject still emits {"t":"chord"} — reload it; never recapture here. */
export async function restartHostForStaleChord(): Promise<void> {
  const now = Date.now();
  if (now - staleChordRestartAt < 8_000) return;
  staleChordRestartAt = now;
  mainLog("[appshot-host-shift] stale chord event — restarting Desktop Use host");
  await ensureHostShiftReady(true);
}

export function appshotShiftSocketPath(): string {
  const atmosHome = process.env.ATMOS_HOME?.trim();
  if (atmosHome) {
    return join(atmosHome, "desktop-use", "appshot-shift.sock");
  }
  return join(homedir(), ".atmos", "desktop-use", "appshot-shift.sock");
}

export function appshotShiftInjectInstallPath(): string {
  const atmosHome = process.env.ATMOS_HOME?.trim();
  if (atmosHome) {
    return join(atmosHome, "desktop-use", "lib", "libatmos_appshot_shift_inject.dylib");
  }
  return join(homedir(), ".atmos", "desktop-use", "lib", "libatmos_appshot_shift_inject.dylib");
}

/** True when something is accept()ing on the chord socket (not a stale file). */
export function probeHostShiftSocket(
  sockPath: string = appshotShiftSocketPath(),
  timeoutMs = 500,
): Promise<boolean> {
  if (process.platform !== "darwin") return Promise.resolve(false);
  if (!existsSync(sockPath)) return Promise.resolve(false);
  return new Promise((resolve) => {
    const s = createConnection(sockPath);
    let done = false;
    const finish = (ok: boolean) => {
      if (done) return;
      done = true;
      try {
        s.destroy();
      } catch {
        /* ignore */
      }
      resolve(ok);
    };
    const t = setTimeout(() => finish(false), timeoutMs);
    s.once("connect", () => {
      clearTimeout(t);
      finish(true);
    });
    s.once("error", () => {
      clearTimeout(t);
      finish(false);
    });
  });
}

function resolveBundledInjectDylib(): string | null {
  const name = "libatmos_appshot_shift_inject.dylib";
  const candidates: string[] = [];
  try {
    const appPath = app.getAppPath();
    if (appPath.endsWith(".asar")) {
      candidates.push(join(`${appPath}.unpacked`, "resources", "bin", name));
    }
    candidates.push(join(appPath, "resources", "bin", name));
    if (typeof process.resourcesPath === "string" && process.resourcesPath) {
      candidates.push(join(process.resourcesPath, "bin", name));
      candidates.push(join(process.resourcesPath, "app.asar.unpacked", "resources", "bin", name));
    }
  } catch {
    /* app not ready */
  }
  try {
    const here = dirname(fileURLToPath(import.meta.url));
    candidates.push(join(here, "../../resources/bin", name));
    candidates.push(join(here, "../resources/bin", name));
  } catch {
    /* ignore */
  }
  candidates.push(join(process.cwd(), "apps/desktop-electron/resources/bin", name));
  candidates.push(join(process.cwd(), "resources/bin", name));
  for (const p of candidates) {
    if (existsSync(p)) return p;
  }
  return null;
}

/** Install the out-of-bundle dylib before a managed host reload. */
function ensureHostShiftInjectInstalled(dest: string): boolean {
  const src = resolveBundledInjectDylib();
  if (!src) {
    mainLog("[appshot-host-shift] inject dylib missing from package resources", "warn");
    return existsSync(dest);
  }
  mkdirSync(dirname(dest), { recursive: true });
  if (replaceInjectIfChanged(src, dest)) mainLog(`[appshot-host-shift] installed inject → ${dest}`);
  return true;
}

/**
 * Connect to host inject chord socket.
 *
 * - Initial connect: retry until `timeoutMs`, then resolve null.
 * - After a successful connect: reconnect forever on drop (host restart must
 *   not kill the listener — previous bug applied the initial timeout to
 *   reconnect and called cleanup(), leaving dual-shift permanently dead).
 */
export function startHostShiftSocketListener(
  onChord: () => void,
  options: {
    timeoutMs?: number;
    onDigit?: (digit: number) => void;
    onCaptured?: (payload: HostShiftCapturedPayload) => void;
    onNeedGrant?: (missing: string[]) => void;
    onIgnored?: (reason: string) => void;
    onReady?: (info: { ax: boolean; tap: boolean }) => void;
    retryForever?: boolean;
  } = {},
): Promise<HostShiftHandle | null> {
  if (process.platform !== "darwin") return Promise.resolve(null);
  const sockPath = appshotShiftSocketPath();
  const timeoutMs = options.timeoutMs ?? 8_000;
  const started = Date.now();

  return new Promise((resolve) => {
    let settled = false;
    let socket: Socket | null = null;
    let buf = "";
    let stopped = false;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let connecting = false;

    const finishNull = () => {
      if (settled) return;
      settled = true;
      resolve(null);
    };

    const finishOk = (handle: HostShiftHandle) => {
      if (settled) return;
      settled = true;
      resolve(handle);
    };

    const cleanup = () => {
      stopped = true;
      if (retryTimer) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
      try {
        socket?.removeAllListeners();
        socket?.destroy();
      } catch {
        /* ignore */
      }
      socket = null;
      connecting = false;
    };

    const scheduleRetry = (ms: number) => {
      if (stopped) return;
      if (retryTimer) clearTimeout(retryTimer);
      retryTimer = setTimeout(() => {
        retryTimer = null;
        tryConnect();
      }, ms);
    };

    const handleLine = (line: string) => {
      const msg = parseHostShiftLine(line);
      if (!msg) return;
      try {
        switch (msg.t) {
          case "captured":
            options.onCaptured?.(msg);
            break;
          case "need_grant":
            options.onNeedGrant?.(msg.missing);
            break;
          case "ignored":
            options.onIgnored?.(msg.reason);
            break;
          case "ready":
            options.onReady?.(msg);
            break;
          case "chord":
            onChord();
            break;
          case "digit":
            options.onDigit?.(msg.digit);
            break;
          case "error":
            mainLog(`[appshot-host-shift] ${msg.msg}`, "error");
            break;
          default:
            break;
        }
      } catch (e) {
        mainLog(
          `[appshot-host-shift] handler error: ${e instanceof Error ? e.message : String(e)}`,
          "error",
        );
      }
    };

    const tryConnect = () => {
      if (stopped || connecting) return;

      // Initial-connect deadline only. Reconnect after success never times out.
      if (!settled && !options.retryForever && Date.now() - started > timeoutMs) {
        mainLog(
          `[appshot-host-shift] socket not ready within ${timeoutMs}ms (${sockPath})`,
          "warn",
        );
        finishNull();
        return;
      }

      if (!existsSync(sockPath)) {
        scheduleRetry(settled ? 500 : 200);
        return;
      }

      connecting = true;
      const s = createConnection(sockPath);
      socket = s;
      s.setEncoding("utf8");
      let dropped = false;

      s.on("connect", () => {
        connecting = false;
        buf = "";
        if (settled) {
          mainLog(`[appshot-host-shift] reconnected ${sockPath}`);
        } else {
          mainLog(`[appshot-host-shift] connected ${sockPath}`);
          finishOk({
            mode: "host-inject",
            stop: () => cleanup(),
          });
        }
      });

      s.on("data", (chunk: string) => {
        buf += chunk;
        let idx: number;
        while ((idx = buf.indexOf("\n")) >= 0) {
          const line = buf.slice(0, idx);
          buf = buf.slice(idx + 1);
          handleLine(line);
        }
      });

      const onDrop = (why: string) => {
        if (dropped) return;
        dropped = true;
        connecting = false;
        if (socket === s) socket = null;
        try {
          s.removeAllListeners();
          s.destroy();
        } catch {
          /* ignore */
        }
        if (stopped) return;
        if (!settled) {
          scheduleRetry(250);
          return;
        }
        mainLog(`[appshot-host-shift] connection dropped (${why}) — reconnecting`, "warn");
        scheduleRetry(400);
      };

      s.on("error", () => onDrop("error"));
      s.on("close", () => onDrop("close"));
    };

    tryConnect();
  });
}

/** Reload an installed plugin in a running managed host and confirm its socket. */
export async function ensureHostShiftReady(staleChord = false): Promise<boolean> {
  if (process.platform !== "darwin") return false;
  try {
    const client = await import("../desktop-use/client.js");
    const { check } = await client.desktopUseDriverCheck();
    if (!check.installed) return false;
    const dest = appshotShiftInjectInstallPath();
    if (!ensureHostShiftInjectInstalled(dest)) return false;
    if (
      !check.daemon_running ||
      !check.daemon_responding ||
      check.phase === "stopped" ||
      check.phase === "downloading"
    )
      return false;

    const marker = injectRestartMarker(dest);
    if (!staleChord && !existsSync(marker) && (await probeHostShiftSocket())) return true;
    writeFileSync(marker, "");
    // A recent debounced restart may have loaded the previous inode.
    await client.runDesktopUseJson(["driver", "restart"], 30_000);
    // The driver may report ready just before the inject binds its own socket.
    for (let attempt = 0; attempt < 10; attempt++) {
      if (await probeHostShiftSocket()) {
        rmSync(marker, { force: true });
        return true;
      }
      if (attempt < 9) await new Promise((resolve) => setTimeout(resolve, 100));
    }
    mainLog("[appshot-host-shift] restarted host has no AppShot socket", "warn");
  } catch (error) {
    mainLog(
      `[appshot-host-shift] ensure host failed: ${error instanceof Error ? error.message : String(error)}`,
      "warn",
    );
  }
  return false;
}
