//! Playing a story: the timeline, the buttons, the sound and the picture.

use super::tsto::{Hold, Story, StoryLayer, StoryPanel};
use crate::access::{AccessSettings, CaptionMode};
use crate::audio::{Audio, Bus, MusicId, SoundId, SoundParams, VoiceId};
use crate::group::{GroupHolder, GroupId, LoadState};
use crate::i18n::LangId;
use crate::input::{Button, InputState, PointerButton};
use crate::math::{Color, Rect, Vec2};
use crate::platform::Platform;
use crate::render::{Renderer, Screen, SpriteParams, TextAlign, TextParams};
use crate::replay::StateHasher;
use crate::stereo::{LayerDepth, StereoSettings};
use crate::ui::{UiStrings, wrap};

/// How long B is held to skip.
pub const SKIP_SECONDS: f32 = 0.8;
/// How long a panel shows before A can end it.
pub const ADVANCE_GRACE: f32 = 0.3;
/// The fade that replaces a camera move with reduced motion on.
pub const REDUCED_FADE: f32 = 0.4;
/// The tallest a caption's box may be, as a part of its screen. `story
/// check` fails a text that wraps past it at 200 %.
pub const CAPTION_MAX_HEIGHT: f32 = 0.4;

/// The buttons a story reads, edges already taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct StoryButtons {
    /// A (or a click or tap) went down: the next panel.
    pub advance: bool,
    /// Start went down: pause or resume.
    pub pause: bool,
    /// B went down (with hold-to-toggle on: start or stop the skip).
    pub skip_pressed: bool,
    /// B is held.
    pub skip_held: bool,
}

impl StoryButtons {
    /// The pad's (and pointer's) buttons, against the previous frame's.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn from_pads(input: &InputState, prev: &InputState) -> StoryButtons {
        StoryButtons {
            advance: input.just_pressed(prev, Button::A)
                || input.pointer_pressed(prev, PointerButton::Primary),
            pause: input.just_pressed(prev, Button::Start),
            skip_pressed: input.just_pressed(prev, Button::B),
            skip_held: input.is_down(Button::B),
        }
    }
}

/// What a story is shown and heard with this frame.
#[derive(Clone, Copy)]
pub struct StoryEnv<'a> {
    /// The captions' texts (and fonts) in the current language.
    pub strings: &'a dyn UiStrings,
    /// The language voices are picked for.
    pub lang: LangId,
    /// The player's settings: captions, text size, reduced motion, contrast.
    pub access: AccessSettings,
}

impl<'a> StoryEnv<'a> {
    pub fn new(strings: &'a dyn UiStrings, lang: LangId, access: AccessSettings) -> StoryEnv<'a> {
        StoryEnv {
            strings,
            lang,
            access,
        }
    }
}

/// Where a story is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StoryState {
    /// Nothing was started.
    #[default]
    Idle,
    /// Waiting for the panel's asset group.
    Loading,
    Playing,
    /// Every panel is over; the group behind the story is still loading.
    Waiting,
    Done,
}

/// What an [`update`](StoryPlayer::update) saw happen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StoryEvent {
    #[default]
    None,
    /// This panel started (or is about to, behind its load).
    Panel(u8),
    /// The story ended (once). [`StoryPlayer::was_skipped`] says how.
    Finished,
}

/// The camera of a panel at one moment.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StoryCamera {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl StoryCamera {
    pub const REST: StoryCamera = StoryCamera {
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
    };
}

/// The camera of `panel` at `t` seconds: its keys, eased between; still (the
/// first key) with `reduce_motion`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn camera_at(
    story: &Story<'_>,
    panel: &StoryPanel<'_>,
    t: f32,
    reduce_motion: bool,
) -> StoryCamera {
    let n = panel.keys as usize;
    if n == 0 {
        return StoryCamera::REST;
    }
    let first = story.key(panel, 0);
    let mut a = first;
    if !reduce_motion && t > first.t {
        let mut i = 1;
        while i < n {
            let b = story.key(panel, i);
            if t < b.t {
                let mut u = (t - a.t) / (b.t - a.t);
                if !b.linear {
                    u = u * u * (3.0 - 2.0 * u);
                }
                return StoryCamera {
                    x: a.x + (b.x - a.x) * u,
                    y: a.y + (b.y - a.y) * u,
                    zoom: a.zoom + (b.zoom - a.zoom) * u,
                };
            }
            a = b;
            i += 1;
        }
    }
    StoryCamera {
        x: a.x,
        y: a.y,
        zoom: a.zoom,
    }
}

/// Where `layer` lands on a `screen` of that size under `camera`: the layer
/// covers the screen, and a farther one pans and zooms less.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn layer_rect(screen: Vec2, layer: &StoryLayer, camera: StoryCamera) -> Rect {
    let (iw, ih) = (layer.width as f32, layer.height as f32);
    let (sx, sy) = (screen.x / iw, screen.y / ih);
    let cover = if sx > sy { sx } else { sy };
    let parallax = 1.0 - 0.75 * layer.depth;
    let scale = cover * (1.0 + (camera.zoom - 1.0) * parallax);
    let (w, h) = (iw * scale, ih * scale);
    let cx = screen.x * 0.5 - camera.x * screen.x * parallax;
    let cy = screen.y * 0.5 - camera.y * screen.y * parallax;
    Rect::new(cx - w * 0.5, cy - h * 0.5, w, h)
}

/// The caption's measures on a `screen` of that size for a player's text
/// factor (1 ..= 2).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CaptionBox {
    /// Pixels per font pixel.
    pub px: f32,
    /// Padding inside the box, pixels.
    pub pad: f32,
    /// The width texts wrap at, pixels.
    pub max_width: f32,
}

/// The [`CaptionBox`] every target draws and `story check` measures with.
pub fn caption_box(screen: Vec2, text_factor: f32) -> CaptionBox {
    let lines = (screen.y / 240.0) as i32;
    let base = if lines < 1 { 1 } else { lines };
    let px = (base as f32 * text_factor + 0.5) as i32 as f32;
    let pad = 3.0 * base as f32;
    CaptionBox {
        px,
        pad,
        max_width: screen.x * 0.9 - 2.0 * pad,
    }
}

/// A caption's lines at most `max` pixels wide, cut as
/// [`StoryPlayer::draw`] cuts them; `width` measures a piece.
pub fn caption_lines(
    text: &str,
    max: f32,
    width: &dyn Fn(&str) -> f32,
    emit: &mut dyn FnMut(&str),
) {
    wrap(text, max, width, emit);
}

/// The height of one caption line: what an empty string measures, at least
/// seven font pixels.
pub fn caption_line_height(measured: f32, scale: f32) -> f32 {
    measured.max(7.0 * scale)
}

/// The state of one playing story. It holds no reference to the story: pass
/// the same one to every call.
#[derive(Clone, Copy, Debug, Default)]
pub struct StoryPlayer {
    state: StoryState,
    panel: u8,
    t: f32,
    skip: f32,
    skipping: bool,
    skipped: bool,
    paused: bool,
    /// Whether the sound is held where `paused` says.
    audio_paused: bool,
    /// The percent of the load the progress bar shows.
    progress: u8,
    wait: u32,
    waited: bool,
    /// The groups the story loaded itself (0 = none), the panel's and the
    /// next one's: one the game had asked for before is not its to free.
    held: [u32; 2],
    voice: Option<VoiceId>,
    voice_sound: u32,
    /// The panel's voice and music still to start: one that showed while
    /// paused starts them when it goes on.
    sound_due: bool,
    music: u32,
    /// Skipped before the panel's picture was in memory: nothing of it to
    /// draw while the group behind loads.
    blank: bool,
    /// The game is still preparing: the story does not end.
    hold: bool,
}

impl StoryPlayer {
    pub const fn new() -> StoryPlayer {
        StoryPlayer {
            state: StoryState::Idle,
            panel: 0,
            t: 0.0,
            skip: 0.0,
            skipping: false,
            skipped: false,
            paused: false,
            audio_paused: false,
            progress: 0,
            wait: 0,
            waited: false,
            held: [0; 2],
            voice: None,
            voice_sound: 0,
            sound_due: false,
            music: 0,
            blank: false,
            hold: false,
        }
    }

    /// Start from the first panel. With `wait`, the story also covers the
    /// load of that group: it ends when both are done, with a progress bar
    /// meanwhile. The group stays loaded.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn start(&mut self, wait: Option<GroupId>) {
        let held = self.held;
        let (voice, music) = (self.voice, self.music);
        let audio_paused = self.audio_paused;
        *self = StoryPlayer::new();
        // What a story already playing holds is freed by the next update.
        self.held = held;
        self.voice = voice;
        self.music = music;
        // The next update resumes what a paused story holds.
        self.audio_paused = audio_paused;
        self.state = StoryState::Loading;
        self.wait = wait.map_or(0, |g| g.0);
    }

    /// While `held`, the story does not end: for what a game prepares behind
    /// it besides the group of [`start`](Self::start), which clears the
    /// hold. Say it before each update:
    /// `set_hold(!renderer.precompile_status().is_done())` keeps the first
    /// frame of a level from building its pipelines. Held frames are waiting
    /// frames, left out of [`state_hash`](Self::state_hash), and their number
    /// is the machine's, as a load's is.
    pub fn set_hold(&mut self, held: bool) {
        self.hold = held;
    }

    /// Show `panel` from `t` seconds, for a tool or a game's chapter menu:
    /// its group is loaded at the next update.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn seek(&mut self, panel: u8, t: f32) {
        if self.state == StoryState::Idle {
            self.start(None);
        }
        self.panel = panel;
        self.t = if t > 0.0 { t } else { 0.0 };
        self.state = StoryState::Loading;
    }

    pub fn state(&self) -> StoryState {
        self.state
    }

    /// Whether the story has ended.
    pub fn is_done(&self) -> bool {
        self.state == StoryState::Done
    }

    /// Whether the panel's pictures are drawn: not while its group loads,
    /// nor after a skip that found them not there.
    pub fn shows_panel(&self) -> bool {
        self.state != StoryState::Loading && !self.blank
    }

    /// The panel on screen.
    pub fn panel(&self) -> u8 {
        self.panel
    }

    /// Seconds into the panel.
    pub fn time(&self) -> f32 {
        self.t
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Hold or resume the story; the sound follows at the next update.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn was_skipped(&self) -> bool {
        self.skipped
    }

    /// The percent of the group behind the story (or of the panel's) loaded.
    pub fn load_progress(&self) -> u8 {
        self.progress
    }

    /// How far the skip button is along, 0 ..= 1.
    pub fn skip_held(&self) -> f32 {
        (self.skip / SKIP_SECONDS).min(1.0)
    }

    /// Skip to the end now (a game's own menu), whatever the story's
    /// `skippable` says.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn skip(&mut self, audio: &mut dyn Audio) {
        if matches!(self.state, StoryState::Idle | StoryState::Done) {
            return;
        }
        self.skipped = true;
        // A skip from a pause menu goes on to the end.
        self.paused = false;
        self.stop_voice(audio);
        // A second hold of the button comes here again, from `Waiting`.
        if self.state != StoryState::Waiting {
            self.blank = self.state == StoryState::Loading;
        }
        self.state = StoryState::Waiting;
        self.skip = 0.0;
        self.skipping = false;
    }

    /// Drop the story: the sound stops and its groups are freed. The group it
    /// was waiting for stays.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn stop(&mut self, platform: &mut dyn Platform, audio: &mut dyn Audio) {
        self.paused = false;
        self.finish(platform, audio);
        self.state = StoryState::Idle;
    }

    /// One frame: buttons, loads, time and sound.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn update(
        &mut self,
        story: &Story<'_>,
        platform: &mut dyn Platform,
        audio: &mut dyn Audio,
        buttons: StoryButtons,
        env: &StoryEnv<'_>,
        dt: f32,
    ) -> StoryEvent {
        if matches!(self.state, StoryState::Idle | StoryState::Done) {
            return StoryEvent::None;
        }
        let dt = if dt > 0.0 && dt < 1.0 { dt } else { 0.0 };
        // A reload can shorten the story under the player.
        if self.panel >= story.panels {
            self.panel = story.panels - 1;
            self.t = 0.0;
        }
        if buttons.pause {
            self.paused = !self.paused;
        }
        // A panel still loading has no voice: this one is a story's that
        // `start` or `seek` left.
        if self.state == StoryState::Loading && self.voice.is_some() {
            self.stop_voice(audio);
        }
        if self.paused && !self.audio_paused {
            self.pause_audio(audio);
        } else if !self.paused && self.audio_paused {
            self.resume_audio(audio);
        }
        if story.skippable && self.hold_skip(buttons, env.access, dt) {
            self.skip(audio);
        }
        let behind = self.poll_wait(platform);
        let mut event = StoryEvent::None;
        // A reload can give the panel on screen another group.
        if self.state == StoryState::Playing && !self.poll_panel(story, platform) {
            self.state = StoryState::Loading;
            self.stop_voice(audio);
        }
        if self.state == StoryState::Playing && !self.paused {
            let panel = story.panel(self.panel as usize);
            self.follow_language(story, &panel, audio, env.lang);
            self.t += dt;
            let over = (buttons.advance && self.t >= ADVANCE_GRACE)
                || (panel.hold != Hold::Input && self.t >= panel.seconds);
            if over {
                self.stop_voice(audio);
                if self.panel + 1 < story.panels {
                    self.panel += 1;
                    self.t = 0.0;
                    self.state = StoryState::Loading;
                    event = StoryEvent::Panel(self.panel);
                } else {
                    self.state = StoryState::Waiting;
                }
            }
        }
        // Loads go on while paused (a `seek` from a pause shows its panel).
        if self.state == StoryState::Loading && self.poll_panel(story, platform) {
            self.state = StoryState::Playing;
            self.sound_due = true;
            self.blank = false;
            if event == StoryEvent::None && self.t == 0.0 {
                event = StoryEvent::Panel(self.panel);
            }
        }
        if self.sound_due && self.state == StoryState::Playing && !self.paused {
            self.sound_due = false;
            let panel = story.panel(self.panel as usize);
            self.start_sound(story, &panel, audio, env.lang);
        }
        // No panel is to come: what is still on its way stops, so the group
        // behind is the one read.
        if self.state == StoryState::Waiting {
            self.drop_unread(platform);
        }
        if self.state == StoryState::Waiting && !self.paused && behind && !self.hold {
            self.finish(platform, audio);
            self.state = StoryState::Done;
            event = StoryEvent::Finished;
        }
        event
    }

    /// The state a recording can check: where the timeline is. Loading and
    /// waiting frames are the machine's and are left out.
    pub fn state_hash(&self, h: &mut StateHasher) {
        let phase = match self.state {
            StoryState::Idle => 0,
            StoryState::Loading | StoryState::Playing => 1,
            StoryState::Waiting | StoryState::Done => 2,
        };
        h.u8(phase)
            .u8(self.panel)
            .f32(self.t)
            .f32(self.skip)
            .bool(self.paused)
            .bool(self.skipped);
    }

    /// Draw the story over the whole frame. Nothing while idle or done.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn draw(&self, renderer: &mut dyn Renderer, story: &Story<'_>, env: &StoryEnv<'_>) {
        if matches!(self.state, StoryState::Idle | StoryState::Done) {
            return;
        }
        // Layers float at their own depth on a stereo screen; this comes
        // before the first draw.
        if renderer.caps().stereo {
            renderer.set_stereo(Some(&StereoSettings::new(0.06, 4.0)));
        }
        let Some(size) = renderer.screen_size(Screen::Top) else {
            return;
        };
        let panel = story.panel(self.panel as usize);
        let full = Rect::new(0.0, 0.0, size.x, size.y);
        renderer.fill_rect(full, Color::BLACK);
        // The panel's own layers, once they are in memory. While the next
        // group loads, the screen stays black (the fade in follows).
        if self.shows_panel() {
            let camera = camera_at(story, &panel, self.t, env.access.reduce_motion);
            for j in 0..panel.layers as usize {
                let layer = story.layer(&panel, j);
                let r = layer_rect(size, &layer, camera);
                renderer.set_layer_depth(LayerDepth(layer.stereo));
                let scale = r.size.x / layer.width as f32;
                // A console whose texture memory (16-bit texels) holds less
                // than a layer, or whose textures are narrower, draws it in
                // tiles that fit, one load each.
                let (w, h) = (layer.width.max(1) as u32, layer.height as u32);
                let caps = renderer.caps();
                let most = (caps.max_texture_dim as u32).max(1);
                let across = w.min(most);
                let down = (caps.texture_memory_bytes / 2 / across).clamp(1, most);
                let mut top = 0;
                while top < h {
                    let n = (h - top).min(down);
                    let mut left = 0;
                    while left < w {
                        let m = (w - left).min(across);
                        let whole = across == w && down >= h;
                        renderer.draw_sprite(
                            layer.sprite,
                            Vec2::new(r.pos.x + left as f32 * scale, r.pos.y + top as f32 * scale),
                            &SpriteParams {
                                scale: Vec2::new(scale, scale),
                                filter: crate::render::TexFilter::Bilinear,
                                region: (!whole).then(|| {
                                    Rect::new(left as f32, top as f32, m as f32, n as f32)
                                }),
                                ..SpriteParams::DEFAULT
                            },
                        );
                        left += m;
                    }
                    top += n;
                }
            }
            renderer.set_layer_depth(LayerDepth::SCREEN);
            let fade = self.enter_fade(story, &panel, env.access.reduce_motion);
            if self.t < fade {
                let alpha = (255.0 * (1.0 - self.t / fade)) as u8;
                renderer.fill_rect(full, Color::rgba(0, 0, 0, alpha));
            }
        }
        let unit = caption_box(size, 1.0).px;
        let safe = renderer.safe_area(Screen::Top);
        if self.paused {
            renderer.fill_rect(full, Color::rgba(0, 0, 0, 120));
            let bar = Vec2::new(6.0 * unit, 24.0 * unit);
            let y = (size.y - bar.y) * 0.5;
            for x in [size.x * 0.5 - 2.0 * bar.x, size.x * 0.5 + bar.x] {
                renderer.fill_rect(Rect::new(x, y, bar.x, bar.y), Color::WHITE);
            }
        }
        if self.skip > 0.0 {
            let w = 48.0 * unit;
            let x = size.x - safe.right as f32 - w - 4.0 * unit;
            let y = safe.top as f32 + 4.0 * unit;
            renderer.fill_rect(Rect::new(x, y, w, 4.0 * unit), Color::rgba(0, 0, 0, 180));
            renderer.fill_rect(
                Rect::new(x, y, w * self.skip_held(), 4.0 * unit),
                Color::WHITE,
            );
        }
        let loading = self.state == StoryState::Loading;
        let behind = self.wait != 0 && !self.waited;
        if loading || behind {
            let w = size.x * 0.5;
            let x = (size.x - w) * 0.5;
            let y = size.y - safe.bottom as f32 - 3.0 * unit;
            renderer.fill_rect(
                Rect::new(x, y, w, 2.0 * unit),
                Color::rgba(255, 255, 255, 60),
            );
            renderer.fill_rect(
                Rect::new(x, y, w * self.progress as f32 * 0.01, 2.0 * unit),
                Color::WHITE,
            );
        }
        let waits = self.state == StoryState::Playing
            && panel.hold == Hold::Input
            && self.t >= ADVANCE_GRACE;
        // On two screens the caption goes below and everything for the top
        // screen comes first; on one, the arrow goes over the caption's box.
        let two = renderer.screen_size(Screen::Bottom).is_some();
        if self.state == StoryState::Playing && !two {
            self.draw_caption(renderer, story, &panel, env);
        }
        if waits {
            // A small arrow: the panel waits for A.
            let x = size.x - safe.right as f32 - 10.0 * unit;
            let y = size.y - safe.bottom as f32 - 12.0 * unit;
            for k in 0..3 {
                let k = k as f32;
                renderer.fill_rect(
                    Rect::new(
                        x + 2.0 * k * unit,
                        y + k * unit,
                        2.0 * unit,
                        (6.0 - 2.0 * k) * unit,
                    ),
                    Color::WHITE,
                );
            }
        }
        if self.state == StoryState::Playing && two {
            self.draw_caption(renderer, story, &panel, env);
        }
    }

    /// Whether the panel's caption shows: one whose voice speaks `lang` is a
    /// subtitle and follows the player's caption setting; a silent one, and
    /// one whose voice speaks another language, always shows.
    pub fn shows_caption(
        story: &Story<'_>,
        panel: &StoryPanel<'_>,
        lang: LangId,
        access: &AccessSettings,
    ) -> bool {
        !panel.text.is_empty()
            && (access.captions != CaptionMode::Off || !story.speaks(panel, lang))
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn draw_caption(
        &self,
        renderer: &mut dyn Renderer,
        story: &Story<'_>,
        panel: &StoryPanel<'_>,
        env: &StoryEnv<'_>,
    ) {
        if !Self::shows_caption(story, panel, env.lang, &env.access) {
            return;
        }
        // The 3DS reads it on the lower screen, where there is one.
        let bottom = renderer.on_screen(Screen::Bottom);
        let screen = if bottom { Screen::Bottom } else { Screen::Top };
        let Some(size) = renderer.screen_size(screen) else {
            return;
        };
        if bottom {
            renderer.fill_rect(Rect::new(0.0, 0.0, size.x, size.y), Color::BLACK);
        }
        let b = caption_box(size, env.access.text_factor());
        let (font, scale) = env.strings.sized(story.font, b.px);
        let text = env.strings.get(panel.text).unwrap_or(panel.text);
        // `wrap` measures through a borrow of the renderer, so the lines are
        // gathered first and drawn after.
        let mut cuts = [(0usize, 0usize); MAX_CAPTION_LINES];
        let mut n = 0;
        let width = |s: &str| renderer.measure_text(font, s, scale).x;
        caption_lines(text, b.max_width, &width, &mut |line| {
            if n < MAX_CAPTION_LINES {
                let start = line.as_ptr() as usize - text.as_ptr() as usize;
                cuts[n] = (start, line.len());
                n += 1;
            }
        });
        let line_h = caption_line_height(renderer.measure_text(font, "", scale).y, scale);
        let h = n as f32 * line_h + 2.0 * b.pad;
        let safe = renderer.safe_area(screen);
        let top = if bottom {
            (size.y - h) * 0.5
        } else {
            size.y - safe.bottom as f32 - h - 5.0 * caption_box(size, 1.0).px
        };
        if !bottom {
            let w = b.max_width + 2.0 * b.pad;
            let background = if env.access.high_contrast {
                Color::BLACK
            } else {
                Color::rgba(0, 0, 0, 190)
            };
            renderer.fill_rect(Rect::new((size.x - w) * 0.5, top, w, h), background);
        }
        let params = TextParams {
            scale,
            tint: Color::WHITE,
            align: TextAlign::Center,
        };
        for (i, &(start, len)) in cuts[..n].iter().enumerate() {
            let Some(line) = text.get(start..start + len) else {
                continue;
            };
            let y = top + b.pad + i as f32 * line_h;
            renderer.draw_text(font, Vec2::new(size.x * 0.5, y), line, &params);
        }
    }

    fn enter_fade(&self, story: &Story<'_>, panel: &StoryPanel<'_>, reduce_motion: bool) -> f32 {
        let fade = if panel.fade_in { panel.fade } else { 0.0 };
        if reduce_motion && moves(story, panel) {
            fade.max(REDUCED_FADE)
        } else {
            fade
        }
    }

    /// The skip button's progress; `true` once it was held long enough.
    fn hold_skip(&mut self, buttons: StoryButtons, access: AccessSettings, dt: f32) -> bool {
        if access.hold_to_toggle {
            if buttons.skip_pressed {
                self.skipping = !self.skipping;
            }
        } else {
            self.skipping = buttons.skip_held;
        }
        if !self.skipping {
            self.skip = 0.0;
            return false;
        }
        self.skip += dt;
        self.skip >= SKIP_SECONDS
    }

    /// Load the group behind the story; `true` when there is nothing left to
    /// wait for.
    fn poll_wait(&mut self, platform: &mut dyn Platform) -> bool {
        if self.wait == 0 || self.waited {
            return true;
        }
        match platform.load_group(GroupId(self.wait)) {
            LoadState::Loading { progress } => self.progress = progress,
            // A failed group cannot be waited for: the game reads its state.
            LoadState::Ready | LoadState::Failed => {
                self.progress = 100;
                self.waited = true;
            }
            LoadState::Unloaded => {}
        }
        self.waited
    }

    /// Load this panel's group and the next one's, free the others; `true`
    /// when this panel's can be drawn. Both are asked ahead of other loads:
    /// the story is what is on screen.
    fn poll_panel(&mut self, story: &Story<'_>, platform: &mut dyn Platform) -> bool {
        let group = |i: usize| {
            if i < story.panels as usize {
                story.panel(i).group.map_or(0, |g| g.0)
            } else {
                0
            }
        };
        let here = self.panel as usize;
        let want = [group(here), group(here + 1)];
        self.release(platform, want);
        let mut ready = true;
        for (i, &g) in want.iter().enumerate() {
            if g == 0 {
                continue;
            }
            let state = platform.load_group_for(GroupId(g), GroupHolder::Story);
            if i == 0 {
                match state {
                    LoadState::Loading { progress } => {
                        if self.wait == 0 || self.waited {
                            self.progress = progress;
                        }
                        ready = false;
                    }
                    LoadState::Unloaded => ready = false,
                    LoadState::Ready | LoadState::Failed => {}
                }
            }
        }
        self.held = want;
        ready
    }

    /// Let go of what the story no longer wants. A group the game or a cell
    /// holds too stays loaded.
    fn release(&mut self, platform: &mut dyn Platform, want: [u32; 2]) {
        for held in &mut self.held {
            if *held != 0 && *held != want[0] && *held != want[1] {
                platform.unload_group_for(GroupId(*held), GroupHolder::Story);
                *held = 0;
            }
        }
    }

    /// Let go of what the story asked for and does not have yet (a skip).
    /// What is in memory stays, and on screen, until the story ends.
    fn drop_unread(&mut self, platform: &mut dyn Platform) {
        for held in &mut self.held {
            let group = GroupId(*held);
            if *held != 0 && matches!(platform.group_state(group), LoadState::Loading { .. }) {
                platform.unload_group_for(group, GroupHolder::Story);
                *held = 0;
            }
        }
    }

    fn finish(&mut self, platform: &mut dyn Platform, audio: &mut dyn Audio) {
        self.stop_voice(audio);
        // A paused story's bus and music are let go before they stop.
        self.resume_audio(audio);
        if self.music != 0 {
            audio.stop_music();
            self.music = 0;
        }
        self.release(platform, [0, 0]);
    }

    fn start_sound(
        &mut self,
        story: &Story<'_>,
        panel: &StoryPanel<'_>,
        audio: &mut dyn Audio,
        lang: LangId,
    ) {
        if story.music.0 != 0 && self.music != story.music.0 {
            audio.play_music(story.music, true);
            self.music = story.music.0;
        }
        self.start_voice(story.voice(panel, lang), audio);
    }

    fn start_voice(&mut self, sound: SoundId, audio: &mut dyn Audio) {
        self.stop_voice(audio);
        self.voice_sound = sound.0;
        if sound.0 != 0 {
            let params = SoundParams::DEFAULT.on(Bus::Voice);
            self.voice = audio.play_voice(sound, &params, false);
        }
    }

    fn stop_voice(&mut self, audio: &mut dyn Audio) {
        if let Some(v) = self.voice.take() {
            audio.stop_voice(v);
        }
        self.voice_sound = 0;
    }

    /// A language switch in the middle of a panel restarts its voice in the
    /// new one, from where the panel is where the backend can.
    fn follow_language(
        &mut self,
        story: &Story<'_>,
        panel: &StoryPanel<'_>,
        audio: &mut dyn Audio,
        lang: LangId,
    ) {
        let sound = story.voice(panel, lang);
        if sound.0 == self.voice_sound || self.voice_sound == 0 {
            return;
        }
        self.start_voice(sound, audio);
        if let Some(v) = self.voice {
            audio.set_voice_position(v, self.t as f64);
        }
    }

    /// Hold the sound. A backend that cannot pause a bus or the music stops
    /// them; they start over on resume.
    fn pause_audio(&mut self, audio: &mut dyn Audio) {
        self.audio_paused = true;
        let features = audio.audio_features();
        if features.bus_pause {
            audio.pause_bus(Bus::Voice);
        } else if let Some(v) = self.voice.take() {
            audio.stop_voice(v);
        }
        if self.music != 0 {
            if features.music_pause {
                audio.pause_music();
            } else {
                audio.stop_music();
            }
        }
    }

    fn resume_audio(&mut self, audio: &mut dyn Audio) {
        if !self.audio_paused {
            return;
        }
        self.audio_paused = false;
        let features = audio.audio_features();
        if features.bus_pause {
            audio.resume_bus(Bus::Voice);
        } else if self.voice_sound != 0 {
            let sound = SoundId(self.voice_sound);
            self.start_voice(sound, audio);
        }
        if self.music != 0 {
            if features.music_pause {
                audio.resume_music();
            } else {
                audio.play_music(MusicId(self.music), true);
            }
        }
    }
}

/// Caption lines a panel draws (more do not fit [`CAPTION_MAX_HEIGHT`] on
/// any target).
const MAX_CAPTION_LINES: usize = 12;

/// Whether the camera moves at all over the panel.
fn moves(story: &Story<'_>, panel: &StoryPanel<'_>) -> bool {
    let n = panel.keys as usize;
    let mut i = 1;
    while i < n {
        let (a, b) = (story.key(panel, 0), story.key(panel, i));
        if a.x != b.x || a.y != b.y || a.zoom != b.zoom {
            return true;
        }
        i += 1;
    }
    false
}
