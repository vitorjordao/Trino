//! `TRINO_SCENE=scenes/x.scene.ron` — play an editor scene directly (the
//! editor's *Play scene*): resolves the RON scene + prefabs + materials at
//! runtime, orbits a camera around it, plays animation clips and the
//! entities' animation graphs (`anim_graph`, issue #65), and reloads
//! live whenever any of those files change on disk (edit in the editor, a
//! text editor or an AI agent — the running game follows).
//!
//! Its doors (portals, issue #377) open when the camera comes within 2.5 m
//! and shut when it leaves; A (the Z key) opens or shuts the nearest. An
//! entity tagged `leaf:<portal name>` is that door's leaf and is hidden
//! while it stands open.
//!
//! PC-only by design (it parses RON); console builds ship scenes through
//! `cargo xtask scene export` instead (see `examples/showcase`).

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::products::{self, DirMeshes, MeshSource, Products, Request, Stages};

use trino_asset_pipeline::model::ModelFacts;
use trino_asset_pipeline::particles::{self, EffectPlayback, ParticlesDef};
use trino_core::foliage::{Foliage, FoliageView};
use trino_core::quality::QualitySettings;
use trino_core::{
    Button, Camera3, CellGroups, Color, GroupId, InputState, LinearPasses, ModelId,
    PrecompileRequest, Renderer, SpriteId, SpriteParams, Vec2, Vec3,
};
use trino_scene::{Library, Scene, Target, resolve_for};

pub struct ScenePlayer {
    /// The project's folder.
    root: PathBuf,
    path: PathBuf,
    /// What a change of reads the scene again: its file and its parts.
    files: Vec<PathBuf>,
    scene: Scene,
    lib: Library,
    /// What the baked models told the library ([`load_library`]).
    facts: ModelFacts,
    /// Whose platform variants to draw (the `TRINO_SIM` profile).
    platform: Target,
    time: f32,
    yaw: f32,
    pitch: f32,
    dist: f32,
    target: Vec3,
    fov: f32,
    stamp: u128,
    /// The files of the project's effects ([`particles::files`]).
    effect_files: Vec<PathBuf>,
    last_check: Instant,
    /// The entities' animation graphs, and the time they have yet to play.
    graphs: trino_asset_pipeline::anim_graph::GraphPlayback,
    pending: f32,
    /// Graph errors already printed (once each, not every frame).
    reported: Vec<String>,
    /// The scene's products (issue #381), and their meshes the renderer
    /// does not have yet.
    products: Option<Products>,
    uploads: Vec<(ModelId, Vec<u8>)>,
    /// Painted masks (`TPNM`) the renderer is to register with them.
    masks: Vec<(u32, Vec<u8>)>,
    /// The masks the scene as it was made last has, and those it no longer
    /// has, for the renderer to let go.
    registered: Vec<u32>,
    gone: Vec<u32>,
    /// The player's accessibility settings and the project's semantic
    /// colors (issue #96): slot colors per color-vision mode, outlines in
    /// high contrast.
    access: trino_core::access::AccessSettings,
    access_data: trino_core::access::AccessBlob,
    /// The scene's lights in the frame (issue #176).
    lamps: trino_core::LightPicker,
    /// The level of detail each item drew last (ADR 0132).
    levels: Vec<trino_core::LodState>,
    /// The entities' particle effects (issue #339), and the project's.
    effects: EffectPlayback,
    defs: std::collections::BTreeMap<String, ParticlesDef>,
    /// Which of the scene's cameras shows it (Select goes through them); past
    /// the last one, and at first, the one that orbits.
    through: Option<usize>,
    /// Select was down in the last update.
    select: bool,
    /// The quality's, over each effect's cap.
    particle_scale: f32,
    /// The quality preset's plant density and LOD bias.
    quality: QualitySettings,
    groups: SceneGroups,
    doors: Doors,
}

/// The asset groups the scene has loaded (issue #56): what it `requires` as
/// a whole, and what its cells name, streamed as they come into view.
struct SceneGroups {
    /// The scene's `requires` without `boot`, asked for once.
    required: Vec<GroupId>,
    cells: CellGroups<64>,
    /// Per cell, the groups `cells` was made from.
    named: Vec<Vec<String>>,
    /// The last frame's cells, the visible ones and the eye.
    view: Option<(Box<trino_core::Cells<256>>, u64, Vec3)>,
    /// The cells whose groups were loaded before this frame.
    loaded: u64,
    /// The scene was read again: the streamer and `required` are old.
    stale: bool,
}

/// How long a cell's groups stay once nothing near wants them, in frames.
const LINGER: u16 = CellGroups::<64>::linger_for(2.0, 60.0);

impl Default for SceneGroups {
    fn default() -> Self {
        SceneGroups {
            required: Vec::new(),
            cells: CellGroups::new(LINGER),
            named: Vec::new(),
            view: None,
            loaded: u64::MAX,
            stale: true,
        }
    }
}

/// How near a doorway the camera opens its door, in metres.
const DOOR_NEAR: f32 = 2.5;

/// The scene's doors as the player plays them.
#[derive(Default)]
struct Doors {
    /// In `Resolved::doors`' order.
    played: Vec<PlayedDoor>,
    /// A was down in the last update.
    a: bool,
    /// A was pressed: the nearest door opens or shuts at the next frame.
    toggle: bool,
}

struct PlayedDoor {
    door: trino_core::Door,
    /// As the scene has it.
    starts: bool,
    wanted: bool,
    near: bool,
}

/// Sum of modification times of everything a scene of the project at `root`
/// depends on: its `files`, which are its own and its parts', and `effects`,
/// which are [`particles::files`].
fn fingerprint(root: &Path, files: &[PathBuf], effects: &[PathBuf]) -> u128 {
    let mtime = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos())
    };
    let named = files.iter().chain(effects);
    let mut sum = named.fold(0, |sum: u128, f| sum.wrapping_add(mtime(f)));
    // (And what the scene's products read, issue #381.)
    let folders = [
        "prefabs",
        "assets/materials",
        "assets/surfaces",
        "assets/anim",
        "assets/foliage",
        "paint",
        "kits",
    ];
    for dir in folders {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    sum = sum.wrapping_add(mtime(&p));
                }
            }
        }
    }
    sum
}

/// The scene at `path`, and the files to look at for a change: a level's parts
/// too, one that is not there yet included.
fn read(path: &Path) -> (Vec<PathBuf>, Result<Scene, String>) {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
    let level = text.and_then(|t| trino_scene::level::Level::open(path, &t));
    let named = |e: String| format!("{}: {e}", path.display());
    match level {
        Err(e) => (vec![path.to_path_buf()], Err(named(e))),
        Ok(level) => {
            let broken = level.parts.iter().find_map(|p| p.broken.clone());
            let scene = |level: trino_scene::level::Level| broken.map_or(Ok(level.flat()), Err);
            (level.files(path), scene(level).map_err(named))
        }
    }
}

/// The files [`read`] will say, by the level's own alone: a level that is
/// opened with its list is read once.
fn listed(path: &Path) -> Vec<PathBuf> {
    let own = path.to_path_buf();
    let levels = trino_scene::level::parts_of(std::slice::from_ref(&own));
    let parts = levels.into_iter().flat_map(|(_, parts)| parts);
    std::iter::once(own).chain(parts).collect()
}

/// How a scene is read: [`read`], but for a test that saves in the middle.
type Read<'a> = &'a dyn Fn(&Path) -> (Vec<PathBuf>, Result<Scene, String>);

/// What `read` gives, with what `stamp` says of its files from before they were
/// read: a file saved during the read is a change still to come. `known` is the
/// list as it was; a level that names other parts now is read again under its
/// new one.
fn read_stamped(
    path: &Path,
    known: &[PathBuf],
    stamp: &dyn Fn(&[PathBuf]) -> u128,
    read: Read,
) -> (u128, Vec<PathBuf>, Result<Scene, String>) {
    let mut files = known.to_vec();
    let mut tries = 4;
    loop {
        let before = stamp(&files);
        let (now, scene) = read(path);
        if now == files {
            return (before, now, scene);
        }
        tries -= 1;
        if tries == 0 {
            // A list that changes at every look: no stamp, so the next look reads.
            return (0, now, scene);
        }
        files = now;
    }
}

/// Materials + prefabs + what the baked models tell a scene: their boxes (for
/// `Auto` colliders), submesh counts (for a model's `materials`) and levels
/// of detail (for `lod: Auto`), and the baked impostors.
///
/// `facts` are the player's for its whole run: they cost a bake of every model,
/// and a model edited meanwhile needs a restart anyway.
fn load_library(root: &Path, facts: &ModelFacts) -> Library {
    let mut lib = Library::load(root);
    facts.clone().fill(&mut lib);
    lib.impostors = trino_asset_pipeline::impostor::baked(&root.join("assets"));
    lib
}

impl ScenePlayer {
    /// The scene at `path`, of the project in the working folder. What its
    /// environment fields ask for is made from the bake: call
    /// [`make_products`](Self::make_products) once the assets are baked.
    pub fn load(path: PathBuf) -> Result<Self, String> {
        Self::load_with(Path::new(""), path, &read)
    }

    /// A scene of a project already baked.
    #[cfg(test)]
    fn load_in(root: &Path, path: PathBuf) -> Result<Self, String> {
        let mut player = Self::load_with(root, path, &read)?;
        player.make_products();
        Ok(player)
    }

    fn load_with(root: &Path, path: PathBuf, read: Read) -> Result<Self, String> {
        let effect_files = particles::files(&root.join("assets"));
        // (Before they are read: what changes meanwhile is read again.)
        let stamp = |files: &[PathBuf]| fingerprint(root, files, &effect_files);
        let (stamp, files, scene) = read_stamped(&path, &listed(&path), &stamp, read);
        let scene = scene?;
        let platform = match trino_runner_pc::profile_from_env() {
            trino_platform_pc::SimProfile::Native => Target::Pc,
            trino_platform_pc::SimProfile::N64 => Target::N64,
            trino_platform_pc::SimProfile::N3ds => Target::N3ds,
            trino_platform_pc::SimProfile::Web => Target::Web,
        };
        // (The meshes it draws are the PC's, a simulated console's too.)
        let facts = trino_asset_pipeline::manifest_model_facts(&root.join("assets"));
        let lib = load_library(root, &facts);
        for e in &lib.errors {
            eprintln!("library: {e}");
        }
        let c = scene.environment.camera;
        let d = Vec3::new(
            c.eye[0] - c.target[0],
            c.eye[1] - c.target[1],
            c.eye[2] - c.target[2],
        );
        let dist = d.dot(d).sqrt().max(1.0);
        let mut player = ScenePlayer {
            root: root.to_path_buf(),
            files,
            path,
            stamp,
            effect_files,
            yaw: d.x.atan2(-d.z),
            pitch: (d.y / dist).clamp(-1.0, 1.0).asin(),
            dist,
            target: Vec3::new(c.target[0], c.target[1], c.target[2]),
            fov: c.fov.to_radians(),
            scene,
            lib,
            // The simulated console's variants (`TRINO_SIM`; `n64x` and
            // `3dsnew` its expanded tier's, issue #54).
            platform: platform.with_tier(trino_runner_pc::tier_from_env()),
            facts,
            time: 0.0,
            last_check: Instant::now(),
            graphs: trino_asset_pipeline::anim_graph::GraphPlayback::new(&root.join(".")),
            pending: 0.0,
            reported: Vec::new(),
            products: None,
            uploads: Vec::new(),
            masks: Vec::new(),
            registered: Vec::new(),
            gone: Vec::new(),
            access: trino_core::access::AccessSettings::default(),
            access_data: trino_core::access::AccessBlob::default(),
            lamps: trino_core::LightPicker::new(),
            levels: Vec::new(),
            effects: EffectPlayback::default(),
            defs: particles::load_all(&root.join("assets")),
            through: None,
            select: false,
            particle_scale: 1.0,
            quality: QualitySettings::HIGH,
            groups: SceneGroups::default(),
            doors: Doors::default(),
        };
        player.report();
        Ok(player)
    }

    /// Make what the scene's environment fields ask for, from the PC bake:
    /// after every bake, the first of a project included.
    pub fn make_products(&mut self) {
        self.masks = Vec::new();
        self.build_products();
        let now: Vec<u32> = self.masks.iter().map(|m| m.0).collect();
        self.gone.append(&mut self.registered);
        self.gone.retain(|id| !now.contains(id));
        self.registered = now;
    }

    fn build_products(&mut self) {
        self.products = None;
        let resolved = resolve_for(&self.scene, &self.lib, 0.0, self.platform);
        if !products::wanted(&resolved) {
            return;
        }
        let manifest = Manifest::load(&self.root.join("assets/manifest.toml"));
        let meshes = DirMeshes::read(&self.root.join("target/assets/pc"), &self.root);
        let (manifest, meshes) = match (manifest, meshes) {
            (Ok(manifest), Ok(meshes)) => (manifest, meshes),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("scene: products not made: {e}");
                return;
            }
        };
        let path = self.path.strip_prefix(&self.root).unwrap_or(&self.path);
        let file = path.to_string_lossy();
        let req = Request {
            scene: products::scene_name(&manifest, &file),
            target: self.platform,
            lib: &self.lib,
            manifest: &manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        let made = products::generate(&resolved, &req);
        for p in &made.problems {
            eprintln!("scene: {}", p.message);
        }
        self.uploads = made.models.iter().map(|m| (m.id, m.tmdl.clone())).collect();
        self.masks = (made.blobs.iter())
            .filter(|b| b.format == "TPNM")
            .map(|b| (b.id, b.bytes.clone()))
            .collect();
        // The plants of its foliage are drawn by no item: their meshes too.
        let plants: std::collections::BTreeSet<u32> = made
            .blobs
            .iter()
            .filter(|b| b.format == "TFOL")
            .filter_map(|b| Foliage::parse(&b.bytes).ok())
            .flat_map(|f| f.models().map(|m| m.0).collect::<Vec<_>>())
            .collect();
        for name in manifest.models.keys() {
            let logical = format!("models/{name}");
            let id = trino_core::asset_id(&logical);
            if plants.contains(&id)
                && let Some(tmdl) = meshes.tmdl(&logical)
            {
                self.uploads.push((ModelId(id), tmdl.into_owned()));
            }
        }
        self.products = made.problems.is_empty().then_some(made);
    }

    /// The meshes the renderer is to register before the next frame.
    /// What this level's frames draw with, to ask `Renderer::precompile` for
    /// when its load starts (a recap holds for it,
    /// `StoryPlayer::set_hold`). Plain `EVERYTHING` leaves the linear tier
    /// and the post stack's 32 bits to the first frame that needs them.
    pub fn precompile_request(&self) -> PrecompileRequest {
        let env = &self.scene.environment;
        let mut request = PrecompileRequest::EVERYTHING.with_surfaces();
        if let Some(light) = env.core_linear_light() {
            request = request.with_linear(LinearPasses::of(&light));
        }
        if let Some(blend) = env.core_linear_blend() {
            request = request.with_linear_blend(blend);
        }
        // (One map, or a scene without shadows, draws no cascades' passes.)
        if env.shadows.as_ref().is_some_and(|s| s.cascades != 1) {
            request = request.with_cascades();
        }
        if let Some(post) = env.core_post() {
            request = request.with_precision(post.precision);
        }
        request
    }

    /// Ask `r` to build what this level draws with, as its load starts. Its
    /// surfaces are shown first: a renderer builds the parallax march for a
    /// level that has one, and would learn it in the first frame that draws it.
    pub fn warm_up(&self, r: &mut dyn Renderer) -> trino_core::PrecompileStatus {
        resolve_for(&self.scene, &self.lib, 0.0, self.platform).name_surfaces(r);
        r.precompile(&self.precompile_request())
    }

    pub fn take_uploads(&mut self) -> Vec<(ModelId, Vec<u8>)> {
        std::mem::take(&mut self.uploads)
    }

    /// The painted masks no item draws any more.
    pub fn take_gone_masks(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.gone)
    }

    /// The painted masks the renderer is to register before the next frame.
    pub fn take_masks(&mut self) -> Vec<(u32, Vec<u8>)> {
        std::mem::take(&mut self.masks)
    }

    pub fn title(&self) -> String {
        format!("Trino — scene: {}", self.scene.name)
    }

    fn report(&self) {
        for w in resolve_for(&self.scene, &self.lib, 0.0, self.platform).warnings {
            eprintln!("scene: {w}");
        }
    }

    fn maybe_reload(&mut self) {
        if self.last_check.elapsed().as_secs_f32() < 0.4 {
            return;
        }
        self.last_check = Instant::now();
        self.look(&read);
    }

    /// Read the scene again if a file it depends on changed.
    fn look(&mut self, read: Read) {
        if fingerprint(&self.root, &self.files, &self.effect_files) == self.stamp {
            return;
        }
        // (The manifest may name others now.)
        self.effect_files = particles::files(&self.root.join("assets"));
        let stamp = |files: &[PathBuf]| fingerprint(&self.root, files, &self.effect_files);
        let (stamp, files, scene) = read_stamped(&self.path, &self.files, &stamp, read);
        self.stamp = stamp;
        self.files = files;
        match scene {
            Ok(scene) => {
                self.scene = scene;
                self.lib = load_library(&self.root, &self.facts);
                self.graphs.clear();
                self.reported.clear();
                self.effects.clear();
                self.groups.stale = true;
                self.groups.view = None;
                self.doors.played.clear();
                self.defs = particles::load_all(&self.root.join("assets"));
                // A light's id is its place in the scene, which just changed.
                self.lamps.clear();
                self.levels.clear();
                println!("scene reloaded ({})", self.path.display());
                self.report();
                self.make_products();
            }
            Err(e) => eprintln!("scene reload failed (keeping the old one): {e}"),
        }
    }

    pub fn update(&mut self, input: &InputState, dt: f32) {
        self.maybe_reload();
        self.time += dt;
        self.pending += dt;
        let mut d = input.stick;
        for (b, v) in [
            (Button::DpadLeft, Vec2::new(-1.0, 0.0)),
            (Button::DpadRight, Vec2::new(1.0, 0.0)),
            (Button::DpadUp, Vec2::new(0.0, 1.0)),
            (Button::DpadDown, Vec2::new(0.0, -1.0)),
        ] {
            if input.is_down(b) {
                d += v;
            }
        }
        let select = input.is_down(Button::Select);
        if select && !std::mem::replace(&mut self.select, select) {
            self.through = Some(self.through.map_or(0, |i| i + 1));
            // (Another view: the lamps of the last one do not fade in it.)
            self.lamps.clear();
            self.levels.clear();
        }
        self.select = select;
        let a = input.is_down(Button::A);
        self.doors.toggle |= a && !self.doors.a;
        self.doors.a = a;
        self.yaw += d.x * 1.6 * dt;
        self.pitch = (self.pitch + d.y * dt).clamp(-0.2, 1.45);
        if input.is_down(Button::L) {
            self.dist = (self.dist * (1.0 + dt)).min(200.0);
        }
        if input.is_down(Button::R) {
            self.dist = (self.dist * (1.0 - dt)).max(1.5);
        }
    }

    /// The player's accessibility settings, the quality's particles and the
    /// project's `access/data` blob, read from `platform` each frame.
    pub fn set_access(&mut self, platform: &dyn trino_core::Platform) {
        self.access = platform.access();
        // (A console has no presets: the one simulated plays its own caps.)
        self.particle_scale = match self.platform.base() {
            Target::N64 | Target::N3ds => 1.0,
            _ => platform.quality().particle_scale,
        };
        self.quality = platform.quality();
        self.access_data.get(platform);
    }

    /// Ask `platform` for the scene's asset groups: before the host's group
    /// loader runs, once a frame.
    pub fn stream_groups(&mut self, platform: &mut dyn trino_core::Platform) {
        if std::mem::take(&mut self.groups.stale) {
            self.read_groups(platform);
        }
        if let Some((cells, visible, eye)) = &self.groups.view {
            self.groups.cells.stream_at(platform, cells, *visible, *eye);
        }
        self.groups.loaded = self.groups.cells.ready_cells(platform, u64::MAX);
    }

    /// Take the scene's groups as it is now: load what it requires, and let
    /// go of what only the scene before named.
    fn read_groups(&mut self, platform: &mut dyn trino_core::Platform) {
        let required: Vec<GroupId> = self
            .scene
            .requires
            .iter()
            .filter(|g| g.as_str() != "boot")
            .map(|g| GroupId::from_name(g))
            .collect();
        let named = resolve_for(&self.scene, &self.lib, 0.0, self.platform).cell_groups;
        let old = std::mem::replace(&mut self.groups.required, required);
        if named != self.groups.named || old != self.groups.required {
            self.groups.cells.release(platform);
            self.groups.cells = CellGroups::new(LINGER);
            for (cell, groups) in named.iter().enumerate() {
                for g in groups {
                    let id = GroupId::from_name(g);
                    // (A required group is no cell's to unload.)
                    if !self.groups.required.contains(&id) && !self.groups.cells.add(cell as u8, id)
                    {
                        eprintln!("scene: cell {cell}: group `{g}` past 64 groups, not loaded");
                    }
                }
            }
            self.groups.named = named;
        }
        for g in old {
            if !self.groups.required.contains(&g) {
                platform.unload_group(g);
            }
        }
        for &g in &self.groups.required {
            platform.load_group(g);
        }
    }

    pub fn render(&mut self, r: &mut dyn Renderer) {
        let env = &self.scene.environment;
        let c = env.clear;
        r.begin_frame(Color::rgb(c[0], c[1], c[2]));
        // Stereo 3D (the 3DS profile's preview, TRINO_STEREO): before any
        // top-screen draw.
        r.set_stereo(env.core_stereo().as_ref());
        r.set_wind(self.time, env.core_wind().as_ref());
        let cp = self.pitch.cos();
        let camera = Camera3 {
            eye: self.target
                + Vec3::new(cp * self.yaw.sin(), self.pitch.sin(), -cp * self.yaw.cos())
                    * self.dist,
            target: self.target,
            fov_y: self.fov,
            ..Camera3::DEFAULT
        };
        let mut resolved = resolve_for(&self.scene, &self.lib, self.time, self.platform);
        // What each item draws over its model (issue #372).
        let masks = match &self.products {
            Some(made) => products::apply_with_masks(&mut resolved, made),
            None => Vec::new(),
        };
        // Through one of the scene's own cameras (issue #339).
        if self
            .through
            .is_some_and(|i| i >= resolved.cameras().count())
        {
            self.through = None;
        }
        let through = self.through.and_then(|i| {
            let (item, view) = resolved.cameras().nth(i)?;
            Some((item.clone(), view))
        });
        let camera = through
            .as_ref()
            .map_or(camera, |(item, view)| view.at(&item.matrix));
        r.set_camera(&camera);
        let dt = std::mem::take(&mut self.pending);
        // The doors, then what is seen through them (issue #377).
        let mut cells = resolved.cells();
        let loaded = self.groups.loaded;
        self.doors
            .play(&resolved, &mut cells, camera.eye, dt, loaded);
        // The room the camera is in (a cell's `environment`).
        let room = resolved.env_in(&cells, &env.cell_env(), camera.eye, 1.0);
        r.set_light(&trino_core::Light {
            ambient: room.ambient,
            ambient_color: room.ambient_color,
            fog: room.fog,
            ..env.core_light()
        });
        r.set_ambient_occlusion(env.core_ao().as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        // Graph-animated entities: their pose, carried by their root motion.
        for e in self.graphs.step(&mut resolved.items, dt) {
            if !self.reported.contains(&e) {
                eprintln!("anim graph: {e}");
                self.reported.push(e);
            }
        }
        // Post-processing (issue #64): the PC runs the stack, the console
        // profiles draw their bake's grading and the glows.
        // A room's exposure is in stops over the scene's.
        let post = if room.exposure != 0.0 {
            let mut post = resolved.post.unwrap_or_default();
            post.exposure *= room.exposure.exp2();
            Some(post)
        } else {
            resolved.post
        };
        r.set_post(post.as_ref());
        // Shadows (ADR 0025): the target's tier, onto the scene's receivers.
        r.set_shadows(resolved.shadows.as_ref());
        r.set_shadow_receivers(&resolved.receivers());
        // A liquid's clock (ADR 0073).
        if resolved.items.iter().any(|i| i.liquid.is_some()) {
            r.set_water(self.time, &[]);
        }
        let caps = r.caps();
        let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
        let visible = match resolved.items.iter().any(|i| i.vis.is_some()) {
            true => cells.visible(&camera, screen),
            false => u64::MAX,
        };
        if !self.groups.cells.groups().is_empty() {
            self.groups.view = Some((Box::new(cells), visible, camera.eye));
        }
        let view = trino_core::LightView::new(&camera, screen);
        let sources = resolved.light_sources(visible);
        self.lamps.pick(&view, caps, dt, sources);
        self.lamps.apply(r);
        // The quality preset's LOD bias (#55) moves the LOD starts, and the
        // picture's size and lens those of `lod: Auto` (ADR 0132).
        let scales = (r.lod_bias(), r.lod_view());
        let fades = r.set_lod_fade(None);
        let fresh = trino_core::LodState::NEW;
        self.levels.resize(resolved.items.len(), fresh);
        for (index, (item, level)) in resolved.items.iter().zip(&mut self.levels).enumerate() {
            // A doorway's `stand_in` shows while its door is covered.
            let covered = || {
                let mut doors = resolved.doors.iter().zip(&self.doors.played);
                doors.any(|(d, p)| d.item as usize == index && p.door.covered())
            };
            let open_leaf = resolved
                .leaf_of(item)
                .is_some_and(|d| self.doors.played[d].door.amount() >= 0.5);
            if !trino_core::vis::in_view(item.cell, visible)
                || (item.stand_in() && !covered())
                || open_leaf
                || through
                    .as_ref()
                    .is_some_and(|(from, view)| !item.shown_by(from, view, &self.lib.model_bounds))
            {
                *level = fresh;
                continue;
            }
            let now = item.lod_step(Some((level, dt)), camera.eye, scales, fades);
            let access =
                trino_core::NodeAccess::new(self.access_data.data(), &self.access, Some(&camera));
            let params = item.params_for(&access);
            // (The mask has a part for each mesh the item draws, its levels of
            // detail too.)
            r.set_draw_mask(masks.get(index).copied().flatten());
            item.draw_lod(r, &now, &item.matrix, camera.eye, &params, &access);
            r.set_draw_mask(None);
            if let Some(g) = &item.glow {
                trino_core::draw_glow(r, g, item.matrix.transform_point(Vec3::ZERO));
            }
        }
        // The scene's plants (issue #374).
        let plants = FoliageView::with_quality(camera.eye, &self.quality);
        let seen = resolved.plants_seen(visible);
        for blob in self.products.iter().filter(|_| seen).flat_map(|p| &p.blobs) {
            if blob.format == "TFOL"
                && let Ok(foliage) = Foliage::parse(&blob.bytes)
            {
                foliage.draw(r, &plants);
            }
        }
        // The entities' effects (issue #339), after what they stand in.
        let items = &resolved.items;
        let seen = (camera.eye, self.particle_scale);
        for e in self
            .effects
            .step(&self.defs, items, self.platform, seen, dt)
        {
            if !self.reported.contains(&e) {
                eprintln!("scene: {e}");
                self.reported.push(e);
            }
        }
        self.effects.draw(r);
        for item in &resolved.items {
            if let Some(s) = &item.sprite {
                let t = s.tint;
                r.draw_sprite(
                    SpriteId(s.id.0),
                    Vec2::new(s.pos[0], s.pos[1]),
                    &SpriteParams {
                        scale: Vec2::new(s.scale[0], s.scale[1]),
                        rotation: s.rotation,
                        tint: Color::rgba(t[0], t[1], t[2], t[3]),
                        flip_x: s.flip_x,
                        flip_y: s.flip_y,
                        ..SpriteParams::DEFAULT
                    },
                );
            }
        }
        r.end_frame();
    }
}

impl Doors {
    /// Open and shut the scene's doors, by the camera's nearness and by A,
    /// and set `cells` as they stand. One waits for its rooms to be among
    /// the `loaded` cells, as in a game.
    fn play(
        &mut self,
        resolved: &trino_scene::Resolved,
        cells: &mut trino_core::Cells<256>,
        eye: Vec3,
        dt: f32,
        loaded: u64,
    ) {
        if self.played.len() != resolved.doors.len() {
            let played = resolved.doors.iter().map(|d| {
                let starts = cells.open(d.portal) > 0.0;
                PlayedDoor {
                    door: trino_core::Door::new(d.portal, starts, d.limit),
                    starts,
                    wanted: starts,
                    near: false,
                }
            });
            self.played = played.collect();
        }
        let far = |d: &trino_core::DoorDef| {
            let to = resolved.items[d.item as usize]
                .matrix
                .transform_point(Vec3::ZERO)
                - eye;
            to.dot(to)
        };
        for (def, played) in resolved.doors.iter().zip(&mut self.played) {
            let near = far(def) < DOOR_NEAR * DOOR_NEAR;
            if near != played.near {
                played.near = near;
                played.wanted = near || played.starts;
            }
        }
        if std::mem::take(&mut self.toggle) {
            let doors = resolved.doors.iter().enumerate();
            if let Some((i, _)) = doors.min_by(|a, b| far(a.1).total_cmp(&far(b.1))) {
                self.played[i].wanted ^= true;
            }
        }
        for played in &mut self.played {
            played.door.ask(played.wanted);
            played.door.update_loaded(dt, cells, loaded);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::{Caps, LocalLight, Material, ModelId, ModelParams, Transform3};
    use trino_platform_pc::{PcRenderer, SimProfile};

    /// What reaches a renderer: the camera, the models, the billboards' sizes
    /// and the lamps.
    struct Seen {
        caps: Caps,
        eye: Vec3,
        fov: f32,
        models: usize,
        billboards: Vec<f32>,
        lamps: Vec<LocalLight>,
        /// The painted mask set now, and the one each model was drawn with.
        mask: Option<u32>,
        masks: Vec<Option<u32>>,
    }

    impl Default for Seen {
        fn default() -> Self {
            Seen {
                caps: Caps::PC,
                eye: Vec3::ZERO,
                fov: 0.0,
                models: 0,
                billboards: Vec::new(),
                lamps: Vec::new(),
                mask: None,
                masks: Vec::new(),
            }
        }
    }

    impl Renderer for Seen {
        fn caps(&self) -> &Caps {
            &self.caps
        }
        fn begin_frame(&mut self, _: Color) {
            let caps = self.caps;
            *self = Seen {
                caps,
                ..Seen::default()
            };
        }
        fn set_camera(&mut self, c: &Camera3) {
            (self.eye, self.fov) = (c.eye, c.fov_y);
        }
        fn set_local_lights(&mut self, lights: &[LocalLight]) {
            self.lamps = lights.to_vec();
        }
        fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
        fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
            self.models += 1;
            self.masks.push(self.mask);
        }
        fn set_draw_mask(&mut self, mask: Option<u32>) {
            self.mask = mask;
        }
        fn draw_billboard(&mut self, _: SpriteId, _: Vec3, p: &trino_core::BillboardParams) {
            self.billboards.push(p.size.x);
        }
        fn end_frame(&mut self) {}
    }

    const DT: f32 = 1.0 / 30.0;

    /// One frame, with Select down or up.
    fn frame(p: &mut ScenePlayer, r: &mut Seen, held: bool) {
        let mut input = InputState::default();
        input.set(Button::Select, held);
        p.update(&input, DT);
        p.render(r);
    }

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// An empty project of the test `name`'s own.
    fn project(name: &str) -> PathBuf {
        let root = repo().join("target/test-projects/scene-player").join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// Write `file`, each time later than the last as its date says.
    fn write(root: &Path, file: &str, text: &str) {
        static AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let later = AT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let date = SystemTime::now() + std::time::Duration::from_secs(later * 10);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(date).unwrap();
    }

    /// The camp of issue #339: its fire burns, Select goes through its two
    /// cameras and back, and the lookout leaves out what is past its `far`.
    #[test]
    fn the_player_plays_effects_and_shows_the_scenes_cameras() {
        let repo = repo();
        let mut p = ScenePlayer::load_in(&repo, repo.join("scenes/camp.scene.ron")).unwrap();
        let mut r = Seen::default();
        let mut frame = |p: &mut ScenePlayer, held: bool| {
            frame(p, &mut r, held);
            let fov = r.fov.to_degrees().round();
            (r.eye, fov, r.models, r.billboards.len())
        };
        let first = frame(&mut p, false);
        for _ in 0..45 {
            frame(&mut p, false);
        }
        let (orbit, _, all, fire) = frame(&mut p, false);
        assert!(fire > 20 && fire > first.3 + 10, "{fire} after {first:?}");

        let lookout = frame(&mut p, true);
        assert_eq!((lookout.0, lookout.1), (Vec3::new(0.0, 4.5, -5.0), 50.0));
        assert!(lookout.2 < all, "{} of {all}", lookout.2);
        // Held is one press.
        assert_eq!(frame(&mut p, true).0, lookout.0);
        frame(&mut p, false);
        let seat = frame(&mut p, true);
        assert_ne!(seat.0, lookout.0);
        assert_eq!(seat.2, all, "it says no `far`");
        frame(&mut p, false);
        assert_eq!(frame(&mut p, true).0, orbit, "and back to the orbit");

        // The preset's share of the particles, on what has presets.
        #[derive(Clone, Copy)]
        struct Preset(f32);
        impl trino_core::Platform for Preset {
            fn now_micros(&self) -> u64 {
                0
            }
            fn log(&self, _: &str) {}
            fn quality(&self) -> trino_core::QualitySettings {
                trino_core::QualitySettings {
                    particle_scale: self.0,
                    ..trino_core::QualitySettings::HIGH
                }
            }
        }
        let mut flying = |target: Target, scale: f32| {
            p.platform = target;
            for _ in 0..120 {
                p.set_access(&Preset(scale));
                frame(&mut p, false);
            }
            frame(&mut p, false).3
        };
        for (target, max) in [(Target::Pc, 60), (Target::Web, 60)] {
            let (full, few) = (flying(target, 1.0), flying(target, 0.25));
            assert!((30..=max).contains(&full), "{full} on {target:?}");
            // (One that just died may leave its place empty for some frames.)
            assert!((max / 4 - 3..=max / 4).contains(&few), "{few} of {full}");
        }
        // A simulated console plays its own caps, whatever the PC's preset.
        for (console, least) in [(Target::N64, 20), (Target::N3dsNew, 30)] {
            let own = flying(console, 0.25);
            assert!(own > least, "{own} on {console:?}");
        }
    }

    /// A painted instance's mask (issue #372) reaches the renderer from the
    /// player, and the same ones from the scene's bake.
    #[test]
    fn a_painted_instance_is_drawn_with_its_mask_by_the_player_and_the_bake() {
        use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel, fill};
        use trino_asset_pipeline::products::MeshSource;
        use trino_core::Mat34;
        use trino_core::scene::{BakedScene, NodeAccess, NodeView};

        let root = project("paint");
        write(
            &root,
            "assets/shared/box.prim.ron",
            "(shape: Box(size: (1.0, 1.0, 1.0)), color: (220, 210, 200, 255), pivot: Bottom)",
        );
        write(
            &root,
            "assets/manifest.toml",
            "version = 1\n\n[models.box]\nfile = \"box.prim.ron\"\n",
        );
        let entity = |name: &str, x: f32, art: &str| {
            format!(
                "(name: \"{name}\", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
                 scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/box\")), {art}), "
            )
        };
        let text = format!(
            "(version: 18, name: \"s\", entities: [{}{}{}])",
            entity("plain", -2.0, ""),
            entity("painted", 0.0, "paint: Some(\"paint/s/painted\")"),
            entity("risen", 2.0, "auto_masks: [Wet(below: 2.0)]"),
        );
        write(&root, "s.scene.ron", &text);
        // A project's first run: the scene is read before anything is baked.
        let mut player = ScenePlayer::load_with(&root, root.join("s.scene.ron"), &read).unwrap();
        let out = root.join("target/assets/pc");
        trino_asset_pipeline::bake_all(
            &root.join("assets"),
            trino_asset_pipeline::Platform::Pc,
            &out,
        )
        .unwrap();
        let meshes = DirMeshes::read(&out, &root).unwrap();
        let mesh = PaintMesh::from_tmdl(&meshes.tmdl("models/box").unwrap()).unwrap();
        let mut paint = Paint::new(&mesh);
        let texel = Texel {
            value: 255,
            cover: 255,
        };
        assert!(fill(&mut paint, &mesh, Channel::Dirt, texel, None) > 0);
        std::fs::create_dir_all(root.join("paint/s")).unwrap();
        std::fs::write(root.join("paint/s/painted.tpnt"), paint.write()).unwrap();

        // The PC's own look: a simulated console draws painted model copies.
        player.platform = Target::Pc;
        player.make_products();
        let mut seen = Seen::default();
        frame(&mut player, &mut seen, false);
        let registered: Vec<u32> = player.take_masks().iter().map(|(id, _)| *id).collect();
        assert_eq!(registered.len(), 2);
        let count = |masks: &[Option<u32>]| {
            let mut of: Vec<Option<u32>> = masks.to_vec();
            of.sort();
            of
        };
        let played = count(&seen.masks);
        assert_eq!(played.len(), 3);
        assert_eq!(played[0], None, "the plain box");
        for mask in &played[1..] {
            assert!(registered.contains(&mask.unwrap()), "{played:?}");
        }

        let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
        let lib = trino_scene::Library::default();
        let req = Request {
            scene: "s",
            target: Target::Pc,
            lib: &lib,
            manifest: &manifest,
            meshes: &meshes,
            stages: Stages::ALL,
            cancel: None,
        };
        let (tscn, _) = products::bake_scene(&root, "s.scene.ron", &req, None).unwrap();
        let baked = BakedScene::parse(Box::leak(tscn.into_boxed_slice())).unwrap();
        let mut seen = Seen::default();
        baked.draw(
            &mut seen,
            &NodeView {
                root: &Mat34::IDENTITY,
                time: 0.0,
                eye: Vec3::ZERO,
                visible: u64::MAX,
                access: &NodeAccess::NONE,
            },
        );
        assert_eq!(count(&seen.masks), played, "as the player draws");
    }

    /// The door of issue #377's house: shut, only the street is drawn; A opens
    /// it and shuts it again; the camera near it opens it by itself. A door
    /// standing open leaves its two leaves out.
    #[test]
    fn a_door_opens_by_a_and_by_the_cameras_nearness() {
        let repo = repo();
        let mut p = ScenePlayer::load_in(&repo, repo.join("scenes/door.scene.ron")).unwrap();
        let mut r = Seen::default();
        let mut models = |p: &mut ScenePlayer, a: bool, frames: usize| {
            for _ in 0..frames {
                let mut input = InputState::default();
                input.set(Button::A, a);
                p.update(&input, DT);
                p.render(&mut r);
            }
            r.models
        };
        // Ten of the street's, eleven of the room's.
        let shut = models(&mut p, false, 2);
        assert_eq!(shut, 10);
        // Held is one press: the room, and neither leaf.
        assert_eq!(models(&mut p, true, 30), 19);
        models(&mut p, false, 1);
        models(&mut p, true, 30);
        assert_eq!(models(&mut p, false, 30), shut);

        let (target, dist) = (p.target, p.dist);
        (p.target, p.dist) = (Vec3::new(1.0, 1.1, -0.2), 1.5);
        assert!(models(&mut p, false, 30) > shut, "near it opens");
        (p.target, p.dist) = (target, dist);
        assert_eq!(models(&mut p, false, 30), shut, "and shuts behind");
    }

    /// A door waits, shut, for its room's asset groups as the player streams
    /// them; past its limit it opens all the same, behind its `stand_in`,
    /// which goes once the room is there.
    #[test]
    fn a_door_waits_for_its_rooms_groups() {
        let root = project("door-waits");
        write(&root, "assets/manifest.toml", "version = 1\n");
        write(
            &root,
            "scenes/house.scene.ron",
            r#"(version: 18, name: "house",
                environment: (camera: (eye: (0.0, 1.0, -9.0), target: (0.0, 1.0, 0.0), fov: 60.0)),
                entities: [
                    (name: "street", vis: Some(Cell(size: (40.0, 20.0, 40.0), exterior: true))),
                    (name: "room", transform: (pos: (0.0, 1.5, 3.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        vis: Some(Cell(size: (4.0, 3.0, 4.0))),
                        children: [(name: "table", model: Some((path: "models/table")))]),
                    (name: "door", transform: (pos: (0.0, 1.0, 1.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        model: Some((path: "models/card")),
                        vis: Some(Portal(size: (1.0, 2.0, 0.1), a: "street", b: "room",
                            open: false, stand_in: true, limit: 0.5))),
                ])"#,
        );
        let mut p = ScenePlayer::load_in(&root, root.join("scenes/house.scene.ron")).unwrap();
        let mut r = Seen::default();
        let mut models = |p: &mut ScenePlayer, a: bool, frames: usize| {
            for _ in 0..frames {
                let mut input = InputState::default();
                input.set(Button::A, a);
                p.update(&input, DT);
                p.render(&mut r);
            }
            r.models
        };
        p.groups.loaded = 0;
        assert_eq!(models(&mut p, false, 2), 0);
        assert_eq!(models(&mut p, true, 10), 0, "it waits, shut");
        assert_eq!(models(&mut p, false, 60), 2, "the table and the card");
        p.groups.loaded = u64::MAX;
        assert_eq!(models(&mut p, false, 2), 1, "the table");
        // Shut and asked again with the room there: no wait, no card.
        models(&mut p, true, 1);
        assert_eq!(models(&mut p, false, 60), 0);
        models(&mut p, true, 1);
        assert_eq!(models(&mut p, false, 5), 1);
    }

    /// An effect is read again when its file changes, wherever the manifest has
    /// it, and when the manifest gets another or its file comes at last.
    #[test]
    fn a_change_of_an_effect_shows_while_the_player_runs() {
        let root = project("effects");
        let effect = |size: f32| {
            format!(
                "(version: 1, sprite: \"sprites/dot\", rate: 60.0, life: (0.5, 0.5), \
                 size: ({size:?}, {size:?}))"
            )
        };
        let mut manifest = String::from("version = 1\n");
        let mut declare = |name: &str, file: &str| {
            manifest += &format!("\n[particles.{name}]\nfile = \"{file}\"\n");
            write(&root, "assets/manifest.toml", &manifest);
        };
        declare("fire", "particles/fire.particles.ron");
        declare("spark", "b.particles.ron");
        write(
            &root,
            "assets/shared/particles/fire.particles.ron",
            &effect(1.0),
        );
        write(&root, "assets/shared/b.particles.ron", &effect(2.0));
        let carry = |name: &str| {
            format!("(name: \"{name}\", particles: Some((effect: \"particles/{name}\")))")
        };
        let all = ["fire", "spark", "late"].map(carry).join(", ");
        let scene = format!("(version: 15, name: \"s\", entities: [{all}])");
        write(&root, "scenes/s.scene.ron", &scene);

        let mut p = ScenePlayer::load_in(&root, root.join("scenes/s.scene.ron")).unwrap();
        // The sizes that fly, each once, after the player has looked (it does
        // every 0.4 s) or not.
        let sizes = |p: &mut ScenePlayer, looks: bool| {
            let ago = std::time::Duration::from_secs(if looks { 1 } else { 0 });
            p.last_check = Instant::now() - ago;
            let mut r = Seen::default();
            for _ in 0..5 {
                frame(p, &mut r, false);
            }
            let mut s = r.billboards;
            s.sort_by(f32::total_cmp);
            s.dedup();
            s
        };
        assert_eq!(sizes(&mut p, true), [1.0, 2.0]);
        assert_eq!(p.reported, ["late: no effect `particles/late`"]);
        // Nothing changed: nothing starts again.
        let before = p.effects.len();
        assert_eq!(sizes(&mut p, true), [1.0, 2.0]);
        assert!(p.effects.len() > before, "{before}");

        let fire = "assets/shared/particles/fire.particles.ron";
        write(&root, fire, &effect(3.0));
        assert_eq!(sizes(&mut p, true), [2.0, 3.0]);
        // Outside `particles/`.
        write(&root, "assets/shared/b.particles.ron", &effect(4.0));
        assert_eq!(sizes(&mut p, true), [3.0, 4.0]);
        // The PC's own, over the shared one.
        write(&root, "assets/pc/b.particles.ron", &effect(5.0));
        assert_eq!(sizes(&mut p, true), [3.0, 5.0]);
        // A new one in the manifest, and then its file.
        declare("late", "fx/late.particles.ron");
        assert_eq!(sizes(&mut p, true), [3.0, 5.0]);
        write(&root, "assets/shared/fx/late.particles.ron", &effect(6.0));
        assert_eq!(sizes(&mut p, true), [3.0, 5.0, 6.0]);
        assert_eq!(p.reported, [""; 0]);
    }

    /// Another camera is a cut: its lamps are there from the first frame, not
    /// faded in over those of the view before.
    #[test]
    fn select_does_not_fade_the_lamps_of_the_last_view() {
        let root = project("lamps");
        write(&root, "assets/manifest.toml", "version = 1\n");
        let place = |x: f32| {
            format!(
                "transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))"
            )
        };
        let at = |name: &str, x: f32| {
            format!(
                "(name: \"{name}\", {}, camera: Some(()), children: [(name: \"lamp\", \
                 transform: (pos: (0.0, 0.0, 3.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
                 light: Some((radius: 4.0)))])",
                place(x)
            )
        };
        let scene = format!(
            "(version: 15, name: \"s\", entities: [{}, {}])",
            at("west", -50.0),
            at("east", 50.0)
        );
        write(&root, "scenes/s.scene.ron", &scene);
        let mut p = ScenePlayer::load_in(&root, root.join("scenes/s.scene.ron")).unwrap();
        // One lamp at a time: a view's own takes the place of the last one's.
        let mut r = Seen::default();
        r.caps.max_local_lights = 1;
        for x in [-50.0, 50.0] {
            frame(&mut p, &mut r, true);
            let lit: Vec<_> = r.lamps.iter().map(|l| (l.pos.x, l.intensity)).collect();
            assert_eq!(lit, [(x, 1.0)]);
            frame(&mut p, &mut r, false);
        }
    }

    /// Issue #340: a level of ten thousand entities is played whole, whatever
    /// depth they are at: rows, cells in them and parts in the cells, with one
    /// to four blocks of data, as the editor's own test makes them. (The model
    /// is not loaded, so that each entity is one draw counted as such.)
    #[test]
    fn a_level_of_ten_thousand_is_played_whole() {
        let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
            Ok(r) => r,
            Err(e) => {
                assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
                eprintln!("skipping: {e}");
                return;
            }
        };
        let entity = |name: String, x: usize, blocks: usize, children: &[String]| {
            let block =
                |k: usize| format!("(kind: \"k{k}\", fields: [(key: \"n\", value: I32({k}))])");
            let blocks: Vec<_> = (0..blocks).map(block).collect();
            format!(
                "(name: \"{name}\", model: Some((path: \"models/none\")), blocks: [{}], \
                 transform: (pos: ({x}, 0, 0), rot: (0, 0, 0), scale: (1, 1, 1)), \
                 children: [{}])",
                blocks.join(", "),
                children.join(", ")
            )
        };
        let parts: Vec<_> = (0..4)
            .map(|k| entity(format!("p{k}"), k, k + 1, &[]))
            .collect();
        let cells: Vec<_> = (0..100)
            .map(|k| entity(format!("c{k}"), 3 * k, 1, &parts))
            .collect();
        let rows: Vec<_> = (0..20)
            .map(|k| entity(format!("r{k}"), 0, 1, &cells))
            .collect();
        let text = format!(
            "(version: 16, name: \"level\", entities: [{}])",
            rows.join(", ")
        );
        let file = std::env::temp_dir().join(format!("trino-level-{}.ron", std::process::id()));
        std::fs::write(&file, text).unwrap();
        let player = ScenePlayer::load(file.clone());
        std::fs::remove_file(&file).unwrap();
        let mut player = player.unwrap();
        let mut blocks = [0; 5];
        player.scene.walk(|_, e| blocks[e.blocks().count()] += 1);
        assert_eq!(blocks, [0, 20 + 2 * 2_000, 2_000, 2_000, 2_000]);
        player.render(&mut r);
        assert_eq!(r.stats().not_loaded, 20 * (1 + 100 * (1 + 4)));
    }

    /// Issue #337: a level in several files plays whole, and a save of any of
    /// them reloads it.
    #[test]
    fn a_level_reloads_when_one_of_its_parts_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            // (Each save at a time of its own: a disk may count in milliseconds.)
            std::thread::sleep(std::time::Duration::from_millis(20));
            let path = dir.path().join(format!("{name}.scene.ron"));
            std::fs::write(&path, text).unwrap();
            path
        };
        let level = r#"(version: 17, name: "l", parts: ["a", "b"], entities: [(name: "own")])"#;
        let level = file("l", level);
        file(
            "a",
            r#"(version: 11, name: "a", entities: [(name: "one")])"#,
        );
        // Not there yet: said, and no player.
        assert!(ScenePlayer::load_in(dir.path(), level.clone()).is_err());
        let b = file(
            "b",
            r#"(version: 11, name: "b", entities: [(name: "two")])"#,
        );
        let mut p = ScenePlayer::load_in(dir.path(), level).unwrap();
        let names = |p: &ScenePlayer| -> Vec<String> {
            p.scene.entities.iter().map(|e| e.name.clone()).collect()
        };
        assert_eq!(names(&p), ["own", "one", "two"]);

        let look = |p: &mut ScenePlayer| {
            p.last_check = Instant::now() - std::time::Duration::from_secs(1);
            p.maybe_reload();
            names(p)
        };
        file(
            "b",
            r#"(version: 11, name: "b", entities: [(name: "two"), (name: "three")])"#,
        );
        assert_eq!(look(&mut p), ["own", "one", "two", "three"]);
        // Gone, the old one stays; back again, it is read.
        std::fs::remove_file(&b).unwrap();
        assert_eq!(look(&mut p).len(), 4);
        file(
            "b",
            r#"(version: 11, name: "b", entities: [(name: "four")])"#,
        );
        assert_eq!(look(&mut p), ["own", "one", "four"]);

        // A part the level names only now is looked at from then on.
        let c = |entity: &str| {
            let text = format!(r#"(version: 11, name: "c", entities: [(name: "{entity}")])"#);
            file("c", &text)
        };
        c("five");
        file(
            "l",
            r#"(version: 17, name: "l", parts: ["a", "c"], entities: [(name: "own")])"#,
        );
        assert_eq!(look(&mut p), ["own", "one", "five"]);
        // (And no more than once a save: this look has nothing to read.)
        p.scene.name = "as it was".into();
        look(&mut p);
        assert_eq!(p.scene.name, "as it was");
        c("six");
        assert_eq!(look(&mut p), ["own", "one", "six"]);
    }

    /// The stamp is from before the read: a part saved after it was read and
    /// before the player is done is seen at the next look.
    #[test]
    fn a_part_saved_during_the_read_is_a_change_still_to_come() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(format!("{name}.scene.ron"));
            std::fs::write(&path, text).unwrap();
            path
        };
        let part = |entity: &str| {
            let text = format!(r#"(version: 11, name: "a", entities: [(name: "{entity}")])"#);
            write("a", &text)
        };
        let level = write(
            "l",
            r#"(version: 17, name: "l", parts: ["a"], entities: [])"#,
        );
        let a = part("one");
        let both = [level.clone(), a];
        let reads = std::cell::Cell::new(0);
        // As the player starts: with the list the level's own file has.
        assert_eq!(listed(&level), both);
        let stamp_of = |files: &[PathBuf]| fingerprint(dir.path(), files, &[]);
        let (stamp, files, scene) = read_stamped(&level, &listed(&level), &stamp_of, &|path| {
            let got = read(path);
            reads.set(reads.get() + 1);
            std::thread::sleep(std::time::Duration::from_millis(20));
            part("two");
            got
        });
        assert_eq!(files, both);
        assert_eq!(reads.get(), 1, "a list that is right is read once");
        assert_eq!(scene.unwrap().entities[0].name, "one");
        assert_ne!(stamp, stamp_of(&files), "the save is still to come");
        // Under the list of before, once more under the new one.
        let old = std::slice::from_ref(&level);
        let (_, files, scene) = read_stamped(&level, old, &stamp_of, &|path| {
            reads.set(reads.get() + 1);
            read(path)
        });
        assert_eq!((files.as_slice(), reads.get()), (&both[..], 3));
        assert_eq!(scene.unwrap().entities[0].name, "two");

        // A list that never settles ends, and is read again at the next look.
        let turn = std::cell::Cell::new(0);
        let (stamp, files, _) = read_stamped(&level, &[], &stamp_of, &|_| {
            turn.set(turn.get() + 1);
            (
                vec![PathBuf::from(turn.get().to_string())],
                Err(String::new()),
            )
        });
        assert_eq!((stamp, turn.get()), (0, 4));
        assert_eq!(files, [PathBuf::from("4")]);
    }

    /// A save that lands while the player reads, as it opens and as it looks
    /// again, is on the screen after the next look. The save is made inside the
    /// read, after the file was read, and its time is set: no clock decides.
    #[test]
    fn a_save_during_the_players_read_is_seen_at_the_next_look() {
        let dir = tempfile::tempdir().unwrap();
        let level = dir.path().join("l.scene.ron");
        let text = r#"(version: 17, name: "l", parts: ["a"], entities: [])"#;
        std::fs::write(&level, text).unwrap();
        let saves = std::cell::Cell::new(0);
        let save = |entity: &str| {
            let path = dir.path().join("a.scene.ron");
            let text = format!(r#"(version: 11, name: "a", entities: [(name: "{entity}")])"#);
            std::fs::write(&path, text).unwrap();
            saves.set(saves.get() + 1);
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(saves.get());
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(at).unwrap();
        };
        let name = |p: &ScenePlayer| p.scene.entities[0].name.clone();
        let then = |entity: &'static str| {
            move |path: &Path| {
                let got = read(path);
                save(entity);
                got
            }
        };
        save("one");
        let mut p = ScenePlayer::load_with(dir.path(), level, &then("two")).unwrap();
        assert_eq!(name(&p), "one", "what was read");
        p.look(&then("three"));
        assert_eq!(name(&p), "two", "saved while it opened");
        p.look(&read);
        assert_eq!(name(&p), "three", "saved while it looked");
        // Nothing was saved since: nothing is read.
        p.look(&|_: &Path| panic!("read again"));
        // Nor is a save that does not load, after the look that says it.
        let reads = std::cell::Cell::new(0);
        let count = |path: &Path| {
            reads.set(reads.get() + 1);
            read(path)
        };
        save("four\" name: \"");
        for _ in 0..3 {
            p.look(&count);
        }
        assert_eq!((name(&p).as_str(), reads.get()), ("three", 1));
        save("five");
        p.look(&count);
        assert_eq!((name(&p).as_str(), reads.get()), ("five", 2));
    }

    #[test]
    fn what_the_scenes_products_read_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = || fingerprint(dir.path(), &[], &[]);
        for file in [
            "paint/a.tpnt",
            "kits/a.kit.ron",
            "assets/foliage/a.foliage.ron",
            "assets/surfaces/town.palette.ron",
        ] {
            let before = stamp();
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
            assert_ne!(stamp(), before, "{file}");
        }
    }

    /// Issue #381: the player never loaded a scene's asset groups, so a
    /// grouped model drew nothing in it. What the scene requires is loaded,
    /// and its cells' groups as they come into view.
    #[test]
    fn a_grouped_model_draws_in_the_player() {
        use trino_core::{GroupId, LoadState, Platform as _};
        use trino_platform_pc::{PcAudio, PcPlatform};

        let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
            return; // no GPU here
        };
        let root = project("groups");
        write(
            &root,
            "assets/manifest.toml",
            "version = 1\n[groups.level]\n[groups.room]\n\
             [models.box]\nfile = \"models/box.prim.ron\"\ngroups = [\"level\"]\n\
             [models.ball]\nfile = \"models/ball.prim.ron\"\ngroups = [\"room\"]\n",
        );
        write(
            &root,
            "assets/shared/models/box.prim.ron",
            "(shape: Box(size: (1.0, 1.0, 1.0)))",
        );
        write(
            &root,
            "assets/shared/models/ball.prim.ron",
            "(shape: Sphere(radius: 0.5))",
        );
        let scene = |requires: &str| {
            format!(
                r#"(version: 11, name: "rooms", requires: {requires},
                environment: (camera: (eye: (0.0, 1.0, -6.0), target: (0.0, 0.0, 0.0), fov: 60.0)),
                entities: [
                    (name: "crate", transform: (pos: (-1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                        model: Some((path: "models/box"))),
                    (name: "room", vis: Some(Cell(size: (20.0, 20.0, 20.0), groups: ["room"])),
                        children: [(name: "ball", transform: (pos: (1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                            model: Some((path: "models/ball")))]),
                ])"#
            )
        };
        write(
            &root,
            "scenes/rooms.scene.ron",
            &scene(r#"["boot", "level"]"#),
        );
        let baked = root.join("target/assets/pc");
        trino_asset_pipeline::bake_all(
            &root.join("assets"),
            trino_asset_pipeline::Platform::Pc,
            &baked,
        )
        .unwrap();
        let mut audio = PcAudio::new_offline(48_000);
        let mut platform = PcPlatform::new(&Caps::PC);
        trino_runner_pc::upload_assets(&baked, &mut r, &mut audio, &mut platform, None).unwrap();
        let mut groups = trino_runner_pc::GroupLoader::new(&baked, &r, &mut platform);
        // Frames are counted here: a load waits for its thread.
        groups.set_budget(std::time::Duration::MAX);
        let mut p = ScenePlayer::load_in(&root, root.join("scenes/rooms.scene.ron")).unwrap();

        let (level, room) = (GroupId::from_name("level"), GroupId::from_name("room"));
        // As the host's loop: the groups, the update, the frame.
        let mut run = |p: &mut ScenePlayer, r: &mut PcRenderer, platform: &mut PcPlatform| {
            for _ in 0..4 {
                p.stream_groups(platform);
                groups.pump(r, &mut audio, platform);
                p.update(&InputState::default(), DT);
                p.render(r);
            }
        };
        run(&mut p, &mut r, &mut platform);
        assert_eq!(platform.group_state(level), LoadState::Ready);
        assert_eq!(platform.group_state(room), LoadState::Ready);
        assert_eq!(r.stats().not_loaded, 0);

        // Saved without the requirement: what it no longer names is let go.
        write(&root, "scenes/rooms.scene.ron", &scene(r#"["boot"]"#));
        p.look(&read);
        run(&mut p, &mut r, &mut platform);
        assert_eq!(platform.group_state(level), LoadState::Unloaded);
        assert_eq!(platform.group_state(room), LoadState::Ready);
        assert_eq!(r.stats().not_loaded, 1, "the crate's group is gone");
    }

    /// A level's load, frame by frame, as the host's loop runs it: the street
    /// of issue #361 at the PC's 8 ms of loading a frame, alone or under a
    /// recap (issue #380). Each frame waits for the GPU, so uploads count.
    struct Street {
        /// Every frame's time from the one the street is asked in.
        frames: Vec<std::time::Duration>,
        /// Frames until the street's group was ready, and until the story
        /// (or nothing) let the scene show.
        ready: usize,
        drawn: usize,
        /// The run's first 3D frame, and its last: a steady one.
        first: Option<Cost>,
        last: Cost,
    }

    /// A 3D frame: its CPU side, the wait for the GPU, and what the renderer
    /// says of it.
    #[derive(Clone, Copy, Default)]
    struct Cost {
        cpu: std::time::Duration,
        gpu: std::time::Duration,
        times: trino_platform_pc::renderer::PcFrameTimes,
    }

    impl std::fmt::Display for Cost {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let t = self.times;
            write!(
                f,
                "CPU {:.1} ms, GPU wait {:.1} ms; pipes={} tnl={} batch={} submit={} us, \
                 mesh uploads {} ({} KB, {} us), shadow maps {}, casters {} KB",
                self.cpu.as_secs_f64() * 1e3,
                self.gpu.as_secs_f64() * 1e3,
                t.pipelines,
                t.tnl_us,
                t.batch_us,
                t.submit_us,
                t.mesh_uploads,
                t.mesh_upload_bytes / 1024,
                t.mesh_upload_us,
                t.shadow_maps,
                t.caster_bytes / 1024,
            )
        }
    }

    /// One frame of the level, and what it cost.
    fn level_frame(p: &mut ScenePlayer, r: &mut PcRenderer, out: &mut Street) {
        let from = std::time::Instant::now();
        p.update(&InputState::default(), DT);
        for (id, tmdl) in p.take_uploads() {
            r.upload_mesh(id, tmdl);
        }
        p.render(r);
        let cpu = from.elapsed();
        let from = std::time::Instant::now();
        r.wait_gpu();
        out.last = Cost {
            cpu,
            gpu: from.elapsed(),
            times: r.frame_times(),
        };
        out.first.get_or_insert(out.last);
    }

    /// `drawn_under`: the level is drawn once under the recap's last panel.
    fn old_street(recap: bool, drawn_under: bool, baked: &Path) -> Option<Street> {
        use trino_core::Platform as _;
        use trino_core::story::{StoryBlob, StoryButtons, StoryEnv, StoryPlayer};
        use trino_core::{AccessSettings, GroupId, LangId, LoadState};
        use trino_platform_pc::{PcAudio, PcPlatform};

        struct NoText;
        impl trino_core::ui::UiStrings for NoText {
            fn get(&self, _: &str) -> Option<&str> {
                None
            }
        }

        let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).ok()?;
        let mut audio = PcAudio::new_offline(48_000);
        let mut platform = PcPlatform::new(&Caps::PC);
        trino_runner_pc::upload_assets(baked, &mut r, &mut audio, &mut platform, None).unwrap();
        // The boot's warm-up, as a host asks it (in the background: a blocking
        // one holds the frame a level's first maps arrive in), over before the
        // level is.
        r.precompile(&PrecompileRequest::EVERYTHING);
        while !r.precompile_status().is_done() {
            r.begin_frame(Color::BLACK);
            r.end_frame();
            r.wait_gpu();
        }
        let mut groups = trino_runner_pc::GroupLoader::new(baked, &r, &mut platform);
        let mut p =
            ScenePlayer::load_in(&repo(), repo().join("scenes/old-street.scene.ron")).unwrap();
        // The PC's own picture: this test starts no console's look.
        p.platform = Target::Pc;
        let mut blob = StoryBlob::new("lamplighter");
        let mut player = StoryPlayer::new();
        let street = GroupId::from_name("old_street");
        let idle = |r: &mut PcRenderer| {
            r.begin_frame(Color::BLACK);
            r.end_frame();
            r.wait_gpu();
        };
        for _ in 0..30 {
            idle(&mut r);
        }
        if recap {
            player.start(Some(street));
            p.warm_up(&mut r);
        }
        let mut out = Street {
            frames: Vec::new(),
            ready: 0,
            drawn: 0,
            first: None,
            last: Cost::default(),
        };
        let mut after = 0;
        let mut warmed = !drawn_under;
        while after < 60 {
            let from = std::time::Instant::now();
            p.stream_groups(&mut platform);
            groups.pump(&mut r, &mut audio, &mut platform);
            if recap && !player.is_done() {
                let story = blob.get(&platform).expect("the demo story");
                let env = StoryEnv::new(&NoText, LangId::new("en-US"), AccessSettings::default());
                let buttons = StoryButtons::default();
                let building = !r.precompile_status().is_done();
                player.set_hold(building);
                player.update(story, &mut platform, &mut audio, buttons, &env, DT);
                // The level's first frame is drawn once under the recap, as a
                // game does before its panel: the cut to it is a steady frame.
                if !warmed && !building && platform.group_state(street) == LoadState::Ready {
                    warmed = true;
                    level_frame(&mut p, &mut r, &mut out);
                    assert_eq!(r.stats().not_loaded, 0);
                }
                r.begin_frame(Color::BLACK);
                player.draw(&mut r, story, &env);
                r.end_frame();
            } else {
                level_frame(&mut p, &mut r, &mut out);
                if platform.group_state(street) == LoadState::Ready {
                    if after == 0 {
                        out.drawn = out.frames.len();
                        assert_eq!(r.stats().not_loaded, 0);
                    }
                    after += 1;
                }
            }
            r.wait_gpu();
            out.frames.push(from.elapsed());
            if out.ready == 0 && platform.group_state(street) == LoadState::Ready {
                out.ready = out.frames.len();
            }
            assert!(out.frames.len() < 3600, "the street never showed");
        }
        Some(out)
    }

    /// A measurement, so not run with the others, and it holds no frame to a
    /// time: `cargo test --release -p trino-app-pc recap -- --ignored
    /// --nocapture` (`TRINO_RECAP_BAKED=1` times over the last run's bake).
    #[test]
    #[ignore = "bakes the engine's whole asset set, and times frames"]
    fn the_recap_covers_the_old_street_load() {
        let baked = repo().join("target/test-projects/recap-old-street");
        if std::env::var_os("TRINO_RECAP_BAKED").is_none() {
            trino_asset_pipeline::bake_all(
                &repo().join("assets"),
                trino_asset_pipeline::Platform::Pc,
                &baked,
            )
            .unwrap();
        }
        let ms = |t: &[std::time::Duration]| t.iter().max().map_or(0.0, |d| d.as_secs_f64() * 1e3);
        let runs = [(false, false), (true, false), (true, true)];
        for (recap, drawn_under) in runs.into_iter().chain(runs) {
            let s = old_street(recap, drawn_under, &baked).expect("a GPU");
            let first = s.first.expect("a 3D frame");
            if recap {
                // The request covers the level: nothing is left to its frame.
                assert_eq!(
                    first.times.pipelines, 0,
                    "pipelines built in the first 3D frame"
                );
            }
            println!("first 3D frame: {first}");
            println!("a steady frame: {}", s.last);
            println!(
                "old_street {}: ready after {} frames, longest of them {:.1} ms; longest \
                 from there to the scene {:.1} ms; first frame drawing it {:.1} ms (frame {}), \
                 longest of the 59 after {:.1} ms",
                match (recap, drawn_under) {
                    (false, _) => "alone",
                    (true, false) => "under the recap",
                    (true, true) => "under the recap, drawn once under it",
                },
                s.ready,
                ms(&s.frames[..s.ready.min(s.drawn)]),
                ms(&s.frames[s.ready.min(s.drawn)..s.drawn]),
                ms(&s.frames[s.drawn..=s.drawn]),
                s.drawn,
                ms(&s.frames[s.drawn + 1..]),
            );
        }
    }

    /// Issue #380 over a group a running level loads: the street stands, then
    /// what only house A's room draws (`old_street_room`) is loaded, under the
    /// recap or not, and the camera cuts inside.
    fn old_street_room(recap: bool, baked: &Path) -> Option<()> {
        use trino_core::Platform as _;
        use trino_core::story::{StoryBlob, StoryButtons, StoryEnv, StoryPlayer};
        use trino_core::{AccessSettings, GroupId, LangId, LoadState};
        use trino_platform_pc::{PcAudio, PcPlatform};

        struct NoText;
        impl trino_core::ui::UiStrings for NoText {
            fn get(&self, _: &str) -> Option<&str> {
                None
            }
        }

        let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).ok()?;
        let mut audio = PcAudio::new_offline(48_000);
        let mut platform = PcPlatform::new(&Caps::PC);
        trino_runner_pc::upload_assets(baked, &mut r, &mut audio, &mut platform, None).unwrap();
        r.precompile(&PrecompileRequest::EVERYTHING.blocking());
        let mut groups = trino_runner_pc::GroupLoader::new(baked, &r, &mut platform);
        let mut p =
            ScenePlayer::load_in(&repo(), repo().join("scenes/old-street.scene.ron")).unwrap();
        p.platform = Target::Pc;
        r.precompile(&p.precompile_request().blocking());
        let mut blob = StoryBlob::new("lamplighter");
        let mut player = StoryPlayer::new();
        let street = GroupId::from_name("old_street");
        let room = GroupId::from_name("old_street_room");
        let mut out = Street {
            frames: Vec::new(),
            ready: 0,
            drawn: 0,
            first: None,
            last: Cost::default(),
        };
        // The street, from its camera, until it stands and is steady.
        p.through = Some(0);
        let mut after = 0;
        for n in 0.. {
            assert!(n < 3600, "the street never loaded");
            p.stream_groups(&mut platform);
            groups.pump(&mut r, &mut audio, &mut platform);
            level_frame(&mut p, &mut r, &mut out);
            if platform.group_state(street) == LoadState::Ready {
                after += 1;
                if after == 60 {
                    break;
                }
            }
        }
        let street_steady = out.last;
        assert_ne!(
            platform.group_state(room),
            LoadState::Ready,
            "the room is loaded before it is asked"
        );
        platform.load_group(room);
        if recap {
            player.start(Some(room));
        }
        let (mut frames, mut ready, mut cut, mut first) = (Vec::new(), 0, None, None);
        let mut after = 0;
        while after < 60 {
            let from = std::time::Instant::now();
            p.stream_groups(&mut platform);
            groups.pump(&mut r, &mut audio, &mut platform);
            let loaded = platform.group_state(room) == LoadState::Ready;
            if recap && !player.is_done() {
                let story = blob.get(&platform).expect("the demo story");
                let env = StoryEnv::new(&NoText, LangId::new("en-US"), AccessSettings::default());
                player.update(
                    story,
                    &mut platform,
                    &mut audio,
                    StoryButtons::default(),
                    &env,
                    DT,
                );
                r.begin_frame(Color::BLACK);
                player.draw(&mut r, story, &env);
                r.end_frame();
                r.wait_gpu();
            } else {
                // Inside, once the room is there.
                p.through = Some(if loaded { 4 } else { 0 });
                level_frame(&mut p, &mut r, &mut out);
                if loaded {
                    if after == 0 {
                        cut = Some(frames.len());
                        first = Some(out.last);
                    }
                    after += 1;
                }
            }
            frames.push(from.elapsed());
            if ready == 0 && loaded {
                ready = frames.len();
            }
            assert!(frames.len() < 3600, "the room never showed");
        }
        let (cut, first) = (cut?, first?);
        let ms = |d: &std::time::Duration| d.as_secs_f64() * 1e3;
        let over: Vec<String> = frames[..=cut]
            .iter()
            .enumerate()
            .filter(|(_, d)| ms(d) > 16.7)
            .map(|(i, d)| format!("{i}:{:.0}", ms(d)))
            .collect();
        println!("street steady: {street_steady}");
        println!("first frame inside: {first}");
        println!("inside steady: {}", out.last);
        println!(
            "old_street_room {}: ready after {ready} frames; cut at frame {cut}, {:.1} ms; \
             {} frames over 16.7 ms up to the cut (frame:ms): {}",
            if recap { "under the recap" } else { "alone" },
            ms(&frames[cut]),
            over.len(),
            over.join(" "),
        );
        Some(())
    }

    /// `cargo test --release -p trino-app-pc recap -- --ignored --nocapture`.
    #[test]
    #[ignore = "bakes the engine's whole asset set, and times frames"]
    fn the_recap_covers_the_old_street_room_load() {
        // (The same bake as the test above.)
        let baked = repo().join("target/test-projects/recap-old-street");
        if std::env::var_os("TRINO_RECAP_BAKED").is_none() {
            trino_asset_pipeline::bake_if_stale(
                &repo().join("assets"),
                trino_asset_pipeline::Platform::Pc,
                &baked,
            )
            .unwrap();
        }
        for recap in [false, true, true, false] {
            old_street_room(recap, &baked).expect("a GPU");
        }
    }
}
