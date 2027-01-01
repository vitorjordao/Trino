//! The normal, metallic and occlusion maps of a URP Lit material as the
//! `maps` of a `material.ron` (ADR 0121).
//!
//! A normal map goes over as it is (Unity's masters have green up, as the
//! engine's). Unity keeps metalness in the red of one picture, its smoothness
//! in the alpha and occlusion in the green of another: the three become one
//! picture, in glTF's order.

use image::RgbaImage;
use trino_asset_pipeline::texture::make::{Channel, Gray, pack_orm};
use trino_scene::{MapsDef, MaterialDef, ShadingDef};
use trino_unity::json::Value;
use trino_unity::{Document, Resolved};

use super::assets::{Assets, encode_png};
use super::report::Report;

/// The stand-in for the base map of a material that has maps and none.
const WHITE: &str = "maps-white";

/// A picture of the export, read.
struct Read {
    name: String,
    normal: bool,
    png: Vec<u8>,
    img: RgbaImage,
}

impl Assets<'_> {
    /// Gives `def` the maps the URP material `m` has.
    pub(super) fn add_maps(
        &mut self,
        report: &mut Report,
        name: &str,
        doc: &Document,
        m: &Value,
        def: &mut MaterialDef,
    ) {
        let urp = m.at("urp");
        if urp.as_obj().is_none() || def.shading == ShadingDef::Unlit {
            return;
        }
        let scope = format!("material {name}");
        let mut maps = MapsDef::default();
        if let Some(normal) = self.normal_map(report, &scope, doc, urp.at("normal_map")) {
            maps.normal = normal;
            let scale = urp.at("bump_scale").as_f64().unwrap_or(1.0) as f32;
            let (least, most) = MapsDef::SCALE_RANGE;
            maps.normal_scale = scale.clamp(least, most);
            if maps.normal_scale != scale {
                report.warn(
                    "normal_scale",
                    &scope,
                    format!(
                        "the normal map's strength is {scale}: cut to {}",
                        maps.normal_scale
                    ),
                );
            }
        }
        self.packed_map(report, &scope, doc, m, def, &mut maps);
        if maps == MapsDef::default() {
            return;
        }
        if def.texture.is_none() {
            // A model keeps its texture coordinates for a texture's sake.
            if !self.sprites.contains_key(WHITE) {
                let white = RgbaImage::from_pixel(4, 4, image::Rgba([255; 4]));
                match encode_png(&white) {
                    Ok(png) => self.sprites.insert(WHITE.into(), png),
                    Err(e) => return report.error("texture", &scope, e),
                };
            }
            def.texture = Some(format!("sprites/{WHITE}"));
        }
        def.maps = Some(maps);
    }

    fn normal_map(
        &mut self,
        report: &mut Report,
        scope: &str,
        doc: &Document,
        reference: &Value,
    ) -> Option<String> {
        let read = self.read_map(report, scope, doc, reference, "normal map")?;
        let gray = |p: &image::Rgba<u8>| p.0[0] == p.0[1] && p.0[1] == p.0[2];
        if !read.normal || read.img.pixels().all(gray) {
            report.warn(
                "normal_map",
                scope,
                format!(
                    "`{}` is no normal map ({}): left out",
                    read.name,
                    if read.normal {
                        "a gray height, which Unity turns into one: \
                         `cargo xtask texture normal-from-height` does too"
                    } else {
                        "its import type in Unity is another"
                    }
                ),
            );
            return None;
        }
        self.sprite_kinds.insert(read.name.clone(), "normal");
        self.sprites.insert(read.name.clone(), read.png);
        Some(format!("sprites/{}", read.name))
    }

    /// Metalness, smoothness and occlusion in one picture.
    fn packed_map(
        &mut self,
        report: &mut Report,
        scope: &str,
        doc: &Document,
        m: &Value,
        def: &MaterialDef,
        maps: &mut MapsDef,
    ) {
        let urp = m.at("urp");
        let metal = self.read_map(
            report,
            scope,
            doc,
            urp.at("metallic_gloss_map"),
            "metallic map",
        );
        let open = self.read_map(report, scope, doc, urp.at("occlusion_map"), "occlusion map");
        if metal.is_none() && open.is_none() {
            return;
        }
        let share = |v: f64| v.clamp(0.0, 1.0) as f32;
        let strength = share(urp.at("occlusion_strength").as_f64().unwrap_or(1.0));
        // (`_SmoothnessTextureChannel` 1: the base map's alpha.)
        let in_base = m.arr("properties").iter().any(|p| {
            p.str("name") == Some("_SmoothnessTextureChannel")
                && p.at("value").as_f64() == Some(1.0)
        });
        if in_base && metal.is_some() {
            report.warn(
                "smoothness_map",
                scope,
                "the smoothness is in the base map's alpha: the material's own number stands for it",
            );
        }

        let mut parts: Vec<String> = Vec::new();
        parts.extend(metal.as_ref().map(|r| r.name.clone()));
        parts.extend(open.as_ref().map(|r| r.name.clone()));
        if open.is_some() && strength < 1.0 {
            parts.push(format!("s{}", (strength * 100.0).round()));
        }
        if in_base && metal.is_some() {
            parts.push("even".into());
        }
        let name = self.free_name(&format!("{}-orm", parts.join("-")));

        // A picture multiplies the number beside it, as in URP; what there is
        // no picture for is the number alone.
        maps.gloss = f32::from(def.gloss) / 255.0;
        maps.metal = if metal.is_some() {
            1.0
        } else {
            f32::from(def.metal) / 255.0
        };
        maps.orm = format!("sprites/{name}");
        if self.sprites.contains_key(&name) {
            return;
        }
        let side = |f: fn(&RgbaImage) -> u32| {
            let all = [&metal, &open].into_iter().flatten();
            all.map(|r| f(&r.img)).max().unwrap_or(1)
        };
        let (w, h) = (side(RgbaImage::width), side(RgbaImage::height));
        let channel = |r: &Read, c: usize, f: &dyn Fn(f32) -> f32| {
            // (Both sides are powers of two: each texel is repeated whole.)
            let (x, y) = (w / r.img.width(), h / r.img.height());
            let at = |i: u32| r.img.get_pixel(i % w / x, i / w / y).0[c];
            Channel::Map(Gray {
                width: w,
                height: h,
                bits: 8,
                values: (0..w * h).map(|i| f(f32::from(at(i)) / 255.0)).collect(),
            })
        };
        let occlusion = open
            .as_ref()
            .map(|r| channel(r, 1, &|v| 1.0 + (v - 1.0) * strength));
        let roughness = match &metal {
            Some(r) if !in_base => channel(r, 3, &|v| 1.0 - v),
            _ => Channel::Level(0.0),
        };
        let metalness = match &metal {
            Some(r) => channel(r, 0, &|v| v),
            None => Channel::Level(1.0),
        };
        let packed = pack_orm(occlusion, Some(roughness), Some(metalness)).and_then(|(w, h, v)| {
            let img = RgbaImage::from_raw(w, h, v).ok_or("a picture of another size")?;
            encode_png(&img)
        });
        match packed {
            Ok(png) => {
                self.sprite_kinds.insert(name.clone(), "orm");
                self.sprites.insert(name, png);
            }
            Err(e) => {
                report.error("texture", scope, format!("{name}: {e}"));
                maps.orm = String::new();
                (maps.gloss, maps.metal) = (1.0, 1.0);
            }
        }
    }

    /// `name`, or one like it when a texture of the export has that name.
    fn free_name(&self, name: &str) -> String {
        if self.sprite_names.values().any(|n| n == name) {
            format!("{name}-packed")
        } else {
            name.to_string()
        }
    }

    /// The picture a map's reference names. `None` without one, or with one
    /// the engine can't take (said in the report).
    fn read_map(
        &self,
        report: &mut Report,
        scope: &str,
        from: &Document,
        reference: &Value,
        what: &str,
    ) -> Option<Read> {
        let Some(Resolved::Entry {
            section: "textures",
            doc,
            entry,
        }) = self.export.resolve(from, reference)
        else {
            return None;
        };
        let name = self.sprite_name(doc, entry);
        let png = self.read_png(report, scope, &name, entry)?;
        let img = match image::load_from_memory(&png) {
            Ok(img) => img.to_rgba8(),
            Err(e) => {
                report.error("texture", scope, format!("{name}: {e}"));
                return None;
            }
        };
        let (w, h) = img.dimensions();
        if !trino_core::mip::chainable(w, h) {
            report.warn(
                "texture_size",
                scope,
                format!(
                    "the {what} `{name}` is {w}x{h}: a map needs sides that are powers of two, \
                     {} at least: left out",
                    trino_core::mip::MIN_SIDE
                ),
            );
            return None;
        }
        let normal = doc.json.at("texture_import").str("type") == Some("normal_map");
        Some(Read {
            name,
            normal,
            png,
            img,
        })
    }
}
