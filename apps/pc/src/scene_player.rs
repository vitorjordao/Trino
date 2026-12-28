//! `TRINO_SCENE=scenes/x.scene.ron` — play an editor scene directly (the
//! editor's *Play scene*): resolves the RON scene + prefabs + materials at
//! runtime, orbits a camera around it, plays animation clips and the
//! entities' animation graphs (`anim_graph`, issue #65), and reloads
//! live whenever any of those files change on disk (edit in the editor, a
//! text editor or an AI agent — the running game follows).
//!
//! PC-only by design (it parses RON); console builds ship scenes through
//! `cargo xtask scene export` instead (see `examples/showcase`).

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use trino_asset_pipeline::particles::{EffectPlayback, ParticlesDef, load_all};
use trino_core::{
    Button, Camera3, Color, InputState, Renderer, SpriteId, SpriteParams, Vec2, Vec3,
};
use trino_scene::{Library, Scene, Target, resolve_for};

pub struct ScenePlayer {
    path: PathBuf,
    /// What a change of reads the scene again: its file and its parts.
    files: Vec<PathBuf>,
    scene: Scene,
    lib: Library,
    /// Whose platform variants to draw (the `TRINO_SIM` profile).
    platform: Target,
    time: f32,
    yaw: f32,
    pitch: f32,
    dist: f32,
    target: Vec3,
    fov: f32,
    stamp: u128,
    last_check: Instant,
    /// The entities' animation graphs, and the time they have yet to play.
    graphs: trino_asset_pipeline::anim_graph::GraphPlayback,
    pending: f32,
    /// Graph errors already printed (once each, not every frame).
    reported: Vec<String>,
    /// The player's accessibility settings and the project's semantic
    /// colors (issue #96): slot colors per color-vision mode, outlines in
    /// high contrast.
    access: trino_core::access::AccessSettings,
    access_data: trino_core::access::AccessBlob,
    /// The scene's lights in the frame (issue #176).
    lamps: trino_core::LightPicker,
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
}

/// Sum of modification times of everything a scene depends on.
fn fingerprint(files: &[PathBuf]) -> u128 {
    let mtime = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos())
    };
    let mut sum = files
        .iter()
        .fold(0, |sum: u128, f| sum.wrapping_add(mtime(f)));
    for dir in [
        "prefabs",
        "assets/materials",
        "assets/anim",
        "assets/shared/particles",
    ] {
        let mut stack = vec![PathBuf::from(dir)];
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

/// What `read` gives, with the stamp of its files from before they were read: a
/// file saved during the read is a change still to come. `known` is the list as
/// it was; a level that names other parts now is read again under its new one.
fn read_stamped(
    path: &Path,
    known: &[PathBuf],
    read: Read,
) -> (u128, Vec<PathBuf>, Result<Scene, String>) {
    let mut files = known.to_vec();
    let mut tries = 4;
    loop {
        let stamp = fingerprint(&files);
        let (now, scene) = read(path);
        if now == files {
            return (stamp, now, scene);
        }
        tries -= 1;
        if tries == 0 {
            // A list that changes at every look: no stamp, so the next look reads.
            return (0, now, scene);
        }
        files = now;
    }
}

/// Materials + prefabs + baked model bounds (for `Auto` colliders).
fn load_library() -> Library {
    let mut lib = Library::load(Path::new(""));
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(Path::new("assets"));
    lib
}

impl ScenePlayer {
    pub fn load(path: PathBuf) -> Result<Self, String> {
        Self::load_with(path, &read)
    }

    fn load_with(path: PathBuf, read: Read) -> Result<Self, String> {
        let (stamp, files, scene) = read_stamped(&path, &listed(&path), read);
        let scene = scene?;
        let lib = load_library();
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
        let player = ScenePlayer {
            stamp,
            files,
            path,
            yaw: d.x.atan2(-d.z),
            pitch: (d.y / dist).clamp(-1.0, 1.0).asin(),
            dist,
            target: Vec3::new(c.target[0], c.target[1], c.target[2]),
            fov: c.fov.to_radians(),
            scene,
            lib,
            // The simulated console's variants (`TRINO_SIM`; `n64x` and
            // `3dsnew` its expanded tier's, issue #54).
            platform: match trino_runner_pc::profile_from_env() {
                trino_platform_pc::SimProfile::Native => Target::Pc,
                trino_platform_pc::SimProfile::N64 => Target::N64,
                trino_platform_pc::SimProfile::N3ds => Target::N3ds,
                trino_platform_pc::SimProfile::Web => Target::Web,
            }
            .with_tier(trino_runner_pc::tier_from_env()),
            time: 0.0,
            last_check: Instant::now(),
            graphs: trino_asset_pipeline::anim_graph::GraphPlayback::new(Path::new(".")),
            pending: 0.0,
            reported: Vec::new(),
            access: trino_core::access::AccessSettings::default(),
            access_data: trino_core::access::AccessBlob::default(),
            lamps: trino_core::LightPicker::new(),
            effects: EffectPlayback::default(),
            defs: load_all(Path::new("assets")),
            through: None,
            select: false,
            particle_scale: 1.0,
        };
        player.report();
        Ok(player)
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

    /// Read the scene again if one of its files changed.
    fn look(&mut self, read: Read) {
        if fingerprint(&self.files) == self.stamp {
            return;
        }
        let (stamp, files, scene) = read_stamped(&self.path, &self.files, read);
        self.stamp = stamp;
        self.files = files;
        match scene {
            Ok(scene) => {
                self.scene = scene;
                self.lib = load_library();
                self.graphs.clear();
                self.reported.clear();
                self.effects.clear();
                self.defs = load_all(Path::new("assets"));
                // A light's id is its place in the scene, which just changed.
                self.lamps.clear();
                println!("scene reloaded ({})", self.path.display());
                self.report();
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
        }
        self.select = select;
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
        self.access_data.get(platform);
    }

    pub fn render(&mut self, r: &mut dyn Renderer) {
        let env = &self.scene.environment;
        let c = env.clear;
        r.begin_frame(Color::rgb(c[0], c[1], c[2]));
        // Stereo 3D (the 3DS profile's preview, TRINO_STEREO): before any
        // top-screen draw.
        r.set_stereo(env.core_stereo().as_ref());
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
        r.set_light(&env.core_light());
        r.set_ambient_occlusion(env.core_ao().as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        // Graph-animated entities: their pose, carried by their root motion.
        let dt = std::mem::take(&mut self.pending);
        for e in self.graphs.step(&mut resolved.items, dt) {
            if !self.reported.contains(&e) {
                eprintln!("anim graph: {e}");
                self.reported.push(e);
            }
        }
        // Post-processing (issue #64): the PC runs the stack, the console
        // profiles draw their bake's grading and the glows.
        r.set_post(resolved.post.as_ref());
        // Shadows (ADR 0025): the target's tier, onto the scene's receivers.
        r.set_shadows(resolved.shadows.as_ref());
        r.set_shadow_receivers(&resolved.receivers());
        // A liquid's clock (ADR 0073).
        if resolved.items.iter().any(|i| i.liquid.is_some()) {
            r.set_water(self.time, &[]);
        }
        let caps = r.caps();
        let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
        let visible = resolved.visible_cells(&camera, screen);
        let view = trino_core::LightView::new(&camera, screen);
        let sources = resolved.light_sources(visible);
        self.lamps.pick(&view, caps, dt, sources);
        self.lamps.apply(r);
        for item in &resolved.items {
            if !trino_core::vis::in_view(item.cell, visible)
                || through
                    .as_ref()
                    .is_some_and(|(from, view)| !item.shown_by(from, view, &self.lib.model_bounds))
            {
                continue;
            }
            // The quality preset's LOD bias (#55) moves the LOD starts.
            if let Some(id) = item.lod_from_biased(camera.eye, r.lod_bias()).model() {
                let access = trino_core::NodeAccess::new(
                    self.access_data.data(),
                    &self.access,
                    Some(&camera),
                );
                let params = item.params_for(&access);
                item.draw_with(r, id, &item.matrix, &params, &access);
            }
            if let Some(g) = &item.glow {
                trino_core::draw_glow(r, g, item.matrix.transform_point(Vec3::ZERO));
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

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::{Caps, Material, ModelId, ModelParams, Transform3};

    /// What reaches a renderer: the camera, the models and the billboards.
    #[derive(Default)]
    struct Seen {
        eye: Vec3,
        fov: f32,
        models: usize,
        billboards: usize,
    }

    impl Renderer for Seen {
        fn caps(&self) -> &Caps {
            &Caps::PC
        }
        fn begin_frame(&mut self, _: Color) {
            *self = Seen::default();
        }
        fn set_camera(&mut self, c: &Camera3) {
            (self.eye, self.fov) = (c.eye, c.fov_y);
        }
        fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {}
        fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
            self.models += 1;
        }
        fn draw_billboard(&mut self, _: SpriteId, _: Vec3, _: &trino_core::BillboardParams) {
            self.billboards += 1;
        }
        fn end_frame(&mut self) {}
    }

    /// The camp of issue #339: its fire burns, Select goes through its two
    /// cameras and back, and the lookout leaves out what is past its `far`.
    #[test]
    fn the_player_plays_effects_and_shows_the_scenes_cameras() {
        // (The other test of this program does not look at the folder.)
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::env::set_current_dir(repo).unwrap();
        let mut p = ScenePlayer::load("scenes/camp.scene.ron".into()).unwrap();
        let mut r = Seen::default();
        let mut frame = |p: &mut ScenePlayer, held: bool| {
            let mut input = InputState::default();
            input.set(Button::Select, held);
            p.update(&input, 1.0 / 30.0);
            p.render(&mut r);
            (r.eye, r.fov.to_degrees().round(), r.models, r.billboards)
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
        p.particle_scale = 0.25;
        for _ in 0..90 {
            frame(&mut p, false);
        }
        let few = frame(&mut p, false).3;
        assert!(few > 0 && few < fire / 2, "{few} of {fire}");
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
        assert!(ScenePlayer::load(level.clone()).is_err());
        let b = file(
            "b",
            r#"(version: 11, name: "b", entities: [(name: "two")])"#,
        );
        let mut p = ScenePlayer::load(level).unwrap();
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
        let (stamp, files, scene) = read_stamped(&level, &listed(&level), &|path: &Path| {
            let got = read(path);
            reads.set(reads.get() + 1);
            std::thread::sleep(std::time::Duration::from_millis(20));
            part("two");
            got
        });
        assert_eq!(files, both);
        assert_eq!(reads.get(), 1, "a list that is right is read once");
        assert_eq!(scene.unwrap().entities[0].name, "one");
        assert_ne!(stamp, fingerprint(&files), "the save is still to come");
        // Under the list of before, once more under the new one.
        let old = std::slice::from_ref(&level);
        let (_, files, scene) = read_stamped(&level, old, &|path: &Path| {
            reads.set(reads.get() + 1);
            read(path)
        });
        assert_eq!((files.as_slice(), reads.get()), (&both[..], 3));
        assert_eq!(scene.unwrap().entities[0].name, "two");

        // A list that never settles ends, and is read again at the next look.
        let turn = std::cell::Cell::new(0);
        let (stamp, files, _) = read_stamped(&level, &[], &|_: &Path| {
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
        let mut p = ScenePlayer::load_with(level, &then("two")).unwrap();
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
}
