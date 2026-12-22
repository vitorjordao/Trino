//! The audit: an import is checked, not trusted.
//!
//! The written scene is resolved by the engine's own code (`resolve`, with
//! the prefabs the importer wrote) and every entity's world position is
//! compared with the one the export recorded for the Unity object. The
//! limit is 1 mm, the same on every scene, and the failure names the entity.
//!
//! The rotation of an entity is not the exact one: the engine's `sin` and
//! `cos` are a polynomial (up to 1e-3 off), so a part 20 m from a turned
//! parent can be 2 cm from where Unity has it. That is what this finds; the
//! importer then moves the local position of a plain entity, or unpacks a
//! prefab instance, until the audit passes.

use std::collections::HashMap;

use trino_scene::{Entity, Library, Scene, resolve};

use super::convert::AuditItem;
use super::math::{self, Mat};

/// The most an entity may be from Unity's position.
pub const LIMIT_MM: f64 = 1.0;

#[derive(Debug, Default)]
pub struct AuditResult {
    pub checked: usize,
    pub worst_mm: f64,
    pub worst_at: String,
    /// Items (by index) over the limit, with their error in mm.
    pub failures: Vec<(usize, f64)>,
    /// Items the resolved scene has no entity for.
    pub missing: Vec<usize>,
    /// The largest difference of a rotation matrix element.
    pub worst_basis: f64,
}

/// Every entity of `scene` and the prefabs shown, so `resolve` returns an item
/// for each (a hidden object still has a place to compare).
fn all_visible(e: &mut Entity) {
    e.visible = true;
    if let Some(p) = e.prefab.as_mut() {
        for o in &mut p.overrides {
            o.visible = None;
        }
    }
    for c in &mut e.children {
        all_visible(c);
    }
}

/// Moves one entity (by name path) `mm` along X: a planted error to see the
/// audit catch it.
pub fn plant(scene: &mut Scene, path: &str, mm: f64) -> bool {
    let mut wrapper = Entity::new("");
    wrapper.children = std::mem::take(&mut scene.entities);
    let found = match trino_scene::prefab::find_by_name_path(&mut wrapper, path) {
        Some(e) => {
            e.transform.pos[0] += (mm / 1000.0) as f32;
            true
        }
        None => false,
    };
    scene.entities = wrapper.children;
    found
}

/// Resolves `scene` and compares it with `items`.
pub fn audit(scene: &Scene, lib: &Library, items: &[AuditItem]) -> AuditResult {
    let mut scene = scene.clone();
    for e in &mut scene.entities {
        all_visible(e);
    }
    let mut lib = lib.clone();
    for p in lib.prefabs.values_mut() {
        all_visible(&mut p.root);
    }
    let resolved = resolve(&scene, &lib, 0.0);
    let mut by_name: HashMap<&str, &trino_core::Mat34> = HashMap::new();
    for item in &resolved.items {
        by_name.entry(item.name.as_str()).or_insert(&item.matrix);
    }
    let mut out = AuditResult::default();
    for (k, item) in items.iter().enumerate() {
        let Some(m) = by_name.get(item.expected.as_str()) else {
            out.missing.push(k);
            continue;
        };
        out.checked += 1;
        let mut eng: Mat = math::IDENTITY;
        for r in 0..3 {
            for c in 0..4 {
                eng[r][c] = m.m[r][c] as f64;
            }
        }
        let want = [item.world[0][3], item.world[1][3], item.world[2][3]];
        let got = [eng[0][3], eng[1][3], eng[2][3]];
        let mm = math::dist(want, got) * 1000.0;
        if mm > out.worst_mm || out.worst_at.is_empty() {
            out.worst_mm = mm;
            out.worst_at = item.expected.clone();
        }
        if mm > LIMIT_MM {
            out.failures.push((k, mm));
        }
        for r in 0..3 {
            for c in 0..3 {
                out.worst_basis = out.worst_basis.max((eng[r][c] - item.world[r][c]).abs());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{Prefab, PrefabInstance, Transform};

    fn item(expected: &str, t: [f64; 3]) -> AuditItem {
        let mut world = math::IDENTITY;
        for k in 0..3 {
            world[k][3] = t[k];
        }
        AuditItem {
            unity_path: expected.into(),
            expected: expected.into(),
            world,
            instance: None,
        }
    }

    fn scene() -> Scene {
        let mut s = Scene::new("t");
        let mut a = Entity::new("a");
        a.transform = Transform {
            pos: [1.0, 2.0, 3.0],
            ..Transform::default()
        };
        let mut b = Entity::new("b");
        b.transform.pos = [0.5, 0.0, 0.0];
        a.children.push(b);
        s.entities.push(a);
        s
    }

    #[test]
    fn a_matching_scene_passes_and_a_planted_error_is_named() {
        let items = [item("a", [1.0, 2.0, 3.0]), item("a/b", [1.5, 2.0, 3.0])];
        let lib = Library::default();
        let ok = audit(&scene(), &lib, &items);
        assert_eq!((ok.checked, ok.failures.len()), (2, 0));
        assert!(ok.worst_mm < 0.01);

        let mut bad = scene();
        assert!(plant(&mut bad, "a/b", 5.0));
        let r = audit(&bad, &lib, &items);
        assert_eq!(r.failures.len(), 1);
        let (k, mm) = r.failures[0];
        assert_eq!(items[k].expected, "a/b");
        assert!((mm - 5.0).abs() < 0.01, "{mm}");
        assert_eq!(r.worst_at, "a/b");
        // A 0.5 mm slip is within the limit.
        let mut near = scene();
        plant(&mut near, "a/b", 0.5);
        assert!(audit(&near, &lib, &items).failures.is_empty());
        assert!(!plant(&mut near, "a/none", 1.0));
    }

    #[test]
    fn hidden_entities_and_prefab_parts_are_compared_too() {
        let mut s = Scene::new("t");
        let mut hidden = Entity::new("hidden");
        hidden.visible = false;
        hidden.transform.pos = [4.0, 0.0, 0.0];
        s.entities.push(hidden);
        let mut inst = Entity::new("lamp-1");
        inst.transform.pos = [10.0, 0.0, 0.0];
        inst.prefab = Some(PrefabInstance::new("prefabs/lamp"));
        s.entities.push(inst);
        let mut root = Entity::new("lamp");
        let mut bulb = Entity::new("bulb");
        bulb.transform.pos = [0.0, 3.0, 0.0];
        bulb.visible = false;
        root.children.push(bulb);
        let mut lib = Library::default();
        lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
        let items = [
            item("hidden", [4.0, 0.0, 0.0]),
            item("lamp-1/lamp/bulb", [10.0, 3.0, 0.0]),
        ];
        let r = audit(&s, &lib, &items);
        assert_eq!((r.checked, r.failures.len(), r.missing.len()), (2, 0, 0));
    }

    #[test]
    fn the_engines_approximate_rotation_shows_in_a_far_child() {
        // A child 20 m out under a parent turned 30 degrees about Y: the
        // engine's polynomial sin and cos put it some millimetres off.
        let mut s = Scene::new("t");
        let mut p = Entity::new("p");
        p.transform.rot = [0.0, 30.0, 0.0];
        let mut c = Entity::new("c");
        c.transform.pos = [20.0, 0.0, 0.0];
        p.children.push(c);
        s.entities.push(p);
        let exact = 20.0 * 30f64.to_radians().cos();
        let exact_z = -20.0 * 30f64.to_radians().sin();
        let r = audit(
            &s,
            &Library::default(),
            &[item("p/c", [exact, 0.0, exact_z])],
        );
        assert!(r.worst_mm > LIMIT_MM, "{}", r.worst_mm);
    }
}
