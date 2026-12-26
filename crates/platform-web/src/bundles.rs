//! The browser-free half of the Web's asset groups (issue #56): which
//! group is where, its bundle's download, and the bundle's entries decoded
//! one at a time. The page's half (`groups`) sends the requests and uploads
//! what comes out; the host tests send them to a server of their own.
//!
//! The page keeps the bytes of a bundle that arrived, so a level loaded
//! again needs no network. What it does not keep is a failure (issue #236):
//! a request that failed, or a bundle that arrived damaged, is forgotten,
//! and the group's next load (after `unload_group`, as
//! [`trino_core::GroupTable`] says) sends a new request that skips the
//! browser's cache.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use trino_core::bundle::{Bundle, Entry, EntryKind as K};
use trino_core::{GroupId, GroupTable, HwTier, LoadState};

/// A download in flight: its bytes (or error) once the browser has them.
pub type Slot = Rc<RefCell<Option<Result<Vec<u8>, String>>>>;

/// A bundle to fetch into `slot`.
pub struct Request {
    pub url: String,
    /// The last answer was no good: don't take one the browser kept.
    pub fresh: bool,
    pub slot: Slot,
}

enum Download {
    Pending(Slot),
    Ready(Rc<[u8]>),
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
    current: Option<Cursor>,
}

/// A group being decoded: its bundle and the next entry.
struct Cursor {
    group: GroupId,
    bytes: Rc<[u8]>,
    next: usize,
    done: u64,
    total: u64,
}

/// One decoded asset, a sprite with its KTX2 file when the bake made one.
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

    /// `Platform::load_group`: a load that begins fetches the bundle with
    /// `send`, unless the page has it or it is on its way.
    pub fn load(&mut self, g: GroupId, send: impl FnOnce(Request)) -> LoadState {
        let begins = self.table.state(g) == LoadState::Unloaded;
        let state = self.table.request_load(g);
        if !begins || !matches!(state, LoadState::Loading { .. }) {
            return state;
        }
        match self.downloads.get(&g.0) {
            // It failed after the game had cancelled the load it was for.
            Some(Download::Pending(slot)) if matches!(*slot.borrow(), Some(Err(_))) => {
                self.spoiled.insert(g.0);
            }
            Some(_) => return state,
            None => {}
        }
        let slot = Slot::default();
        match self.url(g) {
            Some(url) => send(Request {
                url,
                fresh: self.spoiled.contains(&g.0),
                slot: slot.clone(),
            }),
            _ => *slot.borrow_mut() = Some(Err("no pack URL for its bundle".into())),
        }
        self.downloads.insert(g.0, Download::Pending(slot));
        state
    }

    /// The GPU had no room for `g`'s assets (issue #287): free them and load
    /// it again, from the same bytes. The game sees it loading.
    pub fn reload(&mut self, g: GroupId) {
        if matches!(
            self.table.state(g),
            LoadState::Ready | LoadState::Loading { .. }
        ) {
            self.table.request_unload(g);
            self.table.request_load(g);
        }
    }

    /// `Platform::unload_group`.
    pub fn unload(&mut self, g: GroupId) {
        self.table.request_unload(g);
    }

    /// A group whose memory must be freed now; a load of it in progress
    /// stops.
    pub fn take_free(&mut self) -> Option<GroupId> {
        let g = self.table.take_free()?;
        if self.current.as_ref().is_some_and(|c| c.group == g) {
            self.current = None;
        }
        Some(g)
    }

    /// `g`'s bundle once downloaded (`None`: still on its way). An error is
    /// told once and forgotten.
    fn download(&mut self, g: GroupId) -> Option<Result<Rc<[u8]>, String>> {
        let done = match self.downloads.get(&g.0)? {
            Download::Ready(b) => return Some(Ok(b.clone())),
            Download::Pending(slot) => slot.borrow_mut().take()?,
        };
        Some(match done {
            Ok(bytes) => {
                let bytes: Rc<[u8]> = bytes.into();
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
        if self.current.is_none() {
            let g = self.table.current_load()?;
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
    let mut cur = open(g, bytes.into(), tier)?;
    while let Some(a) = step(&mut cur, tier)? {
        each(a)?;
    }
    Ok(())
}

fn open(g: GroupId, bytes: Rc<[u8]>, tier: HwTier) -> Result<Cursor, String> {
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
        let bytes = decode(&first)?;
        cur.done += first.read_bytes() as u64;
        let mut ktx2 = None;
        while cur.next < b.len() {
            let e = b.entry(cur.next);
            if !matches!(
                e.kind,
                K::SpritePreview3ds | K::SpriteBc | K::SpriteKtx2 | K::ModelGraded
            ) {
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
            kind: first.kind,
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
        /// Every request sent: its address, and whether it skips the cache.
        sent: Vec<(String, bool)>,
        /// Answers wait for [`Page::arrive`].
        slow: bool,
        waiting: Vec<(Slot, Result<Vec<u8>, String>)>,
        loaded: Vec<u32>,
        why: Vec<String>,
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
            let (sent, waiting) = (&mut self.sent, &mut self.waiting);
            let answers = &mut self.answers;
            self.b.load(g, |r| {
                sent.push((r.url, r.fresh));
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
        assert_eq!(p.sent, [(url.clone(), false), (url, true)]);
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
            let fresh: Vec<bool> = p.sent.iter().map(|s| s.1).collect();
            assert_eq!(fresh, [false, true], "past the browser's cache");
        }
    }

    #[test]
    fn a_group_that_loaded_needs_no_network_again() {
        let mut p = Page::new(vec![Ok(bundle_of(LEVEL))]);
        for _ in 0..3 {
            assert_eq!(p.settle(LEVEL), LoadState::Ready);
            assert_eq!(p.loaded, [7, 9]);
            p.b.unload(LEVEL);
            p.frame();
            assert!(p.loaded.is_empty());
        }
        assert_eq!(p.sent.len(), 1);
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
        p.b.reload(LEVEL);
        assert!(matches!(p.b.table.state(LEVEL), LoadState::Loading { .. }));
        p.frame();
        assert_eq!(p.b.table.state(LEVEL), LoadState::Ready);
        assert_eq!(p.loaded, [7, 9]);
        assert_eq!(p.sent.len(), 1);
        // One the game let go of stays gone.
        p.b.unload(LEVEL);
        p.frame();
        p.b.reload(LEVEL);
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
        assert!(p.sent[1].1, "past the browser's cache");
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
}
