//! How many entities the walks over whole scenes went through, and how many
//! were compared with another, for tests that bound the work of an editor's
//! frame (issue #329). Counted per thread, with debug assertions on; elsewhere
//! it costs nothing and both are zero. What loops over
//! [`Scene::entities`](crate::Scene::entities) by itself is counted only when
//! it says so with [`visit`].

#[cfg(debug_assertions)]
thread_local! {
    static VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One more entity gone through.
#[inline]
pub fn visit() {
    #[cfg(debug_assertions)]
    VISITED.set(VISITED.get() + 1);
}

/// Entities gone through on this thread since it began.
pub fn visited() -> usize {
    #[cfg(debug_assertions)]
    return VISITED.get();
    #[cfg(not(debug_assertions))]
    0
}

/// Two transforms are being compared. (An entity's `==` is derived, so that no
/// field is ever left out of it; this one of its fields says so.)
#[inline]
pub(crate) fn compare() {
    #[cfg(debug_assertions)]
    COMPARED.set(COMPARED.get() + 1);
}

/// Entities of one name compared on this thread since it began, and transforms
/// by themselves.
pub fn compared() -> usize {
    #[cfg(debug_assertions)]
    return COMPARED.get();
    #[cfg(not(debug_assertions))]
    0
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use crate::{Entity, Scene};

    /// Three entities with two each.
    fn nine() -> Scene {
        let mut s = Scene::new("s");
        for i in 0..3 {
            let mut e = Entity::new(format!("e{i}"));
            e.children = vec![Entity::new("a"), Entity::new("b")];
            s.entities.push(e);
        }
        s
    }

    #[test]
    fn a_comparison_of_two_scenes_counts_their_entities() {
        let (a, mut b) = (nine(), nine());
        let from = super::compared();
        assert!(a == b);
        assert_eq!(super::compared() - from, 9);
        // (Up to the first difference.)
        b.entities[1].children[0].transform.pos[0] = 1.0;
        assert!(a != b);
        assert_eq!(super::compared() - from, 9 + 5);
    }

    #[test]
    fn every_walk_over_a_scene_counts_its_entities() {
        let s = nine();
        let of = |f: &dyn Fn()| {
            let from = super::visited();
            f();
            super::visited() - from
        };
        assert_eq!(of(&|| s.walk(|_, _| ())), 9);
        assert_eq!(of(&|| drop(s.unique_name("x"))), 9);
        assert_eq!(of(&|| drop(s.asset_refs())), 9);
        assert_eq!(of(&|| drop(s.cell_groups())), 9);
        assert_eq!(of(&|| assert!(s.get(&[1, 1]).is_some())), 0);
    }
}
