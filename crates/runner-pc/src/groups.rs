//! Asset groups on the PC (issue #56, ADR 0022): the host side of
//! `Platform::load_group`. The game asks [`PcPlatform`]; once per frame,
//! before the game's update, the host calls [`GroupLoader::pump`], which
//! frees what was unloaded and uploads what is ready of the queued bundles
//! (`groups/<name>.tbnd` in the bake) for a time slice
//! (`Caps::load_budget_us`), one asset at a time: a pump takes the budget
//! and at most one asset more.
//!
//! Each load reads, decompresses and hashes its bundle on a thread of its
//! own (it may fan out over the thread budget), which sends the assets in
//! bundle order and holds at most [`IN_FLIGHT_BYTES`] of them ahead, plus
//! the few it is decoding. The
//! thread ends when the bundle is read, the group unloaded or the loader
//! dropped.
//!
//! An asset in two loaded groups is uploaded once and freed with the last
//! of them. Strict mode (`TRINO_STRICT=1` on a console profile) checks every
//! load against the console's RAM ([`trino_asset_pipeline::memory`]) and
//! panics with the groups, the overrun and the biggest assets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use trino_asset_pipeline::memory::MemoryPlan;
use trino_asset_pipeline::{BundleLoad, LoadedAssets};
use trino_core::bundle::MemoryCategory;
use trino_core::{BlobId, FontId, GroupId, HwTier, ModelId, MusicId, SoundId, SpriteId};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer};

/// Decoded bytes a load's thread may have waiting for the frames to upload.
/// One asset larger than this still goes through, alone.
pub const IN_FLIGHT_BYTES: u64 = 32 << 20;

/// Assets decoded at once before they are counted against
/// [`IN_FLIGHT_BYTES`], whatever the thread budget.
const DECODE_BATCH: u32 = 4;

/// What a load's thread and the loader share: the bytes on their way.
#[derive(Default)]
struct Flight {
    /// (bytes sent and not yet taken, the load is no longer wanted)
    state: Mutex<(u64, bool)>,
    room: Condvar,
}

impl Flight {
    fn state(&self) -> std::sync::MutexGuard<'_, (u64, bool)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until `bytes` fit; `false` once the load is no longer wanted.
    fn reserve(&self, bytes: u64) -> bool {
        let mut s = self.state();
        while !s.1 && s.0 > 0 && s.0.saturating_add(bytes) > IN_FLIGHT_BYTES {
            s = self.room.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        if s.1 {
            return false;
        }
        s.0 = s.0.saturating_add(bytes);
        true
    }

    fn release(&self, bytes: u64) {
        let mut s = self.state();
        s.0 = s.0.saturating_sub(bytes);
        self.room.notify_one();
    }

    fn cancel(&self) {
        self.state().1 = true;
        self.room.notify_one();
    }

    fn cancelled(&self) -> bool {
        self.state().1
    }
}

enum Message {
    Asset {
        assets: Box<LoadedAssets>,
        bytes: u64,
        /// (bytes read, bytes in all), this asset included.
        progress: (u64, u64),
    },
    /// The bundle is read, or why it could not be.
    End(Result<(), String>),
}

/// A load's receiving end. Dropping it tells the thread to stop.
struct Stream {
    rx: mpsc::Receiver<Message>,
    flight: Arc<Flight>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.flight.cancel();
    }
}

/// Counts a load's thread while it runs.
struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// What one message holds, for the log: its first asset.
fn what(a: &LoadedAssets) -> String {
    let first = (a.models.first().map(|m| ("model", &m.logical)))
        .or_else(|| a.sprites.first().map(|s| ("sprite", &s.logical)))
        .or_else(|| a.sounds.first().map(|s| ("sound", &s.logical)))
        .or_else(|| a.music.first().map(|s| ("music", &s.logical)))
        .or_else(|| a.fonts.first().map(|f| ("font", &f.logical)))
        .or_else(|| a.blobs.first().map(|b| ("blob", &b.logical)));
    first.map_or_else(
        || "the mix".into(),
        |(kind, name)| format!("{kind} `{name}`"),
    )
}

/// Start reading the bundle at `path` on a thread of its own.
fn stream(path: PathBuf, tier: HwTier, threads: u32, running: &Arc<AtomicUsize>) -> Stream {
    let (tx, rx) = mpsc::channel();
    let flight = Arc::new(Flight::default());
    let theirs = flight.clone();
    running.fetch_add(1, Ordering::Relaxed);
    let running = Running(running.clone());
    let failed = tx.clone();
    let started = std::thread::Builder::new()
        .name("trino-loader".into())
        .spawn(move || {
            let _running = running;
            let _lane = trino_core::trace::bind_thread(trino_core::trace::track::LOADER);
            let end = read(&path, tier, threads, &tx, &theirs);
            let _ = tx.send(Message::End(end));
        });
    if let Err(e) = started {
        let _ = failed.send(Message::End(Err(format!("no loader thread: {e}"))));
    }
    Stream { rx, flight }
}

/// The thread's work: the bundle's assets, in order, as there is room.
fn read(
    path: &Path,
    tier: HwTier,
    threads: u32,
    tx: &mpsc::Sender<Message>,
    flight: &Flight,
) -> Result<(), String> {
    let mut bundle = {
        trino_core::zone!("open bundle");
        BundleLoad::open(path, tier)?
    };
    while !bundle.is_done() && !flight.cancelled() {
        let mut decoded = Vec::new();
        // The runtime thread budget decodes several entries at once (#101).
        let batch = threads.min(DECODE_BATCH);
        bundle.step_each(batch, |assets, progress| decoded.push((assets, progress)))?;
        for (assets, progress) in decoded {
            let bytes = assets.decoded_bytes();
            let message = Message::Asset {
                assets: Box::new(assets),
                bytes,
                progress,
            };
            if !flight.reserve(bytes) || tx.send(message).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// What a group holds, by backend.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Sprite,
    Sound,
    Music,
    Model,
    Font,
    Blob,
}

impl Kind {
    fn category(self) -> MemoryCategory {
        match self {
            Kind::Sprite => MemoryCategory::Textures,
            Kind::Sound | Kind::Music => MemoryCategory::Audio,
            Kind::Model => MemoryCategory::Meshes,
            Kind::Font | Kind::Blob => MemoryCategory::Data,
        }
    }
}

/// An uploaded asset: how many loaded groups hold it, and its bytes.
struct Held {
    refs: u32,
    bytes: u32,
}

/// The PC's group loader (see the module docs).
pub struct GroupLoader {
    dir: PathBuf,
    tier: HwTier,
    budget: Duration,
    /// Whose sprite pixels to upload ([`crate::sprite_platform`]).
    target: trino_asset_pipeline::Platform,
    /// Group handle → name (bundle file, messages).
    names: HashMap<GroupId, String>,
    current: Option<(GroupId, Stream)>,
    /// Loads set aside for one asked first, as far as they got.
    parked: Vec<(GroupId, Stream)>,
    /// Load threads still running.
    running: Arc<AtomicUsize>,
    /// Workers that decode a bundle's entries (the renderer's precompile
    /// budget: `TRINO_THREADS`, else all CPUs but one).
    threads: u32,
    /// What each loaded or loading group uploaded.
    held_by: HashMap<GroupId, Vec<(Kind, u32)>>,
    held: HashMap<(Kind, u32), Held>,
    plan: Option<MemoryPlan>,
}

impl GroupLoader {
    /// The groups baked into `baked_dir` (`groups/*.tbnd`), declared to
    /// `platform` so `load_group` knows them.
    pub fn new(baked_dir: &Path, renderer: &PcRenderer, platform: &mut PcPlatform) -> Self {
        let mut names = HashMap::new();
        if let Ok(dir) = std::fs::read_dir(baked_dir.join("groups")) {
            for e in dir.flatten() {
                let path = e.path();
                if path.extension().is_some_and(|x| x == "tbnd")
                    && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                {
                    let id = GroupId::from_name(name);
                    if platform.groups_mut().add(id) {
                        names.insert(id, name.to_string());
                    } else {
                        eprintln!(
                            "[trino] asset group `{name}` does not fit: a build holds at most {} \
                             groups (boot included); loading it will fail",
                            trino_core::group::MAX_GROUPS
                        );
                    }
                }
            }
        }
        let caps = trino_core::Renderer::caps(renderer);
        GroupLoader {
            dir: baked_dir.to_path_buf(),
            tier: renderer.hw_tier(),
            budget: Duration::from_micros(caps.load_budget_us as u64),
            target: crate::sprite_platform(renderer),
            names,
            current: None,
            parked: Vec::new(),
            running: Arc::new(AtomicUsize::new(0)),
            threads: renderer.precompile_threads(),
            held_by: HashMap::new(),
            held: HashMap::new(),
            plan: None,
        }
    }

    /// Check every load against this console plan (strict mode).
    pub fn with_plan(mut self, plan: MemoryPlan) -> Self {
        self.plan = Some(plan);
        self
    }

    /// The strict-mode plan for `renderer`'s profile when `TRINO_STRICT`
    /// is on and the profile is a console's, built from `assets_root`.
    pub fn strict_plan(assets_root: &Path, renderer: &PcRenderer) -> Option<MemoryPlan> {
        let strict = matches!(std::env::var("TRINO_STRICT").as_deref(), Ok("1" | "true"));
        let platform = match renderer.profile() {
            trino_platform_pc::SimProfile::N64 => trino_asset_pipeline::Platform::N64,
            trino_platform_pc::SimProfile::N3ds => trino_asset_pipeline::Platform::N3ds,
            _ => return None,
        };
        if !strict {
            return None;
        }
        Some(
            trino_asset_pipeline::memory::plan(assets_root, platform, renderer.hw_tier())
                .unwrap_or_else(|e| panic!("strict mode: memory plan: {e}")),
        )
    }

    /// The time slice a pump uploads for (`Caps::load_budget_us`). Two
    /// values wait for the load's thread, and so do the same on every
    /// machine: [`Duration::MAX`] takes every asset (the queued groups are
    /// whole when [`pump`](Self::pump) returns), [`Duration::ZERO`] exactly
    /// one a pump. Any other takes what is ready and never waits.
    pub fn set_budget(&mut self, budget: Duration) {
        self.budget = budget;
    }

    /// The names of the groups this bake holds.
    pub fn group_names(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.names.values().map(String::as_str).collect();
        v.sort();
        v
    }

    /// Boot's assets fit the strict plan (call once after the boot upload).
    pub fn check_boot(&self) {
        if let Some(plan) = &self.plan
            && let Err(e) = plan.check(&[])
        {
            panic!("strict mode: {e}");
        }
    }

    /// Free what was unloaded, then upload what is ready of the queued
    /// groups for one time slice.
    pub fn pump(
        &mut self,
        renderer: &mut PcRenderer,
        audio: &mut PcAudio,
        platform: &mut PcPlatform,
    ) {
        while let Some(g) = platform.groups_mut().take_free() {
            // (Dropping a load stops its thread.)
            if self.current.as_ref().is_some_and(|(c, _)| *c == g) {
                self.current = None;
            }
            self.parked.retain(|(c, _)| *c != g);
            self.release(g, renderer, audio, platform);
        }
        let start = Instant::now();
        let wait = self.budget == Duration::MAX || self.budget.is_zero();
        loop {
            let next = platform.groups_mut().current_load();
            if let Some(c) = self.current.take_if(|(c, _)| Some(*c) != next) {
                self.parked.push(c);
            }
            if self.current.is_none() {
                let Some(g) = next else {
                    break;
                };
                if let Some(i) = self.parked.iter().position(|(c, _)| *c == g) {
                    self.current = Some(self.parked.swap_remove(i));
                    continue;
                }
                match self.open(g, platform) {
                    Ok(s) => self.current = Some((g, s)),
                    Err(e) => {
                        eprintln!("[trino] asset group: {e}");
                        platform.groups_mut().finish(g, false);
                        continue;
                    }
                }
            }
            let (g, load) = self.current.as_ref().expect("opened above");
            let g = *g;
            let message = if wait {
                load.rx.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                load.rx.try_recv()
            };
            let failed = match message {
                Ok(Message::Asset {
                    assets,
                    bytes,
                    progress: (done, total),
                }) => {
                    load.flight.release(bytes);
                    let what = what(&assets);
                    let from = Instant::now();
                    let installed = self.install(g, *assets, renderer, audio, platform);
                    let took = from.elapsed();
                    if !wait && took > self.budget {
                        eprintln!(
                            "[trino] asset group `{}`: {what} of {bytes} bytes took {:.1} ms \
                             to upload, past the {:.1} ms a frame loads for",
                            self.name(g),
                            took.as_secs_f64() * 1e3,
                            self.budget.as_secs_f64() * 1e3,
                        );
                    }
                    platform.groups_mut().set_progress(g, done, total);
                    installed.err()
                }
                Ok(Message::End(Ok(()))) => {
                    platform.groups_mut().finish(g, true);
                    self.current = None;
                    // Not an upload: the next group starts in this pump.
                    continue;
                }
                Ok(Message::End(Err(e))) => Some(e),
                // Nothing ready: the next frame looks again.
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Some("the loader's thread stopped".into()),
            };
            if let Some(e) = failed {
                eprintln!("[trino] asset group `{}`: {e}", self.name(g));
                self.current = None;
                // A failed group frees what it had uploaded.
                platform.groups_mut().finish(g, false);
                let _ = platform.groups_mut().take_free();
                self.release(g, renderer, audio, platform);
            }
            if start.elapsed() >= self.budget {
                break;
            }
        }
    }

    /// Load threads that have not ended: none once every group is read or
    /// unloaded (a thread told to stop takes a step to end).
    pub fn running_loads(&self) -> usize {
        self.running.load(Ordering::Acquire)
    }

    fn name(&self, g: GroupId) -> String {
        self.names
            .get(&g)
            .cloned()
            .unwrap_or_else(|| format!("{:08x}", g.0))
    }

    fn open(&self, g: GroupId, platform: &PcPlatform) -> Result<Stream, String> {
        let name = self
            .names
            .get(&g)
            .ok_or_else(|| format!("{:08x}: not in this build", g.0))?;
        if let Some(plan) = &self.plan {
            // Every group in memory or on its way, this one included.
            let loaded: Vec<&str> = self
                .names
                .iter()
                .filter(|(id, _)| {
                    **id == g
                        || !matches!(
                            trino_core::Platform::group_state(platform, **id),
                            trino_core::LoadState::Unloaded | trino_core::LoadState::Failed
                        )
                })
                .map(|(_, n)| n.as_str())
                .collect();
            if let Err(e) = plan.check(&loaded) {
                panic!("strict mode: {e}");
            }
        }
        // Absolute before the thread starts: the cwd may move under it.
        let path = self.dir.join(format!("groups/{name}.tbnd"));
        let path = std::path::absolute(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(stream(path, self.tier, self.threads, &self.running))
    }

    /// Upload one step's assets for `g` (an asset another group already
    /// holds only gains a reference).
    fn install(
        &mut self,
        g: GroupId,
        assets: LoadedAssets,
        renderer: &mut PcRenderer,
        audio: &mut PcAudio,
        platform: &mut PcPlatform,
    ) -> Result<(), String> {
        let clamp = |v: usize| v.min(u32::MAX as usize) as u32;
        let target = self.target;
        for s in &assets.sprites {
            let key = (Kind::Sprite, s.id);
            if self.hold(g, key) {
                crate::upload_sprite(renderer, s, target);
                let bytes = renderer.sprite_bytes(SpriteId(s.id)).min(u32::MAX as u64);
                self.uploaded(key, bytes as u32, platform);
            }
        }
        for (list, music) in [(&assets.sounds, false), (&assets.music, true)] {
            for s in list {
                let kind = if music { Kind::Music } else { Kind::Sound };
                let key = (kind, s.id);
                if self.hold(g, key) {
                    if music {
                        audio.upload_music_blob(MusicId(s.id), &s.blob)?;
                    } else {
                        audio.upload_sound_blob(SoundId(s.id), &s.blob)?;
                    }
                    let bytes = clamp(audio.clip_bytes(s.id, music));
                    self.uploaded(key, bytes, platform);
                }
            }
        }
        for m in assets.models {
            let key = (Kind::Model, m.id);
            if self.hold(g, key) {
                let id = m.id;
                renderer.name_model(ModelId(id), &m.logical);
                let tmdl = crate::model_for(renderer, m);
                trino_core::render3d::Mesh::from_tmdl(&tmdl)
                    .map_err(|e| format!("model {id:08x}: {e:?}"))?;
                let bytes = clamp(tmdl.len());
                renderer.upload_mesh(ModelId(id), tmdl);
                // Its GPU streams go up now, in the load's time, not in the
                // first frame that draws it.
                trino_core::preload_model(renderer, ModelId(id));
                self.uploaded(key, bytes, platform);
            }
        }
        for f in assets.fonts {
            let key = (Kind::Font, f.id);
            if self.hold(g, key) {
                trino_core::text::BitmapFont::parse(&f.table)
                    .map_err(|e| format!("font {:08x}: {e:?}", f.id))?;
                let bytes = clamp(f.table.len());
                renderer.upload_font(FontId(f.id), f.table);
                self.uploaded(key, bytes, platform);
            }
        }
        let blob_ids: Vec<u32> = assets.blobs.iter().map(|b| b.id).collect();
        for b in assets.blobs {
            let key = (Kind::Blob, b.id);
            if self.hold(g, key) {
                let bytes = clamp(b.bytes.len());
                renderer.take_lut_blob(b.id, &b.bytes);
                platform.insert_group_blob(BlobId(b.id), b.bytes);
                self.uploaded(key, bytes, platform);
            }
        }
        let blob = |id| trino_core::Platform::group_blob(platform, BlobId(id));
        crate::upload_palettes(renderer, blob, &blob_ids);
        Ok(())
    }

    /// `g` holds `key`; `true` when nothing uploaded it yet.
    fn hold(&mut self, g: GroupId, key: (Kind, u32)) -> bool {
        self.held_by.entry(g).or_default().push(key);
        match self.held.get_mut(&key) {
            Some(h) => {
                h.refs += 1;
                false
            }
            None => true,
        }
    }

    fn uploaded(&mut self, key: (Kind, u32), bytes: u32, platform: &mut PcPlatform) {
        platform.memory_mut().add(key.0.category(), bytes);
        self.held.insert(key, Held { refs: 1, bytes });
    }

    /// Drop `g`'s references; free what no other group holds.
    fn release(
        &mut self,
        g: GroupId,
        renderer: &mut PcRenderer,
        audio: &mut PcAudio,
        platform: &mut PcPlatform,
    ) {
        for key in self.held_by.remove(&g).unwrap_or_default() {
            let Some(h) = self.held.get_mut(&key) else {
                continue;
            };
            h.refs -= 1;
            if h.refs > 0 {
                continue;
            }
            let bytes = self.held.remove(&key).map_or(0, |h| h.bytes);
            platform.memory_mut().sub(key.0.category(), bytes);
            let (kind, id) = key;
            match kind {
                Kind::Sprite => {
                    renderer.remove_sprite(SpriteId(id));
                }
                Kind::Sound => {
                    audio.remove_sound(SoundId(id));
                }
                Kind::Music => {
                    audio.remove_music(MusicId(id));
                }
                Kind::Model => {
                    renderer.remove_mesh(ModelId(id));
                }
                Kind::Font => {
                    renderer.remove_font(FontId(id));
                }
                Kind::Blob => {
                    renderer.remove_lut(trino_core::LutId(id));
                    renderer.remove_mask(id);
                    platform.remove_group_blob(BlobId(id));
                }
            }
        }
    }

    /// Assets held by loaded or loading groups (each once).
    pub fn resident_assets(&self) -> usize {
        self.held.len()
    }
}
