//! Every call to the system's `git`, and to the build, goes through here.
//!
//! A child never waits on a credential prompt (`GIT_TERMINAL_PROMPT=0`,
//! stdin null, ssh in batch mode), its output is captured or streamed, and
//! a call that outlives its timeout is killed. Errors are plain strings that
//! name the command and carry its trimmed stderr.

use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// A call that talks to the remote and should be quick (`ls-remote`).
pub const NETWORK: Duration = Duration::from_secs(30);
/// A call on the local repository.
pub const LOCAL: Duration = Duration::from_secs(60);
/// A fetch of a branch's new commits.
pub const FETCH: Duration = Duration::from_secs(120);
/// A call that may move a lot of data (a clone, a checkout that fetches the
/// blobs a partial clone left out).
pub const LONG: Duration = Duration::from_secs(30 * 60);

struct Line {
    err: bool,
    text: String,
}

/// Read `r` and send its lines (split at `\n`, and at `\r` when `split_cr`:
/// git's progress meter redraws one line).
fn pump(mut r: impl Read + Send + 'static, err: bool, split_cr: bool, tx: Sender<Line>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut cur: Vec<u8> = Vec::new();
        let flush = |cur: &mut Vec<u8>| {
            if cur.last() == Some(&b'\r') {
                cur.pop();
            }
            let text = String::from_utf8_lossy(cur).into_owned();
            cur.clear();
            // The receiver is gone after a timeout: nothing to do.
            tx.send(Line { err, text }).is_ok()
        };
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                if b == b'\n' || (split_cr && b == b'\r') {
                    if (!split_cr || !cur.is_empty()) && !flush(&mut cur) {
                        return;
                    }
                    cur.clear();
                } else {
                    cur.push(b);
                }
            }
        }
        if !cur.is_empty() {
            flush(&mut cur);
        }
    });
}

fn spawn_error(cmd: &Command, e: std::io::Error) -> String {
    let prog = cmd.get_program().to_string_lossy().into_owned();
    if e.kind() == std::io::ErrorKind::NotFound {
        if prog == "git" {
            "git was not found on PATH: install git and try again".into()
        } else {
            format!("`{prog}` was not found")
        }
    } else {
        format!("cannot run `{prog}`: {e}")
    }
}

/// Run `cmd` (stdin null, both outputs piped), handing each output line to
/// `on_line(is_stderr, line)` as it arrives. A `timeout` kills the child.
pub(crate) fn exec(
    cmd: &mut Command,
    what: &str,
    timeout: Option<Duration>,
    split_cr: bool,
    on_line: &mut dyn FnMut(bool, &str),
) -> Result<ExitStatus, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| spawn_error(cmd, e))?;
    let (tx, rx) = mpsc::channel();
    if let Some(o) = child.stdout.take() {
        pump(o, false, split_cr, tx.clone());
    }
    if let Some(e) = child.stderr.take() {
        pump(e, true, split_cr, tx.clone());
    }
    drop(tx);
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut status = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(l) => on_line(l.err, &l.text),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if status.is_none() {
            status = child
                .try_wait()
                .map_err(|e| format!("{what}: cannot wait for the process: {e}"))?;
        }
        if status.is_some() {
            // Output still in the pipes (a grandchild may hold them open
            // for good, so the drain is bounded).
            while let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
                on_line(l.err, &l.text);
            }
            break;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{what} timed out after {} s",
                timeout.map_or(0, |t| t.as_secs())
            ));
        }
    }
    match status {
        Some(s) => Ok(s),
        None => child
            .wait()
            .map_err(|e| format!("{what}: cannot wait for the process: {e}")),
    }
}

/// `git -C <dir> <args>` with the environment that keeps it from prompting.
pub(crate) fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        // No helper window either: an empty GIT_ASKPASS stops git before it
        // looks at core.askPass and SSH_ASKPASS, and Git Credential Manager
        // is told not to open one. Stored credentials still work.
        .env("GIT_ASKPASS", "")
        .env("GCM_INTERACTIVE", "never")
        // `git status` must not take the index lock of a checkout someone
        // (or an agent) is committing in.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd
}

fn describe(dir: &Path, args: &[&str]) -> String {
    format!("git -C {} {}", dir.display(), args.join(" "))
}

struct Captured {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn capture(dir: &Path, args: &[&str], timeout: Duration) -> Result<Captured, String> {
    let label = describe(dir, args);
    let (mut stdout, mut stderr) = (String::new(), String::new());
    let status = exec(
        &mut command(dir, args),
        &label,
        Some(timeout),
        false,
        &mut |is_err, line| {
            let to = if is_err { &mut stderr } else { &mut stdout };
            if !to.is_empty() {
                to.push('\n');
            }
            to.push_str(line);
        },
    )?;
    Ok(Captured {
        status,
        stdout,
        stderr,
    })
}

/// Run git and return its stdout (trailing whitespace trimmed). Fails when
/// git exits non-zero, with the command and its stderr in the message.
pub fn git(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let c = capture(dir, args, timeout)?;
    if c.status.success() {
        Ok(c.stdout.trim_end().to_string())
    } else {
        let why = c.stderr.trim();
        Err(format!(
            "{} failed ({}){}{}",
            describe(dir, args),
            c.status,
            if why.is_empty() { "" } else { ": " },
            why
        ))
    }
}

/// Run git for its exit status: `true` on success, `false` on any non-zero
/// exit (`cat-file -e`, `merge-base --is-ancestor`). Spawn failures and
/// timeouts are errors.
pub fn git_ok(dir: &Path, args: &[&str], timeout: Duration) -> Result<bool, String> {
    Ok(capture(dir, args, timeout)?.status.success())
}

/// The URL `origin` points to.
pub fn remote_url(dir: &Path) -> Result<String, String> {
    git(dir, &["remote", "get-url", "origin"], LOCAL)
}

/// `git clone` into `dest`, with git's progress meter forwarded to
/// `progress` (at most a couple of lines a second).
pub(crate) fn clone(
    cwd: &Path,
    url: &str,
    channel: &str,
    dest: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let dest_s = dest.to_string_lossy();
    let args = [
        "clone",
        "--progress",
        "--filter=blob:none",
        "--single-branch",
        "--branch",
        channel,
        "--",
        url,
        &dest_s,
    ];
    let label = describe(cwd, &args);
    let mut last = Instant::now() - Duration::from_secs(10);
    let mut tail: Vec<String> = Vec::new();
    let status = exec(
        &mut command(cwd, &args),
        &label,
        Some(LONG),
        true,
        &mut |_, line| {
            if tail.len() == 10 {
                tail.remove(0);
            }
            tail.push(line.to_string());
            let done = line.ends_with("done.") || line.ends_with("done");
            if done || last.elapsed() >= Duration::from_millis(500) {
                last = Instant::now();
                progress(line);
            }
        },
    )?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label} failed ({status}):\n{}", tail.join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_call_past_its_timeout_is_killed() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let t = Instant::now();
        let e = exec(
            &mut cmd,
            "sleeper",
            Some(Duration::from_millis(300)),
            false,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn lines_arrive_split_by_stream() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo one; echo two >&2; printf 'a\\rb\\n'"]);
        let mut seen = Vec::new();
        let s = exec(&mut cmd, "t", None, true, &mut |e, l| {
            seen.push((e, l.to_string()))
        })
        .unwrap();
        assert!(s.success());
        assert!(seen.contains(&(false, "one".into())));
        assert!(seen.contains(&(true, "two".into())));
        assert!(seen.contains(&(false, "a".into())) && seen.contains(&(false, "b".into())));
    }

    #[test]
    fn a_missing_program_is_said_plainly() {
        let mut cmd = Command::new("trino-no-such-program");
        let e = exec(&mut cmd, "x", None, false, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("was not found"), "{e}");
    }
}
