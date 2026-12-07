# Brainstorm · APP-086 Changes across Git repositories

## Context

A project can be a directory of checkouts or a repository with submodules. Changes assumes a single repository at the project or workspace path. Users have to leave that context to inspect changes in a nested checkout.

## Goals

- Browse each Git working tree from the same Changes surface.
- Show the current branch without loading the full status of every repository.
- Make the import guidance accurate for directories that contain repositories.

## Options

### Select a repository in Changes

One selection gives the user a predictable repository for the list, history, and Git operations. A parent repository and its submodule retain their own views.

### Aggregate changes from every repository

A single list could surface all dirty checkouts. It would require per-row identity, aggregation rules for Git links, and a different model for commits. The requested selection workflow fits the first option.

## Decisions promoted

- Keep project and workspace paths as the discovery boundaries.
- Offer both the Changes landing cards and the sidebar settings menu.
- Treat scoped Changes selection separately from creating a worktree from a project.

## References

- [PRD](PRD.md)
- [Changes landing](../../../apps/web/src/app-shell/CenterExplorerLanding.tsx)
- [Existing Git orchestration](../../../apps/web/src/features/git/store/use-git-store.ts)
