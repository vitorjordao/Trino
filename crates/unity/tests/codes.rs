//! Every failure code of `docs/unity/EXPORT_FORMAT.md` §12.2 has a case that
//! fires it, and every case's code is in the spec: the table is parsed out of
//! the document, so a code added to one and not the other fails here.
//!
//! The base is a hand-written export that holds every kind of thing the format
//! has (`support/universe.rs`) and that passes every group; each case damages
//! a copy of it in one place.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use support::universe::*;
use trino_unity::json::{self, Value, n, s};
use trino_unity::tuxb::{self, Elem};
use trino_unity::{Options, check, sha256};

/// One export under `dir`, with what the cases edit.
struct U {
    dir: PathBuf,
    triangle: String,
    skinned: String,
    clip: String,
}

impl U {
    fn new(name: &str) -> U {
        let dir = case_dir(name);
        let (triangle, skinned, clip) = write(&dir);
        U {
            dir,
            triangle,
            skinned,
            clip,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn read(&self, rel: &str) -> Value {
        json::parse(&String::from_utf8(self.bytes(rel)).unwrap()).unwrap()
    }

    fn write(&self, rel: &str, value: &Value) {
        std::fs::write(self.path(rel), json::to_canonical(value)).unwrap();
    }

    /// Edits a JSON file by value and writes it back in the canonical form.
    fn edit(&self, rel: &str, f: impl FnOnce(&mut Value)) {
        let mut v = self.read(rel);
        f(&mut v);
        self.write(rel, &v);
    }

    fn bytes(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.path(rel)).unwrap()
    }

    fn put(&self, rel: &str, bytes: &[u8]) {
        std::fs::write(self.path(rel), bytes).unwrap();
    }

    fn text(&self, rel: &str, f: impl FnOnce(String) -> String) {
        let t = String::from_utf8(self.bytes(rel)).unwrap();
        self.put(rel, f(t).as_bytes());
    }

    fn remove(&self, rel: &str) {
        std::fs::remove_file(self.path(rel)).unwrap();
    }

    fn bin(hash: &str) -> String {
        format!("bin/{hash}.tuxb")
    }

    /// Replaces a binary by other bytes: the file, its entry in `bins` and the
    /// documents that name it, all consistent. Returns the new hash.
    fn swap_bin(&self, old: &str, bytes: &[u8]) -> String {
        let new = sha256::bin_name(bytes);
        self.remove(&Self::bin(old));
        self.put(&Self::bin(&new), bytes);
        for file in [MESHES_FILE, MODEL_FILE] {
            self.text(file, |t| t.replace(old, &new));
        }
        self.edit("manifest.json", |m| {
            let bins = at(m, "bins");
            let Value::Arr(items) = bins else { panic!() };
            for item in items.iter_mut() {
                if item.str("hash") == Some(old) {
                    set(item, "hash", s(&new));
                    set(item, "bytes", n(bytes.len() as u64));
                }
            }
            items.sort_by(|a, b| a.str("hash").cmp(&b.str("hash")));
        });
        new
    }
}

impl Drop for U {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The value at `path` (`objects[2].local.s`).
fn at<'a>(v: &'a mut Value, path: &str) -> &'a mut Value {
    let mut cur = v;
    for token in path.split('.') {
        let (key, indexes) = match token.split_once('[') {
            Some((key, rest)) => (key, rest.trim_end_matches(']').split("][").collect()),
            None => (token, Vec::new()),
        };
        if !key.is_empty() {
            let Value::Obj(members) = cur else {
                panic!("`{key}` of {path}: not an object")
            };
            cur = members
                .iter_mut()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
                .unwrap_or_else(|| panic!("no `{key}` in {path}"));
        }
        for i in indexes {
            let Value::Arr(items) = cur else {
                panic!("[{i}] of {path}: not an array")
            };
            cur = &mut items[i.parse::<usize>().unwrap()];
        }
    }
    cur
}

fn set(v: &mut Value, path: &str, value: Value) {
    *at(v, path) = value;
}

/// Adds or replaces a member of the object at `path`.
fn put_member(v: &mut Value, path: &str, key: &str, value: Value) {
    let Value::Obj(members) = at(v, path) else {
        panic!("{path}: not an object")
    };
    match members.iter_mut().find(|(k, _)| k == key) {
        Some((_, old)) => *old = value,
        None => members.push((key.to_string(), value)),
    }
}

fn remove_member(v: &mut Value, path: &str, key: &str) {
    let Value::Obj(members) = at(v, path) else {
        panic!("{path}: not an object")
    };
    members.retain(|(k, _)| k != key);
}

fn num(text: &str) -> Value {
    Value::Num(text.to_string())
}

fn le(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn le32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn le16(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

const POS: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const BIND: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// A skinned triangle with parts replaced.
fn skinned(pos: &[f32], idx: &[u32], bix: &[u16], bwt: &[f32]) -> Vec<u8> {
    tuxb::encode(
        tuxb::KIND_MESH,
        &[
            (b"POS ", Elem::F32, 3, 0, &le(pos)),
            (b"IDX ", Elem::U32, 1, 0, &le32(idx)),
            (b"BIX ", Elem::U16, 1, 0, &le16(bix)),
            (b"BWT ", Elem::F32, 1, 0, &le(bwt)),
            (b"BIND", Elem::F32, 12, 0, &le(&BIND)),
        ],
    )
}

/// Frames of two joints; `rotation` is each joint's quaternion.
fn trs(frames: usize, rotation: [f32; 4]) -> Vec<u8> {
    let mut joint = vec![0.0, 0.0, 0.0];
    joint.extend(rotation);
    joint.extend([1.0, 1.0, 1.0]);
    let all: Vec<f32> = joint
        .iter()
        .cycle()
        .take(10 * 2 * frames)
        .copied()
        .collect();
    tuxb::encode(tuxb::KIND_CLIP, &[(b"TRS ", Elem::F32, 10, 0, &le(&all))])
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Error,
    Warning,
}

struct Case {
    group: &'static str,
    code: &'static str,
    kind: Kind,
    /// Compared against an untouched export (group 11).
    against: bool,
    run: fn(&U),
}

macro_rules! err {
    ($group:expr, $code:expr, $run:expr) => {
        Case {
            group: $group,
            code: $code,
            kind: Kind::Error,
            against: false,
            run: $run,
        }
    };
}

macro_rules! warn {
    ($group:expr, $code:expr, $run:expr) => {
        Case {
            group: $group,
            code: $code,
            kind: Kind::Warning,
            against: false,
            run: $run,
        }
    };
}

fn nan() -> Value {
    s("NaN")
}

fn cases() -> Vec<Case> {
    vec![
        // 1. manifest
        err!("manifest", "missing_manifest", |u| u
            .remove("manifest.json")),
        err!("manifest", "bad_manifest", |u| u
            .put("manifest.json", b"{\n")),
        err!("manifest", "unknown_format", |u| u
            .edit("manifest.json", |m| { set(m, "format", s("other")) })),
        err!("manifest", "unknown_version", |u| u
            .edit("manifest.json", |m| {
                set(m, "format_version", n(3))
            })),
        err!("manifest", "unsorted_manifest", |u| u.edit(
            "manifest.json",
            |m| {
                let Value::Arr(items) = at(m, "assets") else {
                    panic!()
                };
                items.reverse();
            }
        )),
        err!("manifest", "error_diagnostic", |u| u.edit(
            "manifest.json",
            |m| {
                put_member(
                    m,
                    "",
                    "diagnostics",
                    Value::Arr(vec![json::obj([
                        ("severity", s("error")),
                        ("code", s("id_collision")),
                        ("where", s("Assets/Game/Main.unity#1-0")),
                        ("message", s("two objects with one id")),
                    ])]),
                );
            }
        )),
        err!("manifest", "missing_file", |u| u.remove(SCENE_FILE)),
        err!("manifest", "duplicate_guid", |u| u.edit(
            "manifest.json",
            |m| {
                set(m, "assets[1].guid", s(SCENE));
            }
        )),
        err!("manifest", "bad_file_name", |u| u.edit(
            "manifest.json",
            |m| {
                set(m, "assets[0].file", s("../outside.json"));
            }
        )),
        err!("manifest", "duplicate_file", |u| u.edit(
            "manifest.json",
            |m| {
                let first = at(m, "assets[0].file").as_str().unwrap().to_string();
                set(m, "assets[1].file", s(&first));
            }
        )),
        err!("manifest", "manifest_mismatch", |u| u.edit(
            "manifest.json",
            |m| {
                set(m, "assets[0].main", s("1"));
            }
        )),
        err!("manifest", "unlisted_file", |u| u.put("stray.txt", b"x")),
        // The order of `scenes` (§4.1): the build's scenes count up from 0.
        err!("manifest", "unsorted_manifest", |u| u.edit(
            "manifest.json",
            |m| {
                set(m, "scenes[0].build_index", n(1));
            }
        )),
        // 2. text
        err!("text", "bom", |u| u
            .text(PREFAB_FILE, |t| format!("\u{feff}{t}"))),
        err!("text", "bad_utf8", |u| {
            let mut b = u.bytes(PREFAB_FILE);
            b.insert(3, 0xFF);
            u.put(PREFAB_FILE, &b);
        }),
        err!("text", "bad_line_ends", |u| u
            .text(PREFAB_FILE, |t| t.replacen('\n', "\r\n", 1))),
        err!("text", "bad_final_newline", |u| u.text(PREFAB_FILE, |t| {
            t.trim_end_matches('\n').to_string()
        })),
        err!("text", "bad_json", |u| u
            .text(PREFAB_FILE, |t| t.replace("\"kind\": ", "\"kind\" "))),
        err!("text", "bad_key", |u| u.edit(PREFAB_FILE, |d| {
            put_member(d, "", "Bad Key", n(1));
        })),
        err!("text", "duplicate_key", |u| u.text(PREFAB_FILE, |t| {
            t.replace(
                "  \"kind\": \"prefabs\",\n",
                "  \"kind\": \"prefabs\",\n  \"kind\": \"prefabs\",\n",
            )
        })),
        err!("text", "unsorted_keys", |u| u.text(PREFAB_FILE, |t| {
            let mut lines: Vec<&str> = t.lines().collect();
            lines.swap(1, 2);
            lines.join("\n") + "\n"
        })),
        err!("text", "non_canonical_json", |u| u.text(PREFAB_FILE, |t| {
            t.replace("\n  \"kind\"", "\n   \"kind\"")
        })),
        err!("text", "missing_field", |u| u.edit(SCENE_FILE, |d| {
            remove_member(d, "render_settings", "fog");
        })),
        err!("text", "bad_field", |u| u.edit(SCENE_FILE, |d| {
            set(d, "render_settings.fog", s("yes"));
        })),
        warn!("text", "unknown_enum", |u| u.edit(SCENE_FILE, |d| {
            set(d, "render_settings.ambient_mode", s("from_the_future"));
        })),
        // 3. ids
        err!("ids", "duplicate_id", |u| u.edit(SCENE_FILE, |d| {
            set(d, "objects[1].id", s("10-0"));
        })),
        err!("ids", "bad_parent", |u| u.edit(SCENE_FILE, |d| {
            set(d, "objects[2].parent", s("nope"));
        })),
        err!("ids", "bad_order", |u| u.edit(SCENE_FILE, |d| {
            let Value::Arr(objects) = at(d, "objects") else {
                panic!()
            };
            let bone = objects.remove(4);
            objects.push(bone);
        })),
        err!("ids", "bad_path", |u| u.edit(SCENE_FILE, |d| {
            set(d, "objects[1].path", s("Wrong"));
        })),
        err!("ids", "duplicate_file_id", |u| u.edit(MESHES_FILE, |d| {
            set(d, "meshes[1].file_id", s("4300000"));
        })),
        err!("ids", "bad_file_id", |u| u.edit(MESHES_FILE, |d| {
            set(d, "meshes[1].file_id", s("abc"));
        })),
        err!("ids", "unsorted_section", |u| u.edit(MESHES_FILE, |d| {
            let Value::Arr(items) = at(d, "meshes") else {
                panic!()
            };
            items.reverse();
        })),
        // 4. transforms
        err!("transforms", "non_finite_transform", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(d, "objects[0].world[3]", nan());
            }
        )),
        err!("transforms", "bad_quaternion", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(
                    d,
                    "objects[1].local.r",
                    Value::Arr(vec![num("0"), num("0"), num("0"), num("2")]),
                );
            }
        )),
        err!("transforms", "world_mismatch", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(d, "objects[2].world[3]", num("9"));
            }
        )),
        warn!("transforms", "non_uniform_scale", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(
                    d,
                    "objects[0].local.s",
                    Value::Arr(vec![num("1"), num("2"), num("1")]),
                );
                set(d, "objects[0].world[5]", num("2"));
            }
        )),
        warn!("transforms", "negative_scale", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(
                    d,
                    "objects[0].local.s",
                    Value::Arr(vec![num("-1"), num("1"), num("1")]),
                );
                set(d, "objects[0].world[0]", num("-1"));
            }
        )),
        // 5. references
        err!("references", "dangling_reference", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(d, "objects[2].components[0].props.mesh.file_id", s("999"));
            }
        )),
        err!("references", "wrong_owner", |u| u.edit(SCENE_FILE, |d| {
            set(
                d,
                "objects[0].components[7].fields[1].value.object",
                s("20-0"),
            );
        })),
        // 6. prefabs
        err!("prefabs", "bad_prefab_root", |u| u.edit(SCENE_FILE, |d| {
            set(d, "objects[5].prefab.root", s("10-0"));
        })),
        err!("prefabs", "dangling_source", |u| u.edit(SCENE_FILE, |d| {
            // The asset is gone, but the instance still says it is a prefab.
            let mut missing = Value::Obj(vec![("missing".into(), Value::Bool(true))]);
            std::mem::swap(at(d, "objects[5].instance.asset"), &mut missing);
        })),
        err!("prefabs", "dangling_target", |u| u.edit(SCENE_FILE, |d| {
            // What an override of something that is gone used to export as.
            set(
                d,
                "objects[5].instance.modifications[0].target",
                Value::Null,
            );
        })),
        err!("prefabs", "bad_target_path", |u| u.edit(SCENE_FILE, |d| {
            set(
                d,
                "objects[5].instance.modifications[0].target_path",
                s("x"),
            );
        })),
        err!("prefabs", "bad_added", |u| u.edit(SCENE_FILE, |d| {
            set(
                d,
                "objects[5].instance.added_objects",
                Value::Arr(vec![s("nope")]),
            );
        })),
        // 7. binaries
        err!("binaries", "missing_file", |u| u
            .remove(&U::bin(&u.triangle))),
        err!("binaries", "hash_mismatch", |u| u
            .put(&U::bin(&u.triangle), &spare())),
        err!("binaries", "bad_bin_size", |u| u.edit(
            "manifest.json",
            |m| {
                let Value::Arr(bins) = at(m, "bins") else {
                    panic!()
                };
                for b in bins.iter_mut() {
                    if b.str("kind") == Some("mesh") {
                        set(b, "bytes", n(1));
                    }
                }
            }
        )),
        err!("binaries", "bad_tuxb", |u| {
            u.swap_bin(
                &u.triangle,
                b"this is not a container at all, but it is long enough...",
            );
        }),
        err!("binaries", "bad_bin_kind", |u| u.edit(
            "manifest.json",
            |m| {
                let Value::Arr(bins) = at(m, "bins") else {
                    panic!()
                };
                for b in bins.iter_mut() {
                    if b.str("kind") == Some("clip") {
                        set(b, "kind", s("mesh"));
                    }
                }
            }
        )),
        err!("binaries", "missing_bin", |u| u.edit(MESHES_FILE, |d| {
            set(d, "meshes[0].data", s("00000000000000000000000000000000"));
        })),
        warn!("binaries", "unused_bin", |u| {
            let bytes = spare();
            let hash = sha256::bin_name(&bytes);
            u.put(&U::bin(&hash), &bytes);
            u.edit("manifest.json", |m| {
                let Value::Arr(bins) = at(m, "bins") else {
                    panic!()
                };
                bins.push(json::obj([
                    ("hash", s(&hash)),
                    ("kind", s("mesh")),
                    ("bytes", n(bytes.len() as u64)),
                ]));
                bins.sort_by(|a, b| a.str("hash").cmp(&b.str("hash")));
            });
        }),
        // 8. meshes
        err!("meshes", "bad_stream_order", |u| {
            let bytes = tuxb::encode(
                tuxb::KIND_MESH,
                &[
                    (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
                    (b"POS ", Elem::F32, 3, 0, &le(&POS)),
                ],
            );
            u.swap_bin(&u.triangle, &bytes);
        }),
        err!("meshes", "bad_stream_layout", |u| {
            let bytes = tuxb::encode(
                tuxb::KIND_MESH,
                &[
                    (b"POS ", Elem::F32, 2, 0, &le(&POS[..6])),
                    (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
                ],
            );
            u.swap_bin(&u.triangle, &bytes);
        }),
        err!("meshes", "bad_stream_count", |u| {
            let bytes = tuxb::encode(
                tuxb::KIND_MESH,
                &[
                    (b"POS ", Elem::F32, 3, 0, &le(&POS[..6])),
                    (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
                ],
            );
            u.swap_bin(&u.triangle, &bytes);
        }),
        err!("meshes", "bad_submesh_range", |u| u.edit(
            MESHES_FILE,
            |d| {
                set(d, "meshes[0].submeshes[0].index_count", n(2));
            }
        )),
        err!("meshes", "index_out_of_range", |u| {
            let bytes = tuxb::encode(
                tuxb::KIND_MESH,
                &[
                    (b"POS ", Elem::F32, 3, 0, &le(&POS)),
                    (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 7])),
                ],
            );
            u.swap_bin(&u.triangle, &bytes);
        }),
        err!("meshes", "non_finite_position", |u| {
            let mut pos = POS;
            pos[4] = f32::NAN;
            let bytes = tuxb::encode(
                tuxb::KIND_MESH,
                &[
                    (b"POS ", Elem::F32, 3, 0, &le(&pos)),
                    (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
                ],
            );
            u.swap_bin(&u.triangle, &bytes);
        }),
        err!("meshes", "bone_index_out_of_range", |u| {
            u.swap_bin(
                &u.skinned,
                &skinned(&POS, &[0, 1, 2], &[0, 0, 5], &[1.0, 1.0, 1.0]),
            );
        }),
        err!("meshes", "bad_weights", |u| {
            u.swap_bin(
                &u.skinned,
                &skinned(&POS, &[0, 1, 2], &[0, 0, 0], &[0.5, 1.0, 1.0]),
            );
        }),
        err!("meshes", "bone_count_mismatch", |u| u.edit(
            SCENE_FILE,
            |d| {
                let Value::Arr(bones) = at(d, "objects[3].components[0].props.bones") else {
                    panic!()
                };
                let first = bones[0].clone();
                bones.push(first);
            }
        )),
        warn!("meshes", "material_count_mismatch", |u| u.edit(
            SCENE_FILE,
            |d| {
                set(
                    d,
                    "objects[2].components[1].props.materials",
                    Value::Arr(vec![]),
                );
            }
        )),
        warn!("meshes", "large_mesh", |u| u.edit(MESHES_FILE, |d| {
            set(d, "meshes[0].vertex_count", n(70000));
        })),
        warn!("meshes", "large_skeleton", |u| u.edit(MESHES_FILE, |d| {
            set(d, "meshes[1].bind_pose_count", n(33));
        })),
        warn!("meshes", "empty_bones", |u| u.edit(SCENE_FILE, |d| {
            set(
                d,
                "objects[3].components[0].props.bones",
                Value::Arr(vec![]),
            );
        })),
        // 9. animation
        err!("animation", "bad_clip_time", |u| u.edit(MODEL_FILE, |d| {
            set(d, "clips[0].length", s("Infinity"));
        })),
        err!("animation", "bad_frame_count", |u| u.edit(
            MODEL_FILE,
            |d| {
                set(d, "clips[0].samples[0].frame_count", n(5));
            }
        )),
        err!("animation", "bad_joints", |u| u.edit(MODEL_FILE, |d| {
            set(d, "clips[0].samples[0].joints", Value::Arr(vec![s("100")]));
        })),
        err!("animation", "bad_sample_count", |u| {
            u.swap_bin(&u.clip, &trs(30, [0.0, 0.0, 0.0, 1.0]));
        }),
        err!("animation", "bad_stream_layout", |u| {
            let bytes = tuxb::encode(
                tuxb::KIND_CLIP,
                &[(b"TRS ", Elem::F32, 9, 0, &le(&[0.0; 9 * 62]))],
            );
            u.swap_bin(&u.clip, &bytes);
        }),
        err!("animation", "bad_sample_rotation", |u| {
            u.swap_bin(&u.clip, &trs(31, [0.0, 0.0, 0.0, 0.0]));
        }),
        err!("animation", "duplicate_state", |u| u.edit(
            CONTROLLER_FILE,
            |d| {
                let Value::Arr(states) = at(d, "controllers[0].layers[0].machine.states") else {
                    panic!()
                };
                let first = states[0].clone();
                states.push(first);
            }
        )),
        err!("animation", "dangling_state", |u| u.edit(
            CONTROLLER_FILE,
            |d| {
                set(
                    d,
                    "controllers[0].layers[0].machine.states[0].transitions[0].to_state",
                    s("Nope"),
                );
            }
        )),
        err!("animation", "duplicate_parameter", |u| u.edit(
            CONTROLLER_FILE,
            |d| {
                let Value::Arr(parameters) = at(d, "controllers[0].parameters") else {
                    panic!()
                };
                let first = parameters[0].clone();
                parameters.push(first);
            }
        )),
        err!("animation", "dangling_parameter", |u| {
            u.edit(CONTROLLER_FILE, |d| {
            set(d, "controllers[0].layers[0].machine.states[0].transitions[0].conditions[0].parameter", s("Nope"));
        })
        }),
        err!("animation", "bad_synced_layer", |u| u.edit(
            CONTROLLER_FILE,
            |d| {
                set(d, "controllers[0].layers[1].synced_layer", n(5));
            }
        )),
        // 10. media
        err!("media", "missing_image", |u| u.remove(IMAGE)),
        err!("media", "bad_image", |u| u
            .put(IMAGE, b"not an image at all")),
        err!("media", "sprite_out_of_bounds", |u| u.edit(
            TEXTURES_FILE,
            |d| {
                // Inside the 8 x 4 the platform imported, but 64 wide against the source's 32.
                set(
                    d,
                    "sprites[0].rect",
                    Value::Arr(vec![num("0"), num("0"), num("64"), num("16")]),
                );
            }
        )),
        err!("media", "missing_file", |u| u.remove(SOUND)),
        // 11. determinism
        Case {
            group: "determinism",
            code: "differs",
            kind: Kind::Error,
            against: true,
            run: |u| u.text(SCENE_FILE, |t| t.replace("\"MainCamera\"", "\"Respawn\"")),
        },
    ]
}

/// The report of a case as `(group of the first failure, codes of errors, codes of warnings)`.
fn run(case: &Case, index: usize) -> (Option<String>, BTreeSet<String>, BTreeSet<String>) {
    let u = U::new(&format!("{index}"));
    (case.run)(&u);
    let pristine = case.against.then(|| U::new(&format!("{index}-pristine")));
    let report = check(
        &u.dir,
        &Options {
            against: pristine.as_ref().map(|p| p.dir.clone()),
        },
    );
    (
        report.failed.map(str::to_string),
        report.errors.iter().map(|e| e.code.to_string()).collect(),
        report.warnings.iter().map(|e| e.code.to_string()).collect(),
    )
}

#[test]
fn the_universe_passes_every_group_without_a_warning() {
    let u = U::new("base");
    let report = check(&u.dir, &Options::default());
    assert!(report.ok(), "{}", report.text());
    assert_eq!(report.passed.len(), 10, "{}", report.text());
    assert!(report.warnings.is_empty(), "{}", report.text());
}

#[test]
fn every_case_fires_its_code_in_its_group() {
    let mut wrong = Vec::new();
    for (i, case) in cases().iter().enumerate() {
        let (first, errors, warnings) = run(case, i);
        let fired = match case.kind {
            Kind::Error => errors.contains(case.code) && first.as_deref() == Some(case.group),
            Kind::Warning => warnings.contains(case.code),
        };
        if !fired {
            wrong.push(format!(
                "{} {}: failed first in {first:?}, errors {errors:?}, warnings {warnings:?}",
                case.group, case.code
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The codes the spec's §12.2 lists: `(group, code)` of the failures, and the
/// warnings' codes.
fn spec_codes() -> (BTreeSet<(String, String)>, BTreeSet<String>) {
    let spec = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/unity/EXPORT_FORMAT.md"),
    )
    .unwrap();
    let ticks = |line: &str| -> Vec<String> {
        line.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    };
    let table = spec
        .split("The failures, by name")
        .nth(1)
        .expect("the failures table");
    let mut failures = BTreeSet::new();
    for line in table.lines() {
        if line.starts_with("Warnings, never errors") {
            break;
        }
        if let Some(rest) = line.strip_prefix("| `") {
            let Some((group, codes)) = rest.split_once("` |") else {
                continue;
            };
            for code in ticks(codes) {
                failures.insert((group.to_string(), code));
            }
        }
    }
    let warnings_text = table
        .split("Warnings, never errors")
        .nth(1)
        .expect("the warnings paragraph");
    let paragraph: &str = warnings_text.split("\n\n").next().unwrap();
    let warnings = ticks(&paragraph.replace('\n', " "))
        .into_iter()
        .filter(|t| t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .collect();
    (failures, warnings)
}

#[test]
fn the_cases_and_the_specs_table_name_the_same_codes() {
    let (failures, warnings) = spec_codes();
    let mut have_failures = BTreeSet::new();
    let mut have_warnings = BTreeSet::new();
    for case in cases() {
        match case.kind {
            Kind::Error => {
                have_failures.insert((case.group.to_string(), case.code.to_string()));
            }
            Kind::Warning => {
                have_warnings.insert(case.code.to_string());
            }
        }
    }
    assert!(
        failures.len() >= 70,
        "the spec's table was not read: {failures:?}"
    );
    let missing: Vec<_> = failures.difference(&have_failures).collect();
    let unknown: Vec<_> = have_failures.difference(&failures).collect();
    assert!(
        missing.is_empty(),
        "failure codes of the spec with no case: {missing:?}"
    );
    assert!(
        unknown.is_empty(),
        "cases for codes the spec does not list: {unknown:?}"
    );
    let missing: Vec<_> = warnings.difference(&have_warnings).collect();
    let unknown: Vec<_> = have_warnings.difference(&warnings).collect();
    assert!(
        missing.is_empty(),
        "warning codes of the spec with no case: {missing:?}"
    );
    assert!(
        unknown.is_empty(),
        "cases for warnings the spec does not list: {unknown:?}"
    );
}

/// What `check` says after `edit` changed one thing in the universe.
fn after(
    name: &str,
    edit: impl FnOnce(&U),
) -> (Option<String>, BTreeSet<String>, BTreeSet<String>) {
    let u = U::new(name);
    edit(&u);
    let report = check(&u.dir, &Options::default());
    (
        report.failed.map(str::to_string),
        report.errors.iter().map(|e| e.code.to_string()).collect(),
        report.warnings.iter().map(|e| e.code.to_string()).collect(),
    )
}

/// A field of a typed part holds what the format does not allow: the text
/// group refuses it by name (§12.2 group 2, "required fields are present with
/// the right types").
#[test]
fn a_typed_field_that_is_not_what_the_format_says_is_refused_where_it_is() {
    // (file, member to damage, what to put there or None to remove it, code)
    let cases: Vec<(&str, &str, Option<Value>, &str)> = vec![
        // f32 has at most 9 significant digits; u32 and i32 their ranges.
        (
            SCENE_FILE,
            "objects[0].components[2].props.intensity",
            Some(num("0.123456789012")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[2].props.intensity",
            Some(num("1E+39")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[2].props.culling_mask",
            Some(num("4294967296")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[6].props.priority",
            Some(num("2147483648")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[6].props.priority",
            Some(num("1.5")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[0].props.size",
            Some(Value::Arr(vec![num("1"), num("1")])),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[0].props.size",
            None,
            "missing_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[1].props.interpolation",
            Some(n(1)),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[3].props.rect",
            None,
            "missing_field",
        ),
        (
            SCENE_FILE,
            "objects[0].components[4].props.lods[0].renderers",
            Some(s("x")),
            "bad_field",
        ),
        (SCENE_FILE, "objects[8].rect.pivot", None, "missing_field"),
        (
            SCENE_FILE,
            "render_settings.fog_density",
            Some(s("dense")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "render_settings.sun",
            Some(Value::Obj(vec![("file_id".into(), s("1"))])),
            "bad_field",
        ),
        // A malformed reference is refused, not skipped.
        (
            SCENE_FILE,
            "objects[2].components[0].props.mesh.file_id",
            Some(s("abc")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[2].components[0].props.mesh.guid",
            Some(s("not-a-guid")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[2].components[0].props.mesh.type",
            Some(s("")),
            "bad_field",
        ),
        (
            SCENE_FILE,
            "objects[2].components[0].props.mesh",
            Some(Value::Obj(vec![("missing".into(), Value::Bool(false))])),
            "bad_field",
        ),
        // A prefab instance says what became of the overrides it cannot place.
        (
            SCENE_FILE,
            "objects[5].instance.orphan_modifications",
            None,
            "missing_field",
        ),
        (
            SCENE_FILE,
            "objects[5].instance.orphan_modifications[0].value",
            Some(n(1)),
            "bad_field",
        ),
        // project.json
        (
            "project.json",
            "physics.gravity",
            Some(Value::Arr(vec![num("1"), num("2")])),
            "bad_field",
        ),
        ("project.json", "time.fixed_timestep", None, "missing_field"),
        (
            "project.json",
            "quality.levels[0].fields",
            Some(s("x")),
            "bad_field",
        ),
        (
            "project.json",
            "sorting_layers[0].unique_id",
            Some(s("0")),
            "bad_field",
        ),
        // Imports, materials, textures, audio
        (
            MODEL_FILE,
            "model_import.max_bones_per_vertex",
            None,
            "missing_field",
        ),
        (
            MODEL_FILE,
            "avatars[0].settings.arm_stretch",
            Some(s("x")),
            "bad_field",
        ),
        (MODEL_FILE, "clips[0].root.level", None, "missing_field"),
        (
            MODEL_FILE,
            "clips[0].curves[0].curve.keys[0]",
            Some(Value::Arr(vec![num("0"), num("1")])),
            "bad_field",
        ),
        (
            MATERIALS_FILE,
            "materials[0].state.cutoff",
            Some(s("x")),
            "bad_field",
        ),
        (
            MATERIALS_FILE,
            "materials[0].properties[1].value",
            Some(Value::Arr(vec![num("1")])),
            "bad_field",
        ),
        (
            MATERIALS_FILE,
            "materials[0].properties[3].max",
            None,
            "missing_field",
        ),
        (
            MATERIALS_FILE,
            "materials[0].urp.base_color",
            Some(s("white")),
            "bad_field",
        ),
        (
            TEXTURES_FILE,
            "texture_import.max_size",
            Some(num("-1")),
            "bad_field",
        ),
        (
            TEXTURES_FILE,
            "texture_import.platforms[0].format",
            None,
            "missing_field",
        ),
        (
            AUDIO_FILE,
            "audio_import.quality",
            Some(s("high")),
            "bad_field",
        ),
        // Controllers
        (
            CONTROLLER_FILE,
            "controllers[0].layers[0].default_weight",
            None,
            "missing_field",
        ),
        (
            CONTROLLER_FILE,
            "controllers[0].layers[0].machine.exit_transitions",
            None,
            "missing_field",
        ),
        (
            CONTROLLER_FILE,
            "controllers[0].layers[0].machine.states[0].behaviours",
            None,
            "missing_field",
        ),
        (
            CONTROLLER_FILE,
            "controllers[0].layers[0].machine.states[0].transitions[0].duration",
            Some(s("x")),
            "bad_field",
        ),
        (
            CONTROLLER_FILE,
            "controllers[0].layers[1].state_overrides[0].motion",
            Some(s("x")),
            "bad_field",
        ),
        // The field dump
        (
            DATA_FILE,
            "scriptable_objects[0].fields[5].value",
            Some(s("1.5")),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[7].value",
            Some(n(1)),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[10].value",
            Some(Value::Arr(vec![num("1")])),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[21].value",
            Some(s("xyz")),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[26].value.keys[0]",
            Some(Value::Arr(vec![num("0")])),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[29].value",
            Some(Value::Obj(vec![])),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[31].element_kind",
            None,
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[31].value",
            Some(Value::Arr(vec![s("x"), num("1")])),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[34].value",
            Some(Value::Obj(vec![("fields".into(), Value::Arr(vec![]))])),
            "bad_field",
        ),
        (
            DATA_FILE,
            "scriptable_objects[0].fields[35].value",
            Some(Value::Obj(vec![("exposed_name".into(), s("a"))])),
            "bad_field",
        ),
    ];
    let mut wrong = Vec::new();
    for (i, (file, path, value, code)) in cases.iter().enumerate() {
        let (first, errors, _) = after(&format!("schema-{i}"), |u| {
            u.edit(file, |d| match value {
                Some(v) => set(d, path, v.clone()),
                None => {
                    let (parent, key) = path.rsplit_once('.').unwrap();
                    remove_member(d, parent, key);
                }
            })
        });
        if !errors.contains(*code) || first.as_deref() != Some("text") {
            wrong.push(format!(
                "{file} {path}: first {first:?}, errors {errors:?}, wanted {code}"
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// A number that cannot be a clip's time is named, not a panic (the count of
/// frames is computed from it).
#[test]
fn a_clip_time_that_cannot_be_counted_is_refused_by_name() {
    for (field, value) in [
        ("length", num("1E+30")),
        ("length", num("-1")),
        ("length", s("NaN")),
        ("frame_rate", s("Infinity")),
        ("frame_rate", num("3E+38")),
    ] {
        let (first, errors, _) = after("clip-time", |u| {
            u.edit(MODEL_FILE, |d| {
                set(d, &format!("clips[0].{field}"), value.clone())
            })
        });
        assert!(
            errors.contains("bad_clip_time") && first.as_deref() == Some("animation"),
            "{field}: {first:?} {errors:?}"
        );
    }
}

/// A vertex that no bone influences has weights of 0 and is valid.
#[test]
fn an_unweighted_vertex_is_valid_and_a_half_weighted_one_is_not() {
    let (_, errors, _) = after("unweighted", |u| {
        u.swap_bin(
            &u.skinned,
            &skinned(&POS, &[0, 1, 2], &[0, 0, 0], &[1.0, 0.0, 1.0]),
        );
    });
    assert!(errors.is_empty(), "{errors:?}");
}

/// The diagnostics the exporter can add are in the spec's list (§4.1).
#[test]
fn the_exporters_diagnostic_codes_are_in_the_spec() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec = std::fs::read_to_string(root.join("docs/unity/EXPORT_FORMAT.md")).unwrap();
    let listed: BTreeSet<String> = spec
        .split("Diagnostic codes:")
        .nth(1)
        .and_then(|t| t.split("\n\n").next())
        .expect("the diagnostic codes paragraph")
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|t| t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .filter(|t| !["error", "warning", "info"].contains(t))
        .map(str::to_string)
        .collect();
    assert!(listed.len() >= 10, "{listed:?}");

    // `AddDiagnostic("warning", "code", ...)` and `Code = "code"` in the exporter's sources.
    let mut used = BTreeSet::new();
    let dir = root.join("tools/unity/exporter/Editor");
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for piece in text.split("AddDiagnostic(").skip(1) {
            // A call with literals: `AddDiagnostic("warning", "code", ...)`.
            if !piece.starts_with('"') {
                continue;
            }
            let mut quoted = piece.split('"').skip(1).step_by(2);
            let (_severity, code) = (quoted.next(), quoted.next());
            if let Some(code) = code {
                used.insert(code.to_string());
            }
        }
        for piece in text.split("Code = \"").skip(1) {
            let code = piece.split('"').next().unwrap();
            if !code.is_empty() {
                used.insert(code.to_string());
            }
        }
    }
    assert!(
        used.len() >= 8,
        "the exporter's sources were not read: {used:?}"
    );
    let unknown: Vec<_> = used.difference(&listed).collect();
    let unused: Vec<_> = listed.difference(&used).collect();
    assert!(
        unknown.is_empty(),
        "diagnostic codes the exporter writes and the spec does not list: {unknown:?}"
    );
    assert!(
        unused.is_empty(),
        "diagnostic codes of the spec that no exporter source writes: {unused:?}"
    );
}
