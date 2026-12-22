//! Physics 2.1 (issue #115): the scene bake writes every cell's physics and
//! grid into the TSCN (v9, v10 with the turned boxes of Physics 2.2, #181),
//! and a v8 blob (no section) loads the same parts by gathering its nodes at
//! load — the migration of ADR 0005 §3. A v9 blob (no turned boxes) still
//! parses. Then the interior's rooms stream their physics with their cells.

use std::path::PathBuf;

use trino_asset_pipeline::bake_scene;
use trino_core::physics::{
    self, CellPart, CellWorld, CharacterController, ControllerConfig, Solid, V3,
};
use trino_core::scene::{
    TSCN_ENV_BYTES, TSCN_ENV_PHYSICS_BYTES, TSCN_ENV_V8_BYTES, TSCN_HEADER, TSCN_NODE_BYTES,
};
use trino_core::vis::NO_CELL;
use trino_core::{Aabb, BakedScene, Cells};

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn leak(b: Vec<u8>) -> &'static [u8] {
    Box::leak(b.into_boxed_slice())
}

/// The same blob as v8: no physics pointer in the environment, the
/// section left as unreferenced data.
fn as_v8(blob: &[u8]) -> Vec<u8> {
    let mut b = blob.to_vec();
    let props = u16::from_le_bytes([b[4], b[5]]) == trino_core::scene::TSCN_PROPS_VERSION;
    b[4..6].copy_from_slice(&8u16.to_le_bytes());
    let at = TSCN_HEADER + TSCN_ENV_V8_BYTES;
    // A v11 blob's environment also ends with the props pointer.
    let pointers = TSCN_ENV_PHYSICS_BYTES
        + if props {
            trino_core::scene::TSCN_ENV_PROPS_BYTES
        } else {
            0
        };
    b.drain(at..at + pointers);
    b
}

const BLANK: CellPart<'static> = CellPart {
    cell: 0,
    base: 0,
    grid: None,
    trigger_base: 0,
    triggers: &[],
};

struct Bufs {
    solids: Vec<Solid>,
    sc: Vec<u8>,
    triggers: Vec<Solid>,
    tc: Vec<u8>,
    meshes: Vec<(u8, u32)>,
    u16s: Vec<u16>,
}

fn bufs() -> Bufs {
    let blank = Solid::new(Aabb::EMPTY, 0);
    Bufs {
        solids: vec![blank; 64],
        sc: vec![0; 64],
        triggers: vec![blank; 16],
        tc: vec![0; 16],
        meshes: vec![(0, 0); 16],
        u16s: vec![0; 4096],
    }
}

#[test]
fn baked_and_gathered_physics_are_the_same_parts() {
    let blob = bake_scene(&assets(), "scenes/interior.scene.ron").unwrap();
    // The interior has no turned box and no props: the v9 blob it always was.
    let v10 = BakedScene::parse(leak(blob.clone())).unwrap();
    assert_eq!(v10.version(), 9);
    let section = v10.physics().expect("the bake wrote a physics section");
    let (parts, solids, triggers, meshes, _) = section.counts();
    assert_eq!((parts, solids, triggers, meshes), (4, 7, 1, 0));
    let v8 = BakedScene::parse(leak(as_v8(&blob))).unwrap();
    assert_eq!(v8.version(), 8);
    assert!(v8.physics().is_none());
    assert_eq!(v8.node_count(), v10.node_count());
    for i in 0..v8.node_count() {
        assert_eq!(v8.node(i).name, v10.node(i).name);
        assert_eq!(v8.node(i).matrix, v10.node(i).matrix);
    }
    let (mut a, mut b) = (bufs(), bufs());
    let (mut pa, mut pb) = (vec![BLANK; 8], vec![BLANK; 8]);
    let (baked, _) = physics::load_scene(
        &v10.view(),
        &mut a.solids,
        &mut a.sc,
        &mut a.triggers,
        &mut a.tc,
        &mut a.meshes,
        &mut a.u16s,
        &mut pa,
    )
    .unwrap();
    let (gathered, _) = physics::load_scene(
        &v8.view(),
        &mut b.solids,
        &mut b.sc,
        &mut b.triggers,
        &mut b.tc,
        &mut b.meshes,
        &mut b.u16s,
        &mut pb,
    )
    .unwrap();
    assert_eq!(baked.len(), gathered.len());
    for (x, y) in baked.iter().zip(gathered) {
        assert_eq!(
            (x.cell, x.base, x.trigger_base),
            (y.cell, y.base, y.trigger_base)
        );
        assert_eq!(x.solids(), y.solids());
        assert_eq!(x.triggers, y.triggers);
        assert_eq!(x.grid.map(|g| g.raw()), y.grid.map(|g| g.raw()));
    }
    // Cells 0..2 are the rooms (a floor each, the pad in room B), then the
    // outer walls in no cell.
    let cells: Vec<u8> = baked.iter().map(|p| p.cell).collect();
    assert_eq!(cells, [0, 1, 2, NO_CELL]);
    assert_eq!(baked[1].triggers.len(), 1);
    assert_eq!(baked[3].solids().len(), 4);
}

#[test]
fn the_interior_streams_its_physics_with_its_rooms() {
    let blob = bake_scene(&assets(), "scenes/interior.scene.ron").unwrap();
    let scene = BakedScene::parse(leak(blob)).unwrap();
    let cells = Cells::<8>::from_nodes(scene.nodes());
    let mut b = bufs();
    let mut parts = vec![BLANK; 8];
    let (parts, _) = physics::load_scene(
        &scene.view(),
        &mut b.solids,
        &mut b.sc,
        &mut b.triggers,
        &mut b.tc,
        &mut b.meshes,
        &mut b.u16s,
        &mut parts,
    )
    .unwrap();
    let mut world = CellWorld::new(parts, &[], &[]).unwrap();
    let cfg = ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0);
    // Walk east from room A (cell 0) into room B (cell 1), B unloaded: the
    // body falls through B's floor.
    let start = V3::new(4.0, 0.6, 4.0);
    let a = cells.cell_of(start.into()).unwrap();
    assert_eq!(a, 0);
    let walk = |world: &CellWorld, loaded: u64| {
        let mut w = *world;
        w.set_loaded(loaded);
        let mut c = CharacterController::new(cfg, start);
        for _ in 0..150 {
            c.vel.x = 4.0;
            c.step_in(1.0 / 60.0, &w, &[]);
        }
        c
    };
    let fell = walk(&world, 0b001);
    assert!(fell.pos.y < -1.0, "{:?}", fell.pos);
    let walked = walk(&world, 0b011);
    assert!(walked.on_ground && walked.pos.x > 12.0, "{:?}", walked.pos);
    assert_eq!(cells.cell_of(walked.pos.into()), Some(1));
    world.set_loaded(0b111);
    assert!(
        world
            .raycast(
                trino_core::Vec3::new(20.0, 3.0, 4.0),
                trino_core::Vec3::new(0.0, -1.0, 0.0),
                10.0,
                physics::LAYER_ALL
            )
            .is_some()
    );
}

/// FNV-1a, 32 bits.
fn fnv(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// The physics section's raw bytes: the environment's last 8 bytes are
/// (offset from the strings, length).
fn section_bytes(blob: &[u8]) -> &[u8] {
    let word = |at: usize| u32::from_le_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
    let nodes = word(8);
    let strings = TSCN_HEADER + TSCN_ENV_BYTES + nodes * TSCN_NODE_BYTES;
    let e = TSCN_HEADER + TSCN_ENV_V8_BYTES;
    let (off, len) = (word(e), word(e + 4));
    &blob[strings + off..strings + off + len]
}

/// Physics 2.2 (issue #181, ADR 0035 §20): a scene without a turned box bakes
/// the section it baked before the change. The values were read on the
/// untouched tree (b4839225), before any code moved.
#[test]
fn a_scene_without_turned_boxes_bakes_the_v9_section() {
    for (scene, len, pin) in [
        ("scenes/interior.scene.ron", 510usize, 0xf793_032b_u32),
        ("scenes/physics-venue.scene.ron", 7072, 0xa248_d0cc),
    ] {
        let blob = bake_scene(&assets(), scene).unwrap();
        let bytes = section_bytes(&blob);
        assert_eq!((bytes.len(), fnv(bytes)), (len, pin), "{scene}");
    }
}

/// The same blob with the version word patched (a v9 section is a v10 one
/// with no turned boxes: a yaw-free bake is a v9 blob, and a v10 one with
/// the word patched reads the same).
fn with_version(blob: &[u8], v: u16) -> Vec<u8> {
    let mut b = blob.to_vec();
    b[4..6].copy_from_slice(&v.to_le_bytes());
    b
}

#[test]
fn a_v9_blob_parses_as_a_v10_one_without_turned_boxes() {
    let blob = bake_scene(&assets(), "scenes/interior.scene.ron").unwrap();
    let v10 = BakedScene::parse(leak(with_version(&blob, 10))).unwrap();
    let v9 = BakedScene::parse(leak(blob.clone())).unwrap();
    assert_eq!((v9.version(), v10.version()), (9, 10));
    let (a, b) = (v9.physics().unwrap(), v10.physics().unwrap());
    assert_eq!((a.counts(), a.yawed()), (b.counts(), 0));
    // Version 12 and 7 stay refused.
    for v in [12u16, 7] {
        let mut other = blob.clone();
        other[4..6].copy_from_slice(&v.to_le_bytes());
        assert!(BakedScene::parse(leak(other)).is_err(), "version {v}");
    }
}

/// Every part of a scene's physics, the baked way and the gathered way
/// (a v8 blob), with the turned boxes compared by value.
#[test]
fn turned_boxes_bake_and_gather_the_same_parts() {
    let blob = bake_scene(&assets(), "scenes/showcase.scene.ron").unwrap();
    let v10 = BakedScene::parse(leak(blob.clone())).unwrap();
    let v8 = BakedScene::parse(leak(as_v8(&blob))).unwrap();
    let section = v10.physics().expect("the bake wrote a physics section");
    let (parts, solids, triggers, meshes, u16s) = section.counts();
    // The showcase's three crates and two rocks are turned off the axes
    // (8°, 12°, -20°, 25°, 50°): the section stores their turns.
    assert!(section.yawed() >= 5, "turned boxes: {}", section.yawed());
    let load = |scene: &BakedScene| {
        let mut b = Bufs {
            solids: vec![Solid::new(Aabb::EMPTY, 0); solids + 8],
            sc: vec![0; solids + 8],
            triggers: vec![Solid::new(Aabb::EMPTY, 0); triggers + 8],
            tc: vec![0; triggers + 8],
            meshes: vec![(0, 0); meshes + 8],
            u16s: vec![0; u16s + 4096],
        };
        let mut p = vec![BLANK; parts + 8];
        let (out, _) = physics::load_scene(
            &scene.view(),
            &mut b.solids,
            &mut b.sc,
            &mut b.triggers,
            &mut b.tc,
            &mut b.meshes,
            &mut b.u16s,
            &mut p,
        )
        .unwrap();
        out.iter()
            .map(|x| {
                (
                    x.cell,
                    x.solids().to_vec(),
                    x.triggers.to_vec(),
                    x.grid.map(|g| g.raw().3 * g.raw().4),
                )
            })
            .collect::<Vec<_>>()
    };
    let (baked, gathered) = (load(&v10), load(&v8));
    assert_eq!(baked, gathered);
    let turned: usize = baked
        .iter()
        .map(|p| p.1.iter().chain(&p.2).filter(|s| s.is_yawed()).count())
        .sum();
    assert_eq!(turned, section.yawed());
    // A turned box answers as its real faces: a ray along X at the loose
    // crate's height meets it where the bounds would not.
    let crate_ = baked
        .iter()
        .flat_map(|p| p.1.iter())
        .find(|s| s.is_yawed())
        .unwrap();
    let c = crate_.aabb.center();
    let h = physics::raycast_solids(
        trino_core::Vec3::new(c.x - 10.0, c.y, c.z),
        trino_core::Vec3::new(1.0, 0.0, 0.0),
        20.0,
        physics::LAYER_ALL,
        core::slice::from_ref(crate_),
    )
    .unwrap();
    assert!(h.t > 10.0 - crate_.aabb.half().x + 1e-4, "{h:?}");
}
