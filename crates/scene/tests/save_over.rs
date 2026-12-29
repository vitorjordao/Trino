//! What a save keeps of a file somebody wrote by hand (`to_ron_over`, issue
//! #175, ADR 0092 §5): each comment stays with what it is about.

use trino_scene::{Entity, Prefab, Scene, lost_comments};

const YARD: &str = r#"// The yard, by hand.
(
    version: 11, name: "yard",
    entities: [ // three, for now
        // ---- the wall ----

        // about A
        (name: "A", tags: ["a"]), // after A
        // about B
        (name: "B",
         // where B is
         transform: (pos: (1.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))),
        /* about C */
        (name: "C", tags: [
            "x", // first
            "y",
        ]),
        // no more
    ],
)
"#;

fn yard() -> Scene {
    Scene::from_ron(YARD).unwrap()
}

/// `s` saved over `disk`: the scene asked for, and what of the file is gone.
fn save(s: &Scene, disk: &str) -> (String, Vec<String>) {
    let out = s.to_ron_over(disk);
    assert_eq!(Scene::from_ron(&out).as_ref(), Ok(s), "{out}");
    let lost = lost_comments(disk, &out);
    (out, lost)
}

/// The line before the one that has `what`.
fn over<'a>(text: &'a str, what: &str) -> &'a str {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| l.contains(what)).unwrap();
    lines[at - 1].trim()
}

#[test]
fn a_moved_entity_takes_its_comments() {
    let mut s = yard();
    let a = s.entities.remove(0);
    s.entities.push(a);
    let (out, lost) = save(&s, YARD);
    assert_eq!(lost, [""; 0]);
    assert_eq!(over(&out, r#"name: "A""#), "// about A");
    assert!(out.contains(r#"(name: "A", tags: ["a"]), // after A"#));
    assert_eq!(over(&out, r#"name: "B""#), "// about B");
    assert_eq!(over(&out, r#"name: "C""#), "/* about C */");
    assert!(out.contains("entities: [ // three, for now\n"), "{out}");
    // Only moved: the same lines in another order.
    let sorted = |t: &str| {
        let mut l: Vec<String> = t.lines().map(String::from).collect();
        l.sort();
        l
    };
    assert_eq!(sorted(&out), sorted(YARD));
    // And back, to the byte.
    assert_eq!(yard().to_ron_over(&out), YARD);
}

/// Every order of the three, with one of them edited too.
#[test]
fn every_order_keeps_each_comment_with_its_own() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for edited in 0..3 {
            let mut s = yard();
            s.entities[edited].transform.pos = [7.0, 8.0, 9.0];
            s.entities = order.map(|i| s.entities[i].clone()).to_vec();
            let (out, lost) = save(&s, YARD);
            assert_eq!(lost, [""; 0], "{order:?} {edited}\n{out}");
            for (name, want) in [
                ("A", "// about A"),
                ("B", "// about B"),
                ("C", "/* about C */"),
            ] {
                assert_eq!(over(&out, &format!("name: \"{name}\"")), want, "{out}");
            }
        }
    }
}

/// One entity gone and another made before the save: the new one is not the
/// old one under another name.
#[test]
fn a_new_entity_does_not_take_the_comment_of_one_that_went() {
    // At the end, where the list has the same length and one other name.
    let mut s = yard();
    s.entities[2] = Entity::new("D");
    let (out, lost) = save(&s, YARD);
    assert_eq!(lost, ["/* about C */", "// first"]);
    assert_eq!(over(&out, r#"name: "B""#), "// about B");
    // In the front: the heading is nobody's, and stays.
    let mut s = yard();
    s.entities.remove(0);
    s.entities.push(Entity::new("D"));
    let (out, lost) = save(&s, YARD);
    assert_eq!(lost, ["// about A", "// after A"]);
    assert!(out.contains("// ---- the wall ----"), "{out}");
    assert_eq!(over(&out, r#"name: "B""#), "// about B");
    // Under another name, and nothing else: it is the same one.
    let mut s = yard();
    s.entities[1].name = "gate".into();
    let (out, lost) = save(&s, YARD);
    assert_eq!(lost, [""; 0]);
    assert_eq!(over(&out, r#"name: "gate""#), "// about B");
    assert_eq!(out, YARD.replace(r#"name: "B""#, r#"name: "gate""#));
}

/// A comment with an empty line after it is about none of the items: it stays
/// when the one below goes, wherever the next one is (issue #333).
#[test]
fn a_heading_stays_when_the_next_one_is_on_the_same_line() {
    let of = |kids: &str| {
        format!("(version: 11, name: \"s\", entities: [(name: \"p\", children: [{kids}])])")
    };
    let saved = |disk: &str, gone: &[usize]| {
        let mut disk = disk.to_string();
        // One save for each, as somebody would.
        for i in gone {
            let mut s = Scene::from_ron(&disk).unwrap();
            s.entities[0].children.remove(*i);
            let (out, lost) = save(&s, &disk);
            assert_eq!(lost, [""; 0], "{out}");
            disk = out;
        }
        disk
    };
    let loose = "(name: \"c\"),\n// loose\n\n(name: \"d\")";
    // The last one goes, with the bracket right after it. (The list ends
    // without a comma, as it did.)
    assert_eq!(saved(&of(loose), &[1]), of("(name: \"c\")\n// loose\n"));
    // The next one is on the line of the one that goes.
    let next = format!("{loose}, (name: \"e\")");
    let kept = of("(name: \"c\"),\n// loose\n\n(name: \"e\")");
    assert_eq!(saved(&of(&next), &[1]), kept);
    // And over the next one in turn: it was no comment about that either.
    assert_eq!(saved(&of(&next), &[1, 1]), of("(name: \"c\")\n// loose\n"));
    // A comment between two brackets, on a line of its own, and in the front.
    let block = loose.replace("// loose", "/* loose */");
    let kept = of("(name: \"c\"),\n/* loose */\n\n(name: \"e\")");
    assert_eq!(saved(&of(&format!("{block}, (name: \"e\")")), &[1]), kept);
    let first = "\n  // loose\n\n  (name: \"c\"), (name: \"d\")\n";
    let kept = of("\n  // loose\n\n  (name: \"d\")\n");
    assert_eq!(saved(&of(first), &[0]), kept);
}

/// Two of the same name are told apart by what they hold.
#[test]
fn twins_that_change_places_keep_their_comments() {
    let disk = r#"(version: 11, name: "s", entities: [
    (name: "x", tags: ["one"]), // one
    (name: "x", tags: ["two"]), // two
])"#;
    let mut s = Scene::from_ron(disk).unwrap();
    s.entities.swap(0, 1);
    let (out, lost) = save(&s, disk);
    assert_eq!(lost, [""; 0]);
    assert!(
        out.contains(r#"(name: "x", tags: ["two"]), // two"#),
        "{out}"
    );
    s.entities.swap(0, 1);
    s.entities[0].visible = false;
    let (out, _) = save(&s, disk);
    assert!(
        out.contains(r#"(name: "x", tags: ["two"]), // two"#),
        "{out}"
    );
}

/// A field the file leaves out is written beside the others.
#[test]
fn a_field_left_out_is_added_alone() {
    let mut s = yard();
    s.entities[0].visible = false;
    s.environment.camera.fov = 33.0;
    let (out, lost) = save(&s, YARD);
    assert_eq!(lost, [""; 0]);
    let a = out.lines().find(|l| l.contains(r#"name: "A""#)).unwrap();
    assert!(
        a.contains("visible: false") && a.ends_with(", // after A"),
        "{a}"
    );
    assert!(a.contains(r#"tags: ["a"]"#), "{a}");
    assert!(out.contains("    environment: ("), "{out}");
    // Every line of the file but A's is still there.
    for l in YARD.lines().filter(|l| !l.contains(r#"name: "A""#)) {
        assert!(out.lines().any(|o| o == l), "{l}\n{out}");
    }
    // Back to what it was: the fields are there now, with the old values.
    let (back, _) = save(&yard(), &out);
    assert!(back.contains("// about A"));
}

/// A component that goes takes its field, and its comment, with it.
#[test]
fn a_component_that_goes_leaves_the_rest() {
    let disk = r#"(version: 11, name: "s", entities: [
    (name: "lamp", // the lamp
     light: Some((kind: Point, color: (255, 0, 0), radius: 4.0)), // red
     tags: ["t"]), // on
])"#;
    let mut s = Scene::from_ron(disk).unwrap();
    s.entities[0].light = None;
    let (out, lost) = save(&s, disk);
    assert_eq!(lost, ["// red"]);
    assert_eq!(out.lines().count(), disk.lines().count() - 1, "{out}");
}

/// Lists on one line, comments that end the line, brackets with nothing.
#[test]
fn awkward_layouts_still_save_in_place() {
    for disk in [
        r#"(version: 11, name: "s", entities: [(name: "A"), (name: "B" /* b */), (name: "C") /* c */])"#,
        "(version: 11, name: \"s\", entities: [(name: \"A\"), (name: \"B\"), (name: \"C\") // c\n])",
        "(version: 11, name: \"s\", entities: [(name: \"A\"), // a\n (name: \"B\"),(name: \"C\"), // c\n])",
        "(version: 11, name: \"s\", entities: [\n(name: \"A\") // a\n, (name: \"B\")\n,\n\n// c\n(name: \"C\")])",
        "(version: 11, name: \"s\", entities: [(name: \"A\",),(name: \"B\",),(name: \"C\", // c\n)])",
    ] {
        let s = Scene::from_ron(disk).unwrap();
        for order in [vec![2, 1, 0], vec![1, 2, 0], vec![0, 2, 1]] {
            let mut t = s.clone();
            t.entities = order.iter().map(|i| s.entities[*i].clone()).collect();
            t.entities.insert(1, Entity::new("N"));
            t.entities[0].visible = false;
            let (out, lost) = save(&t, disk);
            assert_eq!(lost, [""; 0], "{disk}\n{out}");
        }
        for gone in 0..3 {
            let mut t = s.clone();
            t.entities.remove(gone);
            save(&t, disk);
        }
        let mut t = s.clone();
        t.entities.clear();
        save(&t, disk);
    }
    let disk = "(version: 11, name: \"s\", entities: [ // none yet\n])";
    let mut s = Scene::from_ron(disk).unwrap();
    s.entities.push(Entity::new("A"));
    let (_, lost) = save(&s, disk);
    assert_eq!(lost, [""; 0]);
}

/// A file from before this version keeps its text: the number changes.
#[test]
fn an_older_file_changes_its_number_in_place() {
    for v in 2..=10 {
        let old = YARD.replace("version: 11", &format!("version: {v}"));
        assert_eq!(yard().to_ron_over(&old), YARD);
        let mut s = yard();
        s.entities[0].tags.clear();
        let (out, lost) = save(&s, &old);
        assert_eq!(lost, [""; 0]);
        assert!(out.contains("version: 11, name"), "{out}");
    }
    let disk = "(version: 8, // eight\n root: (name: \"r\", // the root\n))";
    let mut p = Prefab::from_ron(disk).unwrap();
    p.root.visible = false;
    let out = p.to_ron_over(disk);
    assert_eq!(Prefab::from_ron(&out).unwrap(), p);
    assert!(out.starts_with("(version: 9, // eight\n"), "{out}");
    assert_eq!(lost_comments(disk, &out), [""; 0]);
}

/// New text ends its lines as the file does.
#[test]
fn new_lines_end_as_the_files_do() {
    let disk = YARD.replace('\n', "\r\n");
    let mut s = Scene::from_ron(&disk).unwrap();
    s.entities.rotate_left(1);
    s.entities.push(Entity::new("D"));
    s.environment.camera.fov = 33.0;
    s.entities[0].transform.rot = [1.0, 2.0, 3.0];
    let (out, lost) = save(&s, &disk);
    assert_eq!(lost, [""; 0]);
    assert!(out.matches('\n').count() > disk.matches('\n').count());
    assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
}

#[test]
fn a_comment_is_not_what_a_text_says() {
    assert_eq!(
        lost_comments(
            "(a: \"// no\", /* yes /* in */ */ b: 'x') // z\n// z",
            "// z"
        ),
        ["/* yes /* in */ */", "// z"]
    );
}

/// `ron` writes the variant `None` of an enum as `r#None` (issue #327's
/// review): a scene with `post` and no tonemap was written whole, and lost
/// every comment.
#[test]
fn a_raw_identifier_is_a_word() {
    let text = YARD.replace(
        "    entities: [",
        "    environment: (post: Some((exposure: 1.5))), // as dusk\n    entities: [",
    );
    let mut s = Scene::from_ron(&text).unwrap();
    assert!(s.to_ron().contains("r#None"), "{}", s.to_ron());
    s.entities[1].transform.pos[0] = 2.0;
    let (out, lost) = save(&s, &text);
    assert_eq!(lost, [""; 0]);
    assert_eq!(out, text.replace("pos: (1.0,", "pos: (2.0,"));
    // Written in the file itself too.
    let text = text.replace("exposure: 1.5", "tonemap: r#None, exposure: 1.5");
    let (out, lost) = save(&s, &text);
    assert_eq!(lost, [""; 0]);
    assert_eq!(out, text.replace("pos: (1.0,", "pos: (2.0,"));
}

/// A file that says which of RON's extensions it uses keeps saying so, and
/// its comments.
#[test]
fn a_file_with_extensions_saves_in_place() {
    let text = format!("// by hand\n#![enable(implicit_some)]\n{YARD}").replace(
        "    entities: [",
        "    environment: (post: (exposure: 1.5)),\n    entities: [",
    );
    let mut s = Scene::from_ron(&text).unwrap();
    assert!(s.environment.post.is_some());
    s.entities[1].transform.pos[0] = 2.0;
    let (out, lost) = save(&s, &text);
    assert_eq!(lost, [""; 0]);
    assert_eq!(out, text.replace("pos: (1.0,", "pos: (2.0,"));
}

/// Every scene the engine has: one entity moved is a few lines changed.
#[test]
fn the_engines_own_scenes_save_in_place() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes");
    let mut seen = 0;
    for file in std::fs::read_dir(dir).unwrap().flatten() {
        let name = file.file_name().into_string().unwrap();
        if !name.ends_with(".scene.ron") {
            continue;
        }
        let text = std::fs::read_to_string(file.path()).unwrap();
        let mut s = Scene::from_ron(&text).unwrap();
        s.entities[0].transform.pos[0] += 1.0;
        let (out, lost) = save(&s, &text);
        assert_eq!(lost, [""; 0], "{name}");
        let had: std::collections::HashSet<&str> = text.lines().collect();
        let new = out.lines().filter(|l| !had.contains(l)).count();
        // (A whole `transform`, when it had none, is five.)
        assert!(new <= 5, "{name}: {new} new lines");
        seen += 1;
    }
    assert!(seen > 5, "{seen} scenes");
}

/// Every scene and prefab the engine has, saved with no edit (issue #337): the
/// file keeps its bytes, and one from before the version that every scene is
/// written with (11, and 9 for a prefab) has that number instead of its own.
#[test]
fn a_file_nobody_edited_changes_its_old_number_and_nothing_else() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Each file's name, its text, and that text from version `base` up.
    let files = |dir: &str, end: &str, base: u32| -> Vec<[String; 3]> {
        let all = std::fs::read_dir(root.join(dir)).unwrap().flatten();
        let ours = all.filter(|f| f.file_name().to_string_lossy().ends_with(end));
        let read = |f: std::fs::DirEntry| {
            let text = std::fs::read_to_string(f.path()).unwrap();
            let (before, rest) = text.split_once("version: ").unwrap();
            let (number, after) = rest.split_once(',').unwrap();
            let number = number.parse::<u32>().unwrap().max(base);
            let want = format!("{before}version: {number},{after}");
            [f.file_name().into_string().unwrap(), text, want]
        };
        ours.map(read).collect()
    };
    let scenes = files("scenes", ".scene.ron", 11);
    let prefabs = files("prefabs", ".prefab.ron", 9);
    assert!(scenes.len() > 5 && prefabs.len() > 1);
    assert!(scenes.iter().any(|[_, text, want]| text != want));
    assert!(scenes.iter().any(|[_, text, want]| text == want));
    for [name, text, want] in scenes {
        let saved = Scene::from_ron(&text).unwrap().to_ron_over(&text);
        assert!(saved == want, "{name}: {saved}");
    }
    for [name, text, want] in prefabs {
        let saved = Prefab::from_ron(&text).unwrap().to_ron_over(&text);
        assert!(saved == want, "{name}: {saved}");
    }
}
