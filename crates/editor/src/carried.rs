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
use trino_scene::{Entity, Resolved, Scene, Target, Variant};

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
    /// another one for it: not when none of them plays (each waits for the
    /// game, say), but once more when the last particle is gone.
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
        let plays = on && !self.playback.is_idle();
        std::mem::replace(&mut self.shown, plays) || plays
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

/// A camera of the scene: the entity it is of, and which of its own it is (0
/// but for an instance of a prefab with several).
pub type CameraAt = (Vec<usize>, usize);

/// The items that are the cameras of the entity at `path`: its own, and those
/// of the prefab it is an instance of.
fn cameras_of<'a>(resolved: &'a Resolved, path: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
    let is = move |i: &usize| {
        let item = &resolved.items[*i];
        item.owner == path && item.camera.is_some()
    };
    resolved.under(path).filter(is)
}

/// The item that is the first camera of the entity at `path`.
pub fn camera_of(resolved: &Resolved, path: &[usize]) -> Option<usize> {
    cameras_of(resolved, path).next()
}

/// Which camera the item `i` is.
pub fn camera_at(resolved: &Resolved, i: usize) -> CameraAt {
    let path = &resolved.items[i].owner;
    let before = cameras_of(resolved, path).take_while(|k| *k < i);
    (path.clone(), before.count())
}

/// Why nothing looks through a camera of the entity at `path`.
pub fn no_camera(scene: &Scene, path: &[usize]) -> String {
    let hidden = |e: &Entity| !Variant::shows(e.platforms.get(Target::Pc), e.visible);
    let above = (1..=path.len()).filter_map(|n| scene.get(&path[..n]));
    match above.enumerate().find(|(_, e)| hidden(e)) {
        Some((n, e)) if n + 1 < path.len() => format!("{}, which holds it, is hidden", e.name),
        Some((_, e)) => format!("{} is hidden", e.name),
        None => "the entity has no such camera".into(),
    }
}

/// The Scene view looks through a camera of the scene, until the view is
/// moved: it goes on from there.
pub struct Through {
    pub path: Vec<usize>,
    /// Which of the entity's cameras: its name in the prefab (empty: the
    /// entity's own), the how manieth of that name, and how many have it.
    part: (String, usize, usize),
    /// The entity had no other.
    only: bool,
    /// The view's own camera, to go back to.
    own: OrbitCam,
    /// Where the view's own camera was put beside it. Found elsewhere,
    /// somebody moved the view.
    put: Option<[f32; 7]>,
    pub item: usize,
    pub camera: Camera3,
    name: String,
}

impl Through {
    /// `view` is what it goes back to.
    pub fn new(resolved: &Resolved, (path, nth): &CameraAt, view: OrbitCam) -> Option<Through> {
        let item = cameras_of(resolved, path).nth(*nth)?;
        let part = part_name(resolved, item);
        let twins: Vec<_> = twins(resolved, path, part).collect();
        Some(Through {
            path: path.clone(),
            part: (
                part.into(),
                twins.iter().position(|i| *i == item)?,
                twins.len(),
            ),
            only: cameras_of(resolved, path).count() == 1,
            own: view,
            put: None,
            item,
            camera: Camera3::DEFAULT,
            name: last_name(&resolved.items[item].name).into(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The view as it was before, when nobody moved it since.
    pub fn own(&self) -> OrbitCam {
        self.own
    }

    /// Another camera in place of this one goes back to where this one does.
    pub fn instead_of(mut self, last: &Through) -> Through {
        self.own = last.own;
        self
    }

    /// Was the view moved since [`follow`](Self::follow)?
    pub fn left(&self, view: &OrbitCam) -> bool {
        self.put.is_some_and(|p| p != view.goal())
    }

    /// Its entity is at `path` now (`None`: no longer in the scene). `Err`
    /// says why the view can look through it no more: never does it go on
    /// through another.
    pub fn keep(
        &mut self,
        path: Option<&[usize]>,
        scene: &Scene,
        resolved: &Resolved,
    ) -> Result<(), String> {
        let Some(path) = path else {
            return Err("it is no longer in the scene, or not to be told from another".into());
        };
        if self.path != path {
            self.path = path.to_vec();
        }
        let (part, nth, of) = &self.part;
        let mut all = cameras_of(resolved, path);
        let item = match (self.only, all.next(), all.next()) {
            // (Made a prefab, or renamed in it, it is the one there is.)
            (true, Some(one), None) => Some(one),
            _ => {
                let twins: Vec<_> = twins(resolved, path, part).collect();
                (twins.len() == *of).then(|| twins[*nth])
            }
        };
        self.item = item.ok_or_else(|| no_camera(scene, path))?;
        self.name = last_name(&resolved.items[self.item].name).into();
        Ok(())
    }

    /// Be where the camera is, and `view` beside it.
    pub fn follow(&mut self, resolved: &Resolved, view: &mut OrbitCam) {
        let item = resolved.items.get(self.item);
        let Some((item, camera)) = item.and_then(|i| Some((i, i.camera?))) else {
            return;
        };
        self.camera = camera.at(&item.matrix);
        view.ortho = false;
        let ahead = (self.camera.target - self.camera.eye).normalized();
        // (As far as it was, not as it is: each frame would round it.)
        view.put(self.camera.eye, self.camera.eye + ahead * self.own.dist);
        self.put = Some(view.goal());
    }
}

/// The cameras of the entity at `path` with one name in its prefab.
fn twins<'a>(
    resolved: &'a Resolved,
    path: &'a [usize],
    part: &'a str,
) -> impl Iterator<Item = usize> + 'a {
    cameras_of(resolved, path).filter(move |i| part_name(resolved, *i) == part)
}

/// The name of item `i` in the prefab its entity is an instance of; empty for
/// the entity itself.
fn part_name(resolved: &Resolved, i: usize) -> &str {
    let item = &resolved.items[i];
    let entity = &resolved.items[resolved.under(&item.owner).start];
    let part = item.name.strip_prefix(&entity.name).unwrap_or(&item.name);
    part.trim_start_matches('/')
}

fn last_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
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

    /// Its items are said to be the parts' while one of these is selected: the
    /// view goes by the item, and finds it again once they are not.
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
        let closed = resolve_for(&s, &lib, 0.0, Target::Pc);
        let mut view = OrbitCam::default();
        let mut t = Through::new(&closed, &(vec![0], 1), view).unwrap();
        t.follow(&closed, &mut view);
        assert_eq!(t.name(), "b");
        let mut open = resolve_for(&s, &lib, 0.0, Target::Pc);
        for (n, item) in open.items.iter_mut().enumerate() {
            item.owner = vec![0, 0, n];
        }
        t.follow(&open, &mut view);
        assert_eq!(
            (t.name(), closed.items[t.item].name.as_str()),
            ("b", "one/mast/b")
        );
        t.keep(Some(&[0]), &s, &closed).unwrap();
        assert_eq!(t.name(), "b");
    }

    #[test]
    fn a_view_through_a_camera_follows_it_until_somebody_moves_the_view() {
        let mut s = scene();
        let mut view = OrbitCam::default();
        let at = (vec![0], 0);
        let mut t = Through::new(&resolved(&s), &at, view).unwrap();
        assert!(!t.left(&view));
        t.follow(&resolved(&s), &mut view);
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
        t.follow(&resolved(&s), &mut view);
        assert!(!t.left(&view));
        assert_eq!(t.camera.eye.y, 2.0);
        assert!(t.camera.up.y < 0.9, "{:?}", t.camera.up);

        // Ten minutes later the pivot is as far ahead as it was.
        s.entities[0].transform.pos = [0.3, 41.7, -123.4];
        s.entities[0].transform.set_rot([11.0, 73.0, 30.0]);
        let r = resolved(&s);
        for _ in 0..36_000 {
            t.follow(&r, &mut view);
        }
        let dist = OrbitCam::default().dist;
        assert!((view.dist - dist).abs() < 1e-3, "{}", view.dist);

        // Moved by hand, the view is no longer the camera's.
        view.orbit(Vec2::new(30.0, 0.0));
        assert!(t.left(&view));
        // (So is one made orthographic.)
        t.follow(&r, &mut view);
        assert!(!t.left(&view));
        view.ortho = true;
        assert!(t.left(&view));
        assert!(Through::new(&r, &(vec![3], 0), view).is_none());
        assert!(Through::new(&r, &(vec![0], 1), view).is_none());
    }

    /// An instance of a prefab whose parts are cameras of these names.
    fn rig(parts: &[&str]) -> (Scene, Library) {
        let mut root = Entity::new("rig");
        for (i, name) in parts.iter().enumerate() {
            let mut e = Entity::new(*name).at([i as f32, 0.0, 0.0]);
            e.camera = Some(CameraComponent::default());
            root.children.push(e);
        }
        let mut lib = Library::default();
        lib.prefabs
            .insert("prefabs/rig".into(), trino_scene::Prefab::new(root));
        let mut s = Scene::new("t");
        let mut e = Entity::new("one");
        e.prefab = Some(trino_scene::PrefabInstance::new("prefabs/rig"));
        s.entities = vec![e];
        (s, lib)
    }

    #[test]
    fn a_view_goes_on_through_its_camera_or_says_why_not() {
        let at = |s: &Scene, lib: &Library, t: &mut Through, path: &[usize]| {
            let r = resolve_for(s, lib, 0.0, Target::Pc);
            t.keep(Some(path), s, &r)
                .map(|_| r.items[t.item].matrix.transform_point(Vec3::ZERO).x)
        };
        // The second of a prefab's cameras, wherever its instance is.
        let (mut s, lib) = rig(&["front", "back", "front"]);
        let r = resolve_for(&s, &lib, 0.0, Target::Pc);
        for (nth, name) in ["front", "back", "front"].into_iter().enumerate() {
            let camera = (vec![0], nth);
            let mut t = Through::new(&r, &camera, OrbitCam::default()).unwrap();
            assert_eq!((t.name(), t.item), (name, nth + 2));
            assert_eq!(camera_at(&r, t.item), camera);
            assert_eq!(at(&s, &lib, &mut t, &[0]), Ok(nth as f32));
            // One less of the same name: which is it?
            let (_, less) = rig(&["back", "front"]);
            let now = at(&s, &less, &mut t, &[0]);
            match name {
                "back" => assert_eq!(now, Ok(0.0)),
                _ => assert!(now.unwrap_err().contains("no such camera")),
            }
            assert_eq!(at(&s, &lib, &mut t, &[0]), Ok(nth as f32));
        }
        // The only one is it by any name.
        let (_, lib) = rig(&["lens"]);
        let r = resolve_for(&s, &lib, 0.0, Target::Pc);
        let mut t = Through::new(&r, &(vec![0], 0), OrbitCam::default()).unwrap();
        let (_, renamed) = rig(&["glass"]);
        assert_eq!(at(&s, &renamed, &mut t, &[0]), Ok(0.0));
        assert_eq!(t.name(), "glass");

        // The entity elsewhere in the tree, hidden, in a hidden one, gone.
        let one = s.entities.remove(0);
        let mut group = Entity::new("group").at([5.0, 0.0, 0.0]);
        group.children = vec![Entity::new("first"), one];
        s.entities = vec![group];
        assert_eq!(at(&s, &lib, &mut t, &[0, 1]), Ok(5.0));
        assert_eq!(t.path, [0, 1]);
        s.entities[0].children[1].visible = false;
        let why = at(&s, &lib, &mut t, &[0, 1]).unwrap_err();
        assert_eq!(why, "one is hidden");
        s.entities[0].visible = false;
        let why = at(&s, &lib, &mut t, &[0, 1]).unwrap_err();
        assert_eq!(why, "group, which holds it, is hidden");
        let why = t.keep(None, &s, &r).unwrap_err();
        assert!(why.contains("no longer in the scene"), "{why}");
    }

    #[test]
    fn a_childs_camera_is_not_its_parents() {
        let mut s = scene();
        let child = s.entities.remove(1);
        s.entities[0].camera = None;
        s.entities[0].children.push(child);
        let r = resolved(&s);
        assert_eq!(camera_of(&r, &[0]), None);
        assert_eq!(camera_of(&r, &[0, 0]), Some(1));
        assert!(no_camera(&s, &[0]).contains("no such camera"));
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
