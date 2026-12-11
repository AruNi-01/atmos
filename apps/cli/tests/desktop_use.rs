use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use tempfile::tempdir;

fn cli(data: &Path, args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_atmos"))
        .env("HOME", data.join("user"))
        .env("ATMOS_DESKTOP_USE_HOME", data)
        .env("ATMOS_DESKTOP_USE_MANIFEST", data.join("pin.json"))
        .env("ATMOS_DESKTOP_USE_ENGINE", data.join("engine"))
        .env("ATMOS_DESKTOP_USE_SKIP_DOWNLOAD", "1")
        .env("ATMOS_NO_UPDATE_CHECK", "1")
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("no_proxy")
        .env_remove("ATMOS_API_URL")
        .env_remove("ATMOS_DESKTOP_USE_ENGINE_SOURCE")
        .env_remove("ATMOS_DESKTOP_USE_ENGINE_ARCHIVE")
        .arg("desktop-use")
        .args(args)
        .output()
        .unwrap();
    let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "expected CLI envelope: {e} ({})",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.success(), value)
}

fn pin(data: &Path) {
    let mut manifest: Value = serde_json::from_str(include_str!(
        "../../../crates/desktop-use/manifest/default.json"
    ))
    .unwrap();
    manifest["engine_version"] = json!("fixture-pin");
    fs::write(data.join("pin.json"), manifest.to_string()).unwrap();
}

#[test]
fn embedded_browser_chrome_arguments_are_accepted_by_clap() {
    let args: Vec<Vec<String>> = serde_json::from_str(include_str!(
        "../../desktop-electron/src/browser/fixtures/chrome-cli-args.json"
    ))
    .unwrap();
    for args in args {
        let output = Command::new(env!("CARGO_BIN_EXE_atmos"))
            .args(&args)
            .arg("--help")
            .env("ATMOS_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout)
            .contains(&format!("Usage: atmos desktop-use drive {}", args[2])));
    }
}

#[test]
fn desktop_manifest_owns_local_status_and_explicit_server_owns_its_install() {
    let dir = tempdir().unwrap();
    pin(dir.path());
    let (ok, status) = cli(dir.path(), &["status"]);
    assert!(ok, "{status}");
    assert_eq!(status["result"]["pinned_version"], "fixture-pin");

    for (action, path, data, message) in [
        (
            "ensure",
            "ensure?force=true",
            json!({"outcome":{"failed":{"error":"server checksum mismatch"}}}),
            "server checksum mismatch",
        ),
        (
            "stop",
            "stop",
            json!({"phase":"failed","installed":true,"error":"remote stop failed"}),
            "remote stop failed",
        ),
        (
            "uninstall",
            "uninstall",
            json!({"phase":"failed","installed":true,"error":"remote removal failed"}),
            "remote removal failed",
        ),
    ] {
        let (url, server) = serve_driver_failure(path, data);
        let mut args = vec!["driver", action];
        if action == "ensure" {
            args.push("--force");
        }
        args.extend(["--api-url", &url]);
        let (ok, result) = cli(dir.path(), &args);
        assert!(!ok);
        assert_eq!(result["error"]["message"], message);
        server.join().unwrap();
    }
    assert!(!dir.path().join("state.json").exists());
}

fn serve_driver_failure(path: &'static str, data: Value) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut socket = loop {
            let (socket, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines();
            // A client may open a connection and close it without sending a request.
            let Some(first) = lines.next() else { continue };
            assert_eq!(
                first.unwrap(),
                format!("POST /api/desktop-use/driver/{path} HTTP/1.1")
            );
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            break socket;
        };
        let body = json!({"success": true, "data": data}).to_string();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    (url, server)
}

#[test]
fn local_driver_stop_and_uninstall_propagate_lock_failures() {
    let dir = tempdir().unwrap();
    pin(dir.path());
    fs::create_dir(dir.path().join("install.lock")).unwrap();
    for action in ["stop", "uninstall"] {
        let (ok, result) = cli(dir.path(), &["driver", action]);
        assert!(!ok, "{result}");
        assert_eq!(result["error"]["code"], "ACTION_FAILED");
        let error = result["error"]["message"].as_str().unwrap();
        assert!(!error.is_empty());
        assert_ne!(error, "The Desktop Use driver operation failed.");
    }
}

// The CLI has exited. Drain its queued requests without waiting for the next connection
// or for an idle peer to close after the first line.
fn received_request_lines(listener: TcpListener) -> Vec<String> {
    listener.set_nonblocking(true).unwrap();
    let mut requests = Vec::new();
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => panic!("accept test connection: {e}"),
        };
        // macOS can pass the listener's nonblocking mode to accepted sockets.
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut line = String::new();
        match BufReader::new(stream).take(4096).read_line(&mut line) {
            Ok(_) => (),
            Err(e)
                if line.is_empty()
                    && matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
                    ) =>
            {
                continue
            }
            Err(e) => panic!("read HTTP request line {line:?}: {e}"),
        }
        if let Some(request_line) = line.lines().next() {
            requests.push(request_line.to_owned());
        }
    }
    requests
}

#[test]
fn desktop_lifecycle_and_preferences_ignore_a_saved_remote_computer() {
    let dir = tempdir().unwrap();
    pin(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _idle_peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = dir.path().join("user/.atmos/state");
    fs::create_dir_all(&state).unwrap();
    fs::write(
        state.join("client-session.json"),
        json!({
            "version":1, "server_id":"elsewhere", "api_base_url":url, "gateway_token":"fixture"
        })
        .to_string(),
    )
    .unwrap();
    let commands: &[&[&str]] = &[
        &["doctor"],
        &["driver", "check"],
        &["driver", "stop"],
        &["driver", "uninstall"],
        &["prefs", "set", "--operation-border", "false"],
        &["prefs", "set", "--highlight-idle-ms", "1600"],
        &["prefs", "get"],
    ];
    for args in commands {
        let mut args = args.to_vec();
        args.extend(["--no-ensure", "--timeout-ms", "250"]);
        let (ok, result) = cli(dir.path(), &args);
        assert!(ok, "{args:?} {result}");
    }
    let (ok, prefs) = cli(dir.path(), &["prefs", "get"]);
    assert!(ok);
    assert_eq!(prefs["result"]["prefs"]["operation_border_enabled"], false);
    assert_eq!(prefs["result"]["prefs"]["highlight_idle_ms"], 1600);
    assert_eq!(received_request_lines(listener), Vec::<String>::new());
}

#[test]
fn accepted_install_timeout_is_reported_without_retry_or_local_install() {
    let dir = tempdir().unwrap();
    pin(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _idle_peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // The listening kernel accepts connections but intentionally sends no response.
    let (ok, result) = cli(
        dir.path(),
        &["driver", "ensure", "--api-url", &url, "--timeout-ms", "150"],
    );
    assert!(!ok, "{result}");
    assert!(result["error"]["message"].as_str().unwrap().contains(&url));
    assert_eq!(
        received_request_lines(listener),
        ["POST /api/desktop-use/driver/ensure HTTP/1.1"]
    );
    assert!(!dir.path().join("state.json").exists());
}

#[test]
fn batch_json_parse_errors_use_the_command_envelope() {
    let dir = tempdir().unwrap();
    let (ok, result) = cli(dir.path(), &["drive", "run-steps", "--steps", "{}"]);
    assert!(!ok);
    assert_eq!(result["command"], "atmos desktop-use");
    assert!(result["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--steps must be a JSON array"));
    let (ok, result) = cli(
        dir.path(),
        &["drive", "run-steps", "--steps", "[]", "--observe", "true"],
    );
    assert!(!ok);
    assert!(result["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--observe must be a JSON object"));
}

#[cfg(unix)]
#[test]
fn scoped_driver_commands_keep_snapshot_revision_and_batch_failure_details() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let data = dir.path();
    pin(data);
    fs::write(
        data.join("installed.json"),
        r#"{"engine_version":"fixture-pin","source":"raw_binary"}"#,
    )
    .unwrap();
    fs::write(
        data.join("prefs.json"),
        r#"{"operation_border_enabled":false}"#,
    )
    .unwrap();
    let _listener = UnixListener::bind(data.join("engine.sock")).unwrap();
    let engine = data.join("engine");
    fs::write(&engine, r#"#!/bin/sh
test "$1" = call || exit 1
printf '%s\n' "$5" > "$ATMOS_DESKTOP_USE_HOME/$4.args"
case "$4" in
    health_report) printf '%s\n' '{"driver_version":"fixture-pin","checks":[{"name":"bundle_identity","data":{"bundle_identifier":"com.atmos.desktop.use","identity_source":"current_process"}}]}' ;;
    get_window_state) printf '%s\n' '{"since_status":"no_change","elements":[],"snapshot_id":"s2","ui_tree_revision":11}' ;;
    click) printf '%s\n' '{"effect":"refused","refusal":{"code":"stale_revision","reason":"changed"}}'; exit 1 ;;
    run_steps) printf '%s\n' '{"ok":false,"failed_step":1,"steps":[{"ok":true},{"ok":false,"code":"check_failed","message":"Timed out waiting for Saved"}]}'; exit 1 ;;
    *) printf '%s\n' '{}' ;;
esac
"#).unwrap();
    fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
    let args_for = |tool: &str| -> Value {
        serde_json::from_slice(&fs::read(data.join(format!("{tool}.args"))).unwrap()).unwrap()
    };
    let (ok, state) = cli(
        data,
        &[
            "drive",
            "window-state",
            "--session",
            "task-7",
            "--pid",
            "51",
            "--window-id",
            "72",
            "--since",
            "s1",
        ],
    );
    assert!(ok, "{state}");
    assert_eq!(state["result"]["result"]["snapshot_id"], "s2");
    let state_args = args_for("get_window_state");
    assert_eq!(state_args["since"], "s1");
    assert_eq!(state_args["session"], "task-7");

    let (ok, click) = cli(
        data,
        &[
            "drive",
            "--session",
            "task-7",
            "click",
            "--element-token",
            "s1:3",
            "--ui-tree-revision",
            "10",
            "--highlight",
            "off",
        ],
    );
    assert!(!ok, "{click}");
    assert_eq!(click["error"]["code"], "stale_revision");
    assert_eq!(click["error"]["details"]["refusal"]["reason"], "changed");
    assert_eq!(args_for("click")["ui_tree_revision"], 10);

    let steps = r#"[{"click":{"name":"Save","role":"button"}},{"expect":{"text":"Saved"}}]"#;
    let (ok, batch) = cli(
        data,
        &[
            "drive",
            "run-steps",
            "--session",
            "task-7",
            "--pid",
            "51",
            "--window-id",
            "72",
            "--steps",
            steps,
            "--observe",
            "{}",
        ],
    );
    assert!(!ok, "{batch}");
    assert_eq!(batch["error"]["details"]["failed_step"], 1);
    assert_eq!(batch["error"]["details"]["steps"][0]["ok"], true);
    let args = args_for("run_steps");
    assert_eq!(args["steps"], serde_json::from_str::<Value>(steps).unwrap());
    assert_eq!(args["delivery_mode"], "background");
    assert_eq!(args["session"], "task-7");
}
