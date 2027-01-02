//! Look & feel: palette, fonts (Inter + JetBrains Mono + Phosphor icons),
//! egui style, dock style, and the small reusable widgets every panel uses
//! (section headers, icon buttons, XYZ rows, pills, empty states).
//!
//! One place to tune the editor's visual identity; panels never hardcode
//! colors.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText,
    Shadow, Stroke, TextStyle, Vec2,
};
pub use egui_phosphor::regular as icon;

/// Palette (dark, slate + violet accent).
pub mod c {
    use eframe::egui::Color32;

    pub const BG0: Color32 = Color32::from_rgb(12, 14, 19); // window / deepest
    pub const BG1: Color32 = Color32::from_rgb(19, 22, 30); // panels
    pub const BG2: Color32 = Color32::from_rgb(27, 31, 42); // widgets
    pub const BG3: Color32 = Color32::from_rgb(37, 42, 56); // hovered widgets
    pub const BG4: Color32 = Color32::from_rgb(48, 54, 71); // pressed
    pub const BORDER: Color32 = Color32::from_rgb(40, 45, 60);
    pub const TEXT: Color32 = Color32::from_rgb(222, 225, 232);
    pub const TEXT_WEAK: Color32 = Color32::from_rgb(140, 147, 165);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(92, 99, 118);
    pub const ACCENT: Color32 = Color32::from_rgb(132, 104, 255);
    pub const ACCENT_SOFT: Color32 = Color32::from_rgb(64, 52, 125);
    pub const ACCENT_TEXT: Color32 = Color32::from_rgb(196, 182, 255);
    pub const PLAY: Color32 = Color32::from_rgb(45, 212, 160);
    pub const WARN: Color32 = Color32::from_rgb(250, 190, 70);
    pub const ERROR: Color32 = Color32::from_rgb(244, 92, 110);
    pub const OK: Color32 = Color32::from_rgb(90, 214, 130);
    pub const AXIS_X: Color32 = Color32::from_rgb(240, 86, 107);
    pub const AXIS_Y: Color32 = Color32::from_rgb(120, 214, 96);
    pub const AXIS_Z: Color32 = Color32::from_rgb(80, 142, 255);
    pub const PREFAB: Color32 = Color32::from_rgb(86, 196, 255);
    pub const MODEL: Color32 = Color32::from_rgb(255, 172, 92);
    pub const SPRITE: Color32 = Color32::from_rgb(240, 120, 200);
    pub const MATERIAL: Color32 = Color32::from_rgb(120, 220, 200);
    /// Solid colliders (wireframes + inspector); triggers use [`TRIGGER`].
    pub const COLLIDER: Color32 = Color32::from_rgb(110, 235, 120);
    pub const TRIGGER: Color32 = Color32::from_rgb(255, 210, 80);
    /// One-way platforms, ramps and mesh colliders (issue #66).
    pub const ONE_WAY: Color32 = Color32::from_rgb(90, 220, 235);
    pub const RAMP: Color32 = Color32::from_rgb(175, 235, 95);
    pub const MESH_COLLIDER: Color32 = Color32::from_rgb(70, 200, 150);
    /// Character bodies and the controller's debug overlay.
    pub const CHARACTER: Color32 = Color32::from_rgb(255, 120, 220);
    /// Lights: their marker, reach and cone.
    pub const LIGHT: Color32 = Color32::from_rgb(255, 226, 130);
    /// Interior cells (rooms) and portals (doorways) — see `trino_core::vis`.
    pub const CELL: Color32 = Color32::from_rgb(120, 170, 255);
    /// Physics of an unloaded cell (issue #115).
    pub const UNLOADED: Color32 = Color32::from_rgb(110, 110, 120);
    /// A merged cluster's box.
    pub const CLUSTER: Color32 = Color32::from_rgb(190, 130, 255);
    /// A camera of the scene: its lines and its picture (issue #339).
    pub const CAMERA: Color32 = Color32::from_rgb(200, 214, 255);
    pub const PROPS: Color32 = Color32::from_rgb(120, 220, 190);
    pub const PORTAL: Color32 = Color32::from_rgb(255, 140, 90);
}

pub const RADIUS: u8 = 6;

/// Install fonts and style on the context. Call once at startup.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")).into(),
    );
    fonts.font_data.insert(
        "jetbrains".into(),
        FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "phosphor".into(),
        egui_phosphor::Variant::Regular.font_data().into(),
    );
    let fallbacks: Vec<String> = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let family = |first: &str| {
        let mut v = vec![first.to_string(), "phosphor".to_string()];
        v.extend(fallbacks.iter().cloned());
        v
    };
    fonts
        .families
        .insert(FontFamily::Proportional, family("inter"));
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), family("inter-semibold"));
    fonts
        .families
        .insert(FontFamily::Monospace, family("jetbrains"));
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Heading, FontId::new(16.0, bold())),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, 6.0);
        s.button_padding = Vec2::new(9.0, 4.0);
        s.interact_size = Vec2::new(36.0, 24.0);
        s.indent = 16.0;
        s.window_margin = Margin::same(12);
        s.menu_margin = Margin::same(6);
        s.combo_width = 140.0;
        s.slider_width = 120.0;
        s.icon_width = 15.0;
        s.icon_spacing = 6.0;
        s.tooltip_width = 320.0;

        style.animation_time = 0.14;
        style.interaction.tooltip_delay = 0.35;

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = None;
        v.panel_fill = c::BG1;
        v.window_fill = c::BG1;
        v.faint_bg_color = Color32::from_rgb(23, 26, 35);
        v.extreme_bg_color = c::BG0;
        v.code_bg_color = c::BG0;
        v.text_edit_bg_color = Some(c::BG0);
        v.window_stroke = Stroke::new(1.0, c::BORDER);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(140),
        };
        v.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(120),
        };
        v.hyperlink_color = c::ACCENT_TEXT;
        v.warn_fg_color = c::WARN;
        v.error_fg_color = c::ERROR;
        v.selection.bg_fill = c::ACCENT_SOFT;
        v.selection.stroke = Stroke::new(1.0, c::ACCENT_TEXT);
        v.striped = false;
        v.indent_has_left_vline = true;
        v.collapsing_header_frame = false;
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;

        let r = CornerRadius::same(RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c::BG1;
        w.noninteractive.weak_bg_fill = c::BG1;
        w.noninteractive.bg_stroke = Stroke::new(1.0, c::BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, c::TEXT_WEAK);
        w.noninteractive.corner_radius = r;

        w.inactive.bg_fill = c::BG2;
        w.inactive.weak_bg_fill = c::BG2;
        w.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(46, 52, 68));
        w.inactive.fg_stroke = Stroke::new(1.0, c::TEXT);
        w.inactive.corner_radius = r;

        w.hovered.bg_fill = c::BG3;
        w.hovered.weak_bg_fill = c::BG3;
        w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(70, 76, 98));
        w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        w.hovered.corner_radius = r;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = c::BG4;
        w.active.weak_bg_fill = c::BG4;
        w.active.bg_stroke = Stroke::new(1.0, c::ACCENT);
        w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        w.active.corner_radius = r;
        w.active.expansion = 0.0;

        w.open.bg_fill = c::BG3;
        w.open.weak_bg_fill = c::BG3;
        w.open.bg_stroke = Stroke::new(1.0, c::BORDER);
        w.open.fg_stroke = Stroke::new(1.0, c::TEXT);
        w.open.corner_radius = r;
    });
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Dock look: flat tab bar, accent underline on the active tab.
pub fn dock_style(style: &egui::Style) -> egui_dock::Style {
    let mut d = egui_dock::Style::from_egui(style);
    d.main_surface_border_stroke = Stroke::NONE;
    d.dock_area_padding = Some(Margin::same(4));
    d.separator.width = 3.0;
    d.separator.extra = 60.0;
    d.separator.color_idle = c::BG0;
    d.separator.color_hovered = c::ACCENT_SOFT;
    d.separator.color_dragged = c::ACCENT;
    d.tab_bar.bg_fill = c::BG0;
    d.tab_bar.height = 30.0;
    d.tab_bar.hline_color = c::BG0;
    d.tab_bar.corner_radius = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    d.tab.spacing = 2.0;
    d.tab.hline_below_active_tab_name = true;
    d.tab.minimum_width = Some(84.0);
    let round_top = CornerRadius {
        nw: 7,
        ne: 7,
        sw: 0,
        se: 0,
    };
    for (t, fill, text) in [
        (&mut d.tab.active, c::BG1, c::TEXT),
        (&mut d.tab.focused, c::BG1, Color32::WHITE),
        (&mut d.tab.active_with_kb_focus, c::BG1, c::TEXT),
        (&mut d.tab.focused_with_kb_focus, c::BG1, Color32::WHITE),
        (&mut d.tab.inactive, c::BG0, c::TEXT_FAINT),
        (&mut d.tab.inactive_with_kb_focus, c::BG0, c::TEXT_FAINT),
        (&mut d.tab.hovered, c::BG2, c::TEXT_WEAK),
    ] {
        t.bg_fill = fill;
        t.text_color = text;
        t.outline_color = Color32::TRANSPARENT;
        t.corner_radius = round_top;
    }
    d.tab.tab_body.inner_margin = Margin::same(8);
    d.tab.tab_body.stroke = Stroke::NONE;
    d.tab.tab_body.corner_radius = CornerRadius {
        nw: 0,
        ne: 8,
        sw: 8,
        se: 8,
    };
    d.overlay.selection_color = c::ACCENT.gamma_multiply(0.35);
    d
}

// ---------------------------------------------------------------- widgets --

/// Small caps-ish section title with an icon.
pub fn section_title(ui: &mut egui::Ui, glyph: &str, text: &str) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(format!("{glyph}  {}", text.to_uppercase()))
            .size(11.0)
            .color(c::TEXT_FAINT)
            .family(bold()),
    );
}

/// The sections that only show what they have, by id, and why.
#[derive(Clone)]
struct Locked(&'static [&'static str], String);

const LOCKED: &str = "sections nobody can edit";

/// From here to [`unlock`], the [`component`]s called one of `ids` show what
/// they have and take no edit; `why` is said in them.
pub fn lock(ui: &egui::Ui, ids: &'static [&'static str], why: String) {
    ui.data_mut(|d| d.insert_temp(egui::Id::new(LOCKED), Locked(ids, why)));
}

pub fn unlock(ui: &egui::Ui) {
    ui.data_mut(|d| d.remove::<Locked>(egui::Id::new(LOCKED)));
}

/// A card-like collapsible component section (inspector).
pub fn component<R>(
    ui: &mut egui::Ui,
    id: &str,
    glyph: &str,
    tint: Color32,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    component_open(ui, id, glyph, tint, title, true, add)
}

/// [`component`] that starts collapsed unless `open`.
pub fn component_open<R>(
    ui: &mut egui::Ui,
    id: &str,
    glyph: &str,
    tint: Color32,
    title: &str,
    open: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let mut out = None;
    egui::Frame::new()
        .fill(c::BG2.gamma_multiply(0.55))
        .stroke(Stroke::new(1.0, c::BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 2.0);
            // A title that does not fit is cut, and whole under the pointer
            // (and for a screen reader).
            let room = ui.available_width() - ui.spacing().indent - ui.spacing().button_padding.x;
            let text = RichText::new(format!("{glyph}  {title}"))
                .color(tint)
                .family(bold());
            let text = egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                room,
                egui::TextStyle::Button,
            );
            let cut = text.elided;
            let header = egui::CollapsingHeader::new(text)
                .id_salt(id)
                .default_open(open)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    let locked = ui.data(|d| d.get_temp::<Locked>(egui::Id::new(LOCKED)));
                    if let Some(Locked(_, why)) = locked.filter(|l| l.0.contains(&id)) {
                        ui.label(RichText::new(why).size(11.5).color(c::TEXT_FAINT));
                        ui.disable();
                    }
                    out = Some(add(ui));
                });
            if cut {
                header.header_response.on_hover_text(title);
            }
        });
    ui.add_space(6.0);
    out
}

/// [`icon_button`] whose accessible name is `name` (the tooltip too):
/// screen readers and the UI tests find it by that, not by the glyph.
pub fn named_icon_button(ui: &mut egui::Ui, glyph: &str, name: &str) -> egui::Response {
    let r = icon_button(ui, glyph, name);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    r
}

/// Frameless icon button with hover background and tooltip.
pub fn icon_button(ui: &mut egui::Ui, glyph: &str, tooltip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(glyph).size(15.0))
            .frame_when_inactive(false)
            .min_size(Vec2::new(26.0, 24.0)),
    )
    .on_hover_text(tooltip)
}

/// Toggle-able icon button (filled accent when on).
pub fn toggle_icon(ui: &mut egui::Ui, on: bool, glyph: &str, tooltip: &str) -> egui::Response {
    let text =
        RichText::new(glyph)
            .size(15.0)
            .color(if on { Color32::WHITE } else { c::TEXT_WEAK });
    let mut b = egui::Button::new(text).min_size(Vec2::new(28.0, 24.0));
    b = if on {
        b.fill(c::ACCENT_SOFT).stroke(Stroke::new(1.0, c::ACCENT))
    } else {
        b.frame_when_inactive(false)
    };
    ui.add(b).on_hover_text(tooltip)
}

/// What a drag released over `resp` carries, when it is a `T`.
/// (`dnd_release_payload` takes a payload of any other type too, and gives
/// `None`: a widget that accepts two kinds would lose the second.)
pub fn dropped<T: std::any::Any + Send + Sync>(resp: &egui::Response) -> Option<std::sync::Arc<T>> {
    egui::DragAndDrop::has_payload_of_type::<T>(&resp.ctx)
        .then(|| resp.dnd_release_payload::<T>())
        .flatten()
}

/// Accent-filled primary button.
pub fn primary_button(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(text.into())
                .color(Color32::WHITE)
                .family(bold()),
        )
        .fill(c::ACCENT)
        .min_size(Vec2::new(0.0, 28.0)),
    )
}

/// Rounded status pill.
pub fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(RichText::new(text).size(11.5).color(fg)))
        .response
}

/// One labeled XYZ row of drag values with colored axis tags.
/// Returns true when any component changed.
pub fn vec3_row(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut [f32; 3],
    speed: f64,
    suffix: &str,
) -> bool {
    let plain = |ui: &mut egui::Ui| row_label(ui, label);
    vec3_row_with(ui, label, plain, v, (speed, suffix), &|_, add| add())
}

/// [`vec3_row`] whose label is `head`, each of its three numbers drawn by
/// what `each` is given with its place.
pub fn vec3_row_with(
    ui: &mut egui::Ui,
    label: &str,
    head: impl FnOnce(&mut egui::Ui),
    v: &mut [f32; 3],
    (speed, suffix): (f64, &str),
    each: &dyn Fn(usize, &mut dyn FnMut()),
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        head(ui);
        // label + 3 × (tag + field), with 3 px gaps between all 7 items.
        let w = ((ui.available_width() - 3.0 * 12.0 - 6.0 * 3.0 - 2.0) / 3.0)
            .floor()
            .max(26.0);
        // A field grows past `w` to fit its text: in a narrow panel show
        // fewer decimals and pad less (-10.5 must fit in ~45 px).
        let decimals = if w < 52.0 {
            1
        } else if w < 64.0 {
            2
        } else {
            3
        };
        if w < 64.0 {
            ui.spacing_mut().button_padding.x = 2.0;
        }
        for (i, (axis, col)) in [("X", c::AXIS_X), ("Y", c::AXIS_Y), ("Z", c::AXIS_Z)]
            .into_iter()
            .enumerate()
        {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(12.0, 22.0), egui::Sense::hover());
            ui.painter().rect_filled(
                rect.shrink2(Vec2::new(0.0, 4.0)),
                CornerRadius::same(3),
                col.gamma_multiply(0.9),
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                axis,
                FontId::new(9.5, bold()),
                c::BG0,
            );
            each(i, &mut || {
                let r = ui.add_sized(
                    [w, 22.0],
                    drag(&mut v[i])
                        .speed(speed)
                        .suffix(suffix)
                        .max_decimals(decimals),
                );
                // (`Rotation Y`: its own name in the accessibility tree.)
                let name = format!("{label} {axis}");
                ui.ctx()
                    .accesskit_node_builder(r.id, |node| node.set_label(name));
                changed |= r.changed();
            });
        }
    });
    changed
}

/// Lay `add` out in a box exactly `width` wide (in a row). A truncating
/// `ComboBox` sizes its text to the space *available*, not to its
/// `.width()`, so a combo followed by a button needs this box to stop at
/// its width.
pub fn fixed_width<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = width.max(1.0);
    ui.allocate_ui_with_layout(
        Vec2::new(width, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_max_width(width);
            add(ui)
        },
    )
    .inner
}

/// Width of a property row's label: 64 px, less in a narrow panel.
pub fn label_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.3).clamp(40.0, 64.0).floor()
}

/// Labeled property row: label + widget. The row never grows past the
/// panel: long texts truncate (with "…") and sliders shrink to fit
/// (`layout_audit` checks it at the editor's minimum window size).
pub fn prop<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    prop_with(ui, |ui| row_label(ui, label), add)
}

/// The label of a property row, in its column.
pub fn row_label(ui: &mut egui::Ui, label: &str) {
    ui.add_sized(
        [label_width(ui), 22.0],
        egui::Label::new(RichText::new(label).color(c::TEXT_WEAK)).truncate(),
    );
}

/// [`prop`] whose label is `head`.
pub fn prop_with<R>(
    ui: &mut egui::Ui,
    head: impl FnOnce(&mut egui::Ui),
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        head(ui);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        // A slider is its track plus a value box (~60 px with a suffix).
        ui.spacing_mut().slider_width = (ui.available_width() - 72.0).clamp(30.0, 120.0);
        add(ui)
    })
    .inner
}

/// Rows of one height, of a list that can be as long as a scene (issue
/// #329): past [`ALL_ROWS`], the ones out of sight take their room and
/// nothing else. `row` draws one and gives what it drew.
pub fn rows<T>(
    ui: &mut egui::Ui,
    list: impl IntoIterator<Item = T, IntoIter: ExactSizeIterator>,
    mut row: impl FnMut(&mut egui::Ui, T) -> egui::Response,
) {
    let list = list.into_iter();
    let long = list.len() > ALL_ROWS;
    let mut size = None;
    for of in list {
        if let Some(size) = size.filter(|_| long)
            && !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size))
        {
            ui.allocate_space(size);
            continue;
        }
        let r = row(ui, of);
        size = size.or(Some(r.rect.size()));
    }
}

/// The longest list [`rows`] draws whole.
const ALL_ROWS: usize = 300;

/// Centered hint for empty panels.
pub fn empty_state(ui: &mut egui::Ui, glyph: &str, title: &str, hint: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.25).max(12.0));
        ui.label(RichText::new(glyph).size(34.0).color(c::TEXT_FAINT));
        ui.add_space(4.0);
        ui.label(RichText::new(title).color(c::TEXT_WEAK).family(bold()));
        ui.label(RichText::new(hint).size(12.0).color(c::TEXT_FAINT));
    });
}

/// Search box with a magnifier icon and a hint.
pub fn search_box(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    egui::Frame::new()
        .fill(c::BG0)
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(8, 2))
        .stroke(Stroke::new(1.0, c::BORDER))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::MAGNIFYING_GLASS).color(c::TEXT_FAINT));
                // (Room for the button that clears it: past the box's width
                // it pushed what stands beside the box to another row.)
                let clear = match text.is_empty() {
                    true => 0.0,
                    false => {
                        let s = ui.spacing();
                        (15.0 + 2.0 * s.button_padding.x).max(26.0) + s.item_spacing.x
                    }
                };
                let r = ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text(hint)
                        .frame(egui::Frame::NONE)
                        .desired_width(ui.available_width() - clear),
                );
                if !text.is_empty() && icon_button(ui, icon::X, "Clear").clicked() {
                    text.clear();
                }
                r
            })
            .inner
        })
        .inner
}

/// sRGB color button for `[u8; 4]` (with alpha).
///
/// The color is edited unmultiplied: through a premultiplied `Color32` an
/// alpha of 10 drifts the RGB and an alpha of 0 saves it as black. The
/// picker's HSV lives in egui's temp data beside the bytes it came from (so
/// a gray keeps its hue while dragging), and a change that leaves hue,
/// saturation and value alone (the alpha slider) writes only the alpha byte.
pub fn color_rgba(ui: &mut egui::Ui, rgba: &mut [u8; 4]) -> bool {
    let key = ui.auto_id_with("trino-rgba-hsva");
    let mut hsva = ui
        .data(|d| d.get_temp::<([u8; 4], egui::ecolor::Hsva)>(key))
        .filter(|(bytes, _)| bytes == rgba)
        .map(|(_, h)| h)
        .unwrap_or_else(|| egui::ecolor::Hsva::from_srgba_unmultiplied(*rgba));
    let before = hsva;
    let changed = egui::color_picker::color_edit_button_hsva(
        ui,
        &mut hsva,
        egui::color_picker::Alpha::OnlyBlend,
    )
    .changed();
    if changed {
        apply_hsva_edit(rgba, before, hsva);
        ui.data_mut(|d| d.insert_temp(key, (*rgba, hsva)));
        several::wrote();
    }
    several_colors(ui);
    changed
}

/// (The button shows one of them: the dash says there are others.)
fn several_colors(ui: &mut egui::Ui) {
    if several::mixed() {
        ui.label(RichText::new(several::DASH).color(c::TEXT_WEAK));
    }
}

/// Write the picker's edit (`before` to `after`) into `rgba`: an edit that
/// left hue, saturation and value alone (the alpha slider) writes only the
/// alpha byte, so the RGB bytes survive any alpha, 0 included.
pub(crate) fn apply_hsva_edit(
    rgba: &mut [u8; 4],
    before: egui::ecolor::Hsva,
    after: egui::ecolor::Hsva,
) {
    let out = after.to_srgba_unmultiplied();
    if (after.h, after.s, after.v) == (before.h, before.s, before.v) {
        rgba[3] = out[3];
    } else {
        *rgba = out;
    }
}

/// sRGB color button for `[u8; 3]`.
pub fn color_rgb(ui: &mut egui::Ui, rgb: &mut [u8; 3]) -> bool {
    let mut c = [rgb[0], rgb[1], rgb[2]];
    let changed = ui.color_edit_button_srgb(&mut c).changed();
    if changed {
        *rgb = c;
        several::wrote();
    }
    several_colors(ui);
    changed
}

/// What the widgets of a row show and tell when the row stands for the same
/// field of several entities (issue #330). They read it from here, and not
/// from a parameter, so that a widget is the same one in every panel.
pub mod several {
    use std::cell::Cell;

    thread_local! {
        static MIXED: Cell<bool> = const { Cell::new(false) };
        static WROTE: Cell<bool> = const { Cell::new(false) };
        static MOVED: Cell<bool> = const { Cell::new(false) };
    }

    /// What stands for a value the entities don't have in common.
    pub const DASH: &str = "\u{2014}";

    /// Whether the row being drawn has more than one value.
    pub fn mixed() -> bool {
        MIXED.get()
    }

    /// Somebody chose a value in the row, the one it had included.
    pub fn wrote() {
        WROTE.set(true);
    }

    /// The number just drawn went up or down from what it was, by a drag or by
    /// a step: nobody chose the one it has now. `before` is what
    /// [`has_written`] said before it was drawn.
    pub fn moved(before: bool) {
        WROTE.set(before);
        MOVED.set(true);
    }

    pub fn has_written() -> bool {
        WROTE.get()
    }

    /// Whether a number was [`moved`] since this was asked.
    pub fn take_moved() -> bool {
        MOVED.replace(false)
    }

    /// Draw a row, or a part of one; whether somebody chose a value in it.
    pub fn row<R>(mixed: bool, add: impl FnOnce() -> R) -> (R, bool) {
        let before = (MIXED.replace(mixed), WROTE.replace(false));
        let r = add();
        MIXED.set(before.0);
        (r, WROTE.replace(before.1))
    }

    /// `text`, or a dash for several.
    pub fn shown(text: &str) -> &str {
        if mixed() { DASH } else { text }
    }
}

/// A box to tick ([`several`]: neither ticked nor not, and a click ticks it
/// for all).
pub fn check(ui: &mut egui::Ui, on: &mut bool, text: &str) -> egui::Response {
    let mixed = several::mixed();
    let r = ui.add(egui::Checkbox::new(on, text).indeterminate(mixed));
    if r.changed() {
        *on |= mixed;
        several::wrote();
    }
    r
}

/// One of the options of a list; true when it is clicked.
pub fn option(ui: &mut egui::Ui, now: bool, text: impl Into<egui::WidgetText>) -> bool {
    option_response(ui, now, text).clicked()
}

/// [`option`], for one with more to say.
pub fn option_response(
    ui: &mut egui::Ui,
    now: bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    let r = ui.selectable_label(now && !several::mixed(), text.into());
    if r.clicked() {
        several::wrote();
    }
    r
}

/// A line of text. With [`several`] values it starts empty.
pub fn text(ui: &mut egui::Ui, v: &mut String, width: f32) -> egui::Response {
    if !several::mixed() {
        let r = ui.add(egui::TextEdit::singleline(v).desired_width(width));
        if r.changed() {
            several::wrote();
        }
        return r;
    }
    let mut typed = String::new();
    let edit = egui::TextEdit::singleline(&mut typed);
    let r = ui.add(edit.hint_text(several::DASH).desired_width(width));
    if r.changed() {
        *v = typed;
        several::wrote();
    }
    r
}

/// A number to drag or type in ([`drag`]).
pub struct Drag<'a> {
    inner: egui::DragValue<'a>,
    suffix: String,
    /// What an edit is held to: egui holds what is dragged and typed to its
    /// own range, but neither the arrow keys nor a screen reader's steps.
    limits: std::rc::Rc<std::cell::Cell<(f64, f64)>>,
}

/// A track with its number ([`slider`], [`view_slider`]).
pub struct Slider<'a>(egui::Slider<'a>);

/// Builder methods passed on to egui's widget.
macro_rules! forward {
    ($($name:ident($arg:ident: $ty:ty)),* $(,)?) => {
        $(pub fn $name(self, $arg: $ty) -> Self {
            Self(self.0.$name($arg))
        })*
    };
}

impl Drag<'_> {
    pub fn prefix(mut self, text: impl ToString) -> Self {
        self.inner = self.inner.prefix(text.to_string());
        self
    }

    pub fn suffix(mut self, text: impl ToString) -> Self {
        self.suffix = text.to_string();
        self
    }

    pub fn speed(mut self, v: impl Into<f64>) -> Self {
        self.inner = self.inner.speed(v);
        self
    }

    pub fn min_decimals(mut self, n: usize) -> Self {
        self.inner = self.inner.min_decimals(n);
        self
    }

    pub fn max_decimals(mut self, n: usize) -> Self {
        self.inner = self.inner.max_decimals(n);
        self
    }

    pub fn range<N: egui::emath::Numeric>(mut self, range: std::ops::RangeInclusive<N>) -> Self {
        let (a, b) = (range.start().to_f64(), range.end().to_f64());
        self.limits.set((a.min(b), a.max(b)));
        self.inner = self.inner.range(range);
        self
    }
}

impl<'a> Slider<'a> {
    forward!(
        suffix(text: impl ToString),
        text(text: impl Into<egui::WidgetText>),
        max_decimals(n: usize),
        step_by(step: f64),
        logarithmic(on: bool),
        show_value(on: bool),
        trailing_fill(on: bool),
    );

    pub fn custom_formatter(
        self,
        f: impl Fn(f64, std::ops::RangeInclusive<usize>) -> String + 'a,
    ) -> Self {
        Self(self.0.custom_formatter(f))
    }
}

/// Forget the text of the number box `id` once it is left.
///
/// Each edit was stored as it was typed. What egui keeps is the text the box
/// showed, and it stores that once more when the focus leaves, inside the
/// range and with the decimals shown: a click and a Tab, with nothing typed,
/// would change the value.
fn forget_text(ui: &egui::Ui, id: egui::Id) {
    // (These take the focus away inside the widget, in this same frame. A box
    // that keeps it shows its value anew.)
    let leaving = ui.input(|i| {
        i.events.iter().any(|e| match e {
            egui::Event::Key { key, pressed, .. } => *pressed && *key == egui::Key::Tab,
            egui::Event::AccessKitActionRequest(r) => r.action == egui::accesskit::Action::Focus,
            _ => false,
        })
    });
    if leaving || !ui.memory(|m| m.has_focus(id)) {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// Whether the number box `id` is about to be stepped: by the arrow keys, or
/// by a screen reader's.
fn steps(ui: &egui::Ui, id: egui::Id) -> bool {
    use egui::accesskit::Action;
    let focused = ui.memory(|m| m.has_focus(id));
    ui.input(|i| {
        let key = |k| focused && i.key_pressed(k);
        key(egui::Key::ArrowUp)
            || key(egui::Key::ArrowDown)
            || i.has_accesskit_action_request(id, Action::Increment)
            || i.has_accesskit_action_request(id, Action::Decrement)
    })
}

impl egui::Widget for Drag<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let id = ui.next_auto_id();
        forget_text(ui, id);
        let steps = steps(ui, id);
        let wrote = several::has_written();
        // (While it is dragged, the number says where the drag is.)
        let r = match several::mixed() && !ui.ctx().is_being_dragged(id) {
            true => ui.add(self.inner.custom_formatter(|_, _| several::DASH.into())),
            false => ui.add(self.inner.suffix(self.suffix)),
        };
        if r.changed() && (steps || r.dragged()) {
            several::moved(wrote);
        }
        r
    }
}

impl egui::Widget for Slider<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        // The number box is inside: its id is known once it has the focus.
        let number = ui.next_auto_id().with("number box");
        if let Some(id) = ui.data(|d| d.get_temp::<egui::Id>(number)) {
            forget_text(ui, id);
        }
        let several = several::mixed() && !ui.ctx().is_being_dragged(ui.next_auto_id());
        let r = ui.add(match several {
            true => self
                .0
                .custom_formatter(|_, _| several::DASH.into())
                .custom_parser(typed),
            false => self.0,
        });
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(number, r.id));
        }
        r
    }
}

/// The number typed in the box of a slider that shows several values: a
/// choice, though it is the one the slider has (egui sets only another).
fn typed(text: &str) -> Option<f64> {
    let text = text.replace('\u{2212}', "-");
    let v = text.split_whitespace().collect::<String>().parse().ok();
    if v.is_some() {
        several::wrote();
    }
    v
}

/// A slider bound straight to scene or material data: showing it never
/// changes the value, even one outside `range`; only an edit is held to it.
pub fn slider<N: egui::emath::Numeric>(
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
) -> Slider<'_> {
    let ends = range.start().to_f64()..=range.end().to_f64();
    // (egui sets a value only when somebody puts one there, the one it has
    // included.)
    let set = move |edit: Option<f64>| {
        if let Some(v) = edit {
            *value = N::from_f64(v);
            several::wrote();
        }
        value.to_f64()
    };
    let slider = egui::Slider::from_get_set(ends, set).clamping(egui::SliderClamping::Edits);
    Slider(if N::INTEGRAL {
        slider.integer()
    } else {
        slider
    })
}

/// A slider over the editor's own state (a frame, a zoom): it keeps the value
/// inside `range`, whose ends may move.
pub fn view_slider<N: egui::emath::Numeric>(
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
) -> Slider<'_> {
    Slider(egui::Slider::new(value, range))
}

/// A drag value bound straight to scene or material data: like [`slider`],
/// it never rewrites a value just by showing it, or by taking the focus; an
/// edit is held to the range, however it is made.
pub fn drag<N: egui::emath::Numeric>(value: &mut N) -> Drag<'_> {
    let limits = std::rc::Rc::new(std::cell::Cell::new((f64::NEG_INFINITY, f64::INFINITY)));
    let held = limits.clone();
    // (egui sets a value only when an edit changed it.)
    let inner = egui::DragValue::from_get_set(move |edit| {
        if let Some(v) = edit {
            let (lo, hi) = held.get();
            *value = N::from_f64(v.max(lo).min(hi));
            several::wrote();
        }
        value.to_f64()
    })
    .clamp_existing_to_range(false);
    let drag = Drag {
        inner,
        suffix: String::new(),
        limits,
    };
    if N::INTEGRAL {
        // As `DragValue::new` has it.
        drag.max_decimals(0).range(N::MIN..=N::MAX).speed(0.25)
    } else {
        drag
    }
}

/// Lerp two colors (animations).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of a list drawn at a scroll offset, and the list's height.
    fn drawn(n: usize, offset: f32) -> (Vec<usize>, f32) {
        let (mut drawn, mut height) = (Vec::new(), 0.0);
        let _ = egui::Context::default().run_ui(Default::default(), |ui| {
            let area = egui::ScrollArea::vertical().max_height(200.0);
            let shown = area.vertical_scroll_offset(offset).show(ui, |ui| {
                rows(ui, 0..n, |ui, i| {
                    drawn.push(i);
                    ui.selectable_label(false, format!("row {i}"))
                });
            });
            height = shown.content_size.y;
        });
        (drawn, height)
    }

    #[test]
    fn a_long_list_draws_the_rows_in_sight_and_is_as_high() {
        let (all, short) = drawn(300, 0.0);
        assert_eq!(all, (0..300).collect::<Vec<_>>());
        let (top, long) = drawn(30_000, 0.0);
        assert!(top.len() < 30, "{top:?}");
        let row = short - drawn(299, 0.0).1;
        assert_eq!(long, short + row * 29_700.0);
        let (end, _) = drawn(30_000, long - 200.0);
        assert!(end.len() < 30 && end.last() == Some(&29_999), "{end:?}");
    }
}
