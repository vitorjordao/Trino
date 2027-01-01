//! `cargo xtask unity import` (issue #173, `docs/unity/IMPORT.md`).
//!
//! The fixture export (`tools/unity/fixture-export/`) is imported into a
//! temporary project, and what is written is read back: the scenes pass
//! `scene check` and `physics check`, the audit holds every entity to 1 mm
//! and catches a planted error, a second run writes nothing, the rules file
//! decides what a project class becomes, and the colliders, models,
//! materials and prefab instances come out as the importer documents.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use trino_unity::json::{self, Value};

const TRINO_TOML: &str = "[project]\nname = \"x\"\ntitle = \"X\"\n\n[n64]\npackage = \"x\"\n\n[3ds]\npackage = \"x\"\nbin = \"x\"\n";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture() -> PathBuf {
    root().join("tools/unity/fixture-export")
}

/// A fresh project folder under target/test-projects with a `trino.toml`.
fn project(name: &str) -> PathBuf {
    let dir = root()
        .join("target/test-projects")
        .join(format!("unity-import-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("trino.toml"), TRINO_TOML).unwrap();
    dir
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .output()
        .expect("xtask runs")
}

fn import(export: &Path, project: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "unity",
        "import",
        export.to_str().unwrap(),
        "--project",
        project.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    xtask(&args)
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Every file of the project, by relative path, with its bytes.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, base: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), base, into);
            } else {
                let rel = e
                    .path()
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                into.insert(rel, std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut m = BTreeMap::new();
    walk(dir, dir, &mut m);
    m
}

fn text(project: &Path, rel: &str) -> String {
    std::fs::read_to_string(project.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The largest `worst N mm` of the audit lines of a run.
fn worst_mm(output: &str) -> f64 {
    output
        .lines()
        .filter(|l| l.contains(" entities, worst "))
        .map(|l| {
            let tail = l.split("worst ").nth(1).unwrap();
            tail.split(" mm").next().unwrap().parse::<f64>().unwrap()
        })
        .fold(0.0, f64::max)
}

/// A copy of the fixture export to damage.
fn export_copy(name: &str) -> PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let t = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), &t).unwrap();
            }
        }
    }
    let dir = root()
        .join("target/test-projects")
        .join(format!("unity-import-export-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy(&fixture(), &dir);
    dir
}

fn fixture_scene_file(dir: &Path) -> PathBuf {
    std::fs::read_dir(dir.join("scenes"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("FixtureScene.")
        })
        .unwrap()
}

#[test]
fn the_fixture_imports_and_passes_scene_and_physics_checks() {
    let p = project("checks");
    let o = import(&fixture(), &p, &[]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    for f in [
        "scenes/fixturescene.scene.ron",
        "scenes/casesscene.scene.ron",
        "prefabs/prefaba.prefab.ron",
        "assets/manifest.toml",
        "assets/unity-import/report.txt",
        "assets/physics.ron",
    ] {
        assert!(p.join(f).is_file(), "{f} is not written:\n{s}");
    }
    let check = xtask(&["scene", "check", "--project", p.to_str().unwrap()]);
    assert!(check.status.success(), "scene check:\n{}", out(&check));
    let phys = xtask(&["physics", "check", "--project", p.to_str().unwrap()]);
    assert!(phys.status.success(), "physics check:\n{}", out(&phys));
}

#[test]
fn every_entity_is_within_a_millimetre_and_a_planted_error_is_caught() {
    let p = project("audit");
    let o = import(&fixture(), &p, &[]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(
        s.contains("audit (world positions against the export)"),
        "{s}"
    );
    let worst = worst_mm(&s);
    assert!(worst > 0.0 && worst <= 1.0, "worst {worst} mm\n{s}");
    // The 11-deep child of a rig: the engine's approximate rotation is the
    // reason the importer compensates the local positions.
    assert!(s.contains("compensated"), "{s}");

    // 5 mm on a child of a turned parent: the audit names it and fails; the
    // project is not written.
    let q = project("audit-planted");
    let bad = import(
        &fixture(),
        &q,
        &["--plant", "NonUniformParent/NonUniformChild=5"],
    );
    let t = out(&bad);
    assert!(!bad.status.success(), "{t}");
    assert!(
        t.contains("planted error: `NonUniformParent/NonUniformChild` is "),
        "{t}"
    );
    assert!(!q.join("scenes").exists(), "a planted run writes nothing");
    // An entity that is in no scene is an error, not a silent pass.
    let none = import(&fixture(), &q, &["--plant", "Nowhere/None=5"]);
    assert!(!none.status.success());
    assert!(
        out(&none).contains("no entity `Nowhere/None`"),
        "{}",
        out(&none)
    );
    // Half a millimetre is inside the limit.
    let near = import(&fixture(), &q, &["--plant", "Rot3Axes=0.5"]);
    assert!(near.status.success(), "{}", out(&near));
}

#[test]
fn two_runs_write_identical_files_and_a_rerun_writes_nothing() {
    let (a, b) = (project("same-a"), project("same-b"));
    assert!(import(&fixture(), &a, &[]).status.success());
    assert!(import(&fixture(), &b, &[]).status.success());
    let (ta, tb) = (tree(&a), tree(&b));
    assert!(ta.len() > 40, "{} files", ta.len());
    assert_eq!(
        ta.keys().collect::<Vec<_>>(),
        tb.keys().collect::<Vec<_>>(),
        "the same files"
    );
    for (k, v) in &ta {
        assert!(v == &tb[k], "{k} differs between two runs");
    }

    // Over its own output a run writes nothing and leaves every byte.
    let again = import(&fixture(), &a, &[]);
    let s = out(&again);
    assert!(s.contains("0 file(s) written"), "{s}");
    assert_eq!(tree(&a), ta);

    // A file that went missing comes back; the others are not touched.
    std::fs::remove_file(a.join("scenes/casesscene.scene.ron")).unwrap();
    let fixed = out(&import(&fixture(), &a, &[]));
    assert!(fixed.contains("1 file(s) written"), "{fixed}");
    assert_eq!(tree(&a), ta);

    // A file the project's own part of the manifest holds is kept.
    let manifest = text(&a, "assets/manifest.toml");
    let mine = format!(
        "[models.mine]\nfile = \"models/mine.glb\"\n\n{}",
        manifest.replacen("version = 1\n", "", 1)
    );
    std::fs::write(
        a.join("assets/manifest.toml"),
        format!("version = 1\n\n{mine}"),
    )
    .unwrap();
    let kept = out(&import(&fixture(), &a, &[]));
    assert!(kept.contains("file(s) written"), "{kept}");
    assert!(text(&a, "assets/manifest.toml").contains("[models.mine]"));
}

#[test]
fn a_file_the_import_no_longer_makes_is_removed() {
    let p = project("stale");
    assert!(import(&fixture(), &p, &[]).status.success());
    std::fs::write(
        p.join("assets/unity-import/index.txt"),
        format!(
            "{}\nprefabs/gone.prefab.ron\n",
            text(&p, "assets/unity-import/index.txt")
        ),
    )
    .unwrap();
    std::fs::write(p.join("prefabs/gone.prefab.ron"), "stale").unwrap();
    let o = out(&import(&fixture(), &p, &[]));
    assert!(o.contains("1 removed"), "{o}");
    assert!(!p.join("prefabs/gone.prefab.ron").exists());
}

#[test]
fn transforms_copy_position_and_scale_and_turn_the_quaternion_into_degrees() {
    let p = project("transforms");
    assert!(import(&fixture(), &p, &[]).status.success());
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    // Rotation about three axes: the quaternion as R = Rz Ry Rx degrees.
    assert!(
        scene.contains("rot: (11.903266, 44.803402, -19.305153)"),
        "{scene}"
    );
    // Position and scale are copied.
    assert!(scene.contains("pos: (1.0, 2.0, 3.0)"));
    // A negative scale is kept and reported.
    assert!(scene.contains("scale: (-1.0, 1.0, 1.0)"));
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(report.contains("negative_scale"), "{report}");
    assert!(
        report.contains("`NegScale` has a negative scale"),
        "{report}"
    );
    assert!(report.contains("non_uniform_scale"), "{report}");
    // The straight-up case is named, not guessed at.
    assert!(report.contains("gimbal"), "{report}");
    // `-0.0` never reaches a file.
    assert!(!scene.contains("-0.0,"), "a negative zero was written");
    // A name with a slash is kept, with the slash replaced; a repeated one
    // is made unique among its siblings.
    assert!(scene.contains("name: \"Weird_Name #1 café \""));
    assert!(scene.contains("name: \"Sibling-2\""));
    assert!(report.contains("`Sibling` is `Sibling-2`"), "{report}");
}

#[test]
fn colliders_map_to_the_scenes_shapes() {
    let p = project("colliders");
    assert!(import(&fixture(), &p, &[]).status.success());
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    let report = text(&p, "assets/unity-import/report.txt");
    let manifest = text(&p, "assets/manifest.toml");
    assert!(scene.contains("Sphere("), "{scene}");
    assert!(scene.contains("Box("), "{scene}");
    assert!(scene.contains("trigger: true"), "{scene}");
    assert!(scene.contains("character: Some("), "{scene}");
    // A box tilted off the vertical is a 12-triangle mesh; a convex mesh
    // collider is an auto-hull; a concave one is the visual mesh.
    assert!(
        report.contains("`RotatedBox`: a box tilted off the vertical"),
        "{report}"
    );
    assert!(manifest.contains("collision = \"auto-hull\""), "{manifest}");
    assert!(manifest.contains("collision = \"visual\""), "{manifest}");
    // A capsule along X has no collider: it is listed beside the scene.
    assert!(report.contains("`CapsuleXObj`"), "{report}");
    assert!(text(&p, "scenes/fixturescene.physics-extra.ron").contains("CapsuleXObj"));
    // The collision layers come from the project's names and its matrix.
    let physics = text(&p, "assets/physics.ron");
    assert!(physics.contains("\"world\""), "{physics}");
}

#[test]
fn a_box_turned_about_y_stays_a_box() {
    let export = export_copy("yaw");
    let file = fixture_scene_file(&export);
    let mut doc = json::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let objects = match &mut doc {
        Value::Obj(m) => m
            .iter_mut()
            .find(|(k, _)| k == "objects")
            .map(|(_, v)| v)
            .unwrap(),
        _ => panic!("not an object"),
    };
    let Value::Arr(objects) = objects else {
        panic!("objects")
    };
    let o = objects
        .iter_mut()
        .find(|o| o.str("path") == Some("RotatedBox"))
        .unwrap();
    let nums = |v: &[&str]| Value::Arr(v.iter().map(|n| Value::Num(n.to_string())).collect());
    let Value::Obj(members) = o else {
        panic!("object")
    };
    for (k, v) in members.iter_mut() {
        match k.as_str() {
            // The fixture's rotated box rolls 30 degrees about Z; here it yaws.
            "world" => {
                *v = nums(&[
                    "0.8660254",
                    "0",
                    "0.5",
                    "2",
                    "0",
                    "1",
                    "0",
                    "1",
                    "-0.5",
                    "0",
                    "0.8660254",
                    "0",
                ])
            }
            "local" => {
                let Value::Obj(l) = v else { panic!("local") };
                for (lk, lv) in l.iter_mut() {
                    if lk == "r" {
                        *lv = nums(&["0", "0.258819045", "0", "0.9659258"]);
                    }
                }
            }
            _ => {}
        }
    }
    let t = json::to_canonical(&doc);
    std::fs::write(&file, t).unwrap();
    let p = project("yaw");
    let o = import(&export, &p, &[]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(!report.contains("RotatedBox`: a box tilted"), "{report}");
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    let at = scene.find("name: \"RotatedBox\"").expect("RotatedBox");
    let part = &scene[at..at + 700];
    assert!(part.contains("Box("), "{part}");
    assert!(part.contains("rot: (0.0, 30"), "{part}");
    assert!(!text(&p, "assets/manifest.toml").contains("[models.box-"));
}

#[test]
fn a_mesh_with_two_materials_is_split_by_submesh() {
    let p = project("submesh");
    assert!(import(&fixture(), &p, &[]).status.success());
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(report.contains("split_by_submesh"), "{report}");
    assert!(
        report.contains("`AsymmetricF_Anim` draws 2 materials"),
        "{report}"
    );
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    assert!(scene.contains("name: \"sub-0\"") && scene.contains("name: \"sub-1\""));
    let manifest = text(&p, "assets/manifest.toml");
    assert!(manifest.contains("[models.asymmetricf-0]"));
    assert!(manifest.contains("[models.asymmetricf-1"));
}

#[test]
fn materials_map_and_an_unknown_shader_gets_a_placeholder() {
    let p = project("materials");
    assert!(import(&fixture(), &p, &[]).status.success());
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(report.contains("unknown_shader"), "{report}");
    assert!(report.contains("TrinoFixture/SimpleCustom"), "{report}");
    for m in ["urplitglass", "urpunlitflat", "custommat"] {
        let t = text(&p, &format!("assets/materials/{m}.material.ron"));
        assert!(t.contains("version"), "{m}: {t}");
    }
    // A textured material makes a sprite (JPEG and TGA decoded to PNG).
    assert!(p.join("assets/shared/sprites/brick.png").is_file());
    let png = std::fs::read(p.join("assets/shared/sprites/brick.png")).unwrap();
    assert_eq!(&png[..4], b"\x89PNG");
    let manifest = text(&p, "assets/manifest.toml");
    assert!(manifest.contains("[sprites.brick]"), "{manifest}");
    assert!(
        manifest.contains("texture = \"sprites/brick\""),
        "{manifest}"
    );
}

#[test]
fn an_hdr_emission_and_a_metallic_reach_the_material_file() {
    let e = export_copy("hdr");
    let file = std::fs::read_dir(e.join("materials"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .find(|f| {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("UrpLitGlass.")
        })
        .unwrap();
    let was = std::fs::read_to_string(&file).unwrap();
    let mut now = String::new();
    // Only the `urp` block names a bare `emission` and its color.
    for line in was.lines() {
        let key = line.trim_start().split(':').next().unwrap();
        let pad = &line[..line.len() - line.trim_start().len()];
        let end = if line.ends_with(',') { "," } else { "" };
        match key {
            "\"emission\"" => now += &format!("{pad}\"emission\": true{end}\n"),
            "\"emission_color\"" => now += &format!("{pad}\"emission_color\": [4, 1, 0, 1]{end}\n"),
            "\"metallic\"" => now += &format!("{pad}\"metallic\": 0.5{end}\n"),
            _ => now += &format!("{line}\n"),
        }
    }
    std::fs::write(&file, now).unwrap();
    let p = project("hdr");
    let o = import(&e, &p, &[]);
    assert!(o.status.success(), "{}", out(&o));
    let t = text(&p, "assets/materials/urplitglass.material.ron");
    let def = trino_scene::MaterialDef::from_ron(&t).unwrap();
    assert_eq!(def.metal, 128);
    // The fixture is a linear project: (4, 1, 0) is light, 1 = white.
    let glow = trino_core::surface::glow(
        def.params(None).emissive,
        def.params(None).emissive_strength,
    );
    for (got, want) in glow.into_iter().zip([4.0, 1.0, 0.0]) {
        let light = trino_core::post::decode(got);
        assert!((light - want).abs() < 0.1, "{light} for {want}: {t}");
    }
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(!report.contains("hdr_emission"), "{report}");
    assert!(!report.contains("unused_metallic"), "{report}");
}

#[test]
fn a_prefab_stays_an_instance_when_its_overrides_fit_and_is_unpacked_when_not() {
    let p = project("prefabs");
    assert!(import(&fixture(), &p, &[]).status.success());
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    let report = text(&p, "assets/unity-import/report.txt");
    // A variant and a renamed, moved root stay instances.
    assert!(
        scene.contains("path: \"prefabs/prefabavariant\""),
        "{scene}"
    );
    assert!(scene.contains("path: \"prefabs/modelwrapper\""), "{scene}");
    // A child's position changed: unpacked, with the reason.
    assert!(
        report.contains("`PrefabA_Renamed` is unpacked into plain entities: it overrides `m_LocalPosition.x` of `PrefabB/Leaf`"),
        "{report}"
    );
    // Removed parts, a missing prefab and an added object below the root.
    let cases = text(&p, "scenes/casesscene.scene.ron");
    assert!(
        report.contains(
            "`ClusterModelRemovedHere` is unpacked into plain entities: it removes `PartC`"
        ),
        "{report}"
    );
    assert!(
        report.contains("its prefab is missing from the project"),
        "{report}"
    );
    assert!(
        report.contains("`AddedNestedHost` is unpacked into plain entities: it adds objects below"),
        "{report}"
    );
    assert!(
        cases.contains("DoomedInstance"),
        "unpacked instances keep their entities"
    );
    // The prefab files are the prefabs' own trees.
    let prefab = text(&p, "prefabs/prefabavariant.prefab.ron");
    assert!(prefab.contains("name: \"PrefabB\""), "{prefab}");
}

#[test]
fn the_rules_file_maps_classes_to_tags_props_colliders_or_nothing() {
    let p = project("rules");
    let rules = p.join("rules.ron");
    std::fs::write(
        &rules,
        r#"(
    version: 1,
    tags: { "FixtureTag": "ground" },
    scripts: {
        "Trino.Fixture.FixtureBehaviour": Props(kind: "fixture", fields: ["intVal", "floatVal", "boolVal", "stringVal", "vec3Val", "colorVal", "otherObject"]),
        "Trino.Fixture.FixtureMarker": Tag("marked"),
        "Trino.Fixture.*": Ignore,
    },
)
"#,
    )
    .unwrap();
    let o = import(
        &fixture(),
        &p,
        &["--rules", rules.to_str().unwrap(), "--strict"],
    );
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    let scene = text(&p, "scenes/fixturescene.scene.ron");
    assert!(scene.contains("kind: \"fixture\""), "{scene}");
    assert!(scene.contains("key: \"intVal\""), "{scene}");
    assert!(
        !scene.contains("key: \"longVal\""),
        "only the listed fields"
    );
    assert!(scene.contains("\"marked\""), "{scene}");
    assert!(scene.contains("\"ground\""), "the tag map is used");
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(!report.contains("unmapped_script"), "{report}");
    let check = xtask(&["scene", "check", "--project", p.to_str().unwrap()]);
    assert!(check.status.success(), "{}", out(&check));
}

/// Two classes of an object that become props are two blocks, in the order of
/// the components, one of them off; an instance's own value of a field of the
/// second goes to that block (issue #325).
#[test]
fn every_class_of_an_object_becomes_a_block() {
    fn at<'a>(v: &'a mut Value, key: &str) -> &'a mut Value {
        let Value::Obj(m) = v else {
            panic!("{key}: not an object")
        };
        &mut m.iter_mut().find(|(k, _)| k == key).unwrap().1
    }
    fn list(v: &mut Value) -> &mut Vec<Value> {
        let Value::Arr(items) = v else {
            panic!("not a list")
        };
        items
    }
    fn components<'a>(doc: &'a mut Value, name: &str) -> &'a mut Vec<Value> {
        let mut objects = list(at(doc, "objects")).iter_mut();
        let o = objects.find(|o| o.str("name") == Some(name)).unwrap();
        list(at(o, "components"))
    }
    let edit = |file: &Path, change: &dyn Fn(&mut Value)| {
        let mut doc = json::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
        change(&mut doc);
        std::fs::write(file, json::to_canonical(&doc)).unwrap();
    };
    let export = export_copy("two-scripts");
    let script = std::cell::RefCell::new(None);
    // The host's script again, switched off and with another value.
    edit(&fixture_scene_file(&export), &|doc| {
        let all = components(doc, "ScriptHost");
        let own = all.iter().find(|c| c.str("kind") == Some("script"));
        let mut again = own.unwrap().clone();
        *at(&mut again, "id") = Value::Str("again-0".into());
        let fields = list(at(&mut again, "fields")).iter_mut();
        for f in fields.filter(|f| f.str("name") == Some("intVal")) {
            *at(f, "value") = Value::Num("43".into());
        }
        // (The prefab has nothing its references name.)
        let mut plain = again.clone();
        list(at(&mut plain, "fields")).retain(|f| f.str("name") == Some("intVal"));
        *script.borrow_mut() = Some(plain);
        let Value::Obj(members) = &mut again else {
            panic!("object")
        };
        members.push(("enabled".into(), Value::Bool(false)));
        all.push(again);
    });
    // And before the marker of a prefab whose instance changes the marker.
    let prefabs = std::fs::read_dir(export.join("prefabs")).unwrap();
    let source = prefabs.map(|e| e.unwrap().path()).find(|p| {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        name.starts_with("OrphanSource.")
    });
    edit(&source.unwrap(), &|doc| {
        let all = components(doc, "OrphanSource");
        let marker = all.iter().position(|c| c.str("kind") == Some("script"));
        all.insert(marker.unwrap(), script.borrow().clone().unwrap());
    });
    // (Its collider's radius is what no instance carries: it would unpack.)
    let scenes = std::fs::read_dir(export.join("scenes")).unwrap();
    let cases = scenes.map(|e| e.unwrap().path()).find(|p| {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        name.starts_with("CasesScene.")
    });
    edit(&cases.unwrap(), &|doc| {
        let mut objects = list(at(doc, "objects")).iter_mut();
        let o = objects.find(|o| o.str("name") == Some("OrphanInstance"));
        let mods = list(at(at(o.unwrap(), "instance"), "modifications"));
        mods.retain(|m| m.str("property") != Some("m_Radius"));
        // The first block's own value too.
        let note = mods.iter().find(|m| m.str("property") == Some("note"));
        let mut first = note.unwrap().clone();
        *at(&mut first, "property") = Value::Str("intVal".into());
        *at(&mut first, "value") = Value::Str("7".into());
        mods.push(first);
    });
    let p = project("two-scripts");
    let rules = p.join("rules.ron");
    std::fs::write(
        &rules,
        r#"(version: 1, scripts: {
            "Trino.Fixture.FixtureBehaviour": Props(kind: "mover", fields: ["intVal"]),
            "Trino.Fixture.FixtureMarker": Props(kind: "marker", fields: ["note"]),
        })"#,
    )
    .unwrap();
    let o = import(&export, &p, &["--rules", rules.to_str().unwrap()]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    let scene = |file: &str| trino_scene::Scene::load(&p.join("scenes").join(file)).unwrap();
    let mut found = Vec::new();
    scene("fixturescene.scene.ron").walk(|_, e| {
        if e.name == "ScriptHost" {
            let one = |b: &trino_scene::PropsComponent| {
                (b.kind.clone(), b.enabled, b.get("intVal").cloned())
            };
            found.extend(e.blocks().map(one));
        }
    });
    let int = |v| Some(trino_scene::PropValue::I32(v));
    let want = [
        ("mover".to_string(), true, int(42)),
        ("mover".to_string(), false, int(43)),
    ];
    assert_eq!(found, want);
    let mut own = Vec::new();
    scene("casesscene.scene.ron").walk(|_, e| {
        for o in e.prefab.iter().flat_map(|i| &i.overrides) {
            assert_eq!(o.props, [], "the part has two blocks: each is named");
            own.extend(o.blocks.clone());
        }
    });
    let note = trino_scene::PropValue::Text("override".into());
    assert_eq!(
        own,
        [
            trino_scene::BlockOverride {
                kind: "marker".into(),
                nth: 0,
                enabled: None,
                fields: vec![trino_scene::PropField::new("note", note)],
            },
            trino_scene::BlockOverride {
                kind: "mover".into(),
                nth: 0,
                enabled: None,
                fields: vec![trino_scene::PropField::new("intVal", int(7).unwrap())],
            }
        ]
    );
    let check = xtask(&["scene", "check", "--project", p.to_str().unwrap()]);
    assert!(check.status.success(), "{}", out(&check));
}

#[test]
fn a_class_with_no_rule_is_listed_and_strict_fails_on_it() {
    let p = project("strict-off");
    let o = import(&fixture(), &p, &[]);
    assert!(o.status.success(), "{}", out(&o));
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(
        report.contains("classes with no rule: Trino.Fixture.FixtureBehaviour"),
        "{report}"
    );
    // Unity's own packages are not asked for rules.
    assert!(!report.contains("class UnityEngine.UI"), "{report}");

    let q = project("strict-on");
    let o = import(&fixture(), &q, &["--strict"]);
    let s = out(&o);
    assert!(!o.status.success(), "{s}");
    assert!(s.contains("class(es) have no rule"), "{s}");
}

#[test]
fn a_bad_rules_file_is_refused_with_its_reason() {
    let p = project("bad-rules");
    let rules = p.join("rules.ron");
    std::fs::write(&rules, "(version: 2)").unwrap();
    let o = import(&fixture(), &p, &["--rules", rules.to_str().unwrap()]);
    let s = out(&o);
    assert!(!o.status.success());
    assert!(s.contains("version 2"), "{s}");
    std::fs::write(
        &rules,
        "(version: 1, scripts: { \"A\": Props(kind: \"\") })",
    )
    .unwrap();
    let o = import(&fixture(), &p, &["--rules", rules.to_str().unwrap()]);
    assert!(out(&o).contains("needs a props kind"), "{}", out(&o));
}

#[test]
fn the_report_gives_the_budget_and_proposes_merging_static_meshes() {
    let p = project("budget");
    let o = import(&fixture(), &p, &[]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    assert!(s.contains("budget per scene"), "{s}");
    let line = s
        .lines()
        .find(|l| l.contains("FixtureScene:") && l.contains("collision triangles"))
        .unwrap_or_else(|| panic!("no budget line:\n{s}"));
    assert!(
        line.contains("entities")
            && line.contains("triangles")
            && line.contains("collision triangles"),
        "{line}"
    );
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(report.contains("budget per scene"), "{report}");
}

#[test]
fn an_export_that_is_not_valid_is_refused() {
    let p = project("invalid");
    let empty = p.join("empty-export");
    std::fs::create_dir_all(&empty).unwrap();
    let o = import(&empty, &p, &[]);
    assert!(!o.status.success());
    assert!(out(&o).contains("not valid"), "{}", out(&o));
    let o = import(&p.join("nowhere"), &p, &[]);
    assert!(out(&o).contains("is not a folder"), "{}", out(&o));
}

#[test]
fn the_json_report_has_the_audit_and_the_counts() {
    let p = project("json");
    let o = import(&fixture(), &p, &["--json"]);
    let s = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(o.status.success(), "{s}");
    let v: serde_json::Value = serde_json::from_str(&s).expect("json");
    assert!(v["audit"].as_array().is_some_and(|a| a.len() == 2), "{s}");
    assert!(v["counts"]["scenes"] == 2, "{s}");
}

#[test]
fn static_meshes_sharing_a_material_and_a_cell_get_a_merge_proposal() {
    let export = export_copy("static");
    let file = fixture_scene_file(&export);
    let mut doc = json::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let Value::Obj(members) = &mut doc else {
        panic!("scene")
    };
    let (_, Value::Arr(objects)) = members.iter_mut().find(|(k, _)| k == "objects").unwrap() else {
        panic!("objects")
    };
    for o in objects.iter_mut() {
        if !o
            .arr("components")
            .iter()
            .any(|c| c.str("kind") == Some("mesh_renderer"))
        {
            continue;
        }
        let Value::Obj(m) = o else { panic!("object") };
        match m.iter_mut().find(|(k, _)| k == "static_flags") {
            Some((_, v)) => *v = Value::Num("4".into()),
            None => m.push(("static_flags".into(), Value::Num("4".into()))),
        }
    }
    std::fs::write(&file, json::to_canonical(&doc)).unwrap();
    let p = project("static");
    let o = import(&export, &p, &[]);
    let s = out(&o);
    assert!(o.status.success(), "{s}");
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(report.contains("merge proposal:"), "{report}");
    assert!(
        report.contains("(same material, same 16 m cell)"),
        "{report}"
    );
    assert!(report.contains("meshes,"), "{report}");
}

#[test]
fn an_import_with_an_error_writes_nothing_and_a_folder_without_trino_toml_is_refused() {
    // A name the project declares itself clashes with a generated one.
    let p = project("clash");
    std::fs::create_dir_all(p.join("assets")).unwrap();
    std::fs::write(
        p.join("assets/manifest.toml"),
        "version = 1\n\n[models.cube]\nfile = \"models/cube.glb\"\n",
    )
    .unwrap();
    let o = import(&fixture(), &p, &[]);
    let s = out(&o);
    assert!(!o.status.success(), "{s}");
    assert!(s.contains("already declares models.cube"), "{s}");
    assert!(s.contains("nothing written"), "{s}");
    assert!(!p.join("scenes").exists() && !p.join("assets/shared").exists());

    // No trino.toml: refused, so a run from the wrong folder writes nothing.
    let bare = root()
        .join("target/test-projects")
        .join(format!("unity-import-bare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare);
    std::fs::create_dir_all(&bare).unwrap();
    let o = import(&fixture(), &bare, &[]);
    assert!(!o.status.success());
    assert!(out(&o).contains("not a Trino project"), "{}", out(&o));
    assert_eq!(std::fs::read_dir(&bare).unwrap().count(), 0);
}

/// URP's normal, metallic / smoothness and occlusion maps (ADR 0121, #365).
#[test]
fn the_maps_of_a_material_become_its_surface() {
    // Three textures of the fixture hold the maps; `edit` gets the folder.
    const NORMAL: &str = "f23e97557bcb61642b126c7359afbe85";
    const METAL: &str = "f2c318c17d8d57c34b6c4f61ba148724";
    const OPEN: &str = "ecfeccd9602a5aba7bbc2a43a8f36b41";
    let file = |dir: &Path, guid: &str, ext: &str| {
        let all = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path());
        let end = format!("{guid}.{ext}");
        all.into_iter()
            .find(|f| f.to_string_lossy().ends_with(&end))
            .unwrap()
    };
    // (Each at the size the export's document and its sprites have.)
    let save = |path: &Path, px: &dyn Fn(u32, u32) -> [u8; 4]| {
        let (w, h) = image::image_dimensions(path).unwrap();
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(px(x, y)));
        img.save(path).unwrap();
    };
    let import_of = |name: &str, normal_type: &str, side: u32| {
        let e = export_copy(name);
        let textures = e.join("textures");
        save(&file(&textures, NORMAL, "png"), &|x, _| {
            [if x < 4 { 90 } else { 166 }, 128, 250, 255]
        });
        if side != 8 {
            let small = image::RgbaImage::from_pixel(side, side, image::Rgba([128, 128, 255, 255]));
            small.save(file(&textures, NORMAL, "png")).unwrap();
        }
        // Metal in the left half, smooth in the upper one; open at half size.
        save(&file(&textures, METAL, "png"), &|x, y| {
            let (m, s) = (if x < 32 { 255 } else { 0 }, if y < 16 { 204 } else { 51 });
            [m, 9, 9, s]
        });
        save(&file(&textures, OPEN, "png"), &|x, _| {
            [9, if x == 31 { 55 } else { 255 }, 9, 255]
        });
        let json = file(&textures, NORMAL, "json");
        let was = std::fs::read_to_string(&json).unwrap();
        let now = was.replace(
            "\"type\": \"default\",\n    \"wrap_u\"",
            &format!("\"type\": \"{normal_type}\",\n    \"wrap_u\""),
        );
        assert!(was != now || normal_type == "default");
        let now = now
            .replace("height\": 8", &format!("height\": {side}"))
            .replace("width\": 8", &format!("width\": {side}"));
        std::fs::write(&json, now).unwrap();
        let to = |guid: &str| {
            format!(
                "{{\n          \"file_id\": \"2800000\",\n          \"guid\": \"{guid}\",\n          \
                 \"type\": \"UnityEngine.Texture2D\"\n        }}"
            )
        };
        let material = file(
            &e.join("materials"),
            "d451ad532c6f96e6886542331d6ff432",
            "json",
        );
        let was = std::fs::read_to_string(&material).unwrap();
        let mut now = was.clone();
        for (field, value) in [
            ("normal_map\": null", to(NORMAL)),
            ("metallic_gloss_map\": null", to(METAL)),
            ("occlusion_map\": null", to(OPEN)),
            ("occlusion_strength\": 1", "0.5".into()),
            ("bump_scale\": 1", "1.5".into()),
            ("smoothness\": 0.5", "0.8".into()),
        ] {
            let key = field.split('"').next().unwrap();
            assert!(now.contains(&format!("\"{field}")), "{field}");
            now = now.replace(&format!("\"{field}"), &format!("\"{key}\": {value}"));
        }
        std::fs::write(&material, now).unwrap();
        let p = project(name);
        let o = import(&e, &p, &[]);
        assert!(o.status.success(), "{}", out(&o));
        p
    };

    let p = import_of("maps", "normal_map", 8);
    let t = text(&p, "assets/materials/casetextured.material.ron");
    let def = trino_scene::MaterialDef::from_ron(&t).unwrap();
    let maps = def.maps.clone().unwrap();
    assert_eq!(maps.normal, "sprites/packagepixel", "{t}");
    assert_eq!(maps.normal_scale, 1.5);
    assert_eq!(maps.orm, "sprites/sheetbig-spritesheet-s50-orm");
    // URP multiplies the map's smoothness by the slider's, and a metallic
    // map stands for the other slider.
    assert!(
        (maps.gloss - 0.8).abs() < 1.0 / 255.0 && maps.metal == 1.0,
        "{t}"
    );
    assert_eq!(def.gloss, 204, "what a console draws with");
    assert!(def.texture.is_some());
    let png = p.join("assets/shared/sprites/sheetbig-spritesheet-s50-orm.png");
    let (w, h, rgba) = trino_asset_pipeline::decode_png(&png).unwrap();
    assert_eq!((w, h), (64, 32));
    let at = |x: usize, y: usize| &rgba[(y * 64 + x) * 4..][..3];
    // Occlusion at half strength, roughness, metal.
    assert_eq!(at(0, 0), [255, 51, 255]);
    assert_eq!(at(63, 0), [155, 51, 0]);
    assert_eq!(at(0, 31), [255, 204, 255]);
    let manifest = text(&p, "assets/manifest.toml");
    for (name, kind) in [
        ("packagepixel", "normal"),
        ("sheetbig-spritesheet-s50-orm", "orm"),
    ] {
        let entry = format!("[sprites.{name}]\nfile = \"sprites/{name}.png\"\nkind = \"{kind}\"");
        assert!(manifest.contains(&entry), "{manifest}");
    }
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(!report.contains("normal_map"), "{report}");

    // A texture Unity itself would not read as directions.
    let p = import_of("maps-plain", "default", 8);
    let t = text(&p, "assets/materials/casetextured.material.ron");
    let maps = trino_scene::MaterialDef::from_ron(&t)
        .unwrap()
        .maps
        .unwrap();
    assert!(maps.normal.is_empty() && !maps.orm.is_empty(), "{t}");
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(
        report.contains("`packagepixel` is no normal map"),
        "{report}"
    );

    // Two texels a side hold no levels: written, the project would not bake.
    let p = import_of("maps-small", "normal_map", 2);
    let t = text(&p, "assets/materials/casetextured.material.ron");
    let maps = trino_scene::MaterialDef::from_ron(&t)
        .unwrap()
        .maps
        .unwrap();
    assert!(maps.normal.is_empty() && !maps.orm.is_empty(), "{t}");
    let report = text(&p, "assets/unity-import/report.txt");
    assert!(
        report.contains("`packagepixel` is 2x2") && report.contains("4 at least"),
        "{report}"
    );
}

#[test]
fn a_texture_clamped_both_ways_clamps_its_materials() {
    let clamped = |name: &str, wrap_v: &str| {
        let e = export_copy(name);
        for f in std::fs::read_dir(e.join("textures")).unwrap() {
            let f = f.unwrap().path();
            if f.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let was = std::fs::read_to_string(&f).unwrap();
            let now = was
                .replace("\"wrap_u\": \"repeat\"", "\"wrap_u\": \"clamp\"")
                .replace(
                    "\"wrap_v\": \"repeat\"",
                    &format!("\"wrap_v\": \"{wrap_v}\""),
                );
            std::fs::write(&f, now).unwrap();
        }
        let p = project(name);
        let o = import(&e, &p, &[]);
        assert!(o.status.success(), "{}", out(&o));
        let dir = p.join("assets/materials");
        let defs = std::fs::read_dir(dir).unwrap().map(|f| {
            let t = std::fs::read_to_string(f.unwrap().path()).unwrap();
            trino_scene::MaterialDef::from_ron(&t).unwrap()
        });
        let textured: Vec<_> = defs.filter(|d| d.texture.is_some()).collect();
        assert!(!textured.is_empty());
        let n = textured
            .iter()
            .filter(|d| d.wrap == trino_scene::WrapDef::Clamp);
        (n.count(), textured.len())
    };
    let (n, all) = clamped("wrap-both", "clamp");
    assert_eq!(n, all, "every textured material");
    // The engine has one mode for the two axes: one alone tiles.
    assert_eq!(clamped("wrap-one", "repeat").0, 0);
}

/// A manifest the import would leave unable to load is not written, and then
/// nothing else is.
#[test]
fn an_import_that_would_not_load_writes_nothing() {
    let first = project("clash-from");
    let done = import(&fixture(), &first, &[]);
    assert!(done.status.success(), "{}", out(&done));
    let manifest = text(&first, "assets/manifest.toml");
    let scene = manifest
        .lines()
        .find(|l| l.starts_with("[scenes."))
        .expect("the fixture has a scene");
    let second = project("clash-scene");
    std::fs::create_dir_all(second.join("assets")).unwrap();
    let mine = format!("version = 1\n\n{scene}\nfile = \"scenes/mine.scene.ron\"\n");
    std::fs::write(second.join("assets/manifest.toml"), mine).unwrap();
    let before = tree(&second);
    let done = import(&fixture(), &second, &[]);
    assert!(!done.status.success(), "{}", out(&done));
    assert!(out(&done).contains("would not load"), "{}", out(&done));
    assert!(tree(&second) == before, "nothing was written");
    std::fs::remove_dir_all(first).unwrap();
    std::fs::remove_dir_all(second).unwrap();
}
