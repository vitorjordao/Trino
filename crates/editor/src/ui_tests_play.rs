//! Headless flows of playing the project's own game from the editor (ADR
//! 0100): what the Play button runs and where the game starts, Pause and
//! Step, the project's command after a save, and the whole of it with a real
//! game made from a template. With the helpers of [`crate::ui_tests`],
//! `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests_play -- --ignored --test-threads=1
//! ```
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_core::Vec3;
use trino_platform_pc::play_link::{CONTROLS_LINE, Control};

use crate::app::{App, Cmd, Leave, Tab};
use crate::log::Level;
use crate::play_game::{PlayMode, StartAt};
use crate::ui_tests::{click, leave_temp_project, temp_project_app_with, wait_for};

const SIZE: egui::Vec2 = egui::vec2(1600.0, 1000.0);
/// The smallest window the editor opens in.
const SMALL: egui::Vec2 = egui::vec2(960.0, 600.0);

type Ui = Harness<'static, App>;

fn run(h: &mut Ui, cmd: Cmd) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(3);
}

fn key(h: &mut Ui, key: egui::Key) {
    h.key_press(key);
    h.run_steps(3);
}

fn said(a: &App, text: &str) -> bool {
    a.log.entries.iter().any(|e| e.text.contains(text))
}

fn write(project: &Path, rel: &str, text: &str) {
    let path = project.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn script(project: &Path, rel: &str, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    write(project, rel, &format!("#!/bin/sh\n{text}"));
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(project.join(rel), mode).unwrap();
}

/// A project with a game (`kart`) that a script stands in for: it writes the
/// link's variables and its arguments down, says that it takes Pause when
/// `takes-pause` is there, and lives until it is stopped.
fn kart(project: &Path) {
    std::fs::remove_dir_all(project.join("examples")).unwrap();
    write(project, "trino.toml", "[project]\nname = \"kart\"\n");
    write(project, "Cargo.toml", "[workspace]\nmembers = [\"pc\"]\n");
    write(
        project,
        "pc/Cargo.toml",
        "[package]\nname = \"kart-pc\"\n[[bin]]\nname = \"kart\"\npath = \"src/main.rs\"\n",
    );
    write(project, "pc/src/main.rs", "fn main() {}\n");
    script(
        project,
        "fake-cargo.sh",
        &format!(
            "echo game >> order.txt\n\
             {{ echo \"args=$*\"; env | grep -E '^TRINO_(PLAY|SCENE)' | sort; }} > call.txt\n\
             echo '     Running `target/debug/kart`' >&2\n\
             if [ -f takes-pause ]; then echo '{CONTROLS_LINE}'; fi\n\
             echo 'the game runs'\n\
             exec sleep 600\n"
        ),
    );
}

/// `$CARGO` for the time a test runs; the one there was comes back.
struct Cargo(Option<std::ffi::OsString>);

impl Cargo {
    fn is(program: PathBuf) -> Cargo {
        let before = std::env::var_os("CARGO");
        // SAFETY: --ignored --test-threads=1 only (module docs).
        unsafe { std::env::set_var("CARGO", program) };
        Cargo(before)
    }
}

impl Drop for Cargo {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe {
            match self.0.take() {
                Some(c) => std::env::set_var("CARGO", c),
                None => std::env::remove_var("CARGO"),
            }
        }
    }
}

/// The scene's player: its place in the tree, its names from the root, where
/// it stands.
fn player(a: &App) -> (Vec<usize>, String, Vec3) {
    fn find(all: &[trino_scene::Entity], at: &mut Vec<usize>) -> bool {
        all.iter().enumerate().any(|(i, e)| {
            at.push(i);
            let found = e.tags.iter().any(|t| t == "player") || find(&e.children, at);
            if !found {
                at.pop();
            }
            found
        })
    }
    let scene = &a.doc.scene;
    let mut path = Vec::new();
    assert!(find(&scene.entities, &mut path), "a player");
    let pos = crate::ops::world_position(scene, &path).unwrap();
    let name = scene.draw_name(&path).unwrap();
    (path, name, pos)
}

/// Start what the button plays, and read what the game was given.
fn play(h: &mut Ui, project: &Path) -> BTreeMap<String, String> {
    let _ = std::fs::remove_file(project.join("call.txt"));
    run(h, Cmd::TogglePlay);
    wait_for(h, "the game to run", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    let call = std::fs::read_to_string(project.join("call.txt")).unwrap();
    call.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn stop(h: &mut Ui) {
    run(h, Cmd::TogglePlay);
    assert!(h.state().play.is_none());
}

fn menu(h: &mut Ui) {
    click(h, crate::theme::icon::CARET_DOWN);
    h.run_steps(3);
}

/// The Play menu: a project with a game plays it on the open scene; the start
/// is the scene's own, the Scene view's focus or the selected entity; from
/// its own beginning the game is asked for nothing. The scene's edits are in
/// its file by then, and a scene with no file is not asked for.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_the_game_here_asks_for_the_open_scene_at_the_chosen_point() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| kart(p)) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Cargo::is(project.join("fake-cargo.sh"));
    assert_eq!(h.state().play_mode(), PlayMode::GameHere);
    h.state_mut().doc.scene.entities[0].transform.pos[1] += 0.25;
    h.run_steps(2);
    assert!(h.state().doc.dirty());

    let call = play(&mut h, project);
    assert!(!h.state().doc.dirty(), "saved first");
    assert_eq!(call["args"], "run -p kart-pc");
    assert_eq!(call["TRINO_PLAY_SCENE"], "scenes/showcase");
    assert_eq!(call["TRINO_PLAY_FILE"], "scenes/showcase.scene.ron");
    let names: Vec<_> = call.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "TRINO_PLAY_CONTROL",
            "TRINO_PLAY_FILE",
            "TRINO_PLAY_SCENE",
            "args"
        ],
        "no point asked for, and not the scene player's variable"
    );
    let control = PathBuf::from(&call["TRINO_PLAY_CONTROL"]);
    assert_eq!(Control::read(&control), Some(Control::default()));
    stop(&mut h);
    assert!(!control.exists(), "the run's file goes with it");

    // From the menu: the view's focus.
    menu(&mut h);
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "the Play menu");
    click(&mut h, "Start the game at");
    h.run_steps(3);
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "the start points");
    click(&mut h, StartAt::View.label());
    h.run_steps(2);
    assert_eq!(h.state().play_choice.at, StartAt::View);
    key(&mut h, egui::Key::Escape);
    let (eye, target) = (Vec3::new(3.0, 6.0, -2.0), Vec3::new(3.0, 1.0, 4.0));
    h.state_mut().scene_view.cam.look_from(eye, target);
    let call = play(&mut h, project);
    let numbers = |v: &str| -> Vec<f32> { v.split(',').map(|n| n.parse().unwrap()).collect() };
    let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
    let at = numbers(&call["TRINO_PLAY_AT"]);
    assert!(at.len() == 3 && near(&at, &[3.0, 1.0, 4.0]), "{at:?}");
    assert!(
        near(&numbers(&call["TRINO_PLAY_YAW"]), &[0.0]),
        "looks along +Z"
    );
    assert!(!call.contains_key("TRINO_PLAY_ENTITY"));
    stop(&mut h);

    // The selected entity, by its names.
    h.state_mut().play_choice.at = StartAt::Selection;
    let (path, name, stands) = player(h.state());
    run(&mut h, Cmd::Select(Some(path)));
    let call = play(&mut h, project);
    assert_eq!(
        (name.as_str(), &call["TRINO_PLAY_ENTITY"]),
        ("gameplay/hero", &name)
    );
    let at = numbers(&call["TRINO_PLAY_AT"]);
    let stood = [stands.x, stands.y, stands.z];
    assert!(near(&at, &stood), "{at:?} {stood:?}");
    stop(&mut h);
    // None selected: said, and the scene's own start.
    run(&mut h, Cmd::Select(None));
    let call = play(&mut h, project);
    assert!(call.contains_key("TRINO_PLAY_SCENE") && !call.contains_key("TRINO_PLAY_AT"));
    assert!(said(h.state(), "nothing is selected"));
    stop(&mut h);

    // The game from its beginning.
    menu(&mut h);
    click(&mut h, "Play the game (kart)");
    wait_for(&mut h, "the game to run", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    assert_eq!(h.state().play_mode(), PlayMode::Game);
    let call = std::fs::read_to_string(project.join("call.txt")).unwrap();
    assert!(!call.contains("TRINO_PLAY_SCENE") && call.contains("TRINO_PLAY_CONTROL"));
    stop(&mut h);

    // A scene that was never saved: no file appears, nothing is asked.
    h.state_mut().play_choice.mode = Some(PlayMode::GameHere);
    h.state_mut().doc.path = "scenes/never-saved.scene.ron".into();
    let call = play(&mut h, project);
    assert!(!call.contains_key("TRINO_PLAY_SCENE"));
    assert!(said(h.state(), "has no file yet"));
    assert!(!project.join("scenes/never-saved.scene.ron").exists());
    stop(&mut h);
    assert_eq!(h.state().log.counts().1, 0);
    leave_temp_project(&repo);
}

/// The choice is the project's: kept in its build tree by a person's editor,
/// read again at the next start, and left alone by a scripted run.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_play_buttons_choice_is_remembered_per_project() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| kart(p)) else {
        return;
    };
    let kept = tmp.path().join("target/editor/play.txt");
    // Scripted: Play here is picked, and nothing is written.
    menu(&mut h);
    click(&mut h, "Play here (in the Game view)");
    h.run_steps(3);
    assert!(h.state().game_view.play.is_some());
    assert_eq!(h.state().play_mode(), PlayMode::Here);
    assert!(!kept.exists());
    // The button (and Ctrl+P) repeats it.
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().game_view.play.is_none());
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().game_view.play.is_some() && h.state().play.is_none());
    run(&mut h, Cmd::TogglePlay);

    // A person's editor.
    crate::scenes::set_interactive(true);
    menu(&mut h);
    click(&mut h, "Start the game at");
    h.run_steps(3);
    click(&mut h, StartAt::Selection.label());
    h.run_steps(2);
    h.state_mut().pick_play(PlayMode::GameHere);
    let next = crate::play_game::PlayChoice::load(Path::new(""));
    let elsewhere = crate::play_game::PlayChoice::load(&repo.join("templates"));
    crate::scenes::set_interactive(false);
    assert_eq!(
        (next.mode, next.at),
        (Some(PlayMode::GameHere), StartAt::Selection)
    );
    assert_eq!(elsewhere.mode, None, "another project has its own");
    assert_eq!(
        std::fs::read_to_string(kept).unwrap(),
        "play game-here\nat selection\n"
    );
    leave_temp_project(&repo);
}

/// Pause and Step beside Stop: off, with the reason, for a game that does not
/// take them; for one that does, the buttons and F9 / F10 write what the game
/// reads, and the game's line about it is not in the Console.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn pause_and_step_are_offered_to_a_game_that_takes_them() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SMALL, |_, p| kart(p)) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Cargo::is(project.join("fake-cargo.sh"));
    let call = play(&mut h, project);
    let file = PathBuf::from(&call["TRINO_PLAY_CONTROL"]);
    let control = |paused, steps| Some(Control { paused, steps });
    wait_for(&mut h, "the game", |a| said(a, "the game runs"));
    assert!(h.state().play_takes_pause().is_err());
    click(&mut h, crate::theme::icon::PAUSE);
    key(&mut h, egui::Key::F9);
    key(&mut h, egui::Key::F10);
    assert_eq!(Control::read(&file), control(false, 0), "nobody asked it");
    assert_eq!(h.state().log.counts().1, 0);
    stop(&mut h);

    write(project, "takes-pause", "");
    let call = play(&mut h, project);
    let file = PathBuf::from(&call["TRINO_PLAY_CONTROL"]);
    wait_for(&mut h, "the game's answer", |a| {
        a.play_takes_pause().is_ok()
    });
    crate::layout_audit::assert_clean(&mut h, SMALL, true, "a game that takes Pause");
    click(&mut h, crate::theme::icon::PAUSE);
    h.run_steps(2);
    assert_eq!(Control::read(&file), control(true, 0));
    assert!(h.query_by_label_contains("paused").is_some());
    crate::layout_audit::assert_clean(&mut h, SMALL, true, "a paused game");
    click(&mut h, crate::theme::icon::SKIP_FORWARD);
    h.run_steps(2);
    key(&mut h, egui::Key::F10);
    assert_eq!(Control::read(&file), control(true, 2));
    key(&mut h, egui::Key::F9);
    assert_eq!(Control::read(&file), control(false, 2));
    // Step on a running game holds it.
    key(&mut h, egui::Key::F10);
    assert_eq!(Control::read(&file), control(true, 3));
    assert!(!said(h.state(), "TRINO_PLAY_CONTROLS"));
    stop(&mut h);
    assert!(!h.state().play_paused(), "the next game starts running");
    leave_temp_project(&repo);
}

/// Pause and Step on Play here: the game holds, goes one sixtieth on, and
/// runs again.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn pause_and_step_hold_play_here() {
    use trino_core::Game as _;
    let Some((mut h, _tmp, repo)) = temp_project_app_with(SIZE, |_, _| {}) else {
        return;
    };
    let hash = |h: &Ui| h.state().game_view.play.as_ref().unwrap().game.state_hash();
    run(&mut h, Cmd::PlayHere);
    h.run_steps(3);
    let before = hash(&h);
    h.run_steps(5);
    assert_ne!(hash(&h), before, "it runs");
    click(&mut h, crate::theme::icon::PAUSE);
    h.run_steps(2);
    let held = hash(&h);
    h.run_steps(8);
    assert_eq!(hash(&h), held);
    assert!(h.query_by_label_contains("paused").is_some());
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "Play here paused");
    click(&mut h, crate::theme::icon::SKIP_FORWARD);
    h.run_steps(8);
    let stepped = hash(&h);
    assert_ne!(stepped, held, "one step");
    h.run_steps(8);
    assert_eq!(hash(&h), stepped, "and no more");
    key(&mut h, egui::Key::F9);
    h.run_steps(5);
    assert_ne!(hash(&h), stepped, "it goes on");
    leave_temp_project(&repo);
}

/// The project's command after a save: opening the project and a change from
/// outside run nothing; the first save asks in the Console, and Allow there
/// runs it; its output and its failure are in the Console; Play and leaving
/// wait for it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn the_projects_command_runs_after_a_save_and_says_how_it_went() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        write(
            p,
            "trino.toml",
            "[project]\nname = \"kart\"\n[editor]\nafter_save = [\"./bake.sh\", \"{files}\"]\n",
        );
        script(
            p,
            "bake.sh",
            "echo \"baking $*\"\n\
             while [ -f wait ]; do sleep 0.05; done\n\
             if [ -f fail ]; then echo 'error: no exit in this level' >&2; exit 3; fi\n\
             echo bake >> order.txt\n",
        );
    }) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Cargo::is(project.join("fake-cargo.sh"));
    let order = || std::fs::read_to_string(project.join("order.txt")).unwrap_or_default();
    let nudge = |h: &mut Ui| {
        h.state_mut().doc.scene.entities[0].transform.pos[1] += 0.25;
        h.run_steps(2);
    };
    let idle = |a: &App| !a.after_save.busy();

    // A text editor's save reloads the scene and runs nothing.
    let file = project.join("scenes/showcase.scene.ron");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("// touched\n{text}")).unwrap();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(1) {
        h.run_steps(1);
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!said(h.state(), "bake.sh"), "nobody saved in the editor");

    // The first save asks. The button is in the Console, with the command.
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    h.run_steps(5);
    assert!(said(h.state(), "./bake.sh {files}"));
    assert!(!said(h.state(), "baking"), "not before the answer");
    run(&mut h, Cmd::FocusTab(Tab::Console));
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "the question in the Console");
    click(&mut h, "Allow");
    wait_for(&mut h, "the command", |a| said(a, "after the save: done"));
    assert!(said(h.state(), "baking scenes/showcase.scene.ron"));
    assert_eq!(order(), "bake\n");

    // Edits the editor keeps by itself are not a save, allowed or not.
    let keep = crate::autosave::Autosave::start(project, Duration::from_secs(3600));
    h.state_mut().autosave = Some(keep.unwrap());
    nudge(&mut h);
    h.state_mut().keep_unsaved();
    h.state().autosave.as_ref().unwrap().wait();
    let mut sessions = std::fs::read_dir(project.join(crate::autosave::DIR)).unwrap();
    assert!(sessions.any(|d| d.unwrap().path().join("index.ron").exists()));
    h.run_steps(5);
    assert!(idle(h.state()) && order() == "bake\n");

    // It fails: an error with the line that says why.
    write(project, "fail", "");
    run(&mut h, Cmd::Save);
    wait_for(&mut h, "the failure", |a| {
        a.log.entries.iter().any(|e| {
            e.level == Level::Error
                && e.text.contains("`./bake.sh {files}` failed")
                && e.text.contains("no exit in this level")
        })
    });
    std::fs::remove_file(project.join("fail")).unwrap();

    // Play's own save: the game starts when the level is made.
    std::fs::remove_file(project.join("order.txt")).unwrap();
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().after_save.busy() && h.state().play.is_none());
    let pill = format!("{} after the save", crate::theme::icon::FLOPPY_DISK);
    assert!(h.query_by_label(&pill).is_some());
    std::fs::remove_file(project.join("wait")).unwrap();
    wait_for(&mut h, "the game to run", |a| {
        a.play.as_ref().is_some_and(|p| !p.building)
    });
    assert_eq!(order(), "bake\ngame\n");
    stop(&mut h);

    // Leaving with it running: it ends first; Close Now does not wait.
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    assert!(h.state().after_save.busy());
    let ctx = h.ctx.clone();
    h.state_mut().leave(&ctx, Leave::Launcher);
    h.run_steps(3);
    assert!(!h.state().close_project, "held");
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "leaving after a save");
    click(&mut h, "Cancel");
    h.run_steps(2);
    assert!(h.state().closing.is_none() && h.state().after_save.busy());
    h.state_mut().leave(&ctx, Leave::Launcher);
    h.run_steps(2);
    std::fs::remove_file(project.join("wait")).unwrap();
    wait_for(&mut h, "the editor to leave", |a| a.close_project);
    assert!(idle(h.state()));
    assert_eq!(order(), "bake\ngame\nbake\n", "it ran to its end");

    // Taken back in the File menu: a save runs nothing.
    h.state_mut().close_project = false;
    click(&mut h, "File");
    h.run_steps(3);
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "the File menu with a command");
    click(&mut h, "Run the Project's Command After a Save");
    key(&mut h, egui::Key::Escape);
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    h.run_steps(5);
    assert!(idle(h.state()) && order() == "bake\ngame\nbake\n");
    leave_temp_project(&repo);
}

/// The newest captured picture, whole: the runner writes them in order, so
/// the one before the last is complete.
fn newest(dir: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let path = pictures(dir).into_iter().rev().nth(1)?;
    let bytes = std::fs::read(&path).ok()?;
    Some((path, bytes))
}

/// The pictures of a run so far, in the order they were taken.
fn pictures(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .collect();
    all.sort();
    all
}

/// The acceptance of issue #328 with a real game: a project made from the
/// `showcase` template, built by cargo and started by the editor, opens on
/// the edited scene at the chosen point; Pause holds its picture and Step
/// changes it; an entity moved and saved is in the picture without a restart,
/// and moved back the picture is the one it was.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_template_game_opens_on_the_edited_scene_and_follows_it() {
    use trino_scaffold::{Demo, EngineSource, Names, Template, scaffold};
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        // The template's own files, where the helper had put the engine's.
        for f in std::fs::read_dir(p).unwrap().flatten() {
            std::fs::remove_dir_all(f.path()).unwrap();
        }
        scaffold(
            &engine,
            p,
            &Names::new("harbor-walk").unwrap(),
            &EngineSource::Path(engine.clone()),
            Template::Demo(Demo::Showcase),
        )
        .unwrap();
    }) else {
        return;
    };
    let shots = tmp.path().join("shots");
    let vars = [
        ("CARGO_TARGET_DIR", engine.join("target").into_os_string()),
        ("CARGO_NET_OFFLINE", "true".into()),
        ("TRINO_HEADLESS", "1".into()),
        ("TRINO_SMOKE_FRAMES", "10000000".into()),
        ("TRINO_CAPTURE", shots.clone().into_os_string()),
        ("TRINO_CAPTURE_EVERY", "10".into()),
    ];
    let before: Vec<_> = vars
        .iter()
        .map(|(k, _)| (*k, std::env::var_os(k)))
        .collect();
    for (k, v) in &vars {
        // SAFETY: --ignored --test-threads=1 only (module docs).
        unsafe { std::env::set_var(k, v) };
    }
    let wait_long = |h: &mut Ui, what: &str, done: &dyn Fn(&App) -> bool| {
        let t = Instant::now();
        while !done(h.state()) {
            let ended = h.state().play.is_none();
            let lines = || {
                let all: Vec<_> = h.state().log.entries.iter().map(|e| &e.text).collect();
                all[all.len().saturating_sub(40)..].to_vec()
            };
            assert!(!ended, "{what}: the game ended: {:#?}", lines());
            assert!(t.elapsed().as_secs() < 1500, "never {what}: {:#?}", lines());
            h.run_steps(1);
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    // Two pictures in a row that are the same, both drawn after the call: the
    // game holds. (A slow editor leaves several pictures of each step, the
    // same too; and a thread of the runner's writes them, with at most eight
    // on their way: six in its queue, one before it and one after.)
    let still = |h: &mut Ui, what: &str| -> Vec<u8> {
        let t = Instant::now();
        let old = pictures(&shots).len() + 8;
        let newest = |dir: &Path| (pictures(dir).len() > old + 1).then(|| newest(dir))?;
        let mut last = None;
        loop {
            assert!(t.elapsed().as_secs() < 60, "never still: {what}");
            h.run_steps(1);
            std::thread::sleep(Duration::from_millis(50));
            let now = newest(&shots);
            if let (Some((a, was)), Some((b, is))) = (&last, &now)
                && a != b
            {
                if was == is {
                    return is.clone();
                }
                last = now;
            } else if last.is_none() {
                last = now;
            }
        }
    };
    // A held picture that is not `was`.
    let changed = |h: &mut Ui, was: &[u8], what: &str| -> Vec<u8> {
        let t = Instant::now();
        loop {
            let now = still(h, what);
            if now != was {
                return now;
            }
            assert!(t.elapsed().as_secs() < 60, "never changed: {what}");
        }
    };

    assert!(h.state().has_game);
    assert_eq!(h.state().play_mode(), PlayMode::GameHere);
    // An edit that is only in the editor, and a start by the view's focus:
    // beside where the player stands.
    let (_, _, stands) = player(h.state());
    let start = stands + Vec3::new(0.5, 0.25, 0.5);
    let eye = start + Vec3::new(0.0, 3.0, -6.0);
    h.state_mut().play_choice.at = StartAt::View;
    h.state_mut().scene_view.cam.look_from(eye, start);
    let mut mark = trino_scene::Entity::new("mark");
    mark.transform.pos = [start.x + 1.0, start.y + 0.5, start.z + 2.5];
    mark.model = h
        .state()
        .doc
        .scene
        .entities
        .iter()
        .find_map(|e| e.model.clone());
    assert!(mark.model.is_some(), "a model of the scene's to look for");
    run(
        &mut h,
        Cmd::Create {
            parent: None,
            entity: Box::new(mark),
        },
    );
    let place = h
        .state()
        .doc
        .scene
        .entities
        .iter()
        .position(|e| e.name == "mark")
        .unwrap();
    assert!(h.state().doc.dirty());
    run(&mut h, Cmd::TogglePlay);
    wait_long(&mut h, "the game to open the scene", &|a| {
        said(a, "playing scenes/showcase from")
    });
    // (The line has the player's middle: half a body over the point.)
    let line = h
        .state()
        .log
        .entries
        .iter()
        .find(|e| e.text.contains("playing scenes/showcase from"))
        .map(|e| e.text.clone())
        .unwrap();
    let at: Vec<f32> = line
        .split("from ")
        .nth(1)
        .unwrap()
        .split(", ")
        .map(|n| n.parse().unwrap())
        .collect();
    assert!(
        (at[0] - start.x).abs() < 0.01
            && (at[2] - start.z).abs() < 0.01
            && (0.0..2.0).contains(&(at[1] - start.y)),
        "{line}: {start:?}"
    );

    // Pause and Step.
    wait_long(&mut h, "the game to take Pause", &|a| {
        a.play_takes_pause().is_ok()
    });
    wait_long(&mut h, "some pictures", &|_| newest(&shots).is_some());
    std::thread::sleep(Duration::from_secs(1));
    key(&mut h, egui::Key::F9);
    let held = still(&mut h, "paused");
    for _ in 0..3 {
        key(&mut h, egui::Key::F10);
    }
    let stepped = changed(&mut h, &held, "three steps");
    assert_eq!(still(&mut h, "after the steps"), stepped);

    // The entity, moved and saved with the game running (and held, so only
    // the scene can change the picture). Then back where it was.
    let put = |h: &mut Ui, dy: f32| {
        h.state_mut().doc.scene.entities[place].transform.pos[1] += dy;
        h.run_steps(2);
        run(h, Cmd::Save);
    };
    put(&mut h, 0.75);
    let up = changed(&mut h, &stepped, "the entity moved up");
    put(&mut h, -0.75);
    let down = changed(&mut h, &up, "the entity moved back");
    put(&mut h, 0.75);
    assert_eq!(changed(&mut h, &down, "up again"), up);
    put(&mut h, -0.75);
    assert_eq!(changed(&mut h, &up, "back again"), down);
    assert!(h.state().play.is_some(), "one run, from the start");
    assert_eq!(h.state().log.counts().1, 0);
    stop(&mut h);

    for (k, v) in before {
        // SAFETY: as above.
        unsafe {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
    leave_temp_project(&repo);
}
