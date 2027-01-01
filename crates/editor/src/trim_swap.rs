//! Swapping a model's trim sheet (issue #369, ADR 0125). A sheet is a
//! material's `texture`, so a swap is the material that draws the layout's
//! other sheet: one the project has, or a copy of the current one with that
//! sheet, and with that sheet's maps where the surface wore the old one's
//! (ADR 0121). In a prefab instance it is the usual `material` override.

use std::collections::BTreeMap;

use eframe::egui;
use trino_core::SpriteId;
use trino_scene::trim::{TrimLayout, TrimMap, sheets_for};
use trino_scene::{Library, MapsDef, MaterialDef};

use crate::theme;

/// The project's layouts.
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
    New(String, Box<MaterialDef>),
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

    /// `def` on `sheet`: its color, and each map that was the old sheet's.
    /// A map of its own stays.
    pub fn on_sheet(&self, def: MaterialDef, old: Option<&str>, sheet: &str) -> MaterialDef {
        let pair = old.and_then(|old| {
            self.layouts
                .iter()
                .find_map(|(_, l)| Some((l.sheet_of(old)?, l.sheet_of(sheet)?)))
        });
        let mut def = MaterialDef {
            texture: Some(sheet.to_string()),
            ..def
        };
        if let (Some((from, to)), Some(maps)) = (pair, def.maps.as_mut()) {
            for (slot, kind) in [
                (&mut maps.normal, TrimMap::Normal),
                (&mut maps.orm, TrimMap::Orm),
                (&mut maps.height, TrimMap::Height),
            ] {
                if from.map(kind) == Some(slot.as_str()) {
                    *slot = to.map(kind).unwrap_or_default().to_string();
                }
            }
        }
        def
    }

    /// How to put `sheet` on a surface drawn with `current`, `own` being
    /// what the model draws there without one ([`own_surface`]): the material
    /// that is the current surface with that sheet in everything (never
    /// another that happens to use it), or a new one. `none` says a missing
    /// material means the model's own surface here (not so under a material
    /// of the whole model, or a prefab part that names one). `taken` says a
    /// material name is a file already, one the library could not read among
    /// them: it is never written over.
    pub fn swap(
        &self,
        materials: &BTreeMap<String, MaterialDef>,
        own: &MaterialDef,
        current: Option<&str>,
        sheet: &str,
        none: bool,
        taken: &dyn Fn(&str) -> bool,
    ) -> Pick {
        let now = current
            .and_then(|m| materials.get(m))
            .cloned()
            .unwrap_or_else(|| own.clone());
        let old = now.texture.clone().or_else(|| own.texture.clone());
        let wanted = self.on_sheet(now, old.as_deref(), sheet);
        if let Some((name, _)) = materials.iter().find(|(_, d)| **d == wanted) {
            return Pick::Material(Some(name.clone()));
        }
        if none && wanted == *own {
            return Pick::Material(None);
        }
        let stem = sheet.rsplit('/').next().unwrap_or(sheet);
        let mut name = stem.to_string();
        let mut n = 2;
        loop {
            let logical = format!("materials/{name}");
            if !materials.contains_key(&logical) && !taken(&logical) {
                return Pick::New(name, Box::new(wanted));
            }
            name = format!("{stem}-{n}");
            n += 1;
        }
    }
}

/// What `model` draws in `slot` without a material: its baked `texture` and
/// the maps the manifest gives it (`Library::model_maps`), by the names in
/// `sprites`.
pub fn own_surface(
    lib: &Library,
    model: &str,
    slot: usize,
    texture: Option<&str>,
    sprites: &[String],
) -> MaterialDef {
    let set = lib
        .model_maps
        .get(model)
        .and_then(|slots| slots.get(slot).copied().flatten());
    let maps = set.map(|set| {
        let name = |id: SpriteId| {
            let found = sprites.iter().find(|s| SpriteId::from_path(s) == id);
            found.cloned().unwrap_or_default()
        };
        MapsDef {
            normal: name(set.maps.normal),
            orm: name(set.maps.orm),
            ..MapsDef::default()
        }
    });
    MaterialDef {
        texture: texture.map(str::to_string),
        maps,
        ..MaterialDef::default()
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
    use trino_asset_pipeline as pipeline;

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
        let own = material("sprites/stone");
        let swap = |materials: &BTreeMap<String, MaterialDef>, current, sheet, none| {
            s.swap(materials, &own, current, sheet, none, &free)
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
            Pick::New("stone".into(), Box::new(material("sprites/stone")))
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
            Pick::New("wood".into(), Box::new(material("sprites/wood")))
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
                Box::new(MaterialDef {
                    texture: Some("sprites/wood".into()),
                    ..glossy
                })
            )
        );
        // A file the library could not read is not written over.
        materials.clear();
        assert_eq!(
            s.swap(&materials, &own, None, "sprites/wood", true, &|l| l
                == "materials/wood"),
            Pick::New("wood-2".into(), Box::new(material("sprites/wood")))
        );
    }

    #[test]
    fn a_swap_takes_the_sheets_maps_along() {
        let text = r#"(size: (64, 64), density: 64, maps: [normal, orm],
            strips: [(name: "a", y: 0, h: 32, pad: 4)],
            sheets: [
                (color: "sprites/stone", normal: "sprites/stone_n", orm: "sprites/stone_orm"),
                (color: "sprites/wood", normal: "sprites/wood_n", orm: "sprites/wood_orm"),
            ])"#;
        let layouts = vec![("kit".into(), TrimLayout::parse(text).unwrap())];
        let s = Sheets { layouts: &layouts };
        let free = |_: &str| false;
        let worn = |color: &str, normal: &str, orm: &str| MaterialDef {
            maps: Some(MapsDef {
                normal: normal.into(),
                orm: orm.into(),
                ..MapsDef::default()
            }),
            ..material(color)
        };
        let stone = || worn("sprites/stone", "sprites/stone_n", "sprites/stone_orm");
        let wood = || worn("sprites/wood", "sprites/wood_n", "sprites/wood_orm");

        // A material's maps follow the color, both ways.
        let mut materials = BTreeMap::from([("materials/kit".into(), stone())]);
        let bare = material("sprites/stone");
        assert_eq!(
            s.swap(
                &materials,
                &bare,
                Some("materials/kit"),
                "sprites/wood",
                true,
                &free
            ),
            Pick::New("wood".into(), Box::new(wood()))
        );
        materials.insert("materials/wood".into(), wood());
        assert_eq!(
            s.swap(
                &materials,
                &bare,
                Some("materials/wood"),
                "sprites/stone",
                false,
                &free
            ),
            Pick::Material(Some("materials/kit".into()))
        );

        // The model's own maps (the manifest's) follow too, and come back
        // with no material at all.
        materials.clear();
        assert_eq!(
            s.swap(&materials, &stone(), None, "sprites/wood", true, &free),
            Pick::New("wood".into(), Box::new(wood()))
        );
        materials.insert("materials/wood".into(), wood());
        assert_eq!(
            s.swap(
                &materials,
                &stone(),
                Some("materials/wood"),
                "sprites/stone",
                true,
                &free
            ),
            Pick::Material(None)
        );

        // A map that is not the sheet's stays.
        let own_relief = worn("sprites/stone", "sprites/dents_n", "sprites/stone_orm");
        assert_eq!(
            s.swap(&materials, &own_relief, None, "sprites/wood", true, &free),
            Pick::New(
                "wood-2".into(),
                Box::new(worn("sprites/wood", "sprites/dents_n", "sprites/wood_orm"))
            )
        );
    }

    /// The model's own maps are the manifest's, found by submesh.
    #[test]
    fn a_models_own_surface_has_the_manifests_maps() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(assets.join("shared")).unwrap();
        std::fs::write(
            assets.join("shared/door.prim.ron"),
            "(shape: Box(size: (1.0, 1.0, 1.0)))",
        )
        .unwrap();
        let sprites: Vec<String> = ["sprites/stone", "sprites/stone_n", "sprites/stone_orm"]
            .map(String::from)
            .to_vec();
        let manifest = pipeline::Manifest::parse(
            &assets.join("manifest.toml"),
            r##"version = 1
                [sprites.stone]
                file = "stone.png"
                [sprites.stone_n]
                file = "stone_n.png"
                kind = "normal"
                [sprites.stone_orm]
                file = "stone_orm.png"
                kind = "orm"
                [models.door]
                file = "door.prim.ron"
                maps = { "#default" = { normal = "sprites/stone_n", orm = "sprites/stone_orm" } }
            "##,
        )
        .unwrap();
        let blob = pipeline::bake_model_tmdl(&assets.join("shared/door.prim.ron")).unwrap();
        let door = &manifest.models["door"];
        let maps = pipeline::maps_by_submesh(door, &blob, &|_, _| None).unwrap();
        let lib = Library {
            model_maps: [("models/door".to_string(), maps)].into(),
            ..Library::default()
        };
        let own = own_surface(&lib, "models/door", 0, Some("sprites/stone"), &sprites);
        assert_eq!(own.texture.as_deref(), Some("sprites/stone"));
        let maps = own.maps.expect("the manifest's maps");
        assert_eq!(
            (maps.normal.as_str(), maps.orm.as_str()),
            ("sprites/stone_n", "sprites/stone_orm")
        );
        let bare = own_surface(&lib, "models/other", 0, None, &sprites);
        assert_eq!(bare, MaterialDef::default());
    }
}
