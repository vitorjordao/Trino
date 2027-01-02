//! Assets › Surface palette (issue #367): the file's fields, a picture of
//! each surface as the bake wrote it, and a ball painted with every surface
//! so the blends between neighbors show. What is edited here is written to
//! `assets/surfaces/<name>.palette.ron` once the interaction settles
//! (`crate::surface_palette`), and an outside edit of it shows here.

use eframe::egui::{self, RichText};
use trino_asset_pipeline::texture::bc::BlockSprite;
use trino_core::palette::{MAX_ENTRIES, MAX_TINTS, PaletteId, range};
use trino_scene::PaletteDef;
use trino_scene::palette::COLOR_FORMATS;

use crate::app::{App, card};
use crate::panels::inspector::header;
use crate::panels::pickers::{self, Combo};
use crate::panels::props::warn;
use crate::surface_palette::{self as edits, PaletteEdit};
use crate::theme::{self, c, icon};

/// A surface's picture, in points.
const SWATCH: f32 = 40.0;

/// Up to this many surfaces, each starts open.
const OPEN: usize = 3;

pub fn asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let frame = ui.ctx().cumulative_frame_nr();
    if edits::open(app, logical, frame).is_none() {
        theme::empty_state(ui, icon::SWATCHES, "Palette not found", logical);
        return;
    }
    let Some(mut edit) = app.palette_edit.take() else {
        return;
    };
    let history = panel(app, ui, &mut edit);
    app.palette_edit = Some(edit);
    match history {
        Some(History::Undo) => edits::undo(app),
        Some(History::Redo) => edits::redo(app),
        None => {}
    }
}

#[derive(Clone, Copy)]
enum History {
    Undo,
    Redo,
}

/// What the file's validation says, each said once: beside its field, or at
/// the end when no field claimed it.
struct Problems {
    list: Vec<String>,
    said: Vec<bool>,
}

impl Problems {
    fn new(list: Vec<String>) -> Problems {
        let said = vec![false; list.len()];
        Problems { list, said }
    }

    /// Say those that start with one of `starts`.
    fn at(&mut self, ui: &mut egui::Ui, starts: &[&str]) {
        for (text, said) in self.list.iter().zip(&mut self.said) {
            if !*said && starts.iter().any(|s| text.starts_with(s)) {
                *said = true;
                warn(ui, text);
            }
        }
    }

    fn rest(&mut self, ui: &mut egui::Ui) {
        self.at(ui, &[""]);
    }
}

fn panel(app: &mut App, ui: &mut egui::Ui, edit: &mut PaletteEdit) -> Option<History> {
    let logical = edit.logical.clone();
    let name = logical.split_once('/').map_or(logical.as_str(), |(_, n)| n);
    edit.area = Some((ui.ctx().cumulative_frame_nr(), ui.clip_rect()));
    let of = (app.project.generation, app.sources_rev);
    edit.sprites.refresh(of, &app.project.manifest_path());
    header(ui, icon::SWATCHES, c::MATERIAL, name, "Surface palette");

    let mut history = None;
    ui.horizontal(|ui| {
        let undo = format!("{}  Undo", icon::ARROW_U_UP_LEFT);
        let redo = format!("{}  Redo", icon::ARROW_U_UP_RIGHT);
        let b = ui.add_enabled(edit.can_undo(), egui::Button::new(undo));
        if b.on_hover_text("The palette's last change (Ctrl+Z over this panel)")
            .clicked()
        {
            history = Some(History::Undo);
        }
        let b = ui.add_enabled(edit.can_redo(), egui::Button::new(redo));
        if b.on_hover_text("Ctrl+Y over this panel").clicked() {
            history = Some(History::Redo);
        }
    });
    let problems = edit.def.problems();
    if let Some(e) = &edit.broken {
        warn(
            ui,
            &format!("The file does not read: {e}. Nothing is written until it does."),
        );
    } else if edit.unsaved() && !problems.is_empty() {
        warn(ui, "Not saved: fix what is said below, or Undo.");
    }
    if let Some(note) = &edit.note {
        warn(ui, note);
    }
    let baked = app.project.palette_blobs.contains_key(&logical);
    if !baked {
        ui.label(
            RichText::new(format!(
                "Not baked for the PC: declare it in the manifest as [palettes.{name}] and let a PC \
                 model name it, or see the Console."
            ))
            .color(c::WARN),
        );
    }
    let mut problems = Problems::new(problems);
    // The pictures are of what the file holds.
    let saved = app.lib.surface_palettes.get(&logical).cloned();
    if let Some(saved) = saved.filter(|_| baked) {
        let t = ball_picture(app, ui.ctx(), &logical, &saved);
        ui.vertical_centered(|ui| {
            let size = egui::Vec2::splat(150.0);
            let picture = ui.add(egui::Image::new((t.id(), size)));
            picture.on_hover_text("Every surface, each next to the one after it");
        });
        ui.add_space(6.0);
    }

    ui.add_enabled_ui(edit.broken.is_none(), |ui| {
        surfaces(app, ui, edit, &mut problems);
        tints(ui, edit, &mut problems);
        blend(app, ui, edit, &mut problems);
    });
    problems.rest(ui);
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!(
            "assets/{logical}.palette.ron: an edit is saved to it, its comments kept."
        ))
        .size(11.0)
        .color(c::TEXT_FAINT),
    );
    history
}

/// A combo of the manifest's sprites that takes one dropped from the Assets
/// panel. `none`: what the choice of no sprite is called. The new one, `""`
/// for none.
fn sprite(
    ui: &mut egui::Ui,
    edit: &PaletteEdit,
    (name, none): (&str, Option<&str>),
    now: &str,
) -> Option<String> {
    let sprites = || {
        let names = edit.sprites.names().into_iter();
        std::sync::Arc::new(names.map(|n| (n.clone(), n)).collect::<Vec<_>>())
    };
    let combo = Combo {
        none,
        ..Combo::new(name, now, ui.available_width() - 8.0)
    };
    let (picked, response) = combo.show(ui, &sprites);
    let picked = picked.map(|p| p.map(|(_, path)| path).unwrap_or_default());
    let declared = |p: &str| sprites().iter().any(|(_, path)| path == p);
    picked.or_else(|| pickers::asset_dropped(ui, &response, declared))
}

/// A number of the file within `lo..=hi`.
fn number(ui: &mut egui::Ui, name: &str, v: &mut f32, (lo, hi): (f32, f32), speed: f32) {
    let value = theme::drag(v).range(lo..=hi).speed(speed).max_decimals(4);
    let r = ui.add(value);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
}

fn surfaces(app: &mut App, ui: &mut egui::Ui, edit: &mut PaletteEdit, problems: &mut Problems) {
    theme::section_title(ui, icon::STACK, "Surfaces");
    problems.at(ui, &["entries has"]);
    let assets = app.project.assets_dir();
    // The lowest index's color has the size of every layer.
    let first = edit.def.by_index().first().map(|e| e.color.clone());
    let layers = first.and_then(|color| edit.sprites.size(&assets, &color));
    let mut order: Vec<(u8, usize)> = (edit.def.entries.iter().enumerate())
        .map(|(i, e)| (e.index, i))
        .collect();
    order.sort_unstable();
    let open = order.len() <= OPEN;
    let mut gone = None;
    for (nth, &(index, i)) in order.iter().enumerate() {
        let picture = swatch(app, ui.ctx(), &edit.logical, index);
        let title = format!("{index}  {}", edit.def.entries[i].name);
        let id = format!("palette-surface-{index}");
        theme::component_open(ui, &id, icon::SQUARE, c::MATERIAL, &title, open, |ui| {
            let only = edit.def.entries.len() == 1;
            ui.horizontal(|ui| {
                match &picture {
                    Some(t) => {
                        ui.add(egui::Image::new((t.id(), egui::Vec2::splat(SWATCH))));
                    }
                    None => {
                        ui.add_space(SWATCH);
                    }
                }
                ui.label(RichText::new(format!("index {index}")).color(c::TEXT_WEAK))
                    .on_hover_text(
                        "What a vertex names the surface by. Changing it in the file repaints \
                         every model that holds the old number.",
                    );
                let remove = egui::Button::new(format!("{}  Remove", icon::TRASH));
                let remove = ui.add_enabled(!only, remove).on_hover_text(
                    "A model whose vertices name this surface fails to bake without it",
                );
                remove.widget_info(|| {
                    let name = format!("Remove surface {index}");
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, !only, name)
                });
                if remove.clicked() {
                    let painted = edits::painted_by(app, &edit.logical, index);
                    if painted.is_empty() {
                        gone = Some(i);
                    } else {
                        edit.removing = Some((index, painted));
                    }
                }
            });
            if let Some((_, models)) = edit.removing.as_ref().filter(|r| r.0 == index) {
                warn(
                    ui,
                    &format!(
                        "{} paint with it: their bake fails without it.",
                        models.join(", ")
                    ),
                );
                let mut answered = false;
                ui.horizontal(|ui| {
                    if ui.button("Remove anyway").clicked() {
                        gone = Some(i);
                        answered = true;
                    }
                    answered |= ui.button("Keep").clicked();
                });
                if answered {
                    edit.removing = None;
                }
            }
            let at = |field: &str| format!("entries[{i}].{field}");
            let entry = format!("entries[{i}] ");
            let twice = format!("index {index} is used");
            problems.at(ui, &[&entry, &twice]);

            let mut e = edit.def.entries[i].clone();
            theme::prop(ui, "Name", |ui| {
                ui.add(egui::TextEdit::singleline(&mut e.name).id_salt(("name", index)));
            });
            problems.at(ui, &[&at("name")]);

            let label = format!("Color of surface {index}");
            theme::prop(ui, "Color", |ui| {
                if let Some(p) = sprite(ui, edit, (&label, None), &e.color) {
                    e.color = p;
                }
            });
            problems.at(ui, &[&at("color")]);
            let want = layers.filter(|_| nth > 0);
            if let Some(why) = edit.sprites.problem(&assets, &e.color, want) {
                warn(ui, &why);
            }

            // One texture with all the maps, or the parts apart.
            let parts = e.normal.is_some() || e.orm.is_some() || e.height.is_some();
            let mut maps = vec![("Maps", "maps", e.maps.take())];
            if maps[0].2.is_none() || parts {
                maps.push(("Normal", "normal", e.normal.take()));
                maps.push(("ORM", "orm", e.orm.take()));
                maps.push(("Height", "height", e.height.take()));
            }
            for (title, field, value) in &mut maps {
                let label = format!("{title} of surface {index}");
                let now = value.clone().unwrap_or_default();
                theme::prop(ui, title, |ui| {
                    if let Some(p) = sprite(ui, edit, (&label, Some("(none)")), &now) {
                        *value = (!p.is_empty()).then_some(p);
                    }
                });
                problems.at(ui, &[&at(field)]);
                if let Some(value) = value
                    && let Some(why) = edit.sprites.problem(&assets, value, layers)
                {
                    warn(ui, &why);
                }
            }
            let mut maps = maps.into_iter().map(|(.., value)| value);
            e.maps = maps.next().flatten();
            if let (Some(n), Some(o), Some(h)) = (maps.next(), maps.next(), maps.next()) {
                (e.normal, e.orm, e.height) = (n, o, h);
            }

            theme::prop(ui, "Tint", |ui| {
                let none = "(no tint)";
                let shown = e.tint.clone().unwrap_or_else(|| none.into());
                let combo = egui::ComboBox::from_id_salt(("tint", index))
                    .selected_text(shown)
                    .width(ui.available_width() - 8.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if theme::option(ui, e.tint.is_none(), none) {
                            e.tint = None;
                        }
                        for t in &edit.def.tints {
                            let now = e.tint.as_deref() == Some(t.name.as_str());
                            if theme::option(ui, now, t.name.as_str()) {
                                e.tint = Some(t.name.clone());
                            }
                        }
                    });
                let name = format!("Tint of surface {index}");
                combo.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name.as_str())
                });
            });
            problems.at(ui, &[&at("tint")]);

            theme::prop(ui, "UV scale", |ui| {
                let name = format!("UV scale of surface {index}");
                number(ui, &name, &mut e.uv_scale, range::SCALE, 0.01);
                if e.project {
                    let tile = edit.def.span_m / e.uv_scale;
                    ui.label(RichText::new(format!("{tile:.2} m a tile")).color(c::TEXT_FAINT));
                }
            });
            problems.at(ui, &[&at("uv_scale")]);
            theme::prop(ui, "Gloss", |ui| {
                let name = format!("Gloss of surface {index}");
                number(ui, &name, &mut e.gloss, range::GLOSS, 0.01);
            });
            problems.at(ui, &[&at("gloss")]);
            theme::prop(ui, "Repeat", |ui| {
                ui.checkbox(&mut e.untile, "Untiled")
                    .on_hover_text("Offset the tiles by a hash, so the repeat does not show");
            });
            theme::prop(ui, "Read", |ui| {
                ui.checkbox(&mut e.project, "Projected").on_hover_text(
                    "On the world plane the normal is nearest, not by the model's UVs",
                );
            });
            edit.def.entries[i] = e;
        });
    }
    if let Some(i) = gone {
        edit.def.entries.remove(i);
        edit.removing = None;
    }
    let full = edit.def.entries.len() >= MAX_ENTRIES;
    let add = egui::Button::new(format!("{}  Add surface", icon::PLUS));
    if ui
        .add_enabled(!full, add)
        .on_hover_text("With the first surface's color, to be swapped")
        .clicked()
    {
        edits::add_entry(&mut edit.def);
    }
}

fn tints(ui: &mut egui::Ui, edit: &mut PaletteEdit, problems: &mut Problems) {
    ui.add_space(8.0);
    theme::section_title(ui, icon::PAINT_BRUSH, "Tint groups");
    problems.at(ui, &["tints has"]);
    let mut gone = None;
    for i in 0..edit.def.tints.len() {
        let group = edit.def.tints[i].clone();
        let typed = match &edit.renaming {
            Some((k, s)) if *k == i => Some(s.clone()),
            _ => None,
        };
        let mut name = typed.unwrap_or_else(|| group.name.clone());
        let mut hex = group.color.clone();
        let mut left = false;
        ui.horizontal(|ui| {
            let shown = edit.def.default_tints();
            let shown = shown[i.min(MAX_TINTS - 1)];
            let mut rgb = [shown.r, shown.g, shown.b];
            if theme::color_rgb(ui, &mut rgb) {
                let [r, g, b] = rgb;
                hex = format!("#{r:02x}{g:02x}{b:02x}");
            }
            let room = ui.available_width() - 72.0 - 34.0 - 2.0 * ui.spacing().item_spacing.x;
            let field = egui::TextEdit::singleline(&mut name)
                .id_salt(("tint-name", i))
                .desired_width(room.max(40.0) - 8.0);
            let field = ui.add(field);
            if field.changed() {
                edit.renaming = Some((i, name.clone()));
            }
            left = !field.has_focus();
            ui.add(
                egui::TextEdit::singleline(&mut hex)
                    .id_salt(("tint-color", i))
                    .desired_width(64.0),
            );
            let trash = format!("Remove tint group {}", group.name);
            if theme::named_icon_button(ui, icon::TRASH, &trash).clicked() {
                gone = Some(i);
            }
        });
        edit.def.tints[i].color = hex;
        problems.at(ui, &[&format!("tints[{i}]")]);
        if let Some((_, new)) = edit.renaming.clone().filter(|(k, _)| *k == i) {
            if let Some(why) = edits::tint_name_problem(&edit.def, i, &new) {
                warn(ui, &why);
            }
            // Applied when the field is left; a name that can't be is dropped.
            if left {
                edits::rename_tint(&mut edit.def, i, &new);
                edit.renaming = None;
            }
        }
    }
    if let Some(i) = gone {
        edits::remove_tint(&mut edit.def, i);
        edit.renaming = None;
    }
    let full = edit.def.tints.len() >= MAX_TINTS;
    let add = egui::Button::new(format!("{}  Add tint group", icon::PLUS));
    if ui
        .add_enabled(!full, add)
        .on_hover_text("A color an entity can change (Inspector › Model › Palette tints)")
        .clicked()
    {
        edits::add_tint(&mut edit.def);
    }
}

fn blend(app: &mut App, ui: &mut egui::Ui, edit: &mut PaletteEdit, problems: &mut Problems) {
    ui.add_space(8.0);
    theme::section_title(ui, icon::SLIDERS, "Blend and variation");
    let assets = app.project.assets_dir();
    card().show(ui, |ui| {
        theme::prop(ui, "Tile (m)", |ui| {
            number(ui, "Tile (m)", &mut edit.def.span_m, range::METERS, 0.05);
        });
        problems.at(ui, &["span_m"]);
        theme::prop(ui, "Blend", |ui| {
            number(ui, "Blend", &mut edit.def.blend, range::BLEND, 0.005);
        });
        problems.at(ui, &["blend"]);
        let mut dirt = edit.def.dirt.clone().unwrap_or_default();
        theme::prop(ui, "Dirt", |ui| {
            if let Some(p) = sprite(ui, edit, ("Dirt", Some("(none)")), &dirt) {
                dirt = p;
                if dirt.is_empty() {
                    edit.def.dirt_project = false;
                }
                edit.def.dirt = (!dirt.is_empty()).then(|| dirt.clone());
            }
        });
        problems.at(ui, &["dirt is", "dirt_project"]);
        if !dirt.is_empty() {
            if let Some(why) = edit.sprites.problem(&assets, &dirt, None) {
                warn(ui, &why);
            }
            theme::prop(ui, "Dirt scale", |ui| {
                let v = &mut edit.def.dirt_scale;
                number(ui, "Dirt scale", v, range::SCALE, 0.005);
            });
            theme::prop(ui, "Dirt read", |ui| {
                ui.checkbox(&mut edit.def.dirt_project, "On world planes");
            });
        }
        problems.at(ui, &["dirt_scale"]);
        let vary = &mut edit.def.vary;
        theme::prop(ui, "Vary (m)", |ui| {
            number(ui, "Vary (m)", &mut vary.scale_m, range::METERS, 0.05);
        });
        problems.at(ui, &["vary.scale_m"]);
        theme::prop(ui, "Brightness", |ui| {
            number(ui, "Brightness", &mut vary.brightness, range::SHARE, 0.005);
        });
        problems.at(ui, &["vary.brightness"]);
        theme::prop(ui, "Hue", |ui| {
            number(ui, "Hue", &mut vary.hue, range::SHARE, 0.005);
        });
        problems.at(ui, &["vary.hue"]);
        theme::prop(ui, "Format", |ui| {
            let combo = egui::ComboBox::from_id_salt("palette-color-format")
                .selected_text(edit.def.color_format.clone())
                .width(ui.available_width() - 8.0)
                .show_ui(ui, |ui| {
                    for format in COLOR_FORMATS {
                        if theme::option(ui, edit.def.color_format == format, format) {
                            edit.def.color_format = format.into();
                        }
                    }
                });
            combo
                .response
                .on_hover_text("How the color is stored: BC1 is half the memory, no gradients")
                .widget_info(|| {
                    let name = "Color format";
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name)
                });
        });
        problems.at(ui, &["color_format"]);
    });
}

/// The picture of `logical`'s surface `index`, decoded from its baked layer
/// once per bake.
fn swatch(
    app: &mut App,
    ctx: &egui::Context,
    logical: &str,
    index: u8,
) -> Option<egui::TextureHandle> {
    let key = (logical.to_string(), Some(index));
    let generation = app.project.generation;
    if let Some((made, t)) = app.palette_pictures.get(&key)
        && *made == generation
    {
        return Some(t.clone());
    }
    let (_, bytes) = app
        .project
        .palette_blobs
        .get(&format!("{logical}/color/{index}"))?;
    let s = BlockSprite::parse(bytes)?;
    let level0 = s.format.levels(s.width, s.height, s.blocks)?[0];
    let rgba = s.format.decode(s.width, s.height, level0)?;
    let side = (SWATCH * ctx.pixels_per_point()).round() as usize;
    let picture = crate::textures::fit(side, s.width as usize, s.height as usize, &rgba);
    let name = format!("palette:{logical}:{index}");
    let t = ctx.load_texture(name, picture, egui::TextureOptions::LINEAR);
    app.palette_pictures.insert(key, (generation, t.clone()));
    Some(t)
}

/// The ball of `logical`, drawn once per bake and per change of its tints.
fn ball_picture(
    app: &mut App,
    ctx: &egui::Context,
    logical: &str,
    def: &PaletteDef,
) -> egui::TextureHandle {
    let key = (logical.to_string(), None);
    let generation = app.project.generation;
    if let Some((made, t)) = app.palette_pictures.get(&key)
        && *made == generation
    {
        return t.clone();
    }
    let indices: Vec<u8> = def.by_index().iter().map(|e| e.index).collect();
    let id = PaletteId::from_name(logical);
    let mesh = ball(id, &indices);
    let img = app
        .thumbs
        .palette(&app.project, id.0, mesh, def.default_tints());
    let name = format!("palette:{logical}");
    let t = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
    app.palette_pictures.insert(key, (generation, t.clone()));
    t
}

/// A ball of radius 1 as a `TMDL` with texture coordinates and `SURF`: a
/// sector of longitude for each of `entries`, the triangles between two
/// sectors blending them.
pub fn ball(palette: PaletteId, entries: &[u8]) -> Vec<u8> {
    const ROWS: u32 = 16;
    let n = entries.len().max(1) as u32;
    let columns = (n * 4).max(24);
    let vertices = (columns + 1) * (ROWS + 1);
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut surf = Vec::new();
    for row in 0..=ROWS {
        let lat = std::f32::consts::PI * row as f32 / ROWS as f32;
        for column in 0..=columns {
            let lon = std::f32::consts::TAU * column as f32 / columns as f32;
            let (r, y) = (lat.sin(), lat.cos());
            positions.push([r * lon.cos(), y, r * lon.sin()]);
            uvs.push([
                column as f32 / columns as f32 * 4.0,
                row as f32 / ROWS as f32 * 2.0,
            ]);
            let sector = (column % columns * n / columns) as usize;
            let entry = entries.get(sector).copied().unwrap_or(0);
            surf.push([entry, 0, 255, 0]);
        }
    }
    let mut indices: Vec<u16> = Vec::new();
    for row in 0..ROWS {
        for column in 0..columns {
            let at = (row * (columns + 1) + column) as u16;
            let below = at + columns as u16 + 1;
            indices.extend([at, at + 1, below, at + 1, below + 1, below]);
        }
    }
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&vertices.to_le_bytes());
    out.extend_from_slice(&(indices.len() as u32).to_le_bytes());
    // The positions, then the normals: on a unit ball, the same.
    for p in positions.iter().chain(&positions) {
        for v in p {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.resize(out.len() + vertices as usize * 4, 255);
    for i in &indices {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&(vertices * 8).to_le_bytes());
    for uv in &uvs {
        for v in uv {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&(8 + vertices * 4).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&palette.0.to_le_bytes());
    for s in &surf {
        out.extend_from_slice(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Mesh;

    #[test]
    fn the_ball_reads_back_with_every_surface() {
        let palette = PaletteId::from_name("surfaces/town");
        let blob = ball(palette, &[0, 3, 7]);
        let mesh = Mesh::from_tmdl(&blob).expect("a model");
        assert_eq!(mesh.surf_palette(), Some(palette));
    }
}
