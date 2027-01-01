//! The Kit tab (issue #370): the parts of a kit with their pictures. A click
//! picks one; the next click in the Scene view puts it on the nearest socket
//! it may join, else on the kit's grid.

use eframe::egui::{self, RichText};

use crate::app::{App, Cmd};
use crate::kit::{self, KitCmd};
use crate::pictures::Picture;
use crate::theme::{self, c};

const THUMB: f32 = 56.0;

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| body(app, ui));
}

fn body(app: &mut App, ui: &mut egui::Ui) {
    let Some(kit) = kit::chosen(app).cloned() else {
        ui.label(
            RichText::new("No kits under kits/. A file that does not load is in Problems.")
                .color(c::TEXT_WEAK),
        );
        return;
    };
    let chosen = kit::chosen_key(app).unwrap_or_default();
    let chosen = chosen.strip_prefix("kits/").unwrap_or(&chosen).to_string();
    let mut pick = chosen.clone();
    egui::ComboBox::from_id_salt("kit")
        .selected_text(&chosen)
        .truncate()
        .show_ui(ui, |ui| {
            for name in kit::names(app) {
                ui.selectable_value(&mut pick, name.clone(), name);
            }
        });
    if pick != chosen {
        app.kit.chosen = Some(pick);
        app.kit.disarm();
        kit::changed(app);
    }
    toolbar(app, ui);
    for part in &kit.parts {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(&part.name)
                    .family(theme::bold())
                    .color(c::TEXT),
            );
            ui.label(RichText::new(&part.kind).size(11.0).color(c::TEXT_FAINT));
        });
        ui.horizontal_wrapped(|ui| {
            for (i, prefab) in part.prefabs.iter().enumerate() {
                let label = format!("{} {}", part.name, i + 1);
                let armed = app
                    .kit
                    .armed
                    .as_ref()
                    .is_some_and(|(p, v)| *p == part.name && *v == i);
                app.wanted.want(Picture::Prefab(prefab.clone()));
                let button = match app.prefab_thumbs.get(prefab) {
                    Some((_, tex)) => {
                        let size = egui::Vec2::splat(THUMB);
                        egui::Button::image_and_text(
                            egui::Image::new((tex.id(), size)),
                            label.clone(),
                        )
                    }
                    None => {
                        egui::Button::new(label.clone()).min_size(egui::Vec2::new(THUMB, THUMB))
                    }
                };
                let resp = ui.add(button.selected(armed)).on_hover_text(prefab);
                if resp.clicked() {
                    app.cmds.push(Cmd::Kit(KitCmd::Arm(part.name.clone(), i)));
                }
            }
        });
    }
    if !kit.runs.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("Runs").family(theme::bold()).color(c::TEXT));
        for run in &kit.runs {
            ui.label(RichText::new(&run.name).color(c::TEXT_WEAK));
        }
    }
}

/// What can be done with the picked part and the selection.
fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let text = match kit::armed_prefab(app) {
        Some((part, prefab)) => format!("Placing {} ({prefab})", part.name),
        None => "Pick a part, then click in the Scene view".to_string(),
    };
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(c::TEXT_WEAK)).wrap());
    let armed = app.kit.armed.is_some();
    let replace =
        (app.kit.armed.as_ref()).is_some_and(|(part, _)| !kit::replaceable(app, part).is_empty());
    ui.horizontal_wrapped(|ui| {
        let mut button = |ui: &mut egui::Ui, on: bool, text: &str, tip: &str, cmd: KitCmd| {
            let resp = ui
                .add_enabled(on, egui::Button::new(text))
                .on_hover_text(tip);
            if resp.clicked() {
                app.cmds.push(Cmd::Kit(cmd));
            }
        };
        button(ui, true, "Turn left", "[", KitCmd::Turn(-1));
        button(ui, true, "Turn right", "]", KitCmd::Turn(1));
        button(ui, true, "Next variant", "B", KitCmd::Variant);
        button(
            ui,
            replace,
            "Replace selected",
            "N: the selected parts of the same kind become the picked one, their overrides kept",
            KitCmd::Replace,
        );
        button(ui, armed, "Stop", "Esc", KitCmd::Stop);
    });
}
