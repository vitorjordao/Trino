//! A content profile end to end (issue #201, ADR 0071 §5):
//! - a small synthetic package baked with a profile runs through the real
//!   `load_boot_report` + `PcPlatform::load_group` path without a GPU: lenient
//!   mode warns once and keeps running, strict mode panics naming the group
//!   and the profile;
//! - castle64 baked with one level's group is smaller than the whole game,
//!   plays from boot, and in strict mode stops, by name, when the game asks
//!   for a group left out.
//!
//! Tests hold `PROFILE_LOCK` because `profile::select` is process-global.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use trino_asset_pipeline::profile::{Profile, select};
use trino_core::{BlobId, Caps, GroupId, LoadState, Platform, PlayersInput};
use trino_platform_pc::{PcPlatform, SimProfile};
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig, HeadlessError};

static PROFILE_LOCK: Mutex<()> = Mutex::new(());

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

/// Wire a baked PC package folder (`index.toml` boot blobs + `groups/*.tbnd`)
/// into `PcPlatform` the same way `trino-runner-pc` does, with no GPU needed.
fn load_baked_into_platform(baked: &Path, strict: bool) -> PcPlatform {
    let (loaded, damaged) = trino_asset_pipeline::load_boot_report(baked, None).unwrap();
    assert!(damaged.is_empty(), "damaged boot assets: {damaged:?}");
    let mut platform = PcPlatform::new(&Caps::PC);
    platform.set_strict_groups(strict);
    for blob in loaded.blobs {
        platform.insert_blob(BlobId(blob.id), blob.bytes);
    }
    if let Ok(dir) = std::fs::read_dir(baked.join("groups")) {
        for e in dir.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "tbnd")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                assert!(platform.groups_mut().add(GroupId::from_name(stem)));
            }
        }
    }
    platform
}

/// End-to-end content profile check with no GPU: bakes a tiny package with
/// `level1` kept and `level2` cut, loads the real baked manifest/blobs/groups
/// into `PcPlatform`, and verifies lenient mode continues with a warning while
/// strict mode panics naming both the excluded group and the profile.
#[test]
fn a_small_profiled_package_refuses_excluded_group_in_strict_mode() {
    let _guard = PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let assets = tmp.path().join("assets");
    let shared = assets.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let sample_png =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/shared/sprites/hero.png");
    for name in ["boot.png", "level1.png", "level2.png"] {
        std::fs::copy(&sample_png, shared.join(name)).unwrap();
    }
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\
         [groups.level1]\n\
         [groups.level2]\n\
         [sprites.boot_icon]\nfile = \"boot.png\"\n\
         [sprites.level1_art]\nfile = \"level1.png\"\ngroups = [\"level1\"]\n\
         [sprites.level2_art]\nfile = \"level2.png\"\ngroups = [\"level2\"]\n",
    )
    .unwrap();

    let whole = tmp.path().join("out-whole");
    let demo = tmp.path().join("out-demo");
    select(None);
    trino_asset_pipeline::bake_all(&assets, trino_asset_pipeline::Platform::Pc, &whole).unwrap();
    select(Some(Profile {
        name: "demo".into(),
        groups: vec!["level1".into()],
    }));
    let res = trino_asset_pipeline::bake_all(&assets, trino_asset_pipeline::Platform::Pc, &demo);
    select(None);
    res.unwrap();

    assert!(bytes(&demo) < bytes(&whole), "demo bake is not smaller");
    assert!(demo.join("groups/level1.tbnd").exists());
    assert!(!demo.join("groups/level2.tbnd").exists());

    let kept = GroupId::from_name("level1");
    let cut = GroupId::from_name("level2");

    // Lenient mode: kept group queues, excluded group returns Failed without panicking.
    let mut lenient = load_baked_into_platform(&demo, false);
    assert!(matches!(
        lenient.load_group(kept),
        LoadState::Loading { .. }
    ));
    assert_eq!(lenient.load_group(cut), LoadState::Failed);
    assert_eq!(lenient.load_group(cut), LoadState::Failed);

    // Strict mode: kept group still queues, excluded group panics naming group and profile.
    let mut strict = load_baked_into_platform(&demo, true);
    assert!(matches!(strict.load_group(kept), LoadState::Loading { .. }));
    let err = catch_unwind(AssertUnwindSafe(|| strict.load_group(cut)))
        .expect_err("strict mode let an excluded group pass");
    let text = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        text.contains("strict mode") && text.contains("`level2`") && text.contains("`demo`"),
        "{text}"
    );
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
    let _guard = PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
