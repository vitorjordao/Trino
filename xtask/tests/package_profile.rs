//! A content profile end to end (issue #201, ADR 0071 §5): castle64 baked with
//! one level's group is smaller than the whole game, plays from boot, and in
//! strict mode stops, by name, when the game asks for a group left out.
//!
//! One test: the profile is the whole process's.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use trino_asset_pipeline::profile::{Profile, select};
use trino_core::{GroupId, LoadState, Platform, PlayersInput};
use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig, HeadlessError};

fn bake(name: &str) -> PathBuf {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&out);
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets");
    trino_asset_pipeline::bake_all(&assets, trino_asset_pipeline::Platform::Pc, &out)
        .unwrap_or_else(|e| panic!("{e}"));
    out
}

fn bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| match f.path().is_dir() {
            true => bytes(&f.path()),
            false => f.metadata().unwrap().len(),
        })
        .sum()
}

fn castle64(baked: &Path, strict: bool) -> Option<Headless<castle64::Castle64Game>> {
    let cfg = HeadlessConfig::new("castle64", SimProfile::N64)
        .assets(AssetSource::Baked(baked.to_path_buf()))
        .strict(strict);
    match Headless::new(cfg, castle64::Castle64Game::new) {
        Ok(h) => Some(h),
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_one_level_castle64_is_smaller_runs_and_names_the_missing_group() {
    let whole = bake("profile-whole");
    select(Some(Profile {
        name: "demo".into(),
        // The interior: one level, its two rooms' groups.
        groups: vec!["selftest_level".into(), "selftest_level2".into()],
    }));
    let demo = bake("profile-demo");
    select(None);
    assert!(bytes(&demo) < bytes(&whole), "the demo is not smaller");
    assert!(demo.join("groups/selftest_level.tbnd").exists());
    for gone in ["selftest_physics", "strider", "replay"] {
        assert!(!demo.join(format!("groups/{gone}.tbnd")).exists(), "{gone}");
    }

    let level = GroupId::from_name("selftest_level");
    let missing = GroupId::from_name("strider");
    let input = PlayersInput::default();
    let Some(mut h) = castle64(&demo, false) else {
        return;
    };
    for _ in 0..30 {
        h.step(&input);
    }
    h.parts().2.load_group(level);
    h.step(&input);
    assert_eq!(h.parts().2.group_state(level), LoadState::Ready);
    // Without strict mode a missing group is what an unknown one is.
    assert_eq!(h.parts().2.load_group(missing), LoadState::Failed);
    drop(h);

    let mut h = castle64(&demo, true).expect("a GPU a moment ago");
    let p = catch_unwind(AssertUnwindSafe(|| h.parts().2.load_group(missing)))
        .expect_err("strict mode let a left-out group pass");
    let text = p.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        text.contains("strict mode") && text.contains("`strider`") && text.contains("`demo`"),
        "{text}"
    );
}
