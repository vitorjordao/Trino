//! Inspector › Model asset › Levels of detail: the manifest's `lods` of a
//! model (issue #376, ADR 0132), what the bake made of it, and the same list
//! in an entity's LOD section, beside the levels written by hand.
//!
//! The numbers are the ones `cargo xtask model inspect` prints: how far a
//! level is from the full mesh, and from where each platform draws it.

use eframe::egui::{self, RichText};
use trino_asset_pipeline::lods::{LevelReport, PLATFORMS, starts};
use trino_asset_pipeline::simplify::{LockMode, LodGenDecl, MAX_GENERATED_LODS};
use trino_scene::{LodAt, LodDef, Target};

use crate::app::{App, Cmd, ConsoleModels};
use crate::project::Project;
use crate::theme::{self, c, icon};

/// The levels the bake made of `model` (`models/x`), the nearest first. A
/// platform with a master of its own starts them by how far they are from
/// that one, as `model inspect` says and its scenes do.
pub fn made(project: &Project, consoles: &ConsoleModels, model: &str) -> Vec<LevelReport> {
    let Some(full) = project.models.get(model) else {
        return Vec::new();
    };
    let of_it = project.models.values().filter_map(|m| {
        let (of, error) = m.lod.as_ref()?;
        (of == model).then_some((m, *error))
    });
    let drawn = project.model_lods_of(model);
    let errors = full.lods.as_ref().and_then(|l| l.errors().ok());
    let bounds = (full.min, full.max);
    let mut out: Vec<LevelReport> = of_it
        .map(|(m, error)| {
            let mut level = LevelReport {
                path: m.logical.clone(),
                allowed: 0.0,
                error,
                tris: m.tris,
                verts: m.verts,
                bytes: m.tmdl.len(),
                drawn: drawn.iter().any(|l| l.path == m.logical),
                errors: [error; 4],
                starts: starts(error, &bounds),
            };
            for t in PLATFORMS {
                if let Some(own) = consoles.own.get(&(t, m.id)).and_then(|m| m.error) {
                    level.set_error(t, own, &bounds);
                }
            }
            level
        })
        .collect();
    // (`x.lod1` to `x.lod6`: one digit, so their names are in order.)
    out.sort_by(|a, b| a.path.cmp(&b.path));
    for (level, allowed) in out.iter_mut().zip(errors.into_iter().flatten()) {
        level.allowed = allowed;
    }
    out
}

/// Metres as a person reads them: millimetres under ten centimetres.
pub fn metres(m: f32) -> String {
    match m < 0.1 {
        true => format!("{:.1} mm", m * 1000.0),
        false => format!("{m:.2} m"),
    }
}

/// One level, in a line: what it costs and how far it is from the model.
pub fn line(l: &LevelReport, full: usize) -> String {
    let share = 100.0 * l.tris as f32 / full.max(1) as f32;
    format!(
        "{} tris ({share:.0} %) · {} off · {} KB",
        l.tris,
        metres(l.error),
        l.bytes.div_ceil(1024)
    )
}

/// From where each platform draws it.
pub fn from(l: &LevelReport) -> String {
    if !l.drawn {
        return "never drawn: no lighter than the level before".into();
    }
    let at = l.starts.iter();
    let at: Vec<String> = at.map(|(t, d)| format!("{} {d:.0} m", t.label())).collect();
    format!("from {}", at.join(" · "))
}

const FROM_HINT: &str = "Where its error is one pixel, for the model at its own size, 60° of \
                         view and the lines of each screen (1080 on the PC and the Web). A \
                         scene's `lod: Auto` moves it with the entity's scale, the camera's \
                         angle, the picture's lines and the quality preset";

/// Model › Levels of detail.
pub fn section(app: &mut App, ui: &mut egui::Ui, name: &str) {
    let logical = format!("models/{name}");
    let Some(model) = app.project.models.get(&logical) else {
        return;
    };
    let (full, baked) = (model.tris, model.lods.clone());
    let levels = made(&app.project, &app.console_models.1, &logical);
    let top = ui.cursor().min;
    if app.inspect_focus.as_deref() == Some("lods") {
        let at = egui::Rect::from_min_size(top, egui::vec2(1.0, 1.0));
        ui.scroll_to_rect(at, Some(egui::Align::TOP));
    }
    let title = "Levels of detail";
    theme::component(ui, "c-lods", icon::STACK, c::TEXT, title, |ui| {
        let says = "Lighter meshes the bake makes, each within an error in metres. A scene \
                    draws them by `lod: Auto`, from where the error is a pixel. Rewrites the \
                    manifest and rebakes.";
        ui.label(RichText::new(says).size(11.5).color(c::TEXT_FAINT));
        // (What the file says now: another edit of it starts the draft over.)
        let id = ui.id().with(("lods", name, format!("{baked:?}")));
        let mut draft = ui.data_mut(|d| {
            d.get_temp::<LodGenDecl>(id)
                .unwrap_or_else(|| asked(baked.as_ref()))
        });
        let mut remove = None;
        for (i, error) in draft.error.iter_mut().enumerate() {
            let n = i + 1;
            theme::prop(ui, &format!("Level {n}"), |ui| {
                let drag = theme::drag(error)
                    .range(0.0001..=100.0)
                    .speed(0.001)
                    .max_decimals(4)
                    .suffix(" m");
                let r = ui.add(drag).on_hover_text(
                    "The most this level may differ from the full mesh, its shading included",
                );
                crate::panels::audio::name_slider(&r, &format!("Level {n} error"));
                if theme::icon_button(ui, icon::X, "Remove level").clicked() {
                    remove = Some(i);
                }
            });
            if let Some(l) = levels.get(i) {
                let small = |t: String| RichText::new(t).size(11.0).color(c::TEXT_FAINT);
                ui.add(egui::Label::new(small(line(l, full))).truncate());
                ui.add(egui::Label::new(small(from(l))).truncate())
                    .on_hover_text(FROM_HINT);
            }
        }
        if let Some(i) = remove {
            draft.error.remove(i);
        }
        if draft.error.len() < MAX_GENERATED_LODS
            && ui
                .small_button(format!("{} Add level", icon::PLUS))
                .on_hover_text("Three times the error of the one before")
                .clicked()
        {
            let last = draft.error.last().copied();
            draft.error.push(last.map_or(0.004, |e| e * 3.0));
        }
        theme::prop(ui, "Keep", |ui| {
            let r = egui::ComboBox::from_id_salt(("lods-lock", name))
                .selected_text(keeps(draft.lock).0)
                .show_ui(ui, |ui| {
                    for lock in LockMode::ALL {
                        let (label, hint) = keeps(lock);
                        ui.selectable_value(&mut draft.lock, lock, label)
                            .on_hover_text(hint);
                    }
                });
            r.response.on_hover_text(keeps(draft.lock).1);
        });
        let wrong = draft.errors().err();
        ui.horizontal(|ui| {
            let label = match baked {
                Some(_) => "Make again",
                None => "Make levels",
            };
            let changed = baked.as_ref() != Some(&draft);
            ui.add_enabled_ui(wrong.is_none() && changed, |ui| {
                if theme::primary_button(ui, format!("{}  {label}", icon::STACK)).clicked() {
                    let lods = Some(draft.clone());
                    app.cmds.push(Cmd::SetModelLods(name.to_string(), lods));
                }
            });
            if baked.is_some() && ui.button(format!("{}  No levels", icon::TRASH)).clicked() {
                app.cmds.push(Cmd::SetModelLods(name.to_string(), None));
            }
        });
        if let Some(wrong) = wrong {
            ui.label(RichText::new(wrong).size(11.5).color(c::WARN));
        }
        ui.data_mut(|d| d.insert_temp(id, draft));
    });
}

/// A declaration with an error for each of its levels, to edit them one by one.
fn asked(lods: Option<&LodGenDecl>) -> LodGenDecl {
    let Some(lods) = lods else {
        return LodGenDecl::default();
    };
    LodGenDecl {
        // (Kept as the file has it while its count is right.)
        levels: lods.levels.filter(|n| *n == lods.error.len()),
        error: lods.errors().unwrap_or_else(|_| lods.error.clone()),
        lock: lods.lock,
    }
}

/// A lock in a word, and what it does.
fn keeps(lock: LockMode) -> (&'static str, &'static str) {
    match lock {
        LockMode::Borders => (
            "Borders",
            "Open edges and the points around markers stay: two parts of a kit drawn at \
             different levels show no gap",
        ),
        LockMode::All => (
            "Borders and seams",
            "Also every place where normals, colors or the texture break",
        ),
        LockMode::Sockets => (
            "Markers",
            "The points around markers alone: an open edge may be simplified along itself",
        ),
        LockMode::None => (
            "Nothing",
            "Only what the artist locked (the `_LOD` attribute)",
        ),
    }
}

/// An entity's LOD section: the levels the bake made of its model, which has
/// `full` triangles, under `scale` (the largest of the entity's axes in the
/// world) and `pixels` of error allowed.
pub fn beside(ui: &mut egui::Ui, levels: &[LevelReport], full: usize, scale: f32, pixels: f32) {
    if levels.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new("Made by the bake (the model's `lods`)")
            .size(11.5)
            .color(c::TEXT_WEAK),
    );
    for l in levels {
        let small = |t: String| RichText::new(t).size(11.0).color(c::TEXT_FAINT);
        let name = l.path.rsplit('.').next().unwrap_or(&l.path);
        let text = format!("{name}: {}", line(l, full));
        ui.add(egui::Label::new(small(text)).truncate());
        ui.add(egui::Label::new(small(from(&placed(l, scale, pixels)))).truncate())
            .on_hover_text(FROM_HINT);
    }
}

/// A level of an object of `scale`, drawn from where its error is `pixels`.
fn placed(l: &LevelReport, scale: f32, pixels: f32) -> LevelReport {
    // (What the error asks, without the object's own reach: that one stays.)
    // Each platform's own error: a console may have a master of its own.
    let mut out = l.clone();
    for (i, (_, at)) in out.starts.iter_mut().enumerate() {
        let asks = starts(l.errors[i], &([0.0; 3], [0.0; 3]))[i].1;
        *at = (*at - asks + asks / pixels.max(0.1)) * scale;
    }
    out
}

/// The levels drawn, as ones of the scene file: each from where its error is
/// `pixels` on the PC, and on a console from where it is that of its screen.
pub fn by_hand(levels: &[LevelReport], scale: f32, pixels: f32) -> Vec<LodDef> {
    let drawn = levels.iter().filter(|l| l.drawn);
    drawn
        .map(|l| {
            let here = placed(l, scale, pixels);
            let at = |t| {
                let start = here.starts.iter().find(|(of, _)| *of == t);
                // (A tenth of a metre: what a person would write.)
                (start.map_or(0.0, |s| s.1) * 10.0).ceil() / 10.0
            };
            let mut def = LodDef {
                distance: at(Target::Pc),
                path: Some(l.path.clone()),
                ..LodDef::default()
            };
            for t in [Target::N64, Target::N3ds] {
                *def.platforms.get_mut(t) = Some(LodAt::At(at(t)));
            }
            def
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(path: &str, error: f32, drawn: bool) -> LevelReport {
        LevelReport {
            path: path.into(),
            allowed: error,
            error,
            tris: 50,
            verts: 80,
            bytes: 2049,
            drawn,
            errors: [error; 4],
            starts: starts(error, &([-1.0, 0.0, 0.0], [0.0; 3])),
        }
    }

    #[test]
    fn levels_by_hand_start_where_their_error_is_a_pixel_of_each_screen() {
        let levels = [
            level("models/x.lod1", 0.01, true),
            level("models/x.lod2", 0.02, false),
            level("models/x.lod3", 0.04, true),
        ];
        let lod = by_hand(&levels, 2.0, 1.0);
        let paths: Vec<_> = lod.iter().map(|l| l.path.as_deref().unwrap()).collect();
        assert_eq!(
            paths,
            ["models/x.lod1", "models/x.lod3"],
            "the one never drawn is left out"
        );
        // 1 cm at 935.3 pixels a metre, and the metre the object reaches;
        // twice as far for an entity twice as large.
        assert_eq!(
            lod[0].distance,
            (2.0f32 * (9.353 + 1.0) * 10.0).ceil() / 10.0
        );
        // 240 lines show it at two ninths of that.
        let n64 = lod[0].platforms.own(Target::N64).copied();
        let want = (2.0f32 * (9.353 * 240.0 / 1080.0 + 1.0) * 10.0).ceil() / 10.0;
        assert_eq!(n64, Some(LodAt::At(want)));
        assert!(lod[0].platforms.own(Target::Web).is_none(), "as the PC");
        // Two pixels allowed: half of what the error asks, the reach whole.
        let two = by_hand(&levels, 2.0, 2.0);
        let want = 2.0 * (9.353 / 2.0 + 1.0);
        assert!((two[0].distance - want).abs() < 0.11, "{}", two[0].distance);
    }

    /// A console with a master of its own: its error is taken off its start,
    /// not the PC's (the start came out below zero, and went into the scene).
    #[test]
    fn levels_by_hand_follow_each_platforms_own_error() {
        let mut l = level("models/x.lod1", 0.1, true);
        l.set_error(Target::N64, 0.02, &([-1.0, 0.0, 0.0], [0.0; 3]));
        let lod = by_hand(&[l], 1.0, 2.0);
        let near = |got: f32, error: f32, lines: f32| {
            let want = error * 935.3 * lines / 1080.0 / 2.0 + 1.0;
            assert!((got - want).abs() < 0.11, "{got} {want}");
        };
        near(lod[0].distance, 0.1, 1080.0);
        for (t, error) in [(Target::N64, 0.02), (Target::N3ds, 0.1)] {
            let Some(LodAt::At(at)) = lod[0].platforms.own(t) else {
                panic!("a start of its own");
            };
            near(*at, error, 240.0);
        }
    }

    #[test]
    fn a_level_is_told_in_words() {
        let l = level("models/x.lod1", 0.0123, true);
        assert_eq!(line(&l, 200), "50 tris (25 %) · 12.3 mm off · 3 KB");
        assert!(
            from(&l).starts_with("from PC 13 m · Web 13 m"),
            "{}",
            from(&l)
        );
        let never = LevelReport { drawn: false, ..l };
        assert!(from(&never).contains("never drawn"));
        assert_eq!(metres(0.25), "0.25 m");
    }
}
