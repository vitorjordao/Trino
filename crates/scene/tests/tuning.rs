//! Tuning tables (issue #184, ADR 0087): the file, its problems by line, the
//! blob against the reader, the schema, the diff.

use trino_core::tuning::{TTUN_HEADER, TuningError, TuningReader, fresh};
use trino_scene::tuning::{TuningDef, Value, check_table_name, diff, line_hashes, report};

const FILE: &str = r#"// Everything a table can hold.
(
    version: 4,
    types: (
        Enemy: (
            name: Text,
            speed: F32,
            health: I32,
            boss: Bool,
            home: Vec3,
            aim: Vec2,
            tint: Color,
            drops: List(Drop, 2), // a list of a type of the file
            grid: List(List(I32, 2), 3),
        ),
        Drop: (item: Text, chance: F32),
    ),
    tables: (
        grunt: Enemy(
            name: "a \"g\" // not a comment",
            speed: 2.5,
            health: -3,
            boss: false,
            home: (1, -2.5, 1e3),
            aim: (0.1, 0),
            tint: (1, 2, 3),
            drops: [(item: "coin", chance: 0.5), Drop(chance: 0.25, item: "é")],
            grid: [[1, 2], [3, 4], [5, 6]],
        ),
        brute: Enemy(
            name: "", speed: 1, health: 1_000, boss: true, home: (0, 0, 0), aim: (0, 0),
            tint: (9, 8, 7, 6), drops: [(item: "", chance: 0), (item: "", chance: 0)],
            grid: [[0, 0], [0, 0], [0, 0]],
        ),
    ),
)
"#;

fn def(text: &str) -> TuningDef {
    TuningDef::from_ron(text).unwrap_or_else(|p| panic!("{}", report("t.ron", &p)))
}

fn problems(text: &str) -> String {
    report("t.ron", &TuningDef::from_ron(text).expect_err("a bad file"))
}

/// `FILE` with `a` replaced by `b`, once.
fn edit(a: &str, b: &str) -> String {
    assert!(FILE.contains(a), "{a}");
    FILE.replacen(a, b, 1)
}

#[test]
fn a_file_reads_into_typed_values_and_is_ron() {
    ron::from_str::<serde::de::IgnoredAny>(FILE).expect("plain RON");
    let d = def(FILE);
    assert_eq!(d.version, 4);
    let flat = d.flat();
    let get = |k: &str| flat.iter().find(|(n, _)| n == k).unwrap().1.clone();
    assert_eq!(get("grunt.name"), r#""a \"g\" // not a comment""#);
    assert_eq!(get("grunt.health"), "-3");
    assert_eq!(get("grunt.home"), "(1.0, -2.5, 1000.0)");
    assert_eq!(get("grunt.tint"), "(1, 2, 3, 255)");
    // The fields are in the type's order, whatever the file's.
    assert_eq!(get("grunt.drops[1].item"), "\"é\"");
    assert_eq!(get("grunt.grid[2][0]"), "5");
    assert_eq!(get("brute.health"), "1000");
    assert_eq!(flat.len(), 2 * (7 + 4 + 6));
}

#[test]
fn every_problem_names_its_line() {
    // A field renamed: the unknown one at its line, the missing at its table's.
    let p = problems(&edit("            speed: 2.5", "            sped: 2.5"));
    assert!(
        p.contains("t.ron:19:16: missing field `speed` in `grunt`"),
        "{p}"
    );
    assert!(
        p.contains("t.ron:21:13: unknown field `sped` in `grunt`"),
        "{p}"
    );
    assert_eq!(p.lines().count(), 2, "{p}");
    for (a, b, want) in [
        (
            "health: -3",
            "health: 1.5",
            "t.ron:22:21: `grunt.health` is I32",
        ),
        (
            "health: -3",
            "health: 3000000000",
            "t.ron:22:21: `grunt.health` is I32",
        ),
        (
            "speed: 2.5",
            "speed: 1e99",
            "t.ron:21:20: `grunt.speed` is F32",
        ),
        (
            "speed: 2.5",
            "speed: 1e-60",
            "t.ron:21:20: `grunt.speed` is F32",
        ),
        (
            "item: Text",
            "it__em: Text",
            "`it__em` has two `_` in a row",
        ),
        (
            "speed: 2.5",
            "speed: \"2\"",
            "is F32 (a number an f32 can hold), not a text",
        ),
        (
            "boss: false",
            "boss: 0",
            "t.ron:23:19: `grunt.boss` is Bool",
        ),
        (
            "(1, -2.5, 1e3)",
            "(1, -2.5)",
            "t.ron:24:19: `grunt.home` is Vec3",
        ),
        (
            "tint: (1, 2, 3)",
            "tint: (1, 2, 300)",
            "t.ron:26:19: `grunt.tint` is Color",
        ),
        (
            "[3, 4], ",
            "",
            "t.ron:28:19: `grunt.grid` has 2 values and its type says 3",
        ),
        (
            "chance: 0.5",
            "chance: no",
            "t.ron:27:44: `grunt.drops[0].chance` is F32",
        ),
        (
            "speed: 2.5,",
            "speed: 2.5, speed: 3,",
            "t.ron:21:25: `speed` is here twice",
        ),
        (
            "brute: Enemy(",
            "brute: Enmy(",
            "t.ron:30:16: unknown type `Enmy`",
        ),
        (
            "brute: Enemy(",
            "grunt: Enemy(",
            "t.ron:30:9: `grunt` is here twice",
        ),
        (
            "brute: Enemy(",
            "type: Enemy(",
            "t.ron:30:9: `type` is a word of Rust's",
        ),
        (
            "version: 4",
            "version: 0",
            "t.ron:3:14: `version` is a whole number from 1",
        ),
        ("version: 4,", "", "t.ron:2:1: missing field `version`"),
        (
            "version: 4",
            "versoin: 4",
            "t.ron:3:5: unknown field `versoin`",
        ),
        (
            "speed: F32",
            "speed: F64",
            "t.ron:7:20: `F64` is not a type",
        ),
        ("I32, 2)", "I32, 0)", "a list's count is 1 to 1024"),
        (
            "chance: F32",
            "chance: List(Enemy, 1)",
            "t.ron:16:9: `Drop` contains itself",
        ),
        (
            "health: -3,",
            "health: -3",
            "t.ron:23:13: expected `,` or `)`, found `b`",
        ),
        (
            "name: \"\"",
            "name: \"",
            "t.ron:31:19: a text ends on its line",
        ),
    ] {
        let p = problems(&edit(a, b));
        assert!(p.contains(want), "{a} -> {b}:\n{p}\nwanted {want}");
    }
    assert!(problems("").contains("t.ron:1:1: expected a value, found the end"));
    assert!(problems("(version: 1, types: (), tables: ()) x").contains("after the file's end"));
    let deep = format!("(version: {}1", "[".repeat(5000));
    assert!(problems(&deep).contains("nested too deep"));
}

/// Read the payload the way the generated code does, by the file's types.
fn read_back(r: &mut TuningReader<'_>, v: &Value) -> Option<Value> {
    Some(match v {
        Value::Bool(_) => Value::Bool(r.bool()?),
        Value::I32(_) => Value::I32(r.i32()?),
        Value::F32(_) => Value::F32(r.f32()?),
        Value::Text(_) => Value::Text(r.text()?.to_string()),
        Value::Vec2(_) => r.vec2().map(|v| Value::Vec2([v.x, v.y]))?,
        Value::Vec3(_) => r.vec3().map(|v| Value::Vec3([v.x, v.y, v.z]))?,
        Value::Color(_) => r.color().map(|c| Value::Color([c.r, c.g, c.b, c.a]))?,
        Value::List(l) => Value::List(l.iter().map(|v| read_back(r, v)).collect::<Option<_>>()?),
        Value::Struct(n, f) => Value::Struct(
            n.clone(),
            f.iter()
                .map(|(k, v)| Some((k.clone(), read_back(r, v)?)))
                .collect::<Option<_>>()?,
        ),
    })
}

#[test]
fn a_blob_gives_the_values_back_or_nothing() {
    let d = def(FILE);
    let blob = d.to_blob();
    let (version, mut r) = TuningReader::open(&blob, d.schema()).unwrap();
    assert_eq!(version, 4);
    for (name, v) in &d.tables {
        assert_eq!(read_back(&mut r, v).as_ref(), Some(v), "{name}");
    }
    assert!(r.is_empty());

    // Every cut is refused at the door, and so is a byte to spare.
    for n in 0..blob.len() {
        assert!(
            TuningReader::open(&blob[..n], d.schema()).is_err(),
            "{n} bytes"
        );
    }
    let open = |b: &[u8], schema| TuningReader::open(b, schema).map(|_| ());
    let long = [&blob[..], &[0]].concat();
    assert_eq!(open(&long, d.schema()), Err(TuningError::Damaged));
    assert_eq!(open(&blob, d.schema() ^ 1), Err(TuningError::Schema));
    let mut other = blob.clone();
    other[4] = 2;
    assert_eq!(open(&other, d.schema()), Err(TuningError::Format));

    // A value that is not one of its type.
    let reader = |bytes: &[u8]| {
        let mut b = blob[..TTUN_HEADER].to_vec();
        b[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        b.extend(bytes);
        b
    };
    let read = |b: &[u8], f: &dyn Fn(&mut TuningReader<'_>) -> bool| {
        f(&mut TuningReader::open(b, d.schema()).unwrap().1)
    };
    assert!(read(&reader(&[2]), &|r| r.bool().is_none()));
    assert!(read(&reader(&f32::NAN.to_le_bytes()), &|r| r
        .f32()
        .is_none()));
    assert!(read(&reader(&[1, 0, 0, 0, 0xff]), &|r| r.text().is_none()));
    assert!(read(&reader(&[255; 5]), &|r| r.text().is_none()));
    assert!(read(&reader(&[1, 0, 0]), &|r| r.i32().is_none()));
}

#[test]
fn the_schema_moves_with_the_fields_and_not_with_the_values() {
    let base = def(FILE).schema();
    for (a, b) in [
        ("speed: 2.5", "speed: 9"),
        ("version: 4", "version: 5"),
        (
            "(item: \"coin\", chance: 0.5)",
            "(chance: 0.5, item: \"coin\")",
        ),
    ] {
        assert_eq!(def(&edit(a, b)).schema(), base, "{a} -> {b}");
    }
    let mut seen = vec![base];
    for text in [
        FILE.replace("health", "life"),
        FILE.replace("health: I32", "health: F32"),
        FILE.replace("brute: ", "ogre: "),
        FILE.replace("chance", "odds"),
        // Two fields of one type that change places.
        FILE.replace("aim: Vec2,", "")
            .replace("name: Text,", "aim: Vec2, name: Text,"),
        FILE.replace("grid: List(List(I32, 2), 3)", "grid: List(List(I32, 3), 2)")
            .replace("[[1, 2], [3, 4], [5, 6]]", "[[1, 2, 3], [4, 5, 6]]")
            .replace("[[0, 0], [0, 0], [0, 0]]", "[[0, 0, 0], [0, 0, 0]]"),
    ] {
        let s = def(&text).schema();
        assert!(!seen.contains(&s), "{text}");
        seen.push(s);
    }
}

#[test]
fn a_diff_is_a_markdown_table_of_what_moved() {
    let old = def(FILE);
    assert_eq!(diff("enemies", Some(&old), Some(&old)), None);
    // Comments and order are not values.
    let same = def(&edit(
        "speed: 2.5,\n            health: -3,",
        "health: -3, speed: 2.5, // x\n",
    ));
    assert_eq!(diff("enemies", Some(&old), Some(&same)), None);

    let new = def(&edit("speed: 2.5", "speed: 3")
        .replace("version: 4", "version: 5")
        .replace("\"coin\"", "\"a|b\"")
        .replace("boss", "chief"));
    assert_eq!(
        diff("enemies", Some(&old), Some(&new)).unwrap(),
        "### `tuning/enemies` (version 4 → 5)\n\n\
         | Field | Before | After |\n|---|---|---|\n\
         | `grunt.speed` | `2.5` | `3.0` |\n\
         | `grunt.chief` | — | `false` |\n\
         | `grunt.drops[0].item` | `\"coin\"` | `\"a\\|b\"` |\n\
         | `brute.chief` | — | `true` |\n\
         | `grunt.boss` | `false` | — |\n\
         | `brute.boss` | `true` | — |\n"
    );
    let kept = def(&edit("speed: 2.5", "speed: 3"));
    let text = diff("enemies", Some(&old), Some(&kept)).unwrap();
    assert!(text.contains("(version 4, not raised)"), "{text}");
    assert!(
        diff("e", None, Some(&old))
            .unwrap()
            .contains("(new, version 4)")
    );
    assert!(
        diff("e", Some(&old), None)
            .unwrap()
            .contains("(removed, was version 4)")
    );
}

/// The message of a build stopped by [`fresh`], or `None`.
fn stopped(text: &str) -> Option<String> {
    let lines = line_hashes(FILE);
    let caught = std::panic::catch_unwind(|| fresh(text.as_bytes(), "a/b.tuning.ron", &lines));
    caught
        .err()
        .map(|e| e.downcast_ref::<String>().unwrap().clone())
}

#[test]
fn stale_constants_stop_the_build_at_the_line_that_changed() {
    assert_eq!(stopped(FILE), None);
    // Comments, spacing and Windows' line ends are nobody's business.
    assert_eq!(
        stopped(&FILE.replace("// Everything a table can hold.", "\n//\n")),
        None
    );
    assert_eq!(
        stopped(&FILE.replace("    ", "\t").replace('\n', "\r\n")),
        None
    );
    let at = |text: &str| {
        let m = stopped(text).expect("a stop");
        assert!(m.contains("cargo xtask tuning export"), "{m}");
        let rest = m
            .strip_prefix("a/b.tuning.ron:")
            .unwrap_or_else(|| panic!("{m}"));
        rest.split(':').next().unwrap().parse::<usize>().unwrap()
    };
    assert_eq!(at(&edit("speed: 2.5", "sped: 2.5")), 21);
    assert_eq!(at(&edit("health: -3", "health: 3")), 22);
    // Inside a text, spaces and slashes are the value.
    assert_eq!(at(&edit("// not a", "//  not a")), 20);
    assert_eq!(at(&edit("// not a comment", "// not another")), 20);
    assert_eq!(at(&edit("            health: -3,\n", "")), 22);
    assert_eq!(
        at(&edit(
            "            health: -3,\n",
            "\n\n            x: 1,\n            health: -3,\n"
        )),
        24
    );
    assert_eq!(at(&format!("{FILE}\nx")), FILE.lines().count() + 2);
    assert_eq!(
        at(FILE.trim_end().strip_suffix(')').unwrap()),
        FILE.lines().count() - 1
    );
    assert_eq!(at("(\n"), 1);
}

#[test]
fn names_that_would_not_compile_are_refused() {
    assert_eq!(check_table_name("boss_fight").unwrap(), "BossFight");
    for bad in [
        "",
        "Boss",
        "boss-fight",
        "boss__fight",
        "2boss",
        "type",
        "self",
        "option",
        "a/b",
    ] {
        assert!(check_table_name(bad).is_err(), "{bad}");
    }
    let d = def(&FILE.replace("Enemy", "Enemies"));
    let e = d.to_rust("enemies", FILE, "p", "p").unwrap_err();
    assert!(e.contains("give the type another name"), "{e}");
}
