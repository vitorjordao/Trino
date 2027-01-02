//! Looking at one thing a surface is made of instead of the lit picture
//! (issue #362, ADR 0119): its base color, its normal, its distance, how many
//! times a pixel was drawn. [`DebugView`] is what the renderer
//! (`PcRenderer::set_debug_view`), `TRINO_VIEW`, `cargo xtask scene shot
//! --view` and the editor's menus share, and the functions here are the
//! reference its pictures and its readings are held to.
//!
//! A view is drawn in two steps, and both are here. What a fragment of a
//! surface writes is its [`sample_value`], four floats: meters are meters and
//! a normal keeps its sign. What the screen shows of that is [`view_color`].
//! So a pixel under the pointer is read as a number ([`read_value`]) and
//! never guessed back from a color.
//!
//! **A new view** of something the surface already knows is:
//! - here: an entry of [`DebugView`], a row of [`VIEW_INFO`] (its
//!   [`ViewKind`] says how its value is shown and read) and that table's
//!   length, and an arm of [`sample_value`];
//! - in `debug_view.wgsl`: a function `view_<key>` and its case in
//!   `view_value`;
//! - an arm of the match in `xtask/tests/view_cli.rs`, the golden
//!   `view_<key>.png` (and a console look's, where it has the view), and the
//!   lists in `docs/PLATFORMS.md` and ADR 0119.
//!
//! The command line, the variables, the editor's menus and the legends come
//! from the table. A view of something new also needs a field of
//! [`DebugSample`] and of the shader's `ViewSurface`, filled by both of its
//! `view_read` (a surface with maps and one without); what only the draw
//! knows travels in `ViewVertex` on the CPU path and in `view_misc` on the
//! GPU's. A new kind of value also needs [`ViewKind::id`], [`view_color`],
//! [`read_value`], [`legend`], [`DebugProbe`] and `debug_view_show.wgsl`.

use crate::math::Vec3;
use crate::math3d::sqrt;
use crate::texel_density;

/// What the picture shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum DebugView {
    /// The lit frame.
    #[default]
    Off = 0,
    /// The surface's color before any light: vertex color, palette, tint,
    /// texture, layers, detail.
    Base = 1,
    /// The world-space normal the light reads, after relief.
    Normals = 2,
    /// Distance along the view, in meters.
    Depth = 3,
    /// The material's gloss (a wet floor's is not in it: wetness is the
    /// scene's).
    Gloss = 4,
    /// The material's metal.
    Metal = 5,
    /// Ambient occlusion: the surface's own times the screen's.
    Occlusion = 6,
    /// What the vertices carry: layer weights on a layered surface, else the
    /// vertex color as it was baked.
    Masks = 7,
    /// The level of its LOD chain each draw is, impostors apart.
    Lod = 8,
    /// One color per draw call the GPU got, merged draws under one.
    Batches = 9,
    /// How many times each pixel was shaded.
    Overdraw = 10,
    /// The triangles' edges over the lit frame.
    Wire = 11,
    /// Samples of the height a parallax's march took.
    Steps = 12,
    /// Texels of the base texture per meter of surface, against the
    /// project's target ([`texel_density`], issue #363).
    Density = 13,
}

/// How a view's four floats are shown and read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewKind {
    /// No view: the lit frame.
    Lit,
    /// A color, shown as it is.
    Color,
    /// A direction, −1..1 on each axis, shown as `n · 0.5 + 0.5`; zero is a
    /// surface that takes no light.
    Normal,
    /// Meters, over the view's range: near is bright.
    Depth,
    /// One number in 0..1, shown in grey.
    Scalar,
    /// Three weights in 0..1, shown as a color.
    Masks,
    /// [`LodTag::slot`], in [`LOD_COLORS`].
    Lod,
    /// A draw call's place in the frame, in [`batch_color`].
    Batch,
    /// A count, in [`HEAT_COLORS`]; this many and more are the last color.
    Count(u16),
    /// How much of an edge a pixel is, drawn over the lit frame.
    Edge,
    /// Texels per meter, against a target ([`texel_density::view_color`]).
    Density,
}

impl ViewKind {
    /// Its number in `debug_view_show.wgsl`.
    pub const fn id(self) -> u32 {
        match self {
            ViewKind::Lit => 0,
            ViewKind::Color | ViewKind::Masks => 1,
            ViewKind::Normal => 2,
            ViewKind::Depth => 3,
            ViewKind::Scalar => 4,
            ViewKind::Lod => 5,
            ViewKind::Batch => 6,
            ViewKind::Count(_) => 7,
            ViewKind::Edge => 8,
            ViewKind::Density => 9,
        }
    }
}

/// One row of [`VIEW_INFO`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DebugViewInfo {
    pub view: DebugView,
    /// Its name in `TRINO_VIEW` and `--view`.
    pub key: &'static str,
    /// Its name in the editor's menus.
    pub label: &'static str,
    /// What it is for, in a line.
    pub description: &'static str,
    /// Offered under a console's look too.
    pub console: bool,
    pub kind: ViewKind,
}

const fn row(
    view: DebugView,
    key: &'static str,
    label: &'static str,
    description: &'static str,
    console: bool,
    kind: ViewKind,
) -> DebugViewInfo {
    DebugViewInfo {
        view,
        key,
        label,
        description,
        console,
        kind,
    }
}

/// Every view, in the order of [`DebugView`] and of the menus.
pub const VIEW_INFO: [DebugViewInfo; 14] = [
    row(
        DebugView::Off,
        "off",
        "Lit",
        "The frame as the game shows it",
        true,
        ViewKind::Lit,
    ),
    row(
        DebugView::Base,
        "base",
        "Base color",
        "The surface's color before any light",
        true,
        ViewKind::Color,
    ),
    row(
        DebugView::Normals,
        "normals",
        "Normals",
        "The world-space normal the light reads, relief included",
        false,
        ViewKind::Normal,
    ),
    row(
        DebugView::Depth,
        "depth",
        "Depth",
        "Distance along the view in meters, near is bright",
        false,
        ViewKind::Depth,
    ),
    row(
        DebugView::Gloss,
        "gloss",
        "Gloss",
        "The material's gloss, 0 to 1",
        false,
        ViewKind::Scalar,
    ),
    row(
        DebugView::Metal,
        "metal",
        "Metal",
        "The material's metal, 0 to 1",
        false,
        ViewKind::Scalar,
    ),
    row(
        DebugView::Occlusion,
        "occlusion",
        "Occlusion",
        "Ambient occlusion: the surface's own times the screen's",
        false,
        ViewKind::Scalar,
    ),
    row(
        DebugView::Masks,
        "masks",
        "Masks",
        "Layer weights, or the vertex color as baked",
        true,
        ViewKind::Masks,
    ),
    row(
        DebugView::Lod,
        "lod",
        "LOD",
        "The level each draw is, impostors in their own color",
        true,
        ViewKind::Lod,
    ),
    row(
        DebugView::Batches,
        "batches",
        "Batches",
        "One color per draw call, merged draws under one",
        false,
        ViewKind::Batch,
    ),
    row(
        DebugView::Overdraw,
        "overdraw",
        "Overdraw",
        "How many times each pixel was shaded",
        false,
        ViewKind::Count(16),
    ),
    row(
        DebugView::Wire,
        "wire",
        "Wireframe",
        "The triangles' edges over the lit frame",
        true,
        ViewKind::Edge,
    ),
    row(
        DebugView::Steps,
        "steps",
        "Parallax steps",
        "The samples of the height a parallax's march took, none where none runs",
        false,
        ViewKind::Count(32),
    ),
    row(
        DebugView::Density,
        "density",
        "Texel density",
        "Texels per meter against the target: grey on it, blue under, red over",
        false,
        ViewKind::Density,
    ),
];

impl DebugView {
    /// Every view in order, [`Off`](DebugView::Off) first.
    pub fn all() -> impl Iterator<Item = DebugView> {
        VIEW_INFO.iter().map(|i| i.view)
    }

    /// Every view but [`Off`](DebugView::Off).
    pub fn active() -> impl Iterator<Item = DebugView> {
        Self::all().filter(|v| v.is_active())
    }

    /// The view of a name (`normals`, in any case; `off`, `none`, `lit` and
    /// `0` for none), `None` for a name that is none of them.
    pub fn parse(s: &str) -> Option<DebugView> {
        let s = s.trim();
        if ["none", "lit", "0"]
            .iter()
            .any(|k| s.eq_ignore_ascii_case(k))
        {
            return Some(DebugView::Off);
        }
        let row = VIEW_INFO.iter().find(|i| s.eq_ignore_ascii_case(i.key));
        row.map(|i| i.view)
    }

    pub const fn info(self) -> &'static DebugViewInfo {
        &VIEW_INFO[self as usize]
    }

    pub const fn key(self) -> &'static str {
        self.info().key
    }

    pub const fn label(self) -> &'static str {
        self.info().label
    }

    pub const fn description(self) -> &'static str {
        self.info().description
    }

    pub const fn kind(self) -> ViewKind {
        self.info().kind
    }

    /// Offered under a console's look too.
    pub const fn on_consoles(self) -> bool {
        self.info().console
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, DebugView::Off)
    }
}

/// Which level of a LOD chain a draw is (`Renderer::set_draw_lod`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct LodTag {
    /// 0 = the entity's own model, 1 = the chain's first level, and on.
    pub level: u8,
    /// Drawn as a card with a picture of the model.
    pub impostor: bool,
}

impl LodTag {
    pub const BASE: LodTag = LodTag::level(0);

    pub const fn level(level: u8) -> LodTag {
        LodTag {
            level,
            impostor: false,
        }
    }

    pub const fn impostor(level: u8) -> LodTag {
        LodTag {
            level,
            impostor: true,
        }
    }

    /// Its place in [`LOD_COLORS`]: 0 to 3 for a mesh (the last is "3 and
    /// farther"), 4 for an impostor.
    pub const fn slot(self) -> u8 {
        if self.impostor {
            4
        } else if self.level > 3 {
            3
        } else {
            self.level
        }
    }

    /// What a legend calls the slot.
    pub const fn slot_label(slot: u8) -> &'static str {
        match slot {
            0 => "LOD 0",
            1 => "LOD 1",
            2 => "LOD 2",
            3 => "LOD 3+",
            _ => "Impostor",
        }
    }
}

/// [`DebugView::Lod`]'s colors by [`LodTag::slot`].
pub const LOD_COLORS: [[u8; 3]; 5] = [
    [56, 196, 92],  // LOD 0: green
    [240, 204, 48], // LOD 1: yellow
    [240, 120, 40], // LOD 2: orange
    [224, 56, 56],  // LOD 3+: red
    [208, 64, 236], // Impostor: magenta
];

/// The colors of a count, from none to [`ViewKind::Count`]'s full, cold to
/// hot to white.
pub const HEAT_COLORS: [[u8; 3]; 17] = [
    [0, 0, 0],
    [24, 72, 168],
    [32, 152, 184],
    [48, 196, 128],
    [128, 212, 64],
    [224, 216, 48],
    [248, 168, 36],
    [248, 116, 32],
    [240, 68, 40],
    [224, 40, 64],
    [216, 40, 116],
    [216, 56, 168],
    [224, 88, 212],
    [236, 128, 232],
    [244, 168, 244],
    [250, 212, 250],
    [255, 255, 255],
];

/// Where nothing was drawn. No view gives it to a surface.
pub const BACKGROUND: [u8; 3] = [24, 24, 32];

/// The edges of [`DebugView::Wire`].
pub const WIRE_COLOR: [u8; 3] = [64, 255, 170];

/// What [`DebugView::Depth`] spreads over its greys unless told: meters.
pub const DEFAULT_RANGE: (f32, f32) = (0.0, 50.0);

/// What [`DebugView::Density`] holds a surface to unless told: texels per
/// meter and the tolerance (a project's `[art]` says its own).
pub const DEFAULT_DENSITY: (f32, f32) = (512.0, 0.25);

/// [`DebugView::Density`] of a surface that reads no texture: it has no
/// density, and no target to miss.
pub const NO_TEXTURE: [u8; 3] = [64, 64, 64];

/// The color of draw call `id`: hues a golden ratio apart, so neighbors in
/// the frame are far apart in the picture.
pub fn batch_color(id: u32) -> [f32; 3] {
    let hue = (id.wrapping_add(1).wrapping_mul(0x9E37_79B9) >> 8) as f32 / 16_777_216.0;
    let s = if id & 1 == 0 { 0.72 } else { 0.56 };
    let v = if id & 2 == 0 { 0.92 } else { 0.76 };
    // A hue's three ramps: |frac(h + k/3)·6 − 3| − 1, held to 0..1.
    let ramp = |k: f32| {
        let x = hue + k;
        let x = (x - (x as u32) as f32) * 6.0 - 3.0;
        let x = if x < 0.0 { -x } else { x };
        v * (1.0 - s * (1.0 - (x - 1.0).clamp(0.0, 1.0)))
    };
    [ramp(0.0), ramp(2.0 / 3.0), ramp(1.0 / 3.0)]
}

/// The color of `count` of a [`ViewKind::Count`] that is full at `full`: a
/// color per count up to 16, else the nearest step.
pub fn heat_color(count: f32, full: u16) -> [u8; 3] {
    let last = HEAT_COLORS.len() - 1;
    let t = count / full.max(1) as f32 * last as f32;
    HEAT_COLORS[((t + 0.5) as usize).min(last)]
}

/// A draw call's number as two floats of 16 bits hold it, and back.
pub fn batch_value(id: u32) -> [f32; 2] {
    [(id & 1023) as f32, (id >> 10) as f32]
}

/// What one fragment knows of its surface: what [`sample_value`] reads.
#[derive(Clone, Copy, Debug)]
pub struct DebugSample {
    /// Display color before light, 0..1: [`base_color`].
    pub base: [f32; 3],
    /// World-space normal, any length; zero takes no light.
    pub normal: Vec3,
    /// Meters along the view.
    pub view_z: f32,
    pub gloss: f32,
    pub metal: f32,
    pub occlusion: f32,
    pub masks: [f32; 3],
    pub lod: LodTag,
    /// Its draw call's place in the frame.
    pub batch: u32,
    /// Fragments shaded at the pixel.
    pub count: u32,
    /// How much of an edge it is, 0..1.
    pub edge: f32,
    /// Samples a parallax's march took (the shadow's and the normal's
    /// reads are not among them).
    pub steps: u32,
    /// Texels of the base texture per meter; `None` without a texture.
    pub texels_per_m: Option<f32>,
}

impl Default for DebugSample {
    fn default() -> Self {
        DebugSample {
            base: [1.0; 3],
            normal: Vec3::new(0.0, 1.0, 0.0),
            view_z: 1.0,
            gloss: 0.0,
            metal: 0.0,
            occlusion: 1.0,
            masks: [1.0; 3],
            lod: LodTag::BASE,
            batch: 0,
            count: 1,
            edge: 0.0,
            steps: 0,
            texels_per_m: None,
        }
    }
}

/// The color light falls on, from what multiplies into it (the vertex color,
/// the tint, the texel, the detail's), each a display color: the base light
/// multiplies them as they are, the linear one (ADR 0067) decoded. Up to
/// 7/255 apart.
pub fn base_color(factors: &[[f32; 3]], linear: bool) -> [f32; 3] {
    let mut out = [1.0f32; 3];
    for f in factors {
        for (o, v) in out.iter_mut().zip(f) {
            *o *= if linear { crate::post::decode(*v) } else { *v };
        }
    }
    if linear {
        out.map(crate::post::encode)
    } else {
        out
    }
}

/// The steps of a meter that [`depth_value`]'s second float counts.
const DEPTH_STEPS: f32 = 1024.0;

/// A depth in three floats of 16 bits, where one alone is 3 cm wide at 50 m:
/// whole meters, steps of 1/1024 of a meter, and what is left of a step. (A
/// far camera over a small world, which the editor's parallel projection is,
/// has all of a scene in a thousandth of a meter.)
pub fn depth_value(meters: f32) -> [f32; 3] {
    let z = meters.max(0.0);
    let whole = (z as u32) as f32;
    let steps = (z - whole) * DEPTH_STEPS;
    let full = (steps as u32) as f32;
    [whole, full / DEPTH_STEPS, steps - full]
}

/// The meters of a [`depth_value`].
pub fn depth_of([whole, steps, rest]: [f32; 3]) -> f32 {
    whole + (steps + rest / DEPTH_STEPS)
}

/// A density in three floats of 16 bits: its logarithm, whole and what is
/// left, around what it is (0 no texture, 1 a density, 2 collapsed UVs, which
/// have no logarithm). A half float holds 65504 at most, and a world drawn at
/// 1/2000, as the editor's parallel projection draws it, has millions of
/// texels a meter.
pub fn density_value(px_per_m: Option<f32>) -> [f32; 3] {
    match px_per_m {
        None => [0.0; 3],
        Some(px) if px > 0.0 => {
            let log = crate::post::log2(px);
            // The floor: the cast rounds toward zero.
            let mut whole = (log as i32) as f32;
            if whole > log {
                whole -= 1.0;
            }
            [whole, 1.0, log - whole]
        }
        Some(_) => [0.0, 2.0, 0.0],
    }
}

/// The texels per meter of a [`density_value`].
pub fn density_of([whole, kind, rest]: [f32; 3]) -> Option<f32> {
    if kind < 0.5 {
        None
    } else if kind < 1.5 {
        Some(crate::post::exp2(whole + rest))
    } else {
        Some(0.0)
    }
}

/// What `view` writes for a surface. The last float is 1 where something was
/// drawn and 0 over the background.
pub fn sample_value(view: DebugView, s: &DebugSample) -> [f32; 4] {
    let one = |v: f32| [v.clamp(0.0, 1.0), 0.0, 0.0, 1.0];
    let three = |c: [f32; 3]| {
        let [r, g, b] = c.map(|v| v.clamp(0.0, 1.0));
        [r, g, b, 1.0]
    };
    match view {
        DebugView::Off => [0.0; 4],
        DebugView::Base => three(s.base),
        DebugView::Normals => {
            let n = unit(s.normal);
            [n.x, n.y, n.z, 1.0]
        }
        DebugView::Depth => {
            let [x, y, z] = depth_value(s.view_z);
            [x, y, z, 1.0]
        }
        DebugView::Gloss => one(s.gloss),
        DebugView::Metal => one(s.metal),
        DebugView::Occlusion => one(s.occlusion),
        DebugView::Masks => three(s.masks),
        DebugView::Lod => [s.lod.slot() as f32, 0.0, 0.0, 1.0],
        DebugView::Batches => {
            let [low, high] = batch_value(s.batch);
            [low, high, 0.0, 1.0]
        }
        DebugView::Overdraw => [
            s.count as f32,
            0.0,
            0.0,
            if s.count > 0 { 1.0 } else { 0.0 },
        ],
        DebugView::Wire => one(s.edge),
        DebugView::Steps => [s.steps as f32, 0.0, 0.0, 1.0],
        DebugView::Density => {
            let [x, y, z] = density_value(s.texels_per_m);
            [x, y, z, 1.0]
        }
    }
}

fn unit(n: Vec3) -> Vec3 {
    let len2 = n.dot(n);
    if len2 < 1e-8 {
        return Vec3::ZERO;
    }
    n * (1.0 / sqrt(len2))
}

/// What the screen shows of a pixel's `value`, 0..1: [`BACKGROUND`] where
/// nothing was drawn. `range` is what the view spreads its colors over:
/// [`DebugView::Depth`]'s meters, or [`DebugView::Density`]'s target in texels
/// per meter and its tolerance. `lit` is the lit frame's pixel, which
/// [`ViewKind::Edge`] and no view at all show.
pub fn view_color(view: DebugView, value: [f32; 4], range: (f32, f32), lit: [f32; 3]) -> [f32; 3] {
    let kind = view.kind();
    if kind == ViewKind::Lit {
        return lit;
    }
    let [x, y, z, drawn] = value;
    if kind == ViewKind::Edge {
        let line = to_floats(WIRE_COLOR);
        let k = (x * drawn).clamp(0.0, 1.0);
        return [0, 1, 2].map(|i| lit[i] + (line[i] - lit[i]) * k);
    }
    if drawn <= 0.0 {
        return to_floats(BACKGROUND);
    }
    match kind {
        ViewKind::Lit | ViewKind::Edge => lit,
        ViewKind::Color | ViewKind::Masks => [x, y, z],
        ViewKind::Normal => [x * 0.5 + 0.5, y * 0.5 + 0.5, z * 0.5 + 0.5],
        ViewKind::Depth => [depth_grey(depth_of([x, y, z]), range); 3],
        ViewKind::Scalar => [x; 3],
        ViewKind::Lod => to_floats(LOD_COLORS[(x as usize).min(LOD_COLORS.len() - 1)]),
        ViewKind::Batch => batch_color(x as u32 + ((y as u32) << 10)),
        ViewKind::Count(full) => to_floats(heat_color(x, full)),
        ViewKind::Density => {
            let Some(px) = density_of([x, y, z]) else {
                return to_floats(NO_TEXTURE);
            };
            let c = texel_density::view_color(px, range.0, range.1);
            to_floats([c.r, c.g, c.b])
        }
    }
}

/// The grey of `meters` over `range`: white at its start, black at its end.
pub fn depth_grey(meters: f32, range: (f32, f32)) -> f32 {
    let span = (range.1 - range.0).max(1e-6);
    1.0 - ((meters - range.0) / span).clamp(0.0, 1.0)
}

/// The colors of `view`'s picture with what each stands for, in order:
/// nothing for a view whose colors are the surface's own, or as many as its
/// draw calls.
pub fn legend(
    view: DebugView,
    range: (f32, f32),
    add: &mut dyn FnMut(core::fmt::Arguments<'_>, [u8; 3]),
) {
    const WHITE: [u8; 3] = [255; 3];
    const BLACK: [u8; 3] = [0; 3];
    match view.kind() {
        ViewKind::Lit | ViewKind::Color | ViewKind::Batch => {}
        ViewKind::Normal => {
            for (name, axis) in [
                ("+X", [1.0, 0.0, 0.0]),
                ("+Y", [0.0, 1.0, 0.0]),
                ("+Z", [0.0, 0.0, 1.0]),
            ] {
                let color = axis.map(|v: f32| v * 0.5 + 0.5);
                add(format_args!("{name}"), to_bytes(color));
            }
        }
        ViewKind::Depth => {
            add(format_args!("{} m", range.0), WHITE);
            add(format_args!("{} m", range.1), BLACK);
        }
        ViewKind::Scalar => {
            add(format_args!("0"), BLACK);
            add(format_args!("1"), WHITE);
        }
        ViewKind::Masks => {
            add(format_args!("first"), [255, 0, 0]);
            add(format_args!("second"), [0, 255, 0]);
            add(format_args!("third"), [0, 0, 255]);
        }
        ViewKind::Lod => {
            for (i, color) in LOD_COLORS.iter().enumerate() {
                add(format_args!("{}", LodTag::slot_label(i as u8)), *color);
            }
        }
        ViewKind::Count(full) => {
            for part in [16, 8, 4, 2] {
                let n = (full / part).max(1);
                add(format_args!("{n}"), heat_color(n as f32, full));
            }
            add(format_args!("{full}+"), heat_color(full as f32, full));
        }
        ViewKind::Edge => add(format_args!("edge"), WIRE_COLOR),
        ViewKind::Density => {
            let (target, tolerance) = range;
            for px in [target * 0.25, target, target * 4.0] {
                let c = texel_density::view_color(px, target, tolerance);
                add(format_args!("{px} px/m"), [c.r, c.g, c.b]);
            }
            add(format_args!("no texture"), NO_TEXTURE);
        }
    }
}

/// 0..1 to a byte, rounded.
pub fn to_bytes(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

fn to_floats(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

/// One pixel of a view, read.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DebugProbe {
    /// Nothing was drawn there.
    Background,
    /// A color, 0..1.
    Color([f32; 3]),
    /// A world-space direction; zero takes no light.
    Normal([f32; 3]),
    /// Meters along the view.
    Meters(f32),
    /// 0..1.
    Scalar(f32),
    /// Three weights, 0..1.
    Masks([f32; 3]),
    /// A [`LodTag::slot`].
    Lod(u8),
    /// A draw call's place in the frame.
    Batch(u32),
    Count(u32),
    /// Samples of a parallax's march.
    Steps(u32),
    /// On an edge, 0..1.
    Edge(f32),
    /// Texels per meter; `None` on a surface without a texture.
    Density(Option<f32>),
}

/// What the `value` of a pixel says under `view`.
pub fn read_value(view: DebugView, value: [f32; 4]) -> DebugProbe {
    let [x, y, z, drawn] = value;
    let whole = |v: f32| (v.max(0.0) + 0.5) as u32;
    if drawn <= 0.0 {
        return DebugProbe::Background;
    }
    match view.kind() {
        ViewKind::Lit => DebugProbe::Background,
        ViewKind::Color => DebugProbe::Color([x, y, z]),
        ViewKind::Normal => DebugProbe::Normal([x, y, z]),
        ViewKind::Depth => DebugProbe::Meters(depth_of([x, y, z])),
        ViewKind::Scalar => DebugProbe::Scalar(x),
        ViewKind::Masks => DebugProbe::Masks([x, y, z]),
        ViewKind::Lod => DebugProbe::Lod(whole(x) as u8),
        ViewKind::Batch => DebugProbe::Batch(whole(x) + (whole(y) << 10)),
        ViewKind::Count(_) if view == DebugView::Steps => DebugProbe::Steps(whole(x)),
        ViewKind::Count(_) => DebugProbe::Count(whole(x)),
        ViewKind::Edge => DebugProbe::Edge(x),
        ViewKind::Density => DebugProbe::Density(density_of([x, y, z])),
    }
}

/// How a person reads it: `3.42 m`, `n (0.00, 1.00, 0.00)`.
impl core::fmt::Display for DebugProbe {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            DebugProbe::Background => f.write_str("nothing"),
            DebugProbe::Color(c) => {
                let [r, g, b] = to_bytes(c);
                write!(f, "rgb {r} {g} {b}")
            }
            DebugProbe::Normal([0.0, 0.0, 0.0]) => f.write_str("takes no light"),
            DebugProbe::Normal([x, y, z]) => write!(f, "{x:.2} {y:.2} {z:.2}"),
            DebugProbe::Meters(m) => write!(f, "{m:.2} m"),
            DebugProbe::Scalar(v) | DebugProbe::Edge(v) => write!(f, "{v:.2}"),
            DebugProbe::Masks([r, g, b]) => write!(f, "{r:.2} {g:.2} {b:.2}"),
            DebugProbe::Lod(slot) => f.write_str(LodTag::slot_label(slot)),
            DebugProbe::Batch(id) => write!(f, "draw call {id}"),
            DebugProbe::Count(1) => f.write_str("1 time"),
            DebugProbe::Count(n) => write!(f, "{n} times"),
            DebugProbe::Steps(1) => f.write_str("1 sample"),
            DebugProbe::Steps(n) => write!(f, "{n} samples"),
            DebugProbe::Density(Some(px)) => write!(f, "{px:.0} px/m"),
            DebugProbe::Density(None) => f.write_str("no texture"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIT: [f32; 3] = [0.25, 0.5, 0.75];

    fn shown(view: DebugView, s: &DebugSample) -> [u8; 3] {
        to_bytes(view_color(view, sample_value(view, s), DEFAULT_RANGE, LIT))
    }

    #[test]
    fn the_table_is_in_the_order_of_the_views_and_every_name_parses() {
        for (i, info) in VIEW_INFO.iter().enumerate() {
            assert_eq!(info.view as usize, i);
            assert_eq!(info.view.info(), info);
            assert_eq!(DebugView::parse(info.key), Some(info.view));
            assert_eq!(
                DebugView::parse(&std::format!(" {} ", info.key.to_uppercase())),
                Some(info.view)
            );
            let named = VIEW_INFO.iter().filter(|o| o.key == info.key).count();
            assert_eq!(named, 1, "{}", info.key);
            assert!(!info.description.is_empty() && !info.label.is_empty());
        }
        assert_eq!(DebugView::parse("lit"), Some(DebugView::Off));
        assert_eq!(DebugView::parse("bogus"), None);
        assert_eq!(DebugView::active().count(), VIEW_INFO.len() - 1);
    }

    #[test]
    fn a_legend_names_the_colors_the_picture_has() {
        let range = (1.0, 21.0);
        let shown = |v: DebugView, value| to_bytes(view_color(v, value, range, LIT));
        let of = |v| {
            let mut rows = std::vec::Vec::new();
            legend(v, range, &mut |name, color| {
                rows.push((std::format!("{name}"), color))
            });
            rows
        };
        assert!(of(DebugView::Off).is_empty() && of(DebugView::Base).is_empty());
        let depth = of(DebugView::Depth);
        assert_eq!((depth[0].0.as_str(), depth[1].0.as_str()), ("1 m", "21 m"));
        assert_eq!(depth[0].1, shown(DebugView::Depth, [1.0, 0.0, 0.0, 1.0]));
        assert_eq!(depth[1].1, shown(DebugView::Depth, [21.0, 0.0, 0.0, 1.0]));
        let mut rows = std::vec::Vec::new();
        legend(DebugView::Density, (64.0, 0.25), &mut |name, color| {
            rows.push((std::format!("{name}"), color))
        });
        let names: Vec<_> = rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(names, ["16 px/m", "64 px/m", "256 px/m", "no texture"]);
        for (px, row) in [16.0, 64.0, 256.0].into_iter().zip(&rows) {
            let [x, y, z] = density_value(Some(px));
            let value = [x, y, z, 1.0];
            let seen = view_color(DebugView::Density, value, (64.0, 0.25), LIT);
            assert_eq!(row.1, to_bytes(seen));
        }
        let up = &of(DebugView::Normals)[1];
        assert_eq!(up.0, "+Y");
        assert_eq!(up.1, shown(DebugView::Normals, [0.0, 1.0, 0.0, 1.0]));
        for (i, (name, color)) in of(DebugView::Lod).iter().enumerate() {
            assert_eq!(name, LodTag::slot_label(i as u8));
            assert_eq!(*color, shown(DebugView::Lod, [i as f32, 0.0, 0.0, 1.0]));
        }
        for (name, color) in of(DebugView::Overdraw) {
            let n: f32 = name.trim_end_matches('+').parse().unwrap();
            assert_eq!(color, shown(DebugView::Overdraw, [n, 0.0, 0.0, 1.0]));
        }
    }

    #[test]
    fn a_console_offers_four_views() {
        let names: Vec<_> = DebugView::active()
            .filter(|v| v.on_consoles())
            .map(DebugView::key)
            .collect();
        assert_eq!(names, ["base", "masks", "lod", "wire"]);
    }

    #[test]
    fn a_value_reads_back_as_what_the_surface_had() {
        let s = DebugSample {
            base: [0.2, 0.4, 0.6],
            normal: Vec3::new(0.0, 3.0, 4.0),
            view_z: 42.375,
            gloss: 0.5,
            metal: 0.25,
            occlusion: 0.75,
            masks: [1.0, 0.0, 0.5],
            lod: LodTag::level(2),
            batch: 5000,
            count: 3,
            edge: 1.0,
            steps: 24,
            texels_per_m: Some(307.5),
        };
        let read = |v| read_value(v, sample_value(v, &s));
        assert_eq!(read(DebugView::Off), DebugProbe::Background);
        assert_eq!(read(DebugView::Base), DebugProbe::Color(s.base));
        let DebugProbe::Normal([x, y, z]) = read(DebugView::Normals) else {
            panic!()
        };
        assert!(x == 0.0 && (y - 0.6).abs() < 1e-4 && (z - 0.8).abs() < 1e-4);
        assert_eq!(read(DebugView::Depth), DebugProbe::Meters(42.375));
        assert_eq!(read(DebugView::Gloss), DebugProbe::Scalar(0.5));
        assert_eq!(read(DebugView::Metal), DebugProbe::Scalar(0.25));
        assert_eq!(read(DebugView::Occlusion), DebugProbe::Scalar(0.75));
        assert_eq!(read(DebugView::Masks), DebugProbe::Masks(s.masks));
        assert_eq!(read(DebugView::Lod), DebugProbe::Lod(2));
        assert_eq!(read(DebugView::Batches), DebugProbe::Batch(5000));
        assert_eq!(read(DebugView::Overdraw), DebugProbe::Count(3));
        assert_eq!(read(DebugView::Wire), DebugProbe::Edge(1.0));
        assert_eq!(read(DebugView::Steps), DebugProbe::Steps(24));
        let DebugProbe::Density(Some(px)) = read(DebugView::Density) else {
            panic!()
        };
        assert!((px - 307.5).abs() < 1e-3, "{px}");
        let bare = DebugSample::default();
        let value = sample_value(DebugView::Density, &bare);
        assert_eq!(
            read_value(DebugView::Density, value),
            DebugProbe::Density(None)
        );
        for v in DebugView::active() {
            assert_eq!(read_value(v, [0.0; 4]), DebugProbe::Background);
        }
    }

    #[test]
    fn what_the_screen_shows_of_a_value() {
        let s = DebugSample {
            normal: Vec3::new(0.0, 0.0, -2.0),
            view_z: 12.5,
            lod: LodTag::impostor(1),
            count: 2,
            ..DebugSample::default()
        };
        assert_eq!(shown(DebugView::Off, &s), to_bytes(LIT));
        assert_eq!(shown(DebugView::Normals, &s), [128, 128, 0]);
        assert_eq!(shown(DebugView::Depth, &s), [191; 3]);
        assert_eq!(shown(DebugView::Lod, &s), LOD_COLORS[4]);
        assert_eq!(shown(DebugView::Overdraw, &s), HEAT_COLORS[2]);
        // No edge: the lit frame. A whole one: the line.
        assert_eq!(shown(DebugView::Wire, &s), to_bytes(LIT));
        let edge = DebugSample { edge: 1.0, ..s };
        assert_eq!(shown(DebugView::Wire, &edge), WIRE_COLOR);
        // A surface that takes no light is the middle grey, no direction.
        let flat = DebugSample {
            normal: Vec3::ZERO,
            ..s
        };
        assert_eq!(shown(DebugView::Normals, &flat), [128; 3]);
        // Nothing drawn.
        for v in DebugView::active().filter(|v| *v != DebugView::Wire) {
            let c = view_color(v, [0.0; 4], DEFAULT_RANGE, LIT);
            assert_eq!(to_bytes(c), BACKGROUND, "{}", v.key());
        }
    }

    #[test]
    fn a_density_is_the_views_ramp_against_the_target() {
        let at = |px: Option<f32>, target| {
            let s = DebugSample {
                texels_per_m: px,
                ..DebugSample::default()
            };
            let value = sample_value(DebugView::Density, &s);
            to_bytes(view_color(DebugView::Density, value, (target, 0.25), LIT))
        };
        let of = |c: crate::Color| [c.r, c.g, c.b];
        assert_eq!(at(Some(512.0), 512.0), of(texel_density::VIEW_ON_TARGET));
        assert_eq!(at(Some(128.0), 512.0), of(texel_density::VIEW_UNDER));
        assert_eq!(at(Some(2048.0), 512.0), of(texel_density::VIEW_OVER));
        // Collapsed UVs are a density of none at all, not a missing texture.
        assert_eq!(at(Some(0.0), 512.0), of(texel_density::VIEW_UNDER));
        assert_eq!(at(None, 512.0), NO_TEXTURE);
    }

    /// From the smallest a world has to what a world drawn at 1/2000 has.
    #[test]
    fn a_density_keeps_its_texels_in_half_floats() {
        let read = |px| {
            let s = DebugSample {
                texels_per_m: px,
                ..DebugSample::default()
            };
            let half = sample_value(DebugView::Density, &s).map(|v| {
                assert!(v.abs() <= 65504.0, "{px:?}: {v} fits no half float");
                f32::from_bits(v.to_bits() & !0x1FFF)
            });
            match read_value(DebugView::Density, half) {
                DebugProbe::Density(px) => px,
                other => panic!("{other:?}"),
            }
        };
        for px in [0.01, 0.33, 1.0, 512.0, 4096.0, 1_024_000.0, 4.0e7] {
            let back = read(Some(px)).expect("a density");
            assert!((back / px - 1.0).abs() < 0.002, "{px}: {back}");
        }
        assert_eq!(read(Some(0.0)), Some(0.0));
        assert_eq!(read(None), None);
    }

    /// To a target of 16-bit floats and back, the fraction cut short as a
    /// half float's is.
    #[test]
    fn a_depth_keeps_its_millimeters_in_half_floats() {
        for (meters, off) in [
            (0.0, 0.0),
            (0.1234, 1e-6),
            (0.999_512_3, 1e-6),
            (49.987, 1e-5),
            (1999.75, 1e-3),
        ] {
            let half = depth_value(meters).map(|v| f32::from_bits(v.to_bits() & !0x1FFF));
            let back = depth_of(half);
            assert!((back - meters).abs() <= off, "{meters}: {back}");
        }
        assert_eq!(depth_of(depth_value(-3.0)), 0.0);
    }

    #[test]
    fn the_depth_spreads_over_its_range() {
        for (z, range, grey) in [
            (0.0, (0.0, 50.0), 1.0),
            (25.0, (0.0, 50.0), 0.5),
            (80.0, (0.0, 50.0), 0.0),
            (1.0, (2.0, 4.0), 1.0),
            (3.0, (2.0, 4.0), 0.5),
            // A range that is none shows a step and no NaN.
            (3.0, (4.0, 4.0), 1.0),
            (5.0, (4.0, 4.0), 0.0),
        ] {
            assert!((depth_grey(z, range) - grey).abs() < 1e-6, "{z} {range:?}");
        }
    }

    #[test]
    fn the_colors_of_draw_calls_side_by_side_are_far_apart() {
        for id in 0..512u32 {
            let c = batch_color(id);
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)), "{id}: {c:?}");
            assert!(c.iter().any(|v| *v > 0.7), "{id}: {c:?} is dark");
            for next in id + 1..id + 4 {
                let d = batch_color(next);
                let far: f32 = (0..3).map(|i| (c[i] - d[i]).abs()).sum();
                assert!(far > 0.25, "{id} and {next}: {c:?} {d:?}");
            }
        }
        // A hue worked out by hand: id 0 is 0x9E3779 of 2^24 = 0.618.
        let c = batch_color(0);
        assert!((c[2] - 0.92).abs() < 1e-5, "blue leads at hue 0.618: {c:?}");
        assert!((c[0] - 0.92 * 0.28).abs() < 1e-5, "no red: {c:?}");
    }

    #[test]
    fn a_count_has_a_color_each_up_to_sixteen_and_a_longer_scale_shares_them() {
        for n in 0..=16u32 {
            assert_eq!(heat_color(n as f32, 16), HEAT_COLORS[n as usize]);
        }
        assert_eq!(heat_color(400.0, 16), HEAT_COLORS[16]);
        // Steps of a march, 64 at most (issue #366).
        assert_eq!(heat_color(32.0, 64), HEAT_COLORS[8]);
        assert_eq!(heat_color(64.0, 64), HEAT_COLORS[16]);
    }

    #[test]
    fn a_reading_is_words() {
        for (probe, text) in [
            (DebugProbe::Background, "nothing"),
            (DebugProbe::Color([1.0, 0.5, 0.0]), "rgb 255 128 0"),
            (DebugProbe::Normal([0.0, 1.0, 0.0]), "0.00 1.00 0.00"),
            (DebugProbe::Normal([0.0; 3]), "takes no light"),
            (DebugProbe::Meters(3.416), "3.42 m"),
            (DebugProbe::Lod(4), "Impostor"),
            (DebugProbe::Count(1), "1 time"),
            (DebugProbe::Count(7), "7 times"),
            (DebugProbe::Density(Some(511.7)), "512 px/m"),
            (DebugProbe::Density(None), "no texture"),
        ] {
            assert_eq!(std::format!("{probe}"), text);
        }
    }
}
