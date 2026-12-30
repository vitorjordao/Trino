//! Headless flows of the Animation tab (clips and Graph mode), with the
//! helpers of [`crate::ui_tests`]: `#[ignore]`d the same way and run with
//!
//! ```text
//! cargo test -p trino-editor ui_tests_anim -- --ignored --test-threads=1
//! ```

use eframe::egui;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::anim_graph_panel::Sel;
use crate::anim_panel::AnimMode;
use crate::app::{App, Cmd, Tab};
use crate::ui_tests::{click, leave_temp_project, pick, temp_project_app, wait_for};

use trino_scene::anim::AnimGraphDef;

const LAYERS: &str = "assets/anim/strider_layers.anim.ron";

/// Open the Animation tab in Graph mode on `graph` (a model's graph).
fn open_graph(h: &mut Harness<'static, App>, model: &str, graph: &str, select: Option<&str>) {
    h.state_mut().anim.model = Some(model.into());
    h.state_mut().anim.mode = AnimMode::Graph;
    h.state_mut().anim.graph_hook = Some((graph.into(), Vec::new(), select.map(String::from)));
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Animation));
    h.run_steps(8);
}

/// Type `text` into the single-line field showing `value`, then press Enter.
fn type_into(h: &mut Harness<'static, App>, value: &str, text: &str) {
    {
        let fields = h.get_all_by_role(Role::TextInput);
        let field = fields
            .into_iter()
            .find(|n| n.value().as_deref() == Some(value))
            .unwrap_or_else(|| panic!("no text field showing `{value}`"));
        field.focus();
    }
    h.run_steps(2);
    // Characters arrive on separate frames, as typed.
    for ch in text.chars() {
        h.event(egui::Event::Text(ch.to_string()));
        h.run_steps(1);
    }
    h.run_steps(1);
}

fn enter(h: &mut Harness<'static, App>) {
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
}

fn graph<'a>(h: &'a Harness<'static, App>) -> &'a crate::anim_graph_panel::GraphEdit {
    let a = &h.state().anim;
    a.graph.as_ref().unwrap_or_else(|| {
        panic!(
            "a graph is open: error {:?}, model {:?}",
            a.graph_error, a.model
        )
    })
}

/// Graph mode's text fields take what is typed and the file keeps its
/// header (issues 2, 4, 13, 17, 18): the state and layer names are typed
/// into and renamed everywhere on Enter, a parameter in use is not removed,
/// every transition (a self-loop too) can be picked from the list, and the
/// comments that open the file are still there after each write.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_graph_names_are_typed_and_the_header_survives() {
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    let header =
        trino_scene::anim::leading_comments(&std::fs::read_to_string(LAYERS).unwrap()).to_string();
    assert!(header.starts_with("// The strider shooting"));
    open_graph(
        &mut h,
        "models/strider",
        "strider_layers",
        Some("layer:upper,state:aim"),
    );
    // The hook's `state:aim` is the upper layer's.
    assert_eq!(
        (graph(&h).layer, graph(&h).selected),
        (1, Some(Sel::State(0)))
    );

    // The state's name: typed one character a frame, kept, renamed on Enter.
    type_into(&mut h, "aim", "2");
    assert!(
        h.get_all_by_role(Role::TextInput)
            .any(|n| n.value().as_deref() == Some("aim2")),
        "the typed character is still in the field a frame later"
    );
    enter(&mut h);
    let def = AnimGraphDef::load(std::path::Path::new(LAYERS)).unwrap();
    assert!(def.layers[0].states.iter().any(|(n, _)| n == "aim2"));
    assert!(
        def.layers[0]
            .transitions
            .iter()
            .any(|t| t.to == "aim2" || t.from == trino_scene::anim::From::State("aim2".into())),
        "the layer's transitions follow the rename"
    );
    let text = std::fs::read_to_string(LAYERS).unwrap();
    assert!(
        text.starts_with(&header),
        "the header survives the write:\n{text}"
    );

    // The layer's name.
    type_into(&mut h, "upper", "x");
    enter(&mut h);
    let def = AnimGraphDef::load(std::path::Path::new(LAYERS)).unwrap();
    assert_eq!(def.layers[0].name, "upperx");
    assert!(
        std::fs::read_to_string(LAYERS)
            .unwrap()
            .starts_with(&header)
    );

    // A parameter that states and conditions read stays, and says why.
    click(&mut h, "Remove parameter speed");
    h.run_steps(2);
    let def = AnimGraphDef::load(std::path::Path::new(LAYERS)).unwrap();
    assert!(def.param("speed").is_some(), "still declared");
    assert!(
        graph(&h)
            .note
            .as_deref()
            .is_some_and(|n| n.contains("used by")),
        "{:?}",
        graph(&h).note
    );
    // One nothing reads goes.
    {
        let g = h.state_mut().anim.graph.as_mut().unwrap();
        g.def
            .params
            .push(("spare".into(), trino_scene::anim::ParamDef::Trigger));
        g.save().unwrap();
    }
    h.run_steps(3);
    click(&mut h, "Remove parameter spare");
    h.run_steps(2);
    let def = AnimGraphDef::load(std::path::Path::new(LAYERS)).unwrap();
    assert!(def.param("spare").is_none());

    // A state to itself, and the same two states twice, in the base: each
    // is in the Transitions list and can be picked there.
    h.state_mut().anim.graph.as_mut().unwrap().switch_layer(0);
    {
        use trino_scene::anim::{CondDef, From, TransitionDef};
        let g = h.state_mut().anim.graph.as_mut().unwrap();
        for (f, t) in [("hop", "hop"), ("hop", "locomotion")] {
            g.def.transitions.push(TransitionDef {
                from: From::State(f.into()),
                to: t.into(),
                when: CondDef::Always,
                blend: 0.1,
                mode: Default::default(),
            });
        }
        g.save().unwrap();
    }
    h.run_steps(3);
    let n = graph(&h).def.transitions.len();
    click(&mut h, &format!("Transition {}", n - 2));
    assert_eq!(
        graph(&h).selected,
        Some(Sel::Transition(n - 2)),
        "the self-loop"
    );
    click(&mut h, &format!("Transition {}", n - 1));
    assert_eq!(
        graph(&h).selected,
        Some(Sel::Transition(n - 1)),
        "the duplicate"
    );
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation graph with self-loops");
    leave_temp_project(&repo);
}

/// An outside edit that removes the layer the canvas shows (issue 1):
/// the panel goes back to the base instead of panicking, and keeps going.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_graph_survives_an_outside_edit_that_removes_the_shown_layer() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    open_graph(
        &mut h,
        "models/strider",
        "strider_layers",
        Some("layer:upper,state:shoot"),
    );
    assert_eq!(graph(&h).layer, 1);
    let mut plain = graph(&h).def.clone();
    plain.layers.clear();
    plain.save(std::path::Path::new(LAYERS)).unwrap();
    wait_for(&mut h, "the reload", |a| {
        a.anim
            .graph
            .as_ref()
            .is_some_and(|g| g.def.layers.is_empty())
    });
    assert_eq!((graph(&h).layer, graph(&h).selected), (0, None));
    h.run_steps(4);
    leave_temp_project(&repo);
}

/// A state held when the window's focus goes stays where it was taken, in the
/// file too.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn a_state_held_is_written_when_the_focus_goes() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    open_graph(&mut h, "models/strider", "strider", None);
    let first = graph(&h).def.states[0].0.clone();
    let written = || {
        let def = AnimGraphDef::load(std::path::Path::new("assets/anim/strider.anim.ron")).unwrap();
        let of = |(n, _): &&(String, (f32, f32))| *n == first;
        def.layout.iter().find(of).map(|(_, at)| *at)
    };
    for told in [true, false] {
        let canvas = h.get_by_label_contains("Graph canvas").rect();
        let at = graph(&h).pos(0);
        let from = canvas.min + at.to_vec2() + egui::vec2(20.0, 12.0);
        let to = from + egui::vec2(24.0, 36.0);
        crate::ui_tests_tools::lose_the_focus_holding(&mut h, [from, to], told);
        let now = graph(&h).pos(0);
        assert!((now - at).length() > 20.0, "{told}: {at:?} to {now:?}");
        assert_eq!(written(), Some((now.x, now.y)), "{told}");
    }
    leave_temp_project(&repo);
}

/// Graph mode's own controls (issues 8, 10, 15, 16): the model picker is
/// there, Play isn't stopped by the Clips mode's one-shot having ended, a
/// graph file with a syntax error is listed (with its error) instead of
/// vanishing, and Delete / Ctrl+Z reach the graph through the panel's hooks.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_graph_mode_has_the_model_picker_play_and_broken_graphs() {
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    open_graph(&mut h, "models/strider", "strider", None);
    // A graph file an outside editor left half-written (a bake with it in
    // the project would fail, so it arrives after the first bake).
    std::fs::write(
        "assets/anim/aaa-broken.anim.ron",
        "AnimGraph(\n    model: \"models/strider\",\n    oops oops\n",
    )
    .unwrap();
    wait_for(&mut h, "the listing", |a| {
        a.anim.graph_list_names().iter().any(|n| n == "aaa-broken")
    });
    assert_eq!(graph(&h).name, "strider");
    // The model picker is in Graph mode too.
    h.get_by_label("Animated model");
    pick(&mut h, "Animated model", "models/robot");
    assert_eq!(h.state().anim.model.as_deref(), Some("models/robot"));
    pick(&mut h, "Animated model", "models/strider");
    h.run_steps(6);
    assert_eq!(h.state().anim.model.as_deref(), Some("models/strider"));

    // The broken file is in the picker, and picking it shows its error.
    pick(&mut h, "Animation graph", "aaa-broken");
    assert!(h.state().anim.graph.is_none(), "nothing to edit in it");
    assert!(
        h.state()
            .anim
            .graph_error
            .as_deref()
            .is_some_and(|e| e.contains("aaa-broken")),
        "{:?}",
        h.state().anim.graph_error
    );
    // Fixing it opens it.
    let fixed = std::fs::read_to_string("assets/anim/strider.anim.ron").unwrap();
    std::fs::write("assets/anim/aaa-broken.anim.ron", fixed).unwrap();
    wait_for(&mut h, "the fixed graph", |a| {
        a.anim
            .graph
            .as_ref()
            .is_some_and(|g| g.name == "aaa-broken")
    });
    pick(&mut h, "Animation graph", "anim/strider");
    assert_eq!(graph(&h).name, "strider");

    // A finished one-shot in Clips mode doesn't pause the graph.
    h.state_mut().anim.playing = false;
    let clock = |h: &Harness<'static, App>| graph(h).inst.as_ref().map(|i| i.clock());
    let before = clock(&h);
    for _ in 0..6 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    assert_ne!(clock(&h), before, "the graph kept playing");
    assert!(h.state().anim.graph_playing);

    // Delete takes the selected state (or transition) out of the graph, and
    // Ctrl+Z brings it back (the app routes both keys here).
    let states = graph(&h).def.states.len();
    h.state_mut().anim.graph.as_mut().unwrap().selected = Some(Sel::State(states - 1));
    assert!(h.state().anim.wants_delete());
    assert!(h.state_mut().anim.delete_selected());
    h.run_steps(2);
    assert_eq!(graph(&h).def.states.len(), states - 1);
    let on_disk = AnimGraphDef::load(std::path::Path::new("assets/anim/strider.anim.ron")).unwrap();
    assert_eq!(on_disk.states.len(), states - 1);
    assert!(h.state_mut().anim.undo_graph());
    h.run_steps(2);
    assert_eq!(graph(&h).def.states.len(), states);
    leave_temp_project(&repo);
}

/// Clip events (issues 4, 7, 11, 12): dragging one's time writes nothing
/// until the pointer lets go, rows don't swap identity when the drag passes
/// another event, and the rebake that follows leaves the camera alone.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_event_drags_write_once_and_keep_their_rows() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    h.state_mut().anim.model = Some("models/robot".into());
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Animation));
    h.run_steps(4);
    click(&mut h, " walk");
    click(&mut h, "Pause");
    let events = |h: &Harness<'static, App>| {
        h.state().project.models["models/robot"]
            .events
            .get("walk")
            .cloned()
            .unwrap_or_default()
    };
    for (t, name) in [(0.1f32, "aaa"), (0.3, "bbb")] {
        h.state_mut().anim.time = t;
        h.state_mut().anim.new_event = name.into();
        h.run_steps(2);
        click(&mut h, "Add at");
        wait_for(&mut h, "the event", |a| {
            a.project.models["models/robot"]
                .events
                .get("walk")
                .is_some_and(|e| e.iter().any(|(_, n)| n == name))
        });
    }
    assert_eq!(
        events(&h),
        [(0.1, "aaa".to_string()), (0.3, "bbb".to_string())]
    );

    // The camera the user left is the camera after the rebake.
    // (the camera eases to its goal: zoom out, and let it arrive)
    h.state_mut()
        .anim
        .preview_cam_mut()
        .expect("a preview")
        .zoom(-400.0);
    h.run_steps(120);
    let dist_before = h
        .state_mut()
        .anim
        .preview_cam_mut()
        .expect("a preview")
        .dist;
    let generation = h.state().project.generation;
    let manifest_before = std::fs::read_to_string("assets/manifest.toml").unwrap();

    // Drag the first row's time past the second event.
    let spin = {
        let all: Vec<_> = h.get_all_by_role(Role::SpinButton).collect();
        let vals: Vec<_> = all.iter().map(|n| n.value()).collect();
        let rows: Vec<_> = all
            .iter()
            .filter(|n| matches!(n.value().as_deref(), Some("0.10 s" | "0.30 s")))
            .collect();
        assert_eq!(rows.len(), 2, "one time field per event: {vals:?}");
        rows[0].rect()
    };
    let start = spin.center();
    h.hover_at(start);
    h.run_steps(1);
    h.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(1);
    for step in 1..=10 {
        let pos = start + egui::vec2(step as f32 * 6.0, 0.0);
        h.event(egui::Event::PointerMoved(pos));
        h.run_steps(2);
        assert_eq!(
            std::fs::read_to_string("assets/manifest.toml").unwrap(),
            manifest_before,
            "nothing is written while the drag is on (step {step})"
        );
    }
    h.event(egui::Event::PointerButton {
        pos: start + egui::vec2(60.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    wait_for(&mut h, "the dragged event", |a| {
        a.project.models["models/robot"]
            .events
            .get("walk")
            .is_some_and(|e| e.first().is_some_and(|(_, n)| n == "bbb"))
    });
    let after = events(&h);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(
        (after[0].1.as_str(), after[1].1.as_str()),
        ("bbb", "aaa"),
        "{after:?}"
    );
    assert!(after[1].0 > after[0].0, "{after:?}");
    wait_for(&mut h, "the rebake", |a| a.project.generation > generation);
    h.run_steps(120);
    let dist_after = h
        .state_mut()
        .anim
        .preview_cam_mut()
        .expect("a preview")
        .dist;
    assert!(
        (dist_after - dist_before).abs() < 1e-3,
        "the rebake left the camera where it was: {dist_before} then {dist_after}"
    );
    leave_temp_project(&repo);
}

/// A name typed for the console pose stays (issue 9), and a typed event
/// name keeps its characters (issue 4).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_pose_and_event_names_keep_what_is_typed() {
    let Some((mut h, _tmp, repo)) = temp_project_app(egui::vec2(1600.0, 1000.0)) else {
        return;
    };
    h.state_mut().anim.model = Some("models/robot".into());
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Animation));
    h.run_steps(4);
    assert_eq!(h.state().anim.pose_name, "robot-pose");
    h.state_mut().anim.pose_name = "dance".into();
    h.run_steps(4);
    assert_eq!(
        h.state().anim.pose_name,
        "dance",
        "not reset to the model's name"
    );
    // Another model gets its own default.
    pick(&mut h, "Animated model", "models/strider");
    h.run_steps(3);
    assert_eq!(h.state().anim.pose_name, "strider-pose");
    pick(&mut h, "Animated model", "models/robot");

    // An event's name, typed a character a frame.
    click(&mut h, " walk");
    click(&mut h, "Pause");
    h.state_mut().anim.new_event = "foot".into();
    h.run_steps(2);
    click(&mut h, "Add at");
    wait_for(&mut h, "the event", |a| {
        a.project.models["models/robot"]
            .events
            .get("walk")
            .is_some_and(|e| e.len() == 1)
    });
    type_into(&mut h, "foot", "_l");
    assert!(
        h.get_all_by_role(Role::TextInput)
            .any(|n| n.value().as_deref() == Some("foot_l")),
        "the typed characters stay in the field"
    );
    enter(&mut h);
    wait_for(&mut h, "the renamed event", |a| {
        a.project.models["models/robot"]
            .events
            .get("walk")
            .is_some_and(|e| e.iter().any(|(_, n)| n == "foot_l"))
    });
    leave_temp_project(&repo);
}

/// The tab in both modes at the editor's smallest size: the model picker
/// now sits in the first row beside the mode buttons, and the graph's
/// Transitions list, notes and layer fields must not overlap or leave the
/// window (the audit of issue 16's move).
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_tab_layout_is_clean_in_both_modes_at_960() {
    let size = egui::vec2(960.0, 600.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    h.state_mut().anim.model = Some("models/strider".into());
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Animation));
    h.run_steps(6);
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation clips at 960x600");
    open_graph(
        &mut h,
        "models/strider",
        "strider_layers",
        Some("layer:upper,state:aim"),
    );
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation graph at 960x600");
    leave_temp_project(&repo);
}

/// The tab shows the animated model that is selected, each time the
/// selection changes: an entity in the Hierarchy, a model in Assets. Its
/// own picker holds until then, and a selection with nothing to animate
/// leaves the tab as it is. (It used to follow the first selection only.)
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_tab_follows_what_is_selected() {
    use crate::app::AssetSel;
    let size = egui::vec2(1600.0, 1000.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    let run = |h: &mut Harness<'static, App>, cmd: Cmd| {
        h.state_mut().cmds.push(cmd);
        h.run_steps(4);
    };
    let shown = |h: &Harness<'static, App>| h.state().anim.model.clone().unwrap_or_default();
    run(&mut h, Cmd::FocusTab(Tab::Animation));
    // A model picked in Assets.
    run(
        &mut h,
        Cmd::SelectAsset(AssetSel::Model("models/strider".into())),
    );
    assert_eq!(shown(&h), "models/strider");
    // An entity in the scene: the tab moves to its model.
    let walker = crate::ui_tests::find(&h.state().doc.scene, "robot-walker");
    run(&mut h, Cmd::Select(Some(walker.clone())));
    assert_eq!(shown(&h), "models/robot", "the selected entity's model");
    assert_eq!(
        h.state().anim.clip.as_deref(),
        Some("idle"),
        "its first clip"
    );
    // The tab's own picker holds while the selection stays.
    pick(&mut h, "Animated model", "models/strider");
    h.run_steps(4);
    assert_eq!(shown(&h), "models/strider", "picked in the tab");
    h.run_steps(8);
    assert_eq!(shown(&h), "models/strider", "the selection did not change");
    // Nothing to animate in the selection: the tab stays, and says why it
    // shows another model than the selected one (silent, it read as "the
    // tab ignores what I pick": most models of a project have no clips).
    let notice = "has no animation clips";
    assert!(h.query_by_label_contains(notice).is_none());
    run(
        &mut h,
        Cmd::SelectAsset(AssetSel::Model("models/crate".into())),
    );
    assert_eq!(shown(&h), "models/strider");
    // It names both: the model picked and the one on screen.
    h.get_by_label_contains("The selected model, models/crate, has no animation clips");
    h.get_by_label_contains("Showing models/strider.");
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation tab with the notice");
    run(&mut h, Cmd::Select(None));
    assert_eq!(shown(&h), "models/strider");
    // (The asset stays selected in Assets, and so does the notice, until
    // the selection moves to something that animates.)
    run(
        &mut h,
        Cmd::SelectAsset(AssetSel::Model("models/strider".into())),
    );
    assert!(
        h.query_by_label_contains(notice).is_none(),
        "an animated model"
    );
    // The same entity again is a new selection.
    run(&mut h, Cmd::Select(Some(walker.clone())));
    assert_eq!(shown(&h), "models/robot");
    // So is another entity with the same model, after the picker moved on.
    h.state_mut().anim.model = Some("models/strider".into());
    h.run_steps(4);
    assert_eq!(shown(&h), "models/strider", "the picker holds");
    let other = {
        let mut found = None;
        h.state().doc.scene.walk(|p, e| {
            let robot = e.model.as_ref().is_some_and(|m| m.path == "models/robot");
            if robot && p != walker.as_slice() && found.is_none() {
                found = Some(p.to_vec());
            }
        });
        found.expect("the showcase has two robots")
    };
    run(&mut h, Cmd::Select(Some(other)));
    assert_eq!(
        shown(&h),
        "models/robot",
        "another robot is a new selection"
    );
    // Hidden while the selection changes: it catches up when shown.
    run(&mut h, Cmd::FocusTab(Tab::Scene));
    run(
        &mut h,
        Cmd::SelectAsset(AssetSel::Model("models/strider".into())),
    );
    run(&mut h, Cmd::FocusTab(Tab::Animation));
    assert_eq!(shown(&h), "models/strider");
    assert_eq!(h.state().log.counts().1, 0, "no errors");
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation tab after following");
    leave_temp_project(&repo);
}

/// The Animation tab's Face panel (issue #397): sliders per expression,
/// gaze pad, automatic life on/off, both tiers side by side, and a clean
/// layout at 960x600.
#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn animation_face_panel_drives_expressions_gaze_life_and_is_clean_at_960() {
    let size = egui::vec2(960.0, 600.0);
    let Some((mut h, _tmp, repo)) = temp_project_app(size) else {
        return;
    };
    std::fs::create_dir_all("assets/art").unwrap();
    std::fs::write(
        "assets/art/strider.face.ron",
        r#"(
    model: "models/strider",
    head: "head",
    poses: {
        "blink_l": { "arm_l": (turn: (25, 0, 0)) },
        "blink_r": { "arm_r": (turn: (25, 0, 0)) },
        "joy": { "head": (turn: (-10, 0, 0)) },
        "a": { "head": (turn: (12, 0, 0)) },
    },
    gaze: (left: "arm_l", right: "arm_r", yaw: 28, pitch: 20),
    eyes: { "neutral": "sprites/player", "blink": "sprites/hero", "joy": "sprites/coin" },
    mouth: { "neutral": "sprites/ground", "a": "sprites/brick" },
)"#,
    )
    .unwrap();

    h.state_mut().anim.model = Some("models/strider".into());
    h.state_mut().anim.mode = AnimMode::Face;
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Animation));
    h.run_steps(8);

    // Loaded face with sliders and no errors.
    assert_eq!(h.state().anim.face.face_name.as_deref(), Some("strider"));
    assert!(
        h.state().anim.face.error.is_none(),
        "{:?}",
        h.state().anim.face.error
    );
    assert_eq!(h.state().anim.face.weights.len(), 4);
    assert!(h.query_by_label("Gaze pad").is_some(), "gaze pad present");
    assert!(
        h.query_by_label("Automatic life").is_some(),
        "life toggle present"
    );
    assert!(h.query_by_label("Face joy").is_some(), "joy slider present");

    // Layout audit at 960x600.
    crate::layout_audit::assert_clean(&mut h, size, true, "Animation face at 960x600");

    // Driving a slider updates the runtime Face and the console cell pick.
    if let Some((_, w)) = h
        .state_mut()
        .anim
        .face
        .weights
        .iter_mut()
        .find(|(n, _)| n == "joy")
    {
        *w = 0.9;
    }
    h.run_steps(3);
    assert!(
        (h.state().anim.face.face.weight(trino_core::Expr::JOY) - 0.9).abs() < 1e-4,
        "joy weight reaches runtime Face"
    );
    let (_, eye_cell, _) = h.state().anim.face.active_cell_names();
    assert_eq!(eye_cell, "joy", "console tier switches to joy cell");

    // Clicking the life toggle turns automatic life on.
    click(&mut h, "Automatic life");
    h.run_steps(3);
    assert!(h.state().anim.face.life);
    assert!(h.state().anim.face.face.is_alive());

    // Switching the drawings to the 3DS updates the tier header.
    click(&mut h, "On 3DS");
    h.run_steps(2);
    assert_eq!(
        h.state().anim.face.console_profile,
        trino_platform_pc::SimProfile::N3ds
    );

    // Clicking Reset zeroes sliders and gaze.
    click(&mut h, "Reset");
    h.run_steps(2);
    assert!(h.state().anim.face.weights.iter().all(|(_, w)| *w == 0.0));

    leave_temp_project(&repo);
}
