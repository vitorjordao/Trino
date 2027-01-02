//! Stylized liquids (issue #259, ADR 0073): the CPU reference against numbers
//! worked out by hand, the packed form, and the plain draw of the targets
//! without liquids.

use trino_core::layers::Texel;
use trino_core::liquid::{LIQUID_BYTES, LIQUID_READS, LiquidClock, LiquidMix, LiquidVertex};
use trino_core::scene::{SceneNode, node_liquid, node_surfaces};
use trino_core::{
    Blend, Color, Cut, LayersId, Liquid, LiquidPlane, LiquidRead, LiquidSurface, LiquidSwirl,
    LiquidWave, ModelParams, SpriteId, SubmeshSurface, Vec2, Vec3,
};

const EPS: f32 = 1e-5;

#[track_caller]
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < EPS, "{a} is not {b}");
}

#[track_caller]
fn near2(a: Vec2, b: [f32; 2]) {
    assert!(
        (a.x - b[0]).abs() < EPS && (a.y - b[1]).abs() < EPS,
        "{a:?} is not {b:?}"
    );
}

/// Reads that say nothing but what a test sets: no swirl, no offsets.
fn still() -> Liquid {
    Liquid {
        repeat: 0.5,
        speed: 2.0,
        reads: [
            LiquidRead::DEFAULT,
            LiquidRead {
                scale: Vec2::new(2.0, 3.0),
                flow: Vec2::new(0.0, -0.5),
                offset: Vec2::new(0.25, 0.5),
                swirl: 0.0,
            },
            LiquidRead::DEFAULT,
            LiquidRead::DEFAULT,
        ],
        swirl: LiquidSwirl {
            amount: 0.0,
            churn: 0.0,
            waves: Vec2::new(1.0, 1.0),
            rate: Vec2::new(0.25, 0.5),
        },
        ..Liquid::DEFAULT
    }
}

fn texels(t: [[f32; 3]; LIQUID_READS]) -> [Texel; LIQUID_READS] {
    t.map(|[r, g, b]| Texel::new(r, g, b, 1.0))
}

#[test]
fn a_draw_carries_nothing_new() {
    // `EntityStore`s and the consoles' batches hold a `ModelParams` per draw,
    // and its padding is used up: a liquid shares the layers' two bytes.
    assert_eq!(core::mem::size_of::<ModelParams>(), 144);
    assert_eq!(core::mem::size_of::<LayersId>(), 2);
}

#[test]
fn a_liquids_id_is_no_layers_id() {
    assert_eq!(LayersId::NONE.liquid(), None);
    assert_eq!(LayersId(1).liquid(), None);
    assert_eq!(LayersId(LayersId::MAX as u16).liquid(), None);
    for i in [0, 1, 700, LayersId::MAX - 1] {
        let id = LayersId::of_liquid(i);
        assert!(!id.is_none());
        assert_eq!(id.liquid(), Some(i));
    }
    // A full table names no more: the draw is a plain one.
    assert!(LayersId::of_liquid(LayersId::MAX).is_none());
    assert!(LayersId::of_liquid(usize::MAX).is_none());
}

#[test]
fn a_cut_eases_between_its_ends_and_can_be_hard() {
    let c = Cut::new(0.4, 0.2);
    assert_eq!(c.eval(0.4), 0.0);
    // t = 1/4: 3/16 - 2/64 = 0.15625.
    near(c.eval(0.45), 0.15625);
    near(c.eval(0.5), 0.5);
    assert_eq!(c.eval(0.7), 1.0);
    let hard = Cut::new(0.4, 0.0);
    assert_eq!((hard.eval(0.399), hard.eval(0.4)), (0.0, 1.0));
}

#[test]
fn each_read_runs_its_own_way() {
    let l = still();
    // At the start: position x repeat (0.5) x scale, plus the offset.
    let at = Vec2::new(4.0, 2.0);
    let c = l.coords(&l.clock(0.0), at, &LiquidVertex::PLAIN);
    near2(c[0], [2.0, 1.0]);
    near2(c[1], [2.0 * 2.0 + 0.25, 1.0 * 3.0 + 0.5]);
    // 0.3 s at speed 2 and repeat 0.5: 0.3 repeats. Read 0 runs toward +u,
    // so its coordinate falls by 0.3 (a whole repeat added); read 1 runs
    // toward -v at half of it, so its v grows by 0.15.
    let c = l.coords(&l.clock(0.3), at, &LiquidVertex::PLAIN);
    near2(c[0], [2.0 - 0.3 + 1.0, 1.0]);
    near2(c[1], [4.25, 3.5 + 0.15]);
}

#[test]
fn a_vertex_speed_takes_its_share_of_all_that_ran() {
    let l = still();
    let v = |speed: f32| LiquidVertex {
        speed,
        ..LiquidVertex::PLAIN
    };
    // 2.3 s: 2.3 repeats at speed 1, 1.15 at a half, none at 0. Whole repeats
    // apart, the mask can't tell.
    let c = l.clock(2.3);
    near(c.ran, 2.3);
    let frac = |x: f32| x - x.floor();
    let u = |s: f32| frac(l.coords(&c, Vec2::new(0.0, 0.0), &v(s))[0].x);
    near(u(1.0), frac(-2.3));
    near(u(0.5), frac(-1.15));
    near(u(1.5), frac(-3.45));
    let stopped = u(0.0);
    assert!(stopped.min(1.0 - stopped) < EPS, "{stopped}");
}

#[test]
fn the_clock_does_not_drift_after_hours() {
    let l = still();
    // 16384 s is 16384 repeats: exactly where it started, and a quarter
    // second later a quarter repeat on.
    let c = l.clock(16384.0);
    near2(c.base[0], [0.0, 0.0]);
    near2(l.clock(16384.25).base[0], [0.75, 0.0]);
    near2(l.clock(16384.25).base[1], [0.25, 0.5 + 0.125]);
    near2(c.swirl, [0.0, 0.0]);
    // Backward too (a rewound clock).
    near2(l.clock(-0.25).base[0], [0.25, 0.0]);
}

#[test]
fn a_time_that_f32_cannot_multiply_stays_exact() {
    // Ten hours and 0.3 s, which an f32 holds as 36000.30078125; 0.1 and 0.12
    // are 0.1 + 1.4901e-9 and 0.12 - 2.6822e-9. The products are
    // 3600.0301318 and 4320.0359972. In f32, whose steps are 0.00024 and
    // 0.00049 there, both miss by more than 0.0001.
    let mut l = still();
    (l.repeat, l.speed) = (1.0, 0.1);
    l.swirl.rate = Vec2::new(0.12, 0.1);
    let c = l.clock(36_000.3);
    near2(c.base[0], [1.0 - 0.030_131_8, 0.0]);
    near2(c.base[1], [0.25, 0.5 + 0.015_065_9]);
    near2(c.swirl, [0.035_997_2, 0.030_131_8]);
}

#[test]
fn a_reads_picture_moves_at_its_flow_over_its_scale() {
    // What stands at u = 1 at the start is found again at u = 1 + d.
    let mut l = still();
    (l.repeat, l.speed) = (1.0, 0.1);
    let zero = Vec2::new(0.0, 0.0);
    for (scale, flow) in [(1.0, 1.0), (2.0, 2.0), (2.0, 1.0), (0.5, 1.0)] {
        l.reads[0].scale = Vec2::new(scale, 1.0);
        l.reads[0].flow = Vec2::new(flow, 0.0);
        let u = |t: f32, u: f32| {
            l.coords(&l.clock(t), zero + Vec2::new(u, 0.0), &LiquidVertex::PLAIN)[0].x
        };
        let d = 0.1 * 3.0 * flow / scale;
        let apart = u(3.0, 1.0 + d) - u(0.0, 1.0);
        near(apart, apart.round());
    }
}

#[test]
fn a_speed_that_changes_along_the_current_stretches_the_picture_without_end() {
    // Half a unit a second that grows by a quarter over 10 units: 1 - 0.0125 t
    // of its scale, from the zero of the clock. (ADR 0073 §3's numbers.)
    let mut l = still();
    (l.repeat, l.speed) = (1.0, 0.5);
    let scale = |t: f32| {
        let u = |at: f32, speed: f32| {
            let v = LiquidVertex {
                speed,
                ..LiquidVertex::PLAIN
            };
            l.coords(&l.clock(t), Vec2::new(at, 0.0), &v)[0].x
        };
        (u(10.0, 1.25) - u(0.0, 1.0)) / 10.0
    };
    for (t, want) in [(0.0, 1.0), (60.0, 0.25), (80.0, 0.0), (600.0, -6.5)] {
        assert!((scale(t) - want).abs() < 1e-4, "{t} s: {}", scale(t));
    }
}

#[test]
fn each_axis_sways_in_its_own_waves() {
    let mut l = still();
    l.swirl.amount = 0.1;
    l.swirl.waves = Vec2::new(0.5, 2.0);
    l.reads[0].swirl = 1.0;
    // (0.125, 0.5) repeats. Along u: half a wave per repeat over v, a quarter
    // turn, sine 1. Along v: two over u, a quarter turn, cosine 0.
    let c = l.coords(&l.clock(0.0), Vec2::new(0.25, 1.0), &LiquidVertex::PLAIN);
    near2(c[0], [0.125 + 0.1, 0.5]);
}

#[test]
fn the_swirl_sways_each_read_by_its_share_and_more_in_turbulence() {
    let mut l = still();
    l.swirl.amount = 0.1;
    l.swirl.churn = 0.2;
    l.reads[0].swirl = 1.0;
    l.reads[1].swirl = -0.5;
    // At v = 0.5 (in units of the plane) the mask's v is 0.25 repeats: a
    // quarter turn, sine 1; u = 0: cosine 1.
    let at = Vec2::new(0.0, 0.5);
    let calm = l.coords(&l.clock(0.0), at, &LiquidVertex::PLAIN);
    near2(calm[0], [0.1, 0.25 + 0.1]);
    near2(calm[1], [0.25 - 0.05, 0.75 + 0.5 - 0.05]);
    near2(calm[2], [0.0, 0.25]);
    let boiling = LiquidVertex {
        churn: 0.5,
        ..LiquidVertex::PLAIN
    };
    near2(l.coords(&l.clock(0.0), at, &boiling)[0], [0.2, 0.25 + 0.2]);
    // One second on, u's sway is a quarter turn further (sine 0) and v's
    // half a turn (cosine -1); read 0 ran one repeat.
    let c = l.coords(&l.clock(1.0), at, &LiquidVertex::PLAIN);
    near2(c[0], [0.0, 0.25 - 0.1]);
}

#[test]
fn a_plane_takes_two_axes() {
    let (uv, w) = (Vec2::new(0.1, 0.2), Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(LiquidPlane::Uv.at(uv, w), uv);
    assert_eq!(LiquidPlane::Ground.at(uv, w), Vec2::new(1.0, 3.0));
    assert_eq!(LiquidPlane::WallXy.at(uv, w), Vec2::new(1.0, 2.0));
    assert_eq!(LiquidPlane::WallZy.at(uv, w), Vec2::new(3.0, 2.0));
    for (i, p) in LiquidPlane::ALL.iter().enumerate() {
        assert_eq!(p.code() as usize, i);
    }
}

/// Weights and cuts that are easy to do by hand.
fn flat_tones() -> Liquid {
    let mut l = still();
    l.body = [0.75, 0.25];
    l.veins = 0.5;
    l.churn = 0.2;
    l.cuts = [Cut::new(0.4, 0.2), Cut::new(0.6, 0.2)];
    l.streaks.amount = 0.0;
    l.foam.lines = 0.0;
    l.foam.edge = 0.0;
    l.foam.rim = 0.0;
    l.foam.churn = 0.0;
    l.tear = [0.0, 0.0];
    l.relief = 0.5;
    l
}

#[test]
fn bodies_add_veins_multiply_and_the_sum_is_cut() {
    let l = flat_tones();
    // body = 0.4 x 0.75 + 0.8 x 0.25 = 0.5; veins 0.4 x 0.5 = 0.2, times 0.5
    // = 0.1: tone 0.6, all of the middle tone and none of the light one.
    let t = texels([[0.4, 0.4, 0.0], [0.5, 0.8, 0.0], [1.0; 3], [1.0; 3]]);
    let m = l.mix(&t, &LiquidVertex::PLAIN);
    near(m.mid, 1.0);
    near(m.light, 0.0);
    assert_eq!((m.streak, m.foam, m.keep), (0.0, 0.0, 1.0));
    near2(m.tilt, [-0.05, 0.15]);
    // Half turbulent: 0.7, half way into the light tone.
    let v = LiquidVertex {
        churn: 0.5,
        ..LiquidVertex::PLAIN
    };
    near(l.mix(&t, &v).light, 0.5);
    // Without the veins 0.5: half way into the middle one.
    let l = Liquid { veins: 0.0, ..l };
    near(l.mix(&t, &LiquidVertex::PLAIN).mid, 0.5);
}

#[test]
fn streaks_show_only_through_their_gate() {
    let mut l = flat_tones();
    l.streaks.amount = 0.8;
    l.streaks.cut = Cut::new(0.5, 0.2);
    l.streaks.gate = Cut::new(0.2, 0.2);
    let mix = |b2: f32, g3: f32| {
        // The other channels of reads 2 and 3 are not the ones read.
        let t = texels([[0.0; 3], [0.0; 3], [1.0, 1.0, b2], [1.0, g3, 1.0]]);
        l.mix(&t, &LiquidVertex::PLAIN).streak
    };
    near(mix(0.9, 0.9), 0.8);
    near(mix(0.6, 0.9), 0.4);
    near(mix(0.6, 0.3), 0.2);
    near(mix(0.9, 0.1), 0.0);
    near(mix(0.4, 0.9), 0.0);
}

#[test]
fn foam_is_the_strongest_of_its_four_sources() {
    let mut l = flat_tones();
    l.painted = true;
    let f = &mut l.foam;
    f.line_veins = 0.5;
    f.line_cut = Cut::new(0.4, 0.2);
    f.line_gate = Cut::new(0.3, 0.1);
    f.edge_cut = Cut::new(0.7, 0.2);
    f.edge_ragged = [0.5, 1.0];
    f.rim_band = [0.3, 0.5];
    f.rim_width = 0.1;
    f.rim_wobble = 1.0;
    f.churn_cut = Cut::new(0.5, 0.2);
    f.churn_veins = [0.5, 0.25];
    f.churn_self = 0.5;
    let base = l;
    // v0 = 0.6, v1 = 0.4, b0 = b1 = 0.5 (body 0.5).
    let t = texels([[0.6, 0.5, 0.5], [0.4, 0.5, 0.0], [0.0; 3], [0.0; 3]]);
    let foam = |l: &Liquid, v: LiquidVertex| l.mix(&t, &v).foam;
    let at = |foam: f32, churn: f32| LiquidVertex {
        foam,
        churn,
        ..LiquidVertex::PLAIN
    };
    // Lines: (0.6 + 0.4) x 0.5 = 0.5, half way; the gate is open: 0.5 x 0.6.
    let mut l = base;
    l.foam.lines = 0.6;
    near(foam(&l, at(0.0, 0.0)), 0.3);
    // The edge: 0.4 x (1 + 0.3 + 0.5) = 0.72: t = 0.1, 0.028.
    let mut l = base;
    l.foam.edge = 1.0;
    near(foam(&l, at(0.4, 0.0)), 0.028);
    near(foam(&l, at(0.6, 0.0)), 1.0);
    // The rim: past 0.3 + 0.1, before 0.5; gone at 0.6.
    let mut l = base;
    l.foam.rim = 0.7;
    near(foam(&l, at(0.45, 0.0)), 0.7);
    near(foam(&l, at(0.35, 0.0)), 0.35);
    near(foam(&l, at(0.55, 0.0)), 0.35);
    near(foam(&l, at(0.7, 0.0)), 0.0);
    // Two bodies that differ, 0.2 and 0.8 (0.35 together). The edge is torn
    // by read 1's: 0.4 x (1 + 0.3 + 0.8) = 0.84, t = 0.7, 0.784. The body
    // draws the rim back by 0.15: half way in at 0.5, not yet at 0.3.
    let two = texels([[0.6, 0.2, 0.5], [0.4, 0.8, 0.0], [0.0; 3], [0.0; 3]]);
    let mut edge = base;
    edge.foam.edge = 1.0;
    near(edge.mix(&two, &at(0.4, 0.0)).foam, 0.784);
    near(l.mix(&two, &at(0.5, 0.0)).foam, 0.35);
    near(l.mix(&two, &at(0.3, 0.0)).foam, 0.0);
    // Boiling: 0.3 + 0.1 + 0.4 x 0.5 = 0.6: half, times the 0.4.
    let mut l = base;
    l.foam.churn = 1.0;
    near(foam(&l, at(0.0, 0.4)), 0.2);
    // Together, the strongest: not their sum.
    let mut l = base;
    (l.foam.lines, l.foam.rim, l.foam.churn) = (0.6, 0.7, 1.0);
    near(foam(&l, at(0.45, 0.4)), 0.7);
    // An unpainted piece has the lines alone, whatever its vertices say.
    l.painted = false;
    near(foam(&l, at(0.45, 0.4)), 0.3);
}

#[test]
fn a_painted_border_is_torn_by_the_mask() {
    let l = Liquid {
        painted: true,
        tear: [0.4, 0.6],
        ..flat_tones()
    };
    let keep = |cut: f32, s0: f32, b: f32| {
        let t = texels([[0.0, b, s0], [0.0, b, 0.0], [0.0; 3], [0.0; 3]]);
        let v = LiquidVertex {
            cut,
            ..LiquidVertex::PLAIN
        };
        l.mix(&t, &v).keep
    };
    // An even mask cuts half way; 0.3 x 0.4 + 0.2 x 0.6 moves it by 0.24.
    near(keep(0.5, 0.5, 0.5), 0.0);
    near(keep(0.5, 0.8, 0.7), 0.24);
    near(keep(0.5, 0.2, 0.3), -0.24);
    // The body is the one the tones have, 0.9 x 0.75 + 0.1 x 0.25 = 0.7, and
    // the streaks read 0's.
    let t = texels([[0.0, 0.9, 0.8], [0.0, 0.1, 0.0], [0.0; 3], [0.0; 3]]);
    let half = LiquidVertex {
        cut: 0.5,
        ..LiquidVertex::PLAIN
    };
    near(l.mix(&t, &half).keep, 0.24);
    // A whole vertex stays whole under the worst texel.
    assert!(keep(1.0, 0.0, 0.0) >= -EPS);
    assert!(keep(0.0, 1.0, 1.0) <= EPS);
    // An unpainted piece has no border, whatever its vertices say.
    let v = LiquidVertex {
        cut: 0.0,
        ..LiquidVertex::PLAIN
    };
    let t = texels([[0.0; 3]; 4]);
    let unpainted = Liquid {
        painted: false,
        ..l
    };
    assert_eq!(unpainted.mix(&t, &v).keep, 1.0);
}

#[test]
fn the_vertex_color_has_fixed_meanings() {
    let v = LiquidVertex::of([0.2, 0.4, 128.0 / 255.0, 0.6]);
    assert_eq!((v.foam, v.churn, v.cut), (0.2, 0.4, 0.6));
    near(v.speed, 1.0);
}

#[test]
fn tones_cover_one_another_in_encoded_or_linear_light() {
    let l = Liquid {
        deep: Color::rgb(0, 0, 0),
        mid: Color::rgb(255, 0, 0),
        light: Color::rgb(0, 255, 0),
        streaks: trino_core::LiquidStreaks {
            color: Color::rgb(0, 0, 255),
            ..Liquid::DEFAULT.streaks
        },
        foam: trino_core::LiquidFoam {
            color: Color::rgb(255, 255, 255),
            ..Liquid::DEFAULT.foam
        },
        ..Liquid::DEFAULT
    };
    let m = LiquidMix {
        mid: 1.0,
        light: 0.5,
        streak: 0.5,
        foam: 0.2,
        keep: 1.0,
        tilt: Vec2::new(0.0, 0.0),
    };
    // Red; half green over it; half blue over that; a fifth white.
    let c = l.color(&m, false);
    near(c[0], 0.25 + 0.75 * 0.2);
    near(c[1], 0.25 + 0.75 * 0.2);
    near(c[2], 0.5 + 0.5 * 0.2);
    // Full channels are the same light in both spaces; a grey is not.
    assert_eq!(l.color(&m, true), c);
    let grey = Liquid {
        deep: Color::rgb(188, 188, 188),
        ..l
    };
    let none = LiquidMix {
        mid: 0.0,
        light: 0.0,
        streak: 0.0,
        foam: 0.0,
        ..m
    };
    near(grey.color(&none, false)[0], 188.0 / 255.0);
    assert!((grey.color(&none, true)[0] - 0.5029).abs() < 1e-3);
}

#[test]
fn highlights_see_the_relief_where_it_lies_flat_and_foam_is_matte() {
    let m = LiquidMix {
        mid: 0.0,
        light: 0.0,
        streak: 0.0,
        foam: 0.25,
        keep: 1.0,
        tilt: Vec2::new(0.75, 0.0),
    };
    let n = Liquid::DEFAULT.normal(Vec3::new(0.0, 1.0, 0.0), &m);
    // (0.75, 1, 0) over 1.25.
    near(n.x, 0.6);
    near(n.y, 0.8);
    let wall = Vec3::new(0.0, 0.0, 1.0);
    let n = Liquid::DEFAULT.normal(wall, &m);
    near(n.z, 1.0);
    near(n.x, 0.0);
    near(Liquid::gloss(0.8, &m), 0.6);
}

/// A liquid whose every number is its own.
fn all_different() -> Liquid {
    let mut b = [0u8; LIQUID_BYTES];
    for (i, b) in b.iter_mut().enumerate() {
        *b = i as u8 + 1;
    }
    b[4] = 0b110;
    b[20..24].copy_from_slice(&0.37f32.to_le_bytes());
    b[24..28].copy_from_slice(&(-2.25f32).to_le_bytes());
    Liquid::unpack(&b)
}

#[test]
fn packing_keeps_every_number_in_its_steps() {
    let l = all_different();
    let b = l.pack();
    for (i, v) in b.iter().enumerate().skip(28) {
        assert_eq!(*v, i as u8 + 1, "byte {i}");
    }
    assert_eq!(Liquid::unpack(&b), l);
    assert_eq!((l.plane, l.painted), (LiquidPlane::WallXy, true));
    assert_eq!((l.repeat, l.speed), (0.37, -2.25));
    // The second wave is the block's last ten bytes.
    let [.., d0, d1, c0, c1, c2, t0, t1, t2, h0, h1] = b;
    let int = |b: [u8; 4]| i32::from_le_bytes(b) as f64;
    let want = trino_core::LiquidWave {
        direction: (int([d0, d1, 0, 0]) - 65536.0) as f32 / 1e4,
        crests: ((int([c0, c1, c2, 0]) - 16777216.0) / 1e5) as f32,
        turns: ((int([t0, t1, t2, 0]) - 16777216.0) / 1e6) as f32,
        height: (int([h0, h1, 0, 0]) - 65536.0) as f32 / 1e4,
    };
    assert_eq!(l.waves[1], want);
    // Numbers written in the steps' decimals come back as written.
    let d = Liquid::DEFAULT;
    assert_eq!(d.quantized(), d);
    // Past the steps' ends the nearest end; what is no number is 0.
    let odd = Liquid {
        veins: 9.0,
        glow: -1.0,
        relief: f32::NAN,
        repeat: f32::INFINITY,
        waves: [
            LiquidWave {
                direction: f32::NAN,
                crests: 1e9,
                turns: -1e9,
                height: 1e9,
            },
            d.waves[1],
        ],
        ..d
    }
    .quantized();
    assert_eq!((odd.veins, odd.glow, odd.relief), (2.55, 0.0, 0.0));
    assert_eq!(odd.repeat, 0.0);
    let w = odd.waves[0];
    assert_eq!((w.direction, w.crests), (0.0, 83.88607));
    assert_eq!((w.turns, w.height), (-8.388607, 3.2767));
    assert_eq!(odd.waves[1], d.waves[1]);
}

#[test]
fn a_damaged_block_still_gives_finite_numbers() {
    for seed in 0..64u32 {
        let mut x = seed.wrapping_mul(0x9E37_79B9) | 1;
        let b: [u8; LIQUID_BYTES] = core::array::from_fn(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        });
        let mut l = Liquid::unpack(&b);
        // (A repeat of 1e30 is finite; what comes of it need not be.)
        l.repeat = l.repeat.clamp(-10.0, 10.0);
        l.speed = l.speed.clamp(-10.0, 10.0);
        let v = LiquidVertex::of([0.5; 4]);
        for c in l.coords(&l.clock(12.5), Vec2::new(0.3, 0.6), &v) {
            assert!(c.x.is_finite() && c.y.is_finite(), "{l:?}");
        }
        let m = l.mix(&texels([[0.5; 3]; 4]), &v);
        for w in [m.mid, m.light, m.streak, m.foam] {
            assert!((0.0..=1.0).contains(&w), "{m:?}");
        }
    }
}

/// A target that draws liquids, and one that doesn't.
struct Table(bool);

impl trino_core::Renderer for Table {
    fn caps(&self) -> &trino_core::Caps {
        &trino_core::Caps::PC
    }
    fn begin_frame(&mut self, _: Color) {}
    fn end_frame(&mut self) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(
        &mut self,
        _: trino_core::ModelId,
        _: &trino_core::Transform3,
        _: trino_core::Material,
        _: &ModelParams,
    ) {
    }
    fn liquid(&mut self, _: &Liquid) -> LayersId {
        if self.0 {
            LayersId::of_liquid(4)
        } else {
            LayersId::NONE
        }
    }
}

#[test]
fn a_target_without_liquids_draws_the_mean_color() {
    let s = LiquidSurface {
        liquid: Liquid {
            deep: Color::rgb(0, 0, 100),
            mid: Color::rgb(100, 40, 100),
            light: Color::rgb(200, 0, 100),
            glow: 0.5,
            ..Liquid::DEFAULT
        },
        tint: Color::rgba(255, 128, 255, 90),
        emissive: Color::rgb(1, 2, 250),
    };
    let base = ModelParams {
        gloss: 77,
        blend: Blend::Add,
        texture: Some(SpriteId(5)),
        water: Some(trino_core::Water::DEFAULT),
        detail: Some(trino_core::DetailTexture::new(SpriteId(6), 1)),
        uv_scroll: trino_core::UvScroll::new(0.5, -0.25),
        ..ModelParams::DEFAULT
    };
    // (0 + 200 + 200) / 4 = 100, (0 + 80 + 0) / 4 = 20 by half, 100.
    // Given off: half the tint over the emissive, (129, 66, 255), times those
    // colors, as the emissive of any draw is times its texture: 50.6, 5.2, 100.
    let flat = s.over(&mut Table(false), &base);
    assert_eq!(flat.tint, Color::rgba(100, 10, 100, 90));
    assert_eq!(flat.emissive, Color::rgb(51, 5, 100));
    assert_eq!((flat.texture, flat.water, flat.detail), (None, None, None));
    assert!(flat.uv_scroll.is_none(), "a still color");
    assert!(flat.layers.is_none());
    assert_eq!((flat.gloss, flat.blend), (77, Blend::Add));
    // Where liquids are drawn: the id, over the material's own colors.
    let drawn = s.over(&mut Table(true), &base);
    assert!(drawn.uv_scroll.is_none() && drawn.water.is_none() && drawn.detail.is_none());
    assert_eq!(drawn.layers.liquid(), Some(4));
    assert_eq!((drawn.tint, drawn.emissive), (s.tint, s.emissive));
    assert_eq!((drawn.gloss, drawn.texture), (77, None));
}

/// A target that draws liquids and keeps the tints it is given.
#[derive(Default)]
struct Tints {
    models: Vec<Color>,
    impostors: Vec<Color>,
}

impl trino_core::Renderer for Tints {
    fn caps(&self) -> &trino_core::Caps {
        &trino_core::Caps::PC
    }
    fn begin_frame(&mut self, _: Color) {}
    fn end_frame(&mut self) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(
        &mut self,
        _: trino_core::ModelId,
        _: &trino_core::Transform3,
        _: trino_core::Material,
        p: &ModelParams,
    ) {
        assert!(p.layers.liquid().is_some());
        self.models.push(p.tint);
    }
    fn draw_billboard(&mut self, _: SpriteId, _: Vec3, p: &trino_core::BillboardParams) {
        self.impostors.push(p.tint);
    }
    fn liquid(&mut self, _: &Liquid) -> LayersId {
        LayersId::of_liquid(0)
    }
}

#[test]
fn an_impostor_of_a_liquid_keeps_the_mean_color() {
    // It is a picture of the model: nothing in it reads a liquid.
    static LAVA: LiquidSurface = LiquidSurface {
        tint: Color::rgba(255, 255, 255, 200),
        ..LiquidSurface::new(Liquid::DEFAULT)
    };
    static BLOCK: [u8; trino_core::scene::NODE_SURFACES_BYTES] = node_liquid(&LAVA);
    static FAR: [trino_core::LodLevel; 1] = [trino_core::LodLevel::impostor(
        10.0,
        trino_core::Impostor {
            sprite: SpriteId(9),
            views: 1,
            cols: 1,
            tile: 16,
            size: 2.0,
            center: Vec3::ZERO,
        },
    )];
    let plain = LAVA.flat(&ModelParams::DEFAULT);
    let node = SceneNode {
        model: Some(trino_core::ModelId(3)),
        params: plain,
        lod: trino_core::Lods::List(&FAR),
        ..bare(Some(&BLOCK))
    };
    let mut r = Tints::default();
    for z in [5.0, 50.0] {
        let eye = Vec3::new(0.0, 0.0, z);
        trino_core::scene::draw_nodes(&mut r, &[node], &trino_core::Mat34::IDENTITY, 0.0, eye);
    }
    assert_eq!(r.models, [LAVA.tint]);
    assert_eq!(r.impostors, [plain.tint]);
    assert_ne!(plain.tint, LAVA.tint);
}

/// A node with nothing but its surfaces block.
fn bare(surfaces: Option<&'static [u8; trino_core::scene::NODE_SURFACES_BYTES]>) -> SceneNode {
    SceneNode {
        name: "pool",
        tags: trino_core::Tags::List(&[]),
        matrix: trino_core::Mat34::IDENTITY,
        model: None,
        params: ModelParams::DEFAULT,
        anim: None,
        collider: None,
        lod: trino_core::Lods::NONE,
        sound: None,
        cell: trino_core::NO_CELL,
        vis: None,
        glow: None,
        character: None,
        access: None,
        surfaces,
        light: 0,
        mask: None,
    }
}

#[test]
fn a_node_holds_a_liquid_or_surfaces() {
    static SURFACE: LiquidSurface = LiquidSurface {
        tint: Color::rgba(1, 2, 3, 4),
        emissive: Color::rgb(5, 6, 7),
        liquid: Liquid::DEFAULT,
    };
    static LIQUID: [u8; trino_core::scene::NODE_SURFACES_BYTES] = node_liquid(&SURFACE);
    static PARTS: [u8; trino_core::scene::NODE_SURFACES_BYTES] =
        node_surfaces(&[SubmeshSurface::of(&ModelParams::DEFAULT)]);
    let l = bare(Some(&LIQUID));
    assert_eq!(l.liquid(), Some(SURFACE));
    assert!(l.submesh_surfaces().is_none(), "no empty list of surfaces");
    let p = bare(Some(&PARTS));
    assert_eq!(p.liquid(), None);
    assert_eq!(p.submesh_surfaces().unwrap().as_slice().len(), 1);
    assert_eq!(bare(None).liquid(), None);
}

#[test]
fn a_stopped_liquid_has_a_still_clock() {
    let l = Liquid {
        speed: 0.0,
        ..still()
    };
    let c = l.clock(99.0);
    assert_eq!(c.ran, 0.0);
    let LiquidClock { base, .. } = c;
    near2(base[1], [0.25, 0.5]);
}

/// Two waves that share nothing: 0.271828 and -0.1234 turns a second.
fn two_waves() -> Liquid {
    Liquid {
        waves: [
            LiquidWave {
                direction: 0.1,
                crests: 0.0457,
                turns: 0.271828,
                height: 0.0321,
            },
            LiquidWave {
                direction: -0.35,
                crests: 0.31416,
                turns: -0.1234,
                height: 0.0154,
            },
        ],
        ..Liquid::DEFAULT
    }
}

#[test]
fn two_waves_are_their_closed_form_hours_later() {
    use std::f64::consts::TAU;
    let l = two_waves();
    assert_eq!(l.quantized(), l, "in the pack's steps");
    let packed = l.pack();
    let mut most = 0.0f64;
    for time in [0.0f32, 1.7, 3600.25, 5.0 * 3600.0 + 0.125, 86_400.5] {
        let waves = Liquid::unpack(&packed).swell(time);
        // The phase itself, which a product in `f32` misses by a thousandth of
        // a turn after a day.
        for (w, got) in l.waves.iter().zip(waves.phase) {
            let want = (w.turns as f64 * time as f64).rem_euclid(1.0);
            let off = (got as f64 - want).abs();
            assert!(off.min(1.0 - off) < 1e-6, "{time} s: {got} for {want}");
        }
        for (x, z) in [(0.0f32, 0.0f32), (3.5, -2.0), (-20.25, 41.5)] {
            let want: f64 = [
                (0.1, 0.0457, 0.271828, 0.0321),
                (-0.35, 0.31416, -0.1234, 0.0154),
            ]
            .iter()
            .map(|&(d, k, hz, h): &(f64, f64, f64, f64)| {
                let (s, c) = (d * TAU).sin_cos();
                let along = c * x as f64 + s * z as f64;
                h * ((k * along - hz * time as f64) * TAU).sin()
            })
            .sum();
            let got = waves.sample(x, z).0 as f64;
            // A tenth of a millimeter of five centimeters (the clock's own
            // numbers are `f32`, and so is the sine).
            assert!((got - want).abs() < 2e-4, "{time} s: {got} for {want}");
            most = most.max(want.abs());
        }
    }
    assert!(most > 0.03, "{most}");
}

#[test]
fn each_wave_keeps_its_own_numbers() {
    let l = two_waves();
    let [a, b] = l.waves;
    let swapped = Liquid { waves: [b, a], ..l };
    assert_ne!(l.pack(), swapped.pack());
    let (w, s) = (l.swell(2.0), swapped.swell(2.0));
    assert_eq!((w.k, w.amp), ([a.crests, b.crests], [a.height, b.height]));
    // 0.543656 and 1 - 0.2468.
    near2(Vec2::new(w.phase[0], w.phase[1]), [0.543656, 0.7532]);
    let turned = |d: f32| {
        [
            (d * std::f32::consts::TAU).cos(),
            (d * std::f32::consts::TAU).sin(),
        ]
    };
    near2(w.dir[0], turned(0.1));
    near2(w.dir[1], turned(-0.35));
    for (i, j) in [(0, 1), (1, 0)] {
        assert_eq!((w.dir[i], w.k[i]), (s.dir[j], s.k[j]));
        assert_eq!((w.phase[i], w.amp[i]), (s.phase[j], s.amp[j]));
    }
    // One of them alone is a swell; none is flat, whatever else they say.
    let only = |i: usize| {
        let mut l = l;
        l.waves[i].height = 0.0;
        l
    };
    assert!(!only(0).swell(2.0).is_flat() && !only(1).swell(2.0).is_flat());
    let mut still = only(0);
    still.waves[1].height = 0.0;
    assert_eq!(still.swell(2.0), trino_core::water::WaveSet::FLAT);
    assert!(Liquid::DEFAULT.swell(3.0).is_flat());
}

/// The pack's steps are a small part of any wave a game would ask for: a
/// period good to a ten-thousandth takes hours to slip out of phase.
#[test]
fn packing_a_wave_keeps_its_period_its_length_and_its_height() {
    let off = |a: f32, b: f32| (a as f64 / b as f64 - 1.0).abs();
    for i in 1..=200 {
        let period = i as f32 * 0.15;
        let length = i as f32 * 0.25;
        let height = i as f32 * 0.0025;
        let w = LiquidWave {
            direction: i as f32 / 401.0,
            crests: 1.0 / length,
            turns: 1.0 / period,
            height,
        };
        let q = Liquid {
            waves: [LiquidWave::default(), w],
            ..Liquid::DEFAULT
        }
        .quantized()
        .waves[1];
        assert!(off(q.turns, w.turns) < 1e-4, "a period of {period} s");
        assert!(off(q.crests, w.crests) < 3e-4, "{length} units long");
        assert!((q.height - height).abs() < 5.1e-5, "{height} high");
        assert!((q.direction - w.direction).abs() < 5.1e-5);
    }
}

/// `deep_water` is the swell water has at the same height and crests.
#[test]
fn deep_waters_waves_are_waters_own() {
    use trino_core::water::{Water, WaveSet};
    // (`const`: a `static` liquid can have it.)
    static SEA: Liquid = Liquid {
        waves: LiquidWave::deep_water(0.2, 0.5),
        ..Liquid::DEFAULT
    };
    for (height, crests) in [(0.2, 0.5), (0.05, 0.1), (1.5, 3.0)] {
        let l = Liquid {
            waves: LiquidWave::deep_water(height, crests),
            ..Liquid::DEFAULT
        };
        let water = Water {
            wave_amplitude: height,
            wave_frequency: crests,
            flow_speed: Vec2::ZERO,
            ..Water::DEFAULT
        };
        for time in [0.0, 0.4, 2.5] {
            let (got, want) = (l.swell(time), WaveSet::new(&water, time));
            assert_eq!((got.k, got.amp), (want.k, want.amp));
            for i in 0..2 {
                near2(got.dir[i], [want.dir[i].x, want.dir[i].y]);
                let d = (got.phase[i] - want.phase[i]).abs();
                assert!(d.min(1.0 - d) < 5e-3, "{got:?} {want:?}");
            }
        }
    }
    assert_eq!(SEA.waves, LiquidWave::deep_water(0.2, 0.5));
    // The default's two are its, flat.
    let [a, b] = LiquidWave::deep_water(0.0, 0.1);
    for (d, w) in Liquid::DEFAULT.waves.iter().zip([a, b]) {
        assert!((d.direction - w.direction).abs() < 5e-5);
        near(d.crests, w.crests);
        assert!((d.turns - w.turns).abs() < 1e-3 && d.height == 0.0);
    }
    for none in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            LiquidWave::deep_water(1.0, none),
            [LiquidWave::default(); 2]
        );
    }
}

#[test]
fn the_swell_rides_flat_ground_and_leaves_a_wall() {
    let l = Liquid {
        waves: LiquidWave::deep_water(0.2, 0.5),
        ..Liquid::DEFAULT
    };
    assert!(Liquid::DEFAULT.swell(3.0).is_flat());
    // At time 0 the waves are sines of the place: the first along x, half a
    // crest per unit, the second 0.45 as high, 1.7 times as many, 70 degrees
    // off. At x = 1/2 the first is at its quarter turn: 0.2; the second at
    // 0.85 * 0.5 * cos 70 = 0.14535 turns: 0.09 * sin(52.33 deg) = 0.0712.
    let waves = l.swell(0.0);
    let p = Vec3::new(0.5, 7.0, 0.0);
    let up = Vec3::new(0.0, 1.0, 0.0);
    let calm = LiquidVertex::PLAIN;
    let h = Liquid::lift(&waves, p, up, &calm);
    assert!((h - 0.2712).abs() < 2e-3, "{h}");
    // The height of the place does not matter, its slope does: 45 degrees
    // rides 0.414 of it, 60 and a wall nothing.
    let s = 0.5f32.sqrt();
    let slope = Liquid::lift(&waves, p, Vec3::new(s, s, 0.0), &calm);
    assert!((slope - h * 0.4142).abs() < 1e-3, "{slope}");
    for n in [
        Vec3::new(0.8661, 0.4999, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
    ] {
        assert_eq!(Liquid::lift(&waves, p, n, &calm), 0.0, "{n:?}");
    }
}

#[test]
fn the_swell_fades_toward_a_painted_border() {
    let l = Liquid {
        waves: LiquidWave::deep_water(0.2, 0.5),
        ..Liquid::DEFAULT
    };
    let (waves, p) = (l.swell(0.0), Vec3::new(0.5, 7.0, 0.0));
    let lift =
        |c: [f32; 4]| Liquid::lift(&waves, p, Vec3::new(0.0, 1.0, 0.0), &LiquidVertex::of(c));
    // Turbulence, speed and cut say nothing about it.
    let whole = lift([0.0, 0.9, 0.2, 0.4]);
    assert!((whole - 0.2712).abs() < 2e-3, "{whole}");
    near(lift([0.25, 0.0, 0.5, 1.0]), whole * 0.75);
    assert_eq!(lift([1.0, 0.0, 0.5, 1.0]), 0.0);
}

#[test]
fn only_what_can_lose_pixels_tears() {
    let l = |painted, tear| Liquid {
        painted,
        tear,
        ..Liquid::DEFAULT
    };
    // (Paint that says less than whole, all whole.)
    let tears = |l: Liquid| (l.tears(false), l.tears(true));
    assert_eq!(tears(l(false, [2.0, 2.0])), (false, false), "unpainted");
    assert_eq!(tears(l(true, [0.0, 0.0])), (true, false));
    assert_eq!(tears(l(true, [0.5, 0.5])), (true, false));
    assert_eq!(tears(l(true, [0.7, 0.5])), (true, true));
    // What it says is what the mix does: the darkest reads take the most.
    let dark = [Texel::new(0.0, 0.0, 0.0, 1.0); 4];
    let keep = |tear| l(true, tear).mix(&dark, &LiquidVertex::PLAIN).keep;
    assert!(keep([0.5, 0.5]) >= 0.0 && keep([0.7, 0.5]) < 0.0);
}
