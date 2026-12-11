//! Sync bundled or source-controlled system skills to `~/.atmos/skills/.system/`.
//! 1. In desktop release mode, read from the bundled `ATMOS_SYSTEM_SKILLS_DIR` resource.
//! 2. In source development mode, read from the workspace `skills/` directory.
//! 3. If both are unavailable, fetch skill files from `raw.githubusercontent.com`.
//! 4. Missing skills are warned and skipped; startup must stay non-fatal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::Deserialize;
use tracing::{info, warn};

const BUNDLED_SYSTEM_SKILLS_DIR_ENV: &str = "ATMOS_SYSTEM_SKILLS_DIR";
const RAW_GITHUB_OWNER_ENV: &str = "ATMOS_SYSTEM_SKILLS_GITHUB_OWNER";
const RAW_GITHUB_REPO_ENV: &str = "ATMOS_SYSTEM_SKILLS_GITHUB_REPO";
const RAW_GITHUB_REF_ENV: &str = "ATMOS_SYSTEM_SKILLS_GITHUB_REF";
const DEFAULT_RAW_GITHUB_OWNER: &str = "AruNi-01";
const DEFAULT_RAW_GITHUB_REPO: &str = "atmos";
const DEFAULT_RAW_GITHUB_REF: &str = "main";
const RAW_MANIFEST_REPO_PATH: &str = "skills/system-skills-manifest.json";

static RAW_MANIFEST_CACHE: OnceLock<Result<RawSystemSkillsManifest, String>> = OnceLock::new();

/// All system skills that should be synced to ~/.atmos/skills/.system/ on startup.
const ALL_SYSTEM_SKILL_NAMES: &[&str] = &[
    // Wiki skills
    "project-wiki",
    "project-wiki-update",
    "project-wiki-specify",
    // Code review skills
    "fullstack-reviewer",
    "code-review-expert",
    "typescript-react-reviewer",
    // Git skills
    "git-commit",
    // Review workflow skills
    "atmos-review-fix",
    // Canvas terminal-agent integration (APP-015)
    "atmos-canvas-agent",
    // Prototype Design live board (APP-062)
    "atmos-pt-design-agent",
    "atmos-md-live-agent",
    // Desktop capture / drive (APP-052)
    "atmos-desktop-use",
    "atmos-browser-use",
    // Device Preview phone control (APP-071)
    "atmos-device-preview",
    "atmos-automation",
    // Agent Bridge bus (APP-084)
    "atmos-agent-bridge",
];

#[derive(Clone, Debug, Deserialize)]
struct RawSystemSkillsManifest {
    files: HashMap<String, Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct SystemSkillSyncReport {
    pub versions: HashMap<String, String>,
    pub missing_skills: Vec<String>,
}

/// Recursively copy directory. Symlinks are preserved with their target path unchanged;
/// since project-wiki is synced first, relative symlinks (e.g. ../project-wiki/references) resolve correctly.
fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ty.is_symlink() {
            let target = std::fs::read_link(&path)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &dst_path)?;
            #[cfg(windows)]
            {
                let target_is_dir = std::fs::metadata(&path)
                    .map(|m| m.is_dir())
                    .unwrap_or(false);
                if target_is_dir {
                    std::os::windows::fs::symlink_dir(&target, &dst_path)?;
                } else {
                    std::os::windows::fs::symlink_file(&target, &dst_path)?;
                }
            }
        } else if ty.is_dir() {
            copy_dir_all(&path, &dst_path)?;
        } else {
            std::fs::copy(&path, dst_path)?;
        }
    }
    Ok(())
}

/// Check if a skill directory is valid (has SKILL.md). Empty dirs are considered invalid.
fn skill_dir_is_valid(skill_path: &Path) -> bool {
    skill_path.join("SKILL.md").exists()
}

/// Parse version from SKILL.md frontmatter (YAML between --- and ---)
fn parse_skill_version(skill_path: &Path) -> Option<String> {
    let skill_md = skill_path.join("SKILL.md");
    let content = std::fs::read_to_string(&skill_md).ok()?;
    parse_skill_version_from_content(&content)
}

fn parse_frontmatter(content: &str) -> Option<&str> {
    let content = content.trim_start();
    let rest = content.strip_prefix("---")?;
    let end = rest.find("---")?;
    Some(&rest[..end])
}

fn parse_skill_version_from_content(content: &str) -> Option<String> {
    let frontmatter = parse_frontmatter(content)?;

    for line in frontmatter.lines() {
        let line = line.trim();
        if let Some(version) = line.strip_prefix("version:") {
            let version = version.trim().trim_matches('"').trim_matches('\'');
            if !version.is_empty() {
                return Some(version.to_string());
            }
        }
    }

    None
}

/// Compare semantic versions. Returns true if new > old.
fn version_needs_update(current: &str, new: &str) -> bool {
    let parse_v =
        |v: &str| -> Vec<u32> { v.split('.').filter_map(|part| part.parse().ok()).collect() };

    let current_parts = parse_v(current);
    let new_parts = parse_v(new);

    for (i, new_v) in new_parts.iter().enumerate() {
        let curr = current_parts.get(i).unwrap_or(&0);
        if *new_v > *curr {
            return true;
        } else if *new_v < *curr {
            return false;
        }
    }

    false
}

/// Helper function to determine the target directory for a skill.
///
/// **Invariant**: the returned path always points at a **specific skill's** directory
/// (e.g. `.system/code_review_skills/fullstack-reviewer`), never at a parent such as
/// `.system/code_review_skills`. Callers that delete/replace this path must only touch
/// the returned directory so that user-created sibling skills (e.g. a custom
/// `custom-review-skill-<id>` folder under `code_review_skills/`) are preserved across
/// sync runs.
fn get_target_dir(system_dir: &Path, skill_name: &str) -> PathBuf {
    let review_skills = [
        "fullstack-reviewer",
        "code-review-expert",
        "typescript-react-reviewer",
    ];
    if review_skills.contains(&skill_name) {
        system_dir.join("code_review_skills").join(skill_name)
    } else {
        system_dir.join(skill_name)
    }
}

fn repo_skill_root(skill_name: &str) -> Option<&'static str> {
    match skill_name {
        "project-wiki" => Some("skills/project-wiki"),
        "project-wiki-update" => Some("skills/project-wiki-update"),
        "project-wiki-specify" => Some("skills/project-wiki-specify"),
        "fullstack-reviewer" => Some("skills/code_review_skills/fullstack-reviewer"),
        "code-review-expert" => Some("skills/code_review_skills/code-review-expert"),
        "typescript-react-reviewer" => Some("skills/code_review_skills/typescript-react-reviewer"),
        "git-commit" => Some("skills/git-commit"),
        "atmos-review-fix" => Some("skills/atmos-review-fix"),
        "atmos-canvas-agent" => Some("skills/atmos-canvas-agent"),
        "atmos-pt-design-agent" => Some("skills/atmos-pt-design-agent"),
        "atmos-md-live-agent" => Some("skills/atmos-md-live-agent"),
        "atmos-desktop-use" => Some("skills/atmos-desktop-use"),
        "atmos-browser-use" => Some("skills/atmos-browser-use"),
        "atmos-device-preview" => Some("skills/atmos-device-preview"),
        "atmos-automation" => Some("skills/atmos-automation"),
        "atmos-agent-bridge" => Some("skills/atmos-agent-bridge"),
        _ => None,
    }
}

fn find_skill_source(skills_root: &Path, skill_name: &str) -> Option<PathBuf> {
    let direct = skills_root.join(skill_name);
    if direct.is_dir() {
        return Some(direct);
    }

    let dir_entries = std::fs::read_dir(skills_root).ok()?;
    for entry in dir_entries.filter_map(Result::ok) {
        if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            let nested = entry.path().join(skill_name);
            if nested.is_dir() {
                return Some(nested);
            }
        }
    }

    None
}

fn sync_skill_from_root(
    skill_name: &str,
    system_dir: &Path,
    skills_root: &Path,
    source_label: &str,
) -> bool {
    let target_dir = get_target_dir(system_dir, skill_name);

    // Debug: log source directory
    let Some(source_dir) = find_skill_source(skills_root, skill_name) else {
        warn!("Could not find source directory for skill: {}", skill_name);
        return false;
    };

    // Check if we need to update: compare local version with source version
    let needs_update = if target_dir.exists() && skill_dir_is_valid(&target_dir) {
        let local_version = parse_skill_version(&target_dir);
        let source_version = parse_skill_version(&source_dir);

        // Debug: also check if we can read the source file
        let source_content = std::fs::read_to_string(source_dir.join("SKILL.md"))
            .map(|c| c.lines().take(5).collect::<Vec<_>>().join("\n"))
            .unwrap_or_else(|_| "cannot read".to_string());

        info!(
            "Checking skill {}: local_version={:?}, source_version={:?}, source_head={:?}",
            skill_name, local_version, source_version, source_content
        );

        match (local_version, source_version) {
            (Some(local), Some(source)) => version_needs_update(&local, &source),
            (None, Some(_)) => true, // No local version, has source -> update
            _ => false,              // No source version or same version -> skip
        }
    } else {
        true // Directory doesn't exist or invalid -> needs sync
    };

    if !needs_update {
        info!("Skipping {}: already up to date", skill_name);
        return true;
    }

    if target_dir.exists() {
        let _ = std::fs::remove_dir_all(&target_dir);
    }

    match copy_dir_all(&source_dir, &target_dir) {
        Ok(()) => {
            let version = parse_skill_version(&target_dir).unwrap_or_else(|| "unknown".to_string());
            info!(
                "Synced {} skill v{} to {} ({})",
                skill_name,
                version,
                target_dir.display(),
                source_label
            );
            true
        }
        Err(error) => {
            warn!(
                "Failed to copy skill {} from {} to {}: {}",
                skill_name,
                source_dir.display(),
                target_dir.display(),
                error
            );
            false
        }
    }
}

fn bundled_skills_dir() -> Option<PathBuf> {
    let bundled_dir = std::env::var_os(BUNDLED_SYSTEM_SKILLS_DIR_ENV).map(PathBuf::from)?;
    if bundled_dir.is_dir() {
        Some(bundled_dir)
    } else {
        warn!(
            "Bundled system skills dir is missing or invalid: {}",
            bundled_dir.display()
        );
        None
    }
}

fn is_workspace_root(path: &Path) -> bool {
    path.join("skills").join("project-wiki").is_dir()
}

fn source_project_root() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(target_dir) = exe.parent() {
            if let Some(build_kind_dir) = target_dir.parent() {
                if let Some(workspace_root) = build_kind_dir.parent() {
                    if is_workspace_root(workspace_root) {
                        return Some(workspace_root.to_path_buf());
                    }
                }
            }
        }
    }

    let cwd = std::env::current_dir().ok()?;
    if is_workspace_root(&cwd) {
        Some(cwd)
    } else {
        None
    }
}

fn source_skills_dir() -> Option<PathBuf> {
    source_project_root().map(|root| root.join("skills"))
}

fn raw_github_owner() -> String {
    std::env::var(RAW_GITHUB_OWNER_ENV).unwrap_or_else(|_| DEFAULT_RAW_GITHUB_OWNER.to_string())
}

fn raw_github_repo() -> String {
    std::env::var(RAW_GITHUB_REPO_ENV).unwrap_or_else(|_| DEFAULT_RAW_GITHUB_REPO.to_string())
}

fn raw_github_ref() -> String {
    std::env::var(RAW_GITHUB_REF_ENV).unwrap_or_else(|_| DEFAULT_RAW_GITHUB_REF.to_string())
}

fn raw_github_file_url(repo_path: &str) -> String {
    format!(
        "https://raw.githubusercontent.com/{}/{}/{}/{}",
        raw_github_owner(),
        raw_github_repo(),
        raw_github_ref(),
        repo_path
    )
}

fn raw_http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("atmos-system-skill-sync")
        .build()
        .map_err(|error| format!("failed to build HTTP client: {}", error))
}

fn raw_manifest() -> Result<&'static RawSystemSkillsManifest, String> {
    let manifest_result = RAW_MANIFEST_CACHE.get_or_init(|| {
        let client = raw_http_client()?;
        let response = client
            .get(raw_github_file_url(RAW_MANIFEST_REPO_PATH))
            .send()
            .map_err(|error| format!("failed to download manifest: {}", error))?;
        let response = response
            .error_for_status()
            .map_err(|error| format!("manifest request failed: {}", error))?;
        let text = response
            .text()
            .map_err(|error| format!("failed to read manifest response: {}", error))?;
        serde_json::from_str::<RawSystemSkillsManifest>(&text)
            .map_err(|error| format!("failed to parse manifest JSON: {}", error))
    });

    manifest_result.as_ref().map_err(Clone::clone)
}

fn write_downloaded_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create parent dir {}: {}",
                parent.display(),
                error
            )
        })?;
    }

    std::fs::write(path, bytes)
        .map_err(|error| format!("failed to write file {}: {}", path.display(), error))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        if path
            .components()
            .any(|component| component.as_os_str() == "scripts")
        {
            let permissions = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(path, permissions).map_err(|error| {
                format!(
                    "failed to set executable permissions on {}: {}",
                    path.display(),
                    error
                )
            })?;
        }
    }

    Ok(())
}

fn sync_skill_from_raw_github(skill_name: &str, system_dir: &Path) -> bool {
    let target_dir = get_target_dir(system_dir, skill_name);
    let Some(skill_root) = repo_skill_root(skill_name) else {
        warn!("No raw GitHub skill root mapping for '{}'", skill_name);
        return false;
    };

    let manifest = match raw_manifest() {
        Ok(manifest) => manifest,
        Err(error) => {
            warn!(
                "Failed to load system skills manifest from raw GitHub: {}",
                error
            );
            return false;
        }
    };

    let Some(files) = manifest.files.get(skill_name) else {
        warn!(
            "Raw GitHub manifest does not list files for '{}'",
            skill_name
        );
        return false;
    };

    // Version check: compare local version with remote before downloading
    let local_version = if target_dir.exists() && skill_dir_is_valid(&target_dir) {
        parse_skill_version(&target_dir)
    } else {
        None
    };

    // Find SKILL.md path in manifest to get remote version
    let skill_md_path = files.iter().find(|p| p.ends_with("SKILL.md"));
    if let Some(skill_md_path) = skill_md_path {
        if let Ok(client) = raw_http_client() {
            if let Ok(response) = client.get(raw_github_file_url(skill_md_path)).send() {
                if let Ok(content) = response.text() {
                    if let Some(version) = parse_skill_version_from_content(&content) {
                        let should_update = match &local_version {
                            Some(local) => version_needs_update(local, &version),
                            None => true, // No local version -> need update
                        };
                        if !should_update {
                            // Local version is same or newer, skip download
                            info!(
                                "Skipping {}: local v{:?} >= remote v{}",
                                skill_name, local_version, version
                            );
                            return true;
                        }
                    }
                }
            }
        }
    }

    if target_dir.exists() {
        let _ = std::fs::remove_dir_all(&target_dir);
    }

    let client = match raw_http_client() {
        Ok(client) => client,
        Err(error) => {
            warn!("Failed to create raw GitHub HTTP client: {}", error);
            return false;
        }
    };

    for repo_path in files {
        let Some(relative_path) = repo_path
            .strip_prefix(skill_root)
            .and_then(|path| path.strip_prefix('/'))
        else {
            warn!(
                "Manifest path '{}' is not under expected skill root '{}'",
                repo_path, skill_root
            );
            let _ = std::fs::remove_dir_all(&target_dir);
            return false;
        };

        let destination = target_dir.join(relative_path);
        let response = match client.get(raw_github_file_url(repo_path)).send() {
            Ok(response) => response,
            Err(error) => {
                warn!(
                    "Failed to download {} from raw GitHub: {}",
                    repo_path, error
                );
                let _ = std::fs::remove_dir_all(&target_dir);
                return false;
            }
        };

        let response = match response.error_for_status() {
            Ok(response) => response,
            Err(error) => {
                warn!("Raw GitHub request failed for {}: {}", repo_path, error);
                let _ = std::fs::remove_dir_all(&target_dir);
                return false;
            }
        };

        let bytes = match response.bytes() {
            Ok(bytes) => bytes,
            Err(error) => {
                warn!(
                    "Failed to read raw GitHub response for {}: {}",
                    repo_path, error
                );
                let _ = std::fs::remove_dir_all(&target_dir);
                return false;
            }
        };

        if let Err(error) = write_downloaded_file(&destination, bytes.as_ref()) {
            warn!("{}", error);
            let _ = std::fs::remove_dir_all(&target_dir);
            return false;
        }
    }

    if skill_dir_is_valid(&target_dir) {
        let version = parse_skill_version(&target_dir).unwrap_or_else(|| "unknown".to_string());
        info!(
            "Synced {} skill v{} to {} (from raw.githubusercontent.com)",
            skill_name,
            version,
            target_dir.display()
        );
        true
    } else {
        warn!(
            "Raw GitHub sync for '{}' completed without a valid SKILL.md at {}",
            skill_name,
            target_dir.display()
        );
        let _ = std::fs::remove_dir_all(&target_dir);
        false
    }
}

fn sync_skill_from_available_sources(skill_name: &str, system_dir: &Path) -> bool {
    if std::env::var_os(BUNDLED_SYSTEM_SKILLS_DIR_ENV).is_some() {
        if let Some(skills_root) = bundled_skills_dir() {
            if sync_skill_from_root(
                skill_name,
                system_dir,
                &skills_root,
                "from bundled resource",
            ) {
                return true;
            }
        }
    } else if let Some(skills_root) = source_skills_dir() {
        if sync_skill_from_root(
            skill_name,
            system_dir,
            &skills_root,
            "from source workspace",
        ) {
            return true;
        }
    }

    sync_skill_from_raw_github(skill_name, system_dir)
}

fn warn_missing_skill(skill_name: &str) {
    warn!(
        "System skill '{}' is unavailable from bundled resources, source workspace, or raw.githubusercontent.com fallback. Startup continues without it.",
        skill_name
    );
}

/// Sync a single system skill on demand (e.g. triggered by user clicking "Install Now").
/// Returns Ok(()) on success, Err with message on failure.
///
/// **Blocking**: uses std::fs and blocking HTTP. Callers in async contexts must wrap this in
/// `tokio::task::spawn_blocking`.
pub fn sync_single_system_skill(skill_name: &str) -> Result<(), String> {
    if !ALL_SYSTEM_SKILL_NAMES.contains(&skill_name) {
        return Err(format!("Unknown system skill: {}", skill_name));
    }

    let home = dirs::home_dir().ok_or("Cannot determine home directory")?;
    let system_dir = home.join(".atmos").join("skills").join(".system");
    std::fs::create_dir_all(&system_dir)
        .map_err(|e| format!("Failed to create system skills dir: {}", e))?;

    let target_dir = get_target_dir(&system_dir, skill_name);
    if skill_dir_is_valid(&target_dir) {
        return Ok(());
    }

    if sync_skill_from_available_sources(skill_name, &system_dir) {
        return Ok(());
    }

    warn_missing_skill(skill_name);
    Err(format!(
        "Failed to sync skill '{}': bundled, source, and raw GitHub fallbacks were all unavailable",
        skill_name
    ))
}

/// Ensure all system skills exist in ~/.atmos/skills/.system/.
///
/// **Blocking**: uses std::fs and blocking HTTP. Callers in async contexts must wrap this in
/// `tokio::task::spawn_blocking`.
pub fn sync_system_skills_on_startup() {
    let _ = sync_system_skills_with_report();
}

/// Ensure all system skills exist and return a caller-visible summary.
///
/// **Blocking**: uses std::fs and blocking HTTP. Callers in async contexts must wrap this in
/// `tokio::task::spawn_blocking`.
pub fn sync_system_skills_with_report() -> SystemSkillSyncReport {
    let home = match dirs::home_dir() {
        Some(home) => home,
        None => {
            warn!("Cannot determine home directory for system skill sync");
            return SystemSkillSyncReport {
                versions: HashMap::new(),
                missing_skills: ALL_SYSTEM_SKILL_NAMES
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect(),
            };
        }
    };

    // Debug: check which source we're using
    if std::env::var_os(BUNDLED_SYSTEM_SKILLS_DIR_ENV).is_some() {
        if let Some(dir) = bundled_skills_dir() {
            info!("Using bundled system skills from: {}", dir.display());
        }
    } else if let Some(dir) = source_skills_dir() {
        info!("Using source workspace skills from: {}", dir.display());
    } else {
        warn!("No source found for system skills, will fallback to raw GitHub");
    }

    let system_dir = home.join(".atmos").join("skills").join(".system");
    if let Err(error) = std::fs::create_dir_all(&system_dir) {
        warn!(
            "Failed to create system skills dir {}: {}",
            system_dir.display(),
            error
        );
        return SystemSkillSyncReport {
            versions: HashMap::new(),
            missing_skills: ALL_SYSTEM_SKILL_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        };
    }

    let mut missing_skills = Vec::new();
    for skill_name in ALL_SYSTEM_SKILL_NAMES {
        // Always try to sync - the sync function will check version and skip if up-to-date
        if !sync_skill_from_available_sources(skill_name, &system_dir) {
            warn_missing_skill(skill_name);
            missing_skills.push((*skill_name).to_string());
        }
    }

    SystemSkillSyncReport {
        versions: get_installed_skill_versions(),
        missing_skills,
    }
}

/// Get installed system skills with their versions.
/// Returns a HashMap of skill_name -> version.
pub fn get_installed_skill_versions() -> std::collections::HashMap<String, String> {
    let mut versions = std::collections::HashMap::new();

    let home = match dirs::home_dir() {
        Some(home) => home,
        None => return versions,
    };

    let system_dir = home.join(".atmos").join("skills").join(".system");
    if !system_dir.is_dir() {
        return versions;
    }

    for skill_name in ALL_SYSTEM_SKILL_NAMES {
        let target_dir = get_target_dir(&system_dir, skill_name);
        if let Some(version) = parse_skill_version(&target_dir) {
            versions.insert(skill_name.to_string(), version);
        }
    }

    versions
}

#[cfg(test)]
mod tests {
    use super::{parse_skill_version_from_content, repo_skill_root, ALL_SYSTEM_SKILL_NAMES};

    #[test]
    fn every_registered_skill_has_a_downloadable_entrypoint() {
        let manifest: super::RawSystemSkillsManifest = serde_json::from_str(include_str!(
            "../../../../skills/system-skills-manifest.json"
        ))
        .unwrap();
        for &name in ALL_SYSTEM_SKILL_NAMES {
            let root =
                repo_skill_root(name).unwrap_or_else(|| panic!("missing skill root for {name}"));
            let entrypoint = format!("{root}/SKILL.md");
            assert!(
                manifest.files[name].contains(&entrypoint),
                "missing {entrypoint} in the download manifest"
            );
        }
    }

    #[test]
    fn agent_bridge_is_registered_as_a_system_skill() {
        assert!(ALL_SYSTEM_SKILL_NAMES.contains(&"atmos-agent-bridge"));
        assert_eq!(
            repo_skill_root("atmos-agent-bridge"),
            Some("skills/atmos-agent-bridge")
        );
    }

    #[test]
    fn md_live_agent_is_registered_as_a_system_skill() {
        assert!(ALL_SYSTEM_SKILL_NAMES.contains(&"atmos-md-live-agent"));
        assert_eq!(
            repo_skill_root("atmos-md-live-agent"),
            Some("skills/atmos-md-live-agent")
        );
    }

    #[test]
    fn parses_version_from_frontmatter_with_markdown_body() {
        let content = r#"---
name: code-review-expert
version: "1.2.3"
description: "Review skill"
---

# Code Review Expert
"#;

        assert_eq!(
            parse_skill_version_from_content(content),
            Some("1.2.3".to_string())
        );
    }

    #[test]
    fn parses_single_quoted_version_from_frontmatter() {
        let content = r#"---
version: '2.0.0'
---

Body
"#;

        assert_eq!(
            parse_skill_version_from_content(content),
            Some("2.0.0".to_string())
        );
    }

    #[test]
    fn returns_none_without_frontmatter_version() {
        assert_eq!(
            parse_skill_version_from_content("# Skill\n\nNo metadata"),
            None
        );
        assert_eq!(
            parse_skill_version_from_content("---\ndescription: Only text\n---\n\nBody"),
            None
        );
    }

    /// Guard against future refactors that accidentally wipe sibling directories
    /// under `code_review_skills/`. A user-owned `custom-review-skill-*` folder must
    /// survive a fresh sync of one of the built-in review skills.
    #[test]
    fn sync_preserves_user_created_custom_review_skills() {
        use std::fs;

        let tmp = tempfile::tempdir().expect("create tempdir");
        let system_dir = tmp.path().join("system");
        let source_root = tmp.path().join("source");

        // Source layout: skills/code_review_skills/fullstack-reviewer/SKILL.md
        let source_skill = source_root
            .join("code_review_skills")
            .join("fullstack-reviewer");
        fs::create_dir_all(&source_skill).unwrap();
        fs::write(
            source_skill.join("SKILL.md"),
            "---\nname: fullstack-reviewer\nversion: \"9.9.9\"\n---\n\n# Fullstack Reviewer\n",
        )
        .unwrap();

        // Target layout: pre-populate a user-created custom skill AND an older install of
        // the built-in skill so we can verify the built-in is replaced but the user skill
        // (and an unrelated sibling in a different subtree) survives.
        let built_in_target = system_dir
            .join("code_review_skills")
            .join("fullstack-reviewer");
        fs::create_dir_all(&built_in_target).unwrap();
        fs::write(
            built_in_target.join("SKILL.md"),
            "---\nname: fullstack-reviewer\nversion: \"0.0.1\"\n---\nold\n",
        )
        .unwrap();

        let user_skill = system_dir
            .join("code_review_skills")
            .join("custom-review-skill-abc123");
        let user_skill_refs = user_skill.join("references");
        fs::create_dir_all(&user_skill_refs).unwrap();
        let user_md = user_skill.join("SKILL.md");
        let user_ref = user_skill_refs.join("notes.md");
        fs::write(&user_md, "user content\n").unwrap();
        fs::write(&user_ref, "user references\n").unwrap();

        // Sanity: sibling outside code_review_skills/ must also be untouched.
        let unrelated = system_dir.join("atmos-review-fix");
        fs::create_dir_all(&unrelated).unwrap();
        fs::write(unrelated.join("SKILL.md"), "---\nversion: \"1.0.0\"\n---\n").unwrap();

        // Act: sync the built-in skill from the fake source root.
        let ok =
            super::sync_skill_from_root("fullstack-reviewer", &system_dir, &source_root, "test");
        assert!(ok, "sync should succeed against the fake source");

        // The built-in was replaced with the source version.
        let installed = fs::read_to_string(built_in_target.join("SKILL.md")).unwrap();
        assert!(
            installed.contains("version: \"9.9.9\""),
            "built-in skill should be replaced with source version, got:\n{installed}"
        );

        // The user's custom skill directory and its files are untouched.
        assert!(
            user_skill.exists(),
            "user custom skill directory was removed"
        );
        assert_eq!(fs::read_to_string(&user_md).unwrap(), "user content\n");
        assert_eq!(fs::read_to_string(&user_ref).unwrap(), "user references\n");

        // Unrelated siblings are also untouched.
        assert!(unrelated.join("SKILL.md").is_file());
    }
}
