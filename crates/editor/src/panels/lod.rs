//! Inspector › Model › LOD: the distance chain of a model — full mesh →
//! lighter meshes → impostor → nothing — with each level's start per
//! platform, what each level costs, and a preview slider that makes both
//! views draw the entity as if the camera were that far (the switch shows
//! live). Edits the `lod` of the scene file: a list (`trino_scene::LodDef`) or
//! `Auto`, the levels the bake made (issue #376).
//! The consoles' tiers (`n64_expanded`, `n3ds_new`) get a start of their
//! own when "Tiers" shows them (the Platforms tab's switches), else they
//! start where their console does.
//!
//! Plain data in, `bool` out: tested without a GPU in `widget_tests.rs`.

use eframe::egui::{self, RichText};
use trino_core::perf::N64_COST;
use trino_scene::art::{AutoLod, LodChain};
use trino_scene::{LodAt, LodDef, LodDraw, LodItem, Target};

use trino_asset_pipeline::lods::LevelReport;

use crate::panels::platforms::ModelInfo;
use crate::theme::{self, c, icon};

/// What the levels can draw.
pub struct Choices<'a> {
    pub models: &'a [ModelInfo],
    /// Baked impostors (`impostors/<name>`).
    pub impostors: &'a [String],
    /// The entity's own model (the level before the first one).
    pub base: Option<&'a ModelInfo>,
    /// The levels the bake made of it (the manifest's `lods`).
    pub made: &'a [LevelReport],
    /// The largest of the entity's axes in the world.
    pub scale: f32,
    /// Its levels as the view draws them (`lod: Auto` worked out).
    pub drawn: &'a [LodItem],
}

impl Choices<'_> {
    /// The level before the first one, in words.
    fn full(&self) -> String {
        match self.base {
            Some(b) => format!("the full mesh ({} tris)", b.tris),
            None => "the full mesh".into(),
        }
    }
}

const CULL: &str = "Nothing (cull)";

/// What a level draws, as shown in its combo.
fn draws(l: &LodDef) -> String {
    match (&l.impostor, &l.path) {
        (Some(i), _) => format!("{} {i}", icon::IMAGE_SQUARE),
        (None, Some(p)) => format!("{} {p}", icon::CUBE),
        (None, None) => CULL.to_string(),
    }
}

/// One draw of a level, in words: triangles and the N64 estimate.
pub fn cost(l: &LodDef, models: &[ModelInfo]) -> String {
    match (&l.impostor, &l.path) {
        (Some(_), _) => format!(
            "impostor · 2 tris · N64 ≈{:.2} ms",
            N64_COST.billboards_us(1) as f32 / 1000.0
        ),
        (None, Some(p)) => match models.iter().find(|m| &m.logical == p) {
            Some(m) => format!(
                "{} tris · N64 ≈{:.2} ms",
                m.tris,
                N64_COST.mesh_draw_us(m.verts as u32, m.tris as u32) as f32 / 1000.0
            ),
            None => format!("{p} is not baked"),
        },
        (None, None) => "draws nothing".to_string(),
    }
}

/// Which level draws at `distance` on the PC (`None` = the base model),
/// by the same rule as `trino_scene::DrawItem::level_at`.
pub fn level_at(lod: &[LodDef], distance: f32) -> Option<usize> {
    let mut order: Vec<usize> = (0..lod.len()).collect();
    order.sort_by(|a, b| lod[*a].distance.total_cmp(&lod[*b].distance));
    order
        .into_iter()
        .take_while(|i| distance >= lod[*i].distance)
        .last()
}

/// The section body: the levels by hand, or `Auto`, and the change from one to
/// the other. Returns true when something changed.
pub fn chain(
    ui: &mut egui::Ui,
    lod: &mut LodChain,
    choices: &Choices,
    preview: &mut Option<f32>,
) -> bool {
    let drawn = choices.made.iter().any(|l| l.drawn);
    match lod {
        LodChain::Auto(a) => {
            let changed = auto(ui, a, choices, preview);
            let by_hand = ui
                .small_button(format!("{} Levels by hand", icon::PENCIL_SIMPLE))
                .on_hover_text("The same levels as a list, each with a distance of its own");
            if by_hand.clicked() {
                let pixels = a.pixels;
                *lod = crate::panels::levels::by_hand(choices.made, choices.scale, pixels).into();
                return true;
            }
            changed
        }
        LodChain::Levels(levels) => {
            let changed = ui_levels(ui, levels, choices, preview);
            // (A list with something in it is a person's work: it is taken away
            // first, level by level.)
            let auto = drawn
                && levels.is_empty()
                && ui
                    .small_button(format!("{} Use the made levels", icon::STACK))
                    .on_hover_text(
                        "`lod: Auto`: the bake's levels, each from where its error is a pixel",
                    )
                    .clicked();
            if auto {
                *lod = LodChain::Auto(AutoLod::default());
            }
            changed || auto
        }
    }
}

/// The levels written by hand. `preview` is the preview distance while the
/// preview is on. Returns true when a level changed.
fn ui_levels(
    ui: &mut egui::Ui,
    lod: &mut Vec<LodDef>,
    choices: &Choices,
    preview: &mut Option<f32>,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    let own = |t| lod.iter().any(|l| l.platforms.own(t).is_some());
    if !lod.is_empty() {
        crate::panels::platforms::tier_toggles(ui, own);
    }
    let targets = crate::panels::platforms::with_tiers(ui.ctx(), &PLATFORMS, own);
    let tiers = (targets.len() - PLATFORMS.len()) as f32;
    for (i, level) in lod.iter_mut().enumerate() {
        let n = i + 1;
        ui.horizontal(|ui| {
            changed |= ui
                .add(
                    theme::drag(&mut level.distance)
                        .speed(0.25)
                        .range(0.0..=10_000.0)
                        .suffix(" m"),
                )
                .on_hover_text("Camera distance where this level starts")
                .changed();
            // Leave room for the remove button (26 px + its padding).
            let w = (ui.available_width() - 44.0).max(60.0);
            let r = theme::fixed_width(ui, w, |ui| {
                egui::ComboBox::from_id_salt(("lod-draws", i))
                    .selected_text(draws(level))
                    .width(w)
                    .truncate()
                    .height(300.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                level.path.is_none() && level.impostor.is_none(),
                                CULL,
                            )
                            .clicked()
                        {
                            level.path = None;
                            level.impostor = None;
                            changed = true;
                        }
                        for imp in choices.impostors {
                            let sel = level.impostor.as_deref() == Some(imp.as_str());
                            if ui
                                .selectable_label(sel, format!("{} {imp}", icon::IMAGE_SQUARE))
                                .clicked()
                            {
                                level.impostor = Some(imp.clone());
                                level.path = None;
                                changed = true;
                            }
                        }
                        for m in choices.models {
                            let sel = level.impostor.is_none()
                                && level.path.as_deref() == Some(m.logical.as_str());
                            if ui
                                .selectable_label(sel, format!("{} {}", icon::CUBE, m.logical))
                                .clicked()
                            {
                                level.path = Some(m.logical.clone());
                                level.impostor = None;
                                changed = true;
                            }
                        }
                    })
            });
            let label = format!("LOD {n} draws");
            r.response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, &label)
            });
            if theme::icon_button(ui, icon::X, "Remove level").clicked() {
                remove = Some(i);
            }
        });
        // Where this level starts on each platform: one row when it fits,
        // a row per platform in a narrow inspector.
        if ui.available_width() >= 470.0 + tiers * 120.0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &t in &targets {
                    changed |= platform_at(ui, n, t, level);
                }
            });
        } else {
            for &t in &targets {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    changed |= platform_at(ui, n, t, level);
                });
            }
        }
        ui.label(
            RichText::new(cost(level, choices.models))
                .size(11.0)
                .color(c::TEXT_FAINT),
        );
        ui.add_space(2.0);
    }
    if let Some(i) = remove {
        lod.remove(i);
        changed = true;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button(format!("{} Add level", icon::PLUS))
            .on_hover_text(
                "A lighter mesh (a fake object), an impostor (Model asset › Impostor) \
                 or nothing — farther each time",
            )
            .clicked()
        {
            let next = lod.iter().map(|l| l.distance).fold(0.0f32, f32::max) + 15.0;
            lod.push(LodDef {
                distance: next,
                ..LodDef::default()
            });
            changed = true;
        }
    });
    let full = choices.base.map_or(0, |b| b.tris);
    crate::panels::levels::beside(ui, choices.made, full, choices.scale, 1.0);

    if !lod.is_empty() {
        let max = lod.iter().map(|l| l.distance).fold(10.0f32, f32::max) * 1.3;
        preview_row(ui, max, preview, |d| {
            level_at(lod, d)
                .map(|i| format!("LOD {} — {}", i + 1, cost(&lod[i], choices.models)))
                .unwrap_or_else(|| choices.full())
        });
    }
    changed
}

/// Live preview: draw this entity as if the camera were that far. `at` is what
/// a distance draws, in words.
fn preview_row(ui: &mut egui::Ui, max: f32, preview: &mut Option<f32>, at: impl Fn(f32) -> String) {
    let mut on = preview.is_some();
    let mut d = preview.unwrap_or(0.0).min(max);
    ui.checkbox(&mut on, "Preview LOD")
        .on_hover_text("Both views draw this entity at the distance on the slider");
    if on {
        ui.horizontal(|ui| {
            // The track plus its value box (~70 px with the suffix).
            ui.spacing_mut().slider_width = (ui.available_width() - 80.0).clamp(30.0, 220.0);
            ui.add(theme::view_slider(&mut d, 0.0..=max).suffix(" m"))
                .on_hover_text("Preview distance");
        });
        let text = format!("at {d:.1} m: {}", at(d));
        let text = RichText::new(text).size(11.5).color(c::ACCENT_TEXT);
        ui.add(egui::Label::new(text).truncate());
    }
    *preview = on.then_some(d);
}

/// `lod: Auto`: the error allowed on the screen, the cull and the impostor at
/// the chain's end, over the levels the bake made. Returns true when something
/// changed.
fn auto(
    ui: &mut egui::Ui,
    lod: &mut AutoLod,
    choices: &Choices,
    preview: &mut Option<f32>,
) -> bool {
    let mut changed = false;
    theme::prop(ui, "Error", |ui| {
        let drag = theme::drag(&mut lod.pixels)
            .range(0.1..=32.0)
            .speed(0.05)
            .max_decimals(2)
            .suffix(" px");
        let r = ui.add(drag).on_hover_text(
            "How many pixels of a screen of 1080 lines a level may be off where it starts: \
             more brings every level nearer",
        );
        crate::panels::audio::name_slider(&r, "LOD error in pixels");
        changed |= r.changed();
    });
    theme::prop(ui, "Cull", |ui| {
        let mut on = lod.cull.is_some();
        let r = ui.checkbox(&mut on, "");
        let r = r.on_hover_text("Nothing is drawn past this distance");
        crate::panels::audio::name_slider(&r, "LOD cull");
        if r.changed() {
            lod.cull = on.then_some(100.0);
            changed = true;
        }
        if let Some(d) = &mut lod.cull {
            let drag = theme::drag(d).range(0.1..=100_000.0).speed(1.0);
            changed |= ui.add(drag.suffix(" m")).changed();
        }
    });
    theme::prop(ui, "Impostor", |ui| {
        let shown = lod.impostor.clone().unwrap_or_else(|| "none".into());
        let w = ui.available_width().min(220.0);
        let r = theme::fixed_width(ui, w, |ui| {
            egui::ComboBox::from_id_salt("lod-auto-impostor")
                .selected_text(shown)
                .width(w)
                .truncate()
                .show_ui(ui, |ui| {
                    let baked = choices.impostors.iter().cloned().map(Some);
                    for one in std::iter::once(None).chain(baked) {
                        let on = lod.impostor == one;
                        let text = one.as_deref().unwrap_or("none");
                        if ui.selectable_label(on, text).clicked() && !on {
                            lod.impostor = one;
                            changed = true;
                        }
                    }
                })
                .response
        });
        let r = r.on_hover_text("Past the last level, from where a texel of it is the error");
        crate::panels::audio::name_slider(&r, "LOD impostor");
    });
    if choices.made.is_empty() {
        let text = "The model has no levels: make some in Model asset › Levels of detail.";
        ui.label(RichText::new(text).size(11.5).color(c::WARN));
    }
    let full = choices.base.map_or(0, |b| b.tris);
    crate::panels::levels::beside(ui, choices.made, full, choices.scale, lod.pixels);
    let starts = choices.drawn.iter().map(|l| l.start((1.0, 1.0)));
    if !choices.drawn.is_empty() {
        preview_row(ui, starts.fold(10.0, f32::max) * 1.3, preview, |d| {
            let at = (choices.drawn.iter()).rposition(|l| d >= l.start((1.0, 1.0)));
            let Some(i) = at else {
                return choices.full();
            };
            // (Said as a level written by hand is.)
            let (path, impostor) = match &choices.drawn[i].draw {
                LodDraw::Model(_, path) => (Some(path.clone()), None),
                LodDraw::Impostor(name, _) => (None, Some(name.clone())),
                LodDraw::Cull => (None, None),
            };
            let def = LodDef {
                path,
                impostor,
                ..LodDef::default()
            };
            format!("LOD {} — {}", i + 1, cost(&def, choices.models))
        });
    }
    changed
}

/// One platform's start of level `n`: same as the level, its own
/// distance, or never there.
/// The platforms a level's start row shows, the consoles first.
const PLATFORMS: [Target; 4] = [Target::N64, Target::N3ds, Target::Pc, Target::Web];

fn platform_at(ui: &mut egui::Ui, n: usize, t: Target, level: &mut LodDef) -> bool {
    let mut changed = false;
    let base = level.distance;
    // The Web follows the PC, a tier its console, until it has its own.
    let from = t.fallback();
    let slot = level.platforms.get_mut(t);
    let shown = match (slot.as_ref(), from) {
        (None, Some(f)) => format!("={}", f.label()),
        (None, None) => "=".to_string(),
        (Some(LodAt::At(_)), _) => "at".to_string(),
        (Some(LodAt::Never), _) => "never".to_string(),
    };
    ui.add_sized(
        [26.0, 20.0],
        egui::Label::new(
            RichText::new(crate::panels::platforms::tier_short(t))
                .size(11.0)
                .color(c::TEXT_WEAK),
        ),
    )
    .on_hover_text(t.long_label());
    let label = format!("LOD {n} on {}", t.label());
    // 0 = same as the level, 1 = its own distance, 2 = never.
    let mode = match slot {
        None => 0,
        Some(LodAt::At(_)) => 1,
        Some(LodAt::Never) => 2,
    };
    let r = egui::ComboBox::from_id_salt(("lod-at", n, t.key()))
        .selected_text(shown)
        .width(54.0)
        .show_ui(ui, |ui| {
            let same = from.map_or("= level".to_string(), |f| format!("= the {}", f.label()));
            for (m, text) in [same.as_str(), "own distance", "never"]
                .into_iter()
                .enumerate()
            {
                if ui.selectable_label(mode == m, text).clicked() && mode != m {
                    *slot = match m {
                        0 => None,
                        1 => Some(LodAt::At(base)),
                        _ => Some(LodAt::Never),
                    };
                    changed = true;
                }
            }
        });
    let hint = match t {
        Target::N64 => "On the N64 an impostor is CPU-submitted (~44 µs): measure before \
                        switching to it early — or skip the level there"
            .to_string(),
        Target::Web => "Where this level starts in a browser: the PC's start unless the Web \
                        has its own"
            .to_string(),
        t if t.hw_tier().is_expanded() => format!(
            "Where this level starts on the {}: the {}'s start unless it has its own",
            t.long_label(),
            t.base().label()
        ),
        _ => "Where this level starts on this platform".to_string(),
    };
    r.response
        .on_hover_text(hint)
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, &label));
    if let Some(LodAt::At(d)) = slot {
        changed |= ui
            .add(
                theme::drag(d)
                    .speed(0.25)
                    .range(0.0..=10_000.0)
                    .suffix(" m"),
            )
            .changed();
    }
    changed
}
