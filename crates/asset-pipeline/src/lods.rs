//! What the bake made of a model's `lods` (issue #376, ADR 0132), for `cargo
//! xtask model inspect` and the editor: each level's triangles, how far it is
//! from the full mesh, and from where each platform draws it.

use std::path::Path;

use trino_scene::{ModelLod, Target};

use crate::model::{ModelSources, tmdl_bounds, tmdl_tris, useful_levels};

/// The platforms a level's start is told for.
pub const PLATFORMS: [Target; 4] = [Target::Pc, Target::Web, Target::N3ds, Target::N64];

/// One level the manifest asks for, as it came out.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelReport {
    /// `models/<name>.lod1`.
    pub path: String,
    /// The most the manifest lets it differ, metres.
    pub allowed: f32,
    /// How much it does, metres.
    pub error: f32,
    pub tris: usize,
    pub verts: usize,
    /// Of its TMDL.
    pub bytes: usize,
    /// Whether `lod: Auto` draws it: a level no lighter than the one before
    /// it is baked and never drawn.
    pub drawn: bool,
    /// How far it is on each of [`PLATFORMS`], metres: one with a master of
    /// its own makes another level. `error` is the PC's.
    pub errors: [f32; 4],
    /// From where, for an object at its own size ([`starts`]).
    pub starts: [(Target, f32); 4],
}

impl LevelReport {
    /// `target` makes it from a master of its own, `error` metres from that
    /// one. `bounds` is the model's box.
    pub fn set_error(&mut self, target: Target, error: f32, bounds: &trino_scene::ModelBounds) {
        if let Some(i) = PLATFORMS.iter().position(|t| *t == target) {
            self.errors[i] = error;
            self.starts[i] = starts(error, bounds)[i];
        }
    }
}

/// From how far each platform draws a level `error` metres from its model,
/// whose box is `bounds`: at the model's own size, 60 degrees of view and one
/// pixel of error, in the lines its screen has (1080 on the PC and the Web).
pub fn starts(error: f32, bounds: &trino_scene::ModelBounds) -> [(Target, f32); 4] {
    let pc = trino_core::Vec2::new(1920.0, trino_core::scene::LOD_LINES);
    PLATFORMS.map(|t| {
        let lines = trino_scene::budget::screen_of(t, pc).y;
        (t, trino_scene::auto_start(error, bounds, lines))
    })
}

/// The levels of `models/<name>` as the manifest at `assets_root` declares
/// them, baked for the PC; a platform with a master of its own starts them by
/// how far they are from *that* one. Empty for a model without `lods`.
pub fn report(assets_root: &Path, name: &str) -> Result<Vec<LevelReport>, String> {
    let manifest = crate::Manifest::load(&assets_root.join("manifest.toml"))?;
    let Some(decl) = manifest.models.get(name) else {
        return Ok(Vec::new());
    };
    let of_it: Vec<_> = manifest
        .models
        .iter()
        .filter_map(|(n, d)| Some((n, d, d.generated.as_ref().filter(|g| g.of == name)?)))
        .collect();
    if of_it.is_empty() {
        return Ok(Vec::new());
    }
    let master = |p| crate::resolve_source(assets_root, p, &decl.file);
    let source = master(crate::Platform::Pc)?;
    let names = of_it.iter().map(|(n, ..)| n.as_str()).chain([name]);
    let sources = ModelSources::new(&manifest, names);
    // A palette model's levels keep its surfaces' borders, as its bake does.
    let memo = crate::palette::PaletteMemo::default();
    let palette =
        |d: &crate::manifest::ModelDecl, mut o: crate::model::ModelOptions, on: crate::Platform| {
            o.palette = manifest.palette_bake(assets_root, on, d, &memo)?;
            Ok::<_, String>(o)
        };
    let pc_options = |d: &crate::manifest::ModelDecl| palette(d, d.options(), crate::Platform::Pc);
    let (full, _) = sources.bake(&manifest, name, &source, &pc_options(decl)?)?;
    let bounds = tmdl_bounds(&full).ok_or_else(|| format!("models/{name} has no box"))?;
    let threads = crate::par::default_threads();
    let baked = crate::par::map_ordered(threads, &of_it, |(n, d, _)| {
        sources.bake(&manifest, n, &source, &pc_options(d)?)
    });
    let mut out = Vec::with_capacity(of_it.len());
    for ((level, _, asked), blob) in of_it.iter().zip(baked) {
        let (blob, error) = blob?;
        let error = error.unwrap_or(asked.error);
        out.push(LevelReport {
            path: format!("models/{level}"),
            allowed: asked.error,
            error,
            tris: tmdl_tris(&blob),
            verts: trino_core::render3d::Mesh::from_tmdl(&blob).map_or(0, |m| m.vertex_count),
            bytes: blob.len(),
            drawn: false,
            errors: [error; 4],
            starts: starts(error, &bounds),
        });
    }
    let all = out.iter().map(|l| ModelLod {
        path: l.path.clone(),
        error: l.error,
        tris: l.tris,
    });
    let used = useful_levels(tmdl_tris(&full), all.collect());
    for l in &mut out {
        l.drawn = used.iter().any(|u| u.path == l.path);
    }
    for target in PLATFORMS {
        let platform = crate::Platform::of(target);
        let Some(own) = master(platform).ok().filter(|m| *m != source) else {
            continue;
        };
        let sources = ModelSources::new(&manifest, of_it.iter().map(|(n, ..)| n.as_str()));
        let baked = crate::par::map_ordered(threads, &of_it, |(n, d, _)| {
            let options = palette(d, d.options_for(platform, n), platform)?;
            sources.bake(&manifest, n, &own, &options)
        });
        for (level, made) in out.iter_mut().zip(baked) {
            if let Some(error) = made?.1 {
                level.set_error(target, error, &bounds);
            }
        }
    }
    out.sort_by(|a, b| a.allowed.total_cmp(&b.allowed));
    Ok(out)
}

/// The sockets of `models/<name>` that its levels can't hold
/// ([`loose_sockets`](crate::simplify::loose_sockets)), for a model with
/// `lods` that lock their borders.
pub fn loose_sockets(assets_root: &Path, name: &str) -> Result<Vec<(String, f32)>, String> {
    let manifest = crate::Manifest::load(&assets_root.join("manifest.toml"))?;
    let locks = |l: &crate::simplify::LodGenDecl| l.lock != crate::simplify::LockMode::None;
    let Some(decl) = manifest.models.get(name) else {
        return Ok(Vec::new());
    };
    if !decl.lods.as_ref().is_some_and(locks) {
        return Ok(Vec::new());
    }
    let source = crate::resolve_source(assets_root, crate::Platform::Pc, &decl.file)?;
    let mesh = crate::model::load_mesh_with(&source, &decl.options())?;
    Ok(crate::simplify::loose_sockets(&mesh))
}
