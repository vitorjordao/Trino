//! Physics 2.1 (issue #115): physics per cell and the baked grid section.
//!
//! - A [`CellWorld`] answers what a scan of its loaded cells' solids
//!   answers (global indices, lowest on ties, ascending overlaps), for any
//!   mask of loaded cells.
//! - A body walks from one cell onto the next only while it is loaded, keeps
//!   its `standing_on` when other cells stream, and falls when its own
//!   floor unloads (unless the game keeps the cells under it loaded).
//! - Triggers across a stream: no Exit when a trigger's cell unloads under
//!   its body; a Stay when it comes back with the body inside, an Exit if
//!   the body left meanwhile.
//! - The section round-trips: the decoded grids are the built ones, bit
//!   for bit.

use trino_core::physics::{
    self, BakedPhysics, CastShape, CellPart, CellWorld, CharacterController, ControllerConfig,
    Penetration, SectionError, Solid, TriggerEvent, TriggerPhase, TriggerTracker, V3, build_parts,
    grids_size, part_count, penetration_solids, raycast_solids, section_bytes, shape_cast_solids,
    write_section,
};
use trino_core::vis::NO_CELL;
use trino_core::{Aabb, LAYER_ALL, Vec3};

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next() * (hi - lo)
    }
}

const BLANK: CellPart<'static> = CellPart {
    cell: 0,
    base: 0,
    grid: None,
    trigger_base: 0,
    triggers: &[],
};

/// Five cells of 80 m in a row (and some solids in no cell), 400 solids;
/// with `yawed`, every third box (one-way ones included) is turned by an
/// angle off the quarter turns, about its centre (the same random numbers).
fn streamed(yawed: bool) -> (Vec<Solid>, Vec<u8>) {
    let mut r = Rng(0x0BAD_F00D);
    let mut out: Vec<(u8, Solid)> = (0..400)
        .map(|i| {
            let cell = if i % 17 == 0 { NO_CELL } else { (i % 5) as u8 };
            let x0 = cell.min(4) as f32 * 80.0;
            let c = v(
                r.range(x0, x0 + 80.0),
                r.range(0.0, 6.0),
                r.range(-40.0, 40.0),
            );
            let h = v(r.range(0.5, 5.0), r.range(0.5, 3.0), r.range(0.5, 5.0));
            let b = Aabb::from_center_half(c, h);
            let mut s = match i % 7 {
                0 => Solid::ramp(b, 1 << (i % 3), physics::RampDir::PosZ),
                1 => Solid::one_way(b, 1),
                _ => Solid::new(b, 1 << (i % 3)),
            };
            if yawed && i % 3 == 0 && i % 7 != 0 {
                let angle = ((i % 11 + 1) as f32 * 7.5).to_radians();
                let kind = s.kind;
                s = Solid::yawed(c, h, angle, s.layer);
                s.kind = kind;
            }
            (cell, s)
        })
        .collect();
    out.sort_by_key(|(c, _)| *c);
    out.into_iter().map(|(c, s)| (s, c)).unzip()
}

fn parts<'a>(
    solids: &'a [Solid],
    cells: &'a [u8],
    triggers: &'a [Solid],
    tcells: &'a [u8],
    u16s: &'a mut Vec<u16>,
    parts: &'a mut Vec<CellPart<'a>>,
) -> &'a [CellPart<'a>] {
    u16s.resize(grids_size(solids, cells, 0.0).unwrap(), 0);
    parts.resize(part_count(cells, tcells), BLANK);
    build_parts(solids, cells, triggers, tcells, 0.0, u16s, parts).unwrap()
}

/// The loaded solids in global order, and their global indices.
fn loaded(solids: &[Solid], cells: &[u8], mask: u64) -> (Vec<Solid>, Vec<usize>) {
    solids
        .iter()
        .zip(cells)
        .enumerate()
        .filter(|(_, (_, c))| **c == NO_CELL || mask & (1 << **c) != 0)
        .map(|(i, (s, _))| (*s, i))
        .unzip()
}

#[test]
fn cell_worlds_answer_what_a_scan_of_the_loaded_cells_answers() {
    for yawed in [false, true] {
        cells_equal_a_scan(yawed);
    }
}

fn cells_equal_a_scan(yawed: bool) {
    let (solids, cells) = streamed(yawed);
    let (mut u, mut p) = (vec![], vec![]);
    let parts = parts(&solids, &cells, &[], &[], &mut u, &mut p);
    assert_eq!(parts.len(), 6);
    assert_eq!(parts.last().unwrap().cell, NO_CELL);
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    let mut r = Rng(42);
    let mut hits = 0;
    let mut pushes = 0;
    for mask in [0u64, 0b1, 0b10110, 0b11111, 0b01001] {
        world.set_loaded(mask);
        let (subset, ids) = loaded(&solids, &cells, mask);
        for i in 0..200 {
            let o = v(
                r.range(-10.0, 410.0),
                r.range(0.0, 8.0),
                r.range(-45.0, 45.0),
            );
            let d = v(r.range(-1.0, 1.0), r.range(-0.3, 0.1), r.range(-1.0, 1.0)).normalized();
            let m = [LAYER_ALL, 1, 6][i % 3];
            let a = world.raycast(o, d, 120.0, m);
            let b = raycast_solids(o, d, 120.0, m, &subset).map(|mut h| {
                h.index = ids[h.index];
                h
            });
            assert_eq!(a, b, "mask {mask:b}");
            hits += a.is_some() as usize;
            let to = o + d * 25.0;
            let shape = CastShape::Capsule {
                radius: 0.4,
                height: 1.8,
            };
            let a = world.shape_cast(shape, o, to, m);
            let b = shape_cast_solids(shape, o, to, m, &subset).map(|mut h| {
                h.index = ids[h.index];
                h
            });
            assert_eq!(a, b);
            let q = Aabb::from_center_half(o, v(10.0, 3.0, 10.0));
            let (mut x, mut y) = ([0u16; 12], [0u16; 12]);
            let nx = world.overlap_aabb(&q, m, &mut x);
            let ny = physics::overlap_solids(&q, m, &subset, &mut y);
            assert_eq!(nx, ny);
            let want: Vec<u16> = y[..ny.min(12)]
                .iter()
                .map(|&k| ids[k as usize] as u16)
                .collect();
            assert_eq!(x[..nx.min(12)], want[..]);
            for &id in &x[..nx.min(12)] {
                assert!(world.solid(id as usize).is_some());
            }
            // Penetrations: a shape inside a random loaded solid.
            if !subset.is_empty() {
                let host = subset[(r.next() * subset.len() as f32) as usize % subset.len()].aabb;
                let h = host.half();
                let c = host.center()
                    + v(
                        r.range(-1.0, 1.0) * h.x,
                        r.range(-1.0, 1.0) * h.y,
                        r.range(-1.0, 1.0) * h.z,
                    );
                let shape = [
                    CastShape::Sphere { radius: 0.6 },
                    CastShape::Capsule {
                        radius: 0.4,
                        height: 1.8,
                    },
                    CastShape::Box {
                        half: v(0.4, 0.8, 0.4),
                    },
                ][i % 3];
                let blank = Penetration {
                    index: 0,
                    normal: Vec3::ZERO,
                    depth: 0.0,
                };
                let (mut pa, mut pb) = ([blank; 3], [blank; 3]);
                let na = world.penetration(shape, c, m, &mut pa);
                let nb = penetration_solids(shape, c, m, &subset, &mut pb);
                assert_eq!(na, nb, "mask {mask:b}");
                let want: Vec<Penetration> = pb[..nb.min(3)]
                    .iter()
                    .map(|p| Penetration {
                        index: ids[p.index],
                        ..*p
                    })
                    .collect();
                assert_eq!(pa[..na.min(3)], want[..]);
                pushes += na;
            }
        }
    }
    assert!(hits > 100, "{hits}");
    assert!(pushes > 50, "penetrations found: {pushes}");
}

/// Cell 0: a floor at x 0..10; cell 1: a floor at x 10..20, a trigger
/// over it; a wall in no cell at x 19 (on cell 1's floor).
fn rooms() -> (Vec<Solid>, Vec<u8>, Vec<Solid>, Vec<u8>) {
    let floor = |x0: f32| Solid::new(Aabb::new(v(x0, -1.0, -5.0), v(x0 + 10.0, 0.0, 5.0)), 1);
    let wall = Solid::new(Aabb::new(v(19.0, 0.0, -5.0), v(20.0, 3.0, 5.0)), 1);
    let pad = Solid::new(Aabb::new(v(12.0, 0.0, -2.0), v(18.0, 2.0, 2.0)), 1);
    (
        vec![floor(0.0), floor(10.0), wall],
        vec![0, 1, NO_CELL],
        vec![pad],
        vec![1],
    )
}

#[test]
fn bodies_collide_only_with_loaded_cells() {
    let (s, sc, t, tc) = rooms();
    let (mut u, mut p) = (vec![], vec![]);
    let parts = parts(&s, &sc, &t, &tc, &mut u, &mut p);
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    let cfg = ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0);
    let walk = |world: &CellWorld, c: &mut CharacterController<f32>, frames: usize, vx: f32| {
        for _ in 0..frames {
            c.vel.x = vx;
            c.step_in(1.0 / 60.0, world, &[]);
        }
    };
    // Only cell 0: walking east off its floor falls.
    world.set_loaded(0b01);
    let mut c = CharacterController::new(cfg, V3::new(5.0, 0.56, 0.0));
    walk(&world, &mut c, 30, 0.0);
    assert!(c.on_ground && c.standing_on == Some(0));
    walk(&world, &mut c, 120, 4.0);
    assert!(
        c.pos.y < -1.0,
        "fell past cell 1's unloaded floor: {:?}",
        c.pos
    );
    // Both loaded: it walks onto cell 1's floor (global index 1).
    world.set_loaded(0b11);
    let mut c = CharacterController::new(cfg, V3::new(5.0, 0.56, 0.0));
    walk(&world, &mut c, 120, 4.0);
    assert!(c.on_ground && c.standing_on == Some(1) && c.pos.x > 12.0);
    // Cell 0 streams out and back: standing_on stays cell 1's floor.
    world.set_loaded(0b10);
    walk(&world, &mut c, 10, 0.0);
    assert_eq!(c.standing_on, Some(1));
    world.set_loaded(0b11);
    walk(&world, &mut c, 10, 0.0);
    assert_eq!(c.standing_on, Some(1));
    // Its own floor unloads under it: it falls (a game pins it instead).
    let under = Aabb::from_center_half(c.pos.into(), v(0.3, 0.6, 0.3));
    assert_eq!(world.cells_under(&under), 0b10);
    world.set_loaded(0b01);
    walk(&world, &mut c, 3, 0.0);
    assert!(!c.on_ground && c.standing_on.is_none());
    // Pinned: what streams plus the cells under the body.
    let mut c = CharacterController::new(cfg, V3::new(15.0, 0.56, 0.0));
    world.set_loaded(0b11);
    walk(&world, &mut c, 5, 0.0);
    for _ in 0..30 {
        let streamed = 0b01; // cell 1 went out of view
        let under = Aabb::from_center_half(c.pos.into(), v(0.4, 0.7, 0.4));
        world.set_loaded(streamed | world.cells_under(&under));
        walk(&world, &mut c, 1, 0.0);
    }
    assert!(c.on_ground && c.standing_on == Some(1));
    // The always-loaded wall (no cell) stops it.
    world.set_loaded(0b11);
    walk(&world, &mut c, 200, 5.0);
    assert!((c.pos.x - 18.7).abs() < 1e-3 && c.on_ground, "{:?}", c.pos);
}

#[test]
fn triggers_hold_across_an_unload_and_come_back_as_stay() {
    let (s, sc, t, tc) = rooms();
    let (mut u, mut p) = (vec![], vec![]);
    let parts = parts(&s, &sc, &t, &tc, &mut u, &mut p);
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    let mut tracker = TriggerTracker::<8>::new();
    let mut ev = [TriggerEvent {
        body: 0,
        trigger: 0,
        phase: TriggerPhase::Stay,
    }; 8];
    let mut frame = |world: &CellWorld, at: Vec3| {
        tracker.begin_frame();
        world.track(
            &mut tracker,
            3,
            &Aabb::from_center_half(at, v(0.3, 0.5, 0.3)),
            LAYER_ALL,
        );
        let n = tracker.end_frame_held(&mut ev, &|t| world.trigger_live(t));
        ev[..n]
            .iter()
            .map(|e| (e.trigger, e.phase))
            .collect::<Vec<_>>()
    };
    let inside = v(15.0, 0.5, 0.0);
    let outside = v(5.0, 0.5, 0.0);
    world.set_loaded(0b11);
    assert_eq!(frame(&world, inside), [(0, TriggerPhase::Enter)]);
    assert_eq!(frame(&world, inside), [(0, TriggerPhase::Stay)]);
    // Its cell unloads under the body: nothing (no Exit), frame after frame.
    world.set_loaded(0b01);
    assert_eq!(frame(&world, inside), []);
    assert_eq!(frame(&world, inside), []);
    // Back with the body still inside: a Stay, not a second Enter.
    world.set_loaded(0b11);
    assert_eq!(frame(&world, inside), [(0, TriggerPhase::Stay)]);
    // Unloaded again; the body leaves meanwhile; reload: an Exit.
    world.set_loaded(0b01);
    assert_eq!(frame(&world, outside), []);
    world.set_loaded(0b11);
    assert_eq!(frame(&world, outside), [(0, TriggerPhase::Exit)]);
    assert_eq!(frame(&world, outside), []);
}

#[test]
fn the_section_round_trips_bit_for_bit() {
    let (solids, cells) = streamed(false);
    let (tr, tcells) = {
        let (s, _, t, tc) = rooms();
        let _ = s;
        (t, tc)
    };
    let (mut u, mut p) = (vec![], vec![]);
    let built = parts(&solids, &cells, &tr, &tcells, &mut u, &mut p);
    let meshes = [(1u8, 7u32), (NO_CELL, 9)];
    let mut bytes = vec![0u8; section_bytes(built, meshes.len())];
    let n = write_section(built, &meshes, &mut bytes).unwrap();
    assert_eq!(n, bytes.len());
    let baked = BakedPhysics::parse(&bytes).unwrap();
    let (np, ns, nt, nm, nu) = baked.counts();
    assert_eq!((np, ns, nt, nm), (built.len(), solids.len(), 1, 2));
    assert_eq!(baked.mesh(0), (1, 7));
    let (mut ds, mut dt, mut du) = (
        vec![Solid::new(Aabb::EMPTY, 0); ns],
        vec![Solid::new(Aabb::EMPTY, 0); nt],
        vec![0u16; nu],
    );
    let mut dp = vec![BLANK; np];
    let decoded = baked.decode(&mut ds, &mut dt, &mut du, &mut dp).unwrap();
    for (a, b) in built.iter().zip(decoded) {
        assert_eq!(
            (a.cell, a.base, a.trigger_base),
            (b.cell, b.base, b.trigger_base)
        );
        assert_eq!(a.solids(), b.solids());
        assert_eq!(a.triggers, b.triggers);
        match (&a.grid, &b.grid) {
            (Some(x), Some(y)) => assert_eq!(x.raw(), y.raw()),
            (None, None) => {}
            _ => panic!("grid presence differs"),
        }
    }
    // Damage is refused, never a panic.
    for cut in [0, 10, 40, bytes.len() / 2, bytes.len() - 1] {
        assert!(BakedPhysics::parse(&bytes[..cut]).is_err());
    }
    let mut bad = bytes.clone();
    bad[4] ^= 0x40; // solid count
    assert!(BakedPhysics::parse(&bad).is_err());
}

/// Turned triggers in three cells (and in none), sorted by cell, the order
/// `build_parts` wants.
fn turned_triggers() -> (Vec<Solid>, Vec<u8>) {
    let t = |c: Vec3, deg: f32, cell: u8| {
        let s = if deg == 0.0 {
            Solid::new(Aabb::from_center_half(c, v(2.0, 1.0, 0.5)), 1)
        } else {
            Solid::yawed(c, v(2.0, 1.0, 0.5), deg.to_radians(), 2)
        };
        (cell, s)
    };
    let mut list = vec![
        t(v(250.0, 1.0, 3.0), 45.0, 3),
        t(v(10.0, 1.0, 0.0), 0.0, 0),
        t(v(90.0, 1.0, 5.0), 20.0, 1),
        t(v(12.0, 1.0, 9.0), 33.0, 0),
        t(v(0.0, 1.0, 40.0), -12.0, NO_CELL),
    ];
    list.sort_by_key(|(c, _)| *c);
    list.into_iter().map(|(c, s)| (s, c)).unzip()
}

#[test]
fn the_section_round_trips_turned_boxes_bit_for_bit() {
    let (solids, cells) = streamed(true);
    let turned_solids = solids.iter().filter(|s| s.is_yawed()).count();
    assert!(turned_solids > 50, "{turned_solids}");
    let (tr, tcells) = turned_triggers();
    let (mut u, mut p) = (vec![], vec![]);
    let built = parts(&solids, &cells, &tr, &tcells, &mut u, &mut p);
    let meshes = [(1u8, 7u32)];
    let mut bytes = vec![0u8; section_bytes(built, meshes.len())];
    assert_eq!(write_section(built, &meshes, &mut bytes), Ok(bytes.len()));
    let baked = BakedPhysics::parse(&bytes).unwrap();
    let turned_triggers = tr.iter().filter(|s| s.is_yawed()).count();
    assert_eq!(turned_triggers, 4);
    assert_eq!(baked.yawed(), turned_solids + turned_triggers);
    let (np, ns, nt, _, nu) = baked.counts();
    let (mut ds, mut dt, mut du) = (
        vec![Solid::new(Aabb::EMPTY, 0); ns],
        vec![Solid::new(Aabb::EMPTY, 0); nt],
        vec![0u16; nu],
    );
    let mut dp = vec![BLANK; np];
    let decoded = baked.decode(&mut ds, &mut dt, &mut du, &mut dp).unwrap();
    assert_eq!(decoded.len(), built.len());
    for (a, b) in built.iter().zip(decoded) {
        assert_eq!(a.solids(), b.solids());
        assert_eq!(a.triggers, b.triggers);
        // The turn itself, bit for bit.
        for (x, y) in a
            .solids()
            .iter()
            .chain(a.triggers)
            .zip(b.solids().iter().chain(b.triggers))
        {
            assert_eq!(x.yaw.axis().0.to_bits(), y.yaw.axis().0.to_bits());
            assert_eq!(x.yaw.axis().1.to_bits(), y.yaw.axis().1.to_bits());
            assert_eq!(x.yaw.half().0.to_bits(), y.yaw.half().0.to_bits());
            assert_eq!(x.yaw.half().1.to_bits(), y.yaw.half().1.to_bits());
        }
        match (&a.grid, &b.grid) {
            (Some(x), Some(y)) => assert_eq!(x.raw(), y.raw()),
            (None, None) => {}
            _ => panic!("grid presence differs"),
        }
    }
    assert!(
        decoded
            .iter()
            .any(|p| p.triggers.iter().any(|t| t.is_yawed()))
    );
    // Every truncation fails (a cut table is not a short table).
    for cut in 0..bytes.len() {
        assert!(BakedPhysics::parse(&bytes[..cut]).is_err(), "cut {cut}");
    }
    // The table's records: u32 index, 4 floats; damage each way.
    let yawed = baked.yawed();
    let table = bytes.len() - yawed * 20;
    let damaged = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut b = bytes.clone();
        edit(&mut b);
        BakedPhysics::parse(&b).err()
    };
    let total = (ns + nt) as u32;
    // An index out of range.
    assert_eq!(
        damaged(&|b| b[table..table + 4].copy_from_slice(&total.to_le_bytes())),
        Some(SectionError::BadYaw)
    );
    // Descending or equal indices: the second record points at index 0.
    let second = table + 20;
    assert_eq!(
        damaged(&|b| b[second..second + 4].copy_from_slice(&0u32.to_le_bytes())),
        Some(SectionError::BadYaw)
    );
    // A float that is not finite.
    for f in [f32::NAN, f32::INFINITY] {
        for field in 0..4 {
            let at = table + 4 + field * 4;
            assert_eq!(
                damaged(&|b| b[at..at + 4].copy_from_slice(&f.to_bits().to_le_bytes())),
                Some(SectionError::BadYaw)
            );
        }
    }
    // A record count the bytes do not hold.
    assert_eq!(
        damaged(&|b| b[2..4].copy_from_slice(&(yawed as u16 + 1).to_le_bytes())),
        Some(SectionError::Truncated)
    );
}

/// A section of one turned box (index 0) and an aligned ramp (index 1) in
/// one cell, and where its single turn record starts.
fn turn_and_ramp() -> (Vec<u8>, usize) {
    let b = |c: Vec3| Aabb::from_center_half(c, v(2.0, 1.0, 0.5));
    let solids = [
        Solid::yawed(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5), 30f32.to_radians(), 1),
        Solid::ramp(b(v(10.0, 1.0, 0.0)), 1, physics::RampDir::PosX),
    ];
    let (mut u, mut p) = (vec![], vec![]);
    let built = parts(&solids, &[0, 0], &[], &[], &mut u, &mut p);
    let mut bytes = vec![0u8; section_bytes(built, 0)];
    write_section(built, &[], &mut bytes).unwrap();
    let table = bytes.len() - 20;
    (bytes, table)
}

/// The reader refuses turns the writer never writes, each with its own
/// error (ADR 0035 §20): hand-made bytes in the one record of a section.
#[test]
fn the_reader_refuses_turns_the_writer_never_writes() {
    let (bytes, table) = turn_and_ramp();
    assert!(BakedPhysics::parse(&bytes).is_ok());
    // (ax, az, half_x, half_z) as the record stores them, and the error.
    let record = |ax: f32, az: f32, hx: f32, hz: f32| {
        let mut b = bytes.clone();
        for (k, f) in [ax, az, hx, hz].into_iter().enumerate() {
            b[table + 4 + k * 4..table + 8 + k * 4].copy_from_slice(&f.to_bits().to_le_bytes());
        }
        BakedPhysics::parse(&b).err()
    };
    let h = core::f32::consts::FRAC_1_SQRT_2;
    // The unit tolerance: ax² + az² within 1e-4 of 1 is read, beyond is not.
    assert_eq!(record(0.9, 0.1, 2.0, 0.5), Some(SectionError::YawNotUnit));
    assert_eq!(
        record(1.0002, 0.0, 2.0, 0.5),
        Some(SectionError::YawNotUnit)
    );
    assert_eq!(record(0.9, 0.0, 2.0, 0.5), Some(SectionError::YawNotUnit));
    assert_eq!(record(0.0, 0.0, 2.0, 0.5), Some(SectionError::YawNotUnit));
    assert_eq!(record(0.6, 0.0, 2.0, 0.5), Some(SectionError::YawNotUnit));
    assert_eq!(record(0.8660254 * 1.00002, -0.5 * 1.00002, 2.0, 0.5), None);
    assert_eq!(
        record(0.8660254 * 1.0002, -0.5 * 1.0002, 2.0, 0.5),
        Some(SectionError::YawNotUnit)
    );
    // Unit, but not folded: az past ax, ax <= 0, az at -ax (+45° folds).
    assert_eq!(
        record(0.6, 0.8, 2.0, 0.5),
        Some(SectionError::YawNotCanonical)
    );
    assert_eq!(
        record(-0.8, 0.6, 2.0, 0.5),
        Some(SectionError::YawNotCanonical)
    );
    assert_eq!(
        record(0.0, 1.0, 2.0, 0.5),
        Some(SectionError::YawNotCanonical)
    );
    assert_eq!(
        record(-1.0, 0.0, 2.0, 0.5),
        Some(SectionError::YawNotCanonical)
    );
    assert_eq!(record(h, -h, 2.0, 0.5), Some(SectionError::YawNotCanonical));
    // The canonical forms are read: az = ax (+45°), az in (-ax, 0), no turn.
    assert_eq!(record(h, h, 2.0, 0.5), None);
    assert_eq!(record(0.8, -0.6, 2.0, 0.5), None);
    assert_eq!(record(1.0, 0.0, 2.0, 0.5), None);
    // A negative half, either one (a zero half is a flat box and is read).
    assert_eq!(
        record(0.8660254, -0.5, -2.0, 0.5),
        Some(SectionError::YawNegativeHalf)
    );
    assert_eq!(
        record(0.8660254, -0.5, 2.0, -0.5),
        Some(SectionError::YawNegativeHalf)
    );
    assert_eq!(record(0.8660254, -0.5, 0.0, 0.0), None);
    // A turn on the ramp (index 1), not on the box.
    let mut ramp = bytes.clone();
    ramp[table..table + 4].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        BakedPhysics::parse(&ramp).err(),
        Some(SectionError::YawOnRamp)
    );
}

/// A turned ramp never reaches the bytes: the writer refuses it too.
#[test]
fn the_writer_refuses_a_turned_ramp() {
    let b = Aabb::from_center_half(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5));
    let mut ramp = Solid::yawed(v(0.0, 1.0, 0.0), v(2.0, 1.0, 0.5), 0.5, 1);
    ramp.kind = Solid::ramp(b, 1, physics::RampDir::PosX).kind;
    let (mut u, mut p) = (vec![], vec![]);
    let solids = [ramp];
    let built = parts(&solids, &[0], &[], &[], &mut u, &mut p);
    let mut bytes = vec![0u8; section_bytes(built, 0)];
    assert_eq!(
        write_section(built, &[], &mut bytes),
        Err(SectionError::YawOnRamp)
    );
}

#[test]
fn a_section_without_turns_is_the_v9_section() {
    // Everything aligned: the header's second `u16` stays 0 and the bytes
    // are what v9 wrote, so a v9 blob parses as a v10 one without turns.
    let (solids, cells) = streamed(false);
    let (tr, tcells) = turned_triggers();
    let aligned: Vec<Solid> = tr.iter().map(|t| Solid::new(t.aabb, t.layer)).collect();
    let (mut u, mut p) = (vec![], vec![]);
    let built = parts(&solids, &cells, &aligned, &tcells, &mut u, &mut p);
    let mut bytes = vec![0u8; section_bytes(built, 0)];
    write_section(built, &[], &mut bytes).unwrap();
    assert_eq!(&bytes[2..4], &[0, 0]);
    let baked = BakedPhysics::parse(&bytes).unwrap();
    assert_eq!(baked.yawed(), 0);
    // A decoded v9 section carries no turns.
    let (np, ns, nt, _, nu) = baked.counts();
    let (mut ds, mut dt, mut du) = (
        vec![Solid::new(Aabb::EMPTY, 0); ns],
        vec![Solid::new(Aabb::EMPTY, 0); nt],
        vec![0u16; nu],
    );
    let mut dp = vec![BLANK; np];
    let decoded = baked.decode(&mut ds, &mut dt, &mut du, &mut dp).unwrap();
    assert!(
        decoded
            .iter()
            .all(|p| p.solids().iter().all(|s| !s.is_yawed()))
    );
}

#[test]
fn more_turned_boxes_than_the_header_counts_are_refused_at_the_bake() {
    let turned = vec![Solid::yawed(Vec3::ZERO, v(1.0, 1.0, 1.0), 0.5, 1); 65_536];
    let part = CellPart {
        cell: 0,
        base: 0,
        grid: None,
        trigger_base: 0,
        triggers: &turned,
    };
    let mut out = vec![0u8; section_bytes(&[part], 0)];
    assert_eq!(
        write_section(&[part], &[], &mut out),
        Err(SectionError::Buffer)
    );
}
