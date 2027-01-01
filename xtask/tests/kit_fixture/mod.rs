//! A grey kit for tests (issue #370): boxes and `snap.*` empties written as
//! glTF text, their prefabs, manifest and `kits/grey.kit.ron`. Original,
//! generated here.

use std::fmt::Write as _;
use std::path::Path;

/// What is broken on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutation {
    None,
    /// A vertex of the wall's +x border moved 15 cm out of line.
    BorderVertex,
    /// The door wall's origin 0.3 m off.
    Origin,
    /// The footing reaches half as far down as the kit asks.
    Foundation,
    /// A panel on the wall whose face lies in the wall's.
    Coplanar,
    /// The run's cap 10 cm short of a segment at each end.
    ShortCap,
    /// The run's end piece starting 20 cm past where the run stops.
    LooseEnd,
}

type V = [f32; 3];

#[derive(Clone)]
struct Model {
    name: &'static str,
    /// (min, max) of each box.
    boxes: Vec<(V, V)>,
    /// (name, position, facing).
    sockets: Vec<(&'static str, V, V)>,
    grey: f32,
}

const PX: V = [1.0, 0.0, 0.0];
const NX: V = [-1.0, 0.0, 0.0];
const PY: V = [0.0, 1.0, 0.0];
const NY: V = [0.0, -1.0, 0.0];
const PZ: V = [0.0, 0.0, 1.0];

/// The sockets of a wall: both ends, its top and its bottom.
fn wall_sockets() -> Vec<(&'static str, V, V)> {
    vec![
        ("snap.side", [1.5, 0.0, 0.0], PX),
        ("snap.side.001", [-1.5, 0.0, 0.0], NX),
        ("snap.top", [0.0, 3.0, 0.0], PY),
        ("snap.bottom", [0.0, 0.0, 0.0], NY),
    ]
}

fn models() -> Vec<Model> {
    let wall = vec![([-1.5, 0.0, -0.25], [1.5, 3.0, 0.25])];
    vec![
        Model {
            name: "wall_a",
            boxes: wall.clone(),
            sockets: wall_sockets(),
            grey: 0.6,
        },
        Model {
            name: "wall_b",
            boxes: wall,
            sockets: wall_sockets(),
            grey: 0.45,
        },
        Model {
            name: "wall_door",
            boxes: vec![
                ([-1.5, 0.0, -0.25], [-0.6, 3.0, 0.25]),
                ([0.6, 0.0, -0.25], [1.5, 3.0, 0.25]),
                ([-0.6, 2.2, -0.25], [0.6, 3.0, 0.25]),
            ],
            sockets: wall_sockets(),
            grey: 0.7,
        },
        Model {
            name: "corner",
            boxes: vec![
                ([-1.5, 0.0, -0.25], [0.25, 3.0, 0.25]),
                ([-0.25, 0.0, 0.25], [0.25, 3.0, 1.5]),
            ],
            sockets: vec![
                ("snap.side", [-1.5, 0.0, 0.0], NX),
                ("snap.side.001", [0.0, 0.0, 1.5], PZ),
                ("snap.top", [0.0, 3.0, 0.0], PY),
                ("snap.bottom", [0.0, 0.0, 0.0], NY),
            ],
            grey: 0.5,
        },
        Model {
            name: "footing",
            boxes: vec![([-1.5, -2.0, -0.35], [1.5, 0.0, 0.35])],
            sockets: vec![
                ("snap.side", [1.5, 0.0, 0.0], PX),
                ("snap.side.001", [-1.5, 0.0, 0.0], NX),
                ("snap.top", [0.0, 0.0, 0.0], PY),
            ],
            grey: 0.3,
        },
        Model {
            name: "stair",
            boxes: (0..4)
                .map(|i| {
                    let (i, z) = (i as f32, -1.5 + i as f32 * 0.75);
                    ([-0.75, 0.0, z], [0.75, 0.375 * (i + 1.0), z + 0.75])
                })
                .collect(),
            sockets: vec![("snap.bottom", [0.0, 0.0, 0.0], NY)],
            grey: 0.55,
        },
        Model {
            name: "roof",
            boxes: vec![([-1.5, 0.0, -0.75], [1.5, 0.3, 0.75])],
            sockets: vec![("snap.eave", [0.0, 0.0, 0.0], NY)],
            grey: 0.35,
        },
        Model {
            name: "rw_a",
            boxes: vec![([-1.5, 0.0, -0.25], [1.5, 1.2, 0.25])],
            sockets: Vec::new(),
            grey: 0.5,
        },
        Model {
            name: "rw_b",
            boxes: vec![([-1.5, 0.0, -0.25], [1.5, 1.2, 0.25])],
            sockets: Vec::new(),
            grey: 0.4,
        },
        Model {
            name: "rw_cap",
            boxes: vec![([-1.5, 1.2, -0.3], [1.5, 1.4, 0.3])],
            sockets: Vec::new(),
            grey: 0.7,
        },
        Model {
            name: "rw_end",
            boxes: vec![([0.0, 0.0, -0.3], [0.4, 1.5, 0.3])],
            sockets: Vec::new(),
            grey: 0.65,
        },
    ]
}

const KIT: &str = r#"(
    footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 2.0,
    parts: [
        (name: "wall", kind: "wall", prefabs: ["prefabs/grey/wall_a", "prefabs/grey/wall_b"]),
        (name: "wall_door", kind: "wall", prefabs: ["prefabs/grey/wall_door"]),
        (name: "corner", kind: "corner", prefabs: ["prefabs/grey/corner"]),
        (name: "footing", kind: "foundation", prefabs: ["prefabs/grey/footing"]),
        (name: "stair", kind: "stair", prefabs: ["prefabs/grey/stair"]),
        (name: "roof", kind: "roof", prefabs: ["prefabs/grey/roof"]),
    ],
    joins: [
        ("wall.side", "wall.side"),
        ("wall.side", "wall_door.side"),
        ("wall_door.side", "wall_door.side"),
        ("wall.side", "corner.side"),
        ("wall_door.side", "corner.side"),
        ("wall.top", "wall.bottom"),
        ("wall.top", "roof.eave"),
        ("footing.side", "footing.side"),
        ("footing.top", "wall.bottom"),
    ],
    runs: [
        (name: "retaining_wall", segments: ["prefabs/grey/rw_a", "prefabs/grey/rw_b"],
         cap: "prefabs/grey/rw_cap", ends: "prefabs/grey/rw_end", max_turn: 12),
    ],
)
"#;

/// Write the project into `dir`.
pub fn grey_kit(dir: &Path, mutation: Mutation) {
    let write = |path: &str, text: String| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    // Into a project that has assets already, the kit is added to them.
    let mut manifest =
        std::fs::read_to_string(dir.join("assets/manifest.toml")).unwrap_or_default();
    if manifest.is_empty() {
        write(
            "trino.toml",
            "[project]\nname = \"grey\"\ntitle = \"Grey\"\ndescription = \"A grey kit\"\nauthor = \"\"\nplatforms = [\"pc\"]\n".into(),
        );
        manifest.push_str("version = 1\n\n");
    } else {
        manifest.push('\n');
    }
    write("kits/grey.kit.ron", KIT.into());
    for mut m in models() {
        let mut moved: Option<(V, V)> = None;
        match (mutation, m.name) {
            (Mutation::BorderVertex, "wall_a") => {
                moved = Some(([1.5, 3.0, 0.25], [1.5, 3.0, 0.4]));
            }
            (Mutation::Origin, "wall_door") => {
                for (min, max) in &mut m.boxes {
                    min[0] += 0.3;
                    max[0] += 0.3;
                }
                for s in &mut m.sockets {
                    s.1[0] += 0.3;
                }
            }
            (Mutation::Foundation, "footing") => m.boxes[0].0[1] = -1.0,
            (Mutation::ShortCap, "rw_cap") => {
                (m.boxes[0].0[0], m.boxes[0].1[0]) = (-1.4, 1.4);
            }
            (Mutation::LooseEnd, "rw_end") => {
                (m.boxes[0].0[0], m.boxes[0].1[0]) = (0.2, 0.6);
            }
            (Mutation::Coplanar, "wall_a") => {
                m.boxes.push(([-0.5, 1.0, 0.2], [0.5, 2.0, 0.25]));
            }
            _ => {}
        }
        let name = m.name;
        // (Where a `file = "models/..."` of the manifest is looked for.)
        write(
            &format!("assets/shared/models/{name}.gltf"),
            gltf(&m, moved),
        );
        write(
            &format!("prefabs/grey/{name}.prefab.ron"),
            format!(
                "(version: 13, root: (name: \"{name}\", model: Some((path: \"models/{name}\"))))\n"
            ),
        );
        writeln!(manifest, "[models.{name}]\nfile = \"models/{name}.gltf\"\n").unwrap();
    }
    write("assets/manifest.toml", manifest);
}

/// The rotation that turns +Z to `facing`, as a glTF quaternion.
fn turn(facing: V) -> [f32; 4] {
    let h = std::f32::consts::FRAC_1_SQRT_2;
    match facing {
        PX => [0.0, h, 0.0, h],
        NX => [0.0, -h, 0.0, h],
        PY => [-h, 0.0, 0.0, h],
        NY => [h, 0.0, 0.0, h],
        PZ => [0.0, 0.0, 0.0, 1.0],
        _ => [0.0, 1.0, 0.0, 0.0],
    }
}

/// The corners of each face of a box, counter-clockwise seen from outside,
/// and its normal.
fn faces(min: V, max: V) -> [([V; 4], V); 6] {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    [
        ([[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]], PX),
        ([[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]], NX),
        ([[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]], PY),
        ([[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]], NY),
        ([[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]], PZ),
        (
            [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
            [0.0, 0.0, -1.0],
        ),
    ]
}

fn gltf(m: &Model, moved: Option<(V, V)>) -> String {
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for &(min, max) in &m.boxes {
        for (corners, n) in faces(min, max) {
            let base = positions.len() as u16;
            for c in corners {
                positions.push(match moved {
                    Some((from, to)) if c == from => to,
                    _ => c,
                });
                normals.push(n);
            }
            indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        }
    }
    let mut bytes = Vec::new();
    for v in positions.iter().chain(&normals).flatten() {
        bytes.extend(v.to_le_bytes());
    }
    for i in &indices {
        bytes.extend(i.to_le_bytes());
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let n = positions.len();
    let mut nodes = vec![format!("{{\"name\":\"{}\",\"mesh\":0}}", m.name)];
    for (name, at, facing) in &m.sockets {
        nodes.push(format!(
            "{{\"name\":\"{name}\",\"translation\":{at:?},\"rotation\":{:?}}}",
            turn(*facing)
        ));
    }
    let scene: Vec<usize> = (0..nodes.len()).collect();
    let g = m.grey;
    format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":{scene:?}}}],\
         \"nodes\":[{}],\
         \"materials\":[{{\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{g},{g},{g},1]}}}}],\
         \"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0,\"NORMAL\":1}},\
         \"indices\":2,\"material\":0}}]}}],\
         \"accessors\":[\
         {{\"bufferView\":0,\"componentType\":5126,\"count\":{n},\"type\":\"VEC3\",\
         \"min\":{lo:?},\"max\":{hi:?}}},\
         {{\"bufferView\":1,\"componentType\":5126,\"count\":{n},\"type\":\"VEC3\"}},\
         {{\"bufferView\":2,\"componentType\":5123,\"count\":{},\"type\":\"SCALAR\"}}],\
         \"bufferViews\":[\
         {{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{}}},\
         {{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}}},\
         {{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}}}],\
         \"buffers\":[{{\"byteLength\":{},\"uri\":\"data:application/octet-stream;base64,{}\"}}]}}\n",
        nodes.join(","),
        indices.len(),
        n * 12,
        n * 12,
        n * 12,
        n * 24,
        indices.len() * 2,
        bytes.len(),
        base64(&bytes),
    )
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
