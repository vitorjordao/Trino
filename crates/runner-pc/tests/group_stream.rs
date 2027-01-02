//! The PC's threaded group loader (issue #380): a bundle is read on a thread
//! of its own and uploaded one asset at a time. A budgeted load ends as a
//! whole one does, an unload in the middle frees everything and stops the
//! thread, a damaged entry fails the group, and a second group waits its
//! turn. GPU-gated like the goldens (`TRINO_REQUIRE_GPU=1`).

#[path = "../../platform-pc/tests/common/mod.rs"]
mod common;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use trino_asset_pipeline::Platform as Target;
use trino_core::render3d::Camera3;
use trino_core::{
    BlobId, Color, GroupId, LoadState, Material, ModelId, ModelParams, Platform, Renderer,
    SpriteId, SpriteParams, Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer, SimProfile};
use trino_runner_pc::{GroupLoader, upload_assets};

const BIG: GroupId = GroupId::from_name("big");
const SMALL: GroupId = GroupId::from_name("small");
/// 40 sprites of 1 MB: more than a load's thread holds ahead.
const SPRITES: u32 = 40;
const SIDE: u32 = 512;

fn png(path: &Path, side: u32, seed: u32) {
    let file = std::fs::File::create(path).unwrap();
    let mut png = png::Encoder::new(file, side, side);
    png.set_color(png::ColorType::Rgba);
    let rgba: Vec<u8> = (0..side * side)
        .flat_map(|i| {
            let (x, y) = (i % side, i / side);
            [
                (x + seed * 37) as u8,
                (y + seed * 11) as u8,
                seed as u8,
                255,
            ]
        })
        .collect();
    png.write_header().unwrap().write_image_data(&rgba).unwrap();
}

/// A project with a big group and a small one, baked for the PC.
fn bake(dir: &Path) -> PathBuf {
    let assets = dir.join("assets");
    std::fs::create_dir_all(assets.join("shared")).unwrap();
    let mut manifest = String::from("version = 1\n[groups.big]\n[groups.small]\n");
    let mut sprite = |name: &str, side: u32, seed: u32, group: &str| {
        png(&assets.join(format!("shared/{name}.png")), side, seed);
        write!(
            manifest,
            "[sprites.{name}]\nfile = \"{name}.png\"\nformats = {{ pc = \"RGBA8\", 3ds = \"RGBA8\" }}\n\
             groups = [\"{group}\"]\n"
        )
        .unwrap();
    };
    for i in 0..SPRITES {
        sprite(&format!("big_{i}"), SIDE, i, "big");
    }
    sprite("dot", 8, 200, "small");
    manifest.push_str(
        "[models.crate]\nfile = \"crate.prim.ron\"\ngroups = [\"big\"]\n\
         [blobs.note]\nfile = \"note.txt\"\ngroups = [\"small\"]\n",
    );
    std::fs::write(
        assets.join("shared/crate.prim.ron"),
        "(shape: Box(size: (1.0, 1.0, 1.0)), color: (200, 120, 40, 255))",
    )
    .unwrap();
    std::fs::write(assets.join("shared/note.txt"), b"a note").unwrap();
    std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
    let baked = dir.join("baked");
    trino_asset_pipeline::bake_all(&assets, Target::Pc, &baked).unwrap_or_else(|e| panic!("{e}"));
    baked
}

struct Host {
    renderer: PcRenderer,
    audio: PcAudio,
    platform: PcPlatform,
    loader: GroupLoader,
}

impl Host {
    fn new(baked: &Path, budget: Duration) -> Option<Host> {
        let mut renderer = common::headless(SimProfile::Native)?;
        let mut audio = PcAudio::new_offline(48_000);
        let mut platform = PcPlatform::new(&SimProfile::Native.caps());
        upload_assets(baked, &mut renderer, &mut audio, &mut platform, None).unwrap();
        let mut loader = GroupLoader::new(baked, &renderer, &mut platform);
        loader.set_budget(budget);
        Some(Host {
            renderer,
            audio,
            platform,
            loader,
        })
    }

    fn pump(&mut self) {
        self.loader
            .pump(&mut self.renderer, &mut self.audio, &mut self.platform);
    }

    /// Pump until `group` is ready or failed, noting its progress.
    fn load(&mut self, group: GroupId, progress: &mut Vec<u8>) -> LoadState {
        let from = Instant::now();
        loop {
            self.pump();
            match self.platform.group_state(group) {
                LoadState::Loading { progress: p } => progress.push(p),
                state => return state,
            }
            assert!(from.elapsed() < Duration::from_secs(60), "never loaded");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Wait for every load thread to end.
    fn threads_end(&self) {
        let from = Instant::now();
        while self.loader.running_loads() > 0 {
            assert!(
                from.elapsed() < Duration::from_secs(10),
                "a load's thread is still waiting"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn assets(&self) -> (u32, usize) {
        (
            self.platform.memory().assets(),
            self.loader.resident_assets(),
        )
    }

    /// Every big sprite small on the screen, and the crate.
    fn picture(&mut self) -> Vec<u8> {
        let r = &mut self.renderer;
        r.begin_frame(Color::BLACK);
        r.set_camera(&Camera3 {
            eye: Vec3::new(2.0, 2.0, 3.0),
            target: Vec3::ZERO,
            ..Camera3::default()
        });
        r.draw_model(
            ModelId::from_path("models/crate"),
            &Transform3::default(),
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        for i in 0..SPRITES {
            let pos = Vec2::new((i % 10) as f32 * 40.0, (i / 10) as f32 * 40.0);
            r.draw_sprite(
                SpriteId::from_path(&format!("sprites/big_{i}")),
                pos,
                &SpriteParams {
                    scale: Vec2::new(32.0 / SIDE as f32, 32.0 / SIDE as f32),
                    ..SpriteParams::DEFAULT
                },
            );
        }
        r.end_frame();
        assert_eq!(r.stats().not_loaded, 0);
        r.read_offscreen()
    }
}

#[test]
fn a_budgeted_load_ends_as_a_whole_one_does() {
    let dir = tempfile::tempdir().unwrap();
    let baked = bake(dir.path());
    let Some(mut whole) = Host::new(&baked, Duration::MAX) else {
        return;
    };
    whole.platform.load_group(BIG);
    whole.platform.load_group(SMALL);
    whole.pump();
    assert_eq!(whole.platform.group_state(BIG), LoadState::Ready);
    assert_eq!(whole.platform.group_state(SMALL), LoadState::Ready);

    let mut sliced = Host::new(&baked, Duration::from_millis(1)).unwrap();
    sliced.platform.load_group(BIG);
    sliced.platform.load_group(SMALL);
    let mut progress = Vec::new();
    // The second group waits for the first.
    while sliced.platform.group_state(BIG) != LoadState::Ready {
        assert_ne!(sliced.platform.group_state(SMALL), LoadState::Ready);
        sliced.pump();
        if let LoadState::Loading { progress: p } = sliced.platform.group_state(BIG) {
            progress.push(p);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(progress.windows(2).all(|w| w[0] <= w[1]), "{progress:?}");
    assert!(progress.len() > 1, "loaded in one pump");
    assert_eq!(sliced.load(SMALL, &mut Vec::new()), LoadState::Ready);

    assert_eq!(sliced.assets(), whole.assets());
    for i in 0..SPRITES {
        let id = SpriteId::from_path(&format!("sprites/big_{i}"));
        assert_eq!(
            sliced.renderer.sprite_bytes(id),
            whole.renderer.sprite_bytes(id),
            "big_{i}"
        );
    }
    let note = BlobId::from_path("blobs/note");
    assert_eq!(sliced.platform.group_blob(note), Some(&b"a note"[..]));
    assert_eq!(whole.platform.group_blob(note), Some(&b"a note"[..]));
    assert!(sliced.picture() == whole.picture(), "the frames differ");
    sliced.threads_end();
    whole.threads_end();
}

#[test]
fn an_unload_midway_frees_everything_and_stops_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let baked = bake(dir.path());
    let Some(mut host) = Host::new(&baked, Duration::ZERO) else {
        return;
    };
    let empty = host.assets();
    host.platform.load_group(BIG);
    for _ in 0..3 {
        host.pump();
    }
    assert!(matches!(
        host.platform.group_state(BIG),
        LoadState::Loading { .. }
    ));
    assert_eq!(host.assets().1, 3, "one asset a pump");
    // Long enough for the thread to fill what it may hold ahead and wait.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(host.loader.running_loads(), 1);
    host.platform.unload_group(BIG);
    host.pump();
    assert_eq!(host.platform.group_state(BIG), LoadState::Unloaded);
    assert_eq!(host.assets(), empty);
    host.threads_end();
    // And it loads again from the start.
    host.loader.set_budget(Duration::MAX);
    host.platform.load_group(BIG);
    host.pump();
    assert_eq!(host.platform.group_state(BIG), LoadState::Ready);
}

#[test]
fn a_damaged_entry_fails_the_group_and_frees_it() {
    let dir = tempfile::tempdir().unwrap();
    let baked = bake(dir.path());
    // Three quarters in is a late sprite's data: others load before it.
    let bundle = baked.join("groups/big.tbnd");
    let mut bytes = std::fs::read(&bundle).unwrap();
    let at = bytes.len() / 4 * 3;
    bytes[at] ^= 0x5A;
    std::fs::write(&bundle, bytes).unwrap();
    let Some(mut host) = Host::new(&baked, Duration::from_millis(8)) else {
        return;
    };
    let empty = host.assets();
    host.platform.load_group(BIG);
    host.platform.load_group(SMALL);
    assert_eq!(host.load(BIG, &mut Vec::new()), LoadState::Failed);
    assert_eq!(host.assets(), empty, "a failed group keeps nothing");
    // The group behind it is not held up.
    assert_eq!(host.load(SMALL, &mut Vec::new()), LoadState::Ready);
    host.threads_end();
}

/// The bound on a frame, timed. A measurement, so not run with the others:
/// `cargo test --release -p trino-runner-pc --test group_stream -- --ignored
/// --nocapture`.
#[test]
#[ignore = "times pumps"]
fn a_pump_takes_its_budget_and_one_asset_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let baked = bake(dir.path());
    let budget = Duration::from_millis(8);
    let Some(mut host) = Host::new(&baked, budget) else {
        return;
    };
    host.platform.load_group(BIG);
    let mut pumps = Vec::new();
    while host.platform.group_state(BIG) != LoadState::Ready {
        let from = Instant::now();
        host.pump();
        pumps.push(from.elapsed());
        // A frame's worth of other work.
        std::thread::sleep(Duration::from_millis(8));
    }
    let max = pumps.iter().max().copied().unwrap_or_default();
    println!(
        "{} pumps of {SPRITES} MB, the longest {:.2} ms at an 8 ms budget",
        pumps.len(),
        max.as_secs_f64() * 1e3
    );
    assert!(max < budget + Duration::from_millis(3), "{max:?}");
}
