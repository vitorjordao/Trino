//! What the recorded walk does not try: the door with a body where its leaf
//! goes, and the camera with the character's back to each wall of the room.

use old_street::bot::toward;
use old_street::{MAX_SOLIDS, Sim, Walls, ground};
use trino_core::physics::{Aabb, MeshInstance, Solid, V3, raycast_solids};
use trino_core::{Button, InputState, Vec3};

const DT: f32 = 1.0 / 60.0;
/// The room's floor, and the top step's.
const FLOOR: f32 = 1.864;
/// The room's wall faces: x, then z.
const ROOM_X: (f32, f32) = (3.3, 9.0);
const ROOM_Z: (f32, f32) = (3.0, 9.0);

/// A character standing at (x, z), its feet at `floor`.
fn at(ground: &MeshInstance, x: f32, z: f32, floor: f32) -> Sim {
    let mut sim = Sim::new();
    sim.body.pos = V3::new(x, floor + 0.85, z);
    for _ in 0..30 {
        sim.update(&InputState::default(), DT, ground, &Walls::load());
    }
    assert!(sim.body.on_ground, "not standing at {x}, {z}");
    sim
}

fn press_a(sim: &mut Sim, ground: &MeshInstance) {
    let mut input = InputState::default();
    input.set(Button::A, true);
    sim.update(&input, DT, ground, &Walls::load());
    sim.update(&InputState::default(), DT, ground, &Walls::load());
}

/// `frames` of walking toward (x, z), the feet never above `top`.
fn walk(sim: &mut Sim, ground: &MeshInstance, x: f32, z: f32, frames: u32, top: f32) {
    for frame in 0..frames {
        let mut input = InputState::default();
        input.stick = toward(sim, x, z).0;
        sim.update(&input, DT, ground, &Walls::load());
        let feet = sim.feet();
        assert!(
            feet.y < top,
            "frame {frame}: lifted to {feet:?}, the door {} open",
            sim.door.amount()
        );
    }
}

#[test]
fn the_door_waits_for_a_body_in_its_way_and_never_lifts_it() {
    let ground = ground();
    // Inside, by the shut door, where its leaf swings.
    let mut sim = at(&ground, 3.9, 7.5, FLOOR);
    press_a(&mut sim, &ground);
    let stand = FLOOR + 0.05;
    walk(&mut sim, &ground, 3.9, 7.5, 120, stand);
    assert!(sim.door.amount() < 1.0, "the leaf went through the body");
    walk(&mut sim, &ground, 4.4, 6.0, 120, stand);
    assert_eq!(sim.door.amount(), 1.0, "the door never finished");

    // Shut it from the top step, and walk into the doorway as it moves.
    walk(&mut sim, &ground, 4.4, 7.45, 90, stand);
    walk(&mut sim, &ground, 2.2, 7.45, 90, stand);
    press_a(&mut sim, &ground);
    walk(&mut sim, &ground, 3.6, 7.5, 180, stand);
}

#[test]
fn the_camera_stays_in_the_room_with_its_back_to_each_wall() {
    use core::f32::consts::{FRAC_PI_2, PI};
    let ground = ground();
    let walls = [
        ("east", ROOM_X.1 - 0.26, 6.0, -FRAC_PI_2),
        ("south", 6.0, ROOM_Z.0 + 0.26, 0.0),
        ("north", 6.0, ROOM_Z.1 - 0.26, PI),
        ("front", ROOM_X.0 + 0.26, 5.0, FRAC_PI_2),
    ];
    for (wall, x, z, yaw) in walls {
        let mut sim = at(&ground, x, z, FLOOR);
        sim.cam_yaw = yaw;
        let mut solids = [Solid::new(Aabb::EMPTY, 0); MAX_SOLIDS];
        let n = sim.camera_solids(&Walls::load(), &mut solids);
        let (eye, target) = sim.camera(&ground, &solids[..n]);
        assert!(
            eye.x > ROOM_X.0 && eye.x < ROOM_X.1 && eye.z > ROOM_Z.0 && eye.z < ROOM_Z.1,
            "{wall}: the eye left the room: {eye:?}"
        );
        let way: Vec3 = eye - target;
        let far = way.dot(way).sqrt();
        let hit = raycast_solids(target, way * (1.0 / far), far, u16::MAX, &solids[..n]);
        assert!(hit.is_none(), "{wall}: a wall hides the character");
        // From over its head, not from inside it.
        let head = sim.feet().y + 1.6;
        assert!(eye.y > head, "{wall}: eye {eye:?}, head at {head}");
    }
}

#[test]
fn every_wall_of_the_walk_fits_the_simulation() {
    let sim = Sim::new();
    let mut solids = [Solid::new(Aabb::EMPTY, 0); MAX_SOLIDS];
    // `walls` stops at the array's end: a full one dropped something.
    assert!(sim.walls(&Walls::load(), &mut solids) < MAX_SOLIDS);
}
