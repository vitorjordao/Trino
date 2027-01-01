//! Swapping a model's trim sheet (issue #369, ADR 0125). A sheet is a
//! material's `texture`, so a swap is the material that draws the layout's
//! other sheet: one the project has, or a copy of the current one with that
//! sheet. In a prefab instance it is the usual `material` override.

use std::collections::BTreeMap;

use eframe::egui;
use trino_scene::MaterialDef;
use trino_scene::trim::{TrimLayout, sheets_for};

use crate::theme;

/// The project's layouts. `own` below is the texture a model draws by
/// default (its manifest `texture`).
#[derive(Clone, Copy)]
pub struct Sheets<'a> {
    pub layouts: &'a [(String, TrimLayout)],
}

/// What putting a sheet on takes.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// This material (`None`: the model's own texture needs none).
    Material(Option<String>),
    /// A material to create first, by name (without `materials/`).
    New(String, MaterialDef),
}

impl Sheets<'_> {
    /// The sheet a model drawn with `material` samples, if it is a trim
    /// sheet, with its layout and the layout's sheets.
    pub fn of<'a>(
        &'a self,
        materials: &'a BTreeMap<String, MaterialDef>,
        own: Option<&'a str>,
        material: Option<&str>,
    ) -> Option<(&'a str, &'a str, Vec<&'a str>)> {
        let sprite = material
            .and_then(|m| materials.get(m))
            .and_then(|m| m.texture.as_deref())
            .or(own)?;
        let (layout, sheets) = sheets_for(self.layouts, sprite)?;
        Some((layout, sprite, sheets))
    }

    /// The textures a material that samples `current` may change to: the
    /// layout's sheets for a trim sheet, every one otherwise.
    pub fn offered(&self, current: Option<&str>, all: &[String]) -> Vec<String> {
        match current.and_then(|c| sheets_for(self.layouts, c)) {
            Some((_, sheets)) => sheets.into_iter().map(str::to_string).collect(),
            None => all.to_vec(),
        }
    }

    /// How to put `sheet` on a surface drawn with `current` whose own
    /// texture is `own`: the material that is the current one with that sheet
    /// in everything (never another surface that happens to use it), or a new
    /// one. `none` says a missing material means the model's own texture here
    /// (not so under a material of the whole model, or a prefab part that
    /// names one). `taken` says a material name is a file already, one the
    /// library could not read among them: it is never written over.
    pub fn swap(
        &self,
        materials: &BTreeMap<String, MaterialDef>,
        own: Option<&str>,
        current: Option<&str>,
        sheet: &str,
        none: bool,
        taken: &dyn Fn(&str) -> bool,
    ) -> Pick {
        let now = current
            .and_then(|m| materials.get(m))
            .cloned()
            .unwrap_or_default();
        let wanted = MaterialDef {
            texture: Some(sheet.to_string()),
            ..now.clone()
        };
        if let Some((name, _)) = materials.iter().find(|(_, d)| **d == wanted) {
            return Pick::Material(Some(name.clone()));
        }
        let plain = MaterialDef {
            texture: None,
            ..now
        } == MaterialDef::default();
        if none && own == Some(sheet) && plain {
            return Pick::Material(None);
        }
        let stem = sheet.rsplit('/').next().unwrap_or(sheet);
        let mut name = stem.to_string();
        let mut n = 2;
        loop {
            let logical = format!("materials/{name}");
            if !materials.contains_key(&logical) && !taken(&logical) {
                return Pick::New(name, wanted);
            }
            name = format!("{stem}-{n}");
            n += 1;
        }
    }
}

/// Whether a material's file is there, whether the library could read it or
/// not.
pub fn on_disk(logical: &str) -> bool {
    trino_scene::Library::material_file(std::path::Path::new(""), logical).exists()
}

/// The "Trim sheet" picker of a surface that samples one: the layout's sheets
/// and no other texture. `slot` names the submesh of a model that has
/// several. Returns the sheet chosen.
pub fn row(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    slot: Option<(usize, &str)>,
    layout: &str,
    current: &str,
    sheets: &[&str],
) -> Option<String> {
    let mut picked = None;
    let short = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let (label, of) = match slot {
        Some((i, name)) => (
            format!("Sheet {}", i + 1),
            format!(" Submesh {} (`{name}`) of the model.", i + 1),
        ),
        None => ("Trim sheet".to_string(), String::new()),
    };
    theme::prop(ui, &label, |ui| {
        let w = ui.available_width() - 8.0;
        theme::fixed_width(ui, w, |ui| {
            let combo = egui::ComboBox::from_id_salt(("trim-sheet", id))
                .selected_text(short(current))
                .width(w)
                .truncate()
                .show_ui(ui, |ui| {
                    for s in sheets {
                        if ui.selectable_label(*s == current, short(s)).clicked() && *s != current {
                            picked = Some(s.to_string());
                        }
                    }
                })
                .response;
            combo.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, &label)
            });
            combo.on_hover_text(format!(
                "The sheets of the `{layout}` trim layout: the same UVs on another \
                     material. It changes the material drawn here.{of}"
            ));
        });
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: Option<&str> = Some("sprites/stone");

    fn layouts() -> Vec<(String, TrimLayout)> {
        let text = r#"(size: (64, 64), density: 64,
            strips: [(name: "a", y: 0, h: 32, pad: 4)],
            sheets: ["sprites/stone", "sprites/wood"])"#;
        vec![("kit".into(), TrimLayout::parse(text).unwrap())]
    }

    fn material(texture: &str) -> MaterialDef {
        MaterialDef {
            texture: Some(texture.into()),
            ..MaterialDef::default()
        }
    }

    #[test]
    fn a_trim_sheet_offers_its_layout_and_nothing_else() {
        let layouts = layouts();
        let s = Sheets { layouts: &layouts };
        let all: Vec<String> = ["sprites/brick", "sprites/stone", "sprites/wood"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            s.offered(Some("sprites/wood"), &all),
            ["sprites/stone", "sprites/wood"]
        );
        assert_eq!(s.offered(Some("sprites/brick"), &all), all);
        assert_eq!(s.offered(None, &all), all);
        let materials = BTreeMap::new();
        let (layout, current, offered) = s.of(&materials, OWN, None).unwrap();
        assert_eq!((layout, current), ("kit", "sprites/stone"));
        assert_eq!(offered, ["sprites/stone", "sprites/wood"]);
        assert!(s.of(&materials, None, None).is_none());
    }

    #[test]
    fn a_swap_takes_the_same_surface_with_that_sheet_or_makes_one() {
        let layouts = layouts();
        let s = Sheets { layouts: &layouts };
        let free = |_: &str| false;
        let swap = |materials: &BTreeMap<String, MaterialDef>, current, sheet, none| {
            s.swap(materials, OWN, current, sheet, none, &free)
        };
        let mut materials = BTreeMap::from([("materials/oak".into(), material("sprites/wood"))]);
        assert_eq!(
            swap(&materials, None, "sprites/wood", true),
            Pick::Material(Some("materials/oak".into()))
        );
        // Back to the model's own sheet: no material.
        assert_eq!(
            swap(&materials, Some("materials/oak"), "sprites/stone", true),
            Pick::Material(None)
        );
        // Under a material that is named, one has to be named.
        assert_eq!(
            swap(&materials, Some("materials/oak"), "sprites/stone", false),
            Pick::New("stone".into(), material("sprites/stone"))
        );
        // Another surface on that sheet is not taken for this one.
        materials.clear();
        let ghost = MaterialDef {
            tint: [255, 255, 255, 60],
            ..material("sprites/wood")
        };
        materials.insert("materials/a-ghost".into(), ghost);
        assert_eq!(
            swap(&materials, None, "sprites/wood", true),
            Pick::New("wood".into(), material("sprites/wood"))
        );
        // The current surface is kept; only the sheet changes.
        let glossy = MaterialDef {
            gloss: 40,
            ..material("sprites/stone")
        };
        materials.insert("materials/wood".into(), glossy.clone());
        assert_eq!(
            swap(&materials, Some("materials/wood"), "sprites/wood", true),
            Pick::New(
                "wood-2".into(),
                MaterialDef {
                    texture: Some("sprites/wood".into()),
                    ..glossy
                }
            )
        );
        // A file the library could not read is not written over.
        materials.clear();
        assert_eq!(
            s.swap(&materials, OWN, None, "sprites/wood", true, &|l| l
                == "materials/wood"),
            Pick::New("wood-2".into(), material("sprites/wood"))
        );
    }
}
