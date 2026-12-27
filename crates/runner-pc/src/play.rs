//! The runner's side of the play link (`trino_core::play_link`, ADR 0100): it
//! reads the `TRINO_PLAY_*` variables, watches the project's files, bakes the
//! open scene when the manifest does not list it, and keeps
//! [`HostedPlayLink`] filled for the game.
//!
//! A development run only: a package has none of this. The variables, for a
//! host that is not this one: `docs/PLAY_FROM_EDITOR.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use trino_core::{BlobId, Platform as _};
use trino_platform_pc::play_link::{self, Control, HostedPlayLink, PlayRequest};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer};

/// The updates a game gets before the run says that it never read the scene
/// it was asked to open.
const PATIENCE: u32 = 120;

/// What changed on disk, baked already.
struct Event {
    ids: Vec<u32>,
    files: Vec<String>,
    /// The open scene baked again, when no manifest entry bakes it.
    scene: Option<Vec<u8>>,
}

/// One development run's link, from before its assets load.
pub struct PlayHost {
    root: PathBuf,
    baked: PathBuf,
    request: Option<PlayRequest>,
    control: Option<PathBuf>,
    /// The manifest does not list the open scene: this host bakes it.
    own_scene: Arc<AtomicBool>,
    events: Receiver<Event>,
    _watcher: Box<dyn std::any::Any>,
    updates: u32,
    said_controls: bool,
    said_start: bool,
    /// When the next frame of a run without a window is due.
    due: Option<Instant>,
}

/// Is any of the link's variables set?
pub fn asked() -> bool {
    play_link::VARS.iter().any(|k| var(k).is_some())
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

/// A run whose frames are somebody else's (a recording's, a replay's, an
/// online session's) has no link: a pause or a reload in the middle would
/// make it a different run.
fn shared_frames() -> bool {
    ["TRINO_RECORD", "TRINO_REPLAY", "TRINO_NET"]
        .iter()
        .any(|k| var(k).is_some())
}

impl PlayHost {
    /// Read the variables and start watching. Call it with the assets baked
    /// and before they load: what changes from here on is told to the game.
    /// `also`: folders of the project to watch besides the engine's own
    /// ([`RunConfig::watch`](crate::RunConfig::watch)).
    pub fn start(root: &Path, baked: &Path, also: &[PathBuf]) -> PlayHost {
        let request = match PlayRequest::from_vars(var) {
            Ok(r) => r,
            Err((r, e)) => {
                eprintln!("[trino] {e}");
                Some(r)
            }
        };
        let own_scene = Arc::new(AtomicBool::new(false));
        let (events, watcher) = watch(root, baked, also, request.as_ref(), own_scene.clone());
        PlayHost {
            root: root.to_path_buf(),
            baked: baked.to_path_buf(),
            request,
            control: var(play_link::CONTROL).map(PathBuf::from),
            own_scene,
            events,
            _watcher: watcher,
            updates: 0,
            said_controls: false,
            said_start: false,
            due: None,
        }
    }

    /// Offer the game the link, with the open scene's bytes in the platform.
    /// Call it with the assets loaded and before the first update.
    pub fn offer(&self, platform: &mut PcPlatform) {
        if shared_frames() {
            if self.request.is_some() {
                eprintln!("[trino] a recorded, replayed or online run starts where the game does");
            }
            return;
        }
        if let Some(r) = &self.request
            && platform.blob(BlobId::from_path(&r.scene)).is_none()
        {
            self.own_scene.store(true, Ordering::Relaxed);
            match bake(&self.root, r) {
                Some(Ok(bytes)) => platform.insert_blob(BlobId::from_path(&r.scene), bytes),
                Some(Err(e)) => eprintln!("[trino] {e}"),
                None => {}
            }
        }
        platform.set_play_link(Some(HostedPlayLink::new(self.request.clone())));
    }

    /// Before each update: load what was baked again, tell the game which
    /// files changed, read Pause and Step. True when assets were loaded.
    pub fn begin_frame(
        &mut self,
        renderer: &mut PcRenderer,
        audio: &mut PcAudio,
        platform: &mut PcPlatform,
    ) -> bool {
        let mut loaded = false;
        while let Ok(event) = self.events.try_recv() {
            if !event.ids.is_empty() {
                match crate::upload_assets(&self.baked, renderer, audio, platform, Some(&event.ids))
                {
                    Ok(()) => println!("assets reloaded: {} item(s)", event.ids.len()),
                    Err(e) => eprintln!("asset reload failed: {e}"),
                }
                loaded = true;
            }
            if let (Some(bytes), Some(r)) = (event.scene, &self.request) {
                let id = BlobId::from_path(&r.scene);
                // (The platform keeps every version it was given.)
                if platform.blob(id) != Some(&bytes[..]) {
                    platform.insert_blob(id, bytes);
                }
            }
            if let Some(link) = platform.hosted_play_link() {
                for f in event.files {
                    link.push_change(f);
                }
            }
        }
        if let Some(link) = platform.hosted_play_link() {
            if let Some(c) = self.control.as_deref().and_then(Control::read) {
                link.set_control(c);
            }
            link.begin_update();
        }
        loaded
    }

    /// After each update: what it simulated of `dt` (`None`: it was held),
    /// and the lines the editor waits for.
    pub fn end_update(&mut self, platform: &mut PcPlatform, dt: f32) -> Option<f32> {
        let Some(link) = platform.hosted_play_link() else {
            return Some(dt);
        };
        self.updates = self.updates.saturating_add(1);
        if link.takes_controls() && !self.said_controls {
            self.said_controls = true;
            if self.control.is_some() {
                println!("{}", play_link::CONTROLS_LINE);
            }
        }
        if self.updates == PATIENCE && !self.said_start && self.request.is_some() {
            self.said_start = true;
            if !link.read_start() {
                println!(
                    "[trino] this game does not ask which scene to open: it started where it \
                     always does (docs/PLAY_FROM_EDITOR.md)"
                );
            }
        }
        link.simulated(dt)
    }

    /// In a run without a window, wait for the time of the next frame: the
    /// editor drives it, and a pause lasts as long as the person's.
    pub fn pace(&mut self, frame: Duration) {
        if self.control.is_none() {
            return;
        }
        let now = Instant::now();
        let due = self.due.unwrap_or(now);
        if due > now {
            std::thread::sleep(due - now);
        }
        // Late by more than a frame: go on from here, never catch up.
        self.due = Some(due.max(now) + frame);
    }
}

/// The open scene baked as the manifest's are; `None` when its file is not a
/// scene of the engine's (a game of its own format reads it itself).
fn bake(root: &Path, r: &PlayRequest) -> Option<Result<Vec<u8>, String>> {
    r.file.ends_with(play_link::SCENE_SUFFIX).then(|| {
        trino_asset_pipeline::model::bake_scene(&root.join("assets"), &r.file)
            .map_err(|e| format!("the open scene can't be baked: {e}"))
    })
}

#[cfg(feature = "watch")]
fn watch(
    root: &Path,
    baked: &Path,
    also: &[PathBuf],
    request: Option<&PlayRequest>,
    own_scene: Arc<AtomicBool>,
) -> (Receiver<Event>, Box<dyn std::any::Any>) {
    let (tx, rx) = channel();
    let project = root.to_path_buf();
    let request = request.cloned();
    let watcher = trino_asset_pipeline::watch::watch_project(
        root.join("assets"),
        trino_asset_pipeline::Platform::Pc,
        baked.to_path_buf(),
        also,
        move |changed| {
            let scene = request
                .as_ref()
                .filter(|_| own_scene.load(Ordering::Relaxed))
                .and_then(|r| bake(&project, r))
                .and_then(|r| r.map_err(|e| eprintln!("[trino] {e}")).ok());
            let _ = tx.send(Event {
                ids: changed.ids,
                files: changed.files,
                scene,
            });
        },
    );
    match watcher {
        Ok(w) => (rx, Box::new(w)),
        Err(e) => {
            eprintln!("[trino] live reload is off: {e}");
            (rx, Box::new(()))
        }
    }
}

/// Without the `watch` feature nothing is told, and the start scene, Pause
/// and Step still work.
#[cfg(not(feature = "watch"))]
fn watch(
    _: &Path,
    _: &Path,
    _: &[PathBuf],
    _: Option<&PlayRequest>,
    _: Arc<AtomicBool>,
) -> (Receiver<Event>, Box<dyn std::any::Any>) {
    (channel().1, Box::new(()))
}
