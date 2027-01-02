//! Editor log (Console panel) and toasts (transient notifications that slide
//! in at the bottom-right and fade out).

use std::collections::VecDeque;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use crate::theme::{self, c, icon};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

impl Level {
    pub fn color(self) -> Color32 {
        match self {
            Level::Info => c::TEXT_WEAK,
            Level::Ok => c::OK,
            Level::Warn => c::WARN,
            Level::Error => c::ERROR,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Level::Info => icon::INFO,
            Level::Ok => icon::CHECK_CIRCLE,
            Level::Warn => icon::WARNING,
            Level::Error => icon::X_CIRCLE,
        }
    }
}

pub struct Entry {
    pub at: Instant,
    pub level: Level,
    pub text: String,
    /// A button beside the entry (issue #68: a damaged baked asset offers
    /// to re-bake it).
    pub action: Option<Action>,
    /// A line a process the editor runs printed (Play's build, the game's
    /// log): kept apart from the editor's own entries ([`OUTPUT_ENTRIES`]).
    pub output: bool,
}

/// What an entry's button does; the app runs it ([`Log::take_action`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Bake the assets again (a damaged baked file is rewritten from its
    /// master) and reload them. Names the asset that failed.
    Rebake { logical: String },
    /// Run this command after each save, from now on (`trino.toml`'s
    /// `[editor] after_save`, ADR 0100). It carries the command the entry
    /// showed: that one is allowed, whatever the file says by then.
    AllowAfterSave { command: Vec<String> },
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Action::Rebake { .. } => "Re-bake",
            Action::AllowAfterSave { .. } => "Allow",
        }
    }

    fn glyph(&self) -> &'static str {
        match self {
            Action::Rebake { .. } => icon::ARROWS_CLOCKWISE,
            Action::AllowAfterSave { .. } => icon::CHECK,
        }
    }
}

struct Toast {
    /// Its number, for its area's id: one numbered by its place became another
    /// area when an older toast went, and egui sized it again for a frame over
    /// whatever the pointer was on.
    id: u64,
    born: Instant,
    level: Level,
    text: String,
}

impl Toast {
    fn area(&self) -> egui::Id {
        egui::Id::new(("toast", self.id))
    }
}

const TOAST_SECS: f32 = 3.2;
const MAX_ENTRIES: usize = 2000;
/// Lines of a running process the Console keeps at most: a game that logs
/// every frame pushes its own old lines out, never the editor's entries
/// (the error a person scrolled up for).
const OUTPUT_ENTRIES: usize = 1200;

pub struct Log {
    pub entries: VecDeque<Entry>,
    toasts: VecDeque<Toast>,
    next_toast: u64,
    start: Instant,
    pub filter: [bool; 4],
    pub search: String,
    echo: bool,
    /// How many entries are a process's output.
    outputs: usize,
    /// An entry's button clicked this frame.
    clicked: Option<Action>,
}

impl Log {
    pub fn new() -> Self {
        Log {
            entries: VecDeque::new(),
            toasts: VecDeque::new(),
            next_toast: 0,
            start: Instant::now(),
            filter: [true; 4],
            search: String::new(),
            clicked: None,
            outputs: 0,
            echo: std::env::var("TRINO_EDITOR_ECHO_LOG").is_ok_and(|v| v == "1"),
        }
    }

    pub fn push(&mut self, level: Level, text: impl Into<String>) {
        self.push_with(level, text, None);
    }

    /// A line a process the editor runs printed ([`Entry::output`]).
    pub fn output(&mut self, level: Level, text: impl Into<String>) {
        if self.outputs >= OUTPUT_ENTRIES
            && let Some(oldest) = self.entries.iter().position(|e| e.output)
        {
            self.entries.remove(oldest);
            self.outputs -= 1;
        }
        self.push(level, text);
        if let Some(e) = self.entries.back_mut() {
            e.output = true;
            self.outputs += 1;
        }
    }

    /// An entry with a button ([`Action`]).
    pub fn push_with(&mut self, level: Level, text: impl Into<String>, action: Option<Action>) {
        let text = text.into();
        // TRINO_EDITOR_ECHO_LOG=1 mirrors the console to stderr — lets
        // scripts and AI agents observe a running editor.
        if self.echo {
            eprintln!("[{level:?}] {text}");
        }
        if self.entries.len() >= MAX_ENTRIES
            && let Some(old) = self.entries.pop_front()
            && old.output
        {
            self.outputs -= 1;
        }
        self.entries.push_back(Entry {
            at: Instant::now(),
            level,
            text,
            action,
            output: false,
        });
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.push(Level::Info, text);
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.push(Level::Warn, text);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(Level::Error, text);
    }

    /// Log + show a toast.
    pub fn toast(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.push(level, text.clone());
        self.toast_only(level, text);
    }

    /// A toast about an entry that is in the log already, in other words.
    pub fn toast_only(&mut self, level: Level, text: impl Into<String>) {
        if self.toasts.len() >= 4 {
            self.toasts.pop_front();
        }
        self.next_toast += 1;
        self.toasts.push_back(Toast {
            id: self.next_toast,
            born: Instant::now(),
            level,
            text: text.into(),
        });
    }

    /// The toasts on screen, oldest first.
    #[cfg(test)]
    pub fn toasts(&self) -> Vec<&str> {
        self.toasts.iter().map(|t| t.text.as_str()).collect()
    }

    /// The button an entry's click asked for, once.
    pub fn take_action(&mut self) -> Option<Action> {
        self.clicked.take()
    }

    pub fn last(&self) -> Option<&Entry> {
        self.entries.back()
    }

    pub fn counts(&self) -> (usize, usize) {
        let warns = self
            .entries
            .iter()
            .filter(|e| e.level == Level::Warn)
            .count();
        let errors = self
            .entries
            .iter()
            .filter(|e| e.level == Level::Error)
            .count();
        (warns, errors)
    }

    /// Drop the toasts on screen (tests: a toast is a floating layer, and
    /// at the smallest window it covers the lower rows of an open menu).
    #[cfg(test)]
    pub fn dismiss_toasts(&mut self) {
        self.toasts.clear();
    }

    /// Is an error with this in it on the screen?
    #[cfg(test)]
    pub fn shows_error(&self, text: &str) -> bool {
        let mut errors = self.toasts.iter().filter(|t| t.level == Level::Error);
        errors.any(|t| t.text.contains(text))
    }

    /// Paint live toasts; returns true while any is animating.
    pub fn show_toasts(&mut self, ctx: &egui::Context) -> bool {
        self.toasts
            .retain(|t| t.born.elapsed().as_secs_f32() < TOAST_SECS);
        if self.toasts.is_empty() {
            return false;
        }
        let screen = ctx.content_rect();
        let mut y = screen.max.y - 40.0;
        for t in self.toasts.iter().rev() {
            let age = t.born.elapsed().as_secs_f32();
            // Ease in (slide from the right) and fade out at the end.
            let appear = (age / 0.22).min(1.0);
            let ease = 1.0 - (1.0 - appear).powi(3);
            let fade = ((TOAST_SECS - age) / 0.5).clamp(0.0, 1.0);
            let alpha = ease.min(fade);
            let offset = (1.0 - ease) * 60.0;
            let pos = egui::pos2(screen.max.x - 16.0 + offset, y);
            let area = egui::Area::new(t.area())
                .order(egui::Order::Tooltip)
                .anchor(Align2::RIGHT_BOTTOM, pos - screen.right_bottom())
                .interactable(false)
                .show(ctx, |ui| {
                    ui.set_opacity(alpha);
                    egui::Frame::new()
                        .fill(c::BG2)
                        .stroke(Stroke::new(1.0, t.level.color().gamma_multiply(0.6)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .shadow(egui::Shadow {
                            offset: [0, 6],
                            blur: 20,
                            spread: 0,
                            color: Color32::from_black_alpha(110),
                        })
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(t.level.glyph())
                                        .size(16.0)
                                        .color(t.level.color()),
                                );
                                ui.label(RichText::new(&t.text).color(c::TEXT));
                            });
                        });
                });
            y -= area.response.rect.height() + 8.0;
        }
        true
    }

    /// The Console panel.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (i, level) in [Level::Info, Level::Ok, Level::Warn, Level::Error]
                .into_iter()
                .enumerate()
            {
                let n = self.entries.iter().filter(|e| e.level == level).count();
                let label = format!("{} {n}", level.glyph());
                if theme::toggle_icon(ui, self.filter[i], &label, &format!("{level:?}")).clicked() {
                    self.filter[i] = !self.filter[i];
                }
            }
            ui.add_space(6.0);
            let w = (ui.available_width() - 70.0).max(80.0);
            ui.allocate_ui(Vec2::new(w, 24.0), |ui| {
                theme::search_box(ui, &mut self.search, "Filter log…");
            });
            if theme::icon_button(ui, icon::BROOM, "Clear console").clicked() {
                self.entries.clear();
                self.outputs = 0;
            }
            if theme::icon_button(ui, icon::COPY, "Copy all").clicked() {
                let text: Vec<String> = self.entries.iter().map(|e| e.text.clone()).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
        });
        ui.add_space(4.0);
        let needle = self.search.to_lowercase();
        let start = self.start;
        let filter = self.filter;
        let mut clicked = None;
        egui::Frame::new()
            .fill(c::BG0)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                let room = ui.available_height();
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for e in self.entries.iter().filter(|e| {
                            let idx = match e.level {
                                Level::Info => 0,
                                Level::Ok => 1,
                                Level::Warn => 2,
                                Level::Error => 3,
                            };
                            filter[idx]
                                && (needle.is_empty() || e.text.to_lowercase().contains(&needle))
                        }) {
                            ui.horizontal_wrapped(|ui| {
                                let secs = e.at.duration_since(start).as_secs_f32();
                                ui.label(
                                    RichText::new(format!("{:>7.2}", secs))
                                        .monospace()
                                        .color(c::TEXT_FAINT),
                                );
                                ui.label(RichText::new(e.level.glyph()).color(e.level.color()));
                                let color = match e.level {
                                    Level::Info => c::TEXT,
                                    other => other.color(),
                                };
                                let text = |t: &str| RichText::new(t).monospace().color(color);
                                let Some(a) = &e.action else {
                                    ui.label(text(&e.text));
                                    return;
                                };
                                let (head, asked) = match e.text.split_once('\n') {
                                    Some((head, asked)) => (head, Some(asked)),
                                    None => (e.text.as_str(), None),
                                };
                                ui.label(text(head));
                                let all = asked.is_none_or(|asked| {
                                    ui.end_row();
                                    let shown = box_of(ui, room, e.at, text(asked));
                                    ui.end_row();
                                    shown
                                });
                                let label = format!("{} {}", a.glyph(), a.label());
                                let button =
                                    egui::Button::new(RichText::new(label).color(c::ACCENT));
                                if ui.add(button).clicked() {
                                    clicked = Some(a.clone());
                                }
                                if !all {
                                    let len = asked.unwrap_or_default().chars().count();
                                    ui.label(
                                        RichText::new(format!(
                                            "{len} characters: scroll the box to read them all"
                                        ))
                                        .color(c::WARN),
                                    );
                                }
                            });
                        }
                    });
            });
        if clicked.is_some() {
            self.clicked = clicked;
        }
    }
}

/// `text` in a box that shows its beginning, however long it is, and scrolls
/// inside itself: what a button is about does not leave the Console (`room`
/// points high) by the top while the button stays. Whether all of it shows.
fn box_of(ui: &mut egui::Ui, room: f32, id: Instant, text: RichText) -> bool {
    let frame = egui::Frame::new()
        .fill(c::BG2)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 4));
    // (Asked for twice: below the Console's fold there is no height left, and
    // egui then takes its own least.)
    let height = (room * 0.4).clamp(32.0, 160.0);
    let area = frame.show(ui, |ui| {
        // (Not the row's own layout, which centers what is in it.)
        ui.vertical(|ui| {
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| ui.add(egui::Label::new(text).wrap()))
        })
    });
    let area = area.inner.inner;
    area.content_size.y <= area.inner_rect.height() + 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An older toast that goes leaves the others the area they had, or egui
    /// sizes them anew in the middle of somebody's drag.
    #[test]
    fn a_toast_keeps_its_area_when_an_older_one_goes() {
        let ctx = egui::Context::default();
        let mut log = Log::new();
        log.toast(Level::Info, "first");
        log.toast(Level::Info, "second");
        let draw = |log: &mut Log| {
            let _ = ctx.run_ui(Default::default(), |ui| {
                log.show_toasts(ui.ctx());
            });
        };
        draw(&mut log);
        let second = log.toasts[1].area();
        log.toasts.pop_front();
        draw(&mut log);
        assert!(ctx.memory(|m| m.area_rect(second)).is_some());
        assert_eq!(log.toasts[0].area(), second);
    }

    /// A game that logs every frame pushes its own old lines out of the
    /// Console, never what the editor itself said.
    #[test]
    fn a_process_never_pushes_the_editors_entries_out() {
        let mut log = Log::new();
        log.error("the scene did not save");
        for i in 0..OUTPUT_ENTRIES * 3 {
            log.output(Level::Info, format!("frame {i}"));
        }
        log.info("saved");
        assert_eq!(log.entries.len(), OUTPUT_ENTRIES + 2);
        assert_eq!(log.entries[0].text, "the scene did not save");
        assert_eq!(log.entries[1].text, format!("frame {}", OUTPUT_ENTRIES * 2));
        assert_eq!(log.entries.back().unwrap().text, "saved");
        assert_eq!(log.entries.iter().filter(|e| e.output).count(), log.outputs);
        // The whole log still has its own bound, and the count follows it.
        for i in 0..MAX_ENTRIES {
            log.info(format!("edit {i}"));
        }
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert_eq!(log.entries.iter().filter(|e| e.output).count(), log.outputs);
        assert_eq!(log.outputs, 0);
        log.output(Level::Info, "frame");
        assert_eq!(log.outputs, 1);
    }
}
