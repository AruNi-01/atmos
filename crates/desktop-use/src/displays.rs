//! The native driver owns virtual-display teardown, but its list and remove
//! calls address every display in the daemon. Bind each returned ID to the
//! creating Atmos session across one-shot CLI processes.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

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

fn display_id(value: &Value) -> Option<u32> {
    u32::try_from(value.get("display_id")?.as_u64()?).ok()
}

pub(crate) fn call(
    dir: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
    invoke: impl Fn(&str, &Value) -> Result<Value, String>,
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
    invoke: impl Fn(&str, &Value) -> Result<Value, String>,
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
    let mut result = invoke(tool, args)?;
    if crate::engine_protocol::engine_failure_code(&result).is_some() {
        return Ok(result);
    }
    if socket_generation(socket)? != generation {
        return Err("Display daemon changed during the operation.".into());
    }
    match op {
        "create" => {
            let id = display_id(&result).ok_or("Created display has no identifier.")?;
            let serial = serial_for(id);
            if serial == 0 {
                // Native session teardown reclaims it if it still exists.
                return Err("Created display has no verifiable serial number.".into());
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
    let persist = || -> Result<(), String> {
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file_mut(), &state).map_err(|e| e.to_string())?;
        file.persist(&path).map_err(|e| e.to_string())?;
        Ok(())
    };
    if let Err(error) = persist() {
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
                |_, _| Ok(json!({"display_id":id})),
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
                |_, _| Ok(json!({"displays":[{"display_id":42},{"display_id":51}]})),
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
                |_, _| panic!("must never send remove for another owner's display"),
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
            |_, _| Ok(json!({"ended":true})),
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
            |_, _| Ok(json!({"removed":true})),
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
            |tool, args| {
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
    fn registration_failure_never_removes_an_unknown_or_reused_display() {
        for initial in [0, 7001] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("test.sock");
            let _daemon = UnixListener::bind(&socket).unwrap();
            let serial = Cell::new(initial);
            let error = call_with_serial(
                dir.path(),
                &socket,
                "agent_display",
                &json!({"action":"create","session":"work"}),
                |_| serial.replace(7002),
                |_, args| {
                    assert_eq!(
                        args["action"], "create",
                        "reused display must remain intact"
                    );
                    fs::create_dir(dir.path().join("display-owners.json")).unwrap();
                    Ok(json!({"display_id":71}))
                },
            )
            .unwrap_err();
            if initial == 0 {
                assert!(error.contains("verifiable serial"));
            } else {
                assert!(error.contains("Saving display ownership"));
            }
        }
    }
}
