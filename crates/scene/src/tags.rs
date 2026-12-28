//! The project's tags (issue #335, ADR 0104): `assets/tags.ron` lists the
//! names an entity's `tags` may have.
//!
//! ```ron
//! (
//!     version: 1,
//!     tags: [
//!         (name: "player", help: "Who the camera follows"),
//!         (name: "hazard"),
//!     ],
//! )
//! ```
//!
//! The file is optional. Without it a tag is free text, as it always was;
//! with it the editor offers these names and `scene check` refuses another
//! one, so a typo is found before the game looks for a tag nobody has. The
//! runtime never sees the file.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const TAGS_FILE: &str = "assets/tags.ron";
pub const TAGS_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TagList {
    pub version: u32,
    /// In the order the editor offers them.
    pub tags: Vec<TagDef>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TagDef {
    pub name: String,
    /// What the tag means, shown beside it in the editor.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
}

impl TagList {
    /// The project's tags, `None` without the file.
    pub fn load(root: &Path) -> Result<Option<Self>, String> {
        let path = root.join(TAGS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::from_ron(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        let list: TagList = ron::from_str(text).map_err(|e| format!("parse error: {e}"))?;
        if list.version != TAGS_VERSION {
            return Err(format!(
                "tags version {} (this engine reads {TAGS_VERSION})",
                list.version
            ));
        }
        let problems = list.problems();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        Ok(list)
    }

    pub fn to_ron(&self) -> String {
        crate::to_ron_pretty(self)
    }

    /// What is wrong with the list itself (empty when nothing).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, t) in self.tags.iter().enumerate() {
            if t.name.is_empty() || t.name.trim() != t.name {
                out.push(format!(
                    "tag {}: `{}` is empty or has spaces around it",
                    i + 1,
                    t.name
                ));
            }
            if self.tags[..i].iter().any(|o| o.name == t.name) {
                out.push(format!("tag `{}` is listed twice", t.name));
            }
        }
        out
    }

    pub fn has(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.name == tag)
    }

    /// What is wrong with an entity's `tags`: one message for each that is
    /// not in the list, with the listed name it is closest to when it looks
    /// like a slip of the keyboard.
    pub fn check(&self, tags: &[String]) -> Vec<String> {
        let unknown = tags.iter().filter(|t| !self.has(t));
        unknown
            .map(|t| match self.closest(t) {
                Some(near) => {
                    format!("tag `{t}` is not in {TAGS_FILE} (did you mean `{near}`?)")
                }
                None => format!("tag `{t}` is not in {TAGS_FILE}"),
            })
            .collect()
    }

    /// The listed name a few letters away from `tag`: one for a short name,
    /// two from six letters on. The first in the list wins a tie.
    fn closest(&self, tag: &str) -> Option<&str> {
        let most = if tag.chars().count() < 6 { 1 } else { 2 };
        let far = |t: &TagDef| distance(&t.name.to_lowercase(), &tag.to_lowercase());
        let near = self.tags.iter().map(|t| (far(t), t.name.as_str()));
        near.min_by_key(|(d, _)| *d)
            .filter(|(d, _)| *d <= most)
            .map(|(_, name)| name)
    }
}

/// How many letters to put in, take out, change or swap with the next one to
/// make `b` of `a`.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before = vec![0; b.len() + 1];
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut next = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = row[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            next[j] = change.min(row[j] + 1).min(next[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                next[j] = next[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut row, next);
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> TagList {
        let tags = names.iter().map(|n| TagDef {
            name: n.to_string(),
            help: String::new(),
        });
        TagList {
            version: TAGS_VERSION,
            tags: tags.collect(),
        }
    }

    #[test]
    fn letters_apart() {
        for (a, b, n) in [
            ("", "", 0),
            ("", "ab", 2),
            ("door", "door", 0),
            ("door", "dor", 1),
            ("hazard", "hazrad", 1),
            ("hazard", "hazards", 1),
            ("spawn", "coin", 4),
        ] {
            assert_eq!(distance(a, b), n, "{a} {b}");
            assert_eq!(distance(b, a), n, "{b} {a}");
        }
    }

    #[test]
    fn a_slip_gets_the_name_it_meant_and_another_word_does_not() {
        let l = list(&["player", "hazard", "door"]);
        let said = |t: &str| l.check(&[t.to_string()]).join("|");
        assert_eq!(said("hazard"), "");
        assert_eq!(
            said("hazrad"),
            "tag `hazrad` is not in assets/tags.ron (did you mean `hazard`?)"
        );
        assert_eq!(
            said("Door"),
            "tag `Door` is not in assets/tags.ron (did you mean `door`?)"
        );
        assert_eq!(said("lamp"), "tag `lamp` is not in assets/tags.ron");
    }

    #[test]
    fn a_list_that_contradicts_itself_does_not_load() {
        let text = list(&["door", "door", " lamp", ""]).to_ron();
        let e = TagList::from_ron(&text).unwrap_err();
        for part in ["`door` is listed twice", "tag 3: ` lamp`", "tag 4: ``"] {
            assert!(e.contains(part), "{e}");
        }
        assert!(TagList::from_ron("(version: 2, tags: [])").is_err());
        let ok = list(&["door"]);
        assert_eq!(TagList::from_ron(&ok.to_ron()).unwrap(), ok);
    }
}
