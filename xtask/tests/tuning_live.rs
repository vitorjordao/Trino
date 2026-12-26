//! A tuning table changes in the running PC game with no rebuild (issue
//! #184, ADR 0087): the platformer runs headless over the assets a watcher
//! keeps baked, its RON file is saved, and the hero walks at the new speed.
//! GPU-gated (`TRINO_REQUIRE_GPU=1` fails instead of skipping).

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use platformer::{PlatformerGame, tuning::Platformer};
use trino_asset_pipeline::{Platform, watch::watch};
use trino_core::tuning::Tuning;
use trino_core::{InputState, PlayersInput};
use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig, HeadlessError};

const RON: &str = "assets/shared/tuning/platformer.tuning.ron";

/// The next batch of the watcher that holds the table.
fn saved(rx: &Receiver<Vec<u32>>) -> Vec<u32> {
    let id = trino_core::asset_id(Platformer::NAME);
    loop {
        let changed = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the watcher bakes the saved table");
        if changed.contains(&id) {
            return changed;
        }
    }
}

/// How far the hero walks right in 10 steps from where it stands.
fn walk(h: &mut Headless<PlatformerGame>) -> f32 {
    let mut right = InputState::default();
    right.stick.x = 1.0;
    let from = h.game().pos.x;
    for _ in 0..10 {
        h.step(&PlayersInput::single(right));
    }
    h.game().pos.x - from
}

#[test]
fn a_saved_table_changes_the_running_game() {
    let dir = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/tuning")).unwrap();
    let text = std::fs::read_to_string(root.join(RON)).unwrap();
    let ron = dir.path().join(RON);
    std::fs::write(&ron, &text).unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[tuning.platformer]\nfile = \"tuning/platformer.tuning.ron\"\n\
         rust = \"x.rs\"\nlive = true\n",
    )
    .unwrap();
    let baked = dir.path().join("baked");
    let cfg = HeadlessConfig::new("tuning-live", SimProfile::N64)
        .assets(AssetSource::bake(&assets, &baked))
        .size(320, 240);
    let mut h = match Headless::new(cfg, PlatformerGame::new) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(_)) if std::env::var_os("TRINO_REQUIRE_GPU").is_none() => {
            eprintln!("skipped: no GPU adapter");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let _watcher = watch(assets.clone(), Platform::Pc, baked.clone(), move |ids| {
        let _ = tx.send(ids);
    })
    .unwrap();

    let near = |a: f32, b: f32| (a - b).abs() < 0.05;
    let was = walk(&mut h);
    let speed = Platformer::BAKED.hero.speed;
    assert!(near(was, speed * 10.0 / 60.0), "{was}");
    assert_eq!(*h.game().tuning, *Platformer::BAKED, "the file's blob");

    // What the PC host does with a batch of the watcher.
    let reload = |h: &mut Headless<PlatformerGame>, ids: Vec<u32>| {
        let (renderer, audio, platform, _) = h.parts();
        trino_runner_pc::upload_assets(&baked, renderer, audio, platform, Some(&ids)).unwrap();
    };
    let edited = text
        .replace("speed: 100", "speed: 40")
        .replace("version: 1", "version: 2");
    assert_ne!(edited, text);
    std::fs::write(&ron, &edited).unwrap();
    reload(&mut h, saved(&rx));
    let now = walk(&mut h);
    assert!(near(now, 40.0 * 10.0 / 60.0), "{now}");
    assert_eq!(h.game().tuning.version(), 2);

    // A field this program doesn't have: refused, and the game goes on.
    std::fs::write(&ron, edited.replace("reach", "radius").replace("40", "80")).unwrap();
    reload(&mut h, saved(&rx));
    let after = walk(&mut h);
    assert!(near(after, now), "{after}");
    assert_eq!(h.game().tuning.version(), 2);
}
