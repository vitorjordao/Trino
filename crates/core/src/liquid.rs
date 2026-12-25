//! Stylized liquids: slime, lava, syrup, cartoon water, a waterfall (issue
//! #259, ADR 0073). One mask texture read up to four times, each read running
//! in its own direction and speed; the reads are added and multiplied, and
//! the result is cut into flat tones, with streaks and foam over them. One
//! draw of a static model, one pass, nothing sent to the GPU per frame.
//!
//! - **The mask's channels have fixed meanings** ([`Liquid::mask`]): R =
//!   *veins*, the thin bright lines between cells; G = *body*, the soft relief
//!   of the liquid; B = *streaks*, long lines along the flow.
//! - **The reads have fixed jobs** ([`Liquid::reads`]): 0 and 1 are the
//!   surface (their bodies are added, their veins multiplied), 2 is the
//!   streaks' and 3 says where streaks show. 2 and 3 are not read without
//!   streaks.
//! - **The vertex color, when [`Liquid::painted`]**, has fixed meanings too
//!   ([`LiquidVertex`]): R = foam (a wall, the foot of a fall), which also
//!   holds the swell still, G = turbulence, B = speed (128 = the liquid's own), A = where the piece ends
//!   (255 = whole, falling to 0 = gone, with a torn edge between).
//!
//! **A draw names its liquid by a [`LayersId`]** in
//! [`crate::ModelParams::layers`], the field the surface layers use: the
//! renderer interns the liquid ([`crate::Renderer::liquid`]) as it interns
//! layers, so a draw without one carries and pays nothing new, and a draw has
//! one or the other. The table keys on [`Liquid::pack`], whose steps are the
//! liquid's precision ([`Liquid::quantized`]).
//!
//! **Where the id is [`LayersId::NONE`]** (the N64, the 3DS, the PC's console
//! profiles) the draw is a plain one in the liquid's mean color
//! ([`Liquid::mean`]), under its vertex colors and its light.
//! [`LiquidSurface::over`] picks between the two:
//!
//! ```
//! use trino_core::{Color, Liquid, LiquidSurface, ModelParams, Renderer, SpriteId};
//! static LAVA: LiquidSurface = LiquidSurface::new(Liquid {
//!     mask: SpriteId::from_path("sprites/cells"),
//!     deep: Color::rgb(120, 20, 8),
//!     mid: Color::rgb(220, 70, 10),
//!     light: Color::rgb(255, 190, 60),
//!     speed: 0.1,
//!     glow: 0.8,
//!     ..Liquid::DEFAULT
//! });
//! fn lava(r: &mut dyn Renderer) -> ModelParams {
//!     LAVA.over(r, &ModelParams::DEFAULT)
//! }
//! # let _ = lava;
//! ```
//!
//! [`Liquid::coords`], [`Liquid::mix`] and [`Liquid::color`] are the CPU
//! reference of the shader.

use crate::layers::{LayersId, Texel};
use crate::math::{Color, Vec2, Vec3};
use crate::render::{ModelParams, Renderer, SpriteId};
use crate::water::{WaveSet, cos_turns, sin_turns};

/// Most times a liquid reads its mask.
pub const LIQUID_READS: usize = 4;

/// What the reads' coordinates are.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum LiquidPlane {
    /// The model's texture coordinates: the liquid follows the mesh (a
    /// river's bends, a fall).
    #[default]
    Uv,
    /// The world's x and z: pieces side by side join without a seam.
    Ground,
    /// The world's x and y (a wall facing z).
    WallXy,
    /// The world's z and y (a wall facing x).
    WallZy,
}

impl LiquidPlane {
    pub const ALL: [LiquidPlane; 4] = [
        LiquidPlane::Uv,
        LiquidPlane::Ground,
        LiquidPlane::WallXy,
        LiquidPlane::WallZy,
    ];

    /// The number the block and the shader carry: the place in
    /// [`ALL`](Self::ALL).
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The point's coordinates on this plane.
    pub fn at(self, uv: Vec2, world: Vec3) -> Vec2 {
        match self {
            LiquidPlane::Uv => uv,
            LiquidPlane::Ground => Vec2::new(world.x, world.z),
            LiquidPlane::WallXy => Vec2::new(world.x, world.y),
            LiquidPlane::WallZy => Vec2::new(world.z, world.y),
        }
    }
}

/// One read of the mask ([`Liquid::reads`]). Every number is a factor of the
/// liquid's own ([`Liquid::repeat`], [`Liquid::speed`]), in steps of 1/1000
/// up to ±32.767.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidRead {
    /// Repeats along each axis, times the liquid's. Two reads at scales that
    /// are no simple ratio hide the mask's repetition.
    pub scale: Vec2,
    /// How far the read's coordinates run, times the liquid's speed: (1, 0)
    /// takes the picture toward +u. The coordinates run after they are
    /// scaled, so on the piece the picture moves at `flow / scale` of the
    /// liquid's speed, axis by axis: at a scale of 2, a flow of 2 keeps up
    /// with it.
    pub flow: Vec2,
    /// Added to the coordinates, in repeats: keeps two reads from starting
    /// on the same texel.
    pub offset: Vec2,
    /// How much of the swirl this read takes, and to which side.
    pub swirl: f32,
}

impl LiquidRead {
    /// The mask at the liquid's own scale and speed, without swirl.
    pub const DEFAULT: LiquidRead = LiquidRead {
        scale: Vec2::new(1.0, 1.0),
        flow: Vec2::new(1.0, 0.0),
        offset: Vec2::new(0.0, 0.0),
        swirl: 0.0,
    };
}

impl Default for LiquidRead {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A sway of the reads' coordinates, which bends straight lines of the mask
/// ([`Liquid::swirl`]). Steps of 1/1000.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidSwirl {
    /// How far, in repeats of the mask.
    pub amount: f32,
    /// How much further at full turbulence.
    pub churn: f32,
    /// Waves per repeat of the mask: of the sway along u (over v) and along
    /// v (over u).
    pub waves: Vec2,
    /// Sways per second of the two.
    pub rate: Vec2,
}

/// Where a value turns from off to on: off below `at`, on from `at + width`,
/// eased between. Width 0 is a hard edge. Steps of 1/100, 0 to 2.55.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cut {
    pub at: f32,
    pub width: f32,
}

impl Cut {
    pub const fn new(at: f32, width: f32) -> Cut {
        Cut { at, width }
    }

    /// 0 to 1 at `x`.
    pub fn eval(self, x: f32) -> f32 {
        let d = x - self.at;
        if self.width <= 0.0 {
            return (d >= 0.0) as u8 as f32;
        }
        let t = (d / self.width).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Long lines along the flow ([`Liquid::streaks`]): where read 2's streaks
/// pass `cut`, in the patches where read 3's body passes `gate`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidStreaks {
    pub color: Color,
    /// 0 = none: reads 2 and 3 are not made.
    pub amount: f32,
    pub cut: Cut,
    pub gate: Cut,
}

/// The liquid's foam ([`Liquid::foam`]): four sources, of which the strongest
/// shows. The last three need [`Liquid::painted`]. Every number is in steps
/// of 1/100, 0 to 2.55; an amount of 0 turns its source off.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidFoam {
    pub color: Color,
    /// Lines where the veins of reads 0 and 1 meet: `(v0 + v1) ·
    /// line_veins` past `line_cut`, where the body passes `line_gate`.
    pub lines: f32,
    pub line_veins: f32,
    pub line_cut: Cut,
    pub line_gate: Cut,
    /// Foam where the vertices say (R): `r · (1 + v0 · ragged[0] + b1 ·
    /// ragged[1])` past `edge_cut`, so that the mask tears its border.
    pub edge: f32,
    pub edge_cut: Cut,
    pub edge_ragged: [f32; 2],
    /// A second, thin line before the edge: where `r + (body − 0.5) ·
    /// rim_wobble` is between `rim[0]` and `rim[1]`, each side eased over
    /// `rim_width`.
    pub rim: f32,
    pub rim_band: [f32; 2],
    pub rim_width: f32,
    pub rim_wobble: f32,
    /// Boiling where the vertices are turbulent (G): `g ·` how far `v0 ·
    /// churn_veins[0] + v1 · churn_veins[1] + g · churn_self` is past
    /// `churn_cut`.
    pub churn: f32,
    pub churn_cut: Cut,
    pub churn_veins: [f32; 2],
    pub churn_self: f32,
}

/// One wave of the swell ([`Liquid::waves`]): a sine that crosses the ground.
/// How fast it goes up and down and how far apart its crests are have nothing
/// to do with each other, so a thick liquid can be slow;
/// [`LiquidWave::deep_water`] gives the pair real water would have.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct LiquidWave {
    /// Where the crests go, in turns from the world's +x toward its +z (0.25
    /// = +z). Steps of 1/10000 up to ±3.2767.
    pub direction: f32,
    /// Crests per world unit: 1 over the distance between two. Steps of
    /// 1/100000 up to ±83.88607.
    pub crests: f32,
    /// Times a second the liquid goes up and down: 1 over the period. A
    /// negative one sends the crests the other way. Steps of 1/1000000 up to
    /// ±8.388607.
    pub turns: f32,
    /// How far the wave goes above and below the piece at rest, world units.
    /// Steps of 1/10000 up to ±3.2767.
    pub height: f32,
}

impl LiquidWave {
    /// The two waves of water's own swell
    /// ([`Water::wave_amplitude`](crate::water::Water::wave_amplitude) and
    /// `wave_frequency`): the first `height` high along the world's x with
    /// `crests` per unit, the second 45 % as high, with 1.7 times the crests,
    /// 70° off, each as fast as deep water carries it: `1.25 · √crests` turns
    /// a second. No waves where `crests` is not above 0.
    pub const fn deep_water(height: f32, crests: f32) -> [LiquidWave; 2] {
        const fn wave(direction: f32, crests: f32, height: f32) -> LiquidWave {
            let turns = root(crate::water::GRAVITY as f64 * crests as f64 / core::f64::consts::TAU);
            LiquidWave {
                direction,
                crests,
                turns: turns as f32,
                height,
            }
        }
        if !(crests > 0.0 && crests < f32::INFINITY) {
            return [LiquidWave {
                direction: 0.0,
                crests: 0.0,
                turns: 0.0,
                height: 0.0,
            }; 2];
        }
        [
            wave(0.0, crests, height),
            wave(70.0 / 360.0, crests * 1.7, height * 0.45),
        ]
    }

    /// The unit vector it goes along on the ground (x, z).
    fn along(&self) -> Vec2 {
        // By series over half a turn: water's own sine is a thousandth off,
        // which would be so many crests more or less.
        let t = self.direction as f64;
        let x = (t - whole(t + if t < 0.0 { -0.5 } else { 0.5 })) * core::f64::consts::TAU;
        let (mut cos, mut sin) = (1.0, x);
        let (mut c, mut s) = (1.0, x);
        for i in 1..12 {
            let n = (2 * i) as f64;
            c *= -x * x / (n * (n - 1.0));
            s *= -x * x / (n * (n + 1.0));
            cos += c;
            sin += s;
        }
        Vec2::new(cos as f32, sin as f32)
    }
}

/// The square root of a finite `v` above 0, by Newton's steps down to it.
const fn root(v: f64) -> f64 {
    let mut x = if v > 1.0 { v } else { 1.0 };
    loop {
        let next = (x + v / x) * 0.5;
        if next >= x {
            return x;
        }
        x = next;
    }
}

/// `v` without its fraction.
fn whole(v: f64) -> f64 {
    (v as i64) as f64
}

/// The part of `v` past its last whole number down, for a phase.
fn frac(v: f64) -> f32 {
    let r = v - whole(v);
    // (What rounds up to 1 is 0 again.)
    let r = (if r < 0.0 { r + 1.0 } else { r }) as f32;
    if r >= 1.0 { 0.0 } else { r }
}

/// A stylized liquid. See the [module](self); [`Liquid::DEFAULT`] is a calm
/// cartoon water to change from. Weights and amounts are in steps of 1/100
/// from 0 to 2.55 unless they say otherwise.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Liquid {
    /// The mask: R veins, G body, B streaks (see the [module](self)). It
    /// tiles, is read as it is stored (no sRGB decoding) and always filtered.
    pub mask: SpriteId,
    pub plane: LiquidPlane,
    /// The vertex colors have the meanings of [`LiquidVertex`] and tint
    /// nothing. Without it they tint the draw, and the liquid is whole, calm,
    /// foamless and at its own speed everywhere.
    pub painted: bool,
    /// Repeats of the mask per unit of the plane (of texture coordinate, or
    /// of world).
    pub repeat: f32,
    /// Units of the plane the liquid runs in a second (each read at its own
    /// [`flow`](LiquidRead::flow) over its scale).
    pub speed: f32,
    pub reads: [LiquidRead; LIQUID_READS],
    pub swirl: LiquidSwirl,
    /// The flat tones, from under the first cut to past the second. Two equal
    /// ones make a liquid of two tones.
    pub deep: Color,
    pub mid: Color,
    pub light: Color,
    /// How much of read 0's and of read 1's body makes the body. They
    /// usually add up to 1.
    pub body: [f32; 2],
    /// How much the product of the two reads' veins adds to the tone.
    pub veins: f32,
    /// How much turbulence (vertex G) adds to the tone.
    pub churn: f32,
    /// Where the tone becomes `mid` and `light`.
    pub cuts: [Cut; 2],
    pub streaks: LiquidStreaks,
    pub foam: LiquidFoam,
    /// How far read 0's streaks and the body move the border that vertex A
    /// draws. A piece whose A is 255 stays whole up to a sum of 1.
    pub tear: [f32; 2],
    /// How far the bodies of reads 0 and 1 tilt the normal of what lies flat,
    /// for highlights (per-pixel light only).
    pub relief: f32,
    /// The share of its color the liquid gives off by itself.
    pub glow: f32,
    /// The two waves of the swell that lifts what lies flat
    /// ([`Liquid::swell`]): none of a height is no swell. It moves vertices:
    /// a piece needs a few per crest. Shadows are cast by the piece at rest,
    /// whole.
    pub waves: [LiquidWave; 2],
}

/// What the vertices of a [`painted`](Liquid::painted) piece say at a point.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidVertex {
    /// R: how close to a foamy border, 0..=1. The swell fades with it, down
    /// to none at 1 ([`Liquid::lift`]).
    pub foam: f32,
    /// G: how turbulent, 0..=1.
    pub churn: f32,
    /// B: the speed, times the liquid's: byte 128 is 1, 255 almost 2.
    ///
    /// Where it changes across a piece the picture shears, more every second
    /// **from the zero of the clock** ([`crate::Renderer::set_water`]), not
    /// from when the piece appears, and within seconds: along the current the
    /// picture is `1 - speed · time · (change per unit)` of its scale, so 0.5
    /// units a second that change by a quarter over 10 units stretch without
    /// end at 80 s, then turn over and shrink. Use it with a clock that starts
    /// again, or for one speed over a whole piece. A change along the current
    /// can go in the texture coordinates instead, which stretch once; one from
    /// side to side cannot (ADR 0073 §3).
    pub speed: f32,
    /// A: 1 where the piece is whole, 0 where it is gone.
    pub cut: f32,
}

impl LiquidVertex {
    /// An unpainted piece: calm, whole, at the liquid's speed.
    pub const PLAIN: LiquidVertex = LiquidVertex {
        foam: 0.0,
        churn: 0.0,
        speed: 1.0,
        cut: 1.0,
    };

    /// The meanings of an interpolated vertex color (RGBA, 0..=1).
    pub fn of(c: [f32; 4]) -> LiquidVertex {
        LiquidVertex {
            foam: c[0],
            churn: c[1],
            speed: c[2] * (255.0 / 128.0),
            cut: c[3],
        }
    }
}

/// A liquid's motion at one time ([`Liquid::clock`]): the same for the whole
/// draw.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidClock {
    /// What each read adds to its coordinates where the vertex speed is 1:
    /// its offset less how far it ran, whole repeats dropped.
    pub base: [Vec2; LIQUID_READS],
    /// Repeats the liquid ran, all of them: what a vertex speed other than 1
    /// takes its share of.
    pub ran: f32,
    /// The swirl's phases, in turns.
    pub swirl: Vec2,
}

/// What the reads come to at a point ([`Liquid::mix`]): how much of each
/// color, 0..=1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidMix {
    /// `mid` over `deep`, `light` over that, the streaks' color, the foam's.
    pub mid: f32,
    pub light: f32,
    pub streak: f32,
    pub foam: f32,
    /// The point is drawn from 0 up; below, it is past the torn border.
    pub keep: f32,
    /// What the normal of flat ground takes along the world's x and z.
    pub tilt: Vec2,
}

/// Bytes of [`Liquid::pack`].
pub const LIQUID_BYTES: usize = 155;

/// A cursor over a packed liquid (`const`, so that a `static` can hold one).
struct Put {
    b: [u8; LIQUID_BYTES],
    n: usize,
}

impl Put {
    const fn byte(&mut self, v: u8) {
        self.b[self.n] = v;
        self.n += 1;
    }
    const fn bytes(&mut self, v: [u8; 4]) {
        let mut i = 0;
        while i < 4 {
            self.byte(v[i]);
            i += 1;
        }
    }
    const fn rgb(&mut self, c: Color) {
        self.byte(c.r);
        self.byte(c.g);
        self.byte(c.b);
    }
    /// Hundredths. (The casts truncate, saturate and turn a NaN into 0.)
    const fn cent(&mut self, v: f32) {
        self.byte((v * 100.0 + 0.5) as u8);
    }
    const fn cents(&mut self, v: [f32; 2]) {
        self.cent(v[0]);
        self.cent(v[1]);
    }
    const fn cut(&mut self, c: Cut) {
        self.cent(c.at);
        self.cent(c.width);
    }
    /// Thousandths, signed.
    const fn milli(&mut self, v: f32) {
        let s = v * 1000.0;
        let q = (if s < 0.0 { s - 0.5 } else { s + 0.5 }) as i16;
        let [a, b] = q.to_le_bytes();
        self.byte(a);
        self.byte(b);
    }
    /// Steps of 1/10000, signed.
    const fn fine(&mut self, v: f32) {
        self.steps(v, 1e4, 2);
    }
    /// Steps of 1 / `per`, signed, in `bytes` bytes (below 4).
    const fn steps(&mut self, v: f32, per: f64, bytes: usize) {
        let s = v as f64 * per;
        let q = (if s < 0.0 { s - 0.5 } else { s + 0.5 }) as i32;
        let end = (1 << (bytes * 8 - 1)) - 1;
        let q = if q > end {
            end
        } else if q < -end {
            -end
        } else {
            q
        };
        let mut i = 0;
        while i < bytes {
            self.byte((q >> (8 * i)) as u8);
            i += 1;
        }
    }
    const fn wave(&mut self, w: &LiquidWave) {
        self.fine(w.direction);
        self.steps(w.crests, 1e5, 3);
        self.steps(w.turns, 1e6, 3);
        self.fine(w.height);
    }
    const fn millis(&mut self, v: Vec2) {
        self.milli(v.x);
        self.milli(v.y);
    }
}

/// The reader of what [`Put`] wrote.
struct Take<'a>(&'a [u8; LIQUID_BYTES], usize);

impl Take<'_> {
    fn byte(&mut self) -> u8 {
        let v = self.0.get(self.1).copied().unwrap_or(0);
        self.1 += 1;
        v
    }
    fn word(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }
    /// A finite number of the block (a damaged one reads 0).
    fn float(&mut self) -> f32 {
        let v = f32::from_bits(self.word());
        if v.is_finite() { v } else { 0.0 }
    }
    fn rgb(&mut self) -> Color {
        Color::rgb(self.byte(), self.byte(), self.byte())
    }
    fn cent(&mut self) -> f32 {
        self.byte() as f32 / 100.0
    }
    fn cents(&mut self) -> [f32; 2] {
        [self.cent(), self.cent()]
    }
    fn cut(&mut self) -> Cut {
        Cut::new(self.cent(), self.cent())
    }
    fn milli(&mut self) -> f32 {
        i16::from_le_bytes([self.byte(), self.byte()]) as f32 / 1000.0
    }
    /// What [`Put::steps`] wrote.
    fn steps(&mut self, per: f64, bytes: usize) -> f32 {
        let n = (0..bytes).fold(0u32, |n, i| n | (self.byte() as u32) << (8 * i));
        let empty = 32 - 8 * bytes as u32;
        (((n << empty) as i32 >> empty) as f64 / per) as f32
    }
    fn wave(&mut self) -> LiquidWave {
        LiquidWave {
            direction: self.steps(1e4, 2),
            crests: self.steps(1e5, 3),
            turns: self.steps(1e6, 3),
            height: self.steps(1e4, 2),
        }
    }
    fn millis(&mut self) -> Vec2 {
        Vec2::new(self.milli(), self.milli())
    }
}

impl Liquid {
    /// A calm cartoon water, unpainted, along u. It needs a
    /// [`mask`](Self::mask).
    pub const DEFAULT: Liquid = Liquid {
        mask: SpriteId(0),
        plane: LiquidPlane::Uv,
        painted: false,
        repeat: 1.0,
        speed: 0.1,
        reads: [
            LiquidRead {
                swirl: 1.0,
                ..LiquidRead::DEFAULT
            },
            LiquidRead {
                scale: Vec2::new(1.37, 1.37),
                flow: Vec2::new(0.7, 0.0),
                offset: Vec2::new(0.4, 0.2),
                swirl: -1.0,
            },
            LiquidRead {
                scale: Vec2::new(0.5, 1.5),
                swirl: 0.5,
                ..LiquidRead::DEFAULT
            },
            LiquidRead {
                scale: Vec2::new(0.3, 0.3),
                flow: Vec2::new(0.4, 0.0),
                ..LiquidRead::DEFAULT
            },
        ],
        swirl: LiquidSwirl {
            amount: 0.02,
            churn: 0.04,
            waves: Vec2::new(0.75, 0.65),
            rate: Vec2::new(0.12, 0.1),
        },
        deep: Color::rgb(24, 78, 120),
        mid: Color::rgb(44, 126, 168),
        light: Color::rgb(120, 196, 214),
        body: [0.5, 0.5],
        veins: 0.25,
        churn: 0.15,
        cuts: [Cut::new(0.4, 0.04), Cut::new(0.6, 0.04)],
        streaks: LiquidStreaks {
            color: Color::rgb(170, 222, 232),
            amount: 0.0,
            cut: Cut::new(0.6, 0.1),
            gate: Cut::new(0.5, 0.1),
        },
        foam: LiquidFoam {
            color: Color::rgb(236, 248, 250),
            lines: 0.0,
            line_veins: 0.5,
            line_cut: Cut::new(0.6, 0.1),
            line_gate: Cut::new(0.5, 0.05),
            edge: 0.8,
            edge_cut: Cut::new(0.7, 0.05),
            edge_ragged: [0.25, 0.25],
            rim: 0.4,
            rim_band: [0.4, 0.5],
            rim_width: 0.04,
            rim_wobble: 0.3,
            churn: 1.0,
            churn_cut: Cut::new(0.45, 0.05),
            churn_veins: [0.4, 0.4],
            churn_self: 0.3,
        },
        tear: [0.3, 0.3],
        relief: 0.3,
        glow: 0.0,
        // Deep water's with a tenth of a crest per unit, flat.
        waves: [
            LiquidWave {
                direction: 0.0,
                crests: 0.1,
                turns: 0.395,
                height: 0.0,
            },
            LiquidWave {
                direction: 0.1944,
                crests: 0.17,
                turns: 0.515,
                height: 0.0,
            },
        ],
    };

    /// The liquid as bytes, what the renderer's table and a baked scene keep:
    /// two liquids that pack the same draw the same.
    pub const fn pack(&self) -> [u8; LIQUID_BYTES] {
        let mut p = Put {
            b: [0; LIQUID_BYTES],
            n: 0,
        };
        p.bytes(self.mask.0.to_le_bytes());
        p.byte(self.plane.code() | (self.painted as u8) << 2);
        p.rgb(self.deep);
        p.rgb(self.mid);
        p.rgb(self.light);
        p.rgb(self.streaks.color);
        p.rgb(self.foam.color);
        p.bytes(self.repeat.to_le_bytes());
        p.bytes(self.speed.to_le_bytes());
        let mut i = 0;
        while i < LIQUID_READS {
            let r = &self.reads[i];
            p.millis(r.scale);
            p.millis(r.flow);
            p.millis(r.offset);
            p.milli(r.swirl);
            i += 1;
        }
        p.milli(self.swirl.amount);
        p.milli(self.swirl.churn);
        p.millis(self.swirl.waves);
        p.millis(self.swirl.rate);
        p.cents(self.body);
        p.cent(self.veins);
        p.cent(self.churn);
        p.cut(self.cuts[0]);
        p.cut(self.cuts[1]);
        p.cent(self.streaks.amount);
        p.cut(self.streaks.cut);
        p.cut(self.streaks.gate);
        let f = &self.foam;
        p.cent(f.lines);
        p.cent(f.line_veins);
        p.cut(f.line_cut);
        p.cut(f.line_gate);
        p.cent(f.edge);
        p.cut(f.edge_cut);
        p.cents(f.edge_ragged);
        p.cent(f.rim);
        p.cents(f.rim_band);
        p.cent(f.rim_width);
        p.cent(f.rim_wobble);
        p.cent(f.churn);
        p.cut(f.churn_cut);
        p.cents(f.churn_veins);
        p.cent(f.churn_self);
        p.cents(self.tear);
        p.cent(self.relief);
        p.cent(self.glow);
        p.wave(&self.waves[0]);
        p.wave(&self.waves[1]);
        p.b
    }

    /// What [`pack`](Self::pack) wrote. Any bytes read as some liquid.
    pub fn unpack(bytes: &[u8; LIQUID_BYTES]) -> Liquid {
        let mut t = Take(bytes, 0);
        let mask = SpriteId(t.word());
        let kind = t.byte();
        let [deep, mid, light, streak, white] = core::array::from_fn(|_| t.rgb());
        // (Fields are read in the order they are written here.)
        Liquid {
            mask,
            plane: LiquidPlane::ALL[(kind & 3) as usize],
            painted: kind & 4 != 0,
            deep,
            mid,
            light,
            repeat: t.float(),
            speed: t.float(),
            reads: core::array::from_fn(|_| LiquidRead {
                scale: t.millis(),
                flow: t.millis(),
                offset: t.millis(),
                swirl: t.milli(),
            }),
            swirl: LiquidSwirl {
                amount: t.milli(),
                churn: t.milli(),
                waves: t.millis(),
                rate: t.millis(),
            },
            body: t.cents(),
            veins: t.cent(),
            churn: t.cent(),
            cuts: [t.cut(), t.cut()],
            streaks: LiquidStreaks {
                color: streak,
                amount: t.cent(),
                cut: t.cut(),
                gate: t.cut(),
            },
            foam: LiquidFoam {
                color: white,
                lines: t.cent(),
                line_veins: t.cent(),
                line_cut: t.cut(),
                line_gate: t.cut(),
                edge: t.cent(),
                edge_cut: t.cut(),
                edge_ragged: t.cents(),
                rim: t.cent(),
                rim_band: t.cents(),
                rim_width: t.cent(),
                rim_wobble: t.cent(),
                churn: t.cent(),
                churn_cut: t.cut(),
                churn_veins: t.cents(),
                churn_self: t.cent(),
            },
            tear: t.cents(),
            relief: t.cent(),
            glow: t.cent(),
            waves: [t.wave(), t.wave()],
        }
    }

    /// The liquid a renderer draws: this one, in the steps it packs to.
    pub fn quantized(&self) -> Liquid {
        Self::unpack(&self.pack())
    }

    /// The color of the liquid where it is drawn plain: its tones, the middle
    /// one twice.
    pub const fn mean(&self) -> Color {
        const fn m(a: u8, b: u8, c: u8) -> u8 {
            ((a as u16 + 2 * b as u16 + c as u16 + 2) / 4) as u8
        }
        let (d, i, l) = (self.deep, self.mid, self.light);
        Color::rgb(m(d.r, i.r, l.r), m(d.g, i.g, l.g), m(d.b, i.b, l.b))
    }

    /// What a draw of the liquid gives off, times the liquid's own colors:
    /// the draw's `emissive`, and `glow` of its `tint`.
    pub fn emissive(&self, tint: Color, emissive: Color) -> Color {
        let add = |t: u8, e: u8| e.saturating_add((t as f32 * self.glow + 0.5) as u8);
        Color::rgb(
            add(tint.r, emissive.r),
            add(tint.g, emissive.g),
            add(tint.b, emissive.b),
        )
    }

    /// The liquid's motion at `time` seconds
    /// ([`crate::Renderer::set_water`]'s clock).
    pub fn clock(&self, time: f32) -> LiquidClock {
        // In f64: what the reads add stays exact as the clock grows.
        let t = time as f64;
        let ran = self.repeat as f64 * self.speed as f64 * t;
        LiquidClock {
            base: self.reads.map(|r| {
                Vec2::new(
                    frac(r.offset.x as f64 - r.flow.x as f64 * ran),
                    frac(r.offset.y as f64 - r.flow.y as f64 * ran),
                )
            }),
            ran: ran as f32,
            swirl: Vec2::new(
                frac(self.swirl.rate.x as f64 * t),
                frac(self.swirl.rate.y as f64 * t),
            ),
        }
    }

    /// Where each read samples the mask at the plane's point `at`
    /// ([`LiquidPlane::at`]).
    pub fn coords(&self, clock: &LiquidClock, at: Vec2, v: &LiquidVertex) -> [Vec2; LIQUID_READS] {
        let p = at * self.repeat;
        let (w, far) = (
            self.swirl.waves,
            self.swirl.amount + self.swirl.churn * v.churn,
        );
        let sway = Vec2::new(
            sin_turns(p.y * w.x + clock.swirl.x) * far,
            cos_turns(p.x * w.y + clock.swirl.y) * far,
        );
        // What a vertex speed other than 1 runs besides the clock's.
        let extra = clock.ran * (v.speed - 1.0);
        core::array::from_fn(|i| {
            let r = &self.reads[i];
            Vec2::new(
                p.x * r.scale.x + clock.base[i].x - r.flow.x * extra + sway.x * r.swirl,
                p.y * r.scale.y + clock.base[i].y - r.flow.y * extra + sway.y * r.swirl,
            )
        })
    }

    /// What the texels of the four reads come to. Without streaks the last
    /// two are not looked at.
    pub fn mix(&self, reads: &[Texel; LIQUID_READS], v: &LiquidVertex) -> LiquidMix {
        let [v0, b0, s0] = reads[0].rgb;
        let [v1, b1, _] = reads[1].rgb;
        let body = b0 * self.body[0] + b1 * self.body[1];
        let tone = body + v0 * v1 * self.veins + v.churn * self.churn;
        let s = &self.streaks;
        let streak = if s.amount > 0.0 {
            s.cut.eval(reads[2].rgb[2]) * s.gate.eval(reads[3].rgb[1]) * s.amount
        } else {
            0.0
        };
        let f = &self.foam;
        let lines = f.line_cut.eval((v0 + v1) * f.line_veins) * f.line_gate.eval(body) * f.lines;
        let ragged = v.foam * (1.0 + v0 * f.edge_ragged[0] + b1 * f.edge_ragged[1]);
        let edge = f.edge_cut.eval(ragged) * f.edge;
        let at = v.foam + (body - 0.5) * f.rim_wobble;
        let side = |from: f32| Cut::new(from, f.rim_width).eval(at);
        let rim = side(f.rim_band[0]) * (1.0 - side(f.rim_band[1])) * f.rim;
        let boil = v0 * f.churn_veins[0] + v1 * f.churn_veins[1] + v.churn * f.churn_self;
        let churn = v.churn * f.churn_cut.eval(boil) * f.churn;
        // Only a painted piece has a border to foam or to tear.
        let (edge, rim, churn, keep) = if self.painted {
            let torn = (s0 - 0.5) * self.tear[0] + (body - 0.5) * self.tear[1];
            (edge, rim, churn, v.cut + torn - 0.5)
        } else {
            (0.0, 0.0, 0.0, 1.0)
        };
        LiquidMix {
            mid: self.cuts[0].eval(tone),
            light: self.cuts[1].eval(tone),
            streak: streak.min(1.0),
            foam: lines.max(edge).max(rim).max(churn).min(1.0),
            keep,
            tilt: Vec2::new((b0 - 0.5) * self.relief, (b1 - 0.5) * self.relief),
        }
    }

    /// The liquid's color at a point, 0..=1 per channel, before tint and
    /// light. `linear`: the tones meet in linear light, as the linear-light
    /// tier has it, and the result is linear.
    pub fn color(&self, m: &LiquidMix, linear: bool) -> [f32; 3] {
        let c = |c: Color| {
            if linear {
                let l = crate::lit::linear(c);
                [l.x, l.y, l.z]
            } else {
                [c.r, c.g, c.b].map(|v| v as f32 / 255.0)
            }
        };
        let over = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
            core::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        let a = over(c(self.deep), c(self.mid), m.mid);
        let a = over(a, c(self.light), m.light);
        let a = over(a, c(self.streaks.color), m.streak);
        over(a, c(self.foam.color), m.foam)
    }

    /// The normal highlights see at a point whose own is `n` (unit length):
    /// tilted where the surface lies flat, as it is on a slope of 60° up.
    pub fn normal(&self, n: Vec3, m: &LiquidMix) -> Vec3 {
        let flat = flatness(n);
        let t = Vec3::new(n.x + m.tilt.x * flat, n.y, n.z + m.tilt.y * flat);
        t * (1.0 / crate::math3d::sqrt(t.dot(t)))
    }

    /// The swell at `time` seconds: [`waves`](Self::waves), each at its
    /// phase, whole turns dropped in `f64` as [`clock`](Self::clock) does, so
    /// it is as smooth after hours as at the start.
    /// [`WaveSet::FLAT`](crate::water::WaveSet::FLAT) where none has a height.
    pub fn swell(&self, time: f32) -> WaveSet {
        let [a, b] = &self.waves;
        if a.height == 0.0 && b.height == 0.0 {
            return WaveSet::FLAT;
        }
        let phase = |w: &LiquidWave| frac(w.turns as f64 * time as f64);
        WaveSet {
            dir: [a.along(), b.along()],
            k: [a.crests, b.crests],
            phase: [phase(a), phase(b)],
            amp: [a.height, b.height],
        }
    }

    /// How far up `waves` move the vertex at world `p` whose unit normal is
    /// `n` and whose paint is `v` ([`LiquidVertex::PLAIN`] unpainted): what
    /// lies flat rides the swell, a fall hangs still, and so does a foamy
    /// border, which would slide up and down the wall it touches. The normal
    /// stays: the bands of color are the picture, not the shape's shading.
    pub fn lift(waves: &WaveSet, p: Vec3, n: Vec3, v: &LiquidVertex) -> f32 {
        waves.sample(p.x, p.z).0 * flatness(n) * (1.0 - v.foam)
    }

    /// May a [`painted`](Self::painted) piece lose pixels at its border?
    /// `whole`: every vertex says 1 ([`LiquidVertex::cut`]).
    pub fn tears(&self, whole: bool) -> bool {
        // The reads take away half the sum at most, and 1 leaves half.
        self.painted && (!whole || self.tear[0] + self.tear[1] > 1.0)
    }

    /// The draw's gloss where the foam is `m.foam`: foam is matte.
    pub fn gloss(gloss: f32, m: &LiquidMix) -> f32 {
        gloss * (1.0 - m.foam)
    }
}

impl Default for Liquid {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How flat a surface of unit normal `n` lies: 1 facing up, 0 from 60° on.
pub fn flatness(n: Vec3) -> f32 {
    (n.y * 2.0 - 1.0).clamp(0.0, 1.0)
}

/// A liquid and what the draw's plain color becomes without it: what a
/// material and a baked scene's node carry ([`crate::SceneNode::liquid`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiquidSurface {
    pub liquid: Liquid,
    /// Multiplies the liquid's colors; its alpha makes it translucent.
    pub tint: Color,
    /// Given off besides the liquid's glow, times its colors (as the
    /// emissive of any draw is times its texture).
    pub emissive: Color,
}

/// Bytes of [`LiquidSurface::pack`].
pub const LIQUID_SURFACE_BYTES: usize = 8 + LIQUID_BYTES;

impl LiquidSurface {
    /// `liquid` in its own colors.
    pub const fn new(liquid: Liquid) -> LiquidSurface {
        LiquidSurface {
            liquid,
            tint: Color::WHITE,
            emissive: Color::BLACK,
        }
    }

    /// `base` as this liquid on `r`: the liquid where the target draws it,
    /// [`flat`](Self::flat) where it does not. The rest of `base` (pose,
    /// shading, gloss, shadow…) stays. For a model: an impostor reads no
    /// liquid, so draw one with [`flat`](Self::flat).
    pub fn over(&self, r: &mut dyn Renderer, base: &ModelParams) -> ModelParams {
        let id = r.liquid(&self.liquid);
        if id.is_none() {
            return self.flat(base);
        }
        ModelParams {
            tint: self.tint,
            emissive: self.emissive,
            layers: id,
            ..self.plain(base)
        }
    }

    /// `base` as the targets without liquids draw it: untextured, in the
    /// mean color, with what it gives off.
    pub fn flat(&self, base: &ModelParams) -> ModelParams {
        let (m, t, e) = (self.liquid.mean(), self.tint, self.emissive);
        let mul = |a: u8, b: u8| ((a as u16 * b as u16 + 127) / 255) as u8;
        let own = Color::rgba(mul(m.r, t.r), mul(m.g, t.g), mul(m.b, t.b), t.a);
        let g = self.liquid.emissive(t, e);
        ModelParams {
            tint: own,
            emissive: Color::rgb(mul(m.r, g.r), mul(m.g, g.g), mul(m.b, g.b)),
            ..self.plain(base)
        }
    }

    /// `base` without what a liquid replaces.
    fn plain(&self, base: &ModelParams) -> ModelParams {
        ModelParams {
            texture: None,
            detail: None,
            water: None,
            layers: LayersId::NONE,
            uv_scroll: crate::surface::UvScroll::NONE,
            ..*base
        }
    }

    /// The tint, the emissive and the liquid, as bytes.
    pub const fn pack(&self) -> [u8; LIQUID_SURFACE_BYTES] {
        let mut b = [0; LIQUID_SURFACE_BYTES];
        let (t, e, l) = (self.tint, self.emissive, self.liquid.pack());
        let head = [t.r, t.g, t.b, t.a, e.r, e.g, e.b, 0];
        let mut i = 0;
        while i < LIQUID_SURFACE_BYTES {
            b[i] = if i < 8 { head[i] } else { l[i - 8] };
            i += 1;
        }
        b
    }

    /// What [`pack`](Self::pack) wrote.
    pub fn unpack(b: &[u8; LIQUID_SURFACE_BYTES]) -> LiquidSurface {
        let mut l = [0; LIQUID_BYTES];
        l.copy_from_slice(&b[8..]);
        LiquidSurface {
            tint: Color::rgba(b[0], b[1], b[2], b[3]),
            emissive: Color::rgb(b[4], b[5], b[6]),
            liquid: Liquid::unpack(&l),
        }
    }
}
