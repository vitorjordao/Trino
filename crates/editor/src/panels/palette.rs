//! Assets › Surface palette (issue #367): what the file declares, each
//! surface's picture as the bake wrote it, and a ball painted with every
//! surface so the blends between neighbors show. The file is text: it is
//! edited there, and a save shows here.

use eframe::egui::{self, Color32, RichText};
use trino_asset_pipeline::texture::bc::BlockSprite;
use trino_core::palette::PaletteId;
use trino_scene::PaletteDef;

use crate::app::{App, card};
use crate::panels::inspector::header;
use crate::theme::{self, c, icon};

/// A surface's picture in the list, in points.
const SWATCH: f32 = 40.0;

pub fn asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let Some(def) = app.lib.surface_palettes.get(logical).cloned() else {
        theme::empty_state(ui, icon::SWATCHES, "Palette not found", logical);
        return;
    };
    let name = logical.split_once('/').map_or(logical, |(_, n)| n);
    header(ui, icon::SWATCHES, c::MATERIAL, name, "Surface palette");
    let baked = app.project.palette_blobs.contains_key(logical);
    if !baked {
        ui.label(
            RichText::new(format!(
                "Not baked for the PC: declare it as [palettes.{name}], and let a PC model name it."
            ))
            .color(c::WARN),
        );
    }
    let ball = baked.then(|| ball_picture(app, ui.ctx(), logical, &def));
    if let Some(t) = ball {
        ui.vertical_centered(|ui| {
            let size = egui::Vec2::splat(150.0);
            let picture = ui.add(egui::Image::new((t.id(), size)));
            picture.on_hover_text("Every surface, each next to the one after it");
        });
        ui.add_space(6.0);
    }

    theme::section_title(ui, icon::STACK, "Surfaces");
    for e in def.by_index() {
        let picture = swatch(app, ui.ctx(), logical, e.index);
        card().show(ui, |ui| {
            ui.horizontal(|ui| {
                match &picture {
                    Some(t) => {
                        ui.add(egui::Image::new((t.id(), egui::Vec2::splat(SWATCH))));
                    }
                    None => {
                        ui.add_space(SWATCH);
                    }
                }
                ui.vertical(|ui| {
                    ui.label(format!("{}  {}", e.index, e.name));
                    let mut says = vec![e.tint.clone().unwrap_or_else(|| "no tint".into())];
                    if e.untile {
                        says.push("untiled".into());
                    }
                    if e.project {
                        says.push("projected".into());
                    }
                    ui.label(
                        RichText::new(says.join(", "))
                            .size(11.0)
                            .color(c::TEXT_FAINT),
                    )
                    .on_hover_text(e.color.as_str());
                });
            });
        });
    }

    if !def.tints.is_empty() {
        ui.add_space(8.0);
        theme::section_title(ui, icon::PAINT_BRUSH, "Tint groups");
        let colors = def.default_tints();
        for (group, color) in def.tints.iter().zip(colors) {
            ui.horizontal(|ui| {
                let (_, rect) = ui.allocate_space(egui::vec2(18.0, 18.0));
                let color = Color32::from_rgb(color.r, color.g, color.b);
                ui.painter().rect_filled(rect, 3.0, color);
                ui.label(group.name.as_str());
                ui.label(RichText::new(&group.color).size(11.0).color(c::TEXT_FAINT));
            });
        }
    }

    ui.add_space(8.0);
    theme::section_title(ui, icon::SLIDERS, "Blend and variation");
    card().show(ui, |ui| {
        ui.label(format!("{} m a repeat when projected", def.span_m));
        ui.label(format!("height blend {}", def.blend));
        match &def.dirt {
            Some(d) => ui.label(format!("dirt {d}")),
            None => ui.label("no dirt"),
        };
        ui.label(format!(
            "brightness varies {}, hue {}, over {} m",
            def.vary.brightness, def.vary.hue, def.vary.scale_m
        ));
    });
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("assets/{logical}.palette.ron"))
            .size(11.0)
            .color(c::TEXT_FAINT),
    );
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
