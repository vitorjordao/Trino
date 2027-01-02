//! The browser-free half of the Web's asset groups (issue #56): which
//! group is where, its bundle's download, and the bundle's entries decoded
//! one at a time. The page's half (`groups`) sends the requests and uploads
//! what comes out; the host tests send them to a server of their own.
//!
//! The page keeps a bundle's bytes only until the group is up and the GPU had
//! room for it ([`Bundles::confirmed`], issue #287): what is decoded is held
//! by the renderer and the audio. A level loaded again takes the bundle from
//! the browser's HTTP cache ([`Cache::Kept`]), which asks the server only when
//! it kept none. What nobody keeps is a failure (issue #236): after a request
//! that failed, or a bundle that arrived damaged, the group's next load (after
//! `unload_group`, as [`trino_core::GroupTable`] says) skips that cache.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use trino_core::bundle::{Bundle, Entry, EntryKind as K};
use trino_core::{GroupHolder, GroupId, GroupTable, HwTier, LoadState};

/// A download in flight: its bytes (or error) once the browser has them.
pub type Slot = Rc<RefCell<Option<Result<Vec<u8>, String>>>>;

/// Where an answer may come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cache {
    /// As the browser sees fit: the first time.
    #[default]
    Default,
    /// It was here before: the browser's copy, however old, so that a level
    /// comes back from the build it was played on.
    Kept,
    /// The last answer was no good: the server's, never the browser's.
    Skip,
}

/// How to stop a fetch nobody wants any more: the page leaves it here.
pub type Abort = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// A bundle to fetch into `slot`.
pub struct Request {
    pub url: String,
    pub cache: Cache,
    pub slot: Slot,
    pub abort: Abort,
}

enum Download {
    Pending(Slot, Abort),
    Ready(Rc<Vec<u8>>),
}

/// The groups' states and downloads.
#[derive(Default)]
pub struct Bundles {
    pub table: GroupTable,
    names: HashMap<u32, String>,
    /// The pack the groups came with: their bundles sit beside it.
    pack_url: Option<String>,
    downloads: HashMap<u32, Download>,
    /// Groups whose last download was no good.
    spoiled: HashSet<u32>,
    /// Groups whose bundle was here, whole.
    seen: HashSet<u32>,
    current: Option<Cursor>,
    /// Loads set aside for one asked first, as far as they got.
    parked: Vec<Cursor>,
    /// Every bundle that arrived stays ([`Bundles::set_keep`]).
    keep: bool,
}

/// A group being decoded: its bundle and the next entry.
struct Cursor {
    group: GroupId,
    bytes: Rc<Vec<u8>>,
    next: usize,
    done: u64,
    total: u64,
}

/// One decoded asset. A sprite has its KTX2 file, `bytes` then empty, or its
/// pixels in `bytes` when the bake made no KTX2 of it.
pub struct Asset {
    pub kind: K,
    pub id: u32,
    pub bytes: Vec<u8>,
    pub ktx2: Option<Vec<u8>>,
}

/// What the loader's next step came to ([`Bundles::next`]).
pub enum Step {
    /// An asset of the group to upload, then `done` of `total` bytes of
    /// its bundle are through.
    Asset {
        group: GroupId,
        asset: Asset,
        done: u64,
        total: u64,
    },
    /// The group is ready.
    Ready(GroupId),
    /// The group failed: free what it had loaded ([`Bundles::take_free`]).
    Failed(GroupId, String),
}

impl Bundles {
    /// A group the pack at `pack_url` names.
    pub fn add(&mut self, id: u32, name: &str, pack_url: Option<&str>) {
        if self.table.add(GroupId(id)) {
            self.names.insert(id, name.to_string());
        }
        if let Some(url) = pack_url {
            self.set_pack_url(url);
        }
    }

    pub fn set_pack_url(&mut self, url: &str) {
        self.pack_url = Some(url.to_string());
    }

    pub fn pack_url(&self) -> Option<&str> {
        self.pack_url.as_deref()
    }

    /// Where `g`'s bundle is.
    pub fn url(&self, g: GroupId) -> Option<String> {
        let name = self.names.get(&g.0)?;
        Some(crate::pack::bundle_url(self.pack_url.as_deref()?, name))
    }

    /// `Platform::load_group_for`: a load that begins fetches the bundle
    /// with `send`, unless its bytes are still here or on their way.
    pub fn load(&mut self, g: GroupId, by: GroupHolder, send: impl FnOnce(Request)) -> LoadState {
        let begins = self.table.state(g) == LoadState::Unloaded;
        let state = self.table.request_hold(g, by);
        if begins && matches!(state, LoadState::Loading { .. }) {
            self.fetch(g, send);
        }
        state
    }

    fn fetch(&mut self, g: GroupId, send: impl FnOnce(Request)) {
        match self.downloads.get(&g.0) {
            // It failed after the game had cancelled the load it was for.
            Some(Download::Pending(slot, _)) if matches!(*slot.borrow(), Some(Err(_))) => {
                self.spoiled.insert(g.0);
            }
            Some(_) => return,
            None => {}
        }
        let slot = Slot::default();
        let abort = Abort::default();
        match self.url(g) {
            Some(url) => send(Request {
                url,
                cache: if self.spoiled.contains(&g.0) {
                    Cache::Skip
                } else if self.seen.contains(&g.0) {
                    Cache::Kept
                } else {
                    Cache::Default
                },
                slot: slot.clone(),
                abort: abort.clone(),
            }),
            _ => *slot.borrow_mut() = Some(Err("no pack URL for its bundle".into())),
        }
        self.downloads.insert(g.0, Download::Pending(slot, abort));
    }

    /// The GPU had no room for `g`'s assets (issue #287): free them and load
    /// it again. The game sees it loading.
    pub fn reload(&mut self, g: GroupId, send: impl FnOnce(Request)) {
        if self.table.request_reload(g) {
            self.fetch(g, send);
        }
    }

    /// The GPU had room for what `g` put up: its bundle is not needed again.
    pub fn confirmed(&mut self, g: GroupId) {
        if !self.keep && self.table.state(g) == LoadState::Ready {
            self.downloads.remove(&g.0);
        }
    }

    /// Keep the bytes of every bundle that arrives, so its group loads again
    /// without a request; `false` lets go of those no load is reading.
    pub fn set_keep(&mut self, keep: bool) {
        self.keep = keep;
        if !keep {
            let table = &self.table;
            self.downloads.retain(|&g, d| {
                matches!(d, Download::Pending(..))
                    || matches!(table.state(GroupId(g)), LoadState::Loading { .. })
            });
        }
    }

    /// The bytes of bundles held now.
    pub fn held_bytes(&self) -> usize {
        self.downloads
            .values()
            .map(|d| match d {
                Download::Ready(b) => b.len(),
                Download::Pending(..) => 0,
            })
            .sum()
    }

    /// `Platform::unload_group`.
    pub fn unload(&mut self, g: GroupId) {
        self.table.request_unload(g);
    }

    /// `Platform::unload_group_for`. What a story lets go of while it is on
    /// its way stops downloading (a skip: the level gets the connection). A
    /// game's or a cell's unload lets it arrive, for a load that comes back.
    pub fn release(&mut self, g: GroupId, by: GroupHolder) {
        self.table.release(g, by);
        if by == GroupHolder::Story
            && !self.keep
            && self.table.state(g) == LoadState::Unloaded
            && let Some(Download::Pending(slot, abort)) = self.downloads.get(&g.0)
            && slot.borrow().is_none()
        {
            if let Some(stop) = abort.borrow_mut().take() {
                stop();
            }
            self.downloads.remove(&g.0);
        }
    }

    /// A group whose memory must be freed now; a load of it in progress
    /// stops.
    pub fn take_free(&mut self) -> Option<GroupId> {
        let g = self.table.take_free()?;
        if self.current.as_ref().is_some_and(|c| c.group == g) {
            self.current = None;
        }
        self.parked.retain(|c| c.group != g);
        // (One asked for again meanwhile starts over from the same bytes.)
        if !self.keep
            && self.table.state(g) == LoadState::Unloaded
            && matches!(self.downloads.get(&g.0), Some(Download::Ready(_)))
        {
            self.downloads.remove(&g.0);
        }
        Some(g)
    }

    /// `g`'s bundle once downloaded (`None`: still on its way). An error is
    /// told once and forgotten.
    fn download(&mut self, g: GroupId) -> Option<Result<Rc<Vec<u8>>, String>> {
        let done = match self.downloads.get(&g.0)? {
            Download::Ready(b) => return Some(Ok(b.clone())),
            Download::Pending(slot, _) => slot.borrow_mut().take()?,
        };
        Some(match done {
            Ok(bytes) => {
                let bytes = Rc::new(bytes);
                self.spoiled.remove(&g.0);
                self.seen.insert(g.0);
                self.downloads.insert(g.0, Download::Ready(bytes.clone()));
                Ok(bytes)
            }
            Err(e) => {
                self.forget(g);
                Err(e)
            }
        })
    }

    /// `g`'s download was no good: its next load asks the server again.
    fn forget(&mut self, g: GroupId) {
        self.downloads.remove(&g.0);
        self.spoiled.insert(g.0);
    }

    /// `g` failed (its caller couldn't upload an asset, say).
    pub fn fail(&mut self, g: GroupId) {
        self.current = None;
        self.table.finish(g, false);
    }

    /// Decode one more asset of the oldest group being loaded; `None` when
    /// there is nothing to do until another frame.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self, tier: HwTier) -> Option<Step> {
        let want = self.table.current_load();
        if let Some(want) = want
            && self.current.as_ref().is_some_and(|c| c.group != want)
        {
            // It goes ahead once its bytes are here; meanwhile this one
            // goes on.
            let here = self.parked.iter().any(|c| c.group == want)
                || match self.download(want) {
                    None => false,
                    Some(Ok(_)) => true,
                    // Told once, so the group fails now: the one being read
                    // keeps its place.
                    Some(Err(e)) => {
                        self.table.finish(want, false);
                        return Some(Step::Failed(want, e));
                    }
                };
            if here && let Some(c) = self.current.take() {
                self.parked.push(c);
            }
        }
        let mut open_next = want;
        if self.current.is_none() {
            let g = want?;
            if let Some(i) = self.parked.iter().position(|c| c.group == g) {
                self.current = Some(self.parked.swap_remove(i));
            } else if matches!(self.downloads.get(&g.0), Some(Download::Pending(s, _)) if s.borrow().is_none())
            {
                // Its bytes are on the way: a load set aside goes on, or
                // one whose bytes are here begins.
                self.current = self.parked.pop();
                if self.current.is_none() {
                    let downloads = &self.downloads;
                    open_next = self
                        .table
                        .current_load_where(|g| match downloads.get(&g.0) {
                            Some(Download::Ready(_)) => true,
                            Some(Download::Pending(s, _)) => s.borrow().is_some(),
                            None => false,
                        });
                }
            }
        }
        if self.current.is_none() {
            let g = open_next?;
            match self.download(g)? {
                Err(e) => {
                    self.fail(g);
                    return Some(Step::Failed(g, e));
                }
                Ok(bytes) => match open(g, bytes, tier) {
                    Ok(c) => self.current = Some(c),
                    Err(e) => return Some(self.damaged(g, e)),
                },
            }
        }
        let cur = self.current.as_mut()?;
        let g = cur.group;
        Some(match step(cur, tier) {
            Ok(Some(asset)) => Step::Asset {
                group: g,
                asset,
                done: cur.done,
                total: cur.total,
            },
            Ok(None) => {
                self.current = None;
                self.table.finish(g, true);
                Step::Ready(g)
            }
            Err(e) => self.damaged(g, e),
        })
    }

    fn damaged(&mut self, g: GroupId, why: String) -> Step {
        self.forget(g);
        self.fail(g);
        Step::Failed(g, why)
    }
}

/// Every asset of `g`'s bundle, decoded in turn.
pub fn assets(
    g: GroupId,
    bytes: Vec<u8>,
    tier: HwTier,
    mut each: impl FnMut(Asset) -> Result<(), String>,
) -> Result<(), String> {
    let mut cur = open(g, Rc::new(bytes), tier)?;
    while let Some(a) = step(&mut cur, tier)? {
        each(a)?;
    }
    Ok(())
}

fn open(g: GroupId, bytes: Rc<Vec<u8>>, tier: HwTier) -> Result<Cursor, String> {
    let b = Bundle::parse(&bytes).map_err(|e| e.label().to_string())?;
    if b.group() != g.0 {
        return Err("the bundle is another group's".into());
    }
    let total = b.read_total(tier);
    Ok(Cursor {
        group: g,
        bytes,
        next: 0,
        done: 0,
        total,
    })
}

/// Decode the cursor's next asset (a sprite with its variant entries);
/// `None` when the bundle is through.
fn step(cur: &mut Cursor, tier: HwTier) -> Result<Option<Asset>, String> {
    let b = Bundle::parse(&cur.bytes).map_err(|e| e.label().to_string())?;
    let decode = |e: &Entry| -> Result<Vec<u8>, String> {
        let stored = b.stored(e).ok_or("an external entry")?;
        let mut raw = vec![0u8; e.raw as usize];
        trino_core::bundle::decode(e, stored, &mut raw)
            .map_err(|err| format!("entry {:08x}: {}", e.id, err.label()))?;
        if trino_core::bundle::hash(&raw) != e.hash {
            return Err(format!("entry {:08x}: hash mismatch", e.id));
        }
        Ok(raw)
    };
    while cur.next < b.len() {
        let first = b.entry(cur.next);
        cur.next += 1;
        if !first.loads_on(tier) {
            continue;
        }
        let (mut kind, mut bytes) = (first.kind, decode(&first)?);
        cur.done += first.read_bytes() as u64;
        let mut ktx2 = None;
        if kind == K::SpriteKtx2 {
            (kind, ktx2) = (K::Sprite, Some(std::mem::take(&mut bytes)));
        }
        while cur.next < b.len() {
            let e = b.entry(cur.next);
            if e.begins_asset(&first) {
                break;
            }
            cur.next += 1;
            if e.id != first.id || !e.loads_on(tier) {
                continue;
            }
            cur.done += e.read_bytes() as u64;
            if e.kind == K::SpriteKtx2 {
                ktx2 = Some(decode(&e)?);
            }
        }
        return Ok(Some(Asset {
            kind,
            id: first.id,
            bytes,
            ktx2,
        }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::bundle::{self, Codec};

    const LEVEL: GroupId = GroupId::from_name("level1");
    const OTHER: GroupId = GroupId::from_name("level2");

    /// A bundle of `group` with two blobs.
    fn bundle_of(group: GroupId) -> Vec<u8> {
        let blobs: [(u32, &[u8]); 2] = [(7, b"seven seven"), (9, b"nine")];
        let mut payload = Vec::new();
        let mut entries = Vec::new();
        for (id, bytes) in blobs {
            entries.push(Entry {
                kind: K::Blob,
                codec: Codec::Stored,
                flags: 0,
                tier: 0,
                id,
                offset: payload.len() as u32,
                stored: bytes.len() as u32,
                raw: bytes.len() as u32,
                hash: bundle::hash(bytes),
            });
            payload.extend_from_slice(bytes);
        }
        let mut file = vec![0; bundle::HEADER_LEN + entries.len() * bundle::ENTRY_LEN];
        bundle::write_table(group.0, &entries, &[], payload.len() as u32, &mut file).unwrap();
        file.extend_from_slice(&payload);
        file
    }

    /// The page: a server answering each request in turn, the loader run to
    /// its end every frame.
    #[derive(Default)]
    struct Page {
        b: Bundles,
        answers: Vec<Result<Vec<u8>, String>>,
        /// Every request sent: its address, and where from.
        sent: Vec<(String, Cache)>,
        /// Answers wait for [`Page::arrive`].
        slow: bool,
        waiting: Vec<(Slot, Result<Vec<u8>, String>)>,
        loaded: Vec<u32>,
        why: Vec<String>,
        /// The addresses of the fetches stopped.
        aborted: Rc<RefCell<Vec<String>>>,
    }

    impl Page {
        fn new(answers: Vec<Result<Vec<u8>, String>>) -> Page {
            let mut p = Page {
                answers,
                ..Page::default()
            };
            p.b.add(LEVEL.0, "level1", Some("assets/g.pak"));
            p.b.add(OTHER.0, "level2", None);
            p
        }

        fn load(&mut self, g: GroupId) -> LoadState {
            self.load_for(g, GroupHolder::Game)
        }

        fn load_for(&mut self, g: GroupId, by: GroupHolder) -> LoadState {
            let (sent, waiting) = (&mut self.sent, &mut self.waiting);
            let (answers, aborted) = (&mut self.answers, &self.aborted);
            self.b.load(g, by, |r| {
                let (url, told) = (r.url.clone(), aborted.clone());
                *r.abort.borrow_mut() = Some(Box::new(move || told.borrow_mut().push(url)));
                sent.push((r.url, r.cache));
                waiting.push((r.slot, answers.remove(0)));
            })
        }

        fn reload(&mut self, g: GroupId) {
            let (sent, waiting) = (&mut self.sent, &mut self.waiting);
            let answers = &mut self.answers;
            self.b.reload(g, |r| {
                sent.push((r.url, r.cache));
                waiting.push((r.slot, answers.remove(0)));
            })
        }

        fn arrive(&mut self) {
            for (slot, answer) in self.waiting.drain(..) {
                *slot.borrow_mut() = Some(answer);
            }
        }

        fn frame(&mut self) {
            if !self.slow {
                self.arrive();
            }
            while self.b.take_free().is_some() {
                self.loaded.clear();
            }
            while let Some(s) = self.b.next(HwTier::Base) {
                match s {
                    Step::Asset { asset, .. } => self.loaded.push(asset.id),
                    Step::Ready(_) => {}
                    Step::Failed(_, why) => self.why.push(why),
                }
            }
        }

        /// Load `g` as a game does: ask every frame until it settles.
        fn settle(&mut self, g: GroupId) -> LoadState {
            for _ in 0..4 {
                self.load(g);
                self.frame();
            }
            self.b.table.state(g)
        }
    }

    fn lost() -> Result<Vec<u8>, String> {
        Err("HTTP 503".into())
    }

    #[test]
    fn a_group_asked_first_goes_ahead_and_the_other_is_taken_up_where_it_was() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)), Ok(bundle_of(OTHER))]);
        p.b.add(OTHER.0, "level2", Some("assets/g.pak"));
        let one = |p: &mut Page| match p.b.next(HwTier::Base) {
            Some(Step::Asset { group, asset, .. }) => (group, asset.id),
            Some(Step::Ready(g)) => (g, 0),
            _ => (GroupId::BOOT, 0),
        };
        p.load(LEVEL);
        p.arrive();
        assert_eq!(one(&mut p), (LEVEL, 7));
        // Asked first, its bytes on the way: the level goes on meanwhile.
        p.load(OTHER);
        p.load_for(OTHER, GroupHolder::Story);
        assert_eq!(one(&mut p), (LEVEL, 9));
        p.arrive();
        assert_eq!(one(&mut p), (OTHER, 7));
        assert_eq!(one(&mut p), (OTHER, 9));
        assert_eq!(one(&mut p), (OTHER, 0));
        // Nothing of the level is decoded twice.
        assert_eq!(one(&mut p), (LEVEL, 0));
    }

    #[test]
    fn a_failed_download_of_a_group_asked_first_fails_it_and_the_other_goes_on() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)), lost()]);
        p.b.add(OTHER.0, "level2", Some("assets/g.pak"));
        p.load(LEVEL);
        p.arrive();
        assert!(matches!(p.b.next(HwTier::Base), Some(Step::Asset { .. })));
        p.load(OTHER);
        p.load_for(OTHER, GroupHolder::Story);
        p.arrive();
        p.frame();
        assert_eq!(p.b.table.state(OTHER), LoadState::Failed);
        assert_eq!(p.why, ["HTTP 503"]);
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!(p.loaded, [9], "nothing of the level is decoded twice");
    }

    #[test]
    fn a_set_aside_group_goes_on_while_the_next_ones_bytes_are_on_the_way() {
        const NEXT: GroupId = GroupId::from_name("level3");
        let answers = [LEVEL, OTHER, NEXT].map(|g| Ok(bundle_of(g)));
        let mut p = Page::new(answers.into());
        p.b.add(OTHER.0, "level2", Some("assets/g.pak"));
        p.b.add(NEXT.0, "level3", None);
        p.load(LEVEL);
        p.arrive();
        assert!(matches!(p.b.next(HwTier::Base), Some(Step::Asset { .. })));
        p.load(OTHER);
        p.load_for(OTHER, GroupHolder::Story);
        p.arrive();
        // The level is set aside for the other, which loads whole.
        for _ in 0..3 {
            assert!(p.b.next(HwTier::Base).is_some());
        }
        assert_eq!(p.b.table.state(OTHER), LoadState::Ready);
        p.load(NEXT);
        p.load_for(NEXT, GroupHolder::Story);
        // The next one has not arrived: the level goes on.
        assert!(matches!(
            p.b.next(HwTier::Base),
            Some(Step::Asset { group: LEVEL, .. })
        ));
    }

    /// A story's first frame asks for the level and its panel at once.
    #[test]
    fn a_level_that_arrived_begins_while_a_panels_bytes_are_on_the_way() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)), Ok(bundle_of(OTHER))]);
        p.b.add(OTHER.0, "level2", Some("assets/g.pak"));
        p.load(LEVEL);
        p.load_for(OTHER, GroupHolder::Story);
        // Only the level's answer comes: the panel's fetch stalls.
        let (slot, answer) = p.waiting.remove(0);
        *slot.borrow_mut() = Some(answer);
        p.slow = true;
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!(p.b.table.state(OTHER), LoadState::Loading { progress: 0 });
        p.arrive();
        p.frame();
        assert_eq!(p.b.table.state(OTHER), LoadState::Ready);
    }

    #[test]
    fn a_skipped_panels_download_is_stopped() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)); 2]);
        p.slow = true;
        p.load_for(LEVEL, GroupHolder::Story);
        p.load(LEVEL);
        p.b.release(LEVEL, GroupHolder::Story);
        p.frame();
        assert!(p.aborted.borrow().is_empty(), "the game still wants it");
        p.b.unload(LEVEL);
        p.load_for(LEVEL, GroupHolder::Story);
        p.b.release(LEVEL, GroupHolder::Story);
        p.frame();
        assert_eq!(*p.aborted.borrow(), ["assets/g.level1.tbnd"]);
        // Its answer, late, is nobody's; the next load asks again.
        p.arrive();
        p.frame();
        assert_eq!(p.b.held_bytes(), 0);
        p.slow = false;
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.sent.len(), 2);
    }

    #[test]
    fn a_group_whose_download_failed_loads_again() {
        let mut p = Page::new(vec![lost(), Ok(bundle_of(LEVEL))]);
        assert_eq!(p.settle(LEVEL), LoadState::Failed);
        assert_eq!(p.sent.len(), 1, "a failed group asks for nothing by itself");
        assert_eq!(p.why, ["HTTP 503"]);
        // Unload and load inside one frame, before the loader runs.
        p.b.unload(LEVEL);
        assert_eq!(p.load(LEVEL), LoadState::Loading { progress: 0 });
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.loaded, [7, 9]);
        let url = "assets/g.level1.tbnd".to_string();
        assert_eq!(p.sent, [(url.clone(), Cache::Default), (url, Cache::Skip)]);
    }

    #[test]
    fn a_damaged_bundle_is_asked_for_again() {
        let good = bundle_of(LEVEL);
        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 1;
        for (bad, why) in [
            (good[..good.len() - 3].to_vec(), ""),
            (good[..10].to_vec(), ""),
            (flipped, "hash mismatch"),
            (bundle_of(OTHER), "another group's"),
        ] {
            let mut p = Page::new(vec![Ok(bad), Ok(good.clone())]);
            assert_eq!(p.settle(LEVEL), LoadState::Failed, "{why}");
            assert!(p.why.len() == 1 && p.why[0].contains(why), "{:?}", p.why);
            p.b.unload(LEVEL);
            p.frame();
            assert!(p.loaded.is_empty(), "nothing of it stays");
            assert_eq!(p.settle(LEVEL), LoadState::Ready, "{why}");
            assert_eq!(p.loaded, [7, 9]);
            let from: Vec<Cache> = p.sent.iter().map(|s| s.1).collect();
            assert_eq!(from, [Cache::Default, Cache::Skip]);
        }
    }

    #[test]
    fn a_group_that_loaded_comes_back_from_the_browsers_cache() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)); 3]);
        for _ in 0..3 {
            assert_eq!(p.settle(LEVEL), LoadState::Ready);
            assert_eq!(p.loaded, [7, 9]);
            p.b.unload(LEVEL);
            p.frame();
            assert!(p.loaded.is_empty());
            assert_eq!(p.b.held_bytes(), 0, "a level left behind holds nothing");
        }
        let from: Vec<Cache> = p.sent.iter().map(|s| s.1).collect();
        assert_eq!(from, [Cache::Default, Cache::Kept, Cache::Kept]);
    }

    /// The whole bundle stays only as long as the GPU may still refuse it.
    #[test]
    fn a_ready_groups_bundle_goes_once_the_gpu_had_room() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)); 2]);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.b.held_bytes(), bundle_of(LEVEL).len());
        p.b.confirmed(LEVEL);
        assert_eq!(p.b.held_bytes(), 0);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.sent.len(), 1, "a ready group asks for nothing");
        // Refused after all, with something else: it is fetched again.
        p.reload(LEVEL);
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!((p.sent.len(), p.sent[1].1), (2, Cache::Kept));
        // Not one that is still decoding.
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        p.load(LEVEL);
        p.arrive();
        assert!(matches!(p.b.next(HwTier::Base), Some(Step::Asset { .. })));
        p.b.confirmed(LEVEL);
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
    }

    /// `WebConfig::keep_bundles`: one request, however often a level loads.
    #[test]
    fn a_page_that_keeps_its_bundles_asks_once() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL)); 2]);
        p.b.set_keep(true);
        for _ in 0..3 {
            assert_eq!(p.settle(LEVEL), LoadState::Ready);
            p.b.confirmed(LEVEL);
            p.b.unload(LEVEL);
            while p.b.take_free().is_some() {}
        }
        assert_eq!(
            (p.sent.len(), p.b.held_bytes()),
            (1, bundle_of(LEVEL).len())
        );
        p.b.set_keep(false);
        assert_eq!(p.b.held_bytes(), 0);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.sent.len(), 2);
    }

    /// Bytes that arrived whole are kept although the page couldn't upload
    /// an asset of them.
    #[test]
    fn a_failed_upload_keeps_the_bytes() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        p.load(LEVEL);
        p.arrive();
        assert!(matches!(p.b.next(HwTier::Base), Some(Step::Asset { .. })));
        p.b.fail(LEVEL);
        assert_eq!(p.b.table.state(LEVEL), LoadState::Failed);
        p.b.unload(LEVEL);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.sent.len(), 1);
    }

    /// The GPU refused what a group uploaded: it goes up again, whole, and
    /// the game never sees it ready in between.
    #[test]
    fn a_refused_group_loads_again_from_its_bytes() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        p.reload(LEVEL);
        assert!(matches!(p.b.table.state(LEVEL), LoadState::Loading { .. }));
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!(p.loaded, [7, 9]);
        assert_eq!(p.sent.len(), 1);
        // One the game let go of stays gone.
        p.b.unload(LEVEL);
        p.frame();
        p.reload(LEVEL);
        assert_eq!(p.b.table.state(LEVEL), LoadState::Unloaded);
    }

    #[test]
    fn a_download_on_its_way_is_not_started_twice() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        p.slow = true;
        for _ in 0..3 {
            assert!(matches!(p.settle(LEVEL), LoadState::Loading { .. }));
            p.b.unload(LEVEL);
            p.frame();
        }
        p.load(LEVEL);
        p.arrive();
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!(p.sent.len(), 1);
    }

    /// Cancelled with some of its assets decoded: those are freed, so the
    /// next load starts over.
    #[test]
    fn a_group_cancelled_while_it_decodes_loads_whole() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        p.load(LEVEL);
        p.arrive();
        let first = p.b.next(HwTier::Base);
        assert!(matches!(first, Some(Step::Asset { asset, .. }) if asset.id == 7));
        p.b.unload(LEVEL);
        p.load(LEVEL);
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!(p.loaded, [7, 9]);
        assert_eq!(p.sent.len(), 1, "the bytes were here");
    }

    /// Cancelled, then its download fails with nobody waiting for it.
    #[test]
    fn a_failure_nobody_saw_does_not_fail_the_next_load() {
        let mut p = Page::new(vec![lost(), Ok(bundle_of(LEVEL))]);
        p.slow = true;
        p.load(LEVEL);
        p.b.unload(LEVEL);
        p.frame();
        p.arrive();
        p.slow = false;
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
        assert_eq!((p.sent.len(), p.why.len()), (2, 0));
        assert_eq!(p.sent[1].1, Cache::Skip);
    }

    #[test]
    fn a_group_asked_for_before_the_pack_loads_after_it() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        p.b.pack_url = None;
        assert_eq!(p.settle(LEVEL), LoadState::Failed);
        assert!(p.sent.is_empty() && p.why[0].contains("no pack URL"));
        p.b.set_pack_url("assets/g.pak");
        p.b.unload(LEVEL);
        assert_eq!(p.settle(LEVEL), LoadState::Ready);
    }

    /// One group's failure leaves the one behind it in the queue alone.
    #[test]
    fn the_next_group_loads_past_a_failed_one() {
        let mut p = Page::new(vec![lost(), Ok(bundle_of(OTHER))]);
        p.load(LEVEL);
        p.load(OTHER);
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Failed);
        assert_eq!(p.b.table.state(OTHER), LoadState::Ready);
    }

    /// A bundle of `entries`, stored as they are.
    fn bundle_with(assets: &[(K, u32, &[u8])]) -> Rc<Vec<u8>> {
        let mut payload = Vec::new();
        let mut entries = Vec::new();
        for &(kind, id, bytes) in assets {
            entries.push(Entry {
                kind,
                codec: Codec::Stored,
                flags: 0,
                tier: 0,
                id,
                offset: payload.len() as u32,
                stored: bytes.len() as u32,
                raw: bytes.len() as u32,
                hash: bundle::hash(bytes),
            });
            payload.extend_from_slice(bytes);
        }
        let mut file = vec![0; bundle::HEADER_LEN + entries.len() * bundle::ENTRY_LEN];
        bundle::write_table(LEVEL.0, &entries, &[], payload.len() as u32, &mut file).unwrap();
        file.extend_from_slice(&payload);
        Rc::new(file)
    }

    /// Issue #309: a bundle has a texture's KTX2 file and no master. Several
    /// in a row are several textures.
    #[test]
    fn a_ktx2_file_alone_is_a_sprite() {
        let assets: [(K, u32, &[u8]); 7] = [
            (K::SpriteKtx2, 1, b"one"),
            (K::SpriteKtx2, 2, b"two"),
            (K::Sprite, 3, b"pixels"),
            (K::SpriteKtx2, 4, b"four"),
            // A bundle baked before: both of them, one texture.
            (K::Sprite, 5, b"master"),
            (K::SpriteKtx2, 5, b"five"),
            (K::Blob, 6, b"blob"),
        ];
        let mut cur = open(LEVEL, bundle_with(&assets), HwTier::Base).unwrap();
        let mut got = Vec::new();
        while let Some(a) = step(&mut cur, HwTier::Base).unwrap() {
            got.push((a.kind, a.id, a.bytes, a.ktx2));
        }
        let ktx2 = |id: u32, master: &[u8], file: &[u8]| {
            (K::Sprite, id, master.to_vec(), Some(file.to_vec()))
        };
        assert_eq!(
            got,
            [
                ktx2(1, b"", b"one"),
                ktx2(2, b"", b"two"),
                (K::Sprite, 3, b"pixels".to_vec(), None),
                ktx2(4, b"", b"four"),
                ktx2(5, b"master", b"five"),
                (K::Blob, 6, b"blob".to_vec(), None),
            ]
        );
        assert_eq!(cur.done, cur.total, "the loading bar gets to its end");
    }
}
