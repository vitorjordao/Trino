//! Updates, from inside the editor: is the engine's branch ahead of this
//! editor, and (for an install the updater owns) pull, rebuild, restart.
//!
//! The work is the `trino-install` crate's, the same code as `cargo xtask
//! update`. Two kinds of editor:
//!
//! - a **managed install** (`cargo xtask install`): follows its channel
//!   (`main` by default), updates in place and restarts;
//! - a **development checkout** (`cargo xtask editor`, `cargo run`): only
//!   told that `origin/main` moved. Nothing is fetched into it or changed.
//!
//! A person's start checks once in the background with `git ls-remote`
//! (nothing is written anywhere). `TRINO_EDITOR_UPDATE=off` turns that
//! off; a scripted start (any `TRINO_EDITOR_*` hook) and the tests never
//! check.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use egui::RichText;
use trino_install::{
    Applied, Build, EngineState, Layout, Probe, UpdateState, UpdateStatus, check, check_install,
    default_cargo, engine_state, is_managed, update_install,
};

use crate::app::{App, engine_dir};
use crate::log::Level;
use crate::theme::{self, c, icon};

/// The branch a development checkout is compared with.
const MAIN: &str = "main";
/// Progress lines the window keeps.
const TAIL: usize = 12;

/// The crate's version (`Cargo.toml`).
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub enum State {
    /// Not checked (yet).
    Idle,
    Checking,
    Known(UpdateStatus),
    Failed(String),
    /// Pulling and building; the last lines of the output.
    Updating(Vec<String>),
    /// Done: the next start runs the new editor.
    Updated(Applied),
}

enum Msg {
    Engine(Option<EngineState>),
    Status(Result<UpdateStatus, String>),
    Progress(String),
    Applied(Result<Applied, String>),
}

pub struct Updater {
    /// The checkout this editor was built from.
    engine: PathBuf,
    layout: Option<Layout>,
    /// An install the updater owns (it updates in place).
    pub managed: bool,
    /// The commit the running editor's sources were at when it started.
    pub current: Option<EngineState>,
    pub state: State,
    rx: Option<Receiver<Msg>>,
    /// Help › Check for Updates: the window shows.
    pub show: bool,
    /// The "update available" toast was shown.
    told: bool,
}

impl Updater {
    /// `auto`: look for an update in the background right away (a person's
    /// start; see the module's notes).
    pub fn new(auto: bool) -> Self {
        let engine = engine_dir();
        let layout = Layout::for_user();
        let managed = layout.as_ref().is_some_and(|l| is_managed(l, &engine));
        let mut u = Updater {
            engine,
            layout,
            managed,
            current: None,
            state: State::Idle,
            rx: None,
            show: false,
            told: false,
        };
        let off = std::env::var("TRINO_EDITOR_UPDATE").is_ok_and(|v| v == "off" || v == "0");
        if auto && !off {
            u.check(Probe::Remote);
        }
        u
    }

    /// Whether a check or an update is running.
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Updating(_))
    }

    /// The channel has commits this editor lacks, or the last update never
    /// finished building.
    pub fn available(&self) -> bool {
        matches!(&self.state, State::Known(s) if needs_update(s.state))
    }

    /// Ask the remote, on a worker thread. `Probe::Fetch` (the window's
    /// button) also learns the commit list, in a managed install only: a
    /// development checkout is never fetched into.
    pub fn check(&mut self, probe: Probe) {
        if self.busy() {
            return;
        }
        let (tx, rx) = channel();
        let engine = self.engine.clone();
        let layout = self.layout.clone().filter(|_| self.managed);
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Engine(engine_state(&engine).ok()));
            let status = match &layout {
                Some(l) => check_install(l, probe).map(|(_, s)| s),
                None => check(&engine, MAIN, Probe::Remote),
            };
            let _ = tx.send(Msg::Status(status));
        });
        self.rx = Some(rx);
        self.state = State::Checking;
    }

    /// Pull the channel and rebuild the editor (a managed install).
    pub fn update(&mut self) {
        let Some(layout) = self.layout.clone().filter(|_| self.managed) else {
            return;
        };
        if self.busy() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let progress = tx.clone();
            let build = Build::Cargo {
                cargo: default_cargo(),
            };
            let done = update_install(&layout, build, &mut |line| {
                let _ = progress.send(Msg::Progress(line.to_string()));
            });
            let _ = tx.send(Msg::Applied(done));
        });
        self.rx = Some(rx);
        self.state = State::Updating(Vec::new());
    }

    /// Take what the worker sent; `true` when something changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let mut changed = false;
        let mut done = false;
        for msg in rx.try_iter() {
            changed = true;
            match msg {
                Msg::Engine(e) => {
                    if self.current.is_none() {
                        self.current = e;
                    }
                }
                Msg::Status(Ok(s)) => {
                    self.state = State::Known(s);
                    done = true;
                }
                Msg::Status(Err(e)) => {
                    self.state = State::Failed(e);
                    done = true;
                }
                Msg::Progress(line) => {
                    if let State::Updating(lines) = &mut self.state {
                        lines.push(line);
                        if lines.len() > TAIL {
                            let extra = lines.len() - TAIL;
                            lines.drain(..extra);
                        }
                    }
                }
                Msg::Applied(Ok(a)) => {
                    self.state = State::Updated(a);
                    done = true;
                }
                Msg::Applied(Err(e)) => {
                    self.state = State::Failed(e);
                    done = true;
                }
            }
        }
        if done {
            self.rx = None;
        }
        changed
    }

    /// Start the updated editor (a managed install's launcher), detached:
    /// on `project`, or on its own launcher.
    pub fn restart(&self, project: Option<&std::path::Path>) -> Result<(), String> {
        let layout = self.layout.as_ref().ok_or("no install to restart")?;
        std::process::Command::new(&layout.launcher)
            .args(project)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", layout.launcher.display()))
    }
}

/// One line saying where the editor stands (the menu, the launcher, the
/// window's heading).
pub fn summary(state: &State, managed: bool) -> String {
    match state {
        State::Idle => "Updates: not checked yet".into(),
        State::Checking => "Checking for updates…".into(),
        State::Failed(e) => format!("Update check failed: {}", first_line(e)),
        State::Updating(_) => "Updating: pulling and building…".into(),
        State::Updated(a) if a.changed => format!("Updated to {}: restart to use it", a.to),
        State::Updated(_) => "Already up to date".into(),
        State::Known(s) => match s.state {
            UpdateState::UpToDate => format!("Up to date with {}", s.channel),
            UpdateState::Ahead => format!("Ahead of {} (local commits)", s.channel),
            UpdateState::ChannelGone => format!("origin has no branch `{}`", s.channel),
            UpdateState::NeedsBuild => {
                "The last update did not finish building: update to build it".into()
            }
            UpdateState::Available => match s.behind {
                Some(1) => format!("1 new commit on {}", s.channel),
                Some(n) => format!("{n} new commits on {}", s.channel),
                None if managed => format!("An update is available on {}", s.channel),
                None => format!("{} has moved on: git pull updates this checkout", s.channel),
            },
        },
    }
}

/// The states an update changes: new commits, or a build to finish.
fn needs_update(state: UpdateState) -> bool {
    matches!(state, UpdateState::Available | UpdateState::NeedsBuild)
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// The Help menu's entries.
pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    if ui
        .button(format!("{}  Check for Updates…", icon::ARROWS_CLOCKWISE))
        .on_hover_text(if app.update.managed {
            "This install follows the engine's branch: look for new commits, update, restart"
        } else {
            "This editor runs from a development checkout: see whether origin/main moved"
        })
        .clicked()
    {
        app.update.show = true;
        app.update.check(if app.update.managed {
            Probe::Fetch
        } else {
            Probe::Remote
        });
    }
    if app.update.available() {
        ui.label(
            RichText::new(summary(&app.update.state, app.update.managed))
                .size(11.5)
                .color(c::WARN),
        );
    }
}

/// Once a frame: take the worker's news, say so once, draw the window.
pub fn frame(app: &mut App, ctx: &egui::Context) {
    if app.update.busy() {
        // The worker has no way to wake the UI: look again soon.
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    app.update.poll();
    if app.update.available() && !app.update.told {
        app.update.told = true;
        app.log.toast(
            Level::Ok,
            format!(
                "{} {} (Help › Check for Updates)",
                icon::ARROWS_CLOCKWISE,
                summary(&app.update.state, app.update.managed)
            ),
        );
    }
    if let Some(Act::Restart) = window(&mut app.update, ctx) {
        // Through the unsaved-changes question, like any other exit.
        app.leave(ctx, crate::app::Leave::Restart);
    }
}

/// What the Updates window asks its owner to do.
pub enum Act {
    /// Leave, and start the updated editor.
    Restart,
}

/// The Updates window (while `u.show`): where the editor stands, what an
/// update brings, Update / Restart Now for a managed install.
pub fn window(u: &mut Updater, ctx: &egui::Context) -> Option<Act> {
    if !u.show {
        return None;
    }
    let mut open = true;
    let mut act: Option<&'static str> = None;
    egui::Window::new(format!("{}  Updates", icon::ARROWS_CLOCKWISE))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(460.0);
            let u = &*u;
            let running = match &u.current {
                Some(e) => format!("Trino {} ({}, {})", version(), e.short, e.date),
                None => format!("Trino {}", version()),
            };
            ui.label(RichText::new(running).family(theme::bold()));
            ui.label(
                RichText::new(if u.managed {
                    format!("Installed in {}", u.engine.display())
                } else {
                    format!(
                        "A development checkout ({}): it is reported on, never changed. \
                         `cargo xtask install` makes an install that updates itself.",
                        u.engine.display()
                    )
                })
                .size(11.5)
                .color(c::TEXT_WEAK),
            );
            ui.add_space(8.0);
            let color = match &u.state {
                State::Failed(_) => c::ERROR,
                State::Known(s) if needs_update(s.state) => c::WARN,
                State::Updated(a) if a.changed => c::PLAY,
                _ => c::TEXT,
            };
            ui.horizontal(|ui| {
                if u.busy() {
                    ui.spinner();
                }
                ui.label(RichText::new(summary(&u.state, u.managed)).color(color));
            });
            match &u.state {
                State::Failed(e) => {
                    ui.label(RichText::new(e).monospace().size(11.0).color(c::TEXT_WEAK));
                }
                State::Known(s) => changes(ui, &s.changes),
                State::Updated(a) => changes(ui, &a.changes),
                State::Updating(lines) => {
                    egui::Frame::new()
                        .fill(c::BG0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_height(120.0);
                            ui.set_width(ui.available_width());
                            for l in lines {
                                ui.label(
                                    RichText::new(crate::app::elide_start(l, 70))
                                        .monospace()
                                        .size(11.0)
                                        .color(c::TEXT_WEAK),
                                );
                            }
                        });
                    ui.label(
                        RichText::new("A rebuild takes several minutes. Keep working meanwhile.")
                            .size(11.5)
                            .color(c::TEXT_FAINT),
                    );
                }
                _ => {}
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &u.state {
                        State::Updated(a)
                            if a.changed
                                && u.managed
                                && theme::primary_button(ui, "Restart Now").clicked() =>
                        {
                            act = Some("restart");
                        }
                        State::Known(s)
                            if needs_update(s.state)
                                && u.managed
                                && theme::primary_button(ui, "Update").clicked() =>
                        {
                            act = Some("update");
                        }
                        _ => {}
                    }
                    if ui
                        .add_enabled(!u.busy(), egui::Button::new("Check Again"))
                        .clicked()
                    {
                        act = Some("check");
                    }
                });
            });
        });
    u.show = open;
    match act {
        Some("check") => u.check(if u.managed {
            Probe::Fetch
        } else {
            Probe::Remote
        }),
        Some("update") => u.update(),
        Some("restart") => return Some(Act::Restart),
        _ => {}
    }
    None
}

/// The commits an update brings (newest first, the first few).
fn changes(ui: &mut egui::Ui, list: &[trino_install::Change]) {
    if list.is_empty() {
        return;
    }
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .max_height(180.0)
        .show(ui, |ui| {
            for ch in list.iter().take(30) {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&ch.short)
                            .monospace()
                            .size(11.0)
                            .color(c::ACCENT_TEXT),
                    );
                    ui.label(RichText::new(&ch.date).size(11.0).color(c::TEXT_FAINT));
                    ui.label(RichText::new(crate::app::elide_end(&ch.subject, 52)).size(12.0));
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: UpdateState, behind: Option<usize>) -> UpdateStatus {
        UpdateStatus {
            channel: "main".into(),
            current: "a".repeat(40),
            latest: "b".repeat(40),
            state,
            behind,
            ahead: None,
            changes: Vec::new(),
            dirty: false,
            branch: Some("main".into()),
        }
    }

    #[test]
    fn the_summary_names_the_state_and_what_to_do() {
        let known = |s, b| State::Known(status(s, b));
        assert_eq!(
            summary(&known(UpdateState::UpToDate, None), true),
            "Up to date with main"
        );
        assert_eq!(
            summary(&known(UpdateState::Available, Some(1)), true),
            "1 new commit on main"
        );
        assert_eq!(
            summary(&known(UpdateState::Available, Some(7)), true),
            "7 new commits on main"
        );
        // An ls-remote check knows no count; a development checkout is
        // told what updates it, since the editor won't.
        assert_eq!(
            summary(&known(UpdateState::Available, None), true),
            "An update is available on main"
        );
        assert!(summary(&known(UpdateState::Available, None), false).contains("git pull"));
        assert!(summary(&known(UpdateState::ChannelGone, None), true).contains("no branch"));
        assert_eq!(
            summary(&State::Failed("fatal: no network\nmore".into()), true),
            "Update check failed: fatal: no network"
        );
        let applied = |changed| {
            State::Updated(Applied {
                changed,
                from: "aaaaaaa".into(),
                to: "bbbbbbb".into(),
                changes: Vec::new(),
            })
        };
        assert!(summary(&applied(true), true).contains("restart"));
        assert_eq!(summary(&applied(false), true), "Already up to date");
    }

    #[test]
    fn nothing_checks_unless_asked() {
        // The tests and scripted runs build the updater with `auto` off: no
        // thread, no network.
        let u = Updater::new(false);
        assert!(matches!(u.state, State::Idle));
        assert!(!u.busy() && !u.available());
    }
}
