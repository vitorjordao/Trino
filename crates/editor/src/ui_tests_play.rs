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
use crate::ui_tests::{Person, click, leave_temp_project, temp_project_app_with, wait_for};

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

/// A project whose command after a save writes the files it is told in
/// `baked.txt`, then waits for as long as `wait` is there and fails when
/// `fail` is.
fn bakes(project: &Path) {
    write(
        project,
        "trino.toml",
        "[project]\nname = \"kart\"\n[editor]\nafter_save = [\"./bake.sh\", \"{files}\"]\n",
    );
    script(
        project,
        "bake.sh",
        "echo $$ > pid.txt\n\
         echo \"baking $*\"\n\
         echo \"$*\" >> baked.txt\n\
         while [ -f wait ]; do sleep 0.05; done\n\
         if [ -f fail ]; then echo 'error: no exit in this level' >&2; exit 3; fi\n\
         echo bake >> order.txt\n",
    );
}

fn command() -> Vec<String> {
    ["./bake.sh", "{files}"].map(String::from).to_vec()
}

/// The person's Allow for [`bakes`]' command.
fn allow(h: &mut Ui) {
    let a = h.state_mut();
    a.after_save
        .allow(Path::new(""), &command(), true, &mut a.log);
}

/// Press the Console's Allow, until the click lands: a line that arrives
/// between the look and the click (an asset baked again) moves the button.
fn press_allow(h: &mut Ui) {
    let t = Instant::now();
    while !said(h.state(), "after each save: ") {
        assert!(t.elapsed().as_secs() < 30, "Allow does nothing");
        click(h, "Allow");
        h.run_steps(5);
    }
}

/// An edit of the open scene, not saved.
fn nudge(h: &mut Ui) {
    h.state_mut().doc.scene.entities[0].transform.pos[1] += 0.25;
    h.run_steps(2);
    assert!(h.state().doc.dirty());
}

/// Wait for the command to end, and the files it was told since the last call.
fn told(h: &mut Ui, project: &Path) -> Vec<String> {
    wait_for(h, "the command", |a| !a.after_save.needs_a_frame());
    let file = project.join("baked.txt");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = std::fs::remove_file(file);
    let mut all: Vec<_> = text.split_whitespace().map(String::from).collect();
    all.sort();
    all
}

/// Variables of the environment for the time a test runs; the ones there were
/// come back.
struct Vars(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl Vars {
    fn set(vars: &[(&'static str, &std::ffi::OsStr)]) -> Vars {
        let before = vars.iter().map(|(k, _)| (*k, std::env::var_os(k)));
        let before = Vars(before.collect());
        for (k, v) in vars {
            // SAFETY: --ignored --test-threads=1 only (module docs).
            unsafe { std::env::set_var(k, v) };
        }
        before
    }

    fn cargo(program: PathBuf) -> Vars {
        Vars::set(&[("CARGO", program.as_os_str())])
    }
}

impl Drop for Vars {
    fn drop(&mut self) {
        for (k, before) in self.0.drain(..) {
            // SAFETY: as above.
            unsafe {
                match before {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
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
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
    // What the editor itself was started with is not this run's.
    let stale = trino_platform_pc::play_link::VARS.map(|k| (k, "9,9,9".as_ref()));
    let _stale = Vars::set(&stale);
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
    // The scene player has none of it.
    h.state_mut().play_choice.mode = Some(PlayMode::Scene);
    let call = play(&mut h, project);
    let names: Vec<_> = call.keys().map(String::as_str).collect();
    assert_eq!(names, ["TRINO_SCENE", "args"]);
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
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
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
        bakes(p);
    }) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
    let order = || std::fs::read_to_string(project.join("order.txt")).unwrap_or_default();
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

    // The first save asks. The button is in the Console, with the command,
    // and the Console comes to the front from behind another tab.
    run(&mut h, Cmd::FocusTab(Tab::Assets));
    assert!(h.query_by_label_contains("Clear console").is_none());
    nudge(&mut h);
    h.state_mut().cmds.push(Cmd::Save);
    // (A toast goes by the clock: on a busy machine it is over in a few steps.)
    let toast = |t: &&str| t.contains("a command to run after each save");
    let mut told = false;
    for _ in 0..9 {
        h.run_steps(1);
        told |= h.state().log.toasts().iter().any(toast);
    }
    assert!(said(h.state(), "./bake.sh {files}"));
    assert!(!said(h.state(), "baking"), "not before the answer");
    assert!(told, "a toast says it too");
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "the question in the Console");
    press_allow(&mut h);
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

/// Allow in the Console is for the command its line shows, whatever
/// `trino.toml` says when it is pressed.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn allow_permits_the_command_that_was_shown() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
        script(p, "other.sh", "echo other >> order.txt\n");
    }) else {
        return;
    };
    let project = tmp.path();
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    h.run_steps(5);
    write(
        project,
        "trino.toml",
        "[project]\nname = \"kart\"\n[editor]\nafter_save = [\"./other.sh\"]\n",
    );
    press_allow(&mut h);
    assert!(said(h.state(), "after each save: ./bake.sh {files}"));
    assert!(!h.state().after_save.busy());
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(500) {
        h.run_steps(1);
    }
    assert!(!project.join("order.txt").exists(), "nobody allowed it");
    leave_temp_project(&repo);
}

/// Every way to save a scene or a prefab tells the project's command of it:
/// Save All, a prefab made or changed from the scene, Play over a prefab, a
/// tab closed with Save. Play over a prefab plays the scene under it.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn every_save_of_a_scene_or_a_prefab_tells_the_command() {
    const SCENE: &str = "scenes/showcase.scene.ron";
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
        std::fs::copy(p.join(SCENE), p.join("scenes/extra.scene.ron")).unwrap();
    }) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
    allow(&mut h);

    nudge(&mut h);
    run(&mut h, Cmd::OpenScene("scenes/extra.scene.ron".into()));
    nudge(&mut h);
    run(&mut h, Cmd::SaveAll);
    assert!(!h.state().any_dirty());
    assert_eq!(told(&mut h, project), ["scenes/extra.scene.ron", SCENE]);

    run(&mut h, Cmd::MakePrefab(vec![0], "probe".into()));
    assert!(project.join("prefabs/probe.prefab.ron").is_file());
    assert_eq!(told(&mut h, project), ["prefabs/probe.prefab.ron"]);
    run(&mut h, Cmd::SavePrefab("prefabs/lamp".into()));
    assert_eq!(told(&mut h, project), ["prefabs/lamp.prefab.ron"]);

    // The tab that goes was edited (its first entity is an instance now).
    run(&mut h, Cmd::SwitchScene(0));
    assert_eq!(h.state().doc.path, Path::new(SCENE));
    let extra = |h: &Ui| h.state().open_docs[0].path.clone();
    assert_eq!(extra(&h), Path::new("scenes/extra.scene.ron"));
    run(&mut h, Cmd::CloseScene(0));
    assert!(h.state().closing.is_some());
    click(&mut h, "Save");
    h.run_steps(2);
    assert!(h.state().open_docs.is_empty());
    assert_eq!(told(&mut h, project), ["scenes/extra.scene.ron"]);

    // A prefab open over an edited scene: the game is asked for the scene, as
    // edited, and the point the view shows is not one of the scene's.
    nudge(&mut h);
    let y = h.state().doc.scene.entities[0].transform.pos[1];
    run(&mut h, Cmd::EditPrefab("prefabs/lamp".into()));
    h.state_mut().play_choice.at = StartAt::View;
    let call = play(&mut h, project);
    assert_eq!(call["TRINO_PLAY_SCENE"], "scenes/showcase");
    assert_eq!(call["TRINO_PLAY_FILE"], SCENE);
    assert!(!call.contains_key("TRINO_PLAY_AT"));
    assert!(said(h.state(), "the view is on the prefab"));
    assert_eq!(told(&mut h, project), [SCENE]);
    let text = std::fs::read_to_string(project.join(SCENE)).unwrap();
    let on_disk = trino_scene::Scene::from_ron(&text).unwrap();
    assert_eq!(on_disk.entities[0].transform.pos[1], y);
    stop(&mut h);
    assert_eq!(h.state().log.counts().1, 0);
    leave_temp_project(&repo);
}

/// Play waits for the command; when it fails, or is stopped, no game opens on
/// the level as it was: the person is told, and Play again starts it. Play
/// pressed while it waits calls it off.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_does_not_start_on_what_the_command_did_not_make() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
    }) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
    allow(&mut h);
    let gone = |file: &str| std::fs::remove_file(project.join(file)).unwrap();
    let refused = |h: &Ui| {
        let all = h.state().log.entries.iter();
        all.filter(|e| e.text.contains("Play did not start"))
            .count()
    };
    let games = || {
        let order = std::fs::read_to_string(project.join("order.txt")).unwrap_or_default();
        order.lines().filter(|l| *l == "game").count()
    };
    // The save that Play makes fails.
    write(project, "fail", "");
    nudge(&mut h);
    run(&mut h, Cmd::TogglePlay);
    told(&mut h, project);
    assert!(h.state().play.is_none() && h.state().play_waits.is_none());
    assert_eq!((refused(&h), games()), (1, 0));
    assert!(said(h.state(), "for scenes/showcase.scene.ron. Play again"));
    play(&mut h, project);
    assert_eq!((refused(&h), games()), (1, 1), "the person insists");
    stop(&mut h);
    // An earlier save failed: Play finds nothing to save.
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    told(&mut h, project);
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play.is_none());
    assert_eq!((refused(&h), games()), (2, 1));
    // Failed, then made: Play plays.
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    told(&mut h, project);
    gone("fail");
    run(&mut h, Cmd::Save);
    told(&mut h, project);
    play(&mut h, project);
    assert_eq!((refused(&h), games()), (2, 2));
    stop(&mut h);

    // Called off: the command ends, and no game comes after it.
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play_waits.is_some());
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play_waits.is_none() && h.state().after_save.busy());
    assert!(said(h.state(), "play called off"));
    gone("wait");
    told(&mut h, project);
    h.run_steps(5);
    assert!(h.state().play.is_none());
    assert_eq!((refused(&h), games()), (2, 2));

    // Stopped in the File menu while Play waits.
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::TogglePlay);
    h.state_mut().log.dismiss_toasts();
    click(&mut h, "File");
    h.run_steps(3);
    click(&mut h, "Stop the Command");
    h.run_steps(3);
    assert!(!h.state().after_save.busy() && h.state().play.is_none());
    assert_eq!((refused(&h), games()), (3, 2));

    // Another command, with the person's word for it.
    let runs = |h: &mut Ui, command: &str| {
        write(
            project,
            "trino.toml",
            &format!("[project]\nname = \"kart\"\n[editor]\nafter_save = [\"{command}\"]\n"),
        );
        let a = h.state_mut();
        a.after_save
            .allow(Path::new(""), &[command.into()], true, &mut a.log);
    };
    // The newest line about it: the watcher's own may come after that.
    let last = |h: &Ui, about: &str| {
        let mut all = h.state().log.entries.iter().rev();
        let line = all.find(|e| e.text.contains(about));
        line.unwrap().text.clone()
    };
    // It reads the files in the environment. It fails for the scene, and then
    // does its work for a prefab: the scene is as it was.
    script(
        project,
        "told.sh",
        "case $TRINO_SAVED in *showcase*) if [ -f fail ]; then exit 3; fi;; esac\n",
    );
    write(project, "fail", "");
    runs(&mut h, "./told.sh");
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    told(&mut h, project);
    run(&mut h, Cmd::SavePrefab("prefabs/lamp".into()));
    told(&mut h, project);
    let line = last(&h, "after the save: ");
    assert!(line.contains("after the save: done"), "{line}");
    run(&mut h, Cmd::TogglePlay);
    assert!(h.state().play.is_none());
    assert_eq!((refused(&h), games()), (4, 2));
    let line = last(&h, "did not start");
    assert!(
        line.contains("for scenes/showcase.scene.ron. Play again"),
        "{line}"
    );
    // It is not there.
    runs(&mut h, "./no-such-tool");
    nudge(&mut h);
    run(&mut h, Cmd::TogglePlay);
    told(&mut h, project);
    assert!(said(h.state(), "`./no-such-tool` did not start"));
    assert!(h.state().play.is_none() && h.state().play_waits.is_none());
    assert_eq!((refused(&h), games()), (5, 2));
    leave_temp_project(&repo);
}

/// The window's own close button while the command runs: the close is held,
/// and asked again it is not; Cancel stays, Close Now ends the command.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn closing_the_window_waits_for_the_command() {
    use egui::{ViewportCommand, ViewportEvent, ViewportId};
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
    }) else {
        return;
    };
    let project = tmp.path();
    let _person = Person::is_there();
    allow(&mut h);
    // What the window is told in the frame after its close button.
    let close = |h: &mut Ui| -> Vec<ViewportCommand> {
        let root = h.input_mut().viewports.entry(ViewportId::ROOT).or_default();
        root.events.push(ViewportEvent::Close);
        h.run_steps(1);
        h.output().viewport_output[&ViewportId::ROOT]
            .commands
            .clone()
    };
    let held = |all: &[ViewportCommand]| all.contains(&ViewportCommand::CancelClose);
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    wait_for(&mut h, "the command", |_| project.join("pid.txt").exists());
    let pid = std::fs::read_to_string(project.join("pid.txt")).unwrap();
    assert!(held(&close(&mut h)));
    h.run_steps(3);
    assert_eq!(h.state().closing, Some(Leave::Quit));
    crate::layout_audit::assert_clean(&mut h, SIZE, true, "closing after a save");
    click(&mut h, "Cancel");
    h.run_steps(2);
    assert!(h.state().closing.is_none() && h.state().after_save.busy());
    assert!(held(&close(&mut h)), "held each time it is asked first");
    assert!(!held(&close(&mut h)), "asked again: the person means it");
    assert!(h.state().after_save.busy());
    assert!(crate::game_process::alive(pid.trim()));

    // Close Now: the command ends, and nothing holds the window any more.
    click(&mut h, "Close Now");
    h.run_steps(3);
    assert!(h.state().closing.is_none() && !h.state().after_save.busy());
    assert!(!crate::game_process::alive(pid.trim()), "it runs on");
    assert!(said(h.state(), "`./bake.sh {files}` stopped"));
    assert!(!held(&close(&mut h)));
    leave_temp_project(&repo);
}

/// A command that ends is shown without a hand on the mouse: while it runs
/// the window asks for frames, and with nothing to do it does not.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_running_command_keeps_the_frames_coming() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
    }) else {
        return;
    };
    let project = tmp.path();
    allow(&mut h);
    // How long a still window sleeps: the longest of some frames.
    let sleeps = |h: &mut Ui| {
        h.state_mut().log.dismiss_toasts();
        h.run_steps(10);
        let next = |h: &mut Ui| {
            h.run_steps(1);
            h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        (0..5).map(|_| next(h)).max().unwrap()
    };
    let soon = Duration::from_millis(100);
    // (The scene's animations draw every frame, and so do the thumbnails
    // until they are made.)
    h.state_mut().animate = false;
    let settles = |h: &mut Ui| {
        let t = Instant::now();
        while sleeps(h) <= soon {
            let why = h.ctx.repaint_causes();
            assert!(t.elapsed().as_secs() < 60, "it draws all the time: {why:?}");
        }
    };
    settles(&mut h);
    write(project, "wait", "");
    nudge(&mut h);
    run(&mut h, Cmd::Save);
    assert!(h.state().after_save.busy());
    let busy = sleeps(&mut h);
    assert!(busy <= soon, "{busy:?}");
    std::fs::remove_file(project.join("wait")).unwrap();
    told(&mut h, project);
    // (What the save changed on the disk may still be read and drawn.)
    settles(&mut h);
    leave_temp_project(&repo);
}

/// The answers of a person are theirs: a scripted editor neither has them nor
/// adds to them.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_scripted_editor_has_none_of_a_persons_answers() {
    use crate::after_save::AfterSave;
    let dir = tempfile::tempdir().unwrap();
    let (project, home) = (dir.path().join("project"), dir.path().join("home"));
    bakes(&project);
    let _vars = Vars::set(&[
        ("XDG_CONFIG_HOME", home.as_os_str()),
        ("HOME", home.as_os_str()),
    ]);
    let mut log = crate::log::Log::new();
    let mut runs = |a: &mut AfterSave| {
        a.saved(Path::new("scenes/a.scene.ron"));
        a.pump(&project, &mut log);
        a.busy()
    };
    let answers = crate::recent::config_dir().unwrap().join("after-save.txt");
    assert!(answers.starts_with(&home));
    let mut log2 = crate::log::Log::new();
    // Scripted: its Allow is for itself.
    let mut scripted = AfterSave::new();
    scripted.allow(&project, &command(), true, &mut log2);
    assert!(runs(&mut scripted) && !answers.exists());
    let person = Person::is_there();
    assert!(!runs(&mut AfterSave::new()));
    AfterSave::new().allow(&project, &command(), true, &mut log2);
    assert!(answers.is_file());
    assert!(runs(&mut AfterSave::new()), "the person's next editor");
    drop(person);
    assert!(!runs(&mut AfterSave::new()), "a script's");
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

/// The window's own close button with edits that are not saved, one of them of
/// that very frame: the window stays, asks, and goes when the command after the
/// save has ended.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn closing_with_unsaved_edits_asks_and_then_waits_for_the_command() {
    use egui::{ViewportCommand, ViewportEvent, ViewportId};
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| {
        kart(p);
        bakes(p);
    }) else {
        return;
    };
    let project = tmp.path();
    let _person = Person::is_there();
    allow(&mut h);
    let close = |h: &mut Ui| -> Vec<ViewportCommand> {
        let root = h.input_mut().viewports.entry(ViewportId::ROOT).or_default();
        root.events.push(ViewportEvent::Close);
        h.run_steps(1);
        h.output().viewport_output[&ViewportId::ROOT]
            .commands
            .clone()
    };
    let held = |all: &[ViewportCommand]| all.contains(&ViewportCommand::CancelClose);
    write(project, "wait", "");
    // (An edit of the very frame the close comes in.)
    h.state_mut().doc.scene.entities[0].transform.pos[1] += 0.25;
    assert!(held(&close(&mut h)), "unsaved: held");
    h.run_steps(3);
    assert_eq!(h.state().closing, Some(Leave::Quit));
    assert!(held(&close(&mut h)), "unsaved still: held again");
    h.run_steps(2);
    click(&mut h, "Save");
    h.run_steps(3);
    assert!(!h.state().doc.dirty() && h.state().after_save.busy());
    assert_eq!(
        h.state().closing,
        Some(Leave::Quit),
        "waits for the command"
    );
    std::fs::remove_file(project.join("wait")).unwrap();
    wait_for(&mut h, "the close", |a| a.closing.is_none());
    assert_eq!(told(&mut h, project), ["scenes/showcase.scene.ron"]);
    assert!(!held(&close(&mut h)));
    leave_temp_project(&repo);
}

/// Play the game here at the selection: of several, it is the active one,
/// whichever comes first in the scene, and still that one with a prefab open.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_at_the_selection_starts_at_the_active_one_of_several() {
    let Some((mut h, tmp, repo)) = temp_project_app_with(SIZE, |_, p| kart(p)) else {
        return;
    };
    let project = tmp.path();
    let _cargo = Vars::cargo(project.join("fake-cargo.sh"));
    h.state_mut().play_choice.at = StartAt::Selection;
    let (path, name, _) = player(h.state());
    let scene = &h.state().doc.scene;
    let other = (0..scene.entities.len())
        .map(|i| vec![i])
        .find(|p| !path.starts_with(p))
        .unwrap();
    let others = scene.draw_name(&other).unwrap();
    run(&mut h, Cmd::SelectMany(vec![path.clone(), other.clone()]));
    let call = play(&mut h, project);
    assert_eq!(call["TRINO_PLAY_ENTITY"], name);
    stop(&mut h);
    run(&mut h, Cmd::SelectMany(vec![other.clone(), path.clone()]));
    let call = play(&mut h, project);
    assert_eq!(call["TRINO_PLAY_ENTITY"], others);
    stop(&mut h);
    run(&mut h, Cmd::SelectMany(vec![path, other]));
    run(&mut h, Cmd::EditPrefab("prefabs/lamp".into()));
    assert!(h.state().doc.is_prefab());
    let call = play(&mut h, project);
    assert_eq!(call["TRINO_PLAY_SCENE"], "scenes/showcase");
    assert_eq!(call["TRINO_PLAY_ENTITY"], name);
    stop(&mut h);
    leave_temp_project(&repo);
}

/// Play here draws the scene's products (issue #381): the mark cut from the
/// walls is an entity of the game, and its mesh is uploaded even when the
/// Game view never showed the scene.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_here_draws_the_decals() {
    let Some((mut h, _tmp, repo)) = temp_project_app_with(SIZE, |_, _| {}) else {
        return;
    };
    let scene = "scenes/selftest-decals.scene.ron";
    h.state_mut().cmds.push(Cmd::OpenScene(scene.into()));
    h.step();
    run(&mut h, Cmd::PlayHere);
    h.run_steps(3);
    let app = h.state();
    let play = app.game_view.play.as_ref().expect("playing");
    let entities = play.game.world.iter();
    let marks = entities.filter(|(_, e)| e.params.flags.decal()).count();
    assert_eq!(marks, 1);
    assert_eq!(app.game_view.stats.frame.not_loaded, 0);
    leave_temp_project(&repo);
}

/// Play here draws painted instances painted (issue #372): their entities
/// name their masks, and the masks are on the renderer.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn play_here_draws_the_painted_masks() {
    let Some((mut h, _tmp, repo)) = temp_project_app_with(SIZE, |_, _| {}) else {
        return;
    };
    let scene = "scenes/selftest-paint.scene.ron";
    h.state_mut().cmds.push(Cmd::OpenScene(scene.into()));
    h.step();
    // (A console draws a painted copy of the model: no mask.)
    let app = h.state_mut();
    let pc = trino_platform_pc::SimProfile::Native;
    app.game_view
        .set_profile_tier(pc, trino_core::HwTier::Base, &app.project);
    run(&mut h, Cmd::PlayHere);
    h.run_steps(3);
    let app = h.state();
    let play = app.game_view.play.as_ref().expect("playing");
    let entities = play.game.world.iter();
    let masked = entities.filter(|(_, e)| e.mask.is_some()).count();
    assert_eq!(masked, 1);
    assert!(app.game_view.mask_bytes() > 0, "uploaded");
    leave_temp_project(&repo);
}
