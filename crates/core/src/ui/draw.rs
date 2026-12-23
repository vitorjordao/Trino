//! Drawing a laid-out screen with the 2D calls every backend has. Nothing
//! here is per target: the N64 gets the same fills, sprites and glyphs as
//! the PC (its text as glyph runs, its rects as fills).

use core::fmt::Write as _;

use super::layout::{LABEL_LEN, TRACK_MIN, fit_prefix, floor, image_rect, round, wrap};
use super::node::{NodeKind, Overflow, VAlign};
use super::values::{UiValue, UiValues};
use super::{Slot, UiEnv, UiNode, UiScreen, flags};
use super::{SlotData, UiCore};
use crate::math::{Color, Rect, Vec2, Vec3};
use crate::math3d;
use crate::render::{
    Material, ModelParams, Renderer, Screen, SpriteParams, TextAlign, TextParams, Transform3,
};
use crate::render3d::Camera3;
use crate::text::TextBuf;

/// The text a node shows: its key in the current language (else its own
/// text, else the key), with the bound value put in for `{}` (or after it).
pub(super) fn label<'b, const V: usize>(
    screen: &UiScreen<'b>,
    values: &UiValues<V>,
    env: &'b UiEnv<'_>,
    n: &UiNode<'b>,
    item: u16,
    buf: &'b mut TextBuf<LABEL_LEN>,
) -> &'b str {
    let _ = screen;
    let template = if n.key.is_empty() {
        n.text
    } else {
        match env.strings.get(n.key) {
            Some(t) => t,
            None if !n.text.is_empty() => n.text,
            None => n.key,
        }
    };
    let bound = !n.bind.is_empty()
        && !matches!(
            n.kind,
            NodeKind::Toggle | NodeKind::List { .. } | NodeKind::Image { .. }
        );
    if !bound {
        return template;
    }
    buf.clear();
    // `{}` marks the value's place; without one it follows the text.
    let (before, after) = match template.find("{}") {
        Some(at) => (&template[..at], &template[at + 2..]),
        None => (template, ""),
    };
    let _ = buf.write_str(before);
    if !template.is_empty() && !template.contains("{}") {
        let _ = buf.write_str(" ");
    }
    match super::values::lookup(values, env.data, n.bind, item) {
        Some(UiValue::Int(v)) => push_int(buf, v),
        Some(UiValue::Bool(b)) => {
            let _ = buf.write_str(if b { "On" } else { "Off" });
        }
        Some(UiValue::Text(t)) => {
            let _ = buf.write_str(t.as_str());
        }
        None => {}
    }
    let _ = buf.write_str(after);
    buf.as_str()
}

/// `v` in decimal, without `core::fmt` (its machinery costs tens of
/// microseconds a call on the N64, and a layout builds every label).
fn push_int<const L: usize>(buf: &mut TextBuf<L>, v: i32) {
    let mut digits = [0u8; 11];
    let mut at = digits.len();
    let mut n = v.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if v < 0 {
        at -= 1;
        digits[at] = b'-';
    }
    // ASCII digits are always UTF-8.
    let _ = buf.write_str(core::str::from_utf8(&digits[at..]).unwrap_or(""));
}

/// Most lines a wrapped text draws.
const MAX_LINES: usize = 16;

/// Whether this build can clip a scroll box's partly visible rows. The
/// consoles have no scissor ([`crate::Caps::scissor`]), so the code is not
/// built into them (on the N64 code is RAM).
pub(super) const CLIPS: bool = cfg!(not(any(target_os = "none", target_os = "horizon")));

/// Colors and state of a control this frame.
struct Look {
    fill: Option<Color>,
    text: Color,
    focused: bool,
}

impl UiCore<[SlotData]> {
    /// Lay out (when anything changed) and draw the whole screen: the main
    /// screen's nodes where the renderer is now, then — when the screen has
    /// bottom-screen nodes and the target a second screen — the bottom's,
    /// after [`Renderer::on_screen`]. Reports [`Renderer::ui_stats`].
    pub fn draw(&mut self, renderer: &mut dyn Renderer, screen: &UiScreen<'_>, env: &UiEnv<'_>) {
        self.prepare(renderer, screen, env);
        self.stats.draws = 0;
        self.draw_slots(renderer, screen, env, Screen::Top);
        if self.slots().iter().any(|s| s.on == Screen::Bottom) && renderer.on_screen(Screen::Bottom)
        {
            self.draw_slots(renderer, screen, env, Screen::Bottom);
        }
        renderer.ui_stats(self.stats);
    }

    /// Draw only the nodes on `which` (the renderer must already be on
    /// it): for games that draw their own content on the bottom screen
    /// between the two halves.
    pub fn draw_on(
        &mut self,
        renderer: &mut dyn Renderer,
        screen: &UiScreen<'_>,
        env: &UiEnv<'_>,
        which: Screen,
    ) {
        self.prepare(renderer, screen, env);
        if which == Screen::Top {
            self.stats.draws = 0;
        }
        self.draw_slots(renderer, screen, env, which);
        renderer.ui_stats(self.stats);
    }

    /// Lay `screen` out when anything changed and scroll a focus set from
    /// outside ([`set_focus_item`](Self::set_focus_item)) into view,
    /// without drawing: a game reads [`rect_of_item`](Self::rect_of_item)
    /// to draw its own art under the screen, then [`draw`](Self::draw)
    /// (which lays out nothing more while the inputs stay the same).
    pub fn prepare(&mut self, renderer: &mut dyn Renderer, screen: &UiScreen<'_>, env: &UiEnv<'_>) {
        let measure: &dyn Renderer = renderer;
        if self.needs_layout(screen, env) {
            self.layout(screen, env, measure);
        }
        // A focus set from outside scrolls into view now, not a frame late.
        if core::mem::take(&mut self.reveal)
            && let Some(at) = self.focus_slot()
        {
            self.scroll_into_view(at);
            if self.needs_layout(screen, env) {
                self.layout(screen, env, measure);
            }
        }
    }

    fn draw_slots(
        &mut self,
        r: &mut dyn Renderer,
        screen: &UiScreen<'_>,
        env: &UiEnv<'_>,
        which: Screen,
    ) {
        let focus = self.focus_slot();
        let pressed = self.pressed;
        // High contrast: the theme's colors over the screen's and the
        // nodes' own (images and 3D models keep theirs).
        let hc = env.access.high_contrast;
        let themed = UiScreen {
            theme: env.access.theme(&screen.theme),
            ..*screen
        };
        let screen = if hc { &themed } else { screen };
        let icons = env.access.cvd != crate::access::CvdMode::Off;
        // Stereo layer depth (issue #63): set only where it changes, so a
        // screen without depths makes no extra call.
        let mut depth = 0i8;
        for i in 0..self.count {
            let slot = self.per[i].slot;
            if slot.on != which {
                continue;
            }
            // Scrolled partly out of its box: drawn under a scissor where
            // the renderer takes one, else not at all.
            let mut restore = None;
            if self.hidden(i) {
                if !CLIPS {
                    continue;
                }
                let Some(clip) = self.partly_shown(screen, i) else {
                    continue;
                };
                let outer = r.scissor();
                let clip = outer.map_or(clip, |o| o.intersection(&clip));
                r.set_scissor(Some(clip));
                // A console, or a renderer that wraps another without
                // passing the scissor on, would draw the whole row.
                self.cuts_drawn = r.scissor() == Some(clip);
                if !self.cuts_drawn {
                    r.set_scissor(outer);
                    continue;
                }
                restore = Some(outer);
            }
            if slot.depth != depth {
                depth = slot.depth;
                r.set_layer_depth(crate::stereo::LayerDepth(depth));
            }
            let mut n = screen.node(slot.node as usize);
            if hc && !matches!(n.kind, NodeKind::Image { .. } | NodeKind::Model3d { .. }) {
                n.color = None;
            }
            let rect = self.per[i].rect;
            let is_focus = focus == Some(i);
            let is_pressed = is_focus
                && (pressed == Some((slot.node, slot.item))
                    || (self.accept_down && n.kind.is_focusable()));
            let look = self.look(screen, &n, &slot, is_focus, is_pressed);
            let scale = self.frames[which.index() as usize].scale;
            match n.kind {
                NodeKind::Rect {
                    border,
                    border_color,
                } => {
                    self.fill(r, rect, n.color.unwrap_or(screen.theme.panel));
                    let border_color = if hc {
                        screen.theme.accent
                    } else {
                        border_color
                    };
                    if border > 0 && border_color.a > 0 {
                        self.outline(r, rect, round(border as f32 * scale).max(1.0), border_color);
                    }
                }
                NodeKind::Text => {
                    let content = inset_px(rect, &n, scale);
                    let color = n.color.unwrap_or(screen.theme.text);
                    self.text(r, screen, env, &n, &slot, content, color, scale);
                }
                NodeKind::Button => {
                    if let Some(fill) = look.fill {
                        self.fill(r, rect, fill);
                    }
                    if look.focused {
                        self.focus_ring(r, rect, screen, scale);
                    } else if hc && !slot.has(flags::DISABLED) {
                        self.outline(r, rect, round(scale).max(1.0), screen.theme.text);
                    }
                    let content = inset_px(rect, &n, scale);
                    self.text(r, screen, env, &n, &slot, content, look.text, scale);
                }
                NodeKind::Toggle => {
                    if let Some(fill) = look.fill {
                        self.fill(r, rect, fill);
                    }
                    if look.focused {
                        self.focus_ring(r, rect, screen, scale);
                    } else if hc && !slot.has(flags::DISABLED) {
                        self.outline(r, rect, round(scale).max(1.0), screen.theme.text);
                    }
                    let content = inset_px(rect, &n, scale);
                    let (f, px) = sized_font(
                        screen,
                        env,
                        &n,
                        text_scale(screen, &n) * scale * self.text_mul,
                    );
                    let lh = r.measure_text(f, "", px).y;
                    let side = lh.min(content.size.y).max(scale);
                    let bx = Rect::new(
                        content.pos.x,
                        floor(content.pos.y + (content.size.y - side) * 0.5),
                        side,
                        side,
                    );
                    self.fill(r, bx, look.text);
                    let s1 = scale.max(1.0);
                    self.fill(r, shrink(bx, s1), Color::rgb(16, 18, 26));
                    let on = super::values::lookup(&self.values, env.data, n.bind, slot.item)
                        .is_some_and(|v| v.truthy());
                    if on {
                        self.fill(r, shrink(bx, 2.0 * s1), screen.theme.accent);
                    }
                    let gap = super::layout::INNER_GAP * scale;
                    let label = Rect::new(
                        bx.pos.x + side + gap,
                        content.pos.y,
                        (content.size.x - side - gap).max(0.0),
                        content.size.y,
                    );
                    self.text(r, screen, env, &n, &slot, label, look.text, scale);
                }
                NodeKind::Slider { min, max, .. } => {
                    if let Some(fill) = look.fill {
                        self.fill(r, rect, fill);
                    }
                    if look.focused {
                        self.focus_ring(r, rect, screen, scale);
                    } else if hc && !slot.has(flags::DISABLED) {
                        self.outline(r, rect, round(scale).max(1.0), screen.theme.text);
                    }
                    let content = inset_px(rect, &n, scale);
                    let mut buf = TextBuf::<LABEL_LEN>::new();
                    let text = label(screen, &self.values, env, &n, slot.item, &mut buf);
                    let (f, px) = sized_font(
                        screen,
                        env,
                        &n,
                        text_scale(screen, &n) * scale * self.text_mul,
                    );
                    let lw = r.measure_text(f, text, px).x;
                    let gap = if lw > 0.0 {
                        super::layout::INNER_GAP * scale
                    } else {
                        0.0
                    };
                    let room = Rect::new(content.pos.x, content.pos.y, lw, content.size.y);
                    self.text(r, screen, env, &n, &slot, room, look.text, scale);
                    let track = self
                        .track(slot.node, slot.item)
                        .unwrap_or_else(|| self.slider_track(rect, &n, lw + gap, scale));
                    let value = super::values::lookup(&self.values, env.data, n.bind, slot.item)
                        .and_then(|v| v.int())
                        .unwrap_or(min);
                    let t = if max > min {
                        // i64: a span like -2^31..2^31 - 1 overflows an i32.
                        ((i64::from(value) - i64::from(min)) as f32
                            / (i64::from(max) - i64::from(min)) as f32)
                            .clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let h = scale.max(1.0) * 2.0;
                    let y = floor(track.pos.y + (track.size.y - h) * 0.5);
                    self.fill(
                        r,
                        Rect::new(track.pos.x, y, track.size.x, h),
                        screen.theme.dim,
                    );
                    let filled = floor(track.size.x * t);
                    self.fill(r, Rect::new(track.pos.x, y, filled, h), look.text);
                    let kw = scale.max(1.0) * 3.0;
                    let kh = (track.size.y * 0.8).max(h);
                    // A track narrower than the knob crosses the bounds.
                    let kx = crate::math::clamp_or(
                        floor(track.pos.x + filled - kw * 0.5),
                        track.pos.x,
                        track.pos.x + track.size.x - kw,
                    );
                    let ky = floor(track.pos.y + (track.size.y - kh) * 0.5);
                    self.fill(r, Rect::new(kx, ky, kw, kh), screen.theme.accent);
                }
                NodeKind::Image {
                    sprite,
                    src,
                    nine,
                    fit,
                } => {
                    let tint = n.color.unwrap_or(Color::WHITE);
                    if nine != [0; 4] {
                        self.nine_slice(r, sprite, src, nine, rect, scale, tint);
                    } else {
                        let at = image_rect(rect, src, fit, scale);
                        let (sw, sh) = (src.0.max(1) as f32, src.1.max(1) as f32);
                        r.draw_sprite(
                            sprite,
                            at.pos,
                            &SpriteParams {
                                scale: Vec2::new(at.size.x / sw, at.size.y / sh),
                                tint,
                                ..SpriteParams::DEFAULT
                            },
                        );
                        self.stats.draws = self.stats.draws.saturating_add(1);
                    }
                }
                NodeKind::Model3d {
                    model,
                    yaw,
                    pitch,
                    spin,
                    extent,
                    lift,
                } => {
                    if let Some(c) = n.color {
                        self.fill(r, rect, c);
                    }
                    let size = r
                        .screen_size(which)
                        .unwrap_or(Vec2::new(rect.size.x, rect.size.y));
                    model_in_box(
                        r,
                        model,
                        rect,
                        size,
                        (yaw as f32 + spin as f32 * self.time, pitch as f32),
                        extent,
                        lift,
                    );
                }
                NodeKind::Overlay
                | NodeKind::Stack { .. }
                | NodeKind::Grid { .. }
                | NodeKind::Scroll { .. }
                | NodeKind::List { .. } => {
                    if let Some(c) = n.color {
                        self.fill(r, rect, c);
                    }
                }
            }
            if icons && let Some(icon) = n.cvd_icon {
                self.cvd_icon(r, rect, icon, scale);
            }
            if let Some(outer) = restore {
                r.set_scissor(outer);
            }
        }
        if depth != 0 {
            r.set_layer_depth(crate::stereo::LayerDepth::SCREEN);
        }
    }

    /// What of hidden slot `i` shows: the content boxes of the scroll boxes
    /// around it, intersected, when it meets them. `None` for a slot outside
    /// every scroll box, outside its boxes, or holding a model (3D is not
    /// clipped).
    pub(super) fn partly_shown(&self, screen: &UiScreen<'_>, i: usize) -> Option<Rect> {
        let slot = self.per[i].slot;
        if matches!(
            screen.node(slot.node as usize).kind,
            NodeKind::Model3d { .. }
        ) {
            return None;
        }
        let scale = self.frames[slot.on.index() as usize].scale;
        let mut clip: Option<Rect> = None;
        let mut at = slot.parent;
        while at != super::NONE {
            let up = &self.per[at as usize];
            let n = screen.node(up.slot.node as usize);
            if matches!(n.kind, NodeKind::Scroll { .. }) {
                let content = inset_px(up.rect, &n, scale);
                clip = Some(clip.map_or(content, |c| c.intersection(&content)));
            }
            at = up.slot.parent;
        }
        clip.filter(|c| c.intersects(&self.per[i].rect) && c.size.x > 0.0 && c.size.y > 0.0)
    }

    /// A node's color-vision icon: at the layout's scale (smaller if the
    /// node is), at its right end, centered vertically.
    fn cvd_icon(&mut self, r: &mut dyn Renderer, rect: Rect, icon: super::CvdIcon, scale: f32) {
        let (w, h) = (icon.size.0.max(1) as f32, icon.size.1.max(1) as f32);
        let k = scale
            .max(1.0)
            .min(rect.size.x / w)
            .min(rect.size.y / h)
            .max(0.0);
        if k <= 0.0 {
            return;
        }
        let at = Vec2::new(
            floor(rect.pos.x + rect.size.x - w * k),
            floor(rect.pos.y + (rect.size.y - h * k) * 0.5),
        );
        r.draw_sprite(
            icon.sprite,
            at,
            &SpriteParams {
                scale: Vec2::new(k, k),
                ..SpriteParams::DEFAULT
            },
        );
        self.stats.draws = self.stats.draws.saturating_add(1);
    }

    fn look(
        &self,
        screen: &UiScreen<'_>,
        n: &UiNode<'_>,
        slot: &Slot,
        focused: bool,
        pressed: bool,
    ) -> Look {
        let t = &screen.theme;
        let disabled = slot.has(flags::DISABLED);
        let base = match n.kind {
            NodeKind::Button => Some(n.color.unwrap_or(t.button)),
            _ => n.color,
        };
        if disabled {
            return Look {
                fill: base,
                text: t.dim,
                focused: false,
            };
        }
        if pressed {
            return Look {
                fill: Some(t.pressed),
                text: t.focus_text,
                focused,
            };
        }
        if focused {
            return Look {
                fill: Some(t.focus),
                text: t.focus_text,
                focused,
            };
        }
        Look {
            fill: base,
            text: t.button_text,
            focused,
        }
    }

    /// Where a slider's track is (pixels), after `label_w` of label.
    pub(super) fn slider_track(
        &self,
        rect: Rect,
        n: &UiNode<'_>,
        label_w: f32,
        scale: f32,
    ) -> Rect {
        let content = inset_px(rect, n, scale);
        let x = content.pos.x + label_w;
        let w = (content.size.x - label_w).max(TRACK_MIN.min(content.size.x));
        Rect::new(x, content.pos.y, w, content.size.y)
    }

    fn fill(&mut self, r: &mut dyn Renderer, rect: Rect, color: Color) {
        if color.a == 0 || rect.size.x <= 0.0 || rect.size.y <= 0.0 {
            return;
        }
        r.fill_rect(rect, color);
        self.stats.draws = self.stats.draws.saturating_add(1);
    }

    fn outline(&mut self, r: &mut dyn Renderer, rect: Rect, w: f32, color: Color) {
        let (x, y, rw, rh) = (rect.pos.x, rect.pos.y, rect.size.x, rect.size.y);
        let w = w.min(rw * 0.5).min(rh * 0.5);
        self.fill(r, Rect::new(x, y, rw, w), color);
        self.fill(r, Rect::new(x, y + rh - w, rw, w), color);
        self.fill(r, Rect::new(x, y + w, w, rh - 2.0 * w), color);
        self.fill(r, Rect::new(x + rw - w, y + w, w, rh - 2.0 * w), color);
    }

    fn focus_ring(&mut self, r: &mut dyn Renderer, rect: Rect, screen: &UiScreen<'_>, scale: f32) {
        self.outline(r, rect, round(scale).max(1.0), screen.theme.accent);
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        r: &mut dyn Renderer,
        screen: &UiScreen<'_>,
        env: &UiEnv<'_>,
        n: &UiNode<'_>,
        slot: &Slot,
        content: Rect,
        color: Color,
        scale: f32,
    ) {
        let mut buf = TextBuf::<LABEL_LEN>::new();
        let text = label(screen, &self.values, env, n, slot.item, &mut buf);
        if text.is_empty() {
            return;
        }
        let (font, px) = sized_font(
            screen,
            env,
            n,
            text_scale(screen, n) * scale * self.text_mul,
        );
        let measure: &dyn Renderer = r;
        let width = |s: &str| measure.measure_text(font, s, px).x;
        let lh = measure.measure_text(font, "", px).y;
        let params = TextParams {
            scale: px,
            tint: color,
            align: n.align,
        };
        let x = match n.align {
            TextAlign::Left => content.pos.x,
            TextAlign::Center => content.pos.x + content.size.x * 0.5,
            TextAlign::Right => content.pos.x + content.size.x,
        };
        // One line, cut as the node says.
        let mut one = TextBuf::<LABEL_LEN>::new();
        let single = match n.overflow {
            Overflow::Wrap => None,
            Overflow::Visible => Some(text),
            Overflow::Clip => Some(fit_prefix(text, content.size.x, &width)),
            Overflow::Ellipsis => {
                if width(text) <= content.size.x + 0.5 {
                    Some(text)
                } else {
                    let head = fit_prefix(text, (content.size.x - width("...")).max(0.0), &width);
                    let _ = one.write_str(head.trim_end());
                    let _ = one.write_str("...");
                    Some(one.as_str())
                }
            }
        };
        // Wrapped lines as byte ranges of `text` (measured before drawing).
        let mut lines = [(0u16, 0u16); MAX_LINES];
        let mut count = 0;
        if single.is_none() {
            let base = text.as_ptr() as usize;
            // A pixel of slack: rects are rounded to whole pixels, so at a
            // fractional scale a line the layout fit can come out a hair
            // too wide here and wrap into a line the box has no room for.
            wrap(text, content.size.x + 1.0, &width, &mut |line| {
                if count < MAX_LINES {
                    let at = line.as_ptr() as usize - base;
                    lines[count] = (at as u16, (at + line.len()) as u16);
                    count += 1;
                }
            });
        }
        let block_h = match single {
            Some(s) => measure.measure_text(font, s, px).y.max(lh),
            None => count.max(1) as f32 * lh,
        };
        let y = match n.valign {
            VAlign::Top => content.pos.y,
            VAlign::Middle => content.pos.y + (content.size.y - block_h) * 0.5,
            VAlign::Bottom => content.pos.y + content.size.y - block_h,
        };
        let y = floor(y);
        let mut glyphs = 0u16;
        match single {
            Some(s) => {
                r.draw_text(font, Vec2::new(x, y), s, &params);
                glyphs = glyph_count(s);
            }
            None => {
                for (k, &(a, b)) in lines[..count].iter().enumerate() {
                    let line = &text[a as usize..b as usize];
                    r.draw_text(font, Vec2::new(x, y + k as f32 * lh), line, &params);
                    glyphs = glyphs.saturating_add(glyph_count(line));
                }
            }
        }
        self.stats.draws = self.stats.draws.saturating_add(glyphs);
    }

    #[allow(clippy::too_many_arguments)]
    fn nine_slice(
        &mut self,
        r: &mut dyn Renderer,
        sprite: crate::render::SpriteId,
        src: (u16, u16),
        nine: [u8; 4],
        rect: Rect,
        scale: f32,
        tint: Color,
    ) {
        let (sw, sh) = (src.0 as f32, src.1 as f32);
        let [l, t, rr, b] = nine.map(|v| v as f32);
        // Source columns and rows, then where they go (corners at the
        // layout's scale, edges and the middle stretched).
        let sx = [0.0, l, sw - rr, sw];
        let sy = [0.0, t, sh - b, sh];
        let (dl, dt) = (round(l * scale), round(t * scale));
        let (dr, db) = (round(rr * scale), round(b * scale));
        let dx = [
            rect.pos.x,
            rect.pos.x + dl,
            rect.pos.x + rect.size.x - dr,
            rect.pos.x + rect.size.x,
        ];
        let dy = [
            rect.pos.y,
            rect.pos.y + dt,
            rect.pos.y + rect.size.y - db,
            rect.pos.y + rect.size.y,
        ];
        for row in 0..3 {
            for col in 0..3 {
                let (w, h) = (sx[col + 1] - sx[col], sy[row + 1] - sy[row]);
                let (dw, dh) = (dx[col + 1] - dx[col], dy[row + 1] - dy[row]);
                if w <= 0.0 || h <= 0.0 || dw <= 0.0 || dh <= 0.0 {
                    continue;
                }
                r.draw_sprite(
                    sprite,
                    Vec2::new(dx[col], dy[row]),
                    &SpriteParams {
                        scale: Vec2::new(dw / w, dh / h),
                        tint,
                        region: Some(Rect::new(sx[col], sy[row], w, h)),
                        ..SpriteParams::DEFAULT
                    },
                );
                self.stats.draws = self.stats.draws.saturating_add(1);
            }
        }
    }
}

fn glyph_count(s: &str) -> u16 {
    s.chars().filter(|c| !c.is_whitespace()).count() as u16
}

fn shrink(r: Rect, by: f32) -> Rect {
    Rect::new(
        r.pos.x + by,
        r.pos.y + by,
        (r.size.x - 2.0 * by).max(0.0),
        (r.size.y - 2.0 * by).max(0.0),
    )
}

/// A slot's content box in pixels (padding is in virtual units).
fn inset_px(rect: Rect, n: &UiNode<'_>, scale: f32) -> Rect {
    let [l, t, r, b] = n.padding.map(|v| round(v as f32 * scale));
    Rect::new(
        rect.pos.x + l,
        rect.pos.y + t,
        (rect.size.x - l - r).max(0.0),
        (rect.size.y - t - b).max(0.0),
    )
}

/// The font and pixel scale node `n` draws its text with at `px` pixels
/// per font pixel: the language's font ([`UiStrings::font`]), maybe swapped
/// by the game for this size ([`UiStrings::sized`]).
///
/// [`UiStrings::font`]: super::UiStrings::font
/// [`UiStrings::sized`]: super::UiStrings::sized
pub(super) fn sized_font(
    screen: &UiScreen<'_>,
    env: &UiEnv<'_>,
    n: &UiNode<'_>,
    px: f32,
) -> (crate::render::FontId, f32) {
    env.strings.sized(n.font.unwrap_or(screen.theme.font), px)
}

fn text_scale(screen: &UiScreen<'_>, n: &UiNode<'_>) -> f32 {
    if n.text_scale > 0 {
        n.text_scale as f32
    } else {
        screen.theme.text_scale.max(1) as f32
    }
}

/// Draw a 3D model so it fills `rect` (pixels of a `screen`-sized
/// picture): a camera at the origin looking down +z, the model just past the
/// near plane at the box's place, scaled so `extent` / 100 model units fill
/// the box's height. Nothing in the world is that close, so it is drawn in
/// front of the scene on every target's z-buffer.
pub(super) fn model_in_box(
    r: &mut dyn Renderer,
    model: crate::render::ModelId,
    rect: Rect,
    screen: Vec2,
    angles: (f32, f32),
    extent: u16,
    lift: i16,
) {
    let camera = Camera3 {
        eye: Vec3::ZERO,
        target: Vec3::new(0.0, 0.0, 1.0),
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let half = camera.fov_y * 0.5;
    let focal = math3d::cos(half) / math3d::sin(half) * screen.y * 0.5;
    let depth = camera.near_plane() * 4.0;
    let cx = rect.pos.x + rect.size.x * 0.5;
    let cy = rect.pos.y + rect.size.y * 0.5;
    let at = Vec3::new(
        (cx - screen.x * 0.5) * depth / focal,
        (screen.y * 0.5 - cy) * depth / focal,
        depth,
    );
    let world_h = rect.size.y * depth / focal;
    let s = world_h / (extent.max(1) as f32 / 100.0);
    let deg = core::f32::consts::PI / 180.0;
    r.set_camera(&camera);
    r.draw_model(
        model,
        &Transform3 {
            position: Vec3::new(at.x, at.y - lift as f32 / 100.0 * s, at.z),
            rotation: Vec3::new(angles.1 * deg, angles.0 * deg, 0.0),
            scale: Vec3::new(s, s, s),
        },
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
}
