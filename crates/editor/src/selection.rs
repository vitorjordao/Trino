//! Which entities are selected (issue #330).
//!
//! An edit in the Inspector is an edit of all of them, so one left in the
//! list by mistake would be edited too. Nothing sets a part of the selection:
//! every way of selecting ends in [`Selection::set`], which says all of it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where an entity is in the tree.
type Path = Vec<usize>;

/// The entities selected, by their paths.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    active: Option<Path>,
    others: Vec<Path>,
    rev: u64,
}

impl Selection {
    /// Select these and nothing else. With none active the first of the
    /// others is, and each is selected once.
    pub fn set(&mut self, active: Option<Path>, others: Vec<Path>) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let mut others = others;
        let active = match active {
            None if !others.is_empty() => Some(others.remove(0)),
            active => active,
        };
        let mut seen: HashSet<&Path> = active.iter().collect();
        let keep: Vec<bool> = others.iter().map(|p| seen.insert(p)).collect();
        let mut keep = keep.into_iter();
        others.retain(|_| keep.next().unwrap_or(true));
        if (&active, &others) == (&self.active, &self.others) {
            return;
        }
        (self.active, self.others) = (active, others);
        self.rev = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    }

    /// The active one: the Inspector and the gizmo follow it.
    pub fn active(&self) -> Option<&Path> {
        self.active.as_ref()
    }

    /// The ones selected with it. What is done to a selection (delete, align,
    /// move, an edit in the Inspector) is done to them too.
    pub fn others(&self) -> &[Path] {
        &self.others
    }

    /// All of them, the active one first.
    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.active.iter().chain(&self.others)
    }

    /// Another number when another selection, of any document: what is worked
    /// out of thousands is kept by it.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Ctrl/Shift+click: one more, which is the active one then, or one less.
    pub fn toggle(&mut self, path: Path) {
        let mut others = self.others.clone();
        if self.active.as_ref() == Some(&path) {
            return self.set(None, others);
        }
        match others.iter().position(|p| *p == path) {
            Some(i) => {
                others.remove(i);
                self.set(self.active.clone(), others);
            }
            None => {
                others.extend(self.active.clone());
                self.set(Some(path), others);
            }
        }
    }

    /// Only the ones `there` says are still there.
    pub fn retain(&mut self, there: impl Fn(&[usize]) -> bool) {
        let keep = |p: &&Path| there(p);
        let active = self.active.iter().find(keep).cloned();
        let others = self.others.iter().filter(keep).cloned().collect();
        self.set(active, others);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &Selection) -> Vec<usize> {
        s.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn a_selection_is_set_whole_and_has_each_once() {
        let mut s = Selection::default();
        let p = |i: usize| vec![i];
        s.set(Some(p(1)), vec![p(2), p(1), p(3), p(2)]);
        assert_eq!(all(&s), [1, 2, 3]);
        let rev = s.rev();
        s.set(Some(p(1)), vec![p(2), p(3)]);
        assert_eq!(s.rev(), rev, "the same one");
        s.toggle(p(4));
        assert_eq!(all(&s), [4, 2, 3, 1], "the last clicked is active");
        assert_ne!(s.rev(), rev);
        s.toggle(p(2));
        assert_eq!(all(&s), [4, 3, 1]);
        s.toggle(p(4));
        assert_eq!(all(&s), [3, 1], "another takes the place of the active");
        s.retain(|p| p[0] != 3);
        assert_eq!(all(&s), [1], "and of one that is gone");
        s.set(None, Vec::new());
        assert_eq!((s.active(), s.others().len()), (None, 0));
        // Two selections never have the same number.
        let mut t = Selection::default();
        t.set(Some(p(1)), Vec::new());
        assert_ne!(t.rev(), s.rev());
    }
}
