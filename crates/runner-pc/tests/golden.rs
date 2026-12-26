//! A headless frame against a committed PNG through `trino_runner_pc::golden`
//! (feature `golden`, on in a workspace build). GPU-gated.
#![cfg(feature = "golden")]

use trino_core::{Audio, Color, Game, InputState, Rect, Renderer};
use trino_runner_pc::golden::{Goldens, Outcome, headless_or_skip};
use trino_runner_pc::headless::{HeadlessConfig, PlayersInput, SimProfile};

/// A square that moves two pixels a step.
struct Square(f32);

impl Game for Square {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {
        self.0 += 2.0;
    }
    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(24, 26, 40));
        let at = Rect::new(self.0, 60.0, 40.0, 40.0);
        r.fill_rect(at, Color::rgb(248, 200, 80));
        r.end_frame();
    }
}

#[test]
fn a_headless_frame_matches_its_golden_and_a_later_one_does_not() {
    let config = HeadlessConfig::new("square", SimProfile::N64);
    let Some(mut run) = headless_or_skip(config, |_| Square(0.0)) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let goldens = Goldens::new(dir.path(), "pc").bless(false);
    run.step(&PlayersInput::NONE);
    let blessed = goldens.clone().bless(true).check("square", &run.frame());
    assert_eq!(blessed, Ok(Outcome::Blessed));
    let frame = run.frame();
    let (w, h, rgba) = trino_runner_pc::golden::read_png(&goldens.path("square")).unwrap();
    assert_eq!((w, h, &rgba), (320, 240, &frame.rgba));
    let ok = goldens.check("square", &frame);
    assert!(matches!(ok, Ok(Outcome::Matches { .. })), "{ok:?}");
    // One step later the square is two pixels on: 160 of 76800 pixels are
    // another color (the N64 look moves a few beside them a small step).
    run.step(&PlayersInput::NONE);
    let e = goldens.check("square", &run.frame()).unwrap_err();
    assert!(e.to_string().contains("0.208% of pixels far off"), "{e}");
}
