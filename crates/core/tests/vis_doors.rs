//! Doors, the exterior as a cell, turned cells and the crossing of a doorway
//! (issue #377, ADR 0133).

use trino_core::math::{Color, Vec2, Vec3};
use trino_core::math3d::Mat34;
use trino_core::render3d::Fog;
use trino_core::scene::{SceneNode, Tags};
use trino_core::vis::NO_CELL;
use trino_core::vis::{NO_TURN, blend_env};
use trino_core::{
    Camera3, CellEnv, CellGroups, Cells, Door, DoorEvent, DoorState, GroupId, LoadState, Lods,
    ModelParams, Platform, StateHasher, VisFlags, VisVolume,
};
use trino_core::{Caps, Entity, EntityStore, Material, ModelId, Renderer, SpriteId};
use trino_core::{SpriteParams, Transform3};

const SCREEN: Vec2 = Vec2::new(320.0, 240.0);
/// cos and sin of 30 degrees, as a node turned about Y has them: its local X
/// axis is `(cos, 0, -sin)`.
const TURN_30: [f32; 2] = [0.866_025_4, -0.5];

/// A point of a house turned by `turn` about the origin.
fn turned(turn: [f32; 2], x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x * turn[0] - z * turn[1], y, x * turn[1] + z * turn[0])
}

const STREET: u8 = 0;
const HALL: u8 = 1;
const ROOM: u8 = 2;

/// The street (the exterior), a hall at x 0..4 and a room at x 4..8, both
/// 4 m deep about z = 0, the front door in the hall's x = 0 wall and an open
/// doorway between hall and room; all turned by `turn`.
fn house(turn: [f32; 2], door: VisFlags) -> Cells<4> {
    let flags = VisFlags(if turn == NO_TURN { 0 } else { VisFlags::TURNED });
    let room = |x: f32| {
        let half = Vec3::new(2.0, 1.5, 2.0);
        (
            turned(turn, x, 1.5, 0.0),
            turn,
            VisVolume::Room { half, flags },
        )
    };
    let portal = |x: f32, a, b, extra: u8| {
        let half = Vec3::new(0.125, 1.0, 0.5);
        let flags = VisFlags(flags.0 | extra);
        let v = VisVolume::Opening { half, a, b, flags };
        (turned(turn, x, 1.0, 0.0), turn, v)
    };
    let street = VisVolume::Room {
        half: Vec3::new(1.0, 1.0, 1.0),
        flags: VisFlags(VisFlags::EXTERIOR),
    };
    Cells::from_placed([
        (Vec3::ZERO, NO_TURN, street),
        room(2.0),
        room(6.0),
        portal(0.0, HALL, STREET, door.0),
        portal(4.0, HALL, ROOM, 0),
    ])
}

fn closed() -> VisFlags {
    VisFlags(VisFlags::CLOSED)
}

fn camera(turn: [f32; 2], from: (f32, f32), to: (f32, f32)) -> Camera3 {
    Camera3 {
        eye: turned(turn, from.0, 1.0, from.1),
        target: turned(turn, to.0, 1.0, to.1),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    }
}

fn bits(cells: &[u8]) -> u64 {
    cells.iter().fold(0, |m, &c| m | 1 << c)
}

#[test]
fn a_shut_door_hides_and_reaches_nothing() {
    let mut c = house(NO_TURN, closed());
    let from_street = camera(NO_TURN, (-5.0, 0.0), (5.0, 0.0));
    assert_eq!(c.visible(&from_street, SCREEN), bits(&[STREET]));
    assert_eq!(c.neighbors(bits(&[STREET])), 0);
    // The street from inside, the same way.
    let from_hall = camera(NO_TURN, (2.0, 0.0), (-5.0, 0.0));
    assert_eq!(c.visible(&from_hall, SCREEN), bits(&[HALL]));
    assert_eq!(c.open(0), 0.0);

    // The least of an opening is an opening.
    c.set_open(0, 0.001);
    assert_eq!(c.visible(&from_street, SCREEN), bits(&[STREET, HALL, ROOM]));
    assert_eq!(c.visible(&from_hall, SCREEN), bits(&[STREET, HALL]));
    assert!(c.open(0) > 0.0);
    c.set_open(0, 0.0);
    assert_eq!(c.visible(&from_street, SCREEN), bits(&[STREET]));
    // Looking away from an open door, the street does not show the house.
    c.set_open(0, 1.0);
    let away = camera(NO_TURN, (-5.0, 0.0), (-10.0, 0.0));
    assert_eq!(c.visible(&away, SCREEN), bits(&[STREET]));
}

#[test]
fn a_shut_door_loads_what_is_behind_it_only_from_near() {
    let mut c = house(NO_TURN, closed());
    let eye = |x: f32| Vec3::new(x, 1.0, 0.0);
    // No preload distance: nothing, even against the door.
    c.set_preload(0, 0.0);
    assert_eq!(c.neighbors_near(bits(&[STREET]), eye(-0.2)), 0);
    // 8 m, as a level starts with.
    c.set_preload(0, 8.0);
    assert_eq!(c.neighbors_near(bits(&[STREET]), eye(-8.0)), bits(&[HALL]));
    assert_eq!(c.neighbors_near(bits(&[STREET]), eye(-8.5)), 0);
    assert_eq!(c.neighbors(bits(&[STREET])), 0, "still shut");
}

#[test]
fn a_turned_house_puts_each_point_in_its_room() {
    let c = house(TURN_30, closed());
    assert_eq!(c.exterior(), Some(STREET));
    for (x, z, cell) in [
        (0.1, -1.9, HALL),
        (3.9, 1.9, HALL),
        (4.1, -1.9, ROOM),
        (7.9, 1.9, ROOM),
        (-0.2, 0.0, STREET),
        (8.2, 0.0, STREET),
        (2.0, 2.1, STREET),
        (6.0, -2.1, STREET),
    ] {
        let p = turned(TURN_30, x, 1.0, z);
        assert_eq!(c.cell_of(p), Some(cell), "({x}, {z})");
    }
    // The world box of the turned hall would hold this point of the street.
    let p = turned(TURN_30, 1.0, 1.0, 2.5);
    assert_eq!(c.cell_of(p), Some(STREET));
    // And it sees through its turned doors.
    let mut c = c;
    c.set_open(0, 1.0);
    let from_street = camera(TURN_30, (-5.0, 0.0), (5.0, 0.0));
    assert_eq!(c.visible(&from_street, SCREEN), bits(&[STREET, HALL, ROOM]));
}

#[test]
fn the_crossing_of_a_doorway_goes_from_one_cell_to_the_other() {
    for turn in [NO_TURN, TURN_30] {
        let mut c = house(turn, closed());
        let at = |x: f32, z: f32| turned(turn, x, 1.0, z);
        assert_eq!(c.crossing(at(-0.2, 0.0), 1.0), None, "shut");
        c.set_open(0, 1.0);
        // The front door joins the hall (a) to the street (b).
        for (x, want) in [
            (-0.9, 0.95),
            (-0.5, 0.75),
            (0.0, 0.5),
            (0.5, 0.25),
            (0.9, 0.05),
        ] {
            let (a, b, t) = c.crossing(at(x, 0.0), 1.0).expect("in the doorway");
            assert_eq!((a, b), (HALL, STREET));
            assert!((t - want).abs() < 1e-4, "{x}: {t}");
        }
        // Between the rooms: a (hall) is at the low x.
        let (a, b, t) = c.crossing(at(4.25, 0.25), 1.0).expect("inner door");
        assert_eq!((a, b), (HALL, ROOM));
        assert!((t - 0.625).abs() < 1e-4, "{t}");
        assert_eq!(c.crossing(at(-1.5, 0.0), 1.0), None, "too far");
        assert_eq!(c.crossing(at(0.0, 2.0), 1.0), None, "far beside it");
    }
}

/// 0.3 m from the wall, a walk from in front of the doorway to well beside it
/// passes from the blend to the hall's own without a jump.
#[test]
fn the_crossing_fades_beside_the_doorway() {
    for turn in [NO_TURN, TURN_30] {
        let mut c = house(turn, closed());
        c.set_open(0, 1.0);
        let t = |z: f32| {
            let eye = turned(turn, 0.3, 1.0, z);
            c.crossing(eye, 1.0).map_or(0.0, |(_, _, t)| t)
        };
        assert!((t(0.0) - 0.35).abs() < 1e-4, "{}", t(0.0));
        assert_eq!(t(2.0), 0.0);
        let mut last = t(0.0);
        for i in 1..=200 {
            let now = t(i as f32 * 0.01);
            assert!(now <= last + 1e-5, "{i}: {last} then {now}");
            assert!(last - now < 0.005, "{i}: {last} then {now}");
            last = now;
        }
    }
}

#[test]
fn an_environment_blends_across_a_doorway() {
    let street = CellEnv {
        ambient: 0.75,
        ambient_color: Color::rgb(200, 200, 200),
        fog: Fog {
            color: Color::rgb(100, 100, 100),
            near: 10.0,
            far: 50.0,
        },
        exposure: 0.0,
    };
    let room = CellEnv {
        ambient: 0.25,
        ambient_color: Color::rgb(100, 100, 100),
        fog: Fog::NONE,
        exposure: -1.0,
    };
    assert_eq!(blend_env(&street, &room, 0.0), street);
    assert_eq!(blend_env(&street, &room, 1.0), room);
    let half = blend_env(&street, &room, 0.5);
    assert_eq!((half.ambient, half.exposure), (0.5, -0.5));
    assert_eq!(half.ambient_color, Color::rgb(150, 150, 150));
    // The room's fog fades out by moving off, never in from the eye.
    assert!(half.fog.enabled() && half.fog.near > 10.0 && half.fog.far > 50.0);
    let clear = CellEnv {
        fog: Fog::NONE,
        ..street
    };
    assert!(!blend_env(&clear, &room, 0.5).fog.enabled());
}

/// Groups are ready `delay` frames after they are asked for.
struct Slow {
    delay: u32,
    asked: Vec<(GroupId, u32)>,
    frame: u32,
    lines: std::cell::RefCell<Vec<String>>,
}

impl Slow {
    fn new(delay: u32) -> Slow {
        Slow {
            delay,
            asked: Vec::new(),
            frame: 0,
            lines: Default::default(),
        }
    }
}

impl Platform for Slow {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, line: &str) {
        self.lines.borrow_mut().push(line.into());
    }
    fn load_group(&mut self, g: GroupId) -> LoadState {
        if !self.asked.iter().any(|a| a.0 == g) {
            self.asked.push((g, self.frame));
        }
        self.group_state(g)
    }
    fn unload_group(&mut self, g: GroupId) {
        self.asked.retain(|a| a.0 != g);
    }
    fn group_state(&self, g: GroupId) -> LoadState {
        match self.asked.iter().find(|a| a.0 == g) {
            Some(a) if self.frame >= a.1 + self.delay => LoadState::Ready,
            Some(_) => LoadState::Loading { progress: 50 },
            None => LoadState::Unloaded,
        }
    }
}

struct Walk {
    cells: Cells<4>,
    groups: CellGroups<4>,
    platform: Slow,
    door: Door,
}

const DT: f32 = 1.0 / 30.0;

impl Walk {
    fn new(delay: u32, limit: f32) -> Walk {
        let cells = house(NO_TURN, closed());
        let mut groups = CellGroups::new(CellGroups::<4>::linger_for(1.0, 30.0));
        groups.add(HALL, GroupId::from_name("hall"));
        groups.add(ROOM, GroupId::from_name("room"));
        Walk {
            cells,
            groups,
            platform: Slow::new(delay),
            door: Door::new(0, false, limit),
        }
    }

    /// One frame with the eye at `x` on the street's axis, looking in.
    fn frame(&mut self, x: f32) -> (DoorEvent, u64) {
        self.platform.frame += 1;
        let event = self
            .door
            .update(DT, &mut self.cells, &self.groups, &self.platform);
        let cam = camera(NO_TURN, (x, 0.0), (x + 5.0, 0.0));
        let visible = self.cells.visible(&cam, SCREEN);
        self.groups
            .stream_at(&mut self.platform, &self.cells, visible, cam.eye);
        (event, visible)
    }
}

#[test]
fn far_from_a_shut_door_nothing_loads_and_nothing_shows() {
    let mut w = Walk::new(2, 2.0);
    for _ in 0..60 {
        assert_eq!(w.frame(-20.0).1, bits(&[STREET]));
    }
    assert!(w.platform.asked.is_empty());
}

#[test]
fn walking_to_a_door_at_full_speed_never_shows_an_empty_room() {
    // 6 m/s towards the door, asking it to open at 2 m; a load takes half a
    // second, less than the 6 m of preload left take to walk.
    let mut w = Walk::new(15, 2.0);
    let mut x = -20.0f32;
    let mut events = Vec::new();
    while x < -0.5 {
        if x > -2.0 {
            w.door.ask(true);
        }
        let (event, visible) = w.frame(x);
        if visible & bits(&[HALL]) != 0 {
            assert!(w.groups.ready(&w.platform, visible), "empty room at {x}");
        }
        events.push(event);
        x += 6.0 * DT;
    }
    // It stands at the door until it is open.
    for _ in 0..30 {
        events.push(w.frame(-0.5).0);
    }
    assert!(events.contains(&DoorEvent::Opened) && !events.contains(&DoorEvent::TimedOut));
    assert_eq!(w.door.state(), DoorState::Open);
    assert_eq!(w.door.angle(0.0, 90.0), 90.0);
}

#[test]
fn a_door_that_waits_too_long_opens_covered() {
    // The rooms take 3 s; the door waits 0.5 s.
    let mut w = Walk::new(90, 0.5);
    w.door.ask(true);
    let mut timed_out = 0;
    for frame in 1..=90 {
        let (event, visible) = w.frame(-2.0);
        if event == DoorEvent::TimedOut {
            timed_out += 1;
            assert!((15..=17).contains(&frame), "at {frame}");
        }
        if timed_out == 0 {
            assert_eq!(visible, bits(&[STREET]), "shut while it waits");
            assert!(!w.door.covered());
        } else {
            assert!(w.door.covered(), "frame {frame}");
        }
    }
    assert_eq!(timed_out, 1);
    w.frame(-2.0);
    w.frame(-2.0);
    assert!(!w.door.covered(), "the rooms are there");
    let lines = w.platform.lines.borrow();
    assert_eq!(*lines, ["door: portal 0 opens before its rooms are loaded"]);
}

#[test]
fn a_door_shuts_before_the_room_goes_and_the_room_lingers() {
    let mut w = Walk::new(1, 2.0);
    w.door.ask(true);
    for _ in 0..30 {
        w.frame(-2.0);
    }
    assert_eq!(w.door.state(), DoorState::Open);
    w.door.ask(false);
    let mut closed_at = None;
    for frame in 0..30 {
        let (event, visible) = w.frame(-2.0);
        if event == DoorEvent::Closed {
            closed_at = Some(frame);
            assert_eq!(visible, bits(&[STREET]));
        } else if closed_at.is_none() {
            assert!(visible & bits(&[HALL]) != 0, "seen until it is shut");
        }
    }
    assert!(closed_at.is_some_and(|f| f >= 13), "{closed_at:?}");
    // Walking away, past the preload: the groups stay the linger, then go.
    for _ in 0..30 {
        w.frame(-20.0);
    }
    assert!(!w.platform.asked.is_empty(), "lingering");
    w.frame(-20.0);
    assert!(w.platform.asked.is_empty());
}

fn node(matrix: Mat34, vis: VisVolume) -> SceneNode {
    SceneNode {
        name: "v",
        tags: Tags::List(&[]),
        matrix,
        model: None,
        params: ModelParams::DEFAULT,
        anim: None,
        collider: None,
        lod: Lods::NONE,
        sound: None,
        cell: NO_CELL,
        vis: Some(vis),
        glow: None,
        character: None,
        access: None,
        surfaces: None,
        light: 0,
        mask: None,
    }
}

#[test]
fn a_node_turned_by_thirty_degrees_turns_its_volume() {
    // From a real matrix, as a loaded scene has it: not from a written turn.
    let turn = std::f32::consts::FRAC_PI_6;
    let matrix = Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, turn, 0.0),
        Vec3::ONE,
        turned(TURN_30, 2.0, 1.5, 0.0),
    );
    let room = VisVolume::Room {
        half: Vec3::new(2.0, 1.5, 2.0),
        flags: VisFlags(VisFlags::TURNED),
    };
    let c: Cells<4> = Cells::from_nodes([node(matrix, room)]);
    for (x, z, inside) in [(0.1, -1.9, true), (3.9, 1.9, true), (2.0, 2.1, false)] {
        let p = turned(TURN_30, x, 1.0, z);
        assert_eq!(c.cell_of(p).is_some(), inside, "({x}, {z})");
    }
    // The world box would hold this one.
    assert_eq!(c.cell_of(turned(TURN_30, 1.0, 1.0, 2.5)), None);
}

#[test]
fn an_oblique_view_of_a_doorway_does_not_see_past_it() {
    for turn in [NO_TURN, TURN_30] {
        let mut c = house(turn, closed());
        c.set_open(0, 1.0);
        // Through the front door from far to the side: the hall, and the
        // inner door (on screen) is not behind the front one.
        let slant = camera(turn, (-2.0, -4.0), (0.0, 0.0));
        assert_eq!(c.visible(&slant, SCREEN), bits(&[STREET, HALL]));
    }
}

/// [`house`] with walls `WALL` thick: the hall at x 0..4, the room from
/// 4.3, each portal filling its wall, turned by `turn`.
fn thick_house(turn: [f32; 2]) -> Cells<4> {
    let flags = VisFlags(if turn == NO_TURN { 0 } else { VisFlags::TURNED });
    let room = |x: f32| {
        let half = Vec3::new(2.0, 1.5, 2.0);
        (
            turned(turn, x, 1.5, 0.0),
            turn,
            VisVolume::Room { half, flags },
        )
    };
    let portal = |x: f32, a, b| {
        let half = Vec3::new(0.15, 1.0, 0.5);
        let v = VisVolume::Opening { half, a, b, flags };
        (turned(turn, x, 1.0, 0.0), turn, v)
    };
    let street = VisVolume::Room {
        half: Vec3::ONE,
        flags: VisFlags(VisFlags::EXTERIOR),
    };
    Cells::from_placed([
        (Vec3::ZERO, NO_TURN, street),
        room(2.0),
        room(6.3),
        portal(-0.15, HALL, STREET),
        portal(4.15, HALL, ROOM),
    ])
}

#[test]
fn an_eye_in_a_doorway_between_two_boxes_is_not_in_the_street() {
    for turn in [NO_TURN, TURN_30] {
        let c = thick_house(turn);
        // In the wall between the rooms, looking on: no room vanishes.
        let on = camera(turn, (4.15, 0.0), (8.0, 0.0));
        let seen = c.visible(&on, SCREEN);
        assert_eq!(seen & bits(&[HALL, ROOM]), bits(&[HALL, ROOM]), "{seen:b}");
        // In the front door, looking out: the hall is still there.
        let out = camera(turn, (-0.1, 0.0), (-5.0, 0.0));
        let seen = c.visible(&out, SCREEN);
        assert_eq!(seen & bits(&[STREET, HALL]), bits(&[STREET, HALL]));
    }
}

#[test]
fn a_door_that_shuts_on_an_eye_in_it_hides_neither_side() {
    for turn in [NO_TURN, TURN_30] {
        let mut c = thick_house(turn);
        // The inner door, shut on an eye in the wall that looks back at the
        // hall, and the front door shut on one that looks in.
        c.set_open(1, 0.0);
        let back = camera(turn, (4.05, 0.0), (0.0, 0.0));
        let seen = c.visible(&back, SCREEN);
        assert_eq!(seen & bits(&[HALL, ROOM]), bits(&[HALL, ROOM]), "{seen:b}");
        c.set_open(0, 0.0);
        let front = camera(turn, (-0.05, 0.0), (5.0, 0.0));
        let seen = c.visible(&front, SCREEN);
        assert_eq!(seen & bits(&[HALL]), bits(&[HALL]), "{seen:b}");
        // And it opens no other: the room behind the inner door stays shut.
        assert_eq!(seen & bits(&[ROOM]), 0, "{seen:b}");
    }
}

#[test]
fn a_doorway_nearer_than_the_near_plane_is_not_behind() {
    let mut c = house(NO_TURN, closed());
    c.set_open(0, 1.0);
    let cam = Camera3 {
        near: 1.0,
        ..camera(NO_TURN, (-0.15, 0.0), (5.0, 0.0))
    };
    assert_eq!(c.visible(&cam, SCREEN) & bits(&[HALL]), bits(&[HALL]));
}

#[test]
fn more_doors_than_the_search_holds_open_only_what_is_open() {
    // A hall with 34 open doorways on its far wall and one shut.
    let (half, flags) = (Vec3::new(2.0, 1.5, 2.0), VisFlags::NONE);
    let room = |x: f32, z: f32, h: Vec3| {
        let v = VisVolume::Room { half: h, flags };
        (Vec3::new(x, 1.5, z), NO_TURN, v)
    };
    let mut volumes = vec![room(2.0, 0.0, half)];
    let mut portals = Vec::new();
    const ROOMS: u8 = 35;
    for i in 1..=ROOMS {
        let z = -1.75 + i as f32 * 0.097;
        volumes.push(room(100.0 + i as f32 * 5.0, z, half));
        let flags = if i == ROOMS { closed() } else { flags };
        let v = VisVolume::Opening {
            half: Vec3::new(0.05, 1.0, 0.04),
            a: 0,
            b: i,
            flags,
        };
        portals.push((Vec3::new(4.0, 1.0, z), NO_TURN, v));
    }
    let cam = camera(NO_TURN, (0.5, 0.0), (5.0, 0.0));
    // With no exterior, as before: everything.
    let c: Cells<40> = Cells::from_placed(volumes.iter().chain(&portals).copied());
    assert_eq!(c.visible(&cam, SCREEN), u64::MAX);
    let outside = VisVolume::Room {
        half: Vec3::ONE,
        flags: VisFlags(VisFlags::EXTERIOR),
    };
    volumes.push((Vec3::new(0.0, 100.0, 0.0), NO_TURN, outside));
    let c: Cells<40> = Cells::from_placed(volumes.into_iter().chain(portals));
    let seen = c.visible(&cam, SCREEN);
    assert_eq!(seen, (1u64 << ROOMS) - 1, "{seen:b}");
}

#[test]
fn the_street_loads_only_the_doors_it_is_near() {
    let mut w = Walk::new(2, 2.0);
    w.cells.set_open(0, 1.0);
    let away = |w: &mut Walk, x: f32| {
        w.platform.frame += 1;
        let cam = camera(NO_TURN, (x, 0.0), (x - 5.0, 0.0));
        let visible = w.cells.visible(&cam, SCREEN);
        assert_eq!(visible, bits(&[STREET]));
        w.groups
            .stream_at(&mut w.platform, &w.cells, visible, cam.eye);
    };
    for _ in 0..10 {
        away(&mut w, -50.0);
    }
    assert!(w.platform.asked.is_empty(), "an open door far away");
    away(&mut w, -3.0);
    assert!(!w.platform.asked.is_empty(), "near it, behind the camera");
}

#[test]
fn a_door_that_times_out_and_opens_at_once_says_both() {
    let mut w = Walk::new(90, 0.2);
    w.door.speed = 1000.0;
    w.door.ask(true);
    let events: Vec<DoorEvent> = (0..10).map(|_| w.frame(-2.0).0).collect();
    let said: Vec<&DoorEvent> = events.iter().filter(|&&e| e != DoorEvent::None).collect();
    assert_eq!(said, [&DoorEvent::TimedOut, &DoorEvent::Opened]);
}

/// A door opened by [`Door::step`] for a walk with loads of `delay`
/// frames: what a game that simulates it would hash.
fn simulated(delay: u32) -> u64 {
    let mut w = Walk::new(delay, 0.5);
    let mut hash = StateHasher::new();
    w.door.ask(true);
    for frame in 0..60 {
        w.platform.frame += 1;
        if frame == 40 {
            w.door.ask(false);
        }
        let event = w.door.step(DT, 0.25, &mut w.cells);
        w.door.cover(&w.cells, &w.groups, &w.platform);
        let cam = camera(NO_TURN, (-2.0, 0.0), (3.0, 0.0));
        let visible = w.cells.visible(&cam, SCREEN);
        w.groups
            .stream_at(&mut w.platform, &w.cells, visible, cam.eye);
        hash.f32(w.door.amount());
        hash.u8(w.door.state() as u8);
        hash.u8(event as u8);
        hash.u64(visible);
    }
    hash.value()
}

#[test]
fn a_simulated_door_is_the_same_whatever_loading_takes() {
    assert_eq!(simulated(0), simulated(45));
    assert_eq!(simulated(0), simulated(10_000));
}

#[test]
fn a_simulated_door_waits_its_delay_and_says_it_is_covered() {
    let mut w = Walk::new(90, 2.0);
    w.door.ask(true);
    for frame in 1..=30 {
        w.platform.frame += 1;
        w.door.step(DT, 0.25, &mut w.cells);
        w.door.cover(&w.cells, &w.groups, &w.platform);
        let cam = camera(NO_TURN, (-2.0, 0.0), (3.0, 0.0));
        let visible = w.cells.visible(&cam, SCREEN);
        w.groups
            .stream_at(&mut w.platform, &w.cells, visible, cam.eye);
        assert_eq!(w.door.amount() > 0.0, frame > 7, "at {frame}");
        assert_eq!(w.door.covered(), frame > 7, "at {frame}");
    }
}

#[test]
fn two_doors_on_one_doorway_keep_it_as_open_as_the_most_open() {
    let mut w = Walk::new(1, 2.0);
    let mut doors = [Door::new(0, false, 2.0), Door::new(0, false, 2.0)];
    doors[0].ask(true);
    for _ in 0..40 {
        w.platform.frame += 1;
        Door::update_all(
            &mut doors,
            DT,
            &mut w.cells,
            &w.groups,
            &w.platform,
            |_, _| {},
        );
        let cam = camera(NO_TURN, (-2.0, 0.0), (3.0, 0.0));
        let visible = w.cells.visible(&cam, SCREEN);
        w.groups
            .stream_at(&mut w.platform, &w.cells, visible, cam.eye);
    }
    assert_eq!(w.cells.open(0), 1.0, "the shut leaf does not shut it");
}

#[test]
fn a_volume_stays_as_small_as_it_was() {
    assert_eq!(std::mem::size_of::<Option<VisVolume>>(), 16);
    // What a game pays to hold the cells (ADR 0133): on the base N64 it is
    // stack or heap of the game that builds them.
    // 64 cells of 32 bytes, 38 a portal, and two counts: a change of these
    // is a change of what every game with cells pays.
    let word = std::mem::size_of::<usize>();
    let pinned = |portals: usize| (64 * 32 + portals * 38 + 1 + 2 * word).next_multiple_of(word);
    assert_eq!(std::mem::size_of::<Cells<4>>(), pinned(4));
    assert_eq!(std::mem::size_of::<Cells<16>>(), pinned(16));
}

/// A room turned by 30 degrees with a wide, thin doorway to the street, and
/// views in which that doorway's rectangle is on the screen only because it
/// is turned the way it is: ignoring the turn, or turning it the other way,
/// gives the other answer in both.
#[test]
fn a_turned_doorway_is_where_it_is_turned_to() {
    let flags = VisFlags(VisFlags::TURNED);
    let room = VisVolume::Room {
        half: Vec3::new(2.0, 1.5, 2.0),
        flags,
    };
    let door = VisVolume::Opening {
        half: Vec3::new(0.05, 1.0, 1.5),
        a: 1,
        b: 0,
        flags,
    };
    let street = VisVolume::Room {
        half: Vec3::ONE,
        flags: VisFlags(VisFlags::EXTERIOR),
    };
    let c: Cells<4> = Cells::from_placed([
        (Vec3::new(0.0, 100.0, 0.0), NO_TURN, street),
        (turned(TURN_30, 2.0, 1.5, 0.0), TURN_30, room),
        (turned(TURN_30, 0.0, 1.0, 0.0), TURN_30, door),
    ]);
    let on = camera(NO_TURN, (-0.5, 3.0), (3.064, 1.184));
    assert_eq!(c.visible(&on, SCREEN), bits(&[0, 1]));
    let off = camera(NO_TURN, (-2.0, -2.5), (2.0, -2.5));
    assert_eq!(c.visible(&off, SCREEN), bits(&[0]));
}

/// Counts the models drawn.
#[derive(Default)]
struct Drawn(u32);

impl Renderer for Drawn {
    fn caps(&self) -> &Caps {
        &Caps::N64
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
    fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
        self.0 += 1;
    }
    fn end_frame(&mut self) {}
}

#[test]
fn a_stand_in_is_not_drawn_until_the_game_shows_it() {
    let card = VisVolume::Opening {
        half: Vec3::new(0.5, 1.0, 0.1),
        a: 0,
        b: 1,
        flags: VisFlags(VisFlags::STAND_IN),
    };
    let mut card = node(Mat34::IDENTITY, card);
    card.model = Some(ModelId(1));
    let mut r = Drawn::default();
    trino_core::scene::draw_nodes(&mut r, &[card], &Mat34::IDENTITY, 0.0, Vec3::ZERO);
    assert_eq!(r.0, 0, "the scene's nodes");
    let mut world: EntityStore<2> = EntityStore::new();
    let id = world.spawn(Entity::from_node(&card)).unwrap();
    world.draw(&mut r, &Mat34::IDENTITY, 0.0, Vec3::ZERO);
    assert_eq!(r.0, 0, "the spawned entity");
    // While its door waits the game shows it.
    world.get_mut(id).unwrap().visible = true;
    world.draw(&mut r, &Mat34::IDENTITY, 0.0, Vec3::ZERO);
    assert_eq!(r.0, 1);
}

/// A door saved in mid-swing and restored goes on as it would have: all of it
/// is in the `Door`, and one step sets the cells again.
#[test]
fn a_door_restored_in_mid_swing_goes_on_the_same() {
    let mut cells = house(NO_TURN, closed());
    let mut door = Door::new(0, false, 2.0);
    door.ask(true);
    for _ in 0..7 {
        door.step(1.0 / 30.0, 0.1, &mut cells);
    }
    assert!(
        door.amount() > 0.0 && door.amount() < 1.0,
        "{}",
        door.amount()
    );
    let (mut saved, mut loaded) = (door, house(NO_TURN, closed()));
    for _ in 0..40 {
        let a = door.step(1.0 / 30.0, 0.1, &mut cells);
        let b = saved.step(1.0 / 30.0, 0.1, &mut loaded);
        assert_eq!((a, door.state()), (b, saved.state()));
        assert_eq!(door.amount().to_bits(), saved.amount().to_bits());
        assert_eq!(cells.open(0), loaded.open(0));
    }
    assert_eq!(door.state(), DoorState::Open);
}
