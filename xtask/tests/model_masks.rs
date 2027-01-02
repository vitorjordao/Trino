//! `cargo xtask model inspect` lists the surface masks of a file that no
//! manifest entry names a palette for (issue #371: an exported building part).

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

#[test]
fn a_files_surface_masks_are_listed_without_a_palette() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    // Under target/, never the system temp dir (a RAM disk on some machines).
    let base = root.join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    // One triangle: two vertices of entry 2, one of entry 0, one of them dirty.
    let floats: [f32; 24] = [
        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, // positions
        0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, // normals
        2.0, 2.0, 0.0, // _ENTRY
        1.0, 0.0, 0.0, // _DIRT
    ];
    let bytes: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(dir.path().join("part.bin"), &bytes).unwrap();
    let gltf = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
"nodes": [{"mesh": 0}],
"meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 3, "_ENTRY": 1, "_DIRT": 2}}]}],
"buffers": [{"uri": "part.bin", "byteLength": 96}],
"bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36},
  {"buffer": 0, "byteOffset": 72, "byteLength": 12},
  {"buffer": 0, "byteOffset": 84, "byteLength": 12},
  {"buffer": 0, "byteOffset": 36, "byteLength": 36}],
"accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
    "min": [0, 0, 0], "max": [1, 1, 0]},
  {"bufferView": 1, "componentType": 5126, "count": 3, "type": "SCALAR"},
  {"bufferView": 2, "componentType": 5126, "count": 3, "type": "SCALAR"},
  {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3"}]}"#;
    let file = dir.path().join("part.gltf");
    std::fs::write(&file, gltf).unwrap();
    let inspect = |extra: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["model", "inspect", file.to_str().unwrap()])
            .args(extra)
            .current_dir(&root)
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let text = inspect(&[]);
    assert!(
        text.contains("surface masks (no palette declared)"),
        "{text}"
    );
    assert!(text.contains("entry 0: 1 vertices"), "{text}");
    assert!(text.contains("entry 2: 2 vertices"), "{text}");
    assert!(text.contains("dirt 0 to 255 (1 vertices)"), "{text}");
    let report: Value = serde_json::from_str(&inspect(&["--json"])).expect("JSON");
    let surf = &report["surf"];
    assert!(surf["palette"].is_null(), "{report}");
    assert_eq!(surf["entries"][1]["entry"], 2, "{report}");
    assert_eq!(surf["entries"][1]["vertices"], 2, "{report}");
}
