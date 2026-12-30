//! Spring joints through the public API (TMDL `SPRG`, issue #399, ADR 0114).

use trino_core::anim::springs::{
    COLLIDER_CAPSULE, COLLIDER_SPHERE, MAX_SPRING_STEPS, NO_JOINT, SPRG_VERSION,
};
use trino_core::anim::{SpringRig, Springs};
use trino_core::render3d::POSE_JOINTS;
use trino_core::{Mat34, Quat, Vec3};

const ZERO: Vec3 = Vec3::ZERO;

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn len(a: Vec3) -> f32 {
    a.dot(a).sqrt()
}

fn at(p: Vec3) -> Mat34 {
    Mat34::from_trs(p, Quat::IDENTITY, Vec3::ONE)
}

fn place(m: &Mat34) -> Vec3 {
    m.transform_point(ZERO)
}

#[derive(Clone, Copy)]
struct Chain {
    joints: usize,
    /// Its first joint; the rest follow.
    first: u8,
    axis: Vec3,
    link: f32,
    mask: u32,
    stiffness: f32,
    gravity: f32,
    drag: f32,
    radius: f32,
    follow: u8,
}

const HAIR: Chain = Chain {
    joints: 4,
    first: 1,
    axis: Vec3::new(0.0, -1.0, 0.0),
    link: 0.1,
    mask: 0,
    stiffness: 0.6,
    gravity: 0.3,
    drag: 0.4,
    radius: 0.02,
    follow: 0,
};

/// A collider: kind, joints, radius, offsets.
type Shape = (u8, u8, u8, f32, Vec3, Vec3);

fn sprg(parents: &[u8], shapes: &[Shape], chains: &[Chain]) -> Vec<u8> {
    let mut b = vec![
        SPRG_VERSION,
        parents.len() as u8,
        shapes.len() as u8,
        chains.len() as u8,
    ];
    b.extend_from_slice(parents);
    let put = |b: &mut Vec<u8>, vals: &[f32]| {
        for v in vals {
            b.extend_from_slice(&v.to_le_bytes());
        }
    };
    for &(kind, ja, jb, r, a, c) in shapes {
        b.extend_from_slice(&[kind, ja, jb, 0]);
        put(&mut b, &[r, a.x, a.y, a.z, c.x, c.y, c.z]);
    }
    for c in chains {
        b.extend_from_slice(&[c.joints as u8, c.follow, 0, 0]);
        b.extend_from_slice(&c.mask.to_le_bytes());
        put(&mut b, &[c.stiffness, c.gravity, c.drag, c.radius]);
        b.extend((0..c.joints as u8).map(|k| c.first + k));
        for _ in 0..c.joints {
            put(&mut b, &[c.axis.x, c.axis.y, c.axis.z, c.link]);
        }
    }
    b
}

/// A root at 1.5 m and chains of `c` under it, side by side.
struct Rig {
    body: Vec<u8>,
    pose: Vec<Mat34>,
}

fn rig(chains: &[Chain], shapes: &[Shape]) -> Rig {
    let mut parents = vec![NO_JOINT];
    let mut pose = vec![at(v(0.0, 1.5, 0.0))];
    let mut placed = Vec::new();
    for (i, c) in chains.iter().enumerate() {
        let first = parents.len() as u8;
        for k in 0..c.joints {
            parents.push(if k == 0 { 0 } else { first + k as u8 - 1 });
            let side = v(i as f32 * 0.05, 1.5, 0.0);
            pose.push(at(side + c.axis * (c.link * k as f32)));
        }
        placed.push(Chain { first, ..*c });
    }
    Rig {
        body: sprg(&parents, shapes, &placed),
        pose,
    }
}

impl Rig {
    fn view(&self) -> SpringRig<'_> {
        SpringRig::parse(&self.body, self.pose.len()).expect("a valid rig")
    }

    /// The joints after an update under `world`.
    fn update<const N: usize>(
        &self,
        s: &mut Springs<N>,
        world: &Mat34,
        wind: Vec3,
        dt: f32,
    ) -> Vec<Mat34> {
        let mut joints = self.pose.clone();
        s.update(&self.view(), &mut joints, world, wind, dt);
        joints
    }

    /// Joint `j`'s place in the world.
    fn at(world: &Mat34, joints: &[Mat34], j: usize) -> Vec3 {
        world.transform_point(place(&joints[j]))
    }

    /// Chain links' lengths, by the joints drawn.
    fn check_lengths(&self, joints: &[Mat34]) {
        for c in self.view().chains() {
            for (k, w) in c.joints().windows(2).enumerate() {
                let got = len(place(&joints[w[1] as usize]) - place(&joints[w[0] as usize]));
                let want = c.segment(k).length;
                assert!((got - want).abs() < 1e-5, "a link of {want} is {got}");
            }
        }
        for m in joints {
            assert!(m.m.as_flattened().iter().all(|x| x.is_finite()));
        }
    }
}

/// A chain that follows takes its clip's movement at once and hangs straight
/// in a steady run; one that does not trails both. Both swing when it starts.
#[test]
fn a_chain_that_follows_goes_with_the_clip_and_a_steady_run() {
    let mut worst = [[0.0f32; 2]; 2];
    for (which, follow) in [0u8, 255].into_iter().enumerate() {
        let r = rig(
            &[Chain {
                follow,
                gravity: 0.0,
                ..HAIR
            }],
            &[],
        );
        let mut s = Springs::<4>::new();
        for frame in 0..240 {
            let t = frame as f32 / 60.0;
            // The clip swings the chain's root 40 degrees, twice a second.
            let turn = Mat34::from_trs(
                r.pose[1].transform_point(ZERO),
                trino_core::Quat::angle_axis(0.7 * (t * 12.0).sin(), v(1.0, 0.0, 0.0)),
                Vec3::ONE,
            );
            let mut joints = r.pose.clone();
            for m in &mut joints[1..] {
                let from = place(m) - place(&r.pose[1]);
                *m = turn.mul(&at(from));
            }
            let posed = place(&joints[4]);
            let world = at(v(0.0, 0.0, (t - 0.5).max(0.0) * 3.0));
            s.update(&r.view(), &mut joints, &world, ZERO, 1.0 / 60.0);
            r.check_lengths(&joints);
            let off = len(place(&joints[4]) - posed);
            let steady = (frame >= 120) as usize;
            worst[which][steady] = worst[which][steady].max(off);
        }
    }
    let [free, follows] = worst;
    assert!(free[1] > 0.08, "{worst:?}");
    assert!(follows[1] < 0.002, "{worst:?}");
    assert!(follows[0] > 0.03, "it swings at the start: {worst:?}");
}

/// Four seconds of a character that runs, turns and stops.
fn walk(t: f32) -> Mat34 {
    let run = t.min(2.5);
    let side = Vec3::new((run * 3.0).sin() * 0.4, 0.0, run * 4.0);
    let turn = Quat::angle_axis((run * 2.0).sin(), v(0.0, 1.0, 0.0));
    Mat34::from_trs(side, turn, Vec3::ONE)
}

#[test]
fn a_hanging_chain_stays_still_for_ten_minutes() {
    let r = rig(&[HAIR], &[]);
    let mut s = Springs::<4>::new();
    let first = r.update(&mut s, &Mat34::IDENTITY, ZERO, 1.0 / 60.0);
    assert_eq!(first.len(), 5);
    for frame in 0..10 * 60 * 60 {
        let now = r.update(&mut s, &Mat34::IDENTITY, ZERO, 1.0 / 60.0);
        for (a, b) in now.iter().zip(&first) {
            let moved = len(place(a) - place(b));
            assert!(moved < 1e-5, "frame {frame}: {moved} m from where it hung");
        }
    }
    // One that starts sideways comes to rest, and stays there.
    let sideways = Chain {
        axis: v(1.0, 0.0, 0.0),
        stiffness: 0.2,
        gravity: 1.0,
        ..HAIR
    };
    let r = rig(&[sideways], &[]);
    let mut s = Springs::<4>::new();
    let mut settled = Vec::new();
    for frame in 0..10 * 60 * 60 {
        let now = r.update(&mut s, &Mat34::IDENTITY, ZERO, 1.0 / 60.0);
        if frame == 20 * 60 {
            settled = now;
            r.check_lengths(&settled);
            assert!(place(&settled[4]).y < 1.3, "gravity bends it");
        } else if frame > 20 * 60 {
            let moved = len(place(&now[4]) - place(&settled[4]));
            assert!(moved < 1e-4, "frame {frame}: drifted {moved} m");
        }
    }
}

#[test]
fn frame_rates_agree_on_where_a_chain_is() {
    let r = rig(&[HAIR], &[]);
    // The tip each quarter of a second, at a frame rate.
    let run = |fps: u32| -> Vec<Vec3> {
        let mut s = Springs::<4>::new();
        r.update(&mut s, &walk(0.0), ZERO, 0.0);
        let mut out = Vec::new();
        for f in 1..=4 * fps {
            let world = walk(f as f32 / fps as f32);
            let joints = r.update(&mut s, &world, ZERO, 1.0 / fps as f32);
            r.check_lengths(&joints);
            // Against the head: the root is the same at each of these.
            if f * 2 % fps == 0 {
                out.push(Rig::at(&world, &joints, 4) - Rig::at(&world, &joints, 1));
            }
        }
        out
    };
    let (a, b, c) = (run(30), run(60), run(144));
    let mut swing = 0.0f32;
    for i in 0..a.len() {
        let (slow, fast) = (len(a[i] - b[i]), len(c[i] - b[i]));
        println!("{i}: 30 fps {slow:.4} m, 144 fps {fast:.4} m from 60");
        assert!(slow < 0.045, "30 fps is {slow} m from 60 at {i}");
        assert!(fast < 0.045, "144 fps is {fast} m from 60 at {i}");
        swing = swing.max(len(b[i] - v(0.0, -0.3, 0.0)));
    }
    assert!(swing > 0.1, "the run swings it: {swing} m");
    let end = a.len() - 1;
    assert!(len(a[end] - b[end]) < 1e-3, "at rest they are one");
    assert!(len(c[end] - b[end]) < 1e-3, "at rest they are one");
}

#[test]
fn a_stall_and_a_teleport_throw_nothing() {
    let r = rig(&[HAIR], &[]);
    let still = |joints: &[Mat34]| {
        r.check_lengths(joints);
        for (a, b) in joints.iter().zip(&r.pose) {
            assert!(len(place(a) - place(b)) < 1e-4, "at the pose, still");
        }
    };
    let mut s = Springs::<4>::new();
    for f in 0..60 {
        r.update(&mut s, &walk(f as f32 / 60.0), ZERO, 1.0 / 60.0);
    }
    // A second in one frame, on the spot: as far as its few steps go.
    let here = walk(59.0 / 60.0);
    let mut twin = s;
    let stalled = r.update(&mut s, &here, ZERO, 1.0);
    r.check_lengths(&stalled);
    let mut steps = Vec::new();
    // (What is drawn is a step behind the last one.)
    for _ in 0..=MAX_SPRING_STEPS {
        steps = r.update(&mut twin, &here, ZERO, 1.0 / 60.0);
    }
    let apart = len(place(&stalled[4]) - place(&steps[4]));
    assert!(
        apart < 0.002,
        "a stall is {MAX_SPRING_STEPS} steps: {apart} m"
    );
    // 100 m away: at the pose, with no speed left.
    let far = at(v(100.0, 0.0, 0.0));
    still(&r.update(&mut s, &far, ZERO, 1.0 / 60.0));
    for _ in 0..30 {
        still(&r.update(&mut s, &far, ZERO, 1.0 / 60.0));
    }
    // The same jump with the distance let through whips it.
    let mut loose = twin;
    loose.teleport = 1e9;
    let whipped = r.update(&mut loose, &far, ZERO, 1.0 / 60.0);
    assert!(len(place(&whipped[4]) - place(&r.pose[4])) > 0.2);
    // Numbers that are none leave it able to go on.
    let mut s = twin;
    r.update(&mut s, &here, ZERO, f32::NAN);
    r.update(&mut s, &here, v(f32::NAN, 0.0, 0.0), 1.0 / 60.0);
    for _ in 0..600 {
        r.update(&mut s, &here, ZERO, 1.0 / 60.0);
    }
    still(&r.update(&mut s, &here, ZERO, 1.0 / 60.0));
}

#[test]
fn a_chain_stays_out_of_a_leg() {
    // A coat's tail behind a leg that swings back through it.
    let coat = Chain {
        mask: 1,
        axis: v(0.0, -1.0, 0.0),
        ..HAIR
    };
    let radius = 0.08;
    let leg = |z: f32| -> Shape {
        (
            COLLIDER_CAPSULE,
            0,
            0,
            radius,
            v(0.0, 0.1, z),
            v(0.0, -0.8, z),
        )
    };
    let deepest = |mask: u32| -> f32 {
        let mut s = Springs::<4>::new();
        let mut worst = 0.0f32;
        for f in 0..240 {
            // From 16 cm in front of it to 6 cm in front of its hanging line.
            let z = -0.11 - 0.05 * (f as f32 * 0.15).cos();
            let r = rig(&[Chain { mask, ..coat }], &[leg(z)]);
            let joints = r.update(&mut s, &Mat34::IDENTITY, ZERO, 1.0 / 60.0);
            r.check_lengths(&joints);
            // (The first joint is pinned to the body.)
            for m in &joints[2..] {
                let p = place(m) - v(0.0, 1.5, z);
                worst =
                    worst.max(radius + coat.radius - v(p.x, 0.0, p.z).dot(v(p.x, 0.0, p.z)).sqrt());
            }
        }
        worst
    };
    let (with, without) = (deepest(1), deepest(0));
    assert!(with < 0.005, "{:.1} mm inside the leg", with * 1000.0);
    assert!(without > 0.03, "the leg does reach it: {without} m");
    // A sphere too, and the wind blows it there.
    let head = Chain { mask: 1, ..HAIR };
    let ball: Shape = (COLLIDER_SPHERE, 0, NO_JOINT, 0.1, v(0.0, -0.2, 0.2), ZERO);
    let r = rig(&[head], &[ball]);
    let blown = |r: &Rig| {
        let mut s = Springs::<4>::new();
        let mut joints = Vec::new();
        for _ in 0..240 {
            joints = r.update(&mut s, &Mat34::IDENTITY, v(0.0, 0.0, 0.8), 1.0 / 60.0);
        }
        joints[2..]
            .iter()
            .map(|m| len(place(m) - v(0.0, 1.3, 0.2)))
            .fold(f32::MAX, f32::min)
    };
    assert!(blown(&r) > 0.12 - 0.005, "in the ball: {}", blown(&r));
    assert!(
        blown(&rig(&[HAIR], &[ball])) < 0.1,
        "the wind does push it in"
    );
}

#[test]
fn weight_size_and_scale() {
    let two = [HAIR, HAIR];
    let r = rig(&two, &[]);
    assert_eq!(r.view().moving_joints(), 8);
    let wind = v(3.0, 0.0, 0.0);
    let blow = |s: &mut dyn FnMut() -> Vec<Mat34>| {
        let mut out = Vec::new();
        for _ in 0..60 {
            out = s();
        }
        out
    };
    let mut full = Springs::<8>::new();
    let on = blow(&mut || r.update(&mut full, &Mat34::IDENTITY, wind, 1.0 / 60.0));
    let moved = |joints: &[Mat34], j: usize| len(place(&joints[j]) - place(&r.pose[j]));
    assert!(moved(&on, 4) > 0.1 && moved(&on, 8) > 0.1);
    // Half of it, and none.
    let mut half = Springs::<8>::new();
    half.weight = 0.5;
    let part = blow(&mut || r.update(&mut half, &Mat34::IDENTITY, wind, 1.0 / 60.0));
    r.check_lengths(&part);
    assert!(moved(&part, 4) < moved(&on, 4) * 0.8 && moved(&part, 4) > 0.02);
    let mut none = full;
    none.weight = 0.0;
    assert_eq!(r.update(&mut none, &Mat34::IDENTITY, wind, 0.1), r.pose);
    // Back in: from the pose, not from where it was left.
    none.weight = 1.0;
    let back = r.update(&mut none, &Mat34::IDENTITY, ZERO, 1.0 / 60.0);
    assert!(moved(&back, 4) < 1e-5);
    // No room for the second chain: it stays posed, the first moves alike.
    let mut small = Springs::<7>::new();
    let one = blow(&mut || r.update(&mut small, &Mat34::IDENTITY, wind, 1.0 / 60.0));
    assert_eq!(one[..5], on[..5]);
    assert_eq!(one[5..], r.pose[5..]);
    // A model drawn at 1/64: the same turns.
    let tiny = Mat34::from_trs(v(1.0, 2.0, 3.0), Quat::IDENTITY, Vec3::ONE * (1.0 / 64.0));
    let mut s = Springs::<8>::new();
    let little = blow(&mut || r.update(&mut s, &tiny, wind, 1.0 / 60.0));
    let apart = len(place(&little[4]) - place(&on[4]));
    assert!(apart < 2e-3, "{apart} m apart at 1/64");
}

#[test]
fn what_hangs_from_a_chain_goes_with_it() {
    // Joint 3 is a bead on joint 2, not in the chain.
    let c = Chain { joints: 2, ..HAIR };
    let body = sprg(&[NO_JOINT, 0, 1, 2], &[], &[c]);
    let rig = SpringRig::parse(&body, 4).unwrap();
    let pose = [
        Mat34::IDENTITY,
        Mat34::IDENTITY,
        at(v(0.0, -0.1, 0.0)),
        at(v(0.0, -0.1, 0.05)),
    ];
    let mut s = Springs::<2>::new();
    let mut joints = pose;
    for _ in 0..60 {
        joints = pose;
        s.update(
            &rig,
            &mut joints,
            &Mat34::IDENTITY,
            v(3.0, 0.0, 0.0),
            1.0 / 60.0,
        );
    }
    assert!(
        place(&joints[2]).x > 0.03,
        "the last joint's own turn counts"
    );
    let bead = place(&joints[3]) - place(&joints[2]);
    assert!((len(bead) - 0.05).abs() < 1e-5);
    // In the last joint's space it has not moved.
    let local = joints[2].inverse().transform_point(place(&joints[3]));
    assert!(len(local - v(0.0, 0.0, 0.05)) < 1e-5, "{local:?}");
    assert_eq!(joints[0], pose[0]);
}

#[test]
fn a_damaged_section_is_refused() {
    let ball: Shape = (COLLIDER_SPHERE, 0, NO_JOINT, 0.1, ZERO, ZERO);
    let parents = [NO_JOINT, 0, 1, 2, 3];
    let good = sprg(&parents, &[ball], &[Chain { mask: 1, ..HAIR }]);
    assert!(SpringRig::parse(&good, 5).is_some());
    assert!(SpringRig::parse(&good, 6).is_none(), "another skeleton's");
    for n in 0..good.len() {
        assert!(SpringRig::parse(&good[..n], 5).is_none(), "cut at {n}");
    }
    let mut long = good.clone();
    long.push(0);
    assert!(SpringRig::parse(&long, 5).is_none());
    let bad =
        |shape: Shape, c: Chain| SpringRig::parse(&sprg(&parents, &[shape], &[c]), 5).is_none();
    let nan = f32::NAN;
    assert!(bad((COLLIDER_SPHERE, 5, NO_JOINT, 0.1, ZERO, ZERO), HAIR));
    assert!(bad((COLLIDER_CAPSULE, 0, NO_JOINT, 0.1, ZERO, ZERO), HAIR));
    assert!(bad((7, 0, NO_JOINT, 0.1, ZERO, ZERO), HAIR));
    assert!(bad((COLLIDER_SPHERE, 0, NO_JOINT, -0.1, ZERO, ZERO), HAIR));
    assert!(bad(
        (COLLIDER_SPHERE, 0, NO_JOINT, 0.1, v(nan, 0.0, 0.0), ZERO),
        HAIR
    ));
    assert!(bad(ball, Chain { mask: 2, ..HAIR }), "no such collider");
    assert!(bad(ball, Chain { first: 2, ..HAIR }), "past the skeleton");
    assert!(bad(ball, Chain { joints: 0, ..HAIR }));
    assert!(bad(ball, Chain { drag: 1.5, ..HAIR }));
    assert!(bad(ball, Chain { drag: nan, ..HAIR }));
    assert!(bad(
        ball,
        Chain {
            stiffness: nan,
            ..HAIR
        }
    ));
    assert!(bad(
        ball,
        Chain {
            gravity: f32::INFINITY,
            ..HAIR
        }
    ));
    assert!(bad(ball, Chain { link: 0.0, ..HAIR }));
    assert!(bad(ball, Chain { axis: ZERO, ..HAIR }));
    let twice = sprg(&parents, &[], &[HAIR, HAIR]);
    assert!(
        SpringRig::parse(&twice, 5).is_none(),
        "a joint in two chains"
    );
    let apart = sprg(&[NO_JOINT, 0, 0, 2, 3], &[], &[HAIR]);
    assert!(SpringRig::parse(&apart, 5).is_none(), "not one chain");
    assert!(SpringRig::parse(&sprg(&parents, &[], &[]), 5).is_none());
    assert_eq!(good[0], SPRG_VERSION);
}

/// Presentation only (issue #399, ADR 0114): a small castle64-like simulation
/// whose `state_hash` excludes its `Springs` produces the exact same hash every
/// frame with springs active as without them, even while the chains swing.
#[test]
fn a_replay_hash_with_and_without_springs_is_equal() {
    use trino_core::StateHasher;

    struct MiniGame {
        pos: Vec3,
        vel: Vec3,
        yaw: f32,
        coins: u32,
        tick: u32,
        // Presentation only — deliberately left out of `state_hash`.
        springs: Springs<8>,
        tip_motion: f32,
    }

    impl MiniGame {
        fn new(springs_on: bool) -> Self {
            let mut springs = Springs::<8>::new();
            springs.weight = if springs_on { 1.0 } else { 0.0 };
            MiniGame {
                pos: ZERO,
                vel: ZERO,
                yaw: 0.0,
                coins: 0,
                tick: 0,
                springs,
                tip_motion: 0.0,
            }
        }

        fn step(&mut self, rig: &Rig, dir_x: f32, dir_z: f32, dt: f32) {
            self.vel.x = self.vel.x * 0.85 + dir_x * 6.0 * dt;
            self.vel.z = self.vel.z * 0.85 + dir_z * 6.0 * dt;
            self.pos += self.vel * dt;
            self.yaw += dir_x * 1.5 * dt;
            if self.tick % 37 == 0 {
                self.coins += 1;
            }
            self.tick += 1;
            // Render-side secondary motion: runs from the world transform,
            // never feeds back into gameplay fields.
            let world = Mat34::from_trs(
                self.pos,
                Quat::angle_axis(self.yaw, v(0.0, 1.0, 0.0)),
                Vec3::ONE,
            );
            let joints = rig.update(&mut self.springs, &world, v(0.8, 0.0, -0.4), dt);
            self.tip_motion = self
                .tip_motion
                .max(len(place(&joints[4]) - place(&rig.pose[4])));
        }

        fn state_hash(&self) -> u64 {
            let mut h = StateHasher::new();
            h.f32(self.pos.x);
            h.f32(self.pos.y);
            h.f32(self.pos.z);
            h.f32(self.vel.x);
            h.f32(self.vel.y);
            h.f32(self.vel.z);
            h.f32(self.yaw);
            h.u32(self.coins);
            h.u32(self.tick);
            h.value()
        }
    }

    let r = rig(&[HAIR, HAIR], &[]);
    let mut with_springs = MiniGame::new(true);
    let mut without_springs = MiniGame::new(false);
    for frame in 0..180 {
        let dir_x = if (frame / 30) % 2 == 0 { 1.0 } else { -1.0 };
        let dir_z = if frame < 120 { 1.0 } else { 0.0 };
        with_springs.step(&r, dir_x, dir_z, 1.0 / 60.0);
        without_springs.step(&r, dir_x, dir_z, 1.0 / 60.0);
        assert_eq!(
            with_springs.state_hash(),
            without_springs.state_hash(),
            "replay hash diverged at frame {frame}"
        );
    }
    assert!(
        with_springs.tip_motion > 0.05,
        "springs should actually move during the run ({} m)",
        with_springs.tip_motion
    );
    assert!(
        without_springs.tip_motion < 1e-5,
        "without springs the tip stays at the pose"
    );
}

/// The cost of one update by characters, release build:
/// `cargo test --release -p trino-core --test springs -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn springs_cost_bench() {
    let body: Shape = (COLLIDER_CAPSULE, 0, 0, 0.1, ZERO, v(0.0, -0.8, 0.0));
    let r = rig(&[Chain { mask: 1, ..HAIR }; 8], &[body]);
    let view = r.view();
    for characters in [1usize, 20] {
        let mut all = vec![Springs::<32>::new(); characters];
        let mut joints = [Mat34::IDENTITY; POSE_JOINTS];
        let frames = 4000;
        let start = std::time::Instant::now();
        for f in 0..frames {
            let world = walk(f as f32 / 60.0 % 2.5);
            for s in &mut all {
                joints[..r.pose.len()].copy_from_slice(&r.pose);
                s.update(&view, &mut joints[..r.pose.len()], &world, ZERO, 1.0 / 60.0);
                std::hint::black_box(&joints);
            }
        }
        let us = start.elapsed().as_secs_f64() * 1e6 / frames as f64;
        println!("springs: 8 chains of 4, {characters} characters: {us:.1} us a frame");
    }
}
