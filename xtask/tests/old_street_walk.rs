//! The committed walk (`examples/old-street/walk.trec`, issue #361) on the PC
//! with no window: the game draws the baked street, ends on the recording's
//! hashes, goes into the house and comes back, and never shows the room behind
//! the door while it is not loaded without covering the doorway. The walls and
//! the floor are checked frame by frame in the game's own `walk` test.
//! Pictures go to `target/evidence/old-street-walk`. GPU-gated like the goldens
//! (`TRINO_REQUIRE_GPU=1` turns a missing adapter into a failure).

use std::path::PathBuf;

use old_street::{HINGE, OldStreetGame};
use trino_core::replay::{Check, Replay};
use trino_platform_pc::SimProfile;
use trino_runner_pc::golden::headless_or_skip;
use trino_runner_pc::headless::{AssetSource, HeadlessConfig};

#[test]
fn the_recorded_walk_goes_into_the_house_and_back() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let bytes = std::fs::read(root.join("examples/old-street/walk.trec")).unwrap();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("old-street-walk");
    let cfg = HeadlessConfig::new("old-street", SimProfile::Native)
        .assets(AssetSource::bake(root.join("assets"), out))
        .size(640, 360);
    let Some(mut h) = headless_or_skip(cfg, OldStreetGame::new) else {
        return;
    };
    let evidence = root.join("target/evidence/old-street-walk");
    std::fs::create_dir_all(&evidence).unwrap();
    let mut wanted = vec!["street", "threshold", "room"];

    let mut replay = Replay::new(&bytes, "old-street").unwrap();
    assert!(matches!(replay.start(h.game()), Check::Match));
    let (mut deepest, mut opened, mut drawn) = (0.0f32, false, 0);
    let mut frames = 0u32;
    while let Some(frame) = replay.next_frame() {
        let frame = frame.unwrap();
        h.step_with(&frame.players, frame.dt);
        let check = replay.check(&frame, h.game());
        assert!(
            !matches!(check, Check::Diverged { .. }),
            "frame {frames}: {:?}",
            replay.diverged
        );
        frames += 1;
        let game = h.game();
        let shown = game.shown();
        assert!(
            !shown.open || shown.loaded || shown.covered,
            "frame {frames}: an empty room behind the open door"
        );
        let feet = game.sim.feet();
        // (The street falls to the south, to 1 m below the origin.)
        assert!(feet.y > -1.1, "frame {frames}: fell to {feet:?}");
        if (3.0..9.0).contains(&feet.z) {
            deepest = deepest.max(feet.x);
        }
        opened |= game.sim.door.amount() == 1.0;
        drawn = drawn.max(shown.nodes);
        let here = match wanted.first() {
            Some(&"street") => game.street_ready() && frames > 30,
            Some(&"threshold") => opened && (feet.x - HINGE.x).abs() < 0.3,
            Some(&"room") => feet.x > 4.9,
            _ => false,
        };
        if here {
            let name = wanted.remove(0);
            h.frame()
                .write_png(&evidence.join(format!("{name}.png")))
                .unwrap();
        }
    }
    assert!(wanted.is_empty(), "never reached {wanted:?}");
    assert!(replay.checked > 10);
    assert!(opened, "the door never opened");
    assert!(deepest > 4.9, "never deep in the room: {deepest}");
    assert!(drawn > 5, "the street drew {drawn} nodes");
    let game = h.game();
    assert_eq!(game.sim.door.amount(), 0.0);
    let feet = game.sim.feet();
    assert!(
        feet.x.abs() < 0.2 && (feet.z + 2.0).abs() < 0.2,
        "not back on the street: {feet:?}"
    );
}
