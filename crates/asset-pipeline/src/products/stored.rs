//! A scene's products but their files, as the bake record's side file keeps
//! them (`<id>.products` in the baked folder): a unit that is reused still
//! applies. The core has no serde, so its types are mirrored here; each
//! conversion names every field.

use serde::{Deserialize, Serialize};
use trino_core::water::Water;
use trino_core::{
    Blend, Color, DetailTexture, DrawFlags, EmissiveStrength, LayersId, Mat34, ModelParams,
    Shading, ShadowCast, SpriteId, TexFilter, UvScroll, Vec2,
};
use trino_scene::{LodDraw, LodItem, Resolved};

use super::{Edit, GenNode, Problem, Products, Report};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    tint: [u8; 4],
    emissive: [u8; 4],
    shading: u8,
    double_sided: bool,
    texture: Option<u32>,
    palette: Option<[[u8; 4]; 4]>,
    gloss: u8,
    filter: u8,
    detail: Option<(u32, u8)>,
    water: Option<[f32; 7]>,
    shadow: (u8, f32),
    blend: u8,
    layers: u16,
    submesh: u8,
    emissive_strength: u8,
    metal: u8,
    flags: u8,
    uv_scroll: [i16; 2],
}

fn rgba(c: Color) -> [u8; 4] {
    [c.r, c.g, c.b, c.a]
}

fn color([r, g, b, a]: [u8; 4]) -> Color {
    Color::rgba(r, g, b, a)
}

impl Params {
    fn of(p: &ModelParams) -> Params {
        let ModelParams {
            tint,
            emissive,
            shading,
            double_sided,
            // (A product never moves.)
            anim: _,
            texture,
            palette,
            gloss,
            filter,
            detail,
            water,
            shadow,
            blend,
            layers,
            submesh,
            emissive_strength,
            metal,
            flags,
            uv_scroll,
        } = *p;
        Params {
            tint: rgba(tint),
            emissive: rgba(emissive),
            shading: match shading {
                Shading::Gouraud => 0,
                Shading::Flat => 1,
                Shading::Unlit => 2,
            },
            double_sided,
            texture: texture.map(|t| t.0),
            palette: palette.map(|p| p.map(rgba)),
            gloss,
            filter: match filter {
                TexFilter::Default => 0,
                TexFilter::Point => 1,
                TexFilter::Bilinear => 2,
            },
            detail: detail.map(|d| (d.sprite.0, d.scale_log2)),
            water: water.map(|w| {
                let Water {
                    flow_speed,
                    detail_flow,
                    wave_amplitude,
                    wave_frequency,
                    ripple_responsiveness,
                } = w;
                [
                    flow_speed.x,
                    flow_speed.y,
                    detail_flow.x,
                    detail_flow.y,
                    wave_amplitude,
                    wave_frequency,
                    ripple_responsiveness,
                ]
            }),
            shadow: match shadow {
                ShadowCast::None => (0, 0.0),
                ShadowCast::Blob { radius } => (1, radius),
                ShadowCast::Mesh => (2, 0.0),
                ShadowCast::Auto { blob_radius } => (3, blob_radius),
            },
            blend: match blend {
                Blend::Alpha => 0,
                Blend::Add => 1,
                Blend::Multiply => 2,
            },
            layers: layers.0,
            submesh,
            emissive_strength: emissive_strength.0,
            metal,
            flags: flags.0,
            uv_scroll: uv_scroll.0,
        }
    }

    fn params(&self) -> Result<ModelParams, String> {
        let bad = |what: &str, v: u8| format!("products: no {what} {v}");
        Ok(ModelParams {
            tint: color(self.tint),
            emissive: color(self.emissive),
            shading: match self.shading {
                0 => Shading::Gouraud,
                1 => Shading::Flat,
                2 => Shading::Unlit,
                v => return Err(bad("shading", v)),
            },
            double_sided: self.double_sided,
            anim: None,
            texture: self.texture.map(SpriteId),
            palette: self.palette.map(|p| p.map(color)),
            gloss: self.gloss,
            filter: match self.filter {
                0 => TexFilter::Default,
                1 => TexFilter::Point,
                2 => TexFilter::Bilinear,
                v => return Err(bad("filter", v)),
            },
            detail: self.detail.map(|(sprite, scale_log2)| DetailTexture {
                sprite: SpriteId(sprite),
                scale_log2,
            }),
            water: self.water.map(|w| Water {
                flow_speed: Vec2::new(w[0], w[1]),
                detail_flow: Vec2::new(w[2], w[3]),
                wave_amplitude: w[4],
                wave_frequency: w[5],
                ripple_responsiveness: w[6],
            }),
            shadow: match self.shadow {
                (0, _) => ShadowCast::None,
                (1, radius) => ShadowCast::Blob { radius },
                (2, _) => ShadowCast::Mesh,
                (3, blob_radius) => ShadowCast::Auto { blob_radius },
                (v, _) => return Err(bad("shadow", v)),
            },
            blend: match self.blend {
                0 => Blend::Alpha,
                1 => Blend::Add,
                2 => Blend::Multiply,
                v => return Err(bad("blend", v)),
            },
            layers: LayersId(self.layers),
            submesh: self.submesh,
            emissive_strength: EmissiveStrength(self.emissive_strength),
            metal: self.metal,
            flags: DrawFlags(self.flags),
            uv_scroll: UvScroll(self.uv_scroll),
        })
    }
}

/// A level of an item's LOD: an impostor by name (its descriptor is the
/// item's own, asked again).
#[derive(Serialize, Deserialize)]
enum Draw {
    Model(u32, String),
    Impostor(String),
    Cull,
}

#[derive(Serialize, Deserialize)]
enum SavedEdit {
    Drop,
    NoModel,
    /// Each level: its distance, its reach (`LodItem::reach`), its draw.
    Model {
        model: usize,
        lod: Vec<(f32, f32, Draw)>,
    },
    Mask {
        blob: usize,
    },
    Cull {
        distance: f32,
        reach: f32,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    name: String,
    matrix: [[f32; 4]; 3],
    model: Option<usize>,
    cell: u8,
    material: Option<String>,
    params: Params,
    /// [`trino_core::Surface::pack`].
    surface: Option<Vec<u8>>,
    lod: Vec<(f32, f32, Option<usize>)>,
    blob: Option<usize>,
    alpha_cutoff: Option<u8>,
    root: Option<u32>,
    authored: Option<(f32, String)>,
}

/// A generated model's name and id: what an edit or a node points at.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    name: String,
    id: u32,
    tris: u32,
    from: u32,
    hash: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Blob {
    name: String,
    id: u32,
    format: String,
    groups: Vec<String>,
}

/// The formats a stage's blobs have ([`super::GenBlob::format`]).
const BLOB_FORMATS: [&str; 2] = ["TPNM", "TFOL"];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    key: u64,
    models: Vec<(Model, u8, Vec<String>)>,
    blobs: Vec<Blob>,
    edits: Vec<(u32, SavedEdit)>,
    nodes: Vec<Node>,
    chunks: Vec<([u8; 4], Vec<u8>)>,
    report: Report,
    problems: Vec<(Vec<usize>, String)>,
    #[serde(default)]
    warnings: Vec<(Vec<usize>, String)>,
}

fn surface(bytes: &[u8]) -> Result<trino_core::Surface, String> {
    <&[u8; trino_core::surface_set::SURFACE_SET_BYTES]>::try_from(bytes)
        .map(trino_core::Surface::unpack)
        .map_err(|_| format!("products: a surface of {} bytes", bytes.len()))
}

/// The side file's text. The models' and blobs' bytes are their own files.
pub fn save(p: &Products) -> Result<String, String> {
    // (Refused on the first bake: a reused unit would fail on it forever.)
    if let Some(b) = p.blobs.iter().find(|b| !BLOB_FORMATS.contains(&b.format)) {
        return Err(format!("products: no format `{}`", b.format));
    }
    let saved = Saved {
        key: p.key,
        models: p
            .models
            .iter()
            .map(|m| {
                (
                    Model {
                        name: m.name.clone(),
                        id: m.id.0,
                        tris: m.tris,
                        from: m.from,
                        hash: m.hash,
                    },
                    m.kind as u8,
                    m.groups.clone(),
                )
            })
            .collect(),
        blobs: p
            .blobs
            .iter()
            .map(|b| Blob {
                name: b.name.clone(),
                id: b.id,
                format: b.format.to_string(),
                groups: b.groups.clone(),
            })
            .collect(),
        edits: p
            .edits
            .iter()
            .map(|(item, e)| {
                let e = match e {
                    Edit::Drop => SavedEdit::Drop,
                    Edit::NoModel => SavedEdit::NoModel,
                    Edit::Model { model, lod } => SavedEdit::Model {
                        model: *model,
                        lod: lod
                            .iter()
                            .map(|l| {
                                let draw = match &l.draw {
                                    LodDraw::Model(id, name) => Draw::Model(id.0, name.clone()),
                                    LodDraw::Impostor(name, _) => Draw::Impostor(name.clone()),
                                    LodDraw::Cull => Draw::Cull,
                                };
                                (l.distance, l.reach, draw)
                            })
                            .collect(),
                    },
                    Edit::Mask { blob } => SavedEdit::Mask { blob: *blob },
                    Edit::Cull { distance, reach } => SavedEdit::Cull {
                        distance: *distance,
                        reach: *reach,
                    },
                };
                (*item, e)
            })
            .collect(),
        nodes: p
            .nodes
            .iter()
            .map(|n| Node {
                name: n.name.clone(),
                matrix: n.matrix.m,
                model: n.model,
                cell: n.cell,
                material: n.material.clone(),
                params: Params::of(&n.params),
                surface: n.surface.map(|s| s.pack().to_vec()),
                lod: n.lod.clone(),
                blob: n.blob,
                alpha_cutoff: n.alpha_cutoff,
                root: n.root,
                authored: n.authored.clone(),
            })
            .collect(),
        chunks: p.chunks.iter().map(|(tag, b)| (tag, b.to_vec())).collect(),
        report: p.report.clone(),
        problems: p
            .problems
            .iter()
            .map(|x| (x.owner.clone(), x.message.clone()))
            .collect(),
        warnings: p
            .warnings
            .iter()
            .map(|x| (x.owner.clone(), x.message.clone()))
            .collect(),
    };
    ron::to_string(&saved).map_err(|e| format!("products: {e}"))
}

/// The products of a [`save`]d text, without the models' and blobs' bytes
/// (`tmdl` and `bytes` are empty). `resolved` gives the impostors.
pub fn load(text: &str, resolved: &Resolved) -> Result<Products, String> {
    let saved: Saved = ron::from_str(text).map_err(|e| format!("products: {e}"))?;
    let models = saved
        .models
        .into_iter()
        .map(|(m, kind, groups)| {
            Ok(super::GenModel {
                name: m.name,
                id: trino_core::ModelId(m.id),
                kind: super::Kind::from_index(kind)?,
                tmdl: Vec::new(),
                hash: m.hash,
                groups,
                tris: m.tris,
                from: m.from,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let blobs = saved
        .blobs
        .into_iter()
        .map(|b| {
            let format = BLOB_FORMATS.into_iter().find(|f| *f == b.format);
            let format = format.ok_or_else(|| format!("products: no format `{}`", b.format))?;
            Ok(super::GenBlob {
                name: b.name,
                id: b.id,
                format,
                bytes: Vec::new(),
                groups: b.groups,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut edits = Vec::with_capacity(saved.edits.len());
    for (item, e) in saved.edits {
        let e = match e {
            SavedEdit::Drop => Edit::Drop,
            SavedEdit::NoModel => Edit::NoModel,
            SavedEdit::Model { model, lod } => {
                let own = resolved.items.get(item as usize);
                let mut levels = Vec::with_capacity(lod.len());
                for (distance, reach, draw) in lod {
                    let draw = match draw {
                        Draw::Model(id, name) => LodDraw::Model(trino_core::ModelId(id), name),
                        Draw::Impostor(name) => own
                            .into_iter()
                            .flat_map(|i| &i.lod)
                            .find_map(|l| match &l.draw {
                                LodDraw::Impostor(n, i) if *n == name => {
                                    Some(LodDraw::Impostor(name.clone(), *i))
                                }
                                _ => None,
                            })
                            .ok_or_else(|| format!("products: no impostor `{name}`"))?,
                        Draw::Cull => LodDraw::Cull,
                    };
                    levels.push(LodItem {
                        distance,
                        reach,
                        draw,
                    });
                }
                Edit::Model { model, lod: levels }
            }
            SavedEdit::Mask { blob } => Edit::Mask { blob },
            SavedEdit::Cull { distance, reach } => Edit::Cull { distance, reach },
        };
        edits.push((item, e));
    }
    let nodes = saved
        .nodes
        .into_iter()
        .map(|n| {
            Ok(GenNode {
                name: n.name,
                matrix: Mat34 { m: n.matrix },
                model: n.model,
                cell: n.cell,
                material: n.material,
                params: n.params.params()?,
                surface: n.surface.as_deref().map(surface).transpose()?,
                lod: n.lod,
                blob: n.blob,
                alpha_cutoff: n.alpha_cutoff,
                root: n.root,
                authored: n.authored,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Products {
        key: saved.key,
        models,
        blobs,
        edits,
        nodes,
        chunks: saved.chunks.into_iter().collect(),
        report: saved.report,
        problems: saved
            .problems
            .into_iter()
            .map(|(owner, message)| Problem { owner, message })
            .collect(),
        warnings: saved
            .warnings
            .into_iter()
            .map(|(owner, message)| Problem { owner, message })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_param_comes_back() {
        let p = ModelParams {
            tint: Color::rgba(1, 2, 3, 4),
            emissive: Color::rgba(5, 6, 7, 8),
            shading: Shading::Unlit,
            double_sided: true,
            anim: None,
            texture: Some(SpriteId(9)),
            palette: Some([Color::rgba(10, 11, 12, 13); 4]),
            gloss: 14,
            filter: TexFilter::Bilinear,
            detail: Some(DetailTexture {
                sprite: SpriteId(15),
                scale_log2: 2,
            }),
            water: Some(Water::DEFAULT),
            shadow: ShadowCast::Auto { blob_radius: 0.5 },
            blend: Blend::Multiply,
            layers: LayersId(16),
            submesh: 17,
            emissive_strength: EmissiveStrength(18),
            metal: 19,
            flags: DrawFlags(20),
            uv_scroll: UvScroll([21, -22]),
        };
        let text = ron::to_string(&Params::of(&p)).unwrap();
        assert_eq!(ron::from_str::<Params>(&text).unwrap().params().unwrap(), p);
        let plain = ModelParams::DEFAULT;
        assert_eq!(Params::of(&plain).params().unwrap(), plain);
    }

    /// A level the bake made keeps how far its object reaches (ADR 0132 §3).
    #[test]
    fn the_levels_of_an_edit_come_back() {
        let made = LodItem {
            distance: 12.5,
            reach: 1.25,
            draw: LodDraw::Model(trino_core::ModelId(7), "models/x.lod1".into()),
        };
        let lod = vec![made, LodItem::at(90.0, LodDraw::Cull)];
        let p = Products {
            edits: vec![(3, Edit::Model { model: 0, lod })],
            ..Products::default()
        };
        let text = save(&p).unwrap();
        assert_eq!(load(&text, &Resolved::default()).unwrap(), p);
    }
}
