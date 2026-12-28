//! The tools' toggles: buttons on the Scene view's toolbar, and the same in
//! the View menu, where a narrow view still has them.

use eframe::egui::containers::menu::{MenuButton, MenuConfig};
use eframe::egui::{self, PopupCloseBehavior, RichText, WidgetInfo, WidgetType};

use super::gizmo::GizmoMode;
use super::snap::{ANGLE_RANGE, FILE, LENGTH_RANGE, SCALE_RANGE};
use super::{Look, Pivot, Space, Tools};
use crate::theme::{self, c, icon};

/// What the axes' toggle says with a tool that always goes along the entity's
/// own: a stretch along others would be a shear, and a collider's numbers are
/// of those.
fn always_own(mode: GizmoMode) -> Option<String> {
    let tool = match mode {
        GizmoMode::Translate | GizmoMode::Rotate => return None,
        GizmoMode::Scale => "Scale",
        GizmoMode::Shape => "Shape",
    };
    Some(format!(
        "No effect on the {tool} tool, always along the entity's own axes. \
         It is for Move and Rotate (X)"
    ))
}

/// Width of a button on the toolbar.
const BUTTON: f32 = 33.0;

fn toggle(ui: &mut egui::Ui, on: bool, glyph: &str, name: &str, tip: &str) -> bool {
    let r = theme::toggle_icon(ui, on, glyph, tip);
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, name));
    r.clicked()
}

impl Tools {
    pub fn toggle_space(&mut self) {
        self.space = match self.space {
            Space::World => Space::Local,
            Space::Local => Space::World,
        };
    }

    pub fn toggle_pivot(&mut self) {
        self.pivot = match self.pivot {
            Pivot::Active => Pivot::Center,
            Pivot::Center => Pivot::Active,
        };
    }

    /// The toolbar's: the axes, the pivot, the magnet and its settings, and
    /// what the view draws, while there is room for `after` more buttons.
    /// `mode` is the tool in use. True when the steps are to be saved for the
    /// project.
    pub fn toolbar(&mut self, ui: &mut egui::Ui, mode: GizmoMode, after: usize) -> bool {
        let room = |ui: &egui::Ui, mine: usize| {
            ui.available_width() >= (mine + after) as f32 * BUTTON + 12.0
        };
        // (Asked once: the magnet, always there, is counted.)
        let (menus, toggles) = (room(ui, 3), room(ui, 5));
        if toggles {
            let local = self.space == Space::Local;
            let (glyph, tip) = if local {
                (icon::CUBE, "Local axes: the active entity's own (X)")
            } else {
                (icon::GLOBE, "World axes (X)")
            };
            let tip = always_own(mode).unwrap_or_else(|| tip.into());
            if toggle(ui, local, glyph, "Local axes", &tip) {
                self.toggle_space();
            }
            let center = self.pivot == Pivot::Center;
            let (glyph, tip) = if center {
                (icon::INTERSECT, "Pivot: the selection's center (Z)")
            } else {
                (icon::TARGET, "Pivot: the active entity's origin (Z)")
            };
            let tip = match mode {
                GizmoMode::Shape => "No effect on the Shape tool, which has no pivot (Z)",
                _ => tip,
            };
            if toggle(ui, center, glyph, "Pivot at the center", tip) {
                self.toggle_pivot();
            }
        }
        let tip = format!("Snap (hold Ctrl to invert): {}", self.steps().text());
        if toggle(ui, self.snap, icon::MAGNET, "Snap to steps", &tip) {
            self.snap = !self.snap;
        }
        let mut save = false;
        if menus {
            let on = self.vertex || self.surface || self.steps().grid;
            save = menu(ui, icon::SLIDERS_HORIZONTAL, on, "Snap settings", |ui| {
                self.snap_menu(ui)
            })
            .unwrap_or(false);
            menu(
                ui,
                icon::EYE,
                self.look != Look::Shaded,
                "View mode",
                |ui| self.look_menu(ui),
            );
        }
        save
    }

    /// The View menu's, with `mode` the tool in use. True when the steps are
    /// to be saved for the project.
    pub fn menu(&mut self, ui: &mut egui::Ui, mode: GizmoMode) -> bool {
        let mut local = self.space == Space::Local;
        let mut axes = ui.checkbox(&mut local, "Local axes (X)");
        if let Some(hint) = always_own(mode) {
            axes = axes.on_hover_text(hint);
        }
        if axes.clicked() {
            self.toggle_space();
        }
        let mut center = self.pivot == Pivot::Center;
        if ui
            .checkbox(&mut center, "Pivot at the center (Z)")
            .clicked()
        {
            self.toggle_pivot();
        }
        ui.checkbox(&mut self.snap, "Snap");
        let settings = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        let save = egui::containers::menu::SubMenuButton::new("Snap settings")
            .config(settings)
            .ui(ui, |ui| self.snap_menu(ui))
            .1
            .is_some_and(|r| r.inner);
        ui.menu_button("View mode", |ui| self.look_menu(ui));
        save
    }

    fn look_menu(&mut self, ui: &mut egui::Ui) {
        for look in Look::ALL {
            if ui.radio_value(&mut self.look, look, look.label()).clicked() {
                ui.close();
            }
        }
    }

    /// True when the steps are to be saved for the project.
    fn snap_menu(&mut self, ui: &mut egui::Ui) -> bool {
        ui.set_min_width(230.0);
        let mut steps = self.steps();
        egui::Grid::new("snap-steps").num_columns(2).show(ui, |ui| {
            let mut row = |name: &str, value: &mut f32, range: (f32, f32), suffix: &str| {
                let label = ui.label(name);
                ui.add(
                    theme::drag(value)
                        .range(range.0..=range.1)
                        .speed(range.0 * 5.0)
                        .max_decimals(4)
                        .suffix(suffix),
                )
                .labelled_by(label.id);
                ui.end_row();
            };
            row("Move step", &mut steps.length, LENGTH_RANGE, " m");
            row("Rotate step", &mut steps.angle, ANGLE_RANGE, "°");
            row("Scale step", &mut steps.scale, SCALE_RANGE, "");
        });
        ui.checkbox(&mut steps.grid, "Absolute grid").on_hover_text(
            "Positions land on multiples of the step from the world's origin, \
             not on whole steps from where they were",
        );
        if steps != self.steps() {
            self.set_steps(steps);
        }
        let mut save = false;
        ui.horizontal(|ui| {
            let own = self.session.is_some();
            save = ui
                .add_enabled(own, egui::Button::new("Save for the project"))
                .on_hover_text(format!("Everyone who opens it starts with these: {FILE}"))
                .clicked();
            if ui
                .add_enabled(own, egui::Button::new("Use the project's"))
                .on_hover_text(self.project.text())
                .clicked()
            {
                self.session = None;
            }
        });
        let whose = match self.session {
            Some(_) => "These steps are this session's.",
            None => "These steps are the project's.",
        };
        ui.label(RichText::new(whose).size(11.0).color(c::TEXT_WEAK));
        ui.separator();
        ui.checkbox(&mut self.vertex, "Vertex snap (hold V)")
            .on_hover_text(
                "The Move tool takes a vertex of the selection and puts it on another in sight \
                 (on any, in the wireframe)",
            );
        ui.checkbox(&mut self.surface, "Surface snap (hold Ctrl + Shift)")
            .on_hover_text(
                "The Move tool's center slides the selection over models and colliders: \
                 floors, walls and ceilings",
            );
        ui.checkbox(&mut self.align, "Align to the surface")
            .on_hover_text("Surface snap turns the entity's up out of the surface");
        save
    }
}

/// A glyph that opens a menu which stays while its settings are changed.
fn menu<R>(
    ui: &mut egui::Ui,
    glyph: &str,
    on: bool,
    name: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let color = if on { c::ACCENT_TEXT } else { c::TEXT_WEAK };
    let settings = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    let text = RichText::new(glyph).size(15.0).color(color);
    let (r, inner) = MenuButton::new(text).config(settings).ui(ui, add);
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    r.on_hover_text(name);
    inner.map(|i| i.inner)
}
