import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  CLI_NOT_INSTALLED_CODE,
  CLI_UPDATE_REQUIRED_CODE,
  canonicalAtmosCliPath,
  desktopUseDriverEnsure,
  desktopUseDoctor,
  desktopUseStatus,
  enrichCliStatusWithRequirement,
  isAtmosCliInstalled,
  probeAtmosCli,
  resolveAtmosCliPath,
  resolveCliRequirementPath,
  resolveDesktopUseManifestPath,
  runDesktopUseJson,
  versionGt,
  DESKTOP_USE_MANIFEST_ENV,
} from "./client.ts";

describe("desktop-use client", () => {
  it("resolves only the canonical ~/.atmos/bin path", () => {
    const path = resolveAtmosCliPath({ home: "/Users/test" });
    expect(path).toBe(join("/Users/test", ".atmos", "bin", "atmos"));
    expect(path).toBe(canonicalAtmosCliPath({ home: "/Users/test" }));
    expect(path.toLowerCase()).not.toContain("cua");
    expect(path.toLowerCase()).not.toContain("trycua");
    expect(path).not.toContain("Resources");
    expect(path).not.toContain("target");
  });

  it("does not use App Resources or monorepo target as CLI sources", () => {
    const root = mkdtempSync(join(tmpdir(), "atmos-du-cli-"));
    const binDir = join(root, "runtime", "current", "bin");
    mkdirSync(binDir, { recursive: true });
    const binName = process.platform === "win32" ? "atmos.exe" : "atmos";
    writeFileSync(join(binDir, binName), "#!/bin/sh\n");
    // Even with a staged packaged binary, resolve stays on canonical home path.
    const resolved = resolveAtmosCliPath({ home: join(root, "fake-home") });
    expect(resolved).toBe(join(root, "fake-home", ".atmos", "bin", binName));
    expect(isAtmosCliInstalled({ home: join(root, "fake-home") })).toBe(false);
  });

  it("probe reports cli_not_installed when missing", async () => {
    const home = mkdtempSync(join(tmpdir(), "atmos-du-probe-"));
    const probe = await probeAtmosCli({ home });
    expect(probe.installed).toBe(false);
    expect(probe.code).toBe(CLI_NOT_INSTALLED_CODE);
    expect(probe.path).toBe(canonicalAtmosCliPath({ home }));
  });

  it("resolves App Resources engine-manifest as pin authority", () => {
    const root = mkdtempSync(join(tmpdir(), "atmos-du-man-"));
    const du = join(root, "desktop-use");
    mkdirSync(du, { recursive: true });
    const man = join(du, "engine-manifest.json");
    writeFileSync(man, JSON.stringify({ engine_version: "9.9.9" }));
    const prev = process.env[DESKTOP_USE_MANIFEST_ENV];
    delete process.env[DESKTOP_USE_MANIFEST_ENV];
    try {
      const resolved = resolveDesktopUseManifestPath({
        resourcesPath: root,
        repoRoot: null,
      });
      expect(resolved).toBe(man);
    } finally {
      if (prev === undefined) delete process.env[DESKTOP_USE_MANIFEST_ENV];
      else process.env[DESKTOP_USE_MANIFEST_ENV] = prev;
    }
  });

  it("versionGt matches dotted numeric order", () => {
    expect(versionGt("2026.8.10", "2026.8.7")).toBe(true);
    expect(versionGt("2026.8.7", "2026.8.10")).toBe(false);
    expect(versionGt("2026.8.7", "2026.8.7")).toBe(false);
  });

  it("CLI requirement: only prompts update when below package min", () => {
    const root = mkdtempSync(join(tmpdir(), "atmos-du-cli-req-"));
    const du = join(root, "desktop-use");
    mkdirSync(du, { recursive: true });
    const reqPath = join(du, "cli-requirement.json");
    writeFileSync(reqPath, JSON.stringify({ schema_version: 1, min_cli_version: "2026.8.10" }));
    expect(resolveCliRequirementPath({ resourcesPath: root, repoRoot: null })).toBe(reqPath);

    const below = enrichCliStatusWithRequirement(
      {
        installed: true,
        path: "/x",
        version: "2026.8.7",
      },
      { resourcesPath: root, repoRoot: null },
    );
    expect(below.update_required).toBe(true);
    expect(below.meets_requirement).toBe(false);
    expect(below.code).toBe(CLI_UPDATE_REQUIRED_CODE);
    expect(below.min_cli_version).toBe("2026.8.10");

    const ok = enrichCliStatusWithRequirement(
      {
        installed: true,
        path: "/x",
        version: "2026.8.10",
      },
      { resourcesPath: root, repoRoot: null },
    );
    expect(ok.update_required).toBe(false);
    expect(ok.meets_requirement).toBe(true);

    const newer = enrichCliStatusWithRequirement(
      {
        installed: true,
        path: "/x",
        version: "2026.9.1",
      },
      { resourcesPath: root, repoRoot: null },
    );
    // Newer than min is fine — no "channel has a still-newer CLI" prompt.
    expect(newer.update_required).toBe(false);
    expect(newer.meets_requirement).toBe(true);
  });
});

describe("Desktop Use command transport", () => {
  let home: string;
  let paths: { home: string; resourcesPath: string; repoRoot: null };
  let manifest: string;
  let previousEnv: Record<string, string | undefined>;
  let runtime: ReturnType<typeof Bun.serve>;
  let respond: (req: Request) => Response | Promise<Response>;
  let requests: string[];

  beforeEach(() => {
    home = mkdtempSync(join(tmpdir(), "atmos-du-transport-"));
    paths = { home, resourcesPath: join(home, "Resources"), repoRoot: null };
    const resources = join(paths.resourcesPath, "desktop-use");
    mkdirSync(resources, { recursive: true });
    manifest = join(resources, "engine-manifest.json");
    writeFileSync(manifest, JSON.stringify({ engine_version: "desktop-pin" }));
    writeFileSync(join(resources, "cli-requirement.json"), '{"min_cli_version":"2026.12.10"}');
    previousEnv = Object.fromEntries(
      [
        "ATMOS_PORT",
        "ATMOS_API_URL",
        DESKTOP_USE_MANIFEST_ENV,
        "ATMOS_DESKTOP_USE_HOST_ICON",
        "ATMOS_DESKTOP_USE_HOME",
      ].map((key) => [key, process.env[key]]),
    );
    requests = [];
    respond = () => new Response(null, { status: 404 });
    runtime = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(req) {
        const url = new URL(req.url);
        requests.push(`${req.method} ${url.pathname}${url.search}`);
        return respond(req);
      },
    });
    process.env.ATMOS_PORT = String(runtime.port);
  });

  afterEach(() => {
    runtime.stop(true);
    for (const [key, value] of Object.entries(previousEnv)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    rmSync(home, { recursive: true, force: true });
  });

  function installFixtureCli(output: unknown, code = 0, version = "2026.12.10") {
    const cli = canonicalAtmosCliPath({ home });
    mkdirSync(dirname(cli), { recursive: true });
    writeFileSync(cli + ".json", JSON.stringify(output) + "\n");
    writeFileSync(
      cli,
      [
        "#!/bin/sh",
        `if [ "$1" = --version ]; then echo "atmos ${version}"; exit 0; fi`,
        'printf \'%s\\n\' "$*" >> "$0.calls"',
        'printf \'%s\\n\' "$ATMOS_DESKTOP_USE_MANIFEST" "${ATMOS_API_URL-unset}" "${ATMOS_DESKTOP_USE_HOST_ICON-unset}" > "$0.env"',
        'if [ -f "$0.wait" ]; then exec sleep 30; fi',
        'cat "$0.json"',
        `exit ${code}`,
      ].join("\n"),
      { mode: 0o755 },
    );
    return cli;
  }

  function success(result: unknown) {
    return { ok: true, command: "atmos desktop-use", result };
  }

  it.skipIf(process.platform === "win32")(
    "spawns the pinned CLI for status and gives only the installer the packaged icon",
    async () => {
      respond = () => Response.json({ success: true, data: { pinned_version: "old-runtime-pin" } });
      process.env.ATMOS_API_URL = String(runtime.url);
      const inherited = join(home, "old-engine-manifest.json");
      writeFileSync(inherited, '{"engine_version":"old-shell-pin"}');
      process.env[DESKTOP_USE_MANIFEST_ENV] = inherited;
      process.env.ATMOS_DESKTOP_USE_HOST_ICON = join(home, "stale-icon.icns");

      const icon = join(paths.resourcesPath, "icons", "icon.icns");
      mkdirSync(dirname(icon), { recursive: true });
      writeFileSync(
        icon,
        readFileSync(
          join(import.meta.dir, "../../../../crates/desktop-use/assets/host-app-icon.icns"),
        ),
      );
      const cli = installFixtureCli(success({ pinned_version: "desktop-pin" }));
      const status = await desktopUseStatus(paths);
      expect(status.pinned_version).toBe("desktop-pin");
      expect(status.cli?.meets_requirement).toBe(true);
      expect(readFileSync(cli + ".env", "utf8")).toBe(manifest + "\nunset\nunset\n");

      const result = { ok: true, action: "installed", pinned_version: "desktop-pin" };
      writeFileSync(cli + ".json", JSON.stringify(success(result)));
      expect(await desktopUseDriverEnsure(true, paths)).toEqual(result);
      expect(requests).toEqual([]);
      expect(
        readFileSync(cli + ".calls", "utf8")
          .trimEnd()
          .split("\n"),
      ).toEqual([
        "desktop-use status --timeout-ms 20000",
        "desktop-use driver ensure --force --timeout-ms 7200000",
      ]);
      expect(readFileSync(cli + ".env", "utf8")).toBe(
        [manifest, "unset", process.platform === "darwin" ? icon : "unset", ""].join("\n"),
      );
    },
  );

  it.skipIf(process.platform === "win32")(
    "requires the canonical CLI and its package minimum before installation",
    async () => {
      respond = () => Response.json({ success: true, data: { driver: { installed: true } } });
      delete process.env.ATMOS_DESKTOP_USE_HOME;
      const missing = await desktopUseStatus(paths);
      expect(missing.data_dir).toBe(join(home, ".atmos", "data", "desktop-use"));
      expect(missing.cli?.code).toBe(CLI_NOT_INSTALLED_CODE);
      expect(missing.driver.installed).toBe(false);
      await expect(desktopUseDriverEnsure(false, paths)).rejects.toMatchObject({
        code: CLI_NOT_INSTALLED_CODE,
      });

      const cli = installFixtureCli(success({}), 0, "2026.12.9");
      const dataDir = join(home, "custom-engine");
      process.env.ATMOS_DESKTOP_USE_HOME = dataDir;
      const outdated = await desktopUseStatus(paths);
      expect(outdated.data_dir).toBe(dataDir);
      expect(outdated.cli?.code).toBe(CLI_UPDATE_REQUIRED_CODE);
      await expect(desktopUseDriverEnsure(false, paths)).rejects.toMatchObject({
        code: CLI_UPDATE_REQUIRED_CODE,
      });
      expect(requests).toEqual([]);
      expect(existsSync(cli + ".calls")).toBe(false);
    },
  );

  it.skipIf(process.platform === "win32")(
    "surfaces the installer's structured CLI error and wrapped failed outcome",
    async () => {
      const error = { code: "ACTION_FAILED", message: "Engine checksum mismatch" };
      installFixtureCli({ ok: false, command: "atmos desktop-use", error }, 1);
      await expect(desktopUseDriverEnsure(true, paths)).rejects.toMatchObject(error);
      installFixtureCli(success({ outcome: { failed: { error: "Could not verify archive" } } }));
      await expect(desktopUseDriverEnsure(false, paths)).rejects.toThrow(
        "Could not verify archive",
      );
      expect(requests).toEqual([]);
    },
  );

  it.skipIf(process.platform === "win32")(
    "uses the same local CLI and package pin for doctor, driver controls and preferences",
    async () => {
      respond = () => Response.json({ success: true, data: { remote: true } });
      process.env.ATMOS_API_URL = String(runtime.url);
      const result = { local: true };
      const cli = installFixtureCli(success(result));
      expect(await desktopUseDoctor(paths)).toMatchObject({
        local: true,
        cli_meets_requirement: true,
      });
      const commands = [
        ["driver", "check"],
        ["driver", "restart"],
        ["driver", "stop"],
        ["driver", "uninstall"],
        ["prefs", "get"],
        ["prefs", "set", "--highlight-idle-ms", "1500"],
      ];
      for (const args of commands) {
        expect(await runDesktopUseJson(args, 20_000, paths)).toEqual(result);
      }
      expect(requests).toEqual([]);
      const calls = readFileSync(cli + ".calls", "utf8")
        .trimEnd()
        .split("\n");
      expect(calls).toEqual(
        [["doctor"], ...commands].map((args) =>
          ["desktop-use", ...args, "--timeout-ms", "20000"].join(" "),
        ),
      );
      expect(readFileSync(cli + ".env", "utf8")).toBe(manifest + "\nunset\nunset\n");
    },
  );

  it.skipIf(process.platform === "win32")(
    "does not send a second install after the local installer starts and exceeds its deadline",
    async () => {
      const cli = installFixtureCli(success({}));
      writeFileSync(cli + ".wait", "");
      await expect(runDesktopUseJson(["driver", "ensure"], 250, paths)).rejects.toThrow();
      expect(readFileSync(cli + ".calls", "utf8")).toBe(
        "desktop-use driver ensure --timeout-ms 250\n",
      );
      expect(requests).toEqual([]);
    },
  );
});
