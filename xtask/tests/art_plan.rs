//! `cargo xtask art status|check|review|approve|reopen` end-to-end tests
//! through the real xtask binary (issue #389).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_asset_pipeline::art::{
    self, ArtError, ArtPlan, PartEdit, PartState, fingerprint_json_str, part_dump_path,
    save_edits_atomic,
};
use trino_asset_pipeline::{BakeOptions, Platform, bake_with_options};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask_in(project: &Path, args: &[&str]) -> Output {
    let proj_str = project.to_string_lossy().into_owned();
    let mut full = vec!["--project", &proj_str];
    full.extend_from_slice(args);
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(&full)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .env_remove("TRINO_AGENT")
        .env_remove("CLAUDECODE")
        .output()
        .expect("spawn xtask")
}

fn xtask_with_env(project: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let proj_str = project.to_string_lossy().into_owned();
    let mut full = vec!["--project", &proj_str];
    full.extend_from_slice(args);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(&full)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .env_remove("TRINO_AGENT")
        .env_remove("CLAUDECODE");
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn xtask")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON ({e}):\nstdout: {}\nstderr: {}",
            stdout(o),
            stderr(o)
        )
    })
}

fn setup_project(plan_name: &str, plan_ron: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("trino.toml"),
        "[project]\nname = \"art-test\"\ntitle = \"Art Test\"\ndescription = \"Test\"\nauthor = \"Test\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    let p = art::plan_path(dir.path(), plan_name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, plan_ron).unwrap();
    dir
}

fn write_dump(project: &Path, plan_name: &str, part: &str, json_text: &str) -> String {
    let p = part_dump_path(project, plan_name, part);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, json_text).unwrap();
    fingerprint_json_str(json_text).unwrap()
}

fn make_dump_json(x0: f64, triangles: u32, neck_edges: Option<u32>) -> String {
    let borders = match neck_edges {
        Some(n) => format!(r#"{{"neck": {n}}}"#),
        None => "{}".to_string(),
    };
    let loops = match neck_edges {
        Some(n) => format!("[{n}]"),
        None => "[]".to_string(),
    };
    format!(
        r#"{{
  "counts": {{
    "border_loops": {loops},
    "borders": {borders},
    "faces": 6,
    "ngons": 0,
    "quads": 6,
    "triangles": {triangles},
    "vertices": 8
  }},
  "faces": [[0, 1, 2, 3]],
  "object": "Part",
  "uvs": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]],
  "version": 1,
  "vertices": [[{x0:.5}, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
  "weights": [[["spine", 1.0]], [["spine", 1.0]], [["spine", 1.0]], [["spine", 1.0]]]
}}
"#
    )
}

#[test]
fn new_session_status_reports_approved_review_next_and_budgets() {
    // Also verify the committed fixture plan parses and validates cleanly.
    let fixture = root().join("xtask/tests/fixtures/art_plan/plan.ron");
    let loaded_fixture = ArtPlan::load(&fixture).expect("fixture plan must load and validate");
    assert_eq!(loaded_fixture.plan.parts.len(), 2);

    let head_dump = make_dump_json(0.0, 24, Some(16));
    let head_fp = fingerprint_json_str(&head_dump).unwrap();

    let plan_ron = format!(
        r#"(
    model: "models/hero",
    brief: "A hero character",
    sheet: "art/hero/sheet.png",
    targets: {{
        "pc": (triangles: 500, joints: 30),
        "n64": (triangles: 100, joints: 12),
    }},
    parts: [
        (
            name: "head",
            triangles: 40,
            borders: {{ "neck": 16 }},
            gates: [Inspect],
            state: Approved,
            approval: (by: "Alice", at: "2026-12-30", fingerprint: "{head_fp}"),
        ),
        (
            name: "hand",
            mirrored: true,
            triangles: 30,
            gates: [Inspect],
            state: Review,
            note: "silhouette matches sheet",
        ),
        (
            name: "torso",
            triangles: 50,
            borders: {{ "neck": 16 }},
            needs: ["head"],
            state: Todo,
        ),
        (
            name: "coat",
            triangles: 60,
            needs: ["torso"],
            state: Todo,
        ),
    ],
    origin: Original,
)
"#
    );

    let dir = setup_project("hero", &plan_ron);
    // Do NOT create head's dump yet: missing dump reports `not built here` and never reopens.
    let out = xtask_in(dir.path(), &["art", "status", "hero", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let j = json(&out);
    assert_eq!(j["approved"], serde_json::json!(["head"]));
    assert_eq!(j["waiting_for_review"], serde_json::json!(["hand"]));
    assert_eq!(j["next"], serde_json::json!(["torso"]));
    assert_eq!(j["blocked"][0]["part"], "coat");
    assert_eq!(j["blocked"][0]["waiting_on"], serde_json::json!(["torso"]));
    assert_eq!(j["parts"][0]["dump_status"], "not built here");
    assert_eq!(j["parts"][0]["effective_state"], "Approved");
    assert_eq!(j["budgets"]["pc"]["planned_triangles"], 180);
    assert_eq!(j["budgets"]["pc"]["budget_triangles"], 500);
    assert_eq!(j["budgets"]["pc"]["over_budget"], false);
    assert_eq!(j["budgets"]["n64"]["over_budget"], true);

    // Text output also clearly names approved, waiting, next and `not built here`.
    let text_out = xtask_in(dir.path(), &["art", "status", "hero"]);
    assert_eq!(text_out.status.code(), Some(0));
    let text = stdout(&text_out);
    assert!(text.contains("approved (1): head"), "{text}");
    assert!(text.contains("waiting for review (1): hand"), "{text}");
    assert!(text.contains("next (1): torso"), "{text}");
    assert!(text.contains("not built here"), "{text}");
}

#[test]
fn moving_one_vertex_reopens_that_part_and_no_other() {
    let head_dump = make_dump_json(0.0, 24, Some(16));
    let hand_dump = make_dump_json(0.0, 18, None);
    let head_fp = fingerprint_json_str(&head_dump).unwrap();
    let hand_fp = fingerprint_json_str(&hand_dump).unwrap();

    let plan_ron = format!(
        r#"// Keep this comment!
(
    model: "models/hero",
    brief: "Vertex drift test",
    parts: [
        (
            name: "head",
            triangles: 40,
            borders: {{ "neck": 16 }},
            gates: [Inspect],
            state: Approved, // head state comment
            approval: (by: "Alice", at: "2026-12-30", fingerprint: "{head_fp}"),
        ),
        (
            name: "hand",
            triangles: 30,
            gates: [Inspect],
            state: Approved, // hand stays approved
            approval: (by: "Alice", at: "2026-12-30", fingerprint: "{hand_fp}"),
        ),
        (
            name: "torso",
            needs: ["head"],
            state: Todo,
        ),
    ],
    origin: Original,
)
"#
    );

    let dir = setup_project("hero", &plan_ron);
    write_dump(dir.path(), "hero", "head", &head_dump);
    write_dump(dir.path(), "hero", "hand", &hand_dump);

    // Initially both approved, torso is next.
    let s0 = json(&xtask_in(dir.path(), &["art", "status", "hero", "--json"]));
    assert_eq!(s0["approved"], serde_json::json!(["head", "hand"]));
    assert_eq!(s0["next"], serde_json::json!(["torso"]));

    // Move ONE vertex of `head` by 0.00001 m.
    let moved_head = make_dump_json(0.00001, 24, Some(16));
    write_dump(dir.path(), "hero", "head", &moved_head);

    // `status` reports `Review (changed since approval)` for `head` ONLY,
    // blocks `torso`, and does NOT modify `plan.ron`.
    let before_plan = std::fs::read_to_string(art::plan_path(dir.path(), "hero")).unwrap();
    let s1 = xtask_in(dir.path(), &["art", "status", "hero", "--json"]);
    assert_eq!(s1.status.code(), Some(0));
    let j1 = json(&s1);
    assert_eq!(j1["approved"], serde_json::json!(["hand"]));
    assert_eq!(j1["waiting_for_review"], serde_json::json!(["head"]));
    assert_eq!(j1["next"], serde_json::json!([]));
    assert_eq!(
        j1["parts"][0]["display_state"],
        "Review (changed since approval)"
    );
    assert_eq!(j1["parts"][1]["display_state"], "Approved");
    let after_status_plan = std::fs::read_to_string(art::plan_path(dir.path(), "hero")).unwrap();
    assert_eq!(
        before_plan, after_status_plan,
        "status must never modify plan.ron"
    );

    // `check` writes `state: Review` back to `plan.ron` for `head` and leaves `hand` Approved.
    let c1 = xtask_in(dir.path(), &["art", "check", "hero", "--json"]);
    assert_eq!(c1.status.code(), Some(0), "{}{}", stdout(&c1), stderr(&c1));
    let cj = json(&c1);
    assert_eq!(cj["reopened"], serde_json::json!(["head"]));

    let after_check_plan = std::fs::read_to_string(art::plan_path(dir.path(), "hero")).unwrap();
    assert!(after_check_plan.contains("state: Review, // head state comment"));
    assert!(after_check_plan.contains("state: Approved, // hand stays approved"));
    let parsed = ArtPlan::load(&art::plan_path(dir.path(), "hero"))
        .unwrap()
        .plan;
    assert_eq!(parsed.part("head").unwrap().state, PartState::Review);
    assert_eq!(parsed.part("hand").unwrap().state, PartState::Approved);
    assert!(art::check_summary_path(dir.path(), "hero", "head").is_file());
}

#[test]
fn rebuilding_dump_with_different_key_order_keeps_approval() {
    let dump_a = r#"{"counts":{"border_loops":[8],"borders":{"neck":8},"faces":6,"ngons":0,"quads":6,"triangles":12,"vertices":8},"faces":[[0,1,2,3]],"object":"Head","uvs":[],"version":1,"vertices":[[0.0,0.0,0.0],[1.0,0.0,0.0]],"weights":[[],[]]}"#;
    let dump_b = r#"{
  "version": 1,
  "weights": [[], []],
  "vertices": [
    [0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0]
  ],
  "uvs": [],
  "object": "Head",
  "faces": [[0, 1, 2, 3]],
  "counts": {
    "vertices": 8,
    "triangles": 12,
    "quads": 6,
    "ngons": 0,
    "faces": 6,
    "borders": { "neck": 8 },
    "border_loops": [8]
  }
}
"#;
    let fp = fingerprint_json_str(dump_a).unwrap();
    let plan_ron = format!(
        r#"(
    model: "models/hero",
    brief: "Key-order invariance test",
    parts: [
        (
            name: "head",
            triangles: 20,
            borders: {{ "neck": 8 }},
            gates: [Inspect],
            state: Approved,
            approval: (by: "Alice", at: "2026-12-30", fingerprint: "{fp}"),
        ),
    ],
    origin: Original,
)
"#
    );
    let dir = setup_project("hero", &plan_ron);
    write_dump(dir.path(), "hero", "head", dump_b);

    let c = xtask_in(dir.path(), &["art", "check", "hero", "--json"]);
    assert_eq!(c.status.code(), Some(0), "{}{}", stdout(&c), stderr(&c));
    let cj = json(&c);
    assert_eq!(cj["reopened"], serde_json::json!([]));
    assert_eq!(cj["parts"][0]["state"], "Approved");
}

#[test]
fn approve_refuses_while_gate_fails_stale_or_not_run_and_records_reason() {
    let plan_ron = r#"(
    model: "models/hero",
    brief: "Gate and override test",
    parts: [
        (
            name: "head",
            triangles: 20,
            borders: { "neck": 8 },
            gates: [Inspect, Topology],
            state: Review,
        ),
    ],
    origin: Original,
)
"#;
    let dir = setup_project("hero", plan_ron);

    // 1. Over-budget dump: Inspect fails (30 > 20), Topology not run.
    let over_dump = make_dump_json(0.0, 30, Some(8));
    write_dump(dir.path(), "hero", "head", &over_dump);

    let chk = xtask_in(dir.path(), &["art", "check", "hero", "head"]);
    assert_eq!(
        chk.status.code(),
        Some(1),
        "check must exit 1 on failed gate"
    );
    assert!(
        stdout(&chk).contains("exceeds budget 20"),
        "{}",
        stdout(&chk)
    );

    let app_fail = xtask_in(
        dir.path(),
        &["art", "approve", "hero", "head", "--by", "Alice"],
    );
    assert_eq!(app_fail.status.code(), Some(1));
    let err = stderr(&app_fail);
    assert!(
        err.contains("inspect") && err.contains("exceeds budget 20"),
        "{err}"
    );
    assert!(err.contains("topology") && err.contains("not run"), "{err}");

    // 2. Fix dump so Inspect passes, write stale Topology result.
    let good_dump = make_dump_json(0.0, 12, Some(8));
    let good_fp = write_dump(dir.path(), "hero", "head", &good_dump);
    let topo_path = art::gate_result_path(dir.path(), "hero", "head", art::Gate::Topology);
    std::fs::create_dir_all(topo_path.parent().unwrap()).unwrap();
    std::fs::write(
        &topo_path,
        r#"{"ok":true,"summary":"all quads","fingerprint":"00000000000000000000000000000000","numbers":{},"pictures":[]}"#,
    )
    .unwrap();

    let app_stale = xtask_in(
        dir.path(),
        &["art", "approve", "hero", "head", "--by", "Alice"],
    );
    assert_eq!(app_stale.status.code(), Some(1));
    assert!(
        stderr(&app_stale).contains("stale"),
        "{}",
        stderr(&app_stale)
    );

    // 3. Approve with `--reason` succeeds and records the reason in plan.ron.
    let app_override = xtask_in(
        dir.path(),
        &[
            "art",
            "approve",
            "hero",
            "head",
            "--by",
            "Alice",
            "--reason",
            "topology checked visually",
        ],
    );
    assert_eq!(
        app_override.status.code(),
        Some(0),
        "{}",
        stderr(&app_override)
    );
    let loaded = ArtPlan::load(&art::plan_path(dir.path(), "hero"))
        .unwrap()
        .plan;
    let appr = loaded.part("head").unwrap().approval.as_ref().unwrap();
    assert_eq!(appr.by, "Alice");
    assert_eq!(appr.fingerprint, good_fp);
    assert_eq!(appr.reason.as_deref(), Some("topology checked visually"));

    // 4. Reopen, supply fresh passing Topology result, and approve without `--reason`.
    let reop = xtask_in(dir.path(), &["art", "reopen", "hero", "head"]);
    assert_eq!(reop.status.code(), Some(0), "{}", stderr(&reop));
    std::fs::write(
        &topo_path,
        format!(
            r#"{{"ok":true,"summary":"all quads","fingerprint":"{good_fp}","numbers":{{"poles":0}},"pictures":[]}}"#
        ),
    )
    .unwrap();
    let chk_ok = xtask_in(dir.path(), &["art", "check", "hero", "head"]);
    assert_eq!(
        chk_ok.status.code(),
        Some(0),
        "{}{}",
        stdout(&chk_ok),
        stderr(&chk_ok)
    );
    let app_ok = xtask_in(
        dir.path(),
        &["art", "approve", "hero", "head", "--by", "Bob"],
    );
    assert_eq!(app_ok.status.code(), Some(0), "{}", stderr(&app_ok));
    let loaded2 = ArtPlan::load(&art::plan_path(dir.path(), "hero"))
        .unwrap()
        .plan;
    let appr2 = loaded2.part("head").unwrap().approval.as_ref().unwrap();
    assert_eq!(appr2.by, "Bob");
    assert_eq!(appr2.reason, None);
}

#[test]
fn agent_cannot_approve_unless_allowed_and_can_move_to_review() {
    let plan_ron = r#"(
    model: "models/hero",
    brief: "Agent approval guard test",
    parts: [
        (
            name: "head",
            triangles: 40,
            gates: [Inspect],
            state: Todo,
        ),
        (
            name: "prop_bolt",
            triangles: 40,
            gates: [Inspect],
            agent_may_approve: true,
            state: Todo,
        ),
    ],
    origin: Original,
)
"#;
    let dir = setup_project("hero", plan_ron);
    let dump = make_dump_json(0.0, 12, None);
    write_dump(dir.path(), "hero", "head", &dump);
    write_dump(dir.path(), "hero", "prop_bolt", &dump);

    // Refused via --agent, TRINO_AGENT=1, and CLAUDECODE=1.
    for (args, envs) in [
        (
            vec!["art", "approve", "hero", "head", "--by", "Bot", "--agent"],
            vec![],
        ),
        (
            vec!["art", "approve", "hero", "head", "--by", "Bot"],
            vec![("TRINO_AGENT", "1")],
        ),
        (
            vec!["art", "approve", "hero", "head", "--by", "Bot"],
            vec![("CLAUDECODE", "1")],
        ),
    ] {
        let out = xtask_with_env(dir.path(), &args, &envs);
        assert_eq!(
            out.status.code(),
            Some(1),
            "agent must be refused: {:?}",
            args
        );
        let msg = stderr(&out);
        assert!(msg.contains("approval is a person's"), "{msg}");
        assert!(msg.contains("art review hero head --note"), "{msg}");
    }

    // Agent CAN move the part to Review with a note.
    let rev = xtask_with_env(
        dir.path(),
        &[
            "art",
            "review",
            "hero",
            "head",
            "--note",
            "12 tris within budget",
        ],
        &[("TRINO_AGENT", "1")],
    );
    assert_eq!(rev.status.code(), Some(0), "{}", stderr(&rev));
    let loaded = ArtPlan::load(&art::plan_path(dir.path(), "hero"))
        .unwrap()
        .plan;
    let head = loaded.part("head").unwrap();
    assert_eq!(head.state, PartState::Review);
    assert_eq!(head.note.as_deref(), Some("12 tris within budget"));

    // Part with `agent_may_approve: true` allows agent approval.
    let ok = xtask_with_env(
        dir.path(),
        &[
            "art",
            "approve",
            "hero",
            "prop_bolt",
            "--by",
            "Bot",
            "--agent",
        ],
        &[("TRINO_AGENT", "1")],
    );
    assert_eq!(ok.status.code(), Some(0), "{}", stderr(&ok));
    let loaded2 = ArtPlan::load(&art::plan_path(dir.path(), "hero"))
        .unwrap()
        .plan;
    assert_eq!(
        loaded2.part("prop_bolt").unwrap().state,
        PartState::Approved
    );
}

#[test]
fn syntax_and_validation_errors_name_line_and_exit_2() {
    let broken = "(\n    model: \"models/x\",\n    brief: \"b\",\n    parts: [\n        (name: \"a\" state: Todo),\n    ],\n)\n";
    let dir = setup_project("broken", broken);
    let out = xtask_in(dir.path(), &["art", "status", "broken"]);
    assert_eq!(out.status.code(), Some(2));
    let err = stderr(&out);
    assert!(err.contains("plan.ron:5:"), "{err}");

    let unknown_field =
        "(\n    model: \"models/x\",\n    brief: \"b\",\n    nope: true,\n    parts: [],\n)\n";
    let dir2 = setup_project("badfield", unknown_field);
    let out2 = xtask_in(dir2.path(), &["art", "status", "badfield"]);
    assert_eq!(out2.status.code(), Some(2));
    assert!(stderr(&out2).contains("plan.ron:4:"), "{}", stderr(&out2));
}

#[test]
fn surgical_writer_preserves_tricky_comments_and_strings_byte_for_byte() {
    let plan_ron = r###"// Top comment (not touched)
(
    model: "models/tricky",
    brief: "contains state: Todo, ), /* fake comment */ and 'q'",
    parts: [
        // Part A: tricky literals and nested comments — must remain byte-for-byte identical.
        (
            name: "alpha",
            refs: [r##"raw string with "state: Todo", ) and /*"##],
            /* outer /* inner with state: Todo and ) */ end */
            state: Todo, // keep alpha comment
        ),
        // Part B: edited by review / approve / reopen
        (
            name: "beta",
            triangles: 40,
            gates: [Inspect],
            state: Todo, // keep beta inline comment
        ),
        // Part C: untouched tail
        (name: "gamma", state: Doing),
    ],
    origin: Original,
)
"###;

    let dir = setup_project("tricky", plan_ron);
    let dump = make_dump_json(0.0, 12, None);
    write_dump(dir.path(), "tricky", "beta", &dump);

    let beta_marker = "// Part B: edited by review / approve / reopen";
    let gamma_marker = "// Part C: untouched tail";
    let orig_beta = plan_ron.find(beta_marker).unwrap();
    let orig_gamma = plan_ron.find(gamma_marker).unwrap();

    for args in [
        vec![
            "art",
            "review",
            "tricky",
            "beta",
            "--note",
            "looks \"good\"",
        ],
        vec!["art", "approve", "tricky", "beta", "--by", "Vitor"],
        vec!["art", "reopen", "tricky", "beta"],
    ] {
        let out = xtask_in(dir.path(), &args);
        assert_eq!(out.status.code(), Some(0), "{:?}: {}", args, stderr(&out));
        let now = std::fs::read_to_string(art::plan_path(dir.path(), "tricky")).unwrap();
        let now_gamma = now.find(gamma_marker).unwrap();
        assert_eq!(
            &now[..orig_beta],
            &plan_ron[..orig_beta],
            "prefix changed on {:?}",
            args
        );
        assert_eq!(
            &now[now_gamma..],
            &plan_ron[orig_gamma..],
            "suffix changed on {:?}",
            args
        );
        assert!(
            now.contains("// keep beta inline comment"),
            "inline comment lost on {:?}",
            args
        );
        assert!(!now.contains('\r'), "CRLF must never be written");
    }
}

#[test]
fn concurrent_change_refuses_to_overwrite_plan() {
    let plan_ron = "(model: \"models/x\", brief: \"b\", parts: [(name: \"head\", state: Todo)], origin: Original)\n";
    let dir = setup_project("race", plan_ron);
    let path = art::plan_path(dir.path(), "race");
    let loaded = ArtPlan::load(&path).unwrap();

    let external = "// concurrent edit\n".to_string() + plan_ron;
    std::fs::write(&path, &external).unwrap();

    let err = save_edits_atomic(
        &loaded,
        &[(
            "head",
            PartEdit {
                state: PartState::Review,
                approval: None,
                note: Some(Some("done".into())),
            },
        )],
    )
    .unwrap_err();
    assert!(matches!(err, ArtError::ConcurrentChange { .. }), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
}

#[test]
fn no_plan_ends_up_in_bake_package_or_scaffold() {
    // 1. Project with both real assets and an art plan under /art/.
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let sprites = assets.join("shared/sprites");
    std::fs::create_dir_all(&sprites).unwrap();
    // Write a valid 2x2 RGBA PNG.
    let png_path = sprites.join("dot.png");
    {
        let file = std::fs::File::create(&png_path).unwrap();
        let mut enc = png::Encoder::new(file, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[255u8; 16]).unwrap();
    }
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[sprites.dot]\nfile = \"sprites/dot.png\"\nformats = { n64 = \"RGBA5551\", pc = \"RGBA8\" }\n",
    )
    .unwrap();

    let plan_path = art::plan_path(dir.path(), "secret_hero");
    std::fs::create_dir_all(plan_path.parent().unwrap()).unwrap();
    std::fs::write(
        &plan_path,
        "(model: \"models/secret_hero\", brief: \"SECRET_ART_PLAN_MARKER\", parts: [(name: \"head\", state: Todo)], origin: Original)\n",
    )
    .unwrap();
    write_dump(
        dir.path(),
        "secret_hero",
        "head",
        &make_dump_json(0.0, 12, None),
    );

    // Bake for dev PC and for packaged PC.
    for (label, opts) in [
        ("dev", BakeOptions::dev(1)),
        ("pkg", BakeOptions::for_pc_package("native", 1)),
    ] {
        let out = dir.path().join(format!("out_{label}"));
        let report = bake_with_options(&assets, Platform::Pc, &out, opts).unwrap();
        for entry in &report.entries {
            assert!(
                !entry.logical.contains("art") && !entry.logical.contains("secret_hero"),
                "{label} bake entry leaked art plan: {}",
                entry.logical
            );
        }
        let index = std::fs::read_to_string(out.join("index.toml")).unwrap();
        assert!(
            !index.contains("secret_hero") && !index.contains("plan.ron"),
            "{index}"
        );
        for entry in std::fs::read_dir(&out).unwrap() {
            let p = entry.unwrap().path();
            if p.is_file() {
                let bytes = std::fs::read(&p).unwrap();
                assert!(
                    !bytes
                        .windows(b"SECRET_ART_PLAN_MARKER".len())
                        .any(|w| w == b"SECRET_ART_PLAN_MARKER"),
                    "art plan bytes leaked into {}",
                    p.display()
                );
            }
        }
    }

    // 2. Scaffold templates never contain or copy `art/`.
    assert!(!root().join("templates/standalone/art").exists());
    assert!(!root().join("templates/new-game/art").exists());
    let dest = dir.path().join("scaffolded");
    let names = trino_scaffold::Names::new("demo-game").unwrap();
    let engine = trino_scaffold::EngineSource::Path(root());
    trino_scaffold::scaffold(
        &root(),
        &dest,
        &names,
        &engine,
        trino_scaffold::Template::Blank,
    )
    .unwrap();
    assert!(!dest.join("art").exists(), "scaffold must not copy art/");
}

#[test]
fn blender_part_dump_fingerprint_is_stable_across_runs() {
    let blender = match Command::new("blender").arg("--version").output() {
        Ok(o) if o.status.success() => "blender",
        _ => {
            eprintln!(
                "skipping blender_part_dump_fingerprint_is_stable_across_runs: blender not found"
            );
            return;
        }
    };

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("run_dump.py");
    let tools = root().join("tools/blender/art_tools.py");
    let out1 = dir.path().join("cube1.part.json");
    let out2 = dir.path().join("cube2.part.json");
    let out3 = dir.path().join("cube_moved.part.json");

    let py = format!(
        r#"import bpy, sys
ns = {{}}
exec(open(r"{tools}", encoding="utf-8").read(), ns)
cube = bpy.data.objects["Cube"]
ns["part_dump"](cube, r"{out1}")
ns["part_dump"](cube, r"{out2}")
cube.data.vertices[0].co.x += 0.001
ns["part_dump"](cube, r"{out3}")
"#,
        tools = tools.display(),
        out1 = out1.display(),
        out2 = out2.display(),
        out3 = out3.display(),
    );
    std::fs::write(&script, py).unwrap();

    let status = Command::new(blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(&script)
        .output()
        .expect("run blender");
    assert!(
        status.status.success(),
        "blender failed:\n{}\n{}",
        stdout(&status),
        stderr(&status)
    );

    let d1 = art::load_part_dump(&out1).unwrap().unwrap();
    let d2 = art::load_part_dump(&out2).unwrap().unwrap();
    let d3 = art::load_part_dump(&out3).unwrap().unwrap();

    assert_eq!(d1.dump.counts.vertices, 8);
    assert_eq!(d1.dump.counts.quads, 6);
    assert_eq!(d1.dump.counts.triangles, 12);
    assert_eq!(d1.dump.counts.border_loops, Vec::<u32>::new());
    assert_eq!(
        d1.fingerprint, d2.fingerprint,
        "two dumps of the same cube must hash identically"
    );
    assert_ne!(
        d1.fingerprint, d3.fingerprint,
        "moving one vertex must change the fingerprint"
    );
}
