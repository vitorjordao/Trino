//! Groups 1 and 2: the manifest against the folder, and the text of every
//! JSON file against the canonical form and the fields the format requires.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::{Cx, schema};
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
pub(super) enum T {
    Str,
    StrOrNull,
    Bool,
    UInt,
    /// An integer that fits an `i32`.
    I32,
    /// An integer that fits a `u32`.
    U32,
    /// An `f32` (§3.1): at most 9 significant digits, and finite as an `f32`.
    F32,
    /// `n` numbers that are all `f32`.
    F32s(usize),
    Arr,
    Obj,
    /// An array of strings.
    Strs,
    /// An array of references (§5.2); an element may be `null`.
    Refs,
    /// A string out of a closed list: a name outside it is read, with an
    /// `unknown_enum` warning.
    Enum(&'static [&'static str]),
    /// A reference (§5.2) or `null`.
    Ref,
    Any,
}

/// The significant digits of a number token: those between the first and
/// the last non-zero digit of its mantissa.
fn significant_digits(token: &str) -> usize {
    let body = token.strip_prefix('-').unwrap_or(token);
    let mantissa = body.split(['E', 'e']).next().unwrap_or("");
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    let Some(first) = digits.iter().position(|d| *d != b'0') else {
        return 0;
    };
    let last = digits.iter().rposition(|d| *d != b'0').unwrap_or(first);
    last - first + 1
}

/// A number the format may hold as an `f32`: at most 9 significant digits
/// (what C#'s `R` writes), and finite once rounded to an `f32`; or one of
/// the three strings of a non-finite value.
pub(super) fn is_f32(v: &Value) -> bool {
    match v {
        Value::Num(token) => {
            token.parse::<f32>().is_ok_and(f32::is_finite) && significant_digits(token) <= 9
        }
        _ => v.as_f64().is_some(),
    }
}

pub(super) fn is_f64(v: &Value) -> bool {
    match v {
        Value::Num(token) => {
            token.parse::<f64>().is_ok_and(f64::is_finite) && significant_digits(token) <= 17
        }
        _ => v.as_f64().is_some(),
    }
}

pub(super) fn fits(v: &Value, t: T) -> bool {
    match t {
        T::Str | T::Enum(_) => v.as_str().is_some(),
        T::StrOrNull => v.is_null() || v.as_str().is_some(),
        T::Bool => v.as_bool().is_some(),
        T::UInt => v.as_u64().is_some(),
        T::I32 => v.as_i64().is_some_and(|i| i32::try_from(i).is_ok()),
        T::U32 => v.as_u64().is_some_and(|u| u32::try_from(u).is_ok()),
        T::F32 => is_f32(v),
        T::F32s(n) => v
            .as_arr()
            .is_some_and(|a| a.len() == n && a.iter().all(is_f32)),
        T::Arr => v.as_arr().is_some(),
        T::Obj => v.as_obj().is_some(),
        T::Strs => v
            .as_arr()
            .is_some_and(|a| a.iter().all(|x| x.as_str().is_some())),
        T::Refs => v
            .as_arr()
            .is_some_and(|a| a.iter().all(|x| fits(x, T::Ref))),
        T::Ref => v.is_null() || Reference::of(v).is_some_and(|r| r.problem().is_none()),
        T::Any => true,
    }
}

fn expected(t: T) -> String {
    match t {
        T::Str => "a string".into(),
        T::Enum(_) => "a string (a name of the format's list)".into(),
        T::StrOrNull => "a string or null".into(),
        T::Bool => "a boolean".into(),
        T::UInt => "an unsigned integer".into(),
        T::I32 => "an integer that fits an i32".into(),
        T::U32 => "an unsigned integer that fits a u32".into(),
        T::F32 => "a number (an f32: finite as one, at most 9 significant digits)".into(),
        T::F32s(n) => format!("an array of {n} f32 numbers"),
        T::Arr => "an array".into(),
        T::Obj => "an object".into(),
        T::Strs => "an array of strings".into(),
        T::Refs => "an array of references".into(),
        T::Ref => "a reference or null".into(),
        T::Any => "a value".into(),
    }
}

/// An `Enum` field holds a name its list does not have.
fn enum_name(cx: &mut Cx, file: &str, at: &str, key: &str, v: &Value, t: T) {
    if let (T::Enum(names), Some(name)) = (t, v.as_str())
        && !names.contains(&name)
    {
        cx.warn(
            "unknown_enum",
            file,
            at,
            format!("`{key}` {name:?} is not a name this reader knows"),
        );
    }
}

/// Every field of `fields` must be in `value` with its shape. Returns
/// false when one is not.
pub(super) fn need(cx: &mut Cx, file: &str, at: &str, value: &Value, fields: &[(&str, T)]) -> bool {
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
                    format!("`{key}` is {}, not {}", describe(v), expected(*t)),
                );
                ok = false;
            }
            Some(v) => enum_name(cx, file, at, key, v, *t),
        }
    }
    ok
}

/// What a value is, for a message: its type, and the number's own text.
fn describe(v: &Value) -> String {
    match v {
        Value::Num(token) => format!("the number {token}"),
        _ => v.type_name().to_string(),
    }
}

/// A field that may be absent must still have its shape.
pub(super) fn optional(cx: &mut Cx, file: &str, at: &str, value: &Value, fields: &[(&str, T)]) {
    for (key, t) in fields {
        if let Some(v) = value.get(key) {
            if !fits(v, *t) {
                cx.err(
                    "bad_field",
                    file,
                    at,
                    format!("`{key}` is {}, not {}", describe(v), expected(*t)),
                );
            } else {
                enum_name(cx, file, at, key, v, *t);
            }
        }
    }
}

pub(super) fn known(
    cx: &mut Cx,
    file: &str,
    at: &str,
    what: &str,
    value: Option<&str>,
    names: &[&str],
) {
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

const FIELD_KINDS: [&str; 27] = [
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
    "exposed_ref",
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
            ("format_revision", T::U32),
            ("exporter_version", T::Str),
            ("unity_version", T::Str),
            ("build_target", T::Str),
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
                ("build_index", T::I32),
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
    // The scenes of the build first, by build index; then the others (-1)
    // by path.
    sorted(cx, "scenes", &|v| {
        let index = v.at("build_index").as_i64().unwrap_or(-1);
        vec![
            if index < 0 { "1" } else { "0" }.to_string(),
            if index < 0 {
                String::new()
            } else {
                format!("{index:020}")
            },
            field(v, "path"),
        ]
    });
    for (i, scene) in root.arr("scenes").iter().enumerate() {
        let index = scene.at("build_index").as_i64().unwrap_or(-1);
        let before = root.arr("scenes")[..i]
            .iter()
            .filter(|s| s.at("build_index").as_i64().unwrap_or(-1) >= 0)
            .count();
        if index >= 0 && index != before as i64 {
            cx.err(
                "unsorted_manifest",
                m,
                &format!("scenes[{i}]"),
                format!("build_index {index}, where the build's scenes count 0, 1, 2… in order (this is the one at {before})"),
            );
            break;
        }
    }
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
        // Whether the file is there is group 7's to say.
        let file = format!("bin/{hash}.tuxb");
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
    schema::project(cx, project);
    known(
        cx,
        file,
        "color_space",
        "color space",
        project.str("color_space"),
        &["linear", "gamma"],
    );
}

/// What is wrong with the `value` of a field of this `kind` (§6.3), or
/// `None`. `ty` is the field's `type` (the `float` of a `double` is an f64).
pub(super) fn value_problem(kind: &str, ty: &str, v: &Value) -> Option<String> {
    let ints = |n: usize| {
        v.as_arr().is_some_and(|a| {
            a.len() == n
                && a.iter()
                    .all(|x| x.as_i64().is_some_and(|i| i32::try_from(i).is_ok()))
        })
    };
    let ok = match kind {
        "int" | "char" => v.as_i64().is_some() || v.as_u64().is_some(),
        "bool" => v.as_bool().is_some(),
        "string" | "unsupported" => v.as_str().is_some(),
        "float" => {
            if ty == "double" {
                is_f64(v)
            } else {
                is_f32(v)
            }
        }
        "enum" => {
            v.as_obj().map(<[_]>::len) == Some(2)
                && fits(v.at("name"), T::StrOrNull)
                && v.get("name").is_some()
                && fits(v.at("value"), T::I32)
        }
        "layer_mask" => fits(v, T::U32),
        "vec2" => fits(v, T::F32s(2)),
        "vec3" => fits(v, T::F32s(3)),
        "vec4" | "quat" | "color" | "rect" => fits(v, T::F32s(4)),
        "vec2i" => ints(2),
        "vec3i" => ints(3),
        "recti" => ints(4),
        "bounds" => {
            v.as_obj().map(<[_]>::len) == Some(2)
                && fits(v.at("center"), T::F32s(3))
                && fits(v.at("extents"), T::F32s(3))
        }
        "boundsi" => {
            v.as_obj().map(<[_]>::len) == Some(2)
                && v.at("position").as_arr().is_some_and(|a| a.len() == 3)
                && v.at("size").as_arr().is_some_and(|a| a.len() == 3)
                && v.at("position")
                    .as_arr()
                    .into_iter()
                    .chain(v.at("size").as_arr())
                    .flatten()
                    .all(|x| x.as_i64().is_some_and(|i| i32::try_from(i).is_ok()))
        }
        "hash128" => v.as_str().is_some_and(is_guid),
        "ref" => fits(v, T::Ref),
        "curve" => {
            v.as_obj().map(<[_]>::len) == Some(3)
                && fits(v.at("post_wrap"), T::I32)
                && fits(v.at("pre_wrap"), T::I32)
                && v.at("keys").as_arr().is_some_and(|keys| {
                    keys.iter().all(|k| {
                        k.as_arr()
                            .is_some_and(|k| k.len() == 7 && k.iter().all(is_f32))
                    })
                })
        }
        "gradient" => {
            let keys = |key: &str, n: usize| {
                v.at(key).as_arr().is_some_and(|keys| {
                    keys.iter().all(|k| {
                        k.as_arr()
                            .is_some_and(|k| k.len() == n && k.iter().all(is_f32))
                    })
                })
            };
            v.as_obj().map(<[_]>::len) == Some(4)
                && keys("alpha_keys", 2)
                && keys("color_keys", 4)
                && fits(v.at("color_space"), T::I32)
                && fits(v.at("mode"), T::I32)
        }
        "struct" | "array" => v.as_arr().is_some(),
        "managed_ref" => {
            v.is_null()
                || match v.as_obj().map(<[_]>::len) {
                    Some(1) => v.at("ref_id").as_i64().is_some(),
                    Some(3) => {
                        v.at("fields").as_arr().is_some()
                            && v.at("managed_type").as_str().is_some()
                            && v.at("ref_id").as_i64().is_some()
                    }
                    _ => false,
                }
        }
        "exposed_ref" => {
            v.as_obj().map(<[_]>::len) == Some(2)
                && v.at("exposed_name").as_str().is_some()
                && fits(v.at("default"), T::Ref)
                && v.get("default").is_some()
        }
        _ => return None,
    };
    (!ok).then(|| {
        format!(
            "a `{kind}` field's `value` is not what §6.3 gives (it is {})",
            describe(v)
        )
    })
}

/// A field dump (§6.3): `fields` of a component, an asset or a level.
pub(super) fn fields(cx: &mut Cx, file: &str, at: &str, list: &Value) {
    schema_fields(cx, file, at, list, 0);
}

/// A script's description (§6.3).
pub(super) fn script(cx: &mut Cx, file: &str, at: &str, script: &Value) {
    need(cx, file, at, script, &SCRIPT);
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
        let name = field.str("name").unwrap_or("");
        known(cx, file, at, "field kind", Some(kind), &FIELD_KINDS);
        let value = field.at("value");
        if let Some(why) = value_problem(kind, field.str("type").unwrap_or(""), value) {
            cx.err("bad_field", file, at, format!("field {name:?}: {why}"));
            continue;
        }
        optional(
            cx,
            file,
            at,
            field,
            &[
                ("element_kind", T::Str),
                ("element_type", T::Str),
                ("enum_type", T::Str),
            ],
        );
        if depth > 64 {
            continue;
        }
        match kind {
            "struct" => schema_fields(cx, file, at, value, depth + 1),
            "array" => {
                let elements = value.as_arr().unwrap_or(&[]);
                if elements.is_empty() {
                    continue;
                }
                let Some(element_kind) = field.str("element_kind") else {
                    cx.err(
                        "bad_field",
                        file,
                        at,
                        format!("field {name:?} is a non-empty array without `element_kind`"),
                    );
                    continue;
                };
                known(
                    cx,
                    file,
                    at,
                    "element kind",
                    Some(element_kind),
                    &FIELD_KINDS,
                );
                let element_type = field.str("element_type").unwrap_or("");
                for element in elements {
                    if element_kind == "struct" {
                        schema_fields(cx, file, at, element, depth + 1);
                    } else if let Some(why) = value_problem(element_kind, element_type, element) {
                        cx.err(
                            "bad_field",
                            file,
                            at,
                            format!("field {name:?}, an element: {why}"),
                        );
                        break;
                    }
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
        schema::render_settings(cx, file, doc.at("render_settings"));
    } else {
        need(cx, file, "", doc, &[("main", T::Str)]);
    }
    for (key, check) in [
        (
            "model_import",
            schema::model_import as fn(&mut Cx, &str, &Value),
        ),
        ("texture_import", schema::texture_import),
        ("audio_import", schema::audio_import),
    ] {
        if let Some(v) = doc.get(key) {
            check(cx, file, v);
        }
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
                ("world", T::F32s(12)),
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
            &[("t", T::F32s(3)), ("r", T::F32s(4)), ("s", T::F32s(3))],
        );
        optional(
            cx,
            file,
            &at,
            object,
            &[
                ("active", T::Bool),
                ("layer", T::U32),
                ("tag", T::Str),
                ("static_flags", T::U32),
                ("prefab", T::Obj),
                ("instance", T::Obj),
                ("components", T::Arr),
                ("rect", T::Obj),
            ],
        );
        if let Some(rect) = object.get("rect") {
            schema::rect_transform(cx, file, &at, rect);
        }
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
                    ("orphan_modifications", T::Arr),
                ],
            );
            if ok {
                for orphan in instance.arr("orphan_modifications") {
                    need(
                        cx,
                        file,
                        &at,
                        orphan,
                        &[("property", T::Str), ("value", T::Str), ("object", T::Ref)],
                    );
                }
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
            if let Some(p) = component.get("props") {
                schema::props(cx, file, &cat, kind, p);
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
                ("vertex_count", T::U32),
                ("index_count", T::U32),
                ("source_index_format", T::U32),
                ("bounds", T::Obj),
                ("submeshes", T::Arr),
                ("bones_per_vertex", T::U32),
                ("bind_pose_count", T::U32),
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
        schema::bounds(cx, file, &at, "bounds", entry.at("bounds"));
        for sub in entry.arr("submeshes") {
            if need(
                cx,
                file,
                &at,
                sub,
                &[
                    ("index_start", T::U32),
                    ("index_count", T::U32),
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
                        &[("weight", T::F32), ("index", T::U32)],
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
                ("render_queue", T::I32),
                ("custom_render_queue", T::I32),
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
            schema::material(cx, file, &at, entry);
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
                ("width", T::U32),
                ("height", T::U32),
                ("source_width", T::U32),
                ("source_height", T::U32),
                ("format", T::Str),
                ("mip_count", T::U32),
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
                ("rect", T::F32s(4)),
                ("pivot", T::F32s(2)),
                ("border", T::F32s(4)),
                ("pixels_per_unit", T::F32),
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
                ("length", T::F32),
                ("frame_rate", T::F32),
                ("loop", T::Bool),
                ("loop_pose", T::Bool),
                ("wrap_mode", T::Str),
                ("legacy", T::Bool),
                ("human_motion", T::Bool),
                ("has_root_curves", T::Bool),
                ("has_motion_curves", T::Bool),
                ("root", T::Obj),
                ("average_speed", T::F32s(3)),
                ("average_angular_speed", T::F32),
                ("events", T::Arr),
                ("curves", T::Arr),
                ("samples", T::Arr),
            ],
        );
        if !ok {
            continue;
        }
        schema::clip(cx, file, &at, entry);
        for event in entry.arr("events") {
            need(
                cx,
                file,
                &at,
                event,
                &[
                    ("time", T::F32),
                    ("function", T::Str),
                    ("float", T::F32),
                    ("int", T::I32),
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
                    ("frame_count", T::U32),
                    ("data", T::Str),
                    ("missing_paths", T::Arr),
                ],
            );
        }
    }
    for entry in doc.arr("avatars") {
        let at = entry_at("avatars", entry);
        if need(
            cx,
            file,
            &at,
            entry,
            &[
                ("file_id", T::Str),
                ("name", T::Str),
                ("is_human", T::Bool),
                ("is_valid", T::Bool),
            ],
        ) {
            schema::avatar(cx, file, &at, entry);
        }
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
        schema::controller(cx, file, &at, entry);
        for layer in entry.arr("layers") {
            // A synced layer has no machine of its own: it replays another
            // layer's, with `state_overrides`.
            if need(
                cx,
                file,
                &at,
                layer,
                &[("name", T::Str), ("machine", T::Any)],
            ) && !layer.at("machine").is_null()
            {
                schema::machine(cx, file, &at, layer.at("machine"), 0);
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
                ("channels", T::U32),
                ("frequency", T::U32),
                ("samples", T::U32),
                ("length", T::F32),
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
