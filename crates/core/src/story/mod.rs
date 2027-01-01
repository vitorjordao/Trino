//! Illustrated story scenes (issue #380, ADR 0136): painted panels with
//! camera moves, captions, voice and music, as data.
//!
//! A story is `stories/<name>.story.ron`, baked by every platform's asset
//! bake into the `stories/<name>` blob (`TSTO`, [`tsto`]). [`Story`] reads it
//! in place and [`StoryPlayer`] plays it: a panel is a few sprite layers at
//! different depths, a camera that pans and zooms over them, a caption and,
//! if it has one, a voice.
//!
//! ```ignore
//! // update_with (the platform is here): `intro` is a StoryBlob::new("intro").
//! if let Some(story) = self.intro.get(platform) {
//!     let env = StoryEnv::new(&strings, lang, platform.access());
//!     let buttons = StoryButtons::from_pads(input, &self.prev);
//!     if self.player.update(story, platform, audio, buttons, &env, dt) == StoryEvent::Finished {
//!         self.start_level();
//!     }
//! }
//! // render: the story covers the whole frame.
//! self.player.draw(renderer, story, &env);
//! ```
//!
//! **Time.** The player advances by `dt` alone, so a recording replays it and
//! every target runs the same timeline: a voiced panel lasts the length of
//! its voice as baked (the longest of its languages) and the audio clock is
//! never read. The one thing that depends on the machine is a load: a panel
//! waits for its group, and a story started behind a load
//! ([`StoryPlayer::start`]) ends when its panels and the group are both
//! done. Waiting freezes the panel clock, so the hashed state
//! ([`StoryPlayer::state_hash`]) does not count those frames.
//!
//! **Limit.** A recording holds buttons by frame and no loads: how many frames
//! a group takes differs by machine, so a button pressed during a load (a
//! skip) can land elsewhere on a slower one and the replay diverges.
//!
//! **Drawing.** Sprites, rectangles and text only: every backend has them.
//!
//! **Buttons.** A advances a panel, Start pauses, holding B skips the story
//! (when it is skippable). With the player's hold-to-toggle on, one press of
//! B starts the skip and another stops it.

mod player;
pub mod tsto;

pub use player::{
    ADVANCE_GRACE, CAPTION_MAX_HEIGHT, CaptionBox, REDUCED_FADE, SKIP_SECONDS, StoryButtons,
    StoryCamera, StoryEnv, StoryEvent, StoryPlayer, StoryState, camera_at, caption_box,
    caption_line_height, caption_lines, layer_rect,
};
pub use tsto::{
    Hold, MAX_KEYS, MAX_LAYERS, MAX_PANELS, MAX_VOICES, Story, StoryError, StoryKey, StoryLayer,
    StoryPanel, TSTO_MAGIC, TSTO_VERSION,
};

use crate::platform::{BlobId, Platform};

/// The longest name a story has, in bytes: what [`StoryBlob::new`] takes.
pub const MAX_NAME: usize = 56;

/// A story baked into a blob (`stories/<name>`), parsed once and again when
/// the platform hands out new bytes (the PC's live reload).
pub struct StoryBlob {
    id: BlobId,
    bytes: Option<&'static [u8]>,
    story: Option<Story<'static>>,
    /// Why the last bytes did not parse.
    pub error: Option<StoryError>,
}

impl StoryBlob {
    /// A blob by id (`BlobId::from_path("stories/intro")`).
    pub const fn from_id(id: BlobId) -> StoryBlob {
        StoryBlob {
            id,
            bytes: None,
            story: None,
            error: None,
        }
    }

    /// The blob of `stories/<name>`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn new(name: &str) -> StoryBlob {
        let mut path = crate::text::TextBuf::<{ "stories/".len() + MAX_NAME }>::new();
        let _ = core::fmt::Write::write_fmt(&mut path, format_args!("stories/{name}"));
        StoryBlob::from_id(BlobId::from_path(path.as_str()))
    }

    /// The story, re-parsed when the blob changed; `None` while it is missing
    /// or broken ([`error`](Self::error)).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn get(&mut self, platform: &dyn Platform) -> Option<&Story<'static>> {
        let bytes = platform.blob(self.id);
        if bytes.map(<[u8]>::as_ptr) != self.bytes.map(<[u8]>::as_ptr) {
            self.bytes = bytes;
            self.story = None;
            self.error = None;
            if let Some(b) = bytes {
                match Story::parse(b) {
                    Ok(s) => self.story = Some(s),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        self.story.as_ref()
    }

    /// The story as last fetched.
    pub fn story(&self) -> Option<&Story<'static>> {
        self.story.as_ref()
    }
}
