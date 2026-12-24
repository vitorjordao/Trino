//! The menus as engine UI screens (issue #95): each screen is a
//! `ui/<name>.ui.ron` exported to static Rust (`<name>_gen.rs`), laid out
//! by the engine per target and at the player's text scale, its boxes
//! growing with their text and its long lists scrolling.
//!
//! The game keeps what it had: its cursors (`g.cur`), its navigation
//! (`game::menu`) and its tap ids. A screen only shows them:
//!
//! - its texts come from the game's string tables (`key`) and, for what
//!   changes, from a [`UiData`] the screen answers by key and list item
//!   ([`show`]'s `values`): nothing is copied into the [`MenuUi`];
//! - the cursor is the UI's focus ([`Ui::set_focus_item`]), scrolled into
//!   view;
//! - tap boxes are the laid-out rects of the rows ([`hit`]), so no
//!   coordinate is written twice;
//! - what the UI system has no node for (crests, portraits, bars, the
//!   radar, slanted headers) is drawn into a node's rect with the
//!   immediate toolkit ([`art`]): the node sizes it, the art fills it.

use trino_core::ui::{NO_ITEM, TEXT_LEN, UiData, UiScreen, UiValue, text_value};
use trino_core::{Color, Rect, Renderer, UiEnv, Vec2};

use crate::SolidElevenGame;
use crate::ui::i18n::UiTr;
use crate::ui::screens::{Btn, HIT_BACK, btn_prompt};
use crate::ui::{Ui, pal};

/// The menus' UI state: one for every screen (the game keeps a single
/// screen up), so the game struct grows by one, not by a screen count.
pub type MenuUi = trino_core::Ui<128>;

/// A text value (at most [`TEXT_LEN`] bytes: the tests fail a longer one
/// instead of letting the screen cut it).
pub fn txt(s: &str) -> Option<UiValue> {
    debug_assert!(
        s.len() <= TEXT_LEN,
        "{s:?} is past a UI text value's {TEXT_LEN} bytes"
    );
    Some(text_value(s))
}

/// An int value.
pub fn int(v: i32) -> Option<UiValue> {
    Some(UiValue::Int(v))
}

/// A bool value (`visible_if`, `enabled_if`).
pub fn flag(b: bool) -> Option<UiValue> {
    Some(UiValue::Bool(b))
}

/// The keys every screen answers before its own:
///
/// - `btn.a`, `btn.b`, `btn.x`, `btn.y`: the footer's button names (the
///   pad's letters, or the PC keyboard's keys);
/// - `big` / `small`: the text scale is 150 % or more / less (a row then
///   stacks its label over its value / puts them side by side).
fn common(g: &SolidElevenGame, key: &str) -> Option<UiValue> {
    let pad = g.pad_layout();
    let fam = g
        .peek
        .pad_family
        .filter(|_| pad && g.device == crate::game::app::Device::Pc);
    let btn = |b: Btn, eb: trino_core::Button| {
        if let Some(f) = fam {
            let gl = crate::ui::glyphs::glyph(f, eb);
            if gl.shape.is_symbol() {
                txt("  ")
            } else {
                txt(gl.label)
            }
        } else {
            txt(btn_prompt(pad, b).0)
        }
    };
    match key {
        "btn.a" => btn(Btn::A, trino_core::Button::A),
        "btn.b" => btn(Btn::B, trino_core::Button::B),
        "btn.x" => btn(Btn::X, trino_core::Button::X),
        "btn.y" => btn(Btn::Y, trino_core::Button::Y),
        "big" => flag(g.access.clamped().text_factor() >= 1.5),
        "small" => flag(g.access.clamped().text_factor() < 1.5),
        _ => None,
    }
}

/// A screen's values: the common keys, then the screen's own. Its
/// revision is the screen's `rev` (a hash of the state its values read,
/// [`rev`]), the common keys' inputs and `SolidElevenGame::menu_frame` (a
/// scene change, a toast, every 30 frames): the screen lays out only when
/// a value may have changed, not on every cursor move (a layout is
/// milliseconds on the N64), at most once a frame.
struct Values<'g, F: Fn(&str, u16) -> Option<UiValue>> {
    g: &'g SolidElevenGame,
    rev: u32,
    own: F,
}

impl<F: Fn(&str, u16) -> Option<UiValue>> UiData for Values<'_, F> {
    fn value(&self, key: &str, item: u16) -> Option<UiValue> {
        common(self.g, key).or_else(|| (self.own)(key, item))
    }

    fn revision(&self) -> Option<u32> {
        let g = self.g;
        let common = rev(&(
            g.pad_layout(),
            g.peek.pad_family,
            g.access.clamped().text_factor() >= 1.5,
        ));
        Some(self.rev ^ common.rotate_left(7) ^ g.menu_frame.rotate_left(17))
    }
}

/// A revision from what a screen's values read: hash every field they
/// depend on (the cursors only where a value shows the cursor's choice).
pub fn rev(state: &impl core::hash::Hash) -> u32 {
    let mut h = Fnv(0x811c_9dc5);
    state.hash(&mut h);
    h.0
}

/// FNV-1a, for the revision.
struct Fnv(u32);

impl core::hash::Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ *b as u32).wrapping_mul(0x0100_0193);
        }
    }

    fn finish(&self) -> u64 {
        self.0 as u64
    }
}

/// Lay out and draw `screen` with the cursor on `focus` (a node id and its
/// list item). `state` is [`rev`] of what `values` reads; `values` answers
/// the screen's own keys (see [`common`]);
/// `under` draws art beneath the screen once it is laid out. Then read
/// rects for art on top and taps from `g.menu_ui`.
#[allow(clippy::too_many_arguments)]
pub fn show<F>(
    g: &mut SolidElevenGame,
    r: &mut dyn Renderer,
    screen: &UiScreen<'_>,
    focus: Option<(&str, u16)>,
    state: u32,
    values: F,
    under: impl FnOnce(&SolidElevenGame, &MenuUi, &mut dyn Renderer),
) where
    F: Fn(&SolidElevenGame, &str, u16) -> Option<UiValue>,
{
    let mut ui = core::mem::take(&mut g.menu_ui);
    match focus {
        Some((id, item)) => {
            ui.set_focus_item(screen, id, item);
        }
        None => ui.clear_focus(),
    }
    {
        let g: &SolidElevenGame = g;
        let strings = UiTr(g.settings.lang);
        let data = Values {
            g,
            rev: state,
            own: |key: &str, item: u16| values(g, key, item),
        };
        let env = UiEnv::of(r)
            .with_strings(&strings)
            .with_access(&g.access)
            .with_data(&data);
        ui.prepare(r, screen, &env);
        under(g, &ui, r);
        ui.draw(r, screen, &env);
        if let Some(fam) = g
            .peek
            .pad_family
            .filter(|_| g.pad_layout() && g.device == crate::game::app::Device::Pc)
        {
            for (id, eb) in [
                ("hint_a", trino_core::Button::A),
                ("hint_b", trino_core::Button::B),
                ("hint_x", trino_core::Button::X),
                ("hint_y", trino_core::Button::Y),
            ] {
                let gl = crate::ui::glyphs::glyph(fam, eb);
                if gl.shape.is_symbol()
                    && let Some((mut a, size)) = art(r, &ui, screen, id, NO_ITEM)
                {
                    let y0 = ((size.y - 7.0) * 0.5).max(1.0);
                    for row in 0..7u8 {
                        for (x0, x1) in crate::ui::glyphs::spans(gl.shape, 7, row)
                            .into_iter()
                            .flatten()
                        {
                            a.fill(
                                Rect::new(4.0 + x0 as f32, y0 + row as f32, (x1 - x0) as f32, 1.0),
                                gl.ink,
                            );
                        }
                    }
                }
            }
        }
    }
    g.menu_ui = ui;
}

/// The toolkit [`art`] lends over one node; for a row a scroll box cuts it
/// is scissored to the box, and dropping it puts the scissor back.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub struct Art<'r> {
    ui: Ui<'r>,
    restore: Option<Option<Rect>>,
}

/// The consoles have no scissor, so cut rows are not drawn there and the
/// toolkit needs no guard. One would cost stack in every screen's frame.
#[cfg(any(target_os = "none", target_os = "horizon"))]
pub type Art<'r> = Ui<'r>;

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
impl<'r> core::ops::Deref for Art<'r> {
    type Target = Ui<'r>;
    fn deref(&self) -> &Ui<'r> {
        &self.ui
    }
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
impl<'r> core::ops::DerefMut for Art<'r> {
    fn deref_mut(&mut self) -> &mut Ui<'r> {
        &mut self.ui
    }
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
impl Drop for Art<'_> {
    fn drop(&mut self) {
        if let Some(outer) = self.restore {
            self.ui.r.set_scissor(outer);
        }
    }
}

/// The immediate toolkit over node `id`'s rect (list item `item`, or
/// [`NO_ITEM`]): design units from the node's top-left at the layout's
/// scale, so art keeps its proportions inside the box the screen gave it.
/// `None` when the node isn't shown (a hidden variant, scrolled away).
pub fn art<'r, const N: usize>(
    r: &'r mut dyn Renderer,
    ui: &trino_core::Ui<N>,
    screen: &UiScreen<'_>,
    id: &str,
    item: u16,
) -> Option<(Art<'r>, Vec2)> {
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    let (on, rect, clip) = ui.rect_and_clip_of_item(screen, id, item)?;
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    let (on, rect) = ui.rect_of_item(screen, id, item)?;
    let scale = ui.frame(on).scale;
    let size = Vec2::new(rect.size.x / scale, rect.size.y / scale);
    let picture = r.screen_size(on).unwrap_or(Vec2::new(
        r.caps().screen_width as f32,
        r.caps().screen_height as f32,
    ));
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    let restore = match clip {
        Some(clip) => {
            let outer = r.scissor();
            let clip = outer.map_or(clip, |o| o.intersection(&clip));
            r.set_scissor(Some(clip));
            if r.scissor() != Some(clip) {
                r.set_scissor(outer);
                return None;
            }
            Some(outer)
        }
        None => None,
    };
    let ui = Ui {
        r,
        scale,
        origin: rect.pos,
        screen: picture,
    };
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    let ui = Art { ui, restore };
    Some((ui, size))
}

/// Register node `id`'s rect (list item `item`) as tap target `hit`.
pub fn hit(g: &mut SolidElevenGame, screen: &UiScreen<'_>, id: &str, item: u16, hit: u8) {
    if let Some((on, rect, clip)) = g.menu_ui.rect_and_clip_of_item(screen, id, item) {
        // Of a cut row, only what shows.
        g.hits
            .add(clip.map_or(rect, |c| rect.intersection(&c)), on, hit);
    }
}

/// The header's back arrow and the footer's back hint go back.
pub fn back_hits(g: &mut SolidElevenGame, screen: &UiScreen<'_>) {
    hit(g, screen, "back", NO_ITEM, HIT_BACK);
    hit(g, screen, "hint_b", NO_ITEM, HIT_BACK);
}

/// The slanted header bar under the node `header`, the back arrow's cyan
/// tab under `back`, and each footer hint's slanted pill under
/// `hint_a`..`hint_y` (the shapes the reference art has and the UI system
/// draws square).
pub fn chrome(ui: &MenuUi, screen: &UiScreen<'_>, r: &mut dyn Renderer) {
    if let Some((mut a, size)) = art(r, ui, screen, "header", NO_ITEM) {
        a.slant(Rect::new(-4.0, 0.0, size.x + 10.0, size.y), pal::NAVY, 6.0);
    }
    if let Some((mut a, size)) = art(r, ui, screen, "header_side", NO_ITEM) {
        a.slant(Rect::new(-8.0, 0.0, size.x + 12.0, size.y), pal::NAVY, 6.0);
    }
    if let Some((mut a, size)) = art(r, ui, screen, "back", NO_ITEM) {
        a.slant(Rect::new(-2.0, 0.0, size.x + 4.0, size.y), pal::CYAN, 6.0);
    }
    for (id, c) in [
        ("hint_a", pal::GREEN),
        ("hint_b", pal::RED),
        ("hint_x", pal::BLUE),
        ("hint_y", pal::YELLOW),
    ] {
        if let Some((mut a, size)) = art(r, ui, screen, id, NO_ITEM) {
            let pill = Rect::new(0.0, 0.0, size.x, size.y);
            a.slant(pill, Color::rgba(c.r / 3, c.g / 3, c.b / 3, 230), 3.0);
            a.slant_border(pill, c, 3.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::ui::{Dir, NONE, NodeKind, Nodes, Scaling, Size, Theme, UiNode};
    use trino_core::{Camera3, Material, ModelId, ModelParams, SpriteId, SpriteParams, Transform3};

    /// A renderer that only holds a scissor.
    struct Scissored(trino_core::Caps, Option<Rect>);

    impl Renderer for Scissored {
        fn caps(&self) -> &trino_core::Caps {
            &self.0
        }
        fn begin_frame(&mut self, _clear: Color) {}
        fn draw_sprite(&mut self, _s: SpriteId, _p: Vec2, _params: &SpriteParams) {}
        fn set_camera(&mut self, _camera: &Camera3) {}
        fn draw_model(&mut self, _m: ModelId, _t: &Transform3, _mat: Material, _p: &ModelParams) {}
        fn end_frame(&mut self) {}
        fn set_scissor(&mut self, rect: Option<Rect>) {
            self.1 = rect;
        }
        fn scissor(&self) -> Option<Rect> {
            self.1
        }
    }

    #[test]
    fn art_over_a_cut_row_is_scissored_and_puts_the_scissor_back() {
        static NODES: [UiNode<'static>; 3] = [
            UiNode {
                kind: NodeKind::Scroll {
                    dir: Dir::Vertical,
                    gap: 0,
                },
                size: (Size::Px(100), Size::Px(24)),
                end: 3,
                ..UiNode::DEFAULT
            },
            UiNode {
                id: "whole",
                kind: NodeKind::Button,
                size: (Size::Px(80), Size::Px(16)),
                parent: 0,
                end: 2,
                ..UiNode::DEFAULT
            },
            UiNode {
                id: "cut",
                kind: NodeKind::Button,
                size: (Size::Px(80), Size::Px(16)),
                parent: 0,
                end: 3,
                ..UiNode::DEFAULT
            },
        ];
        let screen = UiScreen {
            name: "test",
            reference: (320, 240),
            scaling: Scaling::Integer,
            wrap: false,
            focus: NONE,
            on_back: "",
            theme: Theme::DEFAULT,
            nodes: Nodes::Slice(&NODES),
        };
        let mut r = Scissored(trino_core::Caps::PC, None);
        let mut ui = trino_core::Ui::<8>::new();
        let env = trino_core::UiEnv::of(&r);
        ui.draw(&mut r, &screen, &env);
        assert_eq!(r.1, None);
        let outer = Some(Rect::new(0.0, 0.0, 30.0, 1000.0));
        r.1 = outer;
        {
            let (a, _) = art(&mut r, &ui, &screen, "cut", NO_ITEM).expect("it shows");
            let inside = a.r.scissor().expect("scissored");
            assert!(inside.size.x <= 30.0, "within the outer one: {inside:?}");
        }
        assert_eq!(r.1, outer, "put back");
        {
            let (a, _) = art(&mut r, &ui, &screen, "whole", NO_ITEM).unwrap();
            assert_eq!(a.r.scissor(), outer);
        }
    }
}
