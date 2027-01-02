//! Foliage patches: the `TFOL` blob a scene's bake writes (issue #374,
//! ADR 0130) and its reader, without allocation.
//!
//! A scatter places thousands of plants. The blob groups them into
//! [`PATCH_SIZE`] squares, each with its bounds (so a whole patch out of view
//! is dropped before any of its plants is read) and one run of plants per species, ordered by rank: drawing the
//! first `k` of a run keeps an even share of it at a distance.
//!
//! Little endian:
//!
//! ```text
//! 0   "TFOL"
//! 4   u16 version, u16 species count
//! 8   u32 patch count, u32 run count, u32 plant count
//! 20  f32 patch size, metres
//! 24  species  n × 8:  u32 model id, u8 wind (/255), u8 casts a shadow, u16 reach (/64 m)
//!     patches  p × 40: i32 x, i32 z, f32 min[3], f32 max[3], u32 first run, u32 run count
//!     runs     r × 12: u16 species, u16 zero, u32 first plant, u32 count
//!     plants   i × 16: u16 pos[3] within the patch bounds, i8 up[2]
//!                      (octahedral), u16 yaw (turns), u16 scale (1/4096),
//!                      u8 tint[3], u8 rank
//! ```

use crate::BlobId;
use crate::math::Color;
use crate::math3d::{self, Quat, to_i32};
use crate::render::{Instance, ModelId, ModelParams, Renderer};
use crate::shadow::ShadowCast;
use crate::{Mat34, Vec3};

pub const TFOL_MAGIC: &[u8; 4] = b"TFOL";
pub const TFOL_VERSION: u16 = 1;
/// Side of a patch on the XZ plane, metres.
pub const PATCH_SIZE: f32 = 8.0;
pub const HEADER_BYTES: usize = 24;
pub const SPECIES_BYTES: usize = 8;
pub const PATCH_BYTES: usize = 40;
pub const RUN_BYTES: usize = 12;
pub const PLANT_BYTES: usize = 16;
/// Most species a blob names.
pub const MAX_SPECIES: usize = 16;
/// Steps of a species' reach per metre.
pub const REACH_STEPS: f32 = 64.0;
/// Steps of a plant's scale per 1.0.
pub const SCALE_STEPS: f32 = 4096.0;

/// Why a blob is not a `TFOL`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FoliageError {
    /// Shorter than its header, or not the size its counts say.
    Size,
    Magic,
    Version,
    /// A run or a patch points past its table, or names no species.
    Range,
    /// A float that is not finite, or bounds the wrong way round.
    Value,
}

/// A parsed `TFOL`.
#[derive(Clone, Copy, Debug)]
pub struct Foliage<'a> {
    species: &'a [u8],
    patches: &'a [u8],
    runs: &'a [u8],
    plants: &'a [u8],
    patch_size: f32,
}

/// One species of a blob.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Species {
    pub model: ModelId,
    /// How much the wind moves it, 0..=255.
    pub wind: u8,
    /// The farthest a plant of it gets from its root, metres: what a patch's
    /// box of roots grows by to hold its plants.
    pub reach: f32,
    /// Its plants cast shadows ([`Foliage::draw`]).
    pub shadow: bool,
}

/// The 8 bytes of a species: `reach` at its largest scale and widest, rounded
/// up.
pub fn pack_species(model: u32, wind: f32, reach: f32, shadow: bool) -> [u8; SPECIES_BYTES] {
    let mut out = [0u8; SPECIES_BYTES];
    out[0..4].copy_from_slice(&model.to_le_bytes());
    out[4] = to_i32(wind.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    out[5] = u8::from(shadow);
    let steps = reach.max(0.0) * REACH_STEPS;
    let whole = to_i32(steps);
    let up = whole + i32::from((whole as f32) < steps);
    out[6..8].copy_from_slice(&(up.clamp(0, u16::MAX as i32) as u16).to_le_bytes());
    out
}

/// One patch.
#[derive(Clone, Copy, Debug)]
pub struct Patch<'a> {
    /// Its square on the XZ plane, in patches.
    pub x: i32,
    pub z: i32,
    /// The box of its plants' roots.
    pub min: Vec3,
    pub max: Vec3,
    runs: &'a [u8],
    plants: &'a [u8],
}

/// The plants of one species in one patch.
#[derive(Clone, Copy, Debug)]
pub struct Run<'a> {
    pub species: u16,
    plants: &'a [u8],
    min: Vec3,
    max: Vec3,
}

/// One plant.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plant {
    pub pos: Vec3,
    /// Its up axis, unit.
    pub up: Vec3,
    /// Turn about its up axis, 1/65536 of a turn.
    pub yaw: u16,
    pub scale: f32,
    /// Multiplies the model's colors.
    pub tint: Color,
    /// The top byte of its cell's hash: low ranks stay at a distance.
    pub rank: u8,
}

impl Plant {
    /// Its model matrix: turned about Y, then tipped to `up`, scaled, at
    /// `pos`.
    pub fn matrix(&self) -> Mat34 {
        self.matrix_sized(1.0, 1.0)
    }

    /// [`matrix`](Self::matrix) with the scale multiplied by `tall`, and by
    /// `wide` too across its own X and Z.
    pub fn matrix_sized(&self, wide: f32, tall: f32) -> Mat34 {
        let turn = self.yaw as f32 / 65536.0 * core::f32::consts::TAU;
        let q = Quat::from_to(Vec3::new(0.0, 1.0, 0.0), self.up)
            * Quat::angle_axis(turn, Vec3::new(0.0, 1.0, 0.0));
        let s = self.scale * tall;
        Mat34::from_trs(self.pos, q, Vec3::new(s * wide, s, s * wide))
    }
}

/// Side of the band of ranks over which a plant shrinks away, out of 256.
pub const RANK_BAND: f32 = 16.0;
/// Most a thinned plant widens.
pub const MAX_WIDEN: f32 = 2.0;
/// Plants sent in one instanced draw.
const BATCH: usize = 64;

/// Runs of one species handed to a renderer that keeps plants, in one call.
const RUNS: usize = 32;

/// The plants waiting for one instanced draw.
struct Waiting<'a, 'b> {
    foliage: &'a Foliage<'b>,
    batch: [Instance; BATCH],
    len: usize,
    species: u16,
}

impl Waiting<'_, '_> {
    fn push<R: Renderer + ?Sized>(&mut self, renderer: &mut R, species: u16, instance: Instance) {
        if self.species != species || self.len == BATCH {
            self.flush(renderer);
            self.species = species;
        }
        self.batch[self.len] = instance;
        self.len += 1;
    }

    fn flush<R: Renderer + ?Sized>(&mut self, renderer: &mut R) {
        let batch = &self.batch[..core::mem::take(&mut self.len)];
        let Some(s) = self.foliage.species(self.species.into()) else {
            return;
        };
        if !batch.is_empty() {
            renderer.set_sway(f32::from(s.wind) / 255.0);
            let params = if s.shadow {
                &CASTING_PARAMS
            } else {
                &PLANT_PARAMS
            };
            renderer.draw_model_instances(s.model, batch, params);
        }
    }
}

/// How many of a blob's plants one view draws.
///
/// Up to `near` metres from the eye a share `density` of them; from there the
/// share falls, linearly, to `density * thin` at `far`, and the ones left
/// widen to keep the ground covered. Past `far` there is nothing. Every step
/// is continuous: a plant shrinks away as its rank leaves the share, so
/// walking back shows no line.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FoliageView {
    pub eye: Vec3,
    pub density: f32,
    pub near: f32,
    pub far: f32,
    pub thin: f32,
}

impl FoliageView {
    /// Full density to 12 m, a quarter of it at 60 m.
    pub fn new(eye: Vec3) -> Self {
        FoliageView {
            eye,
            density: 1.0,
            near: 12.0,
            far: 60.0,
            thin: 0.25,
        }
    }

    /// [`new`](Self::new) with a quality preset's plant density and LOD bias.
    pub fn with_quality(eye: Vec3, q: &crate::quality::QualitySettings) -> Self {
        let v = Self::new(eye);
        FoliageView {
            density: q.foliage_density,
            near: q.lod_distance(v.near),
            far: q.lod_distance(v.far),
            ..v
        }
    }

    /// The share of the near density left `d` metres away.
    fn falloff(&self, d: f32) -> f32 {
        let t = ((d - self.near) / (self.far - self.near).max(1e-3)).clamp(0.0, 1.0);
        1.0 + (self.thin - 1.0) * t
    }

    /// How a plant of rank `rank` (`0..=255`) `d` metres away is drawn: its
    /// factors `(wide, tall)` on its own scale, or `None` when it is not.
    pub fn plant(&self, d: f32, rank: u8) -> Option<(f32, f32)> {
        if d >= self.far {
            return None;
        }
        let falloff = self.falloff(d);
        let keep = (self.density * falloff).clamp(0.0, 1.0);
        // (At a share of 1 the highest rank is still whole.)
        let presence = (keep * (256.0 + RANK_BAND) - rank as f32) / RANK_BAND;
        // The last sixth of the way shrinks everything to nothing.
        let end = (self.far - d) / (self.far * (1.0 / 6.0)).max(1e-3);
        let size = presence.min(1.0) * end.min(1.0);
        if size <= 0.0 {
            return None;
        }
        let widen = if falloff >= 1.0 {
            1.0
        } else if falloff < 1.0 / (MAX_WIDEN * MAX_WIDEN) {
            MAX_WIDEN
        } else {
            1.0 / math3d::sqrt(falloff)
        };
        Some((widen, size))
    }

    /// The least rank no plant at least `d` metres away is drawn with.
    /// (A renderer that keeps plants thins them as [`plant`](Self::plant)
    /// does: [`RANK_BAND`] and [`MAX_WIDEN`] are its constants too.)
    fn rank_limit(&self, d: f32) -> f32 {
        (self.density * self.falloff(d)).clamp(0.0, 1.0) * (256.0 + RANK_BAND)
    }
}

/// From `eye` to the nearest point of the box `min..max`.
fn distance_to_box(eye: Vec3, min: Vec3, max: Vec3) -> f32 {
    let at = |v: f32, lo: f32, hi: f32| v - v.clamp(lo.min(hi), hi.max(lo));
    let d = Vec3::new(
        at(eye.x, min.x, max.x),
        at(eye.y, min.y, max.y),
        at(eye.z, min.z, max.z),
    );
    math3d::sqrt(d.dot(d))
}

impl Foliage<'_> {
    /// The models its species are, which must be loaded to draw it.
    pub fn models(&self) -> impl Iterator<Item = ModelId> + '_ {
        (0..self.species_count()).filter_map(|i| self.species(i).map(|s| s.model))
    }

    /// Each instance `view` draws, patch by patch and species by species:
    /// `f(species, instance)`.
    pub fn visit(&self, view: &FoliageView, f: impl FnMut(u16, Instance)) {
        self.visit_stepped(view, |_| 0.0, f);
    }

    /// [`visit`](Self::visit) with each species' sizes moving in the step
    /// `step` gives it (0: as they are), rounded up: how [`draw`](Self::draw)
    /// sizes the ones that cast (see [`Renderer::plant_size_step`]).
    pub fn visit_stepped(
        &self,
        view: &FoliageView,
        step: impl Fn(u16) -> f32,
        mut f: impl FnMut(u16, Instance),
    ) {
        for patch in self.patches() {
            visit_patch(&patch, view, &step, &mut f);
        }
    }

    /// The box that holds `patch`'s plants: its box of roots, grown by the
    /// reach of the species in it.
    pub fn patch_box(&self, patch: &Patch<'_>) -> (Vec3, Vec3) {
        let reach = patch.runs().fold(0.0f32, |most, run| {
            let of = self.species(run.species.into()).map_or(0.0, |s| s.reach);
            if of > most { of } else { most }
        });
        let grow = Vec3::new(reach, reach, reach);
        (patch.min - grow, patch.max + grow)
    }

    /// Draw what `view` sees with instanced draws of [`PLANT_PARAMS`], each
    /// species swaying by its wind share (see [`Renderer::set_sway`]; left at
    /// 0). A patch outside the renderer's camera
    /// ([`Renderer::box_in_view`]) is dropped whole, but for its species
    /// that cast shadows, which may fall into view. Returns the plants sent.
    ///
    /// A species with [`Species::shadow`] casts its own shape
    /// ([`ShadowCast::Auto`] with no blob): into the shadow map, or flat on
    /// the game's receivers on the planar tier (a few bushes, not a lawn:
    /// one shadow draw per plant), and nothing on the blob tier. The
    /// consoles draw merged patches, which cast none.
    pub fn draw<R: Renderer + ?Sized>(&self, renderer: &mut R, view: &FoliageView) -> u32 {
        self.draw_under(renderer, view, None)
    }

    /// [`draw`](Self::draw) with every plant placed under `world`, for a
    /// view that shows the scene moved or scaled.
    pub fn draw_under<R: Renderer + ?Sized>(
        &self,
        renderer: &mut R,
        view: &FoliageView,
        world: Option<&Mat34>,
    ) -> u32 {
        let mut waiting = Waiting {
            foliage: self,
            batch: [Instance::new(Mat34::IDENTITY); BATCH],
            len: 0,
            species: 0,
        };
        let casts = |i: u16| self.species(i.into()).is_some_and(|s| s.shadow);
        // The species that cast move in size by steps (never kept ones).
        let step = renderer.plant_size_step();
        // Where the renderer may keep plants (they stand where the blob
        // says), the species that cast nothing go run by run.
        let keeps = world.is_none();
        let mut drawn = 0;
        if keeps {
            for index in 0..self.species_count() {
                drawn += self.draw_runs(renderer, view, index, &mut waiting);
            }
        }
        for patch in self.patches() {
            let (mut min, mut max) = self.patch_box(&patch);
            if let Some(world) = world {
                (min, max) = moved_box(world, min, max);
            }
            let seen = renderer.box_in_view(min, max);
            if !seen && !patch.runs().any(|r| casts(r.species)) {
                continue;
            }
            let Some(limit) = patch_limit(&patch, view) else {
                continue;
            };
            for run in patch.runs() {
                if (keeps && !casts(run.species)) || (!seen && !casts(run.species)) {
                    continue;
                }
                visit_run(
                    &run,
                    run.shown(limit),
                    view,
                    if casts(run.species) { step } else { 0.0 },
                    &mut |species, mut instance| {
                        if let Some(world) = world {
                            instance.matrix = world.mul(&instance.matrix);
                        }
                        waiting.push(renderer, species, instance);
                        drawn += 1;
                    },
                );
            }
        }
        waiting.flush(renderer);
        renderer.set_sway(0.0);
        drawn
    }

    /// The runs of species `index` in view, [`RUNS`] at a time to
    /// [`Renderer::draw_plant_runs`]; plant by plant through `waiting` where
    /// it keeps none. Nothing for a species that casts shadows.
    fn draw_runs<R: Renderer + ?Sized>(
        &self,
        renderer: &mut R,
        view: &FoliageView,
        index: usize,
        waiting: &mut Waiting<'_, '_>,
    ) -> u32 {
        let Some(species) = self.species(index).filter(|s| !s.shadow) else {
            return 0;
        };
        let mut drawn = 0;
        let mut send = |renderer: &mut R, runs: &[PlantRun<'_>]| {
            // (What waits was drawn under another species' sway.)
            waiting.flush(renderer);
            renderer.set_sway(f32::from(species.wind) / 255.0);
            if renderer.draw_plant_runs(runs) {
                drawn += runs.iter().map(|r| r.count).sum::<u32>();
                return;
            }
            for r in runs {
                r.visit(|instance| {
                    waiting.push(renderer, r.run.species, instance);
                    drawn += 1;
                });
            }
        };
        let mut runs: Option<[PlantRun<'_>; RUNS]> = None;
        let mut len = 0;
        for patch in self.patches() {
            // (A blob may hold more than one run of a species in a patch.)
            let mine = || patch.runs().filter(|r| usize::from(r.species) == index);
            let (min, max) = self.patch_box(&patch);
            if mine().next().is_none() || !renderer.box_in_view(min, max) {
                continue;
            }
            let Some(limit) = patch_limit(&patch, view) else {
                continue;
            };
            let grow = Vec3::new(species.reach, species.reach, species.reach);
            for run in mine() {
                let count = run.shown(limit);
                if count == 0 {
                    continue;
                }
                let run = PlantRun {
                    model: species.model,
                    run,
                    count,
                    min: patch.min - grow,
                    max: patch.max + grow,
                    reach: species.reach,
                    view: *view,
                };
                runs.get_or_insert([run; RUNS])[len] = run;
                len += 1;
                if len == RUNS {
                    if let Some(runs) = &runs {
                        send(renderer, runs);
                    }
                    len = 0;
                }
            }
        }
        if let Some(runs) = runs.as_ref().filter(|_| len > 0) {
            send(renderer, &runs[..len]);
        }
        drawn
    }
}

/// Each plant of `patch` that `view` draws, as an instance.
fn visit_patch(
    patch: &Patch<'_>,
    view: &FoliageView,
    step: &impl Fn(u16) -> f32,
    f: &mut impl FnMut(u16, Instance),
) {
    let Some(limit) = patch_limit(patch, view) else {
        return;
    };
    for run in patch.runs() {
        visit_run(&run, run.shown(limit), view, step(run.species), f);
    }
}

/// The least rank none of `patch`'s plants is drawn with; `None` when the
/// whole patch is past `view`'s end.
fn patch_limit(patch: &Patch<'_>, view: &FoliageView) -> Option<f32> {
    let nearest = distance_to_box(view.eye, patch.min, patch.max);
    (nearest < view.far).then(|| view.rank_limit(nearest))
}

/// Each of `run`'s first `count` plants ([`Run::shown`]) that `view` draws,
/// as an instance.
fn visit_run(
    run: &Run<'_>,
    count: u32,
    view: &FoliageView,
    step: f32,
    f: &mut impl FnMut(u16, Instance),
) {
    for plant in run.plants().take(count as usize) {
        let to = plant.pos - view.eye;
        let d = math3d::sqrt(to.dot(to));
        if let Some((wide, tall)) = view.plant(d, plant.rank) {
            let (wide, tall) = (stepped_up(wide, step), stepped_up(tall, step));
            let mut instance = Instance::new(plant.matrix_sized(wide, tall));
            instance.tint = plant.tint;
            f(run.species, instance);
        }
    }
}

/// One species' plants of one patch, for a renderer that keeps them
/// ([`Renderer::draw_plant_runs`]).
#[derive(Clone, Copy, Debug)]
pub struct PlantRun<'a> {
    pub model: ModelId,
    pub run: Run<'a>,
    /// The first `count` plants are all that `view` may show (each is still
    /// thinned by its own distance).
    pub count: u32,
    /// The patch's box of roots, grown by [`reach`](Self::reach): what
    /// holds the run's plants (the wind aside).
    pub min: Vec3,
    pub max: Vec3,
    /// [`Species::reach`] of its species.
    pub reach: f32,
    pub view: FoliageView,
}

impl PlantRun<'_> {
    /// Each instance of the run that `view` draws, as [`Foliage::visit`]
    /// gives them: for the runs a renderer keeps no copy of after all.
    pub fn visit(&self, mut f: impl FnMut(Instance)) {
        // (A kept run's species casts no shadow: no step.)
        visit_run(&self.run, self.count, &self.view, 0.0, &mut |_, i| f(i));
    }
}

/// `v` rounded up to a multiple of `step` (0: `v`).
fn stepped_up(v: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return v;
    }
    let n = (v / step) as u32;
    (n + u32::from((n as f32) * step < v)) as f32 * step
}

/// The box around `min..max` placed by `world`.
fn moved_box(world: &Mat34, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let mut out = (world.transform_point(min), world.transform_point(min));
    for i in 1..8 {
        let p = world.transform_point(corner(min, max, i));
        out.0 = Vec3::new(out.0.x.min(p.x), out.0.y.min(p.y), out.0.z.min(p.z));
        out.1 = Vec3::new(out.1.x.max(p.x), out.1.y.max(p.y), out.1.z.max(p.z));
    }
    out
}

/// Corner `i` of a box: bit 0 takes `max.x`, bit 1 `max.y`, bit 2 `max.z`.
pub(crate) fn corner(min: Vec3, max: Vec3, i: u32) -> Vec3 {
    Vec3::new(
        if i & 1 == 0 { min.x } else { max.x },
        if i & 2 == 0 { min.y } else { max.y },
        if i & 4 == 0 { min.z } else { max.z },
    )
}

/// How a plant is drawn: both faces of its blades.
pub const PLANT_PARAMS: ModelParams = ModelParams {
    double_sided: true,
    ..ModelParams::DEFAULT
};

/// [`PLANT_PARAMS`] of a species that casts shadows.
pub const CASTING_PARAMS: ModelParams = ModelParams {
    shadow: ShadowCast::Auto { blob_radius: 0.0 },
    ..PLANT_PARAMS
};

/// A scene's plants as exported code names them (`scene export`'s `PLANTS`):
/// what [`draw_plants`] draws.
#[derive(Clone, Copy, Debug)]
pub struct PlantList<'a> {
    /// The `TFOL` blobs of its areas.
    pub blobs: &'a [BlobId],
    /// The exterior room's cell, where plants grow
    /// ([`NO_CELL`](crate::vis::NO_CELL) in a scene without rooms).
    pub cell: u8,
}

/// Draw the plants of an exported scene as `view` sees them, after its nodes:
/// `blob` answers a blob's bytes (from `Platform::blob` for boot's, from
/// `Platform::group_blob`, which covers boot too, for a scene in an asset
/// group: copy what `render` needs once the group is loaded), and `visible` is the
/// cells drawn ([`Visibility::visible`](crate::vis::Visibility::visible); all
/// of them: `u64::MAX`). Returns the plants sent; allocates nothing.
///
/// The consoles' plants are merged patches, which are nodes of the scene:
/// there this does nothing.
pub fn draw_plants<'a, R: Renderer + ?Sized>(
    renderer: &mut R,
    view: &FoliageView,
    plants: &PlantList,
    visible: u64,
    blob: impl FnMut(BlobId) -> Option<&'a [u8]>,
) -> u32 {
    let ids = plants.blobs.iter().copied();
    draw_blobs(renderer, view, ids, plants.cell, visible, blob)
}

/// The plants of the blobs `ids`, which grow in `cell`.
fn draw_blobs<'a, R: Renderer + ?Sized>(
    renderer: &mut R,
    view: &FoliageView,
    ids: impl Iterator<Item = BlobId>,
    cell: u8,
    visible: u64,
    mut blob: impl FnMut(BlobId) -> Option<&'a [u8]>,
) -> u32 {
    // (Keep the instancing of plants out of the consoles' images.)
    if cfg!(any(target_os = "none", target_os = "horizon")) || !crate::vis::in_view(cell, visible) {
        return 0;
    }
    ids.filter_map(|id| Foliage::parse(blob(id)?).ok())
        .map(|plants| plants.draw(renderer, view))
        .sum()
}

impl crate::scene::BakedScene {
    /// [`draw_plants`] of a baked scene: the blobs its `FOLI` chunk names,
    /// in its exterior room.
    pub fn draw_plants<'a, R: Renderer + ?Sized>(
        &self,
        renderer: &mut R,
        view: &FoliageView,
        visible: u64,
        blob: impl FnMut(BlobId) -> Option<&'a [u8]>,
    ) -> u32 {
        // (As in `draw_blobs`: no walk of the nodes either.)
        if cfg!(any(target_os = "none", target_os = "horizon")) {
            return 0;
        }
        let Some(ids) = self.chunk(FOLI_TAG).and_then(foli_ids) else {
            return 0;
        };
        let exterior = (self.nodes())
            .find(|n| {
                n.vis
                    .is_some_and(|v| v.flags().has(crate::vis::VisFlags::EXTERIOR))
            })
            .map_or(crate::vis::NO_CELL, |n| n.cell);
        draw_blobs(renderer, view, ids.map(BlobId), exterior, visible, blob)
    }
}

/// The tag of the TSCN chunk that names a scene's foliage blobs.
pub const FOLI_TAG: [u8; 4] = *b"FOLI";

/// The blob ids a `FOLI` chunk names: `u32 count`, then that many `u32`.
/// `None` when its size and count disagree. A game draws a baked scene's
/// plants with [`BakedScene::draw_plants`](crate::scene::BakedScene::draw_plants).
pub fn foli_ids(chunk: &[u8]) -> Option<impl Iterator<Item = u32> + '_> {
    let (count, ids) = chunk.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    let (ids, rest) = ids.as_chunks::<4>();
    (ids.len() == count && rest.is_empty()).then(|| ids.iter().map(|b| u32::from_le_bytes(*b)))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(b, at))
}

fn vec_at(b: &[u8], at: usize) -> Vec3 {
    Vec3::new(f32_at(b, at), f32_at(b, at + 4), f32_at(b, at + 8))
}

/// `1/127` steps of one octahedral component.
fn oct_byte(v: f32) -> u8 {
    let v = v.clamp(-1.0, 1.0);
    to_i32(v * 127.0 + if v < 0.0 { -0.5 } else { 0.5 }) as i8 as u8
}

fn sign(v: f32) -> f32 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

/// A unit vector as two bytes: an octahedron folded with +Y at the centre, so
/// straight up is `(0, 0)` exactly.
pub fn pack_up(up: Vec3) -> [u8; 2] {
    let l = up.x.abs() + up.y.abs() + up.z.abs();
    if l.is_nan() || l <= 0.0 {
        return [0, 0];
    }
    let (mut x, mut z) = (up.x / l, up.z / l);
    if up.y < 0.0 {
        (x, z) = ((1.0 - z.abs()) * sign(x), (1.0 - x.abs()) * sign(z));
    }
    [oct_byte(x), oct_byte(z)]
}

pub fn unpack_up(b: [u8; 2]) -> Vec3 {
    if b == [0, 0] {
        // Exact, where normalizing would not be.
        return Vec3::new(0.0, 1.0, 0.0);
    }
    let of = |b: u8| (b as i8 as f32 / 127.0).max(-1.0);
    let (mut x, mut z) = (of(b[0]), of(b[1]));
    let y = 1.0 - x.abs() - z.abs();
    if y < 0.0 {
        (x, z) = ((1.0 - z.abs()) * sign(x), (1.0 - x.abs()) * sign(z));
    }
    Vec3::new(x, y, z).normalized()
}

/// A position quantized within `lo..=hi`.
fn quantize(v: f32, lo: f32, hi: f32) -> u16 {
    let span = hi - lo;
    if span.is_nan() || span <= 0.0 {
        return 0;
    }
    let t = (v - lo) / span;
    let t = t.clamp(0.0, 1.0);
    to_i32(t * 65535.0 + 0.5) as u16
}

fn dequantize(q: u16, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * (q as f32 / 65535.0)
}

/// A scale in 1/4096 steps.
fn quantize_scale(s: f32) -> u16 {
    let v = to_i32(s * SCALE_STEPS + 0.5);
    v.clamp(0, u16::MAX as i32) as u16
}

/// The 16 bytes of a plant in a patch whose roots span `bounds`.
pub fn pack_plant(
    bounds: (Vec3, Vec3),
    pos: Vec3,
    up: Vec3,
    yaw: u16,
    scale: f32,
    tint: [u8; 3],
    rank: u8,
) -> [u8; PLANT_BYTES] {
    let (min, max) = bounds;
    let mut out = [0u8; PLANT_BYTES];
    out[0..2].copy_from_slice(&quantize(pos.x, min.x, max.x).to_le_bytes());
    out[2..4].copy_from_slice(&quantize(pos.y, min.y, max.y).to_le_bytes());
    out[4..6].copy_from_slice(&quantize(pos.z, min.z, max.z).to_le_bytes());
    out[6..8].copy_from_slice(&pack_up(up));
    out[8..10].copy_from_slice(&yaw.to_le_bytes());
    out[10..12].copy_from_slice(&quantize_scale(scale).to_le_bytes());
    out[12..15].copy_from_slice(&tint);
    out[15] = rank;
    out
}

fn unpack_plant(b: &[u8], min: Vec3, max: Vec3) -> Plant {
    Plant {
        pos: Vec3::new(
            dequantize(u16_at(b, 0), min.x, max.x),
            dequantize(u16_at(b, 2), min.y, max.y),
            dequantize(u16_at(b, 4), min.z, max.z),
        ),
        up: unpack_up([b[6], b[7]]),
        yaw: u16_at(b, 8),
        scale: u16_at(b, 10) as f32 / SCALE_STEPS,
        tint: Color::rgba(b[12], b[13], b[14], 255),
        rank: b[15],
    }
}

impl<'a> Foliage<'a> {
    /// Check a blob whole: counts, sizes, every range and every bound. What
    /// [`Foliage`] then reads cannot go out of it.
    pub fn parse(data: &'a [u8]) -> Result<Foliage<'a>, FoliageError> {
        if data.len() < HEADER_BYTES {
            return Err(FoliageError::Size);
        }
        if &data[..4] != TFOL_MAGIC {
            return Err(FoliageError::Magic);
        }
        if u16_at(data, 4) != TFOL_VERSION {
            return Err(FoliageError::Version);
        }
        let species = u16_at(data, 6) as usize;
        if species > MAX_SPECIES {
            return Err(FoliageError::Range);
        }
        let (patches, runs, plants) = (u32_at(data, 8), u32_at(data, 12), u32_at(data, 16));
        let patch_size = f32_at(data, 20);
        if !(patch_size > 0.0 && patch_size < f32::MAX) {
            return Err(FoliageError::Value);
        }
        // (u64: the counts come from the file, a u32 product can wrap.)
        let sizes = [
            species as u64 * SPECIES_BYTES as u64,
            patches as u64 * PATCH_BYTES as u64,
            runs as u64 * RUN_BYTES as u64,
            plants as u64 * PLANT_BYTES as u64,
        ];
        if HEADER_BYTES as u64 + sizes.iter().sum::<u64>() != data.len() as u64 {
            return Err(FoliageError::Size);
        }
        let mut rest = &data[HEADER_BYTES..];
        let mut table = |n: u64| {
            let (t, r) = rest.split_at(n as usize);
            rest = r;
            t
        };
        let out = Foliage {
            species: table(sizes[0]),
            patches: table(sizes[1]),
            runs: table(sizes[2]),
            plants: table(sizes[3]),
            patch_size,
        };
        // (Each plant is one run's and each run one patch's, in order, as the
        // bake writes them: drawing a file costs no more than its size.)
        let mut next = 0u64;
        for r in out.runs.as_chunks::<RUN_BYTES>().0 {
            let first = u64::from(u32_at(r, 4));
            let end = first + u64::from(u32_at(r, 8));
            if u16_at(r, 0) as usize >= species || first < next || end > u64::from(plants) {
                return Err(FoliageError::Range);
            }
            next = end;
        }
        let mut next = 0u64;
        for p in out.patches.as_chunks::<PATCH_BYTES>().0 {
            let (min, max) = (vec_at(p, 8), vec_at(p, 20));
            let ordered = min.x <= max.x && min.y <= max.y && min.z <= max.z;
            let finite = [min.x, min.y, min.z, max.x, max.y, max.z]
                .iter()
                .all(|v| v.is_finite());
            if !(ordered && finite) {
                return Err(FoliageError::Value);
            }
            let first = u64::from(u32_at(p, 32));
            let end = first + u64::from(u32_at(p, 36));
            if first < next || end > u64::from(runs) {
                return Err(FoliageError::Range);
            }
            next = end;
        }
        Ok(out)
    }

    pub fn patch_size(&self) -> f32 {
        self.patch_size
    }

    pub fn species_count(&self) -> usize {
        self.species.len() / SPECIES_BYTES
    }

    pub fn species(&self, i: usize) -> Option<Species> {
        let at = i.checked_mul(SPECIES_BYTES)?;
        let b = self.species.get(at..at + SPECIES_BYTES)?;
        Some(Species {
            model: ModelId(u32_at(b, 0)),
            wind: b[4],
            reach: f32::from(u16_at(b, 6)) / REACH_STEPS,
            shadow: b[5] != 0,
        })
    }

    pub fn patch_count(&self) -> usize {
        self.patches.len() / PATCH_BYTES
    }

    /// The plants of every patch.
    pub fn plant_count(&self) -> usize {
        self.plants.len() / PLANT_BYTES
    }

    pub fn patches(&self) -> impl Iterator<Item = Patch<'a>> + 'a {
        let (runs, plants) = (self.runs, self.plants);
        self.patches
            .as_chunks::<PATCH_BYTES>()
            .0
            .iter()
            .map(move |p| {
                let first = u32_at(p, 32) as usize * RUN_BYTES;
                let end = first + u32_at(p, 36) as usize * RUN_BYTES;
                Patch {
                    x: u32_at(p, 0) as i32,
                    z: u32_at(p, 4) as i32,
                    min: vec_at(p, 8),
                    max: vec_at(p, 20),
                    runs: &runs[first..end],
                    plants,
                }
            })
    }
}

impl<'a> Patch<'a> {
    pub fn runs(&self) -> impl Iterator<Item = Run<'a>> + 'a {
        let (plants, min, max) = (self.plants, self.min, self.max);
        self.runs.as_chunks::<RUN_BYTES>().0.iter().map(move |r| {
            let first = u32_at(r, 4) as usize * PLANT_BYTES;
            let end = first + u32_at(r, 8) as usize * PLANT_BYTES;
            Run {
                species: u16_at(r, 0),
                plants: &plants[first..end],
                min,
                max,
            }
        })
    }
}

impl<'a> Run<'a> {
    pub fn len(&self) -> usize {
        self.plants.len() / PLANT_BYTES
    }

    pub fn is_empty(&self) -> bool {
        self.plants.is_empty()
    }

    /// How many plants, from the first, have a rank below `limit` (a run is
    /// by rank).
    pub fn shown(&self, limit: f32) -> u32 {
        let (records, _) = self.plants.as_chunks::<PLANT_BYTES>();
        records.partition_point(|b| f32::from(b[PLANT_BYTES - 1]) < limit) as u32
    }

    /// What the run is made of, for a renderer to key what it keeps of it.
    pub fn content(&self) -> (&'a [u8], Vec3, Vec3) {
        (self.plants, self.min, self.max)
    }

    pub fn plant(&self, i: usize) -> Option<Plant> {
        let at = i.checked_mul(PLANT_BYTES)?;
        let b = self.plants.get(at..at + PLANT_BYTES)?;
        Some(unpack_plant(b, self.min, self.max))
    }

    /// Lowest rank first.
    pub fn plants(&self) -> impl Iterator<Item = Plant> + 'a {
        let (min, max) = (self.min, self.max);
        self.plants
            .as_chunks::<PLANT_BYTES>()
            .0
            .iter()
            .map(move |b| unpack_plant(b, min, max))
    }
}
