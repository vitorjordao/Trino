//! Modal dialogs. Each returns a [`Cmd`] for the app to run, so dialogs
//! never mutate state directly (and stay trivially undoable).

use std::path::PathBuf;

use eframe::egui::{self, RichText, Vec2};
use trino_asset_pipeline::Primitive;
use trino_scene::{MaterialDef, Replaced};

use crate::app::{App, Cmd, VariantOf};
use crate::log::Level;
use crate::panels::hierarchy::PROXY_COLORS;
use crate::project::Project;
use crate::theme::{self, c, icon};

/// What a replacement would do, or why it can not, for a prefab, whether what
/// is different is kept and the number of the library's content.
type Report = ((String, bool, u64), Result<Vec<Replaced>, String>);

pub enum Dialog {
    FakeObject {
        name: String,
        prim: Primitive,
        add: bool,
        preview: Option<(Primitive, egui::TextureHandle)>,
    },
    NewMaterial {
        name: String,
        def: Box<MaterialDef>,
        /// The entity whose model takes the new material (the Inspector's
        /// "+" beside Material); `None` from the Assets panel and the menus.
        assign: Option<Vec<usize>>,
    },
    MakePrefab {
        path: Vec<usize>,
        name: String,
    },
    MakeVariant {
        of: VariantOf,
        /// The prefab it will be a variant of.
        base: String,
        name: String,
    },
    /// The entities at these paths, instances of the prefab `to` (`""`: not
    /// picked yet).
    ReplaceWith {
        paths: Vec<Vec<usize>>,
        to: String,
        keep: bool,
        /// What would come of it, as of these choices.
        report: Option<Report>,
    },
    NewScene {
        name: String,
    },
    /// Another file of the open level (issue #337).
    NewPart {
        name: String,
    },
    /// File › Save As: the open scene under a new name.
    SaveSceneAs {
        name: String,
    },
    Export {
        out: String,
    },
    /// Array: copies of the active entity, `step` apart.
    Array {
        count: usize,
        step: [f32; 3],
    },
}

/// The name typed for a new file, which may be in folders.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Named {
    /// Nothing wrong so far: empty, or a folder with no name after it.
    Unfinished,
    Good,
    Bad,
}

impl Named {
    /// `name` under `root` (`materials`), where `known` are the logical paths
    /// there are. A folder that has files is fine whatever it is called (the
    /// library reads any); what is new has to be a valid path.
    pub fn of<'a>(name: &str, root: &str, known: impl Iterator<Item = &'a String>) -> Named {
        use trino_asset_pipeline::manifest::edit::valid_path;
        let below = known.filter_map(|k| k.strip_prefix(root)?.strip_prefix('/'));
        let there = |folder: &str, path: &str| {
            path.strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        let folder = below
            .flat_map(|path| name.match_indices('/').map(move |(i, _)| (i, path)))
            .filter(|(i, path)| there(&name[..*i], path))
            .map(|(i, _)| i + 1)
            .max();
        match &name[folder.unwrap_or(0)..] {
            "" => Named::Unfinished,
            new if valid_path(new) => Named::Good,
            new if new.strip_suffix('/').is_some_and(valid_path) => Named::Unfinished,
            _ => Named::Bad,
        }
    }
}

pub enum Outcome {
    Keep,
    Close,
    Run(Box<Cmd>),
}

impl Dialog {
    pub fn fake_object(project: &Project) -> Self {
        Dialog::FakeObject {
            name: project.unique_model_name("box"),
            prim: Primitive {
                color: PROXY_COLORS[project.models.len() % PROXY_COLORS.len()],
                ..Primitive::default()
            },
            add: true,
            preview: None,
        }
    }

    /// A new material, in `folder` of `assets/materials` (`""` is itself).
    pub fn new_material(folder: &str) -> Self {
        Dialog::NewMaterial {
            name: match folder {
                "" => String::new(),
                _ => format!("{folder}/"),
            },
            def: Box::default(),
            assign: None,
        }
    }

    pub fn new_material_from(def: MaterialDef) -> Self {
        Dialog::NewMaterial {
            name: String::new(),
            def: Box::new(def),
            assign: None,
        }
    }

    /// A new material for the entity at `path`: created, then set on its
    /// model.
    pub fn new_material_for(path: Vec<usize>) -> Self {
        Dialog::NewMaterial {
            name: String::new(),
            def: Box::default(),
            assign: Some(path),
        }
    }

    /// Every path of an entity in it.
    pub fn each_path(&mut self, f: &mut dyn FnMut(&mut Vec<usize>)) {
        match self {
            Dialog::NewMaterial { assign: path, .. } => path.iter_mut().for_each(f),
            Dialog::MakePrefab { path, .. }
            | Dialog::MakeVariant {
                of: VariantOf::Instance(path),
                ..
            } => f(path),
            Dialog::ReplaceWith { paths, .. } => paths.iter_mut().for_each(f),
            _ => {}
        }
    }

    pub fn make_prefab(path: Vec<usize>, entity_name: &str) -> Self {
        let name: String = entity_name
            .to_lowercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        Dialog::MakePrefab { path, name }
    }

    /// A variant of `base`, called after it until somebody says otherwise.
    pub fn make_variant(of: VariantOf, base: &str) -> Self {
        let name = base.strip_prefix("prefabs/").unwrap_or(base);
        Dialog::MakeVariant {
            of,
            base: base.to_string(),
            name: format!("{name}-variant"),
        }
    }

    pub fn replace_with(paths: Vec<Vec<usize>>) -> Self {
        Dialog::ReplaceWith {
            paths,
            to: String::new(),
            keep: true,
            report: None,
        }
    }

    pub fn array() -> Self {
        Dialog::Array {
            count: 4,
            step: [2.0, 0.0, 0.0],
        }
    }

    pub fn new_scene() -> Self {
        Dialog::NewScene {
            name: String::new(),
        }
    }

    pub fn new_part() -> Self {
        Dialog::NewPart {
            name: String::new(),
        }
    }

    /// Save As, starting from the scene's own name made a valid file name.
    pub fn save_scene_as(scene: &str) -> Self {
        let name: String = scene
            .to_lowercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        Dialog::SaveSceneAs { name }
    }

    pub fn export(scene: &str) -> Self {
        let slug: String = scene
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Dialog::Export {
            out: format!("examples/castle64/src/{slug}_gen.rs"),
        }
    }

    fn title(&self) -> String {
        match self {
            Dialog::FakeObject { .. } => format!("{}  New fake object", icon::GHOST),
            Dialog::NewMaterial { .. } => format!("{}  New material", icon::PALETTE),
            Dialog::MakePrefab { .. } => format!("{}  Create prefab", icon::PACKAGE),
            Dialog::MakeVariant { .. } => format!("{}  Create variant", icon::GIT_BRANCH),
            Dialog::ReplaceWith { .. } => format!("{}  Replace with prefab", icon::SWAP),
            Dialog::NewScene { .. } => format!("{}  New scene", icon::FILE_PLUS),
            Dialog::NewPart { .. } => format!("{}  Add a file to the level", icon::FILE_PLUS),
            Dialog::SaveSceneAs { .. } => format!("{}  Save scene as", icon::FLOPPY_DISK_BACK),
            Dialog::Export { .. } => format!("{}  Export scene to game code", icon::CODE),
            Dialog::Array { .. } => format!("{}  Array", icon::DOTS_THREE),
        }
    }

    /// Does it act on entities chosen when it was opened?
    fn names_entities(&self) -> bool {
        matches!(
            self,
            Dialog::MakePrefab { .. }
                | Dialog::MakeVariant {
                    of: VariantOf::Instance(_),
                    ..
                }
                | Dialog::ReplaceWith { .. }
                | Dialog::NewMaterial {
                    assign: Some(_),
                    ..
                }
        )
    }

    pub fn show(&mut self, ctx: &egui::Context, app: &mut App) -> Outcome {
        let sprite_names: Vec<String> = app.project.sprites.keys().cloned().collect();
        let mut outcome = Outcome::Keep;
        // (The document changed under it, by another program say: its paths
        // may be other entities now.)
        let now = (app.doc.id(), app.doc.rev());
        let stale = self.names_entities() && *app.dialog_of.get_or_insert(now) != now;
        if stale {
            app.log.toast(
                Level::Warn,
                "Nothing was done: the document changed. Choose the entities again",
            );
        }
        let title = self.title();
        let modal = egui::Modal::new(egui::Id::new("trino-dialog")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(title).heading());
            ui.add_space(8.0);
            // A material's or a prefab's file may be in folders.
            let folders = match self {
                Dialog::NewMaterial { .. } => Some("materials"),
                Dialog::MakePrefab { .. } | Dialog::MakeVariant { .. } => Some("prefabs"),
                _ => None,
            };
            let lib = &app.lib;
            let part = matches!(self, Dialog::NewPart { .. });
            let named = |s: &str| match folders {
                // (Its own line says what is wrong with it.)
                None if part => match app.doc.part_problem(s) {
                    Some(_) => Named::Unfinished,
                    None => Named::Good,
                },
                Some(root) => Named::of(s, root, lib.materials.keys().chain(lib.prefabs.keys())),
                None if s.is_empty() => Named::Unfinished,
                None if trino_asset_pipeline::manifest::edit::valid_name(s) => Named::Good,
                None => Named::Bad,
            };
            let valid = |s: &str| named(s) == Named::Good;
            // Enter confirms the dialog from its name (or with no field
            // active). In another field of a dialog that has a name, Enter
            // ends that field's edit: a size typed into a fake object must
            // not create it.
            let focus_at_start = ui.memory(|m| m.focused());
            let name_id = std::cell::Cell::new(None);
            let name_field = |ui: &mut egui::Ui, name: &mut String, hint: &str| {
                theme::prop(ui, "Name", |ui| {
                    let r = ui.add(egui::TextEdit::singleline(name).hint_text(hint).desired_width(f32::INFINITY));
                    name_id.set(Some(r.id));
                    // The keyboard starts in the name, and comes back to it
                    // when nothing else holds it. (Asked for on every frame,
                    // it took the focus from the dialog's other fields: a
                    // size typed into a fake object went into its name.)
                    if ui.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                });
                if named(name) == Named::Bad {
                    let more = if folders.is_some() { ", / between folders" } else { "" };
                    ui.label(RichText::new(format!("lowercase letters, digits, - and _ only{more}")).size(11.5).color(c::ERROR));
                }
            };
            let confirm = match self {
                Dialog::FakeObject { name, prim, add, preview } => {
                    ui.label(RichText::new("A placeholder model with real dimensions, on every target. Replace it with art later — the handle stays.").size(12.0).color(c::TEXT_WEAK));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        // Live preview, re-rendered only when parameters change.
                        if preview.as_ref().is_none_or(|(p, _)| p != prim) {
                            let img = app.thumbs.primitive(prim);
                            *preview = Some((prim.clone(), ctx.load_texture("fake-preview", img, egui::TextureOptions::LINEAR)));
                        }
                        egui::Frame::new().fill(c::BG0).corner_radius(egui::CornerRadius::same(10)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                            if let Some((_, tex)) = preview {
                                ui.add(egui::Image::new((tex.id(), Vec2::splat(120.0))));
                            }
                        });
                        ui.vertical(|ui| {
                            name_field(ui, name, "crate");
                            ui.checkbox(add, "Add to the scene");
                            ui.label(RichText::new(format!("assets/shared/models/proxies/{name}.prim.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                        });
                    });
                    ui.add_space(6.0);
                    crate::panels::inspector::primitive_editor(ui, prim);
                    valid(name)
                }
                Dialog::NewMaterial { name, def, assign } => {
                    if assign.is_some() {
                        ui.label(RichText::new("The selected entity's model takes the new material.").size(12.0).color(c::TEXT_WEAK));
                    }
                    name_field(ui, name, "stone");
                    ui.label(RichText::new(format!("assets/materials/{name}.material.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                    ui.add_space(4.0);
                    crate::panels::inspector::material_editor(ui, def, &sprite_names);
                    valid(name)
                }
                Dialog::MakePrefab { name, .. } => {
                    ui.label(RichText::new("The entity becomes a linked instance of a new prefab. Edit the prefab once, every instance follows.").size(12.0).color(c::TEXT_WEAK));
                    name_field(ui, name, "tree");
                    ui.label(RichText::new(format!("prefabs/{name}.prefab.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                    valid(name)
                }
                Dialog::MakeVariant { of, base, name } => {
                    let what = match of {
                        VariantOf::Instance(_) => "What this instance changes is the variant's, and the instance is one of it.",
                        VariantOf::Prefab(_) => "Open it to change something in it.",
                    };
                    let what = format!("A prefab that is {base} but for what it changes, and follows it in the rest. {what}");
                    ui.label(RichText::new(what).size(12.0).color(c::TEXT_WEAK));
                    name_field(ui, name, "tree-variant");
                    ui.label(RichText::new(format!("prefabs/{name}.prefab.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                    valid(name)
                }
                Dialog::ReplaceWith { paths, to, keep, report } => {
                    let n = paths.len();
                    let what = match n {
                        1 => "The entity becomes a linked instance of the prefab, where it is and with its name.".to_string(),
                        _ => format!("The {n} entities become linked instances of the prefab, where they are and with their names."),
                    };
                    ui.label(RichText::new(what).size(12.0).color(c::TEXT_WEAK));
                    theme::prop(ui, "Prefab", |ui| {
                        let now = if to.is_empty() { "Choose…" } else { to.as_str() };
                        let combo = egui::ComboBox::from_id_salt("replace-with").selected_text(now).width(ui.available_width() - 8.0);
                        let mut pick = to.clone();
                        let r = combo.show_ui(ui, |ui| {
                            for name in app.lib.prefabs.keys() {
                                ui.selectable_value(&mut pick, name.clone(), name);
                            }
                        });
                        r.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Prefab to put"));
                        *to = pick;
                    });
                    ui.checkbox(keep, "Keep what is different").on_hover_text("As what each instance changes in the prefab. Without it they are the prefab as it is.");
                    if to.is_empty() {
                        *report = None;
                    } else if report.as_ref().is_none_or(|((l, k, r), _)| l != to || k != keep || *r != app.lib.rev()) {
                        let would = app.replace_report(paths, to, *keep);
                        *report = Some(((to.clone(), *keep, app.lib.rev()), would));
                    }
                    match report {
                        None => false,
                        Some((_, Err(why))) => {
                            crate::panels::props::warn(ui, why);
                            false
                        }
                        Some((_, Ok(all))) => {
                            replaced(ui, all, *keep);
                            true
                        }
                    }
                }
                Dialog::NewScene { name } => {
                    ui.label(RichText::new("A new scene in its own tab; the one open stays open.").size(12.0).color(c::TEXT_WEAK));
                    name_field(ui, name, "level-2");
                    ui.label(RichText::new(format!("scenes/{name}.scene.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                    valid(name)
                }
                Dialog::NewPart { name } => {
                    ui.label(RichText::new("The level and its files are edited together and bake as one scene; a save writes only the files that changed.").size(12.0).color(c::TEXT_WEAK));
                    name_field(ui, name, "garden");
                    let file = trino_scene::level::part_file(&app.doc.path, name);
                    ui.label(RichText::new(file.display().to_string()).monospace().size(11.0).color(c::TEXT_FAINT));
                    let problem = app.doc.part_problem(name).filter(|_| !name.is_empty());
                    let (text, color) = match problem {
                        Some(why) => (why, c::ERROR),
                        None if !name.is_empty() && app.project.root.join(&file).is_file() => ("This scene is there: it joins the level with what it has.".into(), c::TEXT_WEAK),
                        None => (String::new(), c::TEXT_WEAK),
                    };
                    ui.label(RichText::new(text).size(11.5).color(color));
                    valid(name)
                }
                Dialog::SaveSceneAs { name } => {
                    ui.label(RichText::new("Writes the scene to a new file and goes on editing that one; the old file stays as it was last saved.").size(12.0).color(c::TEXT_WEAK));
                    if !app.doc.scene.parts.is_empty() {
                        ui.label(RichText::new("The two levels list the same parts: edits in those are saved in their files, for the old level too.").size(12.0).color(c::WARN));
                    }
                    name_field(ui, name, "level-2");
                    ui.label(RichText::new(format!("scenes/{name}.scene.ron")).monospace().size(11.0).color(c::TEXT_FAINT));
                    valid(name)
                }
                Dialog::Array { count, step } => {
                    ui.label(RichText::new("Copies of the active entity as its next siblings, each one step further (parent's local units).").size(12.0).color(c::TEXT_WEAK));
                    theme::prop(ui, "Copies", |ui| {
                        let r = ui.add(theme::drag(count).range(1..=256));
                        ui.ctx().accesskit_node_builder(r.id, |node| node.set_label("Array copies"));
                    });
                    theme::vec3_row(ui, "Step", step, 0.05, "");
                    true
                }
                Dialog::Export { out } => {
                    ui.label(RichText::new("Writes the scene as no_std Rust data (trino_core::SceneNode) that runs on PC, N64 and 3DS. Include it from a game crate.").size(12.0).color(c::TEXT_WEAK));
                    theme::prop(ui, "File", |ui| {
                        ui.add(egui::TextEdit::singleline(out).desired_width(f32::INFINITY));
                    });
                    !out.trim().is_empty()
                }
            };
            // Why the last try failed (a name already taken): what was
            // typed stays, to be corrected.
            if let Some(e) = &app.dialog_error {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{}  {e}", icon::WARNING)).color(c::ERROR));
            }
            let confirm = confirm && !stale;
            ui.add_space(10.0);
            let verb = match self {
                Dialog::SaveSceneAs { .. } => "Save",
                Dialog::NewPart { .. } => "Add",
                Dialog::ReplaceWith { .. } => "Replace",
                _ => "Create",
            };
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let from_name = name_id.get().is_none_or(|id| focus_at_start.is_none_or(|f| f == id));
                    let enter = from_name && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ok = ui.add_enabled_ui(confirm, |ui| theme::primary_button(ui, verb)).inner;
                    if confirm && (ok.clicked() || enter) {
                        outcome = Outcome::Run(Box::new(self.command()));
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Close;
                    }
                });
            });
        });
        if (modal.should_close() || stale) && matches!(outcome, Outcome::Keep) {
            outcome = Outcome::Close;
        }
        outcome
    }

    fn command(&self) -> Cmd {
        match self {
            Dialog::FakeObject {
                name, prim, add, ..
            } => Cmd::CreateProxy(name.clone(), prim.clone(), *add),
            Dialog::NewMaterial { name, def, assign } => {
                Cmd::NewMaterial(name.clone(), def.clone(), assign.clone())
            }
            Dialog::MakePrefab { path, name } => Cmd::MakePrefab(path.clone(), name.clone()),
            Dialog::MakeVariant { of, name, .. } => Cmd::MakeVariant(of.clone(), name.clone()),
            Dialog::ReplaceWith {
                paths, to, keep, ..
            } => Cmd::ReplaceWith {
                paths: paths.clone(),
                logical: to.clone(),
                keep: *keep,
            },
            Dialog::NewScene { name } => Cmd::NewScene(name.clone()),
            Dialog::NewPart { name } => Cmd::AddPart(name.clone()),
            Dialog::SaveSceneAs { name } => Cmd::SaveSceneAs(name.clone()),
            Dialog::Export { out } => Cmd::Export(PathBuf::from(out.trim())),
            Dialog::Array { count, step } => Cmd::ArrayCopies {
                count: *count,
                step: *step,
            },
        }
    }
}

/// What a replacement would do, entity by entity: what each instance would
/// change in the prefab, or not have any more.
fn replaced(ui: &mut egui::Ui, all: &[Replaced], keep: bool) {
    ui.add_space(6.0);
    let same = all
        .iter()
        .filter(|r| r.changes.is_empty() && r.lost.is_empty());
    let same = same.count();
    let line = |ui: &mut egui::Ui, text: String, color| {
        ui.label(RichText::new(text).size(12.0).color(color));
    };
    if same > 0 {
        let of = if same == 1 { "is" } else { "are" };
        line(
            ui,
            format!("{same} {of} what the prefab is already"),
            c::TEXT_WEAK,
        );
    }
    egui::ScrollArea::vertical()
        .max_height(220.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for r in all {
                if r.changes.is_empty() && r.lost.is_empty() {
                    continue;
                }
                ui.label(RichText::new(&r.entity).color(c::TEXT));
                if !r.changes.is_empty() {
                    let what: Vec<String> = r.changes.iter().map(|c| c.to_string()).collect();
                    let (does, color) = match keep {
                        true => ("keeps", c::TEXT_WEAK),
                        false => ("loses", c::WARN),
                    };
                    line(ui, format!("  {does} {}", what.join(", ")), color);
                }
                if !r.lost.is_empty() {
                    line(ui, "  can not have any more".into(), c::WARN);
                }
                for lost in &r.lost {
                    line(ui, format!("  {} {lost}", icon::WARNING), c::WARN);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_there_may_have_any_name() {
        let known = ["materials/Old Props/v1.2/bark", "materials/props/rust"].map(String::from);
        let of = |name: &str| Named::of(name, "materials", known.iter());
        for good in [
            "wood",
            "new/wood",
            "props/wood",
            "Old Props/wood",
            "Old Props/v1.2/a/b",
        ] {
            assert_eq!(of(good), Named::Good, "{good}");
        }
        for open in [
            "",
            "props/",
            "Old Props/",
            "Old Props/v1.2/",
            "new/",
            "props/new/",
        ] {
            assert_eq!(of(open), Named::Unfinished, "{open}");
        }
        // Not a folder of ours, a file and not a folder, and what is new in one.
        for bad in [
            "Props/wood",
            "Old Props",
            "props/rust.x/wood",
            "Old Props/Wood",
            "a//b",
            "/",
        ] {
            assert_eq!(of(bad), Named::Bad, "{bad}");
        }
    }
}
