//! A level in several files (issue #337, ADR 0105): the same bake as in one,
//! each file written with what is its own, and what a part may not be.

use std::path::{Path, PathBuf};

use trino_scene::level::{Level, part_file, part_name_problem, places, without_parts};
use trino_scene::{
    Entity, Library, Prefab, Resolved, SCENE_VERSION, Scene, Target, bake, codegen, resolve_for,
    resolve_without_into,
};

fn repo(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(file)
}

fn write(root: &Path, file: &str, text: &str) -> PathBuf {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

/// `scene` in `dir/level.scene.ron` and three parts, cut between its roots.
fn split(scene: &Scene, dir: &Path) -> PathBuf {
    let roots = &scene.entities;
    let cut = |k: usize| roots.len() * k / 4;
    let mut own = scene.clone();
    own.entities.truncate(cut(1));
    own.requires.truncate(1);
    own.parts = vec!["north".into(), "far/south".into(), "far/east".into()];
    for (k, name) in own.parts.iter().enumerate() {
        let mut part = Scene::new(name.rsplit('/').next().unwrap());
        part.entities = roots[cut(k + 1)..cut(k + 2)].to_vec();
        part.requires = scene.requires.clone();
        // A part's own light is for when it is alone.
        part.environment.clear = [9, 9, 9];
        write(dir, &format!("{name}.scene.ron"), &part.to_ron());
    }
    write(dir, "level.scene.ron", &own.to_ron())
}

/// A door that names a lever of another file, a light, a prefab, two blocks.
const VALLEY: &str = r#"(version: 13, name: "valley", requires: ["boot", "valley"], entities: [
    (name: "door", props: Some((kind: "door", fields: [
        (key: "lever", value: Entity("yard/lever")),
        (key: "lamp", value: Entity("post/post/bulb")),
    ]))),
    (name: "lamp", light: Some((kind: Point, color: (255, 200, 90), radius: 4.0))),
    (name: "yard", children: [(name: "lever", blocks: [
        (kind: "lever", fields: [(key: "door", value: Entity("door"))]),
        (kind: "noise", enabled: false, fields: []),
    ])]),
    (name: "post", prefab: Some((path: "prefabs/post"))),
    (name: "rock", model: Some((path: "models/rock"))),
    (name: "wall", collider: Some((shape: Box(size: (1.0, 2.0, 0.5))))),
])"#;

const POST: &str = r#"(version: 9, root: (name: "post", children: [
    (name: "bulb", light: Some((kind: Point, color: (255, 255, 255), radius: 2.0))),
]))"#;

const TARGETS: [Target; 6] = [
    Target::Pc,
    Target::Web,
    Target::N64,
    Target::N64Expanded,
    Target::N3ds,
    Target::N3dsNew,
];

#[test]
fn a_level_in_four_files_bakes_and_exports_as_in_one() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "prefabs/post.prefab.ron", POST);
    let valley = Library::load(tmp.path());
    assert_eq!(valley.errors, [] as [String; 0]);
    let engine = Library::load(&repo(""));
    let mut scenes = vec![(Scene::from_ron(VALLEY).unwrap(), &valley)];
    for name in ["showcase", "lanterns", "camp", "physics_playground"] {
        let scene = Scene::load(&repo(&format!("scenes/{name}.scene.ron"))).unwrap();
        assert!(scene.entities.len() >= 4, "{name}");
        scenes.push((scene, &engine));
    }
    for (one, lib) in scenes {
        let dir = tmp.path().join("scenes").join(&one.name);
        let file = split(&one, &dir);
        let level = Scene::load(&file).unwrap();
        assert_eq!(level, one, "{}", one.name);
        for t in TARGETS {
            let (four, warnings) = bake::to_tscn_for(&level, lib, t);
            assert_eq!(
                four,
                bake::to_tscn_for(&one, lib, t).0,
                "{} {t:?}",
                one.name
            );
            assert_eq!(warnings, bake::to_tscn_for(&one, lib, t).1);
            let code = codegen::to_rust_for(&level, lib, t);
            assert_eq!(
                code,
                codegen::to_rust_for(&one, lib, t),
                "{} {t:?}",
                one.name
            );
        }
    }
    // (The references across files are there, not only equally broken.)
    let level = Scene::load(&tmp.path().join("scenes/valley/level.scene.ron")).unwrap();
    let r = resolve_for(&level, &valley, 0.0, Target::Pc);
    assert_eq!(r.warnings, [] as [String; 0]);
}

#[test]
fn only_the_file_of_what_changed_has_another_text() {
    let tmp = tempfile::tempdir().unwrap();
    let file = split(&Scene::from_ron(VALLEY).unwrap(), tmp.path());
    // As a person wrote it: a comment, another layout.
    let north = part_file(&file, "north");
    let text = "// The yard.\n(version: 13, name: \"north\", requires: [\"boot\", \"cold\"],\n  \
                entities: [(name: \"lamp\"), (name: \"yard\", tags: [\"a\"]), ],\n)\n";
    std::fs::write(&north, text).unwrap();

    let mut level = Level::load(&file).unwrap();
    let names = |s: &Scene| {
        s.entities
            .iter()
            .map(|e| e.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&level.scene),
        ["door", "lamp", "yard", "post", "rock", "wall"]
    );
    let owners: Vec<u16> = level.scene.entities.iter().map(|e| e.part).collect();
    assert_eq!(owners, [0, 1, 1, 2, 3, 3]);
    assert_eq!(level.files(&file)[1], north);
    assert_eq!(level.files(&file).len(), 4);

    let texts = |l: &Level| -> Vec<String> {
        let own = l
            .scene
            .to_ron_over(&std::fs::read_to_string(&file).unwrap());
        let parts = l.parts.iter().enumerate();
        let parts = parts.map(|(i, p)| p.new_text(&l.scene, i).unwrap_or(p.text.clone()));
        std::iter::once(own).chain(parts).collect()
    };
    let disk: Vec<String> = level
        .files(&file)
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect();
    assert_eq!(texts(&level), disk, "nothing edited, nothing written");
    assert_eq!(level.part(0).requires, ["boot", "cold"]);

    // One entity of one part.
    level.scene.entities[2].tags.push("b".into());
    let new = texts(&level);
    // (With the lowest version that holds it, as any scene saved.)
    let edited = text.replace("[\"a\"]", "[\"a\", \"b\"]");
    assert_eq!(new[1], edited.replace("version: 13", "version: 11"));
    let written = level.parts.iter().enumerate();
    let written = written.map(|(i, p)| p.new_text(&level.scene, i).is_some());
    assert_eq!(written.collect::<Vec<_>>(), [true, false, false]);
    assert_eq!([&new[0], &new[2], &new[3]], [&disk[0], &disk[2], &disk[3]]);

    // A root given to another file: out of one, into the other.
    level.scene.entities[2].part = 0;
    let new = texts(&level);
    assert!(!new[1].contains("\"yard\"") && new[1].contains("// The yard."));
    let own = Scene::from_ron(&new[0]).unwrap();
    assert_eq!(names(&own), ["door", "yard"]);
    assert_eq!(own.parts, level.scene.parts);
    assert_eq!([&new[2], &new[3]], [&disk[2], &disk[3]]);
    // Where each is in its file, and the level its files would load as.
    assert_eq!(
        places(&level.scene),
        [(0, 0), (1, 0), (0, 1), (2, 0), (3, 0), (3, 1)]
    );
    for (f, t) in level.files(&file).iter().zip(&new) {
        std::fs::write(f, t).unwrap();
    }
    assert_eq!(Scene::load(&file).unwrap(), level.flat());
}

#[test]
fn a_scene_with_no_parts_is_written_as_it_was() {
    let scene = Scene::from_ron(VALLEY).unwrap();
    assert!(!scene.to_ron().contains("parts"));
    assert_eq!(scene.file_version(), 13);
    let mut level = scene.clone();
    level.parts.push("north".into());
    assert_eq!(level.file_version(), 17);
    assert!(level.to_ron().starts_with("(\n    version: 17,"));
    assert_eq!(SCENE_VERSION, 17);
    assert_eq!(Scene::from_ron(&level.to_ron()).unwrap(), level);
    // Taken out again, it is the file an older engine reads.
    assert_eq!(scene.to_ron_over(&level.to_ron()), scene.to_ron());

    // Whose an entity is stays in memory, below a root too.
    let mut held = scene.clone();
    held.entities[2].children[0].part = 2;
    assert_eq!(held.to_ron(), scene.to_ron());
    assert_eq!(held.to_ron_over(VALLEY), VALLEY);
}

#[test]
fn a_part_that_cannot_be_one_says_why_and_the_rest_opens() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "ok.scene.ron", &{
        let mut s = Scene::new("ok");
        s.entities.push(Entity::new("rock"));
        s.to_ron()
    });
    let nest = r#"(version: 17, name: "nest", parts: ["ok"], entities: [])"#;
    write(tmp.path(), "nest.scene.ron", nest);
    write(tmp.path(), "bad.scene.ron", "(version: 13, name: ");
    let level = |part: &str| {
        let text = format!(
            "(version: 17, name: \"l\", parts: [\"ok\", {part:?}], entities: [(name: \"own\")])"
        );
        write(tmp.path(), "l.scene.ron", &text)
    };
    for (part, why) in [
        ("gone", "cannot read"),
        ("bad", "scene parse error"),
        ("nest", "has parts of its own"),
        ("ok", "in the list twice"),
        ("l", "not a part of itself"),
        ("../ok", "in the level's folder or below it"),
        ("ok.scene.ron", "without the extension, \"ok\""),
    ] {
        let file = level(part);
        let e = Scene::load(&file).unwrap_err();
        assert!(
            e.contains(why) && e.contains(&format!("part `{part}`")),
            "{part}: {e}"
        );
        assert!(e.starts_with(&file.display().to_string()), "{e}");
        let open = Level::open(&file, &std::fs::read_to_string(&file).unwrap()).unwrap();
        let broken = open.parts[1].broken.as_ref().unwrap();
        assert!(e.ends_with(broken) && broken.starts_with("part `"), "{e}");
        assert_eq!(open.parts[0].broken, None);
        assert_eq!(open.parts[1].new_text(&open.scene, 1), None, "left alone");
        assert_eq!(open.scene.entities.len(), 2, "{part}");
    }
    for bad in ["", "/a", "a//b", "a/", "./a", "a/../b", "a\\b", ".."] {
        assert!(part_name_problem(bad).is_some(), "{bad:?}");
    }
    for good in ["north", "valley/north", "a.b/c-1", "nörd ost"] {
        assert_eq!(part_name_problem(good), None);
    }
}

#[test]
fn an_entity_remade_stays_in_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    let file = split(&Scene::from_ron(VALLEY).unwrap(), tmp.path());
    write(tmp.path(), "prefabs/post.prefab.ron", POST);
    let mut lib = Library::load(tmp.path());
    let mut scene = Level::load(&file).unwrap().scene;
    let yard = lib.make_prefab(&mut scene, &[2], "prefabs/yard").unwrap();
    assert_eq!(scene.entities[2].part, 1);
    assert_eq!(Prefab::from_ron(&yard.to_ron()).unwrap(), yard);
    assert_eq!(yard.root.part, 0, "a prefab is in no level");
    let rock = scene.entities[4].name.clone();
    lib.replace_with(&mut scene, &[vec![4]], "prefabs/post", true)
        .unwrap();
    assert_eq!(
        (&scene.entities[4].name, scene.entities[4].part),
        (&rock, 3)
    );
    lib.unpack(&mut scene, &[3]).unwrap();
    assert_eq!(scene.entities[3].part, 2);
}

#[test]
fn a_tool_goes_through_a_level_once() {
    let tmp = tempfile::tempdir().unwrap();
    let level = split(&Scene::from_ron(VALLEY).unwrap(), tmp.path());
    let alone = write(tmp.path(), "alone.scene.ron", &Scene::new("parts").to_ron());
    let broken = write(tmp.path(), "broken.scene.ron", "parts: (");
    let mut files = vec![alone.clone(), broken.clone(), level.clone()];
    for p in ["north", "far/south", "far/east"] {
        files.push(part_file(&level, p));
    }
    assert_eq!(without_parts(files), [alone, broken, level]);
}

/// What names an entity of a part put away has nothing to point at, and that
/// is no mistake; a name nobody has still is one.
#[test]
fn what_names_a_part_put_away_is_no_mistake() {
    let mut scene = Scene::from_ron(
        r#"(version: 16, name: "house", entities: [
            (name: "hall", vis: Some(Cell(size: (4.0, 3.0, 4.0))), children: [(name: "lamp")]),
            (name: "yard", vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
            (name: "door", vis: Some(Portal(size: (0.4, 3.0, 2.0), a: "hall", b: "yard"))),
            (name: "switch", props: Some((kind: "switch", fields: [
                (key: "lights", value: Entity("hall/lamp")),
                (key: "opens", value: Entity("gate")),
            ]))),
        ])"#,
    )
    .unwrap();
    scene.entities[0].part = 1;
    let lib = Library::default();
    let warnings = |away: &[u16]| {
        let mut out = Resolved::default();
        resolve_without_into(&mut out, &scene, &lib, 0.0, Target::Pc, away);
        assert_eq!(out.items.iter().any(|i| i.name == "hall"), away.is_empty());
        out.warnings
    };
    let whole = warnings(&[]);
    assert_eq!(whole.len(), 1, "{whole:#?}");
    assert!(whole[0].contains("`gate`"), "{whole:#?}");
    assert_eq!(warnings(&[1]), whole);
    // With the other away the names are looked for.
    scene.entities[0].part = 0;
    scene.entities[1].part = 1;
    let mut out = Resolved::default();
    resolve_without_into(&mut out, &scene, &lib, 0.0, Target::Pc, &[1]);
    assert_eq!(out.warnings, whole);
}
