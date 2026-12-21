//! Groups 3 to 6: ids, transforms, references and prefab instances.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::Cx;
use crate::export::{Document, Export, Reference, Resolved, SECTIONS};
use crate::json::Value;

/// A name as it is written inside a `path` (§5.1).
pub(super) fn escape_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\\' | '/' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Group 3.
pub(super) fn ids(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        let mut seen: HashSet<&str> = HashSet::new();
        // The path of every object seen, by id; and how many siblings with a
        // name came before, by (parent, name).
        let mut paths: HashMap<&str, String> = HashMap::new();
        let mut homonyms: HashMap<(&str, &str), usize> = HashMap::new();
        let mut all_paths: HashSet<String> = HashSet::new();
        // The ancestors of the object being read: depth-first order means the
        // parent is always on this stack.
        let mut stack: Vec<&str> = Vec::new();

        for object in doc.objects() {
            let id = object.str("id").unwrap_or("");
            let name = object.str("name").unwrap_or("");
            if !seen.insert(id) {
                cx.err(
                    "duplicate_id",
                    file,
                    id,
                    "two objects or components of the document share this id",
                );
            }
            let parent = object.str("parent");
            let parent_path = match parent {
                None => {
                    stack.clear();
                    None
                }
                Some(p) => {
                    if !paths.contains_key(p) {
                        cx.err(
                            "bad_parent",
                            file,
                            id,
                            format!("parent {p:?} is not an object written before this one"),
                        );
                    } else {
                        while stack.last().is_some_and(|top| *top != p) {
                            stack.pop();
                        }
                        if stack.is_empty() {
                            cx.err(
                                "bad_order",
                                file,
                                id,
                                format!("not in depth-first order: parent {p:?} is not an ancestor still open"),
                            );
                        }
                    }
                    paths.get(p).cloned()
                }
            };
            stack.push(id);

            let before = homonyms.entry((parent.unwrap_or(""), name)).or_insert(0);
            let mut segment = escape_name(name);
            if *before > 0 {
                segment.push_str(&format!("#{before}"));
            }
            *before += 1;
            let expected = match (&parent_path, parent) {
                (Some(pp), _) => format!("{pp}/{segment}"),
                (None, None) => segment,
                // The parent is unknown (reported above): nothing to compare.
                (None, Some(_)) => object.str("path").unwrap_or("").to_string(),
            };
            let path = object.str("path").unwrap_or("");
            if path != expected {
                cx.err(
                    "bad_path",
                    file,
                    id,
                    format!("path {path:?}, but the names and the sibling order give {expected:?}"),
                );
            }
            if !all_paths.insert(path.to_string()) {
                cx.err("bad_path", file, id, format!("path {path:?} is used twice"));
            }
            paths.insert(id, path.to_string());

            for component in object.arr("components") {
                if let Some(cid) = component.str("id")
                    && !seen.insert(cid)
                {
                    cx.err(
                        "duplicate_id",
                        file,
                        cid,
                        "two objects or components of the document share this id",
                    );
                }
            }
        }

        for section in SECTIONS {
            let mut ids: HashSet<&str> = HashSet::new();
            let mut last: Option<i64> = None;
            for entry in doc.json.arr(section) {
                let fid = entry.str("file_id").unwrap_or("");
                let at = format!("{section}#{fid}");
                if !ids.insert(fid) {
                    cx.err(
                        "duplicate_file_id",
                        file,
                        &at,
                        format!("two entries of `{section}` share this file id"),
                    );
                }
                match fid.parse::<i64>() {
                    Err(_) => cx.err(
                        "bad_file_id",
                        file,
                        &at,
                        "a file id is a signed 64-bit integer in decimal",
                    ),
                    Ok(v) => {
                        if last.is_some_and(|l| l > v) {
                            cx.err(
                                "unsorted_section",
                                file,
                                &at,
                                format!("`{section}` is not sorted by file id as a signed number"),
                            );
                        }
                        last = Some(v);
                    }
                }
            }
        }
    }
}

type Mat = [f64; 12];

/// The matrix of a local position, rotation and scale (`T · R · S`).
fn trs(t: &[f64], q: &[f64], s: &[f64]) -> Mat {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let mut m = [0.0; 12];
    for row in 0..3 {
        for col in 0..3 {
            m[row * 4 + col] = r[row][col] * s[col];
        }
        m[row * 4 + 3] = t[row];
    }
    m
}

/// `a · b` for two affine matrices (the fourth row is `0 0 0 1`).
fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [0.0; 12];
    for row in 0..3 {
        for col in 0..4 {
            let mut v = 0.0;
            for k in 0..3 {
                v += a[row * 4 + k] * b[k * 4 + col];
            }
            if col == 3 {
                v += a[row * 4 + 3];
            }
            m[row * 4 + col] = v;
        }
    }
    m
}

fn mat_of(v: &Value) -> Option<Mat> {
    let f = v.floats()?;
    f.as_slice().try_into().ok()
}

/// Group 4.
pub(super) fn transforms(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        let mut worlds: HashMap<&str, Mat> = HashMap::new();
        for object in doc.objects() {
            let id = object.str("id").unwrap_or("");
            let local = object.at("local");
            let (Some(t), Some(q), Some(s), Some(world)) = (
                local.at("t").floats(),
                local.at("r").floats(),
                local.at("s").floats(),
                mat_of(object.at("world")),
            ) else {
                continue;
            };
            worlds.insert(id, world);
            if t.iter()
                .chain(&q)
                .chain(&s)
                .chain(&world)
                .any(|v| !v.is_finite())
            {
                cx.err(
                    "non_finite_transform",
                    file,
                    id,
                    "a transform value is not finite",
                );
                continue;
            }
            let length = q.iter().map(|v| v * v).sum::<f64>().sqrt();
            if (length - 1.0).abs() > 1e-3 {
                cx.err(
                    "bad_quaternion",
                    file,
                    id,
                    format!("local.r has length {length:.6}, not 1 (the order is x y z w)"),
                );
                continue;
            }
            let local_m = trs(&t, &q, &s);
            let expected = match object.str("parent").and_then(|p| worlds.get(p)) {
                Some(parent) => mul(parent, &local_m),
                None => local_m,
            };
            let mut worst: Option<String> = None;
            for col in 0..3 {
                let len = (0..3)
                    .map(|row| world[row * 4 + col].powi(2))
                    .sum::<f64>()
                    .sqrt();
                let tolerance = 1e-4 * len.max(1.0);
                for row in 0..3 {
                    let (got, want) = (world[row * 4 + col], expected[row * 4 + col]);
                    if (got - want).abs() > tolerance && worst.is_none() {
                        worst = Some(format!(
                            "world[{}] is {got}, but parent.world x TRS(local) gives {want:.7}",
                            row * 4 + col
                        ));
                    }
                }
            }
            for row in 0..3 {
                let (got, want) = (world[row * 4 + 3], expected[row * 4 + 3]);
                if (got - want).abs() > 1e-4 + 1e-5 * got.abs() && worst.is_none() {
                    worst = Some(format!(
                        "world[{}] (translation) is {got}, but parent.world x TRS(local) gives {want:.7}",
                        row * 4 + 3
                    ));
                }
            }
            if let Some(message) = worst {
                cx.err("world_mismatch", file, id, message);
            }

            if s.iter().any(|v| *v < 0.0) {
                cx.warn("negative_scale", file, id, format!("local scale {s:?}"));
            } else {
                let (lo, hi) = s
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
                if hi - lo > 1e-4 * hi.abs().max(1.0) {
                    cx.warn("non_uniform_scale", file, id, format!("local scale {s:?}"));
                }
            }
        }
    }
}

fn count(counts: &mut BTreeMap<String, usize>, key: &str) {
    *counts.entry(key.to_string()).or_insert(0) += 1;
}

/// Every reference under `value`. `at` names the object or entry it is in.
fn walk_refs(
    cx: &mut Cx,
    export: &Export,
    doc: Option<&Document>,
    file: &str,
    at: &str,
    value: &Value,
    counts: &mut BTreeMap<String, usize>,
) {
    match value {
        Value::Arr(items) => {
            for item in items {
                walk_refs(cx, export, doc, file, at, item, counts);
            }
        }
        Value::Obj(members) => {
            if let Some(reference) = Reference::of(value) {
                if let Some(problem) = reference.problem() {
                    cx.err(
                        "dangling_reference",
                        file,
                        at,
                        format!("a reference with {problem}"),
                    );
                    return;
                }
                let resolved = match (reference, doc) {
                    (Reference::Missing, _) => Resolved::Missing,
                    (Reference::Asset { guid, file_id, ty }, _) => {
                        export.resolve_asset(guid, file_id, ty)
                    }
                    (_, Some(doc)) => export.resolve(doc, value).unwrap_or(Resolved::Missing),
                    (_, None) => Resolved::Dangling {
                        code: "dangling_reference",
                        message: "a local reference outside a document".into(),
                    },
                };
                match resolved {
                    Resolved::Missing => count(counts, "missing"),
                    Resolved::External => count(counts, "external"),
                    Resolved::Dangling { code, message } => cx.err(code, file, at, message),
                    _ => match reference {
                        Reference::Asset { .. } => count(counts, "asset"),
                        _ => count(counts, "local"),
                    },
                }
                return;
            }
            // A script's description names its asset the same way.
            if members.len() == 5
                && let (Some(guid), Some(file_id), Some(_), Some(_), Some(class)) = (
                    value.str("guid"),
                    value.str("file_id"),
                    value.str("assembly"),
                    value.str("path"),
                    value.str("class"),
                )
                && export.document(guid).is_none()
                && !export.is_external(guid, file_id)
            {
                cx.err(
                    "dangling_reference",
                    file,
                    at,
                    format!("script {class} ({guid}#{file_id}) is not in `external`"),
                );
            }
            for (_, member) in members {
                walk_refs(cx, export, doc, file, at, member, counts);
            }
        }
        _ => {}
    }
}

/// Group 5. Returns the references by form, for the summary.
pub(super) fn references(cx: &mut Cx, export: &Export) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    walk_refs(
        cx,
        export,
        None,
        "project.json",
        "",
        &export.project,
        &mut counts,
    );
    for doc in &export.documents {
        let file = doc.file.as_str();
        let Some(members) = doc.json.as_obj() else {
            continue;
        };
        for (key, member) in members {
            match key.as_str() {
                "objects" => {
                    for object in doc.objects() {
                        let id = object.str("id").unwrap_or("");
                        for (okey, omember) in object.as_obj().unwrap_or(&[]) {
                            if okey == "components" {
                                for component in object.arr("components") {
                                    let at = component.str("id").unwrap_or(id);
                                    walk_refs(
                                        cx,
                                        export,
                                        Some(doc),
                                        file,
                                        at,
                                        component,
                                        &mut counts,
                                    );
                                }
                            } else {
                                walk_refs(cx, export, Some(doc), file, id, omember, &mut counts);
                            }
                        }
                    }
                }
                section if SECTIONS.contains(&section) => {
                    for entry in doc.json.arr(section) {
                        let at = format!("{section}#{}", entry.str("file_id").unwrap_or("?"));
                        walk_refs(cx, export, Some(doc), file, &at, entry, &mut counts);
                    }
                }
                _ => walk_refs(cx, export, Some(doc), file, key, member, &mut counts),
            }
        }
    }
    counts
}

/// The `target_path` of an object of an asset document: its path without
/// the root's segment, `""` for the root (§6.2).
fn target_path(doc: &Document, object: &Value) -> String {
    let path = object.str("path").unwrap_or("");
    // The root is the ancestor without a parent.
    let mut root = object;
    while let Some(parent) = root.str("parent").and_then(|p| doc.object(p)) {
        root = parent;
    }
    let root_path = root.str("path").unwrap_or("");
    path.strip_prefix(root_path)
        .map(|rest| rest.strip_prefix('/').unwrap_or(rest))
        .unwrap_or(path)
        .to_string()
}

/// Group 6.
pub(super) fn prefabs(cx: &mut Cx, export: &Export) {
    for doc in &export.documents {
        let file = doc.file.as_str();
        // The asset document of each instance root of this document.
        let mut assets: HashMap<&str, Option<&Document>> = HashMap::new();
        for object in doc.objects() {
            let Some(instance) = object.get("instance") else {
                continue;
            };
            let id = object.str("id").unwrap_or("");
            if object.at("prefab").str("root") != Some(id) {
                cx.err(
                    "bad_prefab_root",
                    file,
                    id,
                    "an instance root's `prefab.root` must be its own id",
                );
            }
            let asset = instance.at("asset");
            let asset_doc = match Reference::of(asset) {
                Some(Reference::Asset { guid, file_id, .. }) => {
                    let d = export.document(guid);
                    if let Some(d) = d
                        && d.object(file_id).is_none()
                    {
                        cx.err(
                            "dangling_source",
                            file,
                            id,
                            format!(
                                "instance.asset names object {file_id:?}, which {} does not have",
                                d.file
                            ),
                        );
                    }
                    d
                }
                Some(Reference::Missing) | None => {
                    if instance.str("asset_kind") != Some("missing") {
                        cx.err(
                            "dangling_source",
                            file,
                            id,
                            "an instance without an asset must be of kind \"missing\"",
                        );
                    }
                    None
                }
                Some(_) => {
                    cx.err(
                        "dangling_source",
                        file,
                        id,
                        "instance.asset must be an asset reference",
                    );
                    None
                }
            };
            assets.insert(id, asset_doc);

            // A source that is gone has no object to name: its entries keep
            // `{"missing": true}` as the target.
            let source_missing = instance.str("asset_kind") == Some("missing");
            let targets = |cx: &mut Cx, what: &str, entry: &Value| {
                let target = Reference::of(entry.at("target"));
                let Some(Reference::Asset { guid, file_id, ty }) = target else {
                    if target != Some(Reference::Missing) || !source_missing {
                        cx.err(
                            "dangling_target",
                            file,
                            id,
                            format!(
                                "a {what}'s target must be an asset reference to an object or a \
                                 component of the source (an override of anything else is in \
                                 `orphan_modifications`)"
                            ),
                        );
                    }
                    return;
                };
                let owner = match export.resolve_asset(guid, file_id, ty) {
                    Resolved::Dangling { message, .. } => {
                        cx.err(
                            "dangling_target",
                            file,
                            id,
                            format!("a {what}'s target: {message}"),
                        );
                        return;
                    }
                    Resolved::Object { doc, object } | Resolved::Component { doc, object, .. } => {
                        (doc, object)
                    }
                    _ => return,
                };
                let expected = target_path(owner.0, owner.1);
                let written = entry.str("target_path").unwrap_or("");
                if written != expected {
                    cx.err(
                        "bad_target_path",
                        file,
                        id,
                        format!(
                            "a {what} says target_path {written:?}, but {file_id} is at {expected:?} in {}",
                            owner.0.file
                        ),
                    );
                }
            };
            for modification in instance.arr("modifications") {
                targets(cx, "modification", modification);
            }
            for removed in instance.arr("removed_components") {
                targets(cx, "removed component", removed);
            }
            for removed in instance.arr("removed_objects") {
                targets(cx, "removed object", removed);
            }

            for added in instance.arr("added_objects") {
                let added = added.as_str().unwrap_or("");
                match doc.object(added) {
                    None => cx.err(
                        "bad_added",
                        file,
                        id,
                        format!("added object {added:?} is not in the document"),
                    ),
                    Some(o) if o.at("prefab").str("root") == Some(id) => cx.err(
                        "bad_added",
                        file,
                        id,
                        format!("added object {added:?} is marked as a member of the instance"),
                    ),
                    Some(_) => {}
                }
            }
            for added in instance.arr("added_components") {
                let added = added.as_str().unwrap_or("");
                match doc.component(added) {
                    None => cx.err(
                        "bad_added",
                        file,
                        id,
                        format!("added component {added:?} is not in the document"),
                    ),
                    Some((_, c)) if c.get("source").is_some() => cx.err(
                        "bad_added",
                        file,
                        id,
                        format!("added component {added:?} has a `source`"),
                    ),
                    Some(_) => {}
                }
            }
        }

        // Members: their root is an instance above them, their sources are in
        // that instance's asset.
        for object in doc.objects() {
            let id = object.str("id").unwrap_or("");
            let Some(prefab) = object.get("prefab") else {
                for component in object.arr("components") {
                    if component.get("source").is_some() {
                        cx.err(
                            "dangling_source",
                            file,
                            component.str("id").unwrap_or(id),
                            "a component with a `source` on an object that is in no instance",
                        );
                    }
                }
                continue;
            };
            let root = prefab.str("root").unwrap_or("");
            let Some(asset_doc) = assets.get(root) else {
                cx.err(
                    "bad_prefab_root",
                    file,
                    id,
                    format!("prefab.root {root:?} is not an object with `instance`"),
                );
                continue;
            };
            // The root is the object itself or one of its ancestors.
            let mut up = Some(object);
            let mut under = false;
            while let Some(o) = up {
                if o.str("id") == Some(root) {
                    under = true;
                    break;
                }
                up = o.str("parent").and_then(|p| doc.object(p));
            }
            if !under {
                cx.err(
                    "bad_prefab_root",
                    file,
                    id,
                    format!("prefab.root {root:?} is not above this object"),
                );
            }
            let Some(asset_doc) = asset_doc else { continue };
            let source = prefab.str("source").unwrap_or("");
            if asset_doc.object(source).is_none() {
                cx.err(
                    "dangling_source",
                    file,
                    id,
                    format!(
                        "prefab.source {source:?} is not an object of {}",
                        asset_doc.file
                    ),
                );
            }
            for component in object.arr("components") {
                if let Some(source) = component.str("source")
                    && asset_doc.component(source).is_none()
                {
                    cx.err(
                        "dangling_source",
                        file,
                        component.str("id").unwrap_or(id),
                        format!("source {source:?} is not a component of {}", asset_doc.file),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_escape_the_three_path_characters() {
        assert_eq!(
            escape_name("Weird/Name #1 caf\u{e9} "),
            "Weird\\/Name \\#1 caf\u{e9} "
        );
        assert_eq!(escape_name("a\\b"), "a\\\\b");
        assert_eq!(
            escape_name("mixamorig:Left.Arm 07.5"),
            "mixamorig:Left.Arm 07.5"
        );
    }

    #[test]
    fn the_matrix_layout_is_row_major_with_translation_in_3_7_11() {
        // 30 degrees about Z, as the format's example (§10).
        let m = trs(
            &[2.0, 1.0, 0.0],
            &[0.0, 0.0, 0.258_819_05, 0.965_925_8],
            &[1.0, 1.0, 1.0],
        );
        let want = [
            0.866_025_4,
            -0.5,
            0.0,
            2.0,
            0.5,
            0.866_025_4,
            0.0,
            1.0,
            0.0,
            0.0,
            1.0,
            0.0,
        ];
        for (got, want) in m.iter().zip(want) {
            assert!((got - want).abs() < 1e-6, "{m:?}");
        }
        // A child one unit along the parent's X lands along the rotated axis.
        let child = mul(
            &m,
            &trs(&[1.0, 0.0, 0.0], &[0.0, 0.0, 0.0, 1.0], &[2.0, 2.0, 2.0]),
        );
        assert!((child[3] - 2.866_025_4).abs() < 1e-6 && (child[7] - 1.5).abs() < 1e-6);
        assert!((child[0] - 1.732_050_8).abs() < 1e-6);
    }
}
