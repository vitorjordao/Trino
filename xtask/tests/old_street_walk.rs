//! The committed walk (`examples/old-street/walk.trec`, issue #361) on the PC
//! with no window: the game draws the baked street, ends on the recording's
//! hashes, goes into the house and comes back. The room is not drawn while the
//! door is shut, and one that loads late is behind the stand-in, on the same
//! hashes. 30 s after the door shuts the room's group is unloaded, and the walk
//! in again loads it before the door is open. The scene's lawns are drawn
//! (`Shown::plants`). The walls and the floor are checked frame by frame in the
//! game's own `walk` test.
//! Pictures go to `target/evidence/old-street-walk`. GPU-gated like the goldens
//! (`TRINO_REQUIRE_GPU=1` turns a missing adapter into a failure).
//!
//! Drawing the whole street for 896 frames takes minutes on a software
//! adapter, so the gate simulates every frame (hashes, floor, door) and draws
//! one in [`STRIDE`]: what is asked of a picture (nothing missing, the room
//! behind its door) is asked of those alone. The ignored test draws them all:
//! `cargo test -p xtask --test old_street_walk -- --ignored`.

use std::path::PathBuf;

use old_street::{HINGE, OldStreetGame, Shown};
use trino_core::replay::{Check, Replay};
use trino_core::{
    Audio, BlobId, Game, GroupId, InputState, LoadState, Platform, PlayersInput, Renderer,
};
use trino_platform_pc::SimProfile;
use trino_runner_pc::golden::headless_or_skip;
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig};

/// The gate draws one frame in this many.
const STRIDE: u32 = 8;

/// A walk, on this machine or on one with a slower disk.
trait Walk: Game {
    fn walk(&self) -> &OldStreetGame;
}

impl Walk for OldStreetGame {
    fn walk(&self) -> &OldStreetGame {
        self
    }
}

/// The room's group is late: it says it is loading until the door has stood
/// open for a while.
struct Late {
    game: OldStreetGame,
    open_frames: u32,
    /// Every group the game asked for.
    asked: Vec<GroupId>,
}

const LATE_FRAMES: u32 = 40;

struct Held<'a> {
    platform: &'a mut dyn Platform,
    hold: bool,
    asked: &'a mut Vec<GroupId>,
}

impl Held<'_> {
    fn held(&self, group: GroupId) -> bool {
        self.hold && group == GroupId::from_name("old_street_room")
    }
}

impl Platform for Held<'_> {
    fn now_micros(&self) -> u64 {
        self.platform.now_micros()
    }
    fn log(&self, message: &str) {
        self.platform.log(message);
    }
    fn blob(&self, id: BlobId) -> Option<&'static [u8]> {
        self.platform.blob(id)
    }
    fn group_blob(&self, id: BlobId) -> Option<&[u8]> {
        self.platform.group_blob(id)
    }
    fn load_group(&mut self, group: GroupId) -> LoadState {
        if !self.asked.contains(&group) {
            self.asked.push(group);
        }
        // It loads all the while: the game is told late.
        let state = self.platform.load_group(group);
        if self.held(group) {
            return LoadState::Loading { progress: 0 };
        }
        state
    }
    fn unload_group(&mut self, group: GroupId) {
        self.platform.unload_group(group);
    }
    fn group_state(&self, group: GroupId) -> LoadState {
        if self.held(group) {
            return LoadState::Loading { progress: 0 };
        }
        self.platform.group_state(group)
    }
}

impl Game for Late {
    fn update(&mut self, input: &InputState, audio: &mut dyn Audio, dt: f32) {
        self.game.update(input, audio, dt);
    }
    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        let mut held = Held {
            platform,
            hold: self.open_frames < LATE_FRAMES,
            asked: &mut self.asked,
        };
        self.game.update_with(&mut held, input, audio, dt);
        self.open_frames += (self.game.sim.door.amount() > 0.0) as u32;
    }
    fn render(&mut self, r: &mut dyn Renderer) {
        self.game.render(r);
    }
    fn state_hash(&self) -> Option<u64> {
        self.game.state_hash()
    }
}

impl Walk for Late {
    fn walk(&self) -> &OldStreetGame {
        &self.game
    }
}

/// The walk, with the room's group watched from outside.
struct Watched {
    game: OldStreetGame,
    room: LoadState,
}

impl Game for Watched {
    fn update(&mut self, input: &InputState, audio: &mut dyn Audio, dt: f32) {
        self.game.update(input, audio, dt);
    }
    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        self.game.update_with(platform, input, audio, dt);
        self.room = platform.group_state(GroupId::from_name("old_street_room"));
    }
    fn render(&mut self, r: &mut dyn Renderer) {
        self.game.render(r);
    }
    fn state_hash(&self) -> Option<u64> {
        self.game.state_hash()
    }
}

impl Walk for Watched {
    fn walk(&self) -> &OldStreetGame {
        &self.game
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The harness with the street baked, or `None` with no GPU.
fn harness<G: Walk>(
    name: &str,
    size: (u32, u32),
    make: impl FnOnce(trino_core::Vec2) -> G,
) -> Option<Headless<G>> {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let cfg = HeadlessConfig::new("old-street", SimProfile::Native)
        .assets(AssetSource::bake(root().join("assets"), out))
        .size(size.0, size.1);
    headless_or_skip(cfg, make)
}

/// Replay the recording, holding every frame to its hashes, drawing one in
/// `stride`, and hand what was last drawn to `frame` with whether it is this
/// frame's.
fn replay<G: Walk>(
    h: &mut Headless<G>,
    stride: u32,
    mut frame_of: impl FnMut(&mut Headless<G>, u32, Shown, bool),
) {
    let bytes = std::fs::read(root().join("examples/old-street/walk.trec")).unwrap();
    let mut replay = Replay::new(&bytes, "old-street").unwrap();
    assert!(matches!(replay.start(h.game()), Check::Match));
    let mut frames = 0u32;
    while let Some(frame) = replay.next_frame() {
        let frame = frame.unwrap();
        let drawn = frames.is_multiple_of(stride);
        if drawn {
            h.step_with(&frame.players, frame.dt);
        } else {
            h.step_no_render_with(&frame.players, frame.dt);
        }
        let check = replay.check(&frame, h.game());
        assert!(
            !matches!(check, Check::Diverged { .. }),
            "frame {frames}: {:?}",
            replay.diverged
        );
        frames += 1;
        let shown = h.game().walk().shown();
        assert!(
            !shown.open || shown.loaded || shown.covered,
            "frame {frames}: an empty room behind the open door"
        );
        frame_of(h, frames, shown, drawn);
    }
    assert!(replay.checked > 10);
}

#[test]
fn the_recorded_walk_goes_into_the_house_and_back() {
    walk_in_and_back("old-street-walk", STRIDE, (320, 180));
}

#[test]
#[ignore = "draws all 896 frames, minutes on a software adapter"]
fn every_frame_of_the_walk_is_drawn_right() {
    walk_in_and_back("old-street-walk-all", 1, (640, 360));
}

fn walk_in_and_back(name: &str, stride: u32, size: (u32, u32)) {
    let Some(mut h) = harness(name, size, OldStreetGame::new) else {
        return;
    };
    let evidence = root().join("target/evidence/old-street-walk");
    std::fs::create_dir_all(&evidence).unwrap();
    let mut wanted = vec!["street", "threshold", "room"];
    let (mut deepest, mut opened) = (0.0f32, false);
    let (mut fewest, mut room_seen, mut street_only) = (u32::MAX, 0, 0);
    let mut plants = 0;
    replay(&mut h, stride, |h, frames, shown, drawn| {
        let game = h.game();
        let feet = game.sim.feet();
        // (The street falls to the south, to 1 m below the origin.)
        assert!(feet.y > -1.1, "frame {frames}: fell to {feet:?}");
        if (3.0..9.0).contains(&feet.z) {
            deepest = deepest.max(feet.x);
        }
        opened |= game.sim.door.amount() == 1.0;
        let (ready, deep_in) = (game.street_ready(), feet.x > 4.9);
        let stats = h.stats();
        if ready && drawn {
            // The street is drawn, with everything it asks for; only the
            // room's may be coming, behind the stand-in.
            fewest = fewest.min(stats.models);
            plants = plants.max(shown.plants);
            assert!(
                (!shown.loaded && shown.room_drawn) || stats.not_loaded == 0,
                "frame {frames}: {} draws not loaded, {shown:?}",
                stats.not_loaded
            );
            // Shut, and seen from the street, the room costs nothing.
            assert!(
                shown.open || shown.indoors || !shown.room_drawn,
                "frame {frames}: the room drawn behind a shut door"
            );
            room_seen += (shown.room_drawn && shown.loaded) as u32;
            street_only += !shown.room_drawn as u32;
        }
        let here = match wanted.first() {
            Some(&"street") => game.street_ready() && frames > 30,
            Some(&"threshold") => opened && (feet.x - HINGE.x).abs() < 0.3,
            Some(&"room") => deep_in,
            _ => false,
        };
        if here && drawn {
            let name = wanted.remove(0);
            h.frame()
                .write_png(&evidence.join(format!("{name}.png")))
                .unwrap();
        }
    });
    assert!(wanted.is_empty(), "never reached {wanted:?}");
    assert!(opened, "the door never opened");
    assert!(
        plants > 150,
        "the lawns: {plants} plants at most in a frame"
    );
    assert!(deepest > 4.9, "never deep in the room: {deepest}");
    println!("at least {fewest} models a frame, the room in {room_seen}, not in {street_only}");
    assert!(
        fewest > 20 && fewest < u32::MAX,
        "a frame drew {fewest} models"
    );
    assert!(
        room_seen > 30 / stride && street_only > 30 / stride,
        "the room drawn in {room_seen} frames, culled in {street_only}"
    );
    let game = h.game();
    assert_eq!(game.sim.door.amount(), 0.0);
    let feet = game.sim.feet();
    assert!(
        feet.x.abs() < 0.2 && (feet.z + 2.0).abs() < 0.2,
        "not back on the street: {feet:?}"
    );
}

/// The street's own warm-up, done while it loads, leaves no frame of the walk a
/// pipeline to build: not the first that shows it, nor the room's.
#[test]
fn a_warmed_walk_builds_no_pipeline_in_a_frame() {
    let Some(mut h) = harness("old-street-warm", (320, 180), OldStreetGame::new) else {
        return;
    };
    let (r, ..) = h.parts();
    old_street::warm_up(r);
    let started = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(started.elapsed().as_secs() < 300);
        r.begin_frame(trino_core::Color::BLACK);
        r.end_frame();
    }
    let before = r.pipeline_counts().render_thread;
    let (mut street, mut room) = (false, false);
    replay(&mut h, 8, |h, frames, shown, drawn| {
        street |= h.game().street_ready();
        room |= shown.room_drawn && shown.loaded;
        if drawn {
            let built = h.parts().0.pipeline_counts().render_thread - before;
            assert_eq!(built, 0, "frame {frames} built {built} pipelines");
        }
    });
    assert!(street && room, "street {street}, room {room}");
}

/// Thirty seconds on the street, at the harness's 60 steps a second.
const AWAY: u32 = 30 * 60;

#[test]
fn a_shut_room_is_unloaded_and_loaded_again_on_the_way_back_in() {
    let watched = |screen| Watched {
        game: OldStreetGame::new(screen),
        room: LoadState::Unloaded,
    };
    let Some(mut h) = harness("old-street-again", (320, 180), watched) else {
        return;
    };
    let mut loaded = false;
    replay(&mut h, STRIDE, |h, _, _, _| {
        loaded |= h.game().room == LoadState::Ready;
    });
    assert!(loaded, "the room never loaded");
    stand(&mut h);

    // In again, by the same bot from where the recording ends.
    let mut bot = old_street::bot::Bot::new();
    let (mut frames, mut inside, mut opened) = (0u32, false, false);
    while !bot.done() {
        let mut players = PlayersInput::default();
        players.players[0] = bot.input(&h.game().game.sim);
        let drawn = frames.is_multiple_of(STRIDE);
        if drawn {
            h.step(&players);
        } else {
            h.step_no_render(&players);
        }
        frames += 1;
        assert!(
            frames < 3000,
            "the bot is stuck at {:?}",
            h.game().game.sim.feet()
        );
        let shown = h.game().game.shown();
        assert!(
            !shown.open || shown.loaded || shown.covered,
            "frame {frames}: an empty room behind the open door"
        );
        if drawn && shown.loaded {
            assert_eq!(h.stats().not_loaded, 0, "frame {frames}: {shown:?}");
        }
        opened |= shown.open && h.game().room == LoadState::Ready;
        inside |= drawn && shown.indoors && shown.room_drawn && shown.loaded;
    }
    assert!(opened, "the door opened on a room that was not loaded");
    assert!(inside, "never drawn from inside the room");
    stand(&mut h);
}

/// Stand on the street with the door shut: the room's group leaves.
fn stand(h: &mut Headless<Watched>) {
    assert_eq!(h.game().game.sim.door.amount(), 0.0);
    let players = PlayersInput::default();
    for frame in 0..AWAY {
        if frame.is_multiple_of(AWAY / 4) {
            h.step(&players);
            assert_eq!(h.stats().not_loaded, 0, "away {frame}");
        } else {
            h.step_no_render(&players);
        }
    }
    assert_eq!(h.game().room, LoadState::Unloaded, "the room never left");
}

#[test]
fn a_room_that_loads_late_is_covered_and_the_walk_does_not_wait() {
    late_room("old-street-late", STRIDE, (320, 180));
}

#[test]
#[ignore = "draws all 896 frames, minutes on a software adapter"]
fn a_late_room_is_covered_on_every_frame() {
    late_room("old-street-late-all", 1, (640, 360));
}

fn late_room(name: &str, stride: u32, size: (u32, u32)) {
    let late = |screen| Late {
        game: OldStreetGame::new(screen),
        open_frames: 0,
        asked: Vec::new(),
    };
    let Some(mut h) = harness(name, size, late) else {
        return;
    };
    let (mut covered, mut room_after) = (0u32, false);
    // Every frame is held to the recording's hashes: nothing waits on a load.
    replay(&mut h, stride, |_, _, shown, drawn| {
        covered += (drawn && shown.covered) as u32;
        room_after |= covered > 0 && shown.loaded && !shown.covered && shown.room_drawn;
    });
    assert!(
        covered > 10 / stride,
        "the stand-in covered only {covered} frames"
    );
    assert!(room_after, "the room never came");
    // The marks' textures are in their own group: without it they draw white.
    for group in old_street::REQUIRES {
        assert!(h.game().asked.contains(group), "never asked for {group:?}");
    }
}
