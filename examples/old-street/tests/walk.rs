//! The walk (issue #361): the bot goes from the street through house A's
//! door into the room and back, never through a wall or below the ground, and
//! its recording `walk.trec` replays to the same hashes. `TRINO_BLESS=1`
//! rewrites the recording.

use std::path::PathBuf;

use old_street::{OldStreetGame, Sim, Walls, bot::Bot};
use trino_core::physics::{Aabb, MeshInstance, Solid, raycast_solids};
use trino_core::replay::{Check, Header, Recorder, Replay};
use trino_core::{Audio, Game, MusicId, PlayersInput, SoundId, Vec2, Vec3};

const DT: f32 = 1.0 / 60.0;
const NAME: &str = "old-street";

struct Silent;

impl Audio for Silent {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

fn screen() -> Vec2 {
    Vec2::new(320.0, 240.0)
}

/// What a frame of the walk must hold.
fn check(sim: &Sim, ground: &MeshInstance, frame: u32) {
    let feet = sim.feet();
    let p = Vec3::from(sim.body.pos);
    let half = Vec3::from(sim.body.cfg.half);
    // Never below the ground: what is under the body's middle, from above.
    let mut solids = [Solid::new(Aabb::EMPTY, 0); old_street::MAX_SOLIDS];
    let n = sim.walls(&Walls::load(), &mut solids);
    let from = Vec3::new(feet.x, feet.y + 0.6, feet.z);
    let down = Vec3::new(0.0, -1.0, 0.0);
    let box_top = raycast_solids(from, down, 5.0, u16::MAX, &solids[..n]).map(|h| from.y - h.t);
    // The surface under the body's middle: the box rests on the highest point
    // under its footprint, so the middle is never above the feet.
    let mesh_top = ground.raycast(from, down, 5.0).map(|h| from.y - h.t);
    let floor = box_top.into_iter().chain(mesh_top).fold(f32::MIN, f32::max);
    assert!(
        feet.y > floor - 0.03,
        "frame {frame}: feet {feet:?} below the floor at {floor}"
    );
    // (The street falls to the south, to 1 m below the origin at its end.)
    assert!(feet.y > -1.1, "frame {frame}: fell to {feet:?}");
    // Never in a wall (a contact skin is allowed).
    let skin = 0.02;
    for s in &solids[..n] {
        let (lo, hi) = (s.aabb.min, s.aabb.max);
        let inside = p.x + half.x - skin > lo.x
            && p.x - half.x + skin < hi.x
            && p.y + half.y - skin > lo.y
            && p.y - half.y + skin < hi.y
            && p.z + half.z - skin > lo.z
            && p.z - half.z + skin < hi.z;
        assert!(
            !inside,
            "frame {frame}: body at {p:?} inside {lo:?}..{hi:?}"
        );
    }
}

#[test]
fn the_bot_walks_in_and_back_and_the_recording_replays() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("walk.trec");
    let mut game = OldStreetGame::new(screen());
    let ground = old_street::ground();
    let mut bot = Bot::new();
    let mut bytes = Vec::new();
    let mut sink = |b: &[u8]| bytes.extend_from_slice(b);
    let header = Header::new(NAME, (320, 240), 1, 30);
    let mut rec = Recorder::begin(
        Header {
            start_hash: game.state_hash().unwrap(),
            ..header
        },
        &mut sink,
    );
    let start = game.sim.feet();
    let mut deepest = start.x;
    let mut widest_door = 0.0f32;
    for frame in 0..3600 {
        if bot.done() {
            break;
        }
        let mut players = PlayersInput::NONE;
        players.players[0] = bot.input(&game.sim);
        players.connected = 1;
        game.update(&players.players[0], &mut Silent, DT);
        let hash = (rec.hash_due() || bot.done()).then(|| game.state_hash().unwrap());
        rec.frame(&mut sink, &players, DT, hash);
        check(&game.sim, &ground, frame);
        let feet = game.sim.feet();
        if (3.0..9.0).contains(&feet.z) {
            deepest = deepest.max(feet.x);
        }
        widest_door = widest_door.max(game.sim.door.amount());
    }
    let feet = game.sim.feet();
    assert!(
        bot.done(),
        "the bot stopped at step {} near {feet:?}",
        bot.step()
    );
    assert!(deepest > 4.9, "never deep in the room: {deepest}");
    assert_eq!(widest_door, 1.0, "the door never opened fully");
    assert_eq!(game.sim.door.amount(), 0.0, "the door was left open");
    assert!(
        (feet.x).abs() < 0.2 && (feet.z + 2.0).abs() < 0.2 && feet.y < 0.6,
        "not back on the street: {feet:?}"
    );
    let head = rec.finish_header();
    bytes[..head.len()].copy_from_slice(&head);

    if std::env::var_os("TRINO_BLESS").is_some() {
        std::fs::write(&file, &bytes).unwrap();
    }
    let committed = std::fs::read(&file).expect("walk.trec: TRINO_BLESS=1 writes it");
    assert!(
        committed == bytes,
        "walk.trec is stale: TRINO_BLESS=1 cargo test -p old-street --test walk"
    );
    assert!(committed.len() < 16 * 1024, "{} bytes", committed.len());

    let mut replay = Replay::new(&committed, NAME).unwrap();
    let mut again = OldStreetGame::new(screen());
    assert!(matches!(replay.start(&again), Check::Match));
    while let Some(frame) = replay.next_frame() {
        let frame = frame.unwrap();
        again.update(&frame.players.players[0], &mut Silent, frame.dt);
        let check = replay.check(&frame, &again);
        assert!(
            !matches!(check, Check::Diverged { .. }),
            "{:?}",
            replay.diverged
        );
    }
    assert!(replay.checked > 10);
    assert_eq!(again.state_hash(), game.state_hash());
}
