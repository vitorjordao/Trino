//! Inspector: edits whatever is selected — an entity (components), an asset
//! (model / fake object / material / prefab / sprite) — or, with nothing
//! selected, the scene's environment (camera, light, fog).
//!
//! Entity edits mutate the document directly (undo coalesces them);
//! material and fake-object edits write their files immediately, so the
//! change is live everywhere (other scenes, the running game's next bake,
//! an AI agent reading the file).

use eframe::egui::{self, RichText, Vec2};
use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_scene::{
    AnimComponent, Entity, MaterialDef, ModelComponent, Override, PrefabInstance, ShadingDef,
    SpriteComponent, Target, VisComponent,
};

use crate::app::{App, AssetSel, Cmd, card};
use crate::dialogs::Dialog;
use crate::panels::{overrides, props};
use crate::parts::Whose;
use crate::theme::{self, c, icon};
use crate::viewport::AssetPayload;

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    // Leave room for the scroll bar so card borders are never clipped.
    ui.set_max_width(ui.available_width() - 10.0);
    if let Some(a) = app.asset_sel.clone() {
        match a {
            AssetSel::Model(l) => model_asset(app, ui, &l),
            AssetSel::Material(l) => material_asset(app, ui, &l),
            AssetSel::Prefab(l) => prefab_asset(app, ui, &l),
            AssetSel::Sprite(l) => sprite_asset(app, ui, &l),
            AssetSel::Particles(n) => crate::panels::particles::asset(app, ui, &n),
            AssetSel::Audio(l) => audio_asset(app, ui, &l),
        }
        return;
    }
    match app.doc.selected.clone() {
        Some(path) if app.doc.is_variant() && path == [0] => variant(app, ui),
        Some(path) if app.doc.scene.get(&path).is_some() => entity(app, ui, &path),
        _ => scene_settings(app, ui),
    }
}

// ---------------------------------------------------------------- entity --

/// Where it is kept which entity the Inspector shows: document, path, name.
const SHOWN: &str = "inspector-shows";

fn entity(app: &mut App, ui: &mut egui::Ui, path: &[usize]) {
    let name = app.doc.scene.get(path).map(|e| &e.name);
    let shown = egui::Id::new((&app.doc.path, path, name));
    ui.data_mut(|d| d.insert_temp(egui::Id::new(SHOWN), shown));
    let model_names: Vec<(String, bool)> = app
        .project
        .models
        .values()
        .map(|m| (m.logical.clone(), m.is_proxy()))
        .collect();
    let model_infos: Vec<crate::panels::platforms::ModelInfo> = app
        .project
        .models
        .values()
        .map(|m| crate::panels::platforms::ModelInfo {
            logical: m.logical.clone(),
            verts: m.verts,
            tris: m.tris,
        })
        .collect();
    let sprite_names: Vec<String> = app.project.sprites.keys().cloned().collect();
    let sound_names: Vec<String> = app.project.sounds.clone();
    let material_names: Vec<String> = app.lib.materials.keys().cloned().collect();
    let prefab_names: Vec<String> = app.lib.prefabs.keys().cloned().collect();
    let is_prefab_doc = app.doc.is_prefab();
    let focus = app.inspect_focus.clone();
    // The entity's render path on each platform (the budget's estimate
    // from the scene camera; issue #51's "Render path" row).
    let render_paths = app.budgets.as_ref().zip(app.doc.scene.draw_name(path)).map(
        |((_, [n64, n3ds, pc, web, ..]), name)| {
            [
                ("PC", trino_scene::Target::Pc, pc.path_of(&name)),
                ("N64", trino_scene::Target::N64, n64.path_of(&name)),
                ("3DS", trino_scene::Target::N3ds, n3ds.path_of(&name)),
                ("Web", trino_scene::Target::Web, web.path_of(&name)),
            ]
        },
    );
    let group_names = app.groups.names.clone();
    let census = app.census();
    let cell_names = &census.cells;
    let impostor_names: Vec<String> = app.lib.impostors.keys().cloned().collect();
    // Collision (issue #66): the models with a `collision` mesh and the
    // project's layers.
    let collision_models: Vec<String> = app.project.collision_models();
    let layer_names: Vec<String> = app.lib.physics.layers.clone();
    // The path the entity's collider takes under its world matrix.
    let collider_path = app
        .doc
        .scene
        .draw_name(path)
        .and_then(|n| {
            let mut own = app.resolved.items[app.resolved.under(path)].iter();
            own.find(|i| i.name == n)
        })
        .and_then(|i| i.collider.map(|c| (c.path(&i.matrix), i.matrix)));
    // Animation graphs (issue #65): name, model, states and parameters.
    let graphs: Vec<(String, trino_scene::anim::AnimGraphDef)> =
        trino_scene::anim::graph_files(&app.project.root)
            .into_iter()
            .filter_map(|(n, p)| Some((n, trino_scene::anim::AnimGraphDef::load(&p).ok()?)))
            .collect();
    // Semantic colors (issue #96): the palettes the Accessibility tab
    // edits, and the mode its simulation shows.
    let semantic: Vec<(String, trino_core::Color)> = app
        .access
        .palettes
        .colors
        .iter()
        .map(|(n, c)| (n.clone(), c.get(trino_core::access::CvdMode::Off)))
        .collect();
    let sim = app.access.view().1;
    let sim_colors: std::collections::BTreeMap<String, trino_core::Color> = app
        .access
        .palettes
        .colors
        .iter()
        .map(|(n, c)| (n.clone(), c.get(sim.cvd)))
        .collect();
    // Props (issue #175): the project's schema, and what its references and
    // asset paths offer.
    let schema = app.lib.props_schema.clone();
    let prop_choices = props::Choices {
        scene: &app.resolved,
        names: &app.names,
        prefab_root: {
            let root = app.doc.scene.entities.first();
            let root = root.filter(|_| app.doc.refs() == trino_scene::clip::Refs::Prefab);
            root.map(|e| e.name.clone())
        },
        assets: model_names
            .iter()
            .map(|(n, _)| n.clone())
            .chain(sprite_names.iter().cloned())
            .chain(sound_names.iter().cloned())
            .collect(),
    };
    let collider_choices = ColliderChoices {
        models: &collision_models,
        layers: &layer_names,
        path: collider_path,
    };
    let effect_names: Vec<String> = app
        .particles
        .keys()
        .map(|n| format!("particles/{n}"))
        .collect();
    let through = app.scene_view.through() == Some(path);
    let part = app.parts.shown.clone().filter(|_| app.doc.scene.is_open());
    let refused = app.part_refused().map(String::from);
    let App {
        doc,
        project,
        lib,
        cmds,
        material_thumbs,
        lod_preview,
        ..
    } = app;
    let glyph = doc
        .scene
        .get(path)
        .map(crate::panels::hierarchy::entity_glyph);
    // (Without its children: a level is often one entity that holds the rest.)
    let Some((mut own, (glyph, color))) = doc.scene.own(path).zip(glyph) else {
        return;
    };
    let e = &mut *own;

    // A part of an instance: of which, and what the instance changes in it.
    let fixed = part.as_ref().is_some_and(|p| p.whose != Whose::Added);
    if let Some(part) = &part {
        part_card(ui, lib, part, refused.as_deref(), cmds);
        if fixed {
            let why = format!(
                "A part of {}: this is the prefab's, for every instance.",
                part.says.path
            );
            theme::lock(ui, NOT_OF_A_PART, why);
        }
    }

    // Header: icon, name, visibility.
    card().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(glyph).size(22.0).color(color));
            let width = ui.available_width() - 34.0;
            ui.add_enabled(
                !fixed,
                egui::TextEdit::singleline(&mut e.name)
                    .font(egui::TextStyle::Heading)
                    .desired_width(width),
            );
            let eye = if e.visible {
                icon::EYE
            } else {
                icon::EYE_SLASH
            };
            if theme::icon_button(ui, eye, "Visible").clicked() {
                e.visible = !e.visible;
            }
        });
        ui.add_space(4.0);
        // Tags as chips.
        ui.horizontal_wrapped(|ui| {
            if fixed {
                ui.disable();
            }
            ui.label(RichText::new(icon::TAG).color(c::TEXT_FAINT));
            let mut remove = None;
            for (i, t) in e.tags.iter().enumerate() {
                // One the project's list has not is a mistake.
                let wrong = lib
                    .tags
                    .as_ref()
                    .and_then(|l| l.check(&e.tags[i..=i]).pop());
                let (fg, bg) = match wrong {
                    Some(_) => (c::BG0, c::WARN),
                    None => (c::ACCENT_TEXT, c::ACCENT_SOFT),
                };
                let r = theme::pill(ui, &format!("{t}  {}", icon::X), fg, bg);
                let hover = match &wrong {
                    Some(w) => format!("{w}\nClick to remove it"),
                    None => "Remove tag".into(),
                };
                if r.interact(egui::Sense::click())
                    .on_hover_text(hover)
                    .clicked()
                {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                e.tags.remove(i);
            }
            // With a list, one of its names; without, any text.
            if let Some(list) = &lib.tags {
                let more = list.tags.iter().filter(|t| !e.tags.contains(&t.name));
                let more: Vec<_> = more.cloned().collect();
                ui.add_enabled_ui(!more.is_empty(), |ui| {
                    ui.menu_button("+ tag", |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                for t in more {
                                    let r = ui.button(&t.name);
                                    let r = match t.help.is_empty() {
                                        true => r,
                                        false => r.on_hover_text(&t.help),
                                    };
                                    if r.clicked() {
                                        e.tags.push(t.name);
                                        ui.close();
                                    }
                                }
                            });
                    });
                });
                return;
            }
            let id = ui.id().with("new-tag");
            let mut buf = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
            let r = ui.add(
                egui::TextEdit::singleline(&mut buf)
                    .hint_text("+ tag")
                    .desired_width(70.0),
            );
            if r.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !buf.trim().is_empty()
            {
                e.tags.push(buf.trim().to_string());
                buf.clear();
            }
            ui.data_mut(|d| d.insert_temp(id, buf));
        });
    });
    ui.add_space(8.0);

    // Transform.
    theme::component(
        ui,
        "c-transform",
        icon::ARROWS_OUT_CARDINAL,
        c::TEXT,
        "Transform",
        |ui| {
            let t = &mut e.transform;
            theme::vec3_row(ui, "Position", &mut t.pos, 0.05, "");
            rotation_row(ui, "Rotation", t, "");
            theme::vec3_row(ui, "Scale", &mut t.scale, 0.01, "");
            ui.horizontal(|ui| {
                ui.add_space(64.0);
                if ui
                    .small_button(format!("{} Reset", icon::ARROW_COUNTER_CLOCKWISE))
                    .clicked()
                {
                    // (An entity with an exact rotation keeps having one.)
                    *t = trino_scene::Transform {
                        quat: t.quat.map(|_| [0.0, 0.0, 0.0, 1.0]),
                        ..Default::default()
                    };
                }
                if ui
                    .small_button("Uniform scale")
                    .on_hover_text("Set Y and Z to X")
                    .clicked()
                {
                    t.scale = [t.scale[0]; 3];
                }
            });
        },
    );

    // Model.
    let mut remove_model = false;
    if let Some(m) = &mut e.model {
        let asset = project.models.get(&m.path);
        let clips: Vec<String> = asset.map(|a| a.clips.clone()).unwrap_or_default();
        let stats = asset.map(|a| (a.tris, a.joints, a.is_proxy()));
        theme::component(ui, "c-model", icon::CUBE, c::MODEL, "Model", |ui| {
            theme::prop(ui, "Mesh", |ui| {
                let w = ui.available_width() - 38.0;
                theme::fixed_width(ui, w, |ui| {
                    egui::ComboBox::from_id_salt("model-path")
                        .selected_text(&m.path)
                        .width(w)
                        .truncate()
                        .height(320.0)
                        .show_ui(ui, |ui| {
                            for (name, proxy) in &model_names {
                                let g = if *proxy { icon::GHOST } else { icon::CUBE };
                                if ui
                                    .selectable_label(m.path == *name, format!("{g}  {name}"))
                                    .clicked()
                                {
                                    // Picking the mesh already in use keeps its clip.
                                    if m.path != *name {
                                        m.path = name.clone();
                                        m.anim = None;
                                    }
                                }
                            }
                        })
                        .response
                        .widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::ComboBox,
                                true,
                                "Model mesh",
                            )
                        });
                });
                if theme::icon_button(ui, icon::ARROW_SQUARE_OUT, "Show asset").clicked() {
                    cmds.push(Cmd::SelectAsset(AssetSel::Model(m.path.clone())));
                }
            });
            if let Some((tris, joints, proxy)) = stats {
                ui.horizontal(|ui| {
                    ui.add_space(64.0);
                    ui.label(
                        RichText::new(format!("{} {tris} tris", icon::TRIANGLE))
                            .size(11.5)
                            .color(c::TEXT_FAINT),
                    );
                    if joints > 0 {
                        ui.label(
                            RichText::new(format!("{} {joints} joints", icon::BONE))
                                .size(11.5)
                                .color(c::TEXT_FAINT),
                        );
                    }
                    if proxy {
                        theme::pill(ui, &format!("{} fake", icon::GHOST), c::TEXT_WEAK, c::BG3);
                    }
                });
            } else {
                ui.label(
                    RichText::new(format!(
                        "{} not baked (missing from the manifest?)",
                        icon::WARNING
                    ))
                    .color(c::WARN),
                );
            }
            if let Some(paths) = &render_paths {
                render_path_row(ui, paths);
            }
            // Color slots (issue #96): a semantic color or a literal one
            // per slot the mesh uses.
            let used = asset
                .and_then(|a| trino_core::render3d::Mesh::from_tmdl(&a.tmdl).ok())
                .map_or(0, |mesh| mesh.slots_used());
            slot_colors(ui, m, used, &semantic, &sim_colors, sim.cvd);

            // Material picker + inline editor.
            theme::prop(ui, "Material", |ui| {
                let w = ui.available_width() - 38.0;
                theme::fixed_width(ui, w, |ui| {
                    let now = m.material.as_deref().unwrap_or_default();
                    let picked =
                        material_picker(ui, "Material", now, "Default", &material_names, |n| {
                            material_thumbs.get(n).map(|(_, t)| t.id())
                        });
                    if let Some(name) = picked {
                        m.material = Some(name).filter(|n| !n.is_empty());
                    }
                });
                if theme::icon_button(ui, icon::PLUS, "New material for this entity").clicked() {
                    cmds.push(Cmd::Open(Dialog::new_material_for(path.to_vec())));
                }
            });
            let submeshes = asset.map_or(&[][..], |a| &a.submeshes);
            material_slots(ui, m, submeshes, &material_names, |n| {
                material_thumbs.get(n).map(|(_, t)| t.id())
            });
            // A name the library doesn't have (a typo in a hand-written file,
            // a deleted material): the entity draws with its default.
            if let Some(name) = &m.material
                && !lib.materials.contains_key(name)
            {
                ui.horizontal(|ui| {
                    ui.add_space(64.0);
                    ui.label(
                        RichText::new(format!("{} not found: {name}", icon::WARNING))
                            .size(12.0)
                            .color(c::WARN),
                    );
                });
            }
            if let Some(name) = m.material.clone()
                && let Some(mut def) = lib.materials.get(&name).cloned()
            {
                ui.indent("mat-inline", |ui| {
                    egui::CollapsingHeader::new(
                        RichText::new(format!("{}  Edit {name}", icon::PALETTE)).color(c::MATERIAL),
                    )
                    // One header (and so one id for the editor's memory) per material.
                    .id_salt(("mat-inline-h", name.as_str()))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Shared — edits apply to every user of this material.")
                                .size(11.5)
                                .color(c::TEXT_FAINT),
                        );
                        if material_editor(ui, &mut def, &sprite_names) {
                            lib.materials.insert(name.clone(), def.clone());
                            cmds.push(Cmd::SaveMaterial(name.clone()));
                        }
                        if def.water.is_some()
                            && ui
                                .button(format!("{}  Drop a ripple", icon::DROP))
                                .on_hover_text(
                                    "Start a ripple in the middle of this surface: the \
                                     views ring it out like a game's splash would.",
                                )
                                .clicked()
                        {
                            cmds.push(Cmd::DropRipple(path.to_vec()));
                        }
                    });
                });
            }

            // Per-entity tint.
            theme::prop(ui, "Tint", |ui| {
                let mut on = m.tint.is_some();
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text("Multiply over the material's tint")
                    .changed()
                {
                    m.tint = on.then_some([255, 255, 255, 255]);
                }
                if let Some(t) = &mut m.tint {
                    theme::color_rgba(ui, t);
                }
            });

            // Animation.
            if !clips.is_empty() {
                theme::prop(ui, "Animation", |ui| {
                    let current = m
                        .anim
                        .as_ref()
                        .map(|a| a.clip.clone())
                        .unwrap_or_else(|| "None (bind pose)".into());
                    egui::ComboBox::from_id_salt("clip")
                        .selected_text(format!("{}  {current}", icon::FILM_STRIP))
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(m.anim.is_none(), "None (bind pose)")
                                .clicked()
                            {
                                m.anim = None;
                            }
                            for clip in &clips {
                                let sel = m.anim.as_ref().is_some_and(|a| &a.clip == clip);
                                if ui.selectable_label(sel, clip).clicked() {
                                    m.anim = Some(AnimComponent {
                                        clip: clip.clone(),
                                        speed: 1.0,
                                    });
                                }
                            }
                        });
                });
                if let Some(a) = &mut m.anim {
                    theme::prop(ui, "Speed", |ui| {
                        ui.add(theme::slider(&mut a.speed, 0.0..=4.0).suffix("×"));
                    });
                }
            }
            // Distance LOD: lighter meshes, an impostor, or nothing, far away.
            let open = !m.lod.is_empty() || focus.as_deref() == Some("lod");
            let lod_top = ui.cursor().min;
            egui::CollapsingHeader::new(
                RichText::new(format!("{}  LOD ({})", icon::STACK, m.lod.len()))
                    .color(c::TEXT_WEAK),
            )
            .id_salt("model-lod")
            .default_open(open)
            .show(ui, |ui| {
                let base = model_infos.iter().find(|i| i.logical == m.path);
                let mut preview = lod_preview
                    .as_ref()
                    .filter(|(p, _)| p.as_slice() == path)
                    .map(|(_, d)| *d);
                crate::panels::lod::ui(
                    ui,
                    &mut m.lod,
                    &crate::panels::lod::Choices {
                        models: &model_infos,
                        impostors: &impostor_names,
                        base,
                    },
                    &mut preview,
                );
                *lod_preview = preview.map(|d| (path.to_vec(), d));
            });
            if focus.as_deref() == Some("lod") {
                ui.scroll_to_rect(
                    egui::Rect::from_min_size(lod_top, Vec2::new(1.0, 1.0)),
                    Some(egui::Align::TOP),
                );
            }
            ui.horizontal(|ui| {
                ui.add_space(64.0);
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_model = true;
                }
            });
        });
    }
    if remove_model {
        e.model = None;
    }

    // Sprite.
    let mut remove_sprite = false;
    if let Some(s) = &mut e.sprite {
        theme::component(
            ui,
            "c-sprite",
            icon::IMAGE,
            c::SPRITE,
            "Sprite (2D, screen space)",
            |ui| {
                theme::prop(ui, "Texture", |ui| {
                    egui::ComboBox::from_id_salt("sprite-path")
                        .selected_text(&s.path)
                        .show_ui(ui, |ui| {
                            for name in &sprite_names {
                                if ui.selectable_label(s.path == *name, name).clicked() {
                                    s.path = name.clone();
                                }
                            }
                        });
                });
                theme::prop(ui, "Tint", |ui| theme::color_rgba(ui, &mut s.tint));
                theme::prop(ui, "Flip", |ui| {
                    ui.checkbox(&mut s.flip_x, "X");
                    ui.checkbox(&mut s.flip_y, "Y");
                });
                ui.label(RichText::new("Position X/Y are game pixels (Y down); rotation uses Z. Visible in the Game view.").size(11.5).color(c::TEXT_FAINT));
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_sprite = true;
                }
            },
        );
    }
    if remove_sprite {
        e.sprite = None;
    }

    // Prefab instance.
    let mut remove_prefab = false;
    if let Some(inst) = &mut e.prefab {
        let expanded = lib
            .expand(&PrefabInstance {
                overrides: vec![],
                ..inst.clone()
            })
            .ok()
            .map(|(r, _)| r);
        theme::component(
            ui,
            "c-prefab",
            icon::PACKAGE,
            c::PREFAB,
            "Prefab instance",
            |ui| {
                theme::prop(ui, "Source", |ui| {
                    egui::ComboBox::from_id_salt("prefab-path")
                        .selected_text(&inst.path)
                        .show_ui(ui, |ui| {
                            for name in &prefab_names {
                                // The instance's own source: no change, keep its overrides.
                                if ui.selectable_label(inst.path == *name, name).clicked()
                                    && inst.path != *name
                                {
                                    inst.path = name.clone();
                                    inst.overrides.clear();
                                }
                            }
                        });
                });
                // (Wrapped: the two don't fit a row in the smallest window.)
                ui.horizontal_wrapped(|ui| {
                    if !is_prefab_doc
                        && ui
                            .button(format!("{} Edit prefab", icon::PENCIL_SIMPLE))
                            .clicked()
                    {
                        cmds.push(Cmd::EditPrefab(inst.path.clone()));
                    }
                    if ui
                        .button(format!("{} Unpack", icon::LINK_BREAK))
                        .on_hover_text("Make real: copy the prefab into the scene and unlink")
                        .clicked()
                    {
                        cmds.push(Cmd::Unpack(path.to_vec()));
                    }
                });
                if let Some(root) = &expanded {
                    ui.add_space(4.0);
                    theme::section_title(
                        ui,
                        icon::SLIDERS_HORIZONTAL,
                        "Overrides (this instance only)",
                    );
                    props::stale(ui, root, inst);
                    let parts = props::Parts {
                        schema: schema.as_ref(),
                        choices: &prop_choices,
                        collider: ColliderChoices {
                            path: None,
                            ..collider_choices
                        },
                    };
                    let list = (&**lib, root);
                    // (One the instance adds is no entity of the scene, whose
                    // changes could be written to a file.)
                    if part.is_none() && overrides::ui(ui, (inst, path), list, None, cmds) {
                        ui.add_space(4.0);
                    }
                    override_editor(ui, root, "", inst, &material_names, &parts);
                    // In-place prefab editing: the source, from the scene.
                    egui::CollapsingHeader::new(
                        RichText::new(format!(
                            "{}  Edit parts (all instances)",
                            icon::PENCIL_SIMPLE
                        ))
                        .color(c::PREFAB),
                    )
                    .id_salt("prefab-in-place")
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Changes write prefabs/… on the spot — every instance in \
                                 every scene follows.",
                            )
                            .size(11.5)
                            .color(c::TEXT_FAINT),
                        );
                        // (A copy: the library is noted as changed when it is.
                        // A variant's tree is worked out: its parts are its
                        // base's.)
                        let own = lib.prefabs.get(&inst.path);
                        let own = own.filter(|p| p.base.is_none());
                        if let Some(mut prefab) = own.cloned()
                            && part_source_editor(ui, &mut prefab.root, "", &material_names)
                        {
                            lib.insert_prefab(inst.path.clone(), prefab);
                            cmds.push(Cmd::SavePrefab(inst.path.clone()));
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(format!("{} prefab not found", icon::WARNING)).color(c::WARN),
                    );
                }
                if ui
                    .small_button(
                        RichText::new(format!("{} Remove link", icon::TRASH)).color(c::ERROR),
                    )
                    .clicked()
                {
                    remove_prefab = true;
                }
            },
        );
    }
    if remove_prefab {
        e.prefab = None;
    }

    // Collider.
    let mut remove_collider = false;
    let scale = e.transform.scale;
    if let Some(col) = &mut e.collider {
        let color = if col.trigger { c::TRIGGER } else { c::COLLIDER };
        let has_model = e.model.is_some();
        theme::component(
            ui,
            "c-collider",
            icon::BOUNDING_BOX,
            color,
            "Collider",
            |ui| {
                collider_fields(ui, col, has_model, scale, &collider_choices);
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_collider = true;
                }
            },
        );
    }
    if remove_collider {
        e.collider = None;
    }

    // Character (issue #66): the controller's body for this spawn.
    let mut remove_character = false;
    if let Some(ch) = &mut e.character {
        theme::component(
            ui,
            "c-character",
            icon::PERSON_SIMPLE_WALK,
            c::CHARACTER,
            "Character",
            |ui| {
                theme::prop(ui, "Height", |ui| {
                    ui.add(theme::drag(&mut ch.height).speed(0.02).range(0.1..=10.0));
                });
                theme::prop(ui, "Radius", |ui| {
                    ui.add(theme::drag(&mut ch.radius).speed(0.01).range(0.05..=5.0));
                });
                theme::prop(ui, "Max slope", |ui| {
                    ui.add(
                        theme::drag(&mut ch.max_slope_deg)
                            .speed(0.5)
                            .range(0.0..=89.0)
                            .suffix("°"),
                    );
                });
                theme::prop(ui, "Step height", |ui| {
                    ui.add(
                        theme::drag(&mut ch.step_height)
                            .speed(0.01)
                            .range(0.0..=2.0),
                    );
                });
                ui.label(
                    RichText::new(
                        "Collides as a box on every target. Play here walks it with \
                         the engine controller.",
                    )
                    .color(c::TEXT_WEAK)
                    .small(),
                );
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_character = true;
                }
            },
        );
    }
    if remove_character {
        e.character = None;
    }

    // Shadow (ADR 0025).
    let mut remove_shadow = false;
    if let Some(sh) = &mut e.shadow {
        let has_model = e.model.is_some();
        let has_box = has_model || e.collider.is_some();
        theme::component(
            ui,
            "c-shadow",
            icon::SUN_HORIZON,
            c::TEXT_WEAK,
            "Shadow",
            |ui| remove_shadow = shadow_component(ui, sh, has_model, has_box),
        );
    }
    if remove_shadow {
        e.shadow = None;
    }

    // Animation graph (issue #65).
    let mut remove_graph = false;
    let entity_model = e.model.as_ref().map(|m| m.path.clone());
    if let Some(gc) = &mut e.anim_graph {
        theme::component(
            ui,
            "c-anim-graph",
            icon::TREE_STRUCTURE,
            c::MODEL,
            "Animation graph",
            |ui| remove_graph = anim_graph_component(ui, gc, &graphs, entity_model.as_deref()),
        );
    }
    if remove_graph {
        e.anim_graph = None;
    }

    // Outline (issue #96).
    let mut remove_outline = false;
    if let Some(o) = &mut e.outline {
        theme::component(
            ui,
            "c-outline",
            icon::CIRCLE_DASHED,
            c::WARN,
            "Outline (high contrast)",
            |ui| remove_outline = outline_component(ui, o, sim.high_contrast),
        );
    }
    if remove_outline {
        e.outline = None;
    }

    // Glow (issue #64).
    let mut remove_glow = false;
    if let Some(g) = &mut e.glow {
        theme::component(ui, "c-glow", icon::SUN, c::TEXT_WEAK, "Glow", |ui| {
            remove_glow = glow_component(ui, g)
        });
    }
    if remove_glow {
        e.glow = None;
    }

    // Light (issue #176).
    let mut remove_light = false;
    if let Some(l) = &mut e.light {
        theme::component(ui, "c-light", icon::LIGHTBULB, c::LIGHT, "Light", |ui| {
            remove_light = light_component(ui, l)
        });
    }
    if remove_light {
        e.light = None;
    }

    // Particle effect and camera (issue #339).
    let mut remove_effect = false;
    if let Some(p) = &mut e.particles {
        let title = "Particle effect";
        theme::component(ui, "c-particles", icon::SPARKLE, c::TRIGGER, title, |ui| {
            remove_effect = effect_component(ui, p, &effect_names, cmds)
        });
    }
    if remove_effect {
        e.particles = None;
    }
    let mut remove_camera = false;
    if let Some(view) = &mut e.camera {
        theme::component(
            ui,
            "c-camera",
            icon::VIDEO_CAMERA,
            c::CAMERA,
            "Camera",
            |ui| remove_camera = camera_component(ui, view, path, through, cmds),
        );
    }
    if remove_camera {
        e.camera = None;
    }

    // Props (issue #175): a project without a schema sees them, and edits
    // their values in the file.
    props::blocks(ui, e, schema.as_ref(), &prop_choices);

    // Sound source.
    let mut remove_sound = false;
    if let Some(snd) = &mut e.sound {
        theme::component(
            ui,
            "c-sound",
            icon::SPEAKER_HIGH,
            c::SPRITE,
            "Sound source (positional loop)",
            |ui| {
                theme::prop(ui, "Sound", |ui| {
                    egui::ComboBox::from_id_salt("sound-path")
                        .selected_text(&snd.path)
                        .show_ui(ui, |ui| {
                            for name in &sound_names {
                                if ui.selectable_label(snd.path == *name, name).clicked() {
                                    snd.path = name.clone();
                                }
                            }
                        });
                });
                theme::prop(ui, "Radius", |ui| {
                    ui.add(
                        theme::drag(&mut snd.radius)
                            .speed(0.1)
                            .range(0.1..=500.0)
                            .suffix(" m"),
                    );
                });
                theme::prop(ui, "Volume", |ui| {
                    ui.add(theme::slider(&mut snd.volume, 0.0..=1.0));
                });
                ui.label(
                    RichText::new(
                        "Loops near the listener, panned by side (Ambience). On N64 the sound \
                         needs `loop = true` in the manifest.",
                    )
                    .size(11.5)
                    .color(c::TEXT_FAINT),
                );
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_sound = true;
                }
            },
        );
    }
    if remove_sound {
        e.sound = None;
    }

    // Interior visibility (cell / portal).
    let mut remove_vis = false;
    if let Some(vis) = &mut e.vis {
        let is_cell = matches!(vis, VisComponent::Cell { .. });
        theme::component(
            ui,
            "c-vis",
            if is_cell {
                icon::CUBE_TRANSPARENT
            } else {
                icon::DOOR_OPEN
            },
            if is_cell { c::CELL } else { c::PORTAL },
            if is_cell {
                "Cell (room)"
            } else {
                "Portal (doorway)"
            },
            |ui| {
                match vis {
                    VisComponent::Cell { size, groups } => {
                        theme::vec3_row(ui, "Size", size, 0.1, "");
                        theme::prop(ui, "Groups", |ui| {
                            // `boot` is always loaded: never a cell's.
                            let names: Vec<String> = group_names
                                .iter()
                                .filter(|g| *g != trino_asset_pipeline::groups::BOOT)
                                .cloned()
                                .collect();
                            if names.is_empty() && groups.is_empty() {
                                ui.label(
                                    RichText::new("no groups yet (Assets › Groups)")
                                        .size(11.5)
                                        .color(c::TEXT_FAINT),
                                );
                            } else if let Some(next) =
                                crate::groups::toggles(ui, "cell-groups", &names, groups, &[])
                            {
                                *groups = next;
                            }
                        });
                        ui.label(
                            RichText::new(
                                "Children belong to this room and draw only while a chain of \
                                 portals makes it visible from the camera's room. Its groups \
                                 stream in while it (or a room a doorway away) is in view.",
                            )
                            .size(11.5)
                            .color(c::TEXT_FAINT),
                        );
                    }
                    VisComponent::Portal { size, a, b } => {
                        theme::vec3_row(ui, "Size", size, 0.05, "");
                        for (label, value) in [("Cell A", a), ("Cell B", b)] {
                            theme::prop(ui, label, |ui| {
                                egui::ComboBox::from_id_salt(("portal-cell", label))
                                    .selected_text(value.as_str())
                                    .show_ui(ui, |ui| {
                                        for name in cell_names {
                                            if ui.selectable_label(value == name, name).clicked() {
                                                *value = name.clone();
                                            }
                                        }
                                    });
                            });
                        }
                    }
                }
                if ui
                    .small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
                    .clicked()
                {
                    remove_vis = true;
                }
            },
        );
    }
    if remove_vis {
        e.vis = None;
    }

    // Per-platform variants (PC / N64 / 3DS / Web columns, and the
    // consoles' tiers).
    let variants = Target::EVERY
        .iter()
        .filter(|t| e.platforms.own(**t).is_some())
        .count();
    let title = if variants == 0 {
        "Platforms".to_string()
    } else {
        format!(
            "Platforms ({variants} variant{})",
            if variants == 1 { "" } else { "s" }
        )
    };
    let focus_platforms = focus.as_deref() == Some("platforms");
    let top = ui.cursor().min;
    theme::component_open(
        ui,
        "c-platforms",
        icon::DEVICES,
        c::ACCENT_TEXT,
        &title,
        variants > 0 || focus_platforms,
        |ui| {
            crate::panels::platforms::ui(
                ui,
                e,
                &crate::panels::platforms::Choices {
                    models: &model_infos,
                    materials: &material_names,
                },
            );
        },
    );
    if focus_platforms {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(top, Vec2::new(1.0, ui.clip_rect().height() - 8.0)),
            Some(egui::Align::TOP),
        );
    }

    // Add component.
    ui.add_space(4.0);
    ui.vertical_centered(|ui| {
        ui.menu_button(
            RichText::new(format!("{}  Add component", icon::PLUS)).family(theme::bold()),
            |ui| {
                if e.model.is_none() && ui.button(format!("{}  Model", icon::CUBE)).clicked() {
                    let first = model_names
                        .first()
                        .map(|(n, _)| n.clone())
                        .unwrap_or_else(|| "models/cube".into());
                    e.model = Some(ModelComponent::new(first));
                }
                if !fixed
                    && e.sprite.is_none()
                    && ui.button(format!("{}  Sprite", icon::IMAGE)).clicked()
                {
                    let first = sprite_names
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "sprites/player".into());
                    e.sprite = Some(SpriteComponent::new(first));
                }
                if !fixed
                    && e.prefab.is_none()
                    && !prefab_names.is_empty()
                    && ui
                        .button(format!("{}  Prefab instance", icon::PACKAGE))
                        .clicked()
                {
                    e.prefab = Some(PrefabInstance::new(prefab_names[0].clone()));
                }
                if e.collider.is_none()
                    && ui
                        .button(format!("{}  Collider", icon::BOUNDING_BOX))
                        .clicked()
                {
                    e.collider = Some(trino_scene::ColliderComponent::default());
                }
                if !fixed
                    && e.character.is_none()
                    && ui
                        .button(format!("{}  Character", icon::PERSON_SIMPLE_WALK))
                        .on_hover_text("A player or NPC body for the engine's character controller")
                        .clicked()
                {
                    e.character = Some(trino_scene::CharacterComponent::default());
                }
                if e.shadow.is_none()
                    && ui
                        .button(format!("{}  Shadow", icon::SUN_HORIZON))
                        .clicked()
                {
                    // A model casts; a model-less box (a floor's collider)
                    // receives.
                    e.shadow = Some(if e.model.is_some() {
                        trino_scene::ShadowComponent::default()
                    } else {
                        trino_scene::ShadowComponent {
                            cast: trino_scene::ShadowCastDef::None,
                            receive: true,
                            ..Default::default()
                        }
                    });
                }
                if !fixed && e.glow.is_none() && ui.button(format!("{}  Glow", icon::SUN)).clicked()
                {
                    e.glow = Some(trino_scene::GlowComponent::default());
                }
                if e.light.is_none()
                    && ui
                        .button(format!("{}  Light", icon::LIGHTBULB))
                        .on_hover_text("A point or spot light that follows this entity")
                        .clicked()
                {
                    e.light = Some(trino_scene::LightComponent::default());
                }
                if !fixed
                    && e.particles.is_none()
                    && ui
                        .add_enabled(
                            !effect_names.is_empty(),
                            egui::Button::new(format!("{}  Particle effect", icon::SPARKLE)),
                        )
                        .on_hover_text("One of the project's effects, at this entity")
                        .on_disabled_hover_text("The project has none: Assets › Particles › +")
                        .clicked()
                {
                    e.particles = Some(trino_scene::ParticlesComponent::new(
                        effect_names[0].clone(),
                    ));
                }
                if !fixed
                    && e.camera.is_none()
                    && ui
                        .button(format!("{}  Camera", icon::VIDEO_CAMERA))
                        .on_hover_text("Another view of the scene, for the game to look through")
                        .clicked()
                {
                    e.camera = Some(trino_scene::CameraComponent::default());
                }
                if let Some(schema) = &schema
                    && !fixed
                    && !schema.kinds.is_empty()
                    && let Some(new) = props::kinds_menu(ui, schema)
                {
                    let mut blocks: Vec<_> = e.blocks().cloned().collect();
                    blocks.push(new);
                    e.set_blocks(blocks);
                }
                if !fixed
                    && e.model.is_some()
                    && e.outline.is_none()
                    && ui
                        .button(format!("{}  Outline", icon::CIRCLE_DASHED))
                        .on_hover_text(
                            "A ring around the model while the player's high contrast is on",
                        )
                        .clicked()
                {
                    e.outline = Some(trino_scene::OutlineComponent::default());
                }
                // A graph for its model (the first that animates it).
                let model_path = e.model.as_ref().map(|m| m.path.clone());
                if let Some(mp) = model_path
                    && !fixed
                    && e.anim_graph.is_none()
                    && let Some((name, _)) = graphs.iter().find(|(_, d)| d.model_path() == mp)
                    && ui
                        .button(format!("{}  Animation graph", icon::TREE_STRUCTURE))
                        .on_hover_text(
                            "Play an animation graph (assets/anim) on this model, no code",
                        )
                        .clicked()
                {
                    e.anim_graph = Some(trino_scene::AnimGraphComponent {
                        graph: trino_scene::anim::blob_path(name),
                        state: None,
                        params: Default::default(),
                        root_motion: true,
                    });
                }
                if !fixed
                    && e.sound.is_none()
                    && ui
                        .button(format!("{}  Sound source", icon::SPEAKER_HIGH))
                        .clicked()
                {
                    let first = sound_names
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "sounds/beep".into());
                    e.sound = Some(trino_scene::SoundComponent::new(first));
                }
                if !fixed && e.vis.is_none() {
                    if ui
                        .button(format!("{}  Cell (room)", icon::CUBE_TRANSPARENT))
                        .clicked()
                    {
                        e.vis = Some(VisComponent::Cell {
                            size: [8.0, 4.0, 8.0],
                            groups: Vec::new(),
                        });
                    }
                    if ui
                        .button(format!("{}  Portal (doorway)", icon::DOOR_OPEN))
                        .clicked()
                    {
                        let name = |i: usize| cell_names.get(i).cloned().unwrap_or_default();
                        e.vis = Some(VisComponent::Portal {
                            size: [1.5, 2.5, 0.2],
                            a: name(0),
                            b: name(1),
                        });
                    }
                }
            },
        );
    });
    drop(own);
    theme::unlock(ui);
    ui.add_space(8.0);
    // Text view (what the file stores) — the AI-facing side of the entity.
    egui::CollapsingHeader::new(RichText::new(format!("{}  RON", icon::CODE)).color(c::TEXT_WEAK))
        .id_salt("entity-ron")
        .show(ui, |ui| {
            let config = ron::ser::PrettyConfig::default();
            let text = (doc.scene.get(path))
                .and_then(|e| ron::ser::to_string_pretty(e, config).ok())
                .unwrap_or_default();
            ui.add(
                egui::TextEdit::multiline(&mut text.as_str())
                    .code_editor()
                    .desired_width(f32::INFINITY),
            );
            if ui.small_button(format!("{} Copy", icon::COPY)).clicked() {
                ui.ctx().copy_text(text);
            }
        });
}

/// The sections of an entity an instance can say nothing of for a part of its
/// prefab.
const NOT_OF_A_PART: &[&str] = &[
    "c-sprite",
    "c-prefab",
    "c-character",
    "c-anim-graph",
    "c-outline",
    "c-glow",
    "c-particles",
    "c-camera",
    "c-sound",
    "c-vis",
    "c-platforms",
];

/// Of which instance a part is, what the instance changes in it, and why the
/// last edit of it was not taken.
fn part_card(
    ui: &mut egui::Ui,
    lib: &trino_scene::Library,
    part: &crate::parts::Shown,
    refused: Option<&str>,
    cmds: &mut Vec<Cmd>,
) {
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::PACKAGE).color(c::PREFAB));
            let of = match part.whose {
                Whose::Added => format!("Added in {}", part.name),
                Whose::Prefab(_) => format!("A part of {}", part.name),
            };
            let link = egui::Button::new(of).truncate();
            let hover = format!("An instance of {}: select it", part.says.path);
            if ui.add(link).on_hover_text(hover).clicked() {
                cmds.push(Cmd::Select(Some(part.instance.clone())));
            }
        });
        ui.label(
            RichText::new("Edits here are this instance's, not the prefab's.")
                .size(11.5)
                .color(c::TEXT_FAINT),
        );
        if let Some(why) = refused {
            props::warn(ui, &format!("Not changed: {why}"));
        }
        if let Whose::Prefab(target) = &part.whose
            && let Some(prefab) = lib.prefabs.get(&part.says.path)
        {
            let of = (&part.says, &part.instance[..]);
            overrides::ui(ui, of, (lib, &prefab.root), Some(target), cmds);
        }
    });
    ui.add_space(8.0);
}

/// The angles of `t`, and under them the exact rotation when it has one
/// (issue #327): the angles are edited, and the exact one follows. Angles that
/// come back to where these edits began (90 typed over as 9, then 90 again)
/// have the exact rotation they had there. `part` is which one of the entity
/// shown it is of. The edits end when the row is not shown.
pub(super) fn rotation_row(
    ui: &mut egui::Ui,
    label: &str,
    t: &mut trino_scene::Transform,
    part: impl egui::AsIdSalt,
) {
    type Turn = ([u32; 3], Option<[u32; 4]>);
    /// Where the edits began, what the last of them left, and when.
    type Kept = (Turn, Turn, u64);
    let turn = |t: &trino_scene::Transform| -> Turn {
        (t.rot.map(f32::to_bits), t.quat.map(|q| q.map(f32::to_bits)))
    };
    let shown = ui.data(|d| d.get_temp::<egui::Id>(egui::Id::new(SHOWN)));
    let id = ui.id().with(("rotation-from", shown, part));
    let now = ui.ctx().cumulative_pass_nr();
    let from = match ui.data(|d| d.get_temp::<Kept>(id)) {
        Some((from, last, at)) if last == turn(t) && now <= at + 2 => from,
        _ => turn(t),
    };
    let had = t.rot;
    let mut rot = t.rot;
    theme::vec3_row(ui, label, &mut rot, 0.5, "°");
    t.set_rot(rot);
    if rot != had && from.0 == turn(t).0 {
        let back = trino_scene::Transform {
            quat: from.1.map(|q| q.map(f32::from_bits)),
            ..*t
        };
        // (Not one that never was the angles' own.)
        if back.quat_problem().is_none() && back.rotation_mismatch().is_none() {
            *t = back;
        }
    }
    if t.quat.is_some() {
        ui.data_mut(|d| d.insert_temp::<Kept>(id, (from, turn(t), now)));
    }
    exact_rotation(ui, t);
}

/// What the file has beside the angles, and what is wrong with it.
fn exact_rotation(ui: &mut egui::Ui, t: &trino_scene::Transform) {
    let Some([x, y, z, w]) = t.quat else { return };
    theme::prop(ui, "", |ui| {
        let text = RichText::new("Exact rotation").size(11.5);
        ui.label(text.color(c::TEXT_FAINT)).on_hover_text(format!(
            "quat: ({x:?}, {y:?}, {z:?}, {w:?})\nThe entity's rotation, these bits as they \
             are in the file (it is drawn with them scaled to length 1). Turning the \
             entity works it out again from the angles."
        ));
    });
    let wrong = t.quat_problem().map(String::from);
    if let Some(p) = wrong.or_else(|| t.rotation_mismatch()) {
        props::warn(ui, &p);
    }
}

/// The prefab's own parts (in-place editing): transform and material per
/// part, recursively. Returns true when something changed.
fn part_source_editor(
    ui: &mut egui::Ui,
    e: &mut Entity,
    target: &str,
    materials: &[String],
) -> bool {
    let mut changed = false;
    let label = if target.is_empty() {
        format!("{} (root)", e.name)
    } else {
        target.to_string()
    };
    egui::CollapsingHeader::new(RichText::new(&label).size(12.0))
        .id_salt(("part-src", target))
        .show(ui, |ui| {
            let before = e.transform;
            theme::vec3_row(ui, "Position", &mut e.transform.pos, 0.05, "");
            rotation_row(ui, "Rotation", &mut e.transform, target);
            theme::vec3_row(ui, "Scale", &mut e.transform.scale, 0.01, "");
            changed |= e.transform != before;
            if let Some(m) = &mut e.model {
                theme::prop(ui, "Material", |ui| {
                    let cur = m.material.clone().unwrap_or_else(|| "Default".into());
                    let combo = egui::ComboBox::from_id_salt(("part-mat", target))
                        .selected_text(cur)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(m.material.is_none(), "Default")
                                .clicked()
                                && m.material.is_some()
                            {
                                m.material = None;
                                changed = true;
                            }
                            for name in materials {
                                let sel = m.material.as_deref() == Some(name.as_str());
                                if ui.selectable_label(sel, name).clicked() && !sel {
                                    m.material = Some(name.clone());
                                    changed = true;
                                }
                            }
                        });
                    let of = format!("Material of the prefab's {label}");
                    named_combo(&combo.response, &of);
                    if let Some(name) = material_dropped(ui, &combo.response) {
                        changed |= m.material.as_ref() != Some(&name);
                        m.material = Some(name);
                    }
                });
            }
        });
    for child in &mut e.children {
        let t = if target.is_empty() {
            child.name.clone()
        } else {
            format!("{target}/{}", child.name)
        };
        changed |= part_source_editor(ui, child, &t, materials);
    }
    changed
}

/// Per-instance overrides: a row per prefab part, with the rest of what the
/// instance may change in it folded below.
fn override_editor(
    ui: &mut egui::Ui,
    e: &Entity,
    target: &str,
    inst: &mut PrefabInstance,
    materials: &[String],
    parts: &props::Parts,
) {
    let row = |ui: &mut egui::Ui, inst: &mut PrefabInstance| {
        let idx = inst.overrides.iter().position(|o| o.target == target);
        let mut o = idx
            .map(|i| inst.overrides[i].clone())
            .unwrap_or_else(|| Override {
                target: target.to_string(),
                ..Override::default()
            });
        let before = o.clone();
        ui.horizontal(|ui| {
            let label = if target.is_empty() {
                "(root)".to_string()
            } else {
                target.to_string()
            };
            // The name gives way: the row fits the smallest window's panel.
            let after = if o.tint.is_some() { 210.0 } else { 165.0 };
            let name = (ui.available_width() - after).clamp(40.0, 110.0);
            ui.add_sized(
                [name, 20.0],
                egui::Label::new(RichText::new(&label).size(12.0)).truncate(),
            );
            let mut vis = o.visible.unwrap_or(e.visible);
            if ui.checkbox(&mut vis, "").on_hover_text("Visible").changed() {
                o.visible = (vis != e.visible).then_some(vis);
            }
            if e.model.is_some() {
                let cur = o.material.clone().unwrap_or_else(|| "—".into());
                theme::fixed_width(ui, 90.0, |ui| {
                    let combo = egui::ComboBox::from_id_salt(("ov-mat", target))
                        .selected_text(cur)
                        .width(90.0)
                        .truncate()
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(o.material.is_none(), "— (prefab's)")
                                .clicked()
                            {
                                o.material = None;
                            }
                            for m in materials {
                                if ui
                                    .selectable_label(o.material.as_deref() == Some(m), m)
                                    .clicked()
                                {
                                    o.material = Some(m.clone());
                                }
                            }
                        });
                    named_combo(&combo.response, &format!("Material of {label} here"));
                    if let Some(name) = material_dropped(ui, &combo.response) {
                        o.material = Some(name);
                    }
                });
                let mut on = o.tint.is_some();
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text("Tint override")
                    .changed()
                {
                    o.tint = on.then_some([255, 255, 255, 255]);
                }
                if let Some(t) = &mut o.tint {
                    theme::color_rgba(ui, t);
                }
            }
        });
        let more = match props::count(&o) {
            0 => "More".to_string(),
            n => format!("More ({n} own)"),
        };
        ui.indent(("ov-more", target), |ui| {
            egui::CollapsingHeader::new(RichText::new(more).size(12.0).color(c::TEXT_WEAK))
                .id_salt(("ov-parts", target))
                .show(ui, |ui| props::part_overrides(ui, e, &mut o, parts));
        });
        if o != before {
            match (idx, o.is_empty()) {
                (Some(i), true) => {
                    inst.overrides.remove(i);
                }
                (Some(i), false) => inst.overrides[i] = o,
                (None, false) => inst.overrides.push(o),
                (None, true) => {}
            }
        }
    };
    row(ui, inst);
    for child in &e.children {
        let t = if target.is_empty() {
            child.name.clone()
        } else {
            format!("{target}/{}", child.name)
        };
        override_editor(ui, child, &t, inst, materials, parts);
    }
}

/// A material to pick from a list or to drop from the Assets panel. Returns
/// the new one, `""` for `none`.
fn material_picker(
    ui: &mut egui::Ui,
    name: &str,
    now: &str,
    none: &str,
    materials: &[String],
    thumb: impl Fn(&str) -> Option<egui::TextureId>,
) -> Option<String> {
    let mut picked = None;
    let w = ui.available_width();
    let combo = egui::ComboBox::from_id_salt(("material", name))
        .selected_text(if now.is_empty() { none } else { now })
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            if ui.selectable_label(now.is_empty(), none).clicked() {
                picked = Some(String::new());
            }
            for m in materials {
                ui.horizontal(|ui| {
                    if let Some(tex) = thumb(m) {
                        ui.add(egui::Image::new((tex, Vec2::splat(18.0))));
                    }
                    if ui.selectable_label(now == m, m).clicked() {
                        picked = Some(m.clone());
                    }
                });
            }
        })
        .response;
    named_combo(&combo, name);
    material_dropped(ui, &combo).or(picked)
}

/// What a combo picks, for who does not see the words beside it (screen
/// readers, the UI tests).
fn named_combo(combo: &egui::Response, name: &str) {
    combo.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
}

/// The material dropped on `resp`, which shows that it takes one.
fn material_dropped(ui: &egui::Ui, resp: &egui::Response) -> Option<String> {
    let over = resp.dnd_hover_payload::<AssetPayload>()?;
    let AssetPayload::Material(l) = &*over else {
        return None;
    };
    ui.painter().rect_stroke(
        resp.rect,
        egui::CornerRadius::same(6),
        egui::Stroke::new(1.5, c::MATERIAL),
        egui::StrokeKind::Outside,
    );
    crate::theme::dropped::<AssetPayload>(resp).map(|_| l.clone())
}

/// One material per submesh of a model that has several (issue #336), and
/// what to do with a list that is not this model's.
fn material_slots(
    ui: &mut egui::Ui,
    m: &mut ModelComponent,
    submeshes: &[String],
    materials: &[String],
    thumb: impl Fn(&str) -> Option<egui::TextureId> + Copy,
) {
    let n = submeshes.len();
    if n > 1 {
        for (i, of) in submeshes.iter().enumerate() {
            theme::prop(ui, &format!("{i} {of}"), |ui| {
                let now = m.materials.get(i).cloned().unwrap_or_default();
                let name = format!("Material of submesh {i}");
                let own = "Same as Material";
                if let Some(to) = material_picker(ui, &name, &now, own, materials, thumb) {
                    crate::dress::set_slot(&mut m.materials, i, n, &to);
                }
            });
        }
    }
    if m.materials.is_empty() || (n > 1 && m.materials.len() == n) {
        return;
    }
    let (says, fix) = match n {
        0 | 1 => ("this model has one surface", "Use Material alone"),
        _ => ("this model has another number", "One for each"),
    };
    // (Two rows: beside the words, the button left a narrow panel.)
    let have = m.materials.len();
    ui.label(
        RichText::new(format!("{} {have} materials: {says}", icon::WARNING))
            .size(12.0)
            .color(c::WARN),
    );
    ui.horizontal(|ui| {
        ui.add_space(64.0);
        if ui.small_button(fix).clicked() {
            m.materials.resize(if n > 1 { n } else { 0 }, String::new());
        }
    });
}

/// Material fields. Returns true on change.
/// `textures`: sprite logical paths offered as material textures.
pub fn material_editor(ui: &mut egui::Ui, def: &mut MaterialDef, textures: &[String]) -> bool {
    let mut changed = false;
    theme::prop(ui, "Tint", |ui| {
        changed |= theme::color_rgba(ui, &mut def.tint)
    });
    theme::prop(ui, "Shading", |ui| {
        for s in ShadingDef::ALL {
            let label = match s {
                ShadingDef::Gouraud => "Smooth",
                ShadingDef::Flat => "Flat",
                ShadingDef::Unlit => "Unlit",
            };
            if ui
                .selectable_label(def.shading == s, label)
                .on_hover_text(s.label())
                .clicked()
            {
                def.shading = s;
                changed = true;
            }
        }
    });
    theme::prop(ui, "Emissive", |ui| {
        changed |= theme::color_rgb(ui, &mut def.emissive)
    });
    theme::prop(ui, "Strength", |ui| {
        changed |= ui
            .add(
                theme::slider(
                    &mut def.emissive_strength,
                    0.0..=trino_scene::MaterialDef::STRENGTH_MAX,
                )
                .step_by(1.0 / 16.0),
            )
            .on_hover_text(
                "How many times the emissive shines: past 1 it feeds the bloom. \
                 PC and Web; the consoles draw the color alone.",
            )
            .changed();
    });
    theme::prop(ui, "Sides", |ui| {
        changed |= ui.checkbox(&mut def.double_sided, "Double-sided").changed();
    });
    theme::prop(ui, "Blend", |ui| {
        for b in trino_scene::BlendDef::ALL {
            if ui
                .selectable_label(def.blend == b, b.label())
                .on_hover_text(match b {
                    trino_scene::BlendDef::Alpha => {
                        "Opaque, or blended by the tint's and the vertices' alpha"
                    }
                    trino_scene::BlendDef::Add => {
                        "Light added to the frame: sparks, flames, glows. Never on the N64's \
                         RSP; the N64 wraps a sum past white, so keep it dim there"
                    }
                })
                .clicked()
            {
                def.blend = b;
                changed = true;
            }
        }
    });
    theme::prop(ui, "Gloss", |ui| {
        changed |= ui
            .add(theme::slider(&mut def.gloss, 0..=255))
            .on_hover_text(
                "Specular highlights (0 = matte). PC per-pixel lighting only; \
                 consoles ignore it.",
            )
            .changed();
    });
    theme::prop(ui, "Metal", |ui| {
        changed |= ui
            .add(theme::slider(&mut def.metal, 0..=255))
            .on_hover_text(
                "Highlights in the surface's own color and less diffuse light; \
                 give it some Gloss. PC and Web; the consoles ignore it.",
            )
            .changed();
    });
    theme::prop(ui, "Decal", |ui| {
        changed |= ui
            .checkbox(&mut def.decal, "Lies on a surface")
            .on_hover_text(
                "A mark in the plane of another surface (a skid mark, a poster): \
                 drawn over it without z-fighting. On the consoles the CPU draws it.",
            )
            .changed();
    });
    theme::prop(ui, "Wrap", |ui| {
        for w in trino_scene::WrapDef::ALL {
            if ui
                .selectable_label(def.wrap == w, w.label())
                .on_hover_text(match w {
                    trino_scene::WrapDef::Repeat => "The texture tiles",
                    trino_scene::WrapDef::Clamp => {
                        "The texture stops at its edges: no line of the opposite edge"
                    }
                })
                .clicked()
            {
                def.wrap = w;
                changed = true;
            }
        }
    });
    theme::prop(ui, "Scroll", |ui| {
        let max = trino_scene::MaterialDef::SCROLL_MAX;
        for v in [&mut def.uv_scroll.0, &mut def.uv_scroll.1] {
            changed |= ui
                .add(theme::drag(v).speed(0.01).range(-max..=max))
                .on_hover_text(
                    "Repeats of the texture per second along u and v (belts, \
                     waterfalls). The game's clock for it is set_water's.",
                )
                .changed();
        }
    });
    theme::prop(ui, "Texture", |ui| {
        let current = def.texture.clone().unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("mat-texture")
            .selected_text(current)
            .width(ui.available_width() - 8.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        def.texture.is_none(),
                        "None (model default / vertex colors)",
                    )
                    .clicked()
                {
                    def.texture = None;
                    changed = true;
                }
                for t in textures {
                    let sel = def.texture.as_deref() == Some(t.as_str());
                    if ui.selectable_label(sel, t).clicked() && !sel {
                        def.texture = Some(t.clone());
                        changed = true;
                    }
                }
            })
            .response
            .on_hover_text(
                "Sampled by models with UVs (manifest `texture = ...`). Power-of-two \
                 sizes; on N64 one texture must fit 4 KB TMEM (32x32 RGBA16, 64x64 CI4).",
            );
    });
    theme::prop(ui, "Filter", |ui| {
        for f in trino_scene::FilterDef::ALL {
            if ui
                .selectable_label(def.filter == f, f.label())
                .on_hover_text(match f {
                    trino_scene::FilterDef::Default => {
                        "The target's own: 3-point on N64, bilinear on 3DS, nearest on PC"
                    }
                    trino_scene::FilterDef::Point => "Nearest texel: crisp pixels",
                    trino_scene::FilterDef::Bilinear => "Smooth (the RDP's 3-point on N64)",
                })
                .clicked()
            {
                def.filter = f;
                changed = true;
            }
        }
    });
    theme::prop(ui, "Detail", |ui| {
        let current = def
            .detail
            .as_ref()
            .map(|d| d.texture.clone())
            .unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("mat-detail")
            .selected_text(current)
            .width(ui.available_width() - 8.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(def.detail.is_none(), "None").clicked() {
                    def.detail = None;
                    changed = true;
                }
                for t in textures {
                    let sel = def.detail.as_ref().is_some_and(|d| d.texture == *t);
                    if ui.selectable_label(sel, t).clicked() && !sel {
                        let scale_log2 = def.detail.as_ref().map_or(2, |d| d.scale_log2);
                        def.detail = Some(trino_scene::DetailDef {
                            texture: t.clone(),
                            scale_log2,
                        });
                        changed = true;
                    }
                }
            })
            .response
            .on_hover_text(
                "A texture multiplied over the base one, tiling 2^scale times per base \
                 repeat. N64: both share 4 KB of TMEM (a small I4 detail).",
            );
    });
    if let Some(d) = &mut def.detail {
        theme::prop(ui, "Detail scale", |ui| {
            changed |= ui
                .add(
                    theme::slider(
                        &mut d.scale_log2,
                        0..=trino_core::DetailTexture::MAX_SCALE_LOG2,
                    )
                    .custom_formatter(|v, _| format!("×{}", 1u32 << (v as u32).min(31))),
                )
                .changed();
        });
    }
    changed |= water_editor(ui, &mut def.water);
    changed |= liquid_editor(ui, &mut def.liquid, textures);
    changed
}

/// The material's water surface (ADR 0015): on or off, and its flow, swell
/// and ripple response. Every change hot-reloads the views.
pub fn water_editor(ui: &mut egui::Ui, water: &mut Option<trino_scene::WaterDef>) -> bool {
    use trino_scene::WaterDef;
    let mut changed = false;
    // The tuning an untick drops is kept for this editor (this material's
    // header) until it is ticked again.
    let memory = ui.id().with("water-last-tuning");
    theme::prop(ui, "Water", |ui| {
        let mut on = water.is_some();
        if ui
            .checkbox(&mut on, "Water surface")
            .on_hover_text(
                "Swell, ripples, the two layers flowing, Fresnel. PC: per pixel with \
                 glint and shore foam; N64 and 3DS: per vertex, the layers blended by \
                 the combiner.",
            )
            .changed()
        {
            if on {
                let last = ui.data(|d| d.get_temp::<WaterDef>(memory));
                *water = Some(last.unwrap_or_default());
            } else {
                if let Some(w) = *water {
                    ui.data_mut(|d| d.insert_temp(memory, w));
                }
                *water = None;
            }
            changed = true;
        }
    });
    let Some(w) = water else {
        return changed;
    };
    let rows: [(&str, &mut f32, (f32, f32), &str); 7] = [
        (
            "Flow u",
            &mut w.flow_speed.0,
            WaterDef::FLOW_RANGE,
            "Texture repeats per second across",
        ),
        (
            "Flow v",
            &mut w.flow_speed.1,
            WaterDef::FLOW_RANGE,
            "Texture repeats per second along",
        ),
        (
            "Detail flow u",
            &mut w.detail_flow.0,
            WaterDef::FLOW_RANGE,
            "The detail layer's own flow",
        ),
        (
            "Detail flow v",
            &mut w.detail_flow.1,
            WaterDef::FLOW_RANGE,
            "The detail layer's own flow",
        ),
        (
            "Wave height",
            &mut w.wave_amplitude,
            WaterDef::AMPLITUDE_RANGE,
            "Swell height, meters",
        ),
        (
            "Wave frequency",
            &mut w.wave_frequency,
            WaterDef::FREQUENCY_RANGE,
            "Swell crests per meter",
        ),
        (
            "Ripples",
            &mut w.ripple_responsiveness,
            WaterDef::RESPONSE_RANGE,
            "How far ripples push the surface (0 = ignore them)",
        ),
    ];
    for (label, v, (lo, hi), tip) in rows {
        theme::prop(ui, label, |ui| {
            changed |= ui
                .add(theme::slider(v, lo..=hi).max_decimals(3))
                .on_hover_text(tip)
                .changed();
        });
    }
    changed
}

/// The material's stylized liquid (ADR 0073): on or off, its mask, plane,
/// colors, and every number of the file, by what it is for.
pub fn liquid_editor(
    ui: &mut egui::Ui,
    liquid: &mut Option<Box<trino_scene::LiquidDef>>,
    textures: &[String],
) -> bool {
    use trino_scene::{LiquidDef, LiquidPlaneDef};
    let mut changed = false;
    // As the water's: an untick keeps the tuning until the next tick.
    let memory = ui.id().with("liquid-last-tuning");
    theme::prop(ui, "Liquid", |ui| {
        let mut on = liquid.is_some();
        if ui
            .checkbox(&mut on, "Stylized liquid")
            .on_hover_text(
                "Slime, lava, cartoon water, a fall: a mask read four times and cut into \
                 flat tones, with streaks and foam. PC and Web; the consoles draw its \
                 mean color.",
            )
            .changed()
        {
            if on {
                let last = ui.data(|d| d.get_temp::<LiquidDef>(memory));
                *liquid = Some(Box::new(last.unwrap_or_default()));
            } else if let Some(l) = liquid.take() {
                ui.data_mut(|d| d.insert_temp(memory, *l));
            }
            changed = true;
        }
    });
    let Some(l) = liquid else {
        return changed;
    };
    theme::prop(ui, "Mask", |ui| {
        let current = if l.mask.is_empty() {
            "None"
        } else {
            l.mask.as_str()
        };
        egui::ComboBox::from_id_salt("liquid-mask")
            .selected_text(current.to_owned())
            .width(ui.available_width() - 8.0)
            .show_ui(ui, |ui| {
                for t in textures {
                    let sel = l.mask == *t;
                    if ui.selectable_label(sel, t).clicked() && !sel {
                        l.mask = t.clone();
                        changed = true;
                    }
                }
            })
            .response
            .on_hover_text("A tiling texture: red veins, green body, blue streaks");
    });
    theme::prop(ui, "Plane", |ui| {
        egui::ComboBox::from_id_salt("liquid-plane")
            .selected_text(l.plane.label())
            .width(ui.available_width() - 8.0)
            .show_ui(ui, |ui| {
                for p in LiquidPlaneDef::ALL {
                    if ui.selectable_label(l.plane == p, p.label()).clicked() && l.plane != p {
                        l.plane = p;
                        changed = true;
                    }
                }
            })
            .response
            .on_hover_text("Where the mask lies: the model's UVs, or the world");
    });
    theme::prop(ui, "Painted", |ui| {
        changed |= ui
            .checkbox(&mut l.painted, "By the vertex colors")
            .on_hover_text(
                "Red is foam, green turbulence, blue the speed (128 = this one), alpha \
                 the cut. They tint nothing then.",
            )
            .changed();
    });
    for (label, color) in [
        ("Deep color", &mut l.deep),
        ("Middle color", &mut l.mid),
        ("Light color", &mut l.light),
        ("Streak color", &mut l.streak_color),
        ("Foam color", &mut l.foam_color),
    ] {
        theme::prop(ui, label, |ui| changed |= theme::color_rgb(ui, color));
    }
    let group = |name: &str| match name {
        n if n.starts_with("reads") => 1,
        n if n.starts_with("swirl") => 1,
        n if n.starts_with("streak") => 3,
        "repeat" | "speed" => 0,
        "relief" | "glow" => 5,
        n if n.starts_with("tear") || n.starts_with("waves") => 5,
        "veins" | "churn" => 2,
        n if ["body", "mid_cut", "light_cut"]
            .iter()
            .any(|p| n.starts_with(p)) =>
        {
            2
        }
        _ => 4,
    };
    let mut groups: [Vec<_>; 6] = Default::default();
    for v in l.values() {
        groups[group(&v.0)].push(v);
    }
    let titles = [
        "",
        "Reads",
        "Tones",
        "Streaks",
        "Foam",
        "Border, shape and glow",
    ];
    for (title, values) in titles.into_iter().zip(groups) {
        let rows = |ui: &mut egui::Ui| {
            for (name, v, (lo, hi)) in values {
                // The name the file has, in words: `reads[0].flow.u`.
                let label = name.replace(['_', '.', '[', ']'], " ").replace("  ", " ");
                theme::prop(ui, &label, |ui| {
                    changed |= ui
                        .add(theme::drag(v).speed(0.01).range(lo..=hi).max_decimals(3))
                        .on_hover_text(&name)
                        .changed();
                });
            }
        };
        if title.is_empty() {
            rows(ui);
        } else {
            egui::CollapsingHeader::new(title)
                .id_salt(("liquid", title))
                .show(ui, rows);
        }
    }
    changed
}

// ----------------------------------------------------------------- assets --

fn big_thumb(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, glyph: &str) {
    ui.vertical_centered(|ui| {
        egui::Frame::new()
            .fill(c::BG0)
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| match tex {
                Some(t) => {
                    ui.add(egui::Image::new((t.id(), Vec2::splat(150.0))));
                }
                None => {
                    ui.add_sized(
                        [150.0, 150.0],
                        egui::Label::new(RichText::new(glyph).size(48.0).color(c::TEXT_FAINT)),
                    );
                }
            });
    });
    ui.add_space(6.0);
}

fn header(ui: &mut egui::Ui, glyph: &str, color: egui::Color32, title: &str, kind: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(glyph).size(20.0).color(color));
        ui.vertical(|ui| {
            ui.label(RichText::new(title).heading());
            ui.label(RichText::new(kind).size(11.5).color(c::TEXT_FAINT));
        });
    });
    ui.add_space(6.0);
}

pub fn budget_bar(ui: &mut egui::Ui, label: &str, used: f32, budget: f32) {
    // A zero (or NaN) budget reads as full when anything is used, empty if not.
    let frac = if budget > 0.0 {
        (used / budget).clamp(0.0, 1.0)
    } else if used > 0.0 {
        1.0
    } else {
        0.0
    };
    let col = if frac > 0.9 {
        c::ERROR
    } else if frac > 0.6 {
        c::WARN
    } else {
        c::OK
    };
    theme::prop(ui, label, |ui| {
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(ui.available_width() - 4.0)
                .fill(col)
                .text(format!("{used:.0} / {budget:.0}")),
        );
    });
}

fn model_asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let Some(m) = app.project.models.get(logical) else {
        theme::empty_state(ui, icon::CUBE, "Model not found", logical);
        return;
    };
    let glyph = if m.is_proxy() {
        icon::GHOST
    } else {
        icon::CUBE
    };
    header(
        ui,
        glyph,
        c::MODEL,
        &m.name,
        if m.is_proxy() {
            "Fake object (placeholder model)"
        } else {
            "Model"
        },
    );
    big_thumb(ui, m.thumb.as_ref(), glyph);
    let (name, source, tris, verts, joints, clips) = (
        m.name.clone(),
        m.source.clone(),
        m.tris,
        m.verts,
        m.joints,
        m.clips.clone(),
    );
    let size = [
        m.max[0] - m.min[0],
        m.max[1] - m.min[1],
        m.max[2] - m.min[2],
    ];
    let mut proxy = m.proxy.clone();
    let baked_ao = m.ao.clone();
    let grading = m.grading.clone();

    card().show(ui, |ui| {
        egui::Grid::new("model-stats")
            .num_columns(2)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                for (k, v) in [
                    ("Logical path", logical.to_string()),
                    ("Source", source.clone()),
                    ("Triangles", tris.to_string()),
                    ("Vertices", verts.to_string()),
                    (
                        "Size (m)",
                        format!("{:.2} × {:.2} × {:.2}", size[0], size[1], size[2]),
                    ),
                    ("Joints", joints.to_string()),
                    (
                        "Console grading",
                        grading.clone().unwrap_or_else(|| "—".into()),
                    ),
                    (
                        "Clips",
                        if clips.is_empty() {
                            "—".into()
                        } else {
                            clips.join(", ")
                        },
                    ),
                ] {
                    ui.label(RichText::new(k).color(c::TEXT_WEAK));
                    ui.add(egui::Label::new(RichText::new(&v).monospace()).truncate())
                        .on_hover_text(&v);
                    ui.end_row();
                }
            });
        ui.add_space(4.0);
        // What one draw costs the N64's CPU T&L (calibrated), against a
        // 30 fps frame: for projects that ship there.
        if app.ships.n64 {
            budget_bar(
                ui,
                "N64 µs/draw",
                trino_core::perf::N64_COST.mesh_draw_us(verts as u32, tris as u32) as f32,
                trino_core::perf::FRAME_30FPS_US as f32,
            );
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if theme::primary_button(ui, format!("{}  Add to scene", icon::PLUS)).clicked() {
            app.cmds.push(Cmd::AddAsset(
                AssetPayload::Model(logical.to_string()),
                None,
            ));
        }
        if ui.button(format!("{}  Copy path", icon::COPY)).clicked() {
            ui.ctx().copy_text(logical.to_string());
        }
    });
    ui.add_space(8.0);
    crate::panels::impostor::section(app, ui, logical, tris, verts);
    baked_ao_section(app, ui, &name, baked_ao.as_ref());

    if let Some(p) = &mut proxy {
        theme::component(
            ui,
            "c-proxy",
            icon::GHOST,
            c::TEXT,
            "Fake object parameters",
            |ui| {
                ui.label(
                    RichText::new("Edits rewrite the .prim.ron file and hot-reload everywhere.")
                        .size(11.5)
                        .color(c::TEXT_FAINT),
                );
                if primitive_editor(ui, p) {
                    app.cmds
                        .push(Cmd::SaveProxy(logical.to_string(), p.clone()));
                }
            },
        );
        theme::component(
            ui,
            "c-replace",
            icon::ARROWS_CLOCKWISE,
            c::TEXT,
            "Replace with real art",
            |ui| {
                ui.label(RichText::new("Point this model at a .glb under assets/shared/. Every entity, material and line of code using it stays connected (same handle).").size(11.5).color(c::TEXT_FAINT));
                let id = ui.id().with("retarget");
                let mut buf = ui.data_mut(|d| {
                    d.get_temp::<String>(id)
                        .unwrap_or_else(|| format!("models/{name}.glb"))
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut buf)
                            .desired_width(ui.available_width() - 70.0),
                    );
                    if ui.button("Apply").clicked() {
                        app.cmds.push(Cmd::RetargetModel(name.clone(), buf.clone()));
                    }
                });
                ui.data_mut(|d| d.insert_temp(id, buf));
            },
        );
    }
}

/// Model › Ambient occlusion (baked): the manifest's `ao` for this model.
/// The bake darkens its vertex colors where the model hides the sky from
/// itself — how the N64 and 3DS get AO, at no run-time cost.
fn baked_ao_section(
    app: &mut App,
    ui: &mut egui::Ui,
    name: &str,
    baked: Option<&trino_asset_pipeline::AoBake>,
) {
    let top = ui.cursor().min;
    if app.inspect_focus.as_deref() == Some("ao") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    theme::component(
        ui,
        "c-ao-bake",
        icon::CIRCLE_HALF_TILT,
        c::TEXT,
        "Ambient occlusion (baked)",
        |ui| {
            ui.label(
                RichText::new(
                    "Bakes occlusion into the vertex colors: free on the N64 and 3DS, \
                     the same picture on every target. Rewrites the manifest and rebakes.",
                )
                .size(11.5)
                .color(c::TEXT_FAINT),
            );
            let id = ui.id().with(("ao-bake", name));
            let mut draft = ui.data_mut(|d| {
                d.get_temp::<trino_asset_pipeline::AoBake>(id)
                    .unwrap_or_else(|| baked.cloned().unwrap_or_default())
            });
            theme::prop(ui, "Strength", |ui| {
                ui.add(theme::slider(&mut draft.strength, 0.0..=1.0));
            });
            theme::prop(ui, "Distance", |ui| {
                ui.add(
                    theme::drag(&mut draft.distance)
                        .range(0.0..=100.0)
                        .speed(0.02)
                        .suffix(" m"),
                )
                .on_hover_text("How far occluders count. 0 = a fifth of the model's size");
            });
            theme::prop(ui, "Rays", |ui| {
                ui.add(theme::slider(&mut draft.rays, 16..=256).logarithmic(true));
            });
            ui.checkbox(
                &mut draft.ground,
                "Ground contact (floor at its lowest point)",
            );
            ui.horizontal(|ui| {
                let label = if baked.is_some() {
                    "Re-bake AO"
                } else {
                    "Bake AO to vertex colors"
                };
                if theme::primary_button(ui, format!("{}  {label}", icon::CIRCLE_HALF_TILT))
                    .clicked()
                {
                    app.cmds
                        .push(Cmd::SetModelAo(name.to_string(), Some(draft.clone())));
                }
                if baked.is_some() && ui.button(format!("{}  Remove", icon::TRASH)).clicked() {
                    app.cmds.push(Cmd::SetModelAo(name.to_string(), None));
                }
            });
            if let Some(b) = baked {
                ui.label(
                    RichText::new(format!("Baked: ao = {}", b.to_toml()))
                        .monospace()
                        .size(11.0)
                        .color(c::TEXT_WEAK),
                );
            }
            ui.data_mut(|d| d.insert_temp(id, draft));
        },
    );
}

/// Fields for a placeholder primitive. Returns true on change.
pub fn primitive_editor(ui: &mut egui::Ui, p: &mut Primitive) -> bool {
    let mut changed = false;
    theme::prop(ui, "Shape", |ui| {
        ui.horizontal_wrapped(|ui| {
            for shape in Shape::all_defaults() {
                let on = std::mem::discriminant(&shape) == std::mem::discriminant(&p.shape);
                let g = crate::panels::hierarchy::shape_glyph(&shape);
                if theme::toggle_icon(
                    ui,
                    on,
                    g,
                    &crate::panels::hierarchy::capitalize(shape.kind()),
                )
                .clicked()
                    && !on
                {
                    p.shape = shape;
                    changed = true;
                }
            }
        });
    });
    let drag = |ui: &mut egui::Ui, v: &mut f32| {
        ui.add(theme::drag(v).speed(0.02).range(0.01..=500.0).suffix(" m"))
            .changed()
    };
    match &mut p.shape {
        Shape::Box { size } | Shape::Ramp { size } => {
            changed |= theme::vec3_row(ui, "Size", size, 0.02, "");
            // Only a size the bake can't use (zero, negative, NaN) is replaced:
            // a small valid one (0.005 for a 1/64-scale prop) stays as written.
            for v in size.iter_mut() {
                if v.is_nan() || *v <= 0.0 {
                    *v = 0.01;
                }
            }
        }
        Shape::Plane { size } => {
            theme::prop(ui, "Size", |ui| {
                changed |= drag(ui, &mut size[0]);
                changed |= drag(ui, &mut size[1]);
            });
        }
        Shape::Sphere { radius } => theme::prop(ui, "Radius", |ui| changed |= drag(ui, radius)),
        Shape::Cylinder { radius, height } | Shape::Cone { radius, height } => {
            theme::prop(ui, "Radius", |ui| changed |= drag(ui, radius));
            theme::prop(ui, "Height", |ui| changed |= drag(ui, height));
        }
        Shape::Capsule { radius, height } => {
            theme::prop(ui, "Radius", |ui| changed |= drag(ui, radius));
            theme::prop(ui, "Height", |ui| changed |= drag(ui, height));
            // The geometry's own rule (the caps need room), not a display range.
            *height = height.max(*radius * 2.0);
        }
        Shape::Torus { radius, tube } => {
            theme::prop(ui, "Radius", |ui| changed |= drag(ui, radius));
            theme::prop(ui, "Tube", |ui| changed |= drag(ui, tube));
        }
    }
    theme::prop(ui, "Color", |ui| {
        changed |= theme::color_rgba(ui, &mut p.color)
    });
    theme::prop(ui, "Top color", |ui| {
        let mut on = p.top_color.is_some();
        if ui
            .checkbox(&mut on, "")
            .on_hover_text("Vertical gradient")
            .changed()
        {
            p.top_color = on.then_some([255, 255, 255, 255]);
            changed = true;
        }
        if let Some(t) = &mut p.top_color {
            changed |= theme::color_rgba(ui, t);
        }
    });
    theme::prop(ui, "Pivot", |ui| {
        for (v, label) in [(Pivot::Center, "Center"), (Pivot::Bottom, "Bottom")] {
            if ui.selectable_label(p.pivot == v, label).clicked() && p.pivot != v {
                p.pivot = v;
                changed = true;
            }
        }
    });
    theme::prop(ui, "Segments", |ui| {
        changed |= ui.add(theme::slider(&mut p.segments, 3..=48)).changed();
    });
    theme::prop(ui, "Normals", |ui| {
        changed |= ui.checkbox(&mut p.smooth, "Smooth").changed();
    });
    changed
}

fn material_asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let users = app.census().with_material(logical);
    let sprite_names: Vec<String> = app.project.sprites.keys().cloned().collect();
    let thumb = app.material_thumbs.get(logical).map(|(_, t)| t.clone());
    let Some(mut def) = app.lib.materials.get(logical).cloned() else {
        theme::empty_state(ui, icon::PALETTE, "Material not found", logical);
        return;
    };
    header(
        ui,
        icon::PALETTE,
        c::MATERIAL,
        logical.trim_start_matches("materials/"),
        "Material",
    );
    big_thumb(ui, thumb.as_ref(), icon::PALETTE);
    let mut changed = false;
    theme::component(ui, "c-mat", icon::PALETTE, c::MATERIAL, "Surface", |ui| {
        changed = material_editor(ui, &mut def, &sprite_names);
    });
    card().show(ui, |ui| {
        ui.label(RichText::new(format!("Used by {users} entit{} in this scene", if users == 1 { "y" } else { "ies" })).color(c::TEXT_WEAK));
        ui.label(RichText::new(format!("assets/materials/{}.material.ron", logical.trim_start_matches("materials/"))).monospace().size(11.5).color(c::TEXT_FAINT));
        ui.label(RichText::new("Everything here is evaluated by the engine's software T&L: identical on PC, N64 and 3DS.").size(11.5).color(c::TEXT_FAINT));
    });
    if changed {
        app.lib.materials.insert(logical.to_string(), def);
        app.cmds.push(Cmd::SaveMaterial(logical.to_string()));
    }
}

fn prefab_asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let Some(prefab) = app.lib.prefabs.get(logical).cloned() else {
        theme::empty_state(ui, icon::PACKAGE, "Prefab not found", logical);
        return;
    };
    header(
        ui,
        icon::PACKAGE,
        c::PREFAB,
        logical.trim_start_matches("prefabs/"),
        if prefab.base.is_some() {
            "Prefab variant"
        } else {
            "Prefab"
        },
    );
    if let Some(base) = &prefab.base {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("A variant of").color(c::TEXT_WEAK));
            let r = ui.button(&base.path).on_hover_text("Show it");
            if r.clicked() {
                app.cmds
                    .push(Cmd::SelectAsset(AssetSel::Prefab(base.path.clone())));
            }
        });
        if let Some(why) = app.lib.broken(logical) {
            props::warn(ui, why);
        }
        ui.add_space(4.0);
    }
    let instances = app.census().instances(logical);
    card().show(ui, |ui| {
        ui.label(
            RichText::new(format!(
                "{instances} instance(s) in this scene — all update when the prefab is saved."
            ))
            .color(c::TEXT_WEAK),
        );
        ui.add_space(4.0);
        fn tree(ui: &mut egui::Ui, e: &Entity, depth: usize) {
            let (g, col) = crate::panels::hierarchy::entity_glyph(e);
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 14.0);
                ui.label(RichText::new(g).color(col));
                ui.label(&e.name);
            });
            for c in &e.children {
                tree(ui, c, depth + 1);
            }
        }
        tree(ui, &prefab.root, 0);
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if theme::primary_button(ui, format!("{}  Add to scene", icon::PLUS)).clicked() {
            app.cmds.push(Cmd::AddAsset(
                AssetPayload::Prefab(logical.to_string()),
                None,
            ));
        }
        if !app.doc.is_prefab()
            && ui
                .button(format!("{}  Edit prefab", icon::PENCIL_SIMPLE))
                .clicked()
        {
            app.cmds.push(Cmd::EditPrefab(logical.to_string()));
        }
        if ui
            .button(format!("{}  Create variant…", icon::GIT_BRANCH))
            .clicked()
        {
            let of = crate::app::VariantOf::Prefab(logical.to_string());
            app.cmds
                .push(Cmd::Open(crate::dialogs::Dialog::make_variant(of, logical)));
        }
    });
}

/// A variant's own entity: what it changes in its base. (Its parts are edited
/// where they are, like an instance's.)
fn variant(app: &mut App, ui: &mut egui::Ui) {
    let Some(base) = app.doc.prefab_in().and_then(|p| p.base) else {
        return;
    };
    header(
        ui,
        icon::GIT_BRANCH,
        c::PREFAB,
        &app.doc.title(),
        "Prefab variant",
    );
    let mut cmds = Vec::new();
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("It follows").color(c::TEXT_WEAK));
            ui.label(RichText::new(&base.path).color(c::PREFAB));
            let open = ui.button(format!("{} Open base", icon::PENCIL_SIMPLE));
            let hover = "Edit what it is a variant of (this one is saved first)";
            if open.on_hover_text(hover).clicked() {
                cmds.push(Cmd::EditPrefab(base.path.clone()));
            }
        });
        ui.label(
            RichText::new(
                "in all it does not change. Select a part to change it here: the base stays.",
            )
            .size(11.5)
            .color(c::TEXT_FAINT),
        );
    });
    ui.add_space(8.0);
    let Some(prefab) = app.lib.prefabs.get(&base.path) else {
        props::warn(ui, &format!("`{}` is not in the project", base.path));
        app.cmds.append(&mut cmds);
        return;
    };
    let title = "What it changes";
    let glyph = icon::SLIDERS_HORIZONTAL;
    let mut now = base.clone();
    theme::component(ui, "c-variant", glyph, c::PREFAB, title, |ui| {
        props::stale(ui, &prefab.root, &mut now);
        let list = (&*app.lib, &prefab.root);
        if !overrides::ui(ui, (&base, &[0]), list, None, &mut cmds) {
            ui.label(RichText::new("Nothing yet").color(c::TEXT_FAINT));
        }
    });
    if now != base
        && let Some(mut e) = app.doc.scene.own(&[0])
    {
        e.prefab = Some(now);
    }
    app.cmds.append(&mut cmds);
}

fn sprite_asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let Some(s) = app.project.sprites.get(logical) else {
        theme::empty_state(ui, icon::IMAGE, "Sprite not found", logical);
        return;
    };
    let font = logical.starts_with("fonts/");
    header(
        ui,
        if font { icon::TEXT_AA } else { icon::IMAGE },
        c::SPRITE,
        logical.split_once('/').map_or(logical, |(_, n)| n),
        if font { "Font atlas" } else { "Sprite" },
    );
    big_thumb(ui, s.thumb.as_ref(), icon::IMAGE);
    let size = format!("{} × {} px", s.width, s.height);
    card().show(ui, |ui| {
        ui.label(size);
    });
    ui.add_space(8.0);
    if !font && theme::primary_button(ui, format!("{}  Add to scene", icon::PLUS)).clicked() {
        app.cmds.push(Cmd::AddAsset(
            AssetPayload::Sprite(logical.to_string()),
            None,
        ));
    }
    ui.add_space(8.0);
    crate::panels::texture::section(app, ui, logical);
}

fn audio_asset(app: &mut App, ui: &mut egui::Ui, logical: &str) {
    let music = logical.starts_with("music/");
    header(
        ui,
        if music {
            icon::MUSIC_NOTES
        } else {
            icon::SPEAKER_HIGH
        },
        c::ACCENT_TEXT,
        logical.split_once('/').map_or(logical, |(_, n)| n),
        if music { "Music track" } else { "Sound" },
    );
    crate::panels::audio::section(app, ui, logical);
}

// ---------------------------------------------------------------- scene --

fn scene_settings(app: &mut App, ui: &mut egui::Ui) {
    let in_prefab = app.doc.is_prefab();
    header(
        ui,
        if in_prefab {
            icon::PACKAGE
        } else {
            icon::CUBE_TRANSPARENT
        },
        c::ACCENT_TEXT,
        &app.doc.title(),
        if in_prefab {
            "Prefab — select a part to edit it"
        } else {
            "Scene settings — select an entity to edit it"
        },
    );
    if in_prefab {
        // A prefab file holds an entity tree, no environment: `to_text` writes
        // only the root, so any look, light, fog or camera edited here would be
        // thrown away on save. The settings belong to the scene that uses it.
        card().show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} A prefab has no environment (background, light, fog, camera, post). \
                     Those belong to the scene that instances it: open the scene to edit them.",
                    icon::INFO
                ))
                .size(12.0)
                .color(c::TEXT_WEAK),
            );
        });
        return;
    }
    let cam_now = app.scene_view.cam;
    let env = app.doc.scene.environment_mut();

    theme::component(ui, "env-look", icon::PALETTE, c::TEXT, "Background", |ui| {
        theme::prop(ui, "Clear", |ui| theme::color_rgb(ui, &mut env.clear));
    });
    theme::component(ui, "env-light", icon::SUN, c::WARN, "Light", |ui| {
        light_card(ui, &mut env.light)
    });
    let linear_top = ui.cursor().min;
    theme::component(
        ui,
        "env-linear-light",
        icon::SUN_DIM,
        c::TEXT_WEAK,
        "Linear Light",
        |ui| {
            linear_light(ui, &mut env.linear_light, &env.light);
            linear_blend(ui, &mut env.linear_blend);
        },
    );
    if app.inspect_focus.as_deref() == Some("linear-light") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(linear_top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    theme::component(ui, "env-fog", icon::CLOUD_FOG, c::TEXT_WEAK, "Fog", |ui| {
        let mut on = env.fog.is_some();
        if ui.checkbox(&mut on, "Distance fog (N64 classic)").changed() {
            env.fog = on.then_some(trino_scene::FogDef {
                color: env.clear,
                near: 12.0,
                far: 40.0,
            });
        }
        if let Some(f) = &mut env.fog {
            theme::prop(ui, "Color", |ui| theme::color_rgb(ui, &mut f.color));
            // The engine divides by `far - near`: edits keep `near >= 0` and
            // `far > near`. A file that already breaks that is shown as it is.
            theme::prop(ui, "Start", |ui| {
                let r = ui.add(theme::drag(&mut f.near).speed(0.2).suffix(" m"));
                crate::panels::audio::name_slider(&r, "Fog start");
                if r.changed() {
                    clamp_fog_near(f);
                }
            });
            theme::prop(ui, "Full", |ui| {
                let r = ui.add(theme::drag(&mut f.far).speed(0.2).suffix(" m"));
                crate::panels::audio::name_slider(&r, "Fog full");
                if r.changed() {
                    clamp_fog_far(f);
                }
            });
            if ui.small_button("Match background").clicked() {
                f.color = env.clear;
            }
        }
    });
    let ao_top = ui.cursor().min;
    theme::component(
        ui,
        "env-ao",
        icon::CIRCLE_HALF_TILT,
        c::TEXT_WEAK,
        "Ambient Occlusion",
        |ui| ambient_occlusion(ui, &mut env.ao),
    );
    if app.inspect_focus.as_deref() == Some("ao") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(ao_top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    let shadows_top = ui.cursor().min;
    let budgets = app.budgets.as_ref().map(|(_, b)| b);
    theme::component(
        ui,
        "env-shadows",
        icon::SUN_HORIZON,
        c::TEXT_WEAK,
        "Shadows",
        |ui| scene_shadows(ui, &mut env.shadows, budgets),
    );
    if app.inspect_focus.as_deref() == Some("shadows") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(shadows_top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    let stereo_top = ui.cursor().min;
    theme::component(
        ui,
        "env-stereo",
        icon::EYEGLASSES,
        c::TEXT_WEAK,
        "Stereo 3D",
        |ui| scene_stereo(ui, &mut env.stereo, budgets),
    );
    if app.inspect_focus.as_deref() == Some("stereo") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(stereo_top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    let post_top = ui.cursor().min;
    let luts: Vec<String> = app.project.luts.keys().cloned().collect();
    theme::component(
        ui,
        "env-post",
        icon::APERTURE,
        c::TEXT_WEAK,
        "Post-processing",
        |ui| scene_post(ui, &mut env.post, &luts),
    );
    if app.inspect_focus.as_deref() == Some("post") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(post_top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
    theme::component(
        ui,
        "env-cam",
        icon::VIDEO_CAMERA,
        c::TEXT,
        "Game camera",
        |ui| {
            theme::vec3_row(ui, "Eye", &mut env.camera.eye, 0.05, "");
            theme::vec3_row(ui, "Target", &mut env.camera.target, 0.05, "");
            theme::prop(ui, "FOV", |ui| {
                let r = ui.add(theme::slider(&mut env.camera.fov, 20.0..=110.0).suffix("°"));
                crate::panels::audio::name_slider(&r, "Camera FOV");
            });
            if ui
                .button(format!("{}  Set from the Scene view", icon::CAMERA))
                .clicked()
            {
                let e = cam_now.eye();
                let t = cam_now.target;
                env.camera.eye = [e.x, e.y, e.z];
                env.camera.target = [t.x, t.y, t.z];
                env.camera.fov = cam_now.fov.to_degrees();
            }
        },
    );
    // The N64 frame a trace measured (issue #62), beside the estimate.
    let scene_name = app
        .doc
        .path
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .trim_end_matches(".scene.ron")
                .to_string()
        })
        .unwrap_or_default();
    let measured = app.profiler.measured(&scene_name).cloned();
    let mut open_profiler = false;
    if let Some((_, budgets)) = &app.budgets {
        if std::mem::take(&mut app.scroll_to_budget)
            || app.inspect_focus.as_deref() == Some("budget")
        {
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.cursor().min, Vec2::new(1.0, 1.0)),
                Some(egui::Align::TOP),
            );
        }
        let picked = theme::component(
            ui,
            "env-budget",
            icon::GAUGE,
            c::TEXT,
            "Platform budget (scene camera)",
            |ui| {
                let open = app.inspect_focus.as_deref() == Some("budget");
                let game = app.game_view.target();
                let picked = budget_section(
                    ui,
                    budgets,
                    &app.project.tmem,
                    open,
                    game,
                    measured.as_ref(),
                    &mut open_profiler,
                );
                texture_memory(ui, &mut app.textures, &app.project);
                crate::panels::audio::budget(ui, &mut app.audio, &app.project);
                picked
            },
        )
        .flatten();
        // An unseen draw's line, or an entity under a reason, selects it.
        if open_profiler && let Some(m) = &measured {
            app.profiler.open_a(&m.file, Some(&m.session));
            app.cmds.push(Cmd::FocusTab(crate::app::Tab::Profiler));
        }
        if let Some(name) = picked {
            let mut found = app.doc.scene.find_draw_name(&name);
            app.doc.scene.walk(|p, e| {
                if e.name == name && found.is_none() {
                    found = Some(p.to_vec());
                }
            });
            if let Some(path) = found {
                app.cmds.push(Cmd::Select(Some(path)));
            }
        }
    }
    asset_groups(app, ui);
    if !app.resolved.warnings.is_empty() {
        theme::component(ui, "env-warn", icon::WARNING, c::WARN, "Issues", |ui| {
            for w in &app.resolved.warnings {
                ui.label(RichText::new(w).color(c::WARN).size(12.0));
            }
        });
    }
}

/// Scene settings › Light: direction as azimuth and elevation, colors,
/// ambient (one or two colors) and the rim. Edits only: a direction or a
/// strength outside a slider's range is shown as it is.
pub(crate) fn light_card(ui: &mut egui::Ui, light: &mut trino_scene::LightDef) {
    use crate::tools::knobs::{sun_angles, sun_dir};
    let (mut azim, mut elev) = sun_angles(light.dir);
    let mut changed = false;
    theme::prop(ui, "Azimuth", |ui| {
        let r = ui.add(theme::slider(&mut azim, -180.0..=180.0).suffix("°"));
        crate::panels::audio::name_slider(&r, "Light azimuth");
        changed |= r.changed();
    });
    theme::prop(ui, "Elevation", |ui| {
        let r = ui.add(theme::slider(&mut elev, -90.0..=90.0).suffix("°"));
        crate::panels::audio::name_slider(&r, "Light elevation");
        changed |= r.changed();
    });
    if changed {
        light.dir = sun_dir(azim, elev);
    }
    theme::prop(ui, "Color", |ui| theme::color_rgb(ui, &mut light.color));
    theme::prop(ui, "Ambient", |ui| {
        ui.add(theme::slider(&mut light.ambient, 0.0..=1.0));
    });
    theme::prop(ui, "Amb. color", |ui| {
        theme::color_rgb(ui, &mut light.ambient_color)
    });
    // Bongo-Kart #181: a two-color ambient (the ambient color is then
    // the sky's) and a rim light. The N64's RSP and the 3DS's PICA200
    // leave a lit draw under either to the CPU T&L.
    let mut ground = light.ground_color.is_some();
    theme::prop(ui, "Ground", |ui| {
        let r = ui.checkbox(&mut ground, "").on_hover_text(
            "A two-color ambient: surfaces facing up take the ambient color (the sky), \
             facing down this one. Consoles draw it on the CPU.",
        );
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, ground, "Ground ambient")
        });
        if r.changed() {
            light.ground_color = ground.then_some([60, 45, 30]);
        }
        if let Some(g) = &mut light.ground_color {
            theme::color_rgb(ui, g);
        }
    });
    theme::prop(ui, "Rim", |ui| {
        ui.add(theme::slider(&mut light.rim, 0.0..=2.0))
            .on_hover_text(
                "A rim light: (1 - n·v)² of its color on what turns away from the camera. \
                 It lights the ground seen at a grazing angle too: give characters their \
                 own light in game code.",
            );
    });
    if light.rim > 0.0 {
        theme::prop(ui, "Rim color", |ui| {
            theme::color_rgb(ui, &mut light.rim_color)
        });
    }
}

/// Which draws blend in linear light (`Environment::linear_blend`, ADR
/// 0068), independent of the tier above. A block with every class off
/// leaves the file.
pub(crate) fn linear_blend(ui: &mut egui::Ui, blend: &mut Option<trino_scene::LinearBlendDef>) {
    let mut b = blend.unwrap_or_default();
    let hover = "Mixes with what is behind in linear light, on the PC and the Web: a faint \
                 bright layer over a dark one shows more. The N64 and the 3DS keep their blend.";
    let scene = "Mixes translucent 3D in linear light, on the PC and the Web. With \
                 post-processing it is the whole 3D picture's: 2D and text drawn before the last \
                 3D in view follow it, whatever their boxes say, and antialiased edges change. \
                 For a steady HUD, draw it after the 3D or turn the three on together.";
    let mut changed = false;
    theme::prop(ui, "Blend linear", |ui| {
        for (on, label, name, hover) in [
            (
                &mut b.scene,
                "3D",
                "Blend translucent 3D in linear light",
                scene,
            ),
            (
                &mut b.ui,
                "2D",
                "Blend sprites and rectangles in linear light",
                hover,
            ),
            (&mut b.text, "Text", "Blend text in linear light", hover),
        ] {
            let r = ui.checkbox(on, label).on_hover_text(hover);
            let on = *on;
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, name)
            });
            changed |= r.changed();
        }
    });
    if changed {
        *blend = (b != trino_scene::LinearBlendDef::default()).then_some(b);
    }
}

/// The scene's linear-light tier (`Environment::linear_light`, ADR 0067):
/// what the PC and the Web light per pixel; the consoles keep the Light
/// section's.
pub(crate) fn linear_light(
    ui: &mut egui::Ui,
    linear: &mut Option<trino_scene::LinearLightDef>,
    light: &trino_scene::LightDef,
) {
    use trino_scene::{LinearAmbientDef, LocalFalloffDef};
    let mut on = linear.is_some_and(|l| l.enabled);
    if ui
        .checkbox(&mut on, "Linear light (PC, Web)")
        .on_hover_text(
            "Lights every pixel in linear light, and the shadow map takes only the \
             sun's part. The N64 and the 3DS keep the Light section's look.",
        )
        .changed()
    {
        // Keep the tuning when turning it off.
        match linear {
            Some(l) => l.enabled = on,
            None => *linear = Some(trino_scene::LinearLightDef::default()),
        }
    }
    let Some(l) = linear.as_mut().filter(|l| l.enabled) else {
        return;
    };
    let given = (1.0 - light.ambient).max(0.0);
    theme::prop(ui, "Sun", |ui| {
        let mut own = l.sun.is_some();
        let r = ui
            .checkbox(&mut own, "")
            .on_hover_text("Its own strength; off: 1 − the Light section's ambient");
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, own, "Own sun strength")
        });
        if r.changed() {
            l.sun = own.then_some(given);
        }
        if let Some(s) = &mut l.sun {
            let r = ui.add(theme::slider(s, 0.0..=8.0));
            crate::panels::audio::name_slider(&r, "Linear sun");
        }
    });
    theme::prop(ui, "Ambient", |ui| {
        let kind = match l.ambient {
            LinearAmbientDef::Light => "The Light section's",
            LinearAmbientDef::Trilight { .. } => "Three colors",
            LinearAmbientDef::Sh(_) => "Harmonics",
        };
        egui::ComboBox::from_id_salt("linear-ambient")
            .selected_text(kind)
            .show_ui(ui, |ui| {
                let is_light = l.ambient == LinearAmbientDef::Light;
                if ui
                    .selectable_label(is_light, "The Light section's")
                    .clicked()
                {
                    l.ambient = LinearAmbientDef::Light;
                }
                let three = matches!(l.ambient, LinearAmbientDef::Trilight { .. });
                if ui.selectable_label(three, "Three colors").clicked() && !three {
                    let sky = light.ambient_color;
                    let ground = light.ground_color.unwrap_or(sky);
                    l.ambient = LinearAmbientDef::Trilight {
                        sky,
                        equator: core::array::from_fn(|i| {
                            ((sky[i] as u16 + ground[i] as u16) / 2) as u8
                        }),
                        ground,
                        intensity: light.ambient,
                    };
                }
                // Harmonics come from a file (nine colors are no form).
                if matches!(l.ambient, LinearAmbientDef::Sh(_)) {
                    let _ = ui.selectable_label(true, "Harmonics");
                }
            });
    });
    match &mut l.ambient {
        LinearAmbientDef::Trilight {
            sky,
            equator,
            ground,
            intensity,
        } => {
            theme::prop(ui, "Sky", |ui| theme::color_rgb(ui, sky));
            theme::prop(ui, "Equator", |ui| theme::color_rgb(ui, equator));
            theme::prop(ui, "Ground", |ui| theme::color_rgb(ui, ground));
            theme::prop(ui, "Intensity", |ui| {
                let r = ui.add(theme::slider(intensity, 0.0..=4.0));
                crate::panels::audio::name_slider(&r, "Linear ambient intensity");
            });
        }
        LinearAmbientDef::Sh(_) => {
            ui.add(
                egui::Label::new(
                    RichText::new("Nine colors, edited in the scene file")
                        .size(12.0)
                        .color(c::TEXT_FAINT),
                )
                .wrap(),
            );
        }
        LinearAmbientDef::Light => {}
    }
    theme::prop(ui, "Falloff", |ui| {
        let name = |k: LocalFalloffDef| match k {
            LocalFalloffDef::Smooth => "Smooth (every tier's)",
            LocalFalloffDef::InverseSquare => "Inverse square",
        };
        egui::ComboBox::from_id_salt("linear-falloff")
            .selected_text(name(l.falloff))
            .show_ui(ui, |ui| {
                for k in [LocalFalloffDef::Smooth, LocalFalloffDef::InverseSquare] {
                    ui.selectable_value(&mut l.falloff, k, name(k));
                }
            })
            .response
            .on_hover_text("How local lights fade with distance");
    });
    theme::prop(ui, "Diffuse", |ui| {
        ui.add(theme::slider(&mut l.diffuse, 0.0..=1.0))
            .on_hover_text("Multiplies every surface's color");
    });
    theme::prop(ui, "Shadow", |ui| {
        let r = ui.add(theme::slider(&mut l.shadow_strength, 0.0..=1.0));
        crate::panels::audio::name_slider(&r, "Linear shadow strength");
        r.on_hover_text("How much of the sun its shadow takes (needs Shadows on)");
    });
    theme::prop(ui, "Reflection", |ui| {
        let r = ui.add(theme::slider(&mut l.reflection, 0.0..=2.0));
        crate::panels::audio::name_slider(&r, "Linear reflection");
        r.on_hover_text(
            "How strongly surfaces mirror their surroundings: metals in their color, \
             the rest at grazing angles, by each material's gloss. 0: off",
        );
    });
    if l.reflection > 0.0 {
        linear_surroundings(ui, l, light);
        theme::prop(ui, "Rim", |ui| {
            let r = ui.add(theme::slider(&mut l.grazing, 0.0..=1.0));
            crate::panels::audio::name_slider(&r, "Linear reflection rim");
            r.on_hover_text(
                "0: the engine's own curve. 1: a stronger reflection on faces seen \
                 edge-on, as measured on a reference renderer",
            );
        });
    }
    theme::prop(ui, "Metal shine", |ui| {
        let r = ui.add(theme::slider(&mut l.metal_shine, 0.0..=1.0));
        crate::panels::audio::name_slider(&r, "Linear metal shine");
        r.on_hover_text(
            "0: the engine's own highlights on metals. 1: those of the glTF model, \
             in the metal's own strength",
        );
    });
    if ui.small_button("Reset to defaults").clicked() {
        *l = trino_scene::LinearLightDef::default();
    }
}

/// What the linear-light tier's surfaces mirror (ADR 0069).
fn linear_surroundings(
    ui: &mut egui::Ui,
    l: &mut trino_scene::LinearLightDef,
    light: &trino_scene::LightDef,
) {
    use trino_scene::{LinearAmbientDef, LinearSurroundingsDef};
    let own = matches!(l.surroundings, LinearSurroundingsDef::Gradient { .. });
    theme::prop(ui, "Mirrors", |ui| {
        let kind = |own| if own { "Its own colors" } else { "The ambient" };
        egui::ComboBox::from_id_salt("linear-surroundings")
            .selected_text(kind(own))
            .show_ui(ui, |ui| {
                if ui.selectable_label(!own, kind(false)).clicked() {
                    l.surroundings = LinearSurroundingsDef::Ambient;
                }
                if ui.selectable_label(own, kind(true)).clicked() && !own {
                    // From the ambient's three colors, or the light's one.
                    let c = light.ambient_color;
                    let (sky, horizon, ground, intensity) = match l.ambient {
                        LinearAmbientDef::Trilight {
                            sky,
                            equator,
                            ground,
                            intensity,
                        } => (sky, equator, ground, intensity),
                        _ => (c, c, light.ground_color.unwrap_or(c), light.ambient),
                    };
                    l.surroundings = LinearSurroundingsDef::Gradient {
                        sky,
                        horizon,
                        ground,
                        intensity,
                    };
                }
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Linear surroundings")
            });
    });
    if let LinearSurroundingsDef::Gradient {
        sky,
        horizon,
        ground,
        intensity,
    } = &mut l.surroundings
    {
        theme::prop(ui, "Above", |ui| theme::color_rgb(ui, sky));
        theme::prop(ui, "Horizon", |ui| theme::color_rgb(ui, horizon));
        theme::prop(ui, "Below", |ui| theme::color_rgb(ui, ground));
        theme::prop(ui, "Brightness", |ui| {
            let r = ui.add(theme::slider(intensity, 0.0..=4.0));
            crate::panels::audio::name_slider(&r, "Linear surroundings brightness");
        });
    }
}

/// The closest the fog's two distances may be, meters.
const FOG_GAP: f32 = 0.1;

/// After an edit of the fog's start: `0 <= near <= far - FOG_GAP` (a NaN
/// becomes 0). The engine's fog divides by `far - near`.
pub(crate) fn clamp_fog_near(f: &mut trino_scene::FogDef) {
    if f.near.is_nan() {
        f.near = 0.0;
    }
    f.near = trino_core::math::clamp_or(f.near, 0.0, (f.far - FOG_GAP).max(0.0)).max(0.0);
}

/// After an edit of the fog's end: `far >= near + FOG_GAP` (a NaN too).
pub(crate) fn clamp_fog_far(f: &mut trino_scene::FogDef) {
    if f.far.is_nan() {
        f.far = f.near.max(0.0) + FOG_GAP;
    }
    f.far = f.far.max(f.near.max(0.0) + FOG_GAP);
}

/// Scene settings › Asset groups (issue #56): the groups the scene
/// `requires` (boot always), the cells' own, what `cargo xtask assets
/// check` finds, and each console tier's share with them all loaded.
fn asset_groups(app: &mut App, ui: &mut egui::Ui) {
    if app.doc.is_prefab() {
        return;
    }
    let top = ui.cursor().min;
    let names = app.groups.names.clone();
    let problems = app.groups.scene_problems(ui.ctx(), &app.doc, &app.lib);
    let plans = app
        .groups
        .plans(ui.ctx(), &app.project.assets_dir(), app.project.generation)
        .and_then(|p| p.as_ref().ok())
        .cloned();
    let census = app.census();
    let scene = &mut app.doc.scene;
    let open_memory = theme::component(
        ui,
        "env-groups",
        icon::STACK,
        c::TEXT,
        "Asset groups",
        |ui| {
            theme::prop(ui, "Requires", |ui| {
                let boot = trino_asset_pipeline::groups::BOOT;
                if let Some(next) =
                    crate::groups::toggles(ui, "requires", &names, &scene.requires, &[boot])
                {
                    *scene.requires_mut() = next;
                }
            });
            let cells = &census.cell_groups;
            if !cells.is_empty() {
                for (cell, groups) in cells {
                    ui.label(
                        RichText::new(format!(
                            "{}  {cell} streams {}",
                            icon::CUBE_TRANSPARENT,
                            groups.join(", ")
                        ))
                        .size(11.5)
                        .color(c::TEXT_WEAK),
                    );
                }
            }
            for p in &problems {
                ui.label(
                    RichText::new(format!("{} {p}", icon::WARNING))
                        .size(11.5)
                        .color(c::WARN),
                );
            }
            let refs: Vec<&str> = census.groups.iter().map(String::as_str).collect();
            if let Some(plans) = &plans {
                ui.horizontal_wrapped(|ui| {
                    // Rows as tall as the text when the tiers wrap.
                    ui.spacing_mut().interact_size.y = 16.0;
                    for plan in plans {
                        let used = plan.resident(&refs);
                        let pct = used * 100 / plan.budget().max(1);
                        let color = if used > plan.budget() {
                            c::ERROR
                        } else {
                            c::TEXT_WEAK
                        };
                        // One unit per tier: wraps between tiers only.
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{} {} {pct}%",
                                    trino_asset_pipeline::memory::platform_label(plan.platform),
                                    plan.tier.key()
                                ))
                                .size(11.5)
                                .color(color),
                            )
                            .wrap_mode(egui::TextWrapMode::Extend),
                        )
                        .on_hover_text(format!(
                            "{} of {} for assets",
                            trino_asset_pipeline::memory::show_bytes(used),
                            trino_asset_pipeline::memory::show_bytes(plan.budget())
                        ));
                    }
                });
            }
            ui.button(format!("{}  Memory tab", icon::MEMORY)).clicked()
        },
    );
    if open_memory == Some(true) {
        app.cmds.push(Cmd::FocusTab(crate::app::Tab::Memory));
    }
    if app.inspect_focus.as_deref() == Some("groups") {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(top, Vec2::new(1.0, 1.0)),
            Some(egui::Align::TOP),
        );
    }
}

/// The Model component's "Render path" row: per platform, whether the
/// entity's draw runs on the hardware path (PC GPU T&L, N64 RSP, 3DS
/// PICA200), on the CPU T&L (with the rule it failed, on hover and below)
/// or as an impostor, from the scene camera.
fn render_path_row(
    ui: &mut egui::Ui,
    paths: &[(
        &str,
        trino_scene::Target,
        Option<trino_scene::budget::RenderPath>,
    ); 4],
) {
    use trino_scene::budget::RenderPath;
    let faint = |text: String| RichText::new(text).size(11.5).color(c::TEXT_FAINT);
    // Indented like the tris line, within the Inspector's width (a
    // `vertical` in a `horizontal` would grow it instead of wrapping).
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 64,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.label(faint("Render path".into()));
            // Wrapped, never squeezed: four pills don't fit a 960 px window's
            // Inspector on one line.
            ui.horizontal_wrapped(|ui| {
                for (name, target, path) in paths {
                    let (text, fg) = match path {
                        Some(RenderPath::Hardware) => (
                            format!("{name} {}", RenderPath::hardware_name(*target)),
                            c::OK,
                        ),
                        Some(RenderPath::Cpu(_)) => (format!("{name} CPU"), c::WARN),
                        Some(RenderPath::Impostor) => (format!("{name} impostor"), c::TEXT_WEAK),
                        None => (format!("{name} not drawn"), c::TEXT_FAINT),
                    };
                    // A button-shaped pill: its size is known before it is
                    // placed, so the wrapped row can move it to the next line.
                    let pill = ui.add(
                        egui::Button::new(RichText::new(text).size(11.5).color(fg))
                            .fill(c::BG3)
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(99.0)
                            .sense(egui::Sense::hover()),
                    );
                    match path {
                        Some(p) => pill.on_hover_text(p.text(*target)),
                        None => pill.on_hover_text(
                            "Culled, hidden on this platform or outside the scene camera",
                        ),
                    };
                }
            });
            // Why each CPU platform misses its hardware path, a line each.
            for (name, _, path) in paths {
                if let Some(RenderPath::Cpu(reason)) = path {
                    ui.add(egui::Label::new(faint(format!("{name}: {reason}"))).truncate());
                }
            }
        });
}

/// One reason a platform's hardware path rejects draws, as a collapsed
/// line that opens on the entities it holds back; clicking one selects it
/// (`picked`, a draw name). `open`: start opened (the PC's reasons under the
/// `TRINO_EDITOR_INSPECT=budget` hook, for screenshots).
fn reason_list(
    ui: &mut egui::Ui,
    picked: &mut Option<String>,
    budget: &trino_scene::budget::FrameBudget,
    prefix: &str,
    label: &str,
    n: u32,
    open: bool,
) {
    egui::CollapsingHeader::new(
        RichText::new(format!("{prefix}: {n} × {label}"))
            .size(12.0)
            .color(c::TEXT_FAINT),
    )
    .id_salt(("budget-reason", prefix, label))
    .default_open(open)
    .show(ui, |ui| {
        theme::rows(ui, budget.off_path(label), |ui, name| {
            let r = ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{} {name}", icon::CROSSHAIR))
                            .size(12.0)
                            .color(c::TEXT_WEAK),
                    )
                    .frame(false)
                    .truncate(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Select it");
            if r.clicked() {
                *picked = Some(name.to_string());
            }
            r
        });
    });
}

/// The project's texture memory per platform (every sprite and font
/// atlas: a console loads them all at boot), measured like the bake on a
/// worker: the PC's VRAM with what BCn saves, the 3DS's share of its
/// texture memory, the N64's largest TMEM load.
fn texture_memory(
    ui: &mut egui::Ui,
    textures: &mut crate::textures::Textures,
    project: &crate::project::Project,
) {
    use crate::textures::bytes;
    let line = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate())
    };
    let key = crate::textures::key(&project.manifest_path(), project.generation);
    let Some(t) = textures.totals(ui.ctx(), &project.assets_dir(), key) else {
        line(ui, "Textures: measuring…".into(), c::TEXT_FAINT);
        return;
    };
    let saved = 100.0 - t.pc_bytes as f64 * 100.0 / t.pc_rgba8.max(1) as f64;
    line(
        ui,
        format!(
            "Textures PC {} VRAM (−{saved:.0}% vs RGBA8)",
            bytes(t.pc_bytes)
        ),
        c::TEXT_WEAK,
    )
    .on_hover_text(format!(
        "{} textures: {} as RGBA8, {} with their PC formats",
        t.textures,
        bytes(t.pc_rgba8),
        bytes(t.pc_bytes)
    ));
    let pct = t.n3ds_bytes as f64 * 100.0 / t.n3ds_budget.max(1) as f64;
    line(
        ui,
        format!(
            "Textures 3DS {} of {} ({pct:.1}%)",
            bytes(t.n3ds_bytes),
            bytes(t.n3ds_budget)
        ),
        if pct > 100.0 {
            c::ERROR
        } else if pct > 75.0 {
            c::WARN
        } else {
            c::TEXT_WEAK
        },
    );
    if let Some((logical, b)) = &t.n64_max {
        line(
            ui,
            format!("N64 largest TMEM load {b} / 4096 ({logical})"),
            if *b > 4096 { c::WARN } else { c::TEXT_WEAK },
        )
        .on_hover_text(format!(
            "{logical}: {b} bytes. A 3D draw loads its whole texture into the 4 KB TMEM; \
             2D blits tile"
        ));
    }
    let web_pct = t.web_vram as f64 * 100.0 / t.web_budget.max(1) as f64;
    line(
        ui,
        format!(
            "Textures Web {} download · {} VRAM",
            bytes(t.web_download),
            bytes(t.web_vram)
        ),
        if web_pct > 100.0 {
            c::ERROR
        } else {
            c::TEXT_WEAK
        },
    )
    .on_hover_text(format!(
        "{} textures as KTX2 (Basis Universal) or RGBA8: what a browser downloads, and \
         its GPU memory once transcoded ({web_pct:.2}% of the Web's {})",
        t.textures,
        bytes(t.web_budget)
    ));
    let failing: usize = t.errors.iter().sum();
    if failing > 0 {
        line(
            ui,
            format!(
                "{failing} texture bakes fail (PC {}, N64 {}, 3DS {}, Web {}): cargo xtask \
                 texture report",
                t.errors[0], t.errors[1], t.errors[2], t.errors[3]
            ),
            c::ERROR,
        );
    }
}

/// The scene's frame per console: the N64's CPU and RSP time with every
/// reason a draw misses the RSP, the 3DS's triangles, and each draw sent
/// for nothing (`cargo xtask scene budget` prints the same). Returns the
/// name of an unseen draw the user clicked.
/// The scene's screen-space ambient occlusion (`Environment::ao`): what
/// the PC draws live; the consoles use the AO baked into each model (the
/// model inspector's "Ambient occlusion (baked)").
pub(crate) fn ambient_occlusion(
    ui: &mut egui::Ui,
    ao: &mut Option<trino_scene::AmbientOcclusionDef>,
) {
    use trino_scene::AoQualityDef;
    let mut on = ao.is_some_and(|a| a.enabled);
    if ui
        .checkbox(&mut on, "Screen-space AO (PC)")
        .on_hover_text(
            "Darkens creases and where models meet, live on the PC. The N64 and 3DS \
             can't afford it: bake AO into their models (Assets › model › Ambient \
             occlusion).",
        )
        .changed()
    {
        // Keep the tuning when turning it off.
        match ao {
            Some(a) => a.enabled = on,
            None => *ao = Some(trino_scene::AmbientOcclusionDef::default()),
        }
    }
    let Some(a) = ao.as_mut().filter(|a| a.enabled) else {
        return;
    };
    theme::prop(ui, "Radius", |ui| {
        let r = ui.add(
            theme::slider(&mut a.radius, 0.005..=4.0)
                .logarithmic(true)
                .suffix(" m"),
        );
        crate::panels::audio::name_slider(&r, "AO radius");
        r.on_hover_text("How far around a point occluders count");
    });
    theme::prop(ui, "Intensity", |ui| {
        ui.add(theme::slider(&mut a.intensity, 0.0..=2.0));
    });
    theme::prop(ui, "Bias", |ui| {
        ui.add(
            theme::slider(&mut a.bias, 0.0..=0.25)
                .suffix(" m")
                .max_decimals(3),
        )
        .on_hover_text("Raise it if flat or curved surfaces shadow themselves");
    });
    theme::prop(ui, "Quality", |ui| {
        let name = |q: AoQualityDef| match q {
            AoQualityDef::Low => "Low (8 samples)",
            AoQualityDef::Medium => "Medium (16 samples)",
            AoQualityDef::High => "High (32 samples)",
        };
        egui::ComboBox::from_id_salt("ao-quality")
            .selected_text(name(a.quality))
            .show_ui(ui, |ui| {
                for q in [AoQualityDef::Low, AoQualityDef::Medium, AoQualityDef::High] {
                    ui.selectable_value(&mut a.quality, q, name(q));
                }
            });
    });
    if ui.small_button("Reset to defaults").clicked() {
        *a = trino_scene::AmbientOcclusionDef::default();
    }
}

/// Scene settings › Shadows (ADR 0025): one setting for every platform,
/// each drawing it at its tier (the N64 blobs, the 3DS projects shapes,
/// the PC and the Web a shadow map). The lines under it are what each
/// tier draws from the scene camera.
pub(crate) fn scene_shadows(
    ui: &mut egui::Ui,
    shadows: &mut Option<trino_scene::ShadowsDef>,
    budgets: Option<&crate::budget::Budgets>,
) {
    use trino_scene::ShadowTierDef;
    let mut on = shadows.is_some_and(|s| s.enabled);
    if ui
        .checkbox(&mut on, "Shadows (every platform)")
        .on_hover_text(
            "Entities with a Shadow component cast onto the receivers: a blob on \
             the N64, the shape projected on the 3DS, a shadow map on the PC and \
             the Web. Preview a tier with the Scene view's profile.",
        )
        .changed()
    {
        // Keep the tuning when turning them off.
        match shadows {
            Some(s) => s.enabled = on,
            None => *shadows = Some(trino_scene::ShadowsDef::default()),
        }
    }
    let Some(s) = shadows.as_mut().filter(|s| s.enabled) else {
        return;
    };
    theme::prop(ui, "Best tier", |ui| {
        let name = |t: ShadowTierDef| match t {
            ShadowTierDef::None => "None",
            ShadowTierDef::Blob => "Blob (the N64's look everywhere)",
            ShadowTierDef::Planar => "Planar (no shadow map)",
            ShadowTierDef::Map => "Map (each platform's best)",
        };
        egui::ComboBox::from_id_salt("shadow-tier")
            .selected_text(name(s.tier_max))
            .show_ui(ui, |ui| {
                for t in ShadowTierDef::ALL {
                    ui.selectable_value(&mut s.tier_max, t, name(t));
                }
            });
    });
    theme::prop(ui, "Distance", |ui| {
        ui.add(
            theme::slider(&mut s.distance, 1.0..=1000.0)
                .logarithmic(true)
                .suffix(" m"),
        )
        .on_hover_text("How far from the camera shadows reach");
    });
    theme::prop(ui, "Softness", |ui| {
        ui.add(theme::slider(&mut s.softness, 0..=255))
            .on_hover_text("The blob's falloff and the shadow map's filter radius");
    });
    // Contact hardening and the height fade (ADR 0025 §12; 0 = off, the
    // even filter and the old fade).
    theme::prop(ui, "Soft growth", |ui| {
        ui.add(theme::slider(
            &mut s.soft_growth,
            0.0..=trino_core::shadow::ShadowSettings::MAX_SOFT_GROWTH,
        ))
        .on_hover_text(
            "Contact hardening (map tier): how much wider the soft edge grows per meter \
             between caster and receiver; the light's apparent size, so it holds at any \
             scale. 0 keeps an even filter. Blobs and planar shadows ignore it.",
        );
    });
    theme::prop(ui, "Fade height", |ui| {
        ui.add(
            theme::drag(&mut s.fade_distance)
                .speed(0.05)
                .range(0.0..=1000.0)
                .suffix(" m"),
        )
        .on_hover_text(
            "How far above its receiver a shadow has faded out completely, meters \
                 (scale it as you do Distance). 0 keeps the default: a blob fades over \
                 4 x its radius + 1 m, the map never.",
        );
    });
    theme::prop(ui, "Normal bias", |ui| {
        ui.add(theme::slider(
            &mut s.normal_bias,
            0.0..=trino_core::shadow::ShadowSettings::MAX_NORMAL_BIAS,
        ))
        .on_hover_text(
            "Pulls casters in along their normals, in shadow map texels (map tier): \
             thin posts cast narrower shadows. Past their radius they turn inside out. \
             0 keeps them whole.",
        );
    });
    // What a shadowed surface blends toward; alpha is the strength.
    theme::prop(ui, "Color", |ui| theme::color_rgba(ui, &mut s.color));
    theme::prop(ui, "Map size", |ui| {
        let name = |n: u16| match n {
            0 => "Quality preset's".to_string(),
            n => format!("{n} × {n}"),
        };
        egui::ComboBox::from_id_salt("shadow-map-size")
            .selected_text(name(s.map_size))
            .show_ui(ui, |ui| {
                for n in [0, 256, 512, 1024, 2048, 4096] {
                    ui.selectable_value(&mut s.map_size, n, name(n));
                }
            });
    });
    if ui.small_button("Reset to defaults").clicked() {
        *s = trino_scene::ShadowsDef::default();
    }
    let Some(budgets) = budgets else {
        return;
    };
    let [n64, n3ds, pc, ..] = budgets;
    for (b, label) in [(n64, "N64"), (n3ds, "3DS"), (pc, "PC")] {
        let Some(line) = trino_scene::budget::shadow_line(b) else {
            continue;
        };
        let color = if b.shadows.over_budget > 0 {
            c::WARN
        } else {
            c::TEXT_WEAK
        };
        ui.add(
            egui::Label::new(
                RichText::new(format!("{label} {line}"))
                    .size(12.0)
                    .color(color),
            )
            .wrap(),
        );
    }
}

/// Scene settings › Stereo 3D (issue #63): the 3DS top screen drawn once
/// per eye while its 3D slider is up (`environment.stereo`); every other
/// platform draws one picture. The Game view previews it on the 3DS (its
/// Stereo menu), the Scene view shows the convergence plane, and the line
/// under it is the 3DS frame with both eyes.
pub(crate) fn scene_stereo(
    ui: &mut egui::Ui,
    stereo: &mut Option<trino_scene::StereoDef>,
    budgets: Option<&crate::budget::Budgets>,
) {
    use trino_scene::StereoPolicyDef;
    let mut on = stereo.is_some_and(|s| s.enabled);
    if ui
        .checkbox(&mut on, "Stereo 3D (3DS top screen)")
        .on_hover_text(
            "The 3DS draws the top screen once per eye while its 3D slider is up, \
             through an off-axis projection; every other platform is mono. The \
             Game view's Stereo menu previews it on the 3DS.",
        )
        .changed()
    {
        // Keep the tuning when turning it off.
        match stereo {
            Some(s) => s.enabled = on,
            None => *stereo = Some(trino_scene::StereoDef::default()),
        }
    }
    let Some(s) = stereo.as_mut().filter(|s| s.enabled) else {
        return;
    };
    theme::prop(ui, "Separation", |ui| {
        ui.add(
            theme::drag(&mut s.max_separation)
                .speed(0.005)
                .range(0.0..=10.0)
                .suffix(" m"),
        )
        .on_hover_text("The eyes' distance at the full 3D slider (the slider scales it)");
    });
    theme::prop(ui, "Convergence", |ui| {
        let r = ui.add(
            theme::drag(&mut s.convergence)
                .speed(0.05)
                .range(0.05..=1000.0)
                .suffix(" m"),
        );
        crate::panels::audio::name_slider(&r, "Stereo convergence");
        r.on_hover_text(
            "The depth with zero parallax (the screen's plane, the Scene view's \
             convergence plane): nearer pops out, farther sinks in",
        );
    });
    theme::prop(ui, "Policy", |ui| {
        let name = |p: StereoPolicyDef| match p {
            StereoPolicyDef::Auto => "Auto (one eye past the budget)",
            StereoPolicyDef::Always => "Always two eyes",
        };
        egui::ComboBox::from_id_salt("stereo-policy")
            .selected_text(name(s.policy))
            .show_ui(ui, |ui| {
                for p in [StereoPolicyDef::Auto, StereoPolicyDef::Always] {
                    ui.selectable_value(&mut s.policy, p, name(p));
                }
            });
    });
    if s.policy == StereoPolicyDef::Auto {
        theme::prop(ui, "Budget", |ui| {
            ui.add(
                theme::drag(&mut s.budget_us)
                    .speed(100.0)
                    .range(1_000..=100_000)
                    .suffix(" µs"),
            )
            .on_hover_text("The frame time stereo frames hold to (16 667 = 60 fps)");
        });
    }
    if ui.small_button("Reset to defaults").clicked() {
        *s = trino_scene::StereoDef::default();
    }
    let Some(budgets) = budgets else {
        return;
    };
    let [_, n3ds, ..] = budgets;
    if let Some(line) = trino_scene::budget::stereo_line(n3ds) {
        ui.add(
            egui::Label::new(
                RichText::new(format!("3DS {line}"))
                    .size(12.0)
                    .color(c::TEXT_WEAK),
            )
            .wrap(),
        );
    }
}

/// Scene settings › Post-processing (issue #64): exposure, the tonemap,
/// bloom, a grading LUT, vignette and grain (`environment.post`). The PC
/// and the Web run the stack; the consoles get the LUT baked into their
/// colors (`bake_grading` on the scene's manifest entry, `grading` on its
/// models) and Glow components for bloom. The Scene view's View ›
/// Post-processing shows it off, forced on or the bloom alone; the Game
/// view on a console shows the baked grading.
pub(crate) fn scene_post(
    ui: &mut egui::Ui,
    post: &mut Option<trino_scene::PostDef>,
    luts: &[String],
) {
    use trino_scene::{BloomDef, TonemapDef};
    let mut on = post.as_ref().is_some_and(|p| p.enabled);
    if ui
        .checkbox(&mut on, "Post stack (PC and Web)")
        .on_hover_text(
            "The 3D drawn in HDR, then exposure, a tonemap, bloom, a grading LUT, \
             vignette and grain; the HUD after the last 3D draw is untouched. The \
             consoles bake the grading into their colors and draw Glow halos.",
        )
        .changed()
    {
        match post {
            Some(p) => p.enabled = on,
            None => *post = Some(trino_scene::PostDef::default()),
        }
    }
    let Some(p) = post.as_mut().filter(|p| p.enabled) else {
        return;
    };
    theme::prop(ui, "Exposure", |ui| {
        let r = ui.add(
            theme::drag(&mut p.exposure)
                .speed(0.02)
                .range(0.01..=16.0)
                .suffix("×"),
        );
        crate::panels::audio::name_slider(&r, "Post exposure");
        r.on_hover_text("Multiplies linear light before the tonemap (2 = one stop brighter)");
    });
    theme::prop(ui, "Tonemap", |ui| {
        let name = |t: TonemapDef| match t {
            TonemapDef::None => "None (clamp)",
            TonemapDef::Reinhard => "Reinhard",
            TonemapDef::Aces => "ACES (filmic)",
            TonemapDef::AgX => "AgX",
            TonemapDef::Neutral => "Neutral (Khronos PBR)",
        };
        egui::ComboBox::from_id_salt("post-tonemap")
            .selected_text(name(p.tonemap))
            .show_ui(ui, |ui| {
                for t in TonemapDef::ALL {
                    ui.selectable_value(&mut p.tonemap, t, name(t));
                }
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Post tonemap")
            });
    });
    let mut bloom = p.bloom.is_some();
    if ui
        .checkbox(&mut bloom, "Bloom")
        .on_hover_text("Light spilling around the brightest pixels (Glow halos on the consoles)")
        .changed()
    {
        p.bloom = bloom.then(BloomDef::default);
    }
    if let Some(b) = &mut p.bloom {
        theme::prop(ui, "Threshold", |ui| {
            ui.add(theme::slider(&mut b.threshold, 0.0..=4.0))
                .on_hover_text(
                    "Linear brightness where it reaches full strength (0.8: an unlit white glows)",
                );
        });
        theme::prop(ui, "Intensity", |ui| {
            ui.add(theme::slider(&mut b.intensity, 0.0..=4.0));
        });
        theme::prop(ui, "Radius", |ui| {
            ui.add(theme::slider(&mut b.radius, 0.0..=1.0));
        });
    }
    theme::prop(ui, "Grading", |ui| {
        let current = p.grading.clone().unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("post-grading")
            .selected_text(&current)
            .show_ui(ui, |ui| {
                if ui.selectable_label(p.grading.is_none(), "None").clicked() {
                    p.grading = None;
                }
                for l in luts {
                    if ui
                        .selectable_label(p.grading.as_ref() == Some(l), l)
                        .clicked()
                    {
                        p.grading = Some(l.clone());
                    }
                }
            })
            .response
            .on_hover_text(
                "A `[luts.*]` asset (a strip PNG or a .cube; `cargo xtask lut neutral` \
                 writes one to edit). Name it in models' `grading` and the scene's \
                 `bake_grading` for the consoles.",
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Post grading")
            });
    });
    // Bongo-Kart #181: a second LUT the grading mixes toward (the PC and
    // the Web; the consoles' bake grades by the first).
    theme::prop(ui, "Mix to", |ui| {
        let current = p.grading_to.clone().unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("post-grading-to")
            .selected_text(&current)
            .show_ui(ui, |ui| {
                if ui.selectable_label(p.grading_to.is_none(), "None").clicked() {
                    p.grading_to = None;
                }
                for l in luts {
                    if ui
                        .selectable_label(p.grading_to.as_ref() == Some(l), l)
                        .clicked()
                    {
                        p.grading_to = Some(l.clone());
                    }
                }
            })
            .response
            .on_hover_text(
                "A second LUT: the picture graded through both, mixed by the weight                  below (a time of day or a weather between two looks). PC and Web.",
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Post grading mix")
            });
    });
    if p.grading_to.is_some() {
        theme::prop(ui, "Mix", |ui| {
            ui.add(theme::slider(&mut p.grading_mix, 0.0..=1.0));
        });
    }
    theme::prop(ui, "Vignette", |ui| {
        ui.add(theme::slider(&mut p.vignette, 0.0..=1.0));
    });
    theme::prop(ui, "Grain", |ui| {
        ui.add(theme::slider(&mut p.grain, 0.0..=1.0));
    });
    theme::prop(ui, "Precision", |ui| {
        egui::ComboBox::from_id_salt("post-precision")
            .selected_text(p.precision.label())
            .show_ui(ui, |ui| {
                for v in trino_scene::PrecisionDef::ALL {
                    ui.selectable_value(&mut p.precision, v, v.label());
                }
            })
            .response
            .on_hover_text(
                "Bits a pixel of the 3D takes under the stack (PC and Web). 32 bits halve \
                 its memory traffic, most of a frame's cost on an integrated GPU; slow \
                 gradients can show steps, which a little grain hides.",
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Post precision")
            });
    });
    if ui.small_button("Reset to defaults").clicked() {
        *p = trino_scene::PostDef::default();
    }
}

/// An entity's Animation graph component (issue #65): which graph, its
/// start state, the parameters it starts with, root motion. Returns true
/// to remove it.
fn anim_graph_component(
    ui: &mut egui::Ui,
    gc: &mut trino_scene::AnimGraphComponent,
    graphs: &[(String, trino_scene::anim::AnimGraphDef)],
    model: Option<&str>,
) -> bool {
    use trino_scene::anim::ParamDef;
    let def = graphs
        .iter()
        .find(|(n, _)| trino_scene::anim::blob_path(n) == gc.graph)
        .map(|(_, d)| d.clone());
    theme::prop(ui, "Graph", |ui| {
        let w = ui.available_width();
        theme::fixed_width(ui, w, |ui| {
            egui::ComboBox::from_id_salt("anim-graph-graph")
                .selected_text(&gc.graph)
                .width(w)
                .truncate()
                .show_ui(ui, |ui| {
                    for (n, d) in graphs {
                        let path = trino_scene::anim::blob_path(n);
                        let fits = model.is_none_or(|m| d.model_path() == m);
                        if ui
                            .add_enabled(fits, egui::Button::selectable(gc.graph == path, &path))
                            .clicked()
                        {
                            gc.graph = path;
                            gc.state = None;
                            gc.params.clear();
                        }
                    }
                })
                .response
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Entity graph")
                });
        });
    });
    let Some(def) = def else {
        ui.label(
            RichText::new(format!("{} no such graph under assets/anim", icon::WARNING))
                .color(c::WARN),
        );
        return ui.small_button(format!("{} Remove", icon::TRASH)).clicked();
    };
    if model.is_some_and(|m| m != def.model_path()) {
        ui.label(
            RichText::new(format!(
                "{} it animates {}",
                icon::WARNING,
                def.model_path()
            ))
            .color(c::WARN),
        );
    }
    theme::prop(ui, "Start", |ui| {
        let w = ui.available_width();
        let shown = gc.state.clone().unwrap_or_else(|| "the graph's".into());
        theme::fixed_width(ui, w, |ui| {
            egui::ComboBox::from_id_salt("anim-graph-state")
                .selected_text(shown)
                .width(w)
                .truncate()
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(gc.state.is_none(), "the graph's")
                        .clicked()
                    {
                        gc.state = None;
                    }
                    for (n, _) in &def.states {
                        if ui
                            .selectable_label(gc.state.as_deref() == Some(n), n)
                            .clicked()
                        {
                            gc.state = Some(n.clone());
                        }
                    }
                })
                .response
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Start state")
                });
        });
    });
    for (name, p) in &def.params {
        match p {
            ParamDef::Float(d) => {
                let mut v = gc.params.get(name).copied().unwrap_or(*d);
                theme::prop(ui, name, |ui| {
                    if ui.add(theme::drag(&mut v).speed(0.01)).changed() {
                        gc.params.insert(name.clone(), v);
                    }
                });
            }
            ParamDef::Bool(d) => {
                let mut on = gc.params.get(name).map_or(*d, |v| *v != 0.0);
                if ui.checkbox(&mut on, name.as_str()).changed() {
                    gc.params.insert(name.clone(), on as u8 as f32);
                }
            }
            ParamDef::Trigger => {}
        }
    }
    ui.checkbox(&mut gc.root_motion, "Root motion moves it")
        .on_hover_text("Play (the scene player) carries it by the graph's root motion");
    ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
}

/// A model's color slots (issue #96): for each slot its mesh uses (bits
/// `used`, `1 << slot`), the baked color, a semantic color of
/// `assets/palettes.ron` (shown as the simulation's `mode` sees it) or a
/// literal color. Writes `palette` of the scene's model component.
pub(crate) fn slot_colors(
    ui: &mut egui::Ui,
    m: &mut trino_scene::ModelComponent,
    used: u8,
    semantic: &[(String, trino_core::Color)],
    sim: &std::collections::BTreeMap<String, trino_core::Color>,
    mode: trino_core::access::CvdMode,
) {
    use trino_scene::{SlotColor, SlotColorDef};
    let slots: Vec<u8> = (1..=4u8).filter(|s| used & (1 << s) != 0).collect();
    // Slots the scene colors but the mesh doesn't use stay listed (so they
    // can be removed).
    let mut rows = slots.clone();
    for d in &m.palette {
        if !rows.contains(&d.slot) {
            rows.push(d.slot);
        }
    }
    rows.sort_unstable();
    if rows.is_empty() {
        return;
    }
    ui.label(
        RichText::new(format!("{}  Color slots", icon::PALETTE))
            .size(12.0)
            .color(c::TEXT_WEAK),
    );
    let swatch = |ui: &mut egui::Ui, col: trino_core::Color| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 3.0, egui::Color32::from_rgb(col.r, col.g, col.b));
    };
    for slot in rows {
        let at = m.palette.iter().position(|d| d.slot == slot);
        let current = at.map(|i| m.palette[i].color.clone());
        let label = match &current {
            None => "Baked".to_string(),
            Some(SlotColor::Rgb(_)) => "Color".to_string(),
            Some(SlotColor::Semantic(n)) => n.clone(),
        };
        let mut pick: Option<Option<SlotColor>> = None;
        theme::prop(ui, &format!("Slot {slot}"), |ui| {
            let w = (ui.available_width() - 60.0).max(80.0);
            theme::fixed_width(ui, w, |ui| {
                egui::ComboBox::from_id_salt(("slot-color", slot))
                    .selected_text(&label)
                    .width(w)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(current.is_none(), "Baked").clicked() {
                            pick = Some(None);
                        }
                        let is_rgb = matches!(current, Some(SlotColor::Rgb(_)));
                        // Clicking the chosen "Color" keeps the color it holds.
                        if ui.selectable_label(is_rgb, "Color").clicked() && !is_rgb {
                            pick = Some(Some(SlotColor::Rgb([255, 255, 255])));
                        }
                        for (n, _) in semantic {
                            let on = matches!(&current, Some(SlotColor::Semantic(x)) if x == n);
                            if ui.selectable_label(on, n).clicked() {
                                pick = Some(Some(SlotColor::Semantic(n.clone())));
                            }
                        }
                    })
                    .response
                    .widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::ComboBox,
                            true,
                            format!("Slot {slot} color"),
                        )
                    });
            });
            match current {
                Some(SlotColor::Semantic(n)) => match sim.get(&n) {
                    Some(c) => {
                        swatch(ui, *c);
                    }
                    None => {
                        ui.label(RichText::new(icon::WARNING).color(c::WARN))
                            .on_hover_text(format!("`{n}` is not in assets/palettes.ron"));
                    }
                },
                Some(SlotColor::Rgb(_)) => {
                    if let Some(i) = at
                        && let SlotColor::Rgb(rgb) = &mut m.palette[i].color
                    {
                        theme::color_rgb(ui, rgb);
                    }
                }
                None => {}
            }
        });
        if let Some(choice) = pick {
            match (choice, at) {
                (None, Some(i)) => {
                    m.palette.remove(i);
                }
                (Some(col), Some(i)) => m.palette[i].color = col,
                (Some(col), None) => m.palette.push(SlotColorDef { slot, color: col }),
                (None, None) => {}
            }
            m.palette.sort_by_key(|d| d.slot);
        }
        if !slots.contains(&slot) {
            ui.label(
                RichText::new(format!("{} the mesh has no slot {slot}", icon::WARNING))
                    .size(11.0)
                    .color(c::WARN),
            );
        }
    }
    if mode != trino_core::access::CvdMode::Off {
        ui.label(
            RichText::new(format!(
                "Showing {} (Accessibility › simulation)",
                mode.label()
            ))
            .size(11.0)
            .color(c::TEXT_FAINT),
        );
    }
}

/// An entity's Outline component (issue #96): a ring around its model
/// while the player's high contrast is on. Returns true to remove it.
fn outline_component(
    ui: &mut egui::Ui,
    o: &mut trino_scene::OutlineComponent,
    simulated: bool,
) -> bool {
    theme::prop(ui, "Color", |ui| theme::color_rgb(ui, &mut o.color));
    theme::prop(ui, "Width", |ui| {
        ui.add(
            theme::drag(&mut o.pixels)
                .speed(0.1)
                .range(0.5..=8.0)
                .suffix(" px"),
        )
        .on_hover_text("At the model's depth, in a 240-line picture's pixels");
    });
    theme::prop(ui, "Radius", |ui| {
        let mut auto = o.radius == 0.0;
        if ui.checkbox(&mut auto, "From the model").changed() {
            o.radius = if auto { 0.0 } else { 1.0 };
        }
        if !auto {
            ui.add(
                theme::drag(&mut o.radius)
                    .speed(0.02)
                    .range(0.01..=100.0)
                    .suffix(" m"),
            );
        }
    });
    if !simulated {
        ui.label(
            RichText::new("Shows in the views with Accessibility › high contrast simulated.")
                .size(11.0)
                .color(c::TEXT_FAINT),
        );
    }
    ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
}

/// An entity's Glow component (issue #64): a halo at its position, the
/// consoles' bloom. Returns true to remove it.
fn glow_component(ui: &mut egui::Ui, g: &mut trino_scene::GlowComponent) -> bool {
    use trino_scene::GlowModeDef;
    theme::prop(ui, "Radius", |ui| {
        ui.add(
            theme::drag(&mut g.radius)
                .speed(0.02)
                .range(0.0..=100.0)
                .suffix(" m"),
        );
    });
    theme::prop(ui, "Color", |ui| theme::color_rgba(ui, &mut g.color));
    theme::prop(ui, "Draws", |ui| {
        let name = |m: GlowModeDef| match m {
            GlowModeDef::Baked => "Where there is no bloom",
            GlowModeDef::Always => "Everywhere",
        };
        egui::ComboBox::from_id_salt("glow-mode")
            .selected_text(name(g.mode))
            .show_ui(ui, |ui| {
                for m in [GlowModeDef::Baked, GlowModeDef::Always] {
                    ui.selectable_value(&mut g.mode, m, name(m));
                }
            })
            .response
            .on_hover_text(
                "Where there is no bloom: the N64, the 3DS and the PC's console \
                 profiles (the PC and the Web bloom instead).",
            );
    });
    ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
}

/// An entity's Light component (issue #176). Returns true to remove it.
fn light_component(ui: &mut egui::Ui, l: &mut trino_scene::LightComponent) -> bool {
    use trino_scene::LightKindDef;
    theme::prop(ui, "Kind", |ui| {
        let spot = matches!(l.kind, LightKindDef::Spot { .. });
        egui::ComboBox::from_id_salt("light-kind")
            .selected_text(if spot { "Spot" } else { "Point" })
            .show_ui(ui, |ui| {
                if ui.selectable_label(!spot, "Point").clicked() {
                    l.kind = LightKindDef::Point;
                }
                if ui.selectable_label(spot, "Spot").clicked() && !spot {
                    l.kind = LightKindDef::SPOT;
                }
            });
    });
    theme::prop(ui, "Color", |ui| theme::color_rgb(ui, &mut l.color));
    let named = |r: egui::Response, name: &'static str| {
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
        r
    };
    theme::prop(ui, "Intensity", |ui| {
        let r = ui.add(theme::drag(&mut l.intensity).speed(0.02).range(0.0..=100.0));
        named(r, "Light intensity");
    });
    theme::prop(ui, "Reach", |ui| {
        let r = ui.add(
            theme::drag(&mut l.radius)
                .speed(0.05)
                .range(0.05..=1000.0)
                .suffix(" m"),
        );
        named(r, "Light reach").on_hover_text(
            "Where it reaches zero. The entity's scale does not change it; a short reach \
             keeps more draws off the consoles' CPU.",
        );
    });
    if let LightKindDef::Spot { inner, outer } = &mut l.kind {
        theme::prop(ui, "Cone", |ui| {
            let r = ui.add(
                theme::drag(outer)
                    .speed(0.25)
                    .range(1.0..=90.0)
                    .suffix("\u{b0}"),
            );
            // Only an edit of the cone moves the inner one: showing a file
            // that has them the other way round changes nothing.
            if r.changed() {
                *inner = inner.min(*outer);
            }
            named(r, "Spot outer angle")
                .on_hover_text("Half-angle where it ends. It shines along the blue axis (+Z)");
            let r = ui.add(
                theme::drag(inner)
                    .speed(0.25)
                    .range(0.0..=*outer)
                    .suffix("\u{b0}"),
            );
            named(r, "Spot inner angle").on_hover_text("Half-angle of its full strength");
        });
    }
    let mut casts = l.shadow.is_some();
    if ui
        .checkbox(&mut casts, "Casts a shadow")
        .on_hover_text(
            "On the PC and the Web, for the two most relevant lamps that ask, with Linear \
             Light on in the scene settings. The consoles draw none.",
        )
        .changed()
    {
        l.shadow = casts.then(trino_scene::LampShadowDef::default);
    }
    if let Some(s) = &mut l.shadow {
        theme::prop(ui, "Strength", |ui| {
            ui.add(theme::slider(&mut s.strength, 0.0..=1.0))
        });
        theme::prop(ui, "Softness", |ui| {
            ui.add(theme::slider(&mut s.softness, 0..=255))
        });
        theme::prop(ui, "Bias", |ui| {
            let d = theme::drag(&mut s.bias).speed(0.002).range(0.0..=1.0);
            ui.add(d.suffix(" m"))
        });
        theme::prop(ui, "Near", |ui| {
            let d = theme::drag(&mut s.near).speed(0.01).range(0.0..=100.0);
            ui.add(d.suffix(" m"))
                .on_hover_text("Nothing closer casts. 0: a 64th of the reach")
        });
    }
    for p in l.problems() {
        ui.label(RichText::new(p).size(11.5).color(c::WARN));
    }
    ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
}

/// The effect an entity plays (issue #339). True to remove it.
fn effect_component(
    ui: &mut egui::Ui,
    p: &mut trino_scene::ParticlesComponent,
    effects: &[String],
    cmds: &mut Vec<Cmd>,
) -> bool {
    theme::prop(ui, "Effect", |ui| {
        let r = egui::ComboBox::from_id_salt("particles-effect")
            .selected_text(&p.effect)
            .truncate()
            .show_ui(ui, |ui| {
                for name in effects {
                    if ui.selectable_label(p.effect == *name, name).clicked() {
                        p.effect = name.clone();
                    }
                }
            });
        let named = || egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Effect");
        r.response.widget_info(named);
    });
    ui.checkbox(&mut p.playing, "Starts playing").on_hover_text(
        "Off: it waits for the game to start it. The Scene view shows only what starts playing",
    );
    for problem in p.problems() {
        ui.label(RichText::new(problem).size(11.5).color(c::WARN));
    }
    let known = effects.contains(&p.effect);
    if !known {
        let text = format!("The project has no effect `{}`", p.effect);
        ui.label(RichText::new(text).size(11.5).color(c::WARN));
    }
    ui.horizontal(|ui| {
        let edit = egui::Button::new(format!("{} Edit effect", icon::PENCIL_SIMPLE)).small();
        if ui.add_enabled(known, edit).clicked() {
            let name = p.effect.strip_prefix("particles/").unwrap_or(&p.effect);
            cmds.push(Cmd::SelectAsset(AssetSel::Particles(name.into())));
        }
        ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
    })
    .inner
}

/// The camera of the entity at `path` (issue #339); `through`: the Scene view
/// looks through it. True to remove it.
fn camera_component(
    ui: &mut egui::Ui,
    view: &mut trino_scene::CameraComponent,
    path: &[usize],
    through: bool,
    cmds: &mut Vec<Cmd>,
) -> bool {
    use trino_core::Camera3;
    let named = |r: egui::Response, name: &'static str| {
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
        r
    };
    theme::prop(ui, "FOV", |ui| {
        let d = theme::drag(&mut view.fov).speed(0.25);
        let d = d.range(trino_scene::CameraComponent::FOV).suffix("\u{b0}");
        named(ui.add(d), "Camera field of view").on_hover_text("From the bottom to the top");
    });
    theme::prop(ui, "Near", |ui| {
        let d = theme::drag(&mut view.near).speed(0.005);
        let d = d
            .range(Camera3::NEAR_MIN..=Camera3::NEAR_MAX)
            .max_decimals(3)
            .suffix(" m");
        named(ui.add(d), "Camera near").on_hover_text("Nothing nearer is drawn");
    });
    theme::prop(ui, "Far", |ui| {
        let mut ends = view.far.is_some();
        let r = ui.add(egui::Checkbox::without_text(&mut ends));
        let on = ends;
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Camera has a far")
        });
        let r = r.on_hover_text(
            "Models wholly past it are not drawn. It cuts no model: fog hides the edge",
        );
        if r.changed() {
            view.far = ends.then_some(100.0);
        }
        match &mut view.far {
            Some(far) => {
                let d = theme::drag(far).speed(0.25).range(view.near..=100_000.0);
                named(ui.add(d.suffix(" m")), "Camera far");
            }
            None => {
                ui.label(RichText::new("no end").color(c::TEXT_FAINT));
            }
        }
    });
    for problem in view.problems() {
        ui.label(RichText::new(problem).size(11.5).color(c::WARN));
    }
    ui.horizontal_wrapped(|ui| {
        let (glyph, text) = match through {
            true => (icon::X, "Stop looking through"),
            false => (icon::EYE, "Look through"),
        };
        if ui.small_button(format!("{glyph} {text}")).clicked() {
            cmds.push(Cmd::LookThrough((!through).then(|| path.to_vec())));
        }
        if ui
            .small_button(format!("{} Align with view", icon::VIDEO_CAMERA))
            .on_hover_text("The entity goes where the Scene view is (Ctrl+Shift+F)")
            .clicked()
        {
            cmds.push(Cmd::AlignWithView);
        }
        ui.small_button(format!("{} Remove", icon::TRASH)).clicked()
    })
    .inner
}

/// What a collider's fields offer.
pub struct ColliderChoices<'a> {
    /// The models with a `collision` mesh.
    pub models: &'a [String],
    pub layers: &'a [String],
    /// The path the collider takes, and the matrix it takes it under.
    pub path: Option<(trino_core::physics::ColliderPath, trino_core::Mat34)>,
}

/// The fields of a collider: an entity's own, or the one an instance gives a
/// prefab's part. `scale` is the entity's.
pub fn collider_fields(
    ui: &mut egui::Ui,
    col: &mut trino_scene::ColliderComponent,
    has_model: bool,
    scale: [f32; 3],
    choices: &ColliderChoices,
) {
    use trino_scene::ShapeDef;
    theme::prop(ui, "Shape", |ui| {
        let label = match col.shape {
            ShapeDef::Auto => "Auto (model box)",
            ShapeDef::Box { .. } => "Box",
            ShapeDef::Sphere { .. } => "Sphere",
            ShapeDef::Capsule { .. } => "Capsule",
            ShapeDef::Ramp { .. } => "Ramp",
            ShapeDef::Mesh(_) => "Mesh",
        };
        egui::ComboBox::from_id_salt("collider-shape")
            .selected_text(label)
            .show_ui(ui, |ui| {
                let options = [
                    ("Auto (model box)", ShapeDef::Auto),
                    (
                        "Box",
                        ShapeDef::Box {
                            size: [1.0, 1.0, 1.0],
                        },
                    ),
                    ("Sphere", ShapeDef::Sphere { radius: 0.5 }),
                    (
                        "Capsule",
                        ShapeDef::Capsule {
                            radius: 0.4,
                            height: 1.8,
                        },
                    ),
                    (
                        "Ramp",
                        ShapeDef::Ramp {
                            size: [2.0, 1.0, 2.0],
                            dir: trino_scene::RampDirDef::PosX,
                        },
                    ),
                    (
                        "Mesh",
                        ShapeDef::Mesh(
                            choices
                                .models
                                .first()
                                .cloned()
                                .unwrap_or_else(|| "models/x".into()),
                        ),
                    ),
                ];
                for (name, shape) in options {
                    let same =
                        core::mem::discriminant(&col.shape) == core::mem::discriminant(&shape);
                    if ui.selectable_label(same, name).clicked() && !same {
                        col.shape = shape;
                    }
                }
            });
    });
    match &mut col.shape {
        ShapeDef::Auto => {
            if !has_model {
                ui.label(
                    RichText::new(format!(
                        "{} Auto needs a Model component (falls back to 1×1×1)",
                        icon::WARNING
                    ))
                    .color(c::WARN),
                );
            }
        }
        ShapeDef::Box { size } => {
            theme::vec3_row(ui, "Size", size, 0.05, "");
        }
        ShapeDef::Sphere { radius } => {
            theme::prop(ui, "Radius", |ui| {
                ui.add(theme::drag(radius).speed(0.02).range(0.01..=100.0));
            });
        }
        ShapeDef::Capsule { radius, height } => {
            theme::prop(ui, "Radius", |ui| {
                ui.add(theme::drag(radius).speed(0.02).range(0.01..=100.0));
            });
            theme::prop(ui, "Height", |ui| {
                ui.add(theme::drag(height).speed(0.02).range(0.01..=100.0));
            });
        }
        ShapeDef::Ramp { size, dir } => {
            theme::vec3_row(ui, "Size", size, 0.05, "");
            theme::prop(ui, "Rises toward", |ui| {
                egui::ComboBox::from_id_salt("ramp-dir")
                    .selected_text(format!("{dir:?}"))
                    .show_ui(ui, |ui| {
                        for d in trino_scene::RampDirDef::ALL {
                            ui.selectable_value(dir, d, format!("{d:?}"));
                        }
                    });
            });
            // The slope the world sees: the entity's scale too.
            let rise = size[1] * scale[1].abs();
            let run = match dir {
                trino_scene::RampDirDef::PosX | trino_scene::RampDirDef::NegX => {
                    size[0] * scale[0].abs()
                }
                _ => size[2] * scale[2].abs(),
            };
            let deg = rise.atan2(run.max(1e-6)).to_degrees();
            ui.label(
                RichText::new(format!("{deg:.1}° slope"))
                    .color(c::TEXT_WEAK)
                    .small(),
            );
        }
        ShapeDef::Mesh(model) => {
            theme::prop(ui, "Collision of", |ui| {
                let w = ui.available_width().min(170.0);
                theme::fixed_width(ui, w, |ui| {
                    egui::ComboBox::from_id_salt("collider-mesh")
                        .selected_text(model.as_str())
                        .truncate()
                        .show_ui(ui, |ui| {
                            for m in choices.models {
                                ui.selectable_value(model, m.clone(), m.as_str());
                            }
                        });
                });
            });
            if !choices.models.contains(model) {
                ui.label(
                    RichText::new(format!(
                        "{} `{model}` has no `collision` key in the manifest",
                        icon::WARNING
                    ))
                    .color(c::WARN),
                );
            }
        }
    }
    theme::vec3_row(ui, "Offset", &mut col.offset, 0.05, "");
    theme::prop(ui, "Trigger", |ui| {
        ui.checkbox(&mut col.trigger, "overlap only").on_hover_text(
            "A trigger: reports overlaps (coins, doors, zones) \
                            instead of blocking",
        );
    });
    theme::prop(ui, "Layer", |ui| {
        // Layer 0 is the default; a project's list could be empty.
        let current = col
            .layer
            .clone()
            .or_else(|| choices.layers.first().cloned())
            .unwrap_or_else(|| "default".into());
        egui::ComboBox::from_id_salt("collider-layer")
            .selected_text(current.as_str())
            .show_ui(ui, |ui| {
                for (i, name) in choices.layers.iter().enumerate() {
                    if ui
                        .selectable_label(*name == current, name.as_str())
                        .clicked()
                    {
                        col.layer = (i != 0).then(|| name.clone());
                    }
                }
            });
    });
    if let Some((p, matrix)) = choices.path {
        let (text, warn) = crate::viewport::path_label(p, &matrix);
        let color = if warn { c::WARN } else { c::TEXT_WEAK };
        ui.label(RichText::new(text).color(color).small());
    }
    if matches!(col.shape, ShapeDef::Box { .. }) {
        theme::prop(ui, "One-way", |ui| {
            ui.checkbox(&mut col.one_way, "solid from above")
                .on_hover_text("Bodies jump up through it and land on it");
        });
    }
}

/// An entity's Shadow component: what its model casts on each tier and
/// whether the top of its box receives. Returns true to remove it.
fn shadow_component(
    ui: &mut egui::Ui,
    sh: &mut trino_scene::ShadowComponent,
    has_model: bool,
    has_box: bool,
) -> bool {
    shadow_fields(ui, sh, has_model, has_box);
    ui.small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
        .clicked()
}

/// The fields of a shadow component, an entity's or an instance's own.
pub fn shadow_fields(
    ui: &mut egui::Ui,
    sh: &mut trino_scene::ShadowComponent,
    has_model: bool,
    has_box: bool,
) {
    use trino_scene::ShadowCastDef;
    let name = |k: ShadowCastDef| match k {
        ShadowCastDef::None => "None",
        ShadowCastDef::Blob => "Blob",
        ShadowCastDef::Mesh => "Mesh (its shape)",
        ShadowCastDef::Auto => "Auto (the tier's best)",
    };
    theme::prop(ui, "Cast", |ui| {
        egui::ComboBox::from_id_salt("shadow-cast")
            .selected_text(name(sh.cast))
            .show_ui(ui, |ui| {
                for k in ShadowCastDef::ALL {
                    ui.selectable_value(&mut sh.cast, k, name(k));
                }
            });
    });
    if matches!(sh.cast, ShadowCastDef::Blob | ShadowCastDef::Auto) {
        theme::prop(ui, "Radius", |ui| {
            ui.add(
                theme::drag(&mut sh.radius)
                    .speed(0.02)
                    .range(0.0..=50.0)
                    .suffix(" m"),
            )
            .on_hover_text("The blob's radius: 0 draws none (a limb whose body casts one)");
        });
    }
    theme::prop(ui, "Receive", |ui| {
        ui.checkbox(&mut sh.receive, "top of its box")
            .on_hover_text(
                "Blob and planar shadows land on the top of its collider (else its \
             model's bounds): a floor, a table, a platform",
            );
    });
    theme::prop(ui, "Sun shadow", |ui| {
        let mut lands = !sh.unshadowed;
        if ui
            .checkbox(&mut lands, "darkens it")
            .on_hover_text(
                "Under Linear Light: whether the sun's shadow map darkens this model. \
                 The other tiers ignore it.",
            )
            .changed()
        {
            sh.unshadowed = !lands;
        }
    });
    // What each tier draws for it.
    let blob = if sh.radius > 0.0 {
        format!("blob {:.2} m", sh.radius)
    } else {
        "nothing".to_string()
    };
    let tiers = match sh.cast {
        ShadowCastDef::None => "Casts nothing".to_string(),
        ShadowCastDef::Blob => format!("A {blob} on every tier"),
        ShadowCastDef::Mesh => {
            "N64: its shape (the frame's first 2) · 3DS: its shape · PC/Web: shadow map".into()
        }
        ShadowCastDef::Auto => format!("N64: {blob} · 3DS: its shape · PC/Web: shadow map"),
    };
    ui.add(egui::Label::new(RichText::new(tiers).size(12.0).color(c::TEXT_FAINT)).wrap());
    if sh.cast != ShadowCastDef::None && !has_model {
        ui.label(
            RichText::new(format!("{} Casting needs a Model component", icon::WARNING))
                .color(c::WARN),
        );
    }
    if sh.receive && !has_box {
        ui.label(
            RichText::new(format!(
                "{} Receiving needs a Collider or a Model (its box)",
                icon::WARNING
            ))
            .color(c::WARN),
        );
    }
}

/// The scene camera's frame on every platform (the Environment's "Platform
/// budget"); `game` is the Game view's target, whose tier column is lit.
/// The consoles' hardware tiers side by side (issue #54, ADR 0020): the
/// N64 and the N64 + Expansion Pak, the 3DS and the New 3DS, then each
/// tier's RAM line and what the expanded tier's hardware is.
fn tier_tables(ui: &mut egui::Ui, budgets: &crate::budget::Budgets, game: Target) {
    let small = |text: &str, color| RichText::new(text).size(12.0).color(color);
    for console in [Target::N64, Target::N3ds] {
        let Some(table) = crate::budget::tier_table(budgets, console) else {
            continue;
        };
        ui.add_space(2.0);
        egui::Grid::new(("budget-tiers", console.key()))
            .num_columns(3)
            .spacing([14.0, 1.0])
            .show(ui, |ui| {
                ui.label(small("Tier", c::TEXT_FAINT));
                for t in table.targets {
                    let color = if t == game {
                        c::ACCENT_TEXT
                    } else {
                        c::TEXT_WEAK
                    };
                    ui.label(small(t.label(), color));
                }
                ui.end_row();
                // RAM has its own lines below, in KB.
                for (label, base, expanded) in table.rows.iter().filter(|r| r.0 != "RAM") {
                    ui.label(small(label, c::TEXT_WEAK));
                    ui.label(small(base, c::TEXT));
                    ui.label(small(expanded, c::TEXT));
                    ui.end_row();
                }
            });
        for (i, t) in table.targets.into_iter().enumerate() {
            let Some(text) = trino_scene::budget::ram_line(crate::budget::budget_of(budgets, t))
            else {
                continue;
            };
            let color = if table.ram[i] > 1.0 {
                c::ERROR
            } else if table.ram[i] > 0.75 {
                c::WARN
            } else {
                c::TEXT_WEAK
            };
            ui.add(egui::Label::new(small(&text, color)).truncate());
        }
        if let Some(text) = trino_scene::budget::hardware_line(table.targets[1]) {
            ui.add(egui::Label::new(small(&text, c::TEXT_FAINT)).truncate());
        }
    }
}

fn budget_section(
    ui: &mut egui::Ui,
    budgets: &crate::budget::Budgets,
    tmem: &std::collections::BTreeMap<u32, Option<u32>>,
    open: bool,
    game: Target,
    measured: Option<&crate::profiler::Measured>,
    open_profiler: &mut bool,
) -> Option<String> {
    let line = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate());
    };
    let [n64, n3ds, pc, web, ..] = budgets;
    let mut picked = None;
    let pct = n64.n64_frame_percent();
    line(
        ui,
        format!(
            "N64 ≈{:.1} ms ({pct:.0}% of 30 fps)",
            n64.n64_frame_us() as f32 / 1000.0
        ),
        if pct > 100.0 {
            c::ERROR
        } else if pct > 75.0 {
            c::WARN
        } else {
            c::OK
        },
    );
    // Estimated vs measured (issue #62): the frame an N64 trace timed.
    if let Some(m) = measured {
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 92.0).max(60.0);
            theme::fixed_width(ui, w, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "N64 measured {:.1} ms ({}, {} frames)",
                            m.work_us() / 1000.0,
                            m.session,
                            m.frames
                        ))
                        .size(12.0)
                        .color(c::PREFAB),
                    )
                    .truncate(),
                )
                .on_hover_text(format!(
                    "The frame's work in {} ({}; ares, emulated time): {:.1} ms a frame \
                     less {:.1} ms waiting for vsync (`begin`), as the estimate and \
                     `test n64`'s frame_us count it",
                    m.session,
                    m.file.display(),
                    m.frame_mean_us / 1000.0,
                    m.wait_us / 1000.0
                ));
            });
            if ui
                .small_button(format!("{} Profiler", icon::PULSE))
                .on_hover_text("Open this trace in the Profiler tab")
                .clicked()
            {
                *open_profiler = true;
            }
        });
    }
    line(
        ui,
        format!(
            "CPU {:.1} ms on {} draws · RSP {:.1} ms on {} draws",
            n64.n64_cpu_us() as f32 / 1000.0,
            n64.cpu_draws,
            n64.n64_rsp_us() as f32 / 1000.0,
            n64.rsp_draws
        ),
        c::TEXT_WEAK,
    );
    for (r, n) in &n64.off_rsp {
        reason_list(ui, &mut picked, n64, "off the RSP", r.label(), *n, false);
    }
    if n64.billboards > 0 {
        line(
            ui,
            format!("{} impostor billboards", n64.billboards),
            c::TEXT_FAINT,
        );
    }
    line(
        ui,
        format!(
            "3DS {} tris · {} draws · {} billboards",
            n3ds.tris(),
            n3ds.draws,
            n3ds.billboards
        ),
        c::TEXT_WEAK,
    );
    for (r, n) in &n3ds.off_gpu {
        reason_list(
            ui,
            &mut picked,
            n3ds,
            "off the 3DS GPU",
            r.label(),
            *n,
            false,
        );
    }
    // The PC native profile's GPU T&L split (issue #51): the draws the
    // GPU path takes, and each reason with the entities it keeps on the
    // CPU.
    line(ui, trino_scene::budget::pc_gpu_line(pc), c::TEXT_WEAK);
    for (r, n) in &pc.off_pc_gpu {
        reason_list(ui, &mut picked, pc, "off the PC GPU", r.label(), *n, open);
    }
    // The Web (issue #47): the PC's GPU split on the browser's GPU, and
    // the calls a browser pays for, warned past a phone's budget.
    line(ui, trino_scene::budget::web_line(web), c::TEXT_WEAK);
    for w in trino_scene::budget::web_warnings(web) {
        line(ui, w, c::WARN);
    }
    tier_tables(ui, budgets, game);
    // Water (ADR 0015): what the N64 tier spends on each surface.
    let tmem = |id: trino_core::SpriteId| tmem.get(&id.0).copied().flatten();
    for text in trino_scene::budget::water_lines(n64, &tmem) {
        let bad = text.contains("over TMEM") || text.contains("palette layer");
        line(ui, text, if bad { c::ERROR } else { c::TEXT_WEAK });
    }
    let mut wasted: Vec<&String> = n64.wasted.iter().chain(&n3ds.wasted).collect();
    wasted.sort();
    wasted.dedup();
    if !wasted.is_empty() {
        line(
            ui,
            format!("{} draws sent but unseen (outside the view):", wasted.len()),
            c::WARN,
        );
        theme::rows(ui, wasted, |ui, w| {
            let r = ui
                .add(
                    egui::Label::new(
                        RichText::new(format!("unseen: {w}"))
                            .size(12.0)
                            .color(c::WARN),
                    )
                    .truncate()
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Select it");
            if r.clicked() {
                picked = Some(w.clone());
            }
            r
        });
    }
    picked
}
