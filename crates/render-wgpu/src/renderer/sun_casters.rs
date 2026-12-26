//! The triangles of the sun's map on the GPU (ADR 0025 §14).
//!
//! Every caster is known by its **state**: all that its world triangles come
//! from (`PcRenderer::shadow_map_frame` writes it). One that had the same
//! state the frame before is still: its triangles go into a span of a *kept*
//! buffer, once, and from then on the caster costs a comparison. Any other
//! goes with the frame's *loose* ones, written whole each frame, so what
//! moves never touches the kept buffers.
//!
//! The kept buffers are blocks of [`FIRST`] to [`BLOCK`] bytes, each new one as
//! big as all before it, so a small scene holds little; each has its list of
//! free runs. A block nobody uses goes; when half of what is held is holes, the
//! emptiest block is given up and its casters find room in the others'.
//! Nothing here changes a picture: the same vertices are drawn, and a depth
//! map doesn't tell the order of its triangles.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;

use super::batch::TexKey;
use super::shadow_map::{CasterTris, CutShadowVert, Draws};

/// The most bytes of a kept buffer; a bigger caster has one of its own.
const BLOCK: u64 = 1 << 20;
/// Bytes of the first one.
const FIRST: u64 = 1 << 16;
/// Frames with a map after which an unseen caster loses its span, and frames
/// without one after which everything goes.
const IDLE: u64 = 600;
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
                if *b == block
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
        for (block, first, bytes) in self.writes.drain(..) {
            if let Some(b) = &self.buffers[block] {
                queue.write_buffer(b, u64::from(first) * stride, &self.staged[bytes]);
            }
        }
        let sent = self.staged.len() as u32;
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

/// A still caster's triangles.
struct Kept {
    /// Compared whole: its hash finds it and proves nothing.
    state: Box<[u32]>,
    /// The last frame that drew it.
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
    /// The states of the last frame's loose casters, and this one's.
    before: HashSet<u64>,
    now: HashSet<u64>,
    pools: [Pool; 2],
    loose: CasterTris,
    loose_bufs: [Loose; 2],
    /// A caster found no room: the unseen ones go at once.
    full: bool,
    /// One caster's triangles (scratch).
    one: CasterTris,
    /// What the frame draws.
    solid: Vec<Place>,
    cut: Vec<(TexKey, Place)>,
}

impl SunCasters {
    /// A frame with a map begins.
    pub fn begin(&mut self) {
        self.frame += 1;
        self.without = 0;
        self.loose.clear();
        self.solid.clear();
        self.cut.clear();
        std::mem::swap(&mut self.before, &mut self.now);
        self.now.clear();
        if std::mem::take(&mut self.full) {
            let last = self.frame - 1;
            self.drop_if(|k| k.seen < last);
        }
        if self.frame.is_multiple_of(TIDY) {
            self.tidy();
        }
    }

    fn tidy(&mut self) {
        let old = self.frame.saturating_sub(IDLE);
        self.drop_if(|k| k.seen < old);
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
            self.before.extend(moved);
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

    /// A caster that is another every frame.
    pub fn loose(&mut self) -> &mut CasterTris {
        &mut self.loose
    }

    /// The caster of `state`, its triangles by `emit` when they aren't there.
    /// `limit`: the most bytes the kept buffers may take.
    pub fn add(&mut self, state: &[u32], limit: u64, emit: impl FnOnce(&mut CasterTris)) {
        let hash = self.hasher.hash_one(state);
        let known = self.kept.get_mut(&hash);
        let free = known.is_none();
        if let Some(k) = known
            && *k.state == *state
        {
            // (Two alike are one: the map can't tell.)
            if k.seen != self.frame {
                k.seen = self.frame;
                let solid = k.solid.iter().map(|s| (Some(s.block), s.at.clone()));
                self.solid.extend(solid);
                let cut = k.cut.iter();
                self.cut
                    .extend(cut.map(|(t, s)| (*t, (Some(s.block), s.at.clone()))));
            }
            return;
        }
        if !(free && self.before.contains(&hash)) {
            self.now.insert(hash);
            emit(&mut self.loose);
            return;
        }
        let mut one = std::mem::take(&mut self.one);
        one.clear();
        emit(&mut one);
        if !self.keep(hash, state, &one, limit) {
            // No room: it asks again next frame.
            self.full = true;
            self.now.insert(hash);
            self.loose.append(&one);
        }
        self.one = one;
    }

    fn keep(&mut self, hash: u64, state: &[u32], tris: &CasterTris, limit: u64) -> bool {
        let mut k = Kept {
            state: state.into(),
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
        let solid = k.solid.iter().map(|s| (Some(s.block), s.at.clone()));
        self.solid.extend(solid);
        let cut = k.cut.iter();
        self.cut
            .extend(cut.map(|(t, s)| (*t, (Some(s.block), s.at.clone()))));
        self.kept.insert(hash, k);
        true
    }

    /// Every caster was added: send what is new. The bytes sent.
    pub fn finish(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> u32 {
        let l = &self.loose;
        if !l.solid.is_empty() {
            self.solid.push((None, 0..l.solid.len() as u32));
        }
        let runs = l.runs.iter().map(|(t, r)| (*t, (None, r.clone())));
        self.cut.extend(runs);
        // Neighbors join: a level kept in one go is one draw.
        self.solid.sort_unstable_by_key(|(b, r)| (*b, r.start));
        self.solid.dedup_by(|b, a| joined(&mut a.0, &mut a.1, b));
        self.cut
            .sort_unstable_by_key(|(t, (b, r))| (t.group(), *b, r.start));
        self.cut
            .dedup_by(|b, a| a.0 == b.0 && joined(&mut a.1.0, &mut a.1.1, &mut b.1));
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
        self.cut.iter().map(|(t, _)| t)
    }

    /// How many runs the frame draws.
    pub fn draw_count(&self) -> usize {
        self.solid.len() + self.cut.len()
    }

    /// The frame's draws, with the groups of their textures.
    pub fn draws<'a>(&'a self, groups: &'a HashMap<TexKey, wgpu::BindGroup>) -> Draws<'a> {
        let buffer = |kind: usize, block: Option<usize>| match block {
            Some(b) => self.pools[kind].buffers[b].as_ref(),
            None => self.loose_bufs[kind].buffer.as_ref(),
        };
        Draws {
            solid: (self.solid.iter())
                .filter_map(|(b, r)| Some((buffer(SOLID, *b)?, r.clone())))
                .collect(),
            cut: (self.cut.iter())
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
        self.solid.clear();
        self.cut.clear();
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

    /// Without a GPU: the accounts of a store whose casters come and go.
    fn frame(s: &mut SunCasters, states: impl Iterator<Item = u32>, limit: u64) -> usize {
        s.begin();
        let mut emitted = 0;
        for k in states {
            s.add(&[k], limit, |out| {
                emitted += 1;
                let n = 3 * (100 + k as usize % 700);
                out.solid.resize(out.solid.len() + n, [k as f32; 3]);
            });
        }
        for p in &mut s.pools {
            p.staged.clear();
            p.writes.clear();
        }
        emitted
    }

    #[test]
    fn what_stays_is_placed_twice_and_never_again() {
        let mut s = SunCasters::default();
        assert_eq!(
            frame(&mut s, 0..50, u64::MAX),
            50,
            "seen for the first time"
        );
        assert_eq!(frame(&mut s, 0..50, u64::MAX), 50, "still: into the kept");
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
        frame(&mut s, 0..500, limit);
        frame(&mut s, 0..500, limit);
        let (kept, rest) = (s.kept.len(), frame(&mut s, 0..500, limit));
        assert!(s.kept_bytes() <= limit && kept > 0);
        assert_eq!(kept + rest, 500, "each caster is there once");
        assert!(!s.loose.solid.is_empty());
    }

    /// Two states of one hash: the second is no less itself.
    #[test]
    fn a_hash_alone_is_no_caster() {
        let mut s = SunCasters::default();
        frame(&mut s, 7..8, u64::MAX);
        frame(&mut s, 7..8, u64::MAX);
        let k = s.kept.values_mut().next().unwrap();
        k.state = [8].into();
        assert_eq!(frame(&mut s, 7..8, u64::MAX), 1);
        assert_eq!(s.loose.solid[0], [7.0; 3]);
    }
}
