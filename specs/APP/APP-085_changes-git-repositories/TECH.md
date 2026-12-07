# TECH · APP-085 Changes across Git repositories

## Discovery and import

Add Git engine discovery over filesystem directories. Check the root and descend through working trees without following directory symlinks or entering Git metadata. Accept valid worktree markers and verify the Git top level equals the candidate. Read the symbolic HEAD or a short detached HEAD. Keep discovery off the WebSocket event loop and expose an incomplete result for traversal errors or a scan that reaches its 10-second traversal budget. The import probe can finish on the first match and does not need branch details for a child.

Add the typed `git_discover_repositories` WebSocket action with a root path input and repository summaries plus completeness in the response. A summary contains the absolute path, relative path, directory name, branch, and detached HEAD. Keep the shared `fs_validate_git_path` behavior and add optional nested-discovery fields to the project validation response for mixed-version clients. When discovery fails, a successful status read can still make the original repository available. An older project-validation response without scan completeness yields an incomplete scan message.

## Selection and operations

Changes owns a Computer-scoped query and a selection scoped by Computer, host context, and root. Cache discovery independently of active-repository status. Frame consumers derive their location from the selected repository. Root-scoped consumers such as review, Canvas, Files, and toolbar commit entry points keep their own identity. Avoid sending worktree queries for absent selections.

Bind the explicit repository path to the Changes operation callbacks. Guard confirmation and draft state across switches. Put repository identity into newly opened Changes Diff group paths, with a compatible parser for legacy paths. Bind each commit comparison to the selected ref. An optional stream ID ties generated commit-message chunks to their originating request. The conflict resolver also carries an explicit repository in its editor path. An open repository-specific Diff keeps the sidebar on that repository while displayed. A repository switch from a Diff returns to the Changes landing. History opened from Changes uses the selected repository and resets its old selection.

## Rollout plan

1. Add discovery in `crates/core-engine/src/git`, WebSocket wiring in `apps/api/src/api/ws`, and update the action catalog, contract, and DTOs in `packages/api-types`. Verify with targeted Rust checks and the API-types tests.
2. Wire repository selection into `workspace-center-frame.tsx`, `CenterExplorerLanding.tsx`, `ChangesPanel.tsx`, and `ChangesToolbar.tsx`. Scope Git operations and Diff group identity. Update both web import flows and both locales. Verify with targeted Bun tests, web typecheck, and changed-file lint.
3. Exercise discovery, import, switching, and regression scenarios in [TEST](TEST.md).
