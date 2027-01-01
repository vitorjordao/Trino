//! What panels show on every frame and only the whole scene can tell (issue
//! #329): made in one walk when the tree changes, and kept while it does not.
//! (Entities that only move change none of it.)

use std::collections::HashMap;

use trino_scene::{Scene, VisComponent};

#[derive(Debug, Default, PartialEq)]
pub struct Census {
    /// The names of the cells, in the order of the tree.
    pub cells: Vec<String>,
    /// [`Scene::cell_groups`].
    pub cell_groups: Vec<(String, Vec<String>)>,
    /// The asset groups the scene loads
    /// ([`scene_groups`](trino_asset_pipeline::groups::scene_groups)).
    pub groups: Vec<String>,
    materials: HashMap<String, usize>,
    prefabs: HashMap<String, usize>,
}

impl Census {
    pub fn of(scene: &Scene) -> Census {
        let mut out = Census {
            cell_groups: scene.cell_groups(),
            groups: trino_asset_pipeline::groups::scene_groups(scene),
            ..Census::default()
        };
        fn more(counts: &mut HashMap<String, usize>, of: &str) {
            match counts.get_mut(of) {
                Some(n) => *n += 1,
                None => drop(counts.insert(of.into(), 1)),
            }
        }
        scene.walk(|_, e| {
            if let Some(VisComponent::Cell { .. }) = e.vis {
                out.cells.push(e.name.clone());
            }
            if let Some(m) = e.model.as_ref().and_then(|m| m.material.as_deref()) {
                more(&mut out.materials, m);
            }
            if let Some(p) = &e.prefab {
                more(&mut out.prefabs, &p.path);
            }
        });
        out
    }

    /// How many entities have a material (their model's own).
    pub fn with_material(&self, logical: &str) -> usize {
        self.materials.get(logical).copied().unwrap_or_default()
    }

    /// How many entities are an instance of a prefab.
    pub fn instances(&self, logical: &str) -> usize {
        self.prefabs.get(logical).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{Entity, ModelComponent, PrefabInstance};

    #[test]
    fn it_counts_the_whole_tree() {
        let mut s = Scene::new("s");
        s.requires = vec!["level".into()];
        for i in 0..3 {
            let mut room = Entity::new(format!("room-{i}"));
            room.vis = (i < 2).then(|| VisComponent::Cell {
                size: [1.0; 3],
                groups: vec!["level".into(), format!("g{i}")],
                exterior: false,
                environment: None,
            });
            let mut thing = Entity::new("thing");
            thing.model = Some(ModelComponent::new("models/a"));
            thing.model.as_mut().unwrap().material = (i > 0).then(|| "materials/red".into());
            thing.prefab = (i == 0).then(|| PrefabInstance::new("prefabs/lamp"));
            room.children.push(thing);
            s.entities.push(room);
        }
        let c = Census::of(&s);
        assert_eq!(c.cells, ["room-0", "room-1"]);
        assert_eq!(c.cell_groups, s.cell_groups());
        assert_eq!(c.groups, ["level", "g0", "g1"]);
        let materials = ["materials/red", "materials/blue"].map(|m| c.with_material(m));
        assert_eq!(materials, [2, 0]);
        let instances = ["prefabs/lamp", "prefabs/tree"].map(|p| c.instances(p));
        assert_eq!(instances, [1, 0]);
    }
}
