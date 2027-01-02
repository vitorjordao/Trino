//! A scene without `props` bakes **byte for byte as before** (issue #174,
//! ADR 0053): the TSCN stays the v9 blob it was and the exported code is the
//! text it was, plus an empty `PROPS`. The goldens were written by the engine before the props
//! existed (`TRINO_WRITE_GOLDEN=<dir>` writes them again, only to be run on a
//! checkout that predates a format change on purpose).
//!
//! Provenance: both files are what `main` (commit `b4839225`, a throwaway
//! worktree with this test's scene and `to_tscn` / `to_rust`) writes,
//! byte for byte. SHA-256 of `every_component.tscn`:
//! `26cbcf2774bd2d1070f136ab4d3b3a93e7f382d7760226b8e93ab5a04d0fc420`; of
//! `every_component.rs.txt`:
//! `723c60b266dea203ffdaec80650af7115f713ac26b89ca3bd8a16a146eb4a354`.
//! (`turned_boxes.tscn` is the physics branch's writer's: see
//! `tscn_ladder.rs`.)
//!
//! The exported code is main's text plus the empty `PROPS` every module now
//! ends with, plus what submeshes added to every node (issue #177, ADR 0059:
//! `submesh: 0` in the params, `surfaces: None` on the node, and the import
//! of `node_surfaces`). The golden file stays main's: the test appends the
//! first and strips the others.

mod common;

use trino_core::BakedScene;
use trino_core::scene::{TSCN_BASE_VERSION, TscnView};
use trino_scene::{bake, codegen};

const TSCN: &str = "every_component.tscn";
const RUST: &str = "every_component.rs.txt";

/// What every exported module ends with when its scene has no props.
const EMPTY_PROPS: &str = "\n// Typed game data of the nodes (`props`): none in this scene.\n\
    pub static PROPS: trino_core::PropsSection<'static> = trino_core::PropsSection::EMPTY;\n";

/// And when none of its nodes carries a light.
const NO_LIGHTS: &str = "\n// The nodes' lights: offer them to a `LightPicker` every frame.\n\
    pub static LIGHTS: trino_core::SceneLights = trino_core::SceneLights::List(&[\n]);\n";

/// What every node gained with painted masks (issue #372): compiled out on the
/// consoles, `None` where a baked scene names the mask.
const MASK_LINES: &str = "        #[cfg(not(any(target_os = \"none\", target_os = \"horizon\")))]\n        mask: None,\n";

fn golden_path(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

/// What every module gained with the linear-light tier (ADR 0067).
const LINEAR_LIGHT_USE: &str = "#[allow(unused_imports)]
use trino_core::lit::{Ambient, AmbientSh, LinearBlend, LinearLight, LocalFalloff};
";

#[test]
fn a_scene_without_props_bakes_as_it_did_before() {
    let (scene, lib) = (common::scene(), common::library());
    let (blob, warnings) = bake::to_tscn(&scene, &lib);
    let (code, _) = codegen::to_rust(&scene, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    if let Ok(dir) = std::env::var("TRINO_WRITE_GOLDEN") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join(TSCN), &blob).unwrap();
        std::fs::write(dir.join(RUST), &code).unwrap();
        return;
    }
    let want = std::fs::read(golden_path(TSCN)).unwrap();
    assert!(
        blob == want,
        "the TSCN of a scene without props changed ({} bytes, was {})",
        blob.len(),
        want.len()
    );
    // The exported code is the text it was, plus the empty `PROPS` every
    // module ends with (a game names `scene::PROPS` whatever the scene).
    let want = std::fs::read_to_string(golden_path(RUST)).unwrap();
    let code_before = code
        .replace(LINEAR_LIGHT_USE, "")
        .replace(
            "pub const LINEAR_LIGHT: Option<LinearLight> = None;\n\n",
            "",
        )
        // ADR 0068.
        .replace(
            "pub const LINEAR_BLEND: Option<LinearBlend> = None;\n\n",
            "",
        )
        .replace("            submesh: 0,\n", "")
        .replace("        surfaces: None,\n", "")
        .replace(MASK_LINES, "")
        // Issue #176 (ADR 0088): no light on any node, an empty table.
        .replace("        light: 0,\n", "")
        .replace(NO_LIGHTS, "")
        .replace(
            "node_access, SubmeshSurface, node_surfaces,",
            "node_access,",
        )
        // Issue #186: two fields past the end of `ModelParams`, one import.
        .replace("            emissive_strength: EmissiveStrength(16),\n", "")
        .replace("            metal: 0,\n", "")
        .replace("            flags: DrawFlags(0),\n", "")
        .replace("            uv_scroll: UvScroll([0, 0]),\n", "")
        .replace("    EmissiveStrength, DrawFlags, UvScroll,\n", "");
    assert!(
        code_before == format!("{want}{EMPTY_PROPS}"),
        "the exported code of a scene without props changed"
    );
    // Still a v9 blob, with no props section, that the reader loads.
    assert_eq!(u16::from_le_bytes([blob[4], blob[5]]), TSCN_BASE_VERSION);
    let baked = BakedScene::parse(Box::leak(blob.clone().into_boxed_slice())).unwrap();
    assert!(baked.props_section().is_empty());
    assert!(TscnView::parse(&blob).unwrap().props_section().is_empty());
    assert!(!code.contains("PROPS_BYTES"), "no table, no bytes");
}
