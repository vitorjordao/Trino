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

/// How long a lost context may take to come back, ms of a page that gets
/// animation frames ([`FRAME_MS`]).
pub const RESTORE_MS: f64 = 10_000.0;
/// The most one animation frame adds to that wait, ms: a hidden tab gets none,
/// and its browser may give the context back only once it is shown again.
pub const FRAME_MS: f64 = 1_000.0;
/// Play for so long after a restored context, ms, and the count of losses
/// starts over.
pub const CALM_MS: f64 = 60_000.0;
/// Losses after which the page is told instead of starting over again.
pub const MAX_LOSSES: u32 = 3;
/// Animation frames between letting go of the refused targets and making
/// smaller ones: the browser frees a texture between two of its tasks, once
/// the GPU is through with it.
pub const DRAIN_FRAMES: u8 = 3;

/// The losses the page heard of. The browser may take the context away and
/// give it back between two animation frames, or in a hidden tab: a frame that
/// asks `isContextLost()` then sees a context like any other, with nothing on
/// it. So each one heard of counts until a new renderer stands on what came
/// after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Losses {
    heard: u32,
    /// Those a new renderer was made for.
    handled: u32,
    /// Those of a story that is over ([`CALM_MS`]).
    past: u32,
}

impl Losses {
    /// `webglcontextlost`, or a WebGPU device that went.
    pub fn hear(&mut self) {
        self.heard += 1;
    }

    /// The renderer stands on a context that was lost since.
    pub fn news(&self) -> bool {
        self.heard != self.handled
    }

    /// Losses without a calm while in between.
    pub fn count(&self) -> u32 {
        self.heard - self.past
    }

    /// The renderer made next is for the context as it is now.
    fn handle(&mut self) {
        self.handled = self.heard;
    }

    /// Played on for a while: the next loss is a new story.
    pub fn calm(&mut self) {
        self.past = self.handled;
    }
}

/// Where the host is with its GPU memory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Guard {
    #[default]
    Fine,
    /// The refused targets are gone; so many frames until the next ones.
    Drain(u8),
    /// The context is lost: the last animation frame's time and how long the
    /// page has waited (ms).
    Lost { last: f64, waited: f64 },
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
    /// An animation frame at `now` (ms). `lost`: the context is lost now;
    /// `losses`: those heard of so far.
    pub fn frame(&mut self, now: f64, lost: bool, losses: &mut Losses) -> Gate {
        match *self {
            Guard::Failed(_) | Guard::Restoring => Gate::Wait,
            Guard::Failing(cause) => {
                *self = Guard::Failed(cause);
                Gate::Fail(cause)
            }
            Guard::Lost { last, waited } => {
                let waited = waited + (now - last).clamp(0.0, FRAME_MS);
                *self = Guard::Lost { last: now, waited };
                if losses.count() >= MAX_LOSSES || (lost && waited > RESTORE_MS) {
                    *self = Guard::Failed(Cause::ContextLost);
                    Gate::Fail(Cause::ContextLost)
                } else if lost {
                    Gate::Wait
                } else {
                    *self = Guard::Restoring;
                    losses.handle();
                    Gate::Restore
                }
            }
            _ if lost || losses.news() => {
                *self = Guard::Lost {
                    last: now,
                    waited: 0.0,
                };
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

    /// Whether targets may be made now. Between a refusal and the frame that
    /// makes the smaller ones, the refused ones are still to be let go of
    /// ([`Guard::Drain`]): made now, the new ones would go with them, and
    /// nothing would make them again.
    pub fn may_retarget(&self) -> bool {
        !matches!(self, Guard::Drain(_) | Guard::Failing(_))
    }

    /// The new renderer stands, or could not be made (`false`). A context lost
    /// again meanwhile is waited for like the first time, whatever became of
    /// that renderer; `Some`: there is nothing to wait for.
    pub fn restored(&mut self, made: bool, lost: bool, losses: &Losses) -> Option<Cause> {
        if made || lost || losses.news() {
            *self = Guard::Fine;
            return None;
        }
        Some(Cause::ContextLost)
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

    fn heard(n: u32) -> Losses {
        let mut l = Losses::default();
        (0..n).for_each(|_| l.hear());
        l
    }

    #[test]
    fn refused_targets_wait_until_the_browser_freed_them() {
        let mut g = Guard::Drain(DRAIN_FRAMES);
        let mut waits = 0;
        while g.frame(0.0, false, &mut heard(0)) == Gate::Wait {
            waits += 1;
        }
        assert_eq!(waits, DRAIN_FRAMES as u32 - 1);
        assert_eq!(g, Guard::Fine);
    }

    /// The frame that was refused its targets runs on, and asks for the
    /// canvas's size once more before it ends.
    #[test]
    fn no_targets_are_made_until_the_refused_ones_are_gone() {
        let (mut g, mut l) = (Guard::Drain(DRAIN_FRAMES), heard(0));
        assert!(!g.may_retarget());
        while g.frame(0.0, false, &mut l) == Gate::Wait {
            assert!(!g.may_retarget());
        }
        assert!(g.may_retarget());
        assert!(!Guard::Failing(Cause::Memory).may_retarget());
    }

    #[test]
    fn the_smallest_refused_is_told_once() {
        let (mut g, mut l) = (Guard::Failing(Cause::Memory), heard(0));
        assert_eq!(g.frame(0.0, false, &mut l), Gate::Fail(Cause::Memory));
        assert_eq!(g.frame(1.0, false, &mut l), Gate::Wait);
    }

    #[test]
    fn a_lost_context_comes_back_or_the_page_is_told() {
        let (mut g, mut l) = (Guard::Fine, heard(1));
        assert_eq!(g.frame(100.0, true, &mut l), Gate::Wait);
        assert_eq!(g.frame(200.0, true, &mut l), Gate::Wait);
        assert_eq!(g.frame(300.0, false, &mut l), Gate::Restore);
        assert_eq!(g.frame(400.0, false, &mut l), Gate::Wait);
        assert_eq!(g.restored(true, false, &l), None);
        assert_eq!(g.frame(500.0, false, &mut l), Gate::Run);

        let (mut g, mut l) = (Guard::Fine, heard(1));
        let frames = (RESTORE_MS / 100.0) as u32;
        for i in 0..=frames {
            assert_eq!(g.frame(f64::from(i) * 100.0, true, &mut l), Gate::Wait);
        }
        let late = RESTORE_MS + 100.0;
        assert_eq!(g.frame(late, true, &mut l), Gate::Fail(Cause::ContextLost));
        // Told once.
        assert_eq!(g.frame(1e9, false, &mut l), Gate::Wait);
    }

    /// Hidden for an hour with its context lost, the page still waits for the
    /// browser when it is shown again.
    #[test]
    fn a_hidden_tab_is_no_wait() {
        let (mut g, mut l) = (Guard::Fine, heard(1));
        g.frame(0.0, true, &mut l);
        assert_eq!(g.frame(3_600_000.0, true, &mut l), Gate::Wait);
        assert_eq!(g.frame(3_600_016.0, false, &mut l), Gate::Restore);
    }

    /// Taken away and given back between two frames: no frame ever sees it
    /// lost, and the renderer is dead all the same.
    #[test]
    fn a_loss_no_frame_saw_is_handled_too() {
        for start in [Guard::Fine, Guard::Drain(DRAIN_FRAMES)] {
            let (mut g, mut l) = (start, heard(0));
            l.hear();
            assert_eq!(g.frame(10.0, false, &mut l), Gate::Wait);
            assert_eq!(g.frame(20.0, false, &mut l), Gate::Restore);
            assert_eq!(g.restored(true, false, &l), None);
            // Once: the calm that follows forgets it, and is no news.
            assert_eq!(g.frame(30.0, false, &mut l), Gate::Run);
            l.calm();
            assert_eq!((l.count(), l.news()), (0, false));
            assert_eq!(g.frame(40.0, false, &mut l), Gate::Run);
            l.hear();
            assert_eq!(l.count(), 1);
            assert_eq!(g.frame(50.0, false, &mut l), Gate::Wait);
        }
    }

    /// Lost again while the new renderer is made: that one is dead too, and
    /// one that could not be made for it is no reason to give up.
    #[test]
    fn a_loss_during_the_restore_starts_it_over() {
        for made in [true, false] {
            let (mut g, mut l) = (Guard::Fine, heard(1));
            g.frame(0.0, true, &mut l);
            assert_eq!(g.frame(10.0, false, &mut l), Gate::Restore);
            l.hear();
            assert_eq!(g.frame(20.0, true, &mut l), Gate::Wait);
            assert_eq!(g.restored(made, false, &l), None);
            assert_eq!(g.frame(30.0, false, &mut l), Gate::Wait);
            assert_eq!(g.frame(40.0, false, &mut l), Gate::Restore);
            // Nothing lost, and no renderer: told.
            assert_eq!(g.restored(false, false, &l), Some(Cause::ContextLost));
        }
    }

    #[test]
    fn a_context_lost_again_and_again_is_not_restored_for_ever() {
        let (mut g, mut l) = (Guard::Fine, heard(MAX_LOSSES));
        g.frame(0.0, true, &mut l);
        assert_eq!(g.frame(1.0, false, &mut l), Gate::Fail(Cause::ContextLost));
    }
}
