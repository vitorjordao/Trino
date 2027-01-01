//! The sun's cascades on the GPU (ADR 0135): which boxes are drawn again
//! this frame ([`Cache::plan`]) and the atlas they live in ([`Atlas`]).
//!
//! The first cascade is drawn when its box, the sun or a caster in it is not
//! what the last frame's was: standing still, no map is drawn. The others are
//! **kept**: their box
//! is [`trino_core::shadow_cascades::FAR_MARGIN`] wider than their part of
//! the view, so the camera moves inside it for a while. A kept map is *stale*
//! when the camera used half of that margin, the sun turned, or a caster in
//! its box changed; one stale map is drawn a frame, the one drawn longest
//! ago.
//!
//! What would show a wrong shadow is drawn at once: a map whose box no longer
//! holds its part of the view (a jump of the camera, a new setting), and one
//! over a changed caster that is in or near its own part (a runner's shadow
//! stays under its feet). Every map is drawn when most casters changed
//! (another level) or the frame before planned none.

use std::hash::{DefaultHasher, Hash, Hasher};

use trino_core::Vec3;
use trino_core::math3d::Mat34;
use trino_core::render3d::{Camera3, Mesh};
use trino_core::shadow::{ShadowMapFit, ShadowSettings, box_fit, light_axes};
use trino_core::shadow_cascades::{MAX_CASCADES, Splits};

use super::shadow_map::{Draws, LightPass, MAP_FORMAT, MapUniform};
use super::{MapCaster, PcRenderer, Pull, geometry_state, own_triangles, world_triangles};

/// A turn of the sun a kept map may show (1 - cos of about 0.1 degree).
const TURN_STALE: f32 = 2e-6;
/// A turn it may not show at all (about 3 degrees): drawn at once.
const TURN_LOST: f32 = 1.5e-3;

/// A caster as the plan sees it: its world sphere and a hash of all that its
/// triangles come from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub sphere: (Vec3, f32),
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
    /// What casts into it ([`casters_over`]).
    casters: (u64, u32),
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
    /// That plan's casters, by state.
    last: Vec<Seen>,
}

/// The casters that are in one list and not in the other (both sorted by
/// state): their spheres, where they were and where they are, and how many
/// left and came.
fn changes(last: &[Seen], now: &[Seen]) -> (Vec<(Vec3, f32)>, usize, usize) {
    let (mut i, mut j, mut left, mut came) = (0, 0, 0, 0);
    let mut out = Vec::new();
    while i < last.len() || j < now.len() {
        match (last.get(i), now.get(j)) {
            (Some(a), Some(b)) if a.state == b.state => {
                i += 1;
                j += 1;
            }
            (Some(a), b) if b.is_none_or(|b| a.state < b.state) => {
                out.push(a.sphere);
                left += 1;
                i += 1;
            }
            (_, Some(b)) => {
                out.push(b.sphere);
                came += 1;
                j += 1;
            }
            _ => break,
        }
    }
    (out, left, came)
}

/// Whether a caster at view depth `z` of radius `r` is in or near cascade
/// `i`'s part of the view: within two radii, which holds the shadow at its
/// feet.
fn near_slice(splits: &Splits, i: usize, z: f32, r: f32) -> bool {
    z + 2.0 * r >= splits.start[i] && z - 2.0 * r <= splits.end[i]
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

/// The casters over `fit`: a sum of their states (whatever their order) and
/// how many there are.
fn casters_over(fit: &ShadowMapFit, seen: &[Seen]) -> (u64, u32) {
    seen.iter()
        .filter(|s| casts_into(fit, s.sphere))
        .fold((0, 0), |(sum, n), s| (sum.wrapping_add(s.state), n + 1))
}

/// How much of a far map's margin the part of the view `(center, radius)`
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
        let (changed, left, came) = changes(&self.last, &now);
        if 2 * left.max(came) > self.last.len().max(now.len()) {
            self.kept = [None; MAX_CASCADES];
        }
        self.last = now;
        let view = (camera.target - camera.eye).normalized();
        let spheres: Vec<_> = seen.iter().map(|s| s.sphere).collect();
        let splits = key.splits;
        let mut redraw = 0u8;
        // The maps that no longer hold the view: costly frames, which the
        // stale ones stay out of.
        let mut lost = 0u8;
        // Of the far maps that could wait, the one drawn longest ago.
        let mut waiting: Option<(u64, usize)> = None;
        for (i, kept) in self.kept.iter().enumerate().take(key.count) {
            let part = splits.sphere(camera, key.aspect, i);
            let Some(k) = *kept else {
                redraw |= 1 << i;
                if i > 0 {
                    lost |= 1 << i;
                }
                continue;
            };
            // The first map follows the view: kept only while nothing of it
            // would change.
            if i == 0 {
                let radius = part.1 * splits.margin(0);
                let same = k.light == forward
                    && box_fit(axes, part.0, radius, key.tile as u16, &spheres) == k.fit
                    && casters_over(&k.fit, seen) == k.casters;
                if !same {
                    redraw |= 1;
                }
                continue;
            }
            let turned = 1.0 - k.light.dot(forward);
            let spent = used(&k.fit, part);
            if spent > 1.0 || turned > TURN_LOST {
                redraw |= 1 << i;
                lost |= 1 << i;
            } else if changed.iter().any(|&(p, r)| {
                casts_into(&k.fit, (p, r)) && near_slice(&splits, i, view.dot(p - camera.eye), r)
            }) {
                redraw |= 1 << i;
            } else if (spent > 0.5
                // (A narrower view: the box is coarser than it needs.)
                || part.1 * splits.margin(i) < 0.75 * k.fit.radius
                || turned > TURN_STALE
                || casters_over(&k.fit, seen) != k.casters)
                && waiting.is_none_or(|(at, _)| k.drawn < at)
            {
                waiting = Some((k.drawn, i));
            }
        }
        // One of them, if no far map is lost this frame. Beside a map drawn
        // for a moving caster it waits a frame, so a runner costs two maps
        // and a half, not three.
        if let Some((at, i)) = waiting
            && lost & !1 == 0
            && (redraw & !1 == 0 || at + 1 < self.frame)
        {
            redraw |= 1 << i;
        }
        let mut fits = [None; MAX_CASCADES];
        for (i, fit) in fits.iter_mut().enumerate().take(key.count) {
            if redraw & (1 << i) == 0 {
                *fit = self.kept[i].map(|k| k.fit);
                continue;
            }
            let (center, radius) = splits.sphere(camera, key.aspect, i);
            let drawn = box_fit(
                axes,
                center,
                radius * splits.margin(i),
                key.tile as u16,
                &spheres,
            );
            self.kept[i] = Some(Kept {
                fit: drawn,
                light: forward,
                casters: casters_over(&drawn, seen),
                drawn: self.frame,
            });
            *fit = Some(drawn);
        }
        let first = fits[0]?;
        Some(CascadeFrame {
            splits,
            tile: key.tile,
            fits: fits.map(|f| f.unwrap_or(first)),
            redraw,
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
        for (at, c) in casters.iter().enumerate() {
            let from = states.len();
            if !self.caster_state(c, &mut joints, &mut states) {
                continue;
            }
            let mut hasher = DefaultHasher::new();
            states[from..].hash(&mut hasher);
            ranges.push((at, from..states.len()));
            seen.push(Seen {
                sphere: c.sphere,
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
        let mut sun = std::mem::take(&mut self.sun_casters);
        let mut world = std::mem::take(&mut self.map_world);
        let limit = self.memory.shadow_casters();
        let held = sun.bytes();
        sun.begin();
        let to_light = (self.light.dir * -1.0).normalized();
        if s.normal_bias > 0.0 {
            let own = &mut self.map_own;
            own.normals.resize(own.points.len(), Vec3::ZERO);
        }
        let mut state = Vec::new();
        for ((at, range), seen) in ranges.iter().zip(&seen) {
            let c = &casters[*at];
            // The maps drawn now that it may cast into.
            let mask = (0..count)
                .filter(|&i| frame.redraw & (1 << i) != 0)
                .filter(|&i| casts_into(&frame.fits[i], seen.sphere))
                .fold(0u8, |m, i| m | (1 << i));
            if c.own.is_none() {
                if s.normal_bias > 0.0 {
                    // Its triangles are kept under each map's pull: seen
                    // under it too.
                    for (i, fit) in frame.fits.iter().enumerate().take(count) {
                        if frame.redraw & (1 << i) == 0 && casts_into(fit, seen.sphere) {
                            let reach = s.normal_bias * fit.texel;
                            pulled(&mut state, &states[range.clone()], to_light, reach, c.both);
                            sun.see(&state);
                        }
                    }
                } else if mask == 0 {
                    sun.see(&states[range.clone()]);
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
                core::array::from_fn::<u8, MAX_CASCADES, _>(|i| mask & (1 << i))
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
                    sun.loose(group, |out| own_triangles(mine, own, cuts, out, pull));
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
                    Some((p, both)) => pulled(
                        &mut state,
                        &states[range.clone()],
                        p.to_light,
                        p.reach,
                        both,
                    ),
                    None => {
                        state.clear();
                        state.extend_from_slice(&states[range.clone()]);
                    }
                }
                sun.add(&state, limit, group, |out| {
                    world_triangles(&mesh, joints, &c.matrix, cuts, &mut world, out, pull)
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
    pub cache: Cache,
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
            cache: Cache::default(),
        }
    }

    pub fn bytes(&self) -> u64 {
        let map = self.map.as_ref();
        map.map_or(0, |(_, v)| super::memory::view_bytes(v))
    }

    /// The planned maps were not drawn: the next plan draws them all.
    pub fn forget(&mut self) {
        self.cache.clear();
    }

    /// Let go of the atlas: the next frame draws every map into a new one.
    pub fn release(&mut self) {
        self.map = None;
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
        self.serial += 1;
        self.cache.clear();
    }

    /// The atlas and its serial number.
    pub fn view(&self) -> Option<(&wgpu::TextureView, u64)> {
        self.map.as_ref().map(|(_, v)| (v, self.serial))
    }

    /// Draw the maps of `frame.redraw`, each from its `casters`, into their
    /// tiles. Returns the bytes uploaded.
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
        for (i, draws) in casters.iter().enumerate().take(frame.count) {
            if frame.redraw & (1 << i) == 0 {
                continue;
            }
            let (buffer, group) = &self.matrices[i];
            let rows = super::shadow_map::matrix_bytes(&frame.fits[i].matrix);
            queue.write_buffer(buffer, 0, &rows);
            uploaded += rows.len() as u32;
            zone(encoder, ZONES[i]);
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
            pass.set_scissor_rect(x, y, frame.tile, frame.tile);
            pass.set_pipeline(&self.clear);
            pass.draw(0..3, 0..1);
            self.light.draw(&mut pass, group, draws);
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
        }
    }

    fn caster(x: f32, z: f32, state: u64) -> Seen {
        Seen {
            sphere: (Vec3::new(x, 2.0, z), 2.0),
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
    fn walking_draws_at_most_one_far_map_a_frame() {
        let mut cache = Cache::default();
        // 5 cm a frame: 3 m/s at 60 frames a second, for half a minute.
        let drawn = run(
            &mut cache,
            1800,
            |f| camera(0.0, f as f32 * 0.05),
            |_| vec![caster(0.0, 8.0, 1), caster(3.0, 90.0, 2)],
        );
        let far: Vec<u8> = drawn[1..].iter().map(|r| r & !1).collect();
        assert!(
            far.iter().all(|r| r.count_ones() <= 1),
            "one far map a frame"
        );
        let count = far.iter().filter(|r| **r != 0).count();
        // Kept for many frames: far under one a frame.
        assert!((3..200).contains(&count), "{count} far maps in 1800 frames");
        assert!(far.contains(&0b100), "the farthest one too");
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
        let drawn = run(
            &mut cache,
            9,
            |_| camera(0.0, 0.0),
            |f| {
                vec![
                    caster(0.0, 60.0, 1),
                    caster(6.0, 90.0, 2),
                    caster(f as f32 * 0.1, 8.0, 10 + f as u64),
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
    fn another_level_or_a_frame_without_a_plan_draws_every_map() {
        let mut cache = Cache::default();
        let a = [
            caster(0.0, 8.0, 1),
            caster(3.0, 40.0, 2),
            caster(6.0, 90.0, 3),
        ];
        let b = [
            caster(1.0, 9.0, 4),
            caster(2.0, 44.0, 5),
            caster(6.0, 90.0, 3),
        ];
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
        assert_eq!((plan(40.0, 4) & !1).count_ones(), 1, "coarser than needed");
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
        assert_eq!((sun.redraw & !1).count_ones(), 1, "{:b}", sun.redraw);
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
