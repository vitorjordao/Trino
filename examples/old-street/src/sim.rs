//! The walk's simulation: plain data, the same bits on every target.

use trino_core::math3d::{atan2, cos, sin, sqrt};
use trino_core::physics::{
    Aabb, CharacterController, ControllerConfig, MeshCollider, MeshInstance, MeshQuery, Solid,
    Surface, V3, raycast_solids,
};
use trino_core::scene::BakedScene;
use trino_core::vis::Cells;
use trino_core::{Button, Door, InputState, Mat34, StateHasher, Vec3};

use crate::{HINGE, LEAF_WIDTH, leaf_yaw};

/// The ground of the walkable stretch, cut from the drawn cobbles
/// (`tests/ground.rs` rebuilds it and holds it equal).
static GROUND: &[u8] = include_bytes!("ground.tcol");

/// The walk's colliders, baked from `scenes/walk-street.scene.ron`
/// (`tests/codegen.rs` rewrites them). Data, not an export: a field added to a
/// scene node leaves them readable.
static WALLS: &[u8] = include_bytes!("walk.tscn");

/// The most solids the walk has: the scene's and the door's leaf.
pub const MAX_SOLIDS: usize = 32;

/// Seconds an asked door waits before it moves: the rooms load while it does.
pub const DOOR_DELAY: f32 = 0.25;
/// Nearer than this to what it looks at, the camera rises.
const CLOSE: f32 = 1.0;

/// Where a walk starts: on the cobbles, below house A.
const SPAWN: Vec3 = Vec3::new(0.0, 1.0, -4.0);

/// Half the character's box: 0.5 m wide, 1.6 m tall.
const HALF: Vec3 = Vec3::new(0.25, 0.8, 0.25);
const SPEED: f32 = 3.0;
/// How far from the doorway a press of A moves the door.
const REACH: f32 = 2.2;

/// The mesh the ground is.
pub fn ground() -> MeshInstance<'static> {
    // The bytes are the crate's own: a bad one is a build error found by the
    // tests, never a player's.
    let mesh = MeshCollider::parse(GROUND).expect("ground.tcol");
    MeshInstance::new(mesh, Mat34::IDENTITY)
}

/// The scene's colliders but the ground, decoded once when the walk is made:
/// they never move, so they are no part of [`Sim`] nor of its hash.
#[derive(Clone, Copy)]
pub struct Walls {
    /// `(solid, blocks the camera)`, the first `n`.
    solids: [(Solid, bool); MAX_SOLIDS],
    n: usize,
}

impl Default for Walls {
    fn default() -> Self {
        Walls::load()
    }
}

impl Walls {
    pub fn load() -> Walls {
        // The bytes are the crate's own: a bad one is a build error found by
        // the tests, never a player's.
        let scene = BakedScene::parse(WALLS).expect("walk.tscn");
        let mut walls = Walls {
            solids: [(Solid::new(Aabb::EMPTY, 0), false); MAX_SOLIDS],
            n: 0,
        };
        for i in 0..scene.node_count() {
            let node = scene.node(i);
            let Some(solid) = node.collider.and_then(|c| c.world_solid(&node.matrix)) else {
                continue;
            };
            // The invisible edges of the street stop the character, not the
            // eye.
            walls.solids[walls.n] = (solid, !node.has_tag("bounds"));
            walls.n += 1;
        }
        walls
    }

    fn iter(&self) -> impl Iterator<Item = (Solid, bool)> + '_ {
        self.solids[..self.n].iter().copied()
    }
}

/// The door leaf's collider: the box around it where it is.
pub fn leaf_solid(amount: f32) -> Solid {
    let yaw = leaf_yaw(amount);
    let tip = HINGE + Vec3::new(cos(yaw), 0.0, -sin(yaw)) * LEAF_WIDTH;
    let pad = 0.035;
    let lo = Vec3::new(HINGE.x.min(tip.x) - pad, HINGE.y, HINGE.z.min(tip.z) - pad);
    let hi = Vec3::new(
        HINGE.x.max(tip.x) + pad,
        HINGE.y + 2.1,
        HINGE.z.max(tip.z) + pad,
    );
    Solid::new(Aabb::new(lo, hi), 1)
}

/// What the walk is at a frame.
#[derive(Clone, Copy, Debug)]
pub struct Sim {
    pub body: CharacterController<f32>,
    /// The camera's yaw: 0 looks up the street (+z).
    pub cam_yaw: f32,
    /// The character's yaw.
    pub facing: f32,
    /// Seconds for the character's clips.
    pub walk_time: f32,
    pub moving: bool,
    /// House A's door, moved by [`Door::step`].
    pub door: Door,
    pub door_wanted: bool,
    a_held: bool,
    pub frame: u32,
}

impl Default for Sim {
    fn default() -> Self {
        Sim::new()
    }
}

impl Sim {
    pub fn new() -> Sim {
        let mut cfg = ControllerConfig::new(V3::from(HALF), 20.0, 25.0);
        cfg.step_height = 0.3;
        cfg.snap_down = 0.3;
        Sim {
            body: CharacterController::new(cfg, V3::from(SPAWN)),
            cam_yaw: 0.0,
            facing: 0.0,
            walk_time: 0.0,
            moving: false,
            door: Door::new(0, false, 3.0),
            door_wanted: false,
            a_held: false,
            frame: 0,
        }
    }

    /// The character's feet.
    pub fn feet(&self) -> Vec3 {
        Vec3::from(self.body.pos) - Vec3::new(0.0, HALF.y, 0.0)
    }

    /// The body is beside the doorway.
    pub fn near_door(&self) -> bool {
        let d = Vec3::from(self.body.pos) - Vec3::new(HINGE.x, HINGE.y + HALF.y, HINGE.z - 0.55);
        d.x * d.x + d.z * d.z < REACH * REACH && d.y.abs() < 1.0
    }

    /// The leaf, `amount` open, would be in the body.
    fn touches(&self, amount: f32) -> bool {
        let pos = Vec3::from(self.body.pos);
        let half = Vec3::from(self.body.cfg.half);
        leaf_solid(amount)
            .aabb
            .overlaps(&Aabb::new(pos - half, pos + half))
    }

    /// The body is where the leaf swings: a shut would catch it.
    fn in_swing(&self) -> bool {
        let p = Vec3::from(self.body.pos);
        p.x > HINGE.x - HALF.x - 0.1
            && p.x < HINGE.x + LEAF_WIDTH + HALF.x
            && p.z > HINGE.z - LEAF_WIDTH - HALF.z - 0.1
            && p.z < HINGE.z + 0.2 + HALF.z
    }

    /// Advance by one frame on the walk's colliders and `ground`.
    pub fn update(
        &mut self,
        input: &InputState,
        dt: f32,
        ground: &dyn MeshQuery<f32>,
        walls: &Walls,
    ) {
        // The camera turns by the right stick or the shoulders.
        let turn = input.right_stick.x + f32::from(input.is_down(Button::R))
            - f32::from(input.is_down(Button::L));
        self.cam_yaw += turn * 2.0 * dt;

        let (s, c) = (sin(self.cam_yaw), cos(self.cam_yaw));
        let (x, y) = (input.stick.x, input.stick.y);
        // Forward is (sin, cos), right is (cos, -sin).
        let mut dir = Vec3::new(s * y + c * x, 0.0, c * y - s * x);
        let len = sqrt(dir.x * dir.x + dir.z * dir.z);
        if len > 1.0 {
            dir = dir * (1.0 / len);
        }
        self.moving = len > 0.1;
        if self.moving {
            self.facing = atan2(dir.x, dir.z);
            // Walking on, the camera settles behind; walking back or across
            // it stays, or the stick's meaning would turn under the thumb.
            if y > 0.5 {
                let off = wrap(self.facing - self.cam_yaw);
                let step = (1.2 * dt).min(off.abs());
                self.cam_yaw += if off < 0.0 { -step } else { step };
            }
            self.walk_time += dt;
        } else {
            self.walk_time += dt;
            dir = Vec3::ZERO;
        }
        self.cam_yaw = wrap(self.cam_yaw);

        let a = input.is_down(Button::A);
        if a && !self.a_held && self.near_door() && !(self.door_wanted && self.in_swing()) {
            self.door_wanted = !self.door_wanted;
            self.door.ask(self.door_wanted);
        }
        self.a_held = a;
        // The simulation's door owns no portal: a host sets the drawn one.
        // The leaf is solid, so it waits while the body is where it would go:
        // moved into it, the body would be put on top of it.
        let mut door = self.door;
        door.step(dt, DOOR_DELAY, &mut Cells::<1>::default());
        if door.amount() == self.door.amount() || !self.touches(door.amount()) {
            self.door = door;
        }

        self.body.vel.x = dir.x * SPEED;
        self.body.vel.z = dir.z * SPEED;
        let mut solids = [Solid::new(Aabb::EMPTY, 0); MAX_SOLIDS];
        let n = self.walls(walls, &mut solids);
        let mut surfaces = [Surface::from(&Solid::new(Aabb::EMPTY, 0)); MAX_SOLIDS];
        for (to, from) in surfaces.iter_mut().zip(&solids[..n]) {
            *to = Surface::from(from);
        }
        self.body.step(dt, &surfaces[..n], &[ground]);
        self.frame += 1;
    }

    /// Every solid the body walks against, the door's leaf where it is;
    /// returns how many.
    pub fn walls(&self, walls: &Walls, out: &mut [Solid]) -> usize {
        let leaf = leaf_solid(self.door.amount());
        let all = walls.iter().map(|s| s.0).chain(Some(leaf));
        let mut n = 0;
        for (slot, solid) in out.iter_mut().zip(all) {
            *slot = solid;
            n += 1;
        }
        n
    }

    /// The solids the eye stops at; returns how many.
    pub fn camera_solids(&self, walls: &Walls, out: &mut [Solid]) -> usize {
        let leaf = leaf_solid(self.door.amount());
        let walls = walls.iter().filter(|s| s.1).map(|s| s.0);
        let mut n = 0;
        for (slot, solid) in out.iter_mut().zip(walls.chain(Some(leaf))) {
            *slot = solid;
            n += 1;
        }
        n
    }

    /// The eye and what it looks at: behind the character, no further than
    /// the first wall or rise of the ground.
    pub fn camera(&self, ground: &MeshInstance, solids: &[Solid]) -> (Vec3, Vec3) {
        let target = Vec3::from(self.body.pos) + Vec3::new(0.0, 0.45, 0.0);
        let forward = Vec3::new(sin(self.cam_yaw), 0.0, cos(self.cam_yaw));
        let want = target - forward * 3.4 + Vec3::new(0.0, 0.9, 0.0);
        let back = want - target;
        let full = sqrt(back.dot(back));
        let dir = back * (1.0 / full);
        let mut reach = full;
        if let Some(h) = raycast_solids(target, dir, reach, u16::MAX, solids) {
            reach = h.t;
        }
        if let Some(h) = ground.raycast(target, dir, reach) {
            reach = h.t;
        }
        if reach < full {
            // Never past what stopped it, however close that is: the eye
            // would leave the room's cell through the wall.
            reach = (reach - 0.15).max(0.05);
        }
        let mut eye = target + dir * reach;
        // That close, it looks over the character's head, not from inside it.
        eye.y += (CLOSE - reach).max(0.0) * 0.8;
        (eye, target)
    }

    /// What decides later frames. The controller's slide state is private and
    /// left out: no slope here is steep enough to set it.
    pub fn write_hash(&self, h: &mut StateHasher) {
        h.vec3(self.body.pos.into())
            .vec3(self.body.vel.into())
            .bool(self.body.on_ground)
            .f32(self.cam_yaw)
            .f32(self.facing)
            .f32(self.walk_time)
            .bool(self.door_wanted)
            .bool(self.a_held)
            .u8(self.door.state() as u8)
            .f32(self.door.amount())
            .f32(self.door.waited())
            .u32(self.frame);
    }
}

/// `a` in -pi..pi.
pub(crate) fn wrap(a: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    if a > PI {
        a - 2.0 * PI
    } else if a < -PI {
        a + 2.0 * PI
    } else {
        a
    }
}
