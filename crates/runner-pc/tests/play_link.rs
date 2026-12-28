//! The play link end to end in the runner (ADR 0100): a child process (this
//! test binary again, `PLAY_LINK_CHILD` set) runs a small game headless, as
//! the editor starts one, and prints what the link tells it. The parent
//! plays the editor: the variables, the control file, the saves on disk.
//! GPU-gated (`TRINO_REQUIRE_GPU=1` fails instead of skipping). The saves
//! need the watcher: `--features watch`.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use trino_core::{
    Audio, BakedScene, BlobId, Color, Game, InputState, Platform, Renderer, StartPoint, Vec3,
};
use trino_platform_pc::play_link::{self, CONTROLS_LINE, Control, PlayRequest};

/// Prints all the link says. `TAKES_CLOCK`: it takes Pause and Step too.
/// `CRASHES_AT`: the update it dies in.
#[derive(Default)]
struct Told {
    updates: u32,
    time: f32,
    scene: Option<BlobId>,
}

impl Told {
    /// Where the scene's `lamp` is, as baked now.
    fn lamp(&self, platform: &dyn Platform) -> String {
        let Some(bytes) = self.scene.and_then(|id| platform.blob(id)) else {
            return "none".into();
        };
        let scene = BakedScene::parse(bytes).unwrap();
        let p = scene
            .nodes()
            .find(|n| n.name.rsplit('/').next() == Some("lamp"))
            .map(|n| n.position());
        p.map_or("gone".into(), |p| format!("{},{},{}", p.x, p.y, p.z))
    }
}

impl Game for Told {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        _: &InputState,
        _: &mut dyn Audio,
        dt: f32,
    ) {
        self.updates += 1;
        let dies = std::env::var("CRASHES_AT").ok();
        if dies.is_some_and(|n| n == self.updates.to_string()) {
            panic!("the crash of the test");
        }
        let Some(link) = platform.play_link() else {
            if self.updates == 1 {
                println!("NO LINK");
            }
            return;
        };
        if std::env::var_os("ASKS_NOTHING").is_some() {
            self.time += dt;
            if self.updates == 150 {
                println!("RAN {:.3} s", self.time);
            }
            return;
        }
        let mut say = Vec::new();
        if self.updates == 1 {
            say.push(match link.start() {
                Some(s) => {
                    self.scene = Some(BlobId::from_path(s.scene));
                    let at = s.at.map(|a| {
                        let p = a.pos;
                        format!("{},{},{} yaw {:.1}", p.x, p.y, p.z, a.yaw.to_degrees())
                    });
                    format!("START {} {} {at:?} {:?}", s.scene, s.file, s.entity)
                }
                None => "START none".into(),
            });
        }
        while let Some(file) = link.next_change() {
            say.push(format!("CHANGED {file}"));
        }
        if std::env::var_os("TAKES_CLOCK").is_some() {
            match link.clock(dt) {
                Some(dt) => {
                    self.time += dt;
                    if self.updates.is_multiple_of(10) {
                        say.push(format!("RUNS at {:.4}", self.time));
                    }
                }
                None if self.updates.is_multiple_of(10) => {
                    say.push(format!("HELD at {:.4}", self.time));
                }
                None => {}
            }
        }
        if !say.is_empty() {
            say.push(format!("LAMP {}", self.lamp(platform)));
        }
        for line in say {
            println!("{line}");
        }
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

/// The game's process. Not a test of its own.
#[test]
#[ignore = "the child of the tests below"]
fn child() {
    let Some(root) = std::env::var_os("PLAY_LINK_CHILD") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut config = trino_runner_pc::RunConfig::new("told", root.clone());
    if std::env::var_os("PACKAGED").is_some() {
        let mut package = trino_runner_pc::PackageInfo::parse("name=told", &root);
        package.assets = config.baked_dir().display().to_string();
        config = config.with_package(package);
    }
    config.watch = vec!["levels".into(), "not-there".into()];
    trino_runner_pc::run(config, |_| Told::default());
}

struct Run {
    child: Child,
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl Run {
    fn start(root: &Path, vars: &[(&str, String)]) -> Run {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["child", "--exact", "--ignored", "--nocapture"])
            // As a host crate spells it: its own folder, and up.
            .env("PLAY_LINK_CHILD", root.join("pc/.."))
            .env("TRINO_HEADLESS", "1")
            .env("TRINO_SMOKE_FRAMES", "150")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        for v in play_link::VARS {
            cmd.env_remove(v);
        }
        cmd.envs(vars.iter().map(|(k, v)| (k, v)));
        let mut child = cmd.spawn().unwrap();
        let (tx, lines) = channel();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        Run {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    /// The first line from here on that `wanted` takes.
    fn wait(&mut self, what: &str, wanted: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + Duration::from_secs(120);
        while let Ok(line) = self
            .lines
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            self.seen.push(line.clone());
            if wanted(&line) {
                return line;
            }
        }
        panic!("never {what}; the game said {:#?}", self.seen);
    }

    /// Everything to its end; `None` without a GPU.
    fn finish(mut self) -> Option<Vec<String>> {
        let end = Instant::now() + Duration::from_secs(120);
        while let Ok(line) = self
            .lines
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            self.seen.push(line);
        }
        let _ = self.child.wait();
        if gpu_missing(&self.seen) {
            return None;
        }
        Some(std::mem::take(&mut self.seen))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn gpu_missing(lines: &[String]) -> bool {
    let missing = lines
        .iter()
        .any(|l| l.contains("TRINO_HEADLESS_ERROR") && l.contains("adapter"));
    if missing {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{lines:?}");
        eprintln!("skipping: no GPU");
    }
    missing
}

/// A project with no assets, two scenes and a folder of the game's own; the
/// manifest lists only `listed`.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for d in ["assets", "scenes", "levels", "pc"] {
        std::fs::create_dir_all(dir.path().join(d)).unwrap();
    }
    std::fs::write(
        dir.path().join("assets/manifest.toml"),
        "version = 1\n[scenes.main]\nfile = \"scenes/listed.scene.ron\"\n",
    )
    .unwrap();
    lamp(dir.path(), "listed", 1.0);
    lamp(dir.path(), "loose", 2.0);
    std::fs::write(dir.path().join("levels/one.txt"), "###\n").unwrap();
    dir
}

fn lamp(root: &Path, scene: &str, x: f32) {
    std::fs::write(
        root.join(format!("scenes/{scene}.scene.ron")),
        format!(
            "(version: 2, name: \"{scene}\", entities: [(name: \"lamp\", \
             transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)))])"
        ),
    )
    .unwrap();
}

fn request(scene: &str, file: &str) -> Vec<(&'static str, String)> {
    PlayRequest {
        scene: scene.into(),
        file: file.into(),
        at: Some(StartPoint {
            pos: Vec3::new(1.5, 0.0, -3.0),
            yaw: std::f32::consts::FRAC_PI_2,
        }),
        entity: Some("town/lamp".into()),
    }
    .vars()
}

/// The scene, the point and the entity reach the game, and the scene's baked
/// bytes are there whether the manifest lists it or not. A scene that can't
/// be baked, or a file of the game's own format, is still named.
#[test]
fn the_game_is_told_what_to_open() {
    let dir = project();
    std::fs::write(dir.path().join("scenes/torn.scene.ron"), "(version: 2, na").unwrap();
    for (scene, file, lamp) in [
        ("scenes/main", "scenes/listed.scene.ron", "1,0,0"),
        ("scenes/loose", "scenes/loose.scene.ron", "2,0,0"),
        ("scenes/torn", "scenes/torn.scene.ron", "none"),
        ("levels/one.txt", "levels/one.txt", "none"),
    ] {
        let Some(said) = Run::start(dir.path(), &request(scene, file)).finish() else {
            return;
        };
        let start = format!("START {scene} {file} Some(\"1.5,0,-3 yaw 90.0\") Some(\"town/lamp\")");
        assert!(said.contains(&start), "{start}: {said:#?}");
        assert!(said.contains(&format!("LAMP {lamp}")), "{said:#?}");
        assert!(
            said.iter()
                .any(|l| l.starts_with("TRINO_RUN_OK frames=150"))
        );
    }
}

/// A run nobody asks anything of has no link, headless; a recorded, a
/// replayed or an online one, and a package, have none whatever they are
/// asked.
#[test]
fn a_plain_or_a_recorded_run_has_no_link() {
    let dir = project();
    let Some(said) = Run::start(dir.path(), &[]).finish() else {
        return;
    };
    assert!(said.contains(&"NO LINK".to_string()), "{said:#?}");
    let recording = dir.path().join("a.trec").display().to_string();
    // (The recording is there to be replayed once it is made.)
    for (k, v) in [
        ("TRINO_RECORD", recording.as_str()),
        ("TRINO_REPLAY", recording.as_str()),
        ("TRINO_NET", "host"),
        ("PACKAGED", "1"),
    ] {
        let mut vars = request("scenes/loose", "scenes/loose.scene.ron");
        vars.push((k, v.to_string()));
        let said = Run::start(dir.path(), &vars).finish().unwrap();
        assert!(said.contains(&"NO LINK".to_string()), "{k}: {said:#?}");
        assert!(said.iter().any(|l| l.starts_with("TRINO_RUN_OK")), "{k}");
    }
}

/// The input a crash report keeps is what the game simulated: the frames a
/// Pause held are not in it, a Step is.
#[test]
fn a_crash_report_leaves_out_the_frames_a_pause_held() {
    let dir = project();
    let control = dir.path().join("control.txt");
    Control {
        paused: true,
        steps: 2,
    }
    .write(&control)
    .unwrap();
    let saves = dir.path().join("saves");
    let run = Run::start(
        dir.path(),
        &[
            (play_link::CONTROL, control.display().to_string()),
            ("TAKES_CLOCK", "1".into()),
            ("CRASHES_AT", "40".into()),
            ("TRINO_SAVE_DIR", saves.display().to_string()),
        ],
    );
    let Some(said) = run.finish() else {
        return;
    };
    fn recordings(dir: &Path) -> Vec<PathBuf> {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.flat_map(|f| match f.path() {
            d if d.is_dir() => recordings(&d),
            f => vec![f],
        })
        .filter(|f| f.extension().is_some_and(|e| e == "trec"))
        .collect()
    }
    let found = recordings(&saves);
    assert_eq!(found.len(), 1, "{found:?}: {said:#?}");
    let header = trino_core::replay::Header::parse(&std::fs::read(&found[0]).unwrap()).unwrap();
    assert_eq!(header.frames, 2, "the two steps, of 39 updates");
}

/// A game that asks nothing runs its frames to the end under a pause, says
/// nothing of controls, and the run says once that it did not ask.
#[test]
fn a_game_that_asks_nothing_plays_as_it_did() {
    let dir = project();
    let control = dir.path().join("control.txt");
    Control {
        paused: true,
        steps: 0,
    }
    .write(&control)
    .unwrap();
    let mut vars = request("scenes/loose", "scenes/loose.scene.ron");
    vars.push((play_link::CONTROL, control.display().to_string()));
    vars.push(("ASKS_NOTHING", "1".into()));
    let Some(said) = Run::start(dir.path(), &vars).finish() else {
        return;
    };
    assert!(
        said.iter()
            .any(|l| l.starts_with("TRINO_RUN_OK frames=150"))
    );
    assert!(said.contains(&"RAN 2.500 s".to_string()), "{said:#?}");
    assert!(!said.iter().any(|l| l == CONTROLS_LINE), "{said:#?}");
    let hint = said
        .iter()
        .filter(|l| l.contains("does not ask which scene"));
    assert_eq!(hint.count(), 1, "{said:#?}");
}

/// Pause holds the game's time, each Step adds a sixtieth, and letting go
/// runs on; the editor learns from one line that the game takes them. Frames
/// last what they would in a window.
#[test]
fn pause_and_step_reach_a_game_that_takes_them() {
    let dir = project();
    let control = dir.path().join("control.txt");
    let set = |paused, steps| Control { paused, steps }.write(&control).unwrap();
    set(true, 0);
    let mut run = Run::start(
        dir.path(),
        &[
            (play_link::CONTROL, control.display().to_string()),
            ("TAKES_CLOCK", "1".into()),
            ("TRINO_SMOKE_FRAMES", "100000".into()),
        ],
    );
    let line = run.wait("ran", |l| {
        l == CONTROLS_LINE || l.contains("HEADLESS_ERROR")
    });
    if gpu_missing(&[line]) {
        return;
    }
    assert!(
        run.seen.contains(&"START none".to_string()),
        "{:#?}",
        run.seen
    );
    let held = |l: &str| l.starts_with("HELD at ");
    for _ in 0..3 {
        assert_eq!(run.wait("held", held), "HELD at 0.0000");
    }
    let t = Instant::now();
    set(true, 2);
    run.wait("stepped", |l| l == "HELD at 0.0333");
    for _ in 0..3 {
        assert_eq!(run.wait("held", held), "HELD at 0.0333");
    }
    // Three times ten frames at 60 a second, all of them after the steps.
    assert!(
        t.elapsed() > Duration::from_millis(250),
        "{:?}",
        t.elapsed()
    );
    // It runs on, and holds again where it got to. (Lines from before it ran
    // may still wait to be read: the ones after `RUNS` are not those.)
    let at = |l: &str| -> f32 { l.rsplit(' ').next().unwrap().parse().unwrap() };
    set(false, 2);
    let ran = run.wait("ran on", |l| l.starts_with("RUNS at ") && at(l) > 0.1);
    set(true, 2);
    let after = run.wait("held again", held);
    assert!(at(&after) >= at(&ran), "{ran}, then {after}");
    assert_eq!(run.wait("held", held), after);
}

/// A saved scene, prefab, asset or file of the game's own is told once, with
/// the new bytes already there, and the open scene is baked again though no
/// manifest lists it.
#[cfg(feature = "watch")]
#[test]
fn a_file_saved_while_it_runs_is_told_with_its_new_bytes() {
    let dir = project();
    let root = dir.path();
    let mut vars = request("scenes/loose", "scenes/loose.scene.ron");
    vars.push((
        play_link::CONTROL,
        root.join("no-control").display().to_string(),
    ));
    vars.push(("TRINO_SMOKE_FRAMES", "100000".into()));
    let mut run = Run::start(root, &vars);
    let line = run.wait("started", |l| {
        l.starts_with("LAMP") || l.contains("HEADLESS_ERROR")
    });
    if gpu_missing(&[line]) {
        return;
    }
    lamp(root, "loose", 7.0);
    run.wait("told", |l| l == "CHANGED scenes/loose.scene.ron");
    assert_eq!(run.wait("baked", |l| l.starts_with("LAMP")), "LAMP 7,0,0");
    // A half-written scene is told too, and the last good one stays.
    std::fs::write(root.join("scenes/loose.scene.ron"), "(version: 2, na").unwrap();
    run.wait("told", |l| l == "CHANGED scenes/loose.scene.ron");
    assert_eq!(run.wait("kept", |l| l.starts_with("LAMP")), "LAMP 7,0,0");
    lamp(root, "loose", 8.0);
    run.wait("mended", |l| l == "LAMP 8,0,0");
    // The game's own folder.
    std::fs::write(root.join("levels/one.txt"), "#.#\n").unwrap();
    run.wait("its own level", |l| l == "CHANGED levels/one.txt");
}

/// The open scene is made of its prefabs too: one that is saved changes the
/// scene's bytes, though no manifest lists it and its own file is as it was.
#[cfg(feature = "watch")]
#[test]
fn the_open_scene_is_baked_again_when_its_prefab_changes() {
    let dir = project();
    let root = dir.path();
    std::fs::create_dir_all(root.join("prefabs")).unwrap();
    let post = |x: f32| {
        std::fs::write(
            root.join("prefabs/post.prefab.ron"),
            format!(
                "(version: 2, root: (name: \"post\", children: [(name: \"lamp\", \
                 transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)))]))"
            ),
        )
        .unwrap();
    };
    post(3.0);
    std::fs::write(
        root.join("scenes/loose.scene.ron"),
        "(version: 2, name: \"loose\", entities: [(name: \"corner\", \
         prefab: Some((path: \"prefabs/post\")))])",
    )
    .unwrap();
    let mut vars = request("scenes/loose", "scenes/loose.scene.ron");
    let control = root.join("no-control").display().to_string();
    vars.push((play_link::CONTROL, control));
    vars.push(("TRINO_SMOKE_FRAMES", "100000".into()));
    let mut run = Run::start(root, &vars);
    let line = run.wait("started", |l| {
        l.starts_with("LAMP") || l.contains("HEADLESS_ERROR")
    });
    if gpu_missing(std::slice::from_ref(&line)) {
        return;
    }
    assert_eq!(line, "LAMP 3,0,0");
    post(4.0);
    run.wait("told", |l| l == "CHANGED prefabs/post.prefab.ron");
    assert_eq!(run.wait("baked", |l| l.starts_with("LAMP")), "LAMP 4,0,0");
}

/// The editor opens a scene wherever the project keeps it: a save of one
/// outside `scenes/` reaches the game too, listed in the manifest or not. One
/// in the project's own folder is not followed, and the run says so.
#[cfg(feature = "watch")]
#[test]
fn a_scene_kept_outside_the_scenes_folder_is_followed() {
    let dir = project();
    let root = dir.path();
    std::fs::create_dir_all(root.join("game/maps")).unwrap();
    for listed in [false, true] {
        lamp(root, "../game/maps/far", 5.0);
        let manifest = match listed {
            true => "version = 1\n[scenes.far]\nfile = \"game/maps/far.scene.ron\"\n",
            false => "version = 1\n",
        };
        std::fs::write(root.join("assets/manifest.toml"), manifest).unwrap();
        let name = if listed {
            "scenes/far"
        } else {
            "game/maps/far"
        };
        let mut vars = request(name, "game/maps/far.scene.ron");
        let control = root.join("no-control").display().to_string();
        vars.push((play_link::CONTROL, control));
        vars.push(("TRINO_SMOKE_FRAMES", "100000".into()));
        let mut run = Run::start(root, &vars);
        let line = run.wait("started", |l| {
            l.starts_with("LAMP") || l.contains("HEADLESS_ERROR")
        });
        if gpu_missing(std::slice::from_ref(&line)) {
            return;
        }
        assert_eq!(line, "LAMP 5,0,0", "listed: {listed}");
        lamp(root, "../game/maps/far", 6.0);
        run.wait("told", |l| l == "CHANGED game/maps/far.scene.ron");
        assert_eq!(run.wait("baked", |l| l.starts_with("LAMP")), "LAMP 6,0,0");
    }
    std::fs::write(root.join("assets/manifest.toml"), "version = 1\n").unwrap();
    std::fs::rename(
        root.join("game/maps/far.scene.ron"),
        root.join("far.scene.ron"),
    )
    .unwrap();
    let said = Run::start(root, &request("far", "far.scene.ron")).finish();
    let said = said.unwrap();
    assert!(said.contains(&"LAMP 6,0,0".to_string()), "{said:#?}");
    let warned = |l: &String| l.contains("far.scene.ron is in no folder of the project's");
    assert!(said.iter().any(warned), "{said:#?}");
}
