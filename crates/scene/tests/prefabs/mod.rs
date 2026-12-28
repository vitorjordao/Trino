//! The prefab that the tests of an instance's changes (ADR 0103) are about, and
//! what they ask of one.

// (Each test file uses some of them.)
#![allow(dead_code)]

use trino_scene::{Entity, Library, Prefab, Scene, authored, resolve};

pub const POST: &str = "prefabs/post";

/// post ─ arm ─ lamp
///      └ base
pub const PARTS: &str = r#"(name: "post", model: Some((path: "models/post")), children: [
    (name: "arm", model: Some((path: "models/arm")), props: Some((kind: "swing", fields: [
        (key: "reach", value: F32(2.0)), (key: "lamp", value: Entity("./arm/lamp"))])), children: [
        (name: "lamp", model: Some((path: "models/lamp"))),
    ]),
    (name: "base", model: Some((path: "models/base"))),
])"#;

pub fn prefab(root: &str) -> Prefab {
    Prefab::from_ron(&format!("(version: 14, root: {root})")).unwrap()
}

pub fn variant(base: &str, overrides: &str) -> Prefab {
    let text = format!("(version: 14, base: (path: \"{base}\", overrides: [{overrides}]))");
    Prefab::from_ron(&text).unwrap()
}

pub fn library() -> Library {
    let mut lib = Library::default();
    lib.insert_prefab(POST, prefab(PARTS));
    lib
}

pub fn scene(entities: &str) -> Scene {
    let text = format!("(version: 16, name: \"s\", entities: [{entities}])");
    Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

pub fn instance(name: &str, path: &str, overrides: &str) -> String {
    format!("(name: \"{name}\", prefab: Some((path: \"{path}\", overrides: [{overrides}])))")
}

/// `a`, an instance of the post.
pub fn post(overrides: &str) -> Scene {
    scene(&instance("a", POST, overrides))
}

/// What is drawn: names, places and models.
pub fn drawn(s: &Scene, lib: &Library) -> Vec<String> {
    let items = resolve(s, lib, 0.0).items.into_iter();
    let models = items.filter_map(|i| Some((i.name, i.matrix.m, i.model?.1)));
    models.map(|(n, m, p)| format!("{n} {m:?} {p}")).collect()
}

pub fn warnings(s: &Scene, lib: &Library) -> Vec<String> {
    let warnings = resolve(s, lib, 0.0).warnings;
    // Of what is drawn, both say the same.
    assert_eq!(warnings, authored(s, lib).problems);
    warnings
}

pub fn changes(s: &Scene, at: usize) -> Vec<String> {
    let all = s.entities[at].prefab.as_ref().unwrap().changes();
    all.iter().map(|c| c.to_string()).collect()
}

/// `s` with the instance at `at` opened, `edit`ed (the parts' root) and
/// closed: what is to be told of it.
pub fn edited(
    s: &mut Scene,
    lib: &Library,
    at: usize,
    edit: impl FnOnce(&mut Entity),
) -> Result<Vec<String>, String> {
    let opened = lib.open_instance(s, &[at]).unwrap();
    edit(&mut s.entities[at].children[opened.at]);
    Ok(lib.close_instance(s, &opened)?.notes)
}

/// `text`'s first entities become instances of the post.
pub fn replaced(lib: &Library, text: &str, n: usize) -> (Scene, Vec<Vec<String>>) {
    let mut s = scene(text);
    let paths: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    let done = lib.replace_with(&mut s, &paths, POST, true).unwrap();
    (s, done.into_iter().map(|d| d.lost).collect())
}

pub fn by_hand(name: &str, lamp: &str) -> String {
    let parts = PARTS.replace("\"post\"", &format!("\"{name}\""));
    parts.replace("./arm/lamp", lamp)
}

/// The changes themselves.
pub fn all_changes(s: &Scene, at: usize) -> Vec<trino_scene::Change> {
    s.entities[at].prefab.as_ref().unwrap().changes()
}

/// An entity that refers to `to`.
pub fn guard(to: &str) -> String {
    format!(
        "(name: \"g\", props: Some((kind: \"g\", fields: [(key: \"to\", value: Entity(\"{to}\"))])))"
    )
}

/// A cell `size` metres wide, and a door that joins the two it names.
pub fn cell(name: &str, size: f32) -> String {
    format!("(name: \"{name}\", vis: Some(Cell(size: ({size:?}, 4.0, 4.0))))")
}

pub fn door(a: &str, b: &str) -> String {
    format!("(name: \"door\", vis: Some(Portal(size: (1.0, 2.0, 1.0), a: \"{a}\", b: \"{b}\")))")
}
