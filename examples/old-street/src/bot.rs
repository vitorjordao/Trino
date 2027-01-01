//! A waypoint bot: up the street, up the steps, through the door, into the
//! room and back. It reads only the simulation, so it plays the same frames on
//! every machine. Its recording is `examples/old-street/walk.trec`.

use core::f32::consts::FRAC_PI_2;

use trino_core::math3d::{cos, sin, sqrt};
use trino_core::{Button, InputState, Vec2, Vec3};

use crate::Sim;
use crate::sim::wrap;

/// One step of the script.
#[derive(Clone, Copy)]
enum Step {
    /// Walk to (x, z).
    Walk(f32, f32),
    /// Turn the camera with L or R until it looks along `yaw`.
    Look(f32),
    /// Press A once.
    PressA,
    /// Stand until the door is fully open.
    WaitOpen,
    /// Stand for a number of frames.
    Wait(u32),
}

const SCRIPT: &[Step] = &[
    Step::Wait(15),
    // Up the street to the steps of house A.
    Step::Walk(0.0, 3.0),
    Step::Walk(0.3, 7.5),
    // Face the house, then up the steps to the door.
    Step::Look(FRAC_PI_2),
    Step::Walk(2.4, 7.5),
    Step::PressA,
    Step::WaitOpen,
    // Through the doorway into the room.
    Step::Walk(4.4, 7.5),
    Step::Walk(5.2, 6.4),
    Step::Wait(30),
    // Back out, and shut the door from the steps.
    Step::Walk(4.4, 7.45),
    Step::Walk(2.2, 7.45),
    Step::PressA,
    Step::Wait(45),
    // Down the steps and back to the start.
    Step::Look(0.0),
    Step::Walk(0.3, 7.5),
    Step::Walk(0.0, -2.0),
    Step::Wait(15),
];

/// The stick that walks toward (x, z) with the camera the simulation has,
/// and whether the character is there.
pub fn toward(sim: &Sim, x: f32, z: f32) -> (Vec2, bool) {
    let to = Vec3::new(x, 0.0, z) - Vec3::from(sim.body.pos);
    let far = sqrt(to.x * to.x + to.z * to.z);
    if far <= 0.12 {
        return (Vec2::ZERO, true);
    }
    let (s, c) = (sin(sim.cam_yaw), cos(sim.cam_yaw));
    let (dx, dz) = (to.x / far, to.z / far);
    (Vec2::new(c * dx - s * dz, s * dx + c * dz), false)
}

/// Where the script stands.
#[derive(Default)]
pub struct Bot {
    step: usize,
    frames: u32,
    pressed: bool,
}

impl Bot {
    pub fn new() -> Bot {
        Bot::default()
    }

    pub fn done(&self) -> bool {
        self.step >= SCRIPT.len()
    }

    /// The input for this frame.
    pub fn input(&mut self, sim: &Sim) -> InputState {
        let mut input = InputState::default();
        let Some(step) = SCRIPT.get(self.step) else {
            return input;
        };
        self.frames += 1;
        let done = match *step {
            Step::Walk(x, z) => {
                let (stick, there) = toward(sim, x, z);
                input.stick = stick;
                there
            }
            Step::Look(yaw) => {
                let off = wrap(yaw - sim.cam_yaw);
                let there = off.abs() <= 0.05;
                if !there {
                    input.set(if off > 0.0 { Button::R } else { Button::L }, true);
                }
                there
            }
            Step::PressA => {
                // Held for one frame, released the next.
                let press = !self.pressed;
                input.set(Button::A, press);
                self.pressed = press;
                !press
            }
            Step::WaitOpen => sim.door.amount() >= 1.0,
            Step::Wait(n) => self.frames >= n,
        };
        if done {
            self.step += 1;
            self.frames = 0;
            self.pressed = false;
        }
        input
    }

    /// The steps done, for a report.
    pub fn step(&self) -> usize {
        self.step
    }
}
