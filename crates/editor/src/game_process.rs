//! The process behind Play (the project's game, the scene player, the Web
//! server), started through cargo. Its output is read on two threads, so
//! the Console shows the build and the game's log as they happen, and its
//! end comes with the reason when it failed: a Play that "started" and
//! then showed nothing was a cargo error nobody read.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Lines the Console gets in one second at most (a game that logs every
/// frame must not bury the editor's own messages); error lines always
/// pass. The rest are counted.
const LINES_PER_SECOND: usize = 120;

/// Lines one poll reads at most, shown or not (a flood never stalls a
/// frame; what is left waits for the next one).
const DRAIN_PER_POLL: usize = 4000;

/// How long an ended process's last lines are waited for: the readers end
/// with the pipes, which something it started may still hold open.
const LAST_WORDS: Duration = Duration::from_millis(500);

pub struct GameProcess {
    child: Child,
    /// What the toolbar and the toasts call it (`bongo-cooked`, `the scene
    /// player`).
    pub label: String,
    lines: Receiver<String>,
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

fn pump(stream: impl Read + Send + 'static, tx: Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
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

/// End `child` and what it started.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: the child is this process's own, not yet reaped, and leads
    // the group `own_group` gave it: the id names nothing else.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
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
        let (tx, lines) = channel();
        if let Some(out) = child.stdout.take() {
            pump(out, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            pump(err, tx);
        }
        Ok(GameProcess {
            child,
            label: label.into(),
            lines,
            building: true,
            ready: "Running `",
            signal: None,
            heard: false,
            first_error: None,
            last: None,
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
        self
    }

    /// Watch for the line `signal`: it sets [`heard`](Self::heard) and is
    /// not shown. (Looked for before a flood of lines is cut.)
    pub fn listen_for(mut self, signal: &'static str) -> GameProcess {
        self.signal = Some(signal);
        self
    }

    fn take(&mut self, line: String, polled: &mut Polled) {
        let line = plain(line);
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
        // Ended? Ask first, so the lines read below include its last ones.
        if self.ended.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.ended = Some((status, Instant::now()));
        }
        // The readers end with the pipes; until then there may be more.
        let mut open = true;
        for _ in 0..DRAIN_PER_POLL {
            match self.lines.try_recv() {
                Ok(line) => self.take(line, &mut polled),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    open = false;
                    break;
                }
            }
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

    fn alive(pid: &str) -> bool {
        Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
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
                summary: "exit status: 0".into()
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
