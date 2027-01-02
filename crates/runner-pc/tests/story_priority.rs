//! A story started over a level half loaded (issue #380): its panels' groups
//! go ahead, the level keeps what it read and goes on, and the first panel
//! shows long before the level is ready. One bundle step a frame (a zero
//! budget), so the order is the same on every machine. GPU-gated
//! (`TRINO_REQUIRE_GPU=1` fails instead of skipping).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use trino_core::story::{StoryBlob, StoryButtons, StoryEnv, StoryPlayer, StoryState};
use trino_core::ui::UiStrings;
use trino_core::{
    AccessSettings, Audio, Color, Game, GroupId, InputState, LangId, LoadState, Platform,
    PlayersInput, Renderer,
};
use trino_platform_pc::SimProfile;
use trino_runner_pc::headless::{
    AssetSource, GroupPolicy, Headless, HeadlessConfig, HeadlessError,
};

const LEVEL: GroupId = GroupId::from_name("level");
/// Far more entries than one step decodes (a step takes a thread's worth).
const LEVEL_SPRITES: usize = 400;
/// The step the story starts on: the level is part way by then.
const START: u32 = 4;

struct Recap {
    /// The story's name and the group it plays over.
    name: &'static str,
    over: GroupId,
    /// The steps the group is asked for and the story starts on.
    load_at: u32,
    start_at: u32,
    story: Option<StoryBlob>,
    player: StoryPlayer,
    step: u32,
    /// The level's progress after every step, 100 once ready.
    level: Vec<u8>,
    shown: Option<u32>,
    ready: Option<u32>,
}

impl Recap {
    fn new(name: &'static str, over: GroupId, load_at: u32, start_at: u32) -> Recap {
        Recap {
            name,
            over,
            load_at,
            start_at,
            story: None,
            player: StoryPlayer::new(),
            step: 0,
            level: Vec::new(),
            shown: None,
            ready: None,
        }
    }
}

struct NoText;

impl UiStrings for NoText {
    fn get(&self, _: &str) -> Option<&str> {
        None
    }
}

impl Game for Recap {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        _: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        if self.step == self.load_at {
            platform.load_group(self.over);
        }
        if self.step == self.start_at {
            self.player.start(Some(self.over));
        }
        let blob = self.story.get_or_insert_with(|| StoryBlob::new(self.name));
        if let Some(story) = blob.get(platform) {
            let env = StoryEnv::new(&NoText, LangId::new("en-US"), platform.access());
            self.player
                .update(story, platform, audio, StoryButtons::default(), &env, dt);
        }
        if self.shown.is_none() && self.player.state() == StoryState::Playing {
            self.shown = Some(self.step);
        }
        match platform.group_state(self.over) {
            LoadState::Loading { progress } => self.level.push(progress),
            LoadState::Ready => {
                self.level.push(100);
                self.ready.get_or_insert(self.step);
            }
            _ => self.level.push(0),
        }
        self.step += 1;
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::BLACK);
        if let Some(story) = self.story.as_ref().and_then(StoryBlob::story) {
            let env = StoryEnv::new(&NoText, LangId::new("en-US"), AccessSettings::default());
            self.player.draw(r, story, &env);
        }
        r.end_frame();
    }
}

/// A project with a big level group and a story of two panels, each with
/// its own group.
fn project() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects/recap");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("assets/shared")).unwrap();
    std::fs::create_dir_all(root.join("stories")).unwrap();
    let file = std::fs::File::create(root.join("assets/shared/tile.png")).unwrap();
    let mut png = png::Encoder::new(file, 16, 16);
    png.set_color(png::ColorType::Rgba);
    png.write_header()
        .unwrap()
        .write_image_data(&[255; 16 * 16 * 4])
        .unwrap();
    let mut manifest =
        String::from("version = 1\n[groups.level]\n[groups.recap_p1]\n[groups.recap_p2]\n");
    let mut sprite = |name: &str, group: &str| {
        write!(
            manifest,
            "[sprites.{name}]\nfile = \"tile.png\"\nformats = {{ pc = \"RGBA8\" }}\n\
             groups = [\"{group}\"]\n"
        )
        .unwrap();
    };
    for i in 0..LEVEL_SPRITES {
        sprite(&format!("level_{i}"), "level");
    }
    sprite("p1", "recap_p1");
    sprite("p2", "recap_p2");
    std::fs::write(root.join("assets/manifest.toml"), manifest).unwrap();
    let panel = |n: u32| {
        format!(
            "(layers: [(image: \"sprites/p{n}\", depth: 1.0)], hold: Time(1.0), \
             group: Some(\"recap_p{n}\"))"
        )
    };
    std::fs::write(
        root.join("stories/recap.story.ron"),
        format!("(panels: [{}, {}])", panel(1), panel(2)),
    )
    .unwrap();
    root
}

#[test]
fn the_first_panel_shows_before_the_level_behind_it_is_ready() {
    let root = project();
    let cfg = HeadlessConfig::new("recap", SimProfile::Native)
        .assets(AssetSource::bake(root.join("assets"), root.join("baked")))
        .groups(GroupPolicy::Budgeted(Duration::ZERO));
    let mut run = match Headless::new(cfg, |_| Recap::new("recap", LEVEL, 0, START)) {
        Ok(r) => r,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    for _ in 0..600 {
        run.step(&PlayersInput::default());
        if run.game().player.is_done() {
            break;
        }
    }
    let game = run.game();
    let (shown, ready) = (
        game.shown.expect("a panel showed"),
        game.ready.expect("the level loaded"),
    );
    let at_start = game.level[START as usize];
    assert!(
        at_start > 0 && at_start < 100,
        "the level was part way: {at_start} %"
    );
    assert!(
        shown < ready,
        "shown at step {shown}, level ready at {ready}"
    );
    assert!(shown <= START + 3, "the panel waited: step {shown}");
    // Set aside and taken up again, never started over.
    assert!(
        game.level.windows(2).all(|w| w[0] <= w[1]),
        "{:?}",
        game.level
    );
    assert!(game.player.is_done());
}
