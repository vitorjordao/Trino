//! "Coming from Unity": the cheat sheet Help shows, one row per thing a
//! Unity user looks for and where it is in Trino.
//!
//! The same rows are in `docs/unity/README.md` (the migration guide); a test
//! here fails when one is missing there, so the window and the guide agree.

use eframe::egui;
use egui::RichText;

use crate::theme::{self, c, icon};

/// One group of the cheat sheet.
pub struct Section {
    pub title: &'static str,
    /// (in Unity, in Trino).
    pub rows: &'static [(&'static str, &'static str)],
}

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Scene view navigation (the same keys)",
        rows: &[
            ("Alt + left drag", "Orbit around the pivot"),
            (
                "Middle drag",
                "Pan (also Ctrl+Alt + left drag, or the View tool)",
            ),
            ("Alt + right drag / wheel", "Zoom"),
            (
                "Hold right button + WASD QE",
                "Flythrough; Shift moves faster, the wheel sets the speed",
            ),
            ("Arrow keys", "Walk forward / back / sideways"),
            ("F", "Frame the selection"),
            ("Q W E R", "View, Move, Rotate, Scale tools"),
            ("T", "Shape tool (Edit Collider, a light's handles)"),
            (
                "Ctrl + click a vertex",
                "Shape tool: delete a path's point (Shift + click its line adds one)",
            ),
            ("X", "World / local axes (Global / Local)"),
            ("Z", "Active entity / selection's center (Pivot / Center)"),
            ("Hold Ctrl while dragging", "Snap (the magnet keeps it on)"),
            ("Hold V", "Vertex snap"),
            (
                "Hold Ctrl + Shift",
                "Surface snap, from the Move tool's middle",
            ),
            (
                "Scene gizmo (top right)",
                "The axis widget: click an axis, the centre for orthographic",
            ),
        ],
    },
    Section {
        title: "Windows",
        rows: &[
            ("Hierarchy", "Hierarchy"),
            ("Inspector", "Inspector"),
            ("Project window", "Assets tab"),
            ("Console", "Console tab"),
            ("Game view", "Game tab (pick the console it simulates)"),
            (
                "Animator / Animation",
                "Animation tab (Clips and Graph modes)",
            ),
            ("Audio Mixer", "Mixer tab"),
            ("Profiler", "Profiler tab"),
            ("UI Toolkit / uGUI", "UI tab (ui/*.ui.ron screens)"),
            ("Lighting / Environment", "Edit › Scene Settings"),
            (
                "Point Light / Spot Light",
                "GameObject › Light, or the Light component",
            ),
            ("Project Settings / Build", "Project tab, File › Build"),
            ("Unity Hub", "The launcher (File › Open Project)"),
        ],
    },
    Section {
        title: "Concepts",
        rows: &[
            ("GameObject", "Entity (a row of the Hierarchy)"),
            ("Component", "Component (Inspector › Add component)"),
            (
                "Scene (.unity)",
                "scenes/<name>.scene.ron (text; File › Open Scene lists every scene in the project)",
            ),
            (
                "Prefab / variant",
                "prefabs/<name>.prefab.ron; Create variant… on an instance or a prefab",
            ),
            (
                "Overrides (Apply, Revert)",
                "Inspector › Overrides of an instance: one at a time or all",
            ),
            (
                "Material + shader",
                "assets/materials/<name>.material.ron; fixed shading models, no shader code",
            ),
            (
                "Scene view draw modes",
                "View › Surface view: base color, normals, depth, LOD, overdraw, wireframe",
            ),
            (
                "Material preview",
                "The material's page: four shapes at real size, in each console's look",
            ),
            (
                "Animator Controller",
                "Animation graph: assets/anim/<name>.anim.ron",
            ),
            ("Main Camera", "The scene's camera in Scene Settings"),
            (
                "Other cameras",
                "The Camera component: its picture shows while it is selected, and Look through",
            ),
            (
                "Particle System",
                "An effect (Assets › Particles) and the Particle effect component that plays it",
            ),
            (
                "MonoBehaviour script",
                "Rust game code (a crate on trino-core); scenes are data it loads",
            ),
            (
                "Play mode",
                "Play (Ctrl+P: your game, or the open scene, in its own window) or Play here (Ctrl+Shift+P)",
            ),
            (
                "Build targets",
                "PC, Web, Nintendo 64, Nintendo 3DS from one project",
            ),
            (
                ".meta files / GUIDs",
                "None: assets are named by their path",
            ),
            (
                "Asset Store / packages",
                "Files in assets/ declared in assets/manifest.toml",
            ),
        ],
    },
    Section {
        title: "Menus and shortcuts",
        rows: &[
            ("Ctrl+N / Ctrl+O", "New Scene / Open Scene"),
            ("Ctrl+S / Ctrl+Shift+S", "Save / Save As"),
            ("Ctrl+Z / Ctrl+Y", "Undo / Redo"),
            ("Ctrl+D / Delete / F2", "Duplicate / Delete / Rename"),
            (
                "Ctrl+C / Ctrl+X / Ctrl+V",
                "Copy / Cut / Paste an entity (as RON text)",
            ),
            (
                "Double-click a prefab",
                "Opens it (Prefab Mode); the breadcrumb goes back to the scene",
            ),
            (
                "Assets › Reimport All",
                "The same (a project opens without rebaking unchanged assets)",
            ),
            ("Ctrl+Shift+N", "GameObject › Create Empty"),
            ("Ctrl+Alt+F", "GameObject › Move To View"),
            ("Ctrl+Shift+F", "GameObject › Align With View"),
            ("Ctrl+P", "Play / Stop"),
            ("Ctrl+K", "Search every command (the command palette)"),
        ],
    },
];

/// Where the full guide is: the engine checkout's file.
pub fn guide_path(engine: &std::path::Path) -> std::path::PathBuf {
    engine.join("docs/unity/README.md")
}

/// The cheat sheet's content (inside its window).
pub fn ui(ui: &mut egui::Ui) -> bool {
    let mut open_guide = false;
    ui.label(
        RichText::new(
            "Trino's editor keeps Unity's navigation, tools and menu layout. \
             What differs is underneath: every scene, prefab, material and \
             screen is a text file, and games are Rust.",
        )
        .color(c::TEXT_WEAK),
    );
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .max_height(380.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, s) in SECTIONS.iter().enumerate() {
                ui.add_space(if i == 0 { 0.0 } else { 8.0 });
                ui.label(RichText::new(s.title).family(theme::bold()));
                egui::Grid::new(("unity-sheet", i))
                    .num_columns(2)
                    .spacing([18.0, 5.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for (unity, trino) in s.rows {
                            ui.label(RichText::new(*unity).color(c::ACCENT_TEXT));
                            ui.label(*trino);
                            ui.end_row();
                        }
                    });
            }
        });
    ui.add_space(8.0);
    if ui
        .button(format!("{}  Open the full guide", icon::BOOK_OPEN))
        .on_hover_text("docs/unity/README.md: the migration path, with pictures and videos")
        .clicked()
    {
        open_guide = true;
    }
    open_guide
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cheat_sheet_row_is_in_the_migration_guide() {
        let guide = guide_path(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let text =
            std::fs::read_to_string(&guide).unwrap_or_else(|e| panic!("{}: {e}", guide.display()));
        let missing: Vec<&str> = SECTIONS
            .iter()
            .flat_map(|s| s.rows.iter())
            .map(|(unity, _)| *unity)
            .filter(|unity| !text.contains(unity))
            .collect();
        assert!(
            missing.is_empty(),
            "{} lacks these Unity terms of the editor's cheat sheet: {missing:?}",
            guide.display()
        );
    }

    #[test]
    fn the_cheat_sheet_has_no_arrow_glyphs() {
        // The editor's fonts have none: they would draw as boxes.
        for s in SECTIONS {
            for (a, b) in s.rows {
                for t in [a, b, &s.title] {
                    assert!(
                        !t.chars().any(|c| ('\u{2190}'..='\u{21ff}').contains(&c)),
                        "arrow glyph in {t:?}"
                    );
                }
            }
        }
    }
}
