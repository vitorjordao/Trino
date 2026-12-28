//! The Problems tab (issue #335): what is wrong with the open document and,
//! when asked, with the whole project, one row each. A click selects the
//! entity and frames it, opening its scene or prefab first when it is
//! another file's.
//!
//! Two sources. The document's own, as the editor resolves it: they come
//! and go with each edit. And a run of `scene check`
//! (`trino_asset_pipeline::scene_check`, the command's own code) on a
//! thread, over the files as they are on disk: after each save, for the file
//! saved, and by the button for all of them.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, RichText};
use trino_asset_pipeline::scene_check::{Checker, Level, Problem};
use trino_scene::{Library, Scene};

use crate::app::{App, Cmd};
use crate::doc::DocKind;
use crate::theme::{self, c, icon};

#[derive(Default)]
pub struct Problems {
    job: Option<Receiver<Checked>>,
    /// Saved during a run: these next.
    again: Option<Vec<PathBuf>>,
    pub checked: Option<Checked>,
    /// Where a clicked problem of another file leads, once it is open.
    pub go: Option<Row>,
}

/// What the check said, of every file it has read.
pub struct Checked {
    /// The scenes it read; the project's prefabs come with any of them.
    pub scenes: Vec<PathBuf>,
    pub rows: Vec<Row>,
    /// It read every scene there is under `scenes/`.
    pub all: bool,
}

impl Checked {
    /// `new` in the place of what was said of its files, of the project and
    /// of its prefabs. What was said of the other scenes stays, and what only
    /// a check of them all can see, until one says otherwise.
    fn take(&mut self, new: Checked) {
        // (One it would have read and did not is no more.)
        let gone = |f: &PathBuf| new.all && f.starts_with("scenes");
        let other = |f: &PathBuf| is_scene(f) && !new.scenes.contains(f) && !gone(f);
        self.rows.retain(|r| match r.across {
            true => !new.all && !new.rows.contains(r),
            false => r.file.as_ref().is_some_and(other),
        });
        self.scenes.retain(other);
        self.rows.extend(new.rows);
        self.scenes.extend(new.scenes);
    }
}

/// The scenes under `scenes/`, its subfolders too.
fn all_scenes(root: &Path) -> Vec<PathBuf> {
    let mut all = crate::scenes::list(root);
    all.retain(|s| s.starts_with("scenes"));
    all
}

fn is_scene(file: &Path) -> bool {
    file.to_string_lossy().ends_with(".scene.ron")
}

/// One problem, with the file as the editor names it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub level: Level,
    pub file: Option<PathBuf>,
    pub entity: Option<Vec<usize>>,
    /// The entity's name path when it was checked: an edit since may have
    /// put it at another index.
    pub name: String,
    pub message: String,
    /// The document itself says it while it is open ([`Problem::resolved`]).
    pub live: bool,
    /// Only a check of all the scenes finds it ([`Problem::across`]).
    pub across: bool,
}

impl Row {
    fn of(p: Problem, root: &Path) -> Row {
        Row {
            level: p.level,
            file: p.file.map(|f| crate::scenes::normalize(root, &f)),
            entity: p.entity,
            name: p.name,
            message: p.message,
            live: p.resolved,
            across: p.across,
        }
    }

    /// The entity it is about in `scene`, where it is now.
    fn find(&self, scene: &Scene) -> Option<Vec<usize>> {
        let at = self.entity.as_ref()?;
        if scene.draw_name(at).as_deref() == Some(&self.name) {
            return Some(at.clone());
        }
        scene.find_draw_name(&self.name)
    }
}

impl Problems {
    /// Check `scenes` (files of the project at `root`) on a thread. During a
    /// run they wait for their turn.
    pub fn check(&mut self, root: &Path, lib: &Library, scenes: Vec<PathBuf>) {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        let named = |s: PathBuf| crate::scenes::normalize(&root, &s);
        let scenes: Vec<PathBuf> = scenes.into_iter().map(named).collect();
        if self.job.is_some() {
            let again = self.again.get_or_insert_default();
            again.extend(scenes);
            again.sort();
            again.dedup();
            return;
        }
        // The files as they are, like the command; what the models are like
        // is known already.
        let (bounds, submeshes, impostors) = (
            lib.model_bounds.clone(),
            lib.model_submeshes.clone(),
            lib.impostors.clone(),
        );
        let (say, done) = channel();
        self.job = Some(done);
        std::thread::spawn(move || {
            let mut lib = Library::load(&root);
            lib.model_bounds = bounds;
            lib.model_submeshes = submeshes;
            lib.impostors = impostors;
            let mut check = Checker::new(&root, &lib);
            for s in &scenes {
                check.scene_file(&root.join(s));
            }
            let problems = check.report.problems.into_iter();
            let all = all_scenes(&root);
            let _ = say.send(Checked {
                rows: problems.map(|p| Row::of(p, &root)).collect(),
                all: !all.is_empty() && all.iter().all(|s| scenes.contains(s)),
                scenes,
            });
        });
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Take a finished run. True when there is one.
    fn poll(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        match job.try_recv() {
            Ok(new) => match &mut self.checked {
                Some(checked) => checked.take(new),
                None => self.checked = Some(new),
            },
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {}
        }
        self.job = None;
        true
    }
}

impl App {
    /// The problems known now, those in `some` of them
    /// ([`App::problems_count`]): the open document's, then the last check's
    /// that are not among them.
    pub fn problems(&self, some: std::ops::Range<usize>) -> Vec<Row> {
        let said = &self.resolved.warnings;
        let live = some.start.min(said.len())..some.end.min(said.len());
        let rest = some.start.max(said.len())..some.end.max(said.len());
        let live = live.map(|i| {
            let entity = self.resolved.warned(i).map(<[usize]>::to_vec);
            let at = entity.as_ref().and_then(|p| self.doc.scene.draw_name(p));
            Row {
                level: Level::Error,
                file: Some(self.doc.path.clone()),
                entity,
                name: at.unwrap_or_default(),
                message: said[i].clone(),
                live: true,
                across: false,
            }
        });
        let checked = self.checked_only().skip(rest.start - said.len());
        live.chain(checked.take(rest.len()).cloned()).collect()
    }

    /// The last check's problems the open document does not say itself.
    fn checked_only(&self) -> impl Iterator<Item = &Row> {
        let checked = self.problems.checked.iter().flat_map(|c| &c.rows);
        checked.filter(|r| !r.live || r.file.as_ref() != Some(&self.doc.path))
    }

    /// How many [`App::problems`] there are, for the tab's title.
    pub fn problems_count(&self) -> usize {
        self.resolved.warnings.len() + self.checked_only().count()
    }

    /// Check what was just saved.
    pub fn check_saved(&mut self) {
        let scenes = match self.doc.kind {
            DocKind::Scene => vec![self.doc.path.clone()],
            // A prefab is checked with the project; the scene it was opened
            // from may break with it.
            DocKind::Prefab { .. } => self.parked.iter().map(|d| d.path.clone()).collect(),
        };
        self.check_files(scenes);
    }

    /// Check these files of the project (prefabs are checked with any).
    pub fn check_files(&mut self, mut files: Vec<PathBuf>) {
        files.retain(|f| is_scene(f));
        self.problems.check(&self.project.root, &self.lib, files);
    }

    /// Once a frame: a run that ended, a click that waited for its file.
    pub fn poll_problems(&mut self, ctx: &egui::Context) {
        if self.problems.poll()
            && let Some(next) = self.problems.again.take()
        {
            self.problems.check(&self.project.root, &self.lib, next);
        }
        if self.problems.running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(row) = self.problems.go.take()
            && row.file.as_ref() == Some(&self.doc.path)
        {
            self.go_to_problem(&row);
        }
    }

    /// Select and frame what `row` is about. In another file, open it first
    /// and go on the next frame.
    pub fn go_to_problem(&mut self, row: &Row) {
        let Some(file) = &row.file else { return };
        if *file == self.doc.path {
            if let Some(path) = row.find(&self.doc.scene) {
                self.open_ancestors(&path);
                self.cmds.push(Cmd::Select(Some(path.clone())));
                self.cmds.push(Cmd::Focus(path));
            }
            return;
        }
        self.cmds
            .push(match Library::logical_for_file(Path::new(""), file) {
                Some(prefab) => Cmd::EditPrefab(prefab),
                None => Cmd::OpenScene(file.clone()),
            });
        self.problems.go = Some(row.clone());
    }
}

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    let count = app.problems_count();
    ui.horizontal(|ui| {
        let all = ui
            .add_enabled(
                !app.problems.running(),
                egui::Button::new(format!("{}  Check all scenes", icon::CHECKS)),
            )
            .on_hover_text(
                "cargo xtask scene check, as the files are on disk: the project's prefabs and \
                 every scene under scenes/, its subfolders too",
            );
        if all.clicked() {
            let root = &app.project.root;
            let scenes = all_scenes(root);
            app.problems.check(root, &app.lib, scenes);
        }
        let text = match (&app.problems.checked, app.problems.running()) {
            (_, true) => "Checking…".into(),
            (None, _) => "Checked at each save".into(),
            (Some(c), _) => format!("Last check: {} scene(s) and the prefabs", c.scenes.len()),
        };
        ui.label(RichText::new(text).color(c::TEXT_FAINT));
    });
    ui.separator();
    if count == 0 {
        theme::empty_state(
            ui,
            icon::CHECK_CIRCLE,
            "No problems",
            "What the scene check finds is listed here; a click leads to the entity.",
        );
        return;
    }
    let mut go = None;
    let height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show_rows(ui, height, count, |ui, seen| {
            for row in &app.problems(seen) {
                let (glyph, color) = match row.level {
                    Level::Error => (icon::X_CIRCLE, c::ERROR),
                    Level::Warning => (icon::WARNING, c::WARN),
                };
                let here = row.file.as_ref() == Some(&app.doc.path);
                let mut text = egui::text::LayoutJob::default();
                let mut add = |s: &str, color| {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    text.append(s, 0.0, egui::TextFormat::simple(font, color));
                };
                add(&format!("{glyph}  "), color);
                if let Some(file) = row.file.as_ref().filter(|_| !here) {
                    add(&format!("{}  ", file.display()), c::TEXT_FAINT);
                }
                add(&row.message, c::TEXT);
                let label = egui::Label::new(text)
                    .truncate()
                    .sense(egui::Sense::click());
                let r = ui.add(label).on_hover_text(&row.message);
                if row.file.is_some() && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                {
                    go = Some(row.clone());
                }
            }
        });
    if let Some(row) = go {
        app.go_to_problem(&row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A check speaks for the scenes under `scenes/` when it read them all,
    /// the ones in subfolders too, and never in a project that has none there.
    #[test]
    fn a_check_knows_whether_it_read_every_scene() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let write = |file: &str| {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, Scene::new("one").to_ron()).unwrap();
        };
        let check = |scenes: Vec<PathBuf>| {
            let mut p = Problems::default();
            p.check(root, &Library::default(), scenes);
            while !p.poll() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            p.checked.unwrap()
        };
        write("levels/far.scene.ron");
        assert!(!check(vec!["levels/far.scene.ron".into()]).all);
        write("scenes/top.scene.ron");
        write("scenes/world/deep.scene.ron");
        assert!(!check(vec!["scenes/top.scene.ron".into()]).all);
        let all = all_scenes(root);
        let names = ["scenes/top.scene.ron", "scenes/world/deep.scene.ron"];
        assert_eq!(all, names.map(PathBuf::from));
        assert!(check(all).all);
    }

    /// A save checks one file: what was said of the others stays, and what
    /// was said of it and of the prefabs is what is said now.
    #[test]
    fn a_check_of_one_file_keeps_what_was_said_of_the_others() {
        let row = |file: &str, message: &str| Row {
            level: Level::Error,
            file: Some(file.into()),
            entity: None,
            name: String::new(),
            message: message.into(),
            live: false,
            across: false,
        };
        let clash = |file: &str| Row {
            across: true,
            ..row(file, "a type here, another there")
        };
        let (a, b) = ("scenes/a.scene.ron", "scenes/b.scene.ron");
        let lamp = "prefabs/lamp.prefab.ron";
        let mut all = Checked {
            all: true,
            scenes: vec![a.into(), b.into()],
            rows: vec![row(lamp, "old"), row(a, "old"), row(b, "kept")],
        };
        all.take(Checked {
            all: false,
            scenes: vec![a.into()],
            rows: vec![row(a, "new"), row(lamp, "new")],
        });
        assert_eq!(all.rows, [row(b, "kept"), row(a, "new"), row(lamp, "new")]);
        assert_eq!(all.scenes, [PathBuf::from(b), a.into()]);
        all.rows.push(clash(a));
        let mended = |all| Checked {
            all,
            scenes: vec![a.into()],
            rows: Vec::new(),
        };
        all.take(mended(false));
        assert_eq!(all.rows, [row(b, "kept"), clash(a)], "a alone says no more");
        // The same clash again is the same row.
        for _ in 0..2 {
            all.take(Checked {
                all: false,
                scenes: vec![a.into(), b.into()],
                rows: vec![row(b, "kept"), clash(a)],
            });
            assert_eq!(all.rows, [row(b, "kept"), clash(a)]);
        }
        // A check of them all speaks for the scenes under `scenes/`, the ones
        // that are gone too, and not for one kept elsewhere.
        let far = "levels/far.scene.ron";
        all.rows.push(row(far, "kept"));
        all.take(mended(true));
        assert_eq!(all.rows, [row(far, "kept")]);
    }
}
