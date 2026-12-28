//! Giving a model a material by pointing at it (issue #336): which surface
//! is under the pointer, and where in the document its material is kept.

use trino_core::render3d::Mesh;
use trino_core::{Mat34, Vec3};
use trino_scene::{Entity, Library, Override, Scene};

/// Whose model a material goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// The entity, by index path.
    pub path: Vec<usize>,
    /// The part of the prefab it is an instance of, as an [`Override`] names
    /// it (`""` is the prefab's root); `None` for the entity's own model.
    pub part: Option<String>,
    /// The submesh and how many the model has, for a model with several.
    /// `None` is the whole model.
    pub slot: Option<(usize, usize)>,
}

impl Target {
    /// The target's own words: `door`, `gate/Gate/left`, `door, submesh 1`.
    pub fn label(&self, scene: &Scene) -> String {
        let mut s = name_path(scene, &self.path).unwrap_or_default();
        if let Some(p) = self.part.as_deref().filter(|p| !p.is_empty()) {
            s = format!("{s}/{p}");
        }
        match self.slot {
            Some((i, _)) => format!("{s}, submesh {i}"),
            None => s,
        }
    }
}

/// The names down to `path`, as `resolve` joins them.
fn name_path(scene: &Scene, path: &[usize]) -> Option<String> {
    let mut list = &scene.entities;
    let mut names = Vec::with_capacity(path.len());
    for &i in path {
        let e = list.get(i)?;
        names.push(e.name.as_str());
        list = &e.children;
    }
    Some(names.join("/"))
}

/// Whose model the draw item `name` of the entity at `owner` is. An error
/// says why it can take no material from here.
pub fn owner_of(
    scene: &Scene,
    lib: &Library,
    owner: &[usize],
    name: &str,
) -> Result<Option<String>, String> {
    let at = name_path(scene, owner).ok_or("the entity is gone")?;
    if name == at {
        return Ok(None);
    }
    let inst = scene.get(owner).and_then(|e| e.prefab.as_ref());
    let prefab = inst.and_then(|i| lib.prefabs.get(&i.path));
    let below = name.strip_prefix(&at).and_then(|r| r.strip_prefix('/'));
    let part = prefab.zip(below).and_then(|(p, below)| {
        let rest = below.strip_prefix(p.root.name.as_str())?;
        let target = match rest {
            "" => "",
            _ => rest.strip_prefix('/')?,
        };
        let part = trino_scene::prefab::find_by_name_path_ref(&p.root, target)?;
        part.model.is_some().then(|| target.to_string())
    });
    part.map(Some).ok_or_else(|| {
        format!("`{name}` is inside another prefab: open that one to change its material")
    })
}

/// Put `material` on `target`'s model. The whole model drops its materials
/// per submesh, which would hide it.
pub fn put(
    scene: &mut Scene,
    lib: &Library,
    target: &Target,
    material: &str,
) -> Result<(), String> {
    let e = scene.get_mut(&target.path).ok_or("the entity is gone")?;
    let Some(part) = &target.part else {
        let m = e
            .model
            .as_mut()
            .ok_or_else(|| format!("`{}` has no model to take a material", e.name))?;
        match target.slot {
            Some((i, n)) => set_slot(&mut m.materials, i, n, material),
            None => {
                m.material = Some(material.to_string());
                m.materials.clear();
            }
        }
        return Ok(());
    };
    let inst = e.prefab.as_mut().ok_or("the prefab instance is gone")?;
    let root = lib.prefabs.get(&inst.path).map(|p| &p.root);
    let model = root
        .and_then(|r| trino_scene::prefab::find_by_name_path_ref(r, part))
        .and_then(|e: &Entity| e.model.as_ref())
        .ok_or_else(|| format!("`{part}` has no model in {}", inst.path))?;
    // An instance swaps a part's `material`, never its list.
    if !model.materials.is_empty() && model.materials.iter().all(|m| !m.is_empty()) {
        return Err(format!(
            "every submesh of this part has its own material in {}: open the prefab to change them",
            inst.path
        ));
    }
    match inst.overrides.iter_mut().find(|o| o.target == *part) {
        Some(o) => o.material = Some(material.to_string()),
        None => inst.overrides.push(Override {
            target: part.clone(),
            material: Some(material.to_string()),
            ..Override::default()
        }),
    }
    Ok(())
}

/// Entry `i` of a model's materials, one per submesh (`""` is the model's
/// own). A list that says nothing goes away.
pub fn set_slot(materials: &mut Vec<String>, i: usize, submeshes: usize, material: &str) {
    materials.resize(submeshes, String::new());
    if let Some(slot) = materials.get_mut(i) {
        *slot = material.to_string();
    }
    if materials.iter().all(String::is_empty) {
        materials.clear();
    }
}

/// Where the ray meets the mesh drawn at `world`: the distance and the
/// submesh. Faces seen from behind count only when they are drawn.
pub fn ray_mesh(
    o: Vec3,
    d: Vec3,
    mesh: &Mesh,
    world: &Mat34,
    double_sided: bool,
) -> Option<(f32, usize)> {
    let mut best: Option<(f32, usize)> = None;
    for sub in 0..mesh.submesh_draws() {
        let range = mesh.with_submesh(sub as u8 + 1);
        for first in (0..range.index_count).step_by(3) {
            let corner =
                |k: usize| world.transform_point(mesh.position(range.index(first + k) as usize));
            let tri = [corner(0), corner(1), corner(2)];
            let Some(t) = ray_triangle(o, d, tri, double_sided) else {
                continue;
            };
            if best.is_none_or(|(bt, _)| t < bt) {
                best = Some((t, sub));
            }
        }
    }
    best
}

/// Möller-Trumbore, in units of `d`'s length.
fn ray_triangle(o: Vec3, d: Vec3, [a, b, c]: [Vec3; 3], double_sided: bool) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = d.cross(ac);
    let det = ab.dot(p);
    // Counter-clockwise faces are the front: `det` is positive for them.
    if det == 0.0 || (det < 0.0 && !double_sided) {
        return None;
    }
    let s = o - a;
    let u = s.dot(p) / det;
    let q = s.cross(ab);
    let v = d.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::{Color, DynVertex, DynamicMesh};
    use trino_scene::{ModelComponent, Prefab, PrefabInstance};

    /// A gate (`Gate`, with a leaf `left`) placed as `gate`, beside a plain
    /// `wall` that has a child of its own.
    fn scene() -> (Scene, Library) {
        let model = |n: &str| Entity::new(n).with_model(ModelComponent::new("models/crate"));
        let mut root = model("Gate");
        root.children.push(model("left"));
        let mut inner = Entity::new("lamp");
        inner.prefab = Some(PrefabInstance::new("prefabs/lamp"));
        root.children.push(inner);
        let mut lib = Library::default();
        lib.prefabs.insert("prefabs/gate".into(), Prefab::new(root));
        let mut scene = Scene::new("s");
        let mut gate = Entity::new("gate");
        gate.prefab = Some(PrefabInstance::new("prefabs/gate"));
        gate.children.push(model("sign"));
        scene.entities = vec![model("wall"), gate];
        (scene, lib)
    }

    fn at(path: &[usize], part: Option<&str>, slot: Option<(usize, usize)>) -> Target {
        Target {
            path: path.to_vec(),
            part: part.map(String::from),
            slot,
        }
    }

    #[test]
    fn a_draw_item_knows_whose_model_it_is() {
        let (scene, lib) = scene();
        let of = |owner: &[usize], name: &str| owner_of(&scene, &lib, owner, name);
        assert_eq!(of(&[0], "wall"), Ok(None));
        assert_eq!(of(&[1, 0], "gate/sign"), Ok(None));
        assert_eq!(of(&[1], "gate/Gate"), Ok(Some(String::new())));
        assert_eq!(of(&[1], "gate/Gate/left"), Ok(Some("left".into())));
        let e = of(&[1], "gate/Gate/lamp/Lamp/bulb").unwrap_err();
        assert!(e.contains("inside another prefab"), "{e}");
        assert!(of(&[7], "wall").is_err());
    }

    #[test]
    fn a_material_goes_where_its_surface_is_kept() {
        let (mut scene, mut lib) = scene();
        let stone = "materials/stone";
        // One submesh of three: the others keep the model's own.
        put(&mut scene, &lib, &at(&[0], None, Some((1, 3))), stone).unwrap();
        let wall = |s: &Scene| s.entities[0].model.clone().unwrap();
        assert_eq!(wall(&scene).materials, ["", stone, ""]);
        assert_eq!(wall(&scene).material, None);
        // The whole model: no list left to hide it.
        put(&mut scene, &lib, &at(&[0], None, None), stone).unwrap();
        assert_eq!(wall(&scene).material.as_deref(), Some(stone));
        assert!(wall(&scene).materials.is_empty());

        // A part: one override, changed in place the second time.
        let left = at(&[1], Some("left"), None);
        put(&mut scene, &lib, &left, stone).unwrap();
        put(&mut scene, &lib, &left, "materials/wood").unwrap();
        let own = &scene.entities[1].prefab.as_ref().unwrap().overrides;
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].target, "left");
        assert_eq!(own[0].material.as_deref(), Some("materials/wood"));

        // A part whose submeshes all have their own would not show it.
        let gate = lib.prefabs.get_mut("prefabs/gate").unwrap();
        gate.root.children[0].model.as_mut().unwrap().materials = vec![stone.into(), stone.into()];
        let before = scene.clone();
        let e = put(&mut scene, &lib, &left, stone).unwrap_err();
        assert!(e.contains("open the prefab"), "{e}");
        assert!(put(&mut scene, &lib, &at(&[1], None, None), stone).is_err());
        assert_eq!(scene, before);
    }

    #[test]
    fn a_list_of_slots_that_says_nothing_goes_away() {
        let mut m = Vec::new();
        set_slot(&mut m, 2, 3, "materials/a");
        assert_eq!(m, ["", "", "materials/a"]);
        set_slot(&mut m, 2, 3, "");
        assert!(m.is_empty());
        // A list written for another model takes this one's length.
        let mut m = vec!["materials/a".to_string(); 5];
        set_slot(&mut m, 0, 2, "materials/b");
        assert_eq!(m, ["materials/b", "materials/a"]);
    }

    /// Of the faces under the pointer the nearest one is meant, wherever it is
    /// in the file.
    #[test]
    fn the_nearest_face_is_the_one() {
        let face = |y: f32| {
            let v = |x: f32, z: f32| {
                let up = Vec3::new(0.0, 1.0, 0.0);
                DynVertex::new(Vec3::new(x, y, z), up, Color::WHITE)
            };
            [v(-1.0, 1.0), v(1.0, 1.0), v(0.0, -1.0)]
        };
        let hit = |heights: [f32; 2]| {
            let vertices = heights.map(face).concat();
            let shape = DynamicMesh::new(&vertices, &[0, 1, 2, 3, 4, 5]);
            let mut bytes = vec![0; 4096];
            let len = shape.write_tmdl(&mut bytes).unwrap();
            let mesh = Mesh::from_tmdl(&bytes[..len]).unwrap();
            let (o, d) = (Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -1.0, 0.0));
            ray_mesh(o, d, &mesh, &Mat34::IDENTITY, false).unwrap().0
        };
        assert_eq!(hit([0.0, 2.0]), 3.0);
        assert_eq!(hit([2.0, 0.0]), 3.0);
    }

    #[test]
    fn the_ray_meets_the_face_that_is_drawn() {
        let up = [
            Vec3::new(-1.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
        ];
        let from = |y: f32| (Vec3::new(0.0, y, 0.0), Vec3::new(0.0, -y.signum(), 0.0));
        let (o, d) = from(3.0);
        assert_eq!(ray_triangle(o, d, up, false), Some(3.0));
        let (o, d) = from(-3.0);
        assert_eq!(ray_triangle(o, d, up, false), None, "from below");
        assert_eq!(ray_triangle(o, d, up, true), Some(3.0));
        // Behind the eye, and beside the face.
        assert_eq!(ray_triangle(o, d * -1.0, up, true), None);
        let aside = Vec3::new(5.0, 3.0, 0.0);
        assert_eq!(
            ray_triangle(aside, Vec3::new(0.0, -1.0, 0.0), up, true),
            None
        );
    }
}
