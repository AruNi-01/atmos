# TEST · APP-052：Desktop Use

## Test strategy

| Level                                         | Use for                                                                              |
| --------------------------------------------- | ------------------------------------------------------------------------------------ |
| Rust unit (`cargo test -p desktop-use`)       | State machine, paths, capture DTO, brand scrub, ensure dry paths                     |
| CLI (`cargo test -p atmos` / manual `--help`) | Command surface, status JSON, vendor-free help                                       |
| Bun unit (web/desktop-electron)               | Settings section wiring, permissions panel reuse, frontmost no direct shell tools    |
| Static grep                                   | No osascript/screencapture in production appshot capture path; no public cua strings |

## Coverage map

| PRD                          | Scenarios |
| ---------------------------- | --------- |
| M1–M4 naming                 | S1, S2    |
| M5–M8 Settings + permissions | S3, S4    |
| M9–M11 Capture migration     | S5, S6    |
| M12–M16 CLI                  | S7, S8    |
| M17–M18 lifecycle            | S9, S10   |

## Execution map

| ID  | Level        | Command / method                                                                                                                     | Status |
| --- | ------------ | ------------------------------------------------------------------------------------------------------------------------------------ | ------ |
| S1  | Static       | Check the four APP-052 files and the naming, MCP and APP-016 boundaries in the PRD.                                                  | passed |
| S2  | Rust         | `strings::tests::product_copy_is_vendor_free`, `doctor::tests::doctor_without_engine_is_vendor_free`, and the serialized CLI status. | passed |
| S3  | Bun          | `desktop-use-settings-section.test.ts` checks the section registration and permissions panel.                                        | passed |
| S4  | Bun          | The same suite checks both AppShot permissions links to Settings.                                                                    | passed |
| S5  | Static / Bun | Inspect `appshot/frontmost.ts` imports and calls, and run `desktop-use/host-capture.test.ts` for capture routing.                    | passed |
| S6  | Rust fixture | Round-trip a successful `CaptureResult` through serde JSON with app, window, PID, bounds, PNG path and warnings.                     | passed |
| S7  | CLI          | Run `desktop-use --help` and `desktop-use status` against a temporary, empty engine directory.                                       | passed |
| S8  | CLI          | Walk the Desktop Use help tree with `--help` and scan all 50 pages for vendor tokens.                                                | passed |
| S9  | CLI          | In the empty directory, set `ATMOS_DESKTOP_USE_SKIP_DOWNLOAD=1` and run `driver ensure`. It exits with a download-disabled error.    | passed |
| S10 | CLI          | Run a targeted `drive click` with the engine absent. The CLI returns `control_engine_not_installed` and the install command.         | passed |

## Scenarios

### S1 — Spec lock

Given APP-052 four files exist, when reviewed, then they define Desktop Use naming, Settings, capture migration, CLI, no MCP, no public cua, no APP-016 collision.

### S2 — Brand scrub

Given user-facing strings from the crate/CLI, when scanned, then none contain `cua`, `Cua`, or `trycua`.

### S3 — Settings section

Given Settings modal data, when listed, then `desktop-use` section exists with lifecycle + permissions panel composition.

### S4 — Permissions primary path

Given AppShot history/preview permission CTA, when invoked, then it opens Settings Desktop Use (not standalone permissions as primary).

### S5 — Capture migration

Given production appshot capture modules, when grepped, then they do not shell `osascript`/`screencapture` directly; they call Desktop Use client.

### S6 — Capture contract

Given capture success DTO, when serialized, then required fields (`ok`, app/window identity, warnings) are present.

### S7 — CLI help/status

Given built CLI, when `atmos desktop-use --help` and `status` run, then commands exist and status returns structured state offline.

### S8 — CLI brand

Given CLI help output, when grepped, then no vendor tokens.

### S9 — Ensure dry

Given temp data dir and no network artifact, when ensure runs (or dry path), then state is not_installed or failed with clear error — never silent success without binary.

### S10 — Drive without engine

Given not installed control engine, when `drive click` runs, then error code/message indicates ensure required (no panic, no vendor name).

## Acceptance criteria

- [x] Four spec files present and consistent
- [x] Settings Desktop Use section + reused permissions UI
- [x] AppShot capture routes through Desktop Use
- [x] `atmos desktop-use` status/driver/capture/drive surface
- [x] Unit tests green for pure paths
- PR checks and review state are tracked in [PR #393](https://github.com/AruNi-01/atmos/pull/393).

## Non-coverage

- Live dual-shift capture under CI TCC
- Network download in the offline CI fixture
- Remote Computer GUI drive

## Coverage Status

### Driver 0.73.7 · 2026-12-10

| Check                                              | Method and result                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rust and CLI regression                            | `cargo test --locked -p desktop-use -p browser-use -p atmos` passed, including fixture downloads, publication rollback, refusal details and session-scoped CLI calls.                                                                                                                                                                                                                                                                                                                                                                           |
| Desktop, AppShot and Settings                      | Bun suites under `apps/desktop-electron/src/{appshot,desktop-use}`, `apps/desktop-electron/scripts/prepare-package.test.ts` and the web Desktop Use settings and readiness suites passed. The packaged Electron client used the release manifest and canonical CLI even with a different API URL in its environment.                                                                                                                                                                                                                            |
| Release archives                                   | All five manifest digests matched the official release metadata. A fresh macOS arm64 `driver ensure` downloaded and verified the archive. Strict codesign verification passed. The live host reported the pinned version and bundle ID, and its PID owned the AppShot broker socket.                                                                                                                                                                                                                                                            |
| Native window control                              | On macOS 26.1 arm64, the product CLI drove two AppKit fixture windows through the upstream embedded test host with grants. Checked successful and interrupted batches, per-step window targeting, unchanged and changed incremental snapshots, and a stale revision that left the click counter unchanged. PID-targeted typing reached the fixture while the foreground application stayed active. Four independent samples confirmed that the physical pointer and foreground PID stayed unchanged during background session-pointer movement. |
| Virtual displays                                   | Created a 900 × 700 display, placed a fixture window on it and verified its WindowServer frame and a 541 × 481 window PNG. On the branded host, a 1-pixel-wide create returned the native size error and preserved the existing display. A peer session listed no displays. Explicit removal and session end reclaimed the owner’s displays.                                                                                                                                                                                                    |
| External Chrome                                    | Started an isolated Chrome profile, bound its window and active tab, navigated to a local fixture, clicked a semantic ref and received an empty query result. Session end terminated the browser.                                                                                                                                                                                                                                                                                                                                               |
| Fresh branded host, physical double-Shift capture  | `not_run`. The host reported missing Screen Recording and Accessibility grants. The permissioned window tests used the upstream embedded host.                                                                                                                                                                                                                                                                                                                                                                                                  |
| Native execution on macOS Intel, Linux and Windows | `not_run` for the released binaries in this smoke run. Archive and manifest coverage is recorded above.                                                                                                                                                                                                                                                                                                                                                                                                                                         |
