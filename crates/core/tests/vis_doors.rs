//! Doors, the exterior as a cell, turned cells and the crossing of a doorway
//! (issue #377, ADR 0133).

use trino_core::math::{Color, Vec2, Vec3};
use trino_core::render3d::Fog;
use trino_core::vis::{NO_TURN, blend_env};
use trino_core::{
    Camera3, CellEnv, CellGroups, Cells, Door, DoorEvent, DoorState, GroupId, LoadState, Platform,
    VisFlags, VisVolume,
};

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
        assert_eq!(c.crossing(at(0.0, 0.75), 1.0), None, "beside the doorway");
    }
}

#[test]
fn an_environment_blends_across_a_doorway() {
    let street = CellEnv {
        ambient: 0.75,
        ambient_color: Color::rgb(200, 200, 200),
        fog: Some(Fog {
            color: Color::rgb(100, 100, 100),
            near: 10.0,
            far: 50.0,
        }),
        exposure: 0.0,
    };
    let room = CellEnv {
        ambient: 0.25,
        ambient_color: Color::rgb(100, 100, 100),
        fog: None,
        exposure: -1.0,
    };
    assert_eq!(blend_env(&street, &room, 0.0), street);
    assert_eq!(blend_env(&street, &room, 1.0), room);
    let half = blend_env(&street, &room, 0.5);
    assert_eq!((half.ambient, half.exposure), (0.5, -0.5));
    assert_eq!(half.ambient_color, Color::rgb(150, 150, 150));
    let fog = half.fog.expect("fading out");
    assert!(fog.near > 10.0 && fog.far > 50.0);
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

#[test]
fn a_volume_stays_as_small_as_it_was() {
    assert_eq!(std::mem::size_of::<Option<VisVolume>>(), 16);
}
