//! What the Story tab shows (issue #380): the project's
//! `stories/*.story.ron`, baked for one platform and drawn by the engine's
//! own [`StoryPlayer`] at the panel and second the time bar holds. The tab
//! reads the files; they are written by hand or by an agent and reload live.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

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
    key: (u64, usize, usize, u64),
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
    uploaded: Option<(u64, usize, usize, u64)>,
    drawn: Option<Drawn>,
}

#[derive(PartialEq)]
struct Drawn {
    loaded: (u64, usize, usize, u64),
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
    /// Why the story does not bake.
    pub error: Option<String>,
    tried: Option<(u64, usize, usize, u64)>,
    pub preview: Option<Preview>,
    checking: Option<Receiver<Checked>>,
    checked_for: Option<(u64, usize)>,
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
            error: None,
            tried: None,
            preview: None,
            checking: None,
            checked_for: None,
            checked: None,
        }
    }

    /// A story, string table, manifest or picture changed on disk.
    pub fn files_changed(&mut self, root: &Path) {
        let open = self.files.get(self.file).cloned();
        self.files = story_files(root);
        self.file = open
            .and_then(|o| self.files.iter().position(|f| *f == o))
            .unwrap_or(0);
        self.rev += 1;
    }

    /// The seconds the time bar spans for the open panel.
    pub fn panel_seconds(&self) -> f32 {
        self.story()
            .map_or(0.0, |s| s.panel(self.panel).seconds.max(0.1))
    }

    pub fn story(&self) -> Option<Story<'_>> {
        let l = self.loaded.as_ref()?;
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

    fn bake(&self, root: &Path, key: (u64, usize, usize, u64)) -> Result<Loaded, String> {
        let file = self.files.get(self.file).ok_or("no stories")?;
        let def = StoryDef::load(file)?;
        let manifest = Manifest::load(&root.join("assets").join("manifest.toml"))?;
        let platform = PLATFORMS[self.platform].1;
        let blob = trino_scene::story::blob_path(&def.name);
        let bytes = pipeline::bake(root, &manifest, platform)?
            .into_iter()
            .find(|(logical, _)| *logical == blob)
            .map(|(_, bytes)| bytes)
            .ok_or_else(|| format!("{} is not in the project's stories/", def.name))?;
        Story::parse(&bytes).map_err(|e| format!("the baked story: {e:?}"))?;
        let langs = trino_asset_pipeline::ui::langs(root)?;
        let langs = trino_asset_pipeline::i18n::with_remaps(langs, &manifest, platform);
        let pictures = pipeline::pictures(root, &manifest, &def, platform)?;
        Ok(Loaded {
            key,
            def,
            bytes,
            langs,
            pictures,
        })
    }

    /// Run `story check` off the UI's thread: it measures every texture.
    fn check(&mut self, ctx: &egui::Context, root: &Path) {
        let key = (self.rev, self.file);
        if let Some(rx) = &self.checking {
            if let Ok(c) = rx.try_recv() {
                self.checked = Some(c);
                self.checking = None;
            }
        }
        if self.checked_for == Some(key) || self.checking.is_some() {
            return;
        }
        let Some(file) = self.files.get(self.file) else {
            return;
        };
        let (Ok(root), Ok(file)) = (std::path::absolute(root), std::path::absolute(file)) else {
            return;
        };
        self.checked_for = Some(key);
        self.checked = None;
        let (tx, rx) = channel();
        self.checking = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let checked = match Manifest::load(&root.join("assets").join("manifest.toml")) {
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
            };
            // The tab may be gone.
            let _ = tx.send(checked);
            ctx.request_repaint();
        });
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// Bake and draw what the tab shows now.
    pub fn refresh(&mut self, ctx: &egui::Context, rs: &RenderState, root: &Path, generation: u64) {
        self.check(ctx, root);
        let key = (self.rev, self.file, self.platform, generation);
        if self.tried != Some(key) {
            self.tried = Some(key);
            match self.bake(root, key) {
                Ok(l) => {
                    let panels = l.def.panels.len();
                    self.panel = self.panel.min(panels.saturating_sub(1));
                    if !l.langs.tables.contains_key(&self.lang) {
                        self.lang = l.langs.default_lang().unwrap_or_default().to_string();
                    }
                    self.loaded = Some(l);
                    self.error = None;
                }
                Err(e) => {
                    self.loaded = None;
                    self.error = Some(e);
                }
            }
        }
        let Some(l) = &self.loaded else {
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
