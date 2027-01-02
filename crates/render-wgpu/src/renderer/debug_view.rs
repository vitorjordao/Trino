//! The debug views (issue #362, ADR 0119): the frame's 3D drawn a second
//! time into a target of floats, each pixel one thing its surface is made of
//! (`debug_view.wgsl`; `trino_core::debug_view` is the reference), then shown
//! in the lit frame's place. The lit frame itself is drawn as ever.
//!
//! The second pass reads the frame's own draw calls: the screen-space
//! triangles of the CPU T&L with a [`ViewVertex`] each, and the GPU T&L's
//! instances with a tag each. What a view needs and a frame does not keep is
//! noted while a view is on ([`ViewNote`]) and at no other time; the
//! pipelines are made for the view that is on, at its first frame.

use std::collections::HashMap;

use trino_core::debug_view::{
    self as reference, BACKGROUND, DebugProbe, DebugView, HEAT_COLORS, LOD_COLORS, LodTag,
    ViewKind, WIRE_COLOR,
};
use trino_core::render3d::{
    ScreenTri, SurfaceScratch, TexWrap, TnlContext, tessellate_surface, tessellate_water_surface,
};
use trino_core::texel_density;
use trino_core::{AmbientOcclusion, Color, Mat34, Mesh, ModelParams, Vec3};

use super::batch::{Segment, TexKey, TriKind};
use super::cut::{self, Cut, Share};
use super::gpu_tnl::{self, Faces};
use super::{
    OFFSCREEN_FORMAT, PcRenderer, TriVertex, ao, depth_as_float, pipes, surface, writes_depth,
};

const VALUES: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const COMMON: &str = include_str!("debug_view.wgsl");
const TRI: &str = include_str!("debug_view_tri.wgsl");
const MESH: &str = include_str!("debug_view_mesh.wgsl");
const PLAIN: &str = include_str!("debug_view_plain.wgsl");
const MAPS: &str = include_str!("debug_view_maps.wgsl");
const PALETTE: &str = include_str!("debug_view_palette.wgsl");
const DEEP: &str = include_str!("debug_view_deep.wgsl");

/// What a draw's textures are, which decides the module that reads them and
/// its textures' layout.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Read {
    /// A texture, its layers, its detail.
    Plain,
    /// A surface's maps besides (`TexKey::has_maps`).
    Maps,
    /// A palette's surfaces (`palette.wgsl`).
    Palette,
}

impl Read {
    pub(super) fn of(texture: Option<TexKey>) -> Read {
        match texture {
            Some(t) if t.palette != 0 => Read::Palette,
            Some(t) if t.has_maps() => Read::Maps,
            _ => Read::Plain,
        }
    }
}

/// The first alpha a blended draw shows in a view: a tenth.
const SHOWS: u8 = 26;

/// What a draw says of itself while a view is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewNote {
    /// [`LodTag::slot`].
    slot: u8,
    /// The first alpha it shows, if it blends ([`Views::set_share`]).
    pub shows: u8,
    /// Its vertices are its triangles' corners, three each: the edges need
    /// to tell them apart.
    pub corners: bool,
}

/// In `ViewVary::tag.x`: the linear light shades the draw.
pub const LINEAR: u32 = 1 << 24;

/// `ViewVary::tag.x`.
pub fn tag(params: &ModelParams, note: ViewNote, painted: bool, water: Option<u32>) -> u32 {
    params.gloss as u32
        | (params.metal as u32) << 8
        | (note.slot as u32) << 16
        | (painted as u32) << 19
        | water.map_or(0, |set| 1 << 20 | (set & 7) << 21)
}

/// The draw call's bits of `ViewVary::tag.y`; over them the 13 of a [`Cut`].
pub const CALL: u32 = (1 << 19) - 1;

/// `ViewVary::tag.y` of a draw that leaves `cut` out: some of its texels, and
/// the pixels the other level has while its detail changes (ADR 0132). One
/// that blends leaves out what is under `shows` ([`ViewNote::shows`]).
pub fn cut_tag(opaque: bool, cut: Option<Cut>, shows: u8) -> u32 {
    (match (opaque, cut) {
        (true, None) => 0,
        (true, Some(cut)) => cut.bits() as u32,
        (false, _) => shows as u32,
    }) << 19
}

/// What a view reads of a CPU triangle past its [`ScreenTri`].
#[derive(Clone, Copy, Debug)]
pub struct ViewTri {
    world: [Vec3; 3],
    normal: [Vec3; 3],
    base: [Color; 3],
    pub raw: [[u8; 4]; 3],
    tag: u32,
    /// Under the linear light, whose shader multiplies it in; else white.
    tint: Color,
    /// The camera's place.
    eye: Vec3,
    /// [`ViewNote::shows`].
    shows: u8,
    what: What,
    /// A palette draw's number (`pal_flat` in `palette.wgsl`); 0 else.
    pub flat: u32,
}

/// What a triangle is to the views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Surface,
    /// Light on the surface under it, which the views read instead: a
    /// ripple's ring. It was shaded and has edges all the same.
    Overlay,
    /// A toon outline's hull: in no view.
    Nothing,
}

impl ViewTri {
    /// A triangle that no model's surface is behind (a billboard): its color,
    /// and no light.
    fn of(tri: &ScreenTri) -> ViewTri {
        ViewTri {
            world: [Vec3::ZERO; 3],
            normal: [Vec3::ZERO; 3],
            base: tri.colors,
            raw: [[255; 4]; 3],
            tag: 0,
            tint: Color::WHITE,
            eye: Vec3::ZERO,
            shows: SHOWS,
            what: What::Surface,
            flat: 0,
        }
    }

    pub fn card(tri: &ScreenTri, note: ViewNote) -> ViewTri {
        ViewTri {
            tag: tag(&ModelParams::DEFAULT, note, false, None),
            shows: note.shows,
            ..ViewTri::of(tri)
        }
    }

    pub fn hull(tri: &ScreenTri) -> ViewTri {
        ViewTri {
            what: What::Nothing,
            ..ViewTri::of(tri)
        }
    }

    /// The weights its draw has (`ChunkOut::paint`), a liquid's border among
    /// them.
    pub fn painted(&mut self, paint: &super::cpu_tnl::TriPaint) {
        self.raw = *paint;
    }

    fn overlay(tri: &ScreenTri) -> ViewTri {
        ViewTri {
            what: What::Overlay,
            ..ViewTri::of(tri)
        }
    }
}

/// A draw as the views see it, for [`trace`].
pub struct Traced<'a> {
    pub mesh: &'a Mesh<'a>,
    pub matrix: &'a Mat34,
    /// As the frame draws it, but for the tint, which is the draw's own.
    pub params: &'a ModelParams,
    /// Its vertex colors weigh its layers (`CpuJob::painted`).
    pub painted: bool,
    pub water: Option<u32>,
    /// Its water is shaded per vertex.
    pub vertex_water: bool,
    /// The linear light shades it.
    pub linear: bool,
    pub note: ViewNote,
}

/// The surfaces of the triangles that the frame's own tessellation makes of a
/// draw (a ripple's rings aside), in their order, appended to `out`.
/// Colors decide neither what is culled nor what is split, so a second pass
/// with other ones gives the same triangles.
pub fn trace(ctx: &TnlContext, scratch: &mut SurfaceScratch, d: &Traced, out: &mut Vec<ViewTri>) {
    let p = d.params;
    let first = out.len();
    let tag = tag(p, d.note, d.painted, d.water) | if d.linear { LINEAR } else { 0 };
    let tessellate = match d.vertex_water {
        true => tessellate_water_surface,
        false => tessellate_surface,
    };
    let white = Color::rgba(255, 255, 255, p.tint.a);
    let plain = ModelParams {
        tint: if d.linear { white } else { p.tint },
        palette: if d.painted { None } else { p.palette },
        ..*p
    };
    tessellate(ctx, scratch, d.mesh, d.matrix, &plain, &mut |tri, v| {
        let base = v.map(|v| match d.painted {
            true => Color {
                a: v.base.a,
                ..plain.tint
            },
            false => v.base,
        });
        out.push(ViewTri {
            world: v.map(|v| v.pos),
            normal: v.map(|v| v.normal),
            base,
            tag,
            tint: if d.linear { p.tint } else { Color::WHITE },
            eye: ctx.camera().eye,
            shows: d.note.shows,
            ..ViewTri::of(&tri)
        });
    });
    // The colors as they were baked.
    let raw = ModelParams {
        tint: white,
        palette: None,
        ..*p
    };
    let mut at = first;
    tessellate(ctx, scratch, d.mesh, d.matrix, &raw, &mut |_, v| {
        if let Some(t) = out.get_mut(at) {
            t.raw = v.map(|v| [v.base.r, v.base.g, v.base.b, 255]);
        }
        at += 1;
    });
    debug_assert_eq!(at, out.len(), "the two passes give the same triangles");
}

/// `ViewTriIn`: one for each of the frame's [`TriVertex`].
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ViewVertex {
    pos: [f32; 2],
    depth: [f32; 2],
    uv: [f32; 2],
    world: [f32; 3],
    normal: [f32; 3],
    base: [u8; 4],
    raw: [u8; 4],
    tag: [u32; 2],
    tex: [u16; 2],
    tint: [u8; 4],
    eye: [f32; 3],
    flat: u32,
}

impl ViewVertex {
    /// Of a triangle that is no surface: outside the picture.
    const NOWHERE: ViewVertex = ViewVertex {
        pos: [-10.0; 2],
        depth: [0.5, 1.0],
        uv: [0.0; 2],
        world: [0.0; 3],
        normal: [0.0; 3],
        base: [0; 4],
        raw: [0; 4],
        tag: [0; 2],
        tex: [0; 2],
        tint: [255; 4],
        eye: [0.0; 3],
        flat: 0,
    };

    /// Of a vertex the batches did not push: a shadow's.
    fn of(v: &TriVertex) -> ViewVertex {
        ViewVertex {
            pos: v.pos,
            depth: [v.depth, v.w],
            uv: v.uv,
            tag: [0, cut_tag(false, None, SHOWS)],
            ..ViewVertex::NOWHERE
        }
    }
}

/// The views' state in a renderer: what was asked, and the frame's notes.
pub struct Views {
    asked: DebugView,
    range: (f32, f32),
    /// The target and tolerance of [`DebugView::Density`] that was asked
    /// for, and the project's, which holds without one.
    density: Option<(f32, f32)>,
    project_density: (f32, f32),
    /// `TRINO_VIEW`'s line is still to be said.
    notice: bool,
    /// This frame's: what was asked when it began.
    now: DebugView,
    lod: LodTag,
    /// The first alpha that what blends shows now.
    shows: u8,
    /// Beside the batch's pending triangles, as long as the last draw that
    /// said something.
    pending: Vec<ViewTri>,
    verts: Vec<ViewVertex>,
    gpu: Option<Box<ViewGpu>>,
    /// The picture in the target of values is this view's.
    shown: DebugView,
    /// A render target is open: what is drawn is no part of the screen's view.
    in_target: bool,
}

impl Default for Views {
    fn default() -> Views {
        Views {
            asked: DebugView::Off,
            range: reference::DEFAULT_RANGE,
            density: None,
            project_density: reference::DEFAULT_DENSITY,
            notice: false,
            now: DebugView::Off,
            lod: LodTag::BASE,
            shows: SHOWS,
            pending: Vec::new(),
            verts: Vec::new(),
            gpu: None,
            shown: DebugView::Off,
            in_target: false,
        }
    }
}

impl Views {
    /// A view for a renderer in `old`'s place.
    pub fn take_over(&mut self, old: &Views) {
        self.asked = old.asked;
        self.range = old.range;
        self.density = old.density;
        self.project_density = old.project_density;
    }

    pub fn begin_frame(&mut self) {
        self.now = self.asked;
        self.lod = LodTag::BASE;
        self.shows = SHOWS;
        self.pending.clear();
        self.verts.clear();
        self.in_target = false;
        // (The last frame's values: a frame without 3D draws none.)
        self.shown = DebugView::Off;
        if !self.now.is_active() {
            // Nothing of a view stays once none is looked at.
            self.gpu = None;
        }
    }

    /// Is a view on this frame?
    pub fn on(&self) -> bool {
        self.now.is_active()
    }

    /// Is the lit frame out of sight?
    pub fn covers(&self) -> bool {
        self.on() && self.now.kind() != ViewKind::Edge
    }

    pub fn set_lod(&mut self, lod: LodTag) {
        self.lod = lod;
    }

    /// The draws from here on have this share of a change of detail. What
    /// blends fades by its opacity then, and is shown by the one it had
    /// before: the first alpha shown fades with it.
    pub fn set_share(&mut self, share: Option<Share>) {
        self.shows = share.map_or(SHOWS, |s| s.faded_alpha(SHOWS));
    }

    /// A render target begins or ends: its picture is never drawn twice.
    pub fn target(&mut self, open: bool) {
        self.in_target = open;
    }

    /// What the draw that is being recorded says of itself, with a view on.
    /// The GPU T&L notes a render target's draws too: every instance of a
    /// frame has its tag beside it.
    pub fn note(&self) -> Option<ViewNote> {
        self.on().then(|| ViewNote {
            slot: self.lod.slot(),
            shows: self.shows,
            corners: self.now.kind() == ViewKind::Edge,
        })
    }

    /// The same for a draw of the CPU T&L, which makes a second pass over it
    /// for the view: none in a render target.
    pub fn cpu_note(&self) -> Option<ViewNote> {
        self.note().filter(|_| !self.in_target)
    }

    /// The surfaces of the triangles a job added at `before`.
    pub fn add(&mut self, before: usize, tris: &[ViewTri], all: &[ScreenTri]) {
        if self.on() {
            self.fill(before, all);
            self.pending.extend_from_slice(tris);
        }
    }

    /// The same for a draw tessellated on the spot (the console profiles).
    pub fn trace(
        &mut self,
        ctx: &TnlContext,
        scratch: &mut SurfaceScratch,
        (mesh, matrix, params): (&Mesh, &Mat34, &ModelParams),
        water: Option<u32>,
        (before, all): (usize, &[ScreenTri]),
    ) {
        let Some(note) = self.cpu_note() else { return };
        self.fill(before, all);
        let draw = Traced {
            mesh,
            matrix,
            params,
            painted: false,
            water,
            // (A console's look has the per-vertex tiers alone.)
            vertex_water: water.is_some(),
            linear: false,
            note,
        };
        trace(ctx, scratch, &draw, &mut self.pending);
        // What the draw made past its surface: the rings of its ripples.
        let rings = all.get(self.pending.len()..).unwrap_or_default();
        self.pending.extend(rings.iter().map(ViewTri::overlay));
    }

    /// And for a billboard.
    pub fn cards(&mut self, before: usize, all: &[ScreenTri]) {
        let Some(note) = self.cpu_note() else { return };
        self.fill(before, all);
        let cards = all[before..].iter().map(|t| ViewTri::card(t, note));
        self.pending.extend(cards);
    }

    fn fill(&mut self, to: usize, all: &[ScreenTri]) {
        let from = self.pending.len().min(to);
        self.pending.truncate(to);
        self.pending.extend(all[from..to].iter().map(ViewTri::of));
    }

    /// The batch is in the frame's vertices.
    pub fn end_batch(&mut self) {
        self.pending.clear();
    }

    /// The vertices of pending triangle `index`, drawn with `texture` and
    /// this pipeline.
    pub fn push(
        &mut self,
        tri: &ScreenTri,
        index: usize,
        (texture, [mode, detail]): (Option<TexKey>, [u16; 2]),
        kind: TriKind,
        cut: Cut,
    ) {
        if !self.on() {
            return;
        }
        let t = self
            .pending
            .get(index)
            .copied()
            .unwrap_or_else(|| ViewTri::of(tri));
        let edges = matches!(self.now, DebugView::Overdraw | DebugView::Wire);
        if t.what == What::Nothing || t.what == What::Overlay && !edges {
            self.verts.extend([ViewVertex::NOWHERE; 3]);
            return;
        }
        let card = texture.is_some_and(|t| t.wrap == TexWrap::Cutout);
        let (opaque, holes) = (kind_is_opaque(kind), kind_is_cut(kind));
        let cut = if card {
            // (Its own half, and its share of a change of detail.)
            let own = Cut::at(cut::HALF);
            Some(if cut.share_bits() == 0 { own } else { cut })
        } else {
            holes.then_some(cut)
        };
        let tex = [mode | (card as u16) << 2, detail];
        // A card is cut whether it blends or not.
        let cut = cut_tag(opaque || card, cut, t.shows);
        for i in 0..3 {
            let (w, n, c) = (t.world[i], t.normal[i], t.base[i]);
            self.verts.push(ViewVertex {
                pos: [tri.pts[i].x, tri.pts[i].y],
                depth: [tri.z[i], tri.w[i]],
                uv: [tri.uv[i].x, tri.uv[i].y],
                world: [w.x, w.y, w.z],
                normal: [n.x, n.y, n.z],
                base: [c.r, c.g, c.b, c.a],
                raw: t.raw[i],
                tag: [t.tag, cut],
                tex,
                tint: [t.tint.r, t.tint.g, t.tint.b, 255],
                eye: [t.eye.x, t.eye.y, t.eye.z],
                flat: t.flat,
            });
        }
    }

    /// One vertex for each of `all`: what the batches did not push is a
    /// shadow's.
    pub fn level(&mut self, all: &[TriVertex]) {
        if self.on() {
            let from = self.verts.len().min(all.len());
            self.verts.extend(all[from..].iter().map(ViewVertex::of));
        }
    }

    /// The vertices are another picture's from here on (a render target's
    /// are never drawn twice).
    pub fn forget(&mut self) {
        self.verts.clear();
    }
}

/// Does its pipeline write depth?
fn kind_is_opaque(kind: TriKind) -> bool {
    use TriKind as K;
    matches!(
        kind,
        K::Plain | K::Lit | K::Linear(_) | K::Toon | K::ToonLinear(_)
    ) || kind_is_cut(kind)
}

fn kind_is_cut(kind: TriKind) -> bool {
    use TriKind as K;
    matches!(
        kind,
        K::PlainCut | K::LitCut | K::LinearCut(_) | K::ToonCut | K::ToonLinearCut(_)
    )
}

fn kind_is_shadow(kind: TriKind) -> bool {
    use TriKind as K;
    matches!(kind, K::Shadow | K::ShadowMark | K::ShadowApply)
}

/// What a pipeline of a view does with a fragment.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Role {
    /// Writes its value, and its depth when the draw is opaque.
    Value { depth: bool },
    /// Adds one, cut or not.
    Count { depth: bool },
    /// Only its depth, where it is not cut.
    Holes,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct PipeKey {
    view: DebugView,
    /// The GPU T&L's meshes; else the CPU's triangles.
    mesh: bool,
    /// What its textures are.
    read: Read,
    /// An opaque draw of a surface that writes the depth of what it shows.
    deep: bool,
    faces: Faces,
    role: Role,
}

/// The views' targets, buffers and pipelines: there while a view is on.
struct ViewGpu {
    size: (u32, u32),
    values_tex: wgpu::Texture,
    values: wgpu::TextureView,
    depth: wgpu::TextureView,
    verts: wgpu::Buffer,
    tags: wgpu::Buffer,
    pipes: HashMap<PipeKey, wgpu::RenderPipeline>,
    /// The module of a view on each path, for each kind of textures.
    modules: HashMap<(DebugView, bool, Read), wgpu::ShaderModule>,
    /// By `PipeKey::read`, the CPU path's layout and the GPU path's.
    layouts: [[wgpu::PipelineLayout; 2]; 3],
    show: wgpu::RenderPipeline,
    show_bgl: wgpu::BindGroupLayout,
    show_params: wgpu::Buffer,
    show_bg: wgpu::BindGroup,
    ao: Option<ao::AoPass>,
}

/// The GPU path's vertex stage of a palette draw: its stream at location 15
/// (`SurfVertex`), as `surface.rs` takes it for the lit frame.
fn palette_mesh() -> String {
    let mut source = MESH.to_string();
    for (from, to) in [
        (
            "@builtin(vertex_index) index: u32) -> ViewVary {",
            "@builtin(vertex_index) index: u32, @location(15) corner: vec2<u32>) -> ViewVary {",
        ),
        (
            "out.raw = vec4<f32>(v.color) / 255.0;",
            "out.raw = pal_weights(corner);",
        ),
        (
            "out.tex = vec2<f32>(m.out.params.y, 0.0);",
            "out.tex = vec2<f32>(pal_flat(corner.x, inst.palette.x), 0.0);",
        ),
    ] {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        source = source.replace(from, to);
    }
    source
}

/// The CPU path's of a palette draw: its number is the triangle's.
fn palette_tri() -> String {
    let from = "out.tex = vec2<f32>(f32(in.tex.y), f32(in.tex.x));";
    assert_eq!(TRI.matches(from).count(), 1, "{from}");
    TRI.replace(from, "out.tex = vec2<f32>(f32(in.flat), f32(in.tex.x));")
}

/// The module that draws `view` on a path, of draws that `read` so.
pub(crate) fn wgsl(view: DebugView, mesh: bool, read: Read, webgl2: bool) -> String {
    let base = if mesh {
        gpu_tnl::MESH_WATER_WGSL
    } else {
        super::SCENE_WGSL
    };
    let path = match (mesh, read) {
        (true, Read::Palette) => palette_mesh(),
        (true, _) => MESH.to_string(),
        (false, Read::Palette) => palette_tri(),
        (false, _) => TRI.to_string(),
    };
    let number = view as u32;
    // (What marches can write the depth of what it shows.)
    // (A view of maps reads a ground's slots too: one module for both, which
    // only a developer's views pay for.)
    let (surf, read, deep) = match read {
        Read::Plain => (String::new(), PLAIN, ""),
        Read::Maps => (surface::ground_wgsl(), MAPS, DEEP),
        Read::Palette => (surface::PALETTE_WGSL.to_string(), PALETTE, DEEP),
    };
    let source =
        format!("{base}\n{surf}\nconst VIEW: u32 = {number}u;\n{COMMON}\n{path}\n{read}\n{deep}");
    if webgl2 {
        depth_as_float(&source)
    } else {
        source
    }
}

/// The module that shows the values: the core's palettes as functions, then
/// `debug_view_show.wgsl`.
pub(crate) fn show_wgsl() -> String {
    // The density's colors as bytes, so that the shader rounds as
    // `texel_density::view_color` does.
    let bytes = |name: &str, c: [u8; 3]| {
        let [r, g, b] = c.map(|v| format!("{v}.0"));
        format!("const {name} = vec3<f32>({r}, {g}, {b});\n")
    };
    let of = |c: Color| [c.r, c.g, c.b];
    let density = bytes("ON_TARGET", of(texel_density::VIEW_ON_TARGET))
        + &bytes("UNDER", of(texel_density::VIEW_UNDER))
        + &bytes("OVER", of(texel_density::VIEW_OVER))
        + &bytes("NO_TEXTURE", reference::NO_TEXTURE);
    let palette = |name: &str, colors: &[[u8; 3]]| {
        let mut s = format!("fn {name}(i: u32) -> vec3<f32> {{\n    switch i {{\n");
        let (last, rest) = colors.split_last().expect("a palette has colors");
        let rgb = |c: &[u8; 3]| {
            let [r, g, b] = c.map(|v| format!("{v}.0"));
            format!("return vec3<f32>({r}, {g}, {b}) / 255.0;")
        };
        for (i, c) in rest.iter().enumerate() {
            s += &format!("        case {i}u: {{ {} }}\n", rgb(c));
        }
        s + &format!("        default: {{ {} }}\n    }}\n}}\n", rgb(last))
    };
    density
        + &palette("lod_palette", &LOD_COLORS)
        + &palette("heat_palette", &HEAT_COLORS)
        + include_str!("debug_view_show.wgsl")
}

fn target(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn vertex_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(256).next_power_of_two(),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl ViewGpu {
    /// `groups`: the globals', the 3D textures', the light sets' and the
    /// water's layouts.
    fn new(
        device: &wgpu::Device,
        size: (u32, u32),
        groups: [&wgpu::BindGroupLayout; 4],
    ) -> ViewGpu {
        let [globals, textures, lights, water] = groups;
        let tnl = gpu_tnl::tnl_bgl(device);
        let mapped = surface::surf_bgl(device);
        let palettes = surface::pal_bgl(device);
        let layout = |label, textures, third| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(globals), Some(textures), Some(third), Some(water)],
                immediate_size: 0,
            })
        };
        let layouts = [textures, &mapped, &palettes].map(|textures| {
            [
                layout("trino-view-tri-layout", textures, lights),
                layout("trino-view-mesh-layout", textures, &tnl),
            ]
        });
        let show_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-view-show-bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let show_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-view-show"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("debug_view_show.wgsl"),
            source: wgpu::ShaderSource::Wgsl(show_wgsl().into()),
        });
        let show_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-view-show-layout"),
            bind_group_layouts: &[Some(&show_bgl)],
            immediate_size: 0,
        });
        let show = pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-view-show"),
                layout: Some(&show_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_show"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_show"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: OFFSCREEN_FORMAT,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        let (values_tex, values, depth) = ViewGpu::targets(device, size);
        let show_bg = ViewGpu::bind_show(device, &show_bgl, &values, &show_params);
        ViewGpu {
            size,
            values_tex,
            values,
            depth,
            verts: vertex_buffer(device, "trino-view-verts", 0),
            tags: vertex_buffer(device, "trino-view-tags", 0),
            pipes: HashMap::new(),
            modules: HashMap::new(),
            layouts,
            show,
            show_bgl,
            show_params,
            show_bg,
            ao: None,
        }
    }

    fn targets(
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView) {
        let values = target(device, "trino-view-values", size, VALUES);
        let depth = target(
            device,
            "trino-view-depth",
            size,
            wgpu::TextureFormat::Depth32Float,
        );
        let values_view = values.create_view(&Default::default());
        (values, values_view, depth.create_view(&Default::default()))
    }

    fn bind_show(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        values: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-view-show-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(values),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.size == size {
            return;
        }
        (self.values_tex, self.values, self.depth) = ViewGpu::targets(device, size);
        self.show_bg = ViewGpu::bind_show(device, &self.show_bgl, &self.values, &self.show_params);
        self.size = size;
        self.ao = None;
    }

    /// Build what `key` draws with, if no frame has yet.
    fn ensure(&mut self, device: &wgpu::Device, key: PipeKey, webgl2: bool) {
        if self.pipes.contains_key(&key) {
            return;
        }
        let which = (key.view, key.mesh, key.read);
        let module = self.modules.entry(which).or_insert_with(|| {
            let source = wgsl(key.view, key.mesh, key.read, webgl2);
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("debug_view.wgsl"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        });
        let tri_attrs = wgpu::vertex_attr_array![
            0 => Float32x2,
            1 => Float32x2,
            2 => Float32x2,
            3 => Float32x3,
            4 => Float32x3,
            5 => Unorm8x4,
            6 => Unorm8x4,
            7 => Uint32x2,
            8 => Uint16x2,
            9 => Unorm8x4,
            10 => Float32x3,
            11 => Uint32,
        ];
        let tri_buffers = [wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ViewVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &tri_attrs,
        }];
        let (entry, blend, mask, depth) = match key.role {
            // (What hides nothing rubs out no edge behind it.)
            Role::Value { depth: false } if key.view.kind() == ViewKind::Edge => (
                "fs_view",
                Some(wgpu::BlendState {
                    color: THE_MORE,
                    alpha: THE_MORE,
                }),
                wgpu::ColorWrites::ALL,
                false,
            ),
            Role::Value { depth } => ("fs_view", None, wgpu::ColorWrites::ALL, depth),
            Role::Count { depth } => (
                "fs_view_count",
                Some(wgpu::BlendState {
                    color: ONE_MORE,
                    alpha: ONE_MORE,
                }),
                wgpu::ColorWrites::ALL,
                depth,
            ),
            Role::Holes => ("fs_view", None, wgpu::ColorWrites::empty(), true),
        };
        // (Those of `debug_view_deep.wgsl`, beside what marches.)
        let entry = match (key.deep, entry) {
            (true, "fs_view") => "fs_view_deep",
            (true, _) => "fs_view_count_deep",
            (false, _) => entry,
        };
        let describe = |buffers: &[wgpu::VertexBufferLayout<'_>]| {
            pipes::render(
                device,
                wgpu::RenderPipelineDescriptor {
                    label: Some("trino-view-pipeline"),
                    layout: Some(&self.layouts[key.read as usize][key.mesh as usize]),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_view"),
                        compilation_options: Default::default(),
                        buffers,
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: VALUES,
                            blend,
                            write_mask: mask,
                        })],
                    }),
                    primitive: gpu_tnl::primitive(key.faces),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(depth),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let built = if key.mesh && key.read == Read::Palette {
            describe(&gpu_tnl::view_palette_buffers())
        } else if key.mesh {
            describe(&gpu_tnl::VIEW_BUFFERS)
        } else {
            describe(&tri_buffers)
        };
        self.pipes.insert(key, built);
    }
}

const ONE_MORE: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::One,
    dst_factor: wgpu::BlendFactor::One,
    operation: wgpu::BlendOperation::Add,
};

const THE_MORE: wgpu::BlendComponent = wgpu::BlendComponent {
    operation: wgpu::BlendOperation::Max,
    ..ONE_MORE
};

/// The passes over a draw: what `view` does with one that writes depth
/// (`opaque`) and one that is cut.
fn roles(view: DebugView, opaque: bool, cut: bool) -> &'static [Role] {
    match (view == DebugView::Overdraw, opaque, cut) {
        (false, true, _) => &[Role::Value { depth: true }],
        (false, false, _) => &[Role::Value { depth: false }],
        (true, true, false) => &[Role::Count { depth: true }],
        // (A hole was shaded, and hides nothing.)
        (true, true, true) => &[Role::Count { depth: false }, Role::Holes],
        (true, false, _) => &[Role::Count { depth: false }],
    }
}

/// One draw call of the second pass.
enum Call {
    Tris {
        key: PipeKey,
        range: std::ops::Range<u32>,
        texture: Option<TexKey>,
    },
    /// A [`gpu_tnl::GpuBatch`].
    Mesh { key: PipeKey, batch: u32 },
}

impl PcRenderer {
    /// Show one thing the frame's surfaces are made of in the lit frame's
    /// place (issue #362, ADR 0119), from the next `begin_frame` on;
    /// `TRINO_VIEW=<name>` at the start. The screen alone: render targets
    /// keep their pictures. False when this renderer has no such view: a
    /// console's look offers the ones its console has
    /// ([`DebugView::on_consoles`]), and a GPU that draws into no float
    /// target has none.
    pub fn set_debug_view(&mut self, view: DebugView) -> bool {
        let ok = self.offers_view(view);
        self.view.asked = if ok { view } else { DebugView::Off };
        ok
    }

    /// Whether [`set_debug_view`](Self::set_debug_view) takes `view`.
    pub fn offers_view(&self, view: DebugView) -> bool {
        !view.is_active() || self.hdr_ok && (self.profile.is_native() || view.on_consoles())
    }

    pub fn debug_view(&self) -> DebugView {
        self.view.asked
    }

    /// The meters [`DebugView::Depth`] spreads from white to black.
    pub fn set_debug_view_range(&mut self, near: f32, far: f32) {
        self.view.range = (near, far);
    }

    pub fn debug_view_range(&self) -> (f32, f32) {
        self.view.range
    }

    /// The texels per meter [`DebugView::Density`] holds surfaces to, and
    /// how far over or under is still on target. Goes before the project's
    /// own ([`set_project_density`](Self::set_project_density)).
    pub fn set_debug_view_density(&mut self, target: f32, tolerance: f32) {
        self.view.density = Some((target, tolerance));
    }

    /// `[art] texel_density` and `tolerance` of the project, for the look
    /// this renderer draws: what [`DebugView::Density`] holds surfaces to
    /// when none was asked. [`reference::DEFAULT_DENSITY`] without it.
    pub fn set_project_density(&mut self, target: f32, tolerance: f32) {
        self.view.project_density = (target, tolerance);
    }

    /// What `view` spreads its colors over: the depth's meters, or the
    /// density's target and tolerance.
    pub fn debug_view_spread(&self, view: DebugView) -> (f32, f32) {
        match view {
            DebugView::Density => self.view.density.unwrap_or(self.view.project_density),
            _ => self.view.range,
        }
    }

    /// [`debug_view_spread`](Self::debug_view_spread), set.
    pub fn set_debug_view_spread(&mut self, view: DebugView, spread: (f32, f32)) {
        match view {
            DebugView::Density => self.set_debug_view_density(spread.0, spread.1),
            _ => self.set_debug_view_range(spread.0, spread.1),
        }
    }

    /// What the last frame's view says at a pixel of the picture; `None`
    /// without a view, outside the picture, and where the GPU can't be
    /// waited for (a browser).
    pub fn read_view(&self, x: u32, y: u32) -> Option<DebugProbe> {
        let value = self.read_view_value(x, y)?;
        Some(reference::read_value(self.view.shown, value))
    }

    /// The pixel's four floats (`trino_core::debug_view::sample_value`).
    pub fn read_view_value(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        self.read_values((x, y), (1, 1))?.pop()
    }

    /// Every pixel's, row by row.
    pub fn read_view_values(&self) -> Option<Vec<[f32; 4]>> {
        self.read_values((0, 0), self.view.gpu.as_ref()?.size)
    }

    fn read_values(&self, (x, y): (u32, u32), (w, h): (u32, u32)) -> Option<Vec<[f32; 4]>> {
        let gpu = self.view.gpu.as_ref().filter(|_| self.can_wait())?;
        if !self.view.shown.is_active()
            || x.saturating_add(w) > gpu.size.0
            || y.saturating_add(h) > gpu.size.1
        {
            return None;
        }
        let row = (w * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-view-read"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu.values_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        self.read_buffer(&buffer, |bytes| {
            let rows = bytes.chunks(row as usize);
            let pixels = rows.flat_map(|r| r[..w as usize * 8].as_chunks::<8>().0);
            let floats = |p: &[u8; 8]| {
                std::array::from_fn(|i| half(u16::from_le_bytes([p[i * 2], p[i * 2 + 1]])))
            };
            pixels.map(floats).collect()
        })
    }

    /// `TRINO_VIEW=<view>[:near,far]` (a page's is `?view=`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn view_from_env(&mut self) {
        if let Ok(text) = std::env::var("TRINO_VIEW") {
            self.ask_view(&text);
        }
    }

    /// What `TRINO_VIEW=<text>` does: the view it names ([`parse_view`]), and
    /// a line about it for [`take_view_notice`](Self::take_view_notice).
    pub fn ask_view(&mut self, text: &str) {
        let (view, range) = match view_named(text) {
            Ok(asked) => asked,
            Err(why) => return eprintln!("TRINO_VIEW: {why}"),
        };
        if let Some(spread) = range {
            self.set_debug_view_spread(view, spread);
        }
        if !self.set_debug_view(view) {
            eprintln!("TRINO_VIEW: this look has no view `{}`", view.key());
        } else {
            self.view.notice = view.is_active();
        }
    }

    /// The line that says which view [`ask_view`](Self::ask_view) turned on
    /// and what it draws against, once. The first `begin_frame` logs it: by
    /// then the host has set the project's density target.
    pub fn take_view_notice(&mut self) -> Option<String> {
        let view = self.view.asked;
        let said = std::mem::take(&mut self.view.notice) && view.is_active();
        said.then(|| view_says(view, self.debug_view_spread(view)))
    }

    /// Draw the 3D of `segments` (the frame's vertices and instances are on
    /// the GPU) as the frame's view, over the lit picture.
    pub(super) fn draw_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        segments: &[Segment],
        ao: Option<AmbientOcclusion>,
    ) {
        let view = self.view.now;
        let size = self.internal_size;
        let _pipes = pipes::scope(&self.pipe_entry);
        let mut gpu = self.view.gpu.take().unwrap_or_else(|| {
            let [globals, textures, lights] = &self.water.groups;
            let groups = [globals, textures, lights, &self.water.bgl];
            Box::new(ViewGpu::new(&self.device, size, groups))
        });
        gpu.resize(&self.device, size);

        // The calls, each numbered as the frame made them.
        let mut calls = Vec::new();
        let mut number = 0u32;
        for s in segments {
            match s {
                Segment::Tris {
                    first,
                    count,
                    texture,
                    kind,
                } => {
                    let range = *first..first + count;
                    let id = number & CALL;
                    number += 1;
                    for v in &mut self.view.verts[range.start as usize..range.end as usize] {
                        v.tag[1] = v.tag[1] & !CALL | id;
                    }
                    if kind_is_shadow(*kind) && view != DebugView::Overdraw {
                        continue;
                    }
                    let card = texture.is_some_and(|t| t.wrap == TexWrap::Cutout);
                    let opaque = kind_is_opaque(*kind);
                    let deep =
                        opaque && texture.is_some_and(|t| writes_depth(&self.surfaces, t.layers));
                    for &role in roles(view, opaque, card && opaque || kind_is_cut(*kind)) {
                        let key = PipeKey {
                            view,
                            mesh: false,
                            read: Read::of(*texture),
                            deep,
                            faces: Faces::Both,
                            role,
                        };
                        calls.push(Call::Tris {
                            key,
                            range: range.clone(),
                            texture: *texture,
                        });
                    }
                }
                Segment::Meshes { first, count, .. } => {
                    let Some(g) = &mut self.gpu else { continue };
                    for batch in *first..first + count {
                        let Some(b) = g.view_call(batch, &mut number) else {
                            continue;
                        };
                        let deep = b.opaque && writes_depth(&self.surfaces, b.layers);
                        for &role in roles(view, b.opaque, b.cutout) {
                            let key = PipeKey {
                                view,
                                mesh: true,
                                read: b.read,
                                deep,
                                faces: b.faces,
                                role,
                            };
                            calls.push(Call::Mesh { key, batch });
                        }
                    }
                }
                Segment::Sprites { .. } | Segment::Triangles2d { .. } | Segment::Space(_) => {}
            }
        }
        for c in &calls {
            let (Call::Tris { key, .. } | Call::Mesh { key, .. }) = c;
            gpu.ensure(&self.device, *key, self.webgl2);
        }
        let upload = |buffer: &mut wgpu::Buffer, label, bytes: &[u8]| {
            if bytes.len() as u64 > buffer.size() {
                *buffer = vertex_buffer(&self.device, label, bytes.len() as u64);
            }
            if !bytes.is_empty() {
                self.queue.write_buffer(buffer, 0, bytes);
            }
        };
        let verts = bytemuck::cast_slice(&self.view.verts);
        upload(&mut gpu.verts, "trino-view-verts", verts);
        if let Some(g) = &self.gpu {
            upload(&mut gpu.tags, "trino-view-tags", g.view_tags());
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-view-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gpu.values,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.depth,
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
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(3, &self.water.bg, &[]);
            let texture =
                |t: Option<TexKey>| t.and_then(|t| self.tex3d.get(&t)).unwrap_or(&self.white_bg);
            for c in &calls {
                match c {
                    Call::Tris {
                        key,
                        range,
                        texture: t,
                    } => {
                        pass.set_pipeline(&gpu.pipes[key]);
                        pass.set_bind_group(1, texture(*t), &[]);
                        pass.set_bind_group(2, &self.lights_bg, &[]);
                        pass.set_vertex_buffer(0, gpu.verts.slice(..));
                        pass.draw(range.clone(), 0..1);
                    }
                    Call::Mesh { key, batch } => {
                        let Some(g) = &self.gpu else { continue };
                        pass.set_pipeline(&gpu.pipes[key]);
                        pass.set_vertex_buffer(2, gpu.tags.slice(..));
                        g.record_view(&mut pass, *batch, &texture);
                    }
                }
            }
        }

        if let (DebugView::Occlusion, Some(settings)) = (view, ao) {
            let params = self.ao_uniform(settings, false, size);
            let (device, webgl2) = (&self.device, self.webgl2);
            let pass = gpu
                .ao
                .get_or_insert_with(|| ao::AoPass::new(device, VALUES, false, webgl2));
            pass.encode(
                device,
                &self.queue,
                encoder,
                // (The view's own depth has one sample: nothing to copy.)
                &mut None,
                &gpu.depth,
                &gpu.values,
                false,
                &params,
                &mut |_, _| {},
            );
        }

        let rgba = |c: [u8; 3]| {
            let [r, g, b] = c.map(|v| v as f32 / 255.0);
            [r, g, b, 1.0]
        };
        let full = match view.kind() {
            ViewKind::Count(n) => n as u32,
            _ => 1,
        };
        let (near, far) = self.view.range;
        let (goal, tolerance) = self.debug_view_spread(DebugView::Density);
        let words: [[u32; 4]; 4] = [
            [view.kind().id(), full, 0, 0],
            [near, far, goal, tolerance].map(f32::to_bits),
            rgba(BACKGROUND).map(f32::to_bits),
            rgba(WIRE_COLOR).map(f32::to_bits),
        ];
        self.queue
            .write_buffer(&gpu.show_params, 0, bytemuck::cast_slice(&words));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("trino-view-show-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.offscreen_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&gpu.show);
        pass.set_bind_group(0, &gpu.show_bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        self.view.shown = view;
        self.view.gpu = Some(gpu);
    }
}

/// A view and, after a colon, what it spreads its colors over: the depth's
/// range in meters (`depth:0,200`), or the density's target in texels per
/// meter and its tolerance (`density:256`, `density:256,0.1`).
pub fn parse_view(text: &str) -> Option<(DebugView, Option<(f32, f32)>)> {
    let Some((name, spread)) = text.split_once(':') else {
        return Some((DebugView::parse(text)?, None));
    };
    let view = DebugView::parse(name)?;
    let spread = match view {
        DebugView::Density => parse_density(spread)?,
        _ => parse_range(spread)?,
    };
    Some((view, Some(spread)))
}

/// `target[,tolerance]`: texels per meter, more than 0, and a share from 0 up
/// to, not including, 1.
pub fn parse_density(text: &str) -> Option<(f32, f32)> {
    let (target, tolerance) = match text.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (text, None),
    };
    let target: f32 = target.trim().parse().ok()?;
    let tolerance: f32 = match tolerance {
        Some(t) => t.trim().parse().ok()?,
        None => reference::DEFAULT_DENSITY.1,
    };
    (target > 0.0 && target.is_finite() && (0.0..1.0).contains(&tolerance))
        .then_some((target, tolerance))
}

/// [`parse_view`] for a variable a person wrote: what is wrong with `text`.
pub fn view_named(text: &str) -> Result<(DebugView, Option<(f32, f32)>), String> {
    parse_view(text).ok_or_else(|| {
        let names: Vec<_> = DebugView::all().map(DebugView::key).collect();
        let names = names.join(", ");
        format!(
            "no view `{text}`; there are {names}, and depth:<near>,<far> or \
             density:<px/m>[,<tolerance>]"
        )
    })
}

/// What a log says when a variable or an address turns `view` on; the
/// numbers are [`PcRenderer::debug_view_spread`]'s.
pub fn view_says(view: DebugView, (a, b): (f32, f32)) -> String {
    let range = match view {
        DebugView::Depth => format!(", {a} to {b} m"),
        DebugView::Density => format!(", target {a} px/m ±{:.0} %", b * 100.0),
        _ => String::new(),
    };
    let place = match view.kind() {
        ViewKind::Edge => "over the lit frame",
        _ => "in the lit frame's place",
    };
    format!("debug view `{}`{range}, {place}", view.key())
}

/// `near,far` in meters, the far one farther.
pub fn parse_range(text: &str) -> Option<(f32, f32)> {
    let (near, far) = text.split_once(',')?;
    let near: f32 = near.trim().parse().ok()?;
    let far: f32 = far.trim().parse().ok()?;
    (near >= 0.0 && far > near && far.is_finite()).then_some((near, far))
}

/// A float of 16 bits.
fn half(h: u16) -> f32 {
    let sign = if h >> 15 == 1 { -1.0 } else { 1.0 };
    let (e, m) = ((h >> 10) & 31, (h & 1023) as f32);
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 if m == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1024.0 + m) * 2f32.powi(e as i32 - 25),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_is_read_as_its_bits_say() {
        for (bits, value) in [
            (0x0000, 0.0),
            (0x3C00, 1.0),
            (0xC000, -2.0),
            (0x3800, 0.5),
            (0x6400, 1024.0),
            (0x63FF, 1023.5),
            (0x0001, 2f32.powi(-24)),
            (0x7BFF, 65504.0),
        ] {
            assert_eq!(half(bits), value, "{bits:#06x}");
        }
        assert!(half(0x7E00).is_nan());
        assert_eq!(half(0x7C00), f32::INFINITY);
    }

    #[test]
    fn a_view_is_named_with_or_without_a_range() {
        assert_eq!(parse_view("wire"), Some((DebugView::Wire, None)));
        let depth = Some((DebugView::Depth, Some((0.5, 200.0))));
        assert_eq!(parse_view("depth:0.5, 200"), depth);
        for bad in ["", "dept", "depth:", "depth:5", "depth:9,3", "depth:0,inf"] {
            assert_eq!(parse_view(bad), None, "{bad}");
            let why = view_named(bad).unwrap_err();
            assert!(why.contains("overdraw"), "{why}");
        }
    }

    #[test]
    fn a_density_is_named_with_its_target() {
        let at = |t, k| Some((DebugView::Density, Some((t, k))));
        assert_eq!(parse_view("density:256"), at(256.0, 0.25));
        assert_eq!(parse_view("density:64, 0.1"), at(64.0, 0.1));
        assert_eq!(parse_view("density"), Some((DebugView::Density, None)));
        for bad in ["density:", "density:0", "density:64,1", "density:inf"] {
            assert_eq!(parse_view(bad), None, "{bad}");
        }
        assert_eq!(
            view_says(DebugView::Density, (256.0, 0.25)),
            "debug view `density`, target 256 px/m ±25 %, in the lit frame's place"
        );
    }

    #[test]
    fn a_log_says_which_view_is_on() {
        let says = |v| view_says(v, (0.5, 200.0));
        assert_eq!(
            says(DebugView::Depth),
            "debug view `depth`, 0.5 to 200 m, in the lit frame's place"
        );
        assert_eq!(
            says(DebugView::Wire),
            "debug view `wire`, over the lit frame"
        );
    }

    #[test]
    fn a_tag_holds_what_the_shader_takes_out_of_it() {
        let note = ViewNote {
            slot: 4,
            shows: SHOWS,
            corners: false,
        };
        let p = ModelParams {
            gloss: 200,
            metal: 77,
            ..ModelParams::DEFAULT
        };
        let t = tag(&p, note, true, Some(5));
        assert_eq!(t & 255, 200);
        assert_eq!(t >> 8 & 255, 77);
        assert_eq!(t >> 16 & 7, 4);
        assert_eq!(t & 0x80000, 0x80000, "painted");
        assert_eq!(t & 0x100000, 0x100000, "water");
        assert_eq!(t >> 21 & 7, 5);
        assert_eq!(tag(&p, note, false, None) & 0x180000, 0);
    }

    #[test]
    fn a_cut_draw_counts_its_holes_and_hides_by_what_is_left() {
        let v = DebugView::Overdraw;
        assert_eq!(roles(v, true, false), [Role::Count { depth: true }]);
        assert_eq!(
            roles(v, true, true),
            [Role::Count { depth: false }, Role::Holes]
        );
        assert_eq!(roles(v, false, false), [Role::Count { depth: false }]);
        for v in DebugView::active().filter(|v| *v != DebugView::Overdraw) {
            assert_eq!(roles(v, true, true), [Role::Value { depth: true }]);
            assert_eq!(roles(v, false, false), [Role::Value { depth: false }]);
        }
    }

    #[test]
    fn the_shader_has_a_case_for_every_view_and_the_cores_palettes() {
        for v in DebugView::active() {
            let case = format!("case {}u: {{ return view_{}(s); }}", v as u32, v.key());
            assert!(COMMON.contains(&case), "{case}");
        }
        let show = show_wgsl();
        for c in LOD_COLORS.iter().chain(&HEAT_COLORS) {
            let rgb = format!("vec3<f32>({}.0, {}.0, {}.0)", c[0], c[1], c[2]);
            assert!(show.contains(&rgb), "{rgb}");
        }
    }
}
