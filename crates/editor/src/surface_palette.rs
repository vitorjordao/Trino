//! A surface palette's file while the Inspector edits it (issue #367,
//! `panels/palette.rs`): `assets/surfaces/<name>.palette.ron` is the source
//! of truth. An edit is written once the interaction settles, over the file's
//! own text (comments stay), and never over text the panel has not read; an
//! edit the file's own validation refuses stays in the panel until it is
//! fixed. An outside edit is taken as it is and clears the undo history.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use trino_asset_pipeline::Manifest;
use trino_core::palette::{MAX_ENTRIES, MAX_TINTS, PaletteId};
use trino_scene::PaletteDef;
use trino_scene::palette::{PaletteEntryDef, TintDef};

use crate::app::App;
use crate::log::Level;
use crate::theme::icon;

pub struct PaletteEdit {
    /// `surfaces/<name>`.
    pub logical: String,
    file: PathBuf,
    /// The file as last read well or written.
    text: String,
    /// What that text holds.
    saved: PaletteDef,
    /// What the panel shows.
    pub def: PaletteDef,
    /// Why the file does not read now: nothing is written while it is so.
    pub broken: Option<String>,
    /// What the last outside edit or refused write has to say.
    pub note: Option<String>,
    /// A write that failed is not tried again until something else changes.
    failed: Option<PaletteDef>,
    /// Each step with its text: a step back brings the comments back too.
    undo: Vec<(PaletteDef, String)>,
    redo: Vec<(PaletteDef, String)>,
    /// Where the panel was last drawn, and in which frame: Ctrl+Z over it
    /// undoes the palette, not the scene.
    pub area: Option<(u64, egui::Rect)>,
    /// A tint group's name while it is typed: applied when the field is
    /// left, so what refers to it is renamed once.
    pub renaming: Option<(usize, String)>,
    /// A surface's `index` asked to be removed that a model paints with, and
    /// the models: asked again before it goes.
    pub removing: Option<(u8, Vec<String>)>,
    pub sprites: Sprites,
}

/// Where the palette `logical` is kept.
pub fn file_of(logical: &str) -> PathBuf {
    let name = logical.strip_prefix("surfaces/").unwrap_or(logical);
    Path::new("assets/surfaces").join(format!("{name}.palette.ron"))
}

impl PaletteEdit {
    /// `fallback` is what the library last read: shown when the file does not
    /// read now.
    pub fn open(logical: &str, fallback: &PaletteDef) -> PaletteEdit {
        let mut edit = PaletteEdit {
            logical: logical.to_string(),
            file: file_of(logical),
            text: String::new(),
            saved: fallback.clone(),
            def: fallback.clone(),
            broken: None,
            note: None,
            failed: None,
            undo: Vec::new(),
            redo: Vec::new(),
            area: None,
            renaming: None,
            removing: None,
            sprites: Sprites::default(),
        };
        edit.reload();
        edit.note = None;
        edit
    }

    /// Take the file if its text is not the one last read or written. True
    /// when what the panel shows changed.
    pub fn reload(&mut self) -> bool {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) => {
                self.broken = Some(format!("{}: {e}", self.file.display()));
                return false;
            }
        };
        // The text already read: still there, or back after the file was gone
        // or half written for a moment. What was not saved can be now.
        if !self.text.is_empty() && text == self.text {
            if self.broken.take().is_some() {
                self.failed = None;
                self.note = None;
            }
            return false;
        }
        match PaletteDef::from_ron(&text) {
            Ok(def) => {
                self.note = self.unsaved().then(|| {
                    "The file changed on disk and was reloaded: the change that was not saved is \
                     gone."
                        .into()
                });
                self.text = text;
                self.saved = def.clone();
                self.def = def;
                self.broken = None;
                self.failed = None;
                // A step from before an outside edit would erase that edit.
                self.undo.clear();
                self.redo.clear();
                self.renaming = None;
                self.removing = None;
                true
            }
            Err(e) => {
                self.broken = Some(e);
                false
            }
        }
    }

    /// The panel shows something the file does not hold.
    pub fn unsaved(&self) -> bool {
        self.def != self.saved
    }

    /// There is a change that can be written now.
    pub fn pending(&self) -> bool {
        self.unsaved()
            && self.broken.is_none()
            && self.failed.as_ref() != Some(&self.def)
            && self.def.problems().is_empty()
    }

    pub fn can_undo(&self) -> bool {
        self.broken.is_none() && (self.unsaved() || !self.undo.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.broken.is_none() && !self.unsaved() && !self.redo.is_empty()
    }

    /// Put `def` in the file through `write`: as `text`, else over the
    /// file's own. The history is the caller's. `Ok` is the comments the
    /// write did not keep.
    fn put(
        &mut self,
        def: PaletteDef,
        text: Option<String>,
        write: impl FnOnce(PathBuf, String) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        if let Some(why) = def.problems().first() {
            return Err(format!("not saved: {why}"));
        }
        // What is on disk and was not read comes first.
        let read = std::fs::read_to_string(&self.file);
        if self.broken.is_some() || read.as_deref().ok() != Some(self.text.as_str()) {
            self.reload();
            return Err(match &self.broken {
                Some(e) => format!("nothing was written: {e}"),
                None => "the file changed on disk: it was reloaded, nothing was written".into(),
            });
        }
        let text = text.unwrap_or_else(|| def.to_ron_over(&self.text));
        // Never write what would not read back.
        if PaletteDef::from_ron(&text).as_ref() != Ok(&def) {
            return Err("the palette does not read back from its own text".into());
        }
        let lost = trino_scene::lost_comments(&self.text, &text);
        write(self.file.clone(), text.clone())?;
        self.text = text;
        self.saved = def.clone();
        self.def = def;
        self.failed = None;
        self.note = None;
        Ok(lost)
    }

    /// A tint group's name typed in a field that was not left.
    pub fn apply_renaming(&mut self) {
        if let Some((i, name)) = self.renaming.take() {
            rename_tint(&mut self.def, i, &name);
        }
    }

    /// Write what the panel shows, as one undo step.
    pub fn commit(
        &mut self,
        write: impl FnOnce(PathBuf, String) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        if !self.unsaved() {
            return Ok(Vec::new());
        }
        let before = (self.saved.clone(), self.text.clone());
        match self.put(self.def.clone(), None, write) {
            Ok(lost) => {
                self.undo.push(before);
                self.redo.clear();
                Ok(lost)
            }
            Err(e) => {
                self.failed = Some(self.def.clone());
                Err(e)
            }
        }
    }

    /// Drop the change not yet written, or write the step before the last
    /// write back.
    pub fn undo(
        &mut self,
        write: impl FnOnce(PathBuf, String) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        self.renaming = None;
        self.removing = None;
        if self.unsaved() {
            self.def = self.saved.clone();
            self.failed = None;
            return Ok(Vec::new());
        }
        let Some((def, text)) = self.undo.pop() else {
            return Ok(Vec::new());
        };
        let now = (self.saved.clone(), self.text.clone());
        match self.put(def.clone(), Some(text.clone()), write) {
            Ok(lost) => {
                self.redo.push(now);
                Ok(lost)
            }
            Err(e) => {
                // (A reload has cleared the history: the step goes with it.)
                if self.saved == now.0 {
                    self.undo.push((def, text));
                }
                Err(e)
            }
        }
    }

    pub fn redo(
        &mut self,
        write: impl FnOnce(PathBuf, String) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        if !self.can_redo() {
            return Ok(Vec::new());
        }
        self.renaming = None;
        self.removing = None;
        let Some((def, text)) = self.redo.pop() else {
            return Ok(Vec::new());
        };
        let now = (self.saved.clone(), self.text.clone());
        match self.put(def.clone(), Some(text.clone()), write) {
            Ok(lost) => {
                self.undo.push(now);
                Ok(lost)
            }
            Err(e) => {
                if self.saved == now.0 {
                    self.redo.push((def, text));
                }
                Err(e)
            }
        }
    }
}

// ------------------------------------------------------------ changes ----

/// `stem`, or the first of `stem_2`, `stem_3`, ... that `taken` does not have.
fn unused(stem: &str, taken: impl Fn(&str) -> bool) -> String {
    let numbered = (2..).map(|n| format!("{stem}_{n}"));
    let mut names = std::iter::once(stem.to_string()).chain(numbered);
    names.find(|n| !taken(n)).expect("the names do not end")
}

/// A new surface with the lowest index's color, which has the layers' size;
/// `None` when every index is taken.
pub fn add_entry(def: &mut PaletteDef) -> Option<u8> {
    let index = (0..MAX_ENTRIES as u8).find(|i| def.entries.iter().all(|e| e.index != *i))?;
    let color = def.by_index().first()?.color.clone();
    let name = unused("surface", |n| def.entries.iter().any(|e| e.name == n));
    def.entries.push(PaletteEntryDef {
        index,
        name,
        color,
        maps: None,
        normal: None,
        orm: None,
        height: None,
        tint: None,
        uv_scale: 1.0,
        gloss: 1.0,
        untile: false,
        project: false,
    });
    Some(index)
}

/// A new white tint group; `None` when the draw's color slots are all taken.
pub fn add_tint(def: &mut PaletteDef) -> Option<usize> {
    if def.tints.len() >= MAX_TINTS {
        return None;
    }
    let name = unused("tint", |n| def.tints.iter().any(|t| t.name == n));
    def.tints.push(TintDef {
        name,
        color: "#ffffff".into(),
    });
    Some(def.tints.len() - 1)
}

/// Why group `i` can't be called `name`.
pub fn tint_name_problem(def: &PaletteDef, i: usize, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("a tint group needs a name".into());
    }
    let other = def.tints.iter().enumerate();
    let taken = other.into_iter().any(|(k, t)| k != i && t.name == name);
    taken.then(|| format!("`{name}` is used by another tint group"))
}

/// Rename group `i` and the surfaces that name it.
pub fn rename_tint(def: &mut PaletteDef, i: usize, name: &str) -> bool {
    if tint_name_problem(def, i, name).is_some() {
        return false;
    }
    let Some(group) = def.tints.get_mut(i) else {
        return false;
    };
    let old = std::mem::replace(&mut group.name, name.to_string());
    for e in &mut def.entries {
        if e.tint.as_deref() == Some(old.as_str()) {
            e.tint = Some(name.to_string());
        }
    }
    true
}

/// Remove group `i`; the surfaces that named it have no tint.
pub fn remove_tint(def: &mut PaletteDef, i: usize) {
    if i >= def.tints.len() {
        return;
    }
    let old = def.tints.remove(i).name;
    if def.tints.iter().all(|t| t.name != old) {
        for e in &mut def.entries {
            if e.tint.as_deref() == Some(old.as_str()) {
                e.tint = None;
            }
        }
    }
}

/// The models whose vertices name surface `index` of the palette `logical`:
/// their bake fails without it.
pub fn painted_by(app: &App, logical: &str, index: u8) -> Vec<String> {
    let palette = PaletteId::from_name(logical);
    let paints = |tmdl: &[u8]| {
        trino_core::Mesh::from_tmdl(tmdl).is_ok_and(|m| {
            m.surf_palette() == Some(palette)
                && (0..m.vertex_count).any(|i| m.surf(i).is_some_and(|s| s[0] == index))
        })
    };
    let models = app.project.models.values();
    models
        .filter(|m| paints(&m.tmdl))
        .map(|m| m.logical.clone())
        .collect()
}

// ------------------------------------------------------------ sprites ----

/// What the manifest's sprites are, read once per bake.
#[derive(Default)]
pub struct Sprites {
    of: Option<(u64, u64)>,
    manifest: Option<Manifest>,
    sizes: HashMap<String, Option<(u16, u16)>>,
}

impl Sprites {
    /// `of` changes when the assets do.
    pub fn refresh(&mut self, of: (u64, u64), manifest: &Path) {
        if self.of != Some(of) {
            self.of = Some(of);
            self.manifest = Manifest::load(manifest).ok();
            self.sizes.clear();
        }
    }

    /// Every declared sprite, `sprites/<name>`, in order.
    pub fn names(&self) -> Vec<String> {
        let sprites = self.manifest.iter().flat_map(|m| m.sprites.keys());
        sprites.map(|n| format!("sprites/{n}")).collect()
    }

    /// The size of a sprite's master.
    pub fn size(&mut self, assets: &Path, logical: &str) -> Option<(u16, u16)> {
        if let Some(size) = self.sizes.get(logical) {
            return *size;
        }
        let read = || {
            let name = logical.strip_prefix("sprites/")?;
            let decl = self.manifest.as_ref()?.sprites.get(name)?;
            let pc = trino_asset_pipeline::Platform::Pc;
            let file = trino_asset_pipeline::resolve_source(assets, pc, &decl.file).ok()?;
            trino_asset_pipeline::ui::png_size(&file)
        };
        let size = read();
        self.sizes.insert(logical.to_string(), size);
        size
    }

    /// Why the bake would refuse `logical` where a texture of `layers` texels
    /// goes (`None`: any size that is a power of two, 4 to 4096).
    pub fn problem(
        &mut self,
        assets: &Path,
        logical: &str,
        layers: Option<(u16, u16)>,
    ) -> Option<String> {
        let sprites = &self.manifest.as_ref()?.sprites;
        let name = logical.strip_prefix("sprites/");
        if !name.is_some_and(|n| sprites.contains_key(n)) {
            return Some(format!("`{logical}` is not a sprite of the manifest"));
        }
        let Some((w, h)) = self.size(assets, logical) else {
            return Some(format!("`{logical}`: its file does not read as a PNG"));
        };
        match layers {
            Some(want) if want != (w, h) => Some(format!(
                "{w}×{h}, and the layers are {}×{} (the first surface's color): every texture of \
                 a palette has one size",
                want.0, want.1
            )),
            Some(_) => None,
            None => {
                let fits = |v: u16| v.is_power_of_two() && (4..=4096).contains(&v);
                (!fits(w) || !fits(h)).then(|| format!("{w}×{h}: powers of two from 4 to 4096"))
            }
        }
    }
}

// ------------------------------------------------------------- editor ----

/// Show the palette `logical` in the panel, which is drawn in frame `frame`:
/// its file is read when it is opened, and after that when the watcher reports
/// it ([`file_changed`]). `None`: the library has no such palette.
pub fn open(app: &mut App, logical: &str, frame: u64) -> Option<()> {
    let known = app.lib.surface_palettes.get(logical)?.clone();
    if app
        .palette_edit
        .as_ref()
        .is_none_or(|e| e.logical != logical)
    {
        // Another palette's last change is written, or said to be dropped.
        commit(app);
        if let Some(e) = app.palette_edit.as_ref().filter(|e| e.unsaved()) {
            let why = e.def.problems().into_iter().next().unwrap_or_default();
            app.log.warn(format!(
                "{}: a change was not saved and is gone: {why}",
                e.logical
            ));
        }
        app.palette_edit = Some(Box::new(PaletteEdit::open(logical, &known)));
    } else if app.palette_edit.as_mut().is_some_and(|e| {
        let closed = e.area.is_none_or(|(last, _)| frame > last + 1);
        closed && e.reload()
    }) {
        follow(app);
    }
    Some(())
}

/// The text watcher reports `path`, the editor's own writes included.
pub fn file_changed(app: &mut App, path: &Path) {
    let edit = app.palette_edit.as_mut().filter(|e| e.file == path);
    if edit.is_some_and(|e| e.reload()) {
        follow(app);
    }
}

/// The views draw what the file now holds.
fn follow(app: &mut App) {
    let Some(e) = &app.palette_edit else { return };
    // A file that does not read, or is gone, is the library's to say.
    if e.broken.is_some() {
        return;
    }
    if app.lib.surface_palettes.get(&e.logical) != Some(&e.saved) {
        let (logical, def) = (e.logical.clone(), e.saved.clone());
        app.lib.surface_palettes.insert(logical, def);
        app.project.generation += 1;
    }
}

/// One of the three writes of [`PaletteEdit`], with the editor's own writer.
fn run(
    app: &mut App,
    what: impl FnOnce(
        &mut PaletteEdit,
        &mut dyn FnMut(PathBuf, String) -> Result<(), String>,
    ) -> Result<Vec<String>, String>,
) {
    let Some(mut edit) = app.palette_edit.take() else {
        return;
    };
    let done = what(&mut edit, &mut |file, text| app.write_echo(file, text));
    let file = edit.file.clone();
    app.palette_edit = Some(edit);
    match done {
        Ok(lost) => app.warn_lost(&file, &lost),
        Err(e) => {
            if let Some(edit) = &mut app.palette_edit {
                edit.note = Some(format!("{e}."));
            }
            app.log.toast(
                Level::Error,
                format!("{} {}: {e}", icon::WARNING, file.display()),
            );
        }
    }
    follow(app);
}

/// Write the change the panel holds, if it can be written.
pub fn commit(app: &mut App) {
    if let Some(e) = &mut app.palette_edit {
        e.apply_renaming();
    }
    if app.palette_edit.as_ref().is_some_and(|e| e.pending()) {
        run(app, |e, write| e.commit(write));
    }
}

pub fn undo(app: &mut App) {
    run(app, |e, write| e.undo(write));
}

pub fn redo(app: &mut App) {
    run(app, |e, write| e.redo(write));
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r##"// The town.
(
    version: 1,
    entries: [
        // Lime.
        (index: 0, name: "plaster", color: "sprites/a", tint: "walls"),
        (index: 3, name: "brick", color: "sprites/b", tint: "walls"),
    ],
    tints: [(name: "walls", color: "#102030")],
)
"##;

    fn edit(dir: &Path) -> PaletteEdit {
        let file = dir.join("town.palette.ron");
        std::fs::write(&file, FILE).unwrap();
        let def = PaletteDef::from_ron(FILE).unwrap();
        let mut e = PaletteEdit::open("surfaces/town", &def);
        e.file = file;
        e.text = String::new();
        e.reload();
        e.note = None;
        e
    }

    fn disk(e: &PaletteEdit) -> String {
        std::fs::read_to_string(&e.file).unwrap()
    }

    fn write(file: PathBuf, text: String) -> Result<(), String> {
        std::fs::write(file, text).map_err(|e| e.to_string())
    }

    #[test]
    fn a_change_is_written_with_its_comments_and_undone_and_redone() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        assert!(!e.can_undo() && !e.can_redo() && !e.pending());
        e.def.entries[0].uv_scale = 2.0;
        assert!(e.pending());
        assert_eq!(e.commit(write), Ok(Vec::new()));
        let changed = disk(&e);
        assert!(changed.contains("uv_scale: 2.0"), "{changed}");
        assert!(changed.contains("// The town.") && changed.contains("// Lime."));
        assert_eq!(e.undo(write), Ok(Vec::new()));
        assert_eq!(disk(&e), FILE);
        assert!(e.can_redo());
        assert_eq!(e.redo(write), Ok(Vec::new()));
        assert_eq!(disk(&e), changed);
        // A new change ends what could be redone.
        e.undo(write).unwrap();
        e.def.blend = 0.5;
        e.commit(write).unwrap();
        assert!(!e.can_redo());
    }

    #[test]
    fn what_the_file_refuses_is_held_and_undone_without_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        e.def.entries[1].name = "plaster".into();
        assert!(e.unsaved() && !e.pending());
        assert!(e.commit(write).unwrap_err().contains("used twice"));
        assert_eq!(disk(&e), FILE);
        e.undo(write).unwrap();
        assert!(!e.unsaved());
        assert_eq!(disk(&e), FILE);
    }

    #[test]
    fn an_outside_edit_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        e.def.blend = 0.5;
        e.commit(write).unwrap();
        // An agent's edit the panel has not read.
        let theirs = disk(&e).replace("#102030", "#405060");
        std::fs::write(&e.file, &theirs).unwrap();
        e.def.blend = 0.9;
        assert!(e.commit(write).unwrap_err().contains("changed on disk"));
        assert_eq!(disk(&e), theirs);
        assert_eq!(e.def.tints[0].color, "#405060");
        assert!(!e.can_undo(), "no step back past the outside edit");
        // Text that does not read stays as it is.
        std::fs::write(&e.file, "(version: 1, entries: [").unwrap();
        e.def.blend = 0.9;
        assert!(e.commit(write).is_err());
        assert_eq!(disk(&e), "(version: 1, entries: [");
        assert!(e.broken.is_some() && !e.pending() && !e.can_undo());
        // Fixed, it is read again.
        std::fs::write(&e.file, &theirs).unwrap();
        e.reload();
        assert!(e.broken.is_none());
    }

    #[test]
    fn a_write_that_fails_keeps_the_change_and_is_not_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        e.def.blend = 0.5;
        let refuse = |_, _| Err("no room".into());
        assert_eq!(e.commit(refuse), Err("no room".into()));
        assert!(e.unsaved() && !e.pending() && e.def.blend == 0.5);
        e.def.blend = 0.6;
        assert!(e.pending());
    }

    #[test]
    fn undoing_a_removed_surface_brings_its_comments_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        let text = FILE.replace(
            r#"name: "brick","#,
            "name: \"brick\", // Fired.\n           ",
        );
        std::fs::write(&e.file, &text).unwrap();
        e.reload();
        e.def.entries.remove(1);
        let lost = e.commit(write).unwrap();
        assert!(lost.iter().any(|c| c.contains("Fired")), "{lost:?}");
        assert!(!disk(&e).contains("Fired"));
        e.undo(write).unwrap();
        assert_eq!(disk(&e), text);
        e.redo(write).unwrap();
        assert!(!disk(&e).contains("Fired"));
    }

    #[test]
    fn a_file_gone_or_half_written_for_a_moment_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = edit(dir.path());
        e.def.blend = 0.5;
        e.commit(write).unwrap();
        let good = disk(&e);
        // Truncated, not yet written again.
        e.def.blend = 0.9;
        std::fs::write(&e.file, "").unwrap();
        assert!(!e.reload() && e.broken.is_some() && !e.pending());
        std::fs::write(&e.file, &good).unwrap();
        assert!(!e.reload());
        assert!(e.broken.is_none() && e.def.blend == 0.9);
        assert!(e.pending());
        assert!(!e.undo.is_empty(), "the history is kept");
        // Gone when the write came: it is tried again once it is back.
        std::fs::remove_file(&e.file).unwrap();
        assert!(e.commit(write).is_err());
        std::fs::write(&e.file, &good).unwrap();
        e.reload();
        assert!(e.pending());
        e.commit(write).unwrap();
        assert!(disk(&e).contains("0.9"));
    }

    #[test]
    fn surfaces_and_tint_groups_come_and_go_with_what_refers_to_them() {
        let mut def = PaletteDef::from_ron(FILE).unwrap();
        assert_eq!(add_entry(&mut def), Some(1));
        assert_eq!(add_entry(&mut def), Some(2));
        assert_eq!(
            def.entries[2..]
                .iter()
                .map(|e| (e.name.as_str(), e.color.as_str()))
                .collect::<Vec<_>>(),
            [("surface", "sprites/a"), ("surface_2", "sprites/a")]
        );
        assert!(def.problems().is_empty(), "{:?}", def.problems());
        while add_entry(&mut def).is_some() {}
        assert_eq!(def.entries.len(), MAX_ENTRIES);

        assert!(rename_tint(&mut def, 0, "plaster_walls"));
        assert_eq!(def.entries[1].tint.as_deref(), Some("plaster_walls"));
        assert_eq!(add_tint(&mut def), Some(1));
        assert!(!rename_tint(&mut def, 1, "plaster_walls"));
        assert!(!rename_tint(&mut def, 1, ""));
        while add_tint(&mut def).is_some() {}
        assert_eq!(def.tints.len(), MAX_TINTS);
        assert!(def.problems().is_empty(), "{:?}", def.problems());
        remove_tint(&mut def, 0);
        assert_eq!(def.entries[1].tint, None);
        assert!(def.problems().is_empty(), "{:?}", def.problems());
    }
}
