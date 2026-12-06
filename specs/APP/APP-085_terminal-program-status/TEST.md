# Terminal program status checks

## Regression coverage

- Parse fragmented OSC with BEL and ST, wrapped tmux reports, clear/reset, malformed and oversized records. Isolate child reports and inherit app identity according to the protocol.
- Negotiate before DA1 for programs that probe. Exercise real tmux foreground process discovery, resize and job control.
- Track hidden panes and continue observing when the last UI client disconnects. Distinguish a closed client link from destruction of the underlying pane. Keep the topic across reattach, recover a lost observer, and clear stale ownership when an index is reused.
- Keep a single Agent status entry for overlapping hook and protocol events. Keep pending hook approvals actionable and distinguish permission, question and auth.
- Preserve a user label and OSC 0/2 topic. Use the selected pane for both the tab icon and its state.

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
