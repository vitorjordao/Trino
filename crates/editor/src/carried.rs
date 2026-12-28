//! The effects and the cameras of a scene's entities in the views (issue
//! #339, ADR 0107): the effects play, the Scene view looks through a camera,
//! and the selected one has a small picture of what it sees.

use std::path::PathBuf;

use eframe::egui::{Rect, Vec2};
use trino_asset_pipeline::particles::EffectPlayback;
use trino_core::{
    BillboardParams, Camera3, Caps, Color, Mat34, Material, ModelId, ModelParams, RenderTarget,
    Renderer, SceneCamera, SpriteId, SpriteParams, Transform3, Vec2 as TVec2, Vec3,
};
use trino_scene::{Resolved, Target};

use crate::gizmo::{OrbitCam, RenderCam};
use crate::index;
use crate::viewport::ViewInput;

/// What a view plays of the scene's effects.
#[derive(Default)]
pub struct Effects {
    playback: EffectPlayback,
    /// The scene they are of.
    of: PathBuf,
    /// The last frame had them.
    shown: bool,
}

impl Effects {
    /// `dt` seconds later, as `target` plays them, seen from `eye` (and
    /// `scale`: the quality's share of the particles). Whether the picture is
    /// another one for it.
    pub fn step(&mut self, input: &ViewInput, target: Target, seen: (Vec3, f32), dt: f32) -> bool {
        let on = input.effects && input.animate && input.index.has(index::EFFECT);
        if !on || self.of != input.scene_path {
            self.playback.clear();
            self.of = input.scene_path.to_path_buf();
        }
        if on {
            let items = input.index.all(index::EFFECT);
            let items = items.map(|i| &input.resolved.items[i]);
            // (What it says, the Problems tab and the Inspector say too.)
            let _ = self.playback.step(input.particles, items, target, seen, dt);
        }
        std::mem::replace(&mut self.shown, on) || on
    }

    /// Draw them with `cam`'s world.
    pub fn draw(&self, r: &mut dyn Renderer, cam: &RenderCam) {
        self.playback.draw(&mut Placed { r, cam });
    }

    /// Particles alive, for tests.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.playback.len()
    }
}

/// Draws billboards where the view has the world: scaled down, in the
/// near-orthographic mode.
struct Placed<'a> {
    r: &'a mut dyn Renderer,
    cam: &'a RenderCam,
}

impl Renderer for Placed<'_> {
    fn draw_billboard(&mut self, sprite: SpriteId, center: Vec3, params: &BillboardParams) {
        let params = BillboardParams {
            size: params.size * self.cam.scale,
            ..*params
        };
        let center = self.cam.world.transform_point(center);
        self.r.draw_billboard(sprite, center, &params);
    }
    fn caps(&self) -> &Caps {
        self.r.caps()
    }
    // (An effect draws nothing else.)
    fn begin_frame(&mut self, _: Color) {}
    fn set_camera(&mut self, _: &Camera3) {}
    fn draw_sprite(&mut self, _: SpriteId, _: TVec2, _: &SpriteParams) {}
    fn draw_model(&mut self, _: ModelId, _: &Transform3, _: Material, _: &ModelParams) {}
    fn end_frame(&mut self) {}
}

/// The item that is the camera of the entity at `path`: its own, or the first
/// of the prefab it is an instance of.
pub fn camera_of(resolved: &Resolved, path: &[usize]) -> Option<usize> {
    let is = |i: &usize| {
        let item = &resolved.items[*i];
        item.owner == path && item.camera.is_some()
    };
    resolved.under(path).find(is)
}

/// The Scene view looks through a camera of the scene, until the view is
/// moved: it goes on from there.
pub struct Through {
    pub path: Vec<usize>,
    /// The camera's name: another one may come to its place in the tree.
    name: Option<String>,
    /// Where the view's own camera was put beside it. Found elsewhere,
    /// somebody moved the view.
    put: Option<[f32; 7]>,
    pub item: usize,
    pub camera: Camera3,
}

impl Through {
    pub fn new(path: Vec<usize>) -> Through {
        Through {
            path,
            name: None,
            put: None,
            item: 0,
            camera: Camera3::DEFAULT,
        }
    }

    /// The name of the camera, once it was looked through.
    pub fn name(&self) -> &str {
        let name = self.name.as_deref().unwrap_or_default();
        name.rsplit('/').next().unwrap_or(name)
    }

    /// Was the view moved since [`follow`](Self::follow)?
    pub fn left(&self, view: &OrbitCam) -> bool {
        self.put.is_some_and(|p| p != view.goal())
    }

    /// The camera is a prefab's part: whose item it is said to be depends on
    /// whether a part of its instance is selected, and its name does not.
    fn of_part(&self, resolved: &Resolved) -> Option<usize> {
        let name = self.name.as_ref()?;
        let top = crate::parts::split(&self.path).map_or(&self.path[..], |s| s.0);
        let is = |i: &usize| {
            let item = &resolved.items[*i];
            item.camera.is_some() && item.name == *name
        };
        resolved.under(top).find(is)
    }

    /// Be where the camera is now, and `view` beside it. Not when it is gone.
    pub fn follow(&mut self, resolved: &Resolved, view: &mut OrbitCam) -> bool {
        let Some(item) = camera_of(resolved, &self.path).or_else(|| self.of_part(resolved)) else {
            return false;
        };
        let camera = &resolved.items[item];
        let name = self.name.get_or_insert_with(|| camera.name.clone());
        let Some(view_of) = camera.camera.filter(|_| *name == camera.name) else {
            return false;
        };
        (self.item, self.camera) = (item, view_of.at(&camera.matrix));
        view.ortho = false;
        let ahead = (self.camera.target - self.camera.eye).normalized();
        view.put(self.camera.eye, self.camera.eye + ahead * view.dist);
        self.put = Some(view.goal());
        true
    }
}

/// The picture of what the selected camera sees.
pub const PICTURE: RenderTarget = RenderTarget::new("__editor/camera", 1, 1);

/// Where the picture goes in a view of this size: the corner nothing else is
/// in. Not in a small view.
pub fn picture_place(view: Rect) -> Option<Rect> {
    if view.width() < 480.0 || view.height() < 300.0 {
        return None;
    }
    let w = (view.width() * 0.28).clamp(160.0, 340.0).round();
    let size = Vec2::new(w, (w * 9.0 / 16.0).round());
    Some(Rect::from_min_size(
        view.max - size - Vec2::splat(10.0),
        size,
    ))
}

/// How far the lines of a camera with no `far` go, metres.
const OPEN: f32 = 3.0;

/// What a camera at `m` sees, as lines of a 16:9 picture: from its eye to
/// `far` and the frame there, or, without one, a short way out and no frame.
/// A mark above it says which way is up.
pub fn camera_lines(view: &SceneCamera, m: &Mat34) -> Vec<[Vec3; 2]> {
    let c = view.at(m);
    let ahead = (c.target - c.eye).normalized();
    let right = c.up.cross(ahead).normalized();
    let up = ahead.cross(right);
    let far = if view.far > 0.0 { view.far } else { OPEN };
    let tall = far * (c.fov_y * 0.5).tan();
    let wide = tall * 16.0 / 9.0;
    let at = |x: f32, y: f32| c.eye + ahead * far + right * (wide * x) + up * (tall * y);
    let corners = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
    let mut out: Vec<_> = corners.iter().map(|p| [c.eye, *p]).collect();
    if view.far > 0.0 {
        out.extend((0..4).map(|i| [corners[i], corners[(i + 1) % 4]]));
    }
    let tip = at(0.0, 1.35);
    out.extend([[at(-0.25, 1.05), tip], [tip, at(0.25, 1.05)]]);
    out.push([at(-0.25, 1.05), at(0.25, 1.05)]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{CameraComponent, Entity, Library, Scene, resolve_for};

    fn scene() -> Scene {
        let mut s = Scene::new("t");
        for (name, x) in [("a", 0.0), ("b", 4.0)] {
            let mut e = Entity::new(name).at([x, 1.0, 0.0]);
            e.camera = Some(CameraComponent {
                fov: 60.0,
                far: Some(10.0),
                ..Default::default()
            });
            s.entities.push(e);
        }
        s
    }

    fn resolved(s: &Scene) -> Resolved {
        resolve_for(s, &Library::default(), 0.0, Target::Pc)
    }

    /// Its items are said to be the parts' while one of these is selected.
    #[test]
    fn a_view_through_an_instances_camera_goes_on_when_a_part_is_selected() {
        let mut lib = Library::default();
        let mut root = Entity::new("mast");
        root.children = scene().entities;
        lib.insert_prefab("prefabs/mast", trino_scene::Prefab::new(root));
        let mut s = Scene::new("t");
        let mut e = Entity::new("one");
        e.prefab = Some(trino_scene::PrefabInstance::new("prefabs/mast"));
        s.entities.push(e);
        let mut out = resolve_for(&s, &lib, 0.0, Target::Pc);
        let mut view = OrbitCam::default();
        let mut t = Through::new(vec![0]);
        assert!(t.follow(&out, &mut view));
        assert_eq!(out.items[t.item].name, "one/mast/a");
        let of = |out: &mut Resolved, name: &str, owner: &[usize]| {
            let it = out.items.iter_mut().find(|i| i.name == name);
            it.unwrap().owner = owner.to_vec();
        };
        of(&mut out, "one/mast/a", &[0, 0, 0]);
        of(&mut out, "one/mast/b", &[0, 0, 1]);
        assert!(t.follow(&out, &mut view));
        assert_eq!(out.items[t.item].name, "one/mast/a");
        // From a part's, with nothing selected any more.
        t = Through::new(vec![0, 0, 1]);
        assert!(t.follow(&out, &mut view));
        t.path = vec![0, crate::parts::PARTS, 1];
        assert!(t.follow(&resolve_for(&s, &lib, 0.0, Target::Pc), &mut view));
        assert_eq!(t.name(), "b");
    }

    #[test]
    fn a_view_through_a_camera_follows_it_until_somebody_moves_the_view() {
        let mut s = scene();
        let mut view = OrbitCam::default();
        let mut t = Through::new(vec![0]);
        assert!(!t.left(&view));
        assert!(t.follow(&resolved(&s), &mut view));
        assert_eq!((t.name(), t.camera.eye), ("a", Vec3::new(0.0, 1.0, 0.0)));
        // The view stands where the camera is, and looks where it looks.
        let own = view.camera();
        assert!((own.eye - t.camera.eye).dot(own.eye - t.camera.eye) < 1e-6);
        let (a, b) = (own.target - own.eye, t.camera.target - t.camera.eye);
        assert!(a.normalized().dot(b.normalized()) > 0.9999);
        assert!(!t.left(&view));

        // The camera moves, with a roll the view's own cannot have.
        s.entities[0].transform.pos = [0.0, 2.0, 0.0];
        s.entities[0].transform.set_rot([0.0, 90.0, 30.0]);
        assert!(!t.left(&view) && t.follow(&resolved(&s), &mut view));
        assert_eq!(t.camera.eye.y, 2.0);
        assert!(t.camera.up.y < 0.9, "{:?}", t.camera.up);

        // Moved by hand, the view is no longer the camera's.
        view.orbit(Vec2::new(30.0, 0.0));
        assert!(t.left(&view));

        // Another camera in its place in the tree is not it.
        let mut t = Through::new(vec![0]);
        assert!(t.follow(&resolved(&s), &mut view));
        s.entities.remove(0);
        assert!(!t.follow(&resolved(&s), &mut view));
        assert!(!Through::new(vec![3]).follow(&resolved(&s), &mut view));
    }

    #[test]
    fn the_lines_of_a_camera_frame_what_it_sees() {
        let s = scene();
        let r = resolved(&s);
        let (view, m) = (r.items[0].camera.unwrap(), r.items[0].matrix);
        let lines = camera_lines(&view, &m);
        // Every corner of the frame is on the edge of the picture, at `far`.
        let proj = crate::gizmo::Proj::new(
            &view.at(&m),
            (1600, 900),
            Rect::from_min_size(Default::default(), Vec2::new(1600.0, 900.0)),
        );
        for [_, p] in &lines[..4] {
            assert!((p.z - 10.0).abs() < 1e-3, "{p:?}");
            let on = proj.project(*p).unwrap();
            assert!(on.x.abs() < 2.0 || (on.x - 1600.0).abs() < 2.0, "{on:?}");
            assert!(on.y.abs() < 2.0 || (on.y - 900.0).abs() < 2.0, "{on:?}");
        }
        assert_eq!(lines.len(), 4 + 4 + 3);
        // The mark is above it.
        let above = |p: Vec3| proj.project(p).unwrap().y < 0.0;
        assert!(lines[8..].iter().flatten().all(|p| above(*p)));
        // With no `far` it is open.
        let open = SceneCamera { far: 0.0, ..view };
        assert_eq!(camera_lines(&open, &m).len(), 4 + 3);
    }

    #[test]
    fn the_picture_is_in_the_corner_of_a_view_with_room() {
        let view = |w, h| Rect::from_min_size(Default::default(), Vec2::new(w, h));
        assert_eq!(picture_place(view(400.0, 800.0)), None);
        assert_eq!(picture_place(view(800.0, 200.0)), None);
        for (w, h) in [(500.0, 300.0), (1000.0, 700.0), (3000.0, 2000.0)] {
            let r = picture_place(view(w, h)).unwrap();
            assert!(view(w, h).contains_rect(r) && r.width() < w * 0.4, "{r:?}");
        }
    }
}
