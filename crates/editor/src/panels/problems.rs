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
use trino_asset_pipeline::scene_check::{
    Checker, Level, Problem, in_levels, scene_files, seen_again,
};
use trino_scene::{Library, Scene};

use crate::app::{App, Cmd};
use crate::doc::{Doc, DocKind};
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
}

impl Checked {
    /// `new` in the place of what was said of its files, of the project and
    /// of its prefabs. What was said of the other scenes stays while they
    /// `exist`, what takes two scenes to see until a check reads both, and what
    /// is wrong with a part in one level until that level is checked again:
    /// the check of another one reads the part too, and says nothing of it.
    fn take(&mut self, new: Checked, exists: impl Fn(&Path) -> bool) {
        self.scenes.retain(|f| exists(f));
        let known = |f: &PathBuf| self.scenes.contains(f) || new.scenes.contains(f);
        let other = |f: &PathBuf| self.scenes.contains(f) && !new.scenes.contains(f);
        self.rows.retain_mut(|r| match (&r.file, &r.across) {
            (Some(a), Some(b)) => known(a) && known(b) && (other(a) || other(b)),
            (Some(a), None) if r.levels.is_empty() => other(a),
            (Some(a), None) => {
                r.levels.retain(|level| other(level));
                // (The part was read, and not for these: it is in another.)
                r.shared |= !other(a);
                known(a) && !r.levels.is_empty()
            }
            (None, _) => false,
        });
        self.scenes.retain(|f| !new.scenes.contains(f));
        // What is said of a part in one more level is one row.
        let kept = {
            let parts = self.rows.iter().enumerate();
            let parts = parts.filter(|(_, r)| !r.levels.is_empty());
            let parts = parts.map(|(i, r)| (i, r.same()));
            seen_again(parts, new.rows.iter().map(Row::same))
        };
        for (row, kept) in new.rows.into_iter().zip(kept) {
            match kept {
                Some(i) if !row.levels.is_empty() => {
                    let levels = &mut self.rows[i].levels;
                    levels.extend(row.levels);
                    levels.sort();
                    levels.dedup();
                }
                _ => self.rows.push(row),
            }
        }
        self.scenes.extend(new.scenes);
    }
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
    /// The other scene it takes to see it ([`Problem::across`]).
    pub across: Option<PathBuf>,
    /// The levels `file` is a part of that have it ([`Problem::levels`]), and
    /// whether there are others ([`Problem::shared`]).
    pub levels: Vec<PathBuf>,
    pub shared: bool,
}

impl Row {
    fn of(p: Problem, root: &Path) -> Row {
        let named = |f: PathBuf| crate::scenes::normalize(root, &f);
        Row {
            level: p.level,
            file: p.file.map(named),
            entity: p.entity,
            name: p.name,
            message: p.message,
            live: p.resolved,
            across: p.across.map(named),
            levels: p.levels.into_iter().map(named).collect(),
            shared: p.shared,
        }
    }

    /// What makes two rows one: all but the levels.
    fn same(&self) -> impl std::hash::Hash + Eq + '_ {
        (&self.file, &self.entity, &self.message, &self.across)
    }

    /// Where it is, before what is wrong: the file, unless it is `here`, one
    /// of those open, and the level when the file is in several.
    fn place(&self, here: bool) -> String {
        let file = self.file.as_deref().filter(|_| !here);
        let file = file.map(|f| f.display().to_string());
        let levels = self
            .shared
            .then(|| format!("({})", in_levels(&self.levels)));
        let place: Vec<String> = file.into_iter().chain(levels).collect();
        place.join(" ")
    }

    /// The entity it is about in `scene`, where it is now.
    fn find(&self, scene: &Scene) -> Option<Vec<usize>> {
        let at = self.entity.as_ref()?;
        if scene.draw_name(at).as_deref() == Some(&self.name) {
            return Some(at.clone());
        }
        scene.find_draw_name(&self.name)
    }

    /// The same in `doc`, whose scene has more roots than the file it is of
    /// when it is a level in several.
    fn placed(&self, doc: &Doc) -> Option<Vec<usize>> {
        let mut row = self.clone();
        if let (Some(at), Some(file)) = (&mut row.entity, &self.file)
            && let Some(root) = at.first_mut()
        {
            *root = doc.root_of(file, *root).unwrap_or(usize::MAX);
        }
        row.find(&doc.scene)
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
        let palettes = lib.model_palettes.clone();
        let (bounds, submeshes, lods, maps, impostors) = (
            lib.model_bounds.clone(),
            lib.model_submeshes.clone(),
            lib.model_lods.clone(),
            lib.model_maps.clone(),
            lib.impostors.clone(),
        );
        let collision = lib.collision.clone();
        let (say, done) = channel();
        self.job = Some(done);
        std::thread::spawn(move || {
            let mut lib = Library::load(&root);
            lib.model_bounds = bounds;
            lib.collision = collision;
            lib.model_submeshes = submeshes;
            lib.model_lods = lods;
            lib.model_maps = maps;
            lib.model_palettes = palettes;
            lib.impostors = impostors;
            let mut check = Checker::new(&root, &lib);
            for s in &scenes {
                check.scene_file(&root.join(s));
            }
            // (A level in several files is checked whole, whichever was
            // saved: every one of them is known now.)
            let mut scenes = scenes;
            let read = check.report.files.into_iter();
            scenes.extend(read.map(|f| crate::scenes::normalize(&root, &f)));
            scenes.sort();
            scenes.dedup();
            let problems = check.report.problems.into_iter();
            let _ = say.send(Checked {
                rows: problems.map(|p| Row::of(p, &root)).collect(),
                scenes,
            });
        });
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Take a finished run, of the project at `root`. True when there is one.
    fn poll(&mut self, root: &Path) -> bool {
        let Some(job) = &self.job else { return false };
        match job.try_recv() {
            Ok(new) => match &mut self.checked {
                Some(checked) => checked.take(new, |f| root.join(f).is_file()),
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
        let (seen, away) = (&self.resolved.warnings, &self.away.said);
        // What refuses nothing comes after.
        let notes = &self.resolved.notes;
        let errors = seen.len() + away.len();
        let said = errors + notes.len();
        let live = some.start.min(said)..some.end.min(said);
        let rest = some.start.max(said)..some.end.max(said);
        let live = live.map(|i| {
            let (level, entity, message) = match (i.checked_sub(errors), i.checked_sub(seen.len()))
            {
                (Some(i), _) => {
                    let at = self.resolved.noted(i).map(<[usize]>::to_vec);
                    (Level::Warning, at, &notes[i])
                }
                (None, Some(i)) => (Level::Error, away[i].0.clone(), &away[i].1),
                (None, None) => {
                    let at = self.resolved.warned(i).map(<[usize]>::to_vec);
                    (Level::Error, at, &seen[i])
                }
            };
            let at = entity.as_ref().and_then(|p| self.doc.scene.draw_name(p));
            // (Of a level in several files, where its own file has it.)
            let (file, entity) = match entity.map(|p| self.doc.in_file(&p)) {
                Some((file, at)) => (file, Some(at)),
                None => (&*self.doc.path, None),
            };
            Row {
                level,
                file: Some(file.to_path_buf()),
                entity,
                name: at.unwrap_or_default(),
                message: message.clone(),
                live: true,
                across: None,
                levels: Vec::new(),
                shared: false,
            }
        });
        let checked = self.checked_only().skip(rest.start - said);
        live.chain(checked.take(rest.len()).cloned()).collect()
    }

    /// The last check's problems the open document does not say itself.
    fn checked_only(&self) -> impl Iterator<Item = &Row> {
        let checked = self.problems.checked.iter().flat_map(|c| &c.rows);
        checked.filter(|r| !r.live || !self.said_here(r))
    }

    /// Does the open document say what `row` does, which is of a file's
    /// entities? Of a level in several files it says its parts' too, as they
    /// are in it: not what is wrong with one in another level only.
    fn said_here(&self, row: &Row) -> bool {
        let (doc, file) = (&self.doc, row.file.as_ref());
        let Some(file) = file.filter(|f| doc.holds(f)) else {
            return false;
        };
        let here = row.levels.is_empty() || *file == doc.path || row.levels.contains(&doc.path);
        // (Those put away are resolved without the rest: only the check sees
        // that a path which starts in the rest leads nowhere.)
        let away = || self.away.said.iter().any(|(_, m)| *m == row.message);
        here && (!doc.is_file_away(file) || away())
    }

    /// How many [`App::problems`] there are, for the tab's title.
    pub fn problems_count(&self) -> usize {
        let open = self.resolved.warnings.len() + self.resolved.notes.len();
        open + self.away.said.len() + self.checked_only().count()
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
        if self.problems.poll(&self.project.root)
            && let Some(next) = self.problems.again.take()
        {
            self.problems.check(&self.project.root, &self.lib, next);
        }
        if self.problems.running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(row) = self.problems.go.take()
            && row.file.as_ref().is_some_and(|f| self.doc.holds(f))
        {
            self.go_to_problem(&row);
        }
    }

    /// Select and frame what `row` is about. In another file, open it first
    /// and go on the next frame.
    pub fn go_to_problem(&mut self, row: &Row) {
        let Some(file) = &row.file else { return };
        if self.doc.holds(file) {
            if let Some(path) = row.placed(&self.doc) {
                // (Hidden, there is nothing to frame.)
                if let Some(part) = self.doc.whose(&path).checked_sub(1)
                    && self.doc.is_away(&path)
                {
                    self.cmds.push(Cmd::PutAway(part, false));
                }
                self.open_ancestors(&path);
                self.cmds.push(Cmd::Select(Some(path.clone())));
                self.cmds.push(Cmd::Focus(path));
            }
            return;
        }
        // (A part's row is about the level it is in: there its references
        // lead somewhere.)
        let others = self.parked.iter().chain(&self.open_docs);
        let level = others.filter(|d| !d.is_prefab()).find(|d| d.holds(file));
        let scene = level.map_or(file, |d| &d.path).clone();
        self.cmds
            .push(match Library::logical_for_file(Path::new(""), file) {
                Some(prefab) => Cmd::EditPrefab(prefab),
                None => Cmd::OpenScene(scene),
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
                "What cargo xtask scene check reads, as the files are on disk: the project's \
                 prefabs and every scene under scenes/, its subfolders too",
            );
        if all.clicked() {
            let root = &app.project.root;
            let scenes = scene_files(root);
            app.problems.check(root, &app.lib, scenes);
        }
        let text = match (&app.problems.checked, app.problems.running()) {
            (_, true) => "Checking…".into(),
            (None, _) => "Checked at each save".into(),
            (Some(c), _) => format!(
                "Last check: {} scene file(s) and the prefabs",
                c.scenes.len()
            ),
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
                let here = row.file.as_ref().is_some_and(|f| app.doc.holds(f));
                let mut text = egui::text::LayoutJob::default();
                let mut add = |s: &str, color| {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    text.append(s, 0.0, egui::TextFormat::simple(font, color));
                };
                add(&format!("{glyph}  "), color);
                let place = row.place(here);
                if !place.is_empty() {
                    add(&format!("{place}  "), c::TEXT_FAINT);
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

    /// The button reads the files the command reads, each under the name the
    /// editor has for it.
    #[test]
    fn the_button_reads_what_the_command_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let files = [
            "levels/far",
            "scenes/top",
            "scenes/.old/hidden",
            "scenes/dist/sent",
            "scenes/world/deep",
        ];
        for file in files {
            let file = root.join(format!("{file}.scene.ron"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, Scene::new("one").to_ron()).unwrap();
        }
        let mut p = Problems::default();
        p.check(root, &Library::default(), scene_files(root));
        while !p.poll(root) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let read = p.checked.unwrap().scenes;
        let names = ["dist/sent", "top", "world/deep"];
        let names = names.map(|n| PathBuf::from(format!("scenes/{n}.scene.ron")));
        assert_eq!(read, names);
    }

    /// Issue #337: the save of one file of a level has all of it checked, so
    /// what was said of each of its files is replaced.
    #[test]
    fn a_part_is_checked_with_its_level() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let write = |file: &str, text: String| {
            let file = root.join(format!("scenes/{file}.scene.ron"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let mut level = Scene::new("bay");
        level.parts = vec!["bay/north".into(), "bay/south".into()];
        write("bay", level.to_ron());
        for part in ["bay/north", "bay/south", "alone"] {
            write(part, Scene::new("part").to_ron());
        }
        let read = |file: &str| {
            let mut p = Problems::default();
            let file = PathBuf::from(format!("scenes/{file}.scene.ron"));
            p.check(root, &Library::default(), vec![file]);
            while !p.poll(root) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            p.checked.unwrap().scenes
        };
        let names = |names: &[&str]| -> Vec<PathBuf> {
            let file = |n: &&str| PathBuf::from(format!("scenes/{n}.scene.ron"));
            names.iter().map(file).collect()
        };
        let all = names(&["bay", "bay/north", "bay/south"]);
        for file in ["bay", "bay/south"] {
            let mut scenes = read(file);
            scenes.sort_by_key(|f| all.iter().position(|a| a == f));
            assert_eq!(scenes, all, "{file}");
        }
        assert_eq!(read("alone"), names(&["alone"]));
    }

    /// What the check knows of a part in two levels gets to the rows: which of
    /// them has the problem, and that there is another.
    #[test]
    fn a_row_has_the_levels_the_check_says() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let write = |file: &str, text: &str| {
            let file = root.join(format!("scenes/{file}.scene.ron"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let part = r#"(version: 13, name: "gate", entities: [(name: "gate", props: Some((
            kind: "gate", fields: [(key: "to", value: Entity("lever"))],
        )))])"#;
        write("parts/gate", part);
        let level = |name: &str, own: &str| {
            let text = format!(
                r#"(version: 17, name: "{name}", parts: ["parts/gate"], entities: [{own}])"#
            );
            write(name, &text);
        };
        let rows = || {
            let mut p = Problems::default();
            p.check(root, &Library::default(), scene_files(root));
            while !p.poll(root) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            p.checked.unwrap().rows
        };
        level("lake", "");
        let lake = PathBuf::from("scenes/lake.scene.ron");
        let of = |rows: &[Row]| -> Vec<(Vec<PathBuf>, bool)> {
            rows.iter().map(|r| (r.levels.clone(), r.shared)).collect()
        };
        assert_eq!(of(&rows()), [(vec![lake.clone()], false)]);
        level("bay", r#"(name: "lever")"#);
        let rows = rows();
        assert_eq!(of(&rows), [(vec![lake], true)], "the bay has a lever");
        let place = rows[0].place(true);
        // (Windows has the other bar.)
        let place = place.replace('\\', "/");
        assert_eq!(place, "(in the level scenes/lake.scene.ron)");
    }

    /// A save checks one file: what was said of the others stays while they
    /// are there, and what was said of it and of the prefabs is what is said
    /// now.
    #[test]
    fn a_check_of_one_file_keeps_what_was_said_of_the_others() {
        let row = |file: &str, message: &str| Row {
            level: Level::Error,
            file: Some(file.into()),
            entity: None,
            name: String::new(),
            message: message.into(),
            live: false,
            across: None,
            levels: Vec::new(),
            shared: false,
        };
        let check = |scenes: &[&str], rows: &[Row]| Checked {
            scenes: scenes.iter().map(PathBuf::from).collect(),
            rows: rows.to_vec(),
        };
        let there = |_: &Path| true;
        let (a, b) = ("scenes/a.scene.ron", "scenes/b.scene.ron");
        let lamp = "prefabs/lamp.prefab.ron";
        let old = [row(lamp, "old"), row(a, "old"), row(b, "kept")];
        let mut all = check(&[a, b], &old);
        all.take(check(&[a], &[row(a, "new"), row(lamp, "new")]), there);
        assert_eq!(all.rows, [row(b, "kept"), row(a, "new"), row(lamp, "new")]);
        assert_eq!(all.scenes, [PathBuf::from(b), a.into()]);
        // A file that is gone takes its rows with it.
        all.take(check(&[a], &[]), |f| f != Path::new(b));
        assert_eq!((all.rows, all.scenes), (vec![], vec![PathBuf::from(a)]));
    }

    /// What two scenes do to one another stays while a check reads one of
    /// them, and is said once whichever is read first and wherever its entity
    /// is by now.
    #[test]
    fn a_clash_between_scenes_is_said_once_until_both_are_read() {
        let (a, b) = ("scenes/a.scene.ron", "scenes/b.scene.ron");
        let clash = |file: &str, other: &str, at: usize| Row {
            level: Level::Error,
            file: Some(file.into()),
            entity: Some(vec![at]),
            name: "door".into(),
            message: format!("a type here, another in {other}"),
            live: false,
            across: Some(other.into()),
            levels: Vec::new(),
            shared: false,
        };
        let check = |scenes: &[&str], rows: &[Row]| Checked {
            scenes: scenes.iter().map(PathBuf::from).collect(),
            rows: rows.to_vec(),
        };
        let there = |_: &Path| true;
        let mut all = check(&[a, b], &[clash(b, a, 0)]);
        for one in [a, b, "scenes/c.scene.ron"] {
            all.take(check(&[one], &[]), there);
            assert_eq!(all.rows, [clash(b, a, 0)], "{one} alone says no more");
        }
        for next in [clash(b, a, 1), clash(a, b, 0), clash(b, a, 2)] {
            all.take(check(&[a, b], std::slice::from_ref(&next)), there);
            assert_eq!(all.rows, [next]);
        }
        all.take(check(&[b, a], &[]), there);
        assert_eq!(all.rows, [], "mended");
        // One of the two is gone, and the other alone has nothing wrong.
        all.take(check(&[a, b], &[clash(b, a, 0)]), there);
        all.take(check(&[b], &[]), |f| f != Path::new(a));
        assert_eq!(all.rows, []);
    }

    /// Issue #337: a part of two levels. The check of one of them reads the
    /// part and says what it breaks there alone: what was said for the other
    /// stays until that one is checked, and what both have is one row.
    #[test]
    fn a_problem_of_a_part_stays_while_one_of_its_levels_has_it() {
        let (bay, lake) = ("scenes/bay.scene.ron", "scenes/lake.scene.ron");
        let gate = "scenes/gate.scene.ron";
        let row = |message: &str, levels: &[&str], shared: bool| Row {
            level: Level::Error,
            file: Some(gate.into()),
            entity: Some(vec![0]),
            name: "gate".into(),
            message: message.into(),
            live: false,
            across: None,
            levels: levels.iter().map(PathBuf::from).collect(),
            shared,
        };
        let check = |level: &str, rows: &[Row]| Checked {
            scenes: vec![level.into(), gate.into()],
            rows: rows.to_vec(),
        };
        let there = |_: &Path| true;
        // The bay is its only level, then the lake lists it too.
        let mut all = check(bay, &[row("no lever", &[bay], false)]);
        all.take(check(lake, &[row("a tag", &[lake], true)]), there);
        let both = [row("no lever", &[bay], true), row("a tag", &[lake], true)];
        assert_eq!(all.rows, both);
        // The bay again: the lever is there now, and the tag is wrong in both.
        all.take(check(bay, &[row("a tag", &[bay], true)]), there);
        assert_eq!(all.rows, [row("a tag", &[bay, lake], true)]);
        // The same mistake twice in one entity is two rows, of both levels.
        let twice = |level: &str| [row("a tag", &[level], true), row("a tag", &[level], true)];
        all.take(check(bay, &twice(bay)), there);
        all.take(check(lake, &twice(lake)), there);
        let both = row("a tag", &[bay, lake], true);
        assert_eq!(all.rows, [both.clone(), both]);
        all.take(check(bay, &[row("a tag", &[bay], true)]), there);
        let both = [
            row("a tag", &[bay, lake], true),
            row("a tag", &[lake], true),
        ];
        assert_eq!(all.rows, both, "mended once, in the bay");
        all.take(check(lake, &[row("a tag", &[lake], true)]), there);
        assert_eq!(all.rows, [row("a tag", &[bay, lake], true)]);
        // Mended for one of them, and then for the other.
        all.take(check(lake, &[]), there);
        assert_eq!(all.rows, [row("a tag", &[bay], true)]);
        all.take(check(bay, &[]), there);
        assert_eq!(all.rows, []);
        // A level that is gone takes what was wrong in it.
        let mut all = check(bay, &[row("no lever", &[bay], true)]);
        all.take(check(lake, &[]), |f| f != Path::new(bay));
        assert_eq!(all.rows, []);
        // And so does the part.
        let mut all = check(bay, &[row("no lever", &[bay], true)]);
        let other = Checked {
            scenes: vec!["scenes/a.scene.ron".into()],
            rows: vec![],
        };
        all.take(other, |f| f != Path::new(gate));
        assert_eq!(all.rows, []);
    }

    /// The level is named where the file alone does not say which: a part of
    /// more than one.
    #[test]
    fn a_row_names_the_levels_of_a_shared_part() {
        let mut row = Row {
            level: Level::Error,
            file: Some("scenes/gate.scene.ron".into()),
            entity: None,
            name: String::new(),
            message: "wrong".into(),
            live: false,
            across: None,
            levels: vec!["scenes/bay.scene.ron".into()],
            shared: false,
        };
        let file = "scenes/gate.scene.ron";
        assert_eq!(row.place(false), file);
        assert_eq!(row.place(true), "");
        row.shared = true;
        let level = "(in the level scenes/bay.scene.ron)";
        assert_eq!(row.place(true), level);
        assert_eq!(row.place(false), format!("{file} {level}"));
        row.levels.push("scenes/lake.scene.ron".into());
        let levels = "(in the levels scenes/bay.scene.ron, scenes/lake.scene.ron)";
        assert_eq!(row.place(true), levels);
    }
}
