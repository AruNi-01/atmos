# Terminal program status checks

## Test strategy

Run the deterministic parser, ownership and hook tests from the repository root. Run the Web and mobile presentation checks against saved wire payloads. Use local Atmos with a real tmux server and installed CLIs for native prompts and client disconnects.

## Coverage and execution map

The command column is relative to the repository root. The manual row follows the steps below.

| Scenario | PRD behavior                               | Fixture and action                                                                                   | Command or method                                                                                                                                                                                                                                          | Observable result                                                                                                                     |
| -------- | ------------------------------------------ | ---------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| T1       | Negotiate and parse OSC 7501               | Feed fragmented reports, nested programs, malformed fields and queries                               | `cargo test -p core-engine --lib program_status` and `cargo test -p core-service --lib program_status`                                                                                                                                                     | Recognized queries receive a reply, a child can report a distinct state, and invalid records do not corrupt the next record.          |
| T2       | Restore the correct pane                   | Create an isolated tmux server, attach to two windows, then hide or destroy one                      | `cargo test -p core-service --lib one_observer_tracks_hidden_panes_and_actual_close_on_an_isolated_socket` and `cargo test -p core-service --lib title_hub`                                                                                                | The hidden pane keeps updating, reconnect restores its latest topic and status, and destruction retires its metadata.                 |
| T3       | Preserve fallback hooks and real decisions | Send overlapping protocol, hook, child, approval and completion events                               | `cargo test -p core-service --lib agent_hooks`, `cargo test -p core-engine --lib agent_hooks` and `bun test ./crates/core-engine/src/agent_hooks/kilo-session-hooks.test.js`                                                                               | Pending hooks stay actionable. Child completion does not finish the lead turn. Legacy lifecycle hooks keep reporting their outcomes.  |
| T4       | Recognize the native Cursor shell menu     | Compare styled menus, secondary editors and ordinary output with a pending shell call                | `cargo test -p core-engine --lib cursor_approval` and `cargo test -p core-service --lib native_frame_is_bound_to_one_pending_shell_call_and_never_opens_a_reply`                                                                                           | The matching pane waits for a native decision. Text alone cannot create an approval. Ended calls cannot update the pane.              |
| T5       | Present workspace and pane states on Web   | Restore a terminal snapshot, choose a split pane, and combine its aliases, titles and approval state | `bun test ./apps/web/src/features/terminal/lib/__tests__/terminal-server-title.test.ts ./apps/web/src/features/terminal/lib/__tests__/terminal-center-tab-presentation.test.ts ./apps/web/src/features/agent/lib/__tests__/workspace-agent-status.test.ts` | The selected pane supplies the icon and status. User titles and OSC topics survive replay.                                            |
| T6       | Present terminal and inbox state on mobile | Revisit a pane and reconnect while permission pages and live answers are in flight                   | `cd apps/mobile && bun test ./src/features/terminal ./src/features/sessions/session-inbox.test.ts`                                                                                                                                                         | The pane restores its title, agent and current approval. An answered request or another pane’s reply leaves its current state intact. |
| T7       | Distinguish live CLI lifecycles            | Manually launch a CLI from an Atmos shell and detach the UI during a real tool request               | Local Web UI smoke steps below                                                                                                                                                                                                                             | Verify the icon, title, working, pending and completed states before and after reconnect.                                             |

## Acceptance and exploratory checks

1. Start a local Atmos API and Web UI, open a tmux workspace, split its terminal tab, and give the tab a custom title.
2. Launch a reporting CLI manually. Ask it to run a command requiring approval that creates a marker in a temporary directory. Observe the brand and status first while working and then while the real approval is open.
3. Switch the selected pane and verify the tab follows its icon and state while preserving the custom title. Detach every UI client with the CLI still pending. Open a fresh client and check the same pane and native dialog.
4. Approve in the CLI while detached. Reconnect and verify the marker and completed status. Repeat with a new marker and cancel. The cancelled command must leave its marker absent. A CLI may then complete its response.
5. For Cursor, display the same menu words as ordinary command output and as an assistant reply. Verify that the pane stays in its hook-reported state and that no actionable Atmos permission appears. Record the installed CLI version and the exact lifecycle steps it supports.

## Real UI verification

On 2026-12-05, the Atmos web UI connected over loopback to a separate local API and tmux 3.6a. Three real CLIs were launched manually from shells in the same workspace. Each CLI requested approval for a local marker file and produced its own status reports.

| Program                    | Visible pane title | Verified status sequence                               |
| -------------------------- | ------------------ | ------------------------------------------------------ |
| Claude Code 2.1.337        | OSC-Claude         | Idle → Working → Waiting for approval → Working → Done |
| Codex CLI 0.174.0-alpha.17 | Codex              | Idle → Working → Waiting for approval → Working → Done |
| Pi 1.5.2                   | OSC-Pi             | Idle → Working → Waiting for approval → Working → Done |

All three pane headers displayed their corresponding loaded brand image. With Codex working and Pi waiting for approval, switching the active pane changed the tab's icon and status together and preserved the user label `Review queue`.

The browser navigated away while all three agents were waiting. After their UI tmux clients detached, only the host's read-only observer remained. On return, all three panes restored their approval state, branded icons and titles. The browser disconnected again, all three commands were approved directly in their live panes and each CLI produced its reply. The host observed all three completions while detached. A fresh page restored all three Done indicators.

Claude ran with terminal titles enabled for that invocation. A separate run with terminal titles disabled produced no program status and the existing command detector still rendered its Claude Code icon. Codex used its read-only sandbox and on-request approval with hooks disabled. Pi used an extension that asks its native confirmation dialog before permitting the marker command. It did not emit any terminal sequences.

This exercise covers client disconnect/reconnect while the host runtime stays up. After host process restart, a fresh report establishes occupancy. Mobile and remote Relay sessions were not exercised with a live device.

A separate registry check sent two fixture reports with the same question state and OSC 2 topic. The Goose pane retained its native title and loaded the shipped Goose icon. The Agent list offered Goose as a filter and grouped it under Attention. The Cargo pane showed its input state and was absent from the Agent list.

## Coverage status

| Scenarios | Status                   | Verification evidence and limits                                                                                                                                                                                            |
| --------- | ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| T1–T4     | Passed on the local host | The parser, isolated tmux, hook and styled Cursor checks run with the commands above. The CLI and tmux versions and observed transitions are recorded in [the verification log](PROGRESS.md).                               |
| T5–T6     | Focused tests passed     | T5 passed 63 tests and T6 passed 73. Native iOS layout and a remote Relay connection still need a device run.                                                                                                               |
| T7        | Partial                  | The local smoke covered startup and client reconnect for 16 CLIs. Factory Droid, Warp, Cline and Command Code needed login, and Amp needed an upgrade. Their work, permission and completion transitions remain unverified. |

The host snapshot regression in `cargo test --locked -p core-service --lib session_agent` also passed all 16 tests. It covers a hook session whose ID differs from its pane and distinguishes a live approval from a retained inbox reminder.

The previous PR baseline (`f0772f351`) passed the Linux mobile unit job. The initial local single-process run had 18 subprocess failures. A clean-tree retry passed 824 tests. Running files in isolation from `apps/mobile` with `rg --files --null ./ -g '*.test.ts' -g '*.test.tsx' -g '*.test.js' -g '*.test.mjs' | xargs -0 bun test --isolate` passed 838. Full mobile typechecking with `bun --filter @atmos/mobile typecheck` reported the same six diagnostics on the base and PR. The scoped tests and the full typecheck cover different checks.
