//! A tmux control client sees output for every window in its session. Keep one
//! read-only observer per session so pane metadata stays live across UI disconnects.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use core_engine::tmux::control::{
    parse_control_line_bytes, ControlModeEvent, TmuxPassthroughUnwrapper,
};
use core_engine::tmux::MouseModeState;
use core_engine::TmuxEngine;

use super::title_hub::{TitleHub, TitleIdentity, TitleStream};

struct PaneWatch {
    window_id: String,
    window_index: u32,
    title: TitleStream,
    mouse: MouseModeState,
    passthrough: TmuxPassthroughUnwrapper,
}

type Panes = Arc<Mutex<HashMap<String, PaneWatch>>>;

struct SessionWatch {
    panes: Panes,
    child: Arc<Mutex<Option<Child>>>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Drop for SessionWatch {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub(super) enum WindowTarget<'a> {
    Attached { id: &'a str, name: Option<&'a str> },
    Name(&'a str),
}

pub struct MouseModeWatchRegistry {
    sessions: Mutex<HashMap<String, SessionWatch>>,
    titles: TitleHub,
}

impl MouseModeWatchRegistry {
    pub fn new(titles: TitleHub) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            titles,
        }
    }

    /// Resolve a physical window once and serialize retirement with registrations.
    /// A tmux index or an Atmos window name can be reused immediately after kill.
    pub(super) fn kill_window(
        &self,
        tmux: &TmuxEngine,
        session: &str,
        target: WindowTarget<'_>,
        on_killed: impl FnOnce(&str),
    ) -> crate::Result<bool> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let windows = tmux.run_tmux_pub(&[
            "list-windows",
            "-a",
            "-F",
            "#{session_name}\t#{window_id}\t#{window_name}",
        ])?;
        let inventory = || {
            windows.lines().filter_map(|line| {
                let mut fields = line.splitn(3, '\t');
                Some((fields.next()?, fields.next()?, fields.next()?))
            })
        };
        let existing = inventory().find(|&(owner, id, name)| {
            owner == session
                && match target {
                    WindowTarget::Attached { id: expected, .. } => id == expected,
                    WindowTarget::Name(expected) => name == expected,
                }
        });
        let (window_id, window_name) = if let Some((_, id, name)) = existing {
            tmux.run_tmux_pub(&["kill-window", "-t", id])?;
            (id, name)
        } else if let WindowTarget::Attached {
            id,
            name: Some(name),
        } = target
        {
            // A moved or linked window is still alive. A replacement with the
            // same logical key owns its own hooks and side chats.
            if inventory().any(|(owner, live_id, live_name)| {
                live_id == id || (owner == session && live_name == name)
            }) {
                return Ok(false);
            }
            (id, name)
        } else {
            return Ok(false);
        };
        if let Some(watch) = sessions.get(session) {
            let mut panes = watch.panes.lock().unwrap_or_else(|e| e.into_inner());
            panes.retain(|_, pane| {
                if pane.window_id == window_id {
                    pane.title.retire();
                    return false;
                }
                true
            });
            if panes.is_empty() {
                drop(panes);
                sessions.remove(session);
            }
        }
        // tmux permits duplicate names. When the old window was still live,
        // another physical window may already own the same logical pane key.
        if !inventory()
            .any(|(owner, id, name)| owner == session && id != window_id && name == window_name)
        {
            on_killed(window_name);
        }
        Ok(true)
    }

    pub fn ensure_for_pane(
        &self,
        tmux: Arc<TmuxEngine>,
        session: &str,
        index: u32,
        pane_id: String,
        identity: TitleIdentity,
    ) -> io::Result<()> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        // Read before mutating registrations. display-message can succeed with
        // empty fields (or a default target) when the requested pane disappears.
        let metadata = tmux.run_tmux_pub(&[
            "display-message", "-p", "-t", &format!("={session}:{index}.0"),
            "#{pane_id}\t#{window_id}\t#{window_index}\t#{?#{==:#{pane_title},#{host}},,#{pane_title}}",
        ]).map_err(io::Error::other)?;
        let mut fields = metadata.splitn(4, '\t');
        let physical = fields.next();
        let window_id = fields.next().unwrap_or_default();
        if physical != Some(pane_id.as_str())
            || window_id.is_empty()
            || fields.next().and_then(|v| v.parse::<u32>().ok()) != Some(index)
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "tmux pane no longer occupies this window",
            ));
        }
        let native_title = fields.next().unwrap_or_default();
        let existing = sessions.get(session);
        let panes = existing.map(|w| w.panes.clone()).unwrap_or_default();
        {
            let mut locked = panes.lock().unwrap_or_else(|e| e.into_inner());
            locked.retain(|id, pane| {
                if id != &pane_id && pane.window_index == index {
                    pane.title.retire();
                    return false;
                }
                true
            });
            if let Some(pane) = locked.get_mut(&pane_id) {
                pane.title.rebind(identity);
                pane.window_index = index;
                pane.window_id = window_id.to_owned();
            } else {
                let title = self.titles.begin_stream(identity, &pane_id);
                if !native_title.is_empty()
                    && tmux
                        .get_pane_current_command(session, index)
                        .is_ok_and(|cmd| !cmd.is_empty() && !core_engine::is_shell_command(&cmd))
                {
                    title.restore_native_title(native_title);
                }
                let pane = PaneWatch {
                    window_id: window_id.to_owned(),
                    window_index: index,
                    title,
                    mouse: tmux
                        .get_pane_mouse_tracking_by_id(&pane_id)
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                    passthrough: TmuxPassthroughUnwrapper::default(),
                };
                locked.insert(pane_id, pane);
            }
        }
        if existing.is_none_or(|w| {
            w.reader
                .as_ref()
                .is_none_or(thread::JoinHandle::is_finished)
        }) {
            let watch = start_watch(tmux, session, panes)?;
            sessions.insert(session.to_owned(), watch);
        }
        Ok(())
    }

    pub fn stop_all(&self) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

fn spawn_observer(tmux: &TmuxEngine, session: &str) -> io::Result<(Child, ChildStdout)> {
    let mut child = Command::new(core_engine::tmux::tmux_bin_for_engine())
        .args([
            "-u",
            "-C",
            "-f",
            "/dev/null",
            "-S",
            &tmux.socket_file_path(),
            "attach-session",
            "-f",
            "ignore-size,read-only",
            "-t",
            &format!("={session}"),
        ])
        .env("TERM", "xterm-256color")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("observer stdout piped");
    Ok((child, stdout))
}

fn start_watch(tmux: Arc<TmuxEngine>, session: &str, panes: Panes) -> io::Result<SessionWatch> {
    let session = session.to_owned();
    let (child, mut stdout) = spawn_observer(&tmux, &session)?;
    let child = Arc::new(Mutex::new(Some(child)));
    let mut watch = SessionWatch {
        panes: panes.clone(),
        child: child.clone(),
        reader: None,
    };
    let (ready, started) = mpsc::sync_channel(1);
    watch.reader = Some(
        thread::Builder::new()
            .name(format!("atmos-pane-observer-{session}"))
            .spawn(move || {
                loop {
                    read_output(&tmux, &session, &panes, stdout, &ready);
                    // The final window-close may be absent when a master session exits.
                    let mut registered = panes.lock().unwrap_or_else(|e| e.into_inner());
                    retire_absent_panes(&tmux, &session, &mut registered);
                    if registered.is_empty() {
                        return;
                    }
                    for pane in registered.values_mut() {
                        // Never join a partial OSC or DCS across two control clients.
                        pane.title.reset_decoder();
                        pane.passthrough = TmuxPassthroughUnwrapper::default();
                    }
                    drop(registered);
                    loop {
                        let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
                        let Some(current) = child.as_mut() else {
                            return;
                        };
                        let _ = current.kill();
                        let _ = current.wait();
                        if let Ok((next, output)) = spawn_observer(&tmux, &session) {
                            *current = next;
                            stdout = output;
                            break;
                        }
                        drop(child);
                        thread::sleep(Duration::from_millis(250));
                    }
                }
            })?,
    );
    started
        .recv_timeout(Duration::from_secs(3))
        .map_err(|e| io::Error::other(format!("tmux observer did not attach: {e}")))?;
    Ok(watch)
}

/// A close notification also fires for removing a *link* to a live master
/// window when a per-browser client session is killed. Only retire a missing
/// physical pane from the workspace's own inventory.
fn retire_absent_panes(tmux: &TmuxEngine, session: &str, panes: &mut HashMap<String, PaneWatch>) {
    // Listing the server distinguishes a successfully observed missing session
    // from a transient inventory error that must leave known panes intact.
    let Ok(inventory) =
        tmux.run_tmux_pub(&["list-panes", "-a", "-F", "#{session_name}\t#{pane_id}"])
    else {
        return;
    };
    let current: HashSet<_> = inventory
        .lines()
        .filter_map(|line| {
            let (owner, id) = line.split_once('\t')?;
            (owner == session).then_some(id)
        })
        .collect();
    panes.retain(|id, pane| {
        if current.contains(id.as_str()) {
            return true;
        }
        pane.title.retire();
        false
    });
}

fn read_output(
    tmux: &TmuxEngine,
    session: &str,
    panes: &Panes,
    stdout: ChildStdout,
    ready: &mpsc::SyncSender<()>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        if !matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            break;
        }
        if line.starts_with(b"%session-changed ") {
            let _ = ready.try_send(());
        }
        let (pane_id, data) = match parse_control_line_bytes(&line) {
            Some(
                ControlModeEvent::Output { pane_id, data }
                | ControlModeEvent::ExtendedOutput { pane_id, data, .. },
            ) => (pane_id, data),
            Some(ControlModeEvent::Notification(notification)) => {
                if let Some(window_id) = notification
                    .strip_prefix("%unlinked-window-close ")
                    .or_else(|| notification.strip_prefix("%window-close "))
                {
                    let mut panes = panes.lock().unwrap_or_else(|e| e.into_inner());
                    if panes.values().any(|pane| pane.window_id == window_id) {
                        retire_absent_panes(tmux, session, &mut panes);
                    }
                }
                continue;
            }
            Some(ControlModeEvent::Exit(_)) => break,
            _ => continue,
        };
        let mut panes = panes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pane) = panes.get_mut(&pane_id) {
            let bytes = pane.passthrough.push(&data);
            pane.title.observe(&bytes);
            if pane.mouse.observe_bytes(&bytes) {
                let _ = tmux.set_pane_mouse_tracking_by_id(&pane_id, &pane.mouse);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::terminal::ProgramState;
    use std::time::Instant;

    struct ServerGuard(Arc<TmuxEngine>);
    impl Drop for ServerGuard {
        fn drop(&mut self) {
            let _ = self.0.run_tmux_pub(&["kill-server"]);
        }
    }

    #[tokio::test]
    async fn destroy_kills_attached_window_after_its_index_is_reused() {
        use crate::service::terminal::{TerminalKind, TerminalService};
        if !TmuxEngine::check_installed() {
            return;
        }
        let dir = tempfile::Builder::new()
            .prefix("atms")
            .tempdir_in("/tmp")
            .unwrap();
        let engine = Arc::new(TmuxEngine::with_socket_dir(dir.path().to_owned()));
        let _guard = ServerGuard(engine.clone());
        engine
            .run_tmux_pub(&[
                "new-session",
                "-d",
                "-s",
                "observed",
                "-n",
                "keep",
                "sleep",
                "30",
            ])
            .unwrap();
        let old = engine
            .run_tmux_pub(&[
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{window_id}",
                "-t",
                "observed:3",
                "-n",
                "source",
                "sleep",
                "30",
            ])
            .unwrap();
        let mut service = TerminalService::with_tmux_engine(engine.clone());
        service.titles = TitleHub::start(dir.path().join("titles.json"));
        service.mouse_mode_watches = Arc::new(MouseModeWatchRegistry::new(service.titles.clone()));
        let (_output, _) = service
            .attach_to_tmux_window(
                "client-id".into(),
                "ws".into(),
                "observed".into(),
                3,
                None,
                80,
                24,
                true,
                None,
                None,
                Some("source".into()),
                None,
                TerminalKind::Standard,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        // Once destroy has sent Close and yielded, recycle the attached index.
        let (destroyed, replacement) = tokio::join!(biased;
            service.destroy_session("client-id"),
            async {
                engine.run_tmux_pub(&["move-window", "-s", "=observed:3", "-t", "observed:5"]).unwrap();
                engine.run_tmux_pub(&["rename-window", "-t", &old, "moved"]).unwrap();
                engine.run_tmux_pub(&["new-window", "-d", "-P", "-F", "#{window_id}", "-t", "observed:3", "-n", "source", "sleep", "30"]).unwrap()
            }
        );
        destroyed.unwrap();
        let ids = engine
            .run_tmux_pub(&["list-windows", "-t", "=observed:", "-F", "#{window_id}"])
            .unwrap();
        assert!(!ids.lines().any(|id| id == old));
        assert!(ids.lines().any(|id| id == replacement));
    }

    #[test]
    fn one_observer_tracks_hidden_panes_and_actual_close_on_an_isolated_socket() {
        if !TmuxEngine::check_installed() {
            return;
        }
        let dir = tempfile::Builder::new()
            .prefix("atms")
            .tempdir_in("/tmp")
            .unwrap();
        let engine = Arc::new(TmuxEngine::with_socket_dir(dir.path().to_owned()));
        let _guard = ServerGuard(engine.clone());
        engine
            .run_tmux_pub(&[
                "new-session",
                "-d",
                "-s",
                "observed",
                "-n",
                "visible",
                "sleep",
                "30",
            ])
            .unwrap();
        let reporter = r#"
            BEGIN { system("stty -echo"); printf "\033]2;π - My topic - project\007"; fflush() }
            NR == 1 { printf "\033]7501;state=working:app=example\007"; fflush() }
            NR == 2 { printf "\033Ptmux;\033\033]7501;state=blo"; fflush() }
            NR == 3 { printf "cked:kind=question:app=example\007\033\\"; fflush() }
        "#;
        let id = engine
            .run_tmux_pub(&[
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                "observed",
                "-n",
                "hidden",
                "awk",
                reporter,
            ])
            .unwrap();
        let start = Instant::now();
        while engine
            .run_tmux_pub(&["display-message", "-p", "-t", &id, "#{pane_title}"])
            .unwrap()
            != "π - My topic - project"
        {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "TUI did not set its initial native title"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let index = engine
            .run_tmux_pub(&["display-message", "-p", "-t", &id, "#{window_index}"])
            .unwrap()
            .parse()
            .unwrap();
        // A native split may be active while Atmos is attached to the first pane.
        engine
            .run_tmux_pub(&["split-window", "-t", &id, "sleep", "30"])
            .unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let registry = MouseModeWatchRegistry::new(hub.clone());
        let identity = |session: &str| TitleIdentity {
            workspace_id: "ws".into(),
            tmux_window_name: "hidden".into(),
            tmux_window_index: Some(index),
            session_id: session.into(),
        };
        let (_, mut events) = hub.status_feed();
        let mut next = || {
            let start = Instant::now();
            loop {
                if let Ok(crate::service::terminal::TerminalStatusEvent::Program(event)) =
                    events.try_recv()
                {
                    break event;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(3),
                    "missing metadata edge"
                );
                thread::sleep(Duration::from_millis(10));
            }
        };

        registry
            .ensure_for_pane(
                engine.clone(),
                "observed",
                index,
                id.clone(),
                identity("original"),
            )
            .unwrap();
        engine
            .run_tmux_pub(&["send-keys", "-t", &id, "Enter"])
            .unwrap();
        let working = next();
        assert_eq!(working.program_status.unwrap().state, ProgramState::Working);
        assert_eq!(working.session_title.as_deref(), Some("My topic"));
        registry
            .ensure_for_pane(
                engine.clone(),
                "observed",
                index,
                id.clone(),
                identity("resumed"),
            )
            .unwrap();
        assert_eq!(hub.lookup("ws", "hidden").unwrap().session_id, "resumed");
        assert!(registry
            .ensure_for_pane(
                engine.clone(),
                "observed",
                index,
                "%999999".into(),
                identity("missing")
            )
            .is_err());
        {
            let sessions = registry.sessions.lock().unwrap();
            let mut panes = sessions.get("observed").unwrap().panes.lock().unwrap();
            let bad_dir = dir.path().join("file");
            std::fs::write(&bad_dir, b"").unwrap();
            retire_absent_panes(
                &TmuxEngine::with_socket_dir(bad_dir),
                "observed",
                &mut panes,
            );
            assert!(panes.contains_key(&id));
        }
        assert_eq!(
            hub.lookup("ws", "hidden")
                .unwrap()
                .program_status
                .unwrap()
                .app
                .as_deref(),
            Some("example")
        );
        assert_eq!(
            engine
                .run_tmux_pub(&["list-clients", "-t", "observed", "-F", "#{client_name}"])
                .unwrap()
                .lines()
                .count(),
            1
        );
        // Disconnecting Atmos' actual linked browser session emits %window-close
        // even though its source window remains alive in the master session.
        engine
            .create_window_client_session("observed", index, "browser", 80, 24)
            .unwrap();
        engine
            .run_tmux_pub(&["kill-session", "-t", "=browser"])
            .unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(
            hub.lookup("ws", "hidden").unwrap().session_title.as_deref(),
            Some("My topic")
        );
        // A failed control client must resume observation without a new web attach.
        let client = engine
            .run_tmux_pub(&["list-clients", "-t", "observed", "-F", "#{client_name}"])
            .unwrap();
        let pid = engine
            .run_tmux_pub(&["list-clients", "-t", "observed", "-F", "#{client_pid}"])
            .unwrap();
        engine
            .run_tmux_pub(&["detach-client", "-t", &client])
            .unwrap();
        let start = Instant::now();
        loop {
            let current = engine
                .run_tmux_pub(&["list-clients", "-t", "observed", "-F", "#{client_pid}"])
                .unwrap();
            if !current.is_empty() && current != pid {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "observer did not reconnect"
            );
            thread::sleep(Duration::from_millis(10));
        }
        engine
            .run_tmux_pub(&["send-keys", "-t", &id, "Enter"])
            .unwrap();
        thread::sleep(Duration::from_millis(10));
        engine
            .run_tmux_pub(&["send-keys", "-t", &id, "Enter"])
            .unwrap();
        let blocked = next();
        assert_eq!(blocked.program_status.unwrap().state, ProgramState::Blocked);
        assert_eq!(blocked.session_id, "resumed");
        let new_index = index + 4;
        engine
            .run_tmux_pub(&[
                "move-window",
                "-s",
                &id,
                "-t",
                &format!("observed:{new_index}"),
            ])
            .unwrap();
        engine
            .run_tmux_pub(&["rename-window", "-t", &id, "moved"])
            .unwrap();
        registry
            .ensure_for_pane(
                engine.clone(),
                "observed",
                new_index,
                id.clone(),
                TitleIdentity {
                    tmux_window_index: Some(new_index),
                    tmux_window_name: "moved".into(),
                    ..identity("third")
                },
            )
            .unwrap();
        assert_eq!(next().program_status, None);
        assert!(hub.lookup("ws", "hidden").is_none());
        let moved = hub.lookup("ws", "moved").unwrap();
        assert_eq!(moved.program_status.unwrap().state, ProgramState::Blocked);
        assert_eq!(moved.session_title.as_deref(), Some("My topic"));
        assert_eq!(moved.session_id, "third");
        assert!(!registry
            .kill_window(
                &engine,
                "observed",
                WindowTarget::Name("hidden"),
                |_| panic!("missing target")
            )
            .unwrap());
        assert!(registry
            .kill_window(&engine, "observed", WindowTarget::Name("moved"), |_| {})
            .unwrap());
        assert_eq!(next().program_status, None);
        assert!(hub.lookup("ws", "moved").is_none());
    }
}
