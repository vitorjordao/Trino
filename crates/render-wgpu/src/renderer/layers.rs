//! The surface layers' parameters on the GPU (Bongo-Kart #82, ADR 0047):
//! what `layers.wgsl` reads from group 1, binding 9. One small uniform
//! buffer per 3D texture bind group (the bind groups are cached by
//! `batch::TexKey`, which carries the slot of the layers), so a frame
//! uploads nothing for them.

use trino_core::SpriteId;
use trino_core::layers::{LayersId, MAX_LAYERS, SurfaceLayers};
use trino_core::{Color, Liquid, RampBias};

/// `LayerParams` in `layers.wgsl`: `head` and the slots' `a` and `b` rows.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LayerUniform {
    /// No layers (0), weighed by the control (1) or by the control times the
    /// vertex colors (2), the control's UV scale, the relief's span
    /// in world units, untile (1) or not (0).
    head: [f32; 4],
    /// Per slot: UV scale, the turn's cosine and sine, the blend's code
    /// (0 = empty).
    a: [[f32; 4]; MAX_LAYERS],
    /// Per slot: the height blend's sharpness, then what the slot adds to
    /// its coordinates ([`scrolled`](Self::scrolled)).
    b: [[f32; 4]; MAX_LAYERS],
    /// The same for the control (x, y) and the untiled base sample (z, w).
    shift: [f32; 4],
    /// A stylized liquid's rows ([`liquid`](Self::liquid)); 0 without one.
    liquid: [[f32; 4]; LIQUID_ROWS],
}

/// Rows of a liquid in the uniform.
const LIQUID_ROWS: usize = 27;

/// `layered`'s turn of the untiled base sample (cosine, sine), as
/// `layers.wgsl` writes it.
const UNTILE_COS_SIN: [f32; 2] = [-0.6895405, 0.7242471];

impl LayerUniform {
    /// Bytes of the uniform (the bind group layout's minimum size).
    pub(super) const SIZE: u64 = core::mem::size_of::<LayerUniform>() as u64;

    /// No layers: the shader returns the base texel.
    pub(super) const NONE: LayerUniform = LayerUniform {
        head: [0.0; 4],
        a: [[0.0; 4]; MAX_LAYERS],
        b: [[0.0; 4]; MAX_LAYERS],
        shift: [0.0; 4],
        liquid: [[0.0; 4]; LIQUID_ROWS],
    };

    /// The uniform of `l` at `time` seconds, as `liquid_color` in
    /// `layers.wgsl` reads it. `linear`: its tones meet in linear light
    /// ([`Liquid::color`]).
    pub(super) fn liquid(l: &Liquid, time: f32, linear: bool) -> LayerUniform {
        let c = l.clock(time);
        let rgb = |c: Color| {
            if linear {
                let v = trino_core::lit::linear(c);
                [v.x, v.y, v.z, 0.0]
            } else {
                [c.r as f32, c.g as f32, c.b as f32, 0.0].map(|v| v / 255.0)
            }
        };
        let read = |i: usize| {
            let r = &l.reads[i];
            [r.scale.x, r.scale.y, r.flow.x, r.flow.y]
        };
        let base = |i: usize, w: f32| [c.base[i].x, c.base[i].y, l.reads[i].swirl, w];
        let (s, f, w) = (&l.streaks, &l.foam, &l.swirl);
        let waves = l.swell(time);
        LayerUniform {
            head: [
                3.0,
                l.plane.code() as f32,
                0.0,
                (l.painted as u8 | (linear as u8) << 1) as f32,
            ],
            liquid: [
                read(0),
                read(1),
                read(2),
                read(3),
                base(0, l.repeat),
                base(1, c.ran),
                base(2, l.relief),
                base(3, 0.0),
                [w.amount, w.churn, w.waves.x, w.waves.y],
                [c.swirl.x, c.swirl.y, l.body[0], l.body[1]],
                [l.veins, l.churn, l.cuts[0].at, l.cuts[0].width],
                [l.cuts[1].at, l.cuts[1].width, s.amount, f.lines],
                [s.cut.at, s.cut.width, s.gate.at, s.gate.width],
                [f.line_veins, f.line_cut.at, f.line_cut.width, f.edge],
                [
                    f.line_gate.at,
                    f.line_gate.width,
                    f.edge_cut.at,
                    f.edge_cut.width,
                ],
                [f.edge_ragged[0], f.edge_ragged[1], f.rim, f.rim_width],
                [f.rim_band[0], f.rim_band[1], f.rim_wobble, f.churn],
                [
                    f.churn_cut.at,
                    f.churn_cut.width,
                    f.churn_veins[0],
                    f.churn_veins[1],
                ],
                [f.churn_self, l.tear[0], l.tear[1], 0.0],
                rgb(l.deep),
                rgb(l.mid),
                rgb(l.light),
                rgb(s.color),
                rgb(f.color),
                [
                    waves.dir[0].x,
                    waves.dir[0].y,
                    waves.dir[1].x,
                    waves.dir[1].y,
                ],
                [waves.k[0], waves.k[1], waves.phase[0], waves.phase[1]],
                [waves.amp[0], waves.amp[1], 0.0, 0.0],
            ],
            ..LayerUniform::NONE
        }
    }

    /// The uniform of a toon surface (issue #400, ADR 0115): `head` stays zero
    /// so `layers.wgsl` leaves the base texture and normal untouched; `b[0]`
    /// carries ramp `(at, soft, vertex_bias, 0)`, `a[0]` / `a[1]` the encoded /
    /// linear shadow tint, `a[2]` the base-tier fog color (`w = 1` when fog is
    /// on); `b[1]` carries outline `(px, min_px, max_px, vertex_width)`,
    /// `b[2]` / `liquid[0]` the encoded / linear outline color, and `liquid[1]`
    /// the linear fog color (`w = 1` when fog is on).
    pub(super) fn toon(surface: &trino_core::ToonSurface, fog: Option<Color>) -> LayerUniform {
        let srgb = |c: Color| [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0];
        let mut u = LayerUniform::NONE;
        if let Some(ramp) = surface.ramp {
            let enc = srgb(ramp.shade);
            let lin = trino_core::lit::linear(ramp.shade);
            u.a[0] = [enc[0], enc[1], enc[2], 0.0];
            u.a[1] = [lin.x, lin.y, lin.z, 0.0];
            u.b[0] = [
                ramp.at.clamp(0.0, 1.0),
                ramp.soft.max(0.0),
                (ramp.bias == RampBias::Vertex) as u32 as f32,
                0.0,
            ];
        }
        if let Some(outline) = surface.outline {
            let enc = srgb(outline.color);
            let lin = trino_core::lit::linear(outline.color);
            u.b[1] = [
                outline.px.max(0.0),
                outline.min_px.max(0.0),
                outline.max_px.max(outline.min_px.max(0.0)),
                (outline.width == trino_core::OutlineWidth::Vertex) as u32 as f32,
            ];
            u.b[2] = [enc[0], enc[1], enc[2], 0.0];
            u.liquid[0] = [lin.x, lin.y, lin.z, 0.0];
        }
        if let Some(c) = fog {
            let f = srgb(c);
            let fl = trino_core::lit::linear(c);
            u.a[2] = [f[0], f[1], f[2], 1.0];
            u.liquid[1] = [fl.x, fl.y, fl.z, 1.0];
        }
        u
    }

    /// The uniform of `layers`; a slot whose sprite isn't `loaded` is
    /// empty (its white view would read as a layer of white).
    pub(super) fn of(layers: &SurfaceLayers, loaded: impl Fn(SpriteId) -> bool) -> LayerUniform {
        let mut u = LayerUniform {
            head: [
                if layers.vertex_weights { 2.0 } else { 1.0 },
                layers.mask_scale(),
                layers.relief(),
                // (No control: its white view would untile everywhere.)
                if layers.untile && layers.has_mask() {
                    1.0
                } else {
                    0.0
                },
            ],
            ..LayerUniform::NONE
        };
        for (i, slot) in layers.layers.iter().enumerate() {
            if let Some(l) = slot.filter(|l| loaded(l.sprite)) {
                let (c, s) = l.rotation();
                u.a[i] = [l.scale(), c, s, l.blend.code() as f32];
                u.b[i] = [l.blend.sharpness(), 0.0, 0.0, 0.0];
            }
        }
        if let Some(l) = layers.fourth.filter(|l| loaded(l.sprite)) {
            let (c, s) = l.rotation();
            u.liquid[2] = [l.scale(), c, s, l.blend.code() as f32];
            u.liquid[3] = [l.blend.sharpness(), 0.0, 0.0, 0.0];
        }
        u
    }

    /// The uniform of a draw whose texture has scrolled by `repeats` whole
    /// repeats more than its coordinates say (`UvScroll::repeats`: the
    /// coordinates carry the fraction alone, to keep their precision). A
    /// whole repeat of the base is no whole repeat of a texture at another
    /// scale or turned, so each one gets what that is in its own
    /// coordinates, whole repeats of its own dropped: it goes on where it
    /// was when the base's fraction starts again.
    pub(super) fn scrolled(mut self, repeats: [i64; 2]) -> LayerUniform {
        // In f64, by the very factors the shader multiplies by: good to a
        // millionth of a repeat after days at the fastest scroll.
        let shift = |scale, cos, sin| slot_shift(repeats, scale, cos, sin);
        for (a, b) in self.a.iter().zip(&mut self.b) {
            [b[1], b[2]] = shift(a[0], a[1], a[2]);
        }
        let fourth = self.liquid[2];
        let moved = shift(fourth[0], fourth[1], fourth[2]);
        [self.liquid[3][1], self.liquid[3][2]] = moved;
        let [c, s] = UNTILE_COS_SIN;
        let (mask, base) = (
            shift(self.head[1], 1.0, 0.0),
            shift(trino_core::layers::UNTILE_SCALE, c, s),
        );
        self.shift = [mask[0], mask[1], base[0], base[1]];
        self
    }

    /// With the frame's waterline at height `line` (the surface shader reads
    /// it from a liquid's rows, which layers leave empty).
    pub(super) fn tide(mut self, line: Option<f32>) -> LayerUniform {
        if let Some(y) = line {
            self.liquid[0] = [y, 1.0, 0.0, 0.0];
        }
        self
    }

    /// A uniform buffer holding it.
    pub(super) fn buffer(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Buffer {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-layers"),
            size: Self::SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytemuck::bytes_of(self));
        buf
    }
}

/// What the dropped whole `repeats` of a scrolling draw add to the UVs of a
/// picture at `scale`, turned by `cos` and `sin`.
pub(super) fn slot_shift(repeats: [i64; 2], scale: f32, cos: f32, sin: f32) -> [f32; 2] {
    let [u, v] = repeats.map(|n| n as f64 * scale as f64);
    let (c, s) = (cos as f64, sin as f64);
    [c * u - s * v, s * u + c * v].map(|x| (x - x.floor()) as f32)
}

/// The whole repeats scrolling draws with layers have moved by this frame
/// ([`LayerUniform::scrolled`]): a `batch::TexKey` holds a slot (index + 1)
/// here. A slot no draw of this frame took serves the next that needs one,
/// so the table is as long as the most kinds of them in one frame.
#[derive(Default)]
pub(super) struct LayerPhases(Vec<Phase>);

struct Phase {
    layers: u16,
    repeats: [i64; 2],
    /// The waterline of a draw of layers that wet, in bits.
    line: Option<u32>,
    used: bool,
}

impl LayerPhases {
    pub(super) fn begin_frame(&mut self) {
        for p in &mut self.0 {
            p.used = false;
        }
    }

    /// The slot of a draw of the layers `params` name at `time` (0: its
    /// layers need no shift).
    pub(super) fn slot(&mut self, params: &trino_core::ModelParams, time: f32) -> u16 {
        if params.layers.is_none() || params.uv_scroll.is_none() || params.water.is_some() {
            return 0;
        }
        let (layers, repeats) = (params.layers.0, params.uv_scroll.repeats(time));
        if repeats == [0, 0] {
            return 0;
        }
        self.take(layers, repeats)
    }

    /// [`slot`](Self::slot) of a draw of layers that wet, the water at
    /// height `line`.
    pub(super) fn tide(&mut self, params: &trino_core::ModelParams, time: f32, line: f32) -> u16 {
        let repeats = if params.uv_scroll.is_none() {
            [0, 0]
        } else {
            params.uv_scroll.repeats(time)
        };
        self.take_at(params.layers.0, repeats, Some(line.to_bits()))
    }

    /// The waterline of a slot.
    pub(super) fn line(&self, slot: u16) -> Option<f32> {
        let phase = (slot as usize).checked_sub(1).and_then(|i| self.0.get(i));
        phase.and_then(|p| p.line).map(f32::from_bits)
    }

    /// The slot of a draw of `liquid` at `time`, its tones meeting in
    /// `linear` light or not: [`liquid_state`](Self::liquid_state) reads
    /// them back.
    pub(super) fn liquid(&mut self, liquid: LayersId, time: f32, linear: bool) -> u16 {
        self.take(liquid.0, [time.to_bits() as i64, linear as i64])
    }

    /// The time and the light of a liquid's slot.
    pub(super) fn liquid_state(state: [i64; 2]) -> (f32, bool) {
        (f32::from_bits(state[0] as u32), state[1] != 0)
    }

    /// The slot of a base-tier toon draw's fog color (0 when fog is off, so
    /// unfogged draws share a single cached bind group).
    pub(super) fn toon(&mut self, id: LayersId, fog: Option<Color>) -> u16 {
        let Some(c) = fog else {
            return 0;
        };
        let rgb = c.r as i64 | (c.g as i64) << 8 | (c.b as i64) << 16;
        self.take(id.0, [1, rgb])
    }

    /// The fog color of a toon phase slot.
    pub(super) fn toon_fog(state: [i64; 2]) -> Option<Color> {
        (state[0] != 0).then(|| {
            Color::rgb(
                (state[1] & 0xFF) as u8,
                ((state[1] >> 8) & 0xFF) as u8,
                ((state[1] >> 16) & 0xFF) as u8,
            )
        })
    }

    fn take(&mut self, layers: u16, repeats: [i64; 2]) -> u16 {
        self.take_at(layers, repeats, None)
    }

    fn take_at(&mut self, layers: u16, repeats: [i64; 2], line: Option<u32>) -> u16 {
        // The one that has it, else a free one of the same layers (its bind
        // groups are theirs), else a new one.
        let same = |p: &Phase| p.layers == layers && p.repeats == repeats && p.line == line;
        let at = match self.0.iter().position(same) {
            Some(i) => i,
            None => {
                let free = |p: &Phase| p.layers == layers && !p.used;
                self.0.iter().position(free).unwrap_or(self.0.len())
            }
        };
        if at >= u16::MAX as usize {
            return 0;
        }
        let phase = Phase {
            layers,
            repeats,
            line,
            used: true,
        };
        match self.0.get_mut(at) {
            Some(p) => *p = phase,
            None => self.0.push(phase),
        }
        at as u16 + 1
    }

    /// The repeats slot `slot` stands for.
    pub(super) fn repeats(&self, slot: u16) -> [i64; 2] {
        (slot as usize)
            .checked_sub(1)
            .and_then(|i| self.0.get(i))
            .map_or([0, 0], |p| p.repeats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::layers::{LayerBlend, SurfaceLayer};

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        // head + three `a` rows + three `b` rows + the shifts + a liquid's
        // rows, 16 bytes each (WGSL's uniform arrays of vec4 have a 16-byte
        // stride).
        assert_eq!(LayerUniform::SIZE, 35 * 16);
        let l = SurfaceLayers::new(SpriteId(1), 8.0)
            .with(
                1,
                SurfaceLayer::new(SpriteId(2), 3.0, LayerBlend::Height { sharpness: 255 })
                    .turned(0.25),
            )
            .with(2, SurfaceLayer::new(SpriteId(3), 0.5, LayerBlend::Multiply))
            .with_relief(20)
            .untiled();
        let u = LayerUniform::of(&l, |s| s.0 != 3);
        assert_eq!(u.head, [1.0, 0.125, 0.02, 1.0]);
        assert_eq!(u.a[0], [0.0; 4], "an empty slot");
        assert_eq!(u.a[1][0], 3.0);
        assert!(u.a[1][1].abs() < 1e-3 && (u.a[1][2] - 1.0).abs() < 1e-3);
        assert_eq!(u.a[1][3], 1.0);
        assert_eq!(u.b[1][0], 1.0);
        assert_eq!(
            u.a[2], [0.0; 4],
            "a slot whose sprite isn't loaded is empty"
        );
        assert_eq!(LayerUniform::NONE.head[0], 0.0);
        // Weighed by the vertices too; without a control nothing untiles.
        let on = LayerUniform::of(&l.vertex_weighted(), |_| true);
        assert_eq!(on.head, [2.0, 0.125, 0.02, 1.0]);
        let painted = LayerUniform::of(&SurfaceLayers::painted().untiled(), |_| true);
        assert_eq!(painted.head, [2.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn every_layer_goes_on_where_the_base_starts_again() {
        let l = SurfaceLayers::new(SpriteId(1), 4.0)
            .with(0, SurfaceLayer::new(SpriteId(2), 2.5, LayerBlend::Overlay))
            .with(
                1,
                SurfaceLayer::new(SpriteId(3), 1.7, LayerBlend::Multiply).turned(0.13),
            )
            .untiled();
        let u = LayerUniform::of(&l, |_| true);
        assert_eq!(u.scrolled([0, 0]), u, "nothing scrolled, nothing added");
        // The shader's untiled sample is the core's.
        let uv = trino_core::Vec2::new(0.3, 0.8);
        let want = SurfaceLayers::untile_uv(uv);
        let ([c, s], k) = (UNTILE_COS_SIN, trino_core::layers::UNTILE_SCALE);
        let got = [
            k * (c * uv.x - s * uv.y) + 0.5,
            k * (s * uv.x + c * uv.y) + 0.25,
        ];
        assert!((got[0] - want.x).abs() < 1e-3 && (got[1] - want.y).abs() < 1e-3);
        // Near a repeat's end and just past it, after a while and after
        // days of the fastest scroll: the same place in every texture.
        for n in [1i64, 7, 1_000, 40_000_000] {
            let at = |repeats: i64, uv: f32| {
                let u = u.scrolled([repeats, -repeats]);
                let turn = |scale: f32, c: f32, s: f32, add: [f32; 2]| {
                    let (x, y) = (uv * scale, (0.25 - uv) * scale);
                    [c * x - s * y + add[0], s * x + c * y + add[1]]
                };
                [
                    turn(u.a[0][0], u.a[0][1], u.a[0][2], [u.b[0][1], u.b[0][2]]),
                    turn(u.a[1][0], u.a[1][1], u.a[1][2], [u.b[1][1], u.b[1][2]]),
                    turn(u.head[1], 1.0, 0.0, [u.shift[0], u.shift[1]]),
                    turn(k, c, s, [u.shift[2], u.shift[3]]),
                ]
            };
            for (i, (a, b)) in at(n - 1, 1.0).iter().zip(at(n, 0.0)).enumerate() {
                for (a, b) in a.iter().zip(b) {
                    let d = a - b - (a - b).round();
                    assert!(d.abs() < 2e-5, "texture {i} jumps {d} at repeat {n}");
                }
            }
        }
    }

    #[test]
    fn a_slot_is_one_frames_and_serves_the_next() {
        let draw = |rate: f32| trino_core::ModelParams {
            layers: trino_core::LayersId(3),
            uv_scroll: trino_core::UvScroll::new(rate, 0.0),
            ..trino_core::ModelParams::DEFAULT
        };
        let mut p = LayerPhases::default();
        assert_eq!(p.slot(&trino_core::ModelParams::DEFAULT, 9.0), 0);
        assert_eq!(p.slot(&draw(1.0), 0.5), 0, "not a whole repeat yet");
        assert_eq!((p.slot(&draw(1.0), 9.5), p.slot(&draw(2.0), 9.5)), (1, 2));
        assert_eq!(p.slot(&draw(1.0), 9.75), 1, "the same repeat");
        assert_eq!(p.slot(&draw(1.0), 20.0), 3, "another clock, same frame");
        assert_eq!((p.repeats(1), p.repeats(3)), ([9, 0], [20, 0]));
        for f in 0..100 {
            p.begin_frame();
            assert!(p.slot(&draw(1.0), 30.0 + f as f32) <= 3);
        }
        assert_eq!(p.repeats(0), [0, 0]);
    }
}
