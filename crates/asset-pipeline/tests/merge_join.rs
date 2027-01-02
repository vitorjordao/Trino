//! Merging and proxies beside painting and decals (issues #372, #373, #378):
//! what an earlier stage put on an item survives the later ones, and what is
//! on a building leaves with it for its proxy.

use std::path::Path;
use std::sync::Arc;

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::products::{self, Edit, Kind, Products, Request, SourceMeshes, Stages};
use trino_scene::bake::to_tscn_of;
use trino_scene::{Library, LodDraw, Resolved, Scene, Target, resolve_for};

const MODELS: [(&str, &str); 4] = [
    ("ground", "Box(size: (30.0, 1.0, 30.0))"),
    ("wall", "Box(size: (4.0, 3.0, 0.2))"),
    ("crate", "Box(size: (0.5, 0.5, 0.5))"),
    ("jar", "Box(size: (0.4, 0.5, 0.4))"),
];

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut manifest = String::from("version = 1\n");
    for (name, shape) in MODELS {
        manifest.push_str(&format!("[models.{name}]\nfile = \"{name}.prim.ron\"\n"));
        write(
            root,
            &format!("assets/shared/{name}.prim.ron"),
            &format!("(version: 1, shape: {shape})"),
        );
    }
    write(root, "assets/manifest.toml", &manifest);
    write(
        root,
        "assets/materials/mark.material.ron",
        "(version: 1, tint: (80, 40, 40, 255))",
    );
    dir
}

fn entity(name: &str, model: &str, [x, y, z]: [f32; 3], extra: &str) -> String {
    format!(
        r#"(name: "{name}", transform: (pos: ({x:?}, {y:?}, {z:?}), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/{model}")), {extra}),"#
    )
}

fn mark(name: &str, [x, y, z]: [f32; 3], [w, h, d]: [f32; 3], extra: &str) -> String {
    format!(
        r#"(name: "{name}", static: true, transform: (pos: ({x:?}, {y:?}, {z:?}), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: "materials/mark", size: ({w:?}, {h:?}, {d:?}))), {extra}),"#
    )
}

/// A house under a proxy with a painted crate and a mark on a wall, and,
/// outside it, crates to merge: two plain, one painted, one burned.
fn town() -> String {
    const PAINTED: &str = "auto_masks: [Ground(height: 1.0)]";
    const ALWAYS: &str = "static: true, merge: Always";
    let house = [
        entity("back", "wall", [0.0, 1.5, -2.0], ""),
        entity("front", "wall", [0.0, 1.5, 0.0], ""),
        entity("post", "crate", [1.0, 0.25, 0.6], PAINTED),
    ]
    .concat();
    [
        entity("ground", "ground", [0.0, -0.5, 0.0], "static: true"),
        format!(r#"(name: "house", static: true, proxy: Auto, children: [{house}]),"#),
        mark("poster", [0.0, 1.5, 0.1], [0.5, 0.5, 0.3], ""),
        entity("a", "crate", [6.0, 0.25, 0.0], ALWAYS),
        entity("b", "crate", [7.0, 0.25, 0.0], ALWAYS),
        entity(
            "painted",
            "crate",
            [8.0, 0.25, 0.0],
            &format!("{ALWAYS}, {PAINTED}"),
        ),
        entity("burned", "crate", [9.0, 0.25, 0.0], ALWAYS),
        mark(
            "soot",
            [9.0, 0.25, 0.25],
            [0.8, 0.8, 0.3],
            "platforms: (pc: Some((decal: Some(Burn))), n64: Some((decal: Some(Burn))))",
        ),
    ]
    .concat()
}

fn made(root: &Path, target: Target, entities: &str) -> (Scene, Resolved, Products) {
    let lib = Library::load(root);
    let text = format!(r#"(version: 18, name: "s", entities: [{entities}])"#);
    let scene = Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let resolved = resolve_for(&scene, &lib, 0.0, target);
    assert_eq!(resolved.warnings, [""; 0]);
    let assets = root.join("assets");
    let manifest = Arc::new(Manifest::load(&assets.join("manifest.toml")).unwrap());
    let meshes = SourceMeshes::new(&assets, target, manifest.clone());
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let out = products::generate(&resolved, &req);
    (scene, resolved, out)
}

#[test]
fn what_an_earlier_stage_put_on_an_item_survives_merge_and_proxy() {
    let dir = project();
    for target in [Target::Pc, Target::N64] {
        let (scene, resolved, out) = made(dir.path(), target, &town());
        assert!(out.problems.is_empty(), "{target:?}: {:?}", out.problems);
        let index = |name: &str| {
            let found = resolved.items.iter().position(|i| i.name.ends_with(name));
            found.unwrap_or_else(|| panic!("no {name}")) as u32
        };
        let edits = |name: &str| -> Vec<&Edit> {
            let i = index(name);
            (out.edits.iter().filter(|(e, _)| *e == i))
                .map(|(_, edit)| edit)
                .collect()
        };
        // The plain crates merge; the painted and the burned one do not.
        for name in ["a", "b"] {
            assert!(
                matches!(edits(name)[..], [Edit::Drop | Edit::NoModel]),
                "{target:?} {name}: {:?}",
                edits(name)
            );
        }
        for name in ["painted", "burned"] {
            let found = edits(name);
            assert!(
                matches!(found[..], [Edit::Mask { .. } | Edit::Model { .. }]),
                "{target:?} {name}: {found:?}"
            );
        }
        // Under the proxy the painted crate keeps its paint and leaves.
        let leaves = match edits("post")[..] {
            [Edit::Mask { .. }, Edit::Cull { .. }] => true,
            [Edit::Model { lod, .. }] => matches!(lod.last(), Some(l) if l.draw == LodDraw::Cull),
            _ => false,
        };
        assert!(leaves, "{target:?}: {:?}", edits("post"));
        // The mark on the house's wall leaves with it.
        let house = index("house");
        let poster = (out.nodes.iter())
            .find(|n| {
                let model = n.model.map(|m| &out.models[m]);
                model.is_some_and(|m| m.kind == Kind::Decal)
            })
            .unwrap_or_else(|| panic!("{target:?}: no decal node"));
        assert_eq!(poster.root, Some(house), "{target:?}");
        assert!(
            matches!(poster.lod.last(), Some((d, r, None)) if d + r > 0.0),
            "{target:?}: {:?}",
            poster.lod
        );
        // And the whole bakes.
        let mut applied = resolved.clone();
        let masks = products::apply_with_masks(&mut applied, &out);
        assert_eq!(masks.len(), applied.items.len(), "{target:?}");
        let (_, warnings) = to_tscn_of(&scene, &applied, &out.chunks);
        assert!(warnings.is_empty(), "{target:?}: {warnings:?}");
    }
}

/// Two plain copies and two painted ones of two meshes: the painted ones draw
/// by themselves, so joining the plain ones still saves a call (PC).
#[test]
fn a_painted_copy_keeps_no_shared_call_alive() {
    let dir = project();
    const ALWAYS: &str = "static: true";
    const PAINTED: &str = "static: true, auto_masks: [Ground(height: 1.0)]";
    let entities = [
        entity("ground", "ground", [0.0, -0.5, 0.0], ""),
        entity("a", "crate", [6.0, 0.25, 0.0], ALWAYS),
        entity("b", "jar", [7.0, 0.25, 0.0], ALWAYS),
        entity("painted-a", "crate", [6.0, 0.25, 1.0], PAINTED),
        entity("painted-b", "jar", [7.0, 0.25, 1.0], PAINTED),
    ]
    .concat();
    let (_, resolved, out) = made(dir.path(), Target::Pc, &entities);
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    let merged = (out.edits.iter())
        .filter(|(_, edit)| matches!(edit, Edit::Drop | Edit::NoModel))
        .map(|(i, _)| resolved.items[*i as usize].name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(merged.len(), 2, "{merged:?} {:?}", out.report);
    let said = format!("{:?}", out.report);
    // The ground, two painted and two plain; then one cluster for the two.
    assert!(said.contains("the scene's calls 5 into 4"), "{said}");
}
