//! `TRINO_STORY=<name>` (issue #380): the project's `stories/<name>` played
//! in a window, with its languages and the player's accessibility settings
//! (`TRINO_LANG`, `TRINO_ACCESS`). A or a click advances, Start pauses, B
//! held skips; the app quits when the story ends.

use trino_core::i18n::Localizer;
use trino_core::story::{StoryBlob, StoryButtons, StoryEnv, StoryEvent, StoryPlayer};
use trino_core::{AccessSettings, Audio, Color, Game, InputState, Platform, Renderer, StateHasher};

pub struct StoryGame {
    story: StoryBlob,
    name: String,
    player: StoryPlayer,
    lang: Box<Localizer<'static, 16>>,
    access: AccessSettings,
    prev: InputState,
    started: bool,
    missing: bool,
}

impl StoryGame {
    pub fn new(name: &str) -> StoryGame {
        StoryGame {
            story: StoryBlob::new(name),
            name: name.to_string(),
            player: StoryPlayer::new(),
            lang: Box::new(Localizer::new()),
            access: AccessSettings::default(),
            prev: InputState::default(),
            started: false,
            missing: false,
        }
    }
}

impl Game for StoryGame {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        if !self.started {
            self.started = true;
            self.lang.load(platform);
            self.lang.pick(None, platform.system_language());
            self.player.start(None);
        }
        self.access = platform.access();
        let buttons = StoryButtons::from_pads(input, &self.prev);
        self.prev = *input;
        let Some(story) = self.story.get(platform) else {
            if !self.missing {
                self.missing = true;
                let why = self
                    .story
                    .error
                    .map_or_else(|| "not baked".to_string(), |e| format!("{e:?}"));
                platform.log(&format!("TRINO_STORY: stories/{}: {why}", self.name));
                platform.request_quit();
            }
            return;
        };
        let env = StoryEnv::new(&*self.lang, self.lang.language(), self.access);
        match self
            .player
            .update(story, platform, audio, buttons, &env, dt)
        {
            StoryEvent::Panel(n) => platform.log(&format!("TRINO_STORY: panel {}", n + 1)),
            StoryEvent::Finished => {
                platform.log(if self.player.was_skipped() {
                    "TRINO_STORY: skipped"
                } else {
                    "TRINO_STORY: finished"
                });
                platform.request_quit();
            }
            StoryEvent::None => {}
        }
    }

    fn render(&mut self, renderer: &mut dyn Renderer) {
        renderer.begin_frame(Color::BLACK);
        if let Some(story) = self.story.story() {
            let env = StoryEnv::new(&*self.lang, self.lang.language(), self.access);
            self.player.draw(renderer, story, &env);
        }
        renderer.end_frame();
    }

    fn state_hash(&self) -> Option<u64> {
        let mut h = StateHasher::new();
        self.player.state_hash(&mut h);
        Some(h.value())
    }
}
