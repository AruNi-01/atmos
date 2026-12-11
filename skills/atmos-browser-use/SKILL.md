---
name: atmos-browser-use
version: "3.3.1"
description: >
  Control web pages via Browser Use (`atmos browser-use`), separate from Desktop Use.
  Prefer for Chrome/Chromium page DOM or Atmos in-app browser (embedded). Do not use for
  OS window chrome or non-browser apps (Slack/VS Code). No MCP. External path requires
  the managed Desktop Use engine for extension-free browser tools.
---

# Atmos Browser Use

**Page / tab control** — not Desktop Use. **No MCP.**
System browsers use the engine pinned by `atmos desktop-use status`. The embedded browser returns `embedded_dom_v1`.

`atmos browser-use` prints JSON by default. Check `ok` and the exit status. After a successful `state`, read the page from `.result.result` and the backend capabilities from `.result.capability_flags`.

Successful **`state`** uses one envelope: `elements[]`, `truncated`,
`total_candidates`, `capability_flags`, honest `snapshot_format`.
Other verbs (click / type / tabs) do **not** include `elements[]`.
`capability_flags` is a **capability table**, not a per-call event.
Branch only on flags, not on two backend tutorials.

## One loop

```bash
# Desktop — first command. No prepare.
# If a Browser is already open, this returns target_id AND elements.
# If none exists, Desktop creates the user's default surface then snapshots.
# When Atmos Desktop is open, omitted --backend defaults to embedded.
atmos browser-use state

# Act with refs from THIS snapshot only
atmos browser-use click --ref …
atmos browser-use type --ref … --text "…"
atmos browser-use navigate --url https://…

# After navigate, a user highlight, or any mutation — state again
atmos browser-use state
```

Highlighted nodes are the **first** `elements[]` (refs like `g1:u0`). Click them
like any other ref. Skip nodes with `visible: false`. Do not look for a side channel.

## Flags

Read `capability_flags` on the last success. These say what the backend _can_ do:

| Flag             | When true                                                    |
| ---------------- | ------------------------------------------------------------ |
| `tabs`           | `atmos browser-use tabs --action list\|open\|select\|close`  |
| `query`          | `state --query "Sign in"` to narrow a large page             |
| `continuation`   | `state --continuation <token>` (external `semantic_v2` only) |
| `upload`         | `upload --ref … --file …` (external only)                    |
| `press_key`      | `press-key --key Enter` (embedded only)                      |
| `ensure_surface` | empty Desktop `state` / `tabs open` _may_ create chrome      |

`snapshot_format` reports `embedded_dom_v1` for the in-app browser. External
snapshots default to `semantic_v2` and also accept `--snapshot-format dom_refs_v1`.

## Binding

After the first successful `state`, actions in the same binding scope may omit
`--target-id` and `--tab-id`. In-app `state` without an explicit target follows
the last-active tab, including a user highlight. External `state` reuses the
bound tab. To choose among multiple tabs, pass both `--target-id` and
`--tab-id`. Read a fresh snapshot before using its refs.

Atmos normally supplies a binding scope for the chat or terminal pane. When running independent tasks from a shell, choose a different `--binding-id` for each task and pass it on every browser command. A late reply from an earlier action preserves a newer binding. `end` clears the binding for its scope.

## External (system Chrome)

When Atmos Desktop is open, use `--backend external` on every system-browser
command, including actions, follow-up reads and `end`. Omitting it selects the
in-app browser.

When `state` requests setup, prepare an isolated browser once. Find its window
by `.result.result.prepared_pid`, then bind and read the page. If an upgrade cleared
the binding and that browser is still running, repeat the PID/window `state` step.

```bash
atmos desktop-use status
atmos browser-use prepare --backend external
atmos desktop-use drive verify
atmos browser-use state --backend external --pid <prepared_pid> --window-id <window_id>
atmos browser-use click --backend external --ref <ref>
atmos browser-use state --backend external
atmos browser-use end --backend external
```

Default prepare uses an isolated browser profile. The managed host requires this isolation for Chrome.
A semantic snapshot returns actionable `.result.result.elements[]`, a readable `.result.result.outline`, and `.result.result.content_refs[]`. An empty action list can be a valid page or query.

- To read one part of the page, take its `ref` from `.result.result.content_refs[]` and run `atmos browser-use state --backend external --scope-ref "$ref"`.
- To read the next page of the snapshot, take the token from `.result.result.snapshot.continuation` and run `atmos browser-use state --backend external --continuation "$token"`.

## Do not

- Call `prepare` first on Desktop embedded.
- Treat a bind-only list (no `elements`) as a finished page snapshot.
- Treat click/tabs JSON as a snapshot — it has no `elements`.
- Click `e0` after a failed lookup or a missing snapshot (`browser_ref_stale`).
- Pass `--surface`. Placement is the user's Settings → Browser default.
- Use Browser Use for window chrome / Slack / VS Code → `atmos-desktop-use`.

## Errors

| Code                                                                               | Meaning                                         |
| ---------------------------------------------------------------------------------- | ----------------------------------------------- |
| `embedded_browser_host_unavailable`                                                | Desktop host not running                        |
| `browser_ambiguous_target`                                                         | Several tabs; pass `--target-id` and `--tab-id` |
| `browser_ref_stale`                                                                | Re-`state`, then use a ref from that snapshot   |
| `browser_unsupported`                                                              | Flag is false for this backend                  |
| `control_engine_not_installed` / `control_engine_failed` / `browser_engine_failed` | Run `atmos desktop-use driver ensure`           |
