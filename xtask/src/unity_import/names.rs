//! Names. Entity names are kept from Unity and made unique where the engine
//! addresses them (their name path, so `props` references and saves can name
//! one); asset names (models, materials, sprites, prefabs) are slugs, made
//! unique in a way that does not depend on the order the export is read.

use std::collections::{BTreeMap, HashSet};

use trino_unity::sha256;

/// A file-name-safe lower-case name: `[a-z0-9_-]`, never empty.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "x".into() } else { out }
}

/// A short stable hash of `text`, for the names that collide.
pub fn short_hash(text: &str) -> String {
    sha256::hex(&sha256::sha256(text.as_bytes()))[..6].to_string()
}

/// Names for `(key, preferred name)` pairs: the slug of the preferred name,
/// and, where several keys want the same slug, every one of them gets
/// `-<hash of its key>` (so adding an asset never renames the others).
pub fn assign(wanted: &[(String, String)]) -> BTreeMap<String, String> {
    let mut by_slug: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for (key, preferred) in wanted {
        by_slug.entry(slug(preferred)).or_default().push(key);
    }
    let mut out = BTreeMap::new();
    for (name, keys) in by_slug {
        let mut keys = keys;
        keys.sort();
        keys.dedup();
        if keys.len() == 1 {
            out.insert(keys[0].clone(), name);
        } else {
            for k in keys {
                out.insert(k.clone(), format!("{name}-{}", short_hash(k)));
            }
        }
    }
    out
}

/// An entity name for the engine's name paths: Unity's own, with `/`
/// replaced (it separates the levels of a path), never empty.
pub fn entity_name(unity: &str) -> String {
    let n = unity.replace('/', "_");
    if n.trim().is_empty() {
        "unnamed".to_string()
    } else {
        n
    }
}

/// The names taken among one parent's children.
#[derive(Default)]
pub struct Siblings(HashSet<String>);

impl Siblings {
    /// `wanted`, or `wanted-2`, `wanted-3`... the first one free.
    pub fn take(&mut self, wanted: &str) -> String {
        let base = entity_name(wanted);
        let mut name = base.clone();
        let mut n = 2;
        while !self.0.insert(name.clone()) {
            name = format!("{base}-{n}");
            n += 1;
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_file_safe() {
        assert_eq!(slug("Foço circular plataforma"), "fo-o-circular-plataforma");
        assert_eq!(slug("PrefabA"), "prefaba");
        assert_eq!(slug("--"), "x");
        assert_eq!(slug("Mat_01 (Instance)"), "mat_01-instance");
    }

    #[test]
    fn colliding_names_all_take_a_hash_and_the_rest_keep_theirs() {
        let n = assign(&[
            ("g1#1".into(), "Visual".into()),
            ("g2#1".into(), "Visual".into()),
            ("g3#1".into(), "Floor".into()),
        ]);
        assert_eq!(n["g3#1"], "floor");
        assert!(n["g1#1"].starts_with("visual-") && n["g2#1"].starts_with("visual-"));
        assert_ne!(n["g1#1"], n["g2#1"]);
        // The same input in another order gives the same names.
        let m = assign(&[
            ("g3#1".into(), "Floor".into()),
            ("g2#1".into(), "Visual".into()),
            ("g1#1".into(), "Visual".into()),
        ]);
        assert_eq!(n, m);
    }

    #[test]
    fn sibling_names_are_unique_and_slashes_go() {
        let mut s = Siblings::default();
        assert_eq!(s.take("Sibling"), "Sibling");
        assert_eq!(s.take("Sibling"), "Sibling-2");
        assert_eq!(s.take("Sibling"), "Sibling-3");
        assert_eq!(s.take("Weird/Name"), "Weird_Name");
        assert_eq!(s.take(""), "unnamed");
    }
}
