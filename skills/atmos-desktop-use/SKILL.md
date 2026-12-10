---
name: atmos-desktop-use
version: "2.0.0"
description: >
  Capture and control the local desktop through Atmos Desktop Use. Use it for
  window inspection, screenshots, clicks, typing, checked batches of actions,
  and session-owned virtual displays on macOS. Use Atmos Browser Use for page
  DOM operations and Device Preview for mobile devices.
---

# Atmos Desktop Use

`atmos desktop-use` returns one JSON envelope. Check `ok` and the exit status. For drive actions, read the engine payload at `.result.result`. On failure, inspect `.error.code`, `.error.message` and any `.error.details`. Start with `atmos desktop-use drive --help` to see the available actions.

## Start a task

1. Run `atmos desktop-use status`. Check `.result.driver.installed` and `.result.update_available`. `atmos desktop-use driver ensure` installs the pinned engine when requested.
2. On macOS, `atmos desktop-use doctor` reports the host's Accessibility and Screen Recording grants. The user can grant these in **Settings → Desktop Use**.
3. Run `atmos desktop-use drive verify` to list windows. Select the intended process and window and keep their IDs. Pick a unique session label for the task and use it on each drive call.

## Observe and act on a window

Use the full snapshot to select a control. Native and Electron app shells both support `window-state`. A heavy tree can be filtered with `--query`, `--max-elements` or `--max-depth`.

```bash
atmos desktop-use drive window-state --session "$task" --pid "$pid" --window-id "$wid"
# Read .result.result.elements, snapshot_id and ui_tree_revision.
atmos desktop-use drive click --session "$task" --pid "$pid" --window-id "$wid" \
  --element-token "$token" --ui-tree-revision "$revision"
atmos desktop-use drive window-state --session "$task" --pid "$pid" --window-id "$wid" \
  --since "$snapshot"
```

`--since` returns the changes for the same window and read options, or a full snapshot when the earlier view cannot be reused. A `stale_revision` refusal means the action did not run. Read the window again, resolve the intended control and use its new revision.

When the accessibility tree lacks the control, use `window-state --screenshot`. Coordinates taken from this image are window-local PNG pixels. Pass the same `--pid` and `--window-id` with `drive click`; on Retina displays logical points differ from PNG pixels. Use `--coord-space points` for absolute desktop coordinates from window bounds or accessibility. `drive screenshot --out /tmp/desktop.png` captures the desktop. A click on the primary desktop itself needs explicit `--delivery-mode foreground`.

Window input defaults to `background`. A background refusal or unchanged UI calls for another observation. Use foreground delivery only when the user has authorized changing focus.

## Run several checked actions

Use `run-steps` when the actions and their expected effects are known. A step can name a control by role and name or use an element token from a preceding read. `wait_for` runs before the action. `expect` checks its effect. A check can also be its own step.

```bash
atmos desktop-use drive run-steps --session "$task" --pid "$pid" --window-id "$wid" \
  --steps '[{"type_text":{"role":"textfield","name":"Title","text":"Quarterly report"}},
            {"click":{"role":"button","name":"Save"},"expect":{"text":"Saved"}}]' \
  --observe '{}'
```

The batch stops at its first failing step. Inspect the completed steps under `.error.details` before retrying. `--observe '{}'` reads the last target window once. Omit `--observe` when no final observation is needed.

## Use a virtual display on macOS

Choose a task-specific, nonempty session label. Move only a task window that the user intends the agent to operate.

```bash
atmos desktop-use drive display create --session "$task" --name "Report" --width 1440 --height 900
# Use x, y, width and height from .result.result.
atmos desktop-use drive window-frame --session "$task" --pid "$pid" --window-id "$wid" \
  --x "$x" --y "$y" --width "$width" --height "$height"
atmos desktop-use drive display list --session "$task"
atmos desktop-use drive session-end --session "$task"
```

Ending the session releases its displays and cursor. Use `display remove --session "$task" --display-id "$display_id"` to release one display earlier. Keep the same session for window reads and actions on that display.

See the [CLI reference](references/cli.md) for capture output, coordinate examples, visibility controls and engine paths.
