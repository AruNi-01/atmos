//! The native driver owns virtual-display teardown, but its list and remove
//! calls address every display in the daemon. Bind each returned ID to the
//! creating Atmos session across one-shot CLI processes.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGDisplaySerialNumber(display: u32) -> u32;
}

#[derive(Serialize, Deserialize)]
struct DisplayOwner {
    session: String,
    serial: u32,
}

#[derive(Serialize, Deserialize)]
struct DisplayOwners {
    socket: (u64, u64, u128),
    owners: BTreeMap<u32, DisplayOwner>,
}

fn socket_generation(socket: &Path) -> Result<(u64, u64, u128), String> {
    let metadata = fs::metadata(socket).map_err(|e| e.to_string())?;
    let created = metadata
        .created()
        .map_err(|e| e.to_string())?
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    Ok((metadata.dev(), metadata.ino(), created.as_nanos()))
}

// On macOS, a hard link to a Unix socket connects to the same listening vnode
// even if the daemon's public path is unlinked and rebound between CLI calls.
fn pin_socket(
    socket: &Path,
    generation: (u64, u64, u128),
) -> Result<(tempfile::TempDir, PathBuf), String> {
    let source = socket.canonicalize().map_err(|e| e.to_string())?;
    let temp = Path::new("/tmp");
    let parent = if fs::metadata(temp).is_ok_and(|metadata| metadata.dev() == generation.0) {
        temp
    } else {
        source.parent().ok_or("Missing display socket directory.")?
    };
    let directory = tempfile::Builder::new()
        .prefix("")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let endpoint = directory.path().join("s");
    SocketAddr::from_pathname(&endpoint).map_err(|e| e.to_string())?;
    fs::hard_link(&source, &endpoint).map_err(|e| e.to_string())?;
    let metadata = fs::symlink_metadata(&endpoint).map_err(|e| e.to_string())?;
    if !metadata.file_type().is_socket() || socket_generation(&endpoint)? != generation {
        return Err("The display socket changed before dispatch.".into());
    }
    Ok((directory, endpoint))
}

fn display_id(value: &Value) -> Option<u32> {
    u32::try_from(value.get("display_id")?.as_u64()?)
        .ok()
        .filter(|id| *id > 0)
}

fn save_owners(dir: &Path, state: &DisplayOwners) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer(file.as_file_mut(), state).map_err(|e| e.to_string())?;
    file.persist(dir.join("display-owners.json"))
        .map_err(|e| e.to_string())?;
    Ok(())
}

// Only the native session can safely reclaim a display whose ID or serial
// could not be established. Its other resources are released as well.
fn close_unattributed_create(
    dir: &Path,
    socket: &Path,
    state: &mut DisplayOwners,
    session: &str,
    reason: &str,
    invoke: &impl Fn(&str, &Value) -> Result<Value, String>,
) -> String {
    if socket_generation(socket).ok() != Some(state.socket) {
        return format!(
            "{reason}. The display daemon changed or disappeared before session cleanup."
        );
    }
    let end = invoke("end_session", &json!({"session":session})).and_then(|reply| {
        if let Some(error) = crate::engine_protocol::engine_payload_is_failure(&reply) {
            return Err(error);
        }
        crate::engine_protocol::confirm_session_end(&reply, session)
    });
    if let Err(error) = end {
        return format!("{reason}. Cleanup of display session {session:?} failed: {error}");
    }
    if socket_generation(socket).ok() != Some(state.socket) {
        return format!(
            "{reason}. The display daemon changed during cleanup of session {session:?}."
        );
    }
    let before = state.owners.len();
    state.owners.retain(|_, owner| owner.session != session);
    if before != state.owners.len() {
        if let Err(error) = save_owners(dir, state) {
            return format!("{reason}. Session {session:?} ended, but clearing its display records failed: {error}");
        }
    }
    format!("{reason}. Session {session:?} ended and released its resources.")
}

pub(crate) fn call(
    dir: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
    invoke: impl Fn(&Path, &str, &Value) -> Result<Value, String>,
) -> Result<Value, String> {
    // The driver assigns a new serial to every virtual display it creates.
    // CoreGraphics returns 0 for an unknown display and needs no TCC grant.
    call_with_serial(
        dir,
        socket,
        tool,
        args,
        |id| unsafe { CGDisplaySerialNumber(id) },
        invoke,
    )
}

fn call_with_serial(
    dir: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
    serial_for: impl Fn(u32) -> u32,
    dispatch: impl Fn(&Path, &str, &Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let session = args["session"].as_str().ok_or("missing display session")?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("display-owners.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let generation = socket_generation(socket)?;
    let path = dir.join("display-owners.json");
    let saved: Option<DisplayOwners> = match File::open(&path) {
        Ok(file) => Some(
            serde_json::from_reader(file)
                .map_err(|e| format!("cannot read display ownership: {e}"))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut state = saved
        .filter(|saved| saved.socket == generation)
        .unwrap_or_else(|| DisplayOwners {
            socket: generation,
            owners: BTreeMap::new(),
        });
    let op = args["action"].as_str().unwrap_or(tool);
    let owns = |id: u32| {
        state
            .owners
            .get(&id)
            .is_some_and(|owner| owner.session == session && owner.serial == serial_for(id))
    };
    if op == "remove" && !display_id(args).is_some_and(owns) {
        return Ok(
            json!({ "code": "display_not_owned", "message": "This session does not own that display." }),
        );
    }
    let (_directory, endpoint) = pin_socket(socket, generation).map_err(|error| {
        format!("Cannot bind the display operation to the current daemon: {error}")
    })?;
    let invoke = |tool: &str, args: &Value| {
        if socket_generation(socket).ok() != Some(generation) {
            return Err("Display daemon changed before dispatch.".into());
        }
        dispatch(&endpoint, tool, args)
    };
    let mut result = match invoke(tool, args) {
        Ok(result) => result,
        Err(error) if op == "create" => {
            return Err(close_unattributed_create(
                dir,
                socket,
                &mut state,
                session,
                &format!("Display creation was not confirmed: {error}"),
                &invoke,
            ));
        }
        Err(error) => return Err(error),
    };
    if crate::engine_protocol::engine_failure_code(&result).is_some() {
        return Ok(result);
    }
    if socket_generation(socket)? != generation {
        return Err("Display daemon changed during the operation.".into());
    }
    match op {
        "create" => {
            let Some(id) = display_id(&result) else {
                return Err(close_unattributed_create(
                    dir,
                    socket,
                    &mut state,
                    session,
                    "Created display has no identifier",
                    &invoke,
                ));
            };
            let mut serial = serial_for(id);
            // WindowServer can publish a new display shortly after create returns.
            for _ in 0..3 {
                if serial != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
                if socket_generation(socket)? != generation {
                    return Err("Display daemon changed while identifying its new display.".into());
                }
                serial = serial_for(id);
            }
            if serial == 0 {
                return Err(close_unattributed_create(
                    dir,
                    socket,
                    &mut state,
                    session,
                    "Created display has no verifiable serial number",
                    &invoke,
                ));
            }
            state.owners.insert(
                id,
                DisplayOwner {
                    session: session.to_owned(),
                    serial,
                },
            );
        }
        "remove" => {
            state
                .owners
                .remove(&display_id(args).ok_or("Display identifier is required.")?);
        }
        "list" => {
            let live = result
                .get_mut("displays")
                .and_then(Value::as_array_mut)
                .ok_or("Missing display list.")?;
            live.retain(|item| display_id(item).is_some_and(owns));
            return Ok(result);
        }
        "end_session" => {
            crate::engine_protocol::confirm_session_end(&result, session)?;
            let before = state.owners.len();
            state.owners.retain(|_, owner| owner.session != session);
            if state.owners.len() == before {
                return Ok(result);
            }
        }
        _ => return Err("Unknown display operation.".into()),
    }

    // Rename on the same filesystem, under the lock, so an interrupted write
    // cannot partially replace another session's ownership record.
    if let Err(error) = save_owners(dir, &state) {
        let still_ours = |id| {
            state
                .owners
                .get(&id)
                .is_some_and(|owner| owner.serial == serial_for(id))
        };
        if op == "create"
            && socket_generation(socket)? == generation
            && display_id(&result).is_some_and(still_ours)
        {
            let remove =
                json!({"action":"remove", "display_id":result["display_id"], "session":session});
            invoke("agent_display", &remove).and_then(|reply| {
                crate::engine_protocol::engine_payload_is_failure(&reply).map_or(Ok(()), Err)
            }).map_err(|e| format!("Saving display ownership failed ({error}); releasing the display also failed: {e}"))?;
        }
        return Err(format!("Saving display ownership failed: {error}"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::net::UnixListener;

    #[test]
    fn display_ownership_survives_cli_calls_but_not_a_daemon_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let generation = Cell::new(1u32);
        let serial = |id| generation.get() * 100 + id;
        let create = |owner, id| {
            call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"create","session":owner}),
                serial,
                |_, _, _| Ok(json!({"display_id":id})),
            )
            .unwrap();
        };
        let list = |owner| {
            call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"list","session":owner}),
                serial,
                |_, _, _| Ok(json!({"displays":[{"display_id":42},{"display_id":51}]})),
            )
            .unwrap()
        };
        let blocked = |owner, id| {
            call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"remove","session":owner,"display_id":id}),
                serial,
                |_, _, _| panic!("must never send remove for another owner's display"),
            )
            .unwrap()
        };

        create("first", 42);
        create("second", 51);
        assert_eq!(blocked("second", 42)["code"], "display_not_owned");
        assert_eq!(list("second")["displays"], json!([{"display_id":51}]));
        call_with_serial(
            dir.path(),
            &socket,
            "end_session",
            &json!({"session":"first"}),
            serial,
            |_, _, _| Ok(json!({"active":false,"session":"first"})),
        )
        .unwrap();
        assert!(list("first")["displays"].as_array().unwrap().is_empty());
        fs::remove_file(&socket).unwrap();
        let _new_daemon = UnixListener::bind(&socket).unwrap();
        assert_eq!(blocked("second", 51)["code"], "display_not_owned");
        create("third", 51);
        assert_eq!(blocked("second", 51)["code"], "display_not_owned");

        // After idle, a raw driver caller can reuse an ID without updating
        // the Atmos registry. Its CG display serial identifies the new display.
        generation.set(2);
        assert_eq!(blocked("third", 51)["code"], "display_not_owned");
        assert!(list("third")["displays"].as_array().unwrap().is_empty());
        create("fourth", 51);
        assert_eq!(blocked("third", 51)["code"], "display_not_owned");
        let removed = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"remove","session":"fourth","display_id":51}),
            serial,
            |_, _, _| Ok(json!({"removed":true})),
        )
        .unwrap();
        assert_eq!(removed["removed"], true);
        assert_eq!(blocked("fourth", 51)["code"], "display_not_owned");
    }

    #[test]
    fn failed_registration_removes_only_the_display_it_just_created() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let reclaimed = Cell::new(false);
        let error = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"create","session":"work"}),
            |_| 7001,
            |_, tool, args| {
                assert_eq!(tool, "agent_display");
                if args["action"] == "create" {
                    fs::create_dir(dir.path().join("display-owners.json")).unwrap();
                    Ok(json!({"display_id":71}))
                } else {
                    assert_eq!(
                        args,
                        &json!({"action":"remove","display_id":71,"session":"work"})
                    );
                    reclaimed.set(true);
                    Ok(json!({"display_id":71}))
                }
            },
        )
        .unwrap_err();
        assert!(reclaimed.get());
        assert!(error.contains("Saving display ownership"));
    }

    #[test]
    fn registration_failure_never_removes_a_reused_display() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let serial = Cell::new(7001);
        let error = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"create","session":"work"}),
            |_| serial.replace(7002),
            |_, _, args| {
                assert_eq!(
                    args["action"], "create",
                    "reused display must remain intact"
                );
                fs::create_dir(dir.path().join("display-owners.json")).unwrap();
                Ok(json!({"display_id":71}))
            },
        )
        .unwrap_err();
        assert!(error.contains("Saving display ownership"));
    }

    #[test]
    fn create_allows_windowserver_time_to_publish_the_serial() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let serial = Cell::new(0);
        let result = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"create","session":"work"}),
            |_| serial.replace(73),
            |_, tool, _| {
                assert_eq!(tool, "agent_display");
                Ok(json!({"display_id":15}))
            },
        )
        .unwrap();
        assert_eq!(result["display_id"], 15);
    }

    #[test]
    fn only_confirmed_teardown_after_incomplete_create_drops_the_owners_records() {
        for (create, end, should_clear) in [
            (json!({}), json!({"session":"owner","active":false}), true),
            (
                json!({"display_id":15}),
                json!({"session":"owner","active":false}),
                true,
            ),
            (json!({}), json!({"code":"session_cleanup_partial"}), false),
            (json!({}), json!({"active":false,"session":"peer"}), false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("test.sock");
            let _daemon = UnixListener::bind(&socket).unwrap();
            for (session, id) in [("owner", 8), ("peer", 9)] {
                call_with_serial(
                    dir.path(),
                    &socket,
                    "agent_display",
                    &json!({"action":"create","session":session}),
                    |_| 61,
                    |_, _, _| Ok(json!({"display_id":id})),
                )
                .unwrap();
            }
            let ended = Cell::new(false);
            let error = call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"create","session":"owner"}),
                |_| 0,
                |_, tool, args| match tool {
                    "agent_display" => {
                        assert_eq!(args["action"], "create");
                        Ok(create.clone())
                    }
                    "end_session" => {
                        assert_eq!(args["session"], "owner");
                        assert!(!ended.replace(true));
                        Ok(end.clone())
                    }
                    _ => unreachable!(),
                },
            )
            .unwrap_err();
            assert!(ended.get());
            assert_eq!(error.contains("ended and released"), should_clear);
            let saved: DisplayOwners = serde_json::from_reader(
                File::open(dir.path().join("display-owners.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(saved.owners.contains_key(&8), !should_clear);
            assert_eq!(saved.owners[&9].session, "peer");
        }
    }

    #[test]
    fn native_refusal_and_replaced_daemon_do_not_end_a_session_or_replay_creation() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let args = json!({"action":"create","session":"work"});
        let refused = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &args,
            |_| 0,
            |_, tool, _| {
                assert_eq!(tool, "agent_display");
                Ok(json!({"code":"invalid_size"}))
            },
        )
        .unwrap();
        assert_eq!(refused["code"], "invalid_size");
        let sent = Cell::new(false);
        let replacement = std::cell::RefCell::new(None);
        let error = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &args,
            |_| 0,
            |_, tool, _| {
                assert_eq!(tool, "agent_display");
                assert!(!sent.replace(true));
                fs::remove_file(&socket).unwrap();
                replacement.replace(Some(UnixListener::bind(&socket).unwrap()));
                Err("connection lost".into())
            },
        )
        .unwrap_err();
        assert!(error.contains("daemon changed"));
    }

    #[test]
    fn rejected_display_size_preserves_existing_displays_without_cleanup_or_retry() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _daemon = UnixListener::bind(&socket).unwrap();
        let owners = dir.path().join("display-owners.json");
        for (session, id) in [("work", 17), ("peer", 18)] {
            call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"create","session":session}),
                |_| 81,
                |_, _, _| Ok(json!({"display_id":id})),
            )
            .unwrap();
        }
        let before = fs::read(&owners).unwrap();
        let called = Cell::new(false);
        let native = "agent_display: width must be between 640 and 7680 pixels, got 1";
        let result = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"create","session":"work","width":1}),
            |_| 81,
            |_, tool, args| {
                assert_eq!(tool, "agent_display");
                assert_eq!(args["action"], "create");
                assert!(!called.replace(true));
                crate::engine_protocol::parse_tool_process_output(tool, Some(1), native, "")
            },
        )
        .unwrap();
        assert!(called.get());
        assert_eq!(
            crate::engine_protocol::engine_payload_is_failure(&result).as_deref(),
            Some(native)
        );
        assert_eq!(fs::read(owners).unwrap(), before);
    }

    #[test]
    fn cleanup_connects_to_the_original_listener_when_the_public_socket_is_rebound() {
        use std::cell::RefCell;
        use std::io::{ErrorKind, Read, Write};
        use std::os::unix::{fs::symlink, net::UnixStream};

        for symlinked in [false, true] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let actual = dir.path().join("driver.sock");
            let original = UnixListener::bind(&actual).unwrap();
            original.set_nonblocking(true).unwrap();
            let public = if symlinked {
                let public = dir.path().join("engine.sock");
                symlink(&actual, &public).unwrap();
                public
            } else {
                actual.clone()
            };
            let replacement = RefCell::new(None);
            let pinned = RefCell::new(PathBuf::new());
            let error = call_with_serial(
                dir.path(),
                &public,
                "agent_display",
                &json!({"action":"create","session":"shared-label"}),
                |_| 0,
                |endpoint, tool, args| {
                    assert_ne!(endpoint, public);
                    assert!(fs::symlink_metadata(endpoint)
                        .unwrap()
                        .file_type()
                        .is_socket());
                    assert_eq!(
                        fs::metadata(endpoint.parent().unwrap()).unwrap().mode() & 0o077,
                        0
                    );
                    if tool == "agent_display" {
                        pinned.replace(endpoint.to_owned());
                    } else {
                        assert_eq!(tool, "end_session");
                        assert_eq!(endpoint, pinned.borrow().as_path());
                        // Replace the public listener *after* the last generation check.
                        fs::remove_file(&actual).unwrap();
                        let new = UnixListener::bind(&actual).unwrap();
                        new.set_nonblocking(true).unwrap();
                        replacement.replace(Some(new));
                    }
                    let mut client = UnixStream::connect(endpoint).unwrap();
                    serde_json::to_writer(&mut client, args).unwrap();
                    client.flush().unwrap();
                    drop(client);
                    let (mut received, _) = original
                        .accept()
                        .expect("original daemon receives the call");
                    let mut text = String::new();
                    received.read_to_string(&mut text).unwrap();
                    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), *args);
                    Ok(if tool == "end_session" {
                        json!({"active":false,"session":"shared-label"})
                    } else {
                        json!({})
                    })
                },
            )
            .unwrap_err();
            assert!(error.contains("daemon changed during cleanup"), "{error}");
            assert_eq!(
                replacement
                    .into_inner()
                    .unwrap()
                    .accept()
                    .unwrap_err()
                    .kind(),
                ErrorKind::WouldBlock
            );
            assert!(!pinned.into_inner().exists());
        }
    }

    #[test]
    fn unpinnable_endpoint_cannot_allocate_a_display() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let socket = dir.path().join("not-a-socket");
        fs::write(&socket, []).unwrap();
        let error = call_with_serial(
            dir.path(),
            &socket,
            "agent_display",
            &json!({"action":"create","session":"work"}),
            |_| 0,
            |_, _, _| panic!("allocation must wait for a verified socket"),
        )
        .unwrap_err();
        assert!(error.contains("Cannot bind the display operation"));
    }
}
