//! The assets the scenes name: models (one `.glb` master per mesh or per
//! submesh), materials and textures. Each is made once, the first time a
//! scene asks for it, and named by [`super::names`].

use std::collections::{BTreeMap, HashMap};

use trino_scene::{BlendDef, FilterDef, MaterialDef, ShadingDef, WrapDef};
use trino_unity::json::Value;
use trino_unity::{Document, Export, Resolved};

use super::mesh::{self, MeshOut, SubmeshRange, Topology, UvTransform};
use super::names;
use super::report::Report;

/// A model the manifest will declare.
#[derive(Clone, Debug)]
pub struct ModelEntry {
    pub name: String,
    pub glb: Vec<u8>,
    /// `sprites/<name>`: the default texture the bake keeps UVs for.
    pub texture: Option<String>,
    /// `"visual"` or `"auto-hull"`: the model is a collision mesh.
    pub collision: Option<&'static str>,
    /// A model that is only collision: bake its visual for the PC alone.
    pub collision_only: bool,
    pub triangles: u64,
}

/// What a scene needs of a material.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialInfo {
    /// `materials/<name>`.
    pub logical: String,
    /// `sprites/<name>`, when the base map is a texture the importer wrote.
    pub texture: Option<String>,
    pub uv: UvTransform,
}

/// A mesh as the scenes see it.
#[derive(Clone, Debug)]
pub struct MeshHandle {
    pub hash: String,
    pub name: String,
    pub submeshes: Vec<SubmeshRange>,
}

pub struct Assets<'a> {
    export: &'a Export,
    mesh_names: BTreeMap<String, String>,
    material_names: BTreeMap<String, String>,
    sprite_names: BTreeMap<String, String>,
    pub models: BTreeMap<String, ModelEntry>,
    model_keys: HashMap<String, Option<String>>,
    /// `name -> RON text`.
    pub materials: BTreeMap<String, String>,
    material_memo: HashMap<String, Option<MaterialInfo>>,
    /// `name -> PNG bytes`.
    pub sprites: BTreeMap<String, Vec<u8>>,
    sprite_memo: HashMap<String, Option<String>>,
}

fn key_of(doc: &Document, entry: &Value) -> String {
    format!("{}#{}", doc.guid, entry.str("file_id").unwrap_or("0"))
}

impl<'a> Assets<'a> {
    /// Reads the export's names: every mesh, material and texture, so the
    /// names do not depend on which scene asks first.
    pub fn new(export: &'a Export) -> Self {
        let mut meshes = Vec::new();
        let mut materials = Vec::new();
        let mut sprites = Vec::new();
        for doc in &export.documents {
            for m in doc.json.arr("meshes") {
                if let Some(hash) = m.str("data") {
                    meshes.push((
                        hash.to_string(),
                        m.str("name").unwrap_or("mesh").to_string(),
                    ));
                }
            }
            for m in doc.json.arr("materials") {
                materials.push((
                    key_of(doc, m),
                    m.str("name").unwrap_or("material").to_string(),
                ));
            }
            for t in doc.json.arr("textures") {
                let stem = doc
                    .path
                    .rsplit('/')
                    .next()
                    .and_then(|f| f.rsplit_once('.').map(|(s, _)| s))
                    .unwrap_or("texture");
                sprites.push((key_of(doc, t), stem.to_string()));
            }
        }
        // A mesh hash seen under several names takes the first (sorted).
        meshes.sort();
        meshes.dedup_by(|a, b| a.0 == b.0);
        Assets {
            export,
            mesh_names: names::assign(&meshes),
            material_names: names::assign(&materials),
            sprite_names: names::assign(&sprites),
            models: BTreeMap::new(),
            model_keys: HashMap::new(),
            materials: BTreeMap::new(),
            material_memo: HashMap::new(),
            sprites: BTreeMap::new(),
            sprite_memo: HashMap::new(),
        }
    }

    /// The mesh an `mesh_filter`/`mesh_collider` names, with its bytes' hash.
    pub fn mesh(&self, from: &Document, reference: &Value) -> Option<MeshHandle> {
        let Some(Resolved::Entry {
            section: "meshes",
            entry,
            ..
        }) = self.export.resolve(from, reference)
        else {
            return None;
        };
        let hash = entry.str("data")?.to_string();
        let submeshes: Vec<SubmeshRange> = entry
            .arr("submeshes")
            .iter()
            .map(|s| {
                let topology = Topology::of(s.str("topology").unwrap_or("triangles"));
                let count = s.at("index_count").as_u64().unwrap_or(0) as usize;
                SubmeshRange {
                    index_start: s.at("index_start").as_u64().unwrap_or(0) as usize,
                    index_count: count,
                    topology,
                }
            })
            .collect();
        Some(MeshHandle {
            name: self
                .mesh_names
                .get(&hash)
                .cloned()
                .unwrap_or_else(|| "mesh".into()),
            hash,
            submeshes,
        })
    }

    /// The model for one submesh (`Some(i)`) or the whole mesh (`None`),
    /// drawn with `material`. `None` when the mesh cannot be written (it is
    /// in the report).
    pub fn visual_model(
        &mut self,
        report: &mut Report,
        scope: &str,
        mesh: &MeshHandle,
        submesh: Option<usize>,
        material: Option<&MaterialInfo>,
    ) -> Option<String> {
        let (texture, uv) = match material {
            Some(m) => (m.texture.clone(), m.uv),
            None => (None, UvTransform::NONE),
        };
        let mut name = match submesh {
            Some(i) if mesh.submeshes.len() > 1 => format!("{}-{i}", mesh.name),
            _ => mesh.name.clone(),
        };
        if let Some(t) = &texture {
            name = format!("{name}-{}", t.strip_prefix("sprites/").unwrap_or(t));
        }
        if !uv.is_none() {
            name = format!(
                "{name}-uv{}",
                names::short_hash(&format!("{:?}{:?}", uv.scale, uv.offset))
            );
        }
        let key = format!("{}|{submesh:?}|{name}", mesh.hash);
        if let Some(done) = self.model_keys.get(&key) {
            return done.clone();
        }
        let ranges: Vec<SubmeshRange> = match submesh {
            Some(i) => mesh.submeshes.get(i).copied().into_iter().collect(),
            None => mesh.submeshes.clone(),
        };
        let made = self
            .write_model(report, scope, mesh, &ranges, uv)
            .map(|out| {
                let entry = ModelEntry {
                    glb: mesh::write_glb(&name, &out),
                    name: name.clone(),
                    texture: texture.clone(),
                    collision: None,
                    collision_only: false,
                    triangles: out.triangles(),
                };
                self.models.insert(name.clone(), entry);
                format!("models/{name}")
            });
        self.model_keys.insert(key, made.clone());
        made
    }

    /// The collision mesh of a `mesh_collider`: the whole mesh, `collision =
    /// "visual"`, or its hull when the collider is convex.
    pub fn collision_model(
        &mut self,
        report: &mut Report,
        scope: &str,
        mesh: &MeshHandle,
        convex: bool,
    ) -> Option<String> {
        let (suffix, kind) = if convex {
            ("hull", "auto-hull")
        } else {
            ("col", "visual")
        };
        let name = format!("{}-{suffix}", mesh.name);
        let key = format!("{}|col|{name}", mesh.hash);
        if let Some(done) = self.model_keys.get(&key) {
            return done.clone();
        }
        let made = self
            .write_model(report, scope, mesh, &mesh.submeshes, UvTransform::NONE)
            .map(|out| {
                // A hull needs volume: a flat mesh is used as it is.
                let flat = out
                    .bounds()
                    .is_none_or(|(a, b)| (0..3).any(|k| (b[k] - a[k]).abs() < 1e-6));
                let entry = ModelEntry {
                    glb: mesh::write_glb(&name, &out),
                    name: name.clone(),
                    texture: None,
                    collision: Some(if flat { "visual" } else { kind }),
                    collision_only: true,
                    triangles: out.triangles(),
                };
                self.models.insert(name.clone(), entry);
                format!("models/{name}")
            });
        self.model_keys.insert(key, made.clone());
        made
    }

    /// The collision mesh of a box the engine cannot hold as a box.
    pub fn box_collision_model(&mut self, center: [f32; 3], size: [f32; 3]) -> String {
        let name = format!("box-{}", names::short_hash(&format!("{center:?}{size:?}")));
        if !self.models.contains_key(&name) {
            let m = mesh::box_mesh(center, size);
            self.models.insert(
                name.clone(),
                ModelEntry {
                    glb: mesh::write_glb(&name, &m),
                    name: name.clone(),
                    texture: None,
                    collision: Some("visual"),
                    collision_only: true,
                    triangles: m.triangles(),
                },
            );
        }
        format!("models/{name}")
    }

    fn write_model(
        &self,
        report: &mut Report,
        scope: &str,
        mesh: &MeshHandle,
        ranges: &[SubmeshRange],
        uv: UvTransform,
    ) -> Option<MeshOut> {
        let bytes = match self.export.read_bin(&mesh.hash) {
            Ok(b) => b,
            Err(e) => {
                report.error("unreadable_mesh", scope, format!("{}: {e}", mesh.name));
                return None;
            }
        };
        match mesh::extract(&bytes, ranges, uv) {
            Ok(out) if out.triangles() > 0 => Some(out),
            Ok(_) => {
                report.warn(
                    "empty_mesh",
                    scope,
                    format!(
                        "mesh `{}` has no triangles (lines or points): left out",
                        mesh.name
                    ),
                );
                None
            }
            Err(e) => {
                report.error(
                    "mesh_too_big",
                    scope,
                    format!(
                        "mesh `{}`: {e}: split it in Unity or decimate it",
                        mesh.name
                    ),
                );
                None
            }
        }
    }

    /// A material of the export as a `material.ron`.
    pub fn material(
        &mut self,
        report: &mut Report,
        _scope: &str,
        from: &Document,
        reference: &Value,
    ) -> Option<MaterialInfo> {
        let Some(Resolved::Entry {
            section: "materials",
            doc,
            entry,
        }) = self.export.resolve(from, reference)
        else {
            return None;
        };
        let key = key_of(doc, entry);
        if let Some(done) = self.material_memo.get(&key) {
            return done.clone();
        }
        let name = self
            .material_names
            .get(&key)
            .cloned()
            .unwrap_or_else(|| "material".into());
        let (def, texture_ref, uv) = self.material_def(report, &name, from, doc, entry);
        let texture = texture_ref.and_then(|t| self.sprite(report, &name, doc, &t));
        let mut def = def;
        def.texture = texture.clone();
        // Point filtering comes from the texture's import settings.
        let info = MaterialInfo {
            logical: format!("materials/{name}"),
            texture,
            uv,
        };
        self.materials.insert(name, def.to_ron() + "\n");
        self.material_memo.insert(key, Some(info.clone()));
        Some(info)
    }

    /// The `MaterialDef` of an export material, its base map's reference and
    /// its tiling.
    fn material_def(
        &self,
        report: &mut Report,
        name: &str,
        _from: &Document,
        doc: &Document,
        m: &Value,
    ) -> (MaterialDef, Option<Value>, UvTransform) {
        let scope = format!("material {name}");
        let mut def = MaterialDef::default();
        let shader = m.at("shader").str("name").unwrap_or("").to_string();
        let to_byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let color = |v: &Value| -> Option<[f64; 4]> {
            let f = v.floats()?;
            (f.len() == 4).then(|| [f[0], f[1], f[2], f[3]])
        };
        let urp = m.at("urp");
        if urp.as_obj().is_some() {
            if let Some(c) = color(urp.at("base_color")) {
                def.tint = [to_byte(c[0]), to_byte(c[1]), to_byte(c[2]), to_byte(c[3])];
            }
            if shader.ends_with("Unlit") || shader.contains("Unlit") {
                def.shading = ShadingDef::Unlit;
            }
            def.double_sided = urp.at("double_sided").as_bool().unwrap_or(false);
            if urp.at("emission").as_bool() == Some(true)
                && let Some(c) = color(urp.at("emission_color"))
            {
                let linear = self.export.project.str("color_space") == Some("linear");
                let (emissive, strength) = hdr_emission([c[0], c[1], c[2]], linear);
                def.emissive = [emissive.r, emissive.g, emissive.b];
                def.emissive_strength = strength.get();
                if strength == trino_core::EmissiveStrength::MAX {
                    report.info(
                        "hdr_emission",
                        &scope,
                        format!(
                            "the emission is past the strongest the engine has; it is cut to {}",
                            strength.get()
                        ),
                    );
                }
            }
            if def.shading != ShadingDef::Unlit
                && let Some(s) = urp.at("smoothness").as_f64()
            {
                def.gloss = to_byte(s);
            }
            if def.shading != ShadingDef::Unlit
                && let Some(m) = urp.at("metallic").as_f64()
            {
                def.metal = to_byte(m);
            }
            if urp.str("surface") == Some("transparent") {
                match urp.str("blend") {
                    Some("additive") => def.blend = BlendDef::Add,
                    Some("multiply") => report.warn(
                        "blend_mode",
                        &scope,
                        "material files have no multiply blend: drawn with alpha blending (in code, `Blend::Multiply`)",
                    ),
                    _ => {}
                }
            } else if m.at("state").at("alpha_clip").as_bool() == Some(true) {
                report.warn(
                    "alpha_clip",
                    &scope,
                    "material files have no alpha cutoff: a mask is cut at one half (in code, `Renderer::set_alpha_cutoff`)",
                );
            }
            for (field, what) in [
                ("normal_map", "normal map"),
                ("metallic_gloss_map", "metallic map"),
                ("occlusion_map", "occlusion map"),
            ] {
                if !urp.at(field).is_null() {
                    report.info(
                        "unused_map",
                        &scope,
                        format!("the {what} is not used (the engine lights per vertex)"),
                    );
                }
            }
            let base = urp.at("base_map");
            let uv = UvTransform {
                scale: pair(base.at("scale"), [1.0, 1.0]),
                offset: pair(base.at("offset"), [0.0, 0.0]),
            };
            let tex = base.get("texture").filter(|t| !t.is_null()).cloned();
            // The filter of the texture's own import settings.
            if let Some(t) = &tex
                && let Some(Resolved::Entry { doc: tdoc, .. }) = self.export.resolve(doc, t)
                && tdoc.json.at("texture_import").str("filter") == Some("point")
            {
                def.filter = FilterDef::Point;
            }
            def.wrap = self.wrap(doc, tex.as_ref());
            (def, tex, uv)
        } else {
            // Another shader: a placeholder with the properties it can find.
            let mut texture = None;
            let mut listed = Vec::new();
            for p in m.arr("properties") {
                let pname = p.str("name").unwrap_or("");
                let flags: Vec<&str> = p.arr("flags").iter().filter_map(Value::as_str).collect();
                listed.push(pname.to_string());
                if p.str("type") == Some("color")
                    && flags.contains(&"main_color")
                    && let Some(c) = color(p.at("value"))
                {
                    def.tint = [to_byte(c[0]), to_byte(c[1]), to_byte(c[2]), to_byte(c[3])];
                }
                if p.str("type") == Some("texture")
                    && flags.contains(&"main_texture")
                    && let Some(t) = p.get("texture").filter(|t| !t.is_null())
                {
                    texture = Some(t.clone());
                }
            }
            report.warn(
                "unknown_shader",
                &scope,
                format!(
                    "shader `{shader}` has no equivalent: a placeholder material \
                     (properties: {})",
                    listed.join(", ")
                ),
            );
            def.wrap = self.wrap(doc, texture.as_ref());
            (def, texture, UvTransform::NONE)
        }
    }

    /// How a material's texture repeats, by its import settings: clamped only
    /// when it is so both ways (the engine has one mode for the two axes).
    fn wrap(&self, doc: &Document, texture: Option<&Value>) -> WrapDef {
        let Some(Resolved::Entry { doc: tdoc, .. }) =
            texture.and_then(|t| self.export.resolve(doc, t))
        else {
            return WrapDef::Repeat;
        };
        let import = tdoc.json.at("texture_import");
        if ["wrap_u", "wrap_v"].map(|k| import.str(k)) == [Some("clamp"); 2] {
            WrapDef::Clamp
        } else {
            WrapDef::Repeat
        }
    }

    /// A texture as a sprite: the PNG, or a JPEG or TGA decoded to one.
    pub fn sprite(
        &mut self,
        report: &mut Report,
        scope: &str,
        from: &Document,
        reference: &Value,
    ) -> Option<String> {
        let Some(Resolved::Entry {
            section: "textures",
            doc,
            entry,
        }) = self.export.resolve(from, reference)
        else {
            return None;
        };
        let key = key_of(doc, entry);
        if let Some(done) = self.sprite_memo.get(&key) {
            return done.clone();
        }
        let name = self
            .sprite_names
            .get(&key)
            .cloned()
            .unwrap_or_else(|| "texture".into());
        let made = self.read_png(report, scope, &name, entry).map(|png| {
            self.sprites.insert(name.clone(), png);
            format!("sprites/{name}")
        });
        self.sprite_memo.insert(key, made.clone());
        made
    }

    fn read_png(
        &self,
        report: &mut Report,
        scope: &str,
        name: &str,
        entry: &Value,
    ) -> Option<Vec<u8>> {
        let Some(file) = entry.str("image") else {
            report.warn(
                "texture",
                scope,
                format!(
                    "texture `{name}` has no image in the export (a cubemap, an array): left out"
                ),
            );
            return None;
        };
        let path = self.export.dir.join(file);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                report.error("texture", scope, format!("{}: {e}", path.display()));
                return None;
            }
        };
        let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let (w, h) = (
            entry.at("source_width").as_u64().unwrap_or(0),
            entry.at("source_height").as_u64().unwrap_or(0),
        );
        if w > 0 && h > 0 && (!w.is_power_of_two() || !h.is_power_of_two()) {
            report.info(
                "texture_size",
                scope,
                format!(
                    "texture `{name}` is {w}x{h}: not a power of two (the consoles and mipmaps need one)"
                ),
            );
        }
        match ext.as_str() {
            "png" => Some(bytes),
            "jpg" | "jpeg" | "tga" => {
                let format = if ext == "tga" {
                    image::ImageFormat::Tga
                } else {
                    image::ImageFormat::Jpeg
                };
                match image::load_from_memory_with_format(&bytes, format) {
                    Ok(img) => encode_png(&img.to_rgba8())
                        .map_err(|e| report.error("texture", scope, format!("{name}: {e}")))
                        .ok(),
                    Err(e) => {
                        report.error("texture", scope, format!("{name}: {e}"));
                        None
                    }
                }
            }
            other => {
                report.warn(
                    "texture",
                    scope,
                    format!("texture `{name}` is .{other}: no decoder (PNG, JPEG and TGA only): left out"),
                );
                None
            }
        }
    }
}

/// An emission color as the engine's emissive and its strength. The export
/// keeps the color as authored; in a linear project an HDR color is linear
/// light, and the engine's colors are display encoded
/// (`docs/unity/IMPORT.md`), so it is encoded first. A gamma project's is
/// encoded already.
fn hdr_emission(c: [f64; 3], linear: bool) -> (trino_core::Color, trino_core::EmissiveStrength) {
    trino_core::EmissiveStrength::split(c.map(|v| {
        let v = v.max(0.0) as f32;
        if linear {
            trino_core::post::encode(v)
        } else {
            v
        }
    }))
}

fn pair(v: &Value, default: [f32; 2]) -> [f32; 2] {
    match v.floats() {
        Some(f) if f.len() == 2 => [f[0] as f32, f[1] as f32],
        _ => default,
    }
}

fn encode_png(img: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(img.as_raw())
            .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::{Color, EmissiveStrength, post, surface};

    #[test]
    fn an_hdr_emission_keeps_its_light_past_white() {
        // A linear project's (4, 1, 0.25): linear light, 1 = white.
        let (c, s) = hdr_emission([4.0, 1.0, 0.25], true);
        for (got, want) in surface::glow(c, s).into_iter().zip([4.0, 1.0, 0.25]) {
            let light = post::decode(got);
            assert!((light - want).abs() < 0.03 * want, "{light} for {want}");
        }
        // A gamma project's is display encoded already.
        assert_eq!(
            hdr_emission([2.0, 1.0, 0.0], false),
            (Color::rgb(255, 128, 0), EmissiveStrength::new(2.0))
        );
        // White is white either way, at the plain strength; negatives are 0.
        for linear in [true, false] {
            assert_eq!(
                hdr_emission([1.0, -1.0, 0.0], linear),
                (Color::rgb(255, 0, 0), EmissiveStrength::ONE)
            );
        }
        assert_eq!(hdr_emission([5000.0; 3], true).1, EmissiveStrength::MAX);
    }
}
