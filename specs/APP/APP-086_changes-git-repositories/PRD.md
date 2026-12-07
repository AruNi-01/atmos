# PRD · APP-086 Changes across Git repositories

## Context

Developers often import a parent directory that contains several checkouts. Others work in a repository whose submodules have independent file changes. Both need to inspect and act on a single repository from Changes without switching projects.

## Functional requirements

- **M1. Discovery.** List Git working trees at and below the current project or workspace directory. Include checked-out submodules and linked worktrees. Show skeletons in Changes and its sidebar while checking. Show distinct messages when checking fails or is incomplete and when a complete check finds no repositories.
- **M2. Landing.** Show a repository grid above the existing Changes content when at least two repositories exist. Align it to the content width. Use two columns, with directory name and branch as the two card lines. Display all repositories up to four. For five or more, display three cards and More Git Repos in the fourth slot. Its popover contains the remaining cards.
- **M3. Sidebar.** Put Git Repos above View in Changes settings. List every discovered repository and mark the selected one with the same right-aligned checkmark as View. Both entry points share the selection. Use relative paths to disambiguate names and show a short commit identifier for detached HEAD.
- **M4. Scope.** Remember the choice per Computer and project or workspace root. Prefer the remembered checkout, then the root repository, then the first repository by relative path. Current changes, history, comparisons, and operations use that repository. An already-open repository-specific Diff keeps its original repository. A parent repository shows submodule pointer changes, and the submodule shows its own file changes.
- **M5. Import.** Normal project import and first-run import both recognize child repositories. Report no Git repository only after checking the selected directory and its descendants. Preserve the selected directory as the project path.

## Scope boundaries

This feature covers Changes in web and desktop, including a remote Computer. Workspace creation, terminal working directories, project-level PR linkage, repository initialization, and mobile Changes UI belong to separate workflows.

## Acceptance

A directory with two repositories and a parent with a checked-out submodule both offer independent selection. A Git operation started for a displayed repository uses that repository even if another surface opens or a different selection is made.
