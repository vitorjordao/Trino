//! A level in several files (issue #337, ADR 0105) through the real binary:
//! every command that goes through the scenes of a project sees it once and
//! whole, and what the manifest names bakes to what one file would give.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn xtask(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .args(["--project", project.to_str().unwrap()])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", text(&o.stdout), text(&o.stderr)))
}

fn write(root: &Path, file: &str, text: &str) -> PathBuf {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

const CRATE: &str = "(shape: Box(size: (1.0, 1.0, 1.0)), color: (160, 120, 80, 255))";
const TOML: &str = "[project]\nname = \"isles\"\ntitle = \"Isles\"\n\n[n64]\npackage = \"isles\"\n\n\
                    [3ds]\npackage = \"isles\"\nbin = \"isles\"\n";

/// The files of `list` (a JSON array of objects), by the name in `key`.
fn names(list: &serde_json::Value, key: &str) -> Vec<String> {
    let all = list.as_array().unwrap().iter();
    all.map(|s| s[key].as_str().unwrap().replace('\\', "/"))
        .collect()
}

/// Parts in `scenes/` itself, beside their level. Alone each has something
/// wrong, that the level has not: the group of its crate is the level's, its
/// grading is for when it is opened alone, its gate leads to another file.
#[test]
fn the_checks_go_through_a_level_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\ngroups = [\"isle\"]\n\n\
         [groups.isle]\n",
    );
    let level = |parts: &str| {
        let text = format!(
            r#"(version: 17, name: "isle", requires: ["boot", "isle"], parts: [{parts}],
                entities: [(name: "lever")])"#
        );
        write(root, "scenes/isle.scene.ron", &text);
    };
    level(r#""east", "west""#);
    for name in ["east", "west"] {
        let text = format!(
            r#"(version: 13, name: "{name}",
                environment: (post: Some((grading: Some("luts/none")))),
                entities: [
                    (name: "{name}", model: Some((path: "models/crate")),
                     collider: Some((shape: Box(size: (1.0, 1.0, 1.0)))),
                     props: Some((kind: "gate", fields: [(key: "to", value: Entity("lever"))]))),
                ])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    }
    let isle = ["scenes/isle.scene.ron"];

    let o = xtask(root, &["assets", "check", "--json"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    assert_eq!(names(&json(&o)["scenes"], "file"), isle);

    let o = xtask(root, &["physics", "check", "--json"]);
    let r = json(&o);
    assert_eq!(names(&r["scenes"], "scene"), isle);
    assert_eq!(r["scenes"][0]["solids"], 2, "the parts' are the level's");

    let o = xtask(root, &["post", "check", "--json"]);
    let r = json(&o);
    assert!(o.status.success(), "{r}");
    assert_eq!(r["findings"], serde_json::json!([]));

    let o = xtask(root, &["scene", "check"]);
    let out = text(&o.stdout);
    assert!(o.status.success(), "{out}{}", text(&o.stderr));
    assert!(out.contains("isle.scene.ron (3 draw items)"), "{out}");
    assert_eq!(out.matches("draw items").count(), 1, "{out}");
    assert!(out.contains(", 3 scene file(s)"), "{out}");
    // One of the three asked for: the same three.
    let o = xtask(root, &["scene", "check", "scenes/west.scene.ron"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), out);

    // Not in the level any more, a part is a scene of its own to all of them.
    level(r#""east""#);
    let findings = || json(&xtask(root, &["post", "check", "--json"]))["findings"].clone();
    assert_eq!(findings().as_array().unwrap().len(), 1, "{}", findings());
    // And one scene when the manifest names it, by whatever path.
    let manifest = root.join("assets/manifest.toml");
    let was = std::fs::read_to_string(&manifest).unwrap();
    let named = "\n[scenes.west]\nfile = \"scenes/../scenes/west.scene.ron\"\n";
    std::fs::write(&manifest, format!("{was}{named}")).unwrap();
    assert_eq!(findings().as_array().unwrap().len(), 1, "{}", findings());
    std::fs::write(&manifest, was).unwrap();
    let both = ["scenes/isle.scene.ron", "scenes/west.scene.ron"];
    let o = xtask(root, &["assets", "check", "--json"]);
    assert!(!o.status.success());
    assert_eq!(names(&json(&o)["scenes"], "file"), both);
    let o = xtask(root, &["physics", "check", "--json"]);
    assert_eq!(names(&json(&o)["scenes"], "scene"), both);
    let o = xtask(root, &["post", "check", "--json"]);
    assert_eq!(json(&o)["errors"], 1, "{}", text(&o.stdout));
    let o = xtask(root, &["scene", "check"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains("west.scene.ron: west: props"));
}

/// ADR 0105 §4: a level that a console loads in pieces. Its two ends are 1.2 MB
/// each, of the N64's 1.8 MB for assets: one at a time.
#[test]
fn a_level_loaded_in_pieces_is_held_to_no_single_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(
        root,
        "scenes/isle.scene.ron",
        r#"(version: 17, name: "isle", parts: ["isle/east", "isle/west"], entities: [(name: "own")])"#,
    );
    let part = |name: &str, group: &str| {
        let text = format!(
            r#"(version: 11, name: "{name}", requires: ["boot", "{group}"],
                entities: [(name: "{name}")])"#
        );
        write(root, &format!("scenes/isle/{name}.scene.ron"), &text);
    };
    for name in ["east", "west"] {
        let path = root.join(format!("assets/shared/data/{name}.bin"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; 12 << 17]).unwrap();
        part(name, name);
    }
    let declare = |scenes: &[(&str, &str)]| {
        let mut manifest = String::from("version = 1\n");
        for name in ["east", "west"] {
            manifest += &format!(
                "\n[blobs.{name}]\nfile = \"data/{name}.bin\"\ngroups = [\"{name}\"]\n\n\
                 [groups.{name}]\n"
            );
        }
        for (name, file) in scenes {
            manifest += &format!("\n[scenes.{name}]\nfile = \"scenes/{file}.scene.ron\"\n");
        }
        write(root, "assets/manifest.toml", &manifest);
    };
    let check = || {
        let o = xtask(root, &["assets", "check", "--json"]);
        let r = json(&o);
        assert_eq!(o.status.success(), r["ok"] == true, "{r}");
        let rows = r["scenes"].as_array().unwrap().iter();
        rows.map(|s| {
            let file = s["file"].as_str().unwrap();
            let file = file
                .trim_start_matches("scenes/")
                .trim_end_matches(".scene.ron");
            (file.to_string(), s["problems"].to_string())
        })
        .collect::<Vec<_>>()
    };
    let over = |p: &str| p.contains("N64 for assets") && p.contains("`east` + `west`");
    let report = || {
        let o = xtask(root, &["assets", "report", "--platform", "n64", "--json"]);
        let r = json(&o);
        let all = r["platforms"][0]["scenarios"].as_array().unwrap().clone();
        let scenes = all.into_iter().filter(|s| {
            let name = s["name"].as_str().unwrap();
            name.starts_with("scene ")
        });
        scenes
            .map(|s| (s["name"].as_str().unwrap().to_string(), s["fits"] == true))
            .collect::<Vec<_>>()
    };

    // The manifest names nothing: a level is loaded whole, and does not fit.
    declare(&[]);
    let rows = check();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].0 == "isle" && over(&rows[0].1), "{rows:?}");
    assert_eq!(report(), [("scene isle".to_string(), false)]);

    // Its parts: each is a scene, held to the budget, and the sum is never in RAM.
    declare(&[("east", "isle/east"), ("west", "isle/west")]);
    let rows = check();
    let files: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(files, ["isle", "isle/east", "isle/west"]);
    assert!(rows.iter().all(|r| r.1 == "[]"), "{rows:?}");
    let pieces = [
        ("scene east".to_string(), true),
        ("scene west".to_string(), true),
    ];
    assert_eq!(report(), pieces);
    let o = xtask(root, &["assets", "check"]);
    let out = text(&o.stdout);
    assert!(
        out.contains("isle.scene.ron (requires [\"boot\", \"east\", \"west\"], loaded in pieces)"),
        "{out}"
    );

    // One of them is enough for that: what the other takes is held to nothing,
    // and that is said. A part is the file, whatever the manifest calls it.
    let in_pieces = || -> Vec<(bool, serde_json::Value)> {
        let r = json(&xtask(root, &["assets", "check", "--json"]));
        let rows = r["scenes"].as_array().unwrap().iter();
        rows.map(|s| (s["in_pieces"] == true, s["no_budget"].clone()))
            .collect()
    };
    let none = serde_json::json!([]);
    let all = [
        (true, none.clone()),
        (false, none.clone()),
        (false, none.clone()),
    ];
    assert_eq!(in_pieces(), all);
    assert!(!out.contains("note: "), "{out}");
    let one_named = |east: &str| {
        declare(&[("east", east)]);
        let rows = check();
        assert_eq!(rows.len(), 2, "{east}: {rows:?}");
        assert!(rows.iter().all(|r| r.1 == "[]"), "{east}: {rows:?}");
        let west = serde_json::json!(["scenes/isle/west.scene.ron"]);
        assert_eq!(in_pieces(), [(true, west), (false, none.clone())], "{east}");
        let o = xtask(root, &["assets", "check"]);
        assert!(o.status.success(), "{}", text(&o.stderr));
        let note = "note: scenes/isle.scene.ron is loaded in pieces and its part \
                    scenes/isle/west.scene.ron is declared by no scene of the manifest, so no RAM \
                    budget is held to it";
        let out = text(&o.stdout);
        assert_eq!(out.matches("note: ").count(), 1, "{out}");
        assert!(out.contains(note), "{out}");
        assert_eq!(report(), [("scene east".to_string(), true)], "{east}");
    };
    one_named("isle/east");
    one_named("isle/../isle/./east");
    // The level has it by a link, and the manifest where it is.
    #[cfg(unix)]
    {
        let [link, file] = ["isle", "far"].map(|d| root.join(format!("scenes/{d}/east.scene.ron")));
        std::fs::create_dir(root.join("scenes/far")).unwrap();
        std::fs::rename(&link, &file).unwrap();
        std::os::unix::fs::symlink("../far/east.scene.ron", &link).unwrap();
        one_named("far/east");
        std::fs::rename(file, link).unwrap();
    }

    // Not when the level is declared itself: it is loaded whole, with that part.
    declare(&[("east", "isle/east"), ("isle", "isle")]);
    assert_eq!(in_pieces(), [(false, none.clone()), (false, none.clone())]);
    let out = text(&xtask(root, &["assets", "check"]).stdout);
    assert!(!out.contains("pieces"), "{out}");

    // One that needs both is over it, by itself.
    declare(&[("east", "isle/east"), ("west", "isle/west")]);
    let two = r#"(version: 11, name: "west", requires: ["boot", "east", "west"], entities: [])"#;
    write(root, "scenes/isle/west.scene.ron", two);
    let rows = check();
    assert!(
        rows[0].1 == "[]" && rows[1].1 == "[]" && over(&rows[2].1),
        "{rows:?}"
    );

    // A part the manifest does not name is checked where it is: in the level.
    declare(&[("east", "isle/east")]);
    part("west", "north");
    let rows = check();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].1.contains("`north`"), "{rows:?}");

    // One that it names has a row of its own, and says there what is its own.
    declare(&[("east", "isle/east"), ("west", "isle/west")]);
    let rows = check();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows[0].1 == "[]" && rows[1].1 == "[]" && rows[2].1.contains("`north`"),
        "{rows:?}"
    );

    // The level is named too: the game has it whole somewhere.
    part("west", "west");
    declare(&[
        ("east", "isle/east"),
        ("isle", "isle"),
        ("west", "isle/west"),
    ]);
    assert!(in_pieces().iter().all(|r| *r == (false, none.clone())));
    let rows = check();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        over(&rows[0].1) && rows[1].1 == "[]" && rows[2].1 == "[]",
        "{rows:?}"
    );
}

/// A scene that cannot be read is a problem of its own: the ones after it are
/// checked, and each command says which it is.
#[test]
fn a_scene_that_does_not_load_does_not_end_a_check() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\n\n\
         [scenes.gone]\nfile = \"scenes/far/gone.scene.ron\"\n\n\
         [scenes.last]\nfile = \"scenes/far/last.scene.ron\"\n\n\
         [scenes.lost]\nfile = \"scenes/far/lost.scene.ron\"\n",
    );
    let scene = |name: &str, requires: &str, parts: &str| {
        let text = format!(
            r#"(version: 17, name: "{name}", requires: [{requires}], parts: [{parts}], entities: [
                (name: "{name}", props: Some((kind: "k", fields: [(key: "a", value: Asset("models/x"))]))),
                (name: "{name}", props: Some((kind: "k", fields: [(key: "a", value: Asset("models/x"))]))),
            ])"#
        );
        write(root, &format!("scenes/{name}.scene.ron"), &text);
    };
    // A level with a mistake in its text has its part still: no scene of its own.
    scene("broken", "", r#""inner""#);
    let broken = root.join("scenes/broken.scene.ron");
    let cut = std::fs::read_to_string(&broken).unwrap();
    std::fs::write(
        &broken,
        cut.replace("parts: [\"inner\"],", "parts: [\"inner\"]"),
    )
    .unwrap();
    scene("inner", r#""none""#, "");
    scene("far/last", r#""none""#, "");
    // One that is read and that the bake refuses.
    let lost = r#"(version: 11, name: "lost", entities: [(name: "door", props: Some((
        kind: "door", fields: [(key: "to", value: Entity("nowhere"))],
    )))])"#;
    write(root, "scenes/far/lost.scene.ron", lost);

    let o = xtask(root, &["assets", "check", "--json"]);
    let r = json(&o);
    assert!(!o.status.success() && r["ok"] == false);
    let rows = [
        "scenes/broken",
        "scenes/far/gone",
        "scenes/far/last",
        "scenes/far/lost",
    ];
    let rows = rows.map(|n| format!("{n}.scene.ron"));
    assert_eq!(names(&r["scenes"], "file"), rows);
    let problems = |i: usize| -> Vec<String> {
        let all = r["scenes"][i]["problems"].as_array().unwrap().iter();
        all.map(|p| p.as_str().unwrap().to_string()).collect()
    };
    let (broken, gone, last, lost) = (problems(0), problems(1), problems(2), problems(3));
    assert!(
        lost.len() == 1 && lost[0].starts_with("scene `scenes/far/lost.scene.ron`: door: "),
        "{lost:?}"
    );
    assert!(
        broken.len() == 1 && broken[0].contains("broken.scene.ron: scene parse error"),
        "{broken:?}"
    );
    assert!(
        gone.len() == 1
            && gone[0].starts_with("cannot read ")
            && gone[0].contains("gone.scene.ron"),
        "{gone:?}"
    );
    // (Two entities of one name with one mistake: the text is said once.)
    assert_eq!(last.len(), 2, "{last:?}");
    assert!(last[0].contains("names the asset `models/x`"), "{last:?}");
    assert!(last[1].contains("names group `none`"), "{last:?}");
    let o = xtask(root, &["assets", "check"]);
    let err = text(&o.stderr);
    assert!(err.contains(&gone[0]) && err.contains(&last[1]), "{err}");
    assert!(text(&o.stdout).contains("4 scene(s), 1 group(s), 5 problem(s)"));

    let o = xtask(root, &["assets", "report", "--platform", "n64", "--json"]);
    let r = json(&o);
    assert!(!o.status.success() && r["ok"] == false);
    assert_eq!(
        r["errors"],
        serde_json::json!([broken[0], gone[0], lost[0]])
    );
    let scenarios = names(&r["platforms"][0]["scenarios"], "name");
    let last = "scene far/last".to_string();
    assert!(scenarios.contains(&last), "{scenarios:?}");
    let o = xtask(root, &["assets", "report"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains(&gone[0]), "{err}");
    assert!(text(&o.stdout).contains("scene far/last"));

    // What every scene needs is no mistake of one: said once, and it ends there.
    let material = write(root, "assets/materials/bad.material.ron", "(");
    let o = xtask(root, &["assets", "check"]);
    let err = text(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert_eq!(err.matches("bad.material.ron").count(), 1, "{err}");
    std::fs::remove_file(material).unwrap();

    // `physics check` says which, in both outputs, and goes on.
    scene("whole", "", "");
    let o = xtask(root, &["physics", "check"]);
    let (out, err) = (text(&o.stdout), text(&o.stderr));
    assert!(!o.status.success(), "{out}");
    assert!(err.contains(&format!("error: {}", broken[0])), "{err}");
    assert!(out.contains("whole.scene.ron: 0 solid(s)"), "{out}");
    let r = json(&xtask(root, &["physics", "check", "--json"]));
    let scenes = ["scenes/broken.scene.ron", "scenes/whole.scene.ron"];
    assert_eq!(names(&r["scenes"], "scene"), scenes);
    // And why there is no collision to look at in one that does load.
    write(root, "assets/manifest.toml", "version = ");
    let o = xtask(root, &["physics", "check"]);
    let err = text(&o.stderr);
    let whole = Path::new("scenes").join("whole.scene.ron");
    let whole = format!("error: {}: ", whole.display());
    assert!(!o.status.success() && err.contains(&whole), "{err}");
}

/// Each problem has one row: a level says what is wrong in its own file and in
/// the parts with no row, also when a declared part has the same mistake.
#[test]
fn a_mistake_is_said_by_the_file_that_has_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\ngroups = [\"far\"]\n\n\
         [groups.far]\n\n[groups.isle]\n\n[scenes.east]\nfile = \"scenes/isle/east.scene.ron\"\n",
    );
    // Three mistakes: an asset and a group that do not exist, and a model of a
    // group that nobody asks for.
    let files = ["isle", "isle/east", "isle/west"];
    let check = |bad: [bool; 3]| -> Vec<(String, usize)> {
        for (file, bad) in files.into_iter().zip(bad) {
            let (parts, group) = match file {
                "isle" => (r#""isle/east", "isle/west""#, r#", "isle""#),
                _ => ("", ""),
            };
            let (none, rock) = match bad {
                false => ("", ""),
                true => (
                    r#", "none""#,
                    r#"(name: "rock", model: Some((path: "models/crate")), props: Some((
                        kind: "rock", fields: [(key: "a", value: Asset("models/none"))])))"#,
                ),
            };
            let text = format!(
                r#"(version: 17, name: "{file}", requires: ["boot"{group}{none}],
                    parts: [{parts}], entities: [{rock}])"#
            );
            write(root, &format!("scenes/{file}.scene.ron"), &text);
        }
        let r = json(&xtask(root, &["assets", "check", "--json"]));
        let rows = r["scenes"].as_array().unwrap().iter();
        rows.map(|s| {
            let problems = s["problems"].as_array().unwrap();
            let mut of = ["`models/none`", "group `none`", "draws `models/crate`"].iter();
            let each = |what: &&str| problems.iter().any(|p| p.as_str().unwrap().contains(*what));
            assert!(problems.is_empty() || of.all(each), "{problems:#?}");
            (s["file"].as_str().unwrap().to_string(), problems.len())
        })
        .collect()
    };
    let rows = |level: usize, east: usize| {
        [("isle", level), ("isle/east", east)].map(|(f, n)| (format!("scenes/{f}.scene.ron"), n))
    };
    assert_eq!(check([false, false, false]), rows(0, 0));
    assert_eq!(check([true, false, false]), rows(3, 0));
    assert_eq!(check([false, true, false]), rows(0, 3), "its own row");
    assert_eq!(check([false, false, true]), rows(3, 0), "no row");
    assert_eq!(check([true, true, false]), rows(3, 3));
    assert_eq!(check([false, true, true]), rows(3, 3));
}

/// One scene is one row, with its mistake once, under every name the manifest
/// has for it; and one that the bake refuses is never left out.
#[test]
fn a_scene_has_its_mistake_once_under_every_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    let declare = |files: &[&str]| {
        let scene = |(i, file): (usize, &&str)| format!("\n[scenes.s{i}]\nfile = '{file}'\n");
        let scenes: String = files.iter().enumerate().map(scene).collect();
        write(
            root,
            "assets/manifest.toml",
            &format!("version = 1\n{scenes}"),
        );
    };
    let said = |file: &str| {
        let o = xtask(root, &["assets", "check", "--json"]);
        let r = json(&o);
        assert!(!o.status.success() && r["ok"] == false, "{r}");
        assert_eq!(names(&r["scenes"], "file"), [file.replace('\\', "/")]);
        let problems = r["scenes"][0]["problems"].as_array().unwrap().clone();
        assert_eq!(problems.len(), 1, "{problems:#?}");
        let o = xtask(root, &["assets", "report", "--platform", "n64", "--json"]);
        assert!(!o.status.success());
        assert_eq!(json(&o)["errors"], serde_json::json!(problems));
        // (Windows has the other bar.)
        let [text, file] = [problems[0].as_str().unwrap(), file].map(|t| t.replace('\\', "/"));
        assert!(text.contains(&file), "{problems:?}");
    };
    // The bake refuses the first, and nothing reads the second.
    let door = r#"(version: 11, name: "bad", entities: [(name: "door", props: Some((
        kind: "door", fields: [(key: "to", value: Entity("nowhere"))],
    )))])"#;
    let bad = "scenes/bad.scene.ron";
    for text in [door, "(version: 11, name: "] {
        let file = write(root, bad, text);
        let [dot, up] = ["./scenes/bad.scene.ron", "scenes/../scenes/bad.scene.ron"];
        for files in [&[bad][..], &[dot], &[up], &[up, bad, dot]] {
            declare(files);
            said(bad);
        }
        std::fs::remove_file(file).unwrap();
        // Declared where it is, and listed by the link to it in `scenes/`.
        #[cfg(unix)]
        {
            let far = write(root, "scenes/far/bad.scene.ron", text);
            let link = root.join(bad);
            std::os::unix::fs::symlink("far/bad.scene.ron", &link).unwrap();
            declare(&["scenes/far/bad.scene.ron"]);
            said(bad);
            std::fs::remove_file(link).unwrap();
            said("scenes/far/bad.scene.ron");
            std::fs::remove_file(far).unwrap();
            // A name that is a path somewhere else.
            let odd = r"scenes/a\b.scene.ron";
            let file = write(root, odd, text);
            declare(&[odd]);
            said(odd);
            std::fs::remove_file(file).unwrap();
        }
    }
    // Two links to one, and the manifest has neither.
    #[cfg(unix)]
    {
        let text = r#"(version: 11, name: "bad", environment: (post: Some((grading:
            Some("luts/none")))), entities: [])"#;
        write(root, "scenes/far/bad.scene.ron", text);
        for link in ["a", "b"] {
            let link = root.join(format!("scenes/{link}.scene.ron"));
            std::os::unix::fs::symlink("far/bad.scene.ron", link).unwrap();
        }
        declare(&[]);
        let r = json(&xtask(root, &["assets", "check", "--json"]));
        assert_eq!(names(&r["scenes"], "file"), ["scenes/a.scene.ron"]);
        let r = json(&xtask(root, &["post", "check", "--json"]));
        let [found] = &r["findings"].as_array().unwrap()[..] else {
            panic!("{r}");
        };
        assert!(found.to_string().contains("luts/none"), "{found}");
    }
}

/// A link to a level in another folder, where its list leads to other files, is
/// a scene of its own to the manifest's commands too.
#[cfg(unix)]
#[test]
fn a_link_with_other_parts_is_another_scene() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    let level = r#"(version: 17, name: "l", parts: ["p"], entities: [(name: "own")])"#;
    write(root, "scenes/l.scene.ron", level);
    write(
        root,
        "scenes/p.scene.ron",
        r#"(version: 11, name: "p", environment: (post: Some((grading: Some("luts/none")))),
            entities: [])"#,
    );
    let part = r#"(version: 11, name: "p", requires: ["none"], entities: [(name: "rock",
        props: Some((kind: "rock", fields: [(key: "a", value: Asset("models/none"))])))])"#;
    let part = write(root, "scenes/sub/p.scene.ron", part);
    symlink("../l.scene.ron", root.join("scenes/sub/l.scene.ron")).unwrap();
    let declare = |names: &[&str]| {
        let scene = |n: &&str| format!("\n[scenes.s{}]\nfile = \"scenes/{n}\"\n", n.len());
        let scenes: String = names.iter().map(scene).collect();
        write(
            root,
            "assets/manifest.toml",
            &format!("version = 1\n{scenes}"),
        );
    };
    let check = || {
        let r = json(&xtask(root, &["assets", "check", "--json"]));
        let rows = r["scenes"].as_array().unwrap().iter();
        let problems = |s: &serde_json::Value| s["problems"].as_array().unwrap().len();
        let problems: Vec<usize> = rows.map(problems).collect();
        (names(&r["scenes"], "file"), problems)
    };
    let own = "scenes/l.scene.ron".to_string();
    let both = (
        vec![own.clone(), "scenes/sub/l.scene.ron".into()],
        vec![0, 2],
    );
    declare(&["l.scene.ron", "sub/l.scene.ron"]);
    assert_eq!(check(), both);
    // The one that is not declared is a scene of the folder still, and so its
    // part is one of a level.
    declare(&["sub/l.scene.ron"]);
    assert_eq!(check(), both);
    let o = xtask(root, &["post", "check", "--json"]);
    assert_eq!(json(&o)["findings"], serde_json::json!([]));
    // With the same part there it is the same level.
    std::fs::remove_file(&part).unwrap();
    symlink("../p.scene.ron", part).unwrap();
    declare(&["l.scene.ron", "sub/l.scene.ron"]);
    assert_eq!(check(), (vec![own], vec![0]));
}

/// What a check costs grows with the scenes, not with their square: a project of
/// many takes a few times, at most, what one with nothing wrong takes. (To look
/// through all of them for each took 12 times that, and 25.)
#[test]
fn what_a_check_costs_grows_with_the_scenes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    let scenes = |to: &str| {
        let mut manifest = String::from("version = 1\n");
        for i in 0..400 {
            let text = format!(
                r#"(version: 11, name: "s{i}", entities: [(name: "door", props: Some((
                    kind: "door", fields: [(key: "to", value: Entity("{to}"))],
                )))])"#
            );
            write(root, &format!("scenes/s{i}.scene.ron"), &text);
            manifest += &format!("\n[scenes.s{i}]\nfile = \"scenes/s{i}.scene.ron\"\n");
        }
        write(root, "assets/manifest.toml", &manifest);
    };
    // (The least of three: something else may be running.)
    let time = |command: &str, ok: bool| {
        let run = |_| {
            let start = std::time::Instant::now();
            let o = xtask(root, &[command, "check"]);
            let time = start.elapsed();
            assert_eq!(o.status.success(), ok, "{}", text(&o.stderr));
            time
        };
        (0..3).map(run).min().unwrap()
    };
    let some = std::time::Duration::from_millis(250);
    scenes("door");
    let good = time("assets", true);
    let post = time("post", true);
    assert!(
        post < good * 3 + some,
        "{post:?}, and {good:?} for the assets"
    );
    scenes("nowhere");
    let refused = time("assets", false);
    assert!(
        refused < good * 3 + some,
        "{refused:?}, and {good:?} with none refused"
    );
}

/// The level the manifest names, in one file and in three: `scene export` writes
/// the same code and the bake the same blob.
#[test]
fn a_declared_level_bakes_as_its_one_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "trino.toml", TOML);
    write(root, "assets/shared/models/crate.prim.ron", CRATE);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\n[models.crate]\nfile = \"models/crate.prim.ron\"\n\n\
         [scenes.level]\nfile = \"scenes/isle.scene.ron\"\n",
    );
    let own = r#"(name: "lever"),"#;
    let east = r#"(name: "gate", model: Some((path: "models/crate")), props: Some((
        kind: "gate", fields: [(key: "to", value: Entity("lever")), (key: "by", value: Entity("yard/post"))],
    ))),"#;
    let west = r#"(name: "yard", children: [(name: "post", collider: Some((shape: Box(size: (1.0, 2.0, 1.0)))))]),"#;
    let bake = || {
        let mut out = Vec::new();
        for platform in ["pc", "n64", "3ds"] {
            let code = root.join("out.rs");
            let args = [
                "scene",
                "export",
                "--platform",
                platform,
                "scenes/isle.scene.ron",
            ];
            let o = xtask(root, &[&args[..], &["out.rs"]].concat());
            assert!(o.status.success(), "{platform}: {}", text(&o.stderr));
            out.push(std::fs::read(code).unwrap());
        }
        let o = xtask(root, &["assets", "pc"]);
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
        let blobs = std::fs::read_dir(root.join("target/assets/pc")).unwrap();
        let blobs = blobs.map(|e| e.unwrap().path());
        let mut blobs: Vec<PathBuf> = blobs
            .filter(|p| std::fs::read(p).is_ok_and(|b| b.starts_with(b"TSCN")))
            .collect();
        blobs.sort();
        assert_eq!(blobs.len(), 1, "{blobs:?}");
        out.push(std::fs::read(&blobs[0]).unwrap());
        out
    };
    let whole = format!(r#"(version: 13, name: "isle", entities: [{own}{east}{west}])"#);
    write(root, "scenes/isle.scene.ron", &whole);
    let one = bake();
    write(
        root,
        "scenes/isle/east.scene.ron",
        &format!(r#"(version: 13, name: "east", entities: [{east}])"#),
    );
    let part = |west: &str| {
        let text = format!(r#"(version: 11, name: "west", entities: [{west}])"#);
        write(root, "scenes/isle/west.scene.ron", &text);
    };
    part(west);
    let level = format!(
        r#"(version: 17, name: "isle", parts: ["isle/east", "isle/west"], entities: [{own}])"#
    );
    write(root, "scenes/isle.scene.ron", &level);
    let three = bake();
    assert!(one == three, "the same bytes");
    assert!(text(&one[0]).contains("gate") && one[3].windows(4).any(|w| w == b"gate"));

    // The next bake takes a part's save.
    part(
        &west
            .replace("\"yard\"", "\"garden\"")
            .replace("post", "pole"),
    );
    let o = xtask(root, &["assets", "pc"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains("yard/post"), "{err}");
}
