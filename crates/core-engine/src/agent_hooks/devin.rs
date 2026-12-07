use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{
    atmos_context_curl_headers, atmos_managed_guard, hook_version_assignment,
    hook_version_header_shell, installed_status_from_versions, parse_hook_version_from_json,
    AgentHookToolStatus,
};

const EVENTS: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "SessionEnd",
];

fn config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let root = dirs::config_dir()?;
    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
    Some(root.join("devin/config.json"))
}

fn is_ours(hook: &Value) -> bool {
    hook["command"]
        .as_str()
        .is_some_and(|cmd| cmd.contains("ATMOS_MANAGED") && cmd.contains("/hooks/devin"))
}

fn merge(settings: &mut Value, port: Option<u16>) -> Result<(), String> {
    let object = settings
        .as_object_mut()
        .ok_or("Expected Devin config to be an object")?;
    if port.is_none() && !object.contains_key("hooks") {
        return Ok(());
    }
    let hooks = object
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("Expected Devin hooks to be an object")?;
    for event in EVENTS {
        if port.is_none() && !hooks.contains_key(event) {
            continue;
        }
        let entries = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("Expected Devin {event} hooks to be an array"))?;
        entries.retain_mut(|entry| {
            let Some(actions) = entry.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let count = actions.len();
            actions.retain(|action| !is_ours(action));
            count == actions.len() || !actions.is_empty()
        });
        if let Some(port) = port {
            // Return no output, including for PermissionRequest, so Devin's native prompt owns its answer.
            let command = format!(
                "{} && {} && curl -fsS --max-time 3 -H 'Content-Type: application/json' -H 'X-Atmos-Hook-Event: {event}' {} {} --data-binary @- 'http://localhost:{port}/hooks/devin' >/dev/null 2>&1 || true",
                atmos_managed_guard(), hook_version_assignment(), atmos_context_curl_headers(), hook_version_header_shell()
            );
            entries.push(json!({"hooks":[{"type":"command","command":command,"timeout":5}]}));
        } else if entries.is_empty() {
            hooks.remove(event);
        }
    }
    if hooks.is_empty() {
        object.remove("hooks");
    }
    Ok(())
}

fn write_config(path: &Path, config: &Value) -> io::Result<()> {
    // Configs managed by a dotfiles checkout are often symlinks. Replace their target.
    let actual = if path.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let path = &actual;
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    // Refuse concurrent updates instead of writing a truncated settings file.
    let tmp = path.with_extension("atmos-tmp");
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    let result = (|| {
        if let Ok(meta) = fs::metadata(path) {
            file.set_permissions(meta.permissions())?;
        }
        serde_json::to_writer_pretty(&mut file, config)?;
        file.write_all(b"\n")?;
        file.flush()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

enum Operation {
    Check,
    Install(u16),
    Uninstall,
}

fn handle(update: Operation) -> AgentHookToolStatus {
    let Some(path) = config_path() else {
        return AgentHookToolStatus::not_detected();
    };
    let name = path.display().to_string();
    let mut config = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(config) => config,
            Err(err) => return AgentHookToolStatus::failed(name, err.to_string()),
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let binary = if cfg!(windows) { "devin.exe" } else { "devin" };
            let detected = path.parent().is_some_and(Path::exists)
                || std::env::var_os("PATH")
                    .is_some_and(|p| std::env::split_paths(&p).any(|p| p.join(binary).is_file()));
            if !detected {
                return AgentHookToolStatus::not_detected();
            }
            if !matches!(update, Operation::Install(_)) {
                return AgentHookToolStatus::detected_uninstalled(name);
            }
            json!({})
        }
        Err(err) => return AgentHookToolStatus::failed(name, err.to_string()),
    };
    if !matches!(update, Operation::Check) {
        let port = match update {
            Operation::Install(port) => Some(port),
            _ => None,
        };
        let original = config.clone();
        if let Err(err) = merge(&mut config, port) {
            return AgentHookToolStatus::failed(name, err);
        }
        if config != original {
            if let Err(err) = write_config(&path, &config) {
                return AgentHookToolStatus::failed(name, err.to_string());
            }
        }
    }
    installed_status(name, &config)
}

fn installed_status(name: String, config: &Value) -> AgentHookToolStatus {
    let versions = EVENTS
        .iter()
        .map(|event| {
            config["hooks"][*event]
                .as_array()?
                .iter()
                .flat_map(|entry| entry["hooks"].as_array().into_iter().flatten())
                .find(|hook| is_ours(hook))
                .map(|hook| {
                    if hook["command"]
                        .as_str()?
                        .contains(&format!("-H 'X-Atmos-Hook-Event: {event}'"))
                    {
                        parse_hook_version_from_json(hook)
                    } else {
                        Some(super::LEGACY_HOOK_VERSION)
                    }
                })
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    installed_status_from_versions(name, versions)
}

pub(super) fn check() -> AgentHookToolStatus {
    handle(Operation::Check)
}
pub(super) fn install(port: u16) -> AgentHookToolStatus {
    handle(Operation::Install(port))
}
pub(super) fn uninstall() -> AgentHookToolStatus {
    handle(Operation::Uninstall)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn updates_the_target_of_a_user_managed_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfile");
        fs::write(&target, "{}").unwrap();
        let link = dir.path().join("config.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let config = json!({"model":"mine"});
        write_config(&link, &config).unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&target).unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn installer_preserves_foreign_commands_and_restores_user_config() {
        let original = json!({"model":"mine", "hooks":{"Stop":[{"matcher":"mine","hooks":[{"type":"command","command":"mine"}]}]}});
        let mut config = original.clone();
        merge(&mut config, Some(4000)).unwrap();
        merge(&mut config, Some(4001)).unwrap();
        assert_eq!(config["hooks"]["Stop"].as_array().unwrap().len(), 2);
        let cmd = config["hooks"]["PermissionRequest"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        for event in EVENTS {
            let actions = config["hooks"][event].as_array().unwrap();
            let managed = actions
                .iter()
                .flat_map(|group| group["hooks"].as_array().unwrap())
                .find(|hook| is_ours(hook))
                .unwrap();
            assert!(managed["command"]
                .as_str()
                .unwrap()
                .contains(&format!("X-Atmos-Hook-Event: {event}'")));
        }
        assert!(cmd.contains("4001/hooks/devin"));
        assert!(cmd.contains("ATMOS_PANE_ID"));
        assert!(cmd.contains(">/dev/null"));
        assert!(!installed_status("config.json".into(), &config).outdated);
        let old = cmd.replace("-H 'X-Atmos-Hook-Event: PermissionRequest'", "");
        config["hooks"]["PermissionRequest"][0]["hooks"][0]["command"] = json!(old);
        assert!(installed_status("config.json".into(), &config).outdated);
        merge(&mut config, None).unwrap();
        assert_eq!(config, original);
    }
}
