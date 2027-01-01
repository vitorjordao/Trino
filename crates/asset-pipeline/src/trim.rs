//! The checks of trim sheets against their layouts (issue #369, ADR 0125):
//! what `cargo xtask trim check|template` and `model inspect` report. The
//! format and its arithmetic are `trino_scene::trim`; this reads the images,
//! the manifest and the models.

use std::collections::BTreeMap;
use std::path::Path;

use trino_core::mip;
use trino_scene::trim::{
    FaceIssue, FaceProblem, StripUse, TRIM_ALIGN, TrimLayout, TrimMap, TrimTriangle, check_faces,
    level_distance, load_layouts,
};
use trino_scene::{Entity, Library, Scene, resolve_for};

use crate::manifest::{Manifest, Platform};
use crate::model::ModelOptions;

/// The picture a distance is predicted on.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Lines of the picture; `None`: the platform's usual.
    pub lines: Option<u32>,
    /// Vertical field of view, degrees (the scene camera's default).
    pub fov_y_deg: f64,
}

impl Default for View {
    fn default() -> View {
        View {
            lines: None,
            fov_y_deg: 60.0,
        }
    }
}

impl View {
    pub fn lines_of(&self, platform: Platform) -> u32 {
        self.lines.unwrap_or(match platform {
            Platform::Pc | Platform::Web => 1080,
            Platform::N64 | Platform::N3ds => 240,
        })
    }
}

/// The fewest texels a strip may have on a console's sheet: one block of a
/// compressed format, and less cannot hold a border and a middle.
pub const MIN_STRIP_TEXELS: f64 = 4.0;

#[derive(Clone, Debug)]
pub struct StripReport {
    pub name: String,
    pub y: u32,
    pub h: u32,
    pub pad: u32,
    pub bevel: bool,
    /// Rows of the platform's sheet the strip takes, and the ones faces use.
    pub texels: f64,
    pub used_texels: f64,
    /// Why the strip does not survive on this platform; `None`: it does.
    pub lost: Option<String>,
    /// The first mip level at which it reads a neighbour.
    pub bleed_level: Option<u32>,
    /// From this distance trilinear filtering starts to mix that level in
    /// (0: from the start), and here it is all that level.
    pub bleed_from_m: Option<f64>,
    pub bleed_full_m: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct SheetReport {
    pub sheet: String,
    pub width: u32,
    pub height: u32,
    /// Mip levels the platform samples (1: none).
    pub levels: u32,
    /// The platform's texture format and bytes (consoles only).
    pub format: Option<(String, u64)>,
    pub strips: Vec<StripReport>,
}

#[derive(Clone, Debug)]
pub struct LayoutReport {
    pub name: String,
    pub size: (u32, u32),
    pub density: f32,
    pub maps: Vec<&'static str>,
    pub sheets: Vec<SheetReport>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub layouts: Vec<LayoutReport>,
    /// The models that draw a sheet, by name: by the manifest's `texture`,
    /// or by a material of a scene or a prefab.
    pub models: Vec<(String, ModelTrim)>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Check every layout of the project at `root` as `platform` bakes its
/// sheets.
pub fn check(root: &Path, platform: Platform, view: View) -> Report {
    let mut report = Report::default();
    let (layouts, errors) = load_layouts(root);
    report.errors = errors;
    if layouts.is_empty() {
        return report;
    }
    let assets = root.join("assets");
    let manifest = match Manifest::load(&assets.join("manifest.toml")) {
        Ok(m) => m,
        Err(e) => {
            report.errors.push(e);
            return report;
        }
    };
    // The models the manifest draws with a sheet, so a strip moved after
    // they were mapped is seen here.
    let sheet = |t: &String| layouts.iter().any(|(_, l)| l.sheet_of(t).is_some());
    for (name, decl) in &manifest.models {
        let opts = decl.options();
        // (Loading a model costs: only those that draw a sheet.)
        if !opts.texture.iter().chain(opts.textures.values()).any(sheet) {
            continue;
        }
        let found = crate::resolve_source(&assets, platform, &decl.file)
            .and_then(|path| check_model(&path, &opts, &layouts, None));
        match found {
            Ok(found) => {
                for model in found {
                    let (errors, warnings) = model.messages();
                    let of = |m: String| format!("models/{name}: {m}");
                    report.errors.extend(errors.into_iter().map(of));
                    report.warnings.extend(warnings.into_iter().map(of));
                    report.models.push((name.clone(), model));
                }
            }
            // (The bake is the judge of a model that does not load.)
            Err(e) => report
                .warnings
                .push(format!("models/{name}: strips not checked: {e}")),
        }
    }
    // The models a material puts on a sheet, which the manifest does not say.
    let worn = worn_sheets(root, &layouts, platform, &mut report.warnings);
    for ((model, slot, layout), (material, sheet)) in worn {
        let name = model.trim_start_matches("models/");
        // (A model that is not there is `scene check`'s to say.)
        let Some(decl) = manifest.models.get(name) else {
            continue;
        };
        let found = crate::resolve_source(&assets, platform, &decl.file).and_then(|path| {
            check_submeshes(&path, &decl.options(), &layouts, Some(&layout), slot)
        });
        let found = match found {
            Ok(found) => found,
            Err(e) => {
                report.warnings.push(format!(
                    "models/{name} ({material}): strips not checked: {e}"
                ));
                continue;
            }
        };
        for mut m in found {
            let said = || {
                let same = |(n, p): &&(String, ModelTrim)| n == name && p.layout == m.layout;
                report.models.iter().filter(same)
            };
            // What the manifest's texture, or another material, has said.
            let checked = said().next().is_some();
            let told: Vec<_> = said().flat_map(|(_, p)| p.issues.clone()).collect();
            m.issues.retain(|i| !told.contains(i));
            if checked && m.issues.is_empty() {
                continue;
            }
            m.sheet = sheet.clone();
            let (errors, warnings) = m.messages();
            let of = |t: String| format!("models/{name} ({material}): {t}");
            report.errors.extend(errors.into_iter().map(of));
            report.warnings.extend(warnings.into_iter().map(of));
            report.models.push((name.to_string(), m));
        }
    }
    for (name, layout) in layouts {
        let mut sheets = Vec::new();
        for sheet in &layout.sheets {
            match check_sheet(&assets, &manifest, &name, &layout, sheet, platform, view) {
                Ok((s, errors, warnings)) => {
                    sheets.push(s);
                    report.errors.extend(errors);
                    report.warnings.extend(warnings);
                }
                Err(e) => report.errors.push(format!("trim `{name}`: {e}")),
            }
        }
        report.layouts.push(LayoutReport {
            name,
            size: layout.size,
            density: layout.density,
            maps: layout.maps.iter().map(|m| m.name()).collect(),
            sheets,
        });
    }
    report
}

/// (model, submesh or all, layout) to (material, sheet).
type Worn = BTreeMap<(String, Option<usize>, String), (String, String)>;

/// The sheets the project's scenes and prefabs put on models through
/// materials: every prefab as it is written, every scene as `platform` draws
/// it (overrides and variants).
fn worn_sheets(
    root: &Path,
    layouts: &[(String, TrimLayout)],
    platform: Platform,
    warnings: &mut Vec<String>,
) -> Worn {
    let lib = Library::load(root);
    let unread = |e: &String| e.contains(".material.ron") || e.contains(".prefab.ron");
    warnings.extend(
        lib.errors
            .iter()
            .filter(|e| unread(e))
            .map(|e| format!("trim: models of this file not checked: {e}")),
    );
    let mut worn = Worn::new();
    let mut wear = |model: &str, slot: Option<usize>, material: &str| {
        let sheet = lib.materials.get(material);
        let Some(sheet) = sheet.and_then(|m| m.texture.as_deref()) else {
            return;
        };
        let Some((layout, _)) = layouts.iter().find(|l| l.1.sheet_of(sheet).is_some()) else {
            return;
        };
        worn.entry((model.to_string(), slot, layout.clone()))
            .or_insert_with(|| (material.to_string(), sheet.to_string()));
    };
    let mut written = |e: &Entity| {
        let Some(m) = &e.model else { return };
        if let Some(material) = &m.material {
            wear(&m.path, None, material);
        }
        for (i, material) in m.materials.iter().enumerate() {
            wear(&m.path, Some(i), material);
        }
    };
    let mut parts: Vec<&Entity> = lib.prefabs.values().map(|p| &p.root).collect();
    while let Some(e) = parts.pop() {
        written(e);
        parts.extend(&e.children);
    }
    let mut drawn = Vec::new();
    for path in crate::scene_check::scene_files(root) {
        match Scene::load(&path) {
            Ok(scene) => {
                scene.walk(|_, e| written(e));
                drawn.extend(resolve_for(&scene, &lib, 0.0, platform.into()).items);
            }
            Err(e) => warnings.push(format!("trim: models of this scene not checked: {e}")),
        }
    }
    for item in drawn {
        if let (Some((_, model)), Some(material)) = (&item.model, &item.material) {
            wear(model, None, material);
        }
    }
    worn
}

struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn sprite_image(
    assets: &Path,
    manifest: &Manifest,
    logical: &str,
    platform: Platform,
) -> Result<Image, String> {
    let name = logical.trim_start_matches("sprites/");
    let decl = manifest
        .sprites
        .get(name)
        .ok_or_else(|| format!("`{logical}` is not a [sprites.{name}] of assets/manifest.toml"))?;
    let source = crate::resolve_source(assets, platform, &decl.file)?;
    let (width, height, rgba) = crate::decode_png(&source)?;
    Ok(Image {
        width,
        height,
        rgba,
    })
}

/// The scale of `image` against the layout, when the platform may have it:
/// 1 on the PC and the Web, a power-of-two fraction elsewhere.
fn sheet_scale(layout: &TrimLayout, image: &Image, platform: Platform) -> Result<f64, String> {
    let (w, h) = layout.size;
    if (image.width, image.height) == (w, h) {
        return Ok(1.0);
    }
    let want = format!("the layout's size is {w}x{h}");
    if platform == Platform::Pc {
        return Err(want);
    }
    for k in 1..=8 {
        let d = 1u32 << k;
        if w.is_multiple_of(d)
            && h.is_multiple_of(d)
            && (image.width, image.height) == (w / d, h / d)
        {
            return Ok(1.0 / f64::from(d));
        }
    }
    Err(format!(
        "{want}; a smaller sheet is it halved a whole number of times"
    ))
}

type SheetResult = Result<(SheetReport, Vec<String>, Vec<String>), String>;

fn check_sheet(
    assets: &Path,
    manifest: &Manifest,
    layout_name: &str,
    layout: &TrimLayout,
    sheet: &trino_scene::trim::Sheet,
    platform: Platform,
    view: View,
) -> SheetResult {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let console = matches!(platform, Platform::N64 | Platform::N3ds);
    let color = sprite_image(assets, manifest, &sheet.color, platform)?;
    let scale = sheet_scale(layout, &color, platform).map_err(|e| {
        format!(
            "sheet `{}` is {}x{} on {}: {e}",
            sheet.color,
            color.width,
            color.height,
            platform.key()
        )
    })?;
    let name = |map: Option<TrimMap>| match map {
        None => sheet.color.clone(),
        Some(m) => sheet.map(m).unwrap_or_default().to_string(),
    };
    let mut images = vec![(None, color)];
    // The consoles draw the color alone, so their other maps are not looked
    // for.
    for &kind in layout.maps.iter().filter(|_| !console) {
        let logical = name(Some(kind));
        // An ordinary sprite is a color: no material can draw it as a map.
        let decl = manifest.sprites.get(logical.trim_start_matches("sprites/"));
        if decl.is_some_and(|d| d.tex_kind().name() != kind.name()) {
            errors.push(format!(
                "trim `{layout_name}`: `{logical}` is the layout's {0} map: add `kind = \"{0}\"` \
                 to its sprite",
                kind.name()
            ));
        }
        match sprite_image(assets, manifest, &logical, platform) {
            Ok(image) => {
                let (w, h) = (images[0].1.width, images[0].1.height);
                if (image.width, image.height) == (w, h) {
                    images.push((Some(kind), image));
                } else {
                    errors.push(format!(
                        "trim `{layout_name}`: the {} map `{logical}` is {}x{}, its color is {w}x{h}",
                        kind.name(),
                        image.width,
                        image.height
                    ));
                }
            }
            Err(e) => errors.push(format!(
                "trim `{layout_name}`: sheet `{}`, {} map: {e}",
                sheet.color,
                kind.name()
            )),
        }
    }
    for (map, image) in &images {
        for strip in &layout.strips {
            if let Some((seam, usual)) = seam(image, strip, scale) {
                errors.push(format!(
                    "trim `{layout_name}`: `{}` does not tile sideways on strip `{}`: its left \
                     and right edges differ by {seam:.1} of 255, neighbour columns by at most \
                     {usual:.1}",
                    name(*map),
                    strip.name
                ));
            }
        }
    }

    let (width, height) = (images[0].1.width, images[0].1.height);
    let decl = manifest
        .sprites
        .get(sheet.color.trim_start_matches("sprites/"));
    let mips = !console && decl.is_some_and(|d| d.chain().is_some());
    let levels = if mips { mip::levels(width, height) } else { 1 };
    if console && (!width.is_power_of_two() || !height.is_power_of_two()) {
        errors.push(format!(
            "trim `{layout_name}`: `{}` is {width}x{height} on {}: a strip repeats sideways only \
             with sides that are powers of two",
            sheet.color,
            platform.key()
        ));
    }
    if !console && !mips {
        warnings.push(format!(
            "trim `{layout_name}`: `{}` has no mipmaps (`mipmaps = true` on the sprite): it \
             shimmers far away",
            sheet.color
        ));
    }

    let mut format = None;
    if console {
        let r = crate::texture::inspect(assets, &sheet.color, &[platform])?;
        if let Some(r) = r.first() {
            format = Some((r.format.to_string(), r.bytes));
            if r.memory_budget.is_some_and(|b| r.memory_bytes > b) {
                errors.push(format!(
                    "trim `{layout_name}`: `{}` takes {} bytes of {} as {}, which holds {}",
                    sheet.color,
                    r.memory_bytes,
                    r.memory,
                    r.format,
                    r.memory_budget.unwrap_or(0)
                ));
            }
        }
    }

    let lines = view.lines_of(platform);
    let density = f64::from(layout.density) * scale;
    // A block format keeps 4x4 texels together: a smaller sheet must start
    // its strips on one too.
    let blocks = match &format {
        Some((f, _)) => f.starts_with("ETC") || f.starts_with("BC"),
        // The Web's KTX2 is 4x4 blocks too.
        None if platform == Platform::Web && scale < 1.0 => {
            crate::texture::inspect(assets, &sheet.color, &[platform])?
                .first()
                .is_some_and(|r| r.format.to_string().starts_with("KTX2"))
        }
        None => false,
    };
    let strips = layout
        .strips
        .iter()
        .map(|s| {
            let texels = f64::from(s.h) * scale;
            let used_texels = f64::from(s.h.saturating_sub(2 * s.pad)) * scale;
            let whole = |v: u32| (f64::from(v) * scale).fract() == 0.0;
            let lost = if scale >= 1.0 {
                None
            } else if !whole(s.y) || !whole(s.h) {
                Some("its border falls inside a texel".to_string())
            } else if texels < MIN_STRIP_TEXELS {
                Some(format!("{texels} texels, fewer than {MIN_STRIP_TEXELS}"))
            } else if used_texels < 1.0 {
                Some("no texel left between the paddings".to_string())
            } else {
                None
            };
            let bleed_level = layout.bleed_level(s, scale, levels);
            let on_block = |v: u32| (f64::from(v) * scale) % f64::from(TRIM_ALIGN) == 0.0;
            if lost.is_none() && blocks && scale < 1.0 && !(on_block(s.y) && on_block(s.h)) {
                warnings.push(format!(
                    "trim `{layout_name}`: strip `{}` shares a 4x4 block with its neighbour on \
                     {} (`{}`): y and h are multiples of {TRIM_ALIGN} on the smaller sheet too",
                    s.name,
                    platform.key(),
                    sheet.color
                ));
            }
            if let Some(why) = &lost {
                warnings.push(format!(
                    "trim `{layout_name}`: strip `{}` does not survive on {} (`{}`): {why}",
                    s.name,
                    platform.key(),
                    sheet.color
                ));
            } else if bleed_level == Some(0) {
                warnings.push(format!(
                    "trim `{layout_name}`: strip `{}` bleeds at full size on {} (`{}`): its {} \
                     rows of padding are under half a texel",
                    s.name,
                    platform.key(),
                    sheet.color,
                    s.pad
                ));
            }
            let at = |level: u32| level_distance(level, density, lines, view.fov_y_deg);
            StripReport {
                name: s.name.clone(),
                y: s.y,
                h: s.h,
                pad: s.pad,
                bevel: s.usage == StripUse::Bevel,
                texels,
                used_texels,
                lost,
                bleed_level,
                bleed_from_m: bleed_level.map(|l| if l == 0 { 0.0 } else { at(l - 1) }),
                bleed_full_m: bleed_level.map(at),
            }
        })
        .collect();
    Ok((
        SheetReport {
            sheet: sheet.color.clone(),
            width,
            height,
            levels,
            format,
            strips,
        },
        errors,
        warnings,
    ))
}

/// The difference across the wrap of a strip's used rows when it is sharper
/// than between any two neighbouring columns of them: `(seam, sharpest)`,
/// mean of the four channels, of 255. A joint drawn on the sheet's edge is as
/// sharp as the same joint inside it.
fn seam(image: &Image, strip: &trino_scene::trim::Strip, scale: f64) -> Option<(f64, f64)> {
    let (top, bottom) = strip.used();
    let top = (f64::from(top) * scale).floor() as u32;
    let bottom = ((f64::from(bottom) * scale).ceil() as u32).min(image.height);
    let w = image.width;
    if w < 8 || top >= bottom {
        return None;
    }
    let column = |a: u32, b: u32| {
        let mut sum = 0u64;
        for y in top..bottom {
            let (i, j) = (((y * w + a) * 4) as usize, ((y * w + b) * 4) as usize);
            for c in 0..4 {
                sum += u64::from(image.rgba[i + c].abs_diff(image.rgba[j + c]));
            }
        }
        sum as f64 / f64::from((bottom - top) * 4)
    };
    let seam = column(w - 1, 0);
    let sharpest = (0..w - 1).map(|x| column(x, x + 1)).fold(0.0, f64::max);
    (seam > sharpest * 1.25 + 4.0).then_some((seam, sharpest))
}

/// The UVs of one model against one sheet.
#[derive(Clone, Debug)]
pub struct ModelTrim {
    pub layout: String,
    pub sheet: String,
    pub density: f32,
    /// Faces sitting on each strip, in the layout's order.
    pub strips: Vec<(String, usize)>,
    pub issues: Vec<FaceIssue>,
}

/// The most faces of one kind a message lists before counting the rest.
const LISTED: usize = 8;

impl ModelTrim {
    pub fn faces(&self) -> usize {
        self.strips.iter().map(|s| s.1).sum::<usize>()
            + self.issues.iter().filter(|i| i.problem.is_error()).count()
    }

    /// The messages of the errors and of the warnings, the first
    /// of each kind and strip listed by face.
    pub fn messages(&self) -> (Vec<String>, Vec<String>) {
        let mut out = (Vec::new(), Vec::new());
        let mut groups: BTreeMap<(bool, String), Vec<&FaceIssue>> = BTreeMap::new();
        for issue in &self.issues {
            let kind = match &issue.problem {
                FaceProblem::Across(s) => format!("across {}", s.join("+")),
                FaceProblem::Padding(s) => format!("padding {s}"),
                FaceProblem::Leaves(s) => format!("leaves {s}"),
                FaceProblem::Outside => "outside".into(),
                FaceProblem::Stretch(s, _) => format!("stretch {s}"),
                FaceProblem::Density(s, _) => format!("density {s}"),
            };
            groups
                .entry((!issue.problem.is_error(), kind))
                .or_default()
                .push(issue);
        }
        for ((warning, _), list) in groups {
            let to = if warning { &mut out.1 } else { &mut out.0 };
            for issue in list.iter().take(LISTED) {
                to.push(format!(
                    "trim `{}` ({}): {}",
                    self.layout,
                    self.sheet,
                    issue.message(self.density)
                ));
            }
            if list.len() > LISTED {
                to.push(format!(
                    "trim `{}` ({}): and {} more faces like the ones above",
                    self.layout,
                    self.sheet,
                    list.len() - LISTED
                ));
            }
        }
        out
    }
}

/// Check the UVs of the model at `path` on every submesh whose texture is a
/// sheet of one of `layouts`. `forced` names a layout every textured or
/// untextured triangle is held to instead (a `.glb` before it is in the
/// manifest). Faces are numbered as the file lists its triangles.
pub fn check_model(
    path: &Path,
    opts: &ModelOptions,
    layouts: &[(String, TrimLayout)],
    forced: Option<&str>,
) -> Result<Vec<ModelTrim>, String> {
    check_submeshes(path, opts, layouts, forced, None)
}

/// [`check_model`] of the submesh `only`, or of all of them.
fn check_submeshes(
    path: &Path,
    opts: &ModelOptions,
    layouts: &[(String, TrimLayout)],
    forced: Option<&str>,
    only: Option<usize>,
) -> Result<Vec<ModelTrim>, String> {
    if layouts.is_empty() {
        return Ok(Vec::new());
    }
    let forced = match forced {
        None => None,
        Some(name) => Some(layouts.iter().find(|l| l.0 == name).ok_or_else(|| {
            format!(
                "no trim layout `{name}` (there are: {})",
                layouts
                    .iter()
                    .map(|l| l.0.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?),
    };
    let data = crate::model::load_mesh_with(path, opts)?;
    if data.uvs.len() != data.positions.len() {
        return match forced {
            Some(_) => Err(format!("{}: the model has no UVs", path.display())),
            None => Ok(Vec::new()),
        };
    }
    let default = opts
        .texture
        .as_deref()
        .map(trino_core::asset_id)
        .or(data.texture);
    let ranges: Vec<(usize, usize, Option<u32>)> = if data.submeshes.is_empty() {
        vec![(0, data.indices.len(), default)]
    } else {
        data.submeshes
            .iter()
            .map(|r| {
                let first = r.first_index as usize;
                (first, first + r.index_count as usize, r.texture.or(default))
            })
            .collect()
    };
    // Triangles by the sheet they sample.
    let mut by_sheet: BTreeMap<(usize, usize), Vec<TrimTriangle>> = BTreeMap::new();
    let asked = ranges.into_iter().enumerate();
    for (_, (first, end, texture)) in asked.filter(|r| only.is_none_or(|i| i == r.0)) {
        let found = match forced {
            Some((name, layout)) => {
                let l = layouts.iter().position(|l| l.0 == *name).unwrap_or(0);
                let s = texture
                    .and_then(|id| {
                        layout
                            .sheets
                            .iter()
                            .position(|s| trino_core::asset_id(&s.color) == id)
                    })
                    .unwrap_or(0);
                Some((l, s))
            }
            None => texture.and_then(|id| {
                layouts.iter().enumerate().find_map(|(l, (_, layout))| {
                    let s = layout
                        .sheets
                        .iter()
                        .position(|s| trino_core::asset_id(&s.color) == id)?;
                    Some((l, s))
                })
            }),
        };
        let Some(key) = found else { continue };
        let list = by_sheet.entry(key).or_default();
        for (k, tri) in data.indices[first..end]
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
        {
            list.push(TrimTriangle {
                face: first / 3 + k,
                positions: std::array::from_fn(|c| data.positions[tri[c] as usize]),
                uvs: std::array::from_fn(|c| data.uvs[tri[c] as usize]),
            });
        }
    }
    Ok(by_sheet
        .into_iter()
        .map(|((l, s), triangles)| {
            let (name, layout) = &layouts[l];
            let (issues, count) = check_faces(layout, triangles.into_iter());
            ModelTrim {
                layout: name.clone(),
                sheet: layout.sheets[s].color.clone(),
                density: layout.density,
                strips: layout
                    .strips
                    .iter()
                    .map(|s| s.name.clone())
                    .zip(count)
                    .collect(),
                issues,
            }
        })
        .collect())
}

/// A guide to paint a layout's sheet over: each strip a band of its own color,
/// its padding hatched, its name, height in pixels and metres and padding
/// written on it; rows no strip has are crossed. A bevel strip shows the
/// rounding it wants across its height. RGBA8, the layout's size.
pub fn template(layout: &TrimLayout) -> (u32, u32, Vec<u8>) {
    let (w, h) = layout.size;
    let mut px = vec![0u8; (w * h * 4) as usize];
    let put = |px: &mut [u8], x: u32, y: u32, c: [u8; 3]| {
        if x < w && y < h {
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&c);
            px[i + 3] = 255;
        }
    };
    // Rows of no strip.
    for y in 0..h {
        for x in 0..w {
            let line = (x + y) % 16 == 0 || (x + h - y) % 16 == 0;
            put(
                &mut px,
                x,
                y,
                if line { [150, 60, 60] } else { [46, 40, 42] },
            );
        }
    }
    const BANDS: [[u8; 3]; 6] = [
        [118, 132, 150],
        [150, 136, 108],
        [112, 140, 116],
        [146, 116, 132],
        [106, 138, 142],
        [142, 124, 100],
    ];
    let scale = (w / 256).max(1);
    for (i, s) in layout.strips.iter().enumerate() {
        let base = BANDS[i % BANDS.len()];
        let (top, bottom) = s.used();
        for y in s.y..s.y + s.h {
            let padding = y < top || y >= bottom;
            // A bevel: a rounded edge is light along its crest.
            let shade = if s.usage == StripUse::Bevel && !padding {
                let t = (y - top) as f32 / (bottom - top).max(1) as f32;
                0.6 + 0.8 * (1.0 - (2.0 * t - 1.0).abs())
            } else {
                1.0
            };
            for x in 0..w {
                let mut c = base.map(|v| (f32::from(v) * shade).min(255.0) as u8);
                if padding && (x + y) % 8 < 4 {
                    c = c.map(|v| v / 2);
                }
                // A tick each quarter metre along the strip.
                let quarter = (layout.density / 4.0).max(1.0) as u32;
                if !padding && x % quarter == 0 && (y - top) < (s.h / 8).max(2) {
                    c = [240, 240, 240];
                }
                put(&mut px, x, y, c);
            }
        }
        for x in 0..w {
            put(&mut px, x, s.y, [20, 20, 20]);
            put(&mut px, x, top.saturating_sub(1).max(s.y), [250, 230, 90]);
            put(&mut px, x, bottom.min(s.y + s.h - 1), [250, 230, 90]);
        }
        let metres = s.h as f32 / layout.density;
        let mut label = format!("{} {}px {metres:.2}m pad {}", s.name, s.h, s.pad);
        if s.usage == StripUse::Bevel {
            label.push_str(" bevel");
        }
        // As large as the strip allows, at least 1.
        let size = scale.min((s.h / 10).max(1));
        let y = s.y + (s.h.saturating_sub(7 * size)) / 2;
        for (dx, dy, c) in [(size, size, [10, 10, 10]), (0, 0, [255, 255, 255])] {
            text(&label, 6 * size + dx, y + dy, size, |x, y| {
                put(&mut px, x, y, c)
            });
        }
    }
    (w, h, px)
}

/// Write `label` with a 5x7 font, `size` pixels per dot.
fn text(label: &str, x: u32, y: u32, size: u32, mut dot: impl FnMut(u32, u32)) {
    for (i, ch) in label.chars().enumerate() {
        let x0 = x + i as u32 * 6 * size;
        for (row, bits) in glyph(ch).into_iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0b10000 >> col) != 0 {
                    for dy in 0..size {
                        for dx in 0..size {
                            dot(x0 + col * size + dx, y + row as u32 * size + dy);
                        }
                    }
                }
            }
        }
    }
}

/// The rows of a 5x7 glyph, bit 4 the leftmost dot: lower-case letters,
/// digits and what a label uses.
fn glyph(c: char) -> [u8; 7] {
    match c {
        'a' => [0, 0, 14, 1, 15, 17, 15],
        'b' => [16, 16, 30, 17, 17, 17, 30],
        'c' => [0, 0, 15, 16, 16, 16, 15],
        'd' => [1, 1, 15, 17, 17, 17, 15],
        'e' => [0, 0, 14, 17, 31, 16, 14],
        'f' => [6, 9, 8, 28, 8, 8, 8],
        'g' => [0, 15, 17, 17, 15, 1, 14],
        'h' => [16, 16, 30, 17, 17, 17, 17],
        'i' => [4, 0, 12, 4, 4, 4, 14],
        'j' => [2, 0, 6, 2, 2, 18, 12],
        'k' => [16, 16, 18, 20, 24, 20, 18],
        'l' => [12, 4, 4, 4, 4, 4, 14],
        'm' => [0, 0, 26, 21, 21, 21, 21],
        'n' => [0, 0, 30, 17, 17, 17, 17],
        'o' => [0, 0, 14, 17, 17, 17, 14],
        'p' => [0, 30, 17, 17, 30, 16, 16],
        'q' => [0, 15, 17, 17, 15, 1, 1],
        'r' => [0, 0, 22, 25, 16, 16, 16],
        's' => [0, 0, 15, 16, 14, 1, 30],
        't' => [8, 8, 28, 8, 8, 9, 6],
        'u' => [0, 0, 17, 17, 17, 19, 13],
        'v' => [0, 0, 17, 17, 17, 10, 4],
        'w' => [0, 0, 17, 17, 21, 21, 10],
        'x' => [0, 0, 17, 10, 4, 10, 17],
        'y' => [0, 17, 17, 17, 15, 1, 14],
        'z' => [0, 0, 31, 2, 4, 8, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        '_' => [0, 0, 0, 0, 0, 0, 31],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        _ => [0; 7],
    }
}

/// A picture as a PNG file.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| err(&e))?;
    }
    let file = std::fs::File::create(path).map_err(|e| err(&e))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .map_err(|e| err(&e))
}
