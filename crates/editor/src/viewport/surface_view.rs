//! The Scene and Game views show one thing their surfaces are made of in the
//! lit picture's place (issue #362, ADR 0119): which, its menu, its legend,
//! and the value under the pointer. The renderer draws it
//! (`PcRenderer::set_debug_view`).

use eframe::egui::{
    self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use trino_core::debug_view::{DEFAULT_DENSITY, DEFAULT_RANGE, ViewKind, legend};
use trino_core::{DebugProbe, DebugView};
use trino_platform_pc::PcRenderer;

use crate::theme::{self, c};

/// How far the depth view reaches: a prop, a room, a street, a level, a land.
pub const RANGES: [f32; 5] = [5.0, 20.0, 50.0, 200.0, 1000.0];

/// What a view shows, and the meters of its depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceView {
    pub view: DebugView,
    pub range: (f32, f32),
    /// The density view's target (texels per meter) and tolerance: the
    /// project's `[art]` for the look shown.
    pub density: (f32, f32),
}

impl Default for SurfaceView {
    fn default() -> Self {
        SurfaceView {
            view: DebugView::Off,
            range: DEFAULT_RANGE,
            density: DEFAULT_DENSITY,
        }
    }
}

impl SurfaceView {
    /// `TRINO_EDITOR_VIEW=<view>[:near,far]`.
    pub fn from_env() -> Option<SurfaceView> {
        let text = std::env::var("TRINO_EDITOR_VIEW").ok()?;
        let (view, range) = trino_platform_pc::view_named(&text)
            .map_err(|why| eprintln!("TRINO_EDITOR_VIEW: {why}"))
            .ok()?;
        let mut shown = SurfaceView {
            view,
            ..SurfaceView::default()
        };
        match (view, range) {
            // (The project's target goes over this once it is read.)
            (DebugView::Density, Some(spread)) => shown.density = spread,
            (_, Some(spread)) => shown.range = spread,
            _ => {}
        }
        Some(shown)
    }

    /// Have `r` draw it from the next frame on, a world drawn `in_` this space.
    /// What it then draws: a look without this view draws none.
    pub fn ask(self, r: &mut PcRenderer, in_: Space) -> DebugView {
        let depth = |meters: f32| (meters + in_.pull) * in_.scale;
        r.set_debug_view_range(depth(self.range.0), depth(self.range.1));
        // (A world drawn at a scale has that much fewer meters for a texel.)
        r.set_debug_view_density(self.density.0 / in_.scale, self.density.1);
        r.set_debug_view(self.view);
        r.debug_view()
    }
}

/// How the world is drawn: where a far camera over a small world stands for a
/// parallel projection (`RenderCam`), a depth is not meters from the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    pub scale: f32,
    pub pull: f32,
}

impl Space {
    pub const WORLD: Space = Space {
        scale: 1.0,
        pull: 0.0,
    };
}

/// The value under the pointer, and what it was read from: waiting for the
/// graphics card is for a pointer that moved or a picture drawn again.
#[derive(Default)]
pub struct Reading {
    from: Option<((u32, u32), u32)>,
    pub value: Option<DebugProbe>,
}

impl Reading {
    /// The pixel of the `size` picture shown in `image` that `mouse` is on.
    pub fn pixel(mouse: Pos2, image: Rect, size: (u32, u32)) -> Option<(u32, u32)> {
        let at = (mouse - image.min) / image.size() * Vec2::new(size.0 as f32, size.1 as f32);
        let inside = at.x >= 0.0 && at.y >= 0.0 && at.x < size.0 as f32 && at.y < size.1 as f32;
        inside.then_some((at.x as u32, at.y as u32))
    }

    /// Read `pixel` of the `picture`th picture, of a world drawn `in_` this
    /// space.
    pub fn read(&mut self, r: &PcRenderer, pixel: Option<(u32, u32)>, picture: u32, in_: Space) {
        let from = pixel.map(|p| (p, picture));
        if from == self.from {
            return;
        }
        self.from = from;
        self.value = pixel.and_then(|(x, y)| r.read_view(x, y)).map(|v| match v {
            DebugProbe::Meters(m) => DebugProbe::Meters(m / in_.scale - in_.pull),
            DebugProbe::Density(px) => DebugProbe::Density(px.map(|px| px * in_.scale)),
            v => v,
        });
    }
}

/// The views as radio buttons, those of `offers` to be picked, and the depth's
/// range. True when one was.
pub fn surface_menu(
    ui: &mut egui::Ui,
    shown: &mut SurfaceView,
    offers: impl Fn(DebugView) -> bool,
) -> bool {
    let before = *shown;
    ui.set_min_width(170.0);
    for v in DebugView::all() {
        let button = egui::RadioButton::new(shown.view == v, v.label());
        let r = ui
            .add_enabled(offers(v), button)
            .on_hover_text(v.description())
            .on_disabled_hover_text("Not in this look: a console has base, masks, LOD and wire");
        if r.clicked() {
            shown.view = v;
            ui.close();
        }
    }
    ui.separator();
    ui.menu_button("Depth range", |ui| {
        for far in RANGES {
            let to = (0.0, far);
            if ui
                .radio(shown.range == to, format!("0 to {far} m"))
                .clicked()
            {
                shown.range = to;
                ui.close();
            }
        }
    });
    *shown != before
}

/// The view's name, the value under the pointer, and what its colors stand
/// for, over the bottom left of `area`.
pub fn show_legend(
    ui: &mut egui::Ui,
    area: Rect,
    shown: SurfaceView,
    drawn: DebugView,
    reading: &Reading,
) {
    // (Two lines and the frame: a lower place and it goes out below `area`.)
    let size = Vec2::new((area.width() - 16.0).clamp(80.0, 420.0), 60.0);
    let min = Pos2::new(area.min.x + 8.0, area.max.y - size.y);
    let place = Rect::from_min_size(min, size);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(place)
            .layout(egui::Layout::bottom_up(egui::Align::Min)),
    );
    egui::Frame::new()
        .fill(c::BG1.gamma_multiply(0.9))
        .stroke(Stroke::new(1.0, c::BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 4))
        .show(&mut child, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 2.0);
                head(ui, shown, drawn, reading);
                ui.horizontal(|ui| {
                    let spread = match drawn {
                        DebugView::Density => shown.density,
                        _ => shown.range,
                    };
                    legend(drawn, spread, &mut |label, color| {
                        // (A narrow view has the first ones.)
                        if ui.available_width() >= 44.0 {
                            swatch(ui, color);
                            ui.label(
                                RichText::new(label.to_string())
                                    .size(11.0)
                                    .color(c::TEXT_WEAK),
                            );
                        }
                    });
                    if matches!(drawn.kind(), ViewKind::Color | ViewKind::Batch) {
                        let says = RichText::new(drawn.description()).size(11.0);
                        ui.add(egui::Label::new(says.color(c::TEXT_WEAK)).truncate());
                    }
                });
            });
        });
}

fn head(ui: &mut egui::Ui, shown: SurfaceView, drawn: DebugView, reading: &Reading) {
    ui.horizontal(|ui| {
        let name = RichText::new(shown.view.label()).strong().size(12.0);
        ui.label(name.color(c::TEXT))
            .on_hover_text(shown.view.description());
        let (text, color) = match (drawn == shown.view, reading.value) {
            (false, _) => ("not in this look".to_string(), c::WARN),
            (true, Some(v)) => (v.to_string(), c::ACCENT_TEXT),
            (true, None) => return,
        };
        let value = RichText::new(text).monospace().size(12.0).color(color);
        ui.add(egui::Label::new(value).truncate());
    });
}

fn swatch(ui: &mut egui::Ui, [r, g, b]: [u8; 3]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    let stroke = Stroke::new(1.0, c::BORDER);
    let round = CornerRadius::same(2);
    let inside = egui::StrokeKind::Inside;
    ui.painter()
        .rect_filled(rect, round, Color32::from_rgb(r, g, b));
    ui.painter().rect_stroke(rect, round, stroke, inside);
}

/// The toolbar's button over [`surface_menu`].
pub fn surface_button(
    ui: &mut egui::Ui,
    shown: &mut SurfaceView,
    offers: impl Fn(DebugView) -> bool,
) -> bool {
    let color = match shown.view.is_active() {
        true => c::ACCENT_TEXT,
        false => c::TEXT_WEAK,
    };
    let glyph = RichText::new(theme::icon::SWATCHES).size(15.0).color(color);
    let menu = ui.menu_button(glyph, |ui| surface_menu(ui, shown, offers));
    menu.response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Surface view of this view")
    });
    menu.response.on_hover_text(format!(
        "Surface view: {} (what the picture is made of, one thing at a time)",
        shown.view.label().to_lowercase()
    ));
    menu.inner.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_on_a_pixel_of_the_picture_or_on_none() {
        let image = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(200.0, 100.0));
        let at = |x, y| Reading::pixel(Pos2::new(x, y), image, (400, 200));
        assert_eq!(at(10.0, 20.0), Some((0, 0)));
        assert_eq!(at(110.0, 70.0), Some((200, 100)));
        assert_eq!(at(209.9, 119.9), Some((399, 199)));
        assert_eq!(at(210.0, 70.0), None);
        assert_eq!(at(9.0, 70.0), None);
    }
}
