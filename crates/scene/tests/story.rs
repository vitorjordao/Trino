//! Story scenes end to end without a device (issue #380): the RON, the TSTO
//! blob the core reads, and the player's timeline, buttons, loads and sound.

use std::cell::RefCell;

use trino_core::story::{
    Hold, Story, StoryButtons, StoryEnv, StoryEvent, StoryPlayer, StoryState, camera_at, layer_rect,
};
use trino_core::ui::UiStrings;
use trino_core::{
    AccessSettings, Audio, AudioFeatures, Bus, GroupHolder, GroupId, GroupTable, LangId, LoadState,
    MusicId, Platform, SoundId, SoundParams, StateHasher, Vec2, VoiceId,
};
use trino_scene::story::{StoryDef, VOICE_TAIL, to_tsto, validate};
use trino_scene::ui::Platform as Family;

const STORY: &str = r#"(
    panels: [
        (
            layers: [
                (image: "sprites/sky", depth: 1.0, visible_on: [Pc, Web, N3ds]),
                (image: "sprites/back", depth: 0.8, visible_on: [N64]),
                (image: "sprites/man", depth: 0.2),
            ],
            camera: [(t: 0.0, at: (0.0, 0.0), zoom: 1.0), (t: 2.0, at: (0.2, -0.1), zoom: 1.5)],
            text: "story.one",
            voice: Some("sounds/one"),
            voices: [("pt-BR", "sounds/one_pt")],
            enter: Fade(0.5),
            group: Some("p1"),
        ),
        (
            layers: [(image: "sprites/man", depth: 0.2)],
            text: "story.two",
            hold: Input,
            group: Some("p2"),
        ),
        (layers: [(image: "sprites/man", depth: 0.2)], hold: Time(1.0)),
    ],
    music: Some("music/theme"),
)"#;

fn bake(def: &StoryDef, platform: Family) -> Vec<u8> {
    to_tsto(def, platform, &|_| Some((160, 120)), &|s| match s {
        "sounds/one" => Some(1.0),
        "sounds/one_pt" => Some(1.5),
        _ => None,
    })
    .expect("the story bakes")
}

struct Texts;

impl UiStrings for Texts {
    fn get(&self, key: &str) -> Option<&str> {
        Some(match key {
            "story.one" => "One.",
            _ => "Two.",
        })
    }
}

#[derive(Default)]
struct Loads {
    /// Frames each group takes to load.
    slow: u32,
    asked: Vec<(u32, u32)>,
    /// Who holds what, as a backend keeps it.
    holds: GroupTable,
    first: Vec<u32>,
    freed: Vec<u32>,
}

impl Platform for Loads {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, _: &str) {}
    fn load_group(&mut self, group: GroupId) -> LoadState {
        self.load_group_for(group, GroupHolder::Game)
    }
    fn unload_group(&mut self, group: GroupId) {
        self.unload_group_for(group, GroupHolder::Game);
    }
    fn load_group_for(&mut self, group: GroupId, by: GroupHolder) -> LoadState {
        if by == GroupHolder::Story {
            self.first.push(group.0);
        }
        self.holds.add(group);
        self.holds.request_hold(group, by);
        match self.asked.iter_mut().find(|(g, _)| *g == group.0) {
            Some((_, n)) => *n += 1,
            None => self.asked.push((group.0, 0)),
        }
        self.group_state(group)
    }
    fn unload_group_for(&mut self, group: GroupId, by: GroupHolder) {
        self.holds.release(group, by);
        while let Some(g) = self.holds.take_free() {
            self.freed.push(g.0);
            self.asked.retain(|(a, _)| *a != g.0);
        }
    }
    fn group_state(&self, group: GroupId) -> LoadState {
        match self.asked.iter().find(|(g, _)| *g == group.0) {
            Some((_, n)) if *n >= self.slow => LoadState::Ready,
            Some((_, n)) => LoadState::Loading {
                progress: (*n * 100 / (self.slow + 1)) as u8,
            },
            None => LoadState::Unloaded,
        }
    }
}

#[derive(Default)]
struct Heard {
    log: RefCell<Vec<String>>,
    bus_pause: bool,
}

impl Heard {
    fn note(&self, s: String) {
        self.log.borrow_mut().push(s);
    }
    fn count(&self, s: &str) -> usize {
        self.log.borrow().iter().filter(|l| *l == s).count()
    }
}

impl Audio for Heard {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {
        self.note("music".into());
    }
    fn stop_music(&mut self) {
        self.note("stop music".into());
    }
    fn set_master_volume(&mut self, _: f32) {}
    fn play_voice(&mut self, sound: SoundId, params: &SoundParams, _: bool) -> Option<VoiceId> {
        assert_eq!(params.bus, Some(Bus::Voice));
        self.note(format!("voice {:08x}", sound.0));
        Some(VoiceId(1))
    }
    fn stop_voice(&mut self, _: VoiceId) {
        self.note("stop voice".into());
    }
    fn pause_bus(&mut self, _: Bus) {
        self.note("pause bus".into());
    }
    fn resume_bus(&mut self, _: Bus) {
        self.note("resume bus".into());
    }
    fn audio_features(&self) -> AudioFeatures {
        AudioFeatures {
            bus_pause: self.bus_pause,
            ..AudioFeatures::NONE
        }
    }
}

fn voice(name: &str) -> String {
    format!("voice {:08x}", trino_core::asset_id(name))
}

const DT: f32 = 1.0 / 60.0;

struct Rig {
    bytes: Vec<u8>,
    player: StoryPlayer,
    loads: Loads,
    heard: Heard,
    lang: LangId,
    access: AccessSettings,
}

impl Rig {
    fn new() -> Rig {
        let def = StoryDef::from_ron(STORY).unwrap();
        let mut rig = Rig {
            bytes: bake(&def, Family::Pc),
            player: StoryPlayer::new(),
            loads: Loads::default(),
            heard: Heard::default(),
            lang: LangId::new("en-US"),
            access: AccessSettings::default(),
        };
        rig.player.start(None);
        rig
    }

    fn step(&mut self, buttons: StoryButtons) -> StoryEvent {
        let story = Story::parse(&self.bytes).unwrap();
        let env = StoryEnv::new(&Texts, self.lang, self.access);
        self.player
            .update(&story, &mut self.loads, &mut self.heard, buttons, &env, DT)
    }

    fn run(&mut self, frames: u32) -> Vec<(u32, StoryEvent)> {
        (0..frames)
            .filter_map(|f| {
                let e = self.step(StoryButtons::default());
                (e != StoryEvent::None).then_some((f, e))
            })
            .collect()
    }

    fn hash(&self) -> u64 {
        let mut h = StateHasher::new();
        self.player.state_hash(&mut h);
        h.value()
    }
}

fn advance() -> StoryButtons {
    StoryButtons {
        advance: true,
        ..StoryButtons::default()
    }
}

#[test]
fn the_blob_says_what_the_text_says() {
    let def = StoryDef::from_ron(STORY).unwrap();
    assert_eq!(StoryDef::from_ron(&def.to_ron()).unwrap(), def);
    let pc = bake(&def, Family::Pc);
    let story = Story::parse(&pc).unwrap();
    assert_eq!(story.panels, 3);
    assert!(story.skippable);
    let p = story.panel(0);
    // The longest voice and the tail: every language, one timeline.
    assert_eq!((p.hold, p.seconds), (Hold::Voice, 1.5 + VOICE_TAIL));
    assert_eq!((p.layers, p.keys, p.text), (2, 2, "story.one"));
    assert_eq!(
        story.voice(&p, LangId::new("pt-BR")).0,
        trino_core::asset_id("sounds/one_pt")
    );
    assert_eq!(
        story.voice(&p, LangId::new("es-ES")).0,
        trino_core::asset_id("sounds/one")
    );
    assert_eq!(story.panel(1).hold, Hold::Input);
    let n64 = bake(&def, Family::N64);
    let story = Story::parse(&n64).unwrap();
    let p = story.panel(0);
    assert_eq!(
        story.layer(&p, 0).sprite.0,
        trino_core::asset_id("sprites/back")
    );
    assert_eq!(story.seconds(), Story::parse(&pc).unwrap().seconds());
}

#[test]
fn truncated_and_damaged_blobs_are_refused() {
    let def = StoryDef::from_ron(STORY).unwrap();
    let good = bake(&def, Family::Pc);
    for n in 0..good.len() {
        assert!(Story::parse(&good[..n]).is_err(), "{n} bytes parsed");
    }
    let mut bad = good.clone();
    bad[0] = b'X';
    assert!(Story::parse(&bad).is_err());
}

#[test]
fn messages_name_the_panel() {
    let def = StoryDef::from_ron(
        r#"(panels: [
            (layers: [(image: "sprites/a", depth: 2.0)], hold: Voice),
            (layers: [(image: "sprites/a", depth: 1.0), (image: "sprites/b", depth: 1.0),
                      (image: "sprites/c", depth: 1.0)]),
        ])"#,
    )
    .unwrap();
    let errors = validate(&def).join("\n");
    assert!(errors.contains("panel 1: layer 1: depth 2"), "{errors}");
    assert!(
        errors.contains("panel 1: hold Voice without a voice"),
        "{errors}"
    );
    // Three layers are the PC's business; the N64's bake refuses them.
    assert!(!errors.contains("panel 2"), "{errors}");
    let three = StoryDef::from_ron(
        r#"(panels: [(layers: [(image: "sprites/a", depth: 1.0),
                (image: "sprites/b", depth: 0.5), (image: "sprites/c", depth: 0.2)])])"#,
    )
    .unwrap();
    bake(&three, Family::Pc);
    let refused = to_tsto(&three, Family::N64, &|_| Some((160, 120)), &|_| None)
        .unwrap_err()
        .join("\n");
    assert!(refused.contains("panel 1: 3 layers on N64"), "{refused}");
    assert!(StoryDef::from_ron("(panels: [], volume: 3)").is_err());
}

#[test]
fn a_panel_lasts_its_voice_and_waits_for_a_where_asked() {
    let mut rig = Rig::new();
    let events = rig.run(600);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].1, StoryEvent::Panel(0));
    // 2.1 s at 60 Hz.
    assert_eq!(events[1].1, StoryEvent::Panel(1));
    assert!((125..=128).contains(&events[1].0), "{}", events[1].0);
    // Panel 2 waits.
    assert_eq!(
        (rig.player.panel(), rig.player.state()),
        (1, StoryState::Playing)
    );
    rig.step(advance());
    let rest = rig.run(120);
    assert_eq!(rest.last().unwrap().1, StoryEvent::Finished);
    assert!(!rig.player.was_skipped());
    assert_eq!(rig.heard.count("stop music"), 1);
    // Every panel group it loaded was freed again.
    assert_eq!(rig.loads.asked, []);
}

#[test]
fn a_slow_load_waits_and_changes_no_hash() {
    let mut fast = Rig::new();
    let mut slow = Rig::new();
    slow.loads.slow = 40;
    fast.run(60);
    let mut waited = 0;
    while slow.player.state() != StoryState::Playing {
        slow.step(StoryButtons::default());
        waited += 1;
        assert!(waited < 100);
    }
    assert!(waited > 30, "{waited}");
    slow.run(59);
    assert_eq!(fast.player.time(), slow.player.time());
    assert_eq!(fast.hash(), slow.hash());
}

#[test]
fn a_group_behind_the_story_holds_its_end() {
    let mut rig = Rig::new();
    rig.loads.slow = 600;
    rig.player.start(Some(GroupId::from_name("interior")));
    // The panels' groups load at once here: only the wait is slow.
    for name in ["p1", "p2"] {
        rig.loads.load_group(GroupId::from_name(name));
        rig.loads.asked.last_mut().unwrap().1 = 10_000;
    }
    rig.run(200);
    rig.step(advance());
    rig.run(80);
    assert_eq!(rig.player.state(), StoryState::Waiting);
    assert!(rig.player.load_progress() < 100);
    let events = rig.run(600);
    assert_eq!(events.last().map(|e| e.1), Some(StoryEvent::Finished));
    assert!(!rig.loads.freed.contains(&GroupId::from_name("interior").0));
}

#[test]
fn a_held_story_waits_for_what_the_game_prepares() {
    let mut rig = Rig::new();
    rig.player.start(Some(GroupId::from_name("interior")));
    rig.player.set_hold(true);
    rig.run(200);
    rig.step(advance());
    let events = rig.run(200);
    // The panels are over and the group is in: only the hold is left.
    assert_eq!(rig.player.state(), StoryState::Waiting);
    assert!(events.iter().all(|e| e.1 != StoryEvent::Finished));
    rig.player.set_hold(false);
    let events = rig.run(2);
    assert_eq!(events.first().map(|e| e.1), Some(StoryEvent::Finished));
    // A restart forgets it.
    rig.player.set_hold(true);
    rig.player.start(None);
    rig.player.skip(&mut rig.heard);
    rig.run(2);
    assert_eq!(rig.player.state(), StoryState::Done);
}

#[test]
fn pause_holds_the_time_and_the_sound() {
    for bus_pause in [true, false] {
        let mut rig = Rig::new();
        rig.heard.bus_pause = bus_pause;
        rig.run(30);
        let at = rig.player.time();
        let pause = StoryButtons {
            pause: true,
            ..StoryButtons::default()
        };
        rig.step(pause);
        rig.run(100);
        assert_eq!(rig.player.time(), at);
        assert!(rig.player.is_paused());
        rig.step(pause);
        assert!(rig.player.time() > at);
        if bus_pause {
            assert_eq!(rig.heard.count("pause bus"), 1);
            assert_eq!(rig.heard.count("resume bus"), 1);
            assert_eq!(rig.heard.count(&voice("sounds/one")), 1);
        } else {
            assert_eq!(rig.heard.count("stop voice"), 1);
            assert_eq!(rig.heard.count(&voice("sounds/one")), 2);
        }
    }
}

#[test]
fn a_language_change_restarts_the_voice_and_keeps_the_timeline() {
    let mut rig = Rig::new();
    rig.run(30);
    let at = rig.player.time();
    rig.lang = LangId::new("pt-BR");
    rig.step(StoryButtons::default());
    assert_eq!(rig.heard.count(&voice("sounds/one_pt")), 1);
    assert_eq!(rig.player.time(), at + DT);
}

#[test]
fn skip_takes_a_held_button_or_a_toggle() {
    let held = StoryButtons {
        skip_held: true,
        ..StoryButtons::default()
    };
    let mut rig = Rig::new();
    rig.run(10);
    for _ in 0..30 {
        rig.step(held);
    }
    rig.step(StoryButtons::default());
    assert_eq!(rig.player.skip_held(), 0.0, "let go: start over");
    let mut finished = false;
    for _ in 0..60 {
        finished |= rig.step(held) == StoryEvent::Finished;
    }
    assert!(finished && rig.player.was_skipped());

    let mut toggle = Rig::new();
    toggle.access.hold_to_toggle = true;
    toggle.run(10);
    toggle.step(StoryButtons {
        skip_pressed: true,
        ..StoryButtons::default()
    });
    let events = toggle.run(60);
    assert_eq!(events.last().map(|e| e.1), Some(StoryEvent::Finished));
}

#[test]
fn skip_works_while_paused_and_while_loading() {
    let held = StoryButtons {
        skip_held: true,
        ..StoryButtons::default()
    };
    let mut rig = Rig::new();
    rig.loads.slow = 10_000;
    rig.run(3);
    assert_eq!(rig.player.state(), StoryState::Loading);
    for _ in 0..60 {
        rig.step(held);
    }
    assert_eq!(rig.player.state(), StoryState::Done);

    let mut rig = Rig::new();
    rig.run(10);
    rig.heard.bus_pause = true;
    rig.step(StoryButtons {
        pause: true,
        ..StoryButtons::default()
    });
    for _ in 0..60 {
        rig.step(held);
    }
    assert!(rig.player.was_skipped());
    assert_eq!(rig.player.state(), StoryState::Done);
    assert!(!rig.player.is_paused());
    assert_eq!(rig.heard.count("pause bus"), 1);
    assert_eq!(rig.heard.count("resume bus"), 1);
}

#[test]
fn reduced_motion_moves_nothing() {
    let def = StoryDef::from_ron(STORY).unwrap();
    let bytes = bake(&def, Family::Pc);
    let story = Story::parse(&bytes).unwrap();
    let p = story.panel(0);
    let screen = Vec2::new(320.0, 240.0);
    let layer = story.layer(&p, 0);
    let rect = |t: f32, reduce: bool| layer_rect(screen, &layer, camera_at(&story, &p, t, reduce));
    for k in 0..=120 {
        assert_eq!(rect(k as f32 * DT, true), rect(0.0, true));
    }
    assert_ne!(rect(1.0, false), rect(0.0, false));
}

#[test]
fn a_panel_is_asked_ahead_and_the_group_behind_is_not() {
    let mut rig = Rig::new();
    rig.player.start(Some(GroupId::from_name("interior")));
    rig.run(2);
    let first = |name: &str| rig.loads.first.contains(&GroupId::from_name(name).0);
    assert!(first("p1") && first("p2"));
    assert!(!first("interior"));
}

#[test]
fn a_skip_stops_the_panels_loads_so_the_group_behind_is_read_first() {
    let [p1, p2, behind] = ["p1", "p2", "interior"].map(|n| GroupId::from_name(n).0);
    let mut rig = Rig::new();
    rig.loads.slow = 600;
    // The first panel's group is the game's and in; the second is on its way.
    rig.loads.load_group(GroupId(p1));
    rig.loads.asked[0].1 = 10_000;
    rig.player.start(Some(GroupId(behind)));
    rig.run(30);
    assert_eq!(rig.player.state(), StoryState::Playing);
    assert!(rig.loads.freed.is_empty());
    rig.player.skip(&mut rig.heard);
    rig.step(StoryButtons::default());
    assert_eq!(rig.player.state(), StoryState::Waiting);
    assert_eq!(
        rig.loads.freed,
        [p2],
        "neither the game's nor the one behind"
    );
    let events = rig.run(600);
    assert_eq!(events.last().map(|e| e.1), Some(StoryEvent::Finished));
}

#[test]
fn a_group_the_game_loaded_stays_loaded() {
    let mut rig = Rig::new();
    rig.loads.load_group(GroupId::from_name("p1"));
    rig.run(200);
    rig.step(advance());
    rig.run(120);
    assert_eq!(rig.player.state(), StoryState::Done);
    assert_eq!(rig.loads.freed, [GroupId::from_name("p2").0]);
}

#[test]
fn a_cell_that_asks_for_a_panels_group_after_the_story_keeps_it() {
    let p1 = GroupId::from_name("p1");
    let mut rig = Rig::new();
    rig.run(10);
    rig.loads.load_group_for(p1, GroupHolder::Cells);
    rig.run(200);
    rig.step(advance());
    rig.run(120);
    assert_eq!(rig.player.state(), StoryState::Done);
    assert_eq!(rig.loads.group_state(p1), LoadState::Ready);
    assert!(!rig.loads.freed.contains(&p1.0));
    rig.loads.unload_group_for(p1, GroupHolder::Cells);
    assert_eq!(rig.loads.group_state(p1), LoadState::Unloaded);
}

#[test]
fn a_cell_letting_go_leaves_the_panel_on_screen() {
    let p1 = GroupId::from_name("p1");
    let mut rig = Rig::new();
    rig.loads.load_group_for(p1, GroupHolder::Cells);
    rig.run(30);
    let voices = rig.heard.count(&voice("sounds/one"));
    rig.loads.unload_group_for(p1, GroupHolder::Cells);
    rig.run(5);
    assert_eq!(rig.player.state(), StoryState::Playing);
    assert!(rig.player.shows_panel());
    assert_eq!(rig.heard.count(&voice("sounds/one")), voices);
    assert!(rig.loads.freed.is_empty());
}

#[test]
fn a_skip_held_on_past_a_panel_that_never_came_draws_nothing_of_it() {
    let p1 = GroupId::from_name("p1");
    let mut rig = Rig::new();
    rig.loads.slow = 10_000;
    // The game's own load of the panel's group, which it comes in during.
    rig.loads.load_group(p1);
    rig.player.start(Some(GroupId::from_name("interior")));
    let held = StoryButtons {
        skip_held: true,
        skip_pressed: false,
        ..StoryButtons::default()
    };
    // Held well past two holds of the button.
    for _ in 0..180 {
        rig.step(held);
    }
    assert_eq!(rig.player.state(), StoryState::Waiting);
    assert!(!rig.player.shows_panel());
}

#[test]
fn a_seek_or_a_restart_from_a_pause() {
    let mut rig = Rig::new();
    rig.heard.bus_pause = true;
    rig.run(10);
    rig.step(StoryButtons {
        pause: true,
        ..StoryButtons::default()
    });
    rig.player.seek(1, 0.0);
    rig.step(StoryButtons::default());
    assert_eq!(rig.player.state(), StoryState::Playing);
    assert!(rig.player.is_paused());
    assert_eq!(rig.player.time(), 0.0);

    rig.player.start(None);
    rig.step(StoryButtons::default());
    assert!(!rig.player.is_paused());
    assert!(rig.player.time() > 0.0 || rig.player.state() == StoryState::Playing);
    let log = rig.heard.log.borrow();
    let pauses = log.iter().filter(|l| *l == "pause bus").count();
    let resumes = log.iter().filter(|l| *l == "resume bus").count();
    assert_eq!(pauses, resumes, "{log:?}");
}

#[test]
fn a_reload_that_moves_a_panel_to_another_group_loads_it() {
    let mut rig = Rig::new();
    rig.run(30);
    let def = StoryDef::from_ron(&STORY.replace(r#"Some("p1")"#, r#"Some("p9")"#)).unwrap();
    rig.bytes = bake(&def, Family::Pc);
    rig.loads.slow = 3;
    rig.step(StoryButtons::default());
    assert_eq!(rig.player.state(), StoryState::Loading);
    rig.run(10);
    assert_eq!(rig.player.state(), StoryState::Playing);
    let p9 = GroupId::from_name("p9").0;
    assert!(rig.loads.asked.iter().any(|(g, _)| *g == p9));
    let p1 = GroupId::from_name("p1").0;
    assert!(rig.loads.freed.contains(&p1));
}

#[test]
fn a_voice_in_another_language_always_shows_the_caption() {
    let def = StoryDef::from_ron(STORY).unwrap();
    let bytes = bake(&def, Family::Pc);
    let story = Story::parse(&bytes).unwrap();
    assert_eq!(story.voice_lang, LangId::new("en-US"));
    let off = AccessSettings::default();
    let shows = |i: usize, lang: &str, story: &Story<'_>| {
        StoryPlayer::shows_caption(story, &story.panel(i), LangId::new(lang), &off)
    };
    // The default voice's language and a recorded one follow the setting.
    assert!(!shows(0, "en-US", &story) && !shows(0, "pt-BR", &story));
    assert!(shows(0, "es-ES", &story));
    // A silent panel's words always show.
    assert!(shows(1, "en-US", &story));

    let def = StoryDef::from_ron(&STORY.replacen(
        "panels:",
        "voice_language: \"es-ES\",\n    panels:",
        1,
    ))
    .unwrap();
    let bytes = bake(&def, Family::Pc);
    let story = Story::parse(&bytes).unwrap();
    assert!(!shows(0, "es-ES", &story) && shows(0, "en-US", &story));
}

struct OneBlob(trino_core::BlobId, &'static [u8]);

impl Platform for OneBlob {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, _: &str) {}
    fn blob(&self, id: trino_core::BlobId) -> Option<&'static [u8]> {
        (id == self.0).then_some(self.1)
    }
}

#[test]
fn a_name_a_game_cannot_ask_for_is_refused() {
    let mut def = StoryDef::from_ron(STORY).unwrap();
    def.name = "n".repeat(trino_core::story::MAX_NAME);
    assert_eq!(validate(&def), Vec::<String>::new());
    let bytes: &'static [u8] = Box::leak(bake(&def, Family::Pc).into_boxed_slice());
    let platform = OneBlob(
        trino_core::BlobId::from_path(&format!("stories/{}", def.name)),
        bytes,
    );
    let mut blob = trino_core::story::StoryBlob::new(&def.name);
    assert!(blob.get(&platform).is_some());
    def.name.push('n');
    assert!(validate(&def).iter().any(|m| m.contains("over 56 bytes")));
}
