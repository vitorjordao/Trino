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

/// Which commands the person allowed, for which project.
#[derive(Debug, Default)]
struct Allowed {
    /// Where the answers are kept (`~/.config/trino/after-save.txt`); `None`:
    /// for this session only.
    file: Option<PathBuf>,
    lines: Vec<String>,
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
        let lines = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| t.lines().map(String::from).collect())
            .unwrap_or_default();
        Allowed {
            file,
            lines,
            all: false,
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
        self.all || Self::line(root, command).is_some_and(|l| self.lines.contains(&l))
    }

    fn set(&mut self, root: &Path, command: &[String], on: bool) -> Result<(), String> {
        let line = Self::line(root, command).ok_or("the project's folder can't be read")?;
        self.lines.retain(|l| *l != line);
        if on {
            self.lines.push(line);
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        let said = |e: std::io::Error| format!("{}: {e}", file.display());
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(said)?;
        }
        let text: String = self.lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(file, text).map_err(said)
    }
}

/// `command` as a person reads it: a word with a space (or anything a line
/// can hide) is quoted.
fn shown(command: &[String]) -> String {
    let word = |w: &String| {
        let plain = |c: char| !c.is_whitespace() && !c.is_control() && c != '"';
        if !w.is_empty() && w.chars().all(plain) {
            w.clone()
        } else {
            format!("{w:?}")
        }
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
    run: Option<Running>,
    /// The command as last read, for the File menu (it asks every frame).
    read: Option<(Instant, Result<Vec<String>, String>)>,
}

struct Running {
    process: GameProcess,
    since: Instant,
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

    /// The person saved `file` (a scene or a prefab).
    pub fn saved(&mut self, file: &Path) {
        let file = crate::play_game::slashed(file);
        if !self.waiting.contains(&file) {
            self.waiting.push(file);
        }
        self.held = false;
    }

    /// A run is going.
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// Each frame: the run's output into the Console, its end, and the next
    /// run when something waits for one.
    pub fn pump(&mut self, root: &Path, log: &mut Log) {
        self.read_output(log);
        if self.run.is_some() || self.waiting.is_empty() || self.held {
            return;
        }
        let config = match EditorConfig::load(root) {
            Ok(c) => c,
            Err(e) => {
                self.waiting.clear();
                return log.toast(Level::Error, format!("after the save: {e}"));
            }
        };
        let command = config.after_save.clone();
        if command.is_empty() {
            self.waiting.clear();
            return;
        }
        if !self.allowed.has(root, &command) {
            self.held = true;
            if self.asked.as_ref() != Some(&command) {
                log.push_with(
                    Level::Warn,
                    format!(
                        "This project's trino.toml runs a command after each save. It runs \
                         with your permissions, as Play does: allow it if you trust the \
                         project.  {}",
                        shown(&command)
                    ),
                    Some(Action::AllowAfterSave {
                        command: command.clone(),
                    }),
                );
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
                    process,
                    since: Instant::now(),
                });
            }
            Err(e) => log.toast(
                Level::Error,
                format!("after the save: `{program}` did not start: {e}"),
            ),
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
            self.run = None;
            if exit.ok {
                log.push(Level::Ok, format!("after the save: done in {secs:.1} s"));
            } else {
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
        if on {
            log.info(format!("after each save: {}", shown(command)));
        } else {
            self.asked = Some(command.to_vec());
            self.waiting.clear();
            log.info("nothing runs after a save now");
        }
    }

    /// End the run, and what waits for one.
    pub fn stop(&mut self, log: &mut Log) {
        self.waiting.clear();
        if let Some(run) = self.run.take() {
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
            .is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(2))
        {
            let read = EditorConfig::load(root).map(|c| c.after_save);
            self.read = Some((Instant::now(), read));
        }
        let Some((_, Ok(command))) = &self.read else {
            return;
        };
        if command.is_empty() {
            return;
        }
        let command = command.clone();
        let mut on = self.allowed.has(root, &command);
        if ui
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
    }
}
