//! Two floors, one street. The walk stands on its own ground
//! (`src/ground.tcol`, cut from the drawn cobbles) and its own boxes
//! (`walk-street`), compiled into the game so that its simulation never waits
//! on a load and ends on one hash on every target. The street's scene has its
//! own colliders for physics queries (`walk-ground` and the house's floor).
//! Along the recorded walk the two agree, so an edit of the street that moves
//! one and not the other is caught here.

mod common;

use std::path::PathBuf;

use common::height;
use old_street::{MAX_SOLIDS, OldStreetGame, Walls, ground};
use trino_asset_pipeline::collision::load_triangles_with;
use trino_core::physics::{Aabb, Solid, raycast_solids};
use trino_core::replay::Replay;
use trino_core::{Audio, Game, MusicId, SoundId, Vec2, Vec3};
use trino_scene::{Library, Scene, resolve};

const TOLERANCE: f32 = 0.02;

struct Silent;

impl Audio for Silent {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// Over the house's steps, which the scene draws with no collider.
fn on_the_steps(p: Vec3) -> bool {
    (0.6..3.3).contains(&p.x) && (p.z - 7.5).abs() < 1.05
}

#[test]
fn the_walks_floor_agrees_with_the_scenes_colliders_along_the_walk() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = dir.join("../..");
    let scene = Scene::load(&root.join("scenes/old-street.scene.ron")).unwrap();
    let resolved = resolve(&scene, &Library::load(&root), 0.0);
    // The scene's floors: the walkable mesh and the room's box.
    let named = |name: &str| {
        resolved
            .items
            .iter()
            .find(|i| i.name.ends_with(name) && i.collider.is_some())
            .unwrap_or_else(|| panic!("the street scene has no `{name}` collider"))
    };
    named("walk-ground");
    let floor = named("floor-solid");
    let floor = floor.collider.unwrap().world_solid(&floor.matrix).unwrap();
    // The manifest's `mirror_x`.
    let glb = root.join("assets/shared/models/old_street/street_walk.glb");
    let (positions, triangles) = load_triangles_with(&glb, true).unwrap();
    let street: Vec<[Vec3; 3]> = triangles
        .iter()
        .map(|t| {
            t.map(|i| {
                let [x, y, z] = positions[i as usize];
                Vec3::new(x, y, z)
            })
        })
        .collect();

    let mesh = ground();
    let mut game = OldStreetGame::new(Vec2::new(320.0, 240.0));
    let bytes = std::fs::read(dir.join("walk.trec")).unwrap();
    let mut replay = Replay::new(&bytes, "old-street").unwrap();
    replay.start(&game);
    let (mut compared, mut indoors) = (0, 0);
    let (mut worst, mut at) = (0.0f32, Vec3::ZERO);
    while let Some(frame) = replay.next_frame() {
        let frame = frame.unwrap();
        game.update(&frame.players.players[0], &mut Silent, frame.dt);
        let feet = game.sim.feet();
        if on_the_steps(feet) {
            continue;
        }
        let from = Vec3::new(feet.x, feet.y + 0.3, feet.z);
        let down = Vec3::new(0.0, -1.0, 0.0);
        let under = |solids: &[Solid]| {
            raycast_solids(from, down, 2.0, u16::MAX, solids).map(|h| from.y - h.t)
        };
        let mut walls = [Solid::new(Aabb::EMPTY, 0); MAX_SOLIDS];
        let n = game.sim.walls(&Walls::load(), &mut walls);
        let walk = under(&walls[..n])
            .into_iter()
            .chain(mesh.raycast(from, down, 2.0).map(|h| from.y - h.t))
            .reduce(f32::max)
            .unwrap_or_else(|| panic!("the walk has no floor under {feet:?}"));
        let scene = under(&[floor])
            .into_iter()
            .chain(height(&street, from.x, from.z, from.y))
            .reduce(f32::max)
            .unwrap_or_else(|| panic!("the scene has no floor under {feet:?}"));
        compared += 1;
        indoors += (feet.x > 3.3) as u32;
        if (walk - scene).abs() > worst {
            (worst, at) = ((walk - scene).abs(), feet);
        }
    }
    println!("at most {worst:.4} m apart, at {at:?} ({compared} frames, {indoors} indoors)");
    assert!(compared > 500 && indoors > 100, "{compared}, {indoors}");
    assert!(
        worst <= TOLERANCE,
        "the walk's floor and the scene's are {worst} m apart at {at:?}"
    );
}
