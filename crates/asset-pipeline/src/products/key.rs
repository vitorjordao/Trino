//! The key of a scene's products (design §1.7): a hash of everything the
//! stages read. A bake unit with the same key wrote the same files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::atomic::Ordering;

use trino_core::VisVolume;
use trino_core::props::NO_NODE;
use trino_scene::art::{FoliageArea, ProxyDef};
use trino_scene::{DrawItem, LodDraw, PropField, PropValue, Resolved};

use super::world::{facts, solid_item};
use super::{PRODUCTS_VERSION, Request, Stages, makes, merge, side_files};

/// FNV-1a, 64 bits; what is written as text goes in as its bytes.
pub(crate) struct Fnv(pub u64);

impl Fnv {
    pub fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    pub fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= x as u64;
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    /// A string with its length, so two never run into one.
    pub fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

impl std::fmt::Write for Fnv {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.bytes(s.as_bytes());
        Ok(())
    }
}

/// [`super::key`].
pub(crate) fn key(resolved: &Resolved, req: &Request<'_>) -> u64 {
    let mut h = Fnv::new();
    h.u32(PRODUCTS_VERSION);
    // (The products are named after it.)
    h.str(req.scene);
    h.u32(req.target.index() as u32);
    h.bytes(&[req.stages.0]);
    // The merge's cost model.
    if matches!(
        req.target,
        trino_scene::Target::N64 | trino_scene::Target::N64Expanded
    ) {
        h.u32(trino_core::perf::N64_COST.us_per_rsp_draw.to_bits());
    }
    // And its budget, `[products] merge_kb`: what is wrong with it too.
    let merging = req.stages.has(Stages::MERGE);
    if merging || req.stages.has(Stages::PROXIES) {
        let _ = write!(h, "{:?}", merge::merge_kb(req.meshes, req.target));
    }
    // A console's clusters keep out of the reach of every light.
    if merging && merge::lights_matter(req.target) {
        for item in &resolved.items {
            if let Some(light) = &item.light {
                let lamp = light.at(&item.matrix);
                for v in [lamp.pos.x, lamp.pos.y, lamp.pos.z, lamp.radius] {
                    h.u32(v.to_bits());
                }
            }
        }
    }
    // The PC and the Web count the calls of all that is drawn, and the PC
    // leaves a graded model apart.
    if merging
        && !matches!(
            req.target.base(),
            trino_scene::Target::N64 | trino_scene::Target::N3ds
        )
    {
        for item in &resolved.items {
            if let Some((_, model)) = &item.model {
                h.str(model);
                let declared = model
                    .strip_prefix("models/")
                    .and_then(|name| req.manifest.models.get(name));
                h.bytes(&[declared.is_some_and(|d| d.grading.is_some()) as u8]);
                let _ = write!(h, "{:?}", (item.params.texture, item.params.submesh));
                for surface in item.surfaces.iter() {
                    let _ = write!(h, "{:?}", surface.texture);
                }
            }
        }
    }
    // Where a product goes (`groups_for`).
    let _ = write!(
        h,
        "{:?}{:?}",
        resolved.cell_groups,
        req.manifest.bundles_of(&format!("scenes/{}", req.scene))
    );
    // What a prop refers to can't be dropped.
    let referred = referred(resolved);
    let mut models: BTreeMap<&str, Option<(u64, bool)>> = BTreeMap::new();
    // The other models an item's fields name.
    let mut others: BTreeMap<String, Option<u64>> = BTreeMap::new();
    // The textures a static item could draw with: merge asks which blend.
    let mut textures: BTreeSet<u32> = BTreeSet::new();
    let mut sampled: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    for (i, item) in resolved.items.iter().enumerate() {
        // (A source may bake each model as it is asked. A key cut short is
        // never used: `generate_or_stop` looks again.)
        let stopped = || req.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        if stopped() {
            break;
        }
        let model = item.model.as_ref().and_then(|(_, name)| {
            *models.entry(name.as_str()).or_insert_with(|| {
                // (The hash counts even for bytes that hold no mesh.)
                let hash = req.meshes.hash(name)?;
                let mesh = req.meshes.tmdl(name);
                let opaque = mesh.and_then(|b| facts(&b)).is_some_and(|f| f.1);
                Some((hash, opaque))
            })
        });
        // (A proxy reads all that stands under it.)
        let under = item.art.as_ref().is_some_and(|a| a.proxy_root.is_some());
        if !makes(item) && !under && !solid_item(item, model.is_some_and(|m| m.1)) {
            continue;
        }
        // (Merge reads the meshes again, for the textures they sample.)
        if stopped() {
            break;
        }
        if merging && item.art.as_ref().is_some_and(|a| a.fixed) {
            merge::textures_of(item, &mut textures);
            let own = item.model.iter().map(|(_, name)| name.as_str());
            let levels = item.lod.iter().filter_map(|l| match &l.draw {
                LodDraw::Model(_, name) => Some(name.as_str()),
                _ => None,
            });
            for name in own.chain(levels) {
                let found = sampled.entry(name.to_string()).or_insert_with(|| {
                    let mut found = BTreeSet::new();
                    if let Some(bytes) = req.meshes.tmdl(name)
                        && let Ok(mesh) = trino_core::Mesh::from_tmdl(&bytes)
                    {
                        merge::mesh_textures(&mesh, &mut found);
                    }
                    found
                });
                textures.extend(found.iter());
            }
        }
        // (The edits name items by index.)
        h.u32(i as u32);
        hash_item(&mut h, item, model.map(|m| m.0), referred.contains(&i), req);
        for name in named_models(item, req) {
            h.str(&name);
            let hash = *others
                .entry(name)
                .or_insert_with_key(|name| req.meshes.hash(name));
            h.u64(hash.unwrap_or(0));
        }
    }
    for id in textures {
        h.u32(id);
        match merge::texture_source(req, id) {
            Some(bytes) => {
                h.u32(bytes.len() as u32);
                h.bytes(&bytes);
            }
            None => h.u32(u32::MAX),
        }
    }
    let grows = |i: &DrawItem| i.art.as_ref().is_some_and(|a| a.foliage.is_some());
    // (Products and warnings are named by the cells: a renamed cell makes
    // them again.)
    if resolved
        .items
        .iter()
        .any(|i| i.art.as_ref().is_some_and(|a| a.decal.is_some()))
    {
        for item in &resolved.items {
            if item.vis.is_some_and(|v| v.is_cell()) {
                h.bytes(&[item.cell]);
                h.str(&item.name);
            }
        }
    }
    if resolved.items.iter().any(grows) {
        hash_foliage_inputs(&mut h, resolved, req);
    }
    if req.stages.has(Stages::MASKS) {
        super::masks::hash_palettes(&mut h, resolved, req);
    }
    h.0
}

/// What the foliage stage reads of items that make no product and stop none
/// (`foliage.rs`): the rooms, whatever the rules may keep off, the names of
/// the collision layers, and which species the manifest bakes here.
fn hash_foliage_inputs(h: &mut Fnv, resolved: &Resolved, req: &Request<'_>) {
    let _ = write!(h, "{:?}", req.lib.physics);
    let mut species = BTreeSet::new();
    for item in &resolved.items {
        if item.art.as_ref().is_some_and(|a| a.foliage.is_some()) {
            species.extend(named_models(item, req));
        }
        let room = matches!(
            item.vis,
            Some(VisVolume::Cell { .. } | VisVolume::Room { .. })
        );
        if !room && item.tags.is_empty() && item.collider.is_none() {
            continue;
        }
        for v in item.matrix.m.iter().flatten() {
            h.u32(v.to_bits());
        }
        let _ = write!(h, "{:?}{:?}{:?}", item.vis, item.tags, item.collider);
        if let Some((_, name)) = &item.model {
            h.str(name);
            h.u64(req.meshes.hash(name).unwrap_or(0));
        }
    }
    for model in species {
        let name = model.strip_prefix("models/").unwrap_or(&model);
        let decl = req.manifest.models.get(name);
        h.bytes(&[decl.is_none_or(|d| d.bakes_for(req.target)) as u8]);
    }
}

fn hash_item(h: &mut Fnv, item: &DrawItem, model: Option<u64>, referred: bool, req: &Request<'_>) {
    h.str(&item.name);
    for row in &item.matrix.m {
        for v in row {
            h.u32(v.to_bits());
        }
    }
    h.bytes(&[item.cell]);
    h.str(item.model.as_ref().map_or("", |(_, n)| n.as_str()));
    h.u64(model.unwrap_or(0));
    h.str(item.material.as_deref().unwrap_or(""));
    // (The clip's time changes every frame and no stage reads it.)
    let mut params = item.params;
    let moves = params.anim.take().is_some();
    let _ = write!(
        h,
        "{params:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
        item.toon,
        item.outline,
        item.semantic,
        item.surfaces,
        item.surface,
        item.sets,
        item.alpha_cutoff,
        item.lod,
        item.tags,
        item.collider,
        item.art,
        item.props.is_some(),
        // (A stand-in is no neighbour of the automatic masks.)
        item.vis,
    );
    // What keeps an item from being dropped.
    for held in [
        referred,
        moves,
        item.sprite.is_some(),
        item.sound.is_some(),
        item.light.is_some(),
        item.glow.is_some(),
        item.vis.is_some(),
        item.camera.is_some(),
        item.particles.is_some(),
        item.character.is_some(),
        item.anim_graph.is_some(),
        item.receiver.is_some(),
        item.liquid.is_some(),
    ] {
        h.bytes(&[held as u8]);
    }
    let Some(art) = &item.art else { return };
    if let Some(decal) = &art.decal {
        let material = req.lib.materials.get(&decal.material);
        let _ = write!(h, "{material:?}{:?}", req.lib.physics.layers);
        // (A burned decal's texels are in the receivers' colors.)
        if art.burn
            && let Some(path) = material.and_then(|m| m.texture.as_deref())
            && let Some((_, bytes)) = super::decals::master(req, path)
        {
            h.u32(bytes.len() as u32);
            h.bytes(&bytes);
        }
    }
    for path in side_files(art) {
        h.str(&path);
        match req.meshes.side(&path) {
            Some(bytes) => {
                h.u32(bytes.len() as u32);
                h.bytes(&bytes);
            }
            None => h.u32(u32::MAX),
        }
    }
}

/// The models a stage may read for `item` besides its own: its LOD levels, an
/// authored proxy, the area and the species of its foliage.
fn named_models(item: &DrawItem, req: &Request<'_>) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = item
        .lod
        .iter()
        .filter_map(|l| match &l.draw {
            LodDraw::Model(_, name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    let Some(art) = &item.art else { return out };
    if let Some(ProxyDef::Model(name, _)) = &art.proxy {
        out.insert(name.clone());
    }
    if let Some(foliage) = &art.foliage {
        if let FoliageArea::Mesh(name) = &foliage.area {
            out.insert(name.clone());
        }
        // (Read as text: whatever the rules' fields are, a model is a
        // `"models/..."` string in them.)
        for path in side_files(art) {
            if !path.ends_with(".foliage.ron") {
                continue;
            }
            let Some(bytes) = req.meshes.side(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let named = text.split('"').filter(|s| s.starts_with("models/"));
            out.extend(named.map(str::to_string));
        }
    }
    out
}

/// The items a prop of some entity refers to.
pub(crate) fn referred(resolved: &Resolved) -> BTreeSet<usize> {
    let mut nodes = BTreeSet::new();
    for p in &resolved.props {
        walk(&p.fields, &mut nodes);
    }
    let mut out = BTreeSet::new();
    let mut next = 0u32;
    for (i, item) in resolved.items.iter().enumerate() {
        if item.exported() {
            if nodes.contains(&next) {
                out.insert(i);
            }
            next += 1;
        }
    }
    out
}

fn walk(fields: &[PropField<u32>], out: &mut BTreeSet<u32>) {
    for f in fields {
        match &f.value {
            PropValue::Entity(n) if *n != NO_NODE => {
                out.insert(*n);
            }
            PropValue::Entities(v) => out.extend(v.iter().copied().filter(|&n| n != NO_NODE)),
            PropValue::Struct(s) => walk(s, out),
            PropValue::Structs(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
}
