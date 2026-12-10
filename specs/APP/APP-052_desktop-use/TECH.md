# TECH · APP-052：Desktop Use

## 1. Principles

1. **Control plane owned by Atmos** (Rust crate + CLI + Desktop IPC + Settings).
2. **Execution surface** is Atmos Desktop Use (library + optional engine binary under `~/.atmos/data/desktop-use/`). Process isolation preferred for any optional third-party control binary.
3. **No MCP.** Agents use `atmos desktop-use` (and/or skills that wrap it).
4. **No public vendor names** in UI, help, or default errors. Internal adapter modules may call a pinned external binary; that name never surfaces.
5. **Orthogonal to APP-016**: Desktop Use is a _capability on a machine_, not a Computer identity. Do not nest under `atmos computer`.

### 1.1 Control-engine supply chain (locked)

| Choice                  | Decision                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ----------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Source                  | **Pin official `cua-driver-rs-v*` release artifacts** (not monorepo compile-in-tree as default)                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| Pin                     | `0.73.7` / tag `cua-driver-rs-v0.73.7` in `crates/desktop-use/manifest/default.json`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| Pin authority (Desktop) | **App Resources** `desktop-use/engine-manifest.json` via `ATMOS_DESKTOP_USE_MANIFEST` (Desktop injects pin; CLI binary is independent). Bare CLI falls back to embedded manifest.                                                                                                                                                                                                                                                                                                                                                                                          |
| Runner (Desktop)        | **Sole** canonical CLI `~/.atmos/bin/atmos` (ADR-005). Engine pin: App Resources `desktop-use/engine-manifest.json`. **CLI floor:** App Resources `desktop-use/cli-requirement.json` (`min_cli_version`, staged from `apps/cli/Cargo.toml` at package time into a gitignored overlay — never overwrite the tracked `resources/desktop-use/` pin). Desktop Use prompts install/update only when CLI missing or **below that floor** — not when a newer unrelated CLI exists on the release channel (About still uses channel latest). Never bundle CLI binary into Desktop. |
| Install path            | `atmos desktop-use driver ensure` downloads + sha256-verifies + extracts into `~/.atmos/data/desktop-use/`                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Managed binary name     | `atmos-desktop-control` (white-label; never teach users `cua-driver`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| macOS host identity     | Rebrand extracted host app to **Atmos Desktop Use.app** (`com.atmos.desktop.use`) + ad-hoc/product codesign so TCC grants show **one** product name for AppShot + control                                                                                                                                                                                                                                                                                                                                                                                                  |
| Rejected as primary     | Separate **CuaDriver.app** grant UX; public MCP; user install from cua.ai                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Offline / CI            | `ATMOS_DESKTOP_USE_ENGINE_ARCHIVE` fixture tarball or `ATMOS_DESKTOP_USE_ENGINE_SOURCE` raw binary                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |

The daemon uses `~/.atmos/data/desktop-use/engine.sock` on Unix and a named pipe scoped to the installation on Windows.

**macOS TCC unification (locked):**

1. `ensure` installs rebranded **Atmos Desktop Use.app** (`com.atmos.desktop.use`) + `atmos-desktop-control` CLI shim binary.
2. `ensure_daemon` starts the signed executable inside **Atmos Desktop Use.app** in standalone mode. It accepts the daemon only after the health report confirms the pinned version and `com.atmos.desktop.use` as the running process identity.
3. `doctor` / Settings permissions read **live host** TCC via `health_report` / `check_permissions` on that daemon (not Electron-only grants).
4. `driver grant-permissions` opens the requested System Settings privacy pane and returns the installed host path. Desktop uses that path for the drag-to-grant UI.
5. When engine is installed, AppShot permission panel uses Desktop Use doctor + host grant (one product identity).
6. When engine is installed, **AppShot dual-shift capture** also uses the host engine (`drive screenshot` / window list under Atmos Desktop Use.app), not Electron `osascript`/`screencapture`. Electron in-process capture is **only** the pre-ensure fallback.
7. **Screenshots.** The adapter reads the requested output file, a reported screenshot path, `screenshot_png_b64`, or an image content block. It verifies the image bytes before publishing the requested PNG file. Native refusals and plain-text errors propagate to the CLI.
8. **Host icon:** install rewrites `AppIcon.icns` with Atmos product icon (`crates/desktop-use/assets/host-app-icon.icns`); ensure re-applies branding without re-download.
9. Rejected: primary UX that asks users to grant **CuaDriver.app** / `com.trycua.driver`; rejected: relying on vendor `permissions grant` after white-label.

## 2. Layout

```
crates/desktop-use/          # state, config, capture, control adapter, manager, drive_tools
crates/browser-use/          # page CDP façade (CUA external + embedded stub)
apps/cli/… desktop_use.rs    # atmos desktop-use
apps/cli/… browser_use.rs    # atmos browser-use (not under Desktop Use branding)
apps/desktop-electron/
  src/desktop-use/           # spawn/IPC client to CLI or helper
  src/appshot/frontmost.ts   # thin client → desktop-use capture (no osascript)
  # APP-053 (PR #203, unmerged): browser webview + browser_bridge_* for future embedded backend
apps/web/
  features/settings/…DesktopUseSettingsSection
  features/appshot/… permissions panel (reusable, embedded in Settings)
skills/atmos-desktop-use/    # OS shell skill
skills/atmos-browser-use/    # page CDP skill (no MCP)
```

Data dir:

```
~/.atmos/data/desktop-use/
  bin/                 # optional control engine binary
  installed.json       # receipt for the installed engine
  cache/               # checksum-verified release archive
  host/                # signed macOS host
  runtime/             # extracted platform helpers and binary
  state.json           # lifecycle snapshot
  logs/
```

## 3. State machine (control engine only)

Driver lifecycle is independent of capture:

```text
NotInstalled
  → Downloading { progress }
  → Ready | Installed
  → Stopped
  → Failed { error }
```

Notes:

- **Capture** on macOS does **not** require the control engine; status reports `capture.available` separately from `driver.*`.
- **Drive** click/type require the engine; screenshot may reuse Capture.
- Offline: `ensure` fails clearly without faking success when no package is published.
- Settings: ensure CTA may soft-fail with “package not available” until artifacts ship.

## 4. Capture API (stable JSON)

```json
{
  "ok": true,
  "app_name": "Safari",
  "window_title": "…",
  "bundle_id": null,
  "process_id": 1234,
  "bounds": { "x": 0, "y": 0, "width": 800, "height": 600 },
  "png_base64": "…", // or png_path when --out used
  "context_markdown": "…",
  "quality": "window|display_fallback",
  "warnings": []
}
```

### Capture execution identity

| Path                               | Implementation                                                               | macOS permission identity                      |
| ---------------------------------- | ---------------------------------------------------------------------------- | ---------------------------------------------- |
| AppShot with the managed engine    | `desktop-use/host-capture.ts` asks the installed host to capture the window. | Atmos Desktop Use                              |
| AppShot before engine installation | `desktop-use/capture.ts` captures in the Electron process.                   | Atmos Desktop                                  |
| Standalone CLI capture             | `atmos desktop-use capture` invokes the capture helper.                      | CLI or helper, depending on the launch context |

Rules:

1. **One full PNG capture per AppShot trigger.** Animation preflight uses **metadata-only** frontmost read (no screenshot).
2. AppShot modules under `appshot/` must not call `osascript`/`screencapture` directly.
3. Prefer structured fields; AppShot owns `# Appshot Context` markdown for records.
4. CLI capture remains available for agents; not the Desktop hot path.

## 5. Control / drive

CLI (product lifecycle + desktop shell):

```bash
atmos desktop-use status
atmos desktop-use driver ensure [--force]
atmos desktop-use driver status
atmos desktop-use driver stop
atmos desktop-use capture [--out path] [--base64]
atmos desktop-use drive screenshot|click|type|verify|window-state|…
```

Drive adapter:

- Prefer optional pinned engine binary when present under managed bin path.
- When absent: return structured error (`control_engine_not_installed`) with ensure hint — except pure screenshot may reuse Capture.
- Never print vendor names.
- **No MCP.** Agents use CLI/skills only.

Manifest ensure mirrors `local-model-runtime`: platform URL + sha256 when artifacts exist; unit tests use fixtures / temp dirs without network.

### 5.1 Desktop drive phases (product CLI, not 1:1 engine dump)

| Phase           | Goal                                        | `atmos desktop-use drive` (representative)                                                                                                                                  |
| --------------- | ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **0 (shipped)** | Install + capture + basic click/type        | `screenshot`, `click`, `type`, `verify`, `window-state`, `highlight`, `session-end`                                                                                         |
| **1**           | Full computer shell for agents              | `double-click`, `right-click`, `drag`, `scroll`, `hotkey`, `key`, `move`, `apps`, `launch`, `quit`, `clipboard get`, `clipboard set`, `screen`, `cursor`, `menu`, `ax-tree` |
| **2**           | Explicit extras (never default steal focus) | `front` (bring_to_front), `set-value`, `window-frame`, `zoom`, `verify-state`                                                                                               |
| **3**           | Page CDP — **not under Desktop Use**        | See **§5.2 Browser Use** (`atmos browser-use`)                                                                                                                              |

Defaults: `delivery_mode=background`; optional session + operation border chrome; foreground only when requested.

### 5.2 Browser Use (page CDP) — separate from Desktop Use

**Product split (locked):**

| Surface         | Object                       | CLI                 | Engine tools (external Chromium first)                                                                                                                                  |
| --------------- | ---------------------------- | ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Desktop Use** | OS windows, keys, AX, pixels | `atmos desktop-use` | `list_windows`, `click`, `type_text`, …                                                                                                                                 |
| **Browser Use** | Bound browser **tabs / DOM** | `atmos browser-use` | `browser_prepare`, `get_browser_state` (`semantic_v2`), `browser_click`, `browser_type`, `browser_navigate`, `browser_pointer`, `browser_dialog`, `browser_download`, … |

Rules:

1. **No MCP** on either surface.
2. Browser Use is **not** branded Desktop Use; no operation-border chrome coupling.
3. **Backend trait (crate `browser-use`):**
   - **`ExternalBackend`** — system Chromium via managed desktop-use engine socket/`call` (the shared **0.73.7** pin).
   - **`EmbeddedBackend`** — Atmos in-app browser via host control plane (APP-053).
4. Reuse model: page actions (prepare/state/click/type/navigate/pointer/dialog/download); **attach path** differs (external CDP vs Electron host). Do not force embedded tabs through “user Chrome prepare”.
5. Skill decision: page/DOM → Browser Use; window chrome / any App → Desktop Use.
6. **External prepare** defaults to an isolated, driver-owned profile and can launch Chrome without a PID. The managed host starts without the grant for an existing user profile.
7. **State** binds the supplied PID and window and returns a page snapshot. External snapshots default to `semantic_v2`.

```bash
# Launch isolated Chrome and find the window belonging to prepared_pid.
atmos browser-use prepare --backend external
atmos desktop-use drive verify
# Bind the window and read its active tab.
atmos browser-use state --backend external --pid <pid> --window-id <wid>
atmos browser-use state --backend external --target-id … --tab-id … --include-screenshot
atmos browser-use click --backend external --target-id … --tab-id … --ref …
atmos browser-use type --backend external --target-id … --tab-id … --ref … --text "…"
atmos browser-use navigate --backend external --target-id … --tab-id … --url https://…
atmos browser-use pointer --backend external --target-id … --tab-id … --action hover --ref …
atmos browser-use prepare --backend embedded
```

## 6. Settings UI

- New section id: `desktop-use` in `SettingsModalTab` + `SETTINGS_GROUPS` (system-integration).
- `DesktopUseSettingsSection`:
  - Status badge (capture / driver).
  - Ensure / Stop / Refresh for control engine.
  - **PermissionsPanel**: extract reusable body from `AppshotPermissionsWindow` (grant/refresh/status); embed here.
- Permission recovery CTAs from AppShot history/preview call **open Settings → desktop-use** (`activeSettingTab=desktop-use`) instead of `appshot_show_permissions_window` as primary.
- `appshot_show_permissions_window` / `/appshot-permissions` page: redirect to Settings Desktop Use or show the same panel with a note — not the preferred path.

## 7. Desktop Electron IPC (optional but useful)

```
desktop_use_status
desktop_use_driver_ensure
desktop_use_driver_stop
desktop_use_capture   # used by AppShot service
```

Desktop lifecycle IPC invokes the canonical local CLI with the package manifest after checking the minimum CLI version. The CLI handles an explicitly selected server for standalone remote lifecycle commands.

## 8. Security / TCC

- The installed control host owns AppShot capture and the physical double-Shift listener. The broker and engine must belong to the same process.
- Settings uses the running host's permission report and opens the system pane for the requested grant.
- Initial installation requires an explicit Settings or CLI action. Desktop can update an installed engine when its version differs from the package pin.

## 9. Rollout

| Slice | Deliverable                                                                  |
| ----- | ---------------------------------------------------------------------------- |
| S0    | Specs locked                                                                 |
| S1    | `crates/desktop-use` + unit tests (state, paths, capture parse, brand scrub) |
| S2    | CLI `atmos desktop-use`                                                      |
| S3    | Electron capture rewire                                                      |
| S4    | Settings + permissions reuse + primary path redirect                         |
| S5    | PR + CI                                                                      |

## 10. Testing strategy

- Pure Rust unit tests: state transitions, manifest parse, user-facing string filter (no vendor tokens), capture JSON schema, CLI clap structure.
- Electron/Bun: frontmost client unit tests with mocked spawn; Settings section presence tests if cheap.
- No gating on live TCC in CI.

## 11. Risks

| Risk                            | Mitigation                                                                  |
| ------------------------------- | --------------------------------------------------------------------------- |
| TCC identity for naked binaries | M1 capture via host-spawned Atmos tools; document helper identity follow-up |
| Engine download unavailable     | First-class not_installed / failed; capture still works                     |
| CLI spawn latency for AppShot   | Acceptable M1; can embed helper later                                       |

## Implementation delta · 2026-12-10

### Superseded design · driver 0.19.2

| Decision in the original design                                                                                                                              | Reason for the change                                                                                                                                                                                                                       |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The release manifest pinned `cua-driver-rs-v0.19.2`.                                                                                                         | Version 0.73.7 ships the window revision, batch and virtual-display tools used by the upgraded CLI.                                                                                                                                         |
| LaunchServices started the branded macOS application with `open -n -g -a … --args serve --socket …` to establish its TCC identity.                           | The new standalone host establishes its own process identity. Atmos checks the version and bundle ID on the live endpoint and loads the AppShot listener into the serving process.                                                          |
| Screenshot capture passed `--screenshot-out-file` and `screenshot_out_file`. The adapter read the file, a `screenshot_file_path`, or an image content block. | The adapter now also accepts the native `screenshot_png_b64` field and verifies the image before publishing it. The [0.19.2 wire fixtures](../../../crates/desktop-use/tests/fixtures/engine_0_19_2/) preserve the earlier response shapes. |

### Driver 0.73.7

The engine moved from 0.19.2 to 0.73.7. Desktop and the standalone CLI pin release archives for macOS arm64 and x86_64, Linux arm64 and x86_64, and Windows x86_64. Desktop requires Atmos CLI `2026.12.10` for this protocol. `driver ensure` checks the archive digest, stages the host branding and signature on macOS, and publishes the installed files and receipt together with rollback on failure.

`drive run-steps` carries ordered actions and reports the failed step and earlier results. `drive window-state --since` accepts a prior snapshot ID. Input commands accept `--ui-tree-revision` so a stale observation can be refused before input reaches a window. On macOS, `drive display create`, `list` and `remove` use the named drive session. Ending it reclaims its virtual displays.

See [the CLI reference](../../../skills/atmos-desktop-use/references/cli.md) for command arguments and [Coverage Status](TEST.md#coverage-status) for the native host, Chrome and cross-platform verification scope.
