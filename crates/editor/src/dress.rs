//! Giving a model a material by pointing at it (issue #336): which surface
//! is under the pointer, and where in the document its material is kept.

use trino_core::render3d::{Mesh, POSE_JOINTS};
use trino_core::{AnimRef, Mat34, SubmeshSurface, Vec3};
use trino_scene::art::DecalDef;
use trino_scene::trim::{Strip, TrimLayout};
use trino_scene::{Entity, Library, ModelComponent, Override, Scene, Variant};

/// Whose model a material goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// The entity, by index path.
    pub path: Vec<usize>,
    /// The part of the prefab it is an instance of, as an [`Override`] names
    /// it (`""` is the prefab's root); `None` for the entity's own model.
    pub part: Option<String>,
    /// The submesh pointed at and how many the model has (0 when it has no
    /// submeshes). `None` is the whole model.
    pub slot: Option<(usize, usize)>,
    /// Whose picture the material was dropped on: an entity may have a
    /// variant there.
    pub platform: trino_scene::Target,
}

impl Target {
    /// The model of the entity at `path`, all of it: a row of the Hierarchy.
    /// An instance's is its prefab's root.
    pub fn row(scene: &Scene, path: &[usize], platform: trino_scene::Target) -> Target {
        let e = scene.get(path);
        let instance = e.is_some_and(|e| e.model.is_none() && e.prefab.is_some());
        Target {
            path: path.to_vec(),
            part: instance.then(String::new),
            slot: None,
            platform,
        }
    }

    /// The target's own words: `door`, `gate/left`, `door, submesh 1`.
    pub fn label(&self, scene: &Scene) -> String {
        let mut s = name_path(scene, &self.path).unwrap_or_default();
        if let Some(p) = self.part.as_deref().filter(|p| !p.is_empty()) {
            s = format!("{s}/{p}");
        }
        match self.own_slot() {
            Some((i, _)) => format!("{s}, submesh {i}"),
            None => s,
        }
    }

    /// The entry of the entity's `materials` a drop writes. (A part's
    /// override has one material, and a model with one surface no list.)
    fn own_slot(&self) -> Option<(usize, usize)> {
        self.slot.filter(|(_, n)| *n > 1 && self.part.is_none())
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
    let inside = |p: &trino_scene::Prefab| {
        let rest = below?.strip_prefix(p.root.name.as_str())?;
        match rest {
            "" => Some(""),
            _ => rest.strip_prefix('/'),
        }
    };
    let part = prefab.and_then(|p| Some((p, inside(p)?)));
    // (First: names that are alike in the prefab inside are that one's.)
    let part = part.filter(|(p, part)| has_model(&p.root, &names(part)));
    let (Some((p, part)), Some(inst)) = (part, inst) else {
        return Err(format!(
            "`{name}` is inside another prefab: open that one to change its material"
        ));
    };
    match called_twice(lib, &p.root, part) {
        Some(twin) => Err(format!(
            "two parts of {} are called `{twin}`: open it and give one another name",
            inst.path
        )),
        None => Ok(Some(part.to_string())),
    }
}

/// The names on the way down to a part.
fn names(part: &str) -> Vec<&str> {
    part.split('/').filter(|n| !n.is_empty()).collect()
}

/// Whether an entity with a model is called `names`, one name for each level,
/// in the file `e` is in: not in a prefab inside it.
fn has_model(e: &Entity, names: &[&str]) -> bool {
    let Some((first, rest)) = names.split_first() else {
        return e.model.is_some();
    };
    let mut below = e.children.iter().filter(|c| c.name == *first);
    below.any(|c| has_model(c, rest))
}

/// The first name on the way down to `part` that more than one entity below
/// `root` has. An override is by name, and changes the first of them.
fn called_twice<'a>(lib: &Library, root: &Entity, part: &'a str) -> Option<&'a str> {
    /// How many are called `names`, one name for each level, those that the
    /// prefabs in it bring included.
    fn called(lib: &Library, e: &Entity, names: &[&str]) -> usize {
        let Some((first, rest)) = names.split_first() else {
            return 1;
        };
        let nested = e.prefab.as_ref().and_then(|i| lib.prefabs.get(&i.path));
        let below = e.children.iter().chain(nested.map(|p| &p.root));
        below
            .filter(|c| c.name == *first)
            .map(|c| called(lib, c, rest))
            .sum()
    }
    let names = names(part);
    let level = (1..=names.len()).find(|n| called(lib, root, &names[..*n]) > 1)?;
    Some(names[level - 1])
}

/// Why `target` takes no material: what a drop writes there would not show,
/// would show somewhere else, or belongs to another model.
pub fn check(scene: &Scene, lib: &Library, target: &Target) -> Result<(), String> {
    let e = scene.get(&target.path).ok_or("the entity is gone")?;
    let Some(part) = &target.part else {
        let m = e
            .model
            .as_ref()
            .ok_or_else(|| format!("`{}` has no model to take a material", e.name))?;
        return match own_variant(e, m, target) {
            Some((whose, has)) => Err(format!(
                "the {whose} variant of `{}` {has}: change it in Inspector › Platforms",
                e.name
            )),
            None => Ok(()),
        };
    };
    let inst = e.prefab.as_ref().ok_or("the prefab instance is gone")?;
    let file = &inst.path;
    let root = lib.prefabs.get(file).map(|p| &p.root);
    let root = root.ok_or_else(|| format!("there is no {file}"))?;
    let found = trino_scene::prefab::find_by_name_path_ref(root, part);
    let Some((at, m)) = found.and_then(|p| Some((p, p.model.as_ref()?))) else {
        return Err(match part.as_str() {
            "" => format!(
                "the root of {file} has no model: drop the material on one of its parts in \
                 the Scene view"
            ),
            _ => format!("`{part}` has no model in {file}"),
        });
    };
    let variant = variant(at, target.platform);
    // An instance swaps a part's `material`, never its list. (What the list
    // has past the submeshes of the model drawn is on nothing.)
    let own = |i: usize| m.materials.get(i).is_some_and(|m| !m.is_empty());
    let hidden = match target.slot {
        Some((i, _)) => own(i).then_some(i),
        None => {
            let drawn = variant.and_then(|(_, v)| v.model.as_ref());
            (0..surfaces(lib, drawn.unwrap_or(&m.path))).find(|i| own(*i))
        }
    };
    if let Some(i) = hidden {
        return Err(format!(
            "submesh {i} of `{}` has its own material in {file}: open the prefab to change it",
            at.name
        ));
    }
    match variant {
        Some((whose, v)) if v.material.is_some() => Err(format!(
            "the {whose} variant of `{}` in {file} has its own material: open the prefab and \
             change it in Inspector › Platforms",
            at.name
        )),
        _ => Ok(()),
    }
}

/// How many entries of a `materials` list are on something of `model`: one for
/// each submesh, the first alone for a model that is one, and as many as there
/// are where the models are not known (as in `resolve`).
fn surfaces(lib: &Library, model: &str) -> usize {
    if lib.model_bounds.is_empty() {
        return trino_core::MAX_SUBMESHES;
    }
    lib.model_submeshes.get(model).copied().unwrap_or(0).max(1)
}

/// The variant `e` is drawn with on `platform`, and the platform it was
/// written for (the Web draws the PC's, a console's tier its console's).
fn variant(e: &Entity, platform: trino_scene::Target) -> Option<(&'static str, &Variant)> {
    let own = |t: trino_scene::Target| Some((t.label(), e.platforms.own(t)?));
    own(platform).or_else(|| own(platform.fallback()?))
}

/// The variant that stands between a drop on `target`, the model `m` of `e`
/// itself, and the picture, and what it has.
fn own_variant(e: &Entity, m: &ModelComponent, target: &Target) -> Option<(&'static str, String)> {
    let (whose, v) = variant(e, target.platform)?;
    let slot = target.own_slot().is_some();
    let other = v.model.as_ref().filter(|p| **p != m.path);
    // `materials` is the entity's, for its own model's submeshes: a drop on
    // another one neither fills that list nor empties it.
    if let Some(other) = other.filter(|_| slot || !m.materials.is_empty()) {
        return Some((whose, format!("is another model, {other}")));
    }
    (v.material.is_some() && !slot).then(|| (whose, "has its own material".into()))
}

/// Put `material` on `target`'s model, if it takes one there ([`check`]). The
/// whole model drops its materials per submesh, which would hide it.
pub fn put(
    scene: &mut Scene,
    lib: &Library,
    target: &Target,
    material: &str,
) -> Result<(), String> {
    check(scene, lib, target)?;
    let e = scene.get_mut(&target.path).ok_or("the entity is gone")?;
    let Some(part) = &target.part else {
        let m = e.model.as_mut().ok_or("the model is gone")?;
        match target.own_slot() {
            Some((i, n)) => set_slot(&mut m.materials, i, n, material),
            None => {
                m.material = Some(material.to_string());
                m.materials.clear();
            }
        }
        return Ok(());
    };
    let inst = e.prefab.as_mut().ok_or("the prefab instance is gone")?;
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

/// How a view draws a mesh, for [`ray_mesh`].
pub struct Drawn<'a> {
    pub matrix: &'a Mat34,
    pub anim: Option<AnimRef>,
    /// The materials it is drawn with, one for each submesh; empty for one
    /// on all of them.
    pub surfaces: &'a [SubmeshSurface],
    /// Whether that one shows its back faces.
    pub double_sided: bool,
    /// The renderer draws the outside of a mirrored model
    /// (`Caps::any_scale`). The consoles, and so their profiles, draw the
    /// inside.
    pub any_scale: bool,
}

#[cfg(test)]
thread_local! {
    /// How many meshes [`ray_mesh`] went through.
    pub static WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A decal's projector on the face at `at` whose normal is `out`: a box a
/// metre across and half a metre deep, looking into the face.
pub fn projector(material: &str, at: Vec3, out: Vec3) -> Entity {
    let leaf = material.rsplit('/').next().unwrap_or("decal");
    let mut e = Entity::new(leaf);
    e.fixed = Some(true);
    e.transform.pos = [at.x, at.y, at.z];
    // (It projects along its own -Z: +Z is `out`. Angles as a file has
    // them, on whole tenths.)
    let tenth = |v: f32| (v.to_degrees() * 10.0).round() / 10.0;
    let pitch = -out.y.clamp(-1.0, 1.0).asin();
    let yaw = if out.x.abs() + out.z.abs() < 1e-6 {
        0.0
    } else {
        out.x.atan2(out.z)
    };
    e.transform.rot = [tenth(pitch), tenth(yaw), 0.0];
    e.decal = Some(new_decal(material));
    e
}

/// What keeps the entity at `path`, or one under it, from being `static`:
/// what of it moves or is the game's.
pub fn not_static(scene: &Scene, lib: &Library, path: &[usize]) -> Option<String> {
    fn find(e: &Entity, lib: &Library) -> Option<String> {
        let mut alone = e.clone();
        alone.fixed = Some(true);
        let said = trino_scene::art::problems(&alone, lib);
        let moving = said.into_iter().find(|p| p.contains("`static` with"));
        moving.or_else(|| e.children.iter().find_map(|c| find(c, lib)))
    }
    find(scene.get(path)?, lib)
}

/// The decal a dropped material makes, and what a reset puts back.
pub(crate) fn new_decal(material: &str) -> DecalDef {
    DecalDef {
        material: material.to_string(),
        size: [1.0, 1.0, 0.5],
        angle: 60.0,
        fade: 0.0,
        order: 0,
        on: Vec::new(),
        rect: None,
    }
}

/// A mark of a trim sheet takes its strip: a material `<name>-<strip>` whose
/// texture is a sheet of a layout with that strip. The rect is the strip and
/// the box as long and as high as the strip is on the sheet. Any other
/// material leaves the decal as it is.
pub(crate) fn take_strip(decal: &mut DecalDef, lib: &Library, trims: &[(String, TrimLayout)]) {
    let material = lib.materials.get(&decal.material);
    let Some(texture) = material.and_then(|m| m.texture.as_deref()) else {
        return;
    };
    let named = |s: &&Strip| {
        let rest = decal.material.strip_suffix(s.name.as_str());
        rest.is_some_and(|r| r.ends_with('-'))
    };
    let sheets = trims.iter().filter(|(_, l)| l.sheet_of(texture).is_some());
    let found = sheets
        .flat_map(|(_, l)| l.strips.iter().map(move |s| (l, s)))
        .find(|(_, s)| named(s));
    let Some((layout, strip)) = found else {
        return;
    };
    let (w, h) = layout.size;
    let v = |y: u32| y as f32 / h as f32;
    decal.rect = Some([0.0, v(strip.y), 1.0, v(strip.y + strip.h)]);
    let metres = |texels: u32| texels as f32 / layout.density;
    decal.size = [metres(w), metres(strip.h), decal.size[2]];
}

/// Where the ray meets what is drawn of a mesh: the distance and the submesh.
/// It goes through every vertex: for a mesh whose bound the ray enters.
pub fn ray_mesh(o: Vec3, d: Vec3, mesh: &Mesh, drawn: &Drawn) -> Option<(f32, usize)> {
    ray_mesh_at(o, d, mesh, drawn).map(|(t, sub, _)| (t, sub))
}

/// [`ray_mesh`], with the side of the face that was hit: a unit normal out of
/// it, toward the ray's origin.
pub fn ray_mesh_at(o: Vec3, d: Vec3, mesh: &Mesh, drawn: &Drawn) -> Option<(f32, usize, Vec3)> {
    #[cfg(test)]
    WALKED.set(WALKED.get() + 1);
    let mut joints = [Mat34::IDENTITY; POSE_JOINTS];
    let count = mesh.pose(drawn.anim, &mut joints);
    let corners: Vec<Vec3> = (0..mesh.vertex_count)
        .map(|i| mesh.posed_position(i, &joints, count))
        .map(|p| drawn.matrix.transform_point(p))
        .collect();
    // A mirror winds the triangles the other way.
    let back = drawn.any_scale && drawn.matrix.mirrors();
    // (A submesh past the end of the list has no material and is not drawn.)
    let submeshes = match drawn.surfaces.len() {
        0 => mesh.submesh_draws(),
        n => mesh.submesh_draws().min(n),
    };
    let mut best: Option<(f32, usize, Vec3)> = None;
    for sub in 0..submeshes {
        let range = mesh.with_submesh(sub as u8 + 1);
        let own = drawn.surfaces.get(sub).map(|s| s.double_sided);
        let both = own.unwrap_or(drawn.double_sided);
        for first in (0..range.index_count).step_by(3) {
            let [a, b, c] = [0, 1, 2].map(|k| corners[range.index(first + k) as usize]);
            let tri = if back { [a, c, b] } else { [a, b, c] };
            let Some(t) = ray_triangle(o, d, tri, both) else {
                continue;
            };
            if best.is_none_or(|(bt, ..)| t < bt) {
                let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalized();
                // (A back face of a two-sided surface is seen from behind.)
                let n = if n.dot(d) > 0.0 { n * -1.0 } else { n };
                best = Some((t, sub, n));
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
            platform: trino_scene::Target::Pc,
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

        // A model with one surface has no list, a submesh hit or not.
        put(
            &mut scene,
            &lib,
            &at(&[0], None, Some((0, 1))),
            "materials/wood",
        )
        .unwrap();
        assert_eq!(wall(&scene).material.as_deref(), Some("materials/wood"));
        assert!(wall(&scene).materials.is_empty());

        // The instance itself has no model, and nothing is written.
        lib.prefabs.clear();
        let before = scene.clone();
        assert!(put(&mut scene, &lib, &at(&[1], None, None), stone).is_err());
        assert!(put(&mut scene, &lib, &left, stone).is_err());
        assert_eq!(scene, before);
    }

    /// An override has one material for the part, which a submesh with its
    /// own in the prefab does not show: the drop would paint the others.
    #[test]
    fn a_part_takes_a_material_only_where_it_would_show() {
        let (mut scene, mut lib) = scene();
        let gate = lib.prefabs.get_mut("prefabs/gate").unwrap();
        let left = gate.root.children[0].model.as_mut().unwrap();
        left.materials = vec!["materials/stone".into(), String::new()];
        let before = scene.clone();
        for slot in [Some((0, 2)), None] {
            let to = at(&[1], Some("left"), slot);
            let e = put(&mut scene, &lib, &to, "materials/wood").unwrap_err();
            assert!(e.contains("submesh 0 of `left`"), "{slot:?}: {e}");
            assert!(e.contains("prefabs/gate"), "{slot:?}: {e}");
            assert_eq!(scene, before);
        }
        let to = at(&[1], Some("left"), Some((1, 2)));
        assert_eq!(
            to.label(&scene),
            "gate/left",
            "no submesh: it is the part's"
        );
        put(&mut scene, &lib, &to, "materials/wood").unwrap();
        let own = &scene.entities[1].prefab.as_ref().unwrap().overrides;
        assert_eq!(own[0].material.as_deref(), Some("materials/wood"));
    }

    /// An override is by name and changes the first part that has it.
    #[test]
    fn two_parts_with_one_name_take_no_material() {
        let (scene, mut lib) = scene();
        let names = |lib: &mut Library, f: &dyn Fn(&mut Entity)| {
            f(&mut lib.prefabs.get_mut("prefabs/gate").unwrap().root)
        };
        let knob = |n: &str| {
            let mut e = Entity::new(n).with_model(ModelComponent::new("models/crate"));
            e.children.push(e.clone());
            e.children[0].name = "knob".into();
            e
        };
        names(&mut lib, &|root| root.children.push(knob("left")));
        // Itself, and what is below one of the two.
        for of in ["gate/Gate/left", "gate/Gate/left/knob"] {
            let e = owner_of(&scene, &lib, &[1], of).unwrap_err();
            assert!(
                e.contains("two parts of prefabs/gate are called `left`"),
                "{e}"
            );
        }
        // The same name in two places is not the same part.
        names(&mut lib, &|root| {
            root.children.last_mut().unwrap().name = "right".into()
        });
        names(&mut lib, &|root| {
            root.children[0].children.push(knob("knob"))
        });
        let of = |name: &str| owner_of(&scene, &lib, &[1], name);
        assert_eq!(of("gate/Gate/left/knob"), Ok(Some("left/knob".into())));
        assert_eq!(of("gate/Gate/right/knob"), Ok(Some("right/knob".into())));
        // What a prefab inside brings counts: `lamp/Lamp` is a part here and
        // the root of the other.
        lib.prefabs
            .insert("prefabs/lamp".into(), Prefab::new(knob("Lamp")));
        assert!(owner_of(&scene, &lib, &[1], "gate/Gate/lamp/Lamp").is_err());
        names(&mut lib, &|root| {
            root.children[1].children.push(knob("Lamp"))
        });
        let e = owner_of(&scene, &lib, &[1], "gate/Gate/lamp/Lamp").unwrap_err();
        assert!(e.contains("are called `Lamp`"), "{e}");
    }

    /// Names that are alike in a prefab inside are that one's to change, and
    /// its parts take no material from here anyway.
    #[test]
    fn a_name_twice_in_the_prefab_inside_is_said_of_that_one() {
        let (mut scene, mut lib) = scene();
        let leg = || Entity::new("leg").with_model(ModelComponent::new("models/crate"));
        let mut twins = Entity::new("Twins");
        twins.children = vec![leg(), leg()];
        lib.prefabs
            .insert("prefabs/twins".into(), Prefab::new(twins));
        let mut nest = Entity::new("Nest");
        let mut inner = Entity::new("pair");
        inner.prefab = Some(PrefabInstance::new("prefabs/twins"));
        nest.children = vec![inner, leg()];
        lib.prefabs.insert("prefabs/nest".into(), Prefab::new(nest));
        let mut e = Entity::new("nest");
        e.prefab = Some(PrefabInstance::new("prefabs/nest"));
        scene.entities.push(e);
        let at = [scene.entities.len() - 1];
        let of = |lib: &Library, name: &str| owner_of(&scene, lib, &at, name);
        let e = of(&lib, "nest/Nest/pair/Twins/leg").unwrap_err();
        assert!(e.contains("is inside another prefab"), "{e}");
        assert_eq!(of(&lib, "nest/Nest/leg"), Ok(Some("leg".into())));
        // Two in this one, the first without a model: still this one's.
        let nest = lib.prefabs.get_mut("prefabs/nest").unwrap();
        nest.root.children.insert(0, Entity::new("leg"));
        let e = of(&lib, "nest/Nest/leg").unwrap_err();
        assert!(e.contains("two parts of prefabs/nest"), "{e}");
    }

    /// A list may be longer than its model has submeshes, and what is past
    /// them is on nothing.
    #[test]
    fn a_material_past_the_last_submesh_hides_nothing() {
        let (scene, mut lib) = scene();
        let whole = at(&[1], Some("left"), None);
        let list = |lib: &mut Library, on: &[&str]| {
            let gate = lib.prefabs.get_mut("prefabs/gate").unwrap();
            let left = gate.root.children[0].model.as_mut().unwrap();
            left.materials = on.iter().map(|m| m.to_string()).collect();
        };
        let part = lib.prefabs["prefabs/gate"].root.children[0].model.clone();
        let path = part.unwrap().path;
        list(&mut lib, &["", "", "materials/stone"]);
        // Where the models are not known the list is all there is to go by.
        assert!(check(&scene, &lib, &whole).is_err());
        for model in [&path, "models/slab"] {
            lib.model_bounds.insert(model.into(), ([0.0; 3], [1.0; 3]));
        }
        lib.model_submeshes.insert(path.clone(), 2);
        assert_eq!(check(&scene, &lib, &whole), Ok(()));
        list(&mut lib, &["", "materials/stone", ""]);
        let e = check(&scene, &lib, &whole).unwrap_err();
        assert!(e.contains("submesh 1 of `left`"), "{e}");
        // One surface takes the first entry, on this platform's model too.
        lib.model_submeshes.insert(path, 0);
        assert_eq!(check(&scene, &lib, &whole), Ok(()));
        list(&mut lib, &["materials/stone", ""]);
        assert!(check(&scene, &lib, &whole).is_err());
        list(&mut lib, &["", "materials/stone", ""]);
        lib.model_submeshes.insert("models/slab".into(), 2);
        let gate = lib.prefabs.get_mut("prefabs/gate").unwrap();
        gate.root.children[0].platforms.pc = Some(Variant {
            model: Some("models/slab".into()),
            ..Variant::default()
        });
        assert!(check(&scene, &lib, &whole).is_err());
        list(&mut lib, &["materials/stone"]);
        let e = check(&scene, &lib, &whole).unwrap_err();
        assert!(e.contains("submesh 0 of `left`"), "{e}");
    }

    /// Where a variant decides what is seen, a drop would write what does not
    /// show, or a list as long as another model.
    #[test]
    fn a_variant_that_decides_is_named() {
        use trino_scene::Target as On;
        let (mut scene, mut lib) = scene();
        let stone = "materials/stone";
        let on = |slot, platform| Target {
            platform,
            ..at(&[0], None, slot)
        };
        let set = |scene: &mut Scene, to: &Target| {
            let before = scene.clone();
            let done = put(scene, &lib, to, stone);
            assert!(done.is_ok() || *scene == before);
            *scene = before;
            done
        };
        let variant = |material: Option<&str>, model: Option<&str>| {
            Some(Variant {
                material: material.map(String::from),
                model: model.map(String::from),
                ..Variant::default()
            })
        };
        // Its own material hides the entity's, not the list.
        scene.entities[0].platforms.pc = variant(Some("materials/wood"), None);
        for (platform, says) in [(On::Pc, Some("PC")), (On::Web, Some("PC")), (On::N64, None)] {
            let done = set(&mut scene, &on(None, platform));
            assert_eq!(done.is_err(), says.is_some(), "{platform:?}");
            if let (Err(e), Some(whose)) = (done, says) {
                assert!(e.contains(&format!("the {whose} variant of `wall`")), "{e}");
                assert!(e.contains("Inspector › Platforms"), "{e}");
            }
        }
        assert!(set(&mut scene, &on(Some((0, 1)), On::Pc)).is_err());
        assert!(set(&mut scene, &on(Some((1, 2)), On::Pc)).is_ok());
        // A console's tier has its own, or its console's.
        scene.entities[0].platforms.pc = None;
        scene.entities[0].platforms.n64 = variant(Some("materials/wood"), None);
        let e = set(&mut scene, &on(None, On::N64Expanded)).unwrap_err();
        assert!(e.contains("the N64 variant"), "{e}");

        // Another model: its submeshes are not the ones of the list.
        scene.entities[0].platforms.pc = variant(None, Some("models/slab"));
        let e = set(&mut scene, &on(Some((1, 2)), On::Pc)).unwrap_err();
        assert!(e.contains("is another model, models/slab"), "{e}");
        assert!(
            set(&mut scene, &on(None, On::Pc)).is_ok(),
            "one material shows"
        );
        let list = vec![stone.to_string(); 2];
        scene.entities[0].model.as_mut().unwrap().materials = list;
        assert!(
            set(&mut scene, &on(None, On::Pc)).is_err(),
            "the list stays"
        );
        scene.entities[0].platforms.pc = variant(None, Some("models/crate"));
        assert!(
            set(&mut scene, &on(Some((1, 2)), On::Pc)).is_ok(),
            "the same"
        );

        // A part's, in the prefab.
        let gate = lib.prefabs.get_mut("prefabs/gate").unwrap();
        gate.root.children[0].platforms.pc = variant(Some("materials/wood"), None);
        let e = check(&scene, &lib, &at(&[1], Some("left"), None)).unwrap_err();
        assert!(
            e.contains("the PC variant of `left` in prefabs/gate"),
            "{e}"
        );
        assert!(check(&scene, &lib, &at(&[1], Some(""), None)).is_ok());
    }

    #[test]
    fn a_row_of_an_instance_is_its_prefabs_root() {
        let (scene, mut lib) = scene();
        let row = |path: &[usize]| Target::row(&scene, path, trino_scene::Target::Pc);
        assert_eq!(row(&[0]), at(&[0], None, None));
        assert_eq!(row(&[1]), at(&[1], Some(""), None));
        assert_eq!(check(&scene, &lib, &row(&[1])), Ok(()));
        // A root that only holds the parts together.
        lib.prefabs.get_mut("prefabs/gate").unwrap().root.model = None;
        let e = check(&scene, &lib, &row(&[1])).unwrap_err();
        assert!(e.contains("the root of prefabs/gate has no model"), "{e}");
        assert!(e.contains("one of its parts in the Scene view"), "{e}");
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
    /// The starter marks (issue #373): a mark's material takes its strip of
    /// the sheet, in the strip's own shape.
    #[test]
    fn a_mark_of_a_trim_sheet_takes_its_strip() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lib = Library::load(&root);
        let (trims, errors) = trino_scene::trim::load_layouts(&root);
        assert!(errors.is_empty(), "{errors:?}");
        for (name, v, size) in [
            ("leak", [0.0, 0.25], [2.0, 1.0]),
            ("damp", [0.25, 0.4375], [2.0, 0.75]),
            ("soot", [0.4375, 0.625], [2.0, 0.75]),
            ("crack", [0.625, 0.75], [2.0, 0.5]),
            ("moss", [0.75, 0.875], [2.0, 0.5]),
            ("wear", [0.875, 1.0], [2.0, 0.5]),
        ] {
            let mut decal = new_decal(&format!("materials/decal-{name}"));
            take_strip(&mut decal, &lib, &trims);
            assert_eq!(decal.rect, Some([0.0, v[0], 1.0, v[1]]), "{name}");
            assert_eq!(decal.size, [size[0], size[1], 0.5], "{name}");
            // The material's comment says what the drop gives.
            let file = root.join(format!("assets/materials/decal-{name}.material.ron"));
            let text = std::fs::read_to_string(file).unwrap();
            let [u, t, w, b] = decal.rect.unwrap();
            let [x, y, z] = decal.size;
            let said = format!("rect: ({u:?}, {t:?}, {w:?}, {b:?}), size: ({x:?}, {y:?}, {z:?}).");
            assert!(text.contains(&said), "{name}: {said}");
        }
        // A material of no sheet stays as it was.
        let mut plain = new_decal("materials/grime");
        take_strip(&mut plain, &lib, &trims);
        assert_eq!(plain, new_decal("materials/grime"));
    }

    #[test]
    fn a_dropped_projector_looks_into_the_face() {
        let (up, side) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0));
        let slope = Vec3::new(0.0, 0.6, -0.8);
        for out in [up, up * -1.0, side, slope, Vec3::new(0.0, 0.0, 1.0)] {
            let e = projector("materials/leak", Vec3::new(1.0, 2.0, 3.0), out);
            let z = e.transform.matrix().transform_dir(Vec3::new(0.0, 0.0, 1.0));
            // (The core's sine is a fast one.)
            assert!((z - out).dot(z - out) < 1e-4, "{out:?}: {z:?}");
            assert_eq!(e.name, "leak");
            assert_eq!(e.fixed, Some(true));
        }
    }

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
            let drawn = Drawn {
                matrix: &Mat34::IDENTITY,
                anim: None,
                surfaces: &[],
                double_sided: false,
                any_scale: true,
            };
            ray_mesh(o, d, &mesh, &drawn).unwrap().0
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
