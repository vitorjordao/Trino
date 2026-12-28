//! The process behind Play (the project's game, the scene player, the Web
//! server), started through cargo. Its output is read on two threads, so
//! the Console shows the build and the game's log as they happen, and its
//! end comes with the reason when it failed: a Play that "started" and
//! then showed nothing was a cargo error nobody read.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Lines the Console gets in one second at most (a game that logs every
/// frame must not bury the editor's own messages); error lines always
/// pass. The rest are counted.
const LINES_PER_SECOND: usize = 120;

/// Lines, and their bytes, that wait for a poll at most. The rest are counted
/// and dropped as they come: a program that prints without end costs the
/// editor neither its memory nor a frame, and it is never held by a full pipe.
const QUEUE_LINES: usize = 4000;
const QUEUE_BYTES: usize = 4 << 20;

/// What is kept of one line (output with no line breaks is one line).
const LINE_BYTES: usize = 16 << 10;

/// How long an ended process's last lines are waited for: the readers end
/// with the pipes, which something it started may still hold open.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// What an ended command left running may still be passing its last lines on
/// (`exec > >(tee bake.log)`): it is ended ([`GameProcess::leaves_nothing`])
/// once nothing came for this long, or at [`QUIETS`] times this if it never
/// stops printing.
#[cfg(unix)]
const QUIET: Duration = Duration::from_secs(1);
#[cfg(unix)]
const QUIETS: u32 = 10;

pub struct GameProcess {
    child: Child,
    /// What the toolbar and the toasts call it (`bongo-cooked`, `the scene
    /// player`).
    pub label: String,
    queue: Arc<Mutex<Queue>>,
    /// cargo has not started the program yet (it compiles, or waits for
    /// another cargo's lock).
    pub building: bool,
    /// How the line that ends the build starts: cargo's `Running`, or what
    /// [`GameProcess::ready_at`] named.
    ready: &'static str,
    /// A line for the editor, not for the Console, and whether it came
    /// ([`GameProcess::listen_for`]).
    signal: Option<&'static str>,
    pub heard: bool,
    first_error: Option<String>,
    last: Option<String>,
    /// What it left running is ended with it
    /// ([`GameProcess::leaves_nothing`]).
    leaves_nothing: bool,
    /// When it was seen to have ended, before it is reaped, and how long
    /// what it left may be quiet: [`QUIET`].
    #[cfg(unix)]
    over: Option<Instant>,
    #[cfg(unix)]
    quiet: Duration,
    /// Something still held the pipes when they were given up.
    cut: bool,
    /// It ended (reaped): its status and when, while the last lines are
    /// still read.
    ended: Option<(ExitStatus, Instant)>,
    /// How long the readers get to finish after it: [`LAST_WORDS`].
    last_words: Duration,
    /// The second being counted and the lines shown in it.
    window: (Instant, usize),
    /// Lines not shown since the last report.
    hidden: usize,
}

/// How a process ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Exit {
    pub ok: bool,
    /// `exit status: 101`, and the line that says why when it failed.
    pub summary: String,
    /// Something it started still held its output, and was not waited for
    /// any longer: its last lines may be missing.
    pub cut: bool,
}

/// What a [`GameProcess::poll`] saw.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Polled {
    /// New output, oldest first.
    pub lines: Vec<String>,
    /// Lines left out beyond [`LINES_PER_SECOND`], reported once a second.
    pub skipped: usize,
    pub exit: Option<Exit>,
}

/// The output between the threads that read it and the poll that shows it.
#[derive(Default)]
struct Queue {
    lines: VecDeque<String>,
    bytes: usize,
    /// Lines there was no room for.
    left_out: usize,
    /// The newest of them, while none was kept after it: the last thing a
    /// program says can be why it failed.
    last: Option<String>,
    /// How the lines start that the editor waits for.
    wanted: [&'static str; 2],
    /// When the newest line came.
    newest: Option<Instant>,
}

impl Queue {
    fn push(&mut self, line: String) {
        self.newest = Some(Instant::now());
        let room = |times: usize| {
            self.lines.len() < QUEUE_LINES * times && self.bytes < QUEUE_BYTES * times
        };
        // In a flood there is room left for the lines that matter.
        let matters = || {
            let text = line.trim_start();
            is_error(text) || self.wanted.iter().any(|w| text.starts_with(w))
        };
        if room(1) || (room(2) && matters()) {
            self.bytes += line.len();
            self.lines.push_back(line);
            self.last = None;
        } else {
            self.left_out += 1;
            self.last = Some(line);
        }
    }
}

fn lock(queue: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read `stream` to its end on a thread, whatever is in it: a reader that
/// stops early closes the pipe, and the program dies of its next line.
fn read_all(stream: impl Read + Send + 'static, queue: Arc<Mutex<Queue>>) {
    std::thread::spawn(move || {
        let mut stream = BufReader::new(stream);
        while let Some(line) = next_line(&mut stream) {
            lock(&queue).push(plain(line));
        }
    });
}

/// The next line without its end, cut at [`LINE_BYTES`].
fn next_line(stream: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    let mut len = None;
    loop {
        let part = match stream.fill_buf() {
            Ok(part) => part,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => &[],
        };
        if part.is_empty() {
            break;
        }
        let end = part.iter().position(|b| *b == b'\n');
        let text = &part[..end.unwrap_or(part.len())];
        let room = LINE_BYTES - line.len();
        line.extend_from_slice(&text[..text.len().min(room)]);
        *len.get_or_insert(0) += text.len();
        let read = text.len() + end.is_some() as usize;
        stream.consume(read);
        if end.is_some() {
            break;
        }
    }
    if len? > line.len() {
        line.extend_from_slice(" ...".as_bytes());
    } else if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some(String::from_utf8_lossy(&line).into_owned())
}

/// A line of cargo's or rustc's that says what went wrong.
pub fn is_error(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("error") || line.contains("panicked at")
}

/// `line` without terminal color codes (a person's `CARGO_TERM_COLOR =
/// always`, a game that colors its log): the Console shows text, and the
/// lines the editor looks for start with their words.
fn plain(line: String) -> String {
    if !line.contains('\u{1b}') {
        return line;
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            // A control sequence ends at its first letter-range byte.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// Start the process as the leader of its own group, so Stop reaches
/// everything it starts (cargo's compiler jobs, a game's helper). On Linux
/// it also dies with the editor: outside the terminal's group, Ctrl+C on
/// the editor would otherwise leave the game running.
#[cfg(unix)]
fn own_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
    #[cfg(target_os = "linux")]
    // SAFETY: `prctl` is async-signal-safe and changes only the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn own_group(_cmd: &mut Command) {}

/// End everything in the group `child` leads, itself too.
#[cfg(unix)]
fn kill_group(child: &Child) {
    // SAFETY: the child is this process's own, not yet reaped, and leads
    // the group `own_group` gave it: the id names nothing else.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
}

/// Whether `child` has ended, without reaping it: its id, and its group's,
/// are still its own. `None` when the system does not say.
#[cfg(unix)]
fn has_ended(child: &Child) -> Option<bool> {
    // SAFETY: zeroes are a `siginfo_t`, and `waitid` writes nothing else.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let id = child.id() as libc::id_t;
        (libc::waitid(libc::P_PID, id, &mut info, flags) == 0)
            .then_some(info.si_signo == libc::SIGCHLD)
    }
}

/// End `child` and what it started.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    kill_group(child);
    // cargo starts the game as its child there: the whole tree.
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
}

impl GameProcess {
    /// Start `cmd` (a cargo command) with its output piped to
    /// [`GameProcess::poll`].
    pub fn spawn(mut cmd: Command, label: impl Into<String>) -> std::io::Result<GameProcess> {
        own_group(&mut cmd);
        let mut child = cmd
            // Plain lines, and cargo's `Running` line whatever the
            // person's cargo configuration says.
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_TERM_QUIET", "false")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let ready = "Running `";
        let queue = Arc::new(Mutex::new(Queue {
            wanted: [ready; 2],
            ..Queue::default()
        }));
        if let Some(out) = child.stdout.take() {
            read_all(out, queue.clone());
        }
        if let Some(err) = child.stderr.take() {
            read_all(err, queue.clone());
        }
        Ok(GameProcess {
            child,
            label: label.into(),
            queue,
            building: true,
            ready,
            signal: None,
            heard: false,
            first_error: None,
            last: None,
            leaves_nothing: false,
            #[cfg(unix)]
            over: None,
            #[cfg(unix)]
            quiet: QUIET,
            cut: false,
            ended: None,
            last_words: LAST_WORDS,
            window: (Instant::now(), 0),
            hidden: 0,
        })
    }

    /// The build ends at a line that starts with `prefix` instead of
    /// cargo's `Running` (a tool cargo runs that builds on: `cargo xtask
    /// run web` serves long after xtask itself started).
    pub fn ready_at(mut self, prefix: &'static str) -> GameProcess {
        self.ready = prefix;
        lock(&self.queue).wanted[0] = prefix;
        self
    }

    /// Watch for the line `signal`: it sets [`heard`](Self::heard) and is
    /// not shown. (Looked for before a flood of lines is cut.)
    pub fn listen_for(mut self, signal: &'static str) -> GameProcess {
        self.signal = Some(signal);
        lock(&self.queue).wanted[1] = signal;
        self
    }

    /// What it started and left running ends when it does, not only when it
    /// is stopped (a tool run at every save must not leave a helper behind
    /// each time; a game may have opened the person's browser). What still
    /// passes its last lines on is waited for, a moment. A program
    /// that left the process group (a daemon does) is not found, and
    /// Windows has no group: there only [`GameProcess::stop`] ends a tree.
    pub fn leaves_nothing(mut self) -> GameProcess {
        self.leaves_nothing = true;
        self
    }

    /// Its status, once it has ended and, asked to leave nothing, what it
    /// left has said its last lines (`open`: the pipes are) or had its time.
    /// Until then it is not reaped: its id, and its group's, stay its own.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn reap(&mut self, open: bool) -> Option<ExitStatus> {
        #[cfg(unix)]
        if self.leaves_nothing {
            match has_ended(&self.child) {
                Some(true) => {
                    let over = *self.over.get_or_insert_with(Instant::now);
                    let heard = lock(&self.queue).newest.map_or(over, |at| at.max(over));
                    if open && heard.elapsed() < self.quiet && over.elapsed() < self.quiet * QUIETS
                    {
                        return None;
                    }
                    self.cut = open;
                    kill_group(&self.child);
                }
                Some(false) => return None,
                None => {}
            }
        }
        self.child.try_wait().ok().flatten()
    }

    fn take(&mut self, line: String, polled: &mut Polled) {
        let text = line.trim();
        if self.signal == Some(text) {
            self.heard = true;
            return;
        }
        // `cargo run` says `Running` once the build is done.
        if self.building && text.starts_with(self.ready) {
            self.building = false;
        }
        let error = is_error(text);
        if self.first_error.is_none() && error {
            self.first_error = Some(text.to_string());
        }
        if !text.is_empty() {
            self.last = Some(text.to_string());
        }
        if error || self.window.1 < LINES_PER_SECOND {
            self.window.1 += 1;
            polled.lines.push(line);
        } else {
            self.hidden += 1;
        }
    }

    /// The output since the last poll, and the end when it ended (the
    /// caller then drops the process). Never waits: a frame calls it.
    pub fn poll(&mut self) -> Polled {
        let mut polled = Polled::default();
        if self.window.0.elapsed() >= Duration::from_secs(1) {
            polled.skipped = std::mem::take(&mut self.hidden);
            self.window = (Instant::now(), 0);
        }
        // The readers end with the pipes (each holds the queue until then).
        // Asked first, and then whether it ended, so the lines read below
        // include its last ones.
        let open = Arc::strong_count(&self.queue) > 1;
        if self.ended.is_none()
            && let Some(status) = self.reap(open)
        {
            self.ended = Some((status, Instant::now()));
        }
        let queue = {
            let mut queue = lock(&self.queue);
            let (wanted, newest) = (queue.wanted, queue.newest);
            std::mem::replace(
                &mut *queue,
                Queue {
                    wanted,
                    newest,
                    ..Queue::default()
                },
            )
        };
        for line in queue.lines {
            self.take(line, &mut polled);
        }
        self.hidden += queue.left_out;
        if let Some(last) = queue.last.filter(|l| !l.trim().is_empty()) {
            self.last = Some(last.trim().to_string());
        }
        // Its last lines say why it failed: report the end once they are
        // read, or after a moment when something still holds the pipes.
        if let Some((status, at)) = self.ended
            && (!open || at.elapsed() >= self.last_words)
        {
            polled.skipped += std::mem::take(&mut self.hidden);
            let why = self.first_error.take().or_else(|| self.last.take());
            polled.exit = Some(Exit {
                ok: status.success(),
                summary: match why.filter(|_| !status.success()) {
                    Some(why) => format!("{status}: {why}"),
                    None => status.to_string(),
                },
                cut: self.cut || open,
            });
        }
        polled
    }

    fn end(&mut self) {
        // (Reaped already: its id may name another process by now.)
        if self.ended.is_none() {
            kill_tree(&mut self.child);
            if let Ok(status) = self.child.wait() {
                self.ended = Some((status, Instant::now()));
            }
        }
    }

    /// Stop it and everything it started (Stop, leaving the editor).
    pub fn stop(mut self) {
        self.end();
    }
}

/// A process the editor started never outlives it: a panic or an early
/// return stops it like Stop does.
impl Drop for GameProcess {
    fn drop(&mut self) {
        self.end();
    }
}

/// Whether the process `pid` is there (tests).
#[cfg(all(test, unix))]
pub fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// More than a reader thread waits for its turn on a crowded machine:
    /// CI's ran neither of them within [`LAST_WORDS`], twice. The pipes of
    /// what these tests start close with it, so nobody waits this long.
    const PATIENT: Duration = Duration::from_secs(30);

    fn finish(mut p: GameProcess) -> (Vec<String>, Exit, bool) {
        p.last_words = PATIENT;
        let mut lines = Vec::new();
        let mut building = true;
        let started = Instant::now();
        while started.elapsed() < PATIENT * 2 {
            let polled = p.poll();
            lines.extend(polled.lines);
            building &= p.building;
            if let Some(exit) = polled.exit {
                return (lines, exit, building);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the process never ended");
    }

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    /// The Console gets both streams, the build's end is noticed, and a
    /// failure carries the line that explains it.
    #[test]
    fn output_is_read_and_a_failure_says_why() {
        let ok = GameProcess::spawn(
            sh("echo '   Compiling game'; echo '     Running `target/debug/game`' >&2; echo TRINO_FRAME"),
            "game",
        )
        .unwrap();
        let (lines, exit, building) = finish(ok);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines.contains(&"TRINO_FRAME".to_string()));
        assert!(!building, "cargo's `Running` line ends the build");
        assert_eq!(
            exit,
            Exit {
                ok: true,
                summary: "exit status: 0".into(),
                cut: false,
            }
        );
        // A tool that builds on after cargo started it names its own line.
        let tool = GameProcess::spawn(sh("echo '     Running `xtask run web`'; sleep 0.3"), "web")
            .unwrap()
            .ready_at("[web] serving");
        assert!(finish(tool).2, "still building when it ended");
        let served = GameProcess::spawn(
            sh("echo '     Running `xtask`'; echo '[web] serving out at http://127.0.0.1:1'"),
            "web",
        )
        .unwrap()
        .ready_at("[web] serving");
        assert!(!finish(served).2);

        let failed = GameProcess::spawn(
            sh(
                "echo 'error: `cargo run` could not determine which binary to run.' >&2; \
                echo 'available binaries: game, game-shots' >&2; exit 101",
            ),
            "game",
        )
        .unwrap();
        let (lines, exit, building) = finish(failed);
        assert_eq!(lines.len(), 2);
        assert!(building, "it never ran");
        assert!(!exit.ok);
        assert_eq!(
            exit.summary,
            "exit status: 101: error: `cargo run` could not determine which binary to run."
        );

        // No error line: the last thing it said.
        let crashed =
            GameProcess::spawn(sh("echo loading; echo 'no GPU adapter'; exit 3"), "game").unwrap();
        let (_, exit, _) = finish(crashed);
        assert_eq!(exit.summary, "exit status: 3: no GPU adapter");
    }

    /// A line the editor waits for is heard whole, in a flood too, and is not
    /// one of the Console's.
    #[test]
    fn a_line_it_listens_for_is_heard_and_not_shown() {
        let flood = "i=0; while [ $i -lt 2000 ]; do echo line $i; i=$((i+1)); done";
        let mut p = GameProcess::spawn(
            sh(&format!(
                "{flood}; echo '  ready: go  '; echo not ready: go; sleep 0.2"
            )),
            "game",
        )
        .unwrap()
        .listen_for("ready: go");
        p.last_words = PATIENT;
        assert!(!p.heard);
        let mut lines = Vec::new();
        let started = Instant::now();
        while started.elapsed() < PATIENT {
            let polled = p.poll();
            lines.extend(polled.lines);
            if polled.exit.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(p.heard);
        assert!(!lines.iter().any(|l| l.trim() == "ready: go"));
        let other = GameProcess::spawn(sh("echo ready: going"), "game")
            .unwrap()
            .listen_for("ready: go");
        let (lines, _, _) = finish(other);
        assert_eq!(lines, ["ready: going"]);
    }

    /// Colored output (a person's cargo configuration, a game's log) reads
    /// as its text: the build's end and the error are still found.
    #[test]
    fn color_codes_are_not_part_of_a_line() {
        assert_eq!(plain("plain".into()), "plain");
        assert_eq!(
            plain("\u{1b}[1m\u{1b}[32m     Running\u{1b}[0m `target/debug/game`".into()),
            "     Running `target/debug/game`"
        );
        let colored = GameProcess::spawn(
            sh("printf '\\033[1m\\033[32m     Running\\033[0m `game`\\n'; \
                printf '\\033[31merror\\033[0m: it broke\\n'; exit 1"),
            "game",
        )
        .unwrap();
        let (lines, exit, building) = finish(colored);
        assert_eq!(lines, ["     Running `game`", "error: it broke"]);
        assert!(!building);
        assert_eq!(exit.summary, "exit status: 1: error: it broke");
        // The process is told not to color in the first place.
        let env = GameProcess::spawn(sh("echo $CARGO_TERM_COLOR $CARGO_TERM_QUIET"), "x").unwrap();
        assert_eq!(finish(env).0, ["never false"]);
    }

    /// A program that logs faster than a person reads is drained, shown up
    /// to the budget and counted; its errors always show.
    #[test]
    fn a_flood_is_drained_and_counted() {
        let mut p = GameProcess::spawn(
            sh(
                "i=0; while [ $i -lt 1000 ]; do echo line; i=$((i+1)); done; \
                echo 'error: the one that matters'",
            ),
            "game",
        )
        .unwrap();
        p.last_words = PATIENT;
        let started = Instant::now();
        let (mut shown, mut skipped, mut error) = (0, 0, false);
        while started.elapsed() < PATIENT * 2 {
            let polled = p.poll();
            shown += polled.lines.len();
            skipped += polled.skipped;
            error |= polled.lines.iter().any(|l| l.starts_with("error"));
            if polled.exit.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(shown + skipped, 1001);
        let seconds = started.elapsed().as_secs() as usize + 1;
        assert!(shown <= (LINES_PER_SECOND + 1) * seconds, "{shown} shown");
        assert!(skipped > 0 && error);
    }

    /// A program that prints without end while no frame reads it is never
    /// held by a full pipe and never fills the memory: what there is no room
    /// for is counted. What the editor looks for is found all the same, and
    /// the last line still says why it failed.
    #[test]
    fn a_flood_nobody_reads_costs_its_lines_and_holds_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let done = dir.path().join("done");
        let script = format!(
            "yes 'a line of the flood' | head -n 400000; echo '   Running `game`'; \
             echo 'ready: go'; echo 'error: in the middle'; \
             yes 'and more' | head -n 400000; echo 'the last word'; \
             : > '{}'; exec sleep 600",
            done.display()
        );
        let mut p = GameProcess::spawn(sh(&script), "game")
            .unwrap()
            .listen_for("ready: go");
        let started = Instant::now();
        while !done.exists() {
            assert!(started.elapsed() < PATIENT * 2, "the pipe held it");
            std::thread::sleep(Duration::from_millis(10));
        }
        // (Printed is not read yet.)
        while lock(&p.queue).last.as_deref() != Some("the last word") {
            assert!(started.elapsed() < PATIENT * 3);
            std::thread::sleep(Duration::from_millis(10));
        }
        {
            let queue = lock(&p.queue);
            assert!(queue.lines.len() <= 2 * QUEUE_LINES && queue.bytes <= 2 * QUEUE_BYTES);
            assert_eq!(queue.lines.len() + queue.left_out, 800_004);
        }
        let polled = p.poll();
        assert!(p.heard && !p.building);
        assert!(polled.lines.contains(&"error: in the middle".to_string()));
        assert_eq!(p.last.as_deref(), Some("the last word"));
        assert_eq!(p.first_error.as_deref(), Some("error: in the middle"));
        assert_eq!(polled.lines.len() + polled.skipped + p.hidden, 800_003);
        assert_eq!(lock(&p.queue).bytes, 0);
        p.stop();
    }

    /// Output that is no text, or has no line breaks, is read to its end too:
    /// a reader that gave up would close the pipe under the program.
    #[test]
    fn any_output_is_read_to_its_end() {
        let p = GameProcess::spawn(
            sh(
                "printf 'caf\\351\\r\\n\\nnext\\n'; head -c 9000000 /dev/zero | tr '\\0' x; \
                printf '\\nend' || exit 9",
            ),
            "game",
        )
        .unwrap();
        let (lines, exit, _) = finish(p);
        assert!(exit.ok, "{}", exit.summary);
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[..3], ["caf\u{fffd}", "", "next"]);
        assert_eq!(lines[3].len(), LINE_BYTES + 4);
        assert!(lines[3].starts_with("xxx") && lines[3].ends_with("x ..."));
        assert_eq!(lines[4], "end");
        // Many long lines are bounded by their bytes.
        let mut queue = Queue {
            wanted: ["ready"; 2],
            ..Queue::default()
        };
        for _ in 0..QUEUE_LINES {
            queue.push("x".repeat(LINE_BYTES));
        }
        assert!(queue.bytes <= QUEUE_BYTES + LINE_BYTES && queue.left_out > 0);
    }

    /// A script whose output goes through a program of its own ends before
    /// that one has passed the last lines on: they come, with the reason of
    /// the failure, before what the script left is ended.
    #[test]
    fn what_a_command_still_says_through_a_helper_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let says = "for i in 1 2 3 4 5; do echo line $i; done\n\
                    echo 'error: the level has no exit'\nexit 4\n";
        let slow = "mkfifo pipe\n\
                    while IFS= read -r l; do sleep 0.05; echo \"$l\"; done < pipe &\n\
                    exec > pipe 2>&1\n";
        let tee = "exec > >(tee bake.log) 2>&1\n";
        let runs = std::iter::once(("sh", slow)).chain([("bash", tee); 40]);
        for (shell, through) in runs {
            let mut cmd = Command::new(shell);
            cmd.args(["-c", &format!("{through}{says}")])
                .current_dir(dir.path());
            let mut p = GameProcess::spawn(cmd, "x").unwrap().leaves_nothing();
            p.quiet = PATIENT;
            let mut lines = Vec::new();
            let started = Instant::now();
            let exit = loop {
                assert!(started.elapsed() < PATIENT * 2, "never reported");
                let polled = p.poll();
                lines.extend(polled.lines);
                if let Some(exit) = polled.exit {
                    break exit;
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            assert_eq!(lines.len(), 6, "{shell}: {lines:?}");
            assert_eq!(exit.summary, "exit status: 4: error: the level has no exit");
            assert!(!exit.cut);
        }
    }

    /// A program that ends right after a lot of output: the end comes when all
    /// of it was read, never with lines still on their way.
    #[test]
    fn the_end_comes_after_the_last_line() {
        for _ in 0..40 {
            let script = "yes line | head -n 9000; echo 'the reason'; exit 3";
            let mut p = GameProcess::spawn(sh(script), "x").unwrap();
            p.last_words = PATIENT;
            let started = Instant::now();
            let exit = loop {
                assert!(started.elapsed() < PATIENT * 2, "never reported");
                if let Some(exit) = p.poll().exit {
                    break exit;
                }
            };
            let queue = lock(&p.queue);
            assert_eq!((queue.lines.len(), queue.left_out), (0, 0));
            assert_eq!(exit.summary, "exit status: 3: the reason");
        }
    }

    /// What a command left that never stops printing is not waited for for
    /// ever, and the end says that lines may be missing.
    #[test]
    fn a_helper_that_never_stops_printing_does_not_hold_the_end() {
        let mut p = GameProcess::spawn(
            sh("(while :; do echo on; sleep 0.02; done) & echo $!; exit 0"),
            "x",
        )
        .unwrap()
        .leaves_nothing();
        p.quiet = Duration::from_millis(200);
        let (lines, exit, _) = finish(p);
        assert!(exit.ok && exit.cut);
        let helper = lines.iter().find(|l| *l != "on").unwrap();
        let gone = Instant::now();
        while alive(helper) {
            assert!(gone.elapsed() < Duration::from_secs(10), "it lives on");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The last line there was no room for is the last word only while none
    /// was kept after it.
    #[test]
    fn a_line_left_out_is_not_the_last_word_after_one_that_was_kept() {
        let mut queue = Queue {
            wanted: ["ready"; 2],
            ..Queue::default()
        };
        for i in 0..=QUEUE_LINES {
            queue.push(format!("line {i}"));
        }
        assert_eq!(queue.last, Some(format!("line {QUEUE_LINES}")));
        queue.push("ready: go".into());
        assert_eq!((queue.last, queue.left_out), (None, 1));
    }

    /// A command asked to leave nothing ends with what it started, its last
    /// lines read; one that is not leaves it be.
    #[test]
    fn what_a_command_leaves_running_ends_with_it_when_asked() {
        for leaves_nothing in [true, false] {
            let mut p =
                GameProcess::spawn(sh("sleep 600 & echo $!; echo bye; exit 3"), "x").unwrap();
            if leaves_nothing {
                p = p.leaves_nothing();
            }
            // The reader has its turn first, however crowded the machine is;
            // only then does the helper that holds the pipes run out the time.
            p.last_words = PATIENT;
            let started = Instant::now();
            let (mut lines, mut exit) = (Vec::new(), None);
            while exit.is_none() {
                assert!(started.elapsed() < PATIENT * 2, "never reported");
                let polled = p.poll();
                lines.extend(polled.lines);
                exit = polled.exit;
                if !leaves_nothing && lines.iter().any(|l| l == "bye") {
                    p.last_words = LAST_WORDS;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let exit = exit.unwrap();
            assert_eq!(exit.summary, "exit status: 3: bye");
            assert!(exit.cut, "the helper held the output");
            let gone = Instant::now();
            while leaves_nothing && alive(&lines[0]) {
                assert!(gone.elapsed() < Duration::from_secs(10), "it lives on");
                std::thread::sleep(Duration::from_millis(20));
            }
            if !leaves_nothing {
                assert!(alive(&lines[0]));
                let _ = Command::new("kill").arg(&lines[0]).status();
            }
        }
    }

    /// The end is reported without waiting on something that still holds
    /// the pipes (a helper the program started), and a poll never blocks.
    #[test]
    fn an_end_is_not_held_by_a_child_that_lives_on() {
        let mut p = GameProcess::spawn(sh("sleep 30 & echo started; exit 0"), "game").unwrap();
        let started = Instant::now();
        let exit = loop {
            let before = Instant::now();
            let polled = p.poll();
            assert!(
                before.elapsed() < Duration::from_millis(200),
                "a poll waited"
            );
            if let Some(exit) = polled.exit {
                break exit;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "never reported"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(exit.ok);
        assert!(
            started.elapsed() >= LAST_WORDS,
            "the last lines got their moment"
        );
    }

    /// Stop ends a program that would run on, and what it started with it
    /// (cargo's compiler jobs, a game's helper); so does dropping it.
    #[test]
    fn stop_ends_it_and_what_it_started() {
        for by_drop in [false, true] {
            let mut p =
                GameProcess::spawn(sh("sleep 600 & echo $!; echo $$; wait"), "game").unwrap();
            let mut pids = Vec::new();
            let started = Instant::now();
            while pids.len() < 2 {
                pids.extend(p.poll().lines);
                assert!(started.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(alive(&pids[0]) && alive(&pids[1]));
            if by_drop {
                drop(p);
            } else {
                p.stop();
            }
            // (The helper is reaped by init a moment after it is killed.)
            let gone = Instant::now();
            while (alive(&pids[0]) || alive(&pids[1])) && gone.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(!alive(&pids[1]), "the program");
            assert!(!alive(&pids[0]), "what it started");
        }
    }
}
