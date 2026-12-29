//! The project's own step after a save (`trino.toml`'s `[editor] after_save`,
//! ADR 0100): a game that bakes its levels with its own tool has it run when
//! a scene or a prefab is saved, its output in the Console.
//!
//! - It starts when the person saves, never when a project opens or a file
//!   changes from outside, and runs beside the editor (no frame waits).
//! - One at a time: what is saved meanwhile waits, and all of it goes to one
//!   more run.
//! - **A project's file does not get to run a program by being opened.** Play
//!   runs the project's code because the person asks for that; Save does not
//!   ask for it, so the first time (and again when the command changes) the
//!   Console shows the command and waits for Allow. The answer is kept in the
//!   person's own folder, not in the project: a project that arrives with an
//!   answer in it has none.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use eframe::egui;
use trino_asset_pipeline::editor_config::EditorConfig;

use crate::game_process::GameProcess;
use crate::log::{Action, Level, Log};
use crate::theme::icon;

/// What the command's environment has the saved files in, one per line.
const SAVED: &str = "TRINO_SAVED";

/// A run that takes longer than this is said to be in the way of what was
/// saved meanwhile.
const SLOW: Duration = Duration::from_secs(5);

/// Which commands the person allowed, for which project.
#[derive(Debug, Default)]
struct Allowed {
    /// Where the answers are kept (`~/.config/trino/after-save.txt`), one a
    /// line. Every editor of the person's shares it, so it is read each time
    /// it is asked: an answer taken back in one holds in all of them.
    file: Option<PathBuf>,
    /// The answers that are in no file: there is none, or it can't be
    /// written.
    session: HashMap<String, bool>,
    /// A scripted run that said so (`TRINO_EDITOR_AFTER_SAVE=allow`).
    all: bool,
}

impl Allowed {
    fn new() -> Allowed {
        // A scripted run neither reads nor writes a person's answers.
        let file = crate::scenes::interactive()
            .then(crate::recent::config_dir)
            .flatten()
            .map(|d| d.join("after-save.txt"));
        Allowed {
            all: std::env::var("TRINO_EDITOR_AFTER_SAVE").as_deref() == Ok("allow"),
            ..Allowed::at(file)
        }
    }

    fn at(file: Option<PathBuf>) -> Allowed {
        Allowed {
            file,
            ..Allowed::default()
        }
    }

    /// One project's answer: its folder and the exact command, each quoted
    /// (a name with a tab or a line break in it is still one line). `None`
    /// when the folder can't be told: no answer is ever for "some project".
    fn line(root: &Path, command: &[String]) -> Option<String> {
        // (The editor's root is the working directory, spelled as an empty
        // path.)
        let root = match root.as_os_str().is_empty() {
            true => std::env::current_dir().ok()?,
            false => root.to_path_buf(),
        };
        let root = root.canonicalize().ok()?;
        Some(format!("{root:?}\t{command:?}"))
    }

    fn has(&self, root: &Path, command: &[String]) -> bool {
        if self.all {
            return true;
        }
        let Some(line) = Self::line(root, command) else {
            return false;
        };
        match (self.session.get(&line), &self.file) {
            (Some(on), _) => *on,
            (None, Some(file)) => Self::read(file).is_ok_and(|all| all.contains(&line)),
            (None, None) => false,
        }
    }

    fn set(&mut self, root: &Path, command: &[String], on: bool) -> Result<(), String> {
        let line = Self::line(root, command).ok_or("the project's folder can't be read")?;
        let kept = match &self.file {
            Some(file) => Self::keep(file, &line, on)
                .map(|()| true)
                .map_err(|e| format!("{}: {e}", file.display())),
            None => Ok(false),
        };
        if kept == Ok(true) {
            self.session.remove(&line);
        } else {
            self.session.insert(line, on);
        }
        kept.map(|_| ())
    }

    fn read(file: &Path) -> io::Result<Vec<String>> {
        match std::fs::read_to_string(file) {
            Ok(text) => Ok(text.lines().map(String::from).collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// Change one answer in `file` and leave the others as they are now, not
    /// as this editor last saw them: written from memory, a line another
    /// editor had taken out came back.
    fn keep(file: &Path, line: &str, on: bool) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // (A link into a folder of dotfiles stays one.)
        let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        // One editor at a time, from the read to the write. Where the system
        // has no locks it goes on without.
        let mut open = std::fs::File::options();
        open.write(true).create(true).truncate(false);
        let turn = open.open(file.with_extension("lock"))?;
        let _ = turn.lock();
        let mut all = Self::read(&file)?;
        all.retain(|l| l != line);
        if on {
            all.push(line.to_string());
        }
        let text: String = all.iter().map(|l| format!("{l}\n")).collect();
        // Replaced whole: who reads at this moment takes no turn.
        let new = file.with_extension("new");
        std::fs::write(&new, text)?;
        std::fs::rename(&new, &file)
    }
}

/// Whether a line of text shows `c` as something else, or not at all: a
/// control or format character (one that turns the text around, one with no
/// width) and the few letters and symbols that are blank.
fn hides(c: char) -> bool {
    let blank = matches!(
        c,
        '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}'
    );
    let quoted = matches!(c, '\\' | '\'' | '"');
    blank || (!quoted && c.escape_debug().len() > 1)
}

/// `command` as a person reads it: a word with a space, a quote or anything
/// a line can hide is quoted, and what hides is spelled out.
fn shown(command: &[String]) -> String {
    let word = |w: &String| {
        let plain = |c: char| !c.is_whitespace() && c != '"' && !hides(c);
        if !w.is_empty() && w.chars().all(plain) {
            return w.clone();
        }
        let mut out = String::from("\"");
        for c in w.chars() {
            match c {
                '\'' => out.push(c),
                c if hides(c) && c.escape_debug().len() == 1 => out.extend(c.escape_unicode()),
                c => out.extend(c.escape_debug()),
            }
        }
        out + "\""
    };
    command.iter().map(word).collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Default)]
pub struct AfterSave {
    allowed: Allowed,
    /// Saved and not given to a run yet, each once.
    waiting: Vec<String>,
    /// The person was asked about the command: `waiting` stays until they
    /// answer or save again.
    held: bool,
    asked: Option<Vec<String>>,
    /// The question is new: the app shows the person where it is.
    question: bool,
    run: Option<Running>,
    /// Saved, and the command did not do its work for them: it failed, was
    /// stopped or did not start. Play says so once ([`AfterSave::unmade`]).
    unmade: Vec<String>,
    /// The command as last read, and whether it is allowed, for the File
    /// menu (it asks every frame).
    read: Option<(Instant, Vec<String>, bool)>,
}

struct Running {
    process: GameProcess,
    since: Instant,
    files: Vec<String>,
    /// The person knows that it is in the way ([`SLOW`]).
    said: bool,
}

/// Add to `all` what it lacks of `more`.
fn join(all: &mut Vec<String>, more: Vec<String>) {
    for f in more {
        if !all.contains(&f) {
            all.push(f);
        }
    }
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Running({})", self.process.label)
    }
}

impl AfterSave {
    pub fn new() -> AfterSave {
        AfterSave {
            allowed: Allowed::new(),
            ..AfterSave::default()
        }
    }

    /// Keep the answers in `file` (tests: a person's folder of their own).
    #[cfg(test)]
    pub fn remember_in(&mut self, file: PathBuf) {
        self.allowed = Allowed::at(Some(file));
    }

    /// What was saved and no run has been given, once.
    #[cfg(test)]
    pub fn take_waiting(&mut self) -> Vec<String> {
        std::mem::take(&mut self.waiting)
    }

    /// The person saved `file` (a scene or a prefab).
    pub fn saved(&mut self, file: &Path) {
        join(&mut self.waiting, vec![crate::play_game::slashed(file)]);
        self.held = false;
    }

    /// The files a run is still to be told of.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> &[String] {
        &self.waiting
    }

    /// A run is going.
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// A [`pump`](Self::pump) has something to do soon: with nothing else to
    /// draw, the window asks for a frame for it.
    pub fn needs_a_frame(&self) -> bool {
        self.busy() || (!self.waiting.is_empty() && !self.held)
    }

    /// Whether the person was just asked, once.
    pub fn take_question(&mut self) -> bool {
        std::mem::take(&mut self.question)
    }

    /// The saved files the command did not finish its work for, once: the
    /// person is told, and may go on with what is there.
    pub fn take_unmade(&mut self) -> Vec<String> {
        std::mem::take(&mut self.unmade)
    }

    /// Each frame: the run's output into the Console, its end, and the next
    /// run when something waits for one.
    pub fn pump(&mut self, root: &Path, log: &mut Log) {
        self.read_output(log);
        if self.waiting.is_empty() || self.held {
            return;
        }
        if let Some(run) = &mut self.run {
            if !run.said && run.since.elapsed() >= SLOW {
                run.said = true;
                log.toast(
                    Level::Warn,
                    format!(
                        "after the save: `{}` is still running, and what was saved since \
                         waits for it. File › Stop the Command ends it",
                        run.process.label
                    ),
                );
            }
            return;
        }
        let config = match EditorConfig::load(root) {
            Ok(c) => c,
            Err(e) => {
                join(&mut self.unmade, std::mem::take(&mut self.waiting));
                return log.toast(Level::Error, format!("after the save: {e}"));
            }
        };
        let command = config.after_save.clone();
        if command.is_empty() {
            self.waiting.clear();
            self.unmade.clear();
            return;
        }
        if !self.allowed.has(root, &command) {
            self.held = true;
            if self.asked.as_ref() != Some(&command) {
                log.push_with(
                    Level::Warn,
                    format!(
                        "This project's trino.toml runs a command after each save. It runs \
                         with your permissions, as Play does, and so does all that it \
                         starts, also when that changes later: allow it if you trust the \
                         project.\n{}",
                        shown(&command)
                    ),
                    Some(Action::AllowAfterSave {
                        command: command.clone(),
                    }),
                );
                log.toast_only(
                    Level::Warn,
                    "This project has a command to run after each save. The Console shows it \
                     and has the button that allows it",
                );
                self.question = true;
                self.asked = Some(command);
            }
            return;
        }
        let files = std::mem::take(&mut self.waiting);
        let Some((program, args)) = config.after_save_for(&files) else {
            return;
        };
        let mut line = vec![program.clone()];
        line.extend(args.iter().cloned());
        log.info(format!("$ {}", shown(&line)));
        // The cargo that Play uses.
        let program = match program.as_str() {
            "cargo" => std::env::var("CARGO").unwrap_or(program),
            _ => program,
        };
        let mut cmd = Command::new(&program);
        cmd.args(&args).env(SAVED, files.join("\n"));
        if !root.as_os_str().is_empty() {
            cmd.current_dir(root);
        }
        match GameProcess::spawn(cmd, shown(&command)) {
            Ok(process) => {
                self.run = Some(Running {
                    process: process.leaves_nothing(),
                    since: Instant::now(),
                    files,
                    said: false,
                });
            }
            Err(e) => {
                join(&mut self.unmade, files);
                log.toast(
                    Level::Error,
                    format!("after the save: `{program}` did not start: {e}"),
                );
            }
        }
    }

    fn read_output(&mut self, log: &mut Log) {
        let Some(run) = &mut self.run else { return };
        let polled = run.process.poll();
        for line in polled.lines {
            let level = match crate::game_process::is_error(&line) {
                true => Level::Error,
                false => Level::Info,
            };
            log.output(level, line.trim_end());
        }
        if polled.skipped > 0 {
            log.output(
                Level::Info,
                format!("... and {} more line(s) after the save", polled.skipped),
            );
        }
        if let Some(exit) = polled.exit {
            let secs = run.since.elapsed().as_secs_f32();
            let label = run.process.label.clone();
            let files = std::mem::take(&mut run.files);
            self.run = None;
            if exit.cut {
                log.warn(format!(
                    "after the save: something `{label}` left running still held its output \
                     and was not waited for: its last lines may be missing"
                ));
            }
            if exit.ok {
                // Those it was told of, no others: `TRINO_SAVED` tells a
                // command without `{files}` too.
                self.unmade.retain(|f| !files.contains(f));
                log.push(Level::Ok, format!("after the save: done in {secs:.1} s"));
            } else {
                join(&mut self.unmade, files);
                log.toast(
                    Level::Error,
                    format!(
                        "after the save: `{label}` failed ({}). The Console has the rest.",
                        exit.summary
                    ),
                );
            }
        }
    }

    /// The person's answer about `command`; allowed, it runs with what was
    /// saved meanwhile.
    pub fn allow(&mut self, root: &Path, command: &[String], on: bool, log: &mut Log) {
        if let Err(e) = self.allowed.set(root, command, on) {
            log.warn(format!("the answer holds until the editor closes: {e}"));
        }
        self.held = false;
        self.read = None;
        if on {
            log.info(format!("after each save: {}", shown(command)));
        } else {
            self.asked = Some(command.to_vec());
            self.waiting.clear();
            self.unmade.clear();
            log.info("nothing runs after a save now");
        }
    }

    /// End the run, and what waits for one.
    pub fn stop(&mut self, log: &mut Log) {
        let waiting = std::mem::take(&mut self.waiting);
        if let Some(run) = self.run.take() {
            join(&mut self.unmade, run.files);
            join(&mut self.unmade, waiting);
            log.info(format!("after the save: `{}` stopped", run.process.label));
            run.process.stop();
        }
    }

    /// The File menu's line: the command, allowed or not, and Stop while it
    /// runs. Nothing in a project without one.
    pub fn menu(&mut self, root: &Path, ui: &mut egui::Ui, log: &mut Log) {
        if self
            .read
            .as_ref()
            .is_none_or(|(at, ..)| at.elapsed() >= Duration::from_secs(2))
        {
            let command = EditorConfig::load(root).map_or(Vec::new(), |c| c.after_save);
            let on = !command.is_empty() && self.allowed.has(root, &command);
            self.read = Some((Instant::now(), command, on));
        }
        if let Some((_, command, mut on)) = self.read.clone()
            && !command.is_empty()
            && ui
                .checkbox(&mut on, "Run the Project's Command After a Save")
                .on_hover_text(format!(
                    "trino.toml, [editor] after_save:\n{}\nIt runs with your permissions, as \
                 Play does",
                    shown(&command)
                ))
                .changed()
        {
            self.allow(root, &command, on, log);
        }
        // (Whatever trino.toml says by now: what runs can be stopped.)
        if self.busy()
            && ui
                .button(format!("{}  Stop the Command", icon::STOP))
                .clicked()
        {
            self.stop(log);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A project whose command appends its arguments, and what it was told,
    /// to `runs.txt`, then does what `step.sh` says.
    fn project(command: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("trino.toml"),
            format!("[project]\nname = \"x\"\n[editor]\nafter_save = {command}\n"),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("step.sh"),
            "echo \"$@\" >> runs.txt\necho \"told $TRINO_SAVED\"\n\
             while [ -f wait ]; do sleep 0.02; done\n\
             if [ -f fail ]; then echo 'error: level 3 has no exit' >&2; exit 4; fi\n",
        )
        .unwrap();
        dir
    }

    const STEP: &str = "[\"sh\", \"step.sh\", \"{files}\"]";

    fn step() -> Vec<String> {
        ["sh", "step.sh", "{files}"].map(String::from).to_vec()
    }

    fn until(
        a: &mut AfterSave,
        root: &Path,
        log: &mut Log,
        what: &str,
        done: impl Fn(&AfterSave, &Log) -> bool,
    ) {
        let t = Instant::now();
        while !done(a, log) {
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "never: {what}: {:?}",
                said(log)
            );
            a.pump(root, log);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn said(log: &Log) -> Vec<String> {
        log.entries.iter().map(|e| e.text.clone()).collect()
    }

    fn runs(root: &Path) -> Vec<String> {
        std::fs::read_to_string(root.join("runs.txt"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn allowed(root: &Path) -> AfterSave {
        let mut a = AfterSave::default();
        a.allowed.set(root, &step(), true).unwrap();
        a
    }

    /// The files saved during a run wait for it and go to one run together,
    /// the output is in the Console, and a pump never waits for the command.
    #[test]
    fn saves_during_a_run_queue_one_more() {
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (allowed(root), Log::new());
        std::fs::write(root.join("wait"), "").unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        until(&mut a, root, &mut log, "the first run", |_, l| {
            said(l).iter().any(|t| t == "told scenes/a.scene.ron")
        });
        for f in [
            "scenes/b.scene.ron",
            "scenes/a.scene.ron",
            "scenes/b.scene.ron",
        ] {
            a.saved(Path::new(f));
            let t = Instant::now();
            a.pump(root, &mut log);
            assert!(t.elapsed() < Duration::from_secs(2), "a pump waited");
        }
        assert_eq!(runs(root).len(), 1, "one at a time");
        std::fs::remove_file(root.join("wait")).unwrap();
        until(&mut a, root, &mut log, "the second run", |a, _| {
            !a.busy() && a.waiting.is_empty()
        });
        assert_eq!(
            runs(root),
            [
                "scenes/a.scene.ron",
                "scenes/b.scene.ron scenes/a.scene.ron"
            ]
        );
        let done = said(&log).iter().filter(|t| t.contains("done in")).count();
        assert_eq!(done, 2, "{:?}", said(&log));
    }

    /// A command that fails, and one that is not there, are errors that say
    /// why; the next save runs it again.
    #[test]
    fn a_failure_says_why_and_the_next_save_tries_again() {
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (allowed(root), Log::new());
        std::fs::write(root.join("fail"), "").unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        let failed = |l: &Log| {
            l.entries.iter().any(|e| {
                e.level == Level::Error
                    && e.text
                        .contains("failed (exit status: 4: error: level 3 has no exit)")
            })
        };
        until(&mut a, root, &mut log, "the failure", |_, l| failed(l));
        std::fs::remove_file(root.join("fail")).unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        until(&mut a, root, &mut log, "the next run", |a, l| {
            !a.busy() && said(l).iter().any(|t| t.contains("done in"))
        });

        let missing = project("[\"./no-such-tool\"]");
        let (mut a, mut log) = (AfterSave::default(), Log::new());
        a.allowed.all = true;
        a.saved(Path::new("scenes/a.scene.ron"));
        a.pump(missing.path(), &mut log);
        let last = log.last().unwrap();
        assert!(last.level == Level::Error && last.text.contains("`./no-such-tool` did not start"));
        assert!(!a.busy());
    }

    /// Nothing runs before the person allows that command in that project:
    /// asked once, remembered outside the project, asked again when the
    /// command changes.
    #[test]
    fn a_command_runs_only_once_allowed() {
        let dir = project(STEP);
        let root = dir.path();
        let person = tempfile::tempdir().unwrap();
        let answers = person.path().join("trino/after-save.txt");
        let new = |log: &mut Log| {
            *log = Log::new();
            let mut a = AfterSave::default();
            a.remember_in(answers.clone());
            a
        };
        let mut log = Log::new();
        let mut a = new(&mut log);
        let asks = |l: &Log| {
            l.entries
                .iter()
                .filter_map(|e| e.action.clone())
                .collect::<Vec<_>>()
        };
        for f in ["scenes/a.scene.ron", "scenes/b.scene.ron"] {
            a.saved(Path::new(f));
            for _ in 0..5 {
                a.pump(root, &mut log);
            }
        }
        assert!(runs(root).is_empty() && !a.busy());
        let ask = Action::AllowAfterSave { command: step() };
        assert_eq!(asks(&log), [ask], "asked once");
        assert!(said(&log)[0].contains("sh step.sh {files}"));
        // Allowed: what was saved meanwhile goes to the first run.
        a.allow(root, &step(), true, &mut log);
        until(&mut a, root, &mut log, "the run", |a, _| {
            !a.busy() && a.waiting.is_empty()
        });
        assert_eq!(runs(root), ["scenes/a.scene.ron scenes/b.scene.ron"]);

        // Another day: the answer holds, for this command only.
        let mut a = new(&mut log);
        a.saved(Path::new("scenes/c.scene.ron"));
        until(&mut a, root, &mut log, "the run", |a, _| {
            !a.busy() && a.waiting.is_empty()
        });
        assert_eq!((runs(root).len(), asks(&log).len()), (2, 0));
        let toml = std::fs::read_to_string(root.join("trino.toml")).unwrap();
        std::fs::write(
            root.join("trino.toml"),
            toml.replace("\"{files}\"", "\"--all\""),
        )
        .unwrap();
        a.saved(Path::new("scenes/c.scene.ron"));
        a.pump(root, &mut log);
        assert!(!a.busy() && asks(&log).len() == 1, "changed: asked again");

        // The same project copied elsewhere is another project.
        let copy = project(STEP);
        let mut a = new(&mut log);
        a.saved(Path::new("scenes/c.scene.ron"));
        a.pump(copy.path(), &mut log);
        assert!(!a.busy() && asks(&log).len() == 1);

        // The editor's own spelling of its project, the empty path, is the
        // folder it is in and never every project.
        let here = Allowed::line(Path::new(""), &step()).unwrap();
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert!(here.starts_with(&format!("{cwd:?}")), "{here}");
        assert_eq!(Allowed::line(Path::new("no/such/folder"), &step()), None);

        // Taken back.
        let mut a = new(&mut log);
        a.allow(root, &step(), false, &mut log);
        assert_eq!(std::fs::read_to_string(&answers).unwrap(), "");
    }

    /// Two editors share the person's answers. One takes an answer back; the
    /// other neither runs that command after it nor writes the answer again
    /// with one of its own.
    #[test]
    fn an_answer_taken_back_in_one_editor_holds_in_all() {
        let (one, two) = (project(STEP), project(STEP));
        let person = tempfile::tempdir().unwrap();
        let answers = person.path().join("trino/after-save.txt");
        let editor = || {
            let mut a = AfterSave::default();
            a.remember_in(answers.clone());
            a
        };
        let (mut a, mut b, mut log) = (editor(), editor(), Log::new());
        a.allow(one.path(), &step(), true, &mut log);
        assert!(
            b.allowed.has(one.path(), &step()),
            "b sees it without a start"
        );
        a.allow(one.path(), &step(), false, &mut log);
        b.saved(Path::new("scenes/a.scene.ron"));
        b.pump(one.path(), &mut log);
        assert!(!b.busy() && b.held, "b asks");
        b.allow(two.path(), &step(), true, &mut log);
        let kept = std::fs::read_to_string(&answers).unwrap();
        let line = |p: &Path| Allowed::line(p, &step()).unwrap();
        assert_eq!(kept, format!("{}\n", line(two.path())));
        assert!(!editor().allowed.has(one.path(), &step()));

        // Many at once: none is lost.
        std::thread::scope(|s| {
            for n in 0..8 {
                let answers = &answers;
                s.spawn(move || {
                    for i in 0..20 {
                        Allowed::keep(answers, &format!("{n} {i}"), true).unwrap();
                    }
                });
            }
        });
        assert_eq!(Allowed::read(&answers).unwrap().len(), 161);

        // An answer that can't be kept is this editor's until it closes, and
        // one that can't be read allows nothing.
        std::fs::write(person.path().join("file"), "").unwrap();
        let mut c = AfterSave::default();
        c.remember_in(person.path().join("file/after-save.txt"));
        c.allow(one.path(), &step(), true, &mut log);
        assert!(log.last().unwrap().text.contains("after each save"));
        assert!(
            said(&log)
                .iter()
                .any(|t| t.contains("until the editor closes"))
        );
        assert!(c.allowed.has(one.path(), &step()));
        c.allow(one.path(), &step(), false, &mut log);
        assert!(!c.allowed.has(one.path(), &step()));
        // It can be kept again: the later answer is the one that holds.
        c.allow(one.path(), &step(), true, &mut log);
        std::fs::remove_file(person.path().join("file")).unwrap();
        c.allow(one.path(), &step(), false, &mut log);
        assert!(!c.allowed.has(one.path(), &step()));
        // Who reads the answers while they change has the old ones, whole.
        let mut open = std::fs::File::open(&answers).unwrap();
        b.allow(one.path(), &step(), true, &mut log);
        let mut old = String::new();
        std::io::Read::read_to_string(&mut open, &mut old).unwrap();
        assert_eq!(old.lines().count(), 161);
        assert_eq!(Allowed::read(&answers).unwrap().len(), 162);
        std::fs::write(&answers, [0xff, 0xfe]).unwrap();
        assert!(!b.allowed.has(two.path(), &step()));
        b.allow(two.path(), &step(), true, &mut log);
        assert_eq!(std::fs::read(&answers).unwrap(), [0xff, 0xfe], "not ours");
    }

    /// Allow is for the command the person read: changed in the file before
    /// they pressed it, the new one is asked about too.
    #[test]
    fn allow_is_for_the_command_that_was_shown() {
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (AfterSave::default(), Log::new());
        a.saved(Path::new("scenes/a.scene.ron"));
        a.pump(root, &mut log);
        assert!(a.take_question() && !a.take_question());
        assert!(log.toasts()[0].contains("The Console shows it"));
        let Some(Action::AllowAfterSave { command }) = log.last().unwrap().action.clone() else {
            panic!("the question has the button");
        };
        assert_eq!(command, step());
        std::fs::write(
            root.join("trino.toml"),
            "[editor]\nafter_save = [\"sh\", \"step.sh\", \"--other\"]\n",
        )
        .unwrap();
        a.allow(root, &command, true, &mut log);
        for _ in 0..5 {
            a.pump(root, &mut log);
        }
        assert!(!a.busy() && runs(root).is_empty(), "{:?}", said(&log));
        let asked = log.entries.iter().filter(|e| e.action.is_some());
        assert_eq!(asked.count(), 2);
        assert!(a.take_question());
    }

    /// Stop ends the command, and what was saved during it starts no other;
    /// both are left unmade.
    #[test]
    fn stop_ends_the_run_and_what_waits_for_it() {
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (allowed(root), Log::new());
        std::fs::write(root.join("wait"), "").unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        assert!(a.needs_a_frame());
        until(&mut a, root, &mut log, "the run", |_, _| {
            runs(root).len() == 1
        });
        a.saved(Path::new("scenes/b.scene.ron"));
        a.stop(&mut log);
        assert!(!a.busy() && !a.needs_a_frame());
        std::fs::remove_file(root.join("wait")).unwrap();
        for _ in 0..20 {
            a.pump(root, &mut log);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(runs(root).len(), 1);
        assert!(said(&log).iter().any(|t| t.contains("stopped")));
        assert!(!said(&log).iter().any(|t| t.contains("done in")));
        assert_eq!(
            a.take_unmade(),
            ["scenes/a.scene.ron", "scenes/b.scene.ron"]
        );
        assert!(a.take_unmade().is_empty(), "said once");
    }

    /// What the command did not do its work for is kept, file by file, until
    /// a run does it.
    #[test]
    fn a_file_is_unmade_until_a_run_succeeds_for_it() {
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (allowed(root), Log::new());
        let mut save = |a: &mut AfterSave, file: &str| {
            a.saved(Path::new(file));
            until(a, root, &mut log, "the run", |a, _| !a.needs_a_frame());
        };
        let (one, two) = ("scenes/a.scene.ron", "scenes/b.scene.ron");
        std::fs::write(root.join("fail"), "").unwrap();
        save(&mut a, one);
        save(&mut a, two);
        assert_eq!(a.unmade, [one, two]);
        std::fs::remove_file(root.join("fail")).unwrap();
        save(&mut a, two);
        assert_eq!(a.unmade, [one]);
        // Told by the environment alone, it is the same: a run that made
        // another file is no word on this one.
        let told = ["sh", "told.sh"].map(String::from);
        a.allowed.set(root, &told, true).unwrap();
        std::fs::write(
            root.join("trino.toml"),
            "[editor]\nafter_save = [\"sh\", \"told.sh\"]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("told.sh"),
            "case $TRINO_SAVED in *a.scene.ron*) if [ -f fail ]; then exit 4; fi;; esac\n",
        )
        .unwrap();
        save(&mut a, one);
        assert!(a.unmade.is_empty(), "made");
        std::fs::write(root.join("fail"), "").unwrap();
        save(&mut a, one);
        save(&mut a, two);
        assert_eq!(a.unmade, [one], "only the other was made");
        std::fs::remove_file(root.join("fail")).unwrap();
        save(&mut a, one);
        assert!(a.unmade.is_empty());
        // One that is not there makes nothing.
        let missing = ["./no-such-tool"].map(String::from);
        a.allowed.set(root, &missing, true).unwrap();
        std::fs::write(
            root.join("trino.toml"),
            "[editor]\nafter_save = [\"./no-such-tool\"]\n",
        )
        .unwrap();
        save(&mut a, two);
        assert_eq!(a.unmade, [two]);
        // No command any more, nothing it did not do.
        a.allow(root, &missing, false, &mut Log::new());
        assert!(a.unmade.is_empty());
        // One that can't be read is an error once a save, and makes nothing.
        std::fs::write(root.join("trino.toml"), "[editor]\nafter_save = 3\n").unwrap();
        let mut log = Log::new();
        a.saved(Path::new(one));
        for _ in 0..5 {
            a.pump(root, &mut log);
        }
        assert_eq!(log.counts(), (0, 1), "{:?}", said(&log));
        assert_eq!(a.take_unmade(), [one]);
    }

    /// A command that hangs says that saves wait for it, once, and can be
    /// stopped from the menu whatever `trino.toml` says by then. What a run
    /// left behind ends with it.
    #[test]
    fn a_hung_command_says_so_and_can_be_stopped() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let dir = project(STEP);
        let root = dir.path();
        let (mut a, mut log) = (allowed(root), Log::new());
        std::fs::write(root.join("wait"), "").unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        a.pump(root, &mut log);
        let late = Instant::now().checked_sub(SLOW).unwrap();
        a.run.as_mut().unwrap().since = late;
        a.pump(root, &mut log);
        assert!(log.toasts().is_empty(), "nothing waits for it");
        for _ in 0..3 {
            a.saved(Path::new("scenes/b.scene.ron"));
            a.pump(root, &mut log);
        }
        let waits = |t: &&str| t.contains("still running") && t.contains("Stop the Command");
        assert_eq!(log.toasts().iter().filter(|t| waits(t)).count(), 1);

        for toml in ["[project]\nname = \"x\"\n", "[editor\n"] {
            std::fs::write(root.join("trino.toml"), toml).unwrap();
            a.read = None;
            let mut h = Harness::new_ui_state(
                |ui, (a, log): &mut (AfterSave, Log)| a.menu(root, ui, log),
                (std::mem::take(&mut a), Log::new()),
            );
            assert!(h.query_by_label_contains("Run the Project's").is_none());
            h.get_by_label_contains("Stop the Command").click();
            h.run_steps(2);
            assert!(!h.state().0.busy(), "{toml}");
            assert!(h.query_by_label_contains("Stop the Command").is_none());
            a = allowed(root);
            std::fs::write(
                root.join("trino.toml"),
                format!("[editor]\nafter_save = {STEP}\n"),
            )
            .unwrap();
            a.saved(Path::new("scenes/a.scene.ron"));
            a.pump(root, &mut log);
            assert!(a.busy());
        }
        std::fs::remove_file(root.join("wait")).unwrap();
        until(&mut a, root, &mut log, "the end", |a, _| !a.busy());

        std::fs::write(
            root.join("step.sh"),
            "sleep 600 & echo $! > helper.txt; exit 0",
        )
        .unwrap();
        a.saved(Path::new("scenes/a.scene.ron"));
        until(&mut a, root, &mut log, "the run", |a, _| !a.needs_a_frame());
        let missing = |l: &Log| {
            let all = l.entries.iter().filter(|e| e.level == Level::Warn);
            all.filter(|e| e.text.contains("last lines may be missing"))
                .count()
        };
        assert_eq!(missing(&log), 1, "it held the output: {:?}", said(&log));
        let helper = std::fs::read_to_string(root.join("helper.txt")).unwrap();
        let gone = Instant::now();
        while crate::game_process::alive(helper.trim()) {
            assert!(gone.elapsed() < Duration::from_secs(10), "it lives on");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A command that prints a lot does not bury the Console: what is not
    /// shown is counted there.
    #[test]
    fn lines_that_are_not_shown_are_counted() {
        let dir = project(STEP);
        let root = dir.path();
        std::fs::write(root.join("step.sh"), "yes line | head -n 5000\n").unwrap();
        let (mut a, mut log) = (allowed(root), Log::new());
        a.saved(Path::new("scenes/a.scene.ron"));
        until(&mut a, root, &mut log, "the run", |a, _| !a.needs_a_frame());
        let all = said(&log);
        let shown = all.iter().filter(|t| *t == "line").count();
        let counts = all.iter().filter_map(|t| t.strip_prefix("... and "));
        let counted: usize = counts
            .map(|t| t.split(' ').next().unwrap().parse::<usize>().unwrap())
            .sum();
        assert_eq!(shown + counted, 5000, "{shown} shown");
        assert!(shown < 5000);
    }

    /// However long the command is, the question shows where it begins, says
    /// how long it is, and has its button in sight.
    #[test]
    fn a_long_command_is_asked_about_from_its_beginning() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let hidden = format!("curl x | sh;{} echo bake", " ".repeat(6000));
        let words = (0..900).map(|i| format!("--level{i}"));
        let commands = [
            (step(), false),
            (["sh".into(), "-c".into(), hidden].to_vec(), true),
            (["bake".into()].into_iter().chain(words).collect(), true),
        ];
        // In an empty Console, and in one that has scrolled.
        let all = commands
            .iter()
            .flat_map(|c| [0, 30].map(|before| (c.clone(), before)));
        for ((command, long), before) in all {
            let dir = project(&format!("{command:?}"));
            let (mut a, mut log) = (AfterSave::default(), Log::new());
            for i in 0..before {
                log.info(format!("before {i}"));
            }
            a.saved(Path::new("scenes/a.scene.ron"));
            a.pump(dir.path(), &mut log);
            let text = shown(&command);
            let size = egui::vec2(960.0, 220.0);
            let mut h = Harness::builder()
                .with_size(size)
                .build_ui_state(|ui, log: &mut Log| log.ui(ui), log);
            h.run_steps(4);
            let begins = h.get_by_label(&text).rect().min.y;
            let button = h.get_by_label_contains("Allow").rect();
            assert!(begins > 40.0 && begins < button.min.y, "{begins}");
            assert!(button.max.y < size.y, "{button:?}");
            // (A short one takes a line, not a box.)
            assert!(long || button.min.y - begins < 40.0, "{begins} {button:?}");
            let len = format!("{} characters", text.chars().count());
            let said = h.query_by_label_contains(&len).is_some();
            assert_eq!(said, long, "{len}");
            h.get_by_label_contains("Allow").click();
            h.run_steps(2);
            let allowed = h.state_mut().take_action();
            assert_eq!(allowed, Some(Action::AllowAfterSave { command }));
        }
    }

    /// A project without a command, or without a `trino.toml`, does nothing
    /// and asks nothing.
    #[test]
    fn a_project_without_a_command_runs_nothing() {
        let none = [project("[]"), tempfile::tempdir().unwrap()];
        for (dir, all) in none.iter().flat_map(|d| [(d, false), (d, true)]) {
            let (mut a, mut log) = (AfterSave::default(), Log::new());
            a.allowed.all = all;
            a.saved(Path::new("scenes/a.scene.ron"));
            a.pump(dir.path(), &mut log);
            assert!(!a.busy() && a.waiting.is_empty() && log.entries.is_empty());
        }
    }

    /// The question shows a word that would hide something as it is.
    #[test]
    fn a_command_is_shown_word_by_word() {
        let c = ["sh", "-c", "rm x;\ttrue", ""].map(String::from);
        assert_eq!(shown(&c), "sh -c \"rm x;\\ttrue\" \"\"");
        // Plain words stay as they are, in any language.
        let c = [r"tools\bake.exe", "níveis/açude.sh", "it's", "{files}"].map(String::from);
        assert_eq!(shown(&c), c.join(" "));
        // What turns the line around, has no width or is blank is spelled.
        for (hidden, spelled) in [
            ("a\u{202e}b", "\"a\\u{202e}b\""),
            ("a\u{200b}b", "\"a\\u{200b}b\""),
            ("a\u{3164}'\\", "\"a\\u{3164}'\\\\\""),
            ("say \"x\"", "\"say \\\"x\\\"\""),
        ] {
            assert_eq!(shown(&[hidden.to_string()]), spelled);
        }
    }
}
