//! The native profile's CPU T&L fallback over worker threads (issue #51,
//! Phase 4). Draws that stay on the CPU path are recorded as [`CpuJob`]s
//! and tessellated when the renderer's batch flushes: in one go on the
//! calling thread, or — when the batch holds enough work — in contiguous
//! chunks, one per worker (`std::thread::scope`), each with its own
//! scratch memory. The chunks' triangles are concatenated in submission
//! order, so the triangle stream, its painter tie-breaks and the counters
//! are exactly the single-threaded ones (`parallel_runs_emit_the_serial_stream`).
//!
//! The console simulation profiles don't defer: their T&L runs inside the
//! draw call, as on the consoles, and their counters (the N64 split, strict
//! mode) are taken there.

use std::collections::HashMap;

use super::sway::{self, Sway};
use trino_core::render3d::{
    MeshLayout, ScreenTri, SurfaceScratch, TnlContext, TnlScratch, TnlStats, tessellate_surface,
    tessellate_with,
};
use trino_core::{
    Blend, Caps, Color, EmissiveStrength, Mat34, Mesh, ModelParams, Shading, Vec3, surface, trace,
};

use super::affine::{Placed, Pose};
use super::batch::TexKey;
use super::cut::Cut;
use super::debug_view::{self, Traced, ViewNote, ViewTri};
use super::joints::Poses;
use super::{LinearTri, NO_SURFACE, SurfTri};

/// Below this many source triangles in a batch, one thread does it all
/// (spawning workers costs tens of microseconds).
pub const PARALLEL_MIN_TRIS: u32 = 2048;

/// What a job tessellates with.
#[derive(Clone, Copy, Debug)]
pub enum JobKind {
    /// `tessellate_with`: vertex colors (the screen-space triangle pass).
    Plain,
    /// `tessellate_surface`: shaded per pixel by the lit pipeline.
    Lit {
        set: u32,
        mask: u32,
        gloss: f32,
        metal: u8,
        toon: bool,
        linear: Option<LinearTri>,
    },
    /// A water surface: per pixel (`tessellate_surface`) or per vertex.
    Water {
        set: u32,
        gloss: f32,
        per_pixel: bool,
    },
    /// Inverted-hull outline along smooth normals (`toon.rs`, issue #400).
    HullOutline {
        outline: trino_core::HullOutline,
        linear: bool,
    },
    /// A billboard's two triangles, already built (kept in order).
    Ready([ScreenTri; 2]),
}

impl JobKind {
    /// Shaded in bands (`toon.rs`).
    pub fn toon(&self) -> bool {
        matches!(self, JobKind::Lit { toon: true, .. })
    }
}

/// One recorded CPU draw.
#[derive(Clone, Debug)]
pub struct CpuJob {
    pub kind: JobKind,
    pub model: u32,
    pub matrix: Mat34,
    pub params: ModelParams,
    /// Index into the frame's T&L contexts.
    pub ctx: u32,
    pub texture: Option<TexKey>,
    /// Source triangles (load balancing).
    pub tris: u32,
    /// The vertex colors weigh the draw's surface layers
    /// (`SurfaceLayers::vertex_weights`): the mesh is drawn white and its
    /// colors come out in [`ChunkOut::paint`].
    pub painted: bool,
    /// A painted draw whose vertex alpha is no opacity (a liquid's border).
    pub whole: bool,
    /// The swell a liquid's vertices ride.
    pub swell: Option<trino_core::water::WaveSet>,
    /// The wind that moves its vertices.
    pub sway: Option<Sway>,
    /// How far the draw's texture has scrolled (`UvScroll::offset`).
    pub offset: [u16; 2],
    /// Only the back faces (`Renderer::set_back_faces`, ADR 0085).
    pub back_faces: bool,
    /// What an opaque draw leaves out: under its texture's cutoff
    /// (`Renderer::set_alpha_cutoff`, ADR 0085), or to the other level of a
    /// change of detail (ADR 0132).
    pub cutoff: Option<Cut>,
    /// A palette draw (`palette.rs`), and its tint set: the mesh is drawn
    /// one vertex per corner, its weights come out in [`ChunkOut::paint`]
    /// and its surfaces in the triangles' gloss.
    pub palette: Option<u8>,
    /// A painted instance's vertex colors, in place of the mesh's
    /// (issue #372).
    pub mask: Option<std::sync::Arc<[[u8; 4]]>>,
    /// Its surfaces, for a palette job: the corners take them in place of the
    /// mesh's.
    pub surfaces: Option<std::sync::Arc<[[u8; 4]]>>,
    /// A debug view is on, and asks for the surfaces too ([`ChunkOut::view`]).
    pub view: Option<ViewNote>,
}

impl CpuJob {
    /// The draw's own tint (a linear draw's goes to the shader apart).
    fn tint(&self) -> Color {
        let p = self.params.tint;
        match &self.kind {
            JobKind::Lit {
                linear: Some(l), ..
            } => Color::rgba(l.tint.r, l.tint.g, l.tint.b, p.a),
            _ => p,
        }
    }
}

/// What the emissive of a triangle's draw adds to each corner's color when
/// its strength is not 1 (RGB, 1 = white; `trino_core::surface::glow`): the
/// core's colors are bytes and stop at white.
pub type TriGlow = [[f32; 3]; 3];
/// The weights a triangle's corners give its draw's surface layers.
pub type TriPaint = [[u8; 4]; 3];
/// A triangle of a draw whose vertices weigh nothing.
pub const NO_PAINT: TriPaint = [[255; 4]; 3];

/// One worker's memory, kept across frames.
pub struct Scratch {
    tnl: Box<TnlScratch>,
    surf: Box<SurfaceScratch>,
    /// A painted job's vertices, white with their own alpha.
    white: Vec<[u8; 4]>,
    /// A mesh's ramp biases, as colors (`toon.rs`).
    bias: Vec<[u8; 4]>,
    /// A swelling job's vertices, lifted.
    lifted: Vec<[u8; 12]>,
    /// A stretched or mirrored job's vertices, in the world.
    placed: Placed,
    /// A palette job's mesh, a vertex per corner.
    corners: super::palette::Corners,
    /// Its triangles' flat numbers.
    flats: Vec<u32>,
    /// Its pose.
    skin: Box<[Mat34; trino_core::POSE_JOINTS]>,
}

impl Scratch {
    pub fn new() -> Scratch {
        Scratch {
            tnl: Box::new(TnlScratch::new()),
            bias: Vec::new(),
            surf: Box::new(SurfaceScratch::new()),
            white: Vec::new(),
            lifted: Vec::new(),
            placed: Placed::default(),
            corners: Default::default(),
            flats: Vec::new(),
            skin: Box::new([Mat34::IDENTITY; trino_core::POSE_JOINTS]),
        }
    }
}

/// What a run of jobs produced: the triangles in order, their per-pixel
/// inputs (parallel to `tris`, `None` for plain ones), and per job the
/// triangles it added and its counters.
#[derive(Default)]
pub struct ChunkOut {
    pub tris: Vec<ScreenTri>,
    pub surf: Vec<Option<SurfTri>>,
    /// Per triangle, its glow (parallel to `tris`, only as long as the last
    /// job with one needs).
    pub glow: Vec<TriGlow>,
    /// Per triangle, the layer weights at its corners (RGB; parallel to
    /// `tris`, only as long as the last painted job needs).
    pub paint: Vec<TriPaint>,
    /// Per triangle, what a debug view reads of it (parallel to `tris`;
    /// empty without one).
    pub view: Vec<ViewTri>,
    pub per_job: Vec<(u32, TnlStats)>,
    /// Each job's T&L time, ns (the draw report's `cpu_us`; a clock read
    /// per job, tens of nanoseconds).
    pub ns: Vec<u64>,
}

/// Tessellate `jobs` with up to `threads` workers; the chunks come back in
/// job order. `pool` grows to one scratch per worker.
#[allow(clippy::too_many_arguments)]
pub fn run(
    caps: &Caps,
    meshes: &HashMap<u32, (Vec<u8>, MeshLayout)>,
    ctxs: &[TnlContext],
    poses: Poses<'_>,
    jobs: &[CpuJob],
    pool: &mut Vec<Scratch>,
    threads: usize,
) -> Vec<ChunkOut> {
    let total: u32 = jobs.iter().map(|j| j.tris).sum();
    let workers = if total >= PARALLEL_MIN_TRIS {
        threads.clamp(1, jobs.len().max(1))
    } else {
        1
    };
    while pool.len() < workers {
        pool.push(Scratch::new());
    }
    if workers == 1 {
        return vec![run_chunk(caps, meshes, ctxs, poses, jobs, &mut pool[0])];
    }
    let chunks = split(jobs, workers, total);
    std::thread::scope(|s| {
        let handles: Vec<_> = chunks
            .iter()
            .zip(pool.iter_mut())
            .enumerate()
            .map(|(i, (range, scratch))| {
                let part = &jobs[range.clone()];
                s.spawn(move || {
                    // Worker i's zones on track `worker i+1` (issue #130).
                    let _lane =
                        trace::bind_thread(trace::track::on(trace::track::WORKER, i as u8 + 1));
                    trino_core::zone!("tnl chunk");
                    run_chunk(caps, meshes, ctxs, poses, part, scratch)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("T&L worker panicked"))
            .collect()
    })
}

/// Contiguous job ranges of about `total / workers` source triangles each
/// (never empty, at most `workers`).
fn split(jobs: &[CpuJob], workers: usize, total: u32) -> Vec<std::ops::Range<usize>> {
    let target = total.div_ceil(workers as u32).max(1);
    let mut out = Vec::with_capacity(workers);
    let (mut start, mut acc) = (0, 0u32);
    for (i, j) in jobs.iter().enumerate() {
        acc += j.tris;
        if acc >= target && out.len() + 1 < workers {
            out.push(start..i + 1);
            start = i + 1;
            acc = 0;
        }
    }
    if start < jobs.len() {
        out.push(start..jobs.len());
    }
    out
}

fn run_chunk(
    caps: &Caps,
    meshes: &HashMap<u32, (Vec<u8>, MeshLayout)>,
    ctxs: &[TnlContext],
    poses: Poses<'_>,
    jobs: &[CpuJob],
    scratch: &mut Scratch,
) -> ChunkOut {
    let mut out = ChunkOut::default();
    for job in jobs {
        let before = out.tris.len();
        let t0 = web_time::Instant::now();
        let stats = run_job(meshes, ctxs, poses, job, scratch, &mut out);
        if !matches!(job.kind, JobKind::Ready(_) | JobKind::HullOutline { .. }) {
            surface::place(caps, &job.params, job.offset, &mut out.tris[before..]);
        }
        if out.glow.len() > before {
            // A draw out of the fog has one glow for all its triangles.
            let one = out.glow[before];
            out.glow.resize(out.tris.len(), one);
        }
        out.ns
            .push(t0.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        out.per_job.push(((out.tris.len() - before) as u32, stats));
    }
    out
}

/// `mesh` with its vertices on the swell, as `mesh_vertex` lifts them
/// (`shaders_tnl.wgsl`): up in the world, by the place and the normal each
/// has there. `painted`: its colors are a liquid's paint, whose foam holds
/// still.
fn lifted<'a>(
    mesh: Mesh<'a>,
    matrix: &Mat34,
    waves: &trino_core::water::WaveSet,
    painted: bool,
    out: &'a mut Vec<[u8; 12]>,
) -> Mesh<'a> {
    let axis = |i: usize| Vec3::new(matrix.m[0][i], matrix.m[1][i], matrix.m[2][i]);
    let (x, y, z) = (axis(0), axis(1), axis(2));
    let det = x.dot(y.cross(z));
    if det == 0.0 {
        return mesh;
    }
    // The world's up in the mesh's own space: the inverse's second column.
    let up = Vec3::new(y.cross(z).y, z.cross(x).y, x.cross(y).y) * (1.0 / det);
    out.clear();
    let mut reach = 0.0f32;
    out.extend((0..mesh.vertex_count).map(|i| {
        let p = mesh.position(i);
        let n = matrix.transform_dir(mesh.normal(i)).normalized();
        let mut v = trino_core::liquid::LiquidVertex::PLAIN;
        if painted {
            v.foam = mesh.color(i).r as f32 / 255.0;
        }
        let h = trino_core::Liquid::lift(waves, matrix.transform_point(p), n, &v);
        reach = reach.max(h.abs());
        let p = p + up * h;
        let [a, b, c] = [p.x, p.y, p.z].map(f32::to_le_bytes);
        [
            a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], c[0], c[1], c[2], c[3],
        ]
    }));
    let reach = reach * up.dot(up).sqrt();
    mesh.with_positions(out, reach).unwrap_or(mesh)
}

fn run_job(
    meshes: &HashMap<u32, (Vec<u8>, MeshLayout)>,
    ctxs: &[TnlContext],
    poses: Poses<'_>,
    job: &CpuJob,
    scratch: &mut Scratch,
    out: &mut ChunkOut,
) -> TnlStats {
    if let JobKind::Ready(tris) = job.kind {
        out.tris.extend_from_slice(&tris);
        out.surf.extend([None, None]);
        if let Some(note) = job.view {
            out.view.extend(tris.map(|t| ViewTri::card(&t, note)));
        }
        return TnlStats::default();
    }
    let Some((blob, layout)) = meshes.get(&job.model) else {
        return TnlStats::default();
    };
    let mesh = Mesh::from_layout(blob, layout).with_submesh(job.params.submesh);
    let mesh = match &job.mask {
        Some(colors) => mesh.with_colors(colors).unwrap_or(mesh),
        None => mesh,
    };
    let mesh = poses.attach(mesh, job.model, job.params.anim);
    if let JobKind::HullOutline { outline, linear } = job.kind {
        let joints = mesh.pose(job.params.anim, &mut scratch.skin[..]);
        let joints = &scratch.skin[..joints];
        let first = out.tris.len();
        let stats = tessellate_hull_outline(
            &ctxs[job.ctx as usize],
            &mesh,
            &job.matrix,
            joints,
            outline,
            linear,
            out,
        );
        if job.view.is_some() {
            out.view.extend(out.tris[first..].iter().map(ViewTri::hull));
        }
        return stats;
    }
    // Stretched or mirrored: from here on a still mesh in the world. (What
    // sways keeps the root its own matrix gives it.)
    let root = sway::root_of(&job.matrix);
    let mut job = job.clone();
    let joints = mesh.pose(job.params.anim, &mut scratch.skin[..]);
    let joints = &scratch.skin[..joints];
    let shape = Pose::of(&mesh, joints).under(&mesh, &job.matrix);
    let behind = job.back_faces && !job.params.double_sided;
    // (A palette's corners lose the skeleton: pose them into the world.)
    let mesh = if !shape.plain() || (job.palette.is_some() && mesh.joint_count() > 0) {
        let placed = scratch
            .placed
            .mesh(mesh, &job.matrix, joints, shape, behind);
        job.matrix = Mat34::IDENTITY;
        placed
    } else if behind {
        scratch.placed.seen_from_behind(mesh)
    } else {
        mesh
    };
    let job = &job;
    // (A liquid never sways, so one buffer does for both.)
    let mesh = match (&job.swell, &job.sway) {
        (Some(waves), _) => lifted(mesh, &job.matrix, waves, job.whole, &mut scratch.lifted),
        (None, Some(sway)) => sway.mesh(mesh, &job.matrix, root, &mut scratch.lifted),
        (None, None) => mesh,
    };
    // (A mesh past the corner limit keeps its vertex colors.)
    let mut tint_set = None;
    let mesh = match job.palette {
        Some(set)
            if super::palette::corners(&mesh, job.surfaces.as_deref(), &mut scratch.corners) =>
        {
            tint_set = Some(set);
            Mesh::from_tmdl(&scratch.corners.blob).expect("just written")
        }
        _ => mesh,
    };
    let mut ctx = &ctxs[job.ctx as usize];
    // A multiply draw fades to white in the fog, by its alpha (the linear
    // tier does it per pixel).
    let fades = fades(job, ctx).then(|| (ctx.light().fog, ctx.without_fog()));
    if let Some((_, clear)) = &fades {
        ctx = clear;
    }
    let first = out.tris.len();
    // A painted job: its colors as weights first (the unlit color of each
    // vertex of the stream, under a white tint), then the same stream drawn
    // from a white mesh. The colors decide neither culling nor splitting
    // (the alpha does, and it is kept), so the two passes give the same
    // triangles; `tessellate_with` and `tessellate_surface` do too.
    let mut params = job.params;
    if tint_set.is_some() {
        out.paint.resize(first, NO_PAINT);
        scratch.flats.clear();
        let white = ModelParams {
            tint: Color::rgba(255, 255, 255, params.tint.a),
            palette: None,
            ..params
        };
        let super::palette::Corners {
            weights, entries, ..
        } = &scratch.corners;
        let paint = &mut out.paint;
        tessellate_surface(
            ctx,
            &mut scratch.surf,
            &mesh.with_colors(weights).unwrap_or(mesh),
            &job.matrix,
            &white,
            &mut |_, v| paint.push(v.map(|v| [v.base.r, v.base.g, v.base.b, 0])),
        );
        let (mut at, flats) = (first, &mut scratch.flats);
        tessellate_surface(
            ctx,
            &mut scratch.surf,
            &mesh.with_colors(entries).unwrap_or(mesh),
            &job.matrix,
            &white,
            &mut |_, v| {
                for (paint, v) in paint[at].iter_mut().zip(v) {
                    paint[3] = v.base.r;
                }
                flats.push(u32::from(v[0].base.g) | u32::from(v[0].base.b) << 8);
                at += 1;
            },
        );
    }
    let unpainted = mesh;
    let mesh = if job.painted {
        params.palette = None;
        out.paint.resize(out.tris.len(), NO_PAINT);
        let weights = ModelParams {
            tint: Color::rgba(255, 255, 255, params.tint.a),
            ..params
        };
        let paint = &mut out.paint;
        // A liquid's alpha is no opacity: both passes draw it whole.
        let colored = if job.whole {
            scratch.white.clear();
            scratch.white.extend((0..mesh.vertex_count).map(|i| {
                let c = mesh.color(i);
                [c.r, c.g, c.b, 255]
            }));
            mesh.with_opaque_colors(&scratch.white).unwrap_or(mesh)
        } else {
            mesh
        };
        tessellate_surface(
            ctx,
            &mut scratch.surf,
            &colored,
            &job.matrix,
            &weights,
            &mut |_, v| paint.push(v.map(|v| [v.base.r, v.base.g, v.base.b, 255])),
        );
        if job.whole && !mesh.opaque_colors() {
            // The border the alpha draws, beside the colors.
            scratch.white.clear();
            scratch
                .white
                .extend((0..mesh.vertex_count).map(|i| [mesh.color(i).a, 0, 0, 255]));
            let first = out.tris.len();
            let mut at = first;
            tessellate_surface(
                ctx,
                &mut scratch.surf,
                &mesh.with_opaque_colors(&scratch.white).unwrap_or(mesh),
                &job.matrix,
                &weights,
                &mut |_, v| {
                    for (paint, v) in paint[at].iter_mut().zip(v) {
                        paint[3] = v.base.r;
                    }
                    at += 1;
                },
            );
        }
        scratch.white.clear();
        scratch.white.extend(
            (0..mesh.vertex_count)
                .map(|i| [255, 255, 255, if job.whole { 255 } else { mesh.color(i).a }]),
        );
        if job.whole {
            mesh.with_opaque_colors(&scratch.white).unwrap_or(mesh)
        } else {
            mesh.with_colors(&scratch.white).unwrap_or(mesh)
        }
    } else {
        mesh
    };
    let water = matches!(job.kind, JobKind::Water { .. });
    // A metal keeps part of the light's diffuse (its highlights are the lit
    // pipeline's).
    let dimmed;
    if params.metal > 0 && params.shading != Shading::Unlit && !water {
        dimmed = ctx.with_diffuse(surface::diffuse(params.metal));
        ctx = &dimmed;
    }
    // (Water sets carry their own emissive, a linear or toon draw its own.)
    let (linear, toon) = match job.kind {
        JobKind::Lit { linear, toon, .. } => (linear.is_some(), toon),
        _ => (false, false),
    };
    if toon {
        out.paint.resize(out.tris.len(), NO_PAINT);
        if mesh.has_toon() {
            let weights = ModelParams {
                tint: Color::rgba(255, 255, 255, params.tint.a),
                palette: None,
                ..params
            };
            scratch.bias.clear();
            scratch.bias.extend(
                (0..mesh.vertex_count).map(|i| [mesh.ramp_bias_byte(i), 255, 255, mesh.color(i).a]),
            );
            let bias_mesh = mesh.with_colors(&scratch.bias).unwrap_or(mesh);
            let paint = &mut out.paint;
            tessellate_surface(
                ctx,
                &mut scratch.surf,
                &bias_mesh,
                &job.matrix,
                &weights,
                &mut |_, v| paint.push(v.map(|v| [v.base.r, 0, 0, 255])),
            );
        }
    }
    let glows = glows(&params) && !water && !linear && !toon;
    if glows {
        push_glow(ctx, &mut scratch.tnl, &mesh, job, out);
        params.emissive = Color::BLACK;
    }
    let toon_emissive = toon.then(|| surface::glow(params.emissive, params.emissive_strength));
    let ChunkOut { tris, surf, .. } = out;
    let mut surface = |tri: ScreenTri, v: &[trino_core::render3d::SurfaceVert; 3], s: SurfTri| {
        tris.push(tri);
        surf.push(Some(SurfTri { v: *v, ..s }));
    };
    let stats = match job.kind {
        JobKind::Plain => tessellate_with(
            ctx,
            &mut scratch.tnl,
            &mesh,
            &job.matrix,
            &params,
            &mut |tri| {
                tris.push(tri);
                surf.push(None);
            },
        ),
        JobKind::Lit {
            set,
            mask,
            gloss,
            metal,
            toon: _,
            linear,
        } => {
            let s = SurfTri {
                v: [NO_SURFACE; 3],
                gloss,
                metal,
                set,
                mask,
                water: false,
                toon: toon_emissive,
                linear,
                palette: false,
            };
            tessellate_surface(
                ctx,
                &mut scratch.surf,
                &mesh,
                &job.matrix,
                &params,
                &mut |tri, v| surface(tri, v, s),
            )
        }
        JobKind::Water {
            set,
            gloss,
            per_pixel,
        } => {
            let s = SurfTri {
                v: [NO_SURFACE; 3],
                gloss,
                metal: 0,
                set,
                mask: 0,
                water: true,
                toon: None,
                linear: None,
                palette: false,
            };
            if per_pixel {
                tessellate_surface(
                    ctx,
                    &mut scratch.surf,
                    &mesh,
                    &job.matrix,
                    &params,
                    &mut |tri, v| surface(tri, v, s),
                )
            } else {
                tessellate_with(
                    ctx,
                    &mut scratch.tnl,
                    &mesh,
                    &job.matrix,
                    &params,
                    &mut |tri| surface(tri, &[NO_SURFACE; 3], s),
                )
            }
        }
        JobKind::Ready(_) | JobKind::HullOutline { .. } => unreachable!(),
    };
    if let Some(set) = tint_set {
        let set = u32::from(set) << 12;
        for (s, flat) in out.surf[first..].iter_mut().zip(&scratch.flats) {
            if let Some(s) = s {
                // (`pal_flat`: the strip's bit 14 goes to 23.)
                s.gloss = ((flat & 4095) | ((flat >> 14) & 1) << 23 | set) as f32;
                s.palette = true;
            }
        }
    }
    if toon {
        let fog = ctx.light().fog;
        let base_fog = !linear && fog.enabled();
        let mul = if params.blend == Blend::Multiply {
            255u8
        } else {
            0u8
        };
        let end = out.tris.len();
        if out.paint.len() < end {
            out.paint.resize(end, [[128, 0, mul, 255]; 3]);
        }
        for (tri, p) in out.tris[first..end].iter().zip(&mut out.paint[first..end]) {
            for (c, &z) in p.iter_mut().zip(&tri.w) {
                let f = if base_fog {
                    ((z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                c[1] = (f * 255.0 + 0.5) as u8;
                c[2] = mul;
            }
        }
    }
    if let Some((fog, _)) = &fades {
        for tri in &mut out.tris[first..] {
            for (c, z) in tri.colors.iter_mut().zip(tri.w) {
                let f = ((z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0);
                c.a = (c.a as f32 * (1.0 - f) + 0.5) as u8;
            }
        }
    }
    if let Some(note) = job.view {
        let mesh = if job.whole {
            // (As the draw was: its alpha is no opacity.)
            scratch.white.clear();
            scratch.white.extend((0..unpainted.vertex_count).map(|i| {
                let c = unpainted.color(i);
                [c.r, c.g, c.b, 255]
            }));
            let colors = &scratch.white;
            unpainted.with_opaque_colors(colors).unwrap_or(unpainted)
        } else {
            unpainted
        };
        let traced = Traced {
            mesh: &mesh,
            matrix: &job.matrix,
            params: &ModelParams {
                tint: job.tint(),
                ..job.params
            },
            painted: job.painted,
            water: match job.kind {
                JobKind::Water { set, .. } => Some(set),
                _ => None,
            },
            vertex_water: matches!(
                job.kind,
                JobKind::Water {
                    per_pixel: false,
                    ..
                }
            ),
            linear,
            note,
        };
        let traced_from = out.view.len();
        debug_view::trace(ctx, &mut scratch.surf, &traced, &mut out.view);
        if job.whole {
            // The border is in the weights' alpha, which the mesh above lost.
            let paint = out.paint.iter().skip(first);
            for (t, paint) in out.view[traced_from..].iter_mut().zip(paint) {
                t.painted(paint);
            }
        }
        if let Some(set) = tint_set {
            // A palette's weights and number, which its view reads the
            // surfaces with.
            let set = u32::from(set) << 12;
            let paint = out.paint.iter().skip(first).zip(&scratch.flats);
            for (t, (paint, flat)) in out.view[traced_from..].iter_mut().zip(paint) {
                t.raw = *paint;
                t.flat = (flat & 4095) | ((flat >> 14) & 1) << 23 | set;
            }
        }
        debug_assert_eq!(out.view.len(), out.tris.len(), "a surface per triangle");
    }
    stats
}

/// Does the fog take `job`'s alpha instead of its color
/// (`trino_core::Blend::Multiply`)?
fn fades(job: &CpuJob, ctx: &TnlContext) -> bool {
    let skip = matches!(
        job.kind,
        JobKind::Lit {
            linear: Some(_),
            ..
        } | JobKind::Lit { toon: true, .. }
    );
    job.params.blend == Blend::Multiply
        && job.params.water.is_none()
        && !skip
        && ctx.light().fog.enabled()
}

/// Does the emissive of a draw go past the T&L's vertex colors?
pub fn glows(params: &ModelParams) -> bool {
    let e = params.emissive;
    params.emissive_strength != EmissiveStrength::ONE && (e.r | e.g | e.b) != 0
}

/// The glow of each triangle `job` is about to add to `out`: its emissive
/// times its strength, dimmed by the fog.
///
/// With fog, how much of a light each corner lets through comes from the same
/// T&L: the mesh drawn black under a white emissive in a fog that fades to
/// black. Colors decide neither culling nor splitting, so the triangles are
/// the ones the job then emits, and a corner made by a split gets the mix
/// its color gets.
fn push_glow(
    ctx: &TnlContext,
    scratch: &mut TnlScratch,
    mesh: &Mesh,
    job: &CpuJob,
    out: &mut ChunkOut,
) {
    let p = &job.params;
    let glow = surface::glow(p.emissive, p.emissive_strength);
    out.glow.resize(out.tris.len(), [[0.0; 3]; 3]);
    if !ctx.light().fog.enabled() {
        // One value for them all: `run_chunk` extends the list to the job's
        // triangles once they are counted.
        out.glow.push([glow; 3]);
        return;
    }
    let through = ModelParams {
        tint: Color::rgba(0, 0, 0, p.tint.a),
        emissive: Color::WHITE,
        ..*p
    };
    let list = &mut out.glow;
    tessellate_with(
        &ctx.with_black_fog(),
        scratch,
        mesh,
        &job.matrix,
        &through,
        &mut |tri| list.push(tri.colors.map(|c| glow.map(|g| g * (c.r as f32 / 255.0)))),
    );
}

/// CPU T&L reference for the inverted-hull outline (`toon_outline.wgsl`,
/// issue #400, ADR 0115): poses vertices and smooth normals, projects to clip
/// space, pushes along `HullOutline::offset`, clips at the near plane, keeps
/// back faces only, and emits unlit fogged `ScreenTri`s.
fn tessellate_hull_outline(
    ctx: &TnlContext,
    mesh: &Mesh,
    matrix: &Mat34,
    joints: &[Mat34],
    outline: trino_core::HullOutline,
    linear: bool,
    out: &mut ChunkOut,
) -> TnlStats {
    use trino_core::{Vec2, Vec3};
    let (view, focal, screen) = ctx.projection();
    let near = ctx.near();
    if screen.x <= 0.0 || screen.y <= 0.0 || mesh.index_count < 3 {
        return TnlStats::default();
    }
    let proj_x = 2.0 * focal / screen.x;
    let proj_y = 2.0 * focal / screen.y;
    let mv = view.mul(matrix);
    let shape = Pose::of(mesh, joints).under(mesh, matrix);
    let mirrored = shape.mirrored;
    let skewed = shape.skewed;
    let fog = ctx.light().fog;
    let fog_on = fog.enabled();
    let base_enc = [
        outline.color.r as f32,
        outline.color.g as f32,
        outline.color.b as f32,
    ];
    let fog_enc = [fog.color.r as f32, fog.color.g as f32, fog.color.b as f32];
    let base_lin = trino_core::lit::linear(outline.color);
    let fog_lin = trino_core::lit::linear(fog.color);

    #[derive(Clone, Copy)]
    struct HullVert {
        clip: [f32; 4],
        rgb: [f32; 3],
    }

    let mv_normal = |m: &Mat34, n: Vec3| -> Vec3 {
        if skewed {
            m.normal_map().apply(n)
        } else {
            m.transform_dir(n)
        }
    };
    let mv_joints: Vec<Mat34> = joints.iter().map(|j| mv.mul(j)).collect();
    let posed_v = |j: usize, p: Vec3, n: Vec3| -> (Vec3, Vec3) {
        let m = mv_joints.get(j).unwrap_or(&mv);
        (m.transform_point(p), mv_normal(m, n))
    };

    let verts: Vec<HullVert> = (0..mesh.vertex_count)
        .map(|i| {
            let pos = mesh.position(i);
            let n_model = mesh.outline_normal(i);
            let (p_view, n_view) = if !mv_joints.is_empty() {
                let j0 = mesh.joint_of_vertex(i);
                let (p0, n0) = posed_v(j0, pos, n_model);
                if let Some([j1, j2, j3, w1, w2, w3]) = mesh.wide_raw(i) {
                    let (p1, n1) = posed_v(j1 as usize, pos, n_model);
                    let (p2, n2) = posed_v(j2 as usize, pos, n_model);
                    let (p3, n3) = posed_v(j3 as usize, pos, n_model);
                    let w0 =
                        (255u32.saturating_sub(w1 as u32 + w2 as u32 + w3 as u32)) as f32 / 255.0;
                    let (w1, w2, w3) = (w1 as f32 / 255.0, w2 as f32 / 255.0, w3 as f32 / 255.0);
                    (
                        p0 * w0 + p1 * w1 + p2 * w2 + p3 * w3,
                        n0 * w0 + n1 * w1 + n2 * w2 + n3 * w3,
                    )
                } else if let Some([j1, w1]) = mesh.blend_raw(i).filter(|b| b[1] != 0) {
                    let (p1, n1) = posed_v(j1 as usize, pos, n_model);
                    let w = w1 as f32 / 255.0;
                    (p0 + (p1 - p0) * w, n0 + (n1 - n0) * w)
                } else {
                    (p0, n0)
                }
            } else {
                (mv.transform_point(pos), mv_normal(&mv, n_model))
            };
            let vw = mesh.line_width_byte(i) as f32 / 255.0;
            let off = outline.offset(n_view, p_view.z, screen, vw);
            let clip = [
                p_view.x * proj_x + off.x,
                p_view.y * proj_y + off.y,
                p_view.z - near,
                p_view.z,
            ];
            let f = if fog_on {
                ((p_view.z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rgb = if linear {
                let c = base_lin + (fog_lin - base_lin) * f;
                [
                    trino_core::post::encode(c.x.max(0.0)) * 255.0,
                    trino_core::post::encode(c.y.max(0.0)) * 255.0,
                    trino_core::post::encode(c.z.max(0.0)) * 255.0,
                ]
            } else {
                [
                    base_enc[0] + (fog_enc[0] - base_enc[0]) * f,
                    base_enc[1] + (fog_enc[1] - base_enc[1]) * f,
                    base_enc[2] + (fog_enc[2] - base_enc[2]) * f,
                ]
            };
            HullVert { clip, rgb }
        })
        .collect();

    let lerp_v = |a: HullVert, b: HullVert, t: f32| HullVert {
        clip: core::array::from_fn(|k| a.clip[k] + (b.clip[k] - a.clip[k]) * t),
        rgb: core::array::from_fn(|k| a.rgb[k] + (b.rgb[k] - a.rgb[k]) * t),
    };
    let to_color = |rgb: [f32; 3]| {
        Color::rgba(
            rgb[0].clamp(0.0, 255.0).round() as u8,
            rgb[1].clamp(0.0, 255.0).round() as u8,
            rgb[2].clamp(0.0, 255.0).round() as u8,
            255,
        )
    };

    let tris_in = mesh.index_count / 3;
    let mut emitted = 0u32;
    let mut back_culled = 0u32;
    for t in 0..tris_in {
        let tri = [0, 1, 2].map(|k| verts[mesh.index(t * 3 + k) as usize]);
        // Clip against near plane (`clip[2] >= 0.0`, i.e., `view_z >= near`).
        let mut poly = [tri[0]; 4];
        let mut n = 0usize;
        for i in 0..3 {
            let a = tri[i];
            let b = tri[(i + 1) % 3];
            let da = a.clip[2];
            let db = b.clip[2];
            if da >= 0.0 {
                poly[n] = a;
                n += 1;
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                poly[n] = lerp_v(a, b, t);
                n += 1;
            }
        }
        if n < 3 {
            continue;
        }
        for k in 1..n - 1 {
            let mut vs = [poly[0], poly[k], poly[k + 1]];
            let project = |v: &HullVert| {
                let inv_w = 1.0 / v.clip[3].max(1e-6);
                let sx = (v.clip[0] * inv_w * 0.5 + 0.5) * screen.x;
                let sy = (0.5 - v.clip[1] * inv_w * 0.5) * screen.y;
                let sz = (v.clip[2] * inv_w).clamp(0.0, 1.0);
                (Vec2::new(sx, sy), sz, v.clip[3])
            };
            let p0 = project(&vs[0]);
            let p1 = project(&vs[1]);
            let p2 = project(&vs[2]);
            let area =
                (p1.0.x - p0.0.x) * (p2.0.y - p0.0.y) - (p1.0.y - p0.0.y) * (p2.0.x - p0.0.x);
            let is_back = if mirrored { area > 0.0 } else { area < 0.0 };
            if !is_back {
                back_culled += 1;
                continue;
            }
            let mut pts = [p0.0, p1.0, p2.0];
            let mut z = [p0.1, p1.1, p2.1];
            let mut w = [p0.2, p1.2, p2.2];
            if area < 0.0 {
                vs.swap(1, 2);
                pts.swap(1, 2);
                z.swap(1, 2);
                w.swap(1, 2);
            }
            let depth = w[0].max(w[1]).max(w[2]);
            out.tris.push(ScreenTri {
                pts,
                colors: vs.map(|v| to_color(v.rgb)),
                depth,
                z,
                uv: [Vec2::ZERO; 3],
                w,
            });
            out.surf.push(None);
            emitted += 1;
        }
    }
    TnlStats {
        tris_in: tris_in as u32,
        backfaced: back_culled,
        emitted,
        ..TnlStats::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
    use trino_core::{Transform3, Vec2, Vec3};

    /// A `n`×`n` grid of quads (two triangles each) with per-vertex colors.
    fn grid_tmdl(n: u16) -> Vec<u8> {
        let mut pos = Vec::new();
        let mut col = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                pos.push([x as f32 - n as f32 / 2.0, 0.0, y as f32 - n as f32 / 2.0]);
                col.push([(x * 13 % 256) as u8, (y * 29 % 256) as u8, 90, 255]);
            }
        }
        let mut idx = Vec::new();
        let w = n + 1;
        for y in 0..n {
            for x in 0..n {
                let a = y * w + x;
                idx.extend([a, a + w, a + 1, a + 1, a + w, a + w + 1]);
            }
        }
        let mut b = Vec::new();
        b.extend_from_slice(b"TMDL");
        b.extend_from_slice(&(pos.len() as u32).to_le_bytes());
        b.extend_from_slice(&(idx.len() as u32).to_le_bytes());
        for p in &pos {
            for v in p {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        for _ in &pos {
            for v in [0.0f32, 1.0, 0.0] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        for c in &col {
            b.extend_from_slice(c);
        }
        for i in &idx {
            b.extend_from_slice(&i.to_le_bytes());
        }
        b
    }

    #[test]
    fn parallel_runs_emit_the_serial_stream() {
        let blob = grid_tmdl(24);
        let mesh = Mesh::from_tmdl(&blob).expect("grid parses");
        let layout = mesh.layout(&blob);
        let tris = (mesh.index_count / 3) as u32;
        let mut meshes = HashMap::new();
        meshes.insert(7u32, (blob.clone(), layout));
        let camera = Camera3 {
            eye: Vec3::new(3.0, 9.0, -14.0),
            target: Vec3::ZERO,
            ..Camera3::default()
        };
        let mut light = DEFAULT_LIGHT;
        light.fog.near = 6.0;
        light.fog.far = 30.0;
        light.fog.color = Color::rgb(90, 100, 140);
        let ctxs = [TnlContext::new(&camera, &light, Vec2::new(640.0, 480.0))];
        // Forty draws at different places (some crossing the near plane
        // and the guard band, some culled), every shading, tints.
        let jobs: Vec<CpuJob> = (0..40)
            .map(|k| {
                let t = Transform3 {
                    position: Vec3::new((k % 8) as f32 * 6.0 - 21.0, 0.0, (k / 8) as f32 * 5.0),
                    rotation: Vec3::new(0.0, k as f32 * 0.3, 0.0),
                    scale: Vec3::ONE,
                };
                CpuJob {
                    kind: JobKind::Plain,
                    model: 7,
                    matrix: t.matrix(),
                    params: ModelParams {
                        shading: [
                            trino_core::Shading::Gouraud,
                            trino_core::Shading::Flat,
                            trino_core::Shading::Unlit,
                        ][k % 3],
                        tint: Color::rgba(255, 200 + k as u8, 255, 200 + k as u8),
                        double_sided: k % 5 == 0,
                        ..ModelParams::DEFAULT
                    },
                    ctx: 0,
                    texture: None,
                    tris,
                    painted: false,
                    whole: false,
                    swell: None,
                    sway: None,
                    offset: [0, 0],
                    back_faces: false,
                    cutoff: None,
                    palette: None,
                    mask: None,
                    surfaces: None,
                    view: None,
                }
            })
            .collect();
        let flat = |chunks: Vec<ChunkOut>| {
            let mut tris = Vec::new();
            let mut per_job = Vec::new();
            for c in chunks {
                tris.extend(c.tris.iter().map(|t| format!("{t:?}")));
                per_job.extend(c.per_job);
            }
            (tris, per_job)
        };
        let none = crate::renderer::joints::JointPoses::default();
        let poses = Poses {
            layered: &[],
            cache: &[],
            joints: &none,
        };
        let mut pool = Vec::new();
        let serial = flat(run(&Caps::PC, &meshes, &ctxs, poses, &jobs, &mut pool, 1));
        assert!(serial.0.len() > 10_000, "a real workload");
        for threads in [2, 3, 8, 64] {
            let chunks = run(&Caps::PC, &meshes, &ctxs, poses, &jobs, &mut pool, threads);
            assert_eq!(chunks.len(), threads.min(jobs.len()), "{threads} workers");
            assert_eq!(flat(chunks), serial, "{threads} workers");
        }
        // A small batch stays on one thread.
        let small = run(&Caps::PC, &meshes, &ctxs, poses, &jobs[..1], &mut pool, 8);
        assert_eq!(small.len(), 1);
    }

    #[test]
    fn chunks_cover_the_jobs_in_order() {
        let job = |tris| CpuJob {
            kind: JobKind::Plain,
            model: 0,
            matrix: Mat34::IDENTITY,
            params: ModelParams::DEFAULT,
            ctx: 0,
            texture: None,
            tris,
            painted: false,
            whole: false,
            swell: None,
            sway: None,
            offset: [0, 0],
            back_faces: false,
            cutoff: None,
            palette: None,
            mask: None,
            surfaces: None,
            view: None,
        };
        let jobs: Vec<CpuJob> = [900, 10, 10, 10, 500, 500, 2000, 1, 1]
            .into_iter()
            .map(job)
            .collect();
        for workers in 1..=12 {
            let total = jobs.iter().map(|j| j.tris).sum();
            let ranges = split(&jobs, workers, total);
            assert!(ranges.len() <= workers && !ranges.is_empty());
            let mut next = 0;
            for r in &ranges {
                assert_eq!(r.start, next);
                assert!(r.end > r.start);
                next = r.end;
            }
            assert_eq!(next, jobs.len());
        }
    }
}
