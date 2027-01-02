//! The tools over whole scenes, without a window: what a drag lands on, what
//! it costs on a big scene, and that nothing is worked out without one.

use eframe::egui::{Pos2, Rect, Vec2};
use trino_asset_pipeline::primitive::{self, Primitive};
use trino_core::render3d::Mesh;
use trino_core::{Camera3, ModelId, Vec3};
use trino_scene::{ColliderComponent, Entity, Library, ModelComponent, Resolved, Scene, ShapeDef};

use super::gizmo::{Gizmo, GizmoMode, Handle};
use super::group::Frame;
use super::snap::{Snap, Steps};
use super::targets::Work;
use super::{Held, Look, Pivot, Space, Tools};
use crate::gizmo::{OrbitCam, Proj, axis_view};
use crate::ops;
use crate::project::{ModelAsset, Project};
use crate::viewport::ViewInput;

static NO_DOORS: crate::interior::DoorPreview = crate::interior::DoorPreview {
    all: false,
    some: std::collections::BTreeSet::new(),
};
static NO_EFFECTS: std::collections::BTreeMap<
    String,
    trino_asset_pipeline::particles::ParticlesDef,
> = std::collections::BTreeMap::new();

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// A scene and what its views need of the project.
pub(super) struct World {
    pub scene: Scene,
    pub(super) project: Project,
    pub resolved: Resolved,
    palettes: trino_scene::access::PalettesDef,
    index: crate::index::Index,
    /// Its prefabs and its schema of props.
    pub lib: Library,
}

fn near(a: Vec3, b: Vec3) -> bool {
    let d = a - b;
    d.dot(d).sqrt() < 2e-3
}

fn asset(name: &str, shape: primitive::Shape) -> ModelAsset {
    let prim = Primitive {
        shape,
        ..Primitive::default()
    };
    let tmdl = prim.build().encode().unwrap();
    let mesh = Mesh::from_tmdl(&tmdl).unwrap();
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for i in 0..mesh.vertex_count {
        let p = mesh.position(i);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            (min[k], max[k]) = (min[k].min(v), max[k].max(v));
        }
    }
    let mut reach = vec![None; mesh.joint_count()];
    mesh.joint_reach(&mut reach);
    let logical = format!("models/{name}");
    ModelAsset {
        name: name.into(),
        id: ModelId::from_path(&logical).0,
        verts: mesh.vertex_count,
        tris: mesh.index_count / 3,
        joints: 0,
        joint_names: Vec::new(),
        clips: Vec::new(),
        submeshes: Vec::new(),
        min,
        max,
        reach,
        lod: None,
        center: [0.0; 3],
        radius: 1.0,
        source: String::new(),
        proxy: None,
        ao: None,
        lods: None,
        relief: None,
        relief_triangles: 0,
        grading: None,
        slot_textures: Vec::new(),
        graded: None,
        graded_3ds: None,
        root_motion: Vec::new(),
        events: Default::default(),
        thumb: None,
        logical,
        tmdl: tmdl.into(),
    }
}

pub(super) fn drawn(name: &str, model: &str, pos: [f32; 3]) -> Entity {
    let mut e = Entity::new(name).at(pos);
    e.model = Some(ModelComponent {
        path: format!("models/{model}"),
        ..Default::default()
    });
    e
}

impl World {
    /// `entities`, drawn with a unit box (`box`), a ramp of 45 degrees
    /// (`ramp`, rising along +Z) and a flat unit square (`plane`).
    pub fn new(entities: Vec<Entity>) -> World {
        let mut project = Project::new(std::path::PathBuf::from("."));
        for (name, shape) in [
            ("box", primitive::Shape::Box { size: [1.0; 3] }),
            ("ramp", primitive::Shape::Ramp { size: [1.0; 3] }),
            ("plane", primitive::Shape::Plane { size: [1.0; 2] }),
        ] {
            let a = asset(name, shape);
            project.models.insert(a.logical.clone(), a);
        }
        let mut scene = Scene::new("t");
        scene.entities = entities;
        let mut w = World {
            scene,
            project,
            resolved: Resolved::default(),
            palettes: Default::default(),
            index: Default::default(),
            lib: Library::default(),
        };
        w.resolve();
        w
    }

    /// A square at three quarters of the box's height as the collision of `models/<name>`.
    fn collision(&mut self, name: &str) {
        let at = |x: f32, z: f32| Vec3::new(x, 0.25, z);
        let points = [at(-0.5, -0.5), at(-0.5, 0.5), at(0.5, 0.5), at(0.5, -0.5)];
        let blob = trino_asset_pipeline::collision::to_tcol(&points, &[[0, 1, 2], [0, 2, 3]]);
        let path = trino_scene::collision_blob_path(name);
        let id = trino_core::asset_id(&path);
        self.project.collision.insert(id, blob.unwrap());
    }

    pub fn resolve(&mut self) {
        self.lib.model_bounds = self.project.model_bounds();
        self.resolved = trino_scene::resolve(&self.scene, &self.lib, 0.0);
    }

    pub fn input<'a>(&'a self, selected: &'a [usize], extra: &'a [Vec<usize>]) -> ViewInput<'a> {
        ViewInput {
            scene: &self.scene,
            kept: &[],
            resolved: &self.resolved,
            products: None,
            project: &self.project,
            selected: Some(selected),
            extra,
            index: &self.index,
            content: Default::default(),
            doors: &NO_DOORS,
            scene_rev: 0,
            rev: 1,
            animate: false,
            lod_preview: None,
            budgets: None,
            tmem: None,
            water: (0.0, &[]),
            audio: None,
            quality: None,
            memory: None,
            stereo_preview: false,
            kit: None,
            ships: crate::budget::Ships {
                n64: false,
                n3ds: false,
                web: false,
            },
            scene_path: std::path::Path::new(""),
            physics_cells: u64::MAX,
            props_schema: self.lib.props_schema.as_ref(),
            lib: &self.lib,
            particles: &NO_EFFECTS,
            effects: false,
            prefab: false,
            variant: false,
            open_at: Vec::new(),
            sel_rev: 0,
            posed: false,
            access: (&self.palettes, Default::default()),
            captions: None,
        }
    }

    fn at(&self, path: &[usize]) -> Vec3 {
        ops::world_position(&self.scene, path).unwrap()
    }

    /// Drag with `tools` from `from` to `to`, and put the result in the
    /// scene. The handle taken.
    fn drag(
        &mut self,
        tools: &mut Tools,
        held: &Held,
        selected: &[usize],
        proj: &Proj,
        from: Pos2,
        to: Pos2,
    ) -> Handle {
        let input = self.input(selected, &[]);
        let gizmo = tools.gizmo(GizmoMode::Translate, proj, &input).unwrap();
        let mode = GizmoMode::Translate;
        let taken = tools
            .over(&gizmo, mode, proj, &input, from, held)
            .expect("a handle under the mouse");
        assert!(tools.begin(&gizmo, mode, taken, proj, &input, from));
        let edits = tools.drag(proj, &input, to, held).unwrap();
        tools.end();
        for (path, t) in edits {
            self.scene.get_mut(&path).unwrap().transform = t;
        }
        self.resolve();
        taken.0
    }
}

pub(super) fn view(eye: Vec3, target: Vec3) -> Proj {
    let cam = Camera3 {
        eye,
        target,
        fov_y: 1.0,
        ..Camera3::DEFAULT
    };
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    Proj::new(&cam, (800, 600), rect)
}

/// The six views along an axis from `dist` metres, parallel and in
/// perspective: which axis, and the view.
pub(super) fn axis_views(target: Vec3, dist: f32) -> Vec<(usize, Proj)> {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let views = [true, false].map(|ortho| {
        (0..6).map(move |side| {
            let mut cam = OrbitCam::default();
            (cam.yaw, cam.pitch) = axis_view(side, 0.6);
            (cam.target, cam.dist, cam.ortho) = (target, dist, ortho);
            (side % 3, Proj::new(&cam.camera(), (800, 600), rect))
        })
    });
    views.into_iter().flatten().collect()
}

fn vertex() -> Held {
    Held {
        vertex: true,
        ..Held::default()
    }
}

fn surface() -> Held {
    Held {
        surface: true,
        ..Held::default()
    }
}

/// The corner of one box under the mouse goes onto the corner of another,
/// to the last digit, whatever the steps say, and the rotation stays.
#[test]
fn a_vertex_lands_on_a_vertex_of_another_model() {
    let mut a = drawn("a", "box", [0.0, 0.5, 0.0]);
    a.transform.rot = [0.0, 30.0, 0.0];
    let mut w = World::new(vec![a, drawn("b", "box", [3.0, 0.5, 1.0])]);
    let proj = view(Vec3::new(2.0, 4.0, -8.0), Vec3::new(1.5, 0.5, 0.0));
    let corner = |w: &World, i: usize, c: [f32; 3]| {
        let m = ops::world_matrix(&w.scene, &[i]).unwrap();
        m.transform_point(Vec3::new(c[0], c[1], c[2]))
    };
    let (from, to) = ([0.5, 0.5, -0.5], [-0.5, 0.5, -0.5]);
    let (own, other) = (corner(&w, 0, from), corner(&w, 1, to));
    let px = |p: Vec3| proj.project(p).unwrap();
    let held = Held {
        snap: Snap {
            on: true,
            ..Snap::default()
        },
        ..vertex()
    };
    let mut tools = Tools::default();
    // (A few pixels off either corner.)
    let (press, drop) = (px(own) + Vec2::new(4.0, 2.0), px(other) - Vec2::splat(5.0));
    let taken = w.drag(&mut tools, &held, &[0], &proj, press, drop);
    assert_eq!(taken, Handle::Vertex);
    assert!(near(corner(&w, 0, from), other));
    assert_eq!(w.scene.entities[0].transform.rot, [0.0, 30.0, 0.0]);

    // Far from any vertex it follows the mouse, by steps.
    let mut w = World::new(vec![drawn("a", "box", [0.0, 0.5, 0.0])]);
    let own = corner(&w, 0, from);
    let front = view(Vec3::new(0.5, 1.0, -9.5), Vec3::new(0.5, 1.0, 0.0));
    let px = |p: Vec3| front.project(p).unwrap();
    let to = px(own + Vec3::new(1.1, 0.6, 0.0));
    w.drag(&mut tools, &held, &[0], &front, px(own), to);
    assert_eq!(w.scene.entities[0].transform.pos, [1.0, 1.0, 0.0]);
}

/// Of two corners under one pixel, the one in front.
#[test]
fn the_vertex_in_front_is_the_one_meant() {
    let entities = [[0.0; 3], [3.0, 0.0, 0.0]].map(|p| drawn("e", "box", p));
    let w = World::new(entities.to_vec());
    // Along the edge: its far end is right behind the near one.
    let proj = view(Vec3::new(0.5, 0.5, -40.0), Vec3::new(0.5, 0.5, 0.0));
    let mouse = proj.project(Vec3::new(0.5, 0.5, -0.5)).unwrap();
    let input = w.input(&[0], &[]);
    let mut tools = Tools::default();
    let gizmo = tools.gizmo(GizmoMode::Translate, &proj, &input).unwrap();
    let mode = GizmoMode::Translate;
    let hit = tools.over(&gizmo, mode, &proj, &input, mouse, &vertex());
    assert_eq!(hit, Some((Handle::Vertex, Some(Vec3::new(0.5, 0.5, -0.5)))));
    // The other tools have their own handles.
    let hit = tools.over(&gizmo, GizmoMode::Rotate, &proj, &input, mouse, &vertex());
    assert!(hit.is_none_or(|h| h.0 != Handle::Vertex));
}

/// The middle of the Move tool over a floor, a wall and a ceiling: the box
/// stands off each by half its size, on the side the eye is on.
#[test]
fn a_surface_drag_rests_on_floors_walls_and_ceilings() {
    let size = |pos: [f32; 3], scale: [f32; 3]| {
        let mut e = drawn("room", "box", pos);
        e.transform.scale = scale;
        e
    };
    let room = [
        size([0.0, -0.5, 0.0], [10.0, 1.0, 10.0]),
        size([0.0, 2.5, 5.5], [10.0, 5.0, 1.0]),
        size([0.0, 5.5, 0.0], [10.0, 1.0, 10.0]),
    ];
    let proj = view(Vec3::new(0.0, 2.5, -9.0), Vec3::new(0.0, 2.5, 0.0));
    let start = [0.0, 1.0, 0.0];
    for (on, normal) in [
        (Vec3::new(2.0, 0.0, 1.0), UP),
        (Vec3::new(-2.0, 2.0, 5.0), Vec3::new(0.0, 0.0, -1.0)),
        (Vec3::new(1.0, 5.0, 2.0), -UP),
    ] {
        for align in [false, true] {
            let mut all = vec![drawn("prop", "box", start)];
            all[0].transform.scale = [1.0, 2.0, 1.0];
            all.extend(room.clone());
            let mut w = World::new(all);
            let mut tools = Tools {
                align,
                ..Tools::default()
            };
            let from = proj.project(w.at(&[0])).unwrap();
            let to = proj.project(on).unwrap();
            let taken = w.drag(&mut tools, &surface(), &[0], &proj, from, to);
            assert_eq!(taken, Handle::Free);
            // Its own up is two metres tall: aligned, it stands on it.
            let flat = normal.y == 0.0;
            let half = if flat && !align { 0.5 } else { 1.0 };
            assert!(near(w.at(&[0]), on + normal * half), "{normal:?} {align}");
            let f = Frame::of(&w.scene, &[0]).unwrap();
            let up = if align { normal } else { UP };
            assert!(near(f.axes[1], up), "{normal:?} {align}");
        }
    }
}

/// On a slope it touches with its lowest edge, or lies flat on it.
#[test]
fn a_surface_drag_touches_a_slope_without_sinking_in() {
    let proj = view(Vec3::new(3.0, 16.0, -3.0), Vec3::ZERO);
    let ramp = |rot: f32| {
        let mut e = drawn("ramp", "ramp", [0.0, 0.0, 0.0]);
        e.transform.scale = [6.0; 3];
        e.transform.rot = [0.0, rot, 0.0];
        e
    };
    for rot in [0.0, 90.0, 180.0] {
        for align in [false, true] {
            let mut w = World::new(vec![drawn("prop", "box", [0.0, 6.0, 0.0]), ramp(rot)]);
            // Where the slope is, by its own two ends.
            let m = ops::world_matrix(&w.scene, &[1]).unwrap();
            let slope =
                |x: f32, along: f32| m.transform_point(Vec3::new(x, along - 0.5, along - 0.5));
            let on = slope(0.1, 0.55);
            let n = (slope(0.0, 1.0) - slope(0.0, 0.0)).cross(slope(1.0, 0.0) - slope(0.0, 0.0));
            let n = if n.y < 0.0 { -n } else { n }.normalized();
            let mut tools = Tools {
                align,
                ..Tools::default()
            };
            let from = proj.project(w.at(&[0])).unwrap();
            let to = proj.project(on).unwrap();
            w.drag(&mut tools, &surface(), &[0], &proj, from, to);
            let m = ops::world_matrix(&w.scene, &[0]).unwrap();
            let low = (0..8)
                .map(|i| {
                    let c = |b: usize| if i & b == 0 { -0.5 } else { 0.5 };
                    let p = m.transform_point(Vec3::new(c(1), c(2), c(4)));
                    (p - on).dot(n)
                })
                .fold(f32::MAX, f32::min);
            assert!(low.abs() < 4e-3, "{rot} {align}: {low}");
            let f = Frame::of(&w.scene, &[0]).unwrap();
            assert!(near(f.axes[1], if align { n } else { UP }), "{rot} {align}");
        }
    }
}

/// With snapping, along the surface by steps, and still on it.
#[test]
fn a_surface_drag_keeps_the_steps() {
    let mut floor = drawn("floor", "plane", [0.0; 3]);
    floor.transform.scale = [20.0; 3];
    floor.transform.rot = [0.0, 0.0, 10.0];
    let mut w = World::new(vec![drawn("prop", "box", [0.13, 3.0, 0.07]), floor]);
    let proj = view(Vec3::new(0.0, 9.0, -9.0), Vec3::ZERO);
    let grid = Held {
        snap: Snap {
            on: true,
            steps: Steps {
                length: 0.5,
                grid: true,
                ..Steps::default()
            },
        },
        ..surface()
    };
    // (As it is drawn: the raster's sine.)
    let m = ops::world_matrix(&w.scene, &[1]).unwrap();
    let along = m.transform_dir(Vec3::new(1.0, 0.0, 0.0));
    let slope = along.y / along.x;
    let from = proj.project(w.at(&[0])).unwrap();
    let to = Vec3::new(1.4, 1.4 * slope, -0.8);
    let mut tools = Tools::default();
    w.drag(
        &mut tools,
        &grid,
        &[0],
        &proj,
        from,
        proj.project(to).unwrap(),
    );
    let p = w.at(&[0]);
    for v in [p.x, p.z] {
        assert!((v * 2.0 - (v * 2.0).round()).abs() < 1e-4, "{p:?}");
    }
    // The box's lowest corner is on the plane y = slope · x.
    let low = p + Vec3::new(0.5, -0.5, 0.0);
    assert!((low.y - low.x * slope).abs() < 2e-3, "{p:?}");
}

/// Colliders count where there is no model, and alone in the colliders-only
/// view; triggers never do; over nothing the ground, and over the sky it
/// stays where it was.
#[test]
fn what_a_drag_lands_on() {
    let solid = |shape, trigger| {
        Some(ColliderComponent {
            shape,
            trigger,
            ..Default::default()
        })
    };
    let cube = |s: f32| ShapeDef::Box { size: [s; 3] };
    let mut post = Entity::new("post").at([3.0, 1.0, 0.0]);
    post.collider = solid(cube(2.0), false);
    let mut coin = Entity::new("coin").at([-3.0, 1.0, 0.0]);
    coin.collider = solid(cube(2.0), true);
    // A small model in a big collider.
    let mut tree = drawn("tree", "box", [0.0, 0.5, 4.0]);
    tree.collider = solid(cube(3.0), false);
    // A baked collision mesh, and one that is a trigger.
    let mesh = || ShapeDef::Mesh("models/box".into());
    let mut deck = Entity::new("deck").at([6.0, 1.0, 0.0]);
    deck.collider = solid(mesh(), false);
    let mut gate = Entity::new("gate").at([-6.0, 1.0, 0.0]);
    gate.collider = solid(mesh(), true);
    let prop = drawn("prop", "box", [0.0, 0.5, -3.0]);
    let all = vec![prop, post, coin, tree, deck, gate];
    let proj = view(Vec3::new(0.0, 12.0, -12.0), Vec3::ZERO);
    let lands = |look: Look, over: Vec3| {
        let mut w = World::new(all.clone());
        w.collision("models/box");
        let mut tools = Tools {
            look,
            ..Tools::default()
        };
        let from = proj.project(w.at(&[0])).unwrap();
        let to = proj.project(over).unwrap();
        w.drag(&mut tools, &surface(), &[0], &proj, from, to);
        w.at(&[0]) - Vec3::new(0.0, 0.5, 0.0)
    };
    let shaded = |over| lands(Look::Shaded, over);
    let top = Vec3::new(3.0, 2.0, 0.0);
    assert!(near(shaded(top), top), "a collider with no model");
    let ground = Vec3::new(-3.0, 0.0, 0.0);
    assert!(near(shaded(ground), ground), "not the trigger over it");
    let deck = Vec3::new(6.1, 1.25, 0.2);
    assert!(near(shaded(deck), deck), "a collision mesh");
    let ground = Vec3::new(-6.7, 0.0, 1.4);
    assert!(near(shaded(ground), ground), "nor through that one");
    let tree = Vec3::new(0.0, 1.0, 4.0);
    assert!(near(shaded(tree), tree), "its model, not its collider");
    let around = Vec3::new(0.0, 2.0, 4.0);
    assert!(near(lands(Look::Colliders, around), around));

    // The sky: from low down, over the horizon.
    let mut w = World::new(vec![drawn("prop", "box", [0.0, 0.5, 0.0])]);
    let proj = view(Vec3::new(0.0, 1.0, -8.0), Vec3::new(0.0, 1.0, 0.0));
    let from = proj.project(w.at(&[0])).unwrap();
    let mut tools = Tools::default();
    w.drag(
        &mut tools,
        &surface(),
        &[0],
        &proj,
        from,
        Pos2::new(300.0, 20.0),
    );
    assert_eq!(w.scene.entities[0].transform.pos, [0.0, 0.5, 0.0]);
}

/// The back of a face is nothing, unless both its sides show; a mirrored
/// model has its faces where they are drawn.
#[test]
fn faces_count_from_the_side_that_shows() {
    let sheet = |scale: [f32; 3], rot: [f32; 3]| {
        let mut e = drawn("sheet", "plane", [0.0, 2.0, 0.0]);
        (e.transform.scale, e.transform.rot) = (scale, rot);
        e
    };
    let proj = view(Vec3::new(0.0, 12.0, -6.0), Vec3::ZERO);
    for (scale, rot, height) in [
        ([4.0, 1.0, 4.0], [0.0; 3], 2.0),
        ([-4.0, 1.0, 4.0], [0.0; 3], 2.0),
        ([4.0, 1.0, 4.0], [180.0, 0.0, 0.0], 0.0),
    ] {
        let prop = drawn("prop", "box", [3.5, 0.5, 0.0]);
        let mut w = World::new(vec![prop, sheet(scale, rot)]);
        let from = proj.project(w.at(&[0])).unwrap();
        let to = proj.project(Vec3::new(0.3, 2.0, 0.2)).unwrap();
        let mut tools = Tools::default();
        w.drag(&mut tools, &surface(), &[0], &proj, from, to);
        let y = w.scene.entities[0].transform.pos[1];
        assert!((y - 0.5 - height).abs() < 2e-3, "{scale:?} {rot:?}: {y}");
    }
}

/// The pivot at the center is the middle of what the selection draws, its
/// children and an empty entity's place included.
#[test]
fn the_center_is_the_middle_of_what_is_drawn() {
    let mut a = drawn("a", "box", [0.0; 3]);
    a.children.push(drawn("kid", "box", [0.0, 4.0, 0.0]));
    let w = World::new(vec![a, Entity::new("empty").at([6.5, 0.0, 0.0])]);
    let proj = view(Vec3::new(0.0, 2.0, -20.0), Vec3::ZERO);
    let extra = [vec![1]];
    let input = w.input(&[0], &extra);
    let mut tools = Tools::default();
    let origin = |t: &mut Tools| t.gizmo(GizmoMode::Translate, &proj, &input).unwrap().origin;
    assert_eq!(origin(&mut tools), Vec3::ZERO);
    assert_eq!(tools.work, Work::default(), "nothing to work out");
    tools.pivot = Pivot::Center;
    for _ in 0..3 {
        assert_eq!(origin(&mut tools), Vec3::new(3.0, 2.0, 0.0));
    }
    let once = w.resolved.items.len();
    assert_eq!(tools.work.gathered, once, "once per change of the scene");
    // What only plays draws the view again, and is no change of it.
    let mut input = input;
    let center = |t: &mut Tools, i: &ViewInput| t.gizmo(GizmoMode::Rotate, &proj, i).unwrap();
    for rev in 2..5 {
        input.rev = rev;
        center(&mut tools, &input);
    }
    assert_eq!(tools.work.gathered, once);
    input.scene_rev += 1;
    center(&mut tools, &input);
    assert_eq!(tools.work.gathered, 2 * once);
}

/// The center is that of what is selected now: another selection of the same
/// scene, or the same with one more.
#[test]
fn the_center_follows_the_selection() {
    let w = World::new(vec![
        drawn("a", "box", [0.0; 3]),
        drawn("b", "box", [4.0, 0.0, 0.0]),
        drawn("c", "box", [8.0, 0.0, 0.0]),
    ]);
    let proj = view(Vec3::new(0.0, 2.0, -20.0), Vec3::ZERO);
    let mut tools = Tools {
        pivot: Pivot::Center,
        ..Default::default()
    };
    let mut center = |active: usize, extra: &[Vec<usize>]| {
        let path = [active];
        let g = tools.gizmo(GizmoMode::Translate, &proj, &w.input(&path, extra));
        g.unwrap().origin.x
    };
    assert_eq!(center(0, &[]), 0.0);
    assert_eq!(center(1, &[]), 4.0);
    assert_eq!(center(1, &[vec![0]]), 2.0);
    assert_eq!(center(1, &[vec![0], vec![2]]), 4.0);
    assert_eq!(center(1, &[vec![2]]), 6.0);
}

/// The space decides the gizmo's axes.
#[test]
fn the_gizmo_follows_the_space() {
    let mut a = drawn("a", "box", [0.0; 3]);
    a.transform.rot = [0.0, 90.0, 0.0];
    let w = World::new(vec![a]);
    let proj = view(Vec3::new(0.0, 2.0, -20.0), Vec3::ZERO);
    let input = w.input(&[0], &[]);
    let mut tools = Tools::default();
    let x = |t: &mut Tools| -> Gizmo { t.gizmo(GizmoMode::Translate, &proj, &input).unwrap() };
    assert_eq!(x(&mut tools).frame, Frame::WORLD);
    // A scale is along the entity's own, whatever the space.
    let own = Vec3::new(0.0, 0.0, -1.0);
    let scale = tools.gizmo(GizmoMode::Scale, &proj, &input).unwrap();
    assert!(near(scale.frame.axes[0], own));
    tools.space = Space::Local;
    assert!(near(x(&mut tools).frame.axes[0], own));
}

/// Turned 45 degrees, the red handle of the Scale tool is its own X: one
/// number changes, in the world's space too.
#[test]
fn the_scale_tool_changes_one_number() {
    let mut a = drawn("a", "box", [0.0; 3]);
    a.transform.rot = [0.0, 45.0, 0.0];
    let w = World::new(vec![a]);
    let proj = view(Vec3::new(0.0, 6.0, -12.0), Vec3::ZERO);
    let input = w.input(&[0], &[]);
    let mut tools = Tools::default();
    let g = tools.gizmo(GizmoMode::Scale, &proj, &input).unwrap();
    let along = |k: f32| {
        proj.project(g.origin + g.frame.axes[0] * (g.len * k))
            .unwrap()
    };
    let held = Held::default();
    let mode = GizmoMode::Scale;
    let taken = tools.over(&g, mode, &proj, &input, along(0.5), &held);
    let taken = taken.expect("the red handle");
    assert_eq!(taken.0, Handle::Axis(0));
    assert!(tools.begin(&g, mode, taken, &proj, &input, along(0.5)));
    let t = tools.drag(&proj, &input, along(1.0), &held).unwrap()[0].1;
    assert!((t.scale[0] - 1.5).abs() < 1e-3, "{:?}", t.scale);
    assert_eq!((t.scale[1], t.scale[2], t.pos), (1.0, 1.0, [0.0; 3]));
}

/// A drag goes on while the scene is as it left it, and ends with the
/// entities it took: a path is only a place.
#[test]
fn a_drag_ends_when_its_entities_change() {
    let names = ["a", "b", "c"];
    let mut w = World::new(names.map(|n| drawn(n, "box", [0.0; 3])).to_vec());
    let proj = view(Vec3::new(0.0, 2.0, -20.0), Vec3::ZERO);
    let extra = [vec![1]];
    let (mode, held) = (GizmoMode::Translate, Held::default());
    // Two entities taken, moved once, and the scene as the app has it then.
    let begun = |w: &mut World| {
        w.scene.entities = names.map(|n| drawn(n, "box", [0.0; 3])).to_vec();
        w.resolve();
        let mut tools = Tools::default();
        let input = w.input(&[0], &extra);
        let g = tools.gizmo(mode, &proj, &input).unwrap();
        let from = proj
            .project(g.origin + Vec3::new(0.0, g.len * 0.8, 0.0))
            .unwrap();
        let taken = tools.over(&g, mode, &proj, &input, from, &held).unwrap();
        assert!(tools.begin(&g, mode, taken, &proj, &input, from));
        tools.check(&input);
        assert!(tools.dragging(), "nothing moved yet");
        let to = from - Vec2::new(0.0, 60.0);
        let edits = tools.drag(&proj, &input, to, &held).unwrap();
        for (path, t) in edits {
            w.scene.get_mut(&path).unwrap().transform = t;
        }
        w.resolve();
        tools.check(&w.input(&[0], &extra));
        assert!(tools.dragging(), "its own move");
        tools
    };
    // Something else of the scene is nothing to it.
    let mut tools = begun(&mut w);
    w.scene.entities[2].transform.pos = [5.0; 3];
    w.scene.entities.push(Entity::new("d"));
    tools.check(&w.input(&[0], &extra));
    assert!(tools.dragging());
    type Change = fn(&mut World);
    let changes: [(&str, Change); 5] = [
        ("deleted", |w| drop(w.scene.entities.remove(0))),
        // (Both are where the drag left them, one in the other's place.)
        ("reordered", |w| w.scene.entities.swap(0, 1)),
        ("undone", |w| w.scene.entities[1].transform.pos = [0.0; 3]),
        ("turned", |w| w.scene.entities[0].transform.rot[1] = 1.0),
        ("all gone", |w| w.scene.entities.clear()),
    ];
    for (what, change) in changes {
        let mut tools = begun(&mut w);
        change(&mut w);
        tools.check(&w.input(&[0], &extra));
        assert!(!tools.dragging(), "{what}");
        let at = Pos2::new(100.0, 100.0);
        assert_eq!(tools.drag(&proj, &w.input(&[0], &extra), at, &held), None);
    }
    // Another selection, another active one, another file.
    let other = [vec![2]];
    let first = [vec![0]];
    for (active, more) in [(0, &[][..]), (0, &other[..]), (1, &first[..])] {
        let mut tools = begun(&mut w);
        tools.check(&w.input(&[active], more));
        assert!(!tools.dragging(), "{active} {more:?}");
    }
    let mut tools = begun(&mut w);
    let mut input = w.input(&[0], &extra);
    input.scene_path = std::path::Path::new("scenes/another.scene.ron");
    tools.check(&input);
    assert!(!tools.dragging());
    // Cancelled, everything is what it was.
    let mut tools = begun(&mut w);
    let was = tools.cancel().unwrap();
    assert!(!tools.dragging() && tools.cancel().is_none());
    assert_eq!(was.len(), 2);
    assert!(
        was.iter()
            .all(|(_, t)| *t == trino_scene::Transform::default())
    );
}

/// A vertex behind a wall is not what the mouse means, until everything is
/// seen through; one beside the wall is.
#[test]
fn a_hidden_vertex_is_not_meant() {
    let mut wall = drawn("wall", "box", [0.0; 3]);
    wall.transform.scale = [6.0, 6.0, 0.2];
    let behind = [
        drawn("in", "box", [0.0, 0.0, 3.0]),
        drawn("out", "box", [4.5, 0.0, 3.0]),
    ];
    let mut all = vec![drawn("a", "box", [-6.0, 0.0, 0.0]), wall];
    all.extend(behind);
    let w = World::new(all);
    let proj = view(Vec3::new(0.0, 0.0, -20.0), Vec3::ZERO);
    let input = w.input(&[0], &[]);
    let (hidden, seen) = (Vec3::new(0.5, 0.5, 2.5), Vec3::new(5.0, 0.5, 2.5));
    // The far corner of a box is behind its own front.
    let back = Vec3::new(5.0, 0.5, 3.5);
    let lands = |look: Look, on: Vec3| {
        let mut tools = Tools {
            look,
            ..Tools::default()
        };
        let mode = GizmoMode::Translate;
        let g = tools.gizmo(mode, &proj, &input).unwrap();
        let from = proj.project(Vec3::new(-5.5, 0.5, -0.5)).unwrap();
        let taken = tools
            .over(&g, mode, &proj, &input, from, &vertex())
            .unwrap();
        assert!(tools.begin(&g, mode, taken, &proj, &input, from));
        let to = proj.project(on).unwrap();
        tools.drag(&proj, &input, to, &vertex()).unwrap();
        tools.drag.as_ref().unwrap().mark.map(|m| m.0)
    };
    assert_eq!(lands(Look::Shaded, hidden), None);
    assert_eq!(lands(Look::Wireframe, hidden), Some(hidden));
    assert_eq!(lands(Look::Shaded, seen), Some(seen));
    assert_ne!(lands(Look::Shaded, back), Some(back));
    assert_eq!(lands(Look::Wireframe, back), Some(back));
}

/// One whose parent, or its parent's, is moved meanwhile has the numbers the
/// drag left it, and is somewhere else: the drag is over. A parent that only
/// changes its name, or what it draws, is nothing to it.
#[test]
fn a_drag_ends_when_a_parent_moves() {
    let proj = view(Vec3::new(0.0, 2.0, -20.0), Vec3::ZERO);
    let (mode, held) = (GizmoMode::Translate, Held::default());
    let path = [0, 0, 0];
    type Change = fn(&mut Entity);
    let changes: [(&str, Change, bool); 5] = [
        ("moved", |e| e.transform.pos[0] = 1.0, false),
        ("turned", |e| e.transform.set_rot([0.0, 20.0, 0.0]), false),
        ("stretched", |e| e.transform.scale = [2.0; 3], false),
        ("renamed", |e| e.name = "other".into(), true),
        ("not drawn", |e| e.model = None, true),
    ];
    for (what, change, goes_on) in changes {
        for above in 1..=2 {
            let mut parent = drawn("parent", "box", [0.0; 3]);
            parent.children = vec![drawn("kid", "box", [0.5, 0.0, 0.0])];
            let mut top = drawn("top", "box", [0.0; 3]);
            top.children = vec![parent];
            let mut w = World::new(vec![top]);
            let mut tools = Tools::default();
            let input = w.input(&path, &[]);
            let g = tools.gizmo(mode, &proj, &input).unwrap();
            let up = g.origin + Vec3::new(0.0, g.len * 0.8, 0.0);
            let from = proj.project(up).unwrap();
            let taken = tools.over(&g, mode, &proj, &input, from, &held).unwrap();
            assert!(tools.begin(&g, mode, taken, &proj, &input, from));
            let to = from - Vec2::new(0.0, 60.0);
            for (path, t) in tools.drag(&proj, &input, to, &held).unwrap() {
                w.scene.get_mut(&path).unwrap().transform = t;
            }
            w.resolve();
            tools.check(&w.input(&path, &[]));
            assert!(tools.dragging(), "its own move");
            change(w.scene.get_mut(&path[..above]).unwrap());
            w.resolve();
            tools.check(&w.input(&path, &[]));
            assert_eq!(tools.dragging(), goes_on, "{what}, {above} from the top");
        }
    }
}

/// Take the first entity by its vertex at `own`, holding V, to where `mouse`
/// is: the vertex it lands on, and how many it looked for behind surfaces.
fn landing(w: &World, look: Look, proj: &Proj, own: Vec3, mouse: Pos2) -> (Option<Vec3>, usize) {
    let mut tools = Tools {
        look,
        ..Tools::default()
    };
    let (mode, input) = (GizmoMode::Translate, w.input(&[0], &[]));
    let g = tools.gizmo(mode, proj, &input).unwrap();
    let from = proj.project(own).unwrap();
    let taken = tools.over(&g, mode, proj, &input, from, &vertex());
    assert!(tools.begin(&g, mode, taken.unwrap(), proj, &input, from));
    let before = tools.work.looks;
    tools.drag(proj, &input, mouse, &vertex());
    let mark = tools.drag.as_ref().unwrap().mark;
    (mark.map(|m| m.0), tools.work.looks - before)
}

fn lands(w: &World, look: Look, proj: &Proj, own: Vec3, mouse: Pos2) -> Option<Vec3> {
    landing(w, look, proj, own, mouse).0
}

/// Only what the view draws opaque hides a vertex: not a collider with
/// nothing to see, nor what lets the light through, in any of the ways
/// there are. In the colliders-only view the colliders do.
#[test]
fn what_is_seen_through_hides_no_vertex() {
    use trino_core::{Blend, Color, DrawFlags, SpriteId, Water};
    let proj = view(Vec3::new(0.0, 0.0, -20.0), Vec3::ZERO);
    let (own, on) = (Vec3::new(-5.5, 0.5, -0.5), Vec3::new(0.5, 0.5, 2.5));
    let mouse = proj.project(on).unwrap();
    let solid = || ColliderComponent {
        shape: ShapeDef::Box { size: [1.0; 3] },
        ..Default::default()
    };
    let scene = |in_front: Entity| {
        let mut wall = in_front;
        wall.transform.scale = [6.0, 6.0, 0.2];
        let mut all = vec![
            drawn("a", "box", [-6.0, 0.0, 0.0]),
            wall,
            drawn("in", "box", [0.0, 0.0, 3.0]),
        ];
        for e in [0, 2] {
            all[e].collider = Some(solid());
        }
        World::new(all)
    };
    // A collider alone.
    let mut only = Entity::new("wall");
    only.collider = Some(solid());
    let w = scene(only);
    assert_eq!(lands(&w, Look::Shaded, &proj, own, mouse), Some(on));
    assert_eq!(lands(&w, Look::Colliders, &proj, own, mouse), None);
    // A model, drawn in every way.
    type How = fn(&mut trino_core::ModelParams);
    let sprite = |alpha: u8| SpriteId(u32::from(alpha));
    let ways: [(&str, How, bool); 9] = [
        ("opaque", |_| {}, false),
        ("tinted", |p| p.tint = Color::rgb(9, 9, 9), false),
        ("alpha", |p| p.tint = Color::rgba(255, 255, 255, 254), true),
        ("marked", |p| p.flags = DrawFlags::BLEND, true),
        ("added", |p| p.blend = Blend::Add, true),
        ("multiplied", |p| p.blend = Blend::Multiply, true),
        ("water", |p| p.water = Some(Water::DEFAULT), true),
        ("a texture", |p| p.texture = Some(SpriteId(255)), false),
        ("a cut texture", |p| p.texture = Some(SpriteId(0)), true),
    ];
    let mut w = scene(drawn("wall", "box", [0.0; 3]));
    for alpha in [0, 255] {
        let id = sprite(alpha).0;
        let mut rgba = vec![255; 16];
        rgba[7] = alpha;
        w.project.sprites.insert(
            format!("sprites/{id}"),
            crate::project::SpriteAsset {
                logical: format!("sprites/{id}"),
                id,
                width: 2,
                height: 2,
                rgba,
                preview_3ds: None,
                graded: None,
                compressed: None,
                mipmaps: false,
                mip_alpha: Default::default(),
                kind: Default::default(),
                thumb: None,
            },
        );
    }
    for (what, how, through) in ways {
        w.resolve();
        let item = w.resolved.items.iter_mut().find(|i| i.owner == [1]);
        how(&mut item.unwrap().params);
        let on = through.then_some(on);
        assert_eq!(lands(&w, Look::Shaded, &proj, own, mouse), on, "{what}");
    }
}

/// Of a model of two materials, the one that lets the light through hides
/// nothing and the other does; so does one whose own colors have alpha.
#[test]
fn a_pane_of_a_model_hides_nothing() {
    use trino_asset_pipeline::model::{MeshData, SubmeshData};
    use trino_core::{Color, SubmeshSurface};
    let proj = view(Vec3::new(0.0, 0.0, -20.0), Vec3::ZERO);
    // Two squares side by side, left and right of x = 0.
    let pane = |alpha: [u8; 2], split: bool| {
        let mut m = MeshData::default();
        for (k, x) in [-3.0, 0.0].into_iter().enumerate() {
            let first = m.positions.len() as u32;
            for (dx, y) in [(0.0, -3.0), (0.0, 3.0), (3.0, 3.0), (3.0, -3.0)] {
                m.positions.push([x + dx, y, 0.0]);
                m.normals.push([0.0, 0.0, -1.0]);
                m.colors.push([255, 255, 255, alpha[k]]);
            }
            m.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
            if split {
                m.submeshes.push(SubmeshData {
                    first_index: first / 4 * 6,
                    index_count: 6,
                    texture: None,
                    material: k as u32,
                    name: None,
                });
            }
        }
        let mut a = asset("pane", primitive::Shape::Box { size: [6.0; 3] });
        a.tmdl = m.encode().unwrap().into();
        a
    };
    let world = |a: ModelAsset, surfaces: &[u8]| {
        let mut w = World::new(vec![
            drawn("a", "box", [-6.0, 0.0, 0.0]),
            drawn("pane", "pane", [0.0; 3]),
            drawn("left", "box", [-1.5, 0.0, 3.0]),
            drawn("right", "box", [1.5, 0.0, 3.0]),
        ]);
        w.project.models.insert(a.logical.clone(), a);
        w.resolve();
        let item = w.resolved.items.iter_mut().find(|i| i.owner == [1]);
        let item = item.unwrap();
        // (Whichever way its two triangles turn.)
        item.params.double_sided = true;
        item.surfaces = surfaces
            .iter()
            .map(|a| {
                let mut s = SubmeshSurface::of(&item.params);
                s.tint = Color::rgba(255, 255, 255, *a);
                s
            })
            .collect();
        w
    };
    let own = Vec3::new(-5.5, 0.5, -0.5);
    let (left, right) = (Vec3::new(-1.0, 0.5, 2.5), Vec3::new(1.0, 0.5, 2.5));
    let seen = |w: &World| {
        [left, right].map(|p| {
            let mouse = proj.project(p).unwrap();
            lands(w, Look::Shaded, &proj, own, mouse) == Some(p)
        })
    };
    assert_eq!(seen(&world(pane([255; 2], true), &[255, 255])), [false; 2]);
    assert_eq!(
        seen(&world(pane([255; 2], true), &[255, 90])),
        [false, true]
    );
    assert_eq!(
        seen(&world(pane([255; 2], true), &[90, 255])),
        [true, false]
    );
    assert_eq!(seen(&world(pane([255, 90], true), &[])), [false, true]);
    assert_eq!(seen(&world(pane([255, 90], false), &[])), [true; 2]);
}

/// The corners behind the one in front, nearer the mouse, do not use up what
/// a place of the mouse looks for: of a box they are three vertices each,
/// and of something finely made behind a plain panel there are hundreds.
#[test]
fn hidden_corners_do_not_use_the_looks_up() {
    use trino_asset_pipeline::model::MeshData;
    let own = Vec3::new(-5.5, 0.5, -0.5);
    // `behind` and a box in front of it, one mesh.
    let both = |behind: MeshData, z: f32| {
        let unit = Primitive {
            shape: primitive::Shape::Box { size: [1.0; 3] },
            ..Primitive::default()
        };
        let mut m = unit.build();
        let first = m.positions.len() as u32;
        let back = |p: [f32; 3]| [p[0], p[1], p[2] + z];
        m.positions.extend(behind.positions.into_iter().map(back));
        m.normals.extend(behind.normals);
        m.colors.extend(behind.colors);
        m.indices.extend(behind.indices.iter().map(|i| i + first));
        let mut a = asset("both", primitive::Shape::Box { size: [4.0; 3] });
        a.tmdl = m.encode().unwrap().into();
        let mut w = World::new(vec![
            drawn("a", "box", [-6.0, 0.0, 0.0]),
            drawn("both", "both", [0.0; 3]),
        ]);
        w.project.models.insert(a.logical.clone(), a);
        w.resolve();
        w
    };
    let shape = |shape, segments| {
        let p = Primitive {
            shape,
            segments,
            ..Primitive::default()
        };
        p.build()
    };
    let boxes = both(shape(primitive::Shape::Box { size: [1.0; 3] }, 8), 1.1);
    let fine = both(shape(primitive::Shape::Sphere { radius: 0.6 }, 48), 1.3);
    for (what, w) in [("a box", &boxes), ("a fine ball", &fine)] {
        for away in [12.0, 14.0, 16.0, 18.0] {
            let proj = view(Vec3::new(0.0, 0.0, -away), Vec3::ZERO);
            for (x, y) in [(0.5, 0.5), (-0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)] {
                let front = Vec3::new(x, y, -0.5);
                let px = proj.project(front).unwrap();
                let mid = proj.project(Vec3::ZERO).unwrap();
                let inside = Vec2::new((mid.x - px.x).signum(), (mid.y - px.y).signum());
                let mouse = px + inside * 3.0;
                let (on, looks) = landing(w, Look::Shaded, &proj, own, mouse);
                assert_eq!(on, Some(front), "{what}, {away} away, {x} {y}");
                // (Of two boxes four corners are there, twelve vertices.)
                let most = if what == "a box" { 4 } else { 16 };
                assert!(looks <= most, "{what}: {looks}");
            }
        }
    }
}

#[test]
fn a_sessions_steps_are_its_own_until_they_are_the_projects() {
    let half = Steps {
        length: 0.5,
        ..Steps::default()
    };
    let mut t = Tools::default();
    t.set_steps(half);
    assert_eq!((t.steps(), t.session), (half, Some(half)));
    // The project's file changes under it: the session keeps its own.
    t.read_project(Some("(version: 1, snap: (move: 2.0))"))
        .unwrap();
    assert_eq!((t.steps().length, t.project.length), (0.5, 2.0));
    // A broken file says so and changes nothing.
    assert!(
        t.read_project(Some("(version: 1, snap: (move: -1.0))"))
            .is_err()
    );
    assert_eq!(t.project.length, 2.0);
    // The same as the session's: there is one set again, and it follows.
    t.read_project(Some("(version: 1, snap: (move: 0.5))"))
        .unwrap();
    assert_eq!(t.session, None);
    t.read_project(None).unwrap();
    assert_eq!(t.steps(), Steps::default());
}

/// 10,000 entities of 2,000 models of 1,200 triangles, a hundred by a
/// hundred on the ground.
fn big() -> World {
    let mut w = World::new(Vec::new());
    let ball = Primitive {
        shape: primitive::Shape::Sphere { radius: 0.4 },
        segments: 36,
        ..Primitive::default()
    };
    let tmdl = ball.build().encode().unwrap();
    for i in 0..2000 {
        let mut a = asset(&format!("m{i}"), primitive::Shape::Box { size: [0.8; 3] });
        a.tmdl = tmdl.clone().into();
        w.project.models.insert(a.logical.clone(), a);
    }
    w.scene.entities = (0..10_000usize)
        .map(|i| {
            let at = [(i % 100) as f32 - 50.0, 0.4, (i / 100) as f32 - 50.0];
            drawn(&format!("e{i}"), &format!("m{}", i % 2000), at)
        })
        .collect();
    w.resolve();
    assert_eq!(w.resolved.items.len(), 10_000);
    w
}

/// Holding the mouse over things costs a box each, and the triangles or the
/// vertices of the few under it; the meshes read are those alone, dropped
/// with the drag. Without a drag, nothing.
#[test]
fn a_big_scene_is_searched_by_boxes_first() {
    let w = big();
    let proj = view(Vec3::new(0.0, 14.0, -20.0), Vec3::new(0.0, 0.0, 0.0));
    let one = Mesh::from_tmdl(&w.project.models["models/m0"].tmdl).unwrap();
    let (tris, verts) = (one.index_count / 3, one.vertex_count);
    assert!(tris > 1000, "{tris}");
    let path = [5050];
    let input = w.input(&path, &[]);
    let mut tools = Tools::default();
    let mode = GizmoMode::Translate;
    let gizmo = tools.gizmo(GizmoMode::Translate, &proj, &input).unwrap();
    let mid = proj.project(gizmo.origin).unwrap();
    for _ in 0..3 {
        tools.over(&gizmo, mode, &proj, &input, mid, &surface());
        tools.drag(&proj, &input, mid, &surface());
    }
    assert_eq!(tools.work, Work::default(), "no drag, no work");

    let taken = tools.over(&gizmo, mode, &proj, &input, mid, &surface());
    assert!(tools.begin(&gizmo, mode, taken.unwrap(), &proj, &input, mid));
    assert_eq!(tools.work.boxes, 0, "nor before it asks");
    let gathered = tools.work.gathered;
    const PLACES: usize = 20;
    for i in 0..PLACES {
        let mouse = mid + Vec2::new(i as f32 * 9.0, i as f32 * 5.0);
        tools.drag(&proj, &input, mouse, &surface()).unwrap();
    }
    let work = tools.work;
    assert_eq!(work.gathered - gathered, 10_000, "once a drag");
    assert_eq!(work.boxes, PLACES * 9_999);
    assert!(work.triangles <= PLACES * 4 * tris, "{work:?} of {tris}");
    assert!(tools.shapes.len() <= PLACES * 4, "{}", tools.shapes.len());
    tools.end();
    assert_eq!(tools.shapes.len(), 0);

    // By a vertex: the few whose box is within its reach.
    let held = vertex();
    let taken = tools.over(&gizmo, mode, &proj, &input, mid, &held).unwrap();
    assert_eq!(taken.0, Handle::Vertex);
    assert!(tools.begin(&gizmo, mode, taken, &proj, &input, mid));
    let before = tools.work;
    for i in 0..PLACES {
        let mouse = mid + Vec2::new(i as f32 * 9.0, i as f32 * 5.0);
        tools.drag(&proj, &input, mouse, &held).unwrap();
    }
    let looked = tools.work.vertices - before.vertices;
    assert!(looked <= PLACES * 12 * verts, "{looked} of {verts}");
    tools.end();

    // From low down the ray goes through a thousand of them: those in front
    // are read, not all.
    let proj = low();
    let taken = tools.over(&gizmo, mode, &proj, &input, mid, &held);
    let taken = taken.filter(|t| t.0 == Handle::Vertex);
    let own = Vec3::new(0.0, 0.8, 0.0);
    let taken = taken.unwrap_or((Handle::Vertex, Some(own)));
    let gizmo = tools.gizmo(mode, &proj, &input).unwrap();
    assert!(tools.begin(&gizmo, mode, taken, &proj, &input, mid));
    for i in 0..PLACES {
        let before = tools.work;
        let mouse = low_place(i * 10);
        tools.drag(&proj, &input, mouse, &held).unwrap();
        let (now, landed) = (tools.work, tools.drag.as_ref().unwrap().mark);
        let read = now.vertices - before.vertices;
        assert!(read <= 40_000, "{i}: {read} vertices");
        assert!(now.looks - before.looks <= 128, "{i}");
        assert!(landed.is_some(), "{i}: nothing found");
    }
}

/// Along the rows, a little over them: most boxes are one behind another.
fn low() -> Proj {
    view(Vec3::new(0.0, 1.2, -56.0), Vec3::new(0.0, 0.4, 0.0))
}

fn low_place(i: usize) -> Pos2 {
    Pos2::new(
        300.0 + (i % 20) as f32 * 10.0,
        290.0 + (i / 20) as f32 * 3.0,
    )
}

/// What a place of the mouse takes on that scene.
/// `cargo test --release -p trino-editor big_scene_drag_times -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn big_scene_drag_times() {
    let w = big();
    let above = view(Vec3::new(0.0, 14.0, -20.0), Vec3::new(0.0, 0.0, 0.0));
    let path = [5050];
    let input = w.input(&path, &[]);
    let mode = GizmoMode::Translate;
    for (name, held, proj) in [
        ("surface", surface(), above),
        ("vertex", vertex(), above),
        ("surface, low", surface(), low()),
        ("vertex, low", vertex(), low()),
    ] {
        let mut tools = Tools::default();
        let gizmo = tools.gizmo(GizmoMode::Translate, &proj, &input).unwrap();
        let mid = proj.project(gizmo.origin).unwrap();
        let own = if held.vertex {
            (Handle::Vertex, Some(gizmo.origin))
        } else {
            (Handle::Free, None)
        };
        tools.begin(&gizmo, mode, own, &proj, &input, mid);
        let started = std::time::Instant::now();
        tools.drag(&proj, &input, mid, &held);
        let first = started.elapsed();
        let mut worst = std::time::Duration::ZERO;
        let started = std::time::Instant::now();
        for i in 0..200 {
            let mouse = if name.ends_with("low") {
                low_place(i)
            } else {
                mid + Vec2::new((i % 20) as f32 * 9.0, (i / 20) as f32 * 9.0)
            };
            let one = std::time::Instant::now();
            tools.drag(&proj, &input, mouse, &held);
            worst = worst.max(one.elapsed());
        }
        let mean = started.elapsed() / 200;
        println!("{name}: first {first:?}, then {mean:?} a place, worst {worst:?}");
        println!("    {:?}", tools.work);
    }
}

/// The middle of the Move tool in the front view from 40 m: nothing along the
/// view, neither what the sums leave there nor a step of the grid.
#[test]
fn a_move_in_an_axis_view_keeps_the_depth() {
    let pos = [0.1, 0.2, 0.123_456_7];
    for (axis, proj) in axis_views(Vec3::ZERO, 40.0) {
        for grid in [false, true] {
            let mut w = World::new(vec![drawn("a", "box", pos)]);
            let steps = Steps {
                length: 0.5,
                grid,
                ..Steps::default()
            };
            let held = Held {
                snap: Snap { on: grid, steps },
                ..Held::default()
            };
            let mut tools = Tools::default();
            let from = proj.project(Vec3::new(pos[0], pos[1], pos[2])).unwrap();
            let input = w.input(&[0], &[]);
            let mode = GizmoMode::Translate;
            let g = tools.gizmo(mode, &proj, &input).unwrap();
            assert!(tools.begin(&g, mode, (Handle::Free, None), &proj, &input, from));
            let to = from + Vec2::new(110.0, 65.0);
            let edits = tools.drag(&proj, &input, to, &held).unwrap();
            w.scene.entities[0].transform = edits[0].1;
            let now = w.scene.entities[0].transform.pos;
            for k in 0..3 {
                let same = now[k].to_bits() == pos[k].to_bits();
                assert_eq!(same, k == axis, "{now:?} from {axis}, grid {grid}");
            }
        }
    }
}
