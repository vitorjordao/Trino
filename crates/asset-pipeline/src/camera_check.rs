//! A camera that shows nothing of what it is under or in (`scene check`,
//! issue #381): a surface seen from behind is not drawn, so a camera under
//! the terrain photographs a house in the air, and nothing else said so.

use std::borrow::Cow;
use std::collections::HashSet;

use trino_core::Vec3;
use trino_core::physics::{CastShape, SurfaceKind};
use trino_scene::{DrawItem, Environment, Library, Resolved};

use crate::products::{MeshSource, World};

/// How close to a solid's surface an eye is inside it, metres.
const EYE: f32 = 0.01;
/// How far up and down a surface is looked for, metres.
const REACH: f32 = 10_000.0;

/// Where a scene is seen from: the environment's camera, and each camera
/// entity (with its item).
struct Eye<'a> {
    of: Option<&'a DrawItem>,
    at: Vec3,
}

impl Eye<'_> {
    fn label(&self) -> String {
        match self.of {
            Some(item) => format!("the camera `{}`", item.name),
            None => "the scene's camera (`environment.camera`)".into(),
        }
    }

    /// The camera's own entity and what holds it: a player's body around its
    /// first-person camera is not in the way.
    fn carried_by(&self, item: &DrawItem) -> bool {
        self.of.is_some_and(|eye| {
            eye.name
                .strip_prefix(&item.name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }
}

/// The models a vertical line through an eye can meet: no other is baked.
struct Near<'a> {
    meshes: &'a dyn MeshSource,
    models: HashSet<&'a str>,
}

impl MeshSource for Near<'_> {
    fn tmdl(&self, model: &str) -> Option<Cow<'_, [u8]>> {
        self.models
            .contains(model)
            .then(|| self.meshes.tmdl(model))?
    }

    fn side(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        self.meshes.side(path)
    }
}

/// Is `at` over or under the model of `item`, as far as its bounds tell
/// (unknown bounds: it may be).
fn over_or_under(lib: &Library, model: &str, item: &DrawItem, at: Vec3) -> bool {
    let Some((lo, hi)) = lib.model_bounds.get(model) else {
        return true;
    };
    let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
    for corner in 0..8 {
        let pick = |bit: usize, axis: usize| match corner & bit {
            0 => lo[axis],
            _ => hi[axis],
        };
        let p = item
            .matrix
            .transform_point(Vec3::new(pick(1, 0), pick(2, 1), pick(4, 2)));
        min = [min[0].min(p.x), min[1].min(p.z)];
        max = [max[0].max(p.x), max[1].max(p.z)];
    }
    (min[0]..=max[0]).contains(&at.x) && (min[1]..=max[1]).contains(&at.z)
}

/// What is wrong with where `resolved`'s cameras are: the entity's index
/// path, and the warning that starts with its name.
pub(crate) fn problems(
    env: &Environment,
    resolved: &Resolved,
    lib: &Library,
    meshes: Option<&dyn MeshSource>,
) -> Vec<(Vec<usize>, String)> {
    let mut eyes = vec![Eye {
        of: None,
        at: env.core_camera().eye,
    }];
    eyes.extend(resolved.items.iter().filter_map(|item| {
        item.camera.map(|c| Eye {
            of: Some(item),
            at: c.at(&item.matrix).eye,
        })
    }));
    let mut out = Vec::new();
    for eye in &eyes {
        // Inside a solid.
        for item in resolved.items.iter().filter(|i| !eye.carried_by(i)) {
            let solid = item.collider.and_then(|c| c.world_solid(&item.matrix));
            if solid.is_some_and(|s| {
                s.kind != SurfaceKind::OneWay
                    && s.overlaps_shape(CastShape::Sphere { radius: EYE }, eye.at)
            }) {
                out.push((
                    item.owner.clone(),
                    format!(
                        "{}: {} is inside its collider (a solid), and sees from within it",
                        item.name,
                        eye.label()
                    ),
                ));
            }
        }
    }
    let Some(meshes) = meshes else {
        return out;
    };
    let models = resolved
        .items
        .iter()
        .filter_map(|item| {
            let (_, model) = item.model.as_ref()?;
            let near = eyes.iter().any(|e| over_or_under(lib, model, item, e.at));
            near.then_some(model.as_str())
        })
        .collect();
    let near = Near { meshes, models };
    let world = World::new(resolved, &near);
    // What hides what is behind it: a still, opaque model with one side.
    let surface = |i: u32| world.solid(i) && !resolved.items[i as usize].params.double_sided;
    for eye in &eyes {
        let first = |up: f32| world.ray(eye.at, Vec3::new(0.0, up, 0.0), REACH, &surface);
        // Above: a face that looks up is seen from behind. Below: one that
        // looks up is a floor, and then this is a room, not the underground.
        let Some((_, item, above)) = first(1.0) else {
            continue;
        };
        if above.y <= 0.0 || first(-1.0).is_some_and(|(_, _, below)| below.y > 0.0) {
            continue;
        }
        let item = &resolved.items[item as usize];
        out.push((
            item.owner.clone(),
            format!(
                "{}: {} is under it or inside it, where its faces are seen from behind and \
                 are not drawn",
                item.name,
                eye.label()
            ),
        ));
    }
    out
}
