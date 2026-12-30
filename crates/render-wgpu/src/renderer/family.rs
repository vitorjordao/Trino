//! Families of pipelines, built one at a time (issue #417, ADR 0113): a draw
//! builds only the pipeline it binds, and a warm-up fills the rest.
//!
//! A [`Family`] is the slots of one target's pipelines and what builds one of
//! them. Its clones share the slots, so the warm-up fills the family frames
//! draw with, and neither builds a pipeline the other has.

use std::sync::{Arc, OnceLock};

// (The Web's wgpu handles are not `Send`: there is one thread there.)
#[cfg(not(target_arch = "wasm32"))]
type Make = dyn Fn(usize) -> wgpu::RenderPipeline + Send + Sync;
#[cfg(target_arch = "wasm32")]
type Make = dyn Fn(usize) -> wgpu::RenderPipeline;

struct Slots<const N: usize> {
    built: [OnceLock<wgpu::RenderPipeline>; N],
    make: Box<Make>,
}

/// `N` pipelines, each built the first time something asks for it.
pub(crate) struct Family<const N: usize> {
    slots: Arc<Slots<N>>,
    /// Bit `i`: slot `i` is part of the family.
    wanted: u32,
}

impl<const N: usize> Clone for Family<N> {
    fn clone(&self) -> Self {
        Family {
            slots: self.slots.clone(),
            wanted: self.wanted,
        }
    }
}

impl<const N: usize> Family<N> {
    // (One thread on the Web: see [`Make`].)
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    fn of(make: Box<Make>) -> Self {
        const { assert!(N > 0 && N <= 32) };
        Family {
            slots: Arc::new(Slots {
                built: std::array::from_fn(|_| OnceLock::new()),
                make,
            }),
            wanted: u32::MAX >> (32 - N),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(make: impl Fn(usize) -> wgpu::RenderPipeline + Send + Sync + 'static) -> Self {
        Self::of(Box::new(make))
    }

    #[cfg(target_arch = "wasm32")]
    pub fn new(make: impl Fn(usize) -> wgpu::RenderPipeline + 'static) -> Self {
        Self::of(Box::new(make))
    }

    /// The family without the slots `wanted` turns down.
    pub fn only(mut self, wanted: impl Fn(usize) -> bool) -> Self {
        for i in 0..N {
            if !wanted(i) {
                self.wanted &= !(1 << i);
            }
        }
        self
    }

    /// Slot `i` is part of the family.
    pub fn has(&self, i: usize) -> bool {
        self.wanted & (1 << i) != 0
    }

    /// Pipeline `i`, built now if nothing asked for it before. One another
    /// thread is building is waited for.
    pub fn get(&self, i: usize) -> &wgpu::RenderPipeline {
        debug_assert!(self.has(i), "no slot {i} in this family");
        self.slots.built[i].get_or_init(|| (self.slots.make)(i))
    }

    /// Take the pipelines `other` built into the slots still empty here
    /// (a warm-up's family, when a frame made its own meanwhile).
    pub fn adopt(&self, other: &Family<N>) {
        for (mine, theirs) in self.slots.built.iter().zip(&other.slots.built) {
            if let Some(p) = theirs.get() {
                let _ = mine.set(p.clone());
            }
        }
    }
}

/// A family as a warm-up sees it.
pub(crate) trait Fill: wgpu::WasmNotSendSync {
    /// Every pipeline of it is built.
    fn complete(&self) -> bool;
    /// Something drew from it, or filled it.
    fn started(&self) -> bool;
    /// Build the next missing one; `false`: none was.
    fn build_one(&self) -> bool;
}

/// A family to fill, of any size.
pub(crate) type Filler = Box<dyn Fill>;

impl<const N: usize> Fill for Family<N> {
    fn complete(&self) -> bool {
        (0..N).all(|i| !self.has(i) || self.slots.built[i].get().is_some())
    }

    fn started(&self) -> bool {
        self.slots.built.iter().any(|s| s.get().is_some())
    }

    fn build_one(&self) -> bool {
        let next = (0..N).find(|&i| self.has(i) && self.slots.built[i].get().is_none());
        if let Some(i) = next {
            self.get(i);
        }
        next.is_some()
    }
}

impl<const N: usize> Family<N> {
    /// Itself, to be filled by a warm-up.
    pub fn filler(&self) -> Filler {
        Box::new(self.clone())
    }
}

/// Fill every family of `all` (the workers).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fill(all: &[Filler]) {
    for f in all {
        while f.build_one() {}
    }
}

/// Keep `built` in `slot`, or take its pipelines into the family there.
pub(crate) fn keep<const N: usize>(slot: &mut Option<Family<N>>, built: Family<N>) {
    match slot {
        Some(there) => there.adopt(&built),
        None => *slot = Some(built),
    }
}
