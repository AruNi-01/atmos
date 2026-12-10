# Desktop Use CLI reference

After argument parsing, commands print JSON by default. Successful results are under `.result`. A drive result contains `action` and an inner `.result` for the driver response. Execution failures exit nonzero with a machine-readable `.error.code`. Clap prints help to stdout for `--help` and usage errors to stderr for invalid arguments.

## Status, installation and capture

```bash
atmos desktop-use status
atmos desktop-use doctor
atmos desktop-use driver ensure
atmos desktop-use driver status
atmos desktop-use driver check
atmos desktop-use driver restart
atmos desktop-use driver stop
atmos desktop-use driver uninstall
atmos desktop-use driver grant-permissions --target screen_recording
atmos desktop-use capture --out /tmp/frontmost.png
atmos desktop-use drive screenshot --out /tmp/desktop.png
```

`status` includes the engine phase, recorded installation version, package pin, update availability and host path. `driver ensure --force` reinstalls the package. macOS supports `accessibility`, `screen_recording` and `all` as permission targets. `capture` returns the frontmost window identity and image. `--base64` requests embedded image bytes even when `--out` is supplied.

## Window and desktop actions

| Action                          | Command and input                                                                                                                                   |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| List windows                    | `drive verify`                                                                                                                                      |
| Snapshot a window               | `drive window-state --pid PID --window-id ID` plus optional `--screenshot`, `--query`, `--max-elements`, `--max-depth`, `--since SNAPSHOT`          |
| Act on an accessibility element | `drive click`, `double-click`, `right-click`, `type --text TEXT` or `set-value --text VALUE` with `--element-token TOKEN`                           |
| Click a window image            | `drive click --pid PID --window-id ID --x X --y Y` using pixels from that window’s screenshot                                                       |
| Click the primary desktop       | `drive click --x X --y Y --delivery-mode foreground` using pixels from a desktop screenshot                                                         |
| Use absolute logical points     | `--coord-space points` with click, type, move or scroll                                                                                             |
| Keyboard, drag and scroll       | `drive hotkey --keys cmd,c`, `key --key Return`, `drag --from-x X --from-y Y --to-x X --to-y Y`, or `scroll --direction down`, with a window target |
| Window manipulation             | `drive window-frame --pid PID --window-id ID --x X --y Y --width W --height H`, `zoom` or `front`                                                   |
| Other desktop commands          | `drive apps`, `launch`, `quit`, `menu`, `clipboard`, `screen`, `cursor`, `move`, `ax-tree` and `verify-state`                                       |

Use `atmos desktop-use drive <command> --help` for the full argument list. `--session LABEL` on any drive command selects the session. `click`, `double-click`, `right-click`, `type`, `set-value`, `drag`, `scroll`, `hotkey` and `key` accept `--ui-tree-revision N`. Take the revision and element token from a recent snapshot of the intended window. Background typing, keys, hotkeys and scrolling without coordinates can target the current control in a process with `--pid PID`. For background pixel input, select an exact window.

A full window read includes `elements` and `atmos_surface`, which summarizes accessibility coverage. Use tokens for accessible controls. For visually drawn content in a sparse or empty tree, inspect an exact-window screenshot. Incremental reads can return just changes. Keep the same query and bounds across related reads and preserve the new `snapshot_id`.

## Batches and displays

`drive run-steps --steps JSON` runs up to 64 ordered step objects. Supply a default window with `--pid PID --window-id ID`. Name individual controls with `role` and `name` inside the action. Steps may contain `wait_for` or `expect`. Add `--observe '{}'` to read the last target window once, or pass observation options such as `--observe '{"include_screenshot":true}'`. Read `.error.details.steps` after a failure to distinguish completed effects from remaining work.

On macOS, `drive display create --session LABEL [--name NAME] [--width W] [--height H]` returns `display_id`, `x`, `y`, `width` and `height`. Use the bounds with `drive window-frame` for a target window. The display renders at 1:1 scale. `drive display list --session LABEL` lists the session’s displays. `drive display remove --session LABEL --display-id ID` releases one. `drive session-end --session LABEL` releases the session’s displays.

## Cursor and border

Use `--agent-name NAME --status TEXT` to label the operation border after the driver accepts an action. The driver controls its session pointer during dispatch. With no window, background `drive move --x X --y Y` moves the session pointer in logical screen points. Pass `--delivery-mode foreground` to move the system pointer on the desktop. `drive highlight --mode clear` clears the operation border. `prefs get`, `prefs set --operation-border false` and `prefs set --highlight-idle-ms 8000` control the border and its idle timeout. Window highlights follow the target’s z-order.

## Paths and offline installation

The default data directory is `~/.atmos/data/desktop-use/`. `bin/atmos-desktop-control` is the managed engine. On macOS the permission owner is `host/Atmos Desktop Use.app`. `installed.json` records the installed engine version.

`ATMOS_DESKTOP_USE_ENGINE_ARCHIVE` supplies a local archive whose checksum must match the pin. `ATMOS_DESKTOP_USE_SKIP_DOWNLOAD=1` disables network installation.
