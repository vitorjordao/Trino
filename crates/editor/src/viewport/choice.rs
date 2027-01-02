//! What a person chose of how the Scene view shows a project (#415). It is
//! kept beside the project's other choices, in the build folder, and in no
//! scene file.

use std::path::Path;

const CHOICE: &str = "target/editor/view.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewChoice {
    /// The level's own lights; else a plain one that follows the camera.
    pub level_lights: bool,
    /// The pins of entities that draw nothing. A selected one shows either way.
    pub pins: bool,
    /// The box of each cluster the bake merges (issue #378).
    pub clusters: bool,
}

impl Default for ViewChoice {
    fn default() -> Self {
        ViewChoice {
            level_lights: true,
            pins: true,
            clusters: false,
        }
    }
}

impl ViewChoice {
    /// The project's, in an editor a person started (a scripted run and a
    /// test always see the same view).
    pub fn load(root: &Path) -> ViewChoice {
        if !crate::scenes::interactive() {
            return ViewChoice::default();
        }
        std::fs::read_to_string(root.join(CHOICE))
            .map(|t| ViewChoice::parse(&t))
            .unwrap_or_default()
    }

    /// Keep it. Best effort: without it the next start has the default.
    pub fn remember(self, root: &Path) {
        if crate::scenes::interactive() {
            let file = root.join(CHOICE);
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, self.to_text());
        }
    }

    fn to_text(self) -> String {
        let lights = if self.level_lights { "level" } else { "plain" };
        let pins = if self.pins { "shown" } else { "hidden" };
        let clusters = if self.clusters { "shown" } else { "hidden" };
        format!("lights {lights}\npins {pins}\nclusters {clusters}\n")
    }

    /// (A line it does not know says nothing.)
    fn parse(text: &str) -> ViewChoice {
        let says = |line: &str| text.lines().any(|l| l.trim() == line);
        ViewChoice {
            level_lights: !says("lights plain"),
            pins: !says("pins hidden"),
            clusters: says("clusters shown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_reads_back_and_the_default_shows_everything() {
        for (level_lights, pins) in [(true, true), (false, true), (true, false), (false, false)] {
            let choice = ViewChoice {
                level_lights,
                pins,
                clusters: !pins,
            };
            assert_eq!(ViewChoice::parse(&choice.to_text()), choice);
        }
        assert_eq!(ViewChoice::parse("something else\n"), ViewChoice::default());
    }
}
