//! Issue #374, step 1: the rules file, the scatter and the `TFOL` blob.

use std::cell::RefCell;
use std::collections::BTreeSet;

use trino_core::foliage::{Foliage, PATCH_SIZE};
use trino_core::{Mat34, Vec3};
use trino_scene::foliage::{
    Area, DensityMap, FoliageRules, Hit, Plant, Scatter, ScatterWorld, encode, scatter,
};

const RULES: &str = r#"(
    species: [
        (model: "models/grass_a", per_m2: 4.0, scale: (0.7, 1.2), slope: (0.0, 35.0), align: 0.3),
        (model: "models/fern", per_m2: 0.4, scale: (0.8, 1.3), slope: (0.0, 25.0), wind: 0.6,
            tint: ((255, 255, 255), (220, 235, 190))),
    ],
    keep_off: ["wall", "road"], margin: 0.15, seed: 7,
)"#;

fn rules() -> FoliageRules {
    FoliageRules::from_ron(RULES).unwrap()
}

/// A flat ground at y = 0, axis-aligned walls to keep off, rooms to stay out
/// of.
#[derive(Default)]
struct World {
    /// (min x, min z, max x, max z)
    walls: Vec<[f32; 4]>,
    rooms: Vec<[f32; 4]>,
    /// The ground rises by this much per metre of x.
    slope: f32,
    asked: RefCell<Vec<String>>,
}

impl ScatterWorld for World {
    fn ground(&self, x: f32, z: f32, top: f32, bottom: f32) -> Option<Hit> {
        let _ = z;
        let y = x * self.slope;
        (y <= top && y >= bottom).then_some(Hit {
            y,
            normal: Vec3::new(-self.slope, 1.0, 0.0),
        })
    }

    fn keep_off(&self, p: Vec3, names: &[String], margin: f32) -> bool {
        self.asked
            .borrow_mut()
            .extend(names.iter().take(1).cloned());
        self.walls.iter().any(|w| {
            p.x >= w[0] - margin
                && p.x <= w[2] + margin
                && p.z >= w[1] - margin
                && p.z <= w[3] + margin
        })
    }

    fn indoors(&self, p: Vec3) -> bool {
        self.rooms
            .iter()
            .any(|r| p.x >= r[0] && p.x <= r[2] && p.z >= r[1] && p.z <= r[3])
    }
}

fn lawn() -> Area<'static> {
    Area::Box {
        place: Mat34::IDENTITY,
        size: [40.0, 4.0, 30.0],
    }
}

fn run(area: &Area<'_>, world: &World) -> Scatter {
    scatter(&rules(), area, 1.0, None, world, usize::MAX).unwrap()
}

/// A plant as a comparable key (bits: exact).
fn key(p: &Plant) -> (u16, u32, u32, u32, u16, u32) {
    (
        p.species,
        p.pos.x.to_bits(),
        p.pos.y.to_bits(),
        p.pos.z.to_bits(),
        p.yaw,
        p.scale.to_bits(),
    )
}

fn fnv64(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01B3)
    })
}

#[test]
fn the_rules_name_what_is_wrong() {
    let problems = FoliageRules::from_ron(
        r#"(species: [(model: "grass", per_m2: 0.0, scale: (2.0, 1.0), slope: (10.0, 200.0),
                align: 2.0, wind: -1.0)],
            keep_off: ["a", "a"], margin: 20.0)"#,
    )
    .unwrap_err();
    let at: Vec<&str> = problems.iter().map(|p| p.at.as_str()).collect();
    assert_eq!(
        at,
        [
            "species[0].model",
            "species[0].per_m2",
            "species[0].scale",
            "species[0].slope",
            "species[0].align",
            "species[0].wind",
            "margin",
            "keep_off[1]",
        ],
        "{problems:?}"
    );
    assert!(problems[0].message.contains("models/<name>"));
    // A parse error says where.
    let e = FoliageRules::from_ron("(\n    species: [(model: \"models/a\")],\n)").unwrap_err();
    assert_eq!(e[0].at, "line 2");
    assert!(e[0].message.contains("per_m2"), "{e:?}");
    // An unknown field is an error.
    assert!(FoliageRules::from_ron("(species: [], density: 2.0)").is_err());
    let empty = FoliageRules::from_ron("(species: [])").unwrap_err();
    assert_eq!(empty[0].at, "species");
    // The model table is checked against the project's.
    let missing = rules().missing_models(|m| m == "models/fern");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].at, "species[0].model");
}

#[test]
fn the_rules_round_trip() {
    let r = rules();
    assert_eq!(FoliageRules::from_ron(&r.to_ron()).unwrap(), r);
}

#[test]
fn the_same_seed_places_the_same_on_every_host() {
    let world = World::default();
    let a = run(&lawn(), &world);
    let b = run(&lawn(), &World::default());
    assert_eq!(a, b);
    assert!(a.plants.len() > 4000, "{}", a.plants.len());
    let blob = encode(&rules(), &a.plants, &[]);
    // The whole blob, pinned: the same bytes on Linux, Windows and macOS.
    assert_eq!(
        (a.plants.len(), blob.len(), fnv64(&blob)),
        (5276, 85992, 4178078895746919189),
        "the scatter's stored result: update it only when a change is meant to move plants"
    );
    // The seed is what moves them.
    let other = scatter(
        &rules(),
        &lawn(),
        1.0,
        Some(8),
        &World::default(),
        usize::MAX,
    )
    .unwrap();
    let old: BTreeSet<_> = a.plants.iter().map(key).collect();
    assert!(other.plants.iter().all(|p| !old.contains(&key(p))));
}

#[test]
fn moving_a_wall_moves_only_plants_near_it() {
    let wall = |x: f32| World {
        walls: vec![[x, -10.0, x + 1.0, 10.0]],
        ..World::default()
    };
    let (a, b) = (run(&lawn(), &wall(-5.0)), run(&lawn(), &wall(3.0)));
    let (a_keys, b_keys): (BTreeSet<_>, BTreeSet<_>) = (
        a.plants.iter().map(key).collect(),
        b.plants.iter().map(key).collect(),
    );
    let margin = rules().margin;
    let near = |x: f32, z: f32, wx: f32| {
        x >= wx - margin && x <= wx + 1.0 + margin && z.abs() <= 10.0 + margin
    };
    let mut gone = 0;
    for p in a.plants.iter().filter(|p| !b_keys.contains(&key(p))) {
        gone += 1;
        assert!(
            near(p.pos.x, p.pos.z, 3.0),
            "only the new wall removes: {p:?}"
        );
    }
    let mut back = 0;
    for p in b.plants.iter().filter(|p| !a_keys.contains(&key(p))) {
        back += 1;
        assert!(
            near(p.pos.x, p.pos.z, -5.0),
            "only the old wall frees: {p:?}"
        );
    }
    assert!(gone > 20 && back > 20, "gone {gone}, back {back}");
    assert!(a.plants.len() > 4000);
    // Nothing is inside a wall or within its margin.
    assert!(a.plants.iter().all(|p| !near(p.pos.x, p.pos.z, -5.0)));
    // The world was asked by the rules' names.
    let w = wall(0.0);
    run(&lawn(), &w);
    assert!(w.asked.borrow().iter().all(|n| n == "wall"));
}

#[test]
fn nothing_grows_in_a_room() {
    let room = [-4.0, -4.0, 4.0, 4.0];
    let world = World {
        rooms: vec![room],
        ..World::default()
    };
    let s = run(&lawn(), &world);
    assert!(s.plants.len() > 3000);
    let inside = |p: &Plant| {
        p.pos.x >= room[0] && p.pos.x <= room[2] && p.pos.z >= room[1] && p.pos.z <= room[3]
    };
    assert!(!s.plants.iter().any(inside));
    // The room only removed: every plant outside it is where it was.
    let open = run(&lawn(), &World::default());
    let kept: BTreeSet<_> = open.plants.iter().filter(|p| !inside(p)).map(key).collect();
    assert_eq!(kept, s.plants.iter().map(key).collect());
}

#[test]
fn raising_the_density_only_adds_plants() {
    let world = World::default();
    let keys = |d: f32| -> BTreeSet<_> {
        scatter(&rules(), &lawn(), d, None, &world, usize::MAX)
            .unwrap()
            .plants
            .iter()
            .map(key)
            .collect()
    };
    let (half, one, more) = (keys(0.5), keys(1.0), keys(2.5));
    assert!(half.is_subset(&one) && one.is_subset(&more));
    assert!(half.len() < one.len() && one.len() < more.len());
    let ratio = more.len() as f32 / one.len() as f32;
    assert!((2.3..2.7).contains(&ratio), "{ratio}");
    assert!(keys(0.0).is_empty());
}

#[test]
fn a_painted_erase_survives_a_new_scatter() {
    // 10 x 10 m: the left half painted, the right erased.
    let map = DensityMap {
        width: 4,
        height: 4,
        data: [255u8, 255, 0, 0].repeat(4),
    };
    let area = Area::Map {
        place: Mat34::IDENTITY,
        size: [10.0, 10.0],
        map: &map,
    };
    for seed in [1, 2] {
        let s = scatter(
            &rules(),
            &area,
            1.0,
            Some(seed),
            &World::default(),
            usize::MAX,
        )
        .unwrap();
        assert!(s.plants.len() > 100);
        // Pixel 2's centre is x = 1.25 m, where the density reaches 0.
        assert!(s.plants.iter().all(|p| p.pos.x < 1.25), "seed {seed}");
        assert!(s.plants.iter().any(|p| p.pos.x < -2.5));
        assert!(
            s.plants
                .iter()
                .all(|p| p.pos.x.abs() <= 5.0 && p.pos.z.abs() <= 5.0)
        );
    }
}

#[test]
fn the_slope_and_the_box_bound_what_grows() {
    // A 30 degree ramp: grass grows (up to 35), ferns (up to 25) do not.
    let ramp = World {
        slope: 0.577,
        ..World::default()
    };
    let s = run(&lawn(), &ramp);
    assert!(s.plants.iter().any(|p| p.species == 0));
    assert!(s.plants.iter().all(|p| p.species == 0));
    // The box is 4 m tall: no plant outside it.
    assert!(s.plants.iter().all(|p| p.pos.y.abs() <= 2.0 + 1e-3));
    assert!(s.plants.iter().any(|p| p.pos.y > 1.9));
    // Aligned plants tip toward the surface.
    let up = s.plants[0].up;
    assert!(up.x < -0.05 && up.y > 0.9, "{up:?}");
}

#[test]
fn a_mesh_area_fills_its_surface_evenly() {
    // A 10 x 10 wall facing +X (for ivy), and the same size floor tilted 60
    // degrees: the plant count follows the area of the surface.
    let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| vec![[a, b, c], [a, c, d]];
    let wall = quad(
        Vec3::new(0.0, 0.0, 10.0),
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 10.0, 0.0),
        Vec3::new(0.0, 10.0, 10.0),
    );
    let (c, s) = (0.5, 0.866);
    let tilted = quad(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 10.0),
        Vec3::new(10.0 * c, 10.0 * s, 10.0),
        Vec3::new(10.0 * c, 10.0 * s, 0.0),
    );
    let ivy = FoliageRules::from_ron(
        r#"(species: [(model: "models/ivy", per_m2: 5.0, slope: (0.0, 120.0), align: 1.0)])"#,
    )
    .unwrap();
    let world = World::default();
    for triangles in [&wall, &tilted] {
        let s = scatter(
            &ivy,
            &Area::Mesh { triangles },
            1.0,
            None,
            &world,
            usize::MAX,
        )
        .unwrap();
        let per_m2 = s.plants.len() as f32 / 100.0;
        assert!((4.5..5.5).contains(&per_m2), "{per_m2}");
    }
    let s = scatter(
        &ivy,
        &Area::Mesh { triangles: &wall },
        1.0,
        None,
        &world,
        usize::MAX,
    )
    .unwrap();
    for p in &s.plants {
        assert!(p.pos.x.abs() < 1e-5 && (0.0..=10.0).contains(&p.pos.y));
        assert!(
            (p.up.x.abs() - 1.0).abs() < 1e-4,
            "stands out of the wall: {p:?}"
        );
    }
    // The two triangles share a diagonal: no plant is counted twice.
    let unique: BTreeSet<_> = s.plants.iter().map(key).collect();
    assert_eq!(unique.len(), s.plants.len());
}

#[test]
fn a_cap_keeps_an_even_share() {
    let world = World::default();
    let all = run(&lawn(), &world);
    let few = scatter(&rules(), &lawn(), 1.0, None, &world, 500).unwrap();
    assert_eq!(few.plants.len(), 500);
    assert_eq!(few.capped, all.plants.len() - 500);
    // Spread over the whole area, and a subset of the full scatter.
    assert!(
        few.plants.iter().any(|p| p.pos.x < -15.0) && few.plants.iter().any(|p| p.pos.x > 15.0)
    );
    let keys: BTreeSet<_> = all.plants.iter().map(key).collect();
    assert!(few.plants.iter().all(|p| keys.contains(&key(p))));
}

#[test]
fn a_huge_area_is_refused_not_run() {
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [100_000.0, 4.0, 100_000.0],
    };
    let e = scatter(&rules(), &area, 1.0, None, &World::default(), 10).unwrap_err();
    assert!(e.contains("candidate plants"), "{e}");
}

#[test]
fn the_blob_holds_what_was_scattered() {
    let r = rules();
    let s = run(&lawn(), &World::default());
    let blob = encode(&r, &s.plants, &[]);
    let f = Foliage::parse(&blob).unwrap();
    assert_eq!(f.species_count(), 2);
    assert_eq!(
        f.species(0).unwrap().model.0,
        trino_core::asset_id("models/grass_a")
    );
    assert_eq!(f.species(1).unwrap().wind, 153);
    assert_eq!(f.plant_count(), s.plants.len());
    assert_eq!(f.patch_size(), PATCH_SIZE);
    // 16 bytes a plant, plus the tables.
    assert!(blob.len() < s.plants.len() * 16 + 4096);
    let mut seen = 0;
    for patch in f.patches() {
        let (x0, z0) = (patch.x as f32 * PATCH_SIZE, patch.z as f32 * PATCH_SIZE);
        assert!(patch.min.x >= x0 && patch.max.x <= x0 + PATCH_SIZE);
        assert!(patch.min.z >= z0 && patch.max.z <= z0 + PATCH_SIZE);
        for run in patch.runs() {
            let mut last = 0;
            for p in run.plants() {
                assert!(p.rank >= last, "lowest rank first");
                last = p.rank;
                // Where the scatter put it, to a fraction of a millimetre.
                let was = s.plants.iter().find(|w| {
                    w.species == run.species
                        && (w.pos.x - p.pos.x).abs() < 2e-4
                        && (w.pos.z - p.pos.z).abs() < 2e-4
                });
                let was = was.expect("a plant the scatter placed");
                assert_eq!(p.yaw, was.yaw);
                assert!((p.scale - was.scale).abs() < 1.0 / 4096.0);
                assert!(p.up.dot(was.up) > 0.999);
                assert_eq!([p.tint.r, p.tint.g, p.tint.b], was.tint);
                seen += 1;
            }
        }
    }
    assert_eq!(seen, s.plants.len());
    // Twice the same bytes.
    assert_eq!(blob, encode(&r, &s.plants, &[]));
    // Nothing placed is a valid blob too.
    let none = encode(&r, &[], &[]);
    assert_eq!(Foliage::parse(&none).unwrap().patch_count(), 0);
}

#[test]
fn the_foli_chunk_round_trips_and_refuses_a_wrong_size() {
    use trino_core::foliage::foli_ids;
    use trino_scene::foliage::foli_chunk;
    for ids in [vec![], vec![7u32], vec![0x1234_5678, 1, u32::MAX]] {
        let chunk = foli_chunk(&ids);
        assert_eq!(chunk.len(), 4 + ids.len() * 4);
        assert_eq!(foli_ids(&chunk).expect("parses").collect::<Vec<_>>(), ids);
        // A byte short or over is not a chunk.
        assert!(foli_ids(&chunk[..chunk.len() - 1]).is_none());
        let mut long = chunk.clone();
        long.push(0);
        assert!(foli_ids(&long).is_none());
    }
    assert!(foli_ids(&[]).is_none());
}
