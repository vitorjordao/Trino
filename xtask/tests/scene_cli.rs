//! `cargo xtask scene check|export` through the real binary: the
//! text-first loop an agent or a script runs after editing scene, prefab
//! and material files by hand.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A scene whose references dangle: an unknown material, an unknown
/// prefab and a portal naming a cell that does not exist.
const BROKEN: &str = r#"(
    version: 2,
    name: "broken",
    entities: [
        (
            name: "crate",
            model: Some((path: "models/crate", material: Some("materials/no-such-material"))),
        ),
        (
            name: "ghost",
            prefab: Some((path: "prefabs/no-such-prefab")),
        ),
        (
            name: "door",
            vis: Some(Portal(size: (1.0, 2.0, 0.2), a: "hall", b: "nowhere")),
        ),
    ],
)"#;

fn write(dir: &Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p.to_str().unwrap().to_string()
}

/// How many files `dir` holds, its subfolders' too (`prefabs/old_street/`).
fn files_under(dir: &Path) -> usize {
    let entries = std::fs::read_dir(dir).unwrap().flatten();
    entries
        .map(|e| match e.file_type().unwrap().is_dir() {
            true => files_under(&e.path()),
            false => 1,
        })
        .sum()
}

#[test]
fn scene_check_accepts_every_repo_scene() {
    let o = xtask(&["scene", "check"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    let scenes: Vec<_> = std::fs::read_dir(root().join("scenes"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".scene.ron"))
        .collect();
    assert!(!scenes.is_empty());
    for e in &scenes {
        let name = e.file_name().to_string_lossy().to_string();
        let line = out
            .lines()
            .find(|l| l.starts_with("ok  ") && l.contains(&name))
            .unwrap_or_else(|| panic!("no ok line for {name}:\n{out}"));
        assert!(line.ends_with("draw items)"), "{line}");
    }
    let materials = files_under(&root().join("assets/materials"));
    let prefabs = files_under(&root().join("prefabs"));
    assert!(
        out.contains(&format!(
            "{materials} material(s), {prefabs} prefab(s), {} scene file(s)",
            scenes.len()
        )),
        "{out}"
    );

    // None of them looks at its scene from under the ground or from within.
    let err = text(&o.stderr);
    assert!(
        !err.contains("the scene's camera") && !err.contains("the camera `"),
        "{err}"
    );

    // One named file is checked alone.
    let one = xtask(&["scene", "check", "scenes/showcase.scene.ron"]);
    assert!(one.status.success(), "{}", text(&one.stderr));
    assert!(text(&one.stdout).contains(", 1 scene file(s)"));
}

/// A project outside the repository: its `trino.toml`, an empty manifest
/// and one scene of its own.
fn project(dir: &Path) {
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join("assets/manifest.toml"), "version = 1\n").unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"p\"\ntitle = \"P\"\n\n[n64]\npackage = \"p\"\n\n[3ds]\npackage = \"p\"\nbin = \"p\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scenes/yard.scene.ron"),
        "(version: 2, name: \"yard\", entities: [(name: \"marker\")])",
    )
    .unwrap();
}

/// With no file named the check reads the scenes in subfolders of `scenes/`:
/// a mistake in one of them fails it.
#[test]
fn scene_check_reads_the_subfolders_too() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    let p = tmp.path().to_str().unwrap();
    let deep = tmp.path().join("scenes/world/one");
    std::fs::create_dir_all(&deep).unwrap();
    let fine = "(version: 2, name: \"cave\", entities: [(name: \"marker\")])";
    std::fs::write(deep.join("cave.scene.ron"), fine).unwrap();
    let o = xtask(&["scene", "check", "--project", p]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(text(&o.stdout).contains(", 2 scene file(s)"));
    let broken = fine.replace("name: \"marker\"", "prefab: Some((path: \"gone\"))");
    std::fs::write(deep.join("cave.scene.ron"), broken).unwrap();
    let o = xtask(&["scene", "check", "--project", p]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("cave.scene.ron"));
}

/// `scene check|export` follow the selected project (`--project`, as every
/// other command does): they used to read the engine's own `scenes/` and
/// `assets/` whatever project was selected, so a relative scene path of an
/// external project failed with `cannot read <engine>/xtask/../<path>`.
#[test]
fn scene_commands_follow_the_selected_project() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    let p = tmp.path().to_str().unwrap();

    // Without a file: the project's scenes, not the engine's.
    let o = xtask(&["scene", "check", "--project", p]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    assert!(out.contains("yard.scene.ron"), "{out}");
    assert!(out.contains(", 1 scene file(s)"), "{out}");
    assert!(
        !out.contains("showcase.scene.ron"),
        "the engine's scenes: {out}"
    );

    // A path relative to the project root.
    let o = xtask(&["scene", "check", "scenes/yard.scene.ron", "--project", p]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(text(&o.stdout).contains(", 1 scene file(s)"));

    // `export` reads and writes inside the project too.
    let o = xtask(&[
        "scene",
        "export",
        "scenes/yard.scene.ron",
        "yard_gen.rs",
        "--project",
        p,
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(tmp.path().join("yard_gen.rs").is_file());
}

#[test]
fn scene_check_reports_dangling_references_and_parse_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let broken = write(tmp.path(), "broken.scene.ron", BROKEN);
    let o = xtask(&["scene", "check", &broken]);
    assert!(!o.status.success(), "dangling references fail the check");
    let err = text(&o.stderr);
    assert!(
        err.contains("crate: unknown material `materials/no-such-material`"),
        "{err}"
    );
    assert!(err.contains("no-such-prefab"), "{err}");
    assert!(
        err.contains("portal names unknown cell `hall`"),
        "portal warning: {err}"
    );
    assert!(
        err.contains("broken.scene.ron"),
        "warnings name the file: {err}"
    );
    // The scene still resolved (and was listed) before the verdict.
    assert!(text(&o.stdout).contains("ok  "), "{}", text(&o.stdout));

    let garbage = write(
        tmp.path(),
        "garbage.scene.ron",
        "( version: 2, entities: [ (name: ",
    );
    let o = xtask(&["scene", "check", &garbage]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("error: "), "{}", text(&o.stderr));

    let o = xtask(&["scene", "check", "/no/such.scene.ron"]);
    assert!(!o.status.success(), "a missing scene is an error");
}

#[test]
fn scene_without_a_subcommand_prints_the_usage() {
    for args in [
        &["scene"][..],
        &["scene", "frob"],
        &["scene", "export", "one-arg"],
        &["scene", "export", "--platform", "wii", "a.ron", "b.rs"],
    ] {
        let o = xtask(args);
        assert!(!o.status.success(), "{args:?}");
        assert!(
            text(&o.stderr)
                .contains("cargo xtask scene export [--platform pc|n64|3ds|web|n64_expanded|n3ds_new] [--bake-grading] <scene.ron> <out.rs>"),
            "{args:?}: {}",
            text(&o.stderr)
        );
    }
}

/// A scene with an N64 variant: `--platform n64` exports the console's
/// model, the default (PC) the base one.
#[test]
fn scene_export_applies_the_platform_variants() {
    let tmp = tempfile::tempdir().unwrap();
    let scene = write(
        tmp.path(),
        "variants.scene.ron",
        r#"(version: 3, name: "variants", entities: [(
            name: "rock",
            model: Some((path: "models/rock")),
            platforms: (n64: Some((model: Some("models/crate"))), n3ds: Some((disabled: true))),
        )])"#,
    );
    let hex = |p: &str| format!("ModelId({:#010x})", trino_core::asset_id(p));
    let export = |platform: Option<&str>| {
        let out = tmp
            .path()
            .join(format!("{}.rs", platform.unwrap_or("default")));
        let mut args = vec!["scene", "export"];
        if let Some(p) = platform {
            args.extend(["--platform", p]);
        }
        args.extend([scene.as_str(), out.to_str().unwrap()]);
        let o = xtask(&args);
        assert!(o.status.success(), "{}", text(&o.stderr));
        std::fs::read_to_string(&out).unwrap()
    };
    let pc = export(None);
    assert!(pc.contains(&hex("models/rock")) && !pc.contains(&hex("models/crate")));
    let n64 = export(Some("n64"));
    assert!(n64.contains(&hex("models/crate")) && !n64.contains(&hex("models/rock")));
    assert!(n64.contains("scene export --platform n64"));
    let n3ds = export(Some("3ds"));
    assert!(!n3ds.contains("\"rock\""), "disabled on the 3DS: {n3ds}");
}

/// A hardware tier (issue #54) applies its own variant over its console's,
/// and falls back to the console's where it has none.
#[test]
fn scene_export_applies_the_tier_variants_over_the_consoles() {
    let tmp = tempfile::tempdir().unwrap();
    let scene = write(
        tmp.path(),
        "tiers.scene.ron",
        r#"(version: 5, name: "tiers", entities: [(
            name: "rock",
            model: Some((path: "models/rock")),
            platforms: (
                n64: Some((model: Some("models/crate"))),
                n64_expanded: Some((model: Some("models/statue"))),
                n3ds: Some((disabled: true)),
            ),
        )])"#,
    );
    let hex = |p: &str| format!("ModelId({:#010x})", trino_core::asset_id(p));
    let export = |platform: &str| {
        let out = tmp.path().join(format!("{platform}.rs"));
        let o = xtask(&[
            "scene",
            "export",
            "--platform",
            platform,
            scene.as_str(),
            out.to_str().unwrap(),
        ]);
        assert!(o.status.success(), "{}", text(&o.stderr));
        std::fs::read_to_string(&out).unwrap()
    };
    let n64 = export("n64");
    assert!(n64.contains(&hex("models/crate")) && !n64.contains(&hex("models/statue")));
    let pak = export("n64_expanded");
    assert!(pak.contains(&hex("models/statue")) && !pak.contains(&hex("models/crate")));
    assert!(pak.contains("scene export --platform n64_expanded"));
    // No `n3ds_new` variant: the New 3DS takes the 3DS's (disabled).
    let new = export("n3ds_new");
    assert!(!new.contains("\"rock\""), "{new}");
}

/// The exported code is exactly what `examples/showcase` commits (the
/// `scene_codegen` guard checks the library side; this is the command).
#[test]
fn scene_export_writes_the_committed_showcase_code() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("showcase_gen.rs");
    let o = xtask(&[
        "scene",
        "export",
        "scenes/showcase.scene.ron",
        out.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(text(&o.stdout).starts_with("wrote "));
    assert!(
        text(&o.stderr).is_empty(),
        "no warnings: {}",
        text(&o.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        std::fs::read_to_string(root().join("examples/showcase/src/showcase_gen.rs")).unwrap()
    );
}

#[test]
fn scene_export_warns_on_dangling_references_and_fails_on_io_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let broken = write(tmp.path(), "broken.scene.ron", BROKEN);
    let out = tmp.path().join("broken_gen.rs");
    let o = xtask(&["scene", "export", &broken, out.to_str().unwrap()]);
    assert!(o.status.success(), "warnings do not block the export");
    assert!(text(&o.stderr).contains("warning: "), "{}", text(&o.stderr));
    let code = std::fs::read_to_string(&out).unwrap();
    assert!(code.contains("SceneNode"), "{code}");
    assert!(
        code.contains("\"crate\""),
        "the resolvable entity is exported"
    );

    let o = xtask(&[
        "scene",
        "export",
        "/no/such.scene.ron",
        out.to_str().unwrap(),
    ]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).starts_with("xtask: "),
        "{}",
        text(&o.stderr)
    );

    let nowhere = tmp.path().join("no-dir/out.rs");
    let o = xtask(&["scene", "export", &broken, nowhere.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("cannot write"),
        "{}",
        text(&o.stderr)
    );
}

/// A project with a manifest that declares one sound, a prefab whose part
/// carries props, and the given scenes (issue #174's checks).
fn props_project(dir: &Path, scenes: &[(&str, &str)]) {
    project(dir);
    std::fs::write(
        dir.join("assets/manifest.toml"),
        "version = 1\n\n[sounds.pop]\nfile = \"sounds/pop.wav\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("prefabs/spawner.prefab.ron"),
        r#"(version: 7, root: (name: "spawner", children: [(name: "nozzle", props: Some((
            kind: "spawner",
            fields: [(key: "what", value: Asset("models/no-such-coin"))],
        )))]))"#,
    )
    .unwrap();
    std::fs::remove_file(dir.join("scenes/yard.scene.ron")).unwrap();
    for (name, body) in scenes {
        std::fs::write(dir.join("scenes").join(name), body).unwrap();
    }
}

/// An `Asset` prop that names no asset the manifest declares fails `scene
/// check`, on an entity, on a prefab part and on an instance's override,
/// each message naming the entity and the key.
#[test]
fn scene_check_refuses_an_asset_prop_the_manifest_does_not_declare() {
    let tmp = tempfile::tempdir().unwrap();
    props_project(
        tmp.path(),
        &[(
            "a.scene.ron",
            r#"(version: 9, name: "a", entities: [
                (name: "ok", props: Some((kind: "sfx", fields: [(key: "play", value: Asset("sounds/pop"))]))),
                (name: "typo", props: Some((kind: "sfx", fields: [(key: "play", value: Asset("sounds/popp"))]))),
                (name: "s-1", prefab: Some((path: "prefabs/spawner"))),
                (name: "s-2", prefab: Some((path: "prefabs/spawner", overrides: [
                    (target: "nozzle", props: [(key: "what", value: Asset("prefabs/coin"))]),
                ]))),
            ])"#,
        )],
    );
    let p = tmp.path().to_str().unwrap();
    let o = xtask(&["scene", "check", "--project", p]);
    let err = text(&o.stderr);
    assert!(!o.status.success(), "{err}");
    for want in [
        "typo: props `play` names the asset `sounds/popp`",
        "s-1/spawner/nozzle: props `what` names the asset `models/no-such-coin`",
        "s-2/spawner/nozzle: props `what` names the asset `prefabs/coin`",
    ] {
        assert!(err.contains(want), "{want}: {err}");
    }
    assert!(
        !err.contains("`sounds/pop`,"),
        "a declared asset passes: {err}"
    );
}

/// A kind's key has one type in the whole project: two scenes that type it
/// differently fail `scene check`, the message naming both.
#[test]
fn scene_check_refuses_a_kind_typed_differently_in_two_scenes() {
    let tmp = tempfile::tempdir().unwrap();
    props_project(
        tmp.path(),
        &[
            (
                "a.scene.ron",
                r#"(version: 9, name: "a", entities: [(name: "pad", props: Some((kind: "warp", fields: [(key: "lift", value: F32(0.5))])))])"#,
            ),
            (
                "b.scene.ron",
                r#"(version: 9, name: "b", entities: [(name: "pad2", props: Some((kind: "warp", fields: [(key: "lift", value: I32(1))])))])"#,
            ),
        ],
    );
    let p = tmp.path().to_str().unwrap();
    let o = xtask(&["scene", "check", "--project", p]);
    let err = text(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains("b.scene.ron: pad2: props `lift` is i32, but `pad` in ")
            && err.contains("a.scene.ron has it as f32 in kind `warp`"),
        "{err}"
    );
}

/// `scene export --platform n64` of a scene whose reference names an entity
/// the N64 leaves out fails, with the message `scene check` prints, and
/// writes nothing (the bake fails the same way).
#[test]
fn scene_export_fails_on_a_reference_its_platform_leaves_out() {
    let tmp = tempfile::tempdir().unwrap();
    props_project(
        tmp.path(),
        &[(
            "a.scene.ron",
            r#"(version: 9, name: "a", entities: [
                (name: "pad", props: Some((kind: "warp", fields: [(key: "to", value: Entity("exit"))]))),
                (name: "exit", platforms: (n64: Some((disabled: true)))),
            ])"#,
        )],
    );
    let p = tmp.path().to_str().unwrap();
    let check = xtask(&["scene", "check", "--project", p]);
    assert!(!check.status.success());
    let line = text(&check.stderr)
        .lines()
        .find(|l| l.contains("[n64] pad: props `to` refers to `exit`"))
        .unwrap_or_else(|| panic!("{}", text(&check.stderr)))
        .to_string();
    // The path before the message is spelled by each command (`check` walks the folder,
    // `export` joins its argument), so on Windows the separators differ: compare from `[n64]`.
    let line = line[line.find("[n64]").unwrap()..].to_string();
    let out = tmp.path().join("a_n64.rs");
    let o = xtask(&[
        "scene",
        "export",
        "--platform",
        "n64",
        "scenes/a.scene.ron",
        "a_n64.rs",
        "--project",
        p,
    ]);
    assert!(!o.status.success(), "{}", text(&o.stderr));
    assert!(
        text(&o.stderr).contains(&line),
        "{}\nwant {line}",
        text(&o.stderr)
    );
    assert!(!out.exists(), "nothing written");
    // The PC keeps the exit: its export is written.
    let o = xtask(&[
        "scene",
        "export",
        "scenes/a.scene.ron",
        "a_pc.rs",
        "--project",
        p,
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
}

/// `assets/props.schema.ron` (issue #175): every `props` of the project is
/// held to it, in hidden entities and in a prefab nobody placed too, each
/// message with the entity's path; without the file nothing is.
#[test]
fn scene_check_holds_every_props_to_the_schema() {
    let tmp = tempfile::tempdir().unwrap();
    props_project(
        tmp.path(),
        &[(
            "a.scene.ron",
            r#"(version: 11, name: "a", entities: [
                (name: "yard", children: [
                    (name: "far", props: Some((kind: "patrol", fields: [(key: "sight", value: F32(12.0))]))),
                    (name: "good", props: Some((kind: "patrol", fields: [(key: "sight", value: F32(8.0))]))),
                    (name: "key", props: Some((kind: "patrol", fields: [(key: "sigth", value: F32(1.0))]))),
                    (name: "type", props: Some((kind: "patrol", fields: [(key: "sight", value: I32(1))]))),
                ]),
                (name: "kind", props: Some((kind: "patroll"))),
                (name: "off", visible: false, children: [
                    (name: "low", props: Some((kind: "patrol", fields: [(key: "sight", value: F32(0.25))]))),
                ]),
            ])"#,
        )],
    );
    std::fs::write(
        tmp.path().join("prefabs/spawner.prefab.ron"),
        r#"(version: 9, root: (name: "spawner", children: [(name: "nozzle", props: Some((
            kind: "patrol", fields: [(key: "sight", value: F32(9.0))])))]))"#,
    )
    .unwrap();
    let p = tmp.path().to_str().unwrap();
    let check = || {
        let o = xtask(&["scene", "check", "--project", p]);
        (o.status.success(), text(&o.stderr))
    };
    let schema = tmp.path().join("assets/props.schema.ron");
    std::fs::write(
        &schema,
        r#"(version: 1, kinds: [(kind: "patrol", fields: [
            (key: "sight", default: F32(4.0), min: 0.5, max: 8.0, unit: "m")])])"#,
    )
    .unwrap();
    let (ok, err) = check();
    assert!(!ok, "{err}");
    let range = "out of the schema's range (0.5 to 8 m)";
    for want in [
        format!("yard/far: props `sight` is 12 m, {range}"),
        "yard/key: props `sigth` is not a field of kind `patrol`".into(),
        "yard/type: props `sight` is i32, but the schema has it as f32".into(),
        "kind: props kind `patroll` is not in assets/props.schema.ron".into(),
        format!("off/low: props `sight` is 0.25 m, {range}"),
        format!("spawner/nozzle: props `sight` is 9 m, {range}"),
    ] {
        assert!(err.contains(&want), "{want}: {err}");
    }
    assert!(!err.contains("yard/good"), "{err}");
    // A schema that doesn't parse is a problem of its own, and an export has
    // nothing to hold the props to.
    std::fs::write(&schema, "(version: 1, kinds: [(").unwrap();
    let (ok, err) = check();
    assert!(!ok && err.contains("props.schema.ron"), "{err}");
    std::fs::write(
        tmp.path().join("scenes/fine.scene.ron"),
        r#"(version: 11, name: "fine", entities: [(name: "a")])"#,
    )
    .unwrap();
    let export = || {
        let o = xtask(&[
            "scene",
            "export",
            "--project",
            p,
            "scenes/fine.scene.ron",
            "fine.rs",
        ]);
        (o.status.success(), text(&o.stderr))
    };
    let (ok, err) = export();
    assert!(!ok && err.contains("props.schema.ron"), "{err}");
    assert!(!tmp.path().join("fine.rs").exists());
    std::fs::remove_file(&schema).unwrap();
    let (_, err) = check();
    assert!(
        !err.contains("schema") && !err.contains("yard/far: "),
        "{err}"
    );
}

/// `assets/tags.ron` (issue #335): a misspelt tag fails the check, with the
/// name it is closest to, only when the project lists its tags.
#[test]
fn scene_check_holds_the_tags_to_the_projects_list() {
    let tmp = tempfile::tempdir().unwrap();
    props_project(
        tmp.path(),
        &[(
            "a.scene.ron",
            r#"(version: 11, name: "a", entities: [
                (name: "gate", tags: ["door"], children: [(name: "spikes", tags: ["hazrad"])]),
            ])"#,
        )],
    );
    let p = tmp.path().to_str().unwrap();
    let check = || {
        let o = xtask(&["scene", "check", "--project", p]);
        (o.status.success(), text(&o.stderr))
    };
    let (ok, err) = check();
    assert!(ok, "no list, no rule: {err}");
    let list = tmp.path().join("assets/tags.ron");
    let write = |t: &str| std::fs::write(&list, t).unwrap();
    write(r#"(version: 1, tags: [(name: "door"), (name: "hazard", help: "Hurts")])"#);
    let (ok, err) = check();
    let want = "gate/spikes: tag `hazrad` is not in assets/tags.ron (did you mean `hazard`?)";
    assert!(!ok && err.contains(want), "{err}");
    assert!(!err.contains("`door`"), "{err}");
    write(r#"(version: 1, tags: [(name: "door"), (name: "hazrad")])"#);
    let (ok, err) = check();
    assert!(ok, "{err}");
}

/// What an instance gives a part is held to the schema, hidden or not, once;
/// a target that names two parts is a warning and nothing more (issue #175).
#[test]
fn scene_check_reads_what_instances_change() {
    let tmp = tempfile::tempdir().unwrap();
    let scene = |sight: &str| {
        format!(
            r#"(version: 11, name: "a", entities: [
                (name: "on", prefab: Some((path: "prefabs/post", overrides: [
                    (target: "eye", props: [(key: "sight", value: F32({sight}))])]))),
                (name: "off", visible: false, children: [
                    (name: "in", prefab: Some((path: "prefabs/post", overrides: [
                        (target: "eye", props: [(key: "sight", value: F32({sight}))])])))]),
                (name: "twins", prefab: Some((path: "prefabs/post", overrides: [
                    (target: "leg", visible: Some(false))]))),
            ])"#
        )
    };
    props_project(tmp.path(), &[("a.scene.ron", &scene("12.0"))]);
    std::fs::remove_file(tmp.path().join("prefabs/spawner.prefab.ron")).unwrap();
    std::fs::write(
        tmp.path().join("prefabs/post.prefab.ron"),
        r#"(version: 9, root: (name: "post", children: [
            (name: "eye", props: Some((kind: "patrol", fields: [(key: "sight", value: F32(4.0))]))),
            (name: "leg"), (name: "leg"),
        ]))"#,
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("assets/props.schema.ron"),
        r#"(version: 1, kinds: [(kind: "patrol", fields: [
            (key: "sight", default: F32(4.0), max: 8.0)])])"#,
    )
    .unwrap();
    let p = tmp.path().to_str().unwrap();
    let check = || {
        let o = xtask(&["scene", "check", "--project", p]);
        (o.status.success(), text(&o.stderr))
    };
    let (ok, err) = check();
    assert!(!ok, "{err}");
    for at in ["on/post/eye", "off/in/post/eye"] {
        let want = format!("{at}: props `sight` is 12, out of");
        assert_eq!(err.matches(&want).count(), 1, "{want}: {err}");
    }
    std::fs::write(tmp.path().join("scenes/a.scene.ron"), scene("6.0")).unwrap();
    let (ok, err) = check();
    assert!(ok, "{err}");
    let said = "twins: the override of `leg` changes the first of 2 parts named `leg`";
    assert!(err.contains("warning: ") && err.contains(said), "{err}");
}

/// Every check of `props` holds for each block of an entity with several, and
/// says which (issue #325): the manifest, the kinds of two scenes, the
/// schema, an instance's change, hidden entities too.
#[test]
fn scene_check_names_the_block() {
    let tmp = tempfile::tempdir().unwrap();
    let blocks = |v: &str| {
        format!(
            r#"blocks: [(kind: "sfx", fields: [(key: "play", value: Asset("sounds/pop"))]),
                (kind: "warp", fields: [(key: "lift", value: F32(0.5))]),
                (kind: "warp", enabled: false, fields: [{v}])]"#
        )
    };
    let bad = r#"(key: "lift", value: I32(1)), (key: "cue", value: Asset("sounds/popp"))"#;
    let a = format!(
        r#"(version: 13, name: "a", entities: [(name: "pad", {})])"#,
        blocks("")
    );
    let b = format!(
        r#"(version: 13, name: "b", entities: [(name: "pad2", {}),
            (name: "s-1", prefab: Some((path: "prefabs/spawner", overrides: [
                (target: "nozzle", blocks: [(kind: "coin", nth: 1, enabled: false)])])))])"#,
        blocks(bad)
    );
    props_project(tmp.path(), &[("a.scene.ron", &a), ("b.scene.ron", &b)]);
    let p = tmp.path().to_str().unwrap();
    let check = || {
        let o = xtask(&["scene", "check", "--project", p]);
        (o.status.success(), text(&o.stderr))
    };
    let (ok, err) = check();
    assert!(!ok, "{err}");
    for want in [
        "b.scene.ron: pad2 [warp #2]: props `lift` is i32, but `pad [warp]` in ",
        "pad2 [warp #2]: props `cue` names the asset `sounds/popp`",
        "s-1: override of `nozzle` changes its block `coin #2`, which the prefab does not have",
    ] {
        assert!(err.contains(want), "{want}: {err}");
    }
    // With a schema, in what is hidden too.
    std::fs::write(
        tmp.path().join("assets/props.schema.ron"),
        r#"(version: 1, kinds: [(kind: "sfx", fields: [(key: "play", default: Asset(""))]),
            (kind: "warp", fields: [(key: "lift", default: F32(0.5), max: 1.0)]),
            (kind: "spawner", fields: [(key: "what", default: Asset(""))])])"#,
    )
    .unwrap();
    let far = r#"(key: "lift", value: F32(2.0))"#;
    let b = format!(
        r#"(version: 13, name: "b", entities: [(name: "off", visible: false, {})])"#,
        blocks(far)
    );
    std::fs::write(tmp.path().join("scenes/b.scene.ron"), b).unwrap();
    let (ok, err) = check();
    let want = "off [warp #2]: props `lift` is 2, out of the schema's range";
    assert!(!ok && err.matches(want).count() == 1, "{err}");
    // An instance's change of a block that is gone, hidden or not: said once.
    // And one that names no block, where there are several, is a warning.
    let post = r#"(version: 11, root: (name: "post", blocks: [
        (kind: "warp", fields: [(key: "lift", value: F32(0.5))]), (kind: "warp")]))"#;
    std::fs::write(tmp.path().join("prefabs/post.prefab.ron"), post).unwrap();
    let instance = |name: &str, visible: bool, change: &str| {
        format!(
            r#"(name: "{name}", visible: {visible}, prefab: Some((path: "prefabs/post", overrides: [
                (target: "", {change})])))"#
        )
    };
    let gone = r#"blocks: [(kind: "warp", nth: 2, enabled: false)]"#;
    let first = r#"props: [(key: "lift", value: F32(0.7))]"#;
    let write = |entities: &[String]| {
        let b = format!(
            r#"(version: 13, name: "b", entities: [{}])"#,
            entities.join(", ")
        );
        std::fs::write(tmp.path().join("scenes/b.scene.ron"), b).unwrap();
    };
    write(&[
        instance("seen", true, gone),
        instance("unseen", false, gone),
        instance("far", false, first),
    ]);
    let (ok, err) = check();
    assert!(!ok, "{err}");
    for name in ["seen", "unseen"] {
        let want = format!("b.scene.ron: {name}: override of `` changes its block `warp #3`");
        assert_eq!(err.matches(&want).count(), 1, "{want}: {err}");
    }
    let want = "far: the `props` of the override of `` change the first of its 2 blocks";
    let said = |err: &str| {
        let line = err.lines().find(|l| l.contains(want));
        line.is_some_and(|l| l.starts_with("warning: "))
    };
    assert!(said(&err), "{err}");
    write(&[instance("far", false, first)]);
    let (ok, err) = check();
    assert!(ok && said(&err), "a warning refuses nothing: {err}");
}

/// Issue #326: what is wrong with a choice, a flag, a field of a structure, a
/// reference to a block or a curve is said with the entity and the path of
/// the key, and so is an asset or a reference inside a structure.
#[test]
fn scene_check_names_the_field_in_a_structure() {
    let tmp = tempfile::tempdir().unwrap();
    let scene = |fields: &str| {
        format!(
            r#"(version: 14, name: "a", entities: [
                (name: "yard", children: [(name: "guard", props: Some((kind: "guard", fields: [{fields}])))]),
                (name: "gate", visible: false, props: Some((kind: "door"))),
                (name: "s-1", prefab: Some((path: "prefabs/spawner"))),
            ])"#
        )
    };
    props_project(tmp.path(), &[]);
    let write = |to: &str, text: &str| std::fs::write(tmp.path().join(to), text).unwrap();
    let schema = |opens: &str| {
        format!(
            r#"(version: 1, kinds: [
                (kind: "door"),
                (kind: "guard", fields: [
                    (key: "mode", default: Enum("walk"), options: ["idle", "walk"]),
                    (key: "hurt_by", default: Flags([]), options: ["fire"]),
                    (key: "stops", default: Structs([]), fields: [
                        (key: "wait", default: F32(1.0), min: 0.0),
                        (key: "cue", default: Asset("")),
                        (key: "to", default: Entity("")),
                        (key: "opens", default: Block((entity: "")), block: "{opens}"),
                    ]),
                    (key: "fade", default: Curve((keys: [(time: 0.0, value: 1.0)]))),
                ]),
            ])"#
        )
    };
    write("assets/props.schema.ron", &schema("door"));
    let prefab = |to: &str| {
        format!(
            r#"(version: 12, root: (name: "spawner", props: Some((kind: "guard", fields: [
                (key: "stops", value: Structs([[], [(key: "to", value: Entity("{to}"))]]))]))))"#
        )
    };
    write("prefabs/spawner.prefab.ron", &prefab("."));
    let p = tmp.path().to_str().unwrap();
    let check = || {
        let o = xtask(&["scene", "check", "--project", p]);
        (o.status.success(), text(&o.stderr))
    };
    let good = r#"(key: "mode", value: Enum("idle")), (key: "hurt_by", value: Flags(["fire"])),
        (key: "stops", value: Structs([[(key: "cue", value: Asset("sounds/pop"))]]))"#;
    write("scenes/a.scene.ron", &scene(good));
    let (ok, err) = check();
    assert!(ok, "{err}");
    for (field, want) in [
        (
            r#"(key: "mode", value: Enum("fly"))"#,
            "`mode` is `fly`, which is not one of the schema's options (idle, walk)",
        ),
        (
            r#"(key: "hurt_by", value: Flags(["mud"]))"#,
            "`hurt_by` is `mud`, which is not one",
        ),
        (
            r#"(key: "stops", value: Structs([[], [(key: "wait", value: F32(-1.0))]]))"#,
            "`stops[1].wait` is -1, out of the schema's range",
        ),
        (
            r#"(key: "stops", value: Structs([[(key: "cue", value: Asset("sounds/popp"))]]))"#,
            "`stops[0].cue` names the asset `sounds/popp`",
        ),
        (
            r#"(key: "stops", value: Structs([[(key: "opens", value: Block((entity: "gate")))]]))"#,
            "`stops[0].opens` refers to `gate`, which is not in the scene",
        ),
        (
            r#"(key: "fade", value: Curve((keys: [])))"#,
            "`fade`: a curve needs at least one key",
        ),
    ] {
        write("scenes/a.scene.ron", &scene(field));
        let (ok, err) = check();
        let want = format!("a.scene.ron: yard/guard: props {want}");
        assert!(!ok && err.contains(&want), "{want}: {err}");
    }
    write("scenes/a.scene.ron", &scene(good));
    write("prefabs/spawner.prefab.ron", &prefab("yard/guard"));
    let (ok, err) = check();
    let want =
        "part `spawner`: props `stops[1].to` refers to `yard/guard`, a path from the scene root";
    assert!(!ok && err.contains(want), "{err}");
    write("prefabs/spawner.prefab.ron", &prefab("."));
    write("assets/props.schema.ron", &schema("gate"));
    let (ok, err) = check();
    assert!(
        !ok && err.contains("`gate` is not a kind of this schema"),
        "{err}"
    );
}

/// Two rotations in one transform are a warning, a `quat` that is none is an
/// error, hidden entities included (issue #327).
#[test]
fn scene_check_reads_the_exact_rotations() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let check = |quat: &str| {
        let body = format!(
            r#"(version: 12, name: "r", entities: [(name: "off", visible: false, children: [
                (name: "door", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 90.0, 0.0),
                    quat: {quat}, scale: (1.0, 1.0, 1.0)))])])"#
        );
        let file = write(dir.path(), "r.scene.ron", &body);
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["scene", "check", &file])
            .current_dir(root())
            .env("TRINO_PROJECT", dir.path())
            .output()
            .expect("spawn xtask");
        (o.status.success(), text(&o.stderr))
    };
    let (ok, said) = check("(0.0, 0.70710677, 0.0, 0.7071068)");
    assert!(ok && !said.contains("quat"), "{said}");
    let (ok, said) = check("(0.0, 0.0, 0.0, 1.0)");
    assert!(ok, "{said}");
    let want = "off/door: `rot` and `quat` are 90.00 degrees apart";
    assert!(said.contains("warning: ") && said.contains(want), "{said}");
    let (ok, said) = check("(0.0, 0.0, 0.0, 0.0)");
    let want = "off/door: its `quat` is not a rotation";
    assert!(
        !ok && said.contains("error: ") && said.contains(want),
        "{said}"
    );

    // What an instance gives a part, shown or hidden (once each), a hidden
    // part, and the root of a prefab nobody placed.
    const NONE: &str = "pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
                        quat: (0.0, 0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)";
    std::fs::create_dir_all(dir.path().join("prefabs")).unwrap();
    let prefab = |name: &str, body: &str| {
        let file = dir.path().join(format!("prefabs/{name}.prefab.ron"));
        std::fs::write(file, format!("(version: 10, root: ({body}))")).unwrap();
    };
    prefab("lamp", r#"name: "lamp", children: [(name: "bulb")]"#);
    let body = |shown: bool| {
        format!(
            r#"(version: 12, name: "r", entities: [(name: "l", visible: {shown}, prefab: Some((
                path: "prefabs/lamp", overrides: [(target: "bulb",
                    transform: (quat: (0.0, 0.0, 0.0, 0.0)))])))])"#
        )
    };
    let check = || {
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["scene", "check"])
            .current_dir(root())
            .env("TRINO_PROJECT", dir.path())
            .output()
            .expect("spawn xtask");
        (o.status.success(), text(&o.stderr))
    };
    for shown in [true, false] {
        write(&dir.path().join("scenes"), "r.scene.ron", &body(shown));
        let (ok, said) = check();
        let hits = said.matches("l/lamp/bulb: its `quat` is not a rotation");
        assert_eq!((ok, hits.count()), (false, 1), "shown {shown}: {said}");
    }
    std::fs::remove_file(dir.path().join("scenes/r.scene.ron")).unwrap();
    prefab(
        "post",
        &format!(r#"name: "post", children: [(name: "cap", visible: false, transform: ({NONE}))]"#),
    );
    prefab("root", &format!(r#"name: "alone", transform: ({NONE})"#));
    let (ok, said) = check();
    for want in ["post/cap: its `quat`", "alone: its `quat`"] {
        assert!(!ok && said.contains(want), "{want}: {said}");
    }
}

/// Issue #381: `--json` is one JSON document on stdout, with each problem's
/// file, entity and name.
#[test]
fn scene_check_says_it_in_json() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(
        dir.join("trino.toml"),
        "[project]\nname = \"p\"\ntitle = \"P\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    write(
        &dir.join("scenes"),
        "yard.scene.ron",
        r#"(version: 2, name: "yard", environment: (camera: (eye: (0.0, 0.0, 0.0),
            target: (0.0, 0.0, 5.0), fov: 60.0)),
            entities: [(name: "wall", collider: Some((shape: Box(size: (2.0, 2.0, 2.0)))))])"#,
    );
    let o = xtask(&[
        "scene",
        "check",
        "--json",
        "--project",
        dir.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out: serde_json::Value =
        serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}:\n{}", text(&o.stdout)));
    assert_eq!(out["scenes"][0]["path"], "scenes/yard.scene.ron");
    assert_eq!(out["errors"], serde_json::json!([]));
    let warning = &out["warnings"][0];
    assert_eq!(warning["file"], "scenes/yard.scene.ron", "{out:#}");
    assert_eq!(warning["entity"], serde_json::json!([0]));
    assert_eq!(warning["name"], "wall");
}

/// A console with a master of its own draws its levels from where *they* are
/// a pixel off, and its budget says so (issue #376).
#[test]
fn scene_budget_draws_the_levels_of_each_platforms_master() {
    use trino_asset_pipeline::{Platform, platform_model_facts};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    project(p);
    let assets = p.join("assets");
    for (of, segments) in [("shared", 32), ("n64", 12)] {
        let models = assets.join(of).join("models");
        std::fs::create_dir_all(&models).unwrap();
        let ball = format!("(shape: Sphere(radius: 1.0), segments: {segments})");
        write(&models, "ball.prim.ron", &ball);
    }
    write(
        &assets,
        "manifest.toml",
        "version = 1\n[models.ball]\nfile = \"models/ball.prim.ron\"\nlods = { error = [0.2] }\n",
    );
    let start = |platform| {
        let facts = platform_model_facts(&assets, platform);
        let error = facts.lods["models/ball"][0].error;
        trino_scene::auto_start(error, &facts.bounds["models/ball"], 240.0)
    };
    // Between where the N64's own level starts and where the PC's would.
    let (own, pc) = (start(Platform::N64), start(Platform::Pc));
    assert!((own - pc).abs() > 0.2, "{own} and {pc}");
    let far = (own + pc) * 0.5;
    let scene = format!(
        "(version: 18, name: \"yard\", environment: (camera: (eye: (0.0, 0.0, -{far:.3}), \
         target: (0.0, 0.0, 0.0), fov: 60.0)), entities: [\
         (name: \"ball\", model: Some((path: \"models/ball\", lod: Auto)))])"
    );
    write(&p.join("scenes"), "yard.scene.ron", &scene);
    let o = xtask(&[
        "--project",
        p.to_str().unwrap(),
        "scene",
        "budget",
        "scenes/yard.scene.ron",
        "--platform",
        "n64",
        "--json",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    // (Full, a lighter level, an impostor, culled.)
    let want = match own < pc {
        true => [0, 1, 0, 0],
        false => [1, 0, 0, 0],
    };
    assert_eq!(v[0]["lod"], serde_json::json!(want), "{v}");
}

#[test]
fn scene_export_names_the_blobs_of_its_plants() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for folder in ["assets/shared", "assets/foliage", "scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let toml = "[project]\nname = \"yard\"\ntitle = \"Yard\"\nplatforms = [\"pc\"]\n";
    write(dir, "trino.toml", toml);
    write(
        dir,
        "assets/manifest.toml",
        "version = 1\n\n[models.ground]\nfile = \"ground.prim.ron\"\n\n\
         [models.tuft]\nfile = \"tuft.prim.ron\"\n\n\
         [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\nblob = false\n",
    );
    write(
        dir,
        "assets/shared/ground.prim.ron",
        "(shape: Plane(size: (8.0, 8.0)), color: (90, 90, 90, 255))",
    );
    write(
        dir,
        "assets/shared/tuft.prim.ron",
        "(shape: Box(size: (0.2, 0.4, 0.2)), color: (60, 140, 40, 255))",
    );
    write(
        dir,
        "assets/foliage/lawn.foliage.ron",
        "(species: [(model: \"models/tuft\", per_m2: 2.0)])",
    );
    write(
        dir,
        "scenes/yard.scene.ron",
        r#"(version: 18, name: "yard", entities: [
            (name: "ground", model: Some((path: "models/ground"))),
            (name: "lawn", foliage: Some((rules: "foliage/lawn", area: Box((6.0, 2.0, 6.0))))),
        ])"#,
    );
    let project = dir.to_str().unwrap();
    let o = xtask(&[
        "--project",
        project,
        "scene",
        "export",
        "scenes/yard.scene.ron",
        "yard_gen.rs",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let code = std::fs::read_to_string(dir.join("yard_gen.rs")).unwrap();
    assert!(
        code.contains("pub static PLANTS: trino_core::foliage::PlantList")
            && code.contains("trino_core::BlobId::from_path(\"scenes/yard/gen/foliage-")
            && code.contains("cell: 255,"),
        "{code}"
    );
    // A lawn that grows nothing keeps its list, empty: the game still builds.
    write(
        dir,
        "scenes/yard.scene.ron",
        r#"(version: 18, name: "yard", entities: [
            (name: "ground", model: Some((path: "models/ground"))),
            (name: "lawn", foliage: Some((rules: "foliage/lawn", area: Box((6.0, 2.0, 6.0)), density: 0.0))),
        ])"#,
    );
    let o = xtask(&[
        "--project",
        project,
        "scene",
        "export",
        "scenes/yard.scene.ron",
        "empty_gen.rs",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let code = std::fs::read_to_string(dir.join("empty_gen.rs")).unwrap();
    assert!(
        code.contains("pub static PLANTS: trino_core::foliage::PlantList")
            && !code.contains("BlobId::from_path(\"scenes/yard/gen/foliage-"),
        "{code}"
    );
    // Without plants there is no list, and the module is as it was.
    let bare = r#"(version: 18, name: "yard", entities: [
        (name: "ground", model: Some((path: "models/ground"))),
    ])"#;
    write(dir, "scenes/yard.scene.ron", bare);
    let o = xtask(&[
        "--project",
        project,
        "scene",
        "export",
        "scenes/yard.scene.ron",
        "bare_gen.rs",
    ]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let code = std::fs::read_to_string(dir.join("bare_gen.rs")).unwrap();
    assert!(!code.contains("PLANTS"), "{code}");
}

/// `scene budget --camera` (issue #364): the frame from a camera entity or
/// from an eye and a target, and not past a camera's `far`.
#[test]
fn scene_budget_looks_from_the_camera_it_is_given() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    project(p);
    std::fs::create_dir_all(p.join("assets/shared")).unwrap();
    write(
        &p.join("assets"),
        "manifest.toml",
        "version = 1\n\n[models.box]\nfile = \"box.prim.ron\"\n",
    );
    write(
        &p.join("assets/shared"),
        "box.prim.ron",
        "(shape: Box(size: (1.0, 1.0, 1.0)), color: (200, 120, 60, 255))",
    );
    write(
        &p.join("scenes"),
        "street.scene.ron",
        "(version: 18, name: \"street\", environment: (camera: (eye: (0.0, 0.0, -6.0), \
         target: (0.0, 0.0, 0.0), fov: 60.0)), entities: [\
         (name: \"house\", model: Some((path: \"models/box\"))), \
         (name: \"door\", transform: (pos: (0.0, 0.0, -4.0), rot: (0.0, 0.0, 0.0), \
         scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0))), \
         (name: \"back\", transform: (pos: (0.0, 0.0, -4.0), rot: (0.0, 180.0, 0.0), \
         scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0))), \
         (name: \"near-sighted\", transform: (pos: (0.0, 0.0, -6.0), rot: (0.0, 0.0, 0.0), \
         scale: (1.0, 1.0, 1.0)), camera: Some((fov: 60.0, far: Some(2.0))))])",
    );
    let budget = |more: &[&str]| {
        let mut args = vec![
            "--project",
            p.to_str().unwrap(),
            "scene",
            "budget",
            "scenes/street.scene.ron",
            "--platform",
            "pc",
        ];
        args.extend_from_slice(more);
        xtask(&args)
    };
    let row = |more: &[&str]| -> serde_json::Value {
        let o = budget(more);
        assert!(o.status.success(), "{}", text(&o.stderr));
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        v[0].clone()
    };
    // A box in view is its 12 triangles, or the few that face the camera.
    let seen = |v: &serde_json::Value| v["tris"].as_u64().unwrap() > 0;
    let scene = row(&["--json"]);
    assert!(seen(&scene), "{scene}");
    assert!(scene.get("camera").is_none(), "{scene}");
    // From a camera entity, and what it does not see.
    let door = row(&["--json", "--camera", "door"]);
    assert_eq!(door["camera"], "door");
    assert!(seen(&door), "{door}");
    let back = row(&["--json", "--camera", "back"]);
    assert!(!seen(&back), "{back}");
    // Past the camera's `far` the model is not drawn at all.
    let short = row(&["--json", "--camera", "near-sighted"]);
    assert_eq!(short["draws"], 0, "{short}");
    // An eye and a target.
    assert!(seen(&row(&["--json", "--camera", "0,0,-6:0,0,0"])));
    assert!(!seen(&row(&["--json", "--camera", "0,0,-6:0,0,-12"])));
    let said = budget(&["--camera", "door"]);
    assert!(text(&said.stdout).contains("from the camera door"));
    // A name that is no camera lists the ones there are.
    let o = budget(&["--camera", "lookout"]);
    assert!(!o.status.success());
    let err = text(&o.stderr);
    assert!(
        err.contains("--camera lookout") && err.contains("door, back, near-sighted"),
        "{err}"
    );
}
