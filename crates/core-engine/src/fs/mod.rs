//! File system operations for project browsing and validation.

use ignore::{gitignore::Gitignore, WalkBuilder};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{EngineError, Result};

/// File system entry representing a file or directory
#[derive(Debug, Clone, Serialize)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_ignored: bool,
    pub symlink_target: Option<String>,
    pub is_git_repo: bool,
}

/// File tree item for project file listing
#[derive(Debug, Clone, Serialize)]
pub struct FileTreeItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_ignored: bool,
    pub symlink_target: Option<String>,
    pub children: Option<Vec<FileTreeItem>>,
}

/// Sort directories first, then alphabetically by name (case-insensitive).
fn dir_first_alpha_sort(a: &FsEntry, b: &FsEntry) -> std::cmp::Ordering {
    match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    }
}

/// Sort FileTreeItems: directories first, then alphabetically by name (case-insensitive).
fn dir_first_alpha_sort_tree(a: &FileTreeItem, b: &FileTreeItem) -> std::cmp::Ordering {
    match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    }
}

/// File system engine for browsing and validating directories
pub struct FsEngine;

impl FsEngine {
    pub fn new() -> Self {
        Self
    }

    /// Get the user's home directory
    pub fn get_home_dir(&self) -> Result<PathBuf> {
        dirs::home_dir().ok_or_else(|| {
            EngineError::FileSystem("Unable to determine home directory".to_string())
        })
    }

    /// List directory contents
    ///
    /// # Arguments
    /// * `path` - The directory path to list
    /// * `dirs_only` - If true, only return directories
    /// * `show_hidden` - If true, include hidden files/directories
    pub fn list_dir(
        &self,
        path: &Path,
        dirs_only: bool,
        show_hidden: bool,
    ) -> Result<Vec<FsEntry>> {
        if !path.exists() {
            return Err(EngineError::FileSystem(format!(
                "Path does not exist: {}",
                path.display()
            )));
        }

        if !path.is_dir() {
            return Err(EngineError::FileSystem(format!(
                "Path is not a directory: {}",
                path.display()
            )));
        }

        let gitignores = self.load_gitignores(path);

        let mut entries = Vec::new();

        let read_dir = fs::read_dir(path).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to read directory {}: {}",
                path.display(),
                e
            ))
        })?;

        for entry in read_dir {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };

            let name = entry.file_name().to_string_lossy().to_string();

            if !show_hidden && name.starts_with('.') {
                continue;
            }

            let entry_path = entry.path();
            let is_dir = entry_path.is_dir();
            let file_type = entry.file_type().ok();
            let is_symlink = file_type.map(|ft| ft.is_symlink()).unwrap_or(false);

            let symlink_target = if is_symlink {
                fs::read_link(&entry_path)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };

            if dirs_only && !is_dir {
                continue;
            }

            let is_git_repo = if is_dir {
                entry_path.join(".git").exists()
            } else {
                false
            };

            let is_ignored = self.is_path_ignored(&gitignores, &entry_path, is_dir);

            entries.push(FsEntry {
                name,
                path: entry_path,
                is_dir,
                is_symlink,
                is_ignored,
                symlink_target,
                is_git_repo,
            });
        }

        entries.sort_by(dir_first_alpha_sort);

        Ok(entries)
    }

    /// Get the parent directory of a path
    pub fn get_parent(&self, path: &Path) -> Option<PathBuf> {
        path.parent().map(|p| p.to_path_buf())
    }

    /// Validate if a path is a valid Git repository
    pub fn validate_git_path(&self, path: &Path) -> GitValidationResult {
        if !path.exists() {
            return GitValidationResult {
                is_valid: false,
                is_git_repo: false,
                suggested_name: None,
                default_branch: None,
                error: Some("Path does not exist".to_string()),
            };
        }

        if !path.is_dir() {
            return GitValidationResult {
                is_valid: false,
                is_git_repo: false,
                suggested_name: None,
                default_branch: None,
                error: Some("Path is not a directory".to_string()),
            };
        }

        let is_git_repo = path.join(".git").exists();
        let suggested_name = path.file_name().map(|n| n.to_string_lossy().to_string());

        let default_branch = if is_git_repo {
            self.get_default_branch(path).ok()
        } else {
            None
        };

        GitValidationResult {
            is_valid: true,
            is_git_repo,
            suggested_name,
            default_branch,
            error: None,
        }
    }

    /// Get the default branch of a git repository
    fn get_default_branch(&self, path: &Path) -> Result<String> {
        let head_path = path.join(".git").join("HEAD");

        if !head_path.exists() {
            return Err(EngineError::FileSystem("Not a git repository".to_string()));
        }

        let content = fs::read_to_string(&head_path)
            .map_err(|e| EngineError::FileSystem(format!("Failed to read HEAD file: {}", e)))?;

        if let Some(branch) = content.strip_prefix("ref: refs/heads/") {
            Ok(branch.trim().to_string())
        } else {
            Ok(content.trim().to_string())
        }
    }

    /// Expand tilde (~) in path to home directory
    pub fn expand_path(&self, path: &str) -> Result<PathBuf> {
        if path == "~" {
            return self.get_home_dir();
        }

        if let Some(rest) = path.strip_prefix("~/") {
            let home = self.get_home_dir()?;
            return Ok(home.join(rest));
        }

        if let Some(rest) = path.strip_prefix('~') {
            let home = self.get_home_dir()?;
            return Ok(home.join(rest));
        }

        Ok(PathBuf::from(path))
    }

    /// Read file content
    pub fn read_file(&self, path: &Path) -> Result<(String, u64, bool)> {
        if !path.exists() {
            return Err(EngineError::FileSystem(format!(
                "File does not exist: {}",
                path.display()
            )));
        }

        if !path.is_file() {
            return Err(EngineError::FileSystem(format!(
                "Path is not a file: {}",
                path.display()
            )));
        }

        let metadata = fs::metadata(path)
            .map_err(|e| EngineError::FileSystem(format!("Failed to get file metadata: {}", e)))?;
        let symlink_metadata = fs::symlink_metadata(path).map_err(|e| {
            EngineError::FileSystem(format!("Failed to get symlink metadata: {}", e))
        })?;
        let is_symlink = symlink_metadata.file_type().is_symlink();

        match fs::read_to_string(path) {
            Ok(content) => Ok((content, metadata.len(), is_symlink)),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let bytes = fs::read(path).map_err(|e| {
                    EngineError::FileSystem(format!(
                        "Failed to read binary file {}: {}",
                        path.display(),
                        e
                    ))
                })?;
                use base64::Engine as _;
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok((
                    format!("data:application/octet-stream;base64,{}", encoded),
                    metadata.len(),
                    is_symlink,
                ))
            }
            Err(e) => Err(EngineError::FileSystem(format!(
                "Failed to read file {}: {}",
                path.display(),
                e
            ))),
        }
    }

    /// Write content to file
    pub fn write_file(&self, path: &Path, content: &str) -> Result<()> {
        self.write_bytes(path, content.as_bytes())
    }

    /// Write raw bytes to a file (creates parent directories if needed).
    pub fn write_bytes(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    EngineError::FileSystem(format!("Failed to create parent directory: {}", e))
                })?;
            }
        }

        fs::write(path, bytes).map_err(|e| {
            EngineError::FileSystem(format!("Failed to write file {}: {}", path.display(), e))
        })?;

        Ok(())
    }

    pub fn create_dir(&self, path: &Path) -> Result<()> {
        fs::create_dir_all(path).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to create directory {}: {}",
                path.display(),
                e
            ))
        })?;
        Ok(())
    }

    pub fn rename_path(&self, from: &Path, to: &Path) -> Result<()> {
        if let Some(parent) = to.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    EngineError::FileSystem(format!(
                        "Failed to create parent directory {}: {}",
                        parent.display(),
                        e
                    ))
                })?;
            }
        }

        fs::rename(from, to).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to rename {} to {}: {}",
                from.display(),
                to.display(),
                e
            ))
        })?;

        Ok(())
    }

    pub fn delete_path(&self, path: &Path) -> Result<()> {
        let metadata = fs::symlink_metadata(path).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to read metadata for {}: {}",
                path.display(),
                e
            ))
        })?;

        if metadata.is_dir() {
            fs::remove_dir_all(path).map_err(|e| {
                EngineError::FileSystem(format!(
                    "Failed to delete directory {}: {}",
                    path.display(),
                    e
                ))
            })?;
        } else {
            fs::remove_file(path).map_err(|e| {
                EngineError::FileSystem(format!("Failed to delete file {}: {}", path.display(), e))
            })?;
        }

        Ok(())
    }

    pub fn duplicate_path(&self, from: &Path, to: &Path) -> Result<()> {
        if from.is_dir() {
            self.copy_dir_recursive(from, to)?;
        } else {
            if let Some(parent) = to.parent() {
                if !parent.exists() {
                    fs::create_dir_all(parent).map_err(|e| {
                        EngineError::FileSystem(format!(
                            "Failed to create parent directory {}: {}",
                            parent.display(),
                            e
                        ))
                    })?;
                }
            }

            fs::copy(from, to).map_err(|e| {
                EngineError::FileSystem(format!(
                    "Failed to duplicate file {} to {}: {}",
                    from.display(),
                    to.display(),
                    e
                ))
            })?;
        }

        Ok(())
    }

    /// List project files recursively as a tree structure
    pub fn list_project_files(
        &self,
        root_path: &Path,
        show_hidden: bool,
    ) -> Result<Vec<FileTreeItem>> {
        if !root_path.exists() {
            return Err(EngineError::FileSystem(format!(
                "Path does not exist: {}",
                root_path.display()
            )));
        }

        if !root_path.is_dir() {
            return Err(EngineError::FileSystem(format!(
                "Path is not a directory: {}",
                root_path.display()
            )));
        }

        let mut gitignores = self.load_gitignores(root_path);

        self.build_file_tree(root_path, show_hidden, 0, &mut gitignores)
    }

    /// Build file tree recursively with depth limit
    fn build_file_tree(
        &self,
        dir_path: &Path,
        show_hidden: bool,
        depth: usize,
        gitignores: &mut Vec<Gitignore>,
    ) -> Result<Vec<FileTreeItem>> {
        const MAX_DEPTH: usize = 10;
        if depth >= MAX_DEPTH {
            return Ok(Vec::new());
        }

        let mut items = Vec::new();

        let read_dir = fs::read_dir(dir_path).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to read directory {}: {}",
                dir_path.display(),
                e
            ))
        })?;

        for entry in read_dir {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };

            let name = entry.file_name().to_string_lossy().to_string();

            if !show_hidden && name.starts_with('.') {
                continue;
            }

            let path = entry.path();
            let is_dir = path.is_dir();
            let file_type = entry.file_type().ok();
            let is_symlink = file_type.map(|ft| ft.is_symlink()).unwrap_or(false);

            let symlink_target = if is_symlink {
                fs::read_link(&path)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };

            let is_ignored = self.is_path_ignored(gitignores, &path, is_dir);

            let should_recurse = is_dir && !is_ignored;

            let children = if should_recurse {
                // A nested repository starts its own ignore scope.
                let mut nested_repo_gitignores = Vec::new();
                let child_gitignores = if path.join(".git").exists() {
                    &mut nested_repo_gitignores
                } else {
                    &mut *gitignores
                };
                let inherited_count = child_gitignores.len();
                child_gitignores.extend(Self::read_gitignore(&path));
                let children =
                    self.build_file_tree(&path, show_hidden, depth + 1, child_gitignores);
                child_gitignores.truncate(inherited_count);
                Some(children?)
            } else {
                None
            };

            items.push(FileTreeItem {
                name,
                path,
                is_dir,
                is_symlink,
                is_ignored,
                symlink_target,
                children,
            });
        }

        items.sort_by(dir_first_alpha_sort_tree);

        Ok(items)
    }

    fn read_gitignore(dir: &Path) -> Option<Gitignore> {
        let path = dir.join(".gitignore");
        if !path.is_file() {
            return None;
        }

        let (gitignore, _) = Gitignore::new(path);
        (!gitignore.is_empty()).then_some(gitignore)
    }

    /// Keep each matcher rooted at its own directory so anchored rules work.
    fn load_gitignores(&self, root_path: &Path) -> Vec<Gitignore> {
        let mut gitignores = Vec::new();
        for dir in root_path.ancestors() {
            gitignores.extend(Self::read_gitignore(dir));
            if dir.join(".git").exists() {
                break;
            }
        }
        gitignores.reverse();
        gitignores
    }

    fn is_path_ignored(&self, gitignores: &[Gitignore], path: &Path, is_dir: bool) -> bool {
        gitignores
            .iter()
            .rev()
            .map(|gitignore| gitignore.matched(path, is_dir))
            .find(|matched| !matched.is_none())
            .is_some_and(|matched| matched.is_ignore())
    }

    fn copy_dir_recursive(&self, from: &Path, to: &Path) -> Result<()> {
        fs::create_dir_all(to).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to create directory {}: {}",
                to.display(),
                e
            ))
        })?;

        for entry in fs::read_dir(from).map_err(|e| {
            EngineError::FileSystem(format!(
                "Failed to read directory {}: {}",
                from.display(),
                e
            ))
        })? {
            let entry = entry.map_err(|e| {
                EngineError::FileSystem(format!(
                    "Failed to read directory entry in {}: {}",
                    from.display(),
                    e
                ))
            })?;
            let source = entry.path();
            let target = to.join(entry.file_name());
            let metadata = fs::symlink_metadata(&source).map_err(|e| {
                EngineError::FileSystem(format!(
                    "Failed to read metadata for {}: {}",
                    source.display(),
                    e
                ))
            })?;

            if metadata.is_dir() {
                self.copy_dir_recursive(&source, &target)?;
            } else {
                fs::copy(&source, &target).map_err(|e| {
                    EngineError::FileSystem(format!(
                        "Failed to copy {} to {}: {}",
                        source.display(),
                        target.display(),
                        e
                    ))
                })?;
            }
        }

        Ok(())
    }

    /// Recursively search for directories by name pattern using the `ignore` crate
    pub fn search_dirs(
        &self,
        root_path: &Path,
        pattern: &str,
        max_results: usize,
        max_depth: usize,
    ) -> Result<Vec<FsEntry>> {
        if !root_path.exists() {
            return Err(EngineError::FileSystem(format!(
                "Path does not exist: {}",
                root_path.display()
            )));
        }

        if !root_path.is_dir() {
            return Err(EngineError::FileSystem(format!(
                "Path is not a directory: {}",
                root_path.display()
            )));
        }

        if pattern.is_empty() {
            return Ok(Vec::new());
        }

        let pattern_lower = pattern.to_lowercase();
        let mut results = Vec::new();

        let parallelism = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);

        let walker = WalkBuilder::new(root_path)
            .max_depth(Some(max_depth))
            .hidden(false)
            .git_ignore(false)
            .parents(false)
            .follow_links(false)
            .threads(parallelism)
            .build();

        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };

            let path = entry.path();
            let ft = entry.file_type();

            let Some(ft) = ft else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }

            if path == root_path {
                continue;
            }

            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();

            if name.starts_with('.') {
                continue;
            }

            if !name.to_lowercase().contains(&pattern_lower) {
                continue;
            }

            let is_symlink = ft.is_symlink();
            let symlink_target = if is_symlink {
                fs::read_link(path)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };

            let is_git_repo = path.join(".git").exists();

            results.push(FsEntry {
                name,
                path: path.to_path_buf(),
                is_dir: true,
                is_symlink,
                is_ignored: false,
                symlink_target,
                is_git_repo,
            });

            if results.len() >= max_results {
                break;
            }
        }

        // Sort: Git repos first, then alphabetically
        results.sort_by(|a, b| match (a.is_git_repo, b.is_git_repo) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });

        Ok(results)
    }
}

impl Default for FsEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of validating a git path
#[derive(Debug, Clone, Serialize)]
pub struct GitValidationResult {
    pub is_valid: bool,
    pub is_git_repo: bool,
    pub suggested_name: Option<String>,
    pub default_branch: Option<String>,
    pub error: Option<String>,
}

/// Strategy for compensating a path from a source location into a target
/// location (e.g. populating a freshly-created git worktree with files that
/// `git worktree add` skipped because they were `.gitignore`d).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompensateStrategy {
    /// Create a symlink at `target` pointing to `source` (absolute path).
    Symlink,
    /// Recursively copy the contents of `source` into `target`.
    Copy,
}

/// Materialize `source` at `target` using `strategy`.
///
/// Semantics (intentionally simple — caller is responsible for deciding
/// WHICH paths need compensating):
///
/// - If `source` does not exist → no-op.
/// - If `target` already exists (or is a symlink) → no-op (never overwrite).
/// - Otherwise create the parent directory if needed, then either symlink
///   `target` to the canonicalized `source` (Symlink) or recursively copy
///   the entire tree (Copy).
pub fn compensate_path(source: &Path, target: &Path, strategy: CompensateStrategy) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }
    if target.exists() || target.is_symlink() {
        return Ok(());
    }

    if let Some(parent) = target.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| {
                EngineError::FileSystem(format!("Create parent for {:?}: {}", target, e))
            })?;
        }
    }

    let canonical_source = fs::canonicalize(source)
        .map_err(|e| EngineError::FileSystem(format!("Canonicalize {:?}: {}", source, e)))?;

    match strategy {
        CompensateStrategy::Symlink => create_symlink(&canonical_source, target),
        CompensateStrategy::Copy => copy_recursive(&canonical_source, target),
    }
}

#[cfg(unix)]
fn create_symlink(source: &Path, target: &Path) -> Result<()> {
    std::os::unix::fs::symlink(source, target).map_err(|e| {
        EngineError::FileSystem(format!("Symlink {:?} -> {:?}: {}", target, source, e))
    })
}

#[cfg(windows)]
fn create_symlink(source: &Path, target: &Path) -> Result<()> {
    let result = if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, target)
    } else {
        std::os::windows::fs::symlink_file(source, target)
    };
    result.map_err(|e| {
        EngineError::FileSystem(format!(
            "Symlink {:?} -> {:?}: {} (Windows symlinks may require Developer Mode or admin privileges)",
            target, source, e
        ))
    })
}

fn copy_recursive(source: &Path, target: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|e| EngineError::FileSystem(format!("Stat {:?}: {}", source, e)))?;
    let file_type = metadata.file_type();

    if file_type.is_symlink() {
        copy_symlink(source, target)
    } else if file_type.is_dir() {
        fs::create_dir_all(target)
            .map_err(|e| EngineError::FileSystem(format!("Mkdir {:?}: {}", target, e)))?;
        for entry in fs::read_dir(source)
            .map_err(|e| EngineError::FileSystem(format!("Read {:?}: {}", source, e)))?
        {
            let entry = entry.map_err(|e| {
                EngineError::FileSystem(format!("Read entry in {:?}: {}", source, e))
            })?;
            let from = entry.path();
            let to = target.join(entry.file_name());
            copy_recursive(&from, &to)?;
        }
        Ok(())
    } else {
        fs::copy(source, target).map(|_| ()).map_err(|e| {
            EngineError::FileSystem(format!("Copy {:?} -> {:?}: {}", source, target, e))
        })
    }
}

#[cfg(unix)]
fn copy_symlink(source: &Path, target: &Path) -> Result<()> {
    let link_target = fs::read_link(source)
        .map_err(|e| EngineError::FileSystem(format!("Read symlink {:?}: {}", source, e)))?;
    std::os::unix::fs::symlink(&link_target, target).map_err(|e| {
        EngineError::FileSystem(format!("Symlink {:?} -> {:?}: {}", target, link_target, e))
    })
}

#[cfg(windows)]
fn copy_symlink(source: &Path, target: &Path) -> Result<()> {
    let link_target = fs::read_link(source)
        .map_err(|e| EngineError::FileSystem(format!("Read symlink {:?}: {}", source, e)))?;
    let resolved_target = if link_target.is_absolute() {
        link_target.clone()
    } else {
        source
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(&link_target)
    };
    let target_metadata = fs::metadata(&resolved_target).map_err(|e| {
        EngineError::FileSystem(format!(
            "Stat symlink target {:?} from {:?}: {}",
            resolved_target, source, e
        ))
    })?;
    let result = if target_metadata.is_dir() {
        std::os::windows::fs::symlink_dir(&link_target, target)
    } else {
        std::os::windows::fs::symlink_file(&link_target, target)
    };

    result.map_err(|e| {
        EngineError::FileSystem(format!(
            "Symlink {:?} -> {:?}: {} (Windows symlinks may require Developer Mode or admin privileges)",
            target, link_target, e
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn entry<'a>(entries: &'a [FileTreeItem], name: &str) -> &'a FileTreeItem {
        entries.iter().find(|entry| entry.name == name).unwrap()
    }

    #[test]
    fn list_project_files_prunes_ignored_directories_in_nested_repositories() {
        let root = tempdir().unwrap();
        let repo = root.path().join("app");
        for dir in [".git", "node_modules", "dist"] {
            fs::create_dir_all(repo.join(dir)).unwrap();
        }
        fs::write(root.path().join(".gitignore"), "*.ts\n").unwrap();
        fs::write(repo.join(".gitignore"), "node_modules/\n/dist/\n").unwrap();
        fs::write(repo.join("node_modules/dependency.js"), "").unwrap();
        fs::write(repo.join("dist/bundle.js"), "").unwrap();
        fs::write(repo.join("index.ts"), "").unwrap();

        let tree = FsEngine::new()
            .list_project_files(root.path(), false)
            .unwrap();
        let app = entry(&tree, "app").children.as_deref().unwrap();
        for name in ["node_modules", "dist"] {
            let dir = entry(app, name);
            assert!(dir.is_ignored);
            assert!(dir.children.is_none());
        }
        assert!(!entry(app, "index.ts").is_ignored);
    }

    #[test]
    fn ignore_rules_keep_directory_anchors_and_nested_exceptions() {
        let root = tempdir().unwrap();
        let src = root.path().join("src");
        fs::create_dir_all(src.join("build")).unwrap();
        fs::create_dir(root.path().join("build")).unwrap();
        fs::write(root.path().join(".gitignore"), "/build/\n*.class\n").unwrap();
        fs::write(src.join(".gitignore"), "!keep.class\n").unwrap();
        fs::write(src.join("keep.class"), "").unwrap();
        fs::write(src.join("generated.class"), "").unwrap();

        let engine = FsEngine::new();
        let tree = engine.list_project_files(root.path(), false).unwrap();
        assert!(entry(&tree, "build").is_ignored);
        let src_entries = entry(&tree, "src").children.as_deref().unwrap();
        assert!(!entry(src_entries, "build").is_ignored);
        assert!(!entry(src_entries, "keep.class").is_ignored);
        assert!(entry(src_entries, "generated.class").is_ignored);

        let listed = engine.list_dir(&src, false, false).unwrap();
        assert!(
            !listed
                .iter()
                .find(|entry| entry.name == "keep.class")
                .unwrap()
                .is_ignored
        );
    }
}
