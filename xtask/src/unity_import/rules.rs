//! The project's rules file (`--rules <file.ron>`): what each of the
//! project's own classes becomes in Trino.
//!
//! ```ron
//! (
//!     version: 1,
//!     // Unity tag -> Trino tag. Unlisted tags become their lower case.
//!     tags: { "Ground": "ground" },
//!     // Unity layer name -> the collider layer of `assets/physics.ron`.
//!     layers: {},
//!     scripts: {
//!         "Game.Level.Door": Props(kind: "door"),
//!         "Game.Level.Spikes": Tag("hazard"),
//!         "Game.Level.KillZone": Collider(trigger: true),
//!         "Game.Cameras.TrackCamera": Ignore,
//!         "Game.Debug.*": Ignore,
//!     },
//! )
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

pub const RULES_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub enum ScriptRule {
    /// The class means nothing in Trino.
    Ignore,
    /// A tag on the entity (`Tag("hazard")`, or `Tag("unity:Door")`).
    Tag(String),
    /// The class's serialized fields become the entity's `props`: `kind` is
    /// what the game switches on, `fields` (when given) the fields to keep.
    Props {
        kind: String,
        #[serde(default)]
        fields: Option<Vec<String>>,
    },
    /// The entity is solid or a trigger (the bounding box of its model) when
    /// the object has no collider of its own.
    Collider {
        #[serde(default)]
        trigger: bool,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub version: u32,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    #[serde(default)]
    pub layers: BTreeMap<String, String>,
    #[serde(default)]
    pub scripts: BTreeMap<String, ScriptRule>,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            version: RULES_VERSION,
            tags: BTreeMap::new(),
            layers: BTreeMap::new(),
            scripts: BTreeMap::new(),
        }
    }
}

/// Namespaces of Unity's own packages: their scripts (uGUI, the render
/// pipeline's volumes) have no meaning in Trino, so they are not asked for
/// rules (they are still counted in the report).
const PACKAGE_PREFIXES: [&str; 5] = [
    "UnityEngine.",
    "UnityEditor.",
    "Unity.",
    "TMPro.",
    "Cinemachine.",
];

impl Rules {
    pub fn load(path: &Path) -> Result<Rules, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("rules {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("rules {}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Rules, String> {
        // `fields: ["a"]` without `Some(...)`: the file is written by hand.
        let rules: Rules = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| e.to_string())?;
        if rules.version != RULES_VERSION {
            return Err(format!(
                "version {} (this importer reads version {RULES_VERSION})",
                rules.version
            ));
        }
        for (class, rule) in &rules.scripts {
            if let ScriptRule::Props { kind, .. } = rule
                && kind.is_empty()
            {
                return Err(format!("the rule for `{class}` needs a props kind"));
            }
        }
        Ok(rules)
    }

    /// The rule for a class: the exact name first, then the longest
    /// `Namespace.*` that covers it.
    pub fn script(&self, class: &str) -> Option<&ScriptRule> {
        if let Some(r) = self.scripts.get(class) {
            return Some(r);
        }
        self.scripts
            .iter()
            .filter_map(|(k, r)| {
                let prefix = k.strip_suffix('*')?;
                class.starts_with(prefix).then_some((prefix.len(), r))
            })
            .max_by_key(|(n, _)| *n)
            .map(|(_, r)| r)
    }

    /// A class from one of Unity's packages.
    pub fn is_package_class(class: &str) -> bool {
        PACKAGE_PREFIXES.iter().any(|p| class.starts_with(p))
    }

    /// The Trino tag of a Unity tag (`None` for `Untagged`).
    pub fn tag(&self, unity: &str) -> Option<String> {
        if unity.is_empty() || unity == "Untagged" {
            return None;
        }
        Some(
            self.tags
                .get(unity)
                .cloned()
                .unwrap_or_else(|| unity.to_lowercase().replace(char::is_whitespace, "-")),
        )
    }

    /// The collider layer of a Unity layer name (`None`: the default).
    pub fn layer(&self, unity: &str) -> Option<String> {
        if unity.is_empty() || unity == "Default" {
            return None;
        }
        Some(
            self.layers
                .get(unity)
                .cloned()
                .unwrap_or_else(|| layer_name(unity)),
        )
    }
}

/// A layer name `assets/physics.ron` accepts: no spaces.
pub fn layer_name(unity: &str) -> String {
    unity
        .chars()
        .map(|c| {
            if c.is_whitespace() {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"(
        version: 1,
        tags: {"Ground": "floor"},
        scripts: {
            "Game.Level.Door": Props(kind: "door", fields: Some(["speed"])),
            "Game.Debug.*": Ignore,
            "Game.Debug.Keep": Tag("debug"),
            "Game.Level.Kill": Collider(trigger: true),
        },
    )"#;

    #[test]
    fn the_file_parses_and_the_most_specific_rule_wins() {
        let r = Rules::parse(FILE).unwrap();
        assert!(matches!(
            r.script("Game.Level.Door"),
            Some(ScriptRule::Props { kind, fields: Some(f) }) if kind == "door" && f == &["speed"]
        ));
        assert_eq!(r.script("Game.Debug.Other"), Some(&ScriptRule::Ignore));
        assert_eq!(
            r.script("Game.Debug.Keep"),
            Some(&ScriptRule::Tag("debug".into()))
        );
        assert_eq!(
            r.script("Game.Level.Kill"),
            Some(&ScriptRule::Collider { trigger: true })
        );
        assert_eq!(r.script("Game.Unknown"), None);
    }

    #[test]
    fn tags_and_layers_have_defaults() {
        let r = Rules::parse(FILE).unwrap();
        assert_eq!(r.tag("Ground").as_deref(), Some("floor"));
        assert_eq!(r.tag("Moving Platform").as_deref(), Some("moving-platform"));
        assert_eq!(r.tag("Untagged"), None);
        assert_eq!(r.layer("Default"), None);
        assert_eq!(r.layer("Pick Up").as_deref(), Some("pick-up"));
    }

    #[test]
    fn a_bad_file_says_why() {
        assert!(
            Rules::parse("(version: 2)")
                .unwrap_err()
                .contains("version 2")
        );
        assert!(
            Rules::parse("(version: 1, scripts: {\"A\": Props(kind: \"\")})")
                .unwrap_err()
                .contains("props kind")
        );
        assert!(Rules::parse("(version: 1, surprise: 3)").is_err());
        assert!(Rules::is_package_class("UnityEngine.UI.Image"));
        assert!(!Rules::is_package_class("Game.Door"));
    }
}
