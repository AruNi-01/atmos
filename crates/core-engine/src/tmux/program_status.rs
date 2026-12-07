//! Answer OSC 7501 at the application PTY. A control client sees tmux's pane
//! output only *after* tmux has answered DA1, which is too late for a program
//! that uses DA1 as the end of its capability probe.
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::thread;

use nix::sys::termios::{cfmakeraw, tcgetattr, tcsetattr, SetArg, Termios};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use signal_hook::iterator::Signals;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const PANE_ARG: &str = "--atmos-terminal-pty";
static HOST: OnceLock<PathBuf> = OnceLock::new();

/// Called before the host starts Tokio. Pane children run just the PTY pump;
/// other binaries embedding core-engine do not implicitly become pane hosts.
pub fn init_or_run_pane() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(PANE_ARG.as_ref()) {
        let code = run_pane(args)?;
        std::process::exit(code);
    }
    let _ = HOST.set(std::env::current_exe()?);
    Ok(())
}

pub(super) fn pane_command_prefix() -> Option<[String; 2]> {
    Some([HOST.get()?.to_str()?.to_owned(), PANE_ARG.to_owned()])
}

struct TerminalMode(Termios);

impl Drop for TerminalMode {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), SetArg::TCSANOW, &self.0);
    }
}

fn terminal_size() -> io::Result<PtySize> {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // TIOCGWINSZ writes exactly one winsize structure to this pointer.
    if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut size) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(PtySize {
        rows: size.ws_row,
        cols: size.ws_col,
        pixel_width: size.ws_xpixel,
        pixel_height: size.ws_ypixel,
    })
}

fn run_pane(mut argv: impl Iterator<Item = OsString>) -> Result<i32, Box<dyn std::error::Error>> {
    let mut command = match argv.next() {
        Some(program) => CommandBuilder::new(program),
        None => CommandBuilder::new_default_prog(),
    };
    command.args(argv);
    command.cwd(std::env::current_dir()?);
    let mut resize = Signals::new([libc::SIGWINCH])?;

    let outer_mode = tcgetattr(io::stdin())?;
    let pair = native_pty_system().openpty(terminal_size()?)?;
    if let Some(tty) = pair.master.tty_name() {
        let inner = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOCTTY)
            .open(&tty)?;
        tcsetattr(inner, SetArg::TCSANOW, &outer_mode)?;
        if let Some(pane) = std::env::var_os("TMUX_PANE") {
            let _ = Command::new(super::install::tmux_bin_for_engine())
                .args(["set-option", "-p", "-t"])
                .arg(&pane)
                .arg("@atmos_inner_tty")
                .arg(tty)
                .args([";", "set-option", "-p", "-t"])
                .arg(pane)
                .arg("@atmos_pty_pid")
                .arg(std::process::id().to_string())
                .output();
        }
    }

    let mut raw = outer_mode.clone();
    cfmakeraw(&mut raw);
    tcsetattr(io::stdin(), SetArg::TCSANOW, &raw)?;
    let _restore = TerminalMode(outer_mode);
    let mut output = pair.master.try_clone_reader()?;
    let mut input = pair.master.take_writer()?;
    let master_fd = pair
        .master
        .as_raw_fd()
        .ok_or_else(|| io::Error::other("missing PTY master fd"))?;
    // The master is alive here. Make an owned duplicate for protocol replies
    // so a user's large paste never holds a lock needed by the output reader.
    let mut replies =
        std::fs::File::from(unsafe { BorrowedFd::borrow_raw(master_fd) }.try_clone_to_owned()?);
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);

    // The inner PTY is the shell's controlling terminal. Its line discipline
    // delivers Ctrl-C / Ctrl-Z to its foreground job; the outer tty is raw.
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut input);
    });
    thread::spawn(move || {
        for _ in resize.forever() {
            if let Ok(size) = terminal_size() {
                let _ = pair.master.resize(size);
            }
        }
    });

    let stdout = io::stdout();
    let mut filter = QueryFilter::default();
    let mut chunk = [0; 16384];
    let mut forwarded = Vec::with_capacity(chunk.len());
    loop {
        let count = match output.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        forwarded.clear();
        filter.push(&chunk[..count], &mut forwarded, &mut replies)?;
        let mut out = stdout.lock();
        out.write_all(&forwarded)?;
        out.flush()?;
    }
    stdout.lock().write_all(&filter.prefix)?;
    Ok(child.wait()?.exit_code() as i32)
}

// The protocol defines OSC as ESC ] and ST as BEL or ESC \. Raw C1 bytes
// overlap UTF-8 continuation bytes and cannot introduce a query in a UTF-8 PTY.
// The fixed-size alternatives also recognize a tmux DCS passthrough envelope.
// Consuming the probe keeps newer tmux versions from answering it a second time.
const QUERIES: &[(&[u8], &[u8])] = &[
    (b"\x1b]7501;?\x07", b"\x1b]7501;?\x07"),
    (b"\x1b]7501;?\x1b\\", b"\x1b]7501;?\x1b\\"),
    (b"\x1bPtmux;\x1b\x1b]7501;?\x07\x1b\\", b"\x1b]7501;?\x07"),
    (
        b"\x1bPtmux;\x1b\x1b]7501;?\x1b\x1b\\\x1b\\",
        b"\x1b]7501;?\x1b\\",
    ),
];

#[derive(Default)]
struct QueryFilter {
    prefix: Vec<u8>,
    // An unrelated OSC, DCS, APC, PM or SOS is opaque until its terminator.
    string: Option<u8>,
    escaped: bool,
}

impl QueryFilter {
    fn push(
        &mut self,
        mut bytes: &[u8],
        out: &mut Vec<u8>,
        reply: &mut impl Write,
    ) -> io::Result<()> {
        while !bytes.is_empty() {
            if let Some(kind) = self.string {
                let byte = bytes[0];
                bytes = &bytes[1..];
                out.push(byte);
                if (kind == b']' && byte == 7)
                    || (self.escaped && byte == b'\\')
                    || matches!(byte, 0x18 | 0x1a)
                {
                    self.string = None;
                }
                self.escaped = byte == 0x1b && !self.escaped;
                continue;
            }
            if self.prefix.is_empty() {
                let start = bytes
                    .iter()
                    .position(|&byte| byte == 0x1b)
                    .unwrap_or(bytes.len());
                out.extend_from_slice(&bytes[..start]);
                bytes = &bytes[start..];
                if bytes.is_empty() {
                    break;
                }
            }
            self.prefix.push(bytes[0]);
            bytes = &bytes[1..];
            if let Some((_, answer)) = QUERIES.iter().find(|(query, _)| *query == self.prefix) {
                reply.write_all(answer)?;
                self.prefix.clear();
            } else if !QUERIES
                .iter()
                .any(|(query, _)| query.starts_with(&self.prefix))
            {
                let last = self.prefix[self.prefix.len() - 1];
                if let Some(&kind @ (b']' | b'P' | b'_' | b'^' | b'X')) = self.prefix.get(1) {
                    self.string = (!(kind == b']' && last == 7) && !matches!(last, 0x18 | 0x1a))
                        .then_some(kind);
                    self.escaped = last == 0x1b;
                }
                let next_escape = self.string.is_none() && last == 0x1b;
                out.extend_from_slice(&self.prefix[..self.prefix.len() - usize::from(next_escape)]);
                self.prefix.clear();
                if next_escape {
                    self.prefix.push(0x1b);
                }
            }
        }
        Ok(())
    }
}

/// tmux sees the outer PTY pump. Use the foreground process group of the
/// inner tty on demand, just as tmux does on an ordinary pane.
pub(super) fn foreground(tty: &str, cwd: bool) -> Option<String> {
    let output = Command::new("ps")
        .args(["-t", tty, "-o", "tpgid="])
        .output()
        .ok()?;
    let group: u32 = std::str::from_utf8(&output.stdout)
        .ok()?
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .find(|group| *group > 0)?;
    let pid = Pid::from_u32(group);
    let mut system = System::new();
    let refresh = ProcessRefreshKind::nothing()
        .without_tasks()
        .with_cwd(if cwd {
            UpdateKind::Always
        } else {
            UpdateKind::Never
        });
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh);
    let process = system.process(pid)?;
    if cwd {
        Some(process.cwd()?.to_string_lossy().into_owned())
    } else {
        Some(process.name().to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answers_split_queries_before_forwarding_da1_and_preserves_other_output() {
        for &(query, reply) in QUERIES {
            for split in 0..=query.len() {
                let mut filter = QueryFilter::default();
                let mut out = Vec::new();
                let mut replies = Vec::new();
                filter
                    .push(&query[..split], &mut out, &mut replies)
                    .unwrap();
                filter
                    .push(&query[split..], &mut out, &mut replies)
                    .unwrap();
                let other = b"\x1b[c\x1b]7501;state=working:app=codex\x07\x1b[31mtext\x1b[0m";
                filter.push(other, &mut out, &mut replies).unwrap();
                assert_eq!(replies, reply);
                assert_eq!(out, other);
            }
        }
    }

    #[test]
    fn opaque_strings_do_not_inject_a_terminal_reply() {
        let other =
            b"\x9d7501;?\x9c\xc3\x9d7501;?\x07\x1b_action\x1b]7501;?\x07\x1b\\\x1b]2;Title\x07";
        let mut out = Vec::new();
        let mut replies = Vec::new();
        QueryFilter::default()
            .push(other, &mut out, &mut replies)
            .unwrap();
        assert!(replies.is_empty());
        assert_eq!(out, other);
    }
}
