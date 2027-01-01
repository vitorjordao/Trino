//! The Story tab (issue #380): a story's panels, a time bar and the picture
//! each platform shows. Same checks as `cargo xtask story check`.

use eframe::egui::{self, RichText};

use crate::app::App;
use crate::story_view::PLATFORMS;
use crate::theme::{self, c, icon};

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    let rs = app.render_state.clone();
    let root = app.project.root.clone();
    let generation = app.project.generation;
    let view = &mut app.story;
    let ctx = ui.ctx().clone();
    view.advance(ctx.input(|i| i.stable_dt).min(0.1));
    view.refresh(&ctx, &rs, &root, generation);
    if view.playing {
        ctx.request_repaint();
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if view.files.is_empty() {
                theme::empty_state(
                    ui,
                    icon::FILM_STRIP,
                    "No stories",
                    "Write stories/<name>.story.ron (see the ui-authoring skill).",
                );
                return;
            }
            let name = |p: &std::path::Path| trino_scene::story::story_name(p);
            ui.horizontal_wrapped(|ui| {
                theme::fixed_width(ui, 130.0, |ui| {
                    egui::ComboBox::from_id_salt("story-file")
                        .width(110.0)
                        .truncate()
                        .selected_text(name(&view.files[view.file]))
                        .show_ui(ui, |ui| {
                            for i in 0..view.files.len() {
                                let label = name(&view.files[i]);
                                if ui.selectable_label(view.file == i, label).clicked() {
                                    view.file = i;
                                    view.panel = 0;
                                    view.t = 1.0;
                                }
                            }
                        });
                });
                for (i, (label, _, _)) in PLATFORMS.iter().enumerate() {
                    if ui.selectable_label(view.platform == i, *label).clicked() {
                        view.platform = i;
                    }
                }
                let langs: Vec<String> = view
                    .loaded
                    .as_ref()
                    .map(|l| l.langs.tables.keys().cloned().collect())
                    .unwrap_or_default();
                theme::fixed_width(ui, 100.0, |ui| {
                    egui::ComboBox::from_id_salt("story-lang")
                        .width(80.0)
                        .truncate()
                        .selected_text(view.lang.clone())
                        .show_ui(ui, |ui| {
                            for l in &langs {
                                if ui.selectable_label(view.lang == *l, l).clicked() {
                                    view.lang.clone_from(l);
                                }
                            }
                        });
                });
                theme::check(ui, &mut view.captions, "Captions");
                theme::check(ui, &mut view.reduce_motion, "Reduced motion");
            });
            if let Some(e) = &view.error {
                ui.label(RichText::new(e).color(c::ERROR).size(12.0));
            }
            if let Some(p) = &view.preview
                && view.loaded.is_some()
            {
                let (w, h) = (p.size.0 as f32, p.size.1 as f32);
                let [bw, bh] = p.bottom.as_ref().map_or([0, 0], |b| b.size());
                // The two screens side by side and whole: the dock this tab
                // opens in is wider than tall.
                let room = (ui.available_height() - 40.0).clamp(220.0, 420.0);
                let wide = ui.available_width() - ui.spacing().item_spacing.x;
                let fit = (wide / (w + bw as f32))
                    .min(room / h.max(bh as f32))
                    .min(2.0);
                ui.horizontal_top(|ui| {
                    let size = egui::vec2(w * fit, h * fit);
                    ui.add(egui::Image::new((p.texture(fit < 1.0), size)));
                    if let Some(b) = &p.bottom {
                        ui.add(egui::Image::new((
                            b.id(),
                            egui::vec2(bw as f32 * fit, bh as f32 * fit),
                        )));
                    }
                });
            }
            let panels = view.story().map_or(0, |s| s.panels as usize);
            if panels == 0 {
                return;
            }
            ui.horizontal(|ui| {
                let (glyph, tip) = if view.playing {
                    (icon::PAUSE, "Pause")
                } else {
                    (icon::PLAY, "Play from here (no sound)")
                };
                if theme::icon_button(ui, glyph, tip).clicked() {
                    // At the very end, Play starts the story over.
                    if !view.playing && view.panel + 1 == panels && view.t >= view.panel_seconds() {
                        view.panel = 0;
                        view.t = 0.0;
                    }
                    view.playing = !view.playing;
                }
                let end = view.panel_seconds();
                ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(40.0);
                ui.add(
                    theme::view_slider(&mut view.t, 0.0..=end)
                        .suffix(" s")
                        .custom_formatter(|v, _| format!("{v:.2}")),
                );
            });
            ui.add_space(4.0);
            theme::section_title(ui, icon::FILM_STRIP, "Panels");
            let rows: Vec<String> = view.loaded.as_ref().map_or_else(Vec::new, |l| {
                let story = trino_core::story::Story::parse(&l.bytes).ok();
                l.def
                    .panels
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let length = match story.as_ref().map(|s| s.panel(i)) {
                            Some(s) if s.hold == trino_core::story::Hold::Input => {
                                "waits for A".to_string()
                            }
                            s => format!("{:.1} s", s.map_or(0.0, |s| s.seconds)),
                        };
                        let voice = if p.voice.is_some() { "voice" } else { "silent" };
                        let group = p.group.as_deref().unwrap_or("boot");
                        format!("{}  {}  {length}, {voice}, {group}", i + 1, p.text)
                    })
                    .collect()
            });
            for (i, row) in rows.iter().enumerate() {
                let button = egui::Button::new(row.as_str())
                    .selected(view.panel == i)
                    .frame(view.panel == i)
                    .truncate();
                if ui.add(button).clicked() {
                    view.panel = i;
                    view.t = 1.0;
                }
            }
            ui.add_space(4.0);
            theme::section_title(ui, icon::CHECK_CIRCLE, "Check");
            if view.checking(generation) {
                ui.add(egui::Spinner::new().size(12.0));
            }
            if let Some(checked) = &view.checked {
                if checked.issues.is_empty() {
                    ui.label(RichText::new("No issues.").color(c::TEXT_WEAK));
                }
                for issue in &checked.issues {
                    let color = if issue.warning { c::WARN } else { c::ERROR };
                    ui.label(RichText::new(&issue.message).color(color).size(12.0));
                }
                for (platform, bytes) in &checked.memory {
                    let each: Vec<String> = bytes
                        .iter()
                        .map(|b| format!("{:.0}", *b as f64 / 1024.0))
                        .collect();
                    ui.label(
                        RichText::new(format!(
                            "{} texture KB per panel: {}",
                            trino_asset_pipeline::story::key(*platform),
                            each.join(", ")
                        ))
                        .size(11.0)
                        .color(c::TEXT_FAINT),
                    );
                }
            }
        });
}
