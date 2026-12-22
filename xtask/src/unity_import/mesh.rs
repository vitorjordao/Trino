//! Meshes: a `.tuxb` mesh binary cut into one submesh (or taken whole) and
//! written as a `.glb` master, in **Unity's coordinates, as they are**.
//!
//! This is not a glTF round trip. glTF is right-handed and the bake of a
//! `[models.*]` entry without `mirror_x` copies a `.glb`'s data into the
//! engine's left-handed world untouched, which is exactly what data that is
//! already left-handed needs: positions, normals and the index order are
//! copied, nothing is mirrored and no triangle is flipped. Only the UV's `v`
//! changes, because glTF puts its origin at the top and Unity's at the
//! bottom.

use trino_unity::tuxb::{self, Elem};

/// The most vertices a model may have (the engine's 16-bit indices).
pub const MAX_VERTICES: usize = 65_535;

/// A mesh ready for the `.glb`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshOut {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Display bytes `r g b a`.
    pub colors: Vec<[u8; 4]>,
    /// glTF's convention already (`v` flipped).
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl MeshOut {
    pub fn triangles(&self) -> u64 {
        (self.indices.len() / 3) as u64
    }

    /// Local bounds, `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        let (mut min, mut max) = (first, first);
        for p in &self.positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        Some((min, max))
    }
}

/// A material's tiling and offset, baked into the UVs (Trino's material has
/// neither).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvTransform {
    pub scale: [f32; 2],
    pub offset: [f32; 2],
}

impl UvTransform {
    pub const NONE: UvTransform = UvTransform {
        scale: [1.0, 1.0],
        offset: [0.0, 0.0],
    };

    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }
}

/// A submesh's place in the index stream.
#[derive(Clone, Copy, Debug)]
pub struct SubmeshRange {
    pub index_start: usize,
    pub index_count: usize,
    pub topology: Topology,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    Triangles,
    Quads,
    Other,
}

impl Topology {
    pub fn of(name: &str) -> Topology {
        match name {
            "triangles" => Topology::Triangles,
            "quads" => Topology::Quads,
            _ => Topology::Other,
        }
    }
}

/// Cuts `bytes` (a mesh `.tuxb`) to `range` (every index when `None`),
/// keeping only the vertices it uses. Quads become two triangles each.
pub fn extract(bytes: &[u8], ranges: &[SubmeshRange], uv: UvTransform) -> Result<MeshOut, String> {
    let t = tuxb::parse(bytes).map_err(|e| e.to_string())?;
    let pos = t.stream(b"POS ").ok_or("the mesh has no positions")?;
    if pos.elem != Elem::F32 || pos.components != 3 {
        return Err("positions are not f32 x 3".into());
    }
    let nrm = t
        .stream(b"NRM ")
        .filter(|s| s.elem == Elem::F32 && s.components == 3);
    let col = t.stream(b"COL ").filter(|s| s.components == 4);
    let uv0 = t
        .stream(b"UV0 ")
        .filter(|s| s.elem == Elem::F32 && s.components >= 2);
    let idx = t.stream(b"IDX ").ok_or("the mesh has no indices")?;
    let count = pos.count;

    // Triangles of the ranges, in the source's vertex numbers.
    let mut tris: Vec<u32> = Vec::new();
    for r in ranges {
        let end = (r.index_start + r.index_count).min(idx.count);
        let slice: Vec<u32> = (r.index_start..end).map(|i| idx.u32(i)).collect();
        match r.topology {
            Topology::Triangles => tris.extend(slice.as_chunks::<3>().0.iter().flatten()),
            Topology::Quads => {
                for q in slice.as_chunks::<4>().0 {
                    tris.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
                }
            }
            Topology::Other => {}
        }
    }
    if let Some(bad) = tris.iter().find(|i| **i as usize >= count) {
        return Err(format!("index {bad} is past the {count} vertices"));
    }

    // The vertices used, in first-use order (deterministic).
    let mut remap: Vec<Option<u32>> = vec![None; count];
    let mut out = MeshOut::default();
    for &i in &tris {
        let slot = &mut remap[i as usize];
        let new = match slot {
            Some(n) => *n,
            None => {
                let n = out.positions.len() as u32;
                *slot = Some(n);
                let v = i as usize;
                out.positions
                    .push([pos.f32(v * 3), pos.f32(v * 3 + 1), pos.f32(v * 3 + 2)]);
                if let Some(n) = nrm {
                    out.normals
                        .push([n.f32(v * 3), n.f32(v * 3 + 1), n.f32(v * 3 + 2)]);
                }
                if let Some(c) = col {
                    out.colors.push(match c.elem {
                        Elem::U8 => {
                            let b = &c.data[v * 4..v * 4 + 4];
                            [b[0], b[1], b[2], b[3]]
                        }
                        _ => {
                            let f =
                                |k: usize| (c.f32(v * 4 + k).clamp(0.0, 1.0) * 255.0).round() as u8;
                            [f(0), f(1), f(2), f(3)]
                        }
                    });
                }
                if let Some(u) = uv0 {
                    let c = u.components;
                    let su = u.f32(v * c) * uv.scale[0] + uv.offset[0];
                    let sv = u.f32(v * c + 1) * uv.scale[1] + uv.offset[1];
                    out.uvs.push([su, 1.0 - sv]);
                }
                n
            }
        };
        out.indices.push(new);
    }
    if out.positions.len() > MAX_VERTICES {
        return Err(format!(
            "{} vertices, over the {MAX_VERTICES} a model may have",
            out.positions.len()
        ));
    }
    Ok(out)
}

/// A `.glb` for the mesh: one node, one primitive, attributes in a fixed
/// order, so equal meshes are equal bytes.
pub fn write_glb(name: &str, m: &MeshOut) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<String> = Vec::new();
    let mut accessors: Vec<String> = Vec::new();
    let mut attributes: Vec<String> = Vec::new();

    let mut view = |bin: &mut Vec<u8>, bytes: &[u8], target: u32| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(format!(
            r#"{{"buffer":0,"byteOffset":{},"byteLength":{},"target":{target}}}"#,
            bin.len(),
            bytes.len()
        ));
        bin.extend_from_slice(bytes);
        views.len() - 1
    };
    let f32s = |v: &mut Vec<u8>, a: &[f32]| {
        for x in a {
            v.extend_from_slice(&x.to_le_bytes());
        }
    };

    let n = m.positions.len();
    let (min, max) = m.bounds().unwrap_or(([0.0; 3], [0.0; 3]));
    let mut bytes = Vec::new();
    for p in &m.positions {
        f32s(&mut bytes, p);
    }
    let v = view(&mut bin, &bytes, 34962);
    attributes.push(format!(r#""POSITION":{}"#, accessors.len()));
    accessors.push(format!(
        r#"{{"bufferView":{v},"componentType":5126,"count":{n},"type":"VEC3","min":[{},{},{}],"max":[{},{},{}]}}"#,
        js(min[0]),
        js(min[1]),
        js(min[2]),
        js(max[0]),
        js(max[1]),
        js(max[2])
    ));
    if m.normals.len() == n && n > 0 {
        let mut bytes = Vec::new();
        for p in &m.normals {
            f32s(&mut bytes, p);
        }
        let v = view(&mut bin, &bytes, 34962);
        attributes.push(format!(r#""NORMAL":{}"#, accessors.len()));
        accessors.push(format!(
            r#"{{"bufferView":{v},"componentType":5126,"count":{n},"type":"VEC3"}}"#
        ));
    }
    if m.colors.len() == n && n > 0 {
        // COLOR_0 is linear in glTF; the bake takes it back to display bytes.
        let flat: Vec<u8> = m.colors.iter().flatten().copied().collect();
        let linear = crate::color0_linear(&flat);
        let v = view(&mut bin, &linear, 34962);
        attributes.push(format!(r#""COLOR_0":{}"#, accessors.len()));
        accessors.push(format!(
            r#"{{"bufferView":{v},"componentType":5126,"count":{n},"type":"VEC4"}}"#
        ));
    }
    if m.uvs.len() == n && n > 0 {
        let mut bytes = Vec::new();
        for p in &m.uvs {
            f32s(&mut bytes, p);
        }
        let v = view(&mut bin, &bytes, 34962);
        attributes.push(format!(r#""TEXCOORD_0":{}"#, accessors.len()));
        accessors.push(format!(
            r#"{{"bufferView":{v},"componentType":5126,"count":{n},"type":"VEC2"}}"#
        ));
    }
    let mut bytes = Vec::new();
    for i in &m.indices {
        bytes.extend_from_slice(&(*i as u16).to_le_bytes());
    }
    let v = view(&mut bin, &bytes, 34963);
    let indices = accessors.len();
    accessors.push(format!(
        r#"{{"bufferView":{v},"componentType":5123,"count":{},"type":"SCALAR"}}"#,
        m.indices.len()
    ));
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let json = format!(
        r#"{{"asset":{{"version":"2.0","generator":"trino unity import"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"name":"{}","mesh":0}}],"meshes":[{{"name":"{}","primitives":[{{"attributes":{{{}}},"indices":{indices}}}]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{}],"accessors":[{}]}}"#,
        json_str(name),
        json_str(name),
        attributes.join(","),
        bin.len(),
        views.join(","),
        accessors.join(",")
    );
    let mut json = json.into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    glb
}

/// A float as JSON (finite, shortest text that parses back).
fn js(v: f32) -> String {
    format!("{v}")
}

fn json_str(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '"' | '\\' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect()
}

/// The 12 triangles of a box (`center`, full `size`), outward faces in
/// Unity's clockwise-from-outside winding: a collision mesh for a box the
/// engine cannot hold as a box.
pub fn box_mesh(center: [f32; 3], size: [f32; 3]) -> MeshOut {
    let h = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let mut m = MeshOut::default();
    // (normal, u axis, v axis): the face's corners go around clockwise seen
    // from outside in the left-handed frame.
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    for (n, u, v) in faces {
        let base = m.positions.len() as u32;
        for (su, sv) in [(-1.0f32, -1.0f32), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)] {
            let mut p = center;
            for k in 0..3 {
                p[k] += h[k] * (n[k] + su * u[k] + sv * v[k]);
            }
            m.positions.push(p);
            m.normals.push(n);
        }
        m.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32b(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn u32b(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn quad_container() -> Vec<u8> {
        // Two triangles over four vertices, then a second submesh that
        // reuses vertex 2 and 3.
        let pos: Vec<f32> = vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0];
        let nrm: Vec<f32> = [0.0, 0.0, -1.0].repeat(4);
        let uv: Vec<f32> = vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        let idx: Vec<u32> = vec![0, 1, 2, 2, 3, 0];
        tuxb::encode(
            1,
            &[
                (b"POS ", Elem::F32, 3, 0, &f32b(&pos)),
                (b"NRM ", Elem::F32, 3, 0, &f32b(&nrm)),
                (b"UV0 ", Elem::F32, 2, 0, &f32b(&uv)),
                (b"IDX ", Elem::U32, 1, 0, &u32b(&idx)),
            ],
        )
    }

    #[test]
    fn a_submesh_is_cut_with_only_its_vertices_and_v_flipped() {
        let bytes = quad_container();
        let whole = extract(
            &bytes,
            &[SubmeshRange {
                index_start: 0,
                index_count: 6,
                topology: Topology::Triangles,
            }],
            UvTransform::NONE,
        )
        .unwrap();
        assert_eq!(whole.positions.len(), 4);
        assert_eq!(whole.triangles(), 2);
        // Index order and positions are Unity's, untouched.
        assert_eq!(whole.indices, vec![0, 1, 2, 2, 3, 0]);
        assert_eq!(whole.positions[1], [1.0, 0.0, 0.0]);
        // v = 0 at the bottom in Unity, at the top in glTF.
        assert_eq!(whole.uvs[0], [0.0, 1.0]);
        assert_eq!(whole.uvs[2], [1.0, 0.0]);

        let second = extract(
            &bytes,
            &[SubmeshRange {
                index_start: 3,
                index_count: 3,
                topology: Topology::Triangles,
            }],
            UvTransform {
                scale: [2.0, 2.0],
                offset: [0.5, 0.0],
            },
        )
        .unwrap();
        assert_eq!(second.positions.len(), 3);
        assert_eq!(second.indices, vec![0, 1, 2]);
        assert_eq!(second.uvs[0], [2.5, 1.0 - 2.0]);
    }

    #[test]
    fn quads_are_split() {
        let pos: Vec<f32> = vec![0.0; 12];
        let idx: Vec<u32> = vec![0, 1, 2, 3];
        let bytes = tuxb::encode(
            1,
            &[
                (b"POS ", Elem::F32, 3, 0, &f32b(&pos)),
                (b"IDX ", Elem::U32, 1, 0, &u32b(&idx)),
            ],
        );
        let m = extract(
            &bytes,
            &[SubmeshRange {
                index_start: 0,
                index_count: 4,
                topology: Topology::Quads,
            }],
            UvTransform::NONE,
        )
        .unwrap();
        assert_eq!(m.indices, vec![0, 1, 2, 0, 2, 3]);
    }

    #[test]
    fn a_box_mesh_has_twelve_outward_triangles() {
        let m = box_mesh([1.0, 2.0, 3.0], [2.0, 4.0, 6.0]);
        assert_eq!(m.triangles(), 12);
        let (min, max) = m.bounds().unwrap();
        assert_eq!((min, max), ([0.0, 0.0, 0.0], [2.0, 4.0, 6.0]));
        // Clockwise seen from outside in a left-handed frame (Unity's front
        // face, which is the engine's): the numeric (b - a) x (c - a) of each
        // triangle points OUT of the box, like a counter-clockwise glTF face.
        for t in m.indices.chunks(3) {
            let (a, b, c) = (
                m.positions[t[0] as usize],
                m.positions[t[1] as usize],
                m.positions[t[2] as usize],
            );
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cross = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let n = m.normals[t[0] as usize];
            let dot = cross[0] * n[0] + cross[1] * n[1] + cross[2] * n[2];
            assert!(
                dot > 0.0,
                "a face winds clockwise from outside in a left-handed frame"
            );
        }
    }

    #[test]
    fn the_glb_is_deterministic_and_the_bake_reads_it_back() {
        let bytes = quad_container();
        let m = extract(
            &bytes,
            &[SubmeshRange {
                index_start: 0,
                index_count: 6,
                topology: Topology::Triangles,
            }],
            UvTransform::NONE,
        )
        .unwrap();
        let a = write_glb("quad", &m);
        assert_eq!(a, write_glb("quad", &m));
        let dir = std::env::temp_dir().join(format!("trino-unity-mesh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("quad.glb");
        std::fs::write(&file, &a).unwrap();
        let data = trino_asset_pipeline::model::load_mesh(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(data.positions.len(), 4);
        assert_eq!(data.indices.len(), 6);
        // Without `mirror_x` the bake copies the data as it is.
        assert_eq!(data.positions[1], [1.0, 0.0, 0.0]);
    }
}
