//! Several fingers, end to end without a window (issue #199): synthetic
//! `winit` touch events go through `PcInput` (the path a window host feeds)
//! into a headless game, which reads both fingers in one update. GPU-gated
//! like `headless.rs` (`TRINO_REQUIRE_GPU=1` fails instead of skipping).

#[path = "../../platform-pc/tests/common/mod.rs"]
mod common;

use trino_core::{
    Audio, Color, Game, Input, InputState, PointerButton, PointerSource, Renderer, TouchPhase, Vec2,
};
use trino_platform_pc::renderer::window_to_touch;
use trino_platform_pc::{PcInput, SimProfile};
use trino_runner_pc::headless::{AssetSource, Headless, HeadlessConfig, HeadlessError};
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, Touch, TouchPhase as WinitPhase, WindowEvent};

/// Keeps the input of every update.
#[derive(Default)]
struct Fingers {
    seen: Vec<InputState>,
}

impl Game for Fingers {
    fn update(&mut self, input: &InputState, _: &mut dyn Audio, _: f32) {
        self.seen.push(*input);
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
}

fn feed(input: &mut PcInput, phase: WinitPhase, id: u64, x: f64, y: f64) {
    let event = WindowEvent::Touch(Touch {
        device_id: DeviceId::dummy(),
        phase,
        location: PhysicalPosition::new(x, y),
        force: None,
        id,
    });
    // A 320×240 game in a 1280×720 window: three times larger, 160 px bars.
    assert!(input.handle_window_event_in(
        &event,
        |_, _| None,
        |x, y, screen| {
            let at = (x as f32, y as f32);
            Some(window_to_touch((320, 240), None, (1280, 720), at, screen))
        },
    ));
}

#[test]
fn two_fingers_are_read_in_one_frame() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    common::write_project(&root);
    let cfg = HeadlessConfig::new("fingers", SimProfile::N64)
        .assets(AssetSource::bake(&root, &dir.path().join("baked")));
    let mut h = match Headless::new(cfg, |_| Fingers::default()) {
        Ok(h) => h,
        Err(HeadlessError::NoGpu(e)) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };

    let mut input = PcInput::new();
    feed(&mut input, WinitPhase::Started, 0, 460.0, 360.0);
    feed(&mut input, WinitPhase::Started, 1, 760.0, 90.0);
    h.step(&input.poll_players());
    feed(&mut input, WinitPhase::Moved, 0, 490.0, 360.0);
    feed(&mut input, WinitPhase::Ended, 1, 760.0, 90.0);
    h.step(&input.poll_players());
    h.step(&input.poll_players());

    let seen = &h.game().seen;
    let first = &seen[0];
    let fingers: Vec<_> = first
        .touches()
        .iter()
        .map(|t| (t.id, t.phase, t.position))
        .collect();
    assert_eq!(
        fingers,
        [
            (1, TouchPhase::Began, Vec2::new(100.0, 120.0)),
            (2, TouchPhase::Began, Vec2::new(200.0, 30.0)),
        ]
    );
    // The first finger is also the pointer, and says it is a finger's.
    assert_eq!(first.pointer, Some(Vec2::new(100.0, 120.0)));
    assert_eq!(first.pointer_source(), PointerSource::Touch);
    assert!(first.pointer_down(PointerButton::Primary));

    let phases: Vec<_> = seen[1].touches().iter().map(|t| t.phase).collect();
    assert_eq!(phases, [TouchPhase::Moved, TouchPhase::Ended]);
    assert_eq!(seen[1].pointer, Some(Vec2::new(110.0, 120.0)));
    assert_eq!(seen[2].touches().len(), 1);
    assert_eq!(seen[2].touches()[0].phase, TouchPhase::Stationary);
}
