//! Reading several fingers the way a game does (issue #199): on-screen
//! controls for two thumbs, and the pointer left to the mouse.

use trino_core::{
    InputState, PointerButton, PointerSource, TouchPhase, TouchPoint, TouchTracker, Vec2,
};

// snippet: touch-controls
/// Two thumbs on a 320-pixel-wide picture: a finger that lands on the left
/// half is a stick around where it landed, one on the right half holds jump.
/// A mouse jumps with its button.
#[derive(Default)]
struct Thumbs {
    /// The stick's finger and where it landed.
    stick: Option<(u32, Vec2)>,
}

impl Thumbs {
    /// The stick (Y-up, each axis -1..=1) and whether jump is held.
    fn read(&mut self, input: &InputState) -> (Vec2, bool) {
        let mut stick = Vec2::ZERO;
        // A finger is also the pointer: don't count it twice.
        let mut jump = input.pointer_source() == PointerSource::Mouse
            && input.pointer_down(PointerButton::Primary);
        for t in input.touches() {
            if t.phase == TouchPhase::Began && t.position.x < 160.0 && self.stick.is_none() {
                self.stick = Some((t.id, t.position));
            }
            match self.stick {
                Some((id, from)) if id == t.id => {
                    if t.phase.is_down() {
                        let x = (t.position.x - from.x) / 32.0;
                        let y = (from.y - t.position.y) / 32.0;
                        stick = Vec2::new(x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
                    } else {
                        self.stick = None;
                    }
                }
                _ => jump |= t.phase.is_down() && t.position.x >= 160.0,
            }
        }
        (stick, jump)
    }
}
// snippet: end

/// One frame of a tracker as a backend hands it to the game.
fn frame(fingers: &mut TouchTracker<Vec2>) -> InputState {
    let mut input = InputState::IDLE;
    let primary = fingers.frame_into(&mut input, |position, _| TouchPoint {
        position,
        screen: 0,
        inside: true,
    });
    input.set_pointer_from_touch(primary);
    input
}

#[test]
fn two_thumbs_move_and_jump_without_a_double_click() {
    let mut fingers = TouchTracker::new();
    let mut thumbs = Thumbs::default();
    // Only the left thumb: the finger is the pointer too, but doesn't jump.
    fingers.down(0, Vec2::new(40.0, 200.0));
    assert_eq!(thumbs.read(&frame(&mut fingers)), (Vec2::ZERO, false));
    fingers.down(1, Vec2::new(300.0, 200.0));
    fingers.moved(0, Vec2::new(72.0, 184.0));
    assert_eq!(
        thumbs.read(&frame(&mut fingers)),
        (Vec2::new(1.0, 0.5), true)
    );
    fingers.up(0, Vec2::new(72.0, 184.0));
    assert_eq!(thumbs.read(&frame(&mut fingers)), (Vec2::ZERO, true));
    fingers.cancel_all();
    assert_eq!(thumbs.read(&frame(&mut fingers)), (Vec2::ZERO, false));
    // The mouse, with no finger.
    let mut mouse = InputState::IDLE;
    mouse.set_pointer_button(PointerButton::Primary, true);
    assert_eq!(thumbs.read(&mouse), (Vec2::ZERO, true));
}
