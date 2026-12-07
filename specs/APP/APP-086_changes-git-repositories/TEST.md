# TEST · APP-086 Changes across Git repositories

## Test strategy

Use local, disposable Git fixtures for discovery and deterministic tests for selection and Diff identity. Use browser smoke for interaction and layout.

## Coverage and execution map

| Scenario | Requirement | Tool and fixture                                                                                    | Observable signal                                                                                                                |
| -------- | ----------- | --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| S1       | M1          | Rust discovery tests with ordinary directories, nested repositories, detached HEAD, and a submodule | Each Git working tree appears once, with its own branch or commit                                                                |
| S2       | M2, M3      | Browser or component check with 2, 4, and 5 repositories                                            | Two columns, exact overflow slot, keyboard selection, matching sidebar selection                                                 |
| S3       | M3, M4      | Bun tests for repository ordering, remembered selection, and scoped Diff paths                      | Parent and children resolve independently, including old paths                                                                   |
| S4       | M4          | Web smoke with two repositories and the same relative filename                                      | Diff and sidebars agree. A prior confirmation does not affect another checkout                                                   |
| S5       | M5          | Import smoke and verification of project validation                                                 | A plain parent with nested Git has a positive result. Only a completed empty check warns                                         |
| S6       | M1, M4      | Single-repository and plain-folder smoke                                                            | Existing repository loads. Plain folder sends no worktree operations                                                             |
| S7       | M1, M3      | Browser check in light and dark themes with a delayed discovery response                            | The landing and sidebar show skeletons. The selected repository checkmark aligns with View and moves when the selection changes. |

## Manual verification

1. Open Changes for a folder with five checkouts. Select a repository from More Git Repos and then switch it from sidebar settings. Check light and dark appearance and narrow-pane text truncation.
2. Open an unstaged Diff in A, switch to B, then return to the original Diff. Confirm the original file and repository indicators.
3. Import a folder with a submodule and a folder with no Git repository both from onboarding and the project dialog.

## Regression checklist

- An existing repository remains usable with one checkout.
- An existing Diff group path can be restored.
- Terminal and project-scoped Git actions keep their own paths.
- A disconnected or incomplete discovery does not appear to prove there are no repositories.

## Non-coverage

Workspace creation from a selected child, multi-repository commits, and mobile UI.

## Coverage Status

| Check                                                                                                                   | Result                                                                                                                                                                                                                               |
| ----------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `cargo test -p core-engine git:: -- --test-threads=1`                                                                   | 57 passed, including discovery, a real detached submodule with its own changes, the parent pointer change, a linked worktree, and directory symlinks                                                                                 |
| Bun tests for Changes, Git, Diff, editor paths, and project validation                                                  | 142 passed, including repository identity, remembered selection, legacy Diff paths, and import classification                                                                                                                        |
| `bun --filter @atmos/api-types test`                                                                                    | 26 passed, including the catalog and wire contract                                                                                                                                                                                   |
| Web and API-types typechecks, changed-file formatting and lint, and `cargo clippy -p core-engine -p api -- -D warnings` | Passed. Changed-file JS/TS lint reported existing warnings in unchanged code                                                                                                                                                         |
| Chromium with a local Next development build and controlled WebSocket responses                                         | Verified zero, one, four, and five repositories, light and dark themes, overflow cards, both selection entry points, repository-bound stage and Diff requests, returning to the original Diff, and the three project import messages |

The installed desktop app, a remote Computer, onboarding form interaction, and image Diff rendering were not exercised end to end.
