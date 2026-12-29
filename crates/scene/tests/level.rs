//! A level in several files (issue #337, ADR 0105): the same bake as in one,
//! each file written with what is its own, and what a part may not be.

use std::path::{Path, PathBuf};

use trino_scene::clip::{Clip, Refs};
use trino_scene::level::{
    Level, listed_parts, part_file, part_name_problem, parts_of, places, real_file, real_files,
    without_parts,
};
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
    for bad in [
        "", "/a", "a//b", "a/", "./a", "a/./b", "a/../b", "a\\b", "..",
    ] {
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
    // Worked on as entities and closed, or refused: where it is, also when it
    // was given to another file meanwhile.
    let own_tag = |s: &mut Scene| s.entities[3].children[0].tags.push("own".into());
    for (part, refused) in [(2, false), (1, false), (3, true), (2, true)] {
        let opened = lib.open_instance(&mut scene, &[3]).unwrap();
        scene.entities[3].part = part;
        if refused {
            own_tag(&mut scene);
        }
        let closed = lib.close_instance(&mut scene, &opened);
        assert_eq!(closed.is_err(), refused, "{closed:?}");
        let post = &scene.entities[3];
        assert_eq!((post.part, post.prefab.is_some()), (part, true));
    }
    // A copy made of it while it was open is not taken for it.
    let opened = lib.open_instance(&mut scene, &[3]).unwrap();
    scene.duplicate(&[vec![3]], Refs::Scene, &lib, |_| ());
    scene.entities[3].part = 1;
    lib.close_instance(&mut scene, &opened).unwrap();
    assert!(scene.entities[3].prefab.is_some() && scene.entities[4].prefab.is_none());
    scene.entities[3].part = 2;
    lib.unpack(&mut scene, &[3]).unwrap();
    assert_eq!(scene.entities[3].part, 2);
}

/// Issue #333's moves and copies in a level: a root is in the file it was in,
/// a child that becomes one stays in its root's, and only roots say a file.
#[test]
fn what_moves_and_what_is_copied_is_in_one_file() {
    let tmp = tempfile::tempdir().unwrap();
    let file = split(&Scene::from_ron(VALLEY).unwrap(), tmp.path());
    let lib = Library::default();
    let level = || Level::load(&file).unwrap();
    // The roots, each with its file, after an edit; and the level is that when
    // its files are read again.
    let after = |edit: &dyn Fn(&mut Scene)| -> String {
        let mut level = level();
        edit(&mut level.scene);
        level
            .scene
            .walk(|p, e| assert!(p.len() == 1 || e.part == 0, "{p:?}"));
        let other = tempfile::tempdir().unwrap();
        let own = write(other.path(), "level.scene.ron", &level.scene.to_ron());
        for (i, name) in level.scene.parts.iter().enumerate() {
            let part = format!("{name}.scene.ron");
            write(other.path(), &part, &level.part(i).to_ron());
        }
        let roots = level.scene.entities.iter();
        let roots: Vec<String> = roots.map(|e| format!("{}:{}", e.name, e.part)).collect();
        assert_eq!(Scene::load(&own).unwrap(), level.flat());
        roots.join(" ")
    };
    let is = |want: &str, edit: &dyn Fn(&mut Scene)| assert_eq!(after(edit), want);
    let all = "door:0 lamp:1 yard:1 post:2 rock:3 wall:3";
    is(all, &|_| ());

    // Among the roots, out of one, and under one of another file.
    is("lamp:1 door:0 wall:3 yard:1 post:2 rock:3", &|s| {
        s.move_to(&[vec![5], vec![0]], None, 2).unwrap();
    });
    is("lever:1 door:0 lamp:1 yard:1 post:2 rock:3 wall:3", &|s| {
        s.move_to(&[vec![2, 0], vec![9]], None, 0).unwrap();
    });
    is("lever:1 door:0 lamp:1 yard:1 post:2 rock:3 wall:3", &|s| {
        s.move_to(&[vec![0, 9], vec![2, 0]], None, 0).unwrap();
    });
    is(&format!("{all} lever:1"), &|s| {
        assert_eq!(s.reparent(&[2, 0], None), Some(vec![6]));
    });
    is("lamp:1 yard:1 post:2 wall:3", &|s| {
        s.move_to(&[vec![4], vec![0]], Some(&[2]), 0).unwrap();
    });
    is(all, &|s| {
        let rock = s.entities[4].clone();
        s.insert(Some(&[0]), rock).unwrap();
    });
    // In and out again: in the file of the one it was under.
    is("door:0 lamp:1 yard:1 post:2 wall:3 rock:1", &|s| {
        let at = s.reparent(&[4], Some(&[2])).unwrap();
        s.reparent(&at, None).unwrap();
    });

    // Beside its own, in its own's file.
    is(
        "door:0 lamp:1 yard:1 post:2 post-2:2 rock:3 rock-2:3 wall:3",
        &|s| {
            let of = [vec![4], vec![3], vec![2, 0]];
            s.duplicate(&of, Refs::Scene, &lib, |_| ());
        },
    );
    // A copy is its text, which has no file: at the root of the level it is
    // the level's own, or where a tool says.
    let rock = Clip::of(&level().scene, &[vec![4]], Refs::Scene, &lib);
    assert_eq!(Clip::from_ron(&rock.to_ron()).unwrap(), rock);
    is(&format!("{all} rock-2:0"), &|s| {
        rock.clone().paste(s, None, 9, Refs::Scene, &lib).unwrap();
    });
    let mut to = rock.clone();
    to.entities[0].part = 2;
    is(&format!("{all} rock-2:2"), &|s| {
        to.clone().paste(s, None, 9, Refs::Scene, &lib).unwrap();
    });
    is(all, &|s| {
        to.clone()
            .paste(s, Some(&[2]), 9, Refs::Scene, &lib)
            .unwrap();
    });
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

/// A level another file lists as a part is still a level: its own entities and
/// its parts' are in no other, so a tool goes to it.
#[test]
fn a_level_listed_as_a_part_is_not_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let level = |name: &str, parts: &str| {
        let text = format!(r#"(version: 17, name: "{name}", parts: [{parts}], entities: [])"#);
        write(root, &format!("{name}.scene.ron"), &text)
    };
    let whole = level("whole", r#""inner", "../out", "leaf""#);
    let inner = level("inner", r#""deep""#);
    let plain = r#"(version: 11, name: "p", entities: [])"#;
    let deep = write(root, "deep.scene.ron", plain);
    let leaf = write(root, "leaf.scene.ron", plain);
    let files = vec![deep.clone(), inner.clone(), leaf.clone(), whole.clone()];
    // A name that is no part's names no file.
    let parts = [
        (inner.clone(), vec![deep]),
        (whole.clone(), vec![inner.clone(), leaf]),
    ];
    assert_eq!(parts_of(&files), parts);
    assert_eq!(without_parts(files), [inner, whole]);
}

/// One file under two names is there once, or its entities would be twice.
#[cfg(unix)]
#[test]
fn a_part_is_the_file_and_not_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text =
        r#"(version: 17, name: "l", parts: ["a", "same", "self"], entities: [(name: "own")])"#;
    let level = write(root, "l.scene.ron", text);
    write(
        root,
        "a.scene.ron",
        r#"(version: 11, name: "a", entities: [(name: "one")])"#,
    );
    std::os::unix::fs::symlink("a.scene.ron", root.join("same.scene.ron")).unwrap();
    std::os::unix::fs::symlink("l.scene.ron", root.join("self.scene.ron")).unwrap();
    let open = Level::open(&level, text).unwrap();
    assert_eq!(open.scene.entities.len(), 2);
    let why = |i: usize| open.parts[i].broken.clone().unwrap_or_default();
    assert_eq!(why(0), "");
    assert_eq!(why(1), "part `same`: it is in the list twice");
    assert_eq!(why(2), "part `self`: a level is not a part of itself");
}

/// Whose a root is fits 16 bits: a level past it says so and keeps the others.
#[test]
fn a_level_has_no_more_parts_than_it_can_number() {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = Scene::new("l");
    scene.parts = (0..=65_535).map(|i| format!("p{i}")).collect();
    let last = r#"(version: 11, name: "p", entities: [(name: "last")])"#;
    write(dir.path(), "p65534.scene.ron", last);
    write(dir.path(), "p65535.scene.ron", last);
    let open = Level::open(&dir.path().join("l.scene.ron"), &scene.to_ron()).unwrap();
    assert_eq!(open.parts[65_534].broken, None);
    assert_eq!(open.scene.entities[0].part, 65_535);
    assert_eq!(open.scene.entities.len(), 1);
    let why = open.parts[65_535].broken.as_ref().unwrap();
    assert_eq!(why, "part `p65535`: too many parts");
}

/// The level's own file keeps everything it says besides its roots.
#[test]
fn the_own_file_of_a_level_keeps_its_environment() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "a.scene.ron",
        r#"(version: 11, name: "a", requires: ["boot", "a"], entities: [(name: "one")])"#,
    );
    let mut own = Scene::new("l");
    own.parts = vec!["a".into()];
    own.requires = vec!["boot".into(), "l".into()];
    own.environment.clear = [1, 2, 3];
    own.environment.camera.eye = [4.0, 5.0, 6.0];
    let level = write(dir.path(), "l.scene.ron", &own.to_ron());
    let open = Level::load(&level).unwrap().scene;
    assert_eq!(open.entities.len(), 1);
    assert_eq!(open.to_ron(), own.to_ron());
}

/// A level with a mistake in its text lists its parts still, wherever the
/// mistake is: a tool does not take them for scenes of their own.
#[test]
fn a_level_with_a_mistake_in_it_has_its_parts() {
    let good = r#"(
    version: 17,
    name: "valley", // parts: ["old"],
    spare_parts: ["no"],
    parts: ["north", "valley/river"],
    entities: [(name: "parts")],
)"#;
    let names = ["north", "valley/river"];
    for (what, was, is) in [
        ("no comma before", "[\"no\"],", "[\"no\"]"),
        ("no comma after", "river\"],", "river\"]"),
        ("no comma inside", "north\",", "north\""),
        ("no end of the file", "],\n)", ""),
    ] {
        let text = good.replace(was, is);
        assert!(Scene::from_ron(&text).is_err(), "{what}");
        assert_eq!(listed_parts(&text), names, "{what}");
    }
    assert!(Scene::from_ron(good).is_ok());
    assert_eq!(listed_parts(good), names);
    let none = [
        "",
        "parts",
        "(parts",
        "(parts: 3",
        "(name: \"parts\"",
        "(parts: [",
    ];
    for text in none {
        assert_eq!(listed_parts(text), [""; 0], "{text}");
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let level = write(root, "l.scene.ron", &good.replace("],", "]"));
    let plain = r#"(version: 11, name: "p", entities: [])"#;
    let north = write(root, "north.scene.ron", plain);
    let river = write(root, "valley/river.scene.ron", plain);
    let files = vec![level.clone(), north.clone(), river.clone()];
    assert_eq!(parts_of(&files), [(level.clone(), vec![north, river])]);
    assert_eq!(without_parts(files.clone()), std::slice::from_ref(&level));
    // Nor when it is not even text.
    let text = good.replace("(name: \"parts\")", "(name: \"\u{0}\")");
    let bytes = text.bytes().map(|b| if b == 0 { 0xff } else { b });
    std::fs::write(&level, bytes.collect::<Vec<u8>>()).unwrap();
    assert!(std::fs::read_to_string(&level).is_err());
    assert_eq!(without_parts(files), [level]);
}

/// Nor is a part lost when the mistake is in the list, or in what is around it:
/// what the text may name, and is there, is one. Only that: `old` is a scene
/// that the level's text has, and not as a part.
#[test]
fn a_mistake_in_the_list_itself_loses_no_part() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let files = ["level", "north", "valley/river", "old"];
    let files = files.map(|name| {
        let plain = r#"(version: 11, name: "p", entities: [])"#;
        write(root, &format!("{name}.scene.ron"), plain)
    });
    let [level, north, river, old] = files.clone();
    let whole = |body: &str| format!("(version: 17, {body}, entities: [(name: \"old\")])\n");
    let parts_in = |text: &str| {
        assert!(Scene::from_ron(text).is_err(), "{text}");
        write(root, "level.scene.ron", text);
        let mut all = parts_of(std::slice::from_ref(&level));
        assert_eq!(all.len(), 1, "{text}");
        all[0].1.sort();
        let whole = [level.clone(), old.clone()];
        assert_eq!(without_parts(files.to_vec()), whole, "{text}");
        (all.remove(0).1, listed_parts(text))
    };
    let parts = |body: &str| parts_in(&whole(body));
    let both = [north, river];
    let in_the_list = [
        r#"parts: ["north, "valley/river"]"#,
        r#"parts: [north", "valley/river"]"#,
        r#"parts: [north, "valley/river"]"#,
        r#"parts: ["north", "valley/river]"#,
        r#"parts: ["north" "valley/river]"#,
        r#"parts: ["nor"th", "valley/river"]"#,
        r#"parts: ("north", "valley/river")"#,
        r#"parts: ["north", "valley/river""#,
        r#"parts ["north", "valley/river"]"#,
        r#"parts = ["north", "valley/river"]"#,
        r#"parts: ["north /* or "old", */, "valley/river"]"#,
        "parts: [\"north, // not \"old\", nor the entities\n\"valley/river\"]",
        // Before it, and it hides the list: in a string, in a comment.
        r#"name: "the parts, parts: ["north", "valley/river"]"#,
        r#"name: "a, parts: ["north, "valley/river"]"#,
        r#"name: "a", /* parts: ["north", "valley/river"]"#,
        r#"environment: (parts: ["north", "valley/river"]"#,
    ];
    for body in in_the_list {
        assert_eq!(parts(body), (both.to_vec(), vec![]), "{body}");
    }
    // Around the whole scene.
    for before in ["\"", "/* "] {
        let text = whole(r#"parts: ["north", "valley/river"]"#);
        let text = format!("{before}{text}");
        assert_eq!(parts_in(&text), (both.to_vec(), vec![]), "{text}");
    }
    // Somewhere else, and the list is as it is written, whatever is beside it.
    let names = ["north", "valley/river"].map(str::to_string);
    for body in [
        r#"name: "a" parts: ["north", /* (or "old */ "valley/river"]"#,
        r#"name: "a" parts: ["north", "valley/river" /* " */]"#,
        r#"/* parts: ["old"] */ name: "a" parts: ["north", "valley/river"]"#,
        r#"/* /* a */ parts: ["old"] */ name: "a" parts: ["north", "valley/river"]"#,
        r#"name: "a//b" parts: ["north", "valley/river"]"#,
        r#"name: "\"parts\": [" parts: ["north", "valley/river"]"#,
        r#"name: "a"), parts: ["north", "valley/river"]"#,
        r##"name: r#"("# parts: ["north", "valley/river"]"##,
    ] {
        assert_eq!(parts(body), (both.to_vec(), names.to_vec()), "{body}");
    }
    // And a scene that is no level has none for a word of its text.
    for body in [
        r#"name: "the parts, "old""#,
        r#"name: "a, spare_parts: ["old"]"#,
        r#"name: "a" spare_parts: ["old"]"#,
        r#"/* parts: ["old"] */ name: "a" x: 1"#,
        "// parts: [\"old\"]\nname: \"a\" x: 1",
        "name: \"a, // parts: [\"old\"]\nx: 1",
        // In a string, or not a field of the scene itself.
        r#"name: "parts: [old]" x: 1"#,
        r#"name: "\"parts: [\"old\"]" x: 1"#,
        r##"name: r#"a", parts: ["old"], "b"# x: 1"##,
        r#"environment: (parts: ["old"]) x: 1"#,
        r#"entities: [(name: "a", parts: ["old"])] x: 1"#,
    ] {
        let text = whole(body);
        assert!(Scene::from_ron(&text).is_err(), "{body}");
        write(root, "level.scene.ron", &text);
        assert_eq!(parts_of(std::slice::from_ref(&level)), [], "{body}");
    }
}

/// A scene with no mistake in it lists what its reader has, whatever else its
/// text has that looks like a list.
#[test]
fn a_good_scene_has_the_parts_it_is_read_with() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = write(root, "old.scene.ron", &Scene::new("old").to_ron());
    for text in [
        r#"/* parts: ["old"] */ (version: 11, name: "a", entities: [])"#,
        // (What the format does not know is let through.)
        r#"(version: 11, name: "a", entities: [(name: "b", parts: ["old"])])"#,
    ] {
        assert_eq!(Scene::from_ron(text).unwrap().parts, [""; 0]);
        assert_eq!(listed_parts(text), [""; 0], "{text}");
        let files = vec![write(root, "a.scene.ron", text), old.clone()];
        assert_eq!(without_parts(files.clone()), files, "{text}");
    }
    // A name written in another way is the one its reader has.
    let text = r#"(version: 17, name: "a", parts: ["\u{6f}ld"], entities: [])"#;
    assert_eq!(listed_parts(text), ["old"]);
    let level = write(root, "a.scene.ron", text);
    assert_eq!(without_parts(vec![level.clone(), old]), [level]);
}

/// A part that is there and is no text is wrong itself, like one that does not
/// parse; the level's list is right.
#[test]
fn a_part_that_is_no_text_is_its_own_mistake() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = r#"(version: 17, name: "l", parts: ["a", "gone"], entities: [])"#;
    let level = write(root, "l.scene.ron", text);
    std::fs::write(root.join("a.scene.ron"), b"(name: \"\xff\")").unwrap();
    let open = Level::open(&level, text).unwrap();
    let why = open.parts[0].own_problem().unwrap();
    assert!(why.starts_with("cannot read: "), "{why}");
    assert_eq!(open.parts[1].own_problem(), None, "the list's");
}

/// A file that is not there is one file by all its names too: in its folder as
/// the disk has that.
#[test]
fn a_file_that_is_not_there_is_in_its_real_folder() {
    let here = std::fs::canonicalize(".").unwrap();
    assert_eq!(
        real_file(Path::new("gone.scene.ron")),
        here.join("gone.scene.ron")
    );
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    assert_eq!(real_file(&root.join("a/b/../gone")), root.join("a/gone"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("a/b", root.join("link")).unwrap();
        assert_eq!(real_file(&root.join("link/gone")), root.join("a/b/gone"));
    }
}

/// Two paths are one scene when all their files are: a link in another folder has
/// the parts that are there.
#[cfg(unix)]
#[test]
fn a_level_is_its_file_and_its_parts() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let text = r#"(version: 17, name: "l", parts: ["p"], entities: [])"#;
    let level = write(&root, "l.scene.ron", text);
    let part = write(&root, "p.scene.ron", &Scene::new("p").to_ron());
    let all = [level.clone(), part.clone()];
    symlink("l.scene.ron", root.join("beside.scene.ron")).unwrap();
    for name in ["l", "./l", "beside", "sub/../l"] {
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let path = root.join(format!("{name}.scene.ron"));
        assert_eq!(real_files(&path), all, "{name}");
    }
    symlink("../l.scene.ron", root.join("sub/l.scene.ron")).unwrap();
    let there = root.join("sub/p.scene.ron");
    let far = real_files(&root.join("sub/l.scene.ron"));
    assert_eq!(far, [level, there.clone()]);
    symlink("../p.scene.ron", there).unwrap();
    assert_eq!(real_files(&root.join("sub/l.scene.ron")), all);
    assert_eq!(real_files(&part), std::slice::from_ref(&part));
}
