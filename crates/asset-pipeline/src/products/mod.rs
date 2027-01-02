//! Scene products (issue #381, ADR 0129): what a scene's environment fields
//! make at the bake. Decals cut to the surfaces behind them, painted copies,
//! merged clusters, proxies and foliage patches. The same code runs for the
//! PC and Web bake, the console builds, `scene export`, `scene shot`,
//! `scene budget`, `scene check`, `assets report`, the PC's scene player and
//! the editor.
//!
//! Pure: [`generate`] reads the resolved scene and a [`MeshSource`], nothing
//! else. No clock, no thread order in the output, `trino_core::math3d` for
//! every root and sine, ordered maps only.
//!
//! Runs and `lod: Auto` are not products: `resolve` expands them to ordinary
//! items.
//!
//! The stages run in this order, each from the original items and [`World`],
//! never from a mesh an earlier stage made: merge leaves an item an earlier
//! stage edits as it is, and proxies cull the clusters' nodes.

pub(crate) mod bake;
mod console;
mod decals;
pub(crate) mod foliage;
mod key;
pub mod masks;
mod merge;
mod proxy;
mod source;
mod stored;
pub mod world;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use trino_core::props::NO_NODE;
use trino_core::{Mat34, ModelId, ModelParams, NO_CELL, asset_id};
use trino_scene::art::{ArtItem, FoliageArea, MergeDef};
use trino_scene::bake::Chunks;
use trino_scene::{DrawItem, Library, LodDraw, LodItem, PropField, PropValue, Resolved, Target};

use crate::Manifest;
pub use console::{ConsoleFile, ConsoleScene, console_scene};
pub use decals::{Cut, MOST_TRIS, MOST_TRIS_N64, cut, cut_one};
pub use foliage::identity as foliage_identity;
pub use merge::{Limits, limits as merge_limits};
pub use source::SourceMeshes;
pub use stored::{load as load_saved, save as save_text};
pub use world::{Placed, World, place};

/// +1 whenever any stage would write other bytes for the same input.
///
/// 2: a stored node's level of detail has its reach (issue #376);
/// 3: a stored node has its surface (issue #373);
/// 4: merged clusters and proxies (issue #378);
/// 5: painted instances have masks (issue #372);
/// 6: all of them: a merge leaves alone what an earlier stage edits;
/// 7: a palette model's paint starts from its surfaces;
/// 8: a decal marches the parallax under it.
pub const PRODUCTS_VERSION: u32 = 8;

/// Where a stage's meshes and side files come from.
pub trait MeshSource: Sync {
    /// The target's baked TMDL of the model `models/<name>` (its logical
    /// path): what that target draws.
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>>;
    /// FNV-1a (64 bits) of those bytes.
    fn hash(&self, model: &str) -> Option<u64> {
        let bytes = self.tmdl(model)?;
        let mut h = key::Fnv::new();
        h.bytes(&bytes);
        Some(h.0)
    }
    /// A side file by project path: `paint/...tpnt`, `assets/foliage/...`,
    /// `kits/...`. `None`: there is none.
    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>>;
    /// The project's `assets/` folder, for a stage that makes a model again
    /// (a painted copy of a console's palette model). `None`: these meshes
    /// have no project.
    fn assets(&self) -> Option<PathBuf> {
        None
    }
    /// What the painted masks keep of this source between runs. `None`: each
    /// run reads it again.
    fn kept(&self) -> Option<&Kept> {
        None
    }
}

/// The palettes read and the consoles' meshes with their surfaces kept, which
/// painted copies are folded from: as fresh as the source that holds them.
#[derive(Default)]
pub struct Kept {
    pub(crate) palettes: crate::palette::PaletteMemo,
    surfaces: Mutex<BTreeMap<String, Arc<crate::model::MeshData>>>,
}

impl Kept {
    /// The mesh of the model `name`, `made` the first time it is asked for.
    pub(crate) fn surfaces(
        &self,
        name: &str,
        made: impl FnOnce() -> Result<crate::model::MeshData, String>,
    ) -> Result<Arc<crate::model::MeshData>, String> {
        let mut held = self.surfaces.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mesh) = held.get(name) {
            return Ok(mesh.clone());
        }
        let mesh = Arc::new(made()?);
        held.insert(name.to_string(), mesh.clone());
        Ok(mesh)
    }
}

/// A model of [`DirMeshes`]: its file, read and hashed once.
struct DirModel {
    path: PathBuf,
    bytes: OnceLock<Option<Vec<u8>>>,
    hash: OnceLock<Option<u64>>,
}

/// The meshes of a baked folder and the side files of its project.
pub struct DirMeshes {
    models: BTreeMap<String, DirModel>,
    project: PathBuf,
}

impl DirMeshes {
    /// From the `index.toml` of the baked folder `out_dir`.
    pub fn read(out_dir: &Path, project: &Path) -> Result<DirMeshes, String> {
        Ok(DirMeshes::new(
            out_dir,
            project,
            crate::loader::model_files(out_dir)?,
        ))
    }

    /// From `(logical path, file name)` pairs, for a bake that has not
    /// written its index yet.
    pub fn new(
        out_dir: &Path,
        project: &Path,
        files: impl IntoIterator<Item = (String, String)>,
    ) -> DirMeshes {
        let models = files
            .into_iter()
            .map(|(logical, file)| {
                let model = DirModel {
                    path: out_dir.join(file),
                    bytes: OnceLock::new(),
                    hash: OnceLock::new(),
                };
                (logical, model)
            })
            .collect();
        DirMeshes {
            models,
            project: project.to_path_buf(),
        }
    }
}

impl MeshSource for DirMeshes {
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>> {
        let m = self.models.get(model)?;
        m.bytes
            .get_or_init(|| std::fs::read(&m.path).ok())
            .as_deref()
            .map(Cow::Borrowed)
    }

    fn hash(&self, model: &str) -> Option<u64> {
        *self.models.get(model)?.hash.get_or_init(|| {
            let bytes = self.tmdl(model)?;
            let mut h = key::Fnv::new();
            h.bytes(&bytes);
            Some(h.0)
        })
    }

    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        std::fs::read(self.project.join(path)).ok().map(Cow::Owned)
    }

    fn assets(&self) -> Option<PathBuf> {
        Some(self.project.join("assets"))
    }
}

/// Meshes already in memory, by logical path (`models/<name>`): owned, or
/// borrowed from where they are.
pub struct MapMeshes<'a, B = Vec<u8>> {
    pub models: &'a BTreeMap<String, B>,
    pub project: &'a Path,
}

impl<B> MeshSource for MapMeshes<'_, B>
where
    B: std::ops::Deref + Sync,
    B::Target: AsRef<[u8]>,
{
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>> {
        self.models
            .get(model)
            .map(|b| Cow::Borrowed((**b).as_ref()))
    }

    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        std::fs::read(self.project.join(path)).ok().map(Cow::Owned)
    }

    fn assets(&self) -> Option<PathBuf> {
        Some(self.project.join("assets"))
    }
}

/// Which stages run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stages(pub u8);

impl Stages {
    pub const DECALS: Stages = Stages(1);
    pub const MASKS: Stages = Stages(2);
    pub const MERGE: Stages = Stages(4);
    pub const PROXIES: Stages = Stages(8);
    pub const FOLIAGE: Stages = Stages(16);
    pub const ALL: Stages = Stages(31);

    pub fn has(self, stage: Stages) -> bool {
        self.0 & stage.0 != 0
    }
}

/// What to make, for which target, from what.
pub struct Request<'a> {
    /// [`scene_name`]: names the products.
    pub scene: &'a str,
    pub target: Target,
    pub lib: &'a Library,
    pub manifest: &'a Manifest,
    pub meshes: &'a dyn MeshSource,
    pub stages: Stages,
    /// The editor's: a run cancelled returns `None` from
    /// [`generate_or_stop`].
    pub cancel: Option<&'a AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Decal,
    Paint,
    Cluster,
    Proxy,
    Foliage,
}

impl Kind {
    const ALL: [Kind; 5] = [
        Kind::Decal,
        Kind::Paint,
        Kind::Cluster,
        Kind::Proxy,
        Kind::Foliage,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Decal => "decal",
            Kind::Paint => "paint",
            Kind::Cluster => "cluster",
            Kind::Proxy => "proxy",
            Kind::Foliage => "foliage",
        }
    }

    fn from_index(i: u8) -> Result<Kind, String> {
        let found = Kind::ALL.get(i as usize).copied();
        found.ok_or_else(|| format!("products: no kind {i}"))
    }
}

/// A mesh a stage made.
#[derive(Clone, Debug, PartialEq)]
pub struct GenModel {
    /// [`gen_name`].
    pub name: String,
    pub id: ModelId,
    pub kind: Kind,
    pub tmdl: Vec<u8>,
    pub hash: u64,
    /// The asset groups it loads with ([`groups_for`]); empty = boot.
    pub groups: Vec<String>,
    pub tris: u32,
    /// How many items it stands for.
    pub from: u32,
}

/// A node a stage adds: plain data, stored with the bake unit.
#[derive(Clone, Debug, PartialEq)]
pub struct GenNode {
    pub name: String,
    pub matrix: Mat34,
    /// Into [`Products::models`]; `None`: nothing until a level says so (a
    /// proxy, from its distance).
    pub model: Option<usize>,
    pub cell: u8,
    pub material: Option<String>,
    pub params: ModelParams,
    /// [`DrawItem::surface`]: its maps and layers (PC, Web), by name (an id
    /// is a renderer's own); a cluster's are those its members share.
    pub surface: Option<trino_core::Surface>,
    /// `(distance, reach, model)`, the model into [`Products::models`] (`None`
    /// = cull). A level worked out from its error has the reach of its object
    /// ([`LodItem::reach`]), which the picker needs to move it with the lines of
    /// the picture (ADR 0132 §3): [`GenNode::level`]. 0 is a distance that holds
    /// everywhere.
    pub lod: Vec<(f32, f32, Option<usize>)>,
    /// Into [`Products::blobs`].
    pub blob: Option<usize>,
    /// [`DrawItem::alpha_cutoff`].
    pub alpha_cutoff: Option<u8>,
    /// The `proxy` item a cluster stands under: what the proxies stage reads
    /// (an item index of the scene before [`apply`]).
    pub root: Option<u32>,
    /// A proxy that is an authored model of the manifest
    /// (`proxy: Model(..)`): from this distance, this model.
    pub authored: Option<(f32, String)>,
}

impl GenNode {
    /// The level `model` of a node at `matrix` whose full mesh has the box
    /// `bounds`, drawn from where `error` metres of its mesh are `pixels` of the
    /// nominal picture: what `lod: Auto` gives a level of the manifest.
    pub fn level(
        matrix: &Mat34,
        bounds: &trino_scene::ModelBounds,
        error: f32,
        pixels: f32,
        model: usize,
    ) -> (f32, f32, Option<usize>) {
        let (distance, reach) = trino_scene::auto_level(matrix, bounds, error, pixels);
        (distance, reach, Some(model))
    }
}

/// Data a stage made that is no mesh: `TPNM` masks, `TFOL` patches.
#[derive(Clone, Debug, PartialEq)]
pub struct GenBlob {
    pub name: String,
    pub id: u32,
    pub format: &'static str,
    pub bytes: Vec<u8>,
    pub groups: Vec<String>,
}

/// What happens to an item of the resolved scene.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// It leaves the export: a static item with nothing else on it, that no
    /// prop refers to.
    Drop,
    /// It stays a marker: its collider, sound, props, name, cell.
    NoModel,
    /// It draws `models[model]` instead (a console's painted copy).
    Model { model: usize, lod: Vec<LodItem> },
    /// It draws its own model with `blobs[blob]` as its mask stream (PC,
    /// Web): hosts read it from [`Products::edits`].
    Mask { blob: usize },
    /// It is culled from `distance` on (a proxy takes its place), its levels
    /// before that stay. `reach` as [`LodItem::reach`].
    Cull { distance: f32, reach: f32 },
}

/// What one stage did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StageReport {
    pub stage: String,
    pub inputs: u32,
    pub tris_in: u64,
    pub tris_out: u64,
    pub draws_before: u32,
    pub draws_after: u32,
    pub bytes: u64,
    /// What it decided, a line each.
    pub decisions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub stages: Vec<StageReport>,
}

/// An error, in `scene check`, the bake and `scene export` alike.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The entity's index path.
    pub owner: Vec<usize>,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Products {
    pub key: u64,
    /// Ascending by name.
    pub models: Vec<GenModel>,
    /// Ascending by name.
    pub blobs: Vec<GenBlob>,
    /// Ascending by item index, at most one per item, but for a painted one
    /// that a proxy culls (a `Mask` and a `Cull`).
    pub edits: Vec<(u32, Edit)>,
    /// Appended after the items, in stage order then name order; [`apply`]
    /// makes each a draw item with an empty `owner`.
    pub nodes: Vec<GenNode>,
    /// The TSCN chunks the products need.
    pub chunks: Chunks,
    pub report: Report,
    pub problems: Vec<Problem>,
    /// Said and not refused: the scene bakes, maybe not as it was meant.
    pub warnings: Vec<Problem>,
}

/// What a stage reads.
pub(crate) struct Input<'w, 'r> {
    pub resolved: &'w Resolved,
    pub req: &'w Request<'r>,
    pub world: &'w World<'w>,
    /// The proxies, made once: merge counts them, their stage places them.
    proxies: std::cell::OnceCell<Vec<proxy::Prepared>>,
}

impl Input<'_, '_> {
    fn proxies(&self) -> &[proxy::Prepared] {
        self.proxies.get_or_init(|| proxy::prepare(self))
    }
}

impl Input<'_, '_> {
    /// Whether [`Request::cancel`] was set: what a stage still makes is thrown
    /// away.
    pub(crate) fn stopped(&self) -> bool {
        self.req.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

/// A product's logical path, `scenes/<scene>/gen/<kind>-<8 hex>`: the hex is
/// its identity (not a running number), so one more product renames no
/// other.
pub fn gen_name(scene: &str, kind: Kind, identity: &str) -> String {
    format!(
        "scenes/{scene}/gen/{}-{:08x}",
        kind.name(),
        asset_id(identity)
    )
}

/// The name of the scene at `file` (relative to the project): its
/// `[scenes.<name>]` key, else the path without `scenes/` and `.scene.ron`.
pub fn scene_name<'a>(manifest: &'a Manifest, file: &'a str) -> &'a str {
    let declared = manifest.scenes.iter().find(|(_, d)| d.file == file);
    match declared {
        Some((name, _)) => name,
        None => {
            let file = file.strip_prefix("scenes/").unwrap_or(file);
            file.strip_suffix(".scene.ron").unwrap_or(file)
        }
    }
}

/// Whether an item's fields make a product.
fn makes(item: &DrawItem) -> bool {
    let Some(a) = &item.art else { return false };
    a.decal.is_some()
        || a.paint.is_some()
        || !a.auto_masks.is_empty()
        || a.foliage.is_some()
        || a.proxy.is_some()
        || (a.fixed && a.merge != MergeDef::Never && item.model.is_some())
}

/// The files beside the meshes that an item's fields name.
fn side_files(art: &ArtItem) -> Vec<String> {
    let mut files = Vec::new();
    if let Some(paint) = &art.paint {
        files.push(format!("{paint}.tpnt"));
    }
    if let Some(f) = &art.foliage {
        // (`rules: "foliage/lawn"` is `assets/foliage/lawn.foliage.ron`.)
        files.push(format!("assets/{}.foliage.ron", f.rules));
        if let FoliageArea::Map { file, .. } = &f.area {
            files.push(format!("assets/foliage/{file}"));
        }
        if let Some(paint) = &f.paint {
            files.push(format!("{paint}{}", crate::plant_paint::PLANTS_SUFFIX));
        }
    }
    files
}

/// Whether the scene makes any product: cheap, for every caller to ask first.
pub fn wanted(resolved: &Resolved) -> bool {
    resolved.items.iter().any(makes)
}

/// [`wanted`] of the scene at `file` of `project`, on the PC; `false` for one
/// that does not load.
pub fn wanted_at(project: &Path, file: &str) -> bool {
    let lib = Library::load(project);
    let scene = resolve_scene(project, file, &lib, Target::Pc, None);
    scene.is_ok_and(|(_, resolved)| wanted(&resolved))
}

/// The key of the products of `resolved` (design §1.7): equal keys, equal
/// products.
pub fn key(resolved: &Resolved, req: &Request<'_>) -> u64 {
    key::key(resolved, req)
}

/// The products of the resolved scene. A scene that wants none gets the
/// empty default.
pub fn generate(resolved: &Resolved, req: &Request<'_>) -> Products {
    generate_or_stop(resolved, req).unwrap_or_default()
}

/// [`generate`], `None` when [`Request::cancel`] was set.
pub fn generate_or_stop(resolved: &Resolved, req: &Request<'_>) -> Option<Products> {
    let stopped = || req.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    if stopped() {
        return None;
    }
    if !wanted(resolved) {
        return Some(Products::default());
    }
    let mut out = Products {
        key: key(resolved, req),
        ..Products::default()
    };
    if stopped() {
        return None;
    }
    let world = World::new(resolved, req.meshes);
    let input = Input {
        resolved,
        req,
        world: &world,
        proxies: Default::default(),
    };
    // The receivers a burned decal colored: the masks stage writes them.
    let mut burns = decals::Burns::new();
    if req.stages.has(Stages::DECALS) {
        burns = decals::run(&input, &mut out);
    }
    if stopped() {
        return None;
    }
    if req.stages.has(Stages::MASKS) {
        masks::run(&input, &burns, &mut out);
    }
    type Stage = fn(&Input<'_, '_>, &mut Products);
    let stages: [(Stages, Stage); 3] = [
        (Stages::MERGE, merge::run),
        (Stages::PROXIES, proxy::run),
        (Stages::FOLIAGE, foliage::run),
    ];
    for (stage, run) in stages {
        if stopped() {
            return None;
        }
        if req.stages.has(stage) {
            run(&input, &mut out);
        }
    }
    finish(&mut out, resolved);
    (!stopped()).then_some(out)
}

/// What of `item` a [`Edit::Drop`] would lose.
fn held_by(item: &DrawItem, referred: bool) -> Option<&'static str> {
    [
        (
            !item.art.as_ref().is_some_and(|a| a.fixed),
            "is not `static`",
        ),
        (item.collider.is_some(), "has a collider"),
        (item.receiver.is_some(), "receives shadows"),
        (item.sound.is_some(), "has a sound"),
        (item.sprite.is_some(), "has a sprite"),
        (item.light.is_some(), "has a light"),
        (item.glow.is_some(), "has a glow"),
        (item.vis.is_some(), "is a cell or a portal"),
        (item.camera.is_some(), "is a camera"),
        (item.particles.is_some(), "has particles"),
        (item.character.is_some(), "is a character"),
        (item.anim_graph.is_some(), "plays a graph"),
        (item.blocks().next().is_some(), "has props"),
        (!item.tags.is_empty(), "has tags"),
        (referred, "is what a prop refers to"),
    ]
    .into_iter()
    .find_map(|(held, why)| held.then_some(why))
}

/// Sort what the stages made, point the edits and nodes at the new places,
/// and say what clashes and what an edit may not do.
fn finish(p: &mut Products, resolved: &Resolved) {
    fn sort<T>(v: &mut Vec<T>, name: impl Fn(&T) -> &str) -> Vec<usize> {
        let mut order: Vec<usize> = (0..v.len()).collect();
        order.sort_by(|&a, &b| name(&v[a]).cmp(name(&v[b])).then(a.cmp(&b)));
        let mut new_of_old = vec![0; v.len()];
        for (new, &old) in order.iter().enumerate() {
            new_of_old[old] = new;
        }
        let mut taken: Vec<Option<T>> = std::mem::take(v).into_iter().map(Some).collect();
        v.extend(order.iter().filter_map(|&old| taken[old].take()));
        new_of_old
    }
    let model = sort(&mut p.models, |m| &m.name);
    let blob = sort(&mut p.blobs, |b| &b.name);
    // (An index past the list is a stage's bug; it stays past it.)
    let at = |map: &[usize], i: usize| map.get(i).copied().unwrap_or(i);
    for (_, e) in &mut p.edits {
        match e {
            Edit::Model { model: m, .. } => *m = at(&model, *m),
            Edit::Mask { blob: b } => *b = at(&blob, *b),
            Edit::Drop | Edit::NoModel | Edit::Cull { .. } => {}
        }
    }
    for n in &mut p.nodes {
        n.model = n.model.map(|m| at(&model, m));
        n.blob = n.blob.map(|b| at(&blob, b));
        for (_, _, m) in &mut n.lod {
            *m = m.map(|m| at(&model, m));
        }
    }
    p.edits.sort_by_key(|(item, _)| *item);
    let referred = key::referred(resolved);
    for (index, edit) in &mut p.edits {
        let i = *index as usize;
        let Some(item) = resolved.items.get(i) else {
            continue;
        };
        if matches!(edit, Edit::Drop)
            && let Some(why) = held_by(item, referred.contains(&i))
        {
            p.problems.push(Problem {
                owner: item.owner.clone(),
                message: format!("{}: a scene product drops it, but it {why}", item.name),
            });
            // (Nothing of it is lost while the bake says so.)
            *edit = Edit::NoModel;
        }
    }
    let mut clashes = Vec::new();
    for pair in p.edits.windows(2) {
        // (A painted item a proxy stands for keeps its mask and is culled.)
        let painted_then_culled = matches!(
            (&pair[0].1, &pair[1].1),
            (Edit::Mask { .. }, Edit::Cull { .. })
        );
        if pair[0].0 == pair[1].0 && !painted_then_culled {
            clashes.push(format!("two scene products change item {}", pair[0].0));
        }
    }
    let names = p.models.iter().map(|m| &m.name);
    let mut names: Vec<&String> = names.chain(p.blobs.iter().map(|b| &b.name)).collect();
    names.sort();
    for pair in names.windows(2) {
        if pair[0] == pair[1] {
            clashes.push(format!("two scene products are named `{}`", pair[0]));
        }
    }
    p.problems
        .extend(clashes.into_iter().map(|message| Problem {
            owner: Vec::new(),
            message,
        }));
}

/// Put the products in the resolved scene: the edits in place, the nodes
/// after the items, dropped items out. The original items keep their order,
/// and the props' node indices follow.
pub fn apply(resolved: &mut Resolved, products: &Products) {
    let n = resolved.items.len();
    // Each item's node index before.
    let mut next = 0u32;
    let before: Vec<Option<u32>> = resolved
        .items
        .iter()
        .map(|i| {
            i.exported().then(|| {
                next += 1;
                next - 1
            })
        })
        .collect();
    let mut dropped = vec![false; n];
    for (index, edit) in &products.edits {
        let i = *index as usize;
        let Some(item) = resolved.items.get_mut(i) else {
            continue;
        };
        match edit {
            Edit::Drop => dropped[i] = true,
            Edit::NoModel => {
                item.model = None;
                item.lod.clear();
                item.surfaces.clear();
                item.liquid = None;
                item.toon = None;
                item.surface = None;
                item.sets.clear();
            }
            Edit::Model { model, lod } => {
                if let Some(m) = products.models.get(*model) {
                    item.model = Some((m.id, m.name.clone()));
                    item.lod.clone_from(lod);
                }
            }
            Edit::Mask { .. } => {}
            Edit::Cull { distance, reach } => cull_at(&mut item.lod, *distance, *reach),
        }
    }
    // Node indices after, for what the props refer to.
    let mut next = 0u32;
    let mut after = Vec::new();
    for (i, item) in resolved.items.iter().enumerate() {
        let new = (!dropped[i] && item.exported()).then(|| {
            next += 1;
            next - 1
        });
        if let Some(old) = before[i] {
            if after.len() <= old as usize {
                after.resize(old as usize + 1, NO_NODE);
            }
            after[old as usize] = new.unwrap_or(NO_NODE);
        }
    }
    let moved = |i: u32| after.get(i as usize).copied().unwrap_or(NO_NODE);
    for p in &mut resolved.props {
        p.node = moved(p.node);
        remap(&mut p.fields, &moved);
    }
    resolved.props.retain(|p| p.node != NO_NODE);
    // And the item indices `art` and the doors hold.
    let mut kept = 0u32;
    let place: Vec<Option<u32>> = dropped
        .iter()
        .map(|&d| {
            (!d).then(|| {
                kept += 1;
                kept - 1
            })
        })
        .collect();
    if dropped.contains(&true) {
        let moved = |i: u32| place.get(i as usize).copied().flatten();
        for item in &mut resolved.items {
            if let Some(art) = &mut item.art {
                art.proxy_root = art.proxy_root.and_then(moved);
                art.run = art.run.and_then(moved);
            }
        }
        // (A door's portal is never dropped: `held_by`.)
        resolved
            .doors
            .retain_mut(|d| moved(d.item).map(|i| d.item = i).is_some());
        let mut i = 0;
        resolved.items.retain(|_| {
            i += 1;
            !dropped[i - 1]
        });
    }
    for node in drawn(products) {
        let model = node.model.and_then(|i| products.models.get(i));
        let mut lod: Vec<LodItem> = node
            .lod
            .iter()
            .map(|&(distance, reach, model)| LodItem {
                distance,
                reach,
                draw: match model.and_then(|i| products.models.get(i)) {
                    Some(m) => LodDraw::Model(m.id, m.name.clone()),
                    None => LodDraw::Cull,
                },
            })
            .collect();
        if let Some((distance, name)) = &node.authored {
            lod.push(LodItem {
                distance: *distance,
                reach: 0.0,
                draw: LodDraw::Model(ModelId(asset_id(name)), name.clone()),
            });
        }
        let model = model.map(|m| (m.id, m.name.clone()));
        resolved.items.push(generated(node, model, lod));
    }
}

/// [`Edit::Cull`] on an item's levels: those past `distance` go, and from it
/// on nothing is drawn.
pub fn cull_at(lod: &mut Vec<LodItem>, distance: f32, reach: f32) {
    lod.retain(|l| l.distance + l.reach < distance + reach);
    lod.push(LodItem {
        distance,
        reach,
        draw: LodDraw::Cull,
    });
}

/// The generated nodes that become draw items: what [`apply`] appends and
/// [`apply_with_masks`] counts. A node that draws nothing (no model, no
/// level, no authored proxy) is skipped here, once.
fn drawn(products: &Products) -> impl Iterator<Item = &GenNode> {
    products.nodes.iter().filter(|n| {
        let model = n.model.is_some_and(|i| i < products.models.len());
        model || !n.lod.is_empty() || n.authored.is_some()
    })
}

fn remap(fields: &mut [PropField<u32>], moved: &dyn Fn(u32) -> u32) {
    let node = |n: &mut u32| {
        if *n != NO_NODE {
            *n = moved(*n);
        }
    };
    for f in fields {
        match &mut f.value {
            PropValue::Entity(n) => node(n),
            PropValue::Entities(v) => v.iter_mut().for_each(node),
            PropValue::Struct(s) => remap(s, moved),
            PropValue::Structs(v) => v.iter_mut().for_each(|s| remap(s, moved)),
            // (A block is its entry in the props section, which stays.)
            _ => {}
        }
    }
}

/// The draw item of a generated node: a model and nothing else.
fn generated(node: &GenNode, model: Option<(ModelId, String)>, lod: Vec<LodItem>) -> DrawItem {
    DrawItem {
        owner: Vec::new(),
        name: node.name.clone(),
        tags: Vec::new(),
        matrix: node.matrix,
        model,
        params: node.params,
        material: node.material.clone(),
        sprite: None,
        collider: None,
        lod,
        sound: None,
        cell: node.cell,
        vis: None,
        receiver: None,
        glow: None,
        light: None,
        particles: None,
        camera: None,
        character: None,
        anim_graph: None,
        from_prefab: false,
        semantic: [0; 4],
        semantic_names: Default::default(),
        outline: None,
        props: None,
        more_props: Vec::new(),
        surfaces: Vec::new(),
        liquid: None,
        toon: None,
        surface: node.surface,
        sets: Vec::new(),
        alpha_cutoff: node.alpha_cutoff,
        art: None,
    }
}

/// The asset groups of a product: a product of one cell loads with that
/// cell's first group, any other with its scene's own.
pub fn groups_for(
    manifest: &Manifest,
    scene_logical: &str,
    cell_groups: &[Vec<String>],
    cell: Option<u8>,
) -> Vec<String> {
    let first = cell
        .filter(|&c| c != NO_CELL)
        .and_then(|c| cell_groups.get(c as usize))
        .and_then(|g| g.first());
    match first {
        Some(g) if g == crate::groups::BOOT => Vec::new(),
        Some(g) => vec![g.clone()],
        None => manifest.bundles_of(scene_logical),
    }
}

/// What every bake calls: resolve the scene `file` of `project`, make its
/// products, apply them and write the TSCN. `grade`: a console's
/// `bake_grading` LUT. Any warning or product problem is an error.
pub fn bake_scene(
    project: &Path,
    file: &str,
    req: &Request<'_>,
    grade: Option<&trino_core::Lut<'_>>,
) -> Result<(Vec<u8>, Products), String> {
    let (scene, mut resolved) = resolve_scene(project, file, req.lib, req.target, grade)?;
    let products = generate(&resolved, req);
    let blob = write_tscn(file, &scene, &mut resolved, &products)?;
    Ok((blob, products))
}

/// The scene `file` of `project`, graded, and resolved for `target`.
pub(crate) fn resolve_scene(
    project: &Path,
    file: &str,
    lib: &Library,
    target: Target,
    grade: Option<&trino_core::Lut<'_>>,
) -> Result<(trino_scene::Scene, Resolved), String> {
    let mut scene = trino_scene::Scene::load(&project.join(file))?;
    if let Some(lut) = grade {
        scene.environment = scene.environment.graded(lut);
    }
    let resolved = trino_scene::resolve_for(&scene, lib, 0.0, target);
    Ok((scene, resolved))
}

/// [`apply`], and what each item of the result draws as its mask: the id of
/// a `TPNM` blob of the products (PC, Web), for
/// [`Renderer::set_draw_mask`](trino_core::Renderer::set_draw_mask).
pub fn apply_with_masks(resolved: &mut Resolved, products: &Products) -> Vec<Option<u32>> {
    let mask =
        |blob: usize| (products.blobs.get(blob)).and_then(|b| (b.format == "TPNM").then_some(b.id));
    // By item, as the items are now.
    let mut masks = vec![None; resolved.items.len()];
    let mut dropped = vec![false; resolved.items.len()];
    for (index, edit) in &products.edits {
        let i = *index as usize;
        match edit {
            Edit::Mask { blob } if i < masks.len() => masks[i] = mask(*blob),
            Edit::Drop if i < dropped.len() => dropped[i] = true,
            _ => {}
        }
    }
    let mut gone = dropped.iter();
    masks.retain(|_| gone.next() != Some(&true));
    apply(resolved, products);
    // The generated nodes follow the items, as `apply` appended them.
    masks.extend(drawn(products).map(|n| n.blob.and_then(mask)));
    masks
}

/// The `PNTM` chunk: (node, mask blob) of every painted node, ascending by
/// node.
fn mask_chunk(resolved: &Resolved, masks: &[Option<u32>]) -> Vec<u8> {
    let mut out = Vec::new();
    let exported = resolved
        .items
        .iter()
        .zip(masks)
        .filter(|(i, _)| i.exported());
    for (node, (_, mask)) in exported.enumerate() {
        if let Some(blob) = mask {
            out.extend_from_slice(&(node as u32).to_le_bytes());
            out.extend_from_slice(&blob.to_le_bytes());
        }
    }
    out
}

/// [`apply`], and the chunks its TSCN takes with it: the products' own, and
/// `PNTM` where a node is painted.
pub fn apply_chunked(resolved: &mut Resolved, products: &Products) -> Chunks {
    let mut chunks = products.chunks.clone();
    let masks = apply_with_masks(resolved, products);
    let painted = mask_chunk(resolved, &masks);
    if !painted.is_empty() {
        chunks.insert(*b"PNTM", painted);
    }
    chunks
}

/// Apply the products and write the TSCN of a [`resolve_scene`].
pub(crate) fn write_tscn(
    file: &str,
    scene: &trino_scene::Scene,
    resolved: &mut Resolved,
    products: &Products,
) -> Result<Vec<u8>, String> {
    if let Some(p) = products.problems.first() {
        return Err(format!("scene `{file}`: {}", p.message));
    }
    let chunks = apply_chunked(resolved, products);
    let (blob, warnings) = trino_scene::bake::to_tscn_of(scene, resolved, &chunks);
    match warnings.first() {
        Some(w) => Err(format!("scene `{file}`: {w}")),
        None => Ok(blob),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::Scene;

    #[test]
    fn a_drop_that_would_lose_something_is_a_problem() {
        let scene = Scene::from_ron(
            r#"(version: 18, name: "s", entities: [
                (name: "plain", static: true),
                (name: "solid", static: true, collider: Some((shape: Box(size: (1.0, 1.0, 1.0))))),
                (name: "free"),
            ])"#,
        )
        .unwrap();
        let resolved = trino_scene::resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        let mut p = Products {
            edits: vec![(0, Edit::Drop), (1, Edit::Drop), (2, Edit::Drop)],
            ..Products::default()
        };
        finish(&mut p, &resolved);
        let said: Vec<&str> = p.problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            said,
            [
                "solid: a scene product drops it, but it has a collider",
                "free: a scene product drops it, but it is not `static`",
            ]
        );
        assert_eq!(p.problems[0].owner, vec![1]);
        let edits: Vec<&Edit> = p.edits.iter().map(|(_, e)| e).collect();
        assert_eq!(edits, [&Edit::Drop, &Edit::NoModel, &Edit::NoModel]);
    }
}
