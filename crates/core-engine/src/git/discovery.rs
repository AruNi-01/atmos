use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use serde::Serialize;

use super::{run_git, GitEngine};
use crate::error::{EngineError, Result};

const DISCOVERY_BUDGET: Duration = Duration::from_secs(10);

#[derive(Serialize)]
pub struct DiscoveredGitRepository {
    pub path: String,
    pub relative_path: String,
    pub name: String,
    pub branch: Option<String>,
    pub detached_head: Option<String>,
}

#[derive(Serialize)]
pub struct GitRepositoryDiscovery {
    pub repositories: Vec<DiscoveredGitRepository>,
    pub complete: bool,
}

impl GitEngine {
    pub fn discover_repositories(
        &self,
        root: &Path,
        first_match_only: bool,
    ) -> Result<GitRepositoryDiscovery> {
        let root = root.canonicalize().map_err(|err| {
            EngineError::FileSystem(format!("Cannot open directory {}: {err}", root.display()))
        })?;
        if !root.is_dir() {
            return Err(EngineError::FileSystem(format!(
                "Path is not a directory: {}",
                root.display()
            )));
        }

        let started = Instant::now();
        let mut complete = true;
        let mut repositories = Vec::new();
        let walk = WalkBuilder::new(&root)
            .standard_filters(false)
            .follow_links(false)
            .filter_entry(|entry| {
                entry.depth() == 0
                    || (entry.file_name() != ".git"
                        && entry.file_type().is_some_and(|kind| kind.is_dir()))
            })
            .build();

        for entry in walk {
            if started.elapsed() >= DISCOVERY_BUDGET {
                complete = false;
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            let path = entry.path();
            match fs::symlink_metadata(path.join(".git")) {
                Ok(metadata) if metadata.is_dir() || metadata.is_file() => {}
                Ok(_) => continue,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    complete = false;
                    continue;
                }
            }

            let Ok(top_level) = run_git(path, &["rev-parse", "--show-toplevel"]) else {
                complete = false;
                continue;
            };
            if Path::new(top_level.trim_end_matches(['\n', '\r']))
                .canonicalize()
                .as_deref()
                .ok()
                != Some(path)
            {
                continue;
            }

            let relative_path = path.strip_prefix(&root).unwrap_or(path);
            let branch = (!first_match_only)
                .then(|| read_ref(path, &["symbolic-ref", "--quiet", "--short", "HEAD"]))
                .flatten();
            let detached_head = (!first_match_only && branch.is_none())
                .then(|| read_ref(path, &["rev-parse", "--short", "HEAD"]))
                .flatten();
            repositories.push(DiscoveredGitRepository {
                path: path.to_string_lossy().into_owned(),
                relative_path: relative_path.to_string_lossy().into_owned(),
                name: entry.file_name().to_string_lossy().into_owned(),
                branch,
                detached_head,
            });
            if first_match_only {
                break;
            }
        }
        repositories.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(GitRepositoryDiscovery {
            repositories,
            complete,
        })
    }
}

fn read_ref(path: &Path, args: &[&str]) -> Option<String> {
    run_git(path, args)
        .ok()
        .map(|value| value.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use tempfile::tempdir;

    use super::GitEngine;

    fn git(path: &Path, args: &[&str]) {
        let result = Command::new("git")
            .current_dir(path)
            .args([
                "-c",
                "user.name=Discovery",
                "-c",
                "user.email=discovery@example.com",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn init(path: &Path, branch: &str) {
        std::fs::create_dir_all(path).unwrap();
        git(path, &["init", "--initial-branch", branch]);
        git(path, &["commit", "--allow-empty", "-m", "Initial"]);
    }

    #[test]
    fn plain_folder_lists_independent_checkouts_and_can_probe_for_import() {
        let root = tempdir().unwrap();
        let engine = GitEngine::new();
        let empty = engine.discover_repositories(root.path(), false).unwrap();
        assert!(empty.complete && empty.repositories.is_empty());

        init(&root.path().join("area/repo"), "feature");
        init(&root.path().join("second"), "topic");
        let scan = engine.discover_repositories(root.path(), false).unwrap();
        assert!(scan.complete);
        assert_eq!(scan.repositories.len(), 2);
        assert_eq!(scan.repositories[0].name, "repo");
        assert_eq!(scan.repositories[0].branch.as_deref(), Some("feature"));
        assert_eq!(scan.repositories[1].relative_path, "second");

        let probe = engine.discover_repositories(root.path(), true).unwrap();
        assert_eq!(probe.repositories.len(), 1);
    }

    #[test]
    fn includes_root_submodule_and_linked_worktree() {
        let fixture = tempdir().unwrap();
        let source = fixture.path().join("source");
        init(&source, "main");
        let root = fixture.path().join("root");
        init(&root, "main");
        git(
            &root,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.to_str().unwrap(),
                "dependency",
            ],
        );
        git(&root.join("dependency"), &["checkout", "--detach"]);
        git(&root, &["commit", "-m", "Add dependency"]);
        git(&root, &["worktree", "add", "-b", "test", "workspace"]);

        let engine = GitEngine::new();
        let scan = engine.discover_repositories(&root, false).unwrap();
        assert!(scan.complete);
        assert_eq!(scan.repositories.len(), 3);
        assert_eq!(scan.repositories[0].relative_path, "");
        assert_eq!(scan.repositories[1].relative_path, "dependency");
        assert!(scan.repositories[1].branch.is_none());
        assert!(scan.repositories[1].detached_head.is_some());
        assert_eq!(scan.repositories[2].branch.as_deref(), Some("test"));

        let dependency = root.join("dependency");
        std::fs::write(dependency.join("README.md"), "Submodule change\n").unwrap();
        let child_changes = engine.get_changed_files(&dependency, None, false).unwrap();
        assert_eq!(child_changes.untracked_files[0].path, "README.md");
        git(&dependency, &["add", "README.md"]);
        git(&dependency, &["commit", "-m", "Change dependency"]);
        let parent_changes = engine.get_changed_files(&root, None, false).unwrap();
        assert_eq!(parent_changes.unstaged_files[0].path, "dependency");
    }

    #[cfg(unix)]
    #[test]
    fn directory_symlinks_do_not_add_repositories_outside_the_scan_root() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let outside = fixture.path().join("outside");
        init(&outside, "main");
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        let scan = GitEngine::new()
            .discover_repositories(&root, false)
            .unwrap();
        assert!(scan.complete && scan.repositories.is_empty());
    }
}
