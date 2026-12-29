//! The resolved scene, kept from frame to frame (issue #329): it is resolved
//! again when its content changes, only the entities that did where that is
//! enough, and between changes only the clips' clock moves.

use std::ops::Range;

use trino_core::AnimRef;
use trino_scene::{
    DrawItem, Library, Resolved, Target, resolve_environment, resolve_part, resolve_without_into,
};

use crate::doc::Doc;

/// What a resolved scene depends on: the document's content, the library's,
/// the baked assets' generation.
pub type Content = (u64, u64, u64);

/// The tests of a scene up to this many entities compare what is kept with
/// what is made anew, on every frame of every one of them.
#[cfg(test)]
pub const CHECKED: usize = 1_000;

/// What [`Kept::refresh`] did.
#[derive(Debug, PartialEq)]
pub enum Work {
    /// Nothing but the clocks: the content is the same.
    Clocks,
    /// These items were resolved again, and the scene's settings.
    Parts(Vec<Range<usize>>),
    All,
}

#[cfg(test)]
impl Work {
    /// How many items it made, `out` being all of them.
    pub fn items(&self, out: &Resolved) -> usize {
        match self {
            Work::Clocks => 0,
            Work::Parts(parts) => parts.iter().map(|p| p.len()).sum(),
            Work::All => out.items.len(),
        }
    }
}

#[derive(Default)]
pub struct Kept {
    of: Option<(Content, Target)>,
    /// The items that play something, in order, and their clip at a clock of
    /// one second: its time is the clip's speed.
    playing: Vec<(usize, Option<AnimRef>)>,
}

/// The items of `range` that play something.
fn plays(out: &Resolved, range: Range<usize>) -> Vec<(usize, Option<AnimRef>)> {
    let plays = |i: &DrawItem| i.params.anim.is_some() || i.anim_graph.is_some();
    let items = range.map(|n| (n, &out.items[n]));
    let items = items.filter(|(_, i)| plays(i));
    items.map(|(n, i)| (n, i.params.anim)).collect()
}

impl Kept {
    /// `out` is changed by hand: resolve it again next time.
    pub fn forget(&mut self) {
        self.of = None;
    }

    /// The content `out` was last made from. (What is shown is of this one: an
    /// edit made while the frame is drawn has another, and is not in it yet.)
    pub fn content(&self) -> Content {
        self.of.map_or((0, 0, 0), |of| of.0)
    }

    /// Make `out` what `resolve_for(doc.scene, lib, time, target)` gives, less
    /// the parts put away, resolving what changed since the last time.
    pub fn refresh(
        &mut self,
        out: &mut Resolved,
        content: Content,
        (doc, lib): (&Doc, &Library),
        time: f32,
        target: Target,
    ) -> Work {
        let work = self.update(out, content, (doc, lib), target);
        self.of = Some((content, target));
        for (n, clip) in &self.playing {
            // (A graph poses its item anew after this.)
            out.items[*n].params.anim = clip.map(|c| AnimRef::new(c.clip, time * c.time));
        }
        #[cfg(test)]
        if doc.entities() <= CHECKED {
            let mut all = Resolved::default();
            resolve_without_into(&mut all, &doc.scene, lib, time, target, &doc.away());
            assert!(*out == all, "stale after {work:?}: {out:#?}, not {all:#?}");
        }
        work
    }

    /// Does a clip play in `out`, what this keeps?
    pub fn plays(&self, out: &Resolved) -> bool {
        let mut items = self.playing.iter().map(|(n, _)| &out.items[*n]);
        items.any(|i| i.params.anim.is_some())
    }

    fn update(
        &mut self,
        out: &mut Resolved,
        content: Content,
        (doc, lib): (&Doc, &Library),
        target: Target,
    ) -> Work {
        if self.of == Some((content, target)) {
            return Work::Clocks;
        }
        if let Some(((rev, lib_rev, generation), t)) = self.of
            && (lib_rev, generation, t) == (content.1, content.2, target)
            && let Some(places) = doc.since(rev)
            && let Some(paths) = places.entities()
            // (Many at once, each on its own, take longer than all together.)
            && paths.len() <= doc.entities() / 4
            // (One that went to a part put away is not to be drawn.)
            && !paths.iter().any(|p| doc.is_away(p))
            && (!places.head() || resolve_environment(out, &doc.scene))
            && let Some(parts) = self.parts(out, &paths, (doc, lib), target)
        {
            return Work::Parts(parts);
        }
        resolve_without_into(out, &doc.scene, lib, 1.0, target, &doc.away());
        self.playing = plays(out, 0..out.items.len());
        Work::All
    }

    fn parts(
        &mut self,
        out: &mut Resolved,
        paths: &[&[usize]],
        (doc, lib): (&Doc, &Library),
        target: Target,
    ) -> Option<Vec<Range<usize>>> {
        let mut parts = Vec::with_capacity(paths.len());
        for path in paths {
            let part = resolve_part(out, &doc.scene, lib, 1.0, target, path)?;
            let at = |n: usize| self.playing.partition_point(|(i, _)| *i < n);
            let (from, to) = (at(part.start), at(part.end));
            self.playing.splice(from..to, plays(out, part.clone()));
            parts.push(part);
        }
        Some(parts)
    }

    /// `to` becomes a copy of `from`, which this keeps: it was one before
    /// `work`.
    pub fn copy(&self, from: &Resolved, to: &mut Resolved, work: &Work) {
        match work {
            Work::All => {
                // (Its room is used again.)
                let mut items = std::mem::take(&mut to.items);
                items.clone_from(&from.items);
                *to = from.but_items();
                to.items = items;
            }
            Work::Parts(parts) => {
                to.take_settings(from);
                for part in parts {
                    to.items[part.clone()].clone_from_slice(&from.items[part.clone()]);
                }
            }
            Work::Clocks => {}
        }
        for (n, _) in &self.playing {
            to.items[*n].params.anim = from.items[*n].params.anim;
        }
    }
}

/// What is wrong with the parts put away, which the views' [`Resolved`] does
/// not have: their problems are not gone.
#[derive(Default)]
pub struct Away {
    of: Option<(Content, Vec<u16>, bool)>,
    /// Whose each is, and what.
    pub said: Vec<(Option<Vec<usize>>, String)>,
}

impl Away {
    /// Resolve those parts alone, when something of them may have changed. (An
    /// edit of the ones in sight changes nothing of theirs.)
    pub fn refresh(&mut self, content: Content, (doc, lib): (&Doc, &Library)) {
        let away = doc.away();
        if away.is_empty() {
            *self = Away::default();
            return;
        }
        let linear = doc.scene.environment.linear_light.is_some();
        let theirs = |p: &[usize]| doc.is_away(p) || self.whose().any(|w| w.starts_with(p));
        if let Some(((rev, lib_rev, generation), was, light)) = &self.of
            && (*lib_rev, *generation, *light) == (content.1, content.2, linear)
            && *was == away
            && let Some(places) = doc.since(*rev)
            && let Some(paths) = places.entities()
            && !paths.into_iter().any(theirs)
        {
            self.of = Some((content, away, linear));
            return;
        }
        let files = 0..=doc.scene.parts.len() as u16;
        let others: Vec<u16> = files.filter(|f| !away.contains(f)).collect();
        let mut out = Resolved::default();
        resolve_without_into(&mut out, &doc.scene, lib, 1.0, Target::Pc, &others);
        let whose = |i| out.warned(i).map(<[usize]>::to_vec);
        let said = out.warnings.iter().enumerate();
        self.said = said.map(|(i, m)| (whose(i), m.clone())).collect();
        self.of = Some((content, away, linear));
    }

    fn whose(&self) -> impl Iterator<Item = &Vec<usize>> {
        self.said.iter().filter_map(|(whose, _)| whose.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::new_rev;
    use crate::edits::{Dice, TARGETS, world};
    use trino_scene::{Scene, resolve_for};

    /// The document as it was before issue #329, a whole copy per step: what
    /// the one that holds differences is compared with.
    struct Copies {
        scene: Scene,
        committed: Scene,
        saved: Scene,
        undo: Vec<Scene>,
        redo: Vec<Scene>,
    }

    impl Copies {
        fn push_undo(&mut self) {
            self.undo.push(self.committed.clone());
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }

        fn commit(&mut self, settled: bool) -> bool {
            if !settled || self.scene == self.committed {
                return false;
            }
            self.push_undo();
            self.committed = self.scene.clone();
            true
        }

        fn undo(&mut self) -> bool {
            self.commit(true);
            let Some(scene) = self.undo.pop() else {
                return false;
            };
            self.redo.push(self.scene.clone());
            (self.scene, self.committed) = (scene.clone(), scene);
            true
        }

        fn redo(&mut self) -> bool {
            let Some(scene) = self.redo.pop() else {
                return false;
            };
            self.undo.push(self.scene.clone());
            (self.scene, self.committed) = (scene.clone(), scene);
            true
        }

        fn reload(&mut self, scene: Scene) {
            self.push_undo();
            self.scene = scene.clone();
            (self.committed, self.saved) = (scene.clone(), scene);
        }
    }

    /// A few thousand edits, undone, redone, saved and reloaded in any order,
    /// with the library changing under them: the document is what whole
    /// copies make of it, and what is kept is what resolving anew gives.
    #[test]
    fn whatever_is_edited_what_is_kept_follows() {
        let dir = tempfile::tempdir().unwrap();
        let (mut clocks, mut parts, mut all) = (0, 0, 0);
        for seed in 1..=8 {
            let mut dice = Dice::new(seed);
            let mut w = world();
            let mut lib_rev = new_rev();
            let first = w.scene.clone();
            let file = dir.path().join(format!("{seed}.scene.ron"));
            let mut doc = Doc::scene(file, first.clone(), String::new());
            let mut old = Copies {
                scene: first.clone(),
                committed: first.clone(),
                saved: first,
                undo: Vec::new(),
                redo: Vec::new(),
            };
            let (mut kept, mut out) = (Kept::default(), Resolved::default());
            let (mut kept_game, mut game) = (Kept::default(), Resolved::default());
            let mut copy = Resolved::default();
            for step in 0..150 {
                let at = format!("seed {seed}, step {step}");
                // Up to three things in a frame.
                for _ in 0..dice.roll(4) {
                    let path = dice.path(&doc.scene);
                    match dice.roll(24) {
                        0..=11 => {
                            w.change(old.scene.get_mut(&path).unwrap(), &mut dice);
                            let mut new = old.scene.get(&path).unwrap().clone();
                            let under = &doc.scene.get(&path).unwrap().children;
                            if *under == new.children && dice.roll(2) == 0 {
                                new.children.clear();
                                *doc.scene.own(&path).unwrap() = new;
                            } else {
                                *doc.scene.get_mut(&path).unwrap() = new;
                            }
                        }
                        12..=13 => {
                            // Handed out, and nothing done with it.
                            doc.scene.environment_mut();
                            doc.scene.requires_mut();
                            let _ = doc.scene.get_mut(&path);
                            let _: &mut Scene = &mut doc.scene;
                        }
                        14..=15 => {
                            w.arrange(&mut old.scene, &mut dice);
                            *doc.scene = old.scene.clone();
                        }
                        16 => {
                            w.set(&mut old.scene, &mut dice);
                            *doc.scene.environment_mut() = old.scene.environment.clone();
                        }
                        17..=19 => assert_eq!(doc.undo(), old.undo(), "{at}"),
                        20 => assert_eq!(doc.redo(), old.redo(), "{at}"),
                        21 => {
                            doc.save(crate::doc::Saving::Asked).unwrap();
                            old.saved = old.scene.clone();
                        }
                        22 => {
                            let mut disk = old.saved.clone();
                            w.arrange(&mut disk, &mut dice);
                            std::fs::write(&doc.path, disk.to_ron()).unwrap();
                            doc.reload_from(disk.clone(), disk.to_ron());
                            old.reload(disk);
                        }
                        _ => {
                            w.change_library(&mut dice);
                            lib_rev = new_rev();
                        }
                    }
                    assert!(doc.scene == old.scene, "{at}");
                    assert_eq!(doc.dirty(), old.scene != old.saved, "{at}");
                    let undoes = !old.undo.is_empty() || old.scene != old.committed;
                    let redoes = !old.redo.is_empty();
                    assert_eq!((doc.can_undo(), doc.can_redo()), (undoes, redoes), "{at}");
                }
                // The frame.
                doc.sync();
                let content = (doc.rev(), lib_rev, 0);
                let time = step as f32 * 0.125;
                let from = (&doc, &w.lib);
                let work = kept.refresh(&mut out, content, from, time, TARGETS[0]);
                // (Another platform's view, changed now and then.)
                let target = TARGETS[1 + step / 40 % 2];
                kept_game.refresh(&mut game, content, from, time, target);
                assert!(
                    out == resolve_for(&doc.scene, &w.lib, time, TARGETS[0]),
                    "{at}"
                );
                assert!(
                    game == resolve_for(&doc.scene, &w.lib, time, target),
                    "{at}"
                );
                kept.copy(&out, &mut copy, &work);
                assert!(copy == out, "{at}: the copy");
                match work {
                    Work::Clocks => clocks += 1,
                    Work::Parts(_) => parts += 1,
                    Work::All => all += 1,
                }
                let settled = dice.roll(3) > 0;
                assert_eq!(doc.commit(settled), old.commit(settled), "{at}");
            }
            // And all the way back.
            while old.undo() {
                assert!(doc.undo());
                assert!(doc.scene == old.scene, "seed {seed}");
            }
            assert!(!doc.undo());
        }
        let ways = (clocks, parts, all);
        assert!(clocks > 150 && parts > 150 && all > 150, "{ways:?}");
    }
}
