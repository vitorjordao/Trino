//! The `story` self-test step (issue #380, ADR 0136): the engine's demo
//! story (`stories/lamplighter`) played on every target through the real
//! asset groups, with the same timeline everywhere.

use trino_core::i18n::Localizer;
use trino_core::story::{
    StoryBlob, StoryButtons, StoryEnv, StoryEvent, StoryPlayer, StoryState, camera_at, layer_rect,
};
use trino_core::{
    AccessSettings, Audio, CaptionMode, Color, GroupId, LangId, MusicId, Platform, SoundId,
    StateHasher, TextBuf, Vec2,
};

use crate::selftest::GroupHost;

/// The timeline's hash on every target: one entry per frame of panel time.
pub const STORY_HASH: u64 = 0x5b1e_0765_0455_d493;

const DT: f32 = 1.0 / 60.0;
/// The group the story plays over, standing in for the level it covers: big
/// enough to take several frames on a console.
const BEHIND: GroupId = GroupId::from_name("story_behind");
/// Frames the whole story may take, loads included.
const FRAMES: u32 = 60 * 60;

/// A frame of the story's own CPU work (the loader, the update and the
/// draws) must fit a 30 fps frame.
const FRAME_BUDGET_US: u32 = 33_333;

/// A PC or a browser draws one of the story's frames in this many: nothing
/// there is gated, and the browsers' self-test runs close to its time limit.
/// A console draws them all, the ones its budget is held on.
const DRAW_EVERY: u32 = if cfg!(any(target_os = "none", target_os = "horizon")) {
    1
} else {
    10
};

/// The settings the step plays with: captions on, so they are drawn (and
/// timed, and in the golden frame).
const ACCESS: AccessSettings = AccessSettings {
    captions: CaptionMode::All,
    ..AccessSettings::DEFAULT
};

struct Mute;

impl Audio for Mute {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// What the run saw.
pub struct StoryReport {
    pub frames: u32,
    pub hash: u64,
    /// The most a frame's loader, update and draws took.
    pub max_us: u32,
    /// Frames spent waiting for a group.
    pub load_frames: u32,
    /// Whether the group behind was still loading when the first panel
    /// showed.
    pub behind_after: bool,
    /// The frame the group behind was ready in.
    pub behind_frame: u32,
}

/// The story, its player and what it is shown with.
struct Show {
    story: StoryBlob,
    player: StoryPlayer,
    lang: Localizer<'static, 8>,
    current: LangId,
    /// Frames run.
    ran: u32,
}

impl Show {
    fn new(host: &mut dyn GroupHost) -> Show {
        let mut lang = Localizer::new();
        let platform = host.parts().1;
        lang.load(platform);
        lang.set_language(LangId::new("en-US"));
        Show {
            story: StoryBlob::new("lamplighter"),
            player: StoryPlayer::new(),
            lang,
            current: LangId::new("en-US"),
            ran: 0,
        }
    }

    /// One frame as a game runs it: the loader, the update, the picture.
    /// The event, and the CPU microseconds of all but the frame's wait.
    fn frame(
        &mut self,
        host: &mut dyn GroupHost,
        buttons: StoryButtons,
    ) -> Result<(StoryEvent, u32), &'static str> {
        let t0 = host.parts().1.now_micros();
        host.pump();
        let env = StoryEnv::new(&self.lang, self.current, ACCESS);
        let platform = host.parts().1;
        let Some(story) = self.story.get(platform) else {
            return Err("story: stories/lamplighter is missing or broken");
        };
        let event = self
            .player
            .update(story, platform, &mut Mute, buttons, &env, DT);
        let draw = self.ran.is_multiple_of(DRAW_EVERY) || event != StoryEvent::None;
        self.ran += 1;
        if !draw {
            return Ok((event, platform.now_micros().saturating_sub(t0) as u32));
        }
        let before = platform.now_micros();
        let (renderer, _) = host.parts();
        renderer.begin_frame(Color::BLACK);
        let after = host.parts().1.now_micros();
        let (renderer, _) = host.parts();
        self.player.draw(renderer, story, &env);
        let drawn = host.parts().1.now_micros();
        host.parts().0.end_frame();
        let us = before.saturating_sub(t0) + drawn.saturating_sub(after);
        Ok((event, us as u32))
    }

    /// Run until the player is `Playing` panel `panel` at `at` seconds.
    fn play_to(
        &mut self,
        host: &mut dyn GroupHost,
        panel: u8,
        at: f32,
    ) -> Result<(), &'static str> {
        for _ in 0..FRAMES {
            if self.player.panel() == panel
                && self.player.state() == StoryState::Playing
                && self.player.time() >= at
            {
                return Ok(());
            }
            self.frame(host, StoryButtons::default())?;
        }
        Err("story: a panel never came")
    }
}

/// Play the whole story: its panels in order through their asset groups,
/// behind the load of another group, then skip, pause and language at will.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn run(host: &mut dyn GroupHost) -> Result<StoryReport, &'static str> {
    let mut show = Show::new(host);
    show.player.start(Some(BEHIND));
    let mut hash = StateHasher::new();
    let (mut frames, mut max_us, mut load_frames, mut panels) = (0, 0, 0, 0);
    let mut behind_after = None;
    let mut behind_frame = 0;
    while !show.player.is_done() {
        let (event, us) = show.frame(host, StoryButtons::default())?;
        frames += 1;
        max_us = max_us.max(us);
        // The panels' groups go ahead of the one behind: it is never ready
        // while the first panel still waits.
        let ready = host.parts().1.group_state(BEHIND) == trino_core::LoadState::Ready;
        if ready && behind_frame == 0 {
            behind_frame = frames;
        }
        if show.player.state() == StoryState::Playing {
            behind_after.get_or_insert(!ready);
        } else if ready && behind_after.is_none() {
            return Err("story: the group behind loaded before the first panel");
        }
        match show.player.state() {
            StoryState::Playing if show.player.time() > 0.0 => show.player.state_hash(&mut hash),
            StoryState::Loading => load_frames += 1,
            _ => {}
        }
        if let StoryEvent::Panel(n) = event {
            if n != panels {
                return Err("story: panels out of order");
            }
            panels += 1;
        }
        if frames > FRAMES {
            return Err("story: it never ended");
        }
    }
    let hash = hash.value();
    let behind_after = behind_after.unwrap_or(false);
    // The N64 reads it from the cartridge for several frames (a 3DS, and a
    // PC on its usual budget, can finish both in one).
    if cfg!(target_os = "none") && !behind_after {
        return Err("story: the first panel waited for the group behind");
    }
    let platform = host.parts().1;
    if panels != 3 || show.player.was_skipped() {
        return Err("story: three panels, none skipped");
    }
    if platform.group_state(BEHIND) != trino_core::LoadState::Ready {
        return Err("story: the group behind it is not loaded");
    }
    platform.unload_group(BEHIND);
    for name in ["story_p1", "story_p2", "story_p3"] {
        if platform.group_state(GroupId::from_name(name)) == trino_core::LoadState::Ready {
            return Err("story: a panel's group is still loaded");
        }
    }

    // Pause holds the time; a language change goes on; a held B skips.
    let mut show = Show::new(host);
    show.player.start(None);
    show.play_to(host, 0, 0.5)?;
    let pause = StoryButtons {
        pause: true,
        ..StoryButtons::default()
    };
    let at = show.player.time();
    show.frame(host, pause)?;
    for _ in 0..10 {
        show.frame(host, StoryButtons::default())?;
    }
    if !show.player.is_paused() || show.player.time() != at {
        return Err("story: a paused story moved");
    }
    show.frame(host, pause)?;
    show.lang.set_language(LangId::new("pt-BR"));
    show.current = LangId::new("pt-BR");
    show.frame(host, StoryButtons::default())?;
    if show.player.time() <= at {
        return Err("story: the language change stopped the story");
    }
    // Reduced motion: one camera for the whole panel.
    {
        let platform = host.parts().1;
        let Some(story) = show.story.get(platform) else {
            return Err("story: the blob is gone");
        };
        let screen = Vec2::new(320.0, 240.0);
        for i in 0..story.panels as usize {
            let panel = story.panel(i);
            let layer = story.layer(&panel, 0);
            let rest = layer_rect(screen, &layer, camera_at(story, &panel, 0.0, true));
            let late = camera_at(story, &panel, panel.seconds, true);
            if layer_rect(screen, &layer, late) != rest {
                return Err("story: the camera moved with reduced motion on");
            }
        }
    }
    let skip = StoryButtons {
        skip_held: true,
        ..StoryButtons::default()
    };
    let mut skipped = false;
    for _ in 0..90 {
        skipped |= show.frame(host, skip)?.0 == StoryEvent::Finished;
    }
    if !skipped || !show.player.was_skipped() {
        return Err("story: a held B did not skip");
    }
    // The consoles' gate: a PC or a browser shares its frame with others.
    if cfg!(any(target_os = "none", target_os = "horizon")) && max_us > FRAME_BUDGET_US {
        return Err("story: a frame over 33 ms behind the load");
    }
    let report = StoryReport {
        frames,
        hash,
        max_us,
        load_frames,
        behind_after,
        behind_frame,
    };
    log(host.parts().1, &report);
    if hash != STORY_HASH {
        return Err("story: the timeline differs from the recorded hash");
    }
    Ok(report)
}

/// The step's golden: the second panel, two seconds in, left on screen.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn golden(host: &mut dyn GroupHost) -> Result<(), &'static str> {
    let mut show = Show::new(host);
    show.player.start(None);
    show.play_to(host, 1, 2.0)?;
    // Several identical frames: the 3DS LCD is double-buffered.
    show.player.set_paused(false);
    let platform = host.parts().1;
    let env = StoryEnv::new(&show.lang, show.current, ACCESS);
    let Some(story) = show.story.get(platform) else {
        return Err("story: the blob is gone");
    };
    for _ in 0..3 {
        let (renderer, _) = host.parts();
        renderer.begin_frame(Color::BLACK);
        show.player.draw(renderer, story, &env);
        renderer.end_frame();
    }
    Ok(())
}

/// Free what [`golden`] left loaded, once the host has its picture.
pub fn release(platform: &mut dyn Platform) {
    for name in ["story_p1", "story_p2", "story_p3"] {
        platform.unload_group(GroupId::from_name(name));
    }
}

fn log(platform: &mut dyn Platform, r: &StoryReport) {
    let mut line = TextBuf::<192>::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STORY: frames={} load_frames={} behind_after={} behind_frame={} max_us={} hash={:016x}\n",
            r.frames, r.load_frames, r.behind_after, r.behind_frame, r.max_us, r.hash
        ),
    );
    platform.log(line.as_str());
}
