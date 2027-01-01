//! A material's maps and layers in the Inspector (issue #365, ADR 0121):
//! which picture each map is, switched on and off one by one; a whole set
//! taken from one dropped texture by its siblings' names (`wall_n`,
//! `wall_orm`, `wall_h`); the layers over the base.

use eframe::egui::{self, RichText};
use trino_asset_pipeline::texture::TexKind;
use trino_scene::{
    LayerBlendDef, LayerDef, LayersDef, MapsDef, MaterialDef, ParallaxDef, ProjectionDef,
};

use crate::app::Cmd;
use crate::panels::pickers;
use crate::theme::{self, c, icon};
use crate::viewport::AssetPayload;

/// The set the texture `any` belongs to, out of the project's `textures`: the
/// color, if there is one, and each map by the name it has in [`MapsDef`].
/// `any` may be the color or any of the maps.
pub fn set_of(any: &str, textures: &[String]) -> (Option<String>, Vec<(&'static str, String)>) {
    let known = |name: &String| textures.contains(name);
    let stem = MapsDef::SUFFIXES
        .iter()
        .filter_map(|(suffix, ..)| any.strip_suffix(suffix))
        .max_by_key(|stem| stem.len())
        .unwrap_or(any);
    let maps = MapsDef::SUFFIXES
        .iter()
        .map(|(suffix, map, _)| (*map, format!("{stem}{suffix}")))
        .filter(|(_, name)| known(name))
        .collect();
    (Some(stem.to_string()).filter(known), maps)
}

/// Give `def` the set `any` belongs to. False when there is no map in it.
pub fn take_set(def: &mut MaterialDef, any: &str, textures: &[String]) -> bool {
    let (color, found) = set_of(any, textures);
    if found.is_empty() {
        return false;
    }
    let maps = def.maps.get_or_insert_with(MapsDef::default);
    for (map, name) in found {
        if let Some(slot) = maps.slot(map) {
            *slot = name;
        }
    }
    if color.is_some() {
        def.texture = color;
    }
    true
}

/// The sprite dropped on `resp`, which shows that it takes one.
fn sprite_dropped(ui: &egui::Ui, resp: &egui::Response) -> Option<String> {
    pickers::drop_on::<AssetPayload, _>(ui, resp, |p| match p {
        AssetPayload::Sprite(l) => Some(l.clone()),
        _ => None,
    })
}

/// A combo of the project's sprites, `name` for who does not see its row.
/// What it picks, or what is dropped on it: `""` is none.
fn sprite_combo(
    ui: &mut egui::Ui,
    name: &str,
    now: &str,
    textures: &[String],
    none: &str,
) -> Option<String> {
    let mut picked = None;
    let r = egui::ComboBox::from_id_salt(name)
        .selected_text(if now.is_empty() { none } else { now })
        .width(ui.available_width() - 8.0)
        .truncate()
        .show_ui(ui, |ui| {
            if ui.selectable_label(now.is_empty(), none).clicked() && !now.is_empty() {
                picked = Some(String::new());
            }
            for t in textures {
                if ui.selectable_label(now == t, t).clicked() && now != t {
                    picked = Some(t.clone());
                }
            }
        })
        .response;
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
    sprite_dropped(ui, &r).or(picked)
}

const MAP_TIPS: [(&str, &str, &str); 3] = [
    (
        "normal",
        "Normal map",
        "Which way each texel faces: red right, green up (`_n`)",
    ),
    (
        "orm",
        "Occlusion, roughness, metal",
        "Red: how open to the sky. Green: how rough. Blue: how much metal (`_orm`)",
    ),
    (
        "height",
        "Height map",
        "White stands over black (`_h`). Alone it tilts the light by Relief",
    ),
];

/// The maps of a surface (`maps`). PC and Web; the consoles draw the base.
pub fn maps_editor(ui: &mut egui::Ui, def: &mut MaterialDef, textures: &[String]) -> bool {
    let mut changed = false;
    let base = def.texture.clone().unwrap_or_default();
    let (_, found) = set_of(&base, textures);
    theme::prop(ui, "Maps", |ui| {
        let at = |def: &MaterialDef, map: &str| {
            let maps = def.maps.as_ref()?;
            let slots = maps.slots();
            let now = slots.iter().find(|(m, _)| *m == map)?;
            Some(now.1.to_string())
        };
        let new = found.iter().any(|(m, p)| at(def, m).as_ref() != Some(p));
        let r = ui
            .add_enabled(new, egui::Button::new("Take the set").small())
            .on_hover_text(
                "The textures called like this material's, with _n, _orm and _h after it. Or drop \
                 any texture of a set here",
            )
            .on_disabled_hover_text(
                "No texture is called like this material's with _n, _orm or _h after it (or they \
                 are here already). Drop a texture of a set here to take its maps",
            );
        if r.clicked() {
            changed |= take_set(def, &base, textures);
        }
        // (A disabled button is not hovered: the drop is on its row.)
        let area = ui.interact(r.rect, ui.id().with("maps-drop"), egui::Sense::hover());
        if let Some(dropped) = sprite_dropped(ui, &area) {
            changed |= take_set(def, &dropped, textures);
        }
    });
    // What an untick drops is kept until it is ticked again.
    let memory = ui.id().with("maps-last");
    let last = ui.data(|d| d.get_temp::<MapsDef>(memory));
    let mut last = last.unwrap_or_default();
    let mut maps = def.maps.clone().unwrap_or_else(|| MapsDef {
        normal: String::new(),
        orm: String::new(),
        height: String::new(),
        ..last.clone()
    });
    for (map, label, tip) in MAP_TIPS {
        let Some(slot) = maps.slot(map) else { continue };
        let short = match map {
            "normal" => "Normal",
            "orm" => "ORM",
            _ => "Height",
        };
        theme::prop(ui, short, |ui| {
            let was = last.slot(map).cloned().filter(|path| !path.is_empty());
            let again = was.or_else(|| {
                let own = found.iter().find(|(m, _)| *m == map);
                own.map(|(_, path)| path.clone())
            });
            let mut on = !slot.is_empty();
            let can = on || again.is_some();
            let r = ui
                .add_enabled(can, egui::Checkbox::without_text(&mut on))
                .on_hover_text(format!("{tip}. Untick to see the surface without it"));
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, can, on, label)
            });
            if r.changed() {
                let now = again.filter(|_| on).unwrap_or_default();
                let was = std::mem::replace(slot, now);
                if let Some(kept) = last.slot(map).filter(|_| !on) {
                    *kept = was;
                }
                changed = true;
            }
            if let Some(to) = sprite_combo(ui, &format!("{label} texture"), slot, textures, "None")
            {
                *slot = to;
                changed = true;
            }
        });
    }
    let mut share = |ui: &mut egui::Ui, label: &str, v: &mut f32, range: (f32, f32), tip: &str| {
        theme::prop(ui, label, |ui| {
            changed |= ui
                .add(theme::slider(v, range.0..=range.1))
                .on_hover_text(tip)
                .changed();
        });
    };
    if !maps.normal.is_empty() {
        let tip = "How strong the normal map is: 1 as painted, 0 flat";
        let range = MapsDef::SCALE_RANGE;
        share(ui, "Bump", &mut maps.normal_scale, range, tip);
    }
    if !maps.orm.is_empty() {
        let (range, tip) = (
            MapsDef::SHARE_RANGE,
            "The map's shine (1 - roughness) times this: it replaces Gloss",
        );
        share(ui, "Shine", &mut maps.gloss, range, tip);
        let tip = "The map's metal times this: it replaces Metal";
        share(ui, "Metal share", &mut maps.metal, range, tip);
    }
    if !maps.height.is_empty() && maps.normal.is_empty() {
        theme::prop(ui, "Relief (mm)", |ui| {
            changed |= ui
                .add(theme::slider(&mut maps.relief_mm, 0..=255))
                .on_hover_text("How far white stands over black, for the light")
                .changed();
        });
    }
    if changed {
        let kept = MapsDef {
            normal: last.normal,
            orm: last.orm,
            height: last.height,
            ..maps.clone()
        };
        ui.data_mut(|d| d.insert_temp(memory, kept));
        def.maps = Some(maps).filter(|m| !m.is_empty());
    }
    changed
}

/// The parallax over a height (`parallax`, issue #366, ADR 0122): depth,
/// samples, fade, its own shadow and the depth it writes.
pub fn parallax_editor(ui: &mut egui::Ui, def: &mut MaterialDef) -> bool {
    let mut changed = false;
    let height = def.maps.as_ref().is_some_and(|m| !m.height.is_empty()) || def.layers.is_some();
    // What an untick drops is kept until it is ticked again.
    let memory = ui.id().with("parallax-last");
    theme::prop(ui, "Parallax", |ui| {
        let mut on = def.parallax.is_some();
        let can = on || height;
        let tip = "The textures are read where the view ray meets the height, so that what \
                   stands out hides what lies behind it. PC and Web, at the surface quality \
                   Low and up; the consoles draw it flat";
        let r = ui
            .add_enabled(can, egui::Checkbox::new(&mut on, "Depth by the height"))
            .on_hover_text(tip)
            .on_disabled_hover_text("Needs a height map (Maps) or layers");
        if r.changed() {
            if on {
                let last = ui.data(|d| d.get_temp::<ParallaxDef>(memory));
                def.parallax = Some(last.unwrap_or(ParallaxDef::DEFAULT));
            } else if let Some(p) = def.parallax.take() {
                ui.data_mut(|d| d.insert_temp(memory, p));
            }
            changed = true;
        }
    });
    let Some(p) = &mut def.parallax else {
        return changed;
    };
    theme::prop(ui, "Depth (mm)", |ui| {
        let (lo, hi) = ParallaxDef::DEPTH_RANGE;
        changed |= ui
            .add(theme::slider(&mut p.depth_mm, lo..=hi).logarithmic(true))
            .on_hover_text("How far black lies under white, on the real surface")
            .changed();
    });
    theme::prop(ui, "Steps", |ui| {
        let (lo, hi) = ParallaxDef::STEPS_RANGE;
        changed |= ui
            .add(theme::slider(&mut p.steps, lo..=hi))
            .on_hover_text(
                "The most samples a pixel takes: all at a grazing angle, a quarter facing it",
            )
            .changed();
    });
    theme::prop(ui, "Fade (m)", |ui| {
        let tip = "Where the depth starts to shrink and where it is gone, from the eye";
        let (start, end) = &mut p.fade;
        let a = ui.add(theme::drag(start).speed(0.1).suffix(" m"));
        let b = ui.add(theme::drag(end).speed(0.1).suffix(" m"));
        if a.on_hover_text(tip).changed() | b.on_hover_text(tip).changed() {
            *start = start.clamp(0.0, ParallaxDef::FADE_MAX - 0.1);
            *end = end.clamp(*start + 0.1, ParallaxDef::FADE_MAX);
            changed = true;
        }
    });
    theme::prop(ui, "Own shadow", |ui| {
        changed |= ui
            .checkbox(&mut p.shadow, "Shades itself from the sun")
            .on_hover_text("Drawn at the surface quality High (the Ultra preset)")
            .changed();
    });
    theme::prop(ui, "Depth buffer", |ui| {
        changed |= ui
            .checkbox(&mut p.write_depth, "Write the depth shown")
            .on_hover_text(
                "Things standing on it sit in its hollows. Costs the early depth test: for \
                 the ground, not for walls",
            )
            .changed();
    });
    changed
}

/// The layers over the base (`layers`, ADR 0047).
pub fn layers_editor(
    ui: &mut egui::Ui,
    layers: &mut Option<LayersDef>,
    textures: &[String],
) -> bool {
    let mut changed = false;
    let memory = ui.id().with("layers-last");
    theme::prop(ui, "Layers", |ui| {
        let mut on = layers.is_some();
        let tip = "Textures over the base one, each where the control's channel says: dirt, \
                   cracks, sand in the joints. PC and Web; the consoles draw the base";
        let r = ui.checkbox(&mut on, "Textures over the base");
        if r.on_hover_text(tip).changed() {
            if on {
                let last = ui.data(|d| d.get_temp::<LayersDef>(memory));
                *layers = Some(last.unwrap_or_else(|| LayersDef {
                    slots: vec![LayerDef::default()],
                    ..LayersDef::default()
                }));
            } else if let Some(l) = layers.take() {
                ui.data_mut(|d| d.insert_temp(memory, l));
            }
            changed = true;
        }
    });
    let Some(l) = layers else { return changed };
    theme::prop(ui, "Control", |ui| {
        let none = "None (full weight)";
        if let Some(to) = sprite_combo(ui, "Layers' control", &l.mask, textures, none) {
            l.mask = to;
            changed = true;
        }
    });
    if !l.mask.is_empty() {
        theme::prop(ui, "Spans", |ui| {
            let range = LayersDef::REPEATS_RANGE;
            changed |= ui
                .add(
                    theme::drag(&mut l.mask_repeats)
                        .speed(0.1)
                        .range(range.0..=range.1),
                )
                .on_hover_text("How many repeats of the base one control covers")
                .changed();
        });
        theme::prop(ui, "Untile", |ui| {
            changed |= ui
                .checkbox(&mut l.untile, "Break the repetition")
                .on_hover_text("A turned copy of the base where the control's alpha is high")
                .changed();
        });
    }
    theme::prop(ui, "Painted", |ui| {
        changed |= ui
            .checkbox(&mut l.vertex_weights, "Weighed by the vertices")
            .on_hover_text(
                "The mesh's vertex red, green and blue weigh the layers, and tint nothing",
            )
            .changed();
    });
    theme::prop(ui, "Tide", |ui| {
        changed |= ui
            .checkbox(&mut l.waterline, "Wet below the waterline")
            .on_hover_text("Darker and shinier below the height the game sets for the frame")
            .changed();
    });
    theme::prop(ui, "Stand out (mm)", |ui| {
        changed |= ui
            .add(theme::slider(&mut l.relief_mm, 0..=255))
            .on_hover_text("How far the highest texel stands over the lowest, for the light")
            .changed();
    });
    let mut gone = None;
    for (i, s) in l.slots.iter_mut().enumerate() {
        let n = i + 1;
        theme::prop(ui, &format!("Layer {n}"), |ui| {
            let remove = ui
                .small_button(icon::TRASH)
                .on_hover_text(format!("Remove layer {n}"));
            remove.widget_info(|| {
                let says = format!("Remove layer {n}");
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, says)
            });
            if remove.clicked() {
                gone = Some(i);
            }
            let name = format!("Layer {n} texture");
            if let Some(to) = sprite_combo(ui, &name, &s.texture, textures, "None") {
                s.texture = to;
                changed = true;
            }
        });
        theme::prop(ui, "", |ui| {
            for b in LayerBlendDef::ALL {
                let same = std::mem::discriminant(&s.blend) == std::mem::discriminant(&b);
                let r = ui.selectable_label(same, b.label());
                let r = r.on_hover_text(match b {
                    LayerBlendDef::Height { .. } => {
                        "Covers what is under it, first where its alpha stands higher"
                    }
                    LayerBlendDef::Overlay => "Brightens or darkens: dirt, wear, stains",
                    LayerBlendDef::Multiply => "Multiplies what is under it",
                });
                if r.clicked() && !same {
                    s.blend = b;
                    changed = true;
                }
            }
        });
        theme::prop(ui, "", |ui| {
            let tile = match s.projection {
                ProjectionDef::World { tile_m } | ProjectionDef::Triplanar { tile_m } => tile_m,
                ProjectionDef::Uv => 2.0,
            };
            for p in [
                ProjectionDef::Uv,
                ProjectionDef::World { tile_m: tile },
                ProjectionDef::Triplanar { tile_m: tile },
            ] {
                let same = std::mem::discriminant(&s.projection) == std::mem::discriminant(&p);
                let r = ui.selectable_label(same, p.label());
                let r = r.on_hover_text(match p {
                    ProjectionDef::Uv => "On the mesh's UVs",
                    ProjectionDef::World { .. } => "On the ground, whatever the UVs",
                    ProjectionDef::Triplanar { .. } => "From three sides: cliffs and walls",
                });
                if r.clicked() && !same {
                    s.projection = p;
                    s.scale = 1.0;
                    changed = true;
                }
            }
        });
        theme::prop(ui, "", |ui| {
            if let ProjectionDef::World { tile_m } | ProjectionDef::Triplanar { tile_m } =
                &mut s.projection
            {
                let range = ProjectionDef::TILE_RANGE;
                let tile = theme::drag(tile_m).speed(0.01).suffix(" m");
                changed |= ui
                    .add(tile.range(range.0..=range.1))
                    .on_hover_text("Metres one repeat of it covers")
                    .changed();
            } else {
                let range = LayersDef::SCALE_RANGE;
                let scale = theme::drag(&mut s.scale).speed(0.01).prefix("× ");
                changed |= ui
                    .add(scale.range(range.0..=range.1))
                    .on_hover_text("Its repeats per repeat of the base")
                    .changed();
            }
            let turn = theme::drag(&mut s.turn).speed(0.005).prefix("turn ");
            changed |= ui
                .add(turn.range(-1.0..=1.0))
                .on_hover_text("How far it is turned, in full turns")
                .changed();
            if let LayerBlendDef::Height { sharpness } = &mut s.blend {
                changed |= ui
                    .add(
                        theme::drag(sharpness)
                            .speed(0.01)
                            .prefix("edge ")
                            .range(0.0..=1.0),
                    )
                    .on_hover_text("0 blends softly, 1 cuts a crisp edge")
                    .changed();
            }
        });
    }
    if let Some(i) = gone {
        l.slots.remove(i);
        changed = true;
    }
    if l.slots.len() < trino_core::layers::MAX_SLOTS {
        theme::prop(ui, "", |ui| {
            if ui.small_button("Add a layer").clicked() {
                l.slots.push(LayerDef::default());
                changed = true;
            }
        });
    }
    changed
}

/// The maps whose sprite is declared as something else, each with a button
/// that says what it is. `kind_of` is the project's declaration.
pub fn kind_fixes(
    ui: &mut egui::Ui,
    def: &MaterialDef,
    kind_of: &dyn Fn(&str) -> Option<TexKind>,
    cmds: &mut Vec<Cmd>,
) {
    let Some(maps) = &def.maps else { return };
    for ((map, path), (_, name, kind)) in maps.slots().into_iter().zip(MapsDef::SUFFIXES) {
        debug_assert_eq!(map, name);
        let Some(wanted) = TexKind::parse(kind).filter(|_| !path.is_empty()) else {
            continue;
        };
        let Some(has) = kind_of(path).filter(|k| *k != wanted) else {
            continue;
        };
        ui.horizontal_wrapped(|ui| {
            let says = format!("{} {path} is {}", icon::WARNING, has.describe());
            ui.label(RichText::new(says).size(11.5).color(c::WARN));
            let fix = format!("Make it a {} map", wanted.name());
            if ui
                .small_button(fix)
                .on_hover_text("Sets `kind` in the manifest: it is baked again as data")
                .clicked()
            {
                cmds.push(Cmd::SetSpriteKind(path.to_string(), wanted));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_set_is_found_from_any_of_its_pictures() {
        let all = names(&[
            "sprites/wall",
            "sprites/wall_n",
            "sprites/wall_orm",
            "sprites/wall_h",
            "sprites/wall_red",
            "sprites/bark_n",
        ]);
        let whole = (
            Some("sprites/wall".to_string()),
            vec![
                ("normal", "sprites/wall_n".to_string()),
                ("orm", "sprites/wall_orm".to_string()),
                ("height", "sprites/wall_h".to_string()),
            ],
        );
        for any in &all[..4] {
            assert_eq!(set_of(any, &all), whole, "{any}");
        }
        assert_eq!(set_of("sprites/wall_red", &all).1, []);
        // Maps without their color: the material keeps the one it has.
        let mut def = MaterialDef {
            texture: Some("sprites/wall_red".into()),
            ..MaterialDef::default()
        };
        assert!(!take_set(&mut def, "sprites/wall_red", &all));
        assert_eq!(def.maps, None);
        assert!(take_set(&mut def, "sprites/bark_n", &all));
        assert_eq!(def.texture.as_deref(), Some("sprites/wall_red"));
        // A second set takes the places it has, and leaves the others.
        assert!(take_set(&mut def, "sprites/wall_orm", &all));
        let maps = def.maps.unwrap();
        assert_eq!(maps.normal, "sprites/wall_n");
        assert_eq!(maps.height, "sprites/wall_h");
        assert_eq!(def.texture.as_deref(), Some("sprites/wall"));
    }
}
