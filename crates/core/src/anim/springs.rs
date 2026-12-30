//! Spring joints (issue #399, ADR 0114): hair, coats, tails and straps that
//! follow the movement. Each joint of a chain is a small pendulum with a fixed
//! length: Verlet tails, a pull toward the pose, gravity, drag, wind, and
//! spheres and capsules on the body to stay out of (the rules of VRM's spring
//! bone).
//!
//! **Order:** graph, layers, foot IK, helper joints (`HLPR`, #396), springs.
//!
//! **Presentation only.** A [`Springs`] stays out of `Game::state_hash` and of
//! rollback snapshots: it follows the picture's frames, not the simulation's
//! (a distant one doesn't move at all, a console moves two chains where the
//! PC moves sixteen), so a rule that read a hair's position would differ
//! between two machines of one session.
//!
//! No allocation, and only plain `f32` arithmetic with the core's own `sqrt`:
//! the same inputs give the same joints on every target.

use crate::anim::{rd_f32, rd_u32};
use crate::math::Vec3;
use crate::math3d::{Mat34, Quat};
use crate::render3d::POSE_JOINTS;

/// `SPRG` format version.
pub const SPRG_VERSION: u8 = 1;
/// Most chains a model bakes.
pub const MAX_SPRING_CHAINS: usize = 16;
/// Most colliders a model bakes (a chain's mask has a bit for each).
pub const MAX_SPRING_COLLIDERS: usize = 32;
/// Most joints in one chain.
pub const MAX_CHAIN_JOINTS: usize = 16;
/// The step the chains move in, whatever the frame rate.
pub const SPRING_STEP: f32 = 1.0 / 60.0;
/// Most steps in one update: what is left of a longer frame is dropped, so a
/// stall costs no more than a slow frame and throws nothing.
pub const MAX_SPRING_STEPS: usize = 4;

/// Bytes of a collider in `SPRG`.
pub const COLLIDER_BYTES: usize = 32;
/// Bytes of a chain in `SPRG`, before its joints.
pub const CHAIN_BYTES: usize = 24;
/// Bytes of a joint's segment in `SPRG`.
pub const SEGMENT_BYTES: usize = 16;
pub const COLLIDER_SPHERE: u8 = 0;
pub const COLLIDER_CAPSULE: u8 = 1;
/// "No joint" (a root's parent, a sphere's second joint).
pub const NO_JOINT: u8 = 0xFF;

/// A shape on the body the chains stay out of. Offsets are in the joint's
/// space, radii in the model's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpringCollider {
    Sphere {
        joint: u8,
        offset: Vec3,
        radius: f32,
    },
    Capsule {
        joint_a: u8,
        offset_a: Vec3,
        joint_b: u8,
        offset_b: Vec3,
        radius: f32,
    },
}

/// Where a chain joint's tail is at rest: the next joint, or for the last one
/// the end the bake gave it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SpringSegment {
    /// Unit direction in the joint's space.
    pub axis: Vec3,
    /// In the model's units.
    pub length: f32,
}

/// One chain of a [`SpringRig`].
#[derive(Clone, Copy, Debug)]
pub struct SpringChain<'a> {
    /// Bit `i`: stays out of collider `i`.
    pub collider_mask: u32,
    /// Pull toward the pose, meters per second.
    pub stiffness: f32,
    /// Pull down the world, meters per second (negative floats up).
    pub gravity: f32,
    /// Share of the movement lost each step, 0..=1.
    pub drag: f32,
    /// Of every joint of the chain, against the colliders.
    pub radius: f32,
    /// Share of the pose's own movement it goes along with at once, and of the
    /// character's its drag is against, 0..=1. At 0 it trails the clip, and a
    /// steady run blows it back; at 1 a clip that already carries a coat over
    /// the legs keeps it there, and only starts, stops, turns and the wind
    /// swing it.
    pub follow: f32,
    joints: &'a [u8],
    segments: &'a [u8],
}

impl<'a> SpringChain<'a> {
    /// Its joints, root to tip; each is the parent of the next.
    pub fn joints(&self) -> &'a [u8] {
        self.joints
    }

    /// Joint `i`'s segment (`i < joints().len()`).
    pub fn segment(&self, i: usize) -> SpringSegment {
        let at = i * SEGMENT_BYTES;
        SpringSegment {
            axis: rd_vec3(self.segments, at),
            length: rd_f32(self.segments, at + 12),
        }
    }
}

fn rd_vec3(b: &[u8], at: usize) -> Vec3 {
    Vec3::new(rd_f32(b, at), rd_f32(b, at + 4), rd_f32(b, at + 8))
}

fn finite3(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

/// A model's chains and colliders: a validated view of its `SPRG` section.
///
/// The body: `u8 version, joints, colliders, chains`; a parent per skeleton
/// joint (`u8`, [`NO_JOINT`] for a root); per collider `u8 kind, joint_a,
/// joint_b, 0`, `f32 radius, offset_a*3, offset_b*3`; per chain `u8 joints,
/// follow (255: 1), 0, 0`, `u32 mask`, `f32 stiffness, gravity, drag, radius`, its joints
/// (`u8`), then per joint `f32 axis*3, length`.
#[derive(Clone, Copy, Debug)]
pub struct SpringRig<'a> {
    body: &'a [u8],
    skel_joints: usize,
    collider_count: usize,
    chain_count: usize,
}

impl<'a> SpringRig<'a> {
    /// Check a section's body against a skeleton of `skel_joints` joints.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn parse(body: &'a [u8], skel_joints: usize) -> Option<SpringRig<'a>> {
        let &[version, sj, collider_count, chain_count] = body.first_chunk::<4>()?;
        let sj = sj as usize;
        let rig = SpringRig {
            body,
            skel_joints: sj,
            collider_count: collider_count as usize,
            chain_count: chain_count as usize,
        };
        if version != SPRG_VERSION
            || sj != skel_joints
            || !(1..=POSE_JOINTS).contains(&sj)
            || rig.collider_count > MAX_SPRING_COLLIDERS
            || !(1..=MAX_SPRING_CHAINS).contains(&rig.chain_count)
            || body.len() < rig.chains_at()
        {
            return None;
        }
        if (0..sj).any(|j| body[4 + j] != NO_JOINT && body[4 + j] as usize >= j) {
            return None;
        }
        for i in 0..rig.collider_count {
            let c = &body[4 + sj + i * COLLIDER_BYTES..];
            let b_ok = match c[0] {
                COLLIDER_SPHERE => c[2] == NO_JOINT,
                COLLIDER_CAPSULE => (c[2] as usize) < sj,
                _ => false,
            };
            let radius = rd_f32(c, 4);
            if !b_ok
                || c[1] as usize >= sj
                || c[3] != 0
                || !radius.is_finite()
                || radius < 0.0
                || !finite3(rd_vec3(c, 8))
                || !finite3(rd_vec3(c, 20))
            {
                return None;
            }
        }
        // (A shift by 32 is no shift.)
        let known = ((1u64 << rig.collider_count) - 1) as u32;
        let mut taken = [false; POSE_JOINTS];
        let mut at = rig.chains_at();
        for _ in 0..rig.chain_count {
            let c = &body[at..];
            if c.len() < CHAIN_BYTES || c[2..4] != [0; 2] {
                return None;
            }
            let n = c[0] as usize;
            if !(1..=MAX_CHAIN_JOINTS).contains(&n) || c.len() < chain_bytes(n) {
                return None;
            }
            let chain = chain_at(c);
            if chain.collider_mask & !known != 0
                || !chain.gravity.is_finite()
                || !(chain.stiffness >= 0.0 && chain.stiffness.is_finite())
                || !(0.0..=1.0).contains(&chain.drag)
                || !(chain.radius >= 0.0 && chain.radius.is_finite())
            {
                return None;
            }
            for (k, &j) in chain.joints.iter().enumerate() {
                let seg = chain.segment(k);
                if j as usize >= sj
                    || core::mem::replace(&mut taken[j as usize], true)
                    || (k > 0 && body[4 + j as usize] != chain.joints[k - 1])
                    || !(0.25..=4.0).contains(&seg.axis.dot(seg.axis))
                    || !(seg.length > 0.0 && seg.length.is_finite())
                {
                    return None;
                }
            }
            at += chain_bytes(n);
        }
        (at == body.len()).then_some(rig)
    }

    fn chains_at(&self) -> usize {
        4 + self.skel_joints + self.collider_count * COLLIDER_BYTES
    }

    /// Joints of the skeleton it was baked for.
    pub fn skel_joints(&self) -> usize {
        self.skel_joints
    }

    pub fn collider_count(&self) -> usize {
        self.collider_count
    }

    pub fn chain_count(&self) -> usize {
        self.chain_count
    }

    /// Joints its chains move in all: the `N` a [`Springs`] needs for them.
    pub fn moving_joints(&self) -> usize {
        self.chains().map(|c| c.joints.len()).sum()
    }

    /// Joint `j`'s parent (`None`: a root).
    pub fn parent_of(&self, j: usize) -> Option<usize> {
        let p = *self.body.get(4 + j)?;
        (p != NO_JOINT).then_some(p as usize)
    }

    /// Collider `i`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn collider(&self, i: usize) -> Option<SpringCollider> {
        if i >= self.collider_count {
            return None;
        }
        let c = &self.body[4 + self.skel_joints + i * COLLIDER_BYTES..];
        let radius = rd_f32(c, 4);
        Some(match c[0] {
            COLLIDER_SPHERE => SpringCollider::Sphere {
                joint: c[1],
                offset: rd_vec3(c, 8),
                radius,
            },
            _ => SpringCollider::Capsule {
                joint_a: c[1],
                offset_a: rd_vec3(c, 8),
                joint_b: c[2],
                offset_b: rd_vec3(c, 20),
                radius,
            },
        })
    }

    /// Its chains, in the order a console's limit cuts them.
    pub fn chains(&self) -> impl Iterator<Item = SpringChain<'a>> + use<'a> {
        let body = self.body;
        let mut at = self.chains_at();
        (0..self.chain_count).map(move |_| {
            let chain = chain_at(&body[at..]);
            at += chain_bytes(chain.joints.len());
            chain
        })
    }
}

const fn chain_bytes(joints: usize) -> usize {
    CHAIN_BYTES + joints * (1 + SEGMENT_BYTES)
}

fn chain_at(c: &[u8]) -> SpringChain<'_> {
    let segments = CHAIN_BYTES + c[0] as usize;
    SpringChain {
        collider_mask: rd_u32(c, 4),
        stiffness: rd_f32(c, 8),
        gravity: rd_f32(c, 12),
        drag: rd_f32(c, 16),
        radius: rd_f32(c, 20),
        follow: c[1] as f32 / 255.0,
        joints: &c[CHAIN_BYTES..segments],
        segments: &c[segments..chain_bytes(c[0] as usize)],
    }
}

/// A [`Springs`] of any size, for [`crate::Renderer::pose_springs`].
pub trait SpringSim {
    /// See [`Springs::weight`].
    fn weight(&self) -> f32;
    /// [`Springs::update`] with its own [`Springs::wind`], at most
    /// `max_chains` chains.
    fn step(
        &mut self,
        rig: &SpringRig<'_>,
        joints: &mut [Mat34],
        world: &Mat34,
        dt: f32,
        max_chains: usize,
    );
}

/// One character's springs: `N` moving joints in all
/// ([`SpringRig::moving_joints`]; 8 chains of 4 are a `Springs<32>`). The game
/// owns it beside the character's graph instance, and keeps it out of its
/// state's hash (see the [module](self)). A chain that no longer fits in `N`
/// stays as posed, and so do the ones after it.
#[derive(Clone, Copy, Debug)]
pub struct Springs<const N: usize> {
    /// Each joint's tail one step ago and now, in the world.
    before: [Vec3; N],
    now: [Vec3; N],
    /// Each joint's head and segment in the pose of the last update, in the
    /// model (of the chains that `follow`).
    posed: [(Vec3, Vec3); N],
    clock: Clock,
    /// How much of the movement shows, 0..=1: fade it with the distance. At 0
    /// nothing is worked out, and the chains start again from the pose after.
    pub weight: f32,
    /// A root that moves further than this in one update (meters at the
    /// model's own scale) was moved, not walked: the chains start again from
    /// the pose instead of whipping after it. 1 m by default.
    pub teleport: f32,
    /// The wind [`crate::Renderer::pose_springs`] blows, meters per second in
    /// the world.
    pub wind: Vec3,
}

/// What a [`Springs`] knows of the time and the place.
#[derive(Clone, Copy, Debug)]
struct Clock {
    /// Where the root was drawn last.
    root: Vec3,
    /// Where it was at the step before and at the last one.
    stepped: [Vec3; 2],
    /// Seconds not stepped yet.
    left: f32,
    /// The tails hold something.
    started: bool,
}

impl<const N: usize> Default for Springs<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Springs<N> {
    pub const fn new() -> Self {
        Springs {
            before: [Vec3::ZERO; N],
            now: [Vec3::ZERO; N],
            posed: [(Vec3::ZERO, DOWN); N],
            clock: Clock {
                root: Vec3::ZERO,
                stepped: [Vec3::ZERO; 2],
                left: 0.0,
                started: false,
            },
            weight: 1.0,
            teleport: 1.0,
            wind: Vec3::ZERO,
        }
    }

    /// Start again from the pose, still, at the next update: after a cut or a
    /// turn on the spot no distance tells ([`teleport`](Self::teleport)).
    pub fn reset(&mut self) {
        self.clock.started = false;
    }

    /// Move the chains by `dt` seconds and turn their joints, and what hangs
    /// from them, in `joints`: a character's posed model-space matrices (what
    /// [`crate::Renderer::pose_joints`] gives), drawn with `world`. Only turns:
    /// no length changes.
    pub fn update(
        &mut self,
        rig: &SpringRig<'_>,
        joints: &mut [Mat34],
        world: &Mat34,
        wind: Vec3,
        dt: f32,
    ) {
        self.run(rig, joints, world, wind, dt, MAX_SPRING_CHAINS);
    }

    fn run(
        &mut self,
        rig: &SpringRig<'_>,
        joints: &mut [Mat34],
        world: &Mat34,
        wind: Vec3,
        dt: f32,
        max_chains: usize,
    ) {
        let on = self.weight > 0.0;
        if !on || joints.len() < rig.skel_joints || rig.chain_count == 0 {
            self.reset();
            return;
        }
        let axis = Vec3::new(world.m[0][0], world.m[1][0], world.m[2][0]);
        let mut body = Body {
            rig,
            world,
            scale: crate::trig::sqrt(axis.dot(axis)).max(1e-6),
            max_chains,
            colliders: [Shape::NONE; MAX_SPRING_COLLIDERS],
        };
        body.place_colliders(joints);
        let root = place(world);
        let moved = root - self.clock.root;
        let far = self.teleport * body.scale;
        if moved.dot(moved) > far * far {
            self.reset();
        }
        self.clock.root = root;
        let tails = self.clock.started.then_some((
            &mut self.before[..],
            &mut self.now[..],
            self.clock.stepped,
        ));
        body.follow(&mut self.posed, tails, joints);
        if !self.clock.started {
            self.clock.started = true;
            self.clock.left = 0.0;
            self.clock.stepped = [root; 2];
            body.step(
                &mut self.before,
                &mut self.now,
                joints,
                wind,
                None,
                Vec3::ZERO,
            );
        } else if dt > 0.0 {
            // (A `dt` that is not a number moves nothing.)
            let all = (self.clock.left + dt).min(SPRING_STEP * (MAX_SPRING_STEPS as f32 + 0.999));
            self.clock.left = all;
            while self.clock.left >= SPRING_STEP {
                self.clock.left -= SPRING_STEP;
                // Several steps in a frame are taken along the root's way in
                // it, not all from its end: 30 and 144 fps then agree.
                let to_go = moved * (self.clock.left / dt).min(1.0);
                self.clock.stepped = [self.clock.stepped[1], root - to_go];
                let went = self.clock.stepped[1] - self.clock.stepped[0];
                body.step(
                    &mut self.before,
                    &mut self.now,
                    joints,
                    wind,
                    Some(to_go),
                    went,
                );
            }
        }
        let part = self.clock.left / SPRING_STEP;
        // The picture is up to a step behind the steps: what the root moved
        // since goes with the tails, or a run would drag them a step's way.
        let [was, is] = self.clock.stepped;
        let since = root - (was + (is - was) * part);
        let weight = self.weight.min(1.0);
        body.turn(&self.before, &self.now, part, since, weight, joints);
    }
}

impl<const N: usize> SpringSim for Springs<N> {
    fn weight(&self) -> f32 {
        self.weight
    }

    fn step(
        &mut self,
        rig: &SpringRig<'_>,
        joints: &mut [Mat34],
        world: &Mat34,
        dt: f32,
        max_chains: usize,
    ) {
        self.run(rig, joints, world, self.wind, dt, max_chains);
    }
}

/// A collider in the world; a sphere's two ends are one.
#[derive(Clone, Copy)]
struct Shape {
    a: Vec3,
    b: Vec3,
    radius: f32,
}

impl Shape {
    const NONE: Shape = Shape {
        a: Vec3::ZERO,
        b: Vec3::ZERO,
        radius: 0.0,
    };

    /// The point of its axis nearest to `p`.
    fn nearest(&self, p: Vec3) -> Vec3 {
        let ab = self.b - self.a;
        let len2 = ab.dot(ab);
        if len2 < 1e-12 {
            return self.a;
        }
        self.a + ab * ((p - self.a).dot(ab) / len2).clamp(0.0, 1.0)
    }
}

/// One update's surroundings.
struct Body<'a> {
    rig: &'a SpringRig<'a>,
    world: &'a Mat34,
    /// Of `world`: lengths, radii and pulls are the model's.
    scale: f32,
    max_chains: usize,
    colliders: [Shape; MAX_SPRING_COLLIDERS],
}

fn place(m: &Mat34) -> Vec3 {
    Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
}

/// `v` at length 1 (the core's exact `sqrt`), or `other` when it has none.
fn unit_or(v: Vec3, other: Vec3) -> Vec3 {
    let len = crate::trig::sqrt(v.dot(v));
    if len > 1e-7 { v * (1.0 / len) } else { other }
}

const DOWN: Vec3 = Vec3::new(0.0, -1.0, 0.0);

// (Not generic over `N`: one copy of the code, whatever sizes a game uses.)
impl Body<'_> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn place_colliders(&mut self, joints: &[Mat34]) {
        let at = |j: u8, offset: Vec3| {
            self.world
                .transform_point(joints[j as usize].transform_point(offset))
        };
        for (i, out) in self.colliders.iter_mut().enumerate() {
            let (a, b, radius) = match self.rig.collider(i) {
                None => break,
                Some(SpringCollider::Sphere {
                    joint,
                    offset,
                    radius,
                }) => (at(joint, offset), at(joint, offset), radius),
                Some(SpringCollider::Capsule {
                    joint_a,
                    offset_a,
                    joint_b,
                    offset_b,
                    radius,
                }) => (at(joint_a, offset_a), at(joint_b, offset_b), radius),
            };
            *out = Shape {
                a,
                b,
                radius: radius * self.scale,
            };
        }
    }

    /// The chains that run, each with where its tails start in the arrays.
    fn chains(&self, room: usize) -> impl Iterator<Item = (usize, SpringChain<'_>)> {
        let mut next = 0;
        self.rig.chains().take(self.max_chains).map_while(move |c| {
            let at = next;
            next += c.joints.len();
            (next <= room).then_some((at, c))
        })
    }

    /// `tail`, `len` from `head`, out of the chain's colliders. A push moves
    /// it along the sphere of its own length, so a few are needed to get out
    /// of a steep one.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn push_out(&self, chain: &SpringChain<'_>, head: Vec3, mut tail: Vec3, len: f32) -> Vec3 {
        if chain.collider_mask == 0 {
            return tail;
        }
        for _ in 0..4 {
            let mut hit = false;
            for (i, c) in self.colliders[..self.rig.collider_count].iter().enumerate() {
                if chain.collider_mask >> i & 1 == 0 {
                    continue;
                }
                let near = c.nearest(tail);
                let d = tail - near;
                let r = c.radius + chain.radius * self.scale;
                if d.dot(d) >= r * r {
                    continue;
                }
                hit = true;
                let out = near + unit_or(d, unit_or(tail - head, DOWN)) * r;
                tail = head + unit_or(out - head, DOWN) * len;
            }
            if !hit {
                break;
            }
        }
        tail
    }

    /// Take the tails of the chains that [`follow`](SpringChain::follow) along
    /// with what the pose moved since the last update, and keep this one.
    /// `tails`: the step before's and the last one's, and the root at each.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn follow(
        &self,
        posed: &mut [(Vec3, Vec3)],
        mut tails: Option<(&mut [Vec3], &mut [Vec3], [Vec3; 2])>,
        joints: &[Mat34],
    ) {
        if self.rig.chains().all(|c| c.follow <= 0.0) {
            return;
        }
        let to_model = self.world.inverse();
        for (at, chain) in self.chains(posed.len()) {
            if chain.follow <= 0.0 {
                continue;
            }
            for (k, &j) in chain.joints.iter().enumerate() {
                let m = &joints[j as usize];
                let (head, axis) = (place(m), chain.segment(k).axis);
                let now = (head, unit_or(m.transform_dir(axis), axis));
                let was = core::mem::replace(&mut posed[at + k], now);
                let Some((before, last, roots)) = tails.as_mut() else {
                    continue;
                };
                let turn = Quat::IDENTITY
                    .nlerp(Quat::from_to(was.1, now.1), chain.follow)
                    .normalized();
                let went = was.0 + (now.0 - was.0) * chain.follow;
                for (tail, root) in [
                    (&mut before[at + k], roots[0]),
                    (&mut last[at + k], roots[1]),
                ] {
                    let from = to_model.transform_dir(*tail - root) - was.0;
                    *tail = root + self.world.transform_dir(went + turn.rotate(from));
                }
            }
        }
    }

    /// One [`SPRING_STEP`] of every chain, the root `to_go` short of where it
    /// is and having moved `went`; `None`: its tails where the pose has them,
    /// without movement.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn step(
        &self,
        before: &mut [Vec3],
        now: &mut [Vec3],
        joints: &[Mat34],
        wind: Vec3,
        to_go: Option<Vec3>,
        went: Vec3,
    ) {
        // (Worked out around the root's last place, colliders and all.)
        let ahead = to_go.unwrap_or(Vec3::ZERO);
        for (at, chain) in self.chains(now.len()) {
            let mut head = self
                .world
                .transform_point(place(&joints[chain.joints[0] as usize]));
            // How far the joints above have turned from the pose.
            let mut turned = Quat::IDENTITY;
            let pull = (DOWN * chain.gravity + wind) * (SPRING_STEP * self.scale);
            for (k, &j) in chain.joints.iter().enumerate() {
                let seg = chain.segment(k);
                let len = seg.length * self.scale;
                let posed = self
                    .world
                    .transform_dir(joints[j as usize].transform_dir(seg.axis));
                let rest = turned.rotate(unit_or(posed, DOWN));
                let (was, is) = (before[at + k] + ahead, now[at + k] + ahead);
                let to = if to_go.is_none() {
                    head + rest * len
                } else {
                    let mut free = is
                        + (is - was) * (1.0 - chain.drag)
                        + rest * (chain.stiffness * SPRING_STEP * self.scale)
                        + pull;
                    if chain.follow > 0.0 {
                        // (Its drag is then against the character that carries
                        // it, not against the still air.)
                        free = free + went * (chain.drag * chain.follow);
                    }
                    head + unit_or(free - head, rest) * len
                };
                let to = self.push_out(&chain, head, to, len);
                before[at + k] = match to_go {
                    None => to,
                    Some(_) => now[at + k],
                };
                now[at + k] = to - ahead;
                turned = Quat::from_to(rest, to - head) * turned;
                head = to;
            }
        }
    }

    /// Turn the chains' joints toward their tails, `part` of the way from the
    /// step before to the last one and `since` further.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn turn(
        &self,
        before: &[Vec3],
        now: &[Vec3],
        part: f32,
        since: Vec3,
        weight: f32,
        joints: &mut [Mat34],
    ) {
        let to_model = self.world.inverse();
        for (at, chain) in self.chains(now.len()) {
            let mut head = self
                .world
                .transform_point(place(&joints[chain.joints[0] as usize]));
            // How far the joints above turned from the pose: in the steps, and
            // (`weight` of it) as drawn.
            let mut turned = Quat::IDENTITY;
            let mut drawn = Quat::IDENTITY;
            for (k, &j) in chain.joints.iter().enumerate() {
                let j = j as usize;
                let seg = chain.segment(k);
                let len = seg.length * self.scale;
                let axis = unit_or(joints[j].transform_dir(seg.axis), seg.axis);
                let posed = turned.rotate(drawn.conjugate().rotate(axis));
                let rest = unit_or(self.world.transform_dir(posed), DOWN);
                let tail = before[at + k] + (now[at + k] - before[at + k]) * part + since;
                // (Between two steps the tail cuts the corner, and the body has
                // moved on: its length and the colliders again.)
                let tail = head + unit_or(tail - head, rest) * len;
                let tail = self.push_out(&chain, head, tail, len);
                let toward = unit_or(to_model.transform_dir(tail - head), posed);
                turned = (Quat::from_to(posed, toward) * turned).normalized();
                let shown = match weight < 1.0 {
                    true => Quat::IDENTITY.nlerp(turned, weight),
                    false => turned,
                };
                let turn = shown * drawn.conjugate();
                self.turn_below(joints, j, place(&joints[j]), turn);
                drawn = shown;
                head = tail;
            }
        }
    }

    /// Turn joint `j` and everything under it about `pivot`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn turn_below(&self, joints: &mut [Mat34], j: usize, pivot: Vec3, turn: Quat) {
        let r = Mat34::from_trs(Vec3::ZERO, turn, Vec3::ONE);
        let mut under = [false; POSE_JOINTS];
        // (Parents come before their children.)
        for i in j..self.rig.skel_joints {
            under[i] = i == j || self.rig.parent_of(i).is_some_and(|p| under[p]);
            if !under[i] {
                continue;
            }
            let at = r.transform_dir(place(&joints[i]) - pivot) + pivot;
            let mut m = r.mul(&joints[i]);
            (m.m[0][3], m.m[1][3], m.m[2][3]) = (at.x, at.y, at.z);
            joints[i] = m;
        }
    }
}
