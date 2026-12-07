use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use serde_json::Value;
use tracing::debug;

use super::{
    atmos_context_curl_headers, atmos_managed_guard, home_dir, hook_version_assignment,
    hook_version_header_shell, installed_status_from_versions, parse_hook_version_from_json,
    AgentHookToolStatus,
};

fn hooks_json_path() -> Option<std::path::PathBuf> {
    home_dir()
        .ok()
        .map(|h| h.join(".cursor").join("hooks.json"))
}

fn hook_url(port: u16) -> String {
    // Cursor strips double-slash comments even inside JSON strings.
    // curl uses HTTP for this loopback address without a scheme.
    format!("127.0.0.1:{port}/hooks/cursor")
}

fn is_atmos_hook(hook_entry: &Value) -> bool {
    hook_entry["command"]
        .as_str()
        .is_some_and(|cmd| cmd.contains("ATMOS_MANAGED") && cmd.contains("/hooks/cursor"))
}

fn build_stdin_cmd(port: u16, event_name: &str) -> String {
    let url = hook_url(port);
    let hook_version = hook_version_assignment();
    let hook_version_header = hook_version_header_shell();
    format!(
        r#"sh -c '{guard} && {hook_version} && curl -sf --max-time 4 -H "Content-Type: application/json" {context_headers} {hook_version_header} -H "X-Atmos-Hook-Event: {event_name}" --data-binary @- "{url}" >/dev/null 2>&1; printf "{{}}"'"#,
        guard = atmos_managed_guard(),
        hook_version = hook_version,
        context_headers = atmos_context_curl_headers(),
        hook_version_header = hook_version_header,
        url = url,
    )
}

const EVENTS: [&str; 9] = [
    "sessionStart",
    "beforeSubmitPrompt",
    "preToolUse",
    "postToolUse",
    "postToolUseFailure",
    "subagentStart",
    "subagentStop",
    "stop",
    "sessionEnd",
];

fn parse_settings(text: &str) -> Result<CstRootNode, String> {
    // Cursor accepts comments around JSON tokens, not arbitrary JSON5 syntax.
    CstRootNode::parse(
        text,
        &jsonc_parser::ParseOptions {
            allow_comments: true,
            allow_trailing_commas: true,
            allow_loose_object_property_names: false,
            allow_missing_commas: false,
            allow_single_quoted_strings: false,
            allow_hexadecimal_numbers: false,
            allow_unary_plus_numbers: false,
            allow_bare_decimal_point_numbers: false,
            allow_non_finite_numbers: false,
            allow_extended_string_escapes: false,
        },
    )
    .map_err(|e| e.to_string())
}

fn install_entries(hooks: &CstObject, port: u16) -> Result<(), String> {
    for event in EVENTS {
        let entries = hooks
            .array_value_or_create(event)
            .ok_or_else(|| format!("Expected an array for Cursor hook {event}"))?;
        let mut fields = vec![("command".to_owned(), build_stdin_cmd(port, event).into())];
        match event {
            "preToolUse" | "postToolUse" | "postToolUseFailure" => {
                fields.push(("matcher".into(), "*".into()))
            }
            "stop" => fields.push(("loop_limit".into(), 5i32.into())),
            _ => {}
        }
        entries.append(CstInputValue::Object(fields));
    }
    Ok(())
}

fn edit_settings(text: &str, port: Option<u16>) -> Result<String, String> {
    let document = parse_settings(text)?;
    let root = document
        .object_value()
        .ok_or("Cursor hook configuration must be an object")?;
    if port.is_none() && root.get("hooks").is_none() {
        return Ok(text.to_owned());
    }
    let hooks = root
        .object_value_or_create("hooks")
        .ok_or("Cursor hooks must be an object")?;
    let mut removed_any = false;
    for property in hooks.properties() {
        let Some(entries) = property.array_value() else {
            continue;
        };
        let mut removed = false;
        for entry in entries.elements() {
            if entry.to_serde_value().as_ref().is_some_and(is_atmos_hook) {
                entry.remove();
                removed = true;
                removed_any = true;
            }
        }
        if port.is_none()
            && removed
            && entries.elements().is_empty()
            && !entries.children().iter().any(|c| c.as_comment().is_some())
        {
            property.remove();
        }
    }
    if let Some(port) = port {
        install_entries(&hooks, port)?;
    } else if !removed_any {
        return Ok(text.to_owned());
    } else if hooks.properties().is_empty()
        && !hooks.children().iter().any(|c| c.as_comment().is_some())
    {
        root.get("hooks").unwrap().remove();
    }
    Ok(document.to_string())
}

fn update_file(path: &std::path::Path, port: Option<u16>) -> Result<(), String> {
    let original = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && port.is_some() => {
            "{\"version\": 1}\n".to_owned()
        }
        Err(err) => return Err(err.to_string()),
    };
    let next = edit_settings(&original, port)?;
    if next != original {
        std::fs::write(path, next).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(super) fn install(port: u16) -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let cursor_dir = path.parent().unwrap();

    let detected = cursor_dir.exists()
        || which::which("cursor-agent").is_ok()
        || which::which("cursor").is_ok();
    if !detected {
        debug!("Cursor not detected (no config dir, not in PATH), skipping");
        return AgentHookToolStatus::not_detected();
    }

    if !cursor_dir.exists() {
        if let Err(e) = std::fs::create_dir_all(cursor_dir) {
            return AgentHookToolStatus::failed(path.display().to_string(), e.to_string());
        }
    }

    let path_str = path.display().to_string();

    match update_file(&path, Some(port)) {
        Ok(()) => AgentHookToolStatus::success(&path_str),
        Err(e) => AgentHookToolStatus::failed(&path_str, e),
    }
}

pub(super) fn uninstall() -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) if p.exists() => p,
        _ => return AgentHookToolStatus::not_detected(),
    };

    let path_str = path.display().to_string();

    match update_file(&path, None) {
        Ok(()) => AgentHookToolStatus::detected_uninstalled(&path_str),
        Err(e) => AgentHookToolStatus::failed(&path_str, e),
    }
}

pub(super) fn check() -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let cursor_dir = path.parent().unwrap();
    let detected = cursor_dir.exists()
        || which::which("cursor-agent").is_ok()
        || which::which("cursor").is_ok();
    if !detected {
        return AgentHookToolStatus::not_detected();
    }

    let path_str = path.display().to_string();

    if !path.exists() {
        return AgentHookToolStatus::detected_uninstalled(path_str);
    }

    let settings = match std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| parse_settings(&text))
    {
        Ok(settings) => settings,
        Err(error) => return AgentHookToolStatus::failed(&path_str, error),
    };
    let installed_versions = settings
        .object_value()
        .and_then(|obj| obj.object_value("hooks"))
        .and_then(|hooks| hooks.array_value("stop"))
        .into_iter()
        .flat_map(|entries| entries.elements())
        .filter_map(|entry| entry.to_serde_value())
        .filter(is_atmos_hook)
        .map(|entry| parse_hook_version_from_json(&entry));
    installed_status_from_versions(path_str, installed_versions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn cursor_here_document_is_delivered_to_the_hook_and_returns_neutral_json() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let curl = dir.path().join("curl");
        std::fs::write(&curl, "#!/bin/sh\ncat > \"$CAPTURED_INPUT\"\n").unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let captured = dir.path().join("input");
        let json = r#"{"hook_event_name":"stop","status":"completed"}"#;
        let shell = format!(
            "{} <<'CURSOR_HOOK_EOF'\n{json}\nCURSOR_HOOK_EOF",
            build_stdin_cmd(4310, "stop")
        );
        let result = Command::new("/bin/sh")
            .arg("-c")
            .arg(shell)
            .env("ATMOS_MANAGED", "1")
            .env("CAPTURED_INPUT", &captured)
            .env("PATH", format!("{}:/bin:/usr/bin", dir.path().display()))
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"{}");
        assert_eq!(std::fs::read_to_string(captured).unwrap().trim_end(), json);
    }

    #[test]
    fn all_hooks_survive_cursors_jsonc_comment_stripping() {
        let raw = edit_settings(r#"{"version":1}"#, Some(4310)).unwrap();
        let config: Value = serde_json::from_str(&raw).unwrap();
        let parsed_as_cursor_reads_it = raw
            .lines()
            .map(|line| line.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            serde_json::from_str::<Value>(&parsed_as_cursor_reads_it).unwrap(),
            config
        );
    }

    #[test]
    fn updates_commented_config_without_rewriting_user_hooks_or_strings() {
        let source = r#"{
  // Keep the user's hook documentation.
  "hooks": {
    "stop": [
      {"command":"printf 'https://example.org/a/*text*/'"}, /* trailing note */
    ]
  }
}"#;
        let installed = edit_settings(source, Some(4310)).unwrap();
        let restored = edit_settings(&installed, None).unwrap();
        for text in [installed.as_str(), restored.as_str()] {
            assert!(text.contains("// Keep the user's hook documentation."));
            assert!(text.contains("/* trailing note */"));
            assert!(text.contains("https://example.org/a/*text*/"));
        }
        assert_eq!(
            parse_settings(&restored)
                .unwrap()
                .object_value()
                .unwrap()
                .to_serde_value(),
            parse_settings(source)
                .unwrap()
                .object_value()
                .unwrap()
                .to_serde_value()
        );
        assert!(edit_settings(r#"{"hooks": []}"#, Some(4310)).is_err());
        assert!(edit_settings(r#"{"key":"v" "no":"comma"}"#, Some(4310)).is_err());
    }

    #[test]
    fn uninstall_without_owned_entries_keeps_an_empty_hooks_object_and_its_comment() {
        let config = r#"{
    // I will add hooks here.
    "hooks": {}
}"#;
        assert_eq!(edit_settings(config, None).unwrap(), config);
    }

    #[test]
    fn prompt_and_tool_hooks_forward_stdin() {
        let config: Value =
            serde_json::from_str(&edit_settings("{}", Some(4310)).unwrap()).unwrap();
        let entries = &config["hooks"];
        for event in ["beforeSubmitPrompt", "preToolUse", "postToolUse"] {
            let cmd = entries[event][0]["command"].as_str().unwrap();
            assert!(cmd.starts_with("sh -c "), "{event}: {cmd}");
            assert!(cmd.contains("--data-binary @-"), "{event}: {cmd}");
            assert!(
                !cmd.contains(&format!(r#"{{"hook_event_name":"{event}"}}"#)),
                "{event}: {cmd}"
            );
        }
    }
}
