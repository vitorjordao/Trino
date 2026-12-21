//! Groups 7 to 11: binaries, meshes, animation, images and audio, and the
//! byte-for-byte comparison of two exports; and the summary.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::structure::escape_name;
use super::text::walk;
use super::{Cx, Summary};
use crate::export::{Document, Export, Resolved};
use crate::json::Value;
use crate::sha256::bin_name;
use crate::tuxb::{self, Elem, KIND_CLIP, KIND_MESH, Stream, Tuxb};

/// Every `data` hash the documents name, with the kind it must be.
fn named_bins(export: &Export) -> Vec<(&Document, String, &str, &'static str)> {
    let mut out = Vec::new();
    for doc in &export.documents {
        for mesh in doc.json.arr("meshes") {
            if let Some(hash) = mesh.str("data") {
                let at = format!("meshes#{}", mesh.str("file_id").unwrap_or("?"));
                out.push((doc, at, hash, "mesh"));
            }
        }
        for clip in doc.json.arr("clips") {
            for sample in clip.arr("samples") {
                if let Some(hash) = sample.str("data") {
                    let at = format!("clips#{}", clip.str("file_id").unwrap_or("?"));
                    out.push((doc, at, hash, "clip"));
                }
            }
        }
    }
    out
}

/// Group 7.
pub(super) fn binaries(cx: &mut Cx, export: &Export) {
    let mut kinds: HashMap<&str, &str> = HashMap::new();
    for bin in export.manifest.arr("bins") {
        let hash = bin.str("hash").unwrap_or("");
        let kind = bin.str("kind").unwrap_or("");
        kinds.insert(hash, kind);
        let file = format!("bin/{hash}.tuxb");
        let bytes = match export.read_bin(hash) {
            Ok(b) => b,
            Err(e) => {
                cx.err("missing_file", &file, "", e);
                continue;
            }
        };
        let actual = bin_name(&bytes);
        if actual != hash {
            cx.err(
                "hash_mismatch",
                &file,
                "",
                format!("the content's SHA-256 starts with {actual}: the name must be that"),
            );
        }
        if bin.at("bytes").as_u64() != Some(bytes.len() as u64) {
            cx.err(
                "bad_bin_size",
                &file,
                "",
                format!(
                    "{} bytes, but the manifest says {:?}",
                    bytes.len(),
                    bin.at("bytes").as_u64()
                ),
            );
        }
        match tuxb::parse(&bytes) {
            Err(e) => cx.err("bad_tuxb", &file, "", e.0),
            Ok(parsed) => {
                let expected = match kind {
                    "mesh" => Some(KIND_MESH),
                    "clip" => Some(KIND_CLIP),
                    _ => None,
                };
                if expected.is_some_and(|k| k != parsed.kind) {
                    cx.err(
                        "bad_bin_kind",
                        &file,
                        "",
                        format!(
                            "the manifest says {kind:?}, the header says kind {}",
                            parsed.kind
                        ),
                    );
                }
            }
        }
    }

    let mut used: HashSet<&str> = HashSet::new();
    for (doc, at, hash, kind) in named_bins(export) {
        used.insert(hash);
        match kinds.get(hash) {
            None => cx.err(
                "missing_bin",
                &doc.file,
                &at,
                format!("`data` names {hash}, which `bins` does not list"),
            ),
            Some(k) if *k != kind => cx.err(
                "bad_bin_kind",
                &doc.file,
                &at,
                format!("`data` names {hash}, a {k:?} binary, where a {kind:?} one belongs"),
            ),
            Some(_) => {}
        }
    }
    for hash in kinds.keys() {
        if !used.contains(hash) {
            cx.warn(
                "unused_bin",
                &format!("bin/{hash}.tuxb"),
                "",
                "no document names this binary",
            );
        }
    }
}

/// The streams of a mesh in the order the format writes them (§7.1).
fn mesh_rank(s: &Stream) -> Option<(u32, u16, u32)> {
    let tag = &s.tag;
    let base = match tag {
        b"POS " => 0,
        b"NRM " => 1,
        b"TAN " => 2,
        b"COL " => 3,
        [b'U', b'V', d @ b'0'..=b'7', b' '] => 4 + (*d - b'0') as u32,
        b"IDX " => 12,
        b"BIX " => 13,
        b"BWT " => 14,
        b"BIND" => 15,
        // A blend-shape frame's three streams, frame by frame.
        b"BSDP" => return Some((16, s.index, 0)),
        b"BSDN" => return Some((16, s.index, 1)),
        b"BSDT" => return Some((16, s.index, 2)),
        _ => return None,
    };
    Some((base, 0, 0))
}

fn topology_size(topology: &str) -> Option<u64> {
    Some(match topology {
        "triangles" => 3,
        "quads" => 4,
        "lines" => 2,
        "line_strip" | "points" => 1,
        _ => return None,
    })
}

fn check_mesh(cx: &mut Cx, file: &str, at: &str, mesh: &Value, t: &Tuxb) {
    let uint = |key: &str| mesh.at(key).as_u64().unwrap_or(0);
    let (vertices, indices) = (uint("vertex_count"), uint("index_count"));
    let (influences, bind_poses) = (uint("bones_per_vertex"), uint("bind_pose_count"));

    // Known streams in the format's order; unknown tags are skipped.
    let mut last = None;
    for s in &t.streams {
        let Some(rank) = mesh_rank(s) else { continue };
        if last.is_some_and(|l| l >= rank) {
            cx.err(
                "bad_stream_order",
                file,
                at,
                format!("stream {:?} is out of the format's order", s.tag_str()),
            );
        }
        last = Some(rank);

        let (elem, comps, count): (&[Elem], std::ops::RangeInclusive<u64>, u64) = match &s.tag {
            b"POS " | b"NRM " | b"BSDP" | b"BSDN" | b"BSDT" => (&[Elem::F32], 3..=3, vertices),
            b"TAN " => (&[Elem::F32], 4..=4, vertices),
            b"COL " => (&[Elem::U8, Elem::F32], 4..=4, vertices),
            b"IDX " => (&[Elem::U32], 1..=1, indices),
            b"BIX " => (&[Elem::U16], influences..=influences, vertices),
            b"BWT " => (&[Elem::F32], influences..=influences, vertices),
            b"BIND" => (&[Elem::F32], 12..=12, bind_poses),
            _ => (&[Elem::F32], 2..=4, vertices),
        };
        if !elem.contains(&s.elem) || !comps.contains(&(s.components as u64)) {
            cx.err(
                "bad_stream_layout",
                file,
                at,
                format!(
                    "stream {:?} is {} x {}",
                    s.tag_str(),
                    s.elem.name(),
                    s.components
                ),
            );
        }
        if s.count as u64 != count {
            cx.err(
                "bad_stream_count",
                file,
                at,
                format!(
                    "stream {:?} has {} elements, the document says {count}",
                    s.tag_str(),
                    s.count
                ),
            );
        }
    }
    let has = |tag: &[u8; 4]| t.stream(tag).is_some();
    if vertices > 0 && !has(b"POS ") {
        cx.err(
            "bad_stream_count",
            file,
            at,
            format!("{vertices} vertices, but no `POS ` stream"),
        );
    }
    if indices > 0 && !has(b"IDX ") {
        cx.err(
            "bad_stream_count",
            file,
            at,
            format!("{indices} indices, but no `IDX ` stream"),
        );
    }
    if bind_poses > 0 && !has(b"BIND") {
        cx.err(
            "bad_stream_count",
            file,
            at,
            format!("{bind_poses} bind poses, but no `BIND` stream"),
        );
    }
    if influences > 0 && vertices > 0 && !(has(b"BIX ") && has(b"BWT ")) {
        cx.err(
            "bad_stream_count",
            file,
            at,
            "bones_per_vertex is set, but `BIX ` or `BWT ` is missing",
        );
    }
    if influences == 0 && (has(b"BIX ") || has(b"BWT ")) {
        cx.err(
            "bad_stream_count",
            file,
            at,
            "weight streams on a mesh with bones_per_vertex 0",
        );
    }
    for shape in mesh.arr("blend_shapes") {
        for frame in shape.arr("frames") {
            let index = frame.at("index").as_u64().unwrap_or(u64::MAX);
            if u16::try_from(index)
                .ok()
                .and_then(|i| t.stream_at(b"BSDP", i))
                .is_none()
                && vertices > 0
            {
                cx.err(
                    "bad_stream_count",
                    file,
                    at,
                    format!("blend-shape frame {index} has no `BSDP` stream"),
                );
            }
        }
    }
    if cx.errors.iter().any(|e| e.file == file && e.at == at) {
        return;
    }

    // The submeshes tile the index stream, in order.
    let mut next = 0u64;
    for (i, sub) in mesh.arr("submeshes").iter().enumerate() {
        let start = sub.at("index_start").as_u64().unwrap_or(0);
        let count = sub.at("index_count").as_u64().unwrap_or(0);
        if start != next {
            cx.err(
                "bad_submesh_range",
                file,
                at,
                format!(
                    "submesh {i} starts at index {start}, where {next} continues the one before"
                ),
            );
        }
        if let Some(size) = sub.str("topology").and_then(topology_size)
            && count % size != 0
        {
            cx.err(
                "bad_submesh_range",
                file,
                at,
                format!("submesh {i} has {count} indices, not a multiple of {size}"),
            );
        }
        next = start.saturating_add(count);
    }
    if next != indices {
        cx.err(
            "bad_submesh_range",
            file,
            at,
            format!("the submeshes cover {next} indices of {indices}"),
        );
    }

    if let Some(idx) = t.stream(b"IDX ")
        && let Some((i, v)) = idx.u32s().enumerate().find(|(_, v)| *v as u64 >= vertices)
    {
        cx.err(
            "index_out_of_range",
            file,
            at,
            format!("index {i} is {v}, but the mesh has {vertices} vertices"),
        );
    }
    if let Some(pos) = t.stream(b"POS ")
        && let Some(i) = pos.f32s().position(|v| !v.is_finite())
    {
        cx.err(
            "non_finite_position",
            file,
            at,
            format!("vertex {} has a position that is not finite", i / 3),
        );
    }
    if let Some(bix) = t.stream(b"BIX ")
        && let Some((i, v)) = bix
            .u16s()
            .enumerate()
            .find(|(_, v)| *v as u64 >= bind_poses)
    {
        cx.err(
            "bone_index_out_of_range",
            file,
            at,
            format!(
                "vertex {} names bone {v}, but the mesh has {bind_poses} bind poses",
                i / (influences.max(1) as usize)
            ),
        );
    }
    if let Some(bwt) = t.stream(b"BWT ") {
        let n = bwt.components;
        for v in 0..bwt.count {
            let sum: f64 = (0..n).map(|k| bwt.f32(v * n + k) as f64).sum();
            // A vertex no bone influences has every slot at 0 (§7.1).
            let unweighted = (0..n).all(|k| bwt.f32(v * n + k) == 0.0);
            if ((sum - 1.0).abs() > 1e-3 && !unweighted) || !sum.is_finite() {
                cx.err(
                    "bad_weights",
                    file,
                    at,
                    format!("vertex {v}'s weights add up to {sum:.5}, not 1 (or all 0)"),
                );
                break;
            }
        }
    }
}

/// The mesh entry a component's `mesh` names, when it is exported.
fn mesh_of<'a>(export: &'a Export, doc: &'a Document, reference: &Value) -> Option<&'a Value> {
    match export.resolve(doc, reference)? {
        Resolved::Entry {
            section: "meshes",
            entry,
            ..
        } => Some(entry),
        _ => None,
    }
}

/// Group 8.
pub(super) fn meshes(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        for mesh in doc.json.arr("meshes") {
            let at = format!("meshes#{}", mesh.str("file_id").unwrap_or("?"));
            let vertices = mesh.at("vertex_count").as_u64().unwrap_or(0);
            if vertices > 65_535 {
                cx.warn(
                    "large_mesh",
                    file,
                    &at,
                    format!("{vertices} vertices: over 65,535, more than one Trino model holds"),
                );
            }
            let bind_poses = mesh.at("bind_pose_count").as_u64().unwrap_or(0);
            if bind_poses > 32 {
                cx.warn(
                    "large_skeleton",
                    file,
                    &at,
                    format!("{bind_poses} bind poses: over the 32 joints of a Trino skeleton"),
                );
            }
            let Some(hash) = mesh.str("data") else {
                continue;
            };
            let Ok(bytes) = export.read_bin(hash) else {
                continue;
            };
            let Ok(parsed) = tuxb::parse(&bytes) else {
                continue;
            };
            check_mesh(cx, file, &at, mesh, &parsed);
        }

        for object in doc.objects() {
            let components = object.arr("components");
            let filter_mesh = components
                .iter()
                .find(|c| c.str("kind") == Some("mesh_filter"))
                .and_then(|c| mesh_of(export, doc, c.at("props").at("mesh")));
            for component in components {
                let at = component.str("id").unwrap_or("");
                let props = component.at("props");
                let mesh = match component.str("kind") {
                    Some("skinned_mesh_renderer") => {
                        let mesh = mesh_of(export, doc, props.at("mesh"));
                        if let Some(m) = mesh {
                            let bind_poses = m.at("bind_pose_count").as_u64().unwrap_or(0);
                            let bones = props.arr("bones").len() as u64;
                            if bones == 0 && bind_poses > 0 {
                                // `optimizeGameObjects` strips the bone
                                // transforms: the skeleton is not in the export.
                                cx.warn(
                                    "empty_bones",
                                    file,
                                    at,
                                    format!(
                                        "no bones for {bind_poses} bind poses: the hierarchy was optimized away"
                                    ),
                                );
                            } else if bones != bind_poses {
                                cx.err(
                                    "bone_count_mismatch",
                                    file,
                                    at,
                                    format!(
                                        "{bones} bones, but mesh {:?} has {bind_poses} bind poses",
                                        m.str("name").unwrap_or("")
                                    ),
                                );
                            }
                        }
                        mesh
                    }
                    Some("mesh_renderer") => filter_mesh,
                    _ => None,
                };
                if let Some(m) = mesh {
                    let (materials, submeshes) =
                        (props.arr("materials").len(), m.arr("submeshes").len());
                    if materials != submeshes {
                        cx.warn(
                            "material_count_mismatch",
                            file,
                            at,
                            format!("{materials} materials for a mesh of {submeshes} submeshes"),
                        );
                    }
                }
            }
        }
    }
}

/// The frame count of a clip (§8.2): the frames at `1 / frame_rate`, the
/// first and the last included.
///
/// `None` when the clip's time cannot be counted: a `length` that is
/// negative or not finite, a `frame_rate` that is not finite, or a count
/// that does not fit the `u32` of `frame_count`. Both numbers come from the
/// file, so nothing here may overflow on them.
pub fn frame_count(length: f32, frame_rate: f32) -> Option<u64> {
    if !length.is_finite() || length < 0.0 || !frame_rate.is_finite() {
        return None;
    }
    let rate = if frame_rate > 0.0 {
        frame_rate as f64
    } else {
        30.0
    };
    let frames = (length as f64 * rate + 0.5).floor();
    // `as` saturates, so the comparison is on the float itself.
    if frames >= u32::MAX as f64 {
        return None;
    }
    Some(frames as u64 + 1)
}

/// What a layer's transitions may name: every state and every sub-machine,
/// by its path from the layer's root machine.
#[derive(Default)]
struct LayerNames {
    states: HashSet<String>,
    machines: HashSet<String>,
}

fn check_machine(
    cx: &mut Cx,
    file: &str,
    at: &str,
    machine: &Value,
    prefix: &str,
    layer: &mut LayerNames,
    depth: usize,
) {
    let mut names: HashSet<&str> = HashSet::new();
    for state in machine.arr("states") {
        let name = state.str("name").unwrap_or("");
        if !names.insert(name) {
            cx.err(
                "duplicate_state",
                file,
                at,
                format!(
                    "two states named {name:?} in machine {:?}",
                    machine.str("name").unwrap_or("")
                ),
            );
        }
        layer
            .states
            .insert(format!("{prefix}{}", escape_name(name)));
    }
    if let Some(default) = machine.str("default_state")
        && !names.contains(default)
    {
        cx.err(
            "dangling_state",
            file,
            at,
            format!(
                "default state {default:?} is not a state of machine {:?}",
                machine.str("name").unwrap_or("")
            ),
        );
    }
    if depth > 32 {
        return;
    }
    for sub in machine.arr("machines") {
        let name = sub.str("name").unwrap_or("");
        let path = format!("{prefix}{}", escape_name(name));
        layer.machines.insert(path.clone());
        check_machine(cx, file, at, sub, &format!("{path}/"), layer, depth + 1);
    }
}

fn check_motion(
    cx: &mut Cx,
    file: &str,
    at: &str,
    motion: &Value,
    parameters: &HashSet<&str>,
    depth: usize,
) {
    let Some(tree) = motion.get("blend_tree") else {
        return;
    };
    let uses = |cx: &mut Cx, what: &str, name: Option<&str>| {
        if let Some(name) = name
            && !parameters.contains(name)
        {
            cx.err(
                "dangling_parameter",
                file,
                at,
                format!(
                    "blend tree {:?} reads {what} {name:?}, which the controller does not declare",
                    tree.str("name").unwrap_or("")
                ),
            );
        }
    };
    match tree.str("type") {
        Some("direct") => {
            for child in tree.arr("children") {
                uses(cx, "the direct parameter", child.str("direct_parameter"));
            }
        }
        Some("simple_1d") => uses(cx, "the parameter", tree.str("parameter")),
        Some(_) => {
            uses(cx, "the parameter", tree.str("parameter"));
            uses(cx, "the Y parameter", tree.str("parameter_y"));
        }
        None => {}
    }
    if depth < 32 {
        for child in tree.arr("children") {
            check_motion(cx, file, at, child.at("motion"), parameters, depth + 1);
        }
    }
}

fn check_transitions(
    cx: &mut Cx,
    file: &str,
    at: &str,
    machine: &Value,
    parameters: &HashSet<&str>,
    layer: &LayerNames,
    depth: usize,
) {
    let one = |cx: &mut Cx, from: &str, t: &Value| {
        if let Some(to) = t.str("to_state")
            && !layer.states.contains(to)
        {
            cx.err(
                "dangling_state",
                file,
                at,
                format!(
                    "a transition from {from} goes to state {to:?}, which the layer does not have"
                ),
            );
        }
        if let Some(to) = t.str("to_machine")
            && !layer.machines.contains(to)
        {
            cx.err(
                "dangling_state",
                file,
                at,
                format!(
                    "a transition from {from} goes to machine {to:?}, which the layer does not have"
                ),
            );
        }
        for condition in t.arr("conditions") {
            let name = condition.str("parameter").unwrap_or("");
            if !parameters.contains(name) {
                cx.err(
                    "dangling_parameter",
                    file,
                    at,
                    format!("a transition from {from} tests {name:?}, which the controller does not declare"),
                );
            }
        }
    };
    for state in machine.arr("states") {
        let name = state.str("name").unwrap_or("");
        for t in state.arr("transitions") {
            one(cx, &format!("{name:?}"), t);
        }
        for key in [
            "speed_parameter",
            "time_parameter",
            "cycle_offset_parameter",
            "mirror_parameter",
        ] {
            if let Some(p) = state.str(key).filter(|p| !p.is_empty())
                && !parameters.contains(p)
            {
                cx.err(
                    "dangling_parameter",
                    file,
                    at,
                    format!(
                        "state {name:?} is driven by {p:?}, which the controller does not declare"
                    ),
                );
            }
        }
        check_motion(cx, file, at, state.at("motion"), parameters, 0);
    }
    for t in machine.arr("any_state_transitions") {
        one(cx, "any state", t);
    }
    for t in machine.arr("entry_transitions") {
        one(cx, "the entry", t);
    }
    for t in machine.arr("exit_transitions") {
        one(cx, "the exit", t);
    }
    if depth < 32 {
        for sub in machine.arr("machines") {
            check_transitions(cx, file, at, sub, parameters, layer, depth + 1);
        }
    }
}

/// Group 9.
pub(super) fn animation(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        for clip in doc.json.arr("clips") {
            let at = format!("clips#{}", clip.str("file_id").unwrap_or("?"));
            let length = clip.at("length").as_f32().unwrap_or(0.0);
            let rate = clip.at("frame_rate").as_f32().unwrap_or(0.0);
            let Some(expected) = frame_count(length, rate) else {
                cx.err(
                    "bad_clip_time",
                    file,
                    &at,
                    format!(
                        "a length of {length} s at {rate} fps cannot be counted in frames \
                         (length finite and not negative, frame_rate finite, at most {} frames)",
                        u32::MAX
                    ),
                );
                continue;
            };
            for sample in clip.arr("samples") {
                let frames = sample.at("frame_count").as_u64().unwrap_or(0);
                if frames != expected {
                    cx.err(
                        "bad_frame_count",
                        file,
                        &at,
                        format!("frame_count {frames}, but {length} s at {rate} fps is {expected} frames"),
                    );
                }
                let joints: Vec<&str> = sample
                    .arr("joints")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                match export.resolve(doc, sample.at("rig")) {
                    Some(Resolved::Object {
                        doc: rig_doc,
                        object,
                    }) => {
                        let root = object.str("id").unwrap_or("");
                        if joints != rig_doc.subtree(root) {
                            cx.err(
                                "bad_joints",
                                file,
                                &at,
                                format!(
                                    "`joints` is not the subtree under {root:?} in the order of {}, the root first",
                                    rig_doc.file
                                ),
                            );
                        }
                    }
                    _ => cx.err(
                        "bad_joints",
                        file,
                        &at,
                        "a sample's `rig` must name a GameObject of an exported document",
                    ),
                }

                let Some(hash) = sample.str("data") else {
                    continue;
                };
                let Ok(bytes) = export.read_bin(hash) else {
                    continue;
                };
                let Ok(parsed) = tuxb::parse(&bytes) else {
                    continue;
                };
                let Some(trs) = parsed.stream(b"TRS ") else {
                    cx.err(
                        "bad_sample_count",
                        file,
                        &at,
                        format!("binary {hash} has no `TRS ` stream"),
                    );
                    continue;
                };
                if trs.elem != Elem::F32 || trs.components != 10 {
                    cx.err(
                        "bad_stream_layout",
                        file,
                        &at,
                        format!(
                            "`TRS ` is {} x {}, not f32 x 10",
                            trs.elem.name(),
                            trs.components
                        ),
                    );
                    continue;
                }
                let want = frames.saturating_mul(joints.len() as u64);
                if trs.count as u64 != want {
                    cx.err(
                        "bad_sample_count",
                        file,
                        &at,
                        format!(
                            "`TRS ` has {} elements, not {frames} frames x {} joints",
                            trs.count,
                            joints.len()
                        ),
                    );
                    continue;
                }
                for e in 0..trs.count {
                    let q: f64 = (3..7)
                        .map(|k| (trs.f32(e * 10 + k) as f64).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    let finite = (0..10).all(|k| trs.f32(e * 10 + k).is_finite());
                    if !finite || (q - 1.0).abs() > 1e-3 {
                        let (frame, joint) = (e / joints.len().max(1), e % joints.len().max(1));
                        cx.err(
                            "bad_sample_rotation",
                            file,
                            &at,
                            format!("frame {frame}, joint {joint}: the rotation has length {q:.6}, not 1"),
                        );
                        break;
                    }
                }
            }
        }

        for controller in doc.json.arr("controllers") {
            let at = format!("controllers#{}", controller.str("file_id").unwrap_or("?"));
            let mut parameters: HashSet<&str> = HashSet::new();
            for p in controller.arr("parameters") {
                let name = p.str("name").unwrap_or("");
                if !parameters.insert(name) {
                    cx.err(
                        "duplicate_parameter",
                        file,
                        &at,
                        format!("two parameters named {name:?}"),
                    );
                }
            }
            let layers = controller.arr("layers");
            let mut all_names: Vec<Option<LayerNames>> = Vec::new();
            for layer in layers {
                let machine = layer.at("machine");
                if machine.is_null() {
                    all_names.push(None);
                    continue;
                }
                let mut names = LayerNames::default();
                check_machine(cx, file, &at, machine, "", &mut names, 0);
                check_transitions(cx, file, &at, machine, &parameters, &names, 0);
                all_names.push(Some(names));
            }
            for (i, layer) in layers.iter().enumerate() {
                let synced = layer.at("synced_layer").as_i64().unwrap_or(-1);
                let name = layer.str("name").unwrap_or("");
                let machine_null = layer.at("machine").is_null();
                let source = usize::try_from(synced).ok();
                let problem = match source {
                    None if synced < -1 => Some(format!("synced_layer {synced}")),
                    None if machine_null => {
                        Some("it has neither a machine nor a source layer".into())
                    }
                    None => None,
                    Some(_) if !machine_null => {
                        Some("a synced layer has no machine of its own (`machine` is null)".into())
                    }
                    Some(j) if j == i => Some("it syncs with itself".into()),
                    Some(j) if j >= layers.len() => {
                        Some(format!("synced_layer {j}, of {} layers", layers.len()))
                    }
                    Some(j) if layers[j].at("machine").is_null() => {
                        Some(format!("it syncs with layer {j}, which is synced itself"))
                    }
                    Some(_) => None,
                };
                if let Some(problem) = problem {
                    cx.err(
                        "bad_synced_layer",
                        file,
                        &at,
                        format!("layer {name:?}: {problem}"),
                    );
                    continue;
                }
                let overrides = layer.arr("state_overrides");
                match source {
                    None if !overrides.is_empty() => cx.err(
                        "bad_synced_layer",
                        file,
                        &at,
                        format!("layer {name:?} has state_overrides, but is not synced"),
                    ),
                    Some(j) => {
                        let Some(names) = all_names[j].as_ref() else {
                            continue;
                        };
                        for o in overrides {
                            let state = o.str("state").unwrap_or("");
                            if !names.states.contains(state) {
                                cx.err(
                                    "dangling_state",
                                    file,
                                    &at,
                                    format!(
                                        "layer {name:?} overrides state {state:?}, which layer {j} does not have"
                                    ),
                                );
                            }
                            check_motion(cx, file, &at, o.at("motion"), &parameters, 0);
                        }
                    }
                    None => {}
                }
            }
        }
    }
}

/// Group 10.
pub(super) fn media(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        for texture in doc.json.arr("textures") {
            let at = format!("textures#{}", texture.str("file_id").unwrap_or("?"));
            let Some(image) = texture.str("image") else {
                continue;
            };
            let bytes = match std::fs::read(export.dir.join(image)) {
                Ok(b) => b,
                Err(e) => {
                    cx.err("missing_image", file, &at, format!("{image}: {e}"));
                    continue;
                }
            };
            let ext = image.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let png = bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
            let signature = match ext.as_str() {
                "png" => png,
                "jpg" | "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
                "exr" => bytes.starts_with(&[0x76, 0x2F, 0x31, 0x01]),
                "psd" => bytes.starts_with(b"8BPS"),
                "tif" | "tiff" => {
                    bytes.starts_with(&[b'I', b'I', 42, 0])
                        || bytes.starts_with(&[b'M', b'M', 0, 42])
                }
                "hdr" => bytes.starts_with(b"#?"),
                // A Targa file has no signature: its header is checked
                // for the sizes it must hold.
                "tga" => bytes.len() >= 18,
                _ => false,
            };
            if !signature {
                cx.err(
                    "bad_image",
                    file,
                    &at,
                    format!(
                        "{image} is not a {} file (png, jpg, jpeg, tga, psd, tif, tiff, exr or hdr)",
                        ext
                    ),
                );
                continue;
            }
            // A PNG says its size in its first chunk: the document must agree.
            if png && bytes.len() >= 24 && texture.str("image_origin") == Some("source") {
                let size = |at: usize| {
                    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                        as u64
                };
                let (w, h) = (size(16), size(20));
                let said = (
                    texture.at("source_width").as_u64().unwrap_or(0),
                    texture.at("source_height").as_u64().unwrap_or(0),
                );
                if (w, h) != said {
                    cx.err(
                        "bad_image",
                        file,
                        &at,
                        format!(
                            "{image} is {w} x {h}, the document says {} x {}",
                            said.0, said.1
                        ),
                    );
                }
            }
        }
        for sprite in doc.json.arr("sprites") {
            let at = format!("sprites#{}", sprite.str("file_id").unwrap_or("?"));
            let Some(Resolved::Entry {
                section: "textures",
                entry,
                ..
            }) = export.resolve(doc, sprite.at("texture"))
            else {
                continue;
            };
            // The rect is in the pixels of the source file (§9.2), whatever
            // size the platform imported it at.
            let (w, h) = (
                entry.at("source_width").as_f64().unwrap_or(0.0),
                entry.at("source_height").as_f64().unwrap_or(0.0),
            );
            let Some(rect) = sprite.at("rect").floats().filter(|r| r.len() == 4) else {
                continue;
            };
            let inside = rect[0] >= -1e-3
                && rect[1] >= -1e-3
                && rect[2] >= 0.0
                && rect[3] >= 0.0
                && rect[0] + rect[2] <= w + 1e-3
                && rect[1] + rect[3] <= h + 1e-3;
            if !inside {
                cx.err(
                    "sprite_out_of_bounds",
                    file,
                    &at,
                    format!("rect {rect:?} is not inside the {w} x {h} source texture"),
                );
            }
        }
        for audio in doc.json.arr("audio") {
            let at = format!("audio#{}", audio.str("file_id").unwrap_or("?"));
            if let Some(name) = audio.str("file")
                && !export.dir.join(name).is_file()
            {
                cx.err(
                    "missing_file",
                    file,
                    &at,
                    format!("{name} is not in the export"),
                );
            }
        }
    }
}

/// Group 11: `dir` and `other` hold the same files with the same bytes.
pub(super) fn determinism(cx: &mut Cx, dir: &Path, other: &Path) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    walk(dir, "", &mut a);
    walk(other, "", &mut b);
    if b.is_empty() {
        cx.err(
            "differs",
            "",
            "",
            format!("{} has no files", other.display()),
        );
        return;
    }
    let (set_a, set_b): (HashSet<&String>, HashSet<&String>) =
        (a.iter().collect(), b.iter().collect());
    for file in &a {
        if !set_b.contains(file) {
            cx.err("differs", file, "", format!("not in {}", other.display()));
            continue;
        }
        let (x, y) = (
            std::fs::read(dir.join(file)),
            std::fs::read(other.join(file)),
        );
        match (x, y) {
            (Ok(x), Ok(y)) if x == y => {}
            (Ok(x), Ok(y)) => {
                let first = x
                    .iter()
                    .zip(&y)
                    .position(|(p, q)| p != q)
                    .unwrap_or(x.len().min(y.len()));
                cx.err(
                    "differs",
                    file,
                    "",
                    format!(
                        "{} and {} bytes, different from byte {first}",
                        x.len(),
                        y.len()
                    ),
                );
            }
            _ => cx.err("differs", file, "", "cannot be read in both exports"),
        }
    }
    for file in &b {
        if !set_a.contains(file) {
            cx.err("differs", file, "", format!("only in {}", other.display()));
        }
    }
}

/// Counts what the export holds.
pub(super) fn summary(export: &Export) -> Summary {
    let m = &export.manifest;
    let mut sum = Summary {
        exporter_version: m.str("exporter_version").unwrap_or("").to_string(),
        unity_version: m.str("unity_version").unwrap_or("").to_string(),
        product_name: m.str("product_name").unwrap_or("").to_string(),
        external: m.arr("external").len(),
        bins: m.arr("bins").len(),
        ..Summary::default()
    };
    for bin in m.arr("bins") {
        sum.bin_bytes = sum
            .bin_bytes
            .saturating_add(bin.at("bytes").as_u64().unwrap_or(0));
    }
    for d in m.arr("diagnostics") {
        *sum.diagnostics
            .entry(d.str("severity").unwrap_or("").to_string())
            .or_insert(0) += 1;
    }
    let mut files = Vec::new();
    walk(&export.dir, "", &mut files);
    sum.files = files.len();
    sum.bytes = files
        .iter()
        .filter_map(|f| std::fs::metadata(export.dir.join(f)).ok())
        .fold(0u64, |total, meta| total.saturating_add(meta.len()));

    for doc in &export.documents {
        if doc.is_scene() {
            sum.scenes += 1;
        } else {
            *sum.documents.entry(doc.kind.clone()).or_insert(0) += 1;
        }
        for object in doc.objects() {
            sum.objects += 1;
            if let Some(instance) = object.get("instance") {
                sum.prefab_instances += 1;
                sum.modifications += instance.arr("modifications").len();
            }
            for component in object.arr("components") {
                sum.components += 1;
                let kind = component.str("kind").unwrap_or("").to_string();
                *sum.components_by_kind.entry(kind).or_insert(0) += 1;
                let ty = component
                    .str("type")
                    .filter(|t| !t.is_empty())
                    .unwrap_or("(missing script)");
                *sum.components_by_type.entry(ty.to_string()).or_insert(0) += 1;
            }
        }
        for mesh in doc.json.arr("meshes") {
            sum.meshes += 1;
            sum.submeshes += mesh.arr("submeshes").len();
            sum.vertices = sum
                .vertices
                .saturating_add(mesh.at("vertex_count").as_u64().unwrap_or(0));
            sum.indices = sum
                .indices
                .saturating_add(mesh.at("index_count").as_u64().unwrap_or(0));
            if mesh.at("bind_pose_count").as_u64().unwrap_or(0) > 0 {
                sum.skinned_meshes += 1;
            }
        }
        for clip in doc.json.arr("clips") {
            sum.clips += 1;
            for sample in clip.arr("samples") {
                sum.clip_samples += 1;
                sum.sampled_frames = sum
                    .sampled_frames
                    .saturating_add(sample.at("frame_count").as_u64().unwrap_or(0));
            }
        }
        sum.materials += doc.json.arr("materials").len();
        sum.textures += doc.json.arr("textures").len();
        sum.sprites += doc.json.arr("sprites").len();
        sum.controllers += doc.json.arr("controllers").len();
        sum.audio += doc.json.arr("audio").len();
        sum.scriptable_objects += doc.json.arr("scriptable_objects").len();
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_counted_the_way_the_exporter_does() {
        assert_eq!(frame_count(0.5, 30.0), Some(16));
        assert_eq!(frame_count(1.0, 60.0), Some(61));
        assert_eq!(frame_count(0.0, 30.0), Some(1));
        // 0.033333335 s at 30 fps is one frame after the first.
        assert_eq!(frame_count(1.0 / 30.0, 30.0), Some(2));
        // Half a frame rounds up; a rate of 0 or less means 30.
        assert_eq!(frame_count(0.05, 30.0), Some(3));
        assert_eq!(frame_count(1.0, 0.0), Some(31));
        assert_eq!(frame_count(1.0, -5.0), Some(31));
    }

    #[test]
    fn a_time_that_cannot_be_counted_is_none_and_never_a_panic() {
        // Numbers a damaged or hostile file can hold: the count would not fit.
        for (length, rate) in [
            (f32::MAX, 30.0),
            (1e30, 30.0),
            (f32::INFINITY, 30.0),
            (f32::NAN, 30.0),
            (-1.0, 30.0),
            (1.0, f32::INFINITY),
            (1.0, f32::NAN),
            (0.0, f32::NEG_INFINITY),
            (1.0e9, 1.0e9),
            (4.3e9, 1.0),
        ] {
            assert_eq!(frame_count(length, rate), None, "{length} s at {rate} fps");
        }
        // Just under what a `u32` holds still counts.
        let near = frame_count(4_294_967_000.0, 1.0).unwrap();
        assert!(near > 4_294_000_000 && near <= u32::MAX as u64, "{near}");
    }

    #[test]
    fn mesh_streams_have_one_order() {
        let s = |tag: &[u8; 4], index: u16| Stream {
            tag: *tag,
            elem: Elem::F32,
            components: 3,
            index,
            count: 1,
            data: &[],
        };
        let order = [
            s(b"POS ", 0),
            s(b"NRM ", 0),
            s(b"TAN ", 0),
            s(b"COL ", 0),
            s(b"UV0 ", 0),
            s(b"UV7 ", 0),
            s(b"IDX ", 0),
            s(b"BIX ", 0),
            s(b"BWT ", 0),
            s(b"BIND", 0),
            s(b"BSDP", 0),
            s(b"BSDN", 0),
            s(b"BSDT", 0),
            s(b"BSDP", 1),
        ];
        let ranks: Vec<_> = order.iter().map(|x| mesh_rank(x).unwrap()).collect();
        assert!(ranks.windows(2).all(|w| w[0] < w[1]), "{ranks:?}");
        assert_eq!(mesh_rank(&s(b"XTRA", 0)), None);
    }
}
