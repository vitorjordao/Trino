//! What the Story tab shows (issue #380): the project's
//! `stories/*.story.ron`, baked for one platform and drawn by the engine's
//! own [`StoryPlayer`] at the panel and second the time bar holds. The tab
//! reads the files; they are written by hand or by an agent and reload live.
//! The bake and `story check` run on threads ([`Later`]).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use trino_asset_pipeline::story::{self as pipeline, Checked, Picture};
use trino_asset_pipeline::{Manifest, Platform as Target};
use trino_core::story::{Story, StoryButtons, StoryEnv, StoryPlayer};
use trino_core::{
    AccessSettings, Audio, CaptionMode, Color, FontId, LangId, MusicId, Platform, Renderer,
    SoundId, SpriteId,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::i18n::Langs;
use trino_scene::story::{StoryDef, story_files};

use crate::kept::Content;
use crate::later::Later;

/// The targets the tab previews.
pub const PLATFORMS: [(&str, Target, SimProfile); 4] = [
    ("PC", Target::Pc, SimProfile::Native),
    ("N64", Target::N64, SimProfile::N64),
    ("3DS", Target::N3ds, SimProfile::N3ds),
    ("Web", Target::Web, SimProfile::Web),
];

/// A window's size for the PC and Web previews.
const WINDOW: (u32, u32) = (640, 360);

/// A story baked for the chosen platform.
pub struct Loaded {
    key: Content,
    pub def: StoryDef,
    pub bytes: Vec<u8>,
    pub langs: Langs,
    pictures: Vec<Picture>,
}

/// The picture on screen, and what it was drawn from.
pub struct Preview {
    render_state: RenderState,
    renderer: Box<PcRenderer>,
    profile: SimProfile,
    textures: [egui::TextureId; 2],
    /// The 3DS touch screen.
    pub bottom: Option<egui::TextureHandle>,
    pub size: (u32, u32),
    uploaded: Option<Content>,
    drawn: Option<Drawn>,
}

#[derive(PartialEq)]
struct Drawn {
    loaded: Content,
    lang: String,
    panel: usize,
    t: u32,
    captions: bool,
    reduce_motion: bool,
}

impl Preview {
    fn new(render_state: RenderState, profile: SimProfile) -> Preview {
        let device = wgpu::Device::clone(&render_state.device);
        let queue = wgpu::Queue::clone(&render_state.queue);
        let mut renderer = Box::new(PcRenderer::with_device(device, queue, profile));
        if matches!(profile, SimProfile::Native | SimProfile::Web) {
            renderer.set_internal_size(WINDOW.0, WINDOW.1);
        }
        let textures = crate::ui_screens::register(&render_state, &renderer);
        let size = renderer.internal_size();
        Preview {
            render_state,
            renderer,
            profile,
            textures,
            bottom: None,
            size,
            uploaded: None,
            drawn: None,
        }
    }

    pub fn texture(&self, smooth: bool) -> egui::TextureId {
        self.textures[usize::from(smooth)]
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        let mut r = self.render_state.renderer.write();
        for t in &self.textures {
            r.free_texture(t);
        }
    }
}

/// A platform with no devices: no asset groups, so every panel is ready.
struct NoDevices;

impl Platform for NoDevices {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, _: &str) {}
}

impl Audio for NoDevices {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// `file` baked for `PLATFORMS[platform]`, with what its preview uploads.
fn bake(root: &Path, file: &Path, key: Content, platform: usize) -> Result<Loaded, String> {
    let def = StoryDef::load(file)?;
    let manifest = Manifest::load(&root.join("assets").join("manifest.toml"))?;
    let target = PLATFORMS[platform].1;
    let (_, bytes) = pipeline::bake_one(root, &manifest, target, file)?;
    Story::parse(&bytes).map_err(|e| format!("the baked story: {e:?}"))?;
    let langs = trino_asset_pipeline::ui::langs(root)?;
    let langs = trino_asset_pipeline::i18n::with_remaps(langs, &manifest, target);
    let pictures = pipeline::pictures(root, &manifest, &def, target)?;
    Ok(Loaded {
        key,
        def,
        bytes,
        langs,
        pictures,
    })
}

pub struct StoryView {
    pub files: Vec<PathBuf>,
    pub file: usize,
    /// An index into [`PLATFORMS`].
    pub platform: usize,
    pub lang: String,
    pub panel: usize,
    /// Seconds into the panel.
    pub t: f32,
    pub playing: bool,
    pub captions: bool,
    pub reduce_motion: bool,
    /// Counts the changes on disk.
    rev: u64,
    pub loaded: Option<Loaded>,
    /// Why the story does not bake ([`StoryView::error`]), and which story
    /// and platform that was.
    failed: Option<(u64, String)>,
    /// What the bake in `loaded` or `error` was of.
    baked_for: Option<Content>,
    baking: Later<Result<Loaded, String>>,
    pub preview: Option<Preview>,
    checking: Later<Checked>,
    checked_for: Option<Content>,
    /// What `story check` says about the open story.
    pub checked: Option<Checked>,
}

impl StoryView {
    pub fn load(root: &Path) -> StoryView {
        StoryView {
            files: story_files(root),
            file: 0,
            platform: 0,
            lang: String::new(),
            panel: 0,
            t: 1.0,
            playing: false,
            captions: true,
            reduce_motion: false,
            rev: 0,
            loaded: None,
            failed: None,
            baked_for: None,
            baking: Later::default(),
            preview: None,
            checking: Later::default(),
            checked_for: None,
            checked: None,
        }
    }

    /// A story, string table, manifest or picture changed on disk.
    pub fn files_changed(&mut self, root: &Path) {
        let open = self.files.get(self.file).cloned();
        self.files = story_files(root);
        let found = open.and_then(|o| self.files.iter().position(|f| *f == o));
        if found.is_none() {
            // The open story is gone: its picture and check go with it.
            self.loaded = None;
            self.checked = None;
            self.failed = None;
        }
        self.file = found.unwrap_or(0);
        self.rev += 1;
    }

    /// The seconds the time bar spans for the open panel.
    pub fn panel_seconds(&self) -> f32 {
        self.story().map_or(0.0, |s| {
            trino_asset_pipeline::story::preview_seconds(&s.panel(self.panel)).max(0.1)
        })
    }

    /// The open story by its file, not its place in the list, which another
    /// story's arrival or removal moves.
    fn open_story(&self) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        self.files.get(self.file).hash(&mut h);
        h.finish()
    }

    /// The open story on the platform chosen.
    fn shown(&self) -> u64 {
        self.open_story() << 8 | self.platform as u64
    }

    /// What `loaded` holds, if it is the story and platform chosen.
    fn chosen(&self) -> Option<&Loaded> {
        let shown = self.shown();
        self.loaded.as_ref().filter(|l| l.key.1 == shown)
    }

    /// Why the story and platform chosen do not bake.
    pub fn error(&self) -> Option<&str> {
        let shown = self.shown();
        let failed = self.failed.as_ref().filter(|(of, _)| *of == shown);
        failed.map(|(_, e)| e.as_str())
    }

    /// Whether the preview's picture is of the story and platform chosen.
    pub fn pictured(&self) -> bool {
        self.chosen().is_some()
    }

    /// The check of the open story: after a switch, not the one before.
    pub fn report(&self) -> Option<&Checked> {
        let open = self.checked_for.is_some_and(|k| k.1 == self.open_story());
        self.checked.as_ref().filter(|_| open)
    }

    pub fn story(&self) -> Option<Story<'_>> {
        let l = self.chosen()?;
        let s = Story::parse(&l.bytes).ok()?;
        (self.panel < s.panels as usize).then_some(s)
    }

    /// Advance a playing time bar by `dt`.
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        let panels = self.story().map_or(0, |s| s.panels as usize);
        self.t += dt;
        if self.t >= self.panel_seconds() {
            if self.panel + 1 < panels {
                self.panel += 1;
                self.t = 0.0;
            } else {
                self.t = self.panel_seconds();
                self.playing = false;
            }
        }
    }

    /// The open story's file and the project's folder, absolute: the
    /// threads must not depend on the working directory.
    fn paths(&self, root: &Path) -> Option<(PathBuf, PathBuf)> {
        let file = std::path::absolute(self.files.get(self.file)?).ok()?;
        // A project opened from its own folder has an empty root, which
        // `absolute` refuses.
        let root = if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            root
        };
        Some((std::path::absolute(root).ok()?, file))
    }

    /// The newest `story check` of the open story, made off the UI's thread:
    /// it measures textures.
    fn check(&mut self, ctx: &egui::Context, root: &Path, generation: u64) {
        let key = (self.rev, self.open_story(), generation);
        let Some((root, file)) = self.paths(root) else {
            return;
        };
        let made = self.checking.frame(ctx, key, self.checked_for, || {
            move || match Manifest::load(&root.join("assets").join("manifest.toml")) {
                Ok(m) => pipeline::check(
                    &root,
                    &m,
                    &file,
                    &PLATFORMS.map(|(_, platform, _)| platform),
                ),
                Err(e) => Checked {
                    issues: vec![pipeline::Issue {
                        warning: false,
                        message: e,
                    }],
                    ..Checked::default()
                },
            }
        });
        if let Some((of, checked)) = made {
            self.checked_for = Some(of);
            self.checked = Some(checked);
        }
    }

    /// Whether `checked` is behind what is on disk.
    pub fn checking(&self, generation: u64) -> bool {
        !self.files.is_empty()
            && self.checked_for != Some((self.rev, self.open_story(), generation))
    }

    /// Bake and draw what the tab shows now.
    pub fn refresh(&mut self, ctx: &egui::Context, rs: &RenderState, root: &Path, generation: u64) {
        self.check(ctx, root, generation);
        let platform = self.platform;
        let key = (self.rev, self.shown(), generation);
        let Some((abs_root, file)) = self.paths(root) else {
            return;
        };
        let made = self.baking.frame(ctx, key, self.baked_for, || {
            move || bake(&abs_root, &file, key, platform)
        });
        if let Some((of, made)) = made {
            self.baked_for = Some(of);
            match made {
                Ok(l) => {
                    let panels = l.def.panels.len();
                    self.panel = self.panel.min(panels.saturating_sub(1));
                    if !l.langs.tables.contains_key(&self.lang) {
                        self.lang = l.langs.default_lang().unwrap_or_default().to_string();
                    }
                    self.loaded = Some(l);
                    self.failed = None;
                }
                Err(e) => {
                    self.loaded = None;
                    self.failed = Some((of.1, e));
                }
            }
        }
        let shown = self.shown();
        let Some(l) = self.loaded.as_ref().filter(|l| l.key.1 == shown) else {
            return;
        };
        let profile = PLATFORMS[self.platform].2;
        if self.preview.as_ref().is_none_or(|p| p.profile != profile) {
            self.preview = None;
            self.preview = Some(Preview::new(rs.clone(), profile));
        }
        let Some(p) = &mut self.preview else {
            return;
        };
        let drawn = Drawn {
            loaded: l.key,
            lang: self.lang.clone(),
            panel: self.panel,
            t: self.t.to_bits(),
            captions: self.captions,
            reduce_motion: self.reduce_motion,
        };
        if p.drawn.as_ref() == Some(&drawn) {
            return;
        }
        let r = &mut *p.renderer;
        if p.uploaded != Some(l.key) {
            for picture in &l.pictures {
                let id = trino_core::asset_id(&picture.logical);
                r.upload_sprite(SpriteId(id), picture.width, picture.height, &picture.rgba);
                if let Some(table) = &picture.font {
                    r.upload_font(FontId(id), table.clone());
                }
            }
            p.uploaded = Some(l.key);
        }
        let Ok(story) = Story::parse(&l.bytes) else {
            return;
        };
        let strings = l.langs.strings(&self.lang);
        let access = AccessSettings {
            reduce_motion: self.reduce_motion,
            captions: if self.captions {
                CaptionMode::All
            } else {
                CaptionMode::Off
            },
            ..AccessSettings::default()
        };
        let env = StoryEnv::new(&strings, LangId::new(&self.lang), access);
        let mut player = StoryPlayer::new();
        player.seek(self.panel as u8, self.t);
        player.update(
            &story,
            &mut NoDevices,
            &mut NoDevices,
            StoryButtons::default(),
            &env,
            0.0,
        );
        r.begin_frame(Color::BLACK);
        player.draw(r, &story, &env);
        r.end_frame();
        let bottom = r.second_screen().map(|s| (s.x as usize, s.y as usize));
        p.bottom = bottom.map(|(w, h)| {
            let mut px = r.read_second_screen();
            for a in px.iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
            let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
            ctx.load_texture("story-preview-bottom", image, egui::TextureOptions::LINEAR)
        });
        p.drawn = Some(drawn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view of `names`, the first one baked and checked.
    fn baked(names: &[&str]) -> StoryView {
        let mut view = StoryView::load(Path::new("no-such-project"));
        view.files = names.iter().map(PathBuf::from).collect();
        view.loaded = Some(Loaded {
            key: (0, view.shown(), 0),
            def: StoryDef::from_ron("(panels: [])").unwrap(),
            bytes: Vec::new(),
            langs: Default::default(),
            pictures: Vec::new(),
        });
        view.checked = Some(Checked::default());
        view.checked_for = Some((0, view.open_story(), 0));
        view
    }

    #[test]
    fn a_story_switched_to_shows_nothing_of_the_one_before() {
        let mut view = baked(&["b", "c"]);
        view.failed = Some((view.shown(), "b does not bake".into()));
        assert!(view.pictured() && view.report().is_some());
        assert_eq!(view.error(), Some("b does not bake"));
        view.file = 1;
        assert!(!view.pictured() && view.report().is_none());
        assert_eq!(view.error(), None);
    }

    #[test]
    fn a_result_stays_with_its_story_when_the_list_moves() {
        let mut view = baked(&["b", "c"]);
        // A story that sorts before it arrives: the picture stays.
        view.files = ["a", "b", "c"].map(PathBuf::from).to_vec();
        view.file = 1;
        assert!(view.pictured() && view.report().is_some());
        // It is deleted while its bake ran: what comes in is not the next
        // story's, though that one now has its index.
        view.files = ["a", "c"].map(PathBuf::from).to_vec();
        view.file = 1;
        assert!(!view.pictured() && view.report().is_none());
    }
}
