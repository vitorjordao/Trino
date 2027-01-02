//! The sun's cascades on the GPU (ADR 0135): which boxes are drawn again
//! this frame ([`Cache::plan`]) and the atlas they live in ([`Atlas`]).
//!
//! Every map is **kept**: its box is [`trino_core::shadow_cascades::KEEP_MARGIN`]
//! wider than its part of the view, so the camera moves inside it for a
//! while. A kept map is *stale* when the camera used half of that margin, the
//! sun turned at all, or a caster in its box changed; one stale map is drawn a
//! frame, the one drawn longest ago, so standing still draws none.
//!
//! What would show a wrong shadow is drawn at once: a map whose box no longer
//! holds its part of the view (a jump of the camera, a new setting), and one
//! of the first two over a changed caster that is in or near its own part (a
//! runner's shadow stays under its feet) or whose shadow, swept along the
//! light, crosses that part (a bird behind the camera under a low sun). A
//! stale map waits a frame after the last one beside such a draw. Every map is
//! drawn when most casters are gone, none of their model near where they were,
//! or most of those that stood still are (another level, even of the same
//! pieces), or the frame before planned none.
//!
//! Above the Low preset a map that **movers** cast into (casters that changed
//! in the last [`SETTLE`] frames) keeps the depth of the still ones in a
//! texture of its own. A frame in which only movers changed copies the
//! rectangles they touched now and last frame back into the atlas (the whole
//! map, once, when they add up to as much) and draws the movers over them,
//! whichever map it is; only a new box or a change among the still ones draws
//! the still ones again, and a mover that reaches past the box's near side
//! gets a new box at once.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use trino_core::Vec3;
use trino_core::math3d::Mat34;
use trino_core::render3d::{Camera3, Mesh};
use trino_core::shadow::{ShadowMapFit, ShadowSettings, box_fit, light_axes};
use trino_core::shadow_cascades::{MAX_CASCADES, Splits};

use super::shadow_map::{Draws, LightPass, MAP_FORMAT, MapUniform};
use super::{MapCaster, PcRenderer, Pull, Sink, geometry_state, own_triangles, world_triangles};

/// A turn of the sun a kept map may not show at all (about 3 degrees): drawn at once.
const TURN_LOST: f32 = 1.5e-3;

/// Frames a caster stays unchanged before it counts as still again: a walker
/// that pauses for less is still drawn over the still ones.
const SETTLE: u32 = 30;

/// Movers in one map past which, when they are no fewer than its still
/// casters, it keeps no still layer (ADR 0135): the layer then saves too
/// little to pay its copy (measured with 40 and 300 swaying bushes).
const FLOOD: usize = 32;

/// A mover's rectangle is that much wider than its sphere (a pose may reach
/// past it), and [`RECT_PAD`] texels more.
const RECT_GROW: f32 = 1.25;
const RECT_PAD: f32 = 4.0;

/// Texels of a map: x, y, width, height.
pub(super) type Rect = [u32; 4];

/// A caster as the plan sees it: its world sphere and a hash of all that its
/// triangles come from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub sphere: (Vec3, f32),
    /// What it is a copy of, for finding where it went.
    pub model: u32,
    pub state: u64,
}

/// What a frame's maps are made from, besides the casters and the camera's
/// place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Key {
    pub count: usize,
    /// Texels per side of one map.
    pub tile: u32,
    pub splits: Splits,
    /// The picture's, before any render scale: a scale's rounding must not
    /// drop the maps. (The field of view is left to [`used`]: a wider one
    /// grows the parts.)
    pub aspect: f32,
    /// [`ShadowSettings::normal_bias`]'s bits: it moves the casters'
    /// triangles.
    pub bias: u32,
    /// Maps with movers keep the still casters apart (above the Low preset).
    pub layers: bool,
}

/// The cascades a frame's picture reads.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CascadeFrame {
    pub splits: Splits,
    /// Texels per side of one map.
    pub tile: u32,
    /// Each map's box: drawn this frame or kept.
    pub fits: [ShadowMapFit; MAX_CASCADES],
    /// Bit `i`: map `i` is drawn this frame.
    pub redraw: u8,
    /// Bit `i`: map `i` is drawn from its still layer, movers over it.
    pub layered: u8,
    /// Bit `i`: map `i`'s still layer is drawn again first.
    pub statics: u8,
    /// [`trino_core::ShadowSettings::cascade_count`] (the splits').
    pub count: usize,
    /// The debug view: each map paints what reads it.
    pub paint: bool,
}

impl CascadeFrame {
    /// The maps drawn and kept this frame.
    pub fn drawn_and_kept(&self) -> (u32, u32) {
        let drawn = self.redraw.count_ones();
        (drawn, self.count as u32 - drawn)
    }
}

#[derive(Clone, Copy, Debug)]
struct Kept {
    fit: ShadowMapFit,
    /// The light's direction it was drawn for, unit.
    light: Vec3,
    /// What casts into it ([`casters_over`]); with a still layer, the still
    /// ones.
    casters: (u64, u32),
    /// The movers drawn over the still layer, and whether there is one.
    movers: (u64, u32),
    layered: bool,
    /// Too many movers for a layer ([`Cache::flooded`]).
    flooded: bool,
    /// The frame it was drawn.
    drawn: u64,
}

/// The kept maps' boxes, as the atlas holds them.
#[derive(Default)]
pub(super) struct Cache {
    key: Option<Key>,
    kept: [Option<Kept>; MAX_CASCADES],
    frame: u64,
    /// The renderer's frame the last plan was for.
    planned: u64,
    /// The plan that last drew a stale map.
    rotated: u64,
    /// That plan's casters, by state.
    last: Vec<Seen>,
    /// The states of those that were in the plan before it too: what stands
    /// still.
    still: Vec<u64>,
    /// The movers' states, with the frames since each came.
    young: HashMap<u64, u32>,
    /// Where the movers are drawn in each map of the atlas.
    rects: [Vec<Rect>; MAX_CASCADES],
    /// What this frame copies from each still layer.
    copies: [Vec<Rect>; MAX_CASCADES],
}

/// The casters that are in one list and not in the other (both sorted by
/// state): those that left, as they were, and those that came.
fn changes(last: &[Seen], now: &[Seen]) -> (Vec<Seen>, Vec<Seen>) {
    let (mut i, mut j) = (0, 0);
    let (mut left, mut came) = (Vec::new(), Vec::new());
    while i < last.len() || j < now.len() {
        match (last.get(i), now.get(j)) {
            (Some(a), Some(b)) if a.state == b.state => {
                i += 1;
                j += 1;
            }
            (Some(a), b) if b.is_none_or(|b| a.state < b.state) => {
                left.push(*a);
                i += 1;
            }
            (_, Some(b)) => {
                came.push(*b);
                j += 1;
            }
            _ => break,
        }
    }
    (left, came)
}

/// How many of `left` and of `came` have no successor: one of the same model
/// within two radii of it. A caster that moved or animated has one, a
/// level's does not.
fn unpaired(left: &[Seen], came: &mut [Seen]) -> (usize, usize) {
    let at = |s: &Seen| (s.model, s.sphere.0.x);
    came.sort_unstable_by(|a, b| a.model.cmp(&b.model).then(at(a).1.total_cmp(&at(b).1)));
    let mut used = vec![false; came.len()];
    let mut alone = 0;
    for l in left {
        let (p, reach) = (l.sphere.0, 2.0 * l.sphere.1);
        let from = came.partition_point(|c| {
            let (model, x) = at(c);
            model < l.model || (model == l.model && x < p.x - reach)
        });
        let found = (from..came.len())
            .take_while(|&i| at(&came[i]).0 == l.model && at(&came[i]).1 <= p.x + reach)
            .find(|&i| {
                let d = came[i].sphere.0 - p;
                !used[i] && d.dot(d) <= reach * reach
            });
        match found {
            Some(i) => used[i] = true,
            None => alone += 1,
        }
    }
    (alone, used.iter().filter(|u| !**u).count())
}

/// Whether a caster at view depth `z` of radius `r` is in or near cascade
/// `i`'s part of the view: within two radii, which holds the shadow at its
/// feet.
fn near_slice(splits: &Splits, i: usize, z: f32, r: f32) -> bool {
    z + 2.0 * r >= splits.start[i] && z - 2.0 * r <= splits.end[i]
}

/// Whether the shadow of the caster sphere `(p, r)`, swept along the light
/// `d`, crosses cascade `i`'s part of the view: the frustum between the
/// part's depths, each face `r` farther out. `view` is the camera's, `tan`
/// the tangents of its half angles.
fn falls_in_slice(
    view: &Mat34,
    (tx, ty): (f32, f32),
    splits: &Splits,
    i: usize,
    (p, r): (Vec3, f32),
    d: Vec3,
) -> bool {
    let (o, v) = (view.transform_point(p), view.transform_dir(d));
    let (sx, sy) = (r * (1.0 + tx * tx).sqrt(), r * (1.0 + ty * ty).sqrt());
    // Each face as `a + b·t >= 0` along the shadow's path.
    let faces = [
        (o.z - splits.start[i] + r, v.z),
        (splits.end[i] + r - o.z, -v.z),
        (o.z * tx - o.x + sx, v.z * tx - v.x),
        (o.z * tx + o.x + sx, v.z * tx + v.x),
        (o.z * ty - o.y + sy, v.z * ty - v.y),
        (o.z * ty + o.y + sy, v.z * ty + v.y),
    ];
    let (mut from, mut to) = (0.0f32, f32::INFINITY);
    for (a, b) in faces {
        if b > 0.0 {
            from = from.max(-a / b);
        } else if b < 0.0 {
            to = to.min(-a / b);
        } else if a < 0.0 {
            return false;
        }
    }
    from <= to
}

/// Whether the caster sphere `(p, pr)` is over the box `fit` of light axes
/// `axes`, and not wholly past it along the light: its shadow could land
/// inside.
pub(super) fn casts_into(fit: &ShadowMapFit, (p, pr): (Vec3, f32)) -> bool {
    let m = fit.matrix.transform_point(p);
    // The box's half size in the map's units: x and y span `radius`, z spans
    // `depth` from 0.
    let k = pr / fit.radius;
    m.x.abs() <= 1.0 + k && m.y.abs() <= 1.0 + k && m.z - pr / fit.depth <= 1.0
}

/// Whether a caster over the box `fit` reaches past its near side, where the
/// map's pass clips it off.
fn clipped_near(fit: &ShadowMapFit, (p, r): (Vec3, f32)) -> bool {
    casts_into(fit, (p, r)) && fit.matrix.transform_point(p).z < r / fit.depth
}

/// What to copy for the rectangles `rects` of a map whose tile is `whole`:
/// them, or the tile once where they add up to as much.
fn capped<'a>(rects: impl Iterator<Item = &'a Rect>, whole: Rect) -> Vec<Rect> {
    let rects: Vec<Rect> = rects.copied().collect();
    let texels = |r: &Rect| u64::from(r[2]) * u64::from(r[3]);
    if rects.iter().map(texels).sum::<u64>() >= texels(&whole) {
        vec![whole]
    } else {
        rects
    }
}

/// The casters over `fit` that `which` takes: a sum of their states
/// (whatever their order) and how many there are.
fn casters_over(fit: &ShadowMapFit, seen: &[Seen], which: impl Fn(u64) -> bool) -> (u64, u32) {
    seen.iter()
        .filter(|s| which(s.state) && casts_into(fit, s.sphere))
        .fold((0, 0), |(sum, n), s| (sum.wrapping_add(s.state), n + 1))
}

/// The texels of a `tile`² map of `fit` the caster sphere `(p, r)` may
/// cover, `pad` texels wider: none for one outside it.
fn rect(fit: &ShadowMapFit, tile: u32, (p, r): (Vec3, f32), pad: f32) -> Option<Rect> {
    let m = fit.matrix.transform_point(p);
    let k = r * RECT_GROW / fit.radius;
    let t = tile as f32;
    let texel = |v: f32| (v * 0.5 + 0.5) * t;
    let x0 = (texel(m.x - k) - pad).max(0.0).floor();
    let x1 = (texel(m.x + k) + pad).min(t).ceil();
    // The map's rows go down.
    let y0 = (texel(-m.y - k) - pad).max(0.0).floor();
    let y1 = (texel(-m.y + k) + pad).min(t).ceil();
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// How much of a map's margin the part of the view `(center, radius)`
/// has used: 0 in its middle, 1 at its edge, over 1 outside.
fn used(fit: &ShadowMapFit, (center, radius): (Vec3, f32)) -> f32 {
    let m = fit.matrix.transform_point(center);
    let slack = 1.0 - radius / fit.radius;
    if slack <= 0.0 {
        return f32::INFINITY;
    }
    // Along the light the box reaches back past every caster, so only the
    // part's own extent has to be inside.
    let z = m.z * fit.depth;
    if z < radius || fit.depth - z < radius {
        return f32::INFINITY;
    }
    m.x.abs().max(m.y.abs()) / slack
}

impl Cache {
    /// The maps were released: every one is drawn again.
    pub fn clear(&mut self) {
        self.key = None;
        self.kept = [None; MAX_CASCADES];
        self.last.clear();
        self.still.clear();
        self.young.clear();
        self.rects.iter_mut().for_each(Vec::clear);
        self.copies.iter_mut().for_each(Vec::clear);
    }

    /// Whether the caster of `state` is drawn over the still layers.
    pub fn is_mover(&self, state: u64) -> bool {
        self.key.is_some_and(|k| k.layers) && self.young.contains_key(&state)
    }

    /// Is a still layer over `fit` not worth its copy: more than [`FLOOD`]
    /// movers, and at least as many as the still casters it would save
    /// drawing? A map that `was` flooded needs a quarter fewer.
    fn flooded(&self, fit: &ShadowMapFit, seen: &[Seen], was: bool) -> bool {
        let (movers, still) =
            seen.iter()
                .filter(|s| casts_into(fit, s.sphere))
                .fold((0, 0), |(m, n), s| {
                    if self.young.contains_key(&s.state) {
                        (m + 1, n)
                    } else {
                        (m, n + 1)
                    }
                });
        if was {
            movers > FLOOD * 3 / 4 && movers * 4 >= still * 3
        } else {
            movers > FLOOD && movers >= still
        }
    }

    /// What this frame copies from map `i`'s still layer into the atlas.
    pub fn copies(&self, i: usize) -> &[Rect] {
        &self.copies[i]
    }

    /// The frame's maps for `camera` under `light` with the casters `seen`:
    /// which are drawn, and every map's box. `tick` counts the renderer's
    /// frames. `None` without a light direction.
    pub fn plan(
        &mut self,
        key: Key,
        camera: &Camera3,
        light: Vec3,
        seen: &[Seen],
        tick: u64,
    ) -> Option<CascadeFrame> {
        let axes = light_axes(light)?;
        let forward = axes[2];
        if self.key != Some(key) || self.planned.wrapping_add(1) != tick {
            self.clear();
            self.key = Some(key);
        }
        self.planned = tick;
        self.frame += 1;
        let mut now = seen.to_vec();
        now.sort_unstable_by_key(|s| s.state);
        let (left, mut came) = changes(&self.last, &now);
        // Another level of the same pieces pairs up: most of what stood still
        // leaving tells it from a crowd that walks. Only casters that had
        // settled count: ones that change every second frame (a 60 Hz
        // simulation on a 120 Hz screen) are not another level each time.
        let stood = left
            .iter()
            .filter(|s| self.still.binary_search(&s.state).is_ok())
            .count();
        // The movers: what came since the last plan (all of a first plan
        // stands still until it changes).
        if !self.last.is_empty() {
            self.young.extend(came.iter().map(|s| (s.state, 0)));
        }
        self.young.retain(|state, age| {
            *age += 1;
            *age <= SETTLE && now.binary_search_by_key(state, |s| s.state).is_ok()
        });
        let settled = now
            .iter()
            .map(|s| s.state)
            .filter(|state| !self.young.contains_key(state))
            .filter(|state| came.binary_search_by_key(state, |c| c.state).is_err())
            .collect();
        let still = std::mem::replace(&mut self.still, settled);
        let (gone, new) = unpaired(&left, &mut came);
        let replaced = 2 * gone.max(new) > self.last.len().max(now.len());
        if replaced || 2 * stood > still.len() {
            self.kept = [None; MAX_CASCADES];
        }
        // (Casters that went without a successor are another level, and what
        // came with it is not moving. Ones that only stepped may be.)
        if replaced {
            self.young.clear();
        }
        self.last = now;
        let changed: Vec<_> = left.iter().chain(&came).map(|s| s.sphere).collect();
        let view = (camera.target - camera.eye).normalized();
        let spheres: Vec<_> = seen.iter().map(|s| s.sphere).collect();
        let splits = key.splits;
        let world = camera.view();
        let ty = (camera.fov_y * 0.5).tan();
        let tan = (ty * key.aspect, ty);
        let mut redraw = 0u8;
        // The maps with a still layer whose movers alone are drawn again.
        let mut moved = 0u8;
        // The maps that no longer hold the view: costly frames, which the
        // stale ones stay out of.
        let mut lost = 0u8;
        // Of the stale maps, the one drawn longest ago.
        let mut waiting: Option<(u64, usize)> = None;
        // A pull along the normal widens a caster by as many texels.
        let pad = RECT_PAD + f32::from_bits(key.bias).max(0.0).ceil();
        for (i, kept) in self.kept.iter().enumerate().take(key.count) {
            let part = splits.sphere(camera, key.aspect, i);
            let Some(k) = *kept else {
                redraw |= 1 << i;
                if i > 0 {
                    lost |= 1 << i;
                }
                continue;
            };
            let turned = 1.0 - k.light.dot(forward);
            let spent = used(&k.fit, part);
            let layers = key.layers && !self.flooded(&k.fit, seen, k.flooded);
            let mover = |s: u64| layers && self.young.contains_key(&s);
            let casters = casters_over(&k.fit, seen, |s| !mover(s));
            let movers = casters_over(&k.fit, seen, mover);
            // (Movers came over a map drawn without a layer: it needs one.)
            let bare = movers.1 > 0 && !k.layered;
            if spent > 1.0 || turned > TURN_LOST {
                redraw |= 1 << i;
                if i > 0 {
                    lost |= 1 << i;
                }
                continue;
            }
            if layers {
                // A mover past the box's near side would be clipped off its
                // own map: a new box.
                let clipped = seen
                    .iter()
                    .any(|s| mover(s.state) && clipped_near(&k.fit, s.sphere));
                if clipped {
                    redraw |= 1 << i;
                    continue;
                }
                if i <= 1 && (casters != k.casters || bare) {
                    redraw |= 1 << i;
                    continue;
                }
                // The still ones are as they were: the movers over them.
                if casters == k.casters && k.layered && movers != k.movers {
                    moved |= 1 << i;
                }
            } else if i <= 1
                && changed.iter().any(|&(p, r)| {
                    casts_into(&k.fit, (p, r))
                        && (near_slice(&splits, i, view.dot(p - camera.eye), r)
                            || falls_in_slice(&world, tan, &splits, i, (p, r), forward))
                })
            {
                redraw |= 1 << i;
                continue;
            }
            if (spent > 0.5
                // (A narrower view: the box is coarser than it needs.)
                || part.1 * splits.margin() < 0.75 * k.fit.radius
                // (Any turn: a low sun moves a far shadow's tip by metres for
                // a tenth of a degree.)
                || k.light != forward
                || casters != k.casters
                || bare)
                && waiting.is_none_or(|(at, _)| k.drawn < at)
            {
                waiting = Some((k.drawn, i));
            }
        }
        // One of them, if no far map is lost this frame. Beside a map drawn
        // for a moving caster the stale ones get every other frame, so a
        // runner costs two maps and a half at most.
        if let Some((_, i)) = waiting
            && lost == 0
            && (redraw & !1 == 0 || self.rotated + 1 < self.frame)
        {
            redraw |= 1 << i;
            self.rotated = self.frame;
        }
        let mut fits = [None; MAX_CASCADES];
        let (mut layered, mut statics) = (0u8, 0u8);
        let movers_of = |fit: &ShadowMapFit, young: &HashMap<u64, u32>| -> Vec<Rect> {
            seen.iter()
                .filter(|s| young.contains_key(&s.state) && casts_into(fit, s.sphere))
                .filter_map(|s| rect(fit, key.tile, s.sphere, pad))
                .collect()
        };
        let whole = [0, 0, key.tile, key.tile];
        for (i, fit) in fits.iter_mut().enumerate().take(key.count) {
            self.copies[i].clear();
            if redraw & (1 << i) == 0 {
                *fit = self.kept[i].map(|k| k.fit);
                if moved & (1 << i) != 0
                    && let Some(k) = &mut self.kept[i]
                {
                    let young = &self.young;
                    k.movers = casters_over(&k.fit, seen, |s| young.contains_key(&s));
                    let now = movers_of(&k.fit, young);
                    self.copies[i] = capped(self.rects[i].iter().chain(&now), whole);
                    self.rects[i] = now;
                    layered |= 1 << i;
                }
                continue;
            }
            let (center, radius) = splits.sphere(camera, key.aspect, i);
            let drawn = box_fit(
                axes,
                center,
                radius * splits.margin(),
                key.tile as u16,
                &spheres,
            );
            let was = self.kept[i].is_some_and(|k| k.flooded);
            let flooded = key.layers && self.flooded(&drawn, seen, was);
            let mover = |s: u64| key.layers && !flooded && self.young.contains_key(&s);
            let movers = casters_over(&drawn, seen, mover);
            let with_layer = movers.1 > 0;
            self.rects[i] = if with_layer {
                layered |= 1 << i;
                statics |= 1 << i;
                self.copies[i].push(whole);
                movers_of(&drawn, &self.young)
            } else {
                Vec::new()
            };
            self.kept[i] = Some(Kept {
                fit: drawn,
                light: forward,
                casters: casters_over(&drawn, seen, |s| !mover(s)),
                movers,
                layered: with_layer,
                flooded,
                drawn: self.frame,
            });
            *fit = Some(drawn);
        }
        let first = fits[0]?;
        Some(CascadeFrame {
            splits,
            tile: key.tile,
            fits: fits.map(|f| f.unwrap_or(first)),
            redraw: redraw | moved,
            layered,
            statics,
            count: key.count,
            paint: false,
        })
    }
}

impl PcRenderer {
    /// [`shadow_map_frame`](Self::shadow_map_frame) in `count` cascades of
    /// `map_size` texels (or less, where the atlas wouldn't fit the device):
    /// the maps the plan draws get their casters into `sun_casters`, the
    /// others keep theirs.
    pub(super) fn cascade_frame(
        &mut self,
        size: (u32, u32),
        s: &ShadowSettings,
        count: u32,
        map_size: u32,
    ) -> Option<MapUniform> {
        let count = count as usize;
        let (cols, rows) = trino_core::shadow_cascades::atlas(count);
        let max = self.device.limits().max_texture_dimension_2d;
        let tile = map_size.min(max / cols.max(rows));
        let (width, height) = self.internal_size;
        let aspect = width as f32 / height.max(1) as f32;
        let casters = std::mem::take(&mut self.map_casters);
        // What each caster is, and where, for the plan.
        let mut states = Vec::new();
        let mut ranges = Vec::with_capacity(casters.len());
        let mut seen = Vec::with_capacity(casters.len());
        let mut joints = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
        // Lit in linear light, the scene reads the map itself: nothing sinks.
        let composited = self.linear.is_none() && self.linear_sets.is_empty();
        for (at, c) in casters.iter().enumerate() {
            let from = states.len();
            if !self.caster_state(c, &mut joints, composited, &mut states) {
                continue;
            }
            let mut hasher = DefaultHasher::new();
            states[from..].hash(&mut hasher);
            ranges.push((at, from..states.len()));
            seen.push(Seen {
                sphere: c.sphere,
                model: c.model,
                state: hasher.finish(),
            });
        }
        let key = Key {
            count,
            tile,
            splits: Splits::new(
                self.camera.near_plane(),
                s.distance,
                count as u32,
                s.split_factor(),
            ),
            aspect,
            bias: s.normal_bias.to_bits(),
            layers: self.quality.shadows != Some(trino_core::quality::ShadowSetting::Low),
        };
        self.warm_wait(super::precompile::JobKind::CascadeAtlas);
        let atlas = self.cascade_atlas.get_or_insert_with(|| {
            let _pipes = super::pipes::scope(&self.pipe_entry);
            Atlas::new(&self.device, &self.tex3d_bgl)
        });
        atlas.ensure(&self.device, tile, count);
        let tick = self.flash_frames;
        let Some(mut frame) = (atlas.cache).plan(key, &self.camera, self.light.dir, &seen, tick)
        else {
            self.map_casters = casters;
            return None;
        };
        frame.paint = self.shadow_view == super::ShadowView::Debug;
        self.memory.grown |= atlas.ensure_layers(&self.device, frame.layered);
        let movers: Vec<bool> = seen.iter().map(|s| atlas.cache.is_mover(s.state)).collect();
        let mut sun = std::mem::take(&mut self.sun_casters);
        let mut world = std::mem::take(&mut self.map_world);
        let limit = self.memory.shadow_casters();
        let held = sun.bytes();
        sun.begin();
        let to_light = (self.light.dir * -1.0).normalized();
        let sunk = composited && casters.iter().any(|c| c.sink > 0.0);
        if s.normal_bias > 0.0 || sunk {
            // (Meshes drawn before the frame asked for a bias kept none:
            // they cast whole.)
            let own = &mut self.map_own;
            own.normals.resize(own.points.len(), Vec3::ZERO);
        }
        let mut state = Vec::new();
        let mut base = Vec::new();
        for (((at, range), seen), &mover) in ranges.iter().zip(&seen).zip(&movers) {
            let c = &casters[*at];
            let sink = (composited && c.sink > 0.0).then_some(Sink {
                to_light,
                depth: c.sink,
            });
            // What its kept triangles come from. (Sunk ones go along the
            // light too; the plan's state holds the depth, and a kept map
            // its own sun.)
            base.clear();
            base.extend_from_slice(&states[range.clone()]);
            if sink.is_some() {
                base.extend([to_light.x, to_light.y, to_light.z].map(f32::to_bits));
            }
            // Where it goes: bit `i` is map `i` in the atlas, bit `4 + i` its
            // still layer, which takes the still ones of a layered map.
            let mask = (0..count)
                .filter(|&i| frame.redraw & (1 << i) != 0)
                .filter(|&i| casts_into(&frame.fits[i], seen.sphere))
                .fold(0u8, |m, i| {
                    if mover || frame.layered & (1 << i) == 0 {
                        m | (1 << i)
                    } else if frame.statics & (1 << i) != 0 {
                        m | (1 << (MAX_CASCADES + i))
                    } else {
                        m
                    }
                });
            if c.own.is_none() {
                if s.normal_bias > 0.0 {
                    // Its triangles are kept under each map's pull: seen
                    // under it too.
                    for (i, fit) in frame.fits.iter().enumerate().take(count) {
                        if mask & of_map(i) == 0 && casts_into(fit, seen.sphere) {
                            let reach = s.normal_bias * fit.texel;
                            pulled(&mut state, &base, to_light, reach, c.both);
                            sun.see(&state);
                        }
                    }
                } else if mask == 0 {
                    sun.see(&base);
                }
            }
            if mask == 0 {
                continue;
            }
            let cuts = &self.map_cuts[c.cuts.clone()];
            // One list of triangles for every map, but under a normal bias:
            // then the pull is in each map's texels, and so are the
            // triangles.
            let groups: &[u8] = &if s.normal_bias > 0.0 {
                core::array::from_fn::<u8, MAX_CASCADES, _>(|i| mask & of_map(i))
            } else {
                [mask, 0, 0, 0]
            };
            for (i, &group) in groups.iter().enumerate() {
                if group == 0 {
                    continue;
                }
                let pull = (s.normal_bias > 0.0).then(|| {
                    let reach = s.normal_bias * frame.fits[i].texel;
                    (Pull { to_light, reach }, c.both)
                });
                if let Some(own) = &c.own {
                    let mine = &self.map_own;
                    sun.loose(group, |out| own_triangles(mine, own, cuts, out, pull, sink));
                    continue;
                }
                let Some((tmdl, layout)) = self.meshes.get(&c.model) else {
                    continue;
                };
                let mesh = Mesh::from_layout(tmdl, layout)
                    .with_poses(&self.poses)
                    .with_pose_cache(self.pose_cache.entries());
                let mesh = self.joint_poses.pose(mesh, c.model, c.anim);
                let n = mesh.pose(c.anim, &mut joints);
                let joints = &joints[..n];
                match pull {
                    Some((p, both)) => pulled(&mut state, &base, p.to_light, p.reach, both),
                    None => state.clone_from(&base),
                }
                sun.add(&state, limit, group, |out| {
                    world_triangles(
                        &mesh, joints, &c.matrix, c.sway, cuts, &mut world, out, pull, sink,
                    )
                });
            }
        }
        self.map_world = world;
        self.map_casters = casters;
        let sent = sun.finish(&self.device, &self.queue);
        self.times.caster_bytes += sent;
        self.times.upload_bytes += sent;
        self.memory.grown |= sun.bytes() != held;
        for texture in sun.textures() {
            self.tex3d_group(*texture);
        }
        self.times.caster_draws += sun.draw_count() as u32;
        self.sun_casters = sun;
        let (drawn, kept) = frame.drawn_and_kept();
        self.times.cascades_drawn += drawn;
        self.times.cascades_kept += kept;
        let mut map = self.map_uniform(size, s, frame.fits[0], tile);
        map.cascades = Some(frame);
        Some(map)
    }

    /// Write all that `c`'s triangles come from into `out`; `false` for a
    /// mesh that is gone.
    fn caster_state(
        &mut self,
        c: &MapCaster,
        joints: &mut [Mat34; trino_core::POSE_JOINTS],
        composited: bool,
        out: &mut Vec<u32>,
    ) -> bool {
        let cuts = &self.map_cuts[c.cuts.clone()];
        if let Some((point, run)) = &c.own {
            // (The game wrote it this frame: its vertices say whether it is
            // the same.)
            out.push(u32::MAX);
            for &i in &self.map_own.indices[run.clone()] {
                let at = point + i as usize;
                out.extend(self.map_own.points[at].map(f32::to_bits));
                if !cuts.is_empty() {
                    out.extend(self.map_own.uvs[at].map(f32::to_bits));
                }
            }
        } else {
            let Some((tmdl, layout)) = self.meshes.get(&c.model) else {
                return false;
            };
            let mesh = Mesh::from_layout(tmdl, layout)
                .with_poses(&self.poses)
                .with_pose_cache(self.pose_cache.entries());
            let mesh = self.joint_poses.pose(mesh, c.model, c.anim);
            let n = mesh.pose(c.anim, joints);
            let rev = self.mesh_revs.get(&c.model).copied().unwrap_or(0);
            geometry_state(out, c.model, rev, &c.matrix, &joints[..n]);
        }
        // Where the wind has it now, and how far below its faces it casts
        // from. (A dynamic mesh has no wind.)
        if let Some(s) = c.sway.filter(|_| c.own.is_none()) {
            s.state(out);
        }
        if composited && c.sink > 0.0 {
            out.extend([u32::MAX, c.sink.to_bits()]);
        }
        // (A normal bias pulls a two-sided caster otherwise.)
        out.push(cuts.len() as u32 | (c.both as u32) << 31);
        // Its holes: another picture in a texture is another caster.
        for cut in cuts {
            let rev = self.sprites.get(&cut.texture.id).map_or(0, |e| e.rev);
            out.extend(cut.state());
            out.extend([rev as u32, (rev >> 32) as u32, self.sampling_rev]);
            // (A render target is drawn again under the same revision.)
            if self.targets.contains_key(&cut.texture.id) {
                let frame = self.cascade_atlas.as_ref().map_or(0, |a| a.cache.frame);
                out.extend([frame as u32, (frame >> 32) as u32]);
            }
        }
        true
    }
}

/// Map `i`'s two places in a caster's mask: the atlas and its still layer.
fn of_map(i: usize) -> u8 {
    (1 << i) | (1 << (MAX_CASCADES + i))
}

/// A caster's state under a normal bias: the pull is in its triangles.
fn pulled(state: &mut Vec<u32>, base: &[u32], to_light: Vec3, reach: f32, both: bool) {
    state.clear();
    state.extend_from_slice(base);
    state.extend([to_light.x, to_light.y, to_light.z, reach].map(f32::to_bits));
    state.push(both as u32);
}

/// The depth atlas the cascades are drawn in, with their light passes.
pub(super) struct Atlas {
    light: LightPass,
    clear: wgpu::RenderPipeline,
    matrices: [(wgpu::Buffer, wgpu::BindGroup); MAX_CASCADES],
    /// Texels per side of a map and how many maps, and the atlas.
    map: Option<((u32, usize), wgpu::TextureView)>,
    /// Counts the atlases made, for the bind groups over them.
    serial: u64,
    /// The still casters of the maps that movers cast into, made when one
    /// first does.
    layers: [Option<(wgpu::TextureView, wgpu::BindGroup)>; MAX_CASCADES],
    copy: LayerCopy,
    pub cache: Cache,
}

/// Draws a still layer's rectangles into the atlas: depth is copied only in
/// whole textures, and in WebGL2 not at all.
struct LayerCopy {
    bgl: wgpu::BindGroupLayout,
    nearest: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
}

pub(super) const COPY_WGSL: &str = "
@group(0) @binding(0) var t_layer: texture_2d<f32>;
@group(0) @binding(1) var s_layer: sampler;

@vertex
fn vs_copy(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

struct Out {
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_copy(@builtin(position) p: vec4<f32>) -> Out {
    var out: Out;
    // A tile's origin is a whole number of tiles.
    let uv = fract(p.xy / vec2<f32>(textureDimensions(t_layer)));
    out.depth = textureSampleLevel(t_layer, s_layer, uv, 0.0).r;
    return out;
}
";

impl LayerCopy {
    fn new(device: &wgpu::Device) -> LayerCopy {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-shadow-layer"),
            source: wgpu::ShaderSource::Wgsl(COPY_WGSL.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-shadow-layer-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                super::nearest_sampler_entry(1),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-layer-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-shadow-layer"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_copy"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_copy"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: MAP_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        LayerCopy {
            bgl,
            nearest: super::nearest_sampler(device),
            pipeline,
        }
    }
}

/// The clear of one map's tile: a triangle over it at the far end.
const CLEAR_WGSL: &str = "
@vertex
fn vs_clear(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 1.0, 1.0);
}
";

/// The GPU zone of each map.
const ZONES: [&str; MAX_CASCADES] = ["cascade 0", "cascade 1", "cascade 2", "cascade 3"];

impl Atlas {
    pub fn new(device: &wgpu::Device, tex3d_bgl: &wgpu::BindGroupLayout) -> Atlas {
        let light = LightPass::new(device, tex3d_bgl);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-shadow-clear"),
            source: wgpu::ShaderSource::Wgsl(CLEAR_WGSL.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-clear-layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let clear = crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-shadow-clear"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_clear"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: None,
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: MAP_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        let matrices = core::array::from_fn(|_| light.matrix_group(device));
        Atlas {
            light,
            clear,
            matrices,
            map: None,
            serial: 0,
            layers: Default::default(),
            copy: LayerCopy::new(device),
            cache: Cache::default(),
        }
    }

    pub fn bytes(&self) -> u64 {
        let map = self.map.iter().map(|(_, v)| v);
        let layers = self.layers.iter().flatten().map(|(v, _)| v);
        map.chain(layers).map(super::memory::view_bytes).sum()
    }

    /// A still layer for each map of `mask` that has none. Whether one was
    /// made.
    fn ensure_layers(&mut self, device: &wgpu::Device, mask: u8) -> bool {
        let Some(((tile, _), _)) = self.map else {
            return false;
        };
        let mut made = false;
        for (i, layer) in self.layers.iter_mut().enumerate() {
            if mask & (1 << i) == 0 || layer.is_some() {
                continue;
            }
            let view = super::shadow_map::map_texture(device, (tile, tile));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("trino-shadow-layer-bg"),
                layout: &self.copy.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.copy.nearest),
                    },
                ],
            });
            *layer = Some((view, group));
            made = true;
        }
        made
    }

    /// The planned maps were not drawn: the next plan draws them all.
    pub fn forget(&mut self) {
        self.cache.clear();
    }

    /// Let go of the atlas: the next frame draws every map into a new one.
    pub fn release(&mut self) {
        self.map = None;
        self.layers = Default::default();
        self.cache.clear();
    }

    /// Make the atlas for maps of `tile` texels, `count` of them, before
    /// [`Cache::plan`]: a new one starts empty, so the plan draws them all.
    pub fn ensure(&mut self, device: &wgpu::Device, tile: u32, count: usize) {
        if self.map.as_ref().is_some_and(|(k, _)| *k == (tile, count)) {
            return;
        }
        let (cols, rows) = trino_core::shadow_cascades::atlas(count);
        let map = super::shadow_map::map_texture(device, (cols * tile, rows * tile));
        self.map = Some(((tile, count), map));
        self.layers = Default::default();
        self.serial += 1;
        self.cache.clear();
    }

    /// The atlas and its serial number.
    pub fn view(&self) -> Option<(&wgpu::TextureView, u64)> {
        self.map.as_ref().map(|(_, v)| (v, self.serial))
    }

    /// Draw the maps of `frame.redraw`, each from its `casters`, into their
    /// tiles: those of `frame.layered` over their still layers, which
    /// `casters[4 + i]` draws anew where `frame.statics` says. Returns the
    /// bytes uploaded.
    pub fn encode(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &CascadeFrame,
        casters: &[Draws<'_>],
        zone: super::gpu_zones::Mark<'_>,
    ) -> u32 {
        let Some((_, map)) = &self.map else {
            return 0;
        };
        let (cols, _) = trino_core::shadow_cascades::atlas(frame.count);
        let mut uploaded = 0;
        for i in 0..frame.count {
            if frame.redraw & (1 << i) == 0 {
                continue;
            }
            let (buffer, group) = &self.matrices[i];
            let rows = super::shadow_map::matrix_bytes(&frame.fits[i].matrix);
            queue.write_buffer(buffer, 0, &rows);
            uploaded += rows.len() as u32;
            zone(encoder, ZONES[i]);
            let layer = self.layers[i].as_ref();
            let layer = layer.filter(|_| frame.layered & (1 << i) != 0);
            if let Some((view, _)) = layer
                && frame.statics & (1 << i) != 0
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("trino-shadow-still-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.light
                    .draw(&mut pass, group, &casters[MAX_CASCADES + i]);
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-shadow-cascade-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: map,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let (x, y) = (i as u32 % cols * frame.tile, i as u32 / cols * frame.tile);
            let s = frame.tile as f32;
            pass.set_viewport(x as f32, y as f32, s, s, 0.0, 1.0);
            if let Some((_, still)) = layer {
                pass.set_pipeline(&self.copy.pipeline);
                pass.set_bind_group(0, still, &[]);
                for &[rx, ry, w, h] in self.cache.copies(i) {
                    pass.set_scissor_rect(x + rx, y + ry, w, h);
                    pass.draw(0..3, 0..1);
                }
                pass.set_scissor_rect(x, y, frame.tile, frame.tile);
            } else {
                pass.set_scissor_rect(x, y, frame.tile, frame.tile);
                pass.set_pipeline(&self.clear);
                pass.draw(0..3, 0..1);
            }
            self.light.draw(&mut pass, group, &casters[i]);
        }
        uploaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASPECT: f32 = 16.0 / 9.0;

    fn camera(x: f32, z: f32) -> Camera3 {
        Camera3 {
            eye: Vec3::new(x, 1.7, z),
            target: Vec3::new(x, 1.0, z + 10.0),
            ..Camera3::DEFAULT
        }
    }

    fn key(count: usize) -> Key {
        Key {
            count,
            tile: 1024,
            splits: Splits::new(0.1, 200.0, count as u32, 0.75),
            aspect: ASPECT,
            bias: 0,
            layers: false,
        }
    }

    /// The plan of frame `f` of `seen`, the still ones kept apart.
    fn layered(cache: &mut Cache, seen: &[Seen], f: u64) -> CascadeFrame {
        let key = Key {
            layers: true,
            ..key(3)
        };
        cache.plan(key, &camera(0.0, 0.0), LIGHT, seen, f).unwrap()
    }

    #[test]
    fn a_mover_is_drawn_over_the_still_ones() {
        let mut cache = Cache::default();
        let post = caster(3.0, 30.0, 1);
        let far = caster(6.0, 90.0, 2);
        let walker = |x: f32, state| Seen {
            model: 1,
            ..caster(x, 8.0, state)
        };
        // The first frame draws all as they are.
        let first = layered(&mut cache, &[post, far, walker(0.0, 10)], 1);
        assert_eq!((first.redraw, first.layered, first.statics), (0b111, 0, 0));
        // It steps: the maps it is in get their still layers.
        let step = layered(&mut cache, &[post, far, walker(0.1, 11)], 2);
        assert_ne!(step.redraw & 0b011, 0, "{step:?}");
        assert_eq!(step.redraw & 0b011, step.statics & 0b011);
        for f in 3..6 {
            let frame = layered(&mut cache, &[post, far, walker(0.1 * f as f32, 20 + f)], f);
            assert_eq!(frame.statics & 0b011, 0, "{f}: {frame:?}");
            assert_eq!(frame.layered & 0b001, 0b001, "{f}: {frame:?}");
            assert!(!cache.copies(0).is_empty(), "{f}");
            let moved: u32 = cache.copies(0).iter().map(|r| r[2] * r[3]).sum();
            assert!(moved < 1024 * 1024 / 2, "{f}: {moved} texels copied");
        }
        // It stops: drawn over the still ones until it has settled, then
        // with them, and then nothing is drawn.
        let stopped = [post, far, walker(0.5, 25)];
        let mut last = None;
        let mut idle = 0;
        for f in 6..6 + 2 * u64::from(SETTLE) {
            let frame = layered(&mut cache, &stopped, f);
            if frame.redraw & 0b001 != 0 {
                last = Some((frame.layered & 1, idle));
            }
            idle += u32::from(frame.redraw == 0);
        }
        assert_eq!(last.map(|l| l.0), Some(0), "drawn whole once it settled");
        assert!(idle > SETTLE / 2, "{idle} frames drew nothing");
    }

    #[test]
    fn a_mover_above_the_kept_box_gets_a_new_one() {
        let mut cache = Cache::default();
        let post = caster(3.0, 30.0, 1);
        // A character that idles: a mover with a still layer under it.
        let idle = |f: u64| Seen {
            model: 1,
            sphere: (Vec3::new(0.0, 1.0, 6.0), 1.0),
            state: 100 + f,
        };
        for f in 1..6 {
            layered(&mut cache, &[post, idle(f)], f);
        }
        let low = layered(&mut cache, &[post, idle(6)], 6);
        assert_eq!((low.redraw & 1, low.statics & 1), (1, 0), "{low:?}");
        // A bird comes in, high up: the box reaches up to it.
        let bird = Seen {
            model: 2,
            // (On the light's ray down to the character's feet.)
            sphere: (Vec3::new(-13.1, 30.0, -10.9), 0.5),
            state: 900,
        };
        let frame = layered(&mut cache, &[post, idle(7), bird], 7);
        assert_eq!((frame.redraw & 1, frame.statics & 1), (1, 1), "{frame:?}");
        assert!(!clipped_near(&frame.fits[0], bird.sphere));
    }

    #[test]
    fn casters_that_step_every_second_frame_are_not_another_level() {
        for layers in [false, true] {
            let mut cache = Cache::default();
            let key = Key { layers, ..key(3) };
            // Five characters, over a ground that casts nothing.
            let five = |f: u64| -> Vec<Seen> {
                (0..5)
                    .map(|i| Seen {
                        sphere: (Vec3::new(i as f32 - 2.0, 1.0, 6.0), 0.5),
                        model: 1,
                        state: 100 * (f / 2) + i,
                    })
                    .collect()
            };
            for f in 1..24 {
                let plan = cache.plan(key, &camera(0.0, 0.0), LIGHT, &five(f), f);
                let plan = plan.unwrap();
                if f > 4 {
                    // Not every map whole: one or two, or the movers over
                    // the layers.
                    let whole = plan.redraw & !plan.layered;
                    assert_ne!(whole, 0b111, "{layers} {f}: {plan:?}");
                    assert_eq!(plan.statics, 0, "{layers} {f}: {plan:?}");
                }
            }
        }
    }

    /// `total` bushes, the first `n` swaying.
    fn bushes(total: u64, n: u64, f: u64) -> Vec<Seen> {
        (0..total)
            .map(|i| Seen {
                sphere: (
                    Vec3::new(
                        (i % 20) as f32 * 0.5 - 5.0,
                        0.5,
                        2.0 + (i / 20) as f32 * 0.4,
                    ),
                    0.2,
                ),
                model: 1,
                state: if i < n { 10_000 * f + i } else { 100 + i },
            })
            .collect()
    }

    /// 40 frames of `seen` (past [`SETTLE`], so what stopped is still):
    /// whether map 0 is layered and drawn, and what it copies.
    fn settled(
        cache: &mut Cache,
        f: &mut u64,
        seen: impl Fn(u64) -> Vec<Seen>,
    ) -> (u8, u8, Vec<Rect>) {
        let mut last = None;
        for _ in 0..40 {
            *f += 1;
            last = Some(layered(cache, &seen(*f), *f));
        }
        let frame = last.unwrap();
        (
            frame.layered & 1,
            frame.redraw & 1,
            cache.copies(0).to_vec(),
        )
    }

    #[test]
    fn many_movers_are_drawn_whole() {
        // 40 movers over 500 still casters: the layer saves drawing the 500.
        let (mut cache, mut f) = (Cache::default(), 0);
        let (layer, drawn, copies) = settled(&mut cache, &mut f, |f| bushes(540, 40, f));
        // (Each mover's last rectangle and this one.)
        assert_eq!((layer, drawn, copies.len()), (1, 1, 80));
        // Movers that outnumber the still ones: drawn whole.
        let (mut cache, mut f) = (Cache::default(), 0);
        let mut run = |n| {
            let (layer, drawn, copies) = settled(&mut cache, &mut f, |f| bushes(60, n, f));
            (layer, drawn, copies.len())
        };
        assert_eq!(run(50), (0, 1, 0), "drawn whole");
        assert_eq!(run(28), (0, 1, 0), "and stays whole");
        assert_eq!(run(20), (1, 1, 40), "few again: a layer");
    }

    #[test]
    fn big_movers_keep_the_layer_and_copy_the_tile_once() {
        // `k` trucks of 5 m over 500 still casters.
        let trucks = |k: u64, f: u64| -> Vec<Seen> {
            let mut seen = bushes(500, 0, f);
            seen.extend((0..k).map(|t| Seen {
                sphere: (Vec3::new(1.7 * t as f32 - 6.0, 0.5, 8.0), 5.0),
                model: 2,
                state: 10_000 * f + 900 + t,
            }));
            seen
        };
        let (mut cache, mut f) = (Cache::default(), 0);
        let (layer, drawn, copies) = settled(&mut cache, &mut f, |f| trucks(1, f));
        assert_eq!((layer, drawn, copies.len()), (1, 1, 2));
        // Rectangles that add up to the tile are the tile, once.
        let (mut cache, mut f) = (Cache::default(), 0);
        let (layer, _, copies) = settled(&mut cache, &mut f, |f| trucks(8, f));
        assert_eq!((layer, copies), (1, vec![[0, 0, 1024, 1024]]));
    }

    fn caster(x: f32, z: f32, state: u64) -> Seen {
        Seen {
            sphere: (Vec3::new(x, 2.0, z), 2.0),
            model: 0,
            state,
        }
    }

    const LIGHT: Vec3 = Vec3::new(0.35, -0.8, 0.45);

    /// The maps drawn over `frames`, the camera and casters given by frame.
    fn run(
        cache: &mut Cache,
        frames: usize,
        camera_at: impl Fn(usize) -> Camera3,
        seen_at: impl Fn(usize) -> Vec<Seen>,
    ) -> Vec<u8> {
        (0..frames)
            .map(|f| {
                let tick = cache.planned + 1;
                let frame = cache
                    .plan(key(3), &camera_at(f), LIGHT, &seen_at(f), tick)
                    .unwrap();
                frame.redraw
            })
            .collect()
    }

    #[test]
    fn standing_still_draws_no_map() {
        let mut cache = Cache::default();
        let still = run(
            &mut cache,
            6,
            |_| camera(0.0, 0.0),
            |_| vec![caster(0.0, 8.0, 1), caster(3.0, 90.0, 2)],
        );
        assert_eq!(still, [0b111, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn walking_draws_at_most_one_map_a_frame() {
        let mut cache = Cache::default();
        // 5 cm a frame: 3 m/s at 60 frames a second, for half a minute.
        let drawn = run(
            &mut cache,
            1800,
            |f| camera(0.0, f as f32 * 0.05),
            |_| vec![caster(0.0, 8.0, 1), caster(3.0, 90.0, 2)],
        );
        assert!(
            drawn[1..].iter().all(|r| r.count_ones() <= 1),
            "one a frame"
        );
        // The first map too is kept for several frames; the far ones longer.
        let of = |bit: u8| drawn[1..].iter().filter(|r| **r == bit).count();
        let (near, far) = (of(0b001), of(0b010) + of(0b100));
        assert!(
            (20..600).contains(&near),
            "{near} first maps in 1800 frames"
        );
        assert!((3..200).contains(&far), "{far} far maps in 1800 frames");
        assert!(of(0b100) > 0, "the farthest one too");
    }

    #[test]
    fn a_changed_caster_in_a_part_of_the_view_draws_its_map_at_once() {
        let mut cache = Cache::default();
        // Three casters, one running 30 m ahead: in the second part.
        let drawn = run(
            &mut cache,
            9,
            |_| camera(0.0, 0.0),
            |f| {
                vec![
                    caster(0.0, 8.0, 1),
                    caster(6.0, 90.0, 2),
                    caster(f as f32 * 0.1, 30.0, 10 + f as u64),
                ]
            },
        );
        assert!(
            drawn.iter().all(|r| r & 0b010 != 0),
            "every frame: {drawn:?}"
        );
        assert!(
            drawn[1..].windows(2).all(|w| w[0] & w[1] & 0b100 == 0),
            "the map past it, every other frame at most: {drawn:?}"
        );
    }

    #[test]
    fn a_changed_caster_far_from_a_part_waits_its_turn() {
        let mut cache = Cache::default();
        // It moves 8 m ahead, in the first part alone; the far boxes hold it.
        // (Small: a big one's path, which no ground stops, would reach under
        // the second part of the view.)
        let small = |x: f32, state| Seen {
            sphere: (Vec3::new(x, 2.0, 8.0), 0.5),
            ..caster(x, 8.0, state)
        };
        let drawn = run(
            &mut cache,
            9,
            |_| camera(0.0, 0.0),
            |f| {
                vec![
                    caster(0.0, 60.0, 1),
                    caster(6.0, 90.0, 2),
                    small(f as f32 * 0.1, 10 + f as u64),
                ]
            },
        );
        assert_eq!(drawn[0], 0b111);
        for (f, r) in drawn.iter().enumerate().skip(1) {
            assert_eq!((r & !1).count_ones(), 1, "frame {f}: {r:b}");
        }
        assert!(drawn.iter().all(|r| r & 1 != 0), "the first map: {drawn:?}");
        assert!(drawn.iter().skip(1).any(|r| *r == 0b011));
        assert!(drawn.iter().skip(1).any(|r| *r == 0b101));
    }

    #[test]
    fn a_mover_behind_whose_shadow_falls_in_front_draws_the_near_maps() {
        // A sun 45 degrees high behind the camera: a bird 12 m up, 6 m behind,
        // casts 6 m ahead. And one 8 degrees high: a companion 4 m behind
        // casts past 6 m ahead.
        for (sin, cos, height, back, r) in [
            (0.707, 0.707, 12.0, -6.0, 0.3),
            (0.139, 0.990, 0.9, -4.0, 0.9),
        ] {
            let light = Vec3::new(0.0, -sin, cos);
            let mut cache = Cache::default();
            let drawn: Vec<u8> = (0..9)
                .map(|f| {
                    let mover = Seen {
                        sphere: (Vec3::new(f as f32 * 0.15, height, back), r),
                        model: 1,
                        state: 100 + f,
                    };
                    let seen = [caster(3.0, 30.0, 1), caster(6.0, 90.0, 2), mover];
                    let plan = cache.plan(key(3), &camera(0.0, 0.0), light, &seen, f + 1);
                    plan.unwrap().redraw
                })
                .collect();
            assert!(drawn.iter().all(|r| r & 1 != 0), "{height}: {drawn:?}");
        }
    }

    #[test]
    fn another_level_of_the_same_pieces_draws_every_map() {
        // Walls of one model on a grid, then each half a piece aside: every
        // one has a successor near it.
        let level = |aside: f32| {
            (0..6)
                .map(|i| {
                    let (x, z) = (3.0 * (i % 3) as f32 - 3.0, 8.0 + 30.0 * i as f32);
                    caster(x + aside, z, (aside as u64) * 100 + i)
                })
                .collect::<Vec<_>>()
        };
        let mut cache = Cache::default();
        let drawn = run(
            &mut cache,
            4,
            |_| camera(0.0, 0.0),
            |f| level(if f < 2 { 0.0 } else { 2.0 }),
        );
        assert_eq!(drawn, [0b111, 0, 0b111, 0]);
    }

    #[test]
    fn another_level_or_a_frame_without_a_plan_draws_every_map() {
        let mut cache = Cache::default();
        let a = [
            caster(0.0, 8.0, 1),
            caster(3.0, 40.0, 2),
            caster(6.0, 90.0, 3),
        ];
        // Other models in the same places: nothing went anywhere.
        let b = [
            caster(1.0, 9.0, 4),
            caster(2.0, 44.0, 5),
            caster(6.0, 90.0, 3),
        ]
        .map(|s| Seen {
            model: u32::from(s.state != 3),
            ..s
        });
        let cam = camera(0.0, 0.0);
        let mut plan = |seen: &[Seen], tick| {
            (cache.plan(key(3), &cam, LIGHT, seen, tick))
                .unwrap()
                .redraw
        };
        assert_eq!(plan(&a, 1), 0b111);
        assert_eq!(plan(&a, 2), 0);
        assert_eq!(plan(&b, 3), 0b111, "most casters changed");
        assert_eq!(plan(&b, 4), 0);
        assert_eq!(plan(&b, 6), 0b111, "a frame planned nothing");
    }

    #[test]
    fn a_moving_crowd_keeps_the_far_maps() {
        let mut cache = Cache::default();
        // Every caster moves 10 cm a frame: 8 m ahead, 30 m and 90 m.
        let crowd = |f: usize| {
            [(0.0, 8.0), (3.0, 30.0), (6.0, 90.0)]
                .iter()
                .enumerate()
                .map(|(i, &(x, z))| caster(x + f as f32 * 0.1, z, (100 * f + i) as u64))
                .collect()
        };
        let drawn = run(&mut cache, 20, |_| camera(0.0, 0.0), crowd);
        assert_eq!(drawn[0], 0b111);
        // The first two at once, the far one every other frame at most.
        assert!(drawn[1..].iter().all(|r| r & 0b011 == 0b011), "{drawn:?}");
        assert!(
            drawn[1..].windows(2).all(|w| w[0] & w[1] & 0b100 == 0),
            "{drawn:?}"
        );
        // One that jumps across the level has no successor: all are gone.
        let mut cache = Cache::default();
        let one = |f: usize| vec![caster(if f < 2 { 0.0 } else { 90.0 }, 90.0, f as u64 / 2)];
        let drawn = run(&mut cache, 3, |_| camera(0.0, 0.0), one);
        assert_eq!(drawn[2], 0b111, "{drawn:?}");
    }

    #[test]
    fn a_moving_sun_draws_one_map_a_frame() {
        let mut cache = Cache::default();
        let seen = [caster(0.0, 8.0, 1)];
        let drawn: Vec<u8> = (0..31)
            .map(|f| {
                // A hundredth of a degree a frame.
                let (sin, cos) = (f as f32 * 0.01f32.to_radians()).sin_cos();
                let light = Vec3::new(
                    LIGHT.x * cos + LIGHT.z * sin,
                    LIGHT.y,
                    LIGHT.z * cos - LIGHT.x * sin,
                );
                let plan = cache.plan(key(3), &camera(0.0, 0.0), light, &seen, f + 1);
                plan.unwrap().redraw
            })
            .collect();
        assert!(drawn[1..].iter().all(|r| r.count_ones() == 1), "{drawn:?}");
        // In turn: each every third frame.
        for bit in [1, 2, 4] {
            assert_eq!(drawn[1..].iter().filter(|r| **r == bit).count(), 10);
        }
    }

    #[test]
    fn a_field_of_view_that_moves_keeps_the_maps() {
        let mut cache = Cache::default();
        let seen = [caster(0.0, 8.0, 1)];
        let mut plan = |degrees: f32, tick| {
            let mut cam = camera(0.0, 0.0);
            cam.fov_y = degrees.to_radians();
            (cache.plan(key(3), &cam, LIGHT, &seen, tick))
                .unwrap()
                .redraw
        };
        assert_eq!(plan(55.0, 1), 0b111);
        assert_eq!(plan(55.5, 2) & !1, 0, "half a degree wider");
        assert_eq!(plan(85.0, 3), 0b111, "past the margin");
        assert_eq!(plan(40.0, 4).count_ones(), 1, "coarser than needed");
    }

    #[test]
    fn a_jump_draws_every_map_and_a_small_turn_of_the_sun_one() {
        let mut cache = Cache::default();
        let seen = [caster(0.0, 8.0, 1)];
        cache.plan(key(3), &camera(0.0, 0.0), LIGHT, &seen, 1);
        let jump = cache
            .plan(key(3), &camera(500.0, 0.0), LIGHT, &seen, 2)
            .unwrap();
        assert_eq!(jump.redraw, 0b111);
        let turned = Vec3::new(0.355, -0.8, 0.45);
        let sun = cache
            .plan(key(3), &camera(500.0, 0.0), turned, &seen, 3)
            .unwrap();
        assert_eq!(sun.redraw.count_ones(), 1, "{:b}", sun.redraw);
        let night = Vec3::new(-0.8, -0.3, 0.45);
        let cold = cache
            .plan(key(3), &camera(500.0, 0.0), night, &seen, 4)
            .unwrap();
        assert_eq!(cold.redraw, 0b111);
        // Another count of maps, another atlas: all of them.
        let two = cache
            .plan(key(2), &camera(500.0, 0.0), night, &seen, 5)
            .unwrap();
        assert_eq!((two.redraw, two.count), (0b11, 2));
        assert_eq!(two.drawn_and_kept(), (2, 0));
    }

    #[test]
    fn a_caster_past_the_box_along_the_light_is_not_drawn() {
        let mut cache = Cache::default();
        let frame = cache
            .plan(key(2), &camera(0.0, 0.0), LIGHT, &[caster(0.0, 8.0, 1)], 1)
            .unwrap();
        let fit = frame.fits[0];
        assert!(casts_into(&fit, (Vec3::new(0.0, 0.0, 8.0), 1.0)));
        // Far under the ground: nothing of its shadow is in the view.
        assert!(!casts_into(&fit, (Vec3::new(0.0, -500.0, 8.0), 1.0)));
        // High above it: it casts down into it.
        assert!(casts_into(&fit, (Vec3::new(-20.0, 46.0, -18.0), 3.0)));
    }
}
