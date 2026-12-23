//! A glTF fixture shared by the submesh tests: two triangles in two
//! primitives, materials `wall` and `roof`, written to a temp dir.

/// A glTF with two triangles in two primitives, materials `wall` and `roof`
/// (the roof first in the file), the buffer next to it.
pub fn write_two_material_gltf(dir: &std::path::Path) -> std::path::PathBuf {
    let mut bin: Vec<u8> = Vec::new();
    for (x, _) in [(2.0f32, "roof"), (0.0, "wall")] {
        for v in [x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for _ in 0..2 {
        for v in [0.0f32, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2, 0, 0] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    // views: positions 0..72, normals 72..144, indices 144..150, then 150..156
    std::fs::write(dir.join("house.bin"), &bin).unwrap();
    let json = r#"{
  "asset": {"version": "2.0"},
  "scene": 0, "scenes": [{"nodes": [0]}],
  "nodes": [{"name": "house", "mesh": 0}],
  "materials": [{"name": "wall"}, {"name": "roof"}],
  "meshes": [{"primitives": [
    {"attributes": {"POSITION": 0, "NORMAL": 2}, "indices": 4, "material": 1},
    {"attributes": {"POSITION": 1, "NORMAL": 3}, "indices": 4, "material": 0}
  ]}],
  "buffers": [{"uri": "house.bin", "byteLength": 156}],
  "bufferViews": [
    {"buffer": 0, "byteOffset": 0, "byteLength": 36},
    {"buffer": 0, "byteOffset": 36, "byteLength": 36},
    {"buffer": 0, "byteOffset": 72, "byteLength": 36},
    {"buffer": 0, "byteOffset": 108, "byteLength": 36},
    {"buffer": 0, "byteOffset": 144, "byteLength": 6}
  ],
  "accessors": [
    {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2,0,0], "max": [3,1,0]},
    {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
    {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3"},
    {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3"},
    {"bufferView": 4, "componentType": 5123, "count": 3, "type": "SCALAR"}
  ]
}"#;
    let path = dir.join("house.gltf");
    std::fs::write(&path, json).unwrap();
    path
}
