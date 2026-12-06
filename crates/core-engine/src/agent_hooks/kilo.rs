use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::opencode::{build_plugin_source, which_exists, PLUGIN_MARKER};
use super::{home_dir, installed_status_from_content, AgentHookToolStatus};

fn detected_config_dir() -> Option<PathBuf> {
    // KILO_CONFIG_DIR is an additional plugin directory. The global directory
    // is always loaded, including with a per-project or per-invocation override.
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home_dir().ok().map(|home| home.join(".config")))?
        .join("kilo");
    (config.is_dir() || which_exists("kilo") || which_exists("kilocode")).then_some(config)
}

fn plugin_path(config: &Path) -> PathBuf {
    config.join("plugins").join("atmos_plugin.ts")
}

fn check_plugin(path: &Path) -> AgentHookToolStatus {
    let name = path.display().to_string();
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return AgentHookToolStatus::failed(name, "The Kilo plugin path is a symbolic link");
    }
    match fs::read_to_string(path) {
        Ok(content) if content.starts_with(PLUGIN_MARKER) => {
            installed_status_from_content(name, true, &content)
        }
        Ok(_) => AgentHookToolStatus::failed(name, "Another plugin already uses this path"),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            AgentHookToolStatus::detected_uninstalled(name)
        }
        Err(err) => AgentHookToolStatus::failed(name, err.to_string()),
    }
}

fn install_plugin(config: &Path, port: u16) -> AgentHookToolStatus {
    let path = plugin_path(config);
    let status = check_plugin(&path);
    if status.error.is_some() {
        return status;
    }
    let source = build_plugin_source(port, "kilo");
    if !fs::read_to_string(&path).is_ok_and(|old| old == source) {
        let result =
            fs::create_dir_all(config.join("plugins")).and_then(|()| fs::write(&path, source));
        if let Err(err) = result {
            return AgentHookToolStatus::failed(path.display().to_string(), err.to_string());
        }
    }
    AgentHookToolStatus::success(path.display().to_string())
}

pub(super) fn install(port: u16) -> AgentHookToolStatus {
    detected_config_dir().map_or_else(AgentHookToolStatus::not_detected, |dir| {
        install_plugin(&dir, port)
    })
}

fn uninstall_plugin(path: &Path) -> AgentHookToolStatus {
    let status = check_plugin(path);
    if !status.installed {
        return status;
    }
    let name = path.display().to_string();
    match fs::remove_file(path) {
        Ok(()) => AgentHookToolStatus::detected_uninstalled(name),
        Err(err) => AgentHookToolStatus::failed(name, err.to_string()),
    }
}

pub(super) fn uninstall() -> AgentHookToolStatus {
    detected_config_dir().map_or_else(AgentHookToolStatus::not_detected, |dir| {
        uninstall_plugin(&plugin_path(&dir))
    })
}

pub(super) fn check() -> AgentHookToolStatus {
    detected_config_dir().map_or_else(AgentHookToolStatus::not_detected, |dir| {
        check_plugin(&plugin_path(&dir))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn leaves_dangling_plugin_symlinks_and_their_targets_untouched() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("plugins")).unwrap();
        let path = plugin_path(dir.path());
        let outside = dir.path().join("user-plugin.ts");
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(install_plugin(dir.path(), 4310).error.is_some());
        assert!(uninstall_plugin(&path).error.is_some());
        assert!(path.is_symlink());
        assert!(!outside.exists());
    }

    #[test]
    fn refreshes_only_the_kilo_plugin_preserving_user_config_and_other_plugins() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = plugin_path(dir);
        let jsonc = "// Keep my permission rules\n{\"permission\": {\"bash\": \"ask\"}}";
        fs::write(dir.join("kilo.jsonc"), jsonc).unwrap();
        assert!(install_plugin(dir, 4310).installed);
        assert!(check_plugin(&path).installed);
        let source = fs::read_to_string(&path).unwrap();
        assert!(source.contains("localhost:4310/hooks/kilo"));
        assert!(source.contains("permission.asked") && source.contains("permission.replied"));
        assert!(install_plugin(dir, 4311).installed);
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("localhost:4311/hooks/kilo"));
        assert!(!uninstall_plugin(&path).installed);
        assert!(!path.exists());
        fs::write(&path, "export default anotherPlugin").unwrap();
        assert!(install_plugin(dir, 4312).error.is_some());
        assert!(!uninstall_plugin(&path).installed);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "export default anotherPlugin"
        );
        assert_eq!(fs::read_to_string(dir.join("kilo.jsonc")).unwrap(), jsonc);
    }
}
