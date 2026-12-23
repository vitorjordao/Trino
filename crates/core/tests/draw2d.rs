//! Per-glyph text (`text::place`, `text::draw_fx`): the backend-independent
//! half of `Renderer::text_glyphs` and `draw_text_fx`, and `Rect`'s
//! intersection for nested scissors. The pixels are held by
//! `crates/platform-pc/tests/draw2d.rs`.

mod common;

use common::{Recorder, sample_font};
use trino_core::text::{self, BitmapFont, PlacedGlyph};
use trino_core::{
    Color, GlyphPose, Rect, SpriteId, SpriteParams, TextAlign, TextFx, TextOutline, TextParams,
    Vec2,
};

const ATLAS: SpriteId = SpriteId(7);
const ALIGNS: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];

fn placed(font: &BitmapFont, pos: Vec2, s: &str, params: &TextParams) -> Vec<PlacedGlyph> {
    let mut out = Vec::new();
    text::place(font, pos, s, params, &mut |g| out.push(*g));
    out
}

fn sprites(r: &Recorder) -> Vec<(Vec2, SpriteParams)> {
    r.sprites().into_iter().map(|(_, p, s)| (p, s)).collect()
}

fn draw_fx(
    s: &str,
    pos: Vec2,
    params: &TextParams,
    fx: &TextFx,
    pose: GlyphPose,
) -> Vec<(Vec2, SpriteParams)> {
    let bytes = sample_font();
    let font = BitmapFont::parse(&bytes).unwrap();
    let mut r = Recorder::new();
    text::draw_fx(&mut r, ATLAS, &font, pos, s, params, fx, &mut |_| pose);
    sprites(&r)
}

fn plain(s: &str, pos: Vec2, params: &TextParams) -> Vec<(Vec2, SpriteParams)> {
    let bytes = sample_font();
    let font = BitmapFont::parse(&bytes).unwrap();
    let mut r = Recorder::new();
    text::draw(&mut r, ATLAS, &font, pos, s, params);
    sprites(&r)
}

#[test]
fn place_puts_every_glyph_where_layout_does() {
    let bytes = sample_font();
    let font = BitmapFont::parse(&bytes).unwrap();
    for s in ["", "ab", "a\nbb", " b  a ", "\n\nab", "j~ ab\tb\n a", "a\n"] {
        for align in ALIGNS {
            for scale in [1.0, 2.0, 2.5] {
                let params = TextParams {
                    align,
                    scale,
                    ..TextParams::DEFAULT
                };
                let pos = Vec2::new(17.7, -3.2);
                let mut want = Vec::new();
                text::layout(&font, pos, s, &params, &mut |r, p| want.push((r, p)));
                let got = placed(&font, pos, s, &params);
                assert_eq!(
                    got.iter().map(|g| (g.region, g.pos)).collect::<Vec<_>>(),
                    want,
                    "{s:?} {align:?} x{scale}"
                );
                for (i, g) in got.iter().enumerate() {
                    assert_eq!(g.index, i as u32);
                    assert_eq!(g.size, g.region.size * scale);
                }
            }
        }
    }
}

#[test]
fn glyphs_know_their_line_word_and_advance() {
    let bytes = sample_font();
    let font = BitmapFont::parse(&bytes).unwrap();
    let params = TextParams {
        scale: 2.0,
        ..TextParams::DEFAULT
    };
    let got: Vec<(char, u32, u32, u32, f32)> =
        placed(&font, Vec2::ZERO, "ab  ba\n b a b ", &params)
            .iter()
            .map(|g| (g.ch, g.line, g.word, g.line_words, g.advance))
            .collect();
    assert_eq!(
        got,
        [
            ('a', 0, 0, 2, 12.0),
            ('b', 0, 0, 2, 12.0),
            ('b', 0, 1, 2, 12.0),
            ('a', 0, 1, 2, 12.0),
            ('b', 1, 0, 3, 12.0),
            ('a', 1, 1, 3, 12.0),
            ('b', 1, 2, 3, 12.0),
        ]
    );
}

#[test]
fn default_fx_and_pose_draw_the_plain_text_exactly() {
    for align in ALIGNS {
        for scale in [1.0, 3.0, 1.3] {
            let params = TextParams {
                align,
                scale,
                tint: Color::rgb(1, 2, 3),
            };
            let pos = Vec2::new(40.3, 8.9);
            let got = draw_fx(
                "ab j\nb?",
                pos,
                &params,
                &TextFx::DEFAULT,
                GlyphPose::IDENTITY,
            );
            assert_eq!(got, plain("ab j\nb?", pos, &params));
        }
    }
}

#[test]
fn an_outline_draws_eight_copies_of_every_glyph_under_the_text() {
    let params = TextParams {
        tint: Color::rgba(255, 255, 0, 128),
        ..TextParams::DEFAULT
    };
    let fx = TextFx {
        outline: Some(TextOutline {
            width: 2.0,
            color: Color::rgb(10, 20, 30),
        }),
        ..TextFx::DEFAULT
    };
    let pos = Vec2::new(10.0, 10.0);
    let got = draw_fx("ab", pos, &params, &fx, GlyphPose::IDENTITY);
    let text = plain("ab", pos, &params);
    assert_eq!(got.len(), 9 * text.len());
    // The text itself last, on top of all the copies.
    assert_eq!(&got[8 * text.len()..], &text[..]);
    let mut moves = Vec::new();
    for copy in got[..8 * text.len()].chunks(text.len()) {
        let d = copy[0].0 - text[0].0;
        for (c, t) in copy.iter().zip(&text) {
            assert_eq!(c.0 - t.0, d, "a copy moves as a whole");
            // The outline fades with the text.
            assert_eq!(c.1.tint, Color::rgba(10, 20, 30, 128));
            assert_eq!(c.1.region, t.1.region);
        }
        moves.push((d.x as i32, d.y as i32));
    }
    moves.sort_unstable();
    assert_eq!(
        moves,
        [
            (-2, -2),
            (-2, 0),
            (-2, 2),
            (0, -2),
            (0, 2),
            (2, -2),
            (2, 0),
            (2, 2)
        ]
    );
    // No width or an invisible color: no copies.
    for outline in [
        TextOutline {
            width: 0.0,
            color: Color::BLACK,
        },
        TextOutline {
            width: 2.0,
            color: Color::TRANSPARENT,
        },
    ] {
        let fx = TextFx {
            outline: Some(outline),
            ..TextFx::DEFAULT
        };
        assert_eq!(draw_fx("ab", pos, &params, &fx, GlyphPose::IDENTITY), text);
    }
}

fn center(at: Vec2, p: &SpriteParams) -> Vec2 {
    let r = p.region.unwrap();
    at + Vec2::new(r.size.x * p.scale.x * 0.5, r.size.y * p.scale.y * 0.5)
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
}

#[test]
fn a_block_turns_about_its_origin_lines_and_alignment_included() {
    use core::f32::consts::FRAC_PI_2;
    for align in ALIGNS {
        let params = TextParams {
            align,
            scale: 2.0,
            ..TextParams::DEFAULT
        };
        let (pos, origin) = (Vec2::new(100.0, 50.0), Vec2::new(8.0, 9.0));
        let fx = TextFx {
            rotation: FRAC_PI_2,
            origin,
            ..TextFx::DEFAULT
        };
        let turned = draw_fx("abb\nb", pos, &params, &fx, GlyphPose::IDENTITY);
        let flat = plain("abb\nb", pos, &params);
        assert_eq!(turned.len(), flat.len());
        let pivot = pos + origin;
        for (t, f) in turned.iter().zip(&flat) {
            let d = center(f.0, &f.1) - pivot;
            // Clockwise on screen (y down): right goes down.
            let want = pivot + Vec2::new(-d.y, d.x);
            assert!(close(center(t.0, &t.1), want), "{align:?}");
            assert_eq!(t.1.rotation, FRAC_PI_2);
        }
    }
}

#[test]
fn a_pose_moves_turns_and_scales_a_glyph_about_its_center() {
    let pose = GlyphPose {
        offset: Vec2::new(5.0, -3.0),
        rotation: 0.25,
        scale: Vec2::new(2.0, 0.5),
    };
    let params = TextParams {
        scale: 2.0,
        ..TextParams::DEFAULT
    };
    let pos = Vec2::new(20.0, 30.0);
    let got = draw_fx("ab", pos, &params, &TextFx::DEFAULT, pose);
    for (g, f) in got.iter().zip(plain("ab", pos, &params)) {
        assert!(close(center(g.0, &g.1), center(f.0, &f.1) + pose.offset));
        assert_eq!(g.1.scale, Vec2::new(4.0, 1.0));
        assert_eq!(g.1.rotation, 0.25);
    }
    // In a turned block the offset turns with the text and the angles add.
    let fx = TextFx {
        rotation: core::f32::consts::PI,
        ..TextFx::DEFAULT
    };
    let got = draw_fx("a", pos, &params, &fx, pose);
    let flat = plain("a", pos, &params)[0];
    let d = center(flat.0, &flat.1) + pose.offset - pos;
    assert!(close(center(got[0].0, &got[0].1), pos - d));
    assert_eq!(got[0].1.rotation, core::f32::consts::PI + 0.25);
}

#[test]
fn intersection_is_the_shared_part_or_nothing() {
    let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    assert_eq!(
        a.intersection(&Rect::new(4.0, -2.0, 20.0, 6.0)),
        Rect::new(4.0, 0.0, 6.0, 4.0)
    );
    assert_eq!(a.intersection(&a), a);
    let apart = a.intersection(&Rect::new(20.0, 0.0, 5.0, 5.0));
    assert_eq!((apart.size.x, apart.size.y), (0.0, 5.0));
}
