import { describe, expect, it } from "bun:test";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import chromeArgs from "./fixtures/chrome-cli-args.json";

const root = join(import.meta.dir, "..");

describe("browser-use-control structural", () => {
  it("control plane is wired from main boot", () => {
    const main = readFileSync(join(root, "main.ts"), "utf8");
    expect(main).toContain("BrowserUseControlPlane");
    expect(main).toContain("browserUseControl");
  });

  it("exposes guest accessors on surface manager", () => {
    const sm = readFileSync(join(root, "browser/surface-manager.ts"), "utf8");
    expect(sm).toContain("getGuestWebContents");
    expect(sm).toContain("listBrowserUseSessions");
    expect(sm).toContain("emitAgentTab");
    expect(sm).toContain("lastActiveSessionId");
    expect(sm).toContain("lastActiveBoundSessionId");
    expect(sm).toContain("markLastActiveSession");
    expect(sm).toContain("clearLastActiveIf");
    expect(sm).toContain("setOnBrowserUseClosed");
    expect(sm).toContain('payload.action === "ensure-bind"');
    expect(sm).toContain("this.surfaces.size === 0");
    expect(sm).toContain("focused");
    expect(sm).toContain("did-navigate");
    expect(sm).toContain("did-navigate-in-page");
    expect(sm).toContain("did-start-navigation");
    expect(sm).toContain("resolveAgentTabHost");
    expect(sm).toContain("setOnBrowserUseNavigated");
    expect(sm).toContain("setDownloadPath");
    expect(sm).toContain("systemDownloadsDir");
  });

  it("control plane uses loopback + control.json", () => {
    const src = readFileSync(join(root, "browser/browser-use-control.ts"), "utf8");
    expect(src).toContain("127.0.0.1");
    expect(src).toContain("control.json");
    expect(src).toContain("/v1/prepare");
    expect(src).toContain("/v1/state");
    expect(src).toContain("/v1/pointer");
    expect(src).toContain("/v1/dialog");
    expect(src).toContain("/v1/download");
    expect(src).toContain("/v1/press-key");
    expect(src).toContain("/v1/end");
    expect(src).toContain("/v1/tabs");
    expect(src).toContain("user_picks");
    expect(src).toContain("[...userEls, ...domElements]");
    expect(src).toContain("respondSnapshot");
    expect(src).toContain("ensureBoundTarget");
    expect(src).toContain('action: "ensure-bind"');
    expect(src).toContain("lastActiveBoundSessionId");
    expect(src).toContain('"__ensure__"');
    expect(src).toContain("sessions.length > 0");
    expect(src).toContain("request body is not valid JSON");
    expect(src).not.toContain('mode: "bind"');
    expect(src).toContain("emitAgentTab");
    expect(src).toContain("setUserPicks");
    expect(src).toContain("completeAgentTab");
    expect(src).toContain("invalidateSession");
    expect(src).toContain("truncated");
    expect(src).toContain("total_candidates");
    expect(src).toContain("AGENT_TAB_TIMEOUT_MS");
    expect(src).toContain("pid: process.pid");
    expect(src).toContain("MAX_BODY_BYTES");
    expect(src).toContain("browser_route_unavailable");
    expect(src).toContain("persist:atmos-browser");
    expect(src).toContain("token");
    expect(src).toContain("embedded_dom_v1");
    expect(src).toContain("browser_ref_stale");
    expect(src).toContain("authorization");
    expect(src).toContain("atmos-browser-use-cursor");
    expect(src).toContain("waitForGuestReady");
    expect(src).toContain("waitForGuestNavigated");
    expect(src).toContain('queues.get("__ensure__")');
    expect(src).toContain('code === "invalid_args"');
    expect(src).toContain('action: "navigate"');
    expect(src).toContain("isDetached");
    expect(src).toContain("preferredTargetId");
    expect(src).toContain("lastActiveBoundSessionId");
  });

  it("wires Desktop Use agent chrome on embedded click/type", () => {
    const control = readFileSync(join(root, "browser/browser-use-control.ts"), "utf8");
    const chrome = readFileSync(join(root, "browser/browser-use-chrome.ts"), "utf8");
    const src = `${control}\n${chrome}`;
    expect(src).toContain("showEmbeddedBrowserChrome");
    expect(src).toContain("mapGuestRectToScreen");
    expect(control).toContain("showChromeForRef");
    expect(src).toContain("desktop-use");
    expect(src).toContain("drive");
    expect(src).toContain("highlight");
    expect(src).toContain("Clicking page");
    expect(src).toContain("Typing in page");
    // Click path remains CDP / DOM — not drive click
    expect(src).toContain("Input.dispatchMouseEvent");
    expect(src).toContain("node.click");
  });

  it("implements full browser action surface on embedded host", () => {
    const src = readFileSync(join(root, "browser/browser-use-control.ts"), "utf8");
    expect(src).toContain("pointerAction");
    expect(src).toContain("dialogAction");
    expect(src).toContain("downloadViaRef");
    expect(src).toContain("Page.handleJavaScriptDialog");
    expect(src).toContain("javascriptDialogOpening");
    expect(src).toContain("will-download");
    expect(src).toContain("systemDownloadsDir");
    expect(src).not.toContain('join(CONTROL_DIR(), "downloads")');
    expect(src).toContain("wc.id !== guest.id");
    expect(src).toContain("mouseWheel");
    expect(src).toContain("Input.insertText");
    expect(src).toContain("pressKey");
    expect(src).toContain("embedded_dom_v1");
    expect(src).toContain("emitBrowserUseActivity");
  });
});

describe("mapGuestRectToScreen", () => {
  it("maps guest rect into host content origin", async () => {
    const { mapGuestRectToScreen } = await import("./browser-use-control.ts");
    const mapped = mapGuestRectToScreen(
      { x: 100, y: 200, width: 800, height: 600 },
      { x: 50, y: 40, width: 20, height: 10 },
    );
    expect(mapped.bounds).toEqual({ x: 150, y: 240, width: 20, height: 10 });
    expect(mapped.cursor).toEqual({ x: 160, y: 245 });
  });
});

describe("embedded browser chrome CLI", () => {
  function showChrome(home: string, version?: string, session?: string) {
    const resources = join(home, "Resources", "desktop-use");
    mkdirSync(resources, { recursive: true });
    writeFileSync(
      join(resources, "cli-requirement.json"),
      JSON.stringify({ min_cli_version: "2026.12.10" }),
    );
    writeFileSync(join(resources, "engine-manifest.json"), "{}");
    return spawnSync(
      process.execPath,
      [
        "-e",
        'import { showEmbeddedBrowserChrome } from "./browser-use-chrome.ts"; Object.defineProperty(process, "resourcesPath", {value:process.argv[2]}); await showEmbeddedBrowserChrome(JSON.parse(process.argv[1]));',
        JSON.stringify({
          status: "Typing in page",
          cursor: { x: -3.7, y: 38.6 },
          bounds: { x: -14.6, y: 30, width: 50, height: 40.9 },
          session,
        }),
        join(home, "Resources"),
      ],
      {
        cwd: import.meta.dir,
        env: { ...process.env, HOME: home, USERPROFILE: home, ATMOS_TEST_CLI_VERSION: version },
        encoding: "utf8",
      },
    );
  }

  it("skips feedback when the canonical CLI is missing", () => {
    const home = mkdtempSync(join(tmpdir(), "atmos-chrome-missing-"));
    try {
      const child = showChrome(home);
      expect(child.status, child.stderr).toBe(0);
      expect(child.stderr).toContain("cli_not_installed");
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  it.skipIf(process.platform === "win32")(
    "checks the package floor once before sending either visual command",
    () => {
      const home = mkdtempSync(join(tmpdir(), "atmos-chrome-args-"));
      try {
        const bin = join(home, ".atmos", "bin");
        mkdirSync(bin, { recursive: true });
        const cli = join(bin, "atmos");
        const calls = cli + ".args";
        writeFileSync(
          cli,
          [
            "#!/usr/bin/env node",
            'const fs = require("node:fs");',
            "const args = process.argv.slice(2);",
            'fs.appendFileSync(process.argv[1] + ".args", JSON.stringify(args) + "\\n");',
            'if (args[0] === "--version") console.log("atmos " + process.env.ATMOS_TEST_CLI_VERSION);',
            'else console.log(JSON.stringify({ok:true,command:"atmos desktop-use",result:{}}));',
          ].join("\n"),
          { mode: 0o755 },
        );
        const recorded = () =>
          readFileSync(calls, "utf8")
            .trim()
            .split("\n")
            .map((line) => JSON.parse(line));
        const old = showChrome(home, "2026.11.1");
        expect(old.status, old.stderr).toBe(0);
        expect(old.stderr).toContain("cli_update_required");
        expect(recorded()).toEqual([["--version"]]);

        for (const session of ["embedded-example", undefined]) {
          writeFileSync(calls, "");
          const usable = showChrome(home, "2026.12.10", session);
          expect(usable.status, usable.stderr).toBe(0);
          expect(usable.stderr).toBe("");
          const [probe, ...commands] = recorded();
          expect(probe).toEqual(["--version"]);
          const expected = chromeArgs.map((args) =>
            args.map((arg) =>
              arg === "embedded-example" ? (session ?? "atmos-browser-use") : arg,
            ),
          );
          expect(commands.sort()).toEqual(expected);
        }
      } finally {
        rmSync(home, { recursive: true, force: true });
      }
    },
  );
});
