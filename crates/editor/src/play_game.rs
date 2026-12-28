//! What the Play button plays, and the link with a game that is running
//! (ADR 0100, `docs/PLAY_FROM_EDITOR.md`): the scene and the point it is
//! asked to open, and Pause and Step.
//!
//! The variables and the control file are `trino_platform_pc::play_link`'s,
//! which the runner reads them with.

use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui;
use trino_core::math3d::atan2;
use trino_core::{Mat34, StartPoint, Vec3};
use trino_platform_pc::play_link::{self, Control, PlayRequest};
use trino_scene::Scene;

use crate::app::{App, PlayCommand};
use crate::gizmo::OrbitCam;
use crate::theme::{self, icon};

/// Where a project keeps what its Play button does (beside the scene it had
/// open last: a build-tree file, never committed).
const CHOICE: &str = "target/editor/play.txt";

/// What the Play button (and Ctrl+P) runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMode {
    /// The engine's sample runtime on the open scene, in the Game view.
    Here,
    /// The open scene in the engine's scene player, in its own window.
    Scene,
    /// The project's game, asked to open the open scene.
    GameHere,
    /// The project's game from its own beginning.
    Game,
}

impl PlayMode {
    const NAMES: [(PlayMode, &'static str); 4] = [
        (PlayMode::Here, "here"),
        (PlayMode::Scene, "scene"),
        (PlayMode::GameHere, "game-here"),
        (PlayMode::Game, "game"),
    ];
}

/// Where [`PlayMode::GameHere`] starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartAt {
    /// Where the scene starts by itself.
    #[default]
    Scene,
    /// The Scene view's focus, facing the way it looks.
    View,
    /// The selected entity, facing its way.
    Selection,
}

impl StartAt {
    pub const ALL: [StartAt; 3] = [StartAt::Scene, StartAt::View, StartAt::Selection];

    fn name(self) -> &'static str {
        match self {
            StartAt::Scene => "scene",
            StartAt::View => "view",
            StartAt::Selection => "selection",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StartAt::Scene => "The scene's own start",
            StartAt::View => "The Scene view's focus",
            StartAt::Selection => "The selected entity",
        }
    }
}

/// The person's choice for one project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayChoice {
    /// `None` until they pick one: the project's game where there is one.
    pub mode: Option<PlayMode>,
    pub at: StartAt,
}

impl PlayChoice {
    /// The choice kept in the project at `root`. A scripted run plays the
    /// same thing every time, whatever a person picked.
    pub fn load(root: &Path) -> PlayChoice {
        if !crate::scenes::interactive() {
            return PlayChoice::default();
        }
        std::fs::read_to_string(root.join(CHOICE))
            .map(|t| PlayChoice::parse(&t))
            .unwrap_or_default()
    }

    /// Keep it. Best effort: without it the next start has the default.
    pub fn remember(&self, root: &Path) {
        if crate::scenes::interactive() {
            let file = root.join(CHOICE);
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, self.to_text());
        }
    }

    fn to_text(self) -> String {
        let mode = PlayMode::NAMES.iter().find(|(m, _)| Some(*m) == self.mode);
        format!(
            "play {}\nat {}\n",
            mode.map_or("default", |(_, n)| n),
            self.at.name()
        )
    }

    /// A line this editor does not know leaves the default.
    fn parse(text: &str) -> PlayChoice {
        let mut choice = PlayChoice::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("play", v)) => {
                    choice.mode = PlayMode::NAMES
                        .iter()
                        .find(|(_, n)| *n == v)
                        .map(|(m, _)| *m)
                }
                Some(("at", v)) => {
                    choice.at = StartAt::ALL
                        .into_iter()
                        .find(|a| a.name() == v)
                        .unwrap_or_default()
                }
                _ => {}
            }
        }
        choice
    }
}

/// A project's path as the contract spells it: `/` between folders on every
/// system.
pub fn slashed(path: &Path) -> String {
    let parts: Vec<_> = crate::scenes::normalize(Path::new(""), path)
        .iter()
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

/// The way `v` faces about Y; 0 when it looks straight up or down.
fn yaw_of(v: Vec3) -> f32 {
    if v.x * v.x + v.z * v.z < 1e-8 {
        0.0
    } else {
        atan2(v.x, v.z)
    }
}

/// The Scene view's focus (what it orbits around), facing the way it looks.
pub fn view_point(cam: &OrbitCam) -> StartPoint {
    StartPoint {
        pos: cam.target,
        yaw: yaw_of(cam.target - cam.eye()),
    }
}

/// The entity at `path`, facing its way (its +Z), and its names from the
/// root.
pub fn entity_point(scene: &Scene, path: &[usize]) -> Option<(StartPoint, String)> {
    let m: Mat34 = crate::ops::world_matrix(scene, path)?;
    let pos = m.transform_point(Vec3::ZERO);
    let ahead = m.transform_point(Vec3::new(0.0, 0.0, 1.0));
    let point = StartPoint {
        pos,
        yaw: yaw_of(ahead - pos),
    };
    Some((point, scene.draw_name(path)?))
}

/// The logical path of the scene in `file`: its manifest entry's, else the
/// file's path.
pub fn logical(root: &Path, file: &str) -> String {
    trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml"))
        .ok()
        .and_then(|m| {
            m.scenes
                .iter()
                .find(|(_, d)| slashed(Path::new(&d.file)) == file)
                .map(|(name, _)| format!("scenes/{name}"))
        })
        .unwrap_or_else(|| PlayRequest::logical_of(file).to_string())
}

/// The editor's end of a running game: the file it reads Pause and Step
/// from. Dropping it (the game ended) removes the file.
#[derive(Debug)]
pub struct GameLink {
    file: PathBuf,
    control: Control,
}

impl GameLink {
    /// A link for the next game of the project at `root`: its file is this
    /// editor's own, so two editors on one project don't pause each other's.
    pub fn new(root: &Path) -> std::io::Result<GameLink> {
        let file = std::path::absolute(root.join(format!(
            "target/editor/play-control-{}.txt",
            std::process::id()
        )))?;
        let link = GameLink {
            file,
            control: Control::default(),
        };
        link.control.write(&link.file)?;
        Ok(link)
    }

    pub fn var(&self) -> (&'static str, &Path) {
        (play_link::CONTROL, &self.file)
    }

    pub fn paused(&self) -> bool {
        self.control.paused
    }

    pub fn set_paused(&mut self, on: bool) -> std::io::Result<()> {
        self.control.paused = on;
        self.control.write(&self.file)
    }

    /// One update more, held before and after it.
    pub fn step(&mut self) -> std::io::Result<()> {
        self.control.paused = true;
        self.control.steps = self.control.steps.wrapping_add(1);
        self.control.write(&self.file)
    }
}

impl Drop for GameLink {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

impl App {
    /// What the Play button (and Ctrl+P) runs: what the person picked in its
    /// menu for this project, else the project's game on the open scene, or
    /// the scene itself in a project with no game to run.
    pub fn play_mode(&self) -> PlayMode {
        match self.play_choice.mode {
            // (A prefab is no scene for a player of scenes.)
            Some(PlayMode::Scene) if self.doc.is_prefab() => PlayMode::Game,
            Some(PlayMode::GameHere) if !self.has_game => PlayMode::Scene,
            Some(m) => m,
            None if self.has_game => PlayMode::GameHere,
            None if self.doc.is_prefab() => PlayMode::Game,
            None => PlayMode::Scene,
        }
    }

    /// Whether Play runs the open scene and not the project's game.
    pub fn play_runs_scene(&self) -> bool {
        matches!(self.play_mode(), PlayMode::Here | PlayMode::Scene)
    }

    /// The button repeats `mode` from now on, in this project.
    pub(crate) fn pick_play(&mut self, mode: PlayMode) {
        self.play_choice.mode = Some(mode);
        self.play_choice.remember(&self.project.root);
    }

    /// The Play button's tooltip.
    pub(crate) fn play_hint(&self, game: &Result<PlayCommand, String>) -> String {
        let what = match (self.play_mode(), game) {
            (PlayMode::Here, _) => {
                "Play this scene in the Game view, unsaved edits included".into()
            }
            (PlayMode::Scene, _) => {
                "Play this scene in its own window: it live-reloads as you edit".into()
            }
            (_, Err(e)) => return e.clone(),
            (PlayMode::GameHere, Ok(g)) => format!(
                "Play the game ({}) in its own window, on this scene when the game takes it",
                g.label
            ),
            (PlayMode::Game, Ok(g)) => {
                format!(
                    "Play the game ({}) in its own window, from its start",
                    g.label
                )
            }
        };
        format!("{what} (Ctrl+P). The arrow beside it has the other ways to play")
    }

    /// The Play menu's lines for the project's game on the open scene.
    pub(crate) fn play_game_here_menu(
        &mut self,
        ui: &mut egui::Ui,
        game: &Result<PlayCommand, String>,
        mark: &str,
    ) {
        if ui
            .add_enabled(
                game.is_ok(),
                egui::Button::new(format!(
                    "{}  Play the game here ({}){mark}",
                    icon::CROSSHAIR,
                    game.as_ref().map_or("no PC crate", |g| g.label.as_str()),
                )),
            )
            .on_hover_text(
                "The project's own game, opened on this scene at the point below, and told \
                 when a file is saved. A game takes part by asking for it \
                 (docs/PLAY_FROM_EDITOR.md); one that does not starts as always",
            )
            .on_disabled_hover_text(game.as_ref().err().cloned().unwrap_or_default())
            .clicked()
        {
            self.pick_play(PlayMode::GameHere);
            self.cmds.push(crate::app::Cmd::TogglePlay);
            ui.close();
        }
        ui.menu_button(format!("{}  Start the game at", icon::MAP_PIN), |ui| {
            for at in StartAt::ALL {
                if ui.radio(self.play_choice.at == at, at.label()).clicked() {
                    self.play_choice.at = at;
                    self.play_choice.remember(&self.project.root);
                }
            }
        });
    }

    /// What [`PlayMode::GameHere`] asks the game to open, and a line for the
    /// person when it is not all they picked. `Err`: nothing to open.
    fn play_request(&self) -> Result<(PlayRequest, Option<&'static str>), &'static str> {
        let prefab = self.doc.is_prefab();
        let doc = match (&self.parked, prefab) {
            (Some(scene), true) => scene,
            (None, true) => return Err("no scene is open: the game starts as always"),
            _ => &self.doc,
        };
        if !self.project.root.join(&doc.path).is_file() {
            return Err(
                "the open scene has no file yet: the game starts as always (Ctrl+S saves it)",
            );
        }
        let file = slashed(&doc.path);
        let mut request = PlayRequest {
            scene: logical(&self.project.root, &file),
            file,
            at: None,
            entity: None,
        };
        let mut note = None;
        match self.play_choice.at {
            StartAt::Scene => {}
            StartAt::View if prefab => {
                note = Some("the view is on the prefab: the game starts where the scene does")
            }
            StartAt::View => request.at = Some(view_point(&self.scene_view.cam.settled())),
            StartAt::Selection => {
                match doc
                    .selected
                    .as_ref()
                    .and_then(|sel| entity_point(&doc.scene, sel))
                {
                    Some((at, name)) => {
                        request.at = Some(at);
                        request.entity = Some(name);
                    }
                    None => {
                        note = Some("nothing is selected: the game starts where the scene does")
                    }
                }
            }
        }
        Ok((request, note))
    }

    /// The variables of a run of `mode`, on `cmd`, and the editor's end of
    /// its Pause and Step. The engine's scene player has none of it.
    pub(crate) fn link_play(&mut self, mode: PlayMode, cmd: &mut Command) -> Option<GameLink> {
        // Only what this run is asked, whatever the editor was started with.
        for var in play_link::VARS {
            cmd.env_remove(var);
        }
        if !matches!(mode, PlayMode::GameHere | PlayMode::Game) {
            return None;
        }
        if mode == PlayMode::GameHere {
            match self.play_request() {
                Ok((request, note)) => {
                    cmd.envs(request.vars());
                    if let Some(note) = note {
                        self.log.info(note);
                    }
                }
                Err(why) => self.log.info(why),
            }
        }
        match GameLink::new(&self.project.root) {
            Ok(link) => {
                let (var, file) = link.var();
                cmd.env(var, file);
                Some(link)
            }
            Err(e) => {
                self.log.warn(format!("no Pause in this run: {e}"));
                None
            }
        }
    }

    /// Whether what is playing takes Pause and Step, or why not.
    pub fn play_takes_pause(&self) -> Result<(), &'static str> {
        if self.game_view.play.is_some() {
            return Ok(());
        }
        let Some(play) = &self.play else {
            return Err("Nothing is playing");
        };
        if play.building {
            return Err("The game has not started yet");
        }
        match &self.play_link {
            Some(_) if play.heard => Ok(()),
            Some(_) => Err("This game does not take Pause (docs/PLAY_FROM_EDITOR.md)"),
            None => Err("The scene player does not take Pause: Play here does"),
        }
    }

    pub fn play_paused(&self) -> bool {
        match (&self.game_view.play, &self.play_link) {
            (Some(here), _) => here.paused(),
            (None, Some(link)) => link.paused(),
            _ => false,
        }
    }

    pub(crate) fn pause_play(&mut self) -> Result<(), String> {
        self.play_takes_pause()?;
        let on = !self.play_paused();
        if let Some(here) = &mut self.game_view.play {
            here.set_paused(on);
        } else if let Some(link) = &mut self.play_link {
            link.set_paused(on).map_err(|e| format!("pause: {e}"))?;
        }
        Ok(())
    }

    pub(crate) fn step_play(&mut self) -> Result<(), String> {
        self.play_takes_pause()?;
        if let Some(here) = &mut self.game_view.play {
            here.step_once();
        } else if let Some(link) = &mut self.play_link {
            link.step().map_err(|e| format!("step: {e}"))?;
        }
        Ok(())
    }

    /// Pause and Step, beside Stop.
    pub(crate) fn pause_buttons(&mut self, ui: &mut egui::Ui) {
        let can = self.play_takes_pause();
        let paused = self.play_paused();
        ui.add_enabled_ui(can.is_ok(), |ui| {
            let why = can.err().unwrap_or_default();
            let tip = if paused { "Go on (F9)" } else { "Pause (F9)" };
            if theme::toggle_icon(ui, paused, icon::PAUSE, tip)
                .on_disabled_hover_text(why)
                .clicked()
            {
                self.cmds.push(crate::app::Cmd::PausePlay);
            }
            if theme::icon_button(ui, icon::SKIP_FORWARD, "Play one step (F10)")
                .on_disabled_hover_text(why)
                .clicked()
            {
                self.cmds.push(crate::app::Cmd::StepPlay);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::Entity;

    #[test]
    fn a_choice_is_kept_as_text_and_a_strange_file_is_the_default() {
        for (mode, _) in PlayMode::NAMES {
            for at in StartAt::ALL {
                let c = PlayChoice {
                    mode: Some(mode),
                    at,
                };
                assert_eq!(PlayChoice::parse(&c.to_text()), c);
            }
        }
        let default = PlayChoice::default();
        assert_eq!(PlayChoice::parse(&default.to_text()), default);
        for text in ["", "play\n", "play orbit\nat moon\n", "\u{0}\u{1}"] {
            assert_eq!(PlayChoice::parse(text), default, "{text:?}");
        }
    }

    /// The point is where the view looks, and the way it looks: walking
    /// ahead from it goes into the picture.
    #[test]
    fn the_views_point_is_its_focus_facing_ahead() {
        let mut cam = OrbitCam::default();
        for (eye, target) in [
            (Vec3::new(5.0, 9.0, 5.0), Vec3::new(1.0, 2.0, 3.0)),
            (Vec3::new(-4.0, 1.0, 0.5), Vec3::new(0.0, 0.0, 0.0)),
        ] {
            cam.look_from(eye, target);
            let p = view_point(&cam.settled());
            let near = |a: Vec3, b: Vec3| (a - b).dot(a - b) < 1e-3;
            assert!(near(p.pos, target), "{:?}", p.pos);
            let flat = Vec3::new(target.x - eye.x, 0.0, target.z - eye.z);
            let ahead = flat * (1.0 / trino_core::math3d::sqrt(flat.dot(flat)));
            assert!(near(p.forward(), ahead), "{:?} {ahead:?}", p.forward());
        }
        // Straight down there is no way ahead: +Z, never NaN.
        assert_eq!(yaw_of(Vec3::new(0.0, -3.0, 0.0)), 0.0);
    }

    /// A child's point is in the world, turned with its parents, and its name
    /// is the path to it.
    #[test]
    fn an_entitys_point_is_in_the_world() {
        let mut scene = Scene::new("s");
        let mut town = Entity::new("town");
        town.transform.pos = [10.0, 0.0, 0.0];
        town.transform.rot = [0.0, 90.0, 0.0];
        let mut door = Entity::new("door");
        door.transform.pos = [0.0, 1.0, 2.0];
        town.children.push(door);
        scene.entities.push(town);
        let (p, name) = entity_point(&scene, &[0, 0]).unwrap();
        assert_eq!(name, "town/door");
        let d = p.pos - Vec3::new(12.0, 1.0, 0.0);
        assert!(d.dot(d) < 1e-6, "{:?}", p.pos);
        assert!((p.yaw.to_degrees() - 90.0).abs() < 1e-2, "{}", p.yaw);
        assert_eq!(entity_point(&scene, &[3]), None);
        // An exact rotation is the one drawn, whatever the angles say.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        scene.entities[0].transform.rot = [0.0, 0.0, 0.0];
        scene.entities[0].transform.quat = Some([0.0, half, 0.0, half]);
        let (exact, _) = entity_point(&scene, &[0, 0]).unwrap();
        assert!((exact.yaw - p.yaw).abs() < 1e-3, "{}", exact.yaw);
        let d = exact.pos - p.pos;
        assert!(d.dot(d) < 1e-6, "{:?}", exact.pos);
    }

    /// The manifest's name where the scene has one, else the file's.
    #[test]
    fn a_scene_is_named_as_the_manifest_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(logical(root, "scenes/a/b.scene.ron"), "scenes/a/b");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(
            root.join("assets/manifest.toml"),
            "version = 1\n[scenes.harbor]\nfile = \"scenes/a/b.scene.ron\"\n",
        )
        .unwrap();
        assert_eq!(logical(root, "scenes/a/b.scene.ron"), "scenes/harbor");
        assert_eq!(logical(root, "scenes/c.scene.ron"), "scenes/c");
        assert_eq!(
            slashed(Path::new("./scenes/c.scene.ron")),
            "scenes/c.scene.ron"
        );
    }

    /// Each press is written for the game to read, and nothing is left behind.
    #[test]
    fn the_links_file_says_what_was_pressed() {
        let dir = tempfile::tempdir().unwrap();
        let mut link = GameLink::new(dir.path()).unwrap();
        let (var, file) = link.var();
        let file = file.to_path_buf();
        assert!(var == "TRINO_PLAY_CONTROL" && file.is_absolute());
        // Another editor on this project has another file: this one's is
        // named by its process.
        let name = file.file_name().unwrap().to_string_lossy();
        let own = std::process::id().to_string();
        assert!(name.split(['-', '.']).any(|w| w == own), "{name}");
        let read = || Control::read(&file).unwrap();
        assert_eq!(read(), Control::default());
        link.step().unwrap();
        link.step().unwrap();
        let paused = |steps| Control {
            paused: true,
            steps,
        };
        assert_eq!(read(), paused(2), "Step holds a running game first");
        link.set_paused(false).unwrap();
        assert!(!read().paused && !link.paused());
        drop(link);
        assert!(!file.exists());
    }

    /// The `showcase` template (Play here's runtime is the same code) as the
    /// runner drives it: it opens the scene it is asked for at the point,
    /// draws a saved scene again with the player where they were, keeps the
    /// last good one, and holds still while paused.
    #[test]
    fn the_template_opens_the_scene_follows_it_and_holds() {
        use showcase::ShowcaseGame;
        use trino_core::{BlobId, Game as _, InputState, Vec2};
        use trino_platform_pc::{HostedPlayLink, PcPlatform};

        let mut scene = Scene::new("harbor");
        let mut ground = Entity::new("ground");
        ground.collider = Some(trino_scene::ColliderComponent {
            shape: trino_scene::ShapeDef::Box {
                size: [100.0, 1.0, 100.0],
            },
            offset: [0.0, -0.5, 0.0],
            ..Default::default()
        });
        scene.entities.push(ground);
        let mut hero = Entity::new("hero");
        hero.tags.push("player".into());
        scene.entities.push(hero);
        let mut lamp = Entity::new("lamp");
        lamp.transform.pos = [1.0, 0.0, 0.0];
        scene.entities.push(lamp);
        let bake = |s: &Scene| {
            let lib = trino_scene::Library::default();
            trino_scene::bake::to_tscn_for(s, &lib, trino_scene::Target::Pc).0
        };
        let id = BlobId::from_path("scenes/harbor");
        let at = StartPoint {
            pos: Vec3::new(5.0, 0.0, -7.0),
            yaw: 1.0,
        };
        let mut platform = PcPlatform::new(&trino_core::Caps::PC);
        platform.insert_blob(id, bake(&scene));
        platform.set_play_link(Some(HostedPlayLink::new(Some(PlayRequest {
            scene: "scenes/harbor".into(),
            file: "scenes/harbor.scene.ron".into(),
            at: Some(at),
            entity: None,
        }))));
        let mut game = ShowcaseGame::with_screen(Vec2::new(320.0, 240.0));
        let update = |game: &mut ShowcaseGame, platform: &mut PcPlatform| {
            platform.hosted_play_link().unwrap().begin_update();
            let input = InputState::IDLE;
            game.update_with(platform, &input, &mut crate::play::NullAudio, 1.0 / 60.0);
        };
        let lamp_at = |game: &ShowcaseGame| {
            let id = game.world.find("lamp").expect("the harbor's lamp");
            game.world.get(id).unwrap().position().x
        };
        for _ in 0..30 {
            update(&mut game, &mut platform);
        }
        let stands = |game: &ShowcaseGame| (game.pos.x, game.pos.z, game.on_ground);
        assert_eq!(
            stands(&game),
            (5.0, -7.0, true),
            "at the point, on the floor"
        );
        assert_eq!(lamp_at(&game), 1.0);
        // The camera is behind the player, looking the way they face.
        let cam = game.camera();
        let ahead = cam.target - cam.eye;
        assert!((yaw_of(ahead) - at.yaw).abs() < 1e-3, "{}", yaw_of(ahead));

        // Saved with the lamp moved: drawn again, the player left alone.
        scene.entities[2].transform.pos = [9.0, 0.0, 0.0];
        platform.insert_blob(id, bake(&scene));
        update(&mut game, &mut platform);
        assert_eq!(lamp_at(&game), 1.0, "nobody said it changed yet");
        let link =
            |p: &mut PcPlatform, f: &dyn Fn(&mut HostedPlayLink)| f(p.hosted_play_link().unwrap());
        let saved = |l: &mut HostedPlayLink| l.push_change("scenes/harbor.scene.ron");
        link(&mut platform, &saved);
        update(&mut game, &mut platform);
        assert_eq!((lamp_at(&game), stands(&game)), (9.0, (5.0, -7.0, true)));

        // Bytes that are no scene: the last good one stays.
        platform.insert_blob(id, b"TSCN?".to_vec());
        link(&mut platform, &saved);
        update(&mut game, &mut platform);
        assert_eq!(lamp_at(&game), 9.0);

        // Paused, nothing moves; a Step moves it on; a save shows at once.
        let control =
            |paused, steps| move |l: &mut HostedPlayLink| l.set_control(Control { paused, steps });
        link(&mut platform, &control(true, 0));
        let held = game.state_hash();
        for _ in 0..5 {
            update(&mut game, &mut platform);
        }
        assert_eq!(game.state_hash(), held);
        link(&mut platform, &control(true, 1));
        update(&mut game, &mut platform);
        let stepped = game.state_hash();
        assert_ne!(stepped, held);
        update(&mut game, &mut platform);
        assert_eq!(game.state_hash(), stepped);
        scene.entities[2].transform.pos = [3.0, 0.0, 0.0];
        platform.insert_blob(id, bake(&scene));
        link(&mut platform, &saved);
        update(&mut game, &mut platform);
        assert_eq!(lamp_at(&game), 3.0);
    }

    /// Without a link the game is the one it always was: the same state,
    /// frame after frame, as one that was never offered anything.
    #[test]
    fn the_template_without_a_link_plays_as_before() {
        use showcase::ShowcaseGame;
        use trino_core::{Game as _, InputState, Vec2};
        use trino_platform_pc::{HostedPlayLink, PcPlatform};
        let screen = Vec2::new(320.0, 240.0);
        let (mut a, mut b) = (
            ShowcaseGame::with_screen(screen),
            ShowcaseGame::with_screen(screen),
        );
        let mut none = PcPlatform::new(&trino_core::Caps::PC);
        // A link that asks for nothing, as a run outside the editor has.
        let mut idle = PcPlatform::new(&trino_core::Caps::PC);
        idle.set_play_link(Some(HostedPlayLink::new(None)));
        for _ in 0..90 {
            idle.hosted_play_link().unwrap().begin_update();
            for (game, platform) in [(&mut a, &mut none), (&mut b, &mut idle)] {
                let input = InputState::IDLE;
                game.update_with(platform, &input, &mut crate::play::NullAudio, 1.0 / 60.0);
            }
            assert_eq!(a.state_hash(), b.state_hash());
        }
    }
}
