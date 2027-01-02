//! The triangles of the sun's map on the GPU (ADR 0025 §14).
//!
//! Every caster is known by its **state**: all that its world triangles come
//! from (`PcRenderer::shadow_map_frame` writes it). One that had the same
//! state for [`STILL`] frames in a row is still: its triangles go into a span
//! of a *kept* buffer, once, and from then on the caster costs a comparison.
//! Any other goes with the frame's *loose* ones, written whole each frame. So
//! what moves never touches the kept buffers, nor does what moves in steps
//! longer than a frame (a simulation at 60 Hz on a screen of 120), up to
//! `STILL` frames a step.
//!
//! The kept buffers are blocks of [`FIRST`] to [`BLOCK`] bytes, each new one as
//! big as all before it, so a small scene holds little; each has its list of
//! free runs. A block nobody uses goes; when half of what is held is holes, the
//! emptiest block is given up and its casters find room in the others'.
//! Nothing here changes a picture: the same vertices are drawn, and a depth
//! map doesn't tell the order of its triangles.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;

use trino_core::shadow_cascades::MAX_CASCADES;

use super::batch::TexKey;
use super::shadow_map::{CasterTris, CutShadowVert, Draws};

/// The most bytes of a kept buffer; a bigger caster has one of its own.
const BLOCK: u64 = 1 << 20;
/// Bytes of the first one.
const FIRST: u64 = 1 << 16;
/// Frames in a row a caster was the same before it is kept.
const STILL: i32 = 8;
/// The most frames with a map an unseen caster keeps its span, and the
/// frames without one after which everything goes.
const IDLE: u64 = 600;
/// An unseen caster keeps its span for so many times the frames it was of
/// use: one that never was goes at the next look.
const WORTH: u64 = 8;
/// Frames a caster that found no room doesn't ask again: from this many to
/// twice as many, by its hash, so they don't all ask in the same frame.
const WAIT: i32 = 32;
/// Frames between two looks for idle casters and holes.
const TIDY: u64 = 64;
/// Frames a loose buffer four times too big stays.
const SLACK: u32 = 64;

const SOLID: usize = 0;
const CUT: usize = 1;
/// Bytes of a vertex of the solid and of the cut triangles.
const STRIDES: [u64; 2] = [
    core::mem::size_of::<[f32; 3]>() as u64,
    core::mem::size_of::<CutShadowVert>() as u64,
];

/// A place in the kept buffers, in vertices.
#[derive(Clone, Debug, PartialEq)]
struct Span {
    block: usize,
    at: Range<u32>,
}

/// The free runs of a block of `size` vertices, in order, none touching.
struct Block {
    size: u32,
    free: Vec<Range<u32>>,
}

impl Block {
    fn new(size: u32) -> Block {
        Block {
            size,
            free: std::iter::once(0..size).collect(),
        }
    }

    fn take(&mut self, count: u32) -> Option<Range<u32>> {
        let i = (self.free.iter()).position(|r| r.end - r.start >= count)?;
        let at = self.free[i].start..self.free[i].start + count;
        self.free[i].start = at.end;
        if self.free[i].is_empty() {
            self.free.remove(i);
        }
        Some(at)
    }

    fn give(&mut self, at: Range<u32>) {
        let i = self.free.partition_point(|r| r.start < at.start);
        self.free.insert(i, at);
        if i + 1 < self.free.len() && self.free[i].end == self.free[i + 1].start {
            self.free[i].end = self.free.remove(i + 1).end;
        }
        if i > 0 && self.free[i - 1].end == self.free[i].start {
            self.free[i - 1].end = self.free.remove(i).end;
        }
    }

    fn used(&self) -> u32 {
        self.size - self.free.iter().map(|r| r.end - r.start).sum::<u32>()
    }
}

/// The blocks of one kind of vertex, and what is written to them this frame.
#[derive(Default)]
struct Pool {
    /// By [`Span::block`]; `None`: a number to use again.
    blocks: Vec<Option<Block>>,
    buffers: Vec<Option<wgpu::Buffer>>,
    staged: Vec<u8>,
    /// Block, first vertex, bytes of `staged`.
    writes: Vec<(usize, u32, Range<usize>)>,
}

impl Pool {
    fn bytes(&self, stride: u64) -> u64 {
        let sizes = self.blocks.iter().flatten().map(|b| u64::from(b.size));
        sizes.sum::<u64>() * stride
    }

    /// Room for `verts` whose blocks may take `room` more bytes.
    fn put(&mut self, verts: &[u8], stride: u64, room: u64) -> Option<Span> {
        let count = (verts.len() as u64 / stride) as u32;
        let taken = (self.blocks.iter_mut().enumerate())
            .find_map(|(block, b)| Some((block, b.as_mut()?.take(count)?)));
        let (block, at) = match taken {
            Some(t) => t,
            None => {
                let size = self.bytes(stride).clamp(FIRST, BLOCK) / stride;
                // (Near the limit, what is left of it.)
                let size = size.min(room / stride).max(u64::from(count));
                if size * stride > room {
                    return None;
                }
                let block = (self.blocks.iter().position(Option::is_none)).unwrap_or_else(|| {
                    self.blocks.push(None);
                    self.buffers.push(None);
                    self.blocks.len() - 1
                });
                let mut b = Block::new(size as u32);
                let at = b.take(count).expect("made for it");
                self.blocks[block] = Some(b);
                (block, at)
            }
        };
        let from = self.staged.len();
        self.staged.extend_from_slice(verts);
        let to = self.staged.len();
        match self.writes.last_mut() {
            Some((b, first, bytes))
                // (The last bytes may be of a caster that found no room for
                // the rest of it: they are no one's.)
                if *b == block
                    && bytes.end == from
                    && u64::from(*first) * stride + bytes.len() as u64
                        == u64::from(at.start) * stride =>
            {
                bytes.end = to;
            }
            _ => self.writes.push((block, at.start, from..to)),
        }
        Some(Span { block, at })
    }

    fn give(&mut self, span: Span) {
        let Some(b) = &mut self.blocks[span.block] else {
            return;
        };
        b.give(span.at);
        if b.used() == 0 {
            self.blocks[span.block] = None;
            self.buffers[span.block] = None;
            // (Its number may be another's before the frame is over.)
            self.writes.retain(|w| w.0 != span.block);
        }
    }

    /// The block to give up, when half of what the blocks hold is holes and
    /// the others have room for what it has.
    fn sparse(&self, stride: u64) -> Option<usize> {
        let used = |b: &Block| u64::from(b.used()) * stride;
        let (held, all) = (
            self.bytes(stride),
            self.blocks.iter().flatten().map(used).sum::<u64>(),
        );
        let blocks = self.blocks.iter().enumerate();
        let (i, _) = blocks
            .filter_map(|(i, b)| Some((i, b.as_ref()?)))
            .min_by_key(|(_, b)| u64::from(b.used()) * 1024 / u64::from(b.size))?;
        (held > 2 * all.max(BLOCK / 2)).then_some(i)
    }

    /// Send what was put this frame; the bytes.
    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, stride: u64) -> u32 {
        for (block, buffer) in self.blocks.iter().zip(&mut self.buffers) {
            if let (Some(b), None) = (block, &buffer) {
                *buffer = Some(vertices(
                    device,
                    "trino-shadow-kept",
                    u64::from(b.size) * stride,
                ));
            }
        }
        let mut sent = 0;
        for (block, first, bytes) in self.writes.drain(..) {
            if let Some(b) = &self.buffers[block] {
                sent += bytes.len() as u32;
                queue.write_buffer(b, u64::from(first) * stride, &self.staged[bytes]);
            }
        }
        self.staged.clear();
        sent
    }
}

fn vertices(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A buffer written whole each frame.
#[derive(Default)]
struct Loose {
    buffer: Option<wgpu::Buffer>,
    /// Frames in a row it was four times too big.
    slack: u32,
}

impl Loose {
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> u32 {
        let need = (bytes.len() as u64).next_power_of_two().max(4096);
        let held = self.bytes();
        self.slack = if held > 4 * need { self.slack + 1 } else { 0 };
        if self.slack > SLACK {
            self.buffer = None;
        }
        if bytes.is_empty() {
            return 0;
        }
        if self.bytes() < bytes.len() as u64 {
            self.buffer = Some(vertices(device, "trino-shadow-casters", need));
            self.slack = 0;
        }
        queue.write_buffer(self.buffer.as_ref().expect("just made"), 0, bytes);
        bytes.len() as u32
    }

    fn bytes(&self) -> u64 {
        self.buffer.as_ref().map_or(0, |b| b.size())
    }
}

/// A list of draws per map, and one per map's still layer.
pub(super) const SLOTS: usize = 2 * MAX_CASCADES;

/// A still caster's triangles.
struct Kept {
    /// Compared whole: its hash finds it and proves nothing.
    state: Box<[u32]>,
    /// The frame it was kept, and the last one that drew it.
    since: u64,
    seen: u64,
    solid: Option<Span>,
    cut: Vec<(TexKey, Span)>,
}

/// Where a run of triangles is: a kept block, or the loose buffer.
type Place = (Option<usize>, Range<u32>);

#[derive(Default)]
pub(super) struct SunCasters {
    /// Frames with a map so far, and frames since the last one.
    frame: u64,
    without: u64,
    hasher: RandomState,
    kept: HashMap<u64, Kept>,
    /// The states of the last frame's loose casters, and this one's, with the
    /// frames in a row each was there (less than none: it waits for room).
    before: HashMap<u64, i32>,
    now: HashMap<u64, i32>,
    pools: [Pool; 2],
    loose: CasterTris,
    loose_bufs: [Loose; 2],
    /// A caster found no room: the unseen ones go, before it asks again.
    full: bool,
    /// One caster's triangles (scratch).
    one: CasterTris,
    /// What the frame draws into each map (one without cascades), and then
    /// into each map's still layer.
    solid: [Vec<Place>; SLOTS],
    cut: [Vec<(TexKey, Place)>; SLOTS],
}

impl SunCasters {
    /// A frame with a map begins.
    pub fn begin(&mut self) {
        self.frame += 1;
        self.without = 0;
        self.loose.clear();
        self.solid.iter_mut().for_each(Vec::clear);
        self.cut.iter_mut().for_each(Vec::clear);
        std::mem::swap(&mut self.before, &mut self.now);
        self.now.clear();
        if self.full && self.frame.is_multiple_of(STILL as u64) {
            self.full = false;
            let last = self.frame - 1;
            self.drop_if(|k| k.seen < last);
        }
        if self.frame.is_multiple_of(TIDY) {
            self.tidy();
        }
    }

    fn tidy(&mut self) {
        let last = self.frame - 1;
        self.drop_if(|k| last - k.seen > IDLE.min(WORTH * (k.seen - k.since)));
        for kind in [SOLID, CUT] {
            let Some(block) = self.pools[kind].sparse(STRIDES[kind]) else {
                continue;
            };
            let there = |s: &Span| s.block == block;
            let moved = self.drop_if(|k| match kind {
                SOLID => k.solid.as_ref().is_some_and(there),
                _ => k.cut.iter().any(|(_, s)| there(s)),
            });
            // (Still, as far as anyone knows: they are kept again at once.)
            self.before.extend(moved.into_iter().map(|h| (h, STILL)));
        }
    }

    /// Let go of the casters `gone` says; their hashes.
    fn drop_if(&mut self, gone: impl Fn(&Kept) -> bool) -> Vec<u64> {
        let which = |(h, k): (&u64, &Kept)| gone(k).then_some(*h);
        let hashes: Vec<u64> = self.kept.iter().filter_map(which).collect();
        for h in &hashes {
            let k = self.kept.remove(h).expect("just found");
            if let Some(s) = k.solid {
                self.pools[SOLID].give(s);
            }
            for (_, s) in k.cut {
                self.pools[CUT].give(s);
            }
        }
        hashes
    }

    /// A caster that is another every frame, its triangles by `emit`, into
    /// the maps of `mask` (bit `i`: map `i`).
    pub fn loose(&mut self, mask: u8, emit: impl FnOnce(&mut CasterTris)) {
        let solid = self.loose.solid.len() as u32;
        let cut = self.loose.cut.len() as u32;
        emit(&mut self.loose);
        let solid = solid..self.loose.solid.len() as u32;
        // (The first run may have grown from one already there.)
        let runs = self.loose.runs.iter().rev();
        let runs = runs.take_while(|(_, r)| r.end > cut);
        for i in maps(mask) {
            if !solid.is_empty() {
                self.solid[i].push((None, solid.clone()));
            }
            let new = runs
                .clone()
                .map(|(t, r)| (*t, (None, r.start.max(cut)..r.end)));
            self.cut[i].extend(new);
        }
    }

    /// The caster of `state`, its triangles by `emit` when they aren't there,
    /// into the maps of `mask`. `limit`: the most bytes the kept buffers may
    /// take.
    pub fn add(&mut self, state: &[u32], limit: u64, mask: u8, emit: impl FnOnce(&mut CasterTris)) {
        let hash = self.hasher.hash_one(state);
        let known = self.kept.get_mut(&hash);
        let free = known.is_none();
        if let Some(k) = known
            && *k.state == *state
        {
            // (Two alike are one: the map can't tell.)
            if k.seen != self.frame {
                k.seen = self.frame;
                place(&mut self.solid, &mut self.cut, mask, k);
            }
            return;
        }
        let same = self.before.get(&hash).copied().unwrap_or(0);
        if !free || same < STILL {
            self.now.insert(hash, same + 1);
            self.loose(mask, emit);
            return;
        }
        let mut one = std::mem::take(&mut self.one);
        one.clear();
        emit(&mut one);
        if !self.keep(hash, state, &one, limit, mask) {
            // No room: it asks again in a while.
            self.full = true;
            self.now
                .insert(hash, STILL - WAIT - (hash % WAIT as u64) as i32);
            self.loose(mask, |out| out.append(&one));
        }
        self.one = one;
    }

    /// A caster of `state` no map draws this frame (a kept cascade's): it is
    /// there all the same, so it isn't let go, and stays as still as it was.
    pub fn see(&mut self, state: &[u32]) {
        let hash = self.hasher.hash_one(state);
        if let Some(k) = self.kept.get_mut(&hash)
            && *k.state == *state
        {
            k.seen = self.frame;
            return;
        }
        let same = self.before.get(&hash).copied().unwrap_or(0);
        self.now.insert(hash, same + 1);
    }

    fn keep(&mut self, hash: u64, state: &[u32], tris: &CasterTris, limit: u64, mask: u8) -> bool {
        let mut k = Kept {
            state: state.into(),
            since: self.frame,
            seen: self.frame,
            solid: None,
            cut: Vec::new(),
        };
        let room = limit.saturating_sub(self.kept_bytes());
        if !tris.solid.is_empty() {
            let bytes = bytemuck::cast_slice(&tris.solid);
            k.solid = self.pools[SOLID].put(bytes, STRIDES[SOLID], room);
            if k.solid.is_none() {
                return false;
            }
        }
        for (texture, run) in &tris.runs {
            let verts = &tris.cut[run.start as usize..run.end as usize];
            let room = limit.saturating_sub(self.kept_bytes());
            let Some(s) = self.pools[CUT].put(bytemuck::cast_slice(verts), STRIDES[CUT], room)
            else {
                k.solid.into_iter().for_each(|s| self.pools[SOLID].give(s));
                k.cut.into_iter().for_each(|(_, s)| self.pools[CUT].give(s));
                return false;
            };
            k.cut.push((*texture, s));
        }
        place(&mut self.solid, &mut self.cut, mask, &k);
        self.kept.insert(hash, k);
        true
    }

    /// Every caster was added: send what is new. The bytes sent.
    pub fn finish(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> u32 {
        // Neighbors join: a level kept in one go is one draw.
        for solid in &mut self.solid {
            solid.sort_unstable_by_key(|(b, r)| (*b, r.start));
            solid.dedup_by(|b, a| joined(&mut a.0, &mut a.1, b));
        }
        for cut in &mut self.cut {
            cut.sort_unstable_by_key(|(t, (b, r))| (t.group(), *b, r.start));
            cut.dedup_by(|b, a| a.0 == b.0 && joined(&mut a.1.0, &mut a.1.1, &mut b.1));
        }
        let mut sent = 0;
        for (kind, pool) in self.pools.iter_mut().enumerate() {
            sent += pool.flush(device, queue, STRIDES[kind]);
        }
        let [solid, cut] = &mut self.loose_bufs;
        sent += solid.write(device, queue, bytemuck::cast_slice(&self.loose.solid));
        sent += cut.write(device, queue, bytemuck::cast_slice(&self.loose.cut));
        sent
    }

    /// The textures that cut this frame's casters.
    pub fn textures(&self) -> impl Iterator<Item = &TexKey> {
        self.cut.iter().flatten().map(|(t, _)| t)
    }

    /// How many runs the frame draws.
    pub fn draw_count(&self) -> usize {
        let solid = self.solid.iter().map(Vec::len);
        solid.chain(self.cut.iter().map(Vec::len)).sum()
    }

    /// The frame's draws into map `map`, with the groups of their textures.
    pub fn draws<'a>(
        &'a self,
        map: usize,
        groups: &'a HashMap<TexKey, wgpu::BindGroup>,
    ) -> Draws<'a> {
        let buffer = |kind: usize, block: Option<usize>| match block {
            Some(b) => self.pools[kind].buffers[b].as_ref(),
            None => self.loose_bufs[kind].buffer.as_ref(),
        };
        Draws {
            solid: (self.solid[map].iter())
                .filter_map(|(b, r)| Some((buffer(SOLID, *b)?, r.clone())))
                .collect(),
            cut: (self.cut[map].iter())
                .filter_map(|(t, (b, r))| Some((groups.get(t)?, buffer(CUT, *b)?, r.clone())))
                .collect(),
        }
    }

    /// A frame ended, with a map or without.
    pub fn age(&mut self) {
        self.without += 1;
        if self.without > IDLE {
            self.clear();
        }
    }

    /// Let go of every buffer: the next frame with a map starts over.
    pub fn clear(&mut self) {
        self.kept.clear();
        self.before.clear();
        self.now.clear();
        self.solid.iter_mut().for_each(Vec::clear);
        self.cut.iter_mut().for_each(Vec::clear);
        self.pools = Default::default();
        self.loose_bufs = Default::default();
        self.without = 0;
    }

    fn kept_bytes(&self) -> u64 {
        (self.pools.iter().zip(STRIDES))
            .map(|(p, stride)| p.bytes(stride))
            .sum()
    }

    /// The bytes of its buffers.
    pub fn bytes(&self) -> u64 {
        self.kept_bytes() + self.loose_bufs.iter().map(Loose::bytes).sum::<u64>()
    }
}

/// The lists of `mask`.
fn maps(mask: u8) -> impl Iterator<Item = usize> {
    (0..SLOTS).filter(move |i| mask & (1 << i) != 0)
}

/// A kept caster's spans into the lists of the maps of `mask`.
fn place(
    solid: &mut [Vec<Place>; SLOTS],
    cut: &mut [Vec<(TexKey, Place)>; SLOTS],
    mask: u8,
    k: &Kept,
) {
    for i in maps(mask) {
        solid[i].extend(k.solid.iter().map(|s| (Some(s.block), s.at.clone())));
        let runs = k.cut.iter();
        cut[i].extend(runs.map(|(t, s)| (*t, (Some(s.block), s.at.clone()))));
    }
}

/// Join the run `b` to the one before it when it goes on where that ends.
fn joined(block: &mut Option<usize>, at: &mut Range<u32>, b: &mut Place) -> bool {
    let on = *block == b.0 && at.end == b.1.start;
    if on {
        at.end = b.1.end;
    }
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocks_holes_are_used_again_and_heal() {
        let mut b = Block::new(100);
        let spans: Vec<_> = (0..5).map(|_| b.take(20).unwrap()).collect();
        assert_eq!((b.take(1), b.used()), (None, 100));
        for i in [1, 3, 2] {
            b.give(spans[i].clone());
        }
        assert_eq!(b.free.len(), 1, "one hole, whatever the order");
        assert_eq!(b.take(60), Some(20..80));
        b.give(20..80);
        b.give(spans[4].clone());
        b.give(spans[0].clone());
        assert_eq!((b.free.len(), b.used()), (1, 0));
    }

    /// What the writes of [`frame_of`] leave in the kept buffers.
    type Gpu = [HashMap<usize, Vec<u8>>; 2];

    /// Without a GPU: a frame of casters, each its state and its solid and
    /// cut vertices, that all say whose they are. Its writes are done in
    /// `gpu`, inside their blocks. How many casters were placed.
    fn frame_of(
        s: &mut SunCasters,
        casters: impl Iterator<Item = (u32, usize, usize)>,
        limit: u64,
        gpu: &mut Gpu,
    ) -> usize {
        s.begin();
        let mut emitted = 0;
        for (k, solid, cut) in casters {
            s.add(&[k], limit, 1, |out| {
                emitted += 1;
                out.solid.resize(out.solid.len() + solid, [k as f32; 3]);
                let from = out.cut.len() as u32;
                out.cut.resize(out.cut.len() + cut, cut_vert(k));
                if cut > 0 {
                    out.runs.push((texture(), from..from + cut as u32));
                }
            });
        }
        for (kind, p) in s.pools.iter_mut().enumerate() {
            gpu[kind].retain(|b, _| p.blocks.get(*b).is_some_and(Option::is_some));
            for (block, first, bytes) in p.writes.drain(..) {
                let b = p.blocks[block].as_ref().expect("a block that is there");
                let size = (u64::from(b.size) * STRIDES[kind]) as usize;
                let (at, len) = ((u64::from(first) * STRIDES[kind]) as usize, bytes.len());
                assert!(at + len <= size, "{len} bytes at {at} of {size}");
                let buffer = gpu[kind].entry(block).or_default();
                buffer.resize(size, 0);
                buffer[at..at + len].copy_from_slice(&p.staged[bytes]);
            }
            p.staged.clear();
        }
        emitted
    }

    fn cut_vert(k: u32) -> CutShadowVert {
        CutShadowVert {
            pos: [k as f32; 3],
            uv: [0.5; 2],
            cutoff: 128.0,
        }
    }

    fn texture() -> TexKey {
        TexKey::billboard(1, trino_core::TexFilter::Point)
    }

    /// Every kept caster has its own vertices, and nobody else's, in `gpu`.
    fn check(s: &SunCasters, gpu: &Gpu) {
        let there = |kind: usize, at: &Span| {
            let [a, b] = [at.at.start, at.at.end].map(|v| (u64::from(v) * STRIDES[kind]) as usize);
            &gpu[kind][&at.block][a..b]
        };
        for k in s.kept.values() {
            let id = k.state[0];
            if let Some(at) = &k.solid {
                let want = vec![[id as f32; 3]; at.at.len()];
                let same = there(SOLID, at) == bytemuck::cast_slice::<_, u8>(&want);
                assert!(same, "the solid part of {id}");
            }
            for (_, at) in &k.cut {
                let want = vec![cut_vert(id); at.at.len()];
                let same = there(CUT, at) == bytemuck::cast_slice::<_, u8>(&want);
                assert!(same, "the cut part of {id}");
            }
        }
    }

    /// Solid casters of 300 to 2,397 vertices.
    fn frame(s: &mut SunCasters, states: impl Iterator<Item = u32>, limit: u64) -> usize {
        let casters = states.map(|k| (k, 3 * (100 + k as usize % 700), 0));
        frame_of(s, casters, limit, &mut Default::default())
    }

    /// Until what is still is kept.
    fn settle(s: &mut SunCasters, states: Range<u32>, limit: u64) {
        for _ in 0..=STILL {
            assert_eq!(frame(s, states.clone(), limit), states.len());
        }
    }

    /// A kept cascade draws no caster: one only seen keeps its span, and one
    /// neither drawn nor seen is let go.
    #[test]
    fn a_caster_only_seen_is_not_let_go() {
        for seen in [true, false] {
            let mut s = SunCasters::default();
            settle(&mut s, 0..1, u64::MAX);
            assert_eq!(s.kept.len(), 1);
            for _ in 0..IDLE + 2 * TIDY {
                s.begin();
                if seen {
                    s.see(&[0]);
                }
            }
            assert_eq!(s.kept.len(), usize::from(seen), "seen: {seen}");
            let again = frame(&mut s, 0..1, u64::MAX);
            assert_eq!(again, usize::from(!seen), "its triangles are there");
        }
    }

    /// The part of a caster that found room, given back as the rest found
    /// none, is in nobody's write: not in the one of the caster before it,
    /// that the one after it goes on.
    #[test]
    fn what_found_no_room_is_written_nowhere() {
        let (mut s, mut gpu) = (SunCasters::default(), Gpu::default());
        // 1 and 2 leave the first block room for 4 alone; the solid part of
        // 3 opens a second one, and its cut part is past the limit.
        let casters = [(1, 3000, 0), (2, 1200, 0), (3, 3000, 3000), (4, 600, 0)];
        for _ in 0..=STILL {
            frame_of(&mut s, casters.into_iter(), 150_000, &mut gpu);
        }
        let mut kept: Vec<u32> = s.kept.values().map(|k| k.state[0]).collect();
        kept.sort_unstable();
        assert_eq!(kept, [1, 2, 4], "all but the one with holes");
        assert_eq!(s.kept_bytes(), FIRST / 12 * 12, "one block");
        check(&s, &gpu);
    }

    /// Casters of both parts that come, rest and go in a store that is too
    /// small for them: what is kept is always right.
    #[test]
    fn a_tight_store_never_mixes_its_casters() {
        let mut rng = trino_core::Rng::new(317);
        let (mut placed, mut refused) = (0, 0);
        for limit in [100_000, 150_000, 400_000, 3 * BLOCK] {
            let (mut s, mut gpu) = (SunCasters::default(), Gpu::default());
            let mut casters: Vec<(u32, usize, usize)> = Vec::new();
            for n in 0..150 * STILL as u32 {
                if n.is_multiple_of(STILL as u32 / 2) {
                    casters.retain(|_| rng.next_u32() % 8 != 0);
                    for k in 0..rng.next_u32() % 12 {
                        let [a, b] = [0; 2].map(|_| 3 * (rng.next_u32() % 800) as usize);
                        let (a, b) = match rng.next_u32() % 3 {
                            0 => (a, 0),
                            1 => (0, b),
                            _ => (a, b),
                        };
                        casters.push((n * 100 + k, a, b));
                    }
                }
                frame_of(&mut s, casters.iter().copied(), limit, &mut gpu);
                assert!(s.kept_bytes() <= limit);
                check(&s, &gpu);
                placed += s.kept.values().filter(|k| k.since == s.frame).count();
                refused += s.now.values().filter(|w| **w <= STILL - WAIT).count();
            }
        }
        assert!(placed > 500 && refused > 500, "{placed}, {refused}");
    }

    /// Movers that stay for some frames between two steps, as a simulation
    /// slower than the screen has them, are never kept, and the buffers
    /// don't change.
    #[test]
    fn what_moves_in_steps_is_never_kept() {
        type Step = fn(u32) -> u32;
        let steps: [(&str, Step); 4] = [
            ("60 Hz at 120", |n| n / 2),
            ("50 Hz at 60: one frame in six again", |n| n - n / 6),
            ("60 Hz at 144", |n| n * 60 / 144),
            ("30 Hz at 240", |n| n / 8),
        ];
        for (what, step) in steps {
            let mut s = SunCasters::default();
            settle(&mut s, 0..50, u64::MAX);
            let held = s.kept_bytes();
            for n in 0..1500 {
                let movers = (0..20).map(|k| 1000 + 20 * step(n) + k);
                let placed = frame(&mut s, (0..50).chain(movers), u64::MAX);
                assert_eq!(placed, 20, "{what}");
                assert_eq!((s.kept.len(), s.kept_bytes()), (50, held), "{what}");
            }
        }
    }

    /// One that rests for a moment, over and over, leaves its old places
    /// soon; one that was there for long waits `IDLE` frames.
    #[test]
    fn what_was_of_little_use_goes_soon() {
        let mut s = SunCasters::default();
        let rest = STILL as u32 + 4;
        settle(&mut s, 0..1, u64::MAX);
        for _ in 0..200 {
            frame(&mut s, 0..1, u64::MAX);
        }
        let mut most = 0;
        for n in 0..500 {
            frame(&mut s, std::iter::once(1 + n / rest), u64::MAX);
            most = most.max(s.kept.len());
        }
        let last = TIDY as usize + WORTH as usize * 4;
        assert!(most <= 3 + last / rest as usize, "{most} kept");
        assert_eq!(frame(&mut s, 0..1, u64::MAX), 0, "still there");
    }

    /// Past the limit, those without room ask again now and then, not all in
    /// a frame, and get it once there is some.
    #[test]
    fn who_found_no_room_waits_before_it_asks_again() {
        let mut s = SunCasters::default();
        let limit = 2 * BLOCK;
        settle(&mut s, 0..500, limit);
        let rest = 500 - s.kept.len();
        assert!(rest > 200, "{rest}");
        let asked = |s: &SunCasters| {
            s.now
                .iter()
                .filter(|(h, w)| **w == STILL - WAIT - (*h % WAIT as u64) as i32)
                .count()
        };
        assert_eq!(asked(&s), rest, "all of them, the first time");
        let mut all = 0;
        for _ in 0..2 * WAIT {
            assert_eq!(frame(&mut s, 0..500, limit), rest);
            let n = asked(&s);
            assert!(n < rest / 4, "{n} of {rest} in a frame");
            all += n;
        }
        assert!(all >= rest && all <= 2 * rest, "{all} for {rest}");
        // Those that were kept leave.
        let kept: Vec<u32> = s.kept.values().map(|k| k.state[0]).collect();
        let left: Vec<u32> = (0..500).filter(|k| !kept.contains(k)).take(100).collect();
        for _ in 0..4 * WAIT {
            frame(&mut s, left.iter().copied(), limit);
        }
        assert_eq!(frame(&mut s, left.iter().copied(), limit), 0, "room now");
    }

    #[test]
    fn what_stays_is_placed_until_it_is_still_and_never_again() {
        let mut s = SunCasters::default();
        settle(&mut s, 0..50, u64::MAX);
        assert!(s.loose.solid.is_empty());
        let used = 12 * (0..50).map(|k| 3 * (100 + k)).sum::<u64>();
        assert!(
            s.kept_bytes() <= 2 * used + FIRST,
            "a small scene holds little: {} for {used}",
            s.kept_bytes()
        );
        for _ in 0..200 {
            assert_eq!(frame(&mut s, 0..50, u64::MAX), 0);
        }
        // Another one each frame is never kept.
        let held = s.kept_bytes();
        for k in 0..200 {
            assert_eq!(frame(&mut s, (0..50).chain([1000 + k]), u64::MAX), 1);
        }
        assert_eq!((s.kept.len(), s.kept_bytes()), (50, held));
    }

    #[test]
    fn levels_that_come_and_go_leave_no_holes_behind() {
        let mut s = SunCasters::default();
        // Casters replaced a few at a time, over and over.
        for step in 0..400u32 {
            let from = step * 7;
            for _ in 0..12 {
                frame(&mut s, from..from + 200, u64::MAX);
            }
        }
        let used: u64 = (s.pools[SOLID].blocks.iter().flatten())
            .map(|b| u64::from(b.used()) * STRIDES[SOLID])
            .sum();
        // (Those unseen for a while count: they wait for `IDLE`.)
        assert!(s.kept.len() < 200 + 7 * (IDLE + TIDY) as usize / 12 + 7);
        assert!(
            s.kept_bytes() <= 2 * used + BLOCK,
            "{} held for {used}",
            s.kept_bytes()
        );
        for _ in 0..IDLE + 2 * TIDY {
            frame(&mut s, 0..1, u64::MAX);
        }
        assert!(s.kept.len() == 1 && s.kept_bytes() <= BLOCK);
        (0..=IDLE).for_each(|_| s.age());
        assert_eq!(s.kept_bytes(), 0, "no map for a while");
    }

    #[test]
    fn a_full_store_leaves_the_rest_to_the_frame() {
        let mut s = SunCasters::default();
        let limit = 2 * BLOCK;
        settle(&mut s, 0..500, limit);
        let (kept, rest) = (s.kept.len(), frame(&mut s, 0..500, limit));
        assert!(s.kept_bytes() <= limit && kept > 0);
        assert_eq!(kept + rest, 500, "each caster is there once");
        assert!(!s.loose.solid.is_empty());
    }

    /// Two states of one hash: the second is no less itself.
    #[test]
    fn a_hash_alone_is_no_caster() {
        let mut s = SunCasters::default();
        settle(&mut s, 7..8, u64::MAX);
        let k = s.kept.values_mut().next().unwrap();
        k.state = [8].into();
        assert_eq!(frame(&mut s, 7..8, u64::MAX), 1);
        assert_eq!(s.loose.solid[0], [7.0; 3]);
    }

    #[test]
    fn each_map_draws_its_own_casters() {
        let mut s = SunCasters::default();
        let emit = |k: u32| {
            move |out: &mut CasterTris| out.solid.resize(out.solid.len() + 3, [k as f32; 3])
        };
        let count = |v: &[Place]| v.iter().map(|(_, r)| r.end - r.start).sum::<u32>();
        let counts = |s: &SunCasters| {
            let c = s.solid.each_ref().map(|v| count(v));
            (c[0], c[1], c[2])
        };
        // Loose at first, then kept.
        for f in 0..2 * STILL {
            s.begin();
            s.add(&[1], u64::MAX, 0b001, emit(1));
            s.add(&[2], u64::MAX, 0b011, emit(2));
            s.add(&[3], u64::MAX, 0b010, emit(3));
            assert_eq!(counts(&s), (6, 6, 0), "frame {f}");
        }
        assert_eq!(s.kept.len(), 3);
        // One no map draws is kept, and counted still.
        s.begin();
        s.see(&[1]);
        s.see(&[4]);
        assert_eq!(counts(&s), (0, 0, 0));
        assert_eq!(s.kept.values().filter(|k| k.seen == s.frame).count(), 1);
        for _ in 0..STILL {
            s.begin();
            s.see(&[4]);
        }
        s.begin();
        s.add(&[4], u64::MAX, 0b100, emit(4));
        assert_eq!(s.kept.len(), 4, "still the whole time it was only seen");
    }
}
