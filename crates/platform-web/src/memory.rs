//! What a page does when the GPU's memory runs out (issue #287, ADR 0091):
//! the browser-free half, which the host tests run.
//!
//! WebGL2 says that an allocation was refused only to who asks (`getError`),
//! WebGPU some time later. The host asks after it made targets and after each
//! asset group; on a refusal it lets go of the targets, waits until the
//! browser freed them, and makes smaller ones ([`Ladder`]). With no step left
//! it tells the page ([`Cause::Memory`]) instead of drawing an empty canvas.

/// How much of the full picture's targets is made: the 3D's own targets and
/// the whole canvas, each a factor on the width and the height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub scene: f32,
    pub canvas: f32,
    /// On the sides of the shadow maps, which may be the biggest of all.
    pub maps: f32,
}

impl Fit {
    pub const FULL: Fit = Fit {
        scene: 1.0,
        canvas: 1.0,
        maps: 1.0,
    };
}

/// The 3D first: the HUD keeps its sharpness.
const SCENE: [f32; 3] = [1.0, 0.75, 0.5];
const CANVAS: [f32; 4] = [1.0, 0.75, 0.5, 0.35];
/// With every step of either.
const MAPS: [f32; 4] = [1.0, 0.5, 0.25, 0.125];

/// The sizes tried, each smaller than the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ladder {
    scene: usize,
    canvas: usize,
}

impl Ladder {
    pub fn fit(&self) -> Fit {
        Fit {
            scene: SCENE[self.scene],
            canvas: CANVAS[self.canvas],
            maps: MAPS[(self.scene + self.canvas).min(MAPS.len() - 1)],
        }
    }

    /// The next smaller size; `None` when this was the last. `apart`: the 3D
    /// has targets of its own (a render scale, the post stack). Without them
    /// a smaller scene would *add* targets, so the canvas shrinks.
    pub fn shrink(&mut self, apart: bool) -> Option<Fit> {
        if apart && self.scene + 1 < SCENE.len() {
            self.scene += 1;
        } else if self.canvas + 1 < CANVAS.len() {
            self.canvas += 1;
        } else {
            return None;
        }
        Some(self.fit())
    }
}

/// `size` device pixels at `scale`, never less than a picture the engine draws.
pub fn scaled(size: (u32, u32), scale: f32) -> (u32, u32) {
    let of = |v: u32| {
        if scale == 1.0 {
            v
        } else {
            ((v as f32 * scale).round() as u32).max(16.min(v))
        }
    };
    (of(size.0), of(size.1))
}

/// Why a game stopped, for the page (`trino-loading`'s `cause`): it
/// translates these, and shows `error` to who reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The GPU has no memory for the smallest picture.
    Memory,
    /// The browser took the GPU away and did not give it back.
    ContextLost,
}

impl Cause {
    pub const fn key(self) -> &'static str {
        match self {
            Cause::Memory => "memory",
            Cause::ContextLost => "context-lost",
        }
    }

    pub const fn error(self) -> &'static str {
        match self {
            Cause::Memory => "the GPU is out of memory for the smallest picture",
            Cause::ContextLost => "context lost: the browser took the GPU away",
        }
    }
}

/// How long a lost context may take to come back, ms.
pub const RESTORE_MS: f64 = 10_000.0;
/// Play for so long after a restored context, ms, and the count of losses
/// starts over.
pub const CALM_MS: f64 = 60_000.0;
/// Losses after which the page is told instead of starting over again.
pub const MAX_LOSSES: u32 = 3;
/// Animation frames between letting go of the refused targets and making
/// smaller ones: the browser frees a texture between two of its tasks, once
/// the GPU is through with it.
pub const DRAIN_FRAMES: u8 = 3;

/// Where the host is with its GPU memory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Guard {
    #[default]
    Fine,
    /// The refused targets are gone; so many frames until the next ones.
    Drain(u8),
    /// The context is lost, since this animation frame's time (ms).
    Lost { since: Option<f64> },
    /// It is back: a new renderer is on its way.
    Restoring,
    /// The page is told by the next animation frame.
    Failing(Cause),
    /// It was told.
    Failed(Cause),
}

/// What the animation frame does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Run the game's frame.
    Run,
    /// Nothing this time.
    Wait,
    /// Make a new renderer on the restored context.
    Restore,
    /// Tell the page, once, and stop.
    Fail(Cause),
}

impl Guard {
    /// An animation frame at `now` (ms). `lost`: the context is lost now.
    pub fn frame(&mut self, now: f64, lost: bool, losses: u32) -> Gate {
        match *self {
            Guard::Failed(_) | Guard::Restoring => Gate::Wait,
            Guard::Failing(cause) => {
                *self = Guard::Failed(cause);
                Gate::Fail(cause)
            }
            Guard::Lost { since } => {
                let since = since.unwrap_or(now);
                *self = Guard::Lost { since: Some(since) };
                if losses >= MAX_LOSSES || (lost && now - since > RESTORE_MS) {
                    *self = Guard::Failed(Cause::ContextLost);
                    Gate::Fail(Cause::ContextLost)
                } else if lost {
                    Gate::Wait
                } else {
                    *self = Guard::Restoring;
                    Gate::Restore
                }
            }
            _ if lost => {
                *self = Guard::Lost { since: Some(now) };
                Gate::Wait
            }
            Guard::Drain(n) if n > 1 => {
                *self = Guard::Drain(n - 1);
                Gate::Wait
            }
            Guard::Drain(_) | Guard::Fine => {
                *self = Guard::Fine;
                Gate::Run
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_is_smaller_and_the_ladder_ends() {
        for apart in [false, true] {
            let mut l = Ladder::default();
            assert_eq!(l.fit(), Fit::FULL);
            let mut before = l.fit();
            let mut steps = 0;
            while let Some(f) = l.shrink(apart) {
                assert!(f.scene <= before.scene && f.canvas <= before.canvas);
                assert!(f.maps < before.maps || f.maps == 0.125);
                assert!(f.scene * f.canvas < before.scene * before.canvas);
                before = f;
                steps += 1;
            }
            assert_eq!(steps, if apart { 5 } else { 3 });
            assert_eq!((before.canvas, before.maps), (0.35, 0.125));
            // The 3D alone is never made smaller where that adds targets.
            assert_eq!(before.scene, if apart { 0.5 } else { 1.0 });
        }
    }

    #[test]
    fn a_full_fit_keeps_the_size_exactly() {
        assert_eq!(scaled((1281, 719), 1.0), (1281, 719));
        assert_eq!(scaled((1280, 720), 0.5), (640, 360));
        assert_eq!(scaled((20, 20), 0.35), (16, 16));
        assert_eq!(scaled((0, 9), 0.35), (0, 9));
    }

    #[test]
    fn refused_targets_wait_until_the_browser_freed_them() {
        let mut g = Guard::Drain(DRAIN_FRAMES);
        let mut waits = 0;
        while g.frame(0.0, false, 0) == Gate::Wait {
            waits += 1;
        }
        assert_eq!(waits, DRAIN_FRAMES as u32 - 1);
        assert_eq!(g, Guard::Fine);
    }

    #[test]
    fn the_smallest_refused_is_told_once() {
        let mut g = Guard::Failing(Cause::Memory);
        assert_eq!(g.frame(0.0, false, 0), Gate::Fail(Cause::Memory));
        assert_eq!(g.frame(1.0, false, 0), Gate::Wait);
    }

    #[test]
    fn a_lost_context_comes_back_or_the_page_is_told() {
        let mut g = Guard::Fine;
        assert_eq!(g.frame(100.0, true, 1), Gate::Wait);
        assert_eq!(g.frame(200.0, true, 1), Gate::Wait);
        assert_eq!(g.frame(300.0, false, 1), Gate::Restore);
        assert_eq!(g.frame(400.0, false, 1), Gate::Wait);

        let mut g = Guard::Fine;
        g.frame(100.0, true, 1);
        assert_eq!(g.frame(100.0 + RESTORE_MS, true, 1), Gate::Wait);
        assert_eq!(
            g.frame(101.0 + RESTORE_MS, true, 1),
            Gate::Fail(Cause::ContextLost)
        );
        // Told once.
        assert_eq!(g.frame(1e9, false, 1), Gate::Wait);
    }

    #[test]
    fn a_context_lost_again_and_again_is_not_restored_for_ever() {
        let mut g = Guard::Fine;
        g.frame(0.0, true, MAX_LOSSES);
        assert_eq!(
            g.frame(1.0, false, MAX_LOSSES),
            Gate::Fail(Cause::ContextLost)
        );
    }
}
