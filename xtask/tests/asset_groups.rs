//! `castle64::selftest::asset_groups` on the PC backend (issue #56): the
//! check ares and Azahar run, through `trino_runner_pc::GroupLoader` and the
//! counting allocator a PC host reports as its heap (the runner installs it). One test (the heap is
//! the process's): every console profile and tier, then the 10 000-frame
//! load/unload soak. GPU-gated like the goldens (`TRINO_REQUIRE_GPU=1`).

use std::path::PathBuf;

use castle64::selftest::{self, GroupHost};
use trino_core::{HwTier, Platform, Renderer};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer, SimProfile};
use trino_runner_pc::GroupLoader;

#[path = "support/engine_assets.rs"]
mod support;
use support::engine_assets;

struct PcHost {
    renderer: PcRenderer,
    audio: PcAudio,
    platform: PcPlatform,
    loader: GroupLoader,
}

impl GroupHost for PcHost {
    fn parts(&mut self) -> (&mut dyn Renderer, &mut dyn Platform) {
        (&mut self.renderer, &mut self.platform)
    }

    /// A frame starts once the GPU has finished the last one, as a window's
    /// swapchain would pace it: headless, nothing else does, and on Metal
    /// the CPU runs frames ahead while wgpu holds every texture an unload
    /// dropped until the GPU is done with it (heap that looks like a leak).
    fn pump(&mut self) {
        self.renderer.wait_gpu();
        self.loader
            .pump(&mut self.renderer, &mut self.audio, &mut self.platform);
    }

    /// wgpu's resource trackers grow in steps as frames go by, loads or
    /// not (~3 KB over 3 000 empty frames, measured): a leak per cycle
    /// would be the level's bytes times the cycles, megabytes here.
    fn heap_tolerance(&self) -> u32 {
        64 * 1024
    }

    fn set_hardware_tnl(&mut self, on: bool) -> bool {
        self.renderer.set_hw_tnl(on);
        true
    }

    fn with_scratch(
        &mut self,
        bytes: usize,
        f: &mut castle64::entity_layout::ScratchFn<'_>,
    ) -> bool {
        let mut v: Vec<std::mem::MaybeUninit<u8>> = Vec::with_capacity(bytes);
        // SAFETY: `MaybeUninit` needs no initialization.
        unsafe { v.set_len(bytes) };
        f(&mut v, &mut self.platform);
        true
    }
}

/// A strict renderer with the boot assets, a platform reporting the
/// runner's counting allocator (`trino_runner_pc::HEAP`),
/// and the bake's groups behind a loader. `None` (skip) without a GPU.
fn pc_host(profile: SimProfile, tier: HwTier, baked: &std::path::Path) -> Option<PcHost> {
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return None;
        }
    };
    renderer.set_strict(true);
    renderer.set_hw_tier(tier);
    let mut audio = PcAudio::new_offline(48_000);
    let mut platform = PcPlatform::new(&profile.caps().with_tier(tier));
    platform.set_heap(trino_runner_pc::heap().expect("runner-pc counts the heap"));
    trino_runner_pc::upload_assets(baked, &mut renderer, &mut audio, &mut platform, None).unwrap();
    let mut loader = GroupLoader::new(baked, &renderer, &mut platform);
    // The self-test counts its loads in frames: none waits for the disk.
    loader.set_budget(std::time::Duration::MAX);
    Some(PcHost {
        renderer,
        audio,
        platform,
        loader,
    })
}

#[test]
fn asset_groups_load_draw_and_unload_on_pc() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let baked = engine_assets(&root, trino_asset_pipeline::Platform::Pc);
    let profiles = [
        (SimProfile::N64, HwTier::Base),
        (SimProfile::N64, HwTier::Expanded),
        (SimProfile::N3ds, HwTier::Base),
        (SimProfile::N3ds, HwTier::Expanded),
        (SimProfile::Native, HwTier::Base),
    ];
    for (profile, tier) in profiles {
        let Some(mut host) = pc_host(profile, tier, baked) else {
            return;
        };
        let names = host.loader.group_names();
        assert!(names.contains(&"selftest_level"), "{names:?}");
        let r = selftest::asset_groups(&mut host, 120).unwrap_or_else(|e| {
            let heap = host.platform.memory().heap_used;
            panic!("{profile:?} {tier:?}: {e} (heap {heap} B)")
        });
        assert!(
            r.cycles > 0 && r.level_bytes > 0,
            "{profile:?} {tier:?}: {r:?}"
        );
        // The animation steps (issue #65), as the hosts run them last;
        // `anim layers` (issue #112) prints its values for each tier.
        selftest::anim_steps(&mut host).unwrap_or_else(|e| {
            let (_, p) = host.parts();
            p.load_group(selftest::STRIDER_GROUP);
            for _ in 0..60 {
                host.pump();
            }
            let m = selftest::anim_layers_measure(&mut host);
            panic!("{profile:?} {tier:?}: {e}\nanim layers measured: {m:?}")
        });
        // The demo story (issue #380) through its groups, and the frame
        // the consoles keep as their golden.
        // One bundle step a frame, as a slow cartridge: the first panel
        // shows while the group behind the story is still loading.
        host.loader.set_budget(std::time::Duration::ZERO);
        let story = castle64::story_check::run(&mut host)
            .unwrap_or_else(|e| panic!("{profile:?} {tier:?}: {e}"));
        assert!(story.behind_after, "{profile:?} {tier:?}");
        host.loader.set_budget(std::time::Duration::MAX);
        castle64::story_check::golden(&mut host)
            .unwrap_or_else(|e| panic!("{profile:?} {tier:?}: {e}"));
        castle64::story_check::release(&mut host.platform);
        for _ in 0..4 {
            host.pump();
        }
        assert!(r.heap_baseline > 0, "the counting allocator reports a heap");
        // The bar animates: a load takes at least the frame it was asked in.
        let m = host.platform.memory();
        assert_eq!(m.groups_loading, 0);
        assert_eq!(m.groups_resident, 1, "boot only after the check");
        println!("{profile:?} {tier:?}: {r:?}");
    }
    // Phase 4's soak: 10 000 frames of load/unload cycles.
    let Some(mut host) = pc_host(SimProfile::N64, HwTier::Base, baked) else {
        return;
    };
    let r = selftest::asset_groups(&mut host, 10_000).unwrap_or_else(|e| {
        let heap = host.platform.memory().heap_used;
        panic!("soak: {e} (heap {heap} B)")
    });
    assert_eq!(r.soak_frames, 10_000);
    assert!(r.cycles >= 1_000, "{r:?}");
    println!("soak: {r:?}");
}

/// The browser self-test downloads, before the check, each group the check
/// loads inside one call: one left out never gets ready there (issue #373).
#[test]
fn the_browser_downloads_every_group_the_self_test_loads() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let manifest = read("assets/manifest.toml");
    let check = read("examples/castle64/src/selftest.rs");
    let named: Vec<&str> = check
        .split("GroupId::from_name(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|name| manifest.contains(&format!("\n[groups.{name}]")))
        .collect();
    assert!(named.contains(&"decals"), "{named:?}");
    for name in named {
        assert!(
            selftest::STEP_GROUPS.contains(&trino_core::GroupId::from_name(name)),
            "the self-test loads `{name}`, which `STEP_GROUPS` leaves out"
        );
    }
}
