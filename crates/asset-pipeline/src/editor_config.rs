//! `[editor]` of `trino.toml` (ADR 0100): what the editor does for this
//! project beyond editing it.
//!
//! ```toml
//! [editor]
//! after_save = ["cargo", "run", "-p", "bake-levels", "--", "{files}"]
//! ```

use std::path::Path;

/// The argument that stands for the saved files.
pub const FILES: &str = "{files}";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorConfig {
    /// The command the editor runs when the person saves a scene or a
    /// prefab: a program and its arguments, one by one (no shell reads
    /// them). [`FILES`] as an argument becomes the saved files, one argument
    /// each. Empty: none.
    pub after_save: Vec<String>,
}

impl EditorConfig {
    /// `<root>/trino.toml`'s (a project without one: nothing).
    pub fn load(root: &Path) -> Result<EditorConfig, String> {
        match std::fs::read_to_string(crate::ship::path(root)) {
            Ok(t) => Self::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", crate::ship::path(root).display())),
        }
    }

    pub fn parse(text: &str) -> Result<EditorConfig, String> {
        let doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("trino.toml: {e}"))?;
        let mut config = EditorConfig::default();
        let Some(editor) = doc.get("editor") else {
            return Ok(config);
        };
        let table = editor
            .as_table_like()
            .ok_or("trino.toml: `editor` is a table ([editor])")?;
        for (key, value) in table.iter() {
            match key {
                "after_save" => config.after_save = command(value)?,
                _ => {
                    return Err(format!(
                        "trino.toml: [editor] has no `{key}` (it takes after_save)"
                    ));
                }
            }
        }
        Ok(config)
    }

    /// [`after_save`](Self::after_save) for `files`: the program and its
    /// arguments, `None` without a command.
    pub fn after_save_for(&self, files: &[String]) -> Option<(String, Vec<String>)> {
        let (program, args) = self.after_save.split_first()?;
        let args = args
            .iter()
            .flat_map(|a| {
                if a == FILES {
                    files.to_vec()
                } else {
                    vec![a.clone()]
                }
            })
            .collect();
        Some((program.clone(), args))
    }
}

fn command(value: &toml_edit::Item) -> Result<Vec<String>, String> {
    let wrong = "trino.toml: [editor] after_save is a list of words, the program first: \
                 after_save = [\"cargo\", \"run\", \"-p\", \"bake-levels\"]";
    let words: Vec<String> = value
        .as_array()
        .ok_or(wrong)?
        .iter()
        .map(|v| v.as_str().map(String::from))
        .collect::<Option<_>>()
        .ok_or(wrong)?;
    if words
        .first()
        .is_some_and(|w| w.trim().is_empty() || w == FILES)
    {
        return Err(wrong.into());
    }
    if let Some(w) = words.iter().find(|w| w.contains(FILES) && *w != FILES) {
        return Err(format!(
            "trino.toml: [editor] after_save: `{FILES}` is an argument by itself, not part of `{w}`"
        ));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_words_and_the_files_take_their_place() {
        let c = EditorConfig::parse(
            "[project]\nname = \"x\"\n[editor]\n\
             after_save = [\"cargo\", \"run\", \"--\", \"{files}\", \"-v\"]\n",
        )
        .unwrap();
        let files = [
            "scenes/a b.scene.ron".to_string(),
            "prefabs/c.prefab.ron".into(),
        ];
        let (program, args) = c.after_save_for(&files).unwrap();
        assert_eq!(program, "cargo");
        // A file is one argument, spaces and all: no shell splits it.
        assert_eq!(
            args,
            [
                "run",
                "--",
                "scenes/a b.scene.ron",
                "prefabs/c.prefab.ron",
                "-v"
            ]
        );
        for none in [
            "",
            "[project]\nname = \"x\"\n",
            "[editor]\n",
            "[editor]\nafter_save = []\n",
        ] {
            let c = EditorConfig::parse(none).unwrap();
            assert_eq!(c.after_save_for(&files), None, "{none:?}");
        }
    }

    #[test]
    fn a_wrong_editor_table_says_what_it_takes() {
        for (text, says) in [
            ("editor = 3\n", "a table"),
            ("[editor]\nafter_safe = []\n", "no `after_safe`"),
            (
                "[editor]\nafter_save = \"make levels\"\n",
                "a list of words",
            ),
            ("[editor]\nafter_save = [\"make\", 3]\n", "a list of words"),
            ("[editor]\nafter_save = [\"\"]\n", "a list of words"),
            ("[editor]\nafter_save = [\"{files}\"]\n", "a list of words"),
            (
                "[editor]\nafter_save = [\"make\", \"F={files}\"]\n",
                "by itself",
            ),
        ] {
            let e = EditorConfig::parse(text).unwrap_err();
            assert!(e.contains(says) && e.contains("trino.toml"), "{text}: {e}");
        }
    }
}
