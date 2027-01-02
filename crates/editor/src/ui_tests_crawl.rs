//! A crawl of a whole project in the headless editor: every tab, every
//! scene opened and closed, every prefab entered and left, animated models
//! and their clips, assets of each kind in the Inspector, Play here. Each
//! step is held to no new error in the Console and a clean layout, and
//! saves a picture.
//!
//! CI crawls a copy of the engine's own content. To crawl a real project
//! (nothing of its content is saved or changed; as whenever the editor
//! opens a project, the bake goes to its `target/` and the content
//! folders it lacks, `scenes/`, `prefabs/`, `ui/` and three under
//! `assets/`, are created empty):
//!
//! ```text
//! TRINO_EDITOR_CRAWL=/path/to/project \
//!   cargo test -p trino-editor ui_tests_crawl -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! Pictures and `report.txt` land in `target/evidence/crawl/<project>/`
//! (`TRINO_EDITOR_CRAWL_OUT` moves them).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eframe::egui;
use egui_kittest::Harness;

use crate::app::{App, AssetSel, Cmd, Tab};
use crate::log::Level;
use crate::ui_tests::{leave_temp_project, temp_project_app};

const SIZE: egui::Vec2 = egui::vec2(1600.0, 940.0);
/// Scenes, prefabs and models a crawl visits at most (a project with
/// thousands of models is sampled across its list).
const MAX_SCENES: usize = 40;
const MAX_PREFABS: usize = 24;
const MAX_ANIMATED: usize = 10;
const MAX_CLIPS: usize = 6;

struct Crawl {
    out: PathBuf,
    seen: BTreeSet<String>,
    report: Vec<String>,
    problems: Vec<String>,
    shots: usize,
}

impl Crawl {
    fn note(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("crawl: {line}");
        self.report.push(line);
    }

    fn problem(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("crawl: PROBLEM {line}");
        self.report.push(format!("PROBLEM {line}"));
        self.problems.push(line);
    }

    /// After `what`: new errors and warnings in the Console, the layout,
    /// and (when `shot`) a picture.
    fn check(&mut self, h: &mut Harness<'static, App>, what: &str, shot: bool) {
        crate::layout_audit::settle(h);
        let fresh: Vec<(Level, String)> = h
            .state()
            .log
            .entries
            .iter()
            .filter(|e| matches!(e.level, Level::Error | Level::Warn))
            .map(|e| (e.level, e.text.clone()))
            .filter(|(_, t)| !self.seen.contains(t))
            .collect();
        for (level, text) in fresh {
            self.seen.insert(text.clone());
            let line = format!("{what}: console {level:?}: {text}");
            if level == Level::Error {
                self.problem(line);
            } else {
                self.note(line);
            }
        }
        let widgets = crate::layout_audit::widgets(h, Some(&h.ctx));
        for p in crate::layout_audit::problems(&widgets, SIZE, true) {
            self.problem(format!("{what}: layout: {p}"));
        }
        if shot {
            self.shots += 1;
            let name: String = what
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let path = self.out.join(format!("{:02}-{name}.png", self.shots));
            write_png(&path, h);
        }
    }
}

fn write_png(path: &Path, h: &mut Harness<'static, App>) {
    let Ok(img) = h.render() else { return };
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(img.as_raw())
        .unwrap();
}

fn run(h: &mut Harness<'static, App>, cmd: Cmd, steps: usize) {
    h.state_mut().cmds.push(cmd);
    h.run_steps(steps);
}

/// `n` items spread over `all` (its first and last among them).
fn sample<T: Clone>(all: &[T], n: usize) -> Vec<T> {
    if all.len() <= n {
        return all.to_vec();
    }
    (0..n)
        .map(|i| all[i * (all.len() - 1) / (n - 1)].clone())
        .collect()
}

fn crawl(h: &mut Harness<'static, App>, c: &mut Crawl) {
    let root = h.state().project.root.clone();
    let start = h.state().doc.path.clone();
    let scenes = crate::scenes::list(&root);
    let animated: Vec<String> = h
        .state()
        .project
        .models
        .values()
        .filter(|m| m.joints > 0 && !m.clips.is_empty())
        .map(|m| m.logical.clone())
        .collect();
    let prefabs: Vec<String> = h.state().lib.prefabs.keys().cloned().collect();
    let materials: Vec<String> = h.state().lib.materials.keys().cloned().collect();
    let models: Vec<String> = h.state().project.models.keys().cloned().collect();
    let sprites: Vec<String> = h.state().project.sprites.keys().cloned().collect();
    let sounds: Vec<String> = h.state().project.sounds.clone();
    let palettes: Vec<String> = h.state().lib.surface_palettes.keys().cloned().collect();
    c.note(format!(
        "project {}: opens {}, {} scene(s), {} prefab(s), {} material(s), {} model(s) \
         ({} animated), {} sprite(s), {} sound(s), {} palette(s)",
        root.display(),
        start.display(),
        scenes.len(),
        prefabs.len(),
        materials.len(),
        models.len(),
        animated.len(),
        sprites.len(),
        sounds.len(),
        palettes.len()
    ));
    c.check(h, "start", true);

    // ---- every tab ------------------------------------------------------
    for tab in [
        Tab::Scene,
        Tab::Game,
        Tab::Animation,
        Tab::Ui,
        Tab::Localization,
        Tab::Project,
        Tab::Profiler,
        Tab::Net,
        Tab::Saves,
        Tab::Story,
        Tab::Level,
        Tab::Assets,
        Tab::Mixer,
        Tab::Quality,
        Tab::Memory,
        Tab::Accessibility,
        Tab::Console,
        Tab::Hierarchy,
        Tab::Inspector,
    ] {
        if !tab.offered() {
            c.note(format!("tab {tab:?}: not offered in this project"));
            continue;
        }
        run(h, Cmd::FocusTab(tab), 8);
        c.check(h, &format!("tab {tab:?}"), true);
    }
    run(h, Cmd::FocusTab(Tab::Scene), 4);
    run(h, Cmd::FocusTab(Tab::Assets), 4);

    // ---- scenes: open each (a tab each), then close them all ------------
    let visit = sample(&scenes, MAX_SCENES);
    for (i, scene) in visit.iter().enumerate() {
        run(h, Cmd::OpenScene(scene.clone()), 8);
        let app = h.state();
        if app.doc.path != *scene {
            c.problem(format!(
                "open scene {}: the editor shows {} instead",
                scene.display(),
                app.doc.path.display()
            ));
            continue;
        }
        let entities = app.doc.scene.entities.len();
        if entities > 0 {
            run(h, Cmd::Select(Some(vec![0])), 4);
        }
        c.note(format!(
            "scene {}: {entities} root entit(ies)",
            scene.display()
        ));
        c.check(h, &format!("scene {}", scene.display()), i < 6);
    }
    // Round the tabs once, then close every scene but the one in front.
    let open = h.state().open_docs.len();
    for i in 0..open {
        run(h, Cmd::SwitchScene(i.min(open - 1)), 4);
    }
    c.check(h, "scene tabs switched", false);
    let mut guard = 0;
    while !h.state().open_docs.is_empty() && guard < 200 {
        let before = h.state().open_docs.len();
        run(h, Cmd::CloseScene(0), 4);
        if h.state().open_docs.len() >= before {
            c.problem(format!(
                "close scene: {} tab(s) stay open (a question nobody asked for?)",
                before
            ));
            break;
        }
        guard += 1;
    }
    c.check(h, "scenes closed", true);

    // ---- prefabs: enter each, leave it ----------------------------------
    for (i, prefab) in sample(&prefabs, MAX_PREFABS).iter().enumerate() {
        let before = h.state().doc.path.clone();
        run(h, Cmd::EditPrefab(prefab.clone()), 8);
        if !h.state().doc.is_prefab() {
            c.problem(format!("enter prefab {prefab}: the editor did not open it"));
            continue;
        }
        if !h.state().doc.scene.entities.is_empty() {
            run(h, Cmd::Select(Some(vec![0])), 4);
        }
        c.check(h, &format!("prefab {prefab}"), i < 3);
        run(h, Cmd::ExitPrefab, 8);
        let app = h.state();
        if app.doc.is_prefab() || app.doc.path != before {
            c.problem(format!(
                "leave prefab {prefab}: back at {} (was {})",
                app.doc.path.display(),
                before.display()
            ));
        }
    }

    // ---- assets of each kind in the Inspector ---------------------------
    run(h, Cmd::FocusTab(Tab::Assets), 4);
    let pick = |h: &mut Harness<'static, App>, c: &mut Crawl, sel: AssetSel, shot: bool| {
        let what = format!("asset {sel:?}");
        run(h, Cmd::SelectAsset(sel), 8);
        c.check(h, &what, shot);
    };
    for (i, m) in sample(&models, 6).into_iter().enumerate() {
        pick(h, c, AssetSel::Model(m), i == 0);
    }
    for (i, m) in sample(&materials, 4).into_iter().enumerate() {
        pick(h, c, AssetSel::Material(m), i == 0);
    }
    for (i, s) in sample(&sprites, 4).into_iter().enumerate() {
        pick(h, c, AssetSel::Sprite(s), i == 0);
    }
    for (i, s) in sample(&sounds, 4).into_iter().enumerate() {
        pick(h, c, AssetSel::Audio(s), i == 0);
    }
    for (i, p) in sample(&palettes, 4).into_iter().enumerate() {
        pick(h, c, AssetSel::Palette(p), i == 0);
    }

    // ---- the Animation tab follows the model picked in Assets -----------
    run(h, Cmd::FocusTab(Tab::Animation), 8);
    for (i, model) in sample(&animated, MAX_ANIMATED).iter().enumerate() {
        run(h, Cmd::SelectAsset(AssetSel::Model(model.clone())), 8);
        let shown = h.state().anim.model.clone();
        if shown.as_deref() != Some(model.as_str()) {
            c.problem(format!(
                "animation: picked {model} in Assets, the tab still shows {shown:?}"
            ));
            h.state_mut().anim.model = Some(model.clone());
            h.run_steps(4);
        }
        let clips = h.state().project.models[model].clips.clone();
        for clip in sample(&clips, MAX_CLIPS) {
            h.state_mut().anim.clip = Some(clip.clone());
            h.state_mut().anim.time = 0.0;
            h.run_steps(6);
            if h.state().anim.clip.as_deref() != Some(clip.as_str()) {
                c.problem(format!("animation: {model} would not show clip {clip}"));
            }
        }
        c.note(format!("animation {model}: {} clip(s)", clips.len()));
        c.check(h, &format!("animation {model}"), i < 3);
    }

    // ---- Play here, then stop -------------------------------------------
    run(h, Cmd::FocusTab(Tab::Game), 4);
    run(h, Cmd::PlayHere, 30);
    let playing = h.state().game_view.play.is_some();
    c.check(h, "play here", true);
    run(h, Cmd::StopPlayHere, 6);
    if playing && h.state().game_view.play.is_some() {
        c.problem("play here: Stop left it running");
    }
    c.note(format!("play here: started = {playing}"));

    // ---- what Play would run (never started here) -----------------------
    for (scene, name) in [(false, "the game"), (true, "this scene")] {
        match crate::app::play_command(&root, &crate::app::engine_dir(), scene, false) {
            Ok(p) => c.note(format!("play {name}: cargo {}", p.args.join(" "))),
            Err(e) => c.note(format!("play {name}: unavailable: {e}")),
        }
    }
    // ---- Play the game for real (only when asked: it builds the game and
    // opens its window; `TRINO_EDITOR_CRAWL_PLAY=<seconds to watch it>`) --
    let watch = std::env::var("TRINO_EDITOR_CRAWL_PLAY")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    if let Some(secs) = watch.filter(|_| h.state().has_game) {
        use std::time::{Duration, Instant};
        let said = h.state().log.entries.len();
        run(h, Cmd::TogglePlay, 4);
        let label = h
            .state()
            .play
            .as_ref()
            .map_or_else(|| "nothing".to_string(), |p| p.label.clone());
        let tick = |h: &mut Harness<'static, App>| {
            h.run_steps(1);
            std::thread::sleep(Duration::from_millis(100));
        };
        // The build: a first one takes minutes.
        let start = Instant::now();
        while h.state().play.as_ref().is_some_and(|p| p.building)
            && start.elapsed() < Duration::from_secs(45 * 60)
        {
            tick(h);
        }
        let built = start.elapsed().as_secs();
        let started = h.state().play.as_ref().is_some_and(|p| !p.building);
        // The game: it must still be there after `secs`.
        let ran = Instant::now();
        while h.state().play.is_some() && ran.elapsed() < Duration::from_secs(secs) {
            tick(h);
        }
        let alive = h.state().play.is_some();
        let lines = h.state().log.entries.len().saturating_sub(said);
        c.note(format!(
            "play for real: {label} started = {started} after {built} s of cargo, \
             running after {secs} s = {alive}, {lines} Console line(s)"
        ));
        if !(started && alive) {
            let why = h
                .state()
                .log
                .entries
                .iter()
                .rev()
                .find(|e| e.level == Level::Error)
                .map_or_else(|| "no error in the Console".to_string(), |e| e.text.clone());
            c.problem(format!(
                "play for real: {label} did not stay running: {why}"
            ));
        }
        c.check(h, "play for real", true);
        run(h, Cmd::TogglePlay, 6);
        if h.state().play.is_some() {
            c.problem("play for real: Stop left the game running");
        }
    }
    run(h, Cmd::FocusTab(Tab::Scene), 6);
    c.check(h, "end", true);
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn crawl_a_project() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let real = std::env::var("TRINO_EDITOR_CRAWL").ok().map(PathBuf::from);
    let (mut h, tmp, name) = match &real {
        Some(project) => {
            let project = project
                .canonicalize()
                .expect("TRINO_EDITOR_CRAWL: a folder");
            std::env::set_current_dir(&project).unwrap();
            // SAFETY: --ignored --test-threads=1 only (module docs).
            unsafe { std::env::remove_var("TRINO_EDITOR_SCENE") };
            let h = Harness::builder()
                .with_size(SIZE)
                .wgpu()
                .build_eframe(|cc| App::new(cc));
            let name = project
                .file_name()
                .map(|n| n.to_string_lossy().replace(' ', "-"))
                .unwrap_or_else(|| "project".into());
            (h, None, name)
        }
        None => {
            let Some((h, tmp, _)) = temp_project_app(SIZE) else {
                return;
            };
            (h, Some(tmp), "engine".to_string())
        }
    };
    h.run_steps(6);
    let out = std::env::var("TRINO_EDITOR_CRAWL_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo.join("target/evidence/crawl").join(&name));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let mut c = Crawl {
        out: out.clone(),
        seen: BTreeSet::new(),
        report: Vec::new(),
        problems: Vec::new(),
        shots: 0,
    };
    crawl(&mut h, &mut c);
    c.note(format!("{} problem(s)", c.problems.len()));
    std::fs::write(out.join("report.txt"), c.report.join("\n") + "\n").unwrap();
    drop(h);
    leave_temp_project(&repo);
    drop(tmp);
    assert!(
        c.problems.is_empty(),
        "{name}: {} problem(s) (report and pictures in {}):\n{}",
        c.problems.len(),
        out.display(),
        c.problems.join("\n")
    );
}
