// Runs in a separate Bun process so the simulated macOS and Electron APIs stay local to the test.
import { mock, spyOn } from "bun:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const home = mkdtempSync(join(process.platform === "win32" ? tmpdir() : "/tmp", "as-host-"));
process.env.ATMOS_HOME = home;
Object.defineProperty(process, "platform", { value: "darwin" });
mock.module("electron", () => ({
  app: { getAppPath: () => join(home, "app") },
  systemPreferences: {
    isTrustedAccessibilityClient(prompt) {
      assert.equal(prompt, false);
      return false;
    },
    getMediaAccessStatus: () => "denied",
  },
}));

const client = await import("../desktop-use/client.ts");
let phase = "ready";
spyOn(client, "desktopUseStatus").mockImplementation(async () => ({
  driver: { installed: phase !== "not_installed", phase },
  host_app_name: "Atmos Desktop Use",
}));
const checkDriver = spyOn(client, "desktopUseDriverCheck").mockImplementation(async () => {
  const running = phase === "ready";
  const installed = phase !== "not_installed";
  return {
    ok: true,
    action: "check",
    healthy: running,
    check: {
      installed,
      phase,
      daemon_running: running,
      daemon_responding: running,
      healthy: running,
      ...(running ? { accessibility: true, screen_recording: false } : {}),
      ...(installed ? { engine_version: "0.73.7" } : {}),
    },
  };
});
const restarting = spyOn(client, "runDesktopUseJson").mockImplementation(async (args) => {
  assert.deepEqual(args, ["driver", "restart"]);
  return {};
});
const unexpected = [
  "desktopUseDriverRestart",
  "desktopUseDriverEnsure",
  "desktopUseDoctor",
  "desktopUseDriverStop",
  "desktopUseDriveVerify",
].map((name) => spyOn(client, name).mockRejectedValue(new Error(`unexpected ${name}`)));

async function verifyBootListener() {
  const tap = await import("./trigger-event-tap.ts");
  const start = spyOn(tap, "startShiftFlagsEventTap").mockReturnValue({ stop() {} });
  const { appshotStatus } = await import("./service.ts");
  const { triggerListenerStatus, stopTriggerListener } = await import("./trigger.ts");
  const { createAppState } = await import("../app-state.ts");
  assert.equal(triggerListenerStatus().enabled, false);
  const status = await appshotStatus(createAppState());
  assert.equal(start.mock.calls.length, 1);
  assert.equal(typeof start.mock.calls[0][0].onHostCaptured, "function");
  assert.equal(triggerListenerStatus().enabled, true);
  assert.equal(status.trigger.enabled, true);
  assert.equal(status.trigger.backend, "event-tap");
  assert.equal(checkDriver.mock.calls.length, 1);
  assert.equal(restarting.mock.calls.length, 0);
  stopTriggerListener();
}

async function verifyInjectReload() {
  const { appshotShiftInjectInstallPath, appshotShiftSocketPath, ensureHostShiftReady } =
    await import("./host-shift.ts");
  const { injectRestartMarker } = await import("../desktop-use/host-branding.ts");
  const dest = appshotShiftInjectInstallPath();
  const src = join(home, "app/resources/bin/libatmos_appshot_shift_inject.dylib");
  mkdirSync(dirname(src), { recursive: true });
  mkdirSync(dirname(dest), { recursive: true });
  writeFileSync(src, "new");
  writeFileSync(dest, "old");
  const marker = injectRestartMarker(dest);
  const server = createServer((socket) => socket.end());
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(appshotShiftSocketPath(), resolve);
  });
  try {
    restarting.mockRejectedValueOnce(new Error("managed restart failed"));
    assert.equal(await ensureHostShiftReady(), false);
    assert.equal(restarting.mock.calls.length, 1);
    assert.equal(readFileSync(dest, "utf8"), "new");
    assert.equal(existsSync(marker), true);

    phase = "stopped";
    assert.equal(await ensureHostShiftReady(), false);
    phase = "not_installed";
    assert.equal(await ensureHostShiftReady(), false);
    checkDriver.mockRejectedValueOnce(new Error("CLI_UPDATE_REQUIRED"));
    assert.equal(await ensureHostShiftReady(), false);
    assert.equal(restarting.mock.calls.length, 1);
    assert.equal(existsSync(marker), true);

    phase = "ready";
    assert.equal(await ensureHostShiftReady(), true);
    assert.equal(restarting.mock.calls.length, 2);
    assert.equal(existsSync(marker), false);
    assert.equal(await ensureHostShiftReady(), true);
    assert.equal(restarting.mock.calls.length, 2);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

try {
  if (process.argv[2] === "boot") await verifyBootListener();
  else if (process.argv[2] === "reload") await verifyInjectReload();
  else throw new Error("unknown AppShot fixture scenario");
  for (const method of unexpected) assert.equal(method.mock.calls.length, 0);
} finally {
  rmSync(home, { recursive: true, force: true });
}
