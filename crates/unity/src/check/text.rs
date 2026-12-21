//! Groups 1 and 2: the manifest against the folder, and the text of every
//! JSON file against the canonical form and the fields the format requires.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::Cx;
use crate::export::{Document, Export, FORMAT, FORMAT_VERSION, Reference, SECTIONS, safe_relative};
use crate::json::{self, Value};

/// A JSON file as read: its bytes, what parsed, and the first thing wrong
/// with its text.
pub(super) struct TextFile {
    file: String,
    bytes: Vec<u8>,
    json: Option<Value>,
    problem: Option<(&'static str, String)>,
}

/// A document the manifest lists.
struct Entry {
    guid: String,
    path: String,
    kind: String,
    scene: bool,
    main: Option<String>,
    text: TextFile,
}

/// What group 1 read, handed to group 2.
pub(super) struct Loaded {
    manifest: TextFile,
    project: Option<TextFile>,
    entries: Vec<Entry>,
}

fn read_text(dir: &Path, file: &str) -> Result<TextFile, String> {
    let bytes = std::fs::read(dir.join(file)).map_err(|e| e.to_string())?;
    let mut problem = None;
    let mut note = |code: &'static str, message: String| {
        if problem.is_none() {
            problem = Some((code, message));
        }
    };
    let body: &[u8] = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        note("bom", "the file starts with a byte order mark".into());
        &bytes[3..]
    } else {
        &bytes
    };
    let json = match std::str::from_utf8(body) {
        Err(e) => {
            note("bad_utf8", format!("not UTF-8 at byte {}", e.valid_up_to()));
            None
        }
        Ok(text) => {
            if let Some(at) = text.find('\r') {
                let line = text[..at].matches('\n').count() + 1;
                note("bad_line_ends", format!("a carriage return on line {line}"));
            }
            if !text.ends_with('\n') || text.ends_with("\n\n") {
                note(
                    "bad_final_newline",
                    "the file must end with exactly one newline".into(),
                );
            }
            match json::parse(text) {
                Ok(value) => Some(value),
                Err(e) => {
                    note("bad_json", e.to_string());
                    None
                }
            }
        }
    };
    Ok(TextFile {
        file: file.to_string(),
        bytes,
        json,
        problem,
    })
}

fn is_guid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// C#'s ordinal string order: by UTF-16 code unit.
fn ordinal(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The shape of a value, for the required fields.
#[derive(Clone, Copy)]
enum T {
    Str,
    StrOrNull,
    Bool,
    Int,
    UInt,
    Num,
    Vec(usize),
    Arr,
    Obj,
    /// A reference (§5.2) or `null`.
    Ref,
    Any,
}

fn fits(v: &Value, t: T) -> bool {
    match t {
        T::Str => v.as_str().is_some(),
        T::StrOrNull => v.is_null() || v.as_str().is_some(),
        T::Bool => v.as_bool().is_some(),
        T::Int => v.as_i64().is_some(),
        T::UInt => v.as_u64().is_some(),
        T::Num => v.as_f64().is_some(),
        T::Vec(n) => v
            .as_arr()
            .is_some_and(|a| a.len() == n && a.iter().all(|x| x.as_f64().is_some())),
        T::Arr => v.as_arr().is_some(),
        T::Obj => v.as_obj().is_some(),
        T::Ref => v.is_null() || Reference::of(v).is_some(),
        T::Any => true,
    }
}

fn expected(t: T) -> String {
    match t {
        T::Str => "a string".into(),
        T::StrOrNull => "a string or null".into(),
        T::Bool => "a boolean".into(),
        T::Int => "an integer".into(),
        T::UInt => "an unsigned integer".into(),
        T::Num => "a number".into(),
        T::Vec(n) => format!("an array of {n} numbers"),
        T::Arr => "an array".into(),
        T::Obj => "an object".into(),
        T::Ref => "a reference or null".into(),
        T::Any => "a value".into(),
    }
}

/// Every field of `fields` must be in `value` with its shape. Returns
/// false when one is not.
fn need(cx: &mut Cx, file: &str, at: &str, value: &Value, fields: &[(&str, T)]) -> bool {
    let mut ok = true;
    if value.as_obj().is_none() {
        cx.err(
            "bad_field",
            file,
            at,
            format!("{} where an object should be", value.type_name()),
        );
        return false;
    }
    for (key, t) in fields {
        match value.get(key) {
            None => {
                cx.err("missing_field", file, at, format!("`{key}` is required"));
                ok = false;
            }
            Some(v) if !fits(v, *t) => {
                cx.err(
                    "bad_field",
                    file,
                    at,
                    format!("`{key}` is {}, not {}", v.type_name(), expected(*t)),
                );
                ok = false;
            }
            Some(_) => {}
        }
    }
    ok
}

/// A field that may be absent must still have its shape.
fn optional(cx: &mut Cx, file: &str, at: &str, value: &Value, fields: &[(&str, T)]) {
    for (key, t) in fields {
        if let Some(v) = value.get(key)
            && !fits(v, *t)
        {
            cx.err(
                "bad_field",
                file,
                at,
                format!("`{key}` is {}, not {}", v.type_name(), expected(*t)),
            );
        }
    }
}

fn known(cx: &mut Cx, file: &str, at: &str, what: &str, value: Option<&str>, names: &[&str]) {
    if let Some(v) = value
        && !names.contains(&v)
    {
        cx.warn(
            "unknown_enum",
            file,
            at,
            format!("{what} {v:?} is not one this reader knows"),
        );
    }
}

const DOC_KINDS: [&str; 10] = [
    "scenes",
    "prefabs",
    "models",
    "meshes",
    "materials",
    "textures",
    "clips",
    "controllers",
    "audio",
    "data",
];

const COMPONENT_KINDS: [&str; 17] = [
    "mesh_filter",
    "mesh_renderer",
    "skinned_mesh_renderer",
    "box_collider",
    "sphere_collider",
    "capsule_collider",
    "mesh_collider",
    "rigidbody",
    "character_controller",
    "light",
    "camera",
    "lod_group",
    "animator",
    "audio_source",
    "script",
    "other",
    "missing_script",
];

const FIELD_KINDS: [&str; 26] = [
    "int",
    "char",
    "bool",
    "string",
    "float",
    "enum",
    "layer_mask",
    "vec2",
    "vec3",
    "vec4",
    "quat",
    "color",
    "vec2i",
    "vec3i",
    "rect",
    "recti",
    "bounds",
    "boundsi",
    "hash128",
    "ref",
    "curve",
    "gradient",
    "struct",
    "array",
    "managed_ref",
    "unsupported",
];

/// Group 1. Returns what it read when the manifest can be followed.
pub(super) fn manifest(cx: &mut Cx, dir: &Path) -> Option<Loaded> {
    let m = "manifest.json";
    let manifest = match read_text(dir, m) {
        Ok(t) => t,
        Err(e) => {
            cx.err("missing_manifest", m, "", format!("cannot read it: {e}"));
            return None;
        }
    };
    let Some(root) = manifest.json.as_ref() else {
        let why = manifest.problem.as_ref().map_or("", |p| p.1.as_str());
        cx.err("bad_manifest", m, "", format!("it does not parse: {why}"));
        return None;
    };

    // Format and version first: nothing else means anything in a file of
    // another format.
    if root.str("format") != Some(FORMAT) {
        cx.err(
            "unknown_format",
            m,
            "format",
            format!("{:?}, not {FORMAT:?}", root.str("format").unwrap_or("")),
        );
        return None;
    }
    if root.at("format_version").as_u64() != Some(FORMAT_VERSION) {
        cx.err(
            "unknown_version",
            m,
            "format_version",
            format!(
                "{}: this reader knows version {FORMAT_VERSION}",
                json::to_canonical(root.at("format_version")).trim_end()
            ),
        );
        return None;
    }

    let shape = need(
        cx,
        m,
        "",
        root,
        &[
            ("format_revision", T::UInt),
            ("exporter_version", T::Str),
            ("unity_version", T::Str),
            ("product_name", T::Str),
            ("commit", T::StrOrNull),
            ("roots", T::Arr),
            ("scenes", T::Arr),
            ("assets", T::Arr),
            ("external", T::Arr),
            ("bins", T::Arr),
            ("diagnostics", T::Arr),
        ],
    );
    if !shape {
        return None;
    }
    let mut lists_ok = true;
    let lists: [(&str, &[(&str, T)]); 5] = [
        (
            "scenes",
            &[
                ("guid", T::Str),
                ("path", T::Str),
                ("file", T::Str),
                ("build_index", T::Int),
                ("name", T::Str),
            ],
        ),
        (
            "assets",
            &[
                ("guid", T::Str),
                ("path", T::Str),
                ("file", T::Str),
                ("kind", T::Str),
                ("main", T::Str),
                ("main_type", T::Str),
            ],
        ),
        (
            "external",
            &[
                ("guid", T::Str),
                ("file_id", T::Str),
                ("path", T::Str),
                ("type", T::Str),
                ("name", T::Str),
            ],
        ),
        (
            "bins",
            &[("hash", T::Str), ("kind", T::Str), ("bytes", T::UInt)],
        ),
        (
            "diagnostics",
            &[
                ("severity", T::Str),
                ("code", T::Str),
                ("where", T::Str),
                ("message", T::Str),
            ],
        ),
    ];
    for (list, fields) in lists {
        for (i, entry) in root.arr(list).iter().enumerate() {
            lists_ok &= need(cx, m, &format!("{list}[{i}]"), entry, fields);
        }
    }
    if !lists_ok {
        return None;
    }

    // The order of each list is part of the format (equal data, equal bytes).
    let sorted = |cx: &mut Cx, list: &str, key: &dyn Fn(&Value) -> Vec<String>| {
        let keys: Vec<Vec<String>> = root.arr(list).iter().map(key).collect();
        for (i, pair) in keys.windows(2).enumerate() {
            let order = pair[0]
                .iter()
                .zip(&pair[1])
                .map(|(a, b)| ordinal(a, b))
                .find(|o| o.is_ne());
            if order == Some(std::cmp::Ordering::Greater) {
                cx.err(
                    "unsorted_manifest",
                    m,
                    &format!("{list}[{}]", i + 1),
                    format!("`{list}` is not in the format's order"),
                );
                break;
            }
        }
    };
    let field = |v: &Value, k: &str| v.str(k).unwrap_or("").to_string();
    sorted(cx, "assets", &|v| vec![field(v, "path")]);
    sorted(cx, "external", &|v| {
        vec![field(v, "guid"), field(v, "file_id")]
    });
    sorted(cx, "bins", &|v| vec![field(v, "hash")]);
    sorted(cx, "diagnostics", &|v| {
        vec![field(v, "where"), field(v, "code"), field(v, "message")]
    });

    for (i, d) in root.arr("diagnostics").iter().enumerate() {
        let severity = d.str("severity").unwrap_or("");
        if severity == "error" {
            cx.err(
                "error_diagnostic",
                m,
                &format!("diagnostics[{i}]"),
                format!(
                    "{} at {}: {}",
                    d.str("code").unwrap_or(""),
                    d.str("where").unwrap_or(""),
                    d.str("message").unwrap_or("")
                ),
            );
        }
        known(
            cx,
            m,
            &format!("diagnostics[{i}]"),
            "severity",
            Some(severity),
            &["error", "warning", "info"],
        );
    }

    // Every file the manifest names.
    let mut listed: HashSet<String> = HashSet::from([m.to_string(), "project.json".to_string()]);
    let project = match read_text(dir, "project.json") {
        Ok(t) => Some(t),
        Err(e) => {
            cx.err(
                "missing_file",
                "project.json",
                "",
                format!("cannot read it: {e}"),
            );
            None
        }
    };
    let mut guids: HashSet<&str> = HashSet::new();
    let mut entries = Vec::new();
    for (list, scene) in [("scenes", true), ("assets", false)] {
        for (i, e) in root.arr(list).iter().enumerate() {
            let at = format!("{list}[{i}]");
            let (guid, file) = (e.str("guid").unwrap_or(""), e.str("file").unwrap_or(""));
            if !is_guid(guid) {
                cx.err(
                    "bad_manifest",
                    m,
                    &at,
                    format!("guid {guid:?} is not 32 lowercase hex digits"),
                );
            }
            if !guids.insert(guid) {
                cx.err(
                    "duplicate_guid",
                    m,
                    &at,
                    format!("guid {guid} is listed twice"),
                );
            }
            if !safe_relative(file) || !file.ends_with(".json") {
                cx.err(
                    "bad_file_name",
                    m,
                    &at,
                    format!("{file:?} is not a document inside the export"),
                );
                continue;
            }
            if !listed.insert(file.to_string()) {
                cx.err("duplicate_file", m, &at, format!("{file} is listed twice"));
                continue;
            }
            let kind = if scene {
                "scenes"
            } else {
                e.str("kind").unwrap_or("")
            };
            known(cx, m, &at, "kind", Some(kind), &DOC_KINDS);
            match read_text(dir, file) {
                Ok(text) => entries.push(Entry {
                    guid: guid.to_string(),
                    path: e.str("path").unwrap_or("").to_string(),
                    kind: kind.to_string(),
                    scene,
                    main: e.str("main").map(str::to_string),
                    text,
                }),
                Err(err) => cx.err(
                    "missing_file",
                    file,
                    "",
                    format!("listed in `{list}`: {err}"),
                ),
            }
        }
    }
    for (i, b) in root.arr("bins").iter().enumerate() {
        let at = format!("bins[{i}]");
        let hash = b.str("hash").unwrap_or("");
        if !is_guid(hash) {
            cx.err(
                "bad_manifest",
                m,
                &at,
                format!("hash {hash:?} is not 32 lowercase hex digits"),
            );
            continue;
        }
        known(cx, m, &at, "kind", b.str("kind"), &["mesh", "clip"]);
        let file = format!("bin/{hash}.tuxb");
        if !dir.join(&file).is_file() {
            cx.err("missing_file", &file, "", "listed in `bins`");
        }
        if !listed.insert(file.clone()) {
            cx.err("duplicate_file", m, &at, format!("{file} is listed twice"));
        }
    }

    // A document must be the one the manifest describes, and names its own
    // images and audio.
    let mut media_known = true;
    for e in &entries {
        let Some(doc) = &e.text.json else {
            media_known = false;
            continue;
        };
        let file = e.text.file.as_str();
        let mut same = |key: &str, want: &str| {
            if doc.str(key) != Some(want) {
                cx.err(
                    "manifest_mismatch",
                    file,
                    key,
                    format!(
                        "the manifest says {want:?}, the document {:?}",
                        doc.str(key).unwrap_or("")
                    ),
                );
            }
        };
        same("guid", &e.guid);
        same("path", &e.path);
        same("kind", &e.kind);
        if let Some(main) = &e.main {
            same("main", main);
        }
        if !file.starts_with(&format!("{}/", e.kind)) {
            cx.err(
                "manifest_mismatch",
                file,
                "kind",
                format!("a `{}` document outside {}/", e.kind, e.kind),
            );
        }
        for (section, key) in [("textures", "image"), ("audio", "file")] {
            for entry in doc.arr(section) {
                if let Some(name) = entry.str(key) {
                    listed.insert(name.to_string());
                }
            }
        }
    }

    // Every file under the export is one of those.
    let mut found = Vec::new();
    walk(dir, "", &mut found);
    for file in found {
        if listed.contains(&file) {
            continue;
        }
        let media = !file.ends_with(".json") && !file.ends_with(".tuxb");
        if media && !media_known {
            // Which images exist is only known once every document parses.
            continue;
        }
        cx.err(
            "unlisted_file",
            &file,
            "",
            "in the folder, but nothing in the export names it",
        );
    }

    Some(Loaded {
        manifest,
        project,
        entries,
    })
}

/// Every file under `dir`, as `/`-separated relative paths, sorted.
pub(super) fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<(String, bool)> = read
        .flatten()
        .map(|e| {
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            (e.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect();
    names.sort();
    for (name, is_dir) in names {
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if is_dir {
            walk(&dir.join(&name), &rel, out);
        } else {
            out.push(rel);
        }
    }
}

/// Keys sorted, unique and in the format's alphabet, in every object; and
/// every number in the one form the format writes (the canonical text below
/// keeps a number's token, so its form is checked here).
fn keys(cx: &mut Cx, file: &str, value: &Value, at: &mut Vec<String>) {
    match value {
        Value::Arr(items) => {
            for (i, item) in items.iter().enumerate() {
                at.push(format!("[{i}]"));
                keys(cx, file, item, at);
                at.pop();
            }
        }
        Value::Obj(members) => {
            let place = at.concat();
            for (key, _) in members {
                let legal = !key.is_empty()
                    && key
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.'));
                if !legal {
                    cx.err(
                        "bad_key",
                        file,
                        &place,
                        format!("key {key:?} is outside [a-z0-9_.]"),
                    );
                }
            }
            for pair in members.windows(2) {
                match ordinal(&pair[0].0, &pair[1].0) {
                    std::cmp::Ordering::Equal => {
                        cx.err(
                            "duplicate_key",
                            file,
                            &place,
                            format!("key {:?} twice", pair[0].0),
                        );
                    }
                    std::cmp::Ordering::Greater => {
                        cx.err(
                            "unsorted_keys",
                            file,
                            &place,
                            format!("key {:?} comes before {:?}", pair[0].0, pair[1].0),
                        );
                    }
                    std::cmp::Ordering::Less => {}
                }
            }
            // A duplicate that is not adjacent shows as an order error above;
            // name it as what it is too.
            let unique: BTreeSet<&str> = members.iter().map(|(k, _)| k.as_str()).collect();
            if unique.len() != members.len() && !members.windows(2).any(|p| p[0].0 == p[1].0) {
                cx.err("duplicate_key", file, &place, "a key is written twice");
            }
            for (key, member) in members {
                at.push(if at.is_empty() {
                    key.clone()
                } else {
                    format!(".{key}")
                });
                keys(cx, file, member, at);
                at.pop();
            }
        }
        Value::Num(token) if !json::canonical_number(token) => {
            cx.err(
                "non_canonical_json",
                file,
                &at.concat(),
                format!("number {token} is not in the format's form (no trailing zero, `E` with a sign and two digits)"),
            );
        }
        _ => {}
    }
}

/// Group 2. Returns the export when every file's text is right.
pub(super) fn text(cx: &mut Cx, dir: &Path, loaded: Loaded) -> Option<Export> {
    let mut files: Vec<&TextFile> = vec![&loaded.manifest];
    files.extend(&loaded.project);
    files.extend(loaded.entries.iter().map(|e| &e.text));
    for t in &files {
        let file = t.file.as_str();
        if let Some((code, message)) = &t.problem {
            cx.err(code, file, "", message.clone());
            continue;
        }
        let Some(value) = &t.json else { continue };
        let before = cx.errors.len();
        keys(cx, file, value, &mut Vec::new());
        if cx.errors.len() != before {
            continue;
        }
        let canonical = json::to_canonical(value);
        if canonical.as_bytes() != t.bytes {
            let text = String::from_utf8_lossy(&t.bytes);
            let line = canonical
                .lines()
                .zip(text.lines())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| canonical.lines().count().min(text.lines().count()))
                + 1;
            cx.err(
                "non_canonical_json",
                file,
                "",
                format!(
                    "not the canonical form from line {line} (indent, array layout or escapes)"
                ),
            );
        }
    }

    if let Some(project) = loaded.project.as_ref().and_then(|p| p.json.as_ref()) {
        schema_project(cx, project);
    }
    for e in &loaded.entries {
        if let Some(doc) = &e.text.json {
            schema_document(cx, &e.text.file, doc, e.scene);
        }
    }
    if !cx.errors.is_empty() {
        return None;
    }

    let Loaded {
        manifest,
        project,
        entries,
    } = loaded;
    let documents = entries
        .into_iter()
        .map(|e| {
            let json = e.text.json.unwrap_or(Value::Null);
            Document::new(&e.text.file, &e.guid, &e.path, &e.kind, json)
        })
        .collect();
    Some(Export::from_parts(
        dir,
        manifest.json.unwrap_or(Value::Null),
        project.and_then(|p| p.json).unwrap_or(Value::Null),
        documents,
    ))
}

fn schema_project(cx: &mut Cx, project: &Value) {
    let file = "project.json";
    need(
        cx,
        file,
        "",
        project,
        &[
            ("color_space", T::Str),
            ("render_pipeline", T::Obj),
            ("physics", T::Obj),
            ("time", T::Obj),
            ("layers", T::Arr),
            ("collision_matrix", T::Arr),
            ("tags", T::Arr),
            ("sorting_layers", T::Arr),
            ("quality", T::Obj),
        ],
    );
    for key in ["layers", "collision_matrix"] {
        let len = project.arr(key).len();
        if project.get(key).is_some() && len != 32 {
            cx.err("bad_field", file, key, format!("{len} entries, not 32"));
        }
    }
    if project.get("physics").is_some() {
        need(
            cx,
            file,
            "physics",
            project.at("physics"),
            &[("gravity", T::Vec(3))],
        );
    }
    known(
        cx,
        file,
        "color_space",
        "color space",
        project.str("color_space"),
        &["linear", "gamma"],
    );
}

/// The fields of a `fields` dump (§6.3), nested structs included.
fn schema_fields(cx: &mut Cx, file: &str, at: &str, fields: &Value, depth: usize) {
    let Some(list) = fields.as_arr() else {
        cx.err("bad_field", file, at, "`fields` is not an array");
        return;
    };
    for field in list {
        if !need(
            cx,
            file,
            at,
            field,
            &[
                ("kind", T::Str),
                ("name", T::Str),
                ("type", T::Str),
                ("value", T::Any),
            ],
        ) {
            continue;
        }
        let kind = field.str("kind").unwrap_or("");
        known(cx, file, at, "field kind", Some(kind), &FIELD_KINDS);
        let value = field.at("value");
        if depth > 64 {
            continue;
        }
        match kind {
            "struct" => schema_fields(cx, file, at, value, depth + 1),
            "array" if field.str("element_kind") == Some("struct") => {
                for element in value.as_arr().unwrap_or(&[]) {
                    schema_fields(cx, file, at, element, depth + 1);
                }
            }
            "managed_ref" if value.get("fields").is_some() => {
                schema_fields(cx, file, at, value.at("fields"), depth + 1);
            }
            _ => {}
        }
    }
}

const SCRIPT: [(&str, T); 5] = [
    ("guid", T::Str),
    ("file_id", T::Str),
    ("class", T::Str),
    ("assembly", T::Str),
    ("path", T::Str),
];

fn schema_document(cx: &mut Cx, file: &str, doc: &Value, scene: bool) {
    need(
        cx,
        file,
        "",
        doc,
        &[
            ("kind", T::Str),
            ("guid", T::Str),
            ("path", T::Str),
            ("importer", T::Str),
        ],
    );
    if scene {
        need(
            cx,
            file,
            "",
            doc,
            &[
                ("objects", T::Arr),
                ("render_settings", T::Obj),
                ("lighting", T::Any),
            ],
        );
    } else {
        need(cx, file, "", doc, &[("main", T::Str)]);
    }
    for key in ["objects"].iter().chain(SECTIONS.iter()) {
        optional(cx, file, "", doc, &[(key, T::Arr)]);
    }

    for object in doc.arr("objects") {
        let at = object.str("id").unwrap_or("?").to_string();
        let ok = need(
            cx,
            file,
            &at,
            object,
            &[
                ("id", T::Str),
                ("name", T::Str),
                ("path", T::Str),
                ("parent", T::StrOrNull),
                ("local", T::Obj),
                ("world", T::Vec(12)),
            ],
        );
        if !ok {
            continue;
        }
        need(
            cx,
            file,
            &at,
            object.at("local"),
            &[("t", T::Vec(3)), ("r", T::Vec(4)), ("s", T::Vec(3))],
        );
        optional(
            cx,
            file,
            &at,
            object,
            &[
                ("active", T::Bool),
                ("layer", T::UInt),
                ("tag", T::Str),
                ("static_flags", T::UInt),
                ("prefab", T::Obj),
                ("instance", T::Obj),
                ("components", T::Arr),
                ("rect", T::Obj),
            ],
        );
        if let Some(prefab) = object.get("prefab") {
            need(
                cx,
                file,
                &at,
                prefab,
                &[("root", T::Str), ("source", T::Str)],
            );
        }
        if let Some(instance) = object.get("instance") {
            let ok = need(
                cx,
                file,
                &at,
                instance,
                &[
                    ("asset", T::Ref),
                    ("asset_kind", T::Str),
                    ("modifications", T::Arr),
                    ("added_objects", T::Arr),
                    ("added_components", T::Arr),
                    ("removed_components", T::Arr),
                    ("removed_objects", T::Arr),
                ],
            );
            if ok {
                known(
                    cx,
                    file,
                    &at,
                    "asset_kind",
                    instance.str("asset_kind"),
                    &["prefab", "variant", "model", "missing"],
                );
                for modification in instance.arr("modifications") {
                    need(
                        cx,
                        file,
                        &at,
                        modification,
                        &[
                            ("target", T::Ref),
                            ("target_path", T::Str),
                            ("property", T::Str),
                            ("value", T::Str),
                            ("object", T::Ref),
                        ],
                    );
                }
                for key in ["removed_components", "removed_objects"] {
                    for removed in instance.arr(key) {
                        need(
                            cx,
                            file,
                            &at,
                            removed,
                            &[("target", T::Ref), ("target_path", T::Str)],
                        );
                    }
                }
                for key in ["added_objects", "added_components"] {
                    if instance.arr(key).iter().any(|v| v.as_str().is_none()) {
                        cx.err(
                            "bad_field",
                            file,
                            &at,
                            format!("`{key}` holds something that is not an id"),
                        );
                    }
                }
            }
        }
        for component in object.arr("components") {
            let cat = component
                .str("id")
                .map_or_else(|| at.clone(), str::to_string);
            if !need(
                cx,
                file,
                &cat,
                component,
                &[("id", T::StrOrNull), ("kind", T::Str), ("type", T::Str)],
            ) {
                continue;
            }
            let kind = component.str("kind").unwrap_or("");
            known(
                cx,
                file,
                &cat,
                "component kind",
                Some(kind),
                &COMPONENT_KINDS,
            );
            if component.at("id").is_null() && kind != "missing_script" {
                cx.err(
                    "bad_field",
                    file,
                    &cat,
                    format!("a `{kind}` component without an id"),
                );
            }
            optional(
                cx,
                file,
                &cat,
                component,
                &[
                    ("enabled", T::Bool),
                    ("source", T::Str),
                    ("props", T::Obj),
                    ("script", T::Obj),
                ],
            );
            if kind == "script" && need(cx, file, &cat, component, &[("script", T::Obj)]) {
                need(cx, file, &cat, component.at("script"), &SCRIPT);
            }
            if let Some(fields) = component.get("fields") {
                schema_fields(cx, file, &cat, fields, 0);
            }
        }
    }

    let entry_at =
        |section: &str, entry: &Value| format!("{section}#{}", entry.str("file_id").unwrap_or("?"));
    for entry in doc.arr("meshes") {
        let at = entry_at("meshes", entry);
        let ok = need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("origin", T::Str),
                ("data", T::StrOrNull),
                ("vertex_count", T::UInt),
                ("index_count", T::UInt),
                ("source_index_format", T::UInt),
                ("bounds", T::Obj),
                ("submeshes", T::Arr),
                ("bones_per_vertex", T::UInt),
                ("bind_pose_count", T::UInt),
                ("readable", T::Bool),
            ],
        );
        if !ok {
            continue;
        }
        known(
            cx,
            file,
            &at,
            "origin",
            entry.str("origin"),
            &["model", "asset", "builtin", "scene"],
        );
        for sub in entry.arr("submeshes") {
            if need(
                cx,
                file,
                &at,
                sub,
                &[
                    ("index_start", T::UInt),
                    ("index_count", T::UInt),
                    ("topology", T::Str),
                    ("bounds", T::Obj),
                ],
            ) {
                known(
                    cx,
                    file,
                    &at,
                    "topology",
                    sub.str("topology"),
                    &["triangles", "quads", "lines", "line_strip", "points"],
                );
            }
        }
        for shape in entry.arr("blend_shapes") {
            if need(
                cx,
                file,
                &at,
                shape,
                &[("name", T::Str), ("frames", T::Arr)],
            ) {
                for frame in shape.arr("frames") {
                    need(
                        cx,
                        file,
                        &at,
                        frame,
                        &[("weight", T::Num), ("index", T::UInt)],
                    );
                }
            }
        }
    }
    for entry in doc.arr("materials") {
        let at = entry_at("materials", entry);
        let ok = need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("shader", T::Obj),
                ("render_queue", T::Int),
                ("custom_render_queue", T::Int),
                ("keywords", T::Arr),
                ("disabled_passes", T::Arr),
                ("instancing", T::Bool),
                ("double_sided_gi", T::Bool),
                ("tags", T::Arr),
                ("properties", T::Arr),
                ("state", T::Obj),
            ],
        );
        if ok {
            need(
                cx,
                file,
                &at,
                entry.at("shader"),
                &[("name", T::Str), ("ref", T::Ref)],
            );
            for property in entry.arr("properties") {
                need(
                    cx,
                    file,
                    &at,
                    property,
                    &[("name", T::Str), ("type", T::Str), ("flags", T::Arr)],
                );
            }
        }
    }
    for entry in doc.arr("textures") {
        let at = entry_at("textures", entry);
        if need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("image", T::StrOrNull),
                ("image_origin", T::Str),
                ("width", T::UInt),
                ("height", T::UInt),
                ("source_width", T::UInt),
                ("source_height", T::UInt),
                ("format", T::Str),
                ("mip_count", T::UInt),
            ],
        ) {
            known(
                cx,
                file,
                &at,
                "image_origin",
                entry.str("image_origin"),
                &["source", "readback", "none"],
            );
        }
    }
    for entry in doc.arr("sprites") {
        need(
            cx,
            file,
            &entry_at("sprites", entry),
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("texture", T::Ref),
                ("rect", T::Vec(4)),
                ("pivot", T::Vec(2)),
                ("border", T::Vec(4)),
                ("pixels_per_unit", T::Num),
            ],
        );
    }
    for entry in doc.arr("clips") {
        let at = entry_at("clips", entry);
        let ok = need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("length", T::Num),
                ("frame_rate", T::Num),
                ("loop", T::Bool),
                ("loop_pose", T::Bool),
                ("wrap_mode", T::Str),
                ("legacy", T::Bool),
                ("human_motion", T::Bool),
                ("has_root_curves", T::Bool),
                ("has_motion_curves", T::Bool),
                ("root", T::Obj),
                ("average_speed", T::Vec(3)),
                ("average_angular_speed", T::Num),
                ("events", T::Arr),
                ("curves", T::Arr),
                ("samples", T::Arr),
            ],
        );
        if !ok {
            continue;
        }
        for event in entry.arr("events") {
            need(
                cx,
                file,
                &at,
                event,
                &[
                    ("time", T::Num),
                    ("function", T::Str),
                    ("float", T::Num),
                    ("int", T::Int),
                    ("string", T::Str),
                    ("object", T::Ref),
                ],
            );
        }
        for curve in entry.arr("curves") {
            need(
                cx,
                file,
                &at,
                curve,
                &[
                    ("path", T::Str),
                    ("component_type", T::Str),
                    ("property", T::Str),
                ],
            );
        }
        for sample in entry.arr("samples") {
            need(
                cx,
                file,
                &at,
                sample,
                &[
                    ("rig", T::Ref),
                    ("joints", T::Arr),
                    ("frame_count", T::UInt),
                    ("data", T::Str),
                    ("missing_paths", T::Arr),
                ],
            );
        }
    }
    for entry in doc.arr("avatars") {
        need(
            cx,
            file,
            &entry_at("avatars", entry),
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("is_human", T::Bool),
                ("is_valid", T::Bool),
            ],
        );
    }
    for entry in doc.arr("controllers") {
        let at = entry_at("controllers", entry);
        if !need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("parameters", T::Arr),
                ("layers", T::Arr),
            ],
        ) {
            continue;
        }
        for parameter in entry.arr("parameters") {
            need(
                cx,
                file,
                &at,
                parameter,
                &[("name", T::Str), ("type", T::Str)],
            );
        }
        for layer in entry.arr("layers") {
            if need(
                cx,
                file,
                &at,
                layer,
                &[("name", T::Str), ("machine", T::Obj)],
            ) {
                schema_machine(cx, file, &at, layer.at("machine"), 0);
            }
        }
    }
    for entry in doc.arr("audio") {
        need(
            cx,
            file,
            &entry_at("audio", entry),
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("file", T::Str),
                ("channels", T::UInt),
                ("frequency", T::UInt),
                ("samples", T::UInt),
                ("length", T::Num),
            ],
        );
    }
    for entry in doc.arr("scriptable_objects") {
        let at = entry_at("scriptable_objects", entry);
        if need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("script", T::Obj),
                ("fields", T::Arr),
            ],
        ) {
            need(cx, file, &at, entry.at("script"), &SCRIPT);
            schema_fields(cx, file, &at, entry.at("fields"), 0);
        }
    }
    for entry in doc.arr("native") {
        let at = entry_at("native", entry);
        if need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("type", T::Str),
                ("fields", T::Arr),
            ],
        ) {
            schema_fields(cx, file, &at, entry.at("fields"), 0);
        }
    }

    // Texture and audio files named by a document stay inside the export.
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (section, key) in [("textures", "image"), ("audio", "file")] {
        for entry in doc.arr(section) {
            if let Some(name) = entry.str(key) {
                names.insert(name, section);
            }
        }
    }
    for (name, section) in names {
        if !safe_relative(name) || !name.starts_with(&format!("{section}/")) {
            cx.err(
                "bad_file_name",
                file,
                section,
                format!("{name:?} is not a file under {section}/"),
            );
        }
    }
}

fn schema_machine(cx: &mut Cx, file: &str, at: &str, machine: &Value, depth: usize) {
    let ok = need(
        cx,
        file,
        at,
        machine,
        &[
            ("name", T::Str),
            ("default_state", T::StrOrNull),
            ("states", T::Arr),
            ("machines", T::Arr),
            ("any_state_transitions", T::Arr),
            ("entry_transitions", T::Arr),
        ],
    );
    if !ok || depth > 32 {
        return;
    }
    let transition: [(&str, T); 4] = [
        ("to_state", T::StrOrNull),
        ("to_machine", T::StrOrNull),
        ("to_exit", T::Bool),
        ("conditions", T::Arr),
    ];
    for state in machine.arr("states") {
        if need(
            cx,
            file,
            at,
            state,
            &[
                ("name", T::Str),
                ("motion", T::Any),
                ("transitions", T::Arr),
            ],
        ) {
            for t in state.arr("transitions") {
                need(cx, file, at, t, &transition);
            }
        }
    }
    for key in ["any_state_transitions", "entry_transitions"] {
        for t in machine.arr(key) {
            need(cx, file, at, t, &transition);
        }
    }
    for sub in machine.arr("machines") {
        schema_machine(cx, file, at, sub, depth + 1);
    }
}
