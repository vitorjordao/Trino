//! An export on disk as data: the manifest, the project settings and every
//! document, with the ids indexed so a reference resolves in one lookup
//! (§5.2).
//!
//! [`Export::load`] reads a folder without judging it beyond what reading
//! needs; [`crate::check`] is what says an export is valid.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::json::{self, Value};

/// `manifest.format`.
pub const FORMAT: &str = "trino-unity-export";
/// The `format_version` this reader knows.
pub const FORMAT_VERSION: u64 = 2;

/// The sub-asset sections of a document, each sorted by `file_id`.
pub const SECTIONS: [&str; 10] = [
    "meshes",
    "materials",
    "textures",
    "sprites",
    "clips",
    "avatars",
    "controllers",
    "audio",
    "scriptable_objects",
    "native",
];

/// The section an asset reference of this C# type points into, when the
/// type has one of its own. Any other type is a GameObject, a component, a
/// ScriptableObject or a native object, found by its id.
pub fn section_of_type(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "UnityEngine.Mesh" => "meshes",
        "UnityEngine.Material" => "materials",
        "UnityEngine.Sprite" => "sprites",
        "UnityEngine.AnimationClip" => "clips",
        "UnityEngine.Avatar" => "avatars",
        "UnityEditor.Animations.AnimatorController" => "controllers",
        "UnityEngine.AudioClip" => "audio",
        "UnityEngine.Texture"
        | "UnityEngine.Texture2D"
        | "UnityEngine.Texture3D"
        | "UnityEngine.Texture2DArray"
        | "UnityEngine.Cubemap"
        | "UnityEngine.CubemapArray" => "textures",
        _ => return None,
    })
}

/// True for the three types that name a GameObject (§5.2: a Transform is
/// not a component in this format).
pub fn is_object_type(ty: &str) -> bool {
    matches!(
        ty,
        "UnityEngine.GameObject" | "UnityEngine.Transform" | "UnityEngine.RectTransform"
    )
}

/// A relative path of the export that stays inside it: no root, no `..`,
/// `/` separators.
pub fn safe_relative(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('\\')
        && Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// A reference as written (§5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference<'a> {
    /// `{"missing": true}`.
    Missing,
    /// A GameObject of the same document, or its Transform.
    Object { id: &'a str, ty: &'a str },
    /// A component of the same document.
    Component {
        id: &'a str,
        object: &'a str,
        ty: &'a str,
    },
    /// An asset, a sub-asset, or an object inside another document.
    Asset {
        guid: &'a str,
        file_id: &'a str,
        ty: &'a str,
    },
}

impl<'a> Reference<'a> {
    /// Reads a value as a reference: an object with exactly the members of
    /// one of the four forms. Anything else (a `bounds`, an enum value, a
    /// script's description) is `None`.
    pub fn of(value: &'a Value) -> Option<Self> {
        let members = value.as_obj()?;
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        match members.len() {
            1 if value.get("missing") == Some(&Value::Bool(true)) => Some(Reference::Missing),
            2 => Some(Reference::Object {
                id: text("object")?,
                ty: text("type")?,
            }),
            3 if value.get("component").is_some() => Some(Reference::Component {
                id: text("component")?,
                object: text("object")?,
                ty: text("type")?,
            }),
            3 => Some(Reference::Asset {
                guid: text("guid")?,
                file_id: text("file_id")?,
                ty: text("type")?,
            }),
            _ => None,
        }
    }
}

/// An id of §5.1 in an asset reference's `file_id`: a signed 64-bit integer
/// in decimal (a local file id), or `<u64>-<u64>` (a scene object's id, or an
/// object inside a nested prefab).
pub fn is_id(id: &str) -> bool {
    if id.parse::<i64>().is_ok() {
        return true;
    }
    id.split_once('-').is_some_and(|(a, b)| {
        a.parse::<u64>().is_ok() && b.parse::<u64>().is_ok() && !b.starts_with('+')
    })
}

impl Reference<'_> {
    /// What is wrong with a reference that has the right keys: an id that is
    /// not the shape §3.1 gives its type, or an empty `type`. `None` when it
    /// is well formed.
    pub fn problem(&self) -> Option<String> {
        let hex =
            |g: &str| g.len() == 32 && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let (ids_ok, ty) = match *self {
            Reference::Missing => return None,
            Reference::Object { id, ty } => (!id.is_empty(), ty),
            Reference::Component { id, object, ty } => (!id.is_empty() && !object.is_empty(), ty),
            Reference::Asset { guid, file_id, ty } => {
                if !hex(guid) {
                    return Some(format!("guid {guid:?} is not 32 lowercase hex digits"));
                }
                if !is_id(file_id) {
                    return Some(format!(
                        "file_id {file_id:?} is neither a signed 64-bit integer in decimal \
                         nor `<u64>-<u64>` (§5.1)"
                    ));
                }
                (true, ty)
            }
        };
        if !ids_ok {
            Some("an empty id".into())
        } else if ty.is_empty() {
            Some("an empty `type`".into())
        } else {
            None
        }
    }
}

/// What a reference names.
#[derive(Clone)]
pub enum Resolved<'a> {
    /// `{"missing": true}`.
    Missing,
    Object {
        doc: &'a Document,
        object: &'a Value,
    },
    Component {
        doc: &'a Document,
        object: &'a Value,
        component: &'a Value,
    },
    /// An entry of one of the [`SECTIONS`].
    Entry {
        doc: &'a Document,
        section: &'static str,
        entry: &'a Value,
    },
    /// Listed in `manifest.external`: referenced, not exported.
    External,
    /// It names nothing. `code` is the validator's name for the failure.
    Dangling { code: &'static str, message: String },
}

#[derive(Default)]
struct DocIndex {
    /// Object id → index in `objects`.
    objects: HashMap<String, usize>,
    /// Component id → (object index, component index).
    components: HashMap<String, (usize, usize)>,
    /// (section, file id) → index in the section.
    entries: HashMap<(&'static str, String), usize>,
}

/// One JSON document of the export: a scene or an asset file.
pub struct Document {
    /// Relative to the export, as the manifest names it.
    pub file: String,
    pub guid: String,
    /// The source asset's project path.
    pub path: String,
    /// The directory name: `"scenes"`, `"prefabs"`, `"models"`…
    pub kind: String,
    pub json: Value,
    index: DocIndex,
}

impl Document {
    /// Indexes a parsed document. `file`, `guid`, `path` and `kind` are the
    /// manifest's.
    pub fn new(file: &str, guid: &str, path: &str, kind: &str, json: Value) -> Self {
        let mut index = DocIndex::default();
        for (oi, object) in json.arr("objects").iter().enumerate() {
            if let Some(id) = object.str("id") {
                index.objects.entry(id.to_string()).or_insert(oi);
            }
            for (ci, component) in object.arr("components").iter().enumerate() {
                if let Some(id) = component.str("id") {
                    index.components.entry(id.to_string()).or_insert((oi, ci));
                }
            }
        }
        for section in SECTIONS {
            for (i, entry) in json.arr(section).iter().enumerate() {
                if let Some(id) = entry.str("file_id") {
                    index.entries.entry((section, id.to_string())).or_insert(i);
                }
            }
        }
        Document {
            file: file.to_string(),
            guid: guid.to_string(),
            path: path.to_string(),
            kind: kind.to_string(),
            json,
            index,
        }
    }

    pub fn is_scene(&self) -> bool {
        self.kind == "scenes"
    }

    /// The GameObjects, depth first.
    pub fn objects(&self) -> &[Value] {
        self.json.arr("objects")
    }

    /// The object with this id.
    pub fn object(&self, id: &str) -> Option<&Value> {
        self.index.objects.get(id).map(|i| &self.objects()[*i])
    }

    /// The first object with this `path` (§5.1: unique in a document).
    pub fn object_at(&self, path: &str) -> Option<&Value> {
        self.objects().iter().find(|o| o.str("path") == Some(path))
    }

    /// The component with this id, and the object that owns it.
    pub fn component(&self, id: &str) -> Option<(&Value, &Value)> {
        let (oi, ci) = *self.index.components.get(id)?;
        let object = &self.objects()[oi];
        Some((object, &object.arr("components")[ci]))
    }

    /// The entry of `section` with this file id.
    pub fn entry(&self, section: &str, file_id: &str) -> Option<&Value> {
        let section = SECTIONS.iter().find(|s| **s == section)?;
        let i = self.index.entries.get(&(*section, file_id.to_string()))?;
        Some(&self.json.arr(section)[*i])
    }

    /// The entry with this file id in whichever section has it.
    pub fn any_entry(&self, file_id: &str) -> Option<(&'static str, &Value)> {
        SECTIONS
            .iter()
            .find_map(|s| self.entry(s, file_id).map(|e| (*s, e)))
    }

    /// The ids of the subtree under `root`, the root first, in `objects`
    /// order: a rig's joints (§8.2).
    pub fn subtree(&self, root: &str) -> Vec<&str> {
        let mut inside: HashSet<&str> = HashSet::new();
        let mut out = Vec::new();
        for object in self.objects() {
            let Some(id) = object.str("id") else { continue };
            let under = id == root
                || object
                    .str("parent")
                    .is_some_and(|parent| inside.contains(parent));
            if under {
                inside.insert(id);
                out.push(id);
            }
        }
        out
    }
}

/// An export read from a folder.
pub struct Export {
    pub dir: PathBuf,
    pub manifest: Value,
    /// `project.json`, `null` when the folder has none.
    pub project: Value,
    /// The scenes in manifest order, then the assets in manifest order.
    pub documents: Vec<Document>,
    by_guid: HashMap<String, usize>,
    external: HashSet<(String, String)>,
}

impl Export {
    /// Reads `manifest.json`, `project.json` and every document the
    /// manifest lists. The error names the file.
    pub fn load(dir: &Path) -> Result<Export, String> {
        let manifest = read_json(dir, "manifest.json")?;
        let format = manifest.str("format").unwrap_or("");
        if format != FORMAT {
            return Err(format!("manifest.json: format {format:?}, not {FORMAT:?}"));
        }
        let version = manifest.at("format_version").as_u64();
        if version != Some(FORMAT_VERSION) {
            return Err(format!(
                "manifest.json: format_version {}: this reader knows {FORMAT_VERSION}",
                version.map_or("missing".to_string(), |v| v.to_string())
            ));
        }
        let project = read_json(dir, "project.json")?;
        let mut documents = Vec::new();
        for (list, scene) in [("scenes", true), ("assets", false)] {
            for entry in manifest.arr(list) {
                let field = |key: &str| {
                    entry
                        .str(key)
                        .ok_or_else(|| format!("manifest.json: a `{list}` entry has no `{key}`"))
                };
                let file = field("file")?;
                if !safe_relative(file) {
                    return Err(format!(
                        "manifest.json: {file:?} is not a path inside the export"
                    ));
                }
                let kind = if scene { "scenes" } else { field("kind")? };
                let json = read_json(dir, file)?;
                documents.push(Document::new(
                    file,
                    field("guid")?,
                    field("path")?,
                    kind,
                    json,
                ));
            }
        }
        Ok(Export::from_parts(dir, manifest, project, documents))
    }

    /// An export from values already read.
    pub fn from_parts(
        dir: &Path,
        manifest: Value,
        project: Value,
        documents: Vec<Document>,
    ) -> Export {
        let mut by_guid = HashMap::new();
        for (i, doc) in documents.iter().enumerate() {
            by_guid.entry(doc.guid.clone()).or_insert(i);
        }
        let external = manifest
            .arr("external")
            .iter()
            .filter_map(|e| Some((e.str("guid")?.to_string(), e.str("file_id")?.to_string())))
            .collect();
        Export {
            dir: dir.to_path_buf(),
            manifest,
            project,
            documents,
            by_guid,
            external,
        }
    }

    /// The document of the asset or scene with this GUID.
    pub fn document(&self, guid: &str) -> Option<&Document> {
        self.by_guid.get(guid).map(|i| &self.documents[*i])
    }

    /// The first document whose source path is `path`
    /// (`"Assets/Prefabs/PrefabA.prefab"`).
    pub fn document_at(&self, path: &str) -> Option<&Document> {
        self.documents.iter().find(|d| d.path == path)
    }

    pub fn scenes(&self) -> impl Iterator<Item = &Document> {
        self.documents.iter().filter(|d| d.is_scene())
    }

    /// True when `manifest.external` lists the pair.
    pub fn is_external(&self, guid: &str, file_id: &str) -> bool {
        self.external
            .contains(&(guid.to_string(), file_id.to_string()))
    }

    /// The file of a binary.
    pub fn bin_path(&self, hash: &str) -> PathBuf {
        self.dir.join("bin").join(format!("{hash}.tuxb"))
    }

    /// The bytes of a binary. Parse them with [`crate::tuxb::parse`].
    pub fn read_bin(&self, hash: &str) -> Result<Vec<u8>, String> {
        if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{hash:?} is not a binary's name"));
        }
        let path = self.bin_path(hash);
        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// What `reference`, written in `from`, names. `null` and values that
    /// are not references give `None`.
    pub fn resolve<'a>(&'a self, from: &'a Document, reference: &Value) -> Option<Resolved<'a>> {
        Some(match Reference::of(reference)? {
            Reference::Missing => Resolved::Missing,
            Reference::Object { id, .. } => match from.object(id) {
                Some(object) => Resolved::Object { doc: from, object },
                None => dangling(format!("no object {id:?} in this document")),
            },
            Reference::Component { id, object, .. } => match from.component(id) {
                Some((owner, component)) if owner.str("id") == Some(object) => {
                    Resolved::Component {
                        doc: from,
                        object: owner,
                        component,
                    }
                }
                Some((owner, _)) => Resolved::Dangling {
                    code: "wrong_owner",
                    message: format!(
                        "component {id:?} belongs to object {:?}, not {object:?}",
                        owner.str("id").unwrap_or("")
                    ),
                },
                None => dangling(format!("no component {id:?} in this document")),
            },
            Reference::Asset { guid, file_id, ty } => self.resolve_asset(guid, file_id, ty),
        })
    }

    /// What an asset reference names (§5.2).
    pub fn resolve_asset(&self, guid: &str, file_id: &str, ty: &str) -> Resolved<'_> {
        let Some(doc) = self.document(guid) else {
            return if self.is_external(guid, file_id) {
                Resolved::External
            } else {
                dangling(format!(
                    "{guid}#{file_id} ({ty}) is neither an exported asset nor in `external`"
                ))
            };
        };
        if is_object_type(ty) {
            return match doc.object(file_id) {
                Some(object) => Resolved::Object { doc, object },
                None => dangling(format!("no object {file_id:?} in {}", doc.file)),
            };
        }
        if let Some(section) = section_of_type(ty) {
            return match doc.entry(section, file_id) {
                Some(entry) => Resolved::Entry {
                    doc,
                    section,
                    entry,
                },
                None => dangling(format!("no {file_id:?} in `{section}` of {}", doc.file)),
            };
        }
        if let Some((object, component)) = doc.component(file_id) {
            return Resolved::Component {
                doc,
                object,
                component,
            };
        }
        match doc.any_entry(file_id) {
            Some((section, entry)) => Resolved::Entry {
                doc,
                section,
                entry,
            },
            None if self.is_external(guid, file_id) => Resolved::External,
            None => dangling(format!("no {file_id:?} ({ty}) in {}", doc.file)),
        }
    }
}

fn dangling<'a>(message: String) -> Resolved<'a> {
    Resolved::Dangling {
        code: "dangling_reference",
        message,
    }
}

fn read_json(dir: &Path, file: &str) -> Result<Value, String> {
    let bytes = std::fs::read(dir.join(file)).map_err(|e| format!("{file}: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    json::parse(&text).map_err(|e| format!("{file}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::new(
            "prefabs/a.json",
            "aa",
            "Assets/a.prefab",
            "prefabs",
            json::parse(text).unwrap(),
        )
    }

    #[test]
    fn the_four_reference_forms_and_what_is_not_one() {
        let v = |t: &str| json::parse(t).unwrap();
        assert_eq!(
            Reference::of(&v("{\"missing\": true}")),
            Some(Reference::Missing)
        );
        assert_eq!(
            Reference::of(&v(
                "{\"object\": \"7-0\", \"type\": \"UnityEngine.Transform\"}"
            )),
            Some(Reference::Object {
                id: "7-0",
                ty: "UnityEngine.Transform"
            })
        );
        assert_eq!(
            Reference::of(&v(
                "{\"component\": \"8-0\", \"object\": \"7-0\", \"type\": \"T\"}"
            )),
            Some(Reference::Component {
                id: "8-0",
                object: "7-0",
                ty: "T"
            })
        );
        assert_eq!(
            Reference::of(&v(
                "{\"file_id\": \"1\", \"guid\": \"ab\", \"type\": \"UnityEngine.Mesh\"}"
            )),
            Some(Reference::Asset {
                guid: "ab",
                file_id: "1",
                ty: "UnityEngine.Mesh"
            })
        );
        for not in [
            "null",
            "{\"missing\": false}",
            "{\"center\": [0, 0, 0], \"extents\": [1, 1, 1]}",
            "{\"name\": \"Patrol\", \"value\": 1}",
            "{\"file_id\": \"1\", \"guid\": \"ab\", \"type\": \"T\", \"path\": \"x\"}",
            "{\"object\": 7, \"type\": \"T\"}",
            // Nearly a reference: a key missing, or one too many.
            "{\"file_id\": \"1\", \"guid\": \"ab\", \"name\": \"x\"}",
        ] {
            assert_eq!(Reference::of(&v(not)), None, "{not}");
        }
    }

    #[test]
    fn a_document_finds_objects_components_entries_and_subtrees() {
        let d = doc(
            "{\"objects\": [
                {\"id\": \"1\", \"parent\": null, \"path\": \"A\", \"components\": [{\"id\": \"10\"}]},
                {\"id\": \"2\", \"parent\": \"1\", \"path\": \"A/B\"},
                {\"id\": \"3\", \"parent\": \"2\", \"path\": \"A/B/C\"},
                {\"id\": \"4\", \"parent\": null, \"path\": \"D\"}
             ],
             \"meshes\": [{\"file_id\": \"-5\"}, {\"file_id\": \"9\"}]}",
        );
        assert_eq!(d.object("2").unwrap().str("path"), Some("A/B"));
        assert_eq!(d.object_at("A/B/C").unwrap().str("id"), Some("3"));
        let (owner, component) = d.component("10").unwrap();
        assert_eq!(
            (owner.str("id"), component.str("id")),
            (Some("1"), Some("10"))
        );
        assert!(d.entry("meshes", "-5").is_some());
        assert!(d.entry("materials", "-5").is_none());
        assert_eq!(d.any_entry("9").map(|(s, _)| s), Some("meshes"));
        assert_eq!(d.subtree("1"), ["1", "2", "3"]);
        assert_eq!(d.subtree("2"), ["2", "3"]);
        assert!(d.subtree("nope").is_empty());
    }

    #[test]
    fn only_paths_inside_the_export_are_safe() {
        assert!(safe_relative("scenes/a.json"));
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a\\b", "./a"] {
            assert!(!safe_relative(bad), "{bad}");
        }
    }
}
