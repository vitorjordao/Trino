//! Moving, turning and stretching a selection as one body about a pivot, in
//! world space: pure functions over a [`Scene`], as [`crate::ops`] is.
//!
//! Every result is a local transform, written back through the parent's
//! inverse. What each operation promises (ADR 0101 §3):
//!
//! - **Positions are exact** under any parent: turned, scaled, mirrored.
//! - **A turn** changes positions and rotations, never a scale: an entity
//!   ends with the rotation the turn gives it, as if its angles had been
//!   typed. Under a parent scaled differently along its axes, its shape in
//!   the world changes as it turns, as it always did there.
//! - **A stretch** changes positions and scales, never a rotation. Along an
//!   entity's own axes it is exact. Across them the true result is a shear,
//!   which a transform cannot hold: each of the entity's axes grows as much
//!   as the stretch grows that direction, and the shear is left out.
//! - **What does not change keeps its bits.**
//!
//! A child of a selected entity is left alone: it follows its parent.

use trino_core::{Aabb, Mat34, Vec3};
use trino_scene::{Scene, Transform};

use super::turn::{self, M3, V3, apply, column, len, mul, transposed, v3, vec3};
use crate::ops;

/// A scale never goes under this: from zero no drag brings it back.
const MIN_SCALE: f64 = 0.001;

/// Of a move, the part below which an axis did not move: what a matrix of
/// 32 bits leaves in a zero.
const NOISE: f64 = 1.2e-7;

pub type Edits = Vec<(Vec<usize>, Transform)>;

/// The axes a tool works along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Unit vectors, square to one another. (Those of an entity under a
    /// mirrored parent are mirrored too: each points where the entity's own
    /// does.)
    pub axes: [Vec3; 3],
    /// What stretching along them works in: an entity's own axes in the
    /// world, which a parent scaled unevenly can leave not square.
    basis: M3,
}

impl Frame {
    pub const WORLD: Frame = Frame {
        axes: [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ],
        basis: turn::IDENTITY,
    };

    /// The axes of the entity at `path`.
    pub fn of(scene: &Scene, path: &[usize]) -> Option<Frame> {
        let above = Above::of(scene, path)?;
        let t = &scene.get(path)?.transform;
        let own = turn::of(t);
        let axes = mul(&above.turn, &own);
        let scale = t.scale.map(f64::from);
        let basis = mul(&above.linear, &turn::scaled(&own, scale));
        Some(Frame {
            axes: std::array::from_fn(|k| vec3(column(&axes, k))),
            // (Flattened, it has no inverse to work in.)
            basis: turn::inverse(&basis).map_or(axes, |_| basis),
        })
    }

    /// The same axes after `by`.
    pub fn turned(&self, by: &M3) -> Frame {
        Frame {
            axes: self.axes.map(|a| vec3(apply(by, v3(a)))),
            basis: mul(by, &self.basis),
        }
    }

    /// How much farther a stretch by `by` along the axes takes a point than
    /// where it was: nothing, to the bit, for a factor of one.
    fn stretch(&self, by: V3) -> M3 {
        match turn::inverse(&self.basis) {
            Some(inv) => mul(&turn::scaled(&self.basis, by.map(|f| f - 1.0)), &inv),
            None => [[0.0; 3]; 3],
        }
    }
}

/// What is above an entity, each part as exact as its use needs: rotations
/// from the quaternions or the angles, not from the raster's sine.
struct Above {
    /// Its rotations, and its mirrors.
    turn: M3,
    /// Its rotations and scales.
    linear: M3,
    /// The matrix it is drawn with.
    world: Mat34,
}

impl Above {
    fn of(scene: &Scene, path: &[usize]) -> Option<Above> {
        let mut a = Above {
            turn: turn::IDENTITY,
            linear: turn::IDENTITY,
            world: Mat34::IDENTITY,
        };
        for i in 1..path.len() {
            let t = &scene.get(&path[..i])?.transform;
            let own = turn::of(t);
            let mirror = t.scale.map(|s| if s < 0.0 { -1.0 } else { 1.0 });
            a.turn = mul(&a.turn, &turn::scaled(&own, mirror));
            a.linear = mul(&a.linear, &turn::scaled(&own, t.scale.map(f64::from)));
            a.world = a.world.mul(&t.matrix());
        }
        Some(a)
    }
}

struct Member {
    path: Vec<usize>,
    start: Transform,
    /// The parent's rotation and mirror.
    above: M3,
    /// From the world to the parent, directions only.
    to_parent: M3,
    /// The entity's rotation.
    turn: M3,
    /// Its axes in the world, with their lengths.
    own: M3,
    /// Where it is.
    at: V3,
}

/// A selection as a drag found it.
pub struct Group {
    members: Vec<Member>,
}

impl Group {
    /// The entities at `paths`, the children of others in it left out, and
    /// so is one whose parent has a scale of zero: nowhere in the world is
    /// a place it can go to.
    pub fn new(scene: &Scene, paths: &[Vec<usize>]) -> Group {
        let members = trino_scene::clip::top_level(paths)
            .into_iter()
            .filter_map(|path| {
                let start = scene.get(&path)?.transform;
                let above = Above::of(scene, &path)?;
                let to_parent = turn::inverse(&turn::linear(&above.world))?;
                let own = turn::of(&start);
                let scale = start.scale.map(f64::from);
                let local = Vec3::new(start.pos[0], start.pos[1], start.pos[2]);
                Some(Member {
                    path,
                    start,
                    above: above.turn,
                    to_parent,
                    turn: own,
                    own: mul(&above.linear, &turn::scaled(&own, scale)),
                    at: v3(above.world.transform_point(local)),
                })
            })
            .collect();
        Group { members }
    }

    /// The transform the entity at `path` had, when it is one of those that
    /// change (not a child that follows).
    pub fn start(&self, path: &[usize]) -> Option<&Transform> {
        let m = self.members.iter().find(|m| m.path == path)?;
        Some(&m.start)
    }

    /// Every transform that changes, as it was.
    pub fn starts(&self) -> Edits {
        self.each(|_, _| {})
    }

    /// Everything turned by `by` about `about`, then moved by `shift`.
    /// (The shift is in 64 bits: the difference of two places lands on the
    /// second one to the bit.)
    pub fn placed(&self, about: Vec3, by: &M3, shift: V3) -> Edits {
        self.each(|m, t| {
            let from = m.from(about);
            let to = apply(by, from);
            m.go(t, std::array::from_fn(|i| to[i] - from[i] + shift[i]));
            if *by != turn::IDENTITY {
                // World: D · P · R. Local: P⁻¹ · D · P · R, a rotation too
                // when P has a mirror.
                let world = mul(by, &mul(&m.above, &m.turn));
                let local = mul(&transposed(&m.above), &world);
                // (From the angles drawn: `rot` may say others, even the ones
                // it is turned to.)
                t.rot = m.start.angles();
                t.set_rot(turn::to_euler(&local, t.rot));
            }
        })
    }

    #[cfg(test)]
    fn moved(&self, shift: V3) -> Edits {
        self.placed(Vec3::ZERO, &turn::IDENTITY, shift)
    }

    pub fn turned(&self, about: Vec3, axis: Vec3, deg: f32) -> Edits {
        self.placed(about, &turn::about(axis, deg), [0.0; 3])
    }

    /// Everything stretched about `about` by `by` along the axes of `frame`.
    pub fn stretched(&self, about: Vec3, frame: &Frame, by: V3) -> Edits {
        let k = frame.stretch(by);
        self.each(|m, t| {
            m.go(t, apply(&k, m.from(about)));
            for i in 0..3 {
                let axis = column(&m.own, i);
                let was = len(axis);
                if was <= 0.0 {
                    continue;
                }
                let more = apply(&k, axis);
                let grown = len(std::array::from_fn(|i| axis[i] + more[i])) / was;
                if (grown - 1.0).abs() > 1e-7 {
                    let s = f64::from(m.start.scale[i]);
                    let to = (s * grown).abs().max(MIN_SCALE);
                    t.scale[i] = to.copysign(s) as f32;
                }
            }
        })
    }

    fn each(&self, change: impl Fn(&Member, &mut Transform)) -> Edits {
        self.members
            .iter()
            .map(|m| {
                let mut t = m.start;
                change(m, &mut t);
                (m.path.clone(), t)
            })
            .collect()
    }
}

impl Member {
    /// Where it is from `about`.
    fn from(&self, about: Vec3) -> V3 {
        let about = v3(about);
        std::array::from_fn(|i| self.at[i] - about[i])
    }

    /// Go `gone` from where it was.
    fn go(&self, t: &mut Transform, gone: V3) {
        let local = apply(&self.to_parent, gone);
        // (By how far it goes, so an axis it does not move on keeps its
        // bits: what the sums leave there is not a move.)
        let least = local.into_iter().fold(0.0, |m, d| f64::max(m, d.abs())) * NOISE;
        for (p, d) in t.pos.iter_mut().zip(local) {
            if d.abs() > least {
                *p = (f64::from(*p) + d) as f32 + 0.0;
            }
        }
    }
}

/// The middle of the box around `boxes`.
pub fn center(boxes: impl IntoIterator<Item = Aabb>) -> Option<Vec3> {
    let all = boxes.into_iter().reduce(|a, b| a.union(&b))?;
    Some(all.center())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::Entity;

    const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
    const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
    const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

    fn entity(name: &str, pos: [f32; 3], rot: [f32; 3], scale: [f32; 3]) -> Entity {
        let mut e = Entity::new(name).at(pos);
        e.transform.rot = rot;
        e.transform.scale = scale;
        e
    }

    fn at(s: &Scene, path: &[usize]) -> Vec3 {
        ops::world_position(s, path).unwrap()
    }

    /// The entity's axes in the world with their lengths, exactly.
    fn world(s: &Scene, path: &[usize]) -> M3 {
        let above = Above::of(s, path).unwrap();
        let t = &s.get(path).unwrap().transform;
        let own = turn::scaled(&turn::of(t), t.scale.map(f64::from));
        mul(&above.linear, &own)
    }

    fn put(s: &mut Scene, edits: Edits) {
        for (path, t) in edits {
            s.get_mut(&path).unwrap().transform = t;
        }
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < 2e-4
    }

    fn same(a: &M3, b: &M3) -> bool {
        (0..9).all(|i| (a[i / 3][i % 3] - b[i / 3][i % 3]).abs() < 2e-4)
    }

    /// Four parents, with a selected child each: turned, scaled the same
    /// along every axis, mirrored, and one inside another.
    fn family() -> (Scene, Vec<Vec<usize>>) {
        let mut s = Scene::new("t");
        let one = [1.0; 3];
        let kid = |n: &str| entity(n, [1.0, 2.0, 3.0], [20.0, -35.0, 50.0], [1.0, 2.0, 0.5]);
        let mut turned = entity("turned", [4.0, 0.0, -2.0], [10.0, 90.0, 30.0], one);
        turned.children.push(kid("a"));
        let mut scaled = entity("scaled", [-3.0, 1.0, 0.0], [0.0, 45.0, 0.0], [2.5; 3]);
        scaled.children.push(kid("b"));
        let mirror = [-1.5, 1.5, 1.5];
        let mut mirrored = entity("mirrored", [0.0, 5.0, 1.0], [0.0, 30.0, 70.0], mirror);
        mirrored.children.push(kid("c"));
        let mut outer = entity("outer", [1.0, 1.0, 1.0], [0.0, -90.0, 0.0], [0.5; 3]);
        let mut inner = entity("inner", [2.0, 0.0, 0.0], [45.0, 0.0, 0.0], [-2.0; 3]);
        inner.children.push(kid("d"));
        outer.children.push(inner);
        s.entities.extend([turned, scaled, mirrored, outer]);
        s.entities.push(kid("free"));
        let paths = [&[0, 0][..], &[1, 0], &[2, 0], &[3, 0, 0], &[4]];
        (s, paths.map(<[usize]>::to_vec).to_vec())
    }

    fn middle(s: &Scene, paths: &[Vec<usize>]) -> Vec3 {
        center(paths.iter().map(|p| Aabb::new(at(s, p), at(s, p)))).unwrap()
    }

    /// The acceptance of issue #332: a selection turned 90 degrees about its
    /// center lands where the mathematics says, whatever is above each.
    #[test]
    fn a_quarter_turn_about_the_center_under_turned_scaled_and_mirrored_parents() {
        for (axis, deg) in [(Y, 90.0), (X, 90.0), (Z, -90.0), (Vec3::ONE, 37.0)] {
            let (mut s, paths) = family();
            let c = middle(&s, &paths);
            let before: Vec<_> = paths.iter().map(|p| (at(&s, p), world(&s, p))).collect();
            let edits = Group::new(&s, &paths).turned(c, axis, deg);
            assert_eq!(edits.len(), paths.len());
            put(&mut s, edits);
            let by = turn::about(axis, deg);
            for (p, (was, shape)) in paths.iter().zip(before) {
                let want = c + vec3(apply(&by, v3(was - c)));
                assert!(near(at(&s, p), want), "{p:?} about {axis:?}");
                assert!(same(&world(&s, p), &mul(&by, &shape)), "{p:?}'s shape");
            }
        }
        // By hand: (x, z) goes to (z, -x) about Y.
        let mut s = Scene::new("t");
        s.entities.push(Entity::new("a").at([0.0, 0.0, 0.0]));
        s.entities.push(Entity::new("b").at([4.0, 1.0, 2.0]));
        let all = [vec![0], vec![1]];
        let edits = Group::new(&s, &all).turned(middle(&s, &all), Y, 90.0);
        put(&mut s, edits);
        assert_eq!(s.entities[0].transform.pos, [1.0, 0.0, 3.0]);
        assert_eq!(s.entities[1].transform.pos, [3.0, 1.0, -1.0]);
        assert_eq!(s.entities[1].transform.rot, [0.0, 90.0, 0.0]);
    }

    /// Under a parent scaled unevenly the place is exact and the entity gets
    /// the turn; its numbers for scale are not touched.
    #[test]
    fn a_turn_never_writes_a_scale() {
        let mut s = Scene::new("t");
        let mut p = entity("p", [1.0, 0.0, 0.0], [0.0, 30.0, 0.0], [3.0, 1.0, 0.5]);
        p.children
            .push(entity("kid", [2.0, 1.0, 4.0], [0.0; 3], [1.0, 2.0, 3.0]));
        s.entities.push(p);
        let kid = vec![0, 0];
        let (was, about) = (at(&s, &kid), Vec3::new(5.0, 0.0, -1.0));
        let edits = Group::new(&s, std::slice::from_ref(&kid)).turned(about, Y, 90.0);
        put(&mut s, edits);
        let t = s.get(&kid).unwrap().transform;
        let want = about + Vec3::new(was.z - about.z, was.y, about.x - was.x);
        assert!(near(at(&s, &kid), want));
        assert_eq!((t.rot, t.scale), ([0.0, 90.0, 0.0], [1.0, 2.0, 3.0]));
    }

    /// An entity with an exact rotation has both forms agree after a turn,
    /// and one put back where it was has its bits.
    #[test]
    fn exact_rotations_follow_and_come_back() {
        let mut s = Scene::new("t");
        let mut e = entity("e", [1.0, 0.0, 0.0], [0.0; 3], [1.0; 3]);
        e.transform.quat = Some([-0.0, 1.0e-20, 0.0, 2.0]);
        s.entities.push(e);
        let group = Group::new(&s, &[vec![0]]);
        let turned = group.turned(Vec3::ZERO, Y, 90.0)[0].1;
        let q = trino_core::Quat::from_euler_degrees([0.0, 90.0, 0.0]);
        assert_eq!(turned.quat, Some([q.x, q.y, q.z, q.w]));
        assert_eq!(turned.rotation_mismatch(), None);
        assert_eq!(turned.pos, [0.0, 0.0, -1.0]);
        let bits = |t: &Transform| t.quat.unwrap().map(f32::to_bits);
        for back in [
            group.turned(Vec3::ZERO, Y, 0.0),
            group.moved([0.0; 3]),
            group.stretched(Vec3::ZERO, &Frame::WORLD, [1.0; 3]),
        ] {
            assert_eq!(back[0].1, s.entities[0].transform);
            assert_eq!(bits(&back[0].1), bits(&s.entities[0].transform));
        }
    }

    /// Angles that say another rotation than the exact one: what is drawn is
    /// what turns, by the degrees asked for.
    #[test]
    fn a_turn_starts_from_what_is_drawn() {
        let mut s = Scene::new("t");
        let mut e = entity("e", [0.0; 3], [0.0, 200.0, 0.0], [1.0; 3]);
        let q = trino_core::Quat::from_euler_degrees([10.0, 80.0, 0.0]);
        e.transform.quat = Some([q.x, q.y, q.z, q.w]);
        s.entities.push(e);
        let t = Group::new(&s, &[vec![0]]).turned(Vec3::ZERO, Y, 3.0)[0].1;
        for (got, want) in t.rot.into_iter().zip([10.0, 83.0, 0.0]) {
            assert!((got - want).abs() < 0.01, "{:?}", t.rot);
        }
        assert_eq!(t.rotation_mismatch(), None);
        // Even when `rot` already says where it is turned to.
        let e = &mut s.entities[0].transform;
        let q = trino_core::Quat::from_euler_degrees([0.0, 90.0, 0.0]);
        (e.rot, e.quat) = ([0.0, 93.0, 0.0], Some([q.x, q.y, q.z, q.w]));
        let t = Group::new(&s, &[vec![0]]).turned(Vec3::ZERO, Y, 3.0)[0].1;
        assert_eq!((t.rot, t.rotation_mismatch()), ([0.0, 93.0, 0.0], None));
    }

    /// The same everywhere: exact for every parent, positions included.
    #[test]
    fn an_even_stretch_is_exact_under_every_parent() {
        let (mut s, paths) = family();
        let c = middle(&s, &paths);
        let before: Vec<_> = paths.iter().map(|p| (at(&s, p), world(&s, p))).collect();
        let edits = Group::new(&s, &paths).stretched(c, &Frame::WORLD, [2.0; 3]);
        put(&mut s, edits);
        for (p, (was, shape)) in paths.iter().zip(before) {
            assert!(near(at(&s, p), c + (was - c) * 2.0), "{p:?}");
            let want = turn::scaled(&shape, [2.0; 3]);
            assert!(same(&world(&s, p), &want), "{p:?}'s shape");
            assert_eq!(s.get(p).unwrap().transform.scale, [2.0, 4.0, 1.0]);
        }
    }

    /// Along one axis of the active entity: it stretches exactly, whatever
    /// is above it (a parent that shears it too), and so does one that lies
    /// square to it, along another of its axes.
    #[test]
    fn a_stretch_along_an_entitys_own_axis_is_exact() {
        let (mut s, paths) = family();
        s.entities[0].transform.scale = [1.0, 3.0, 0.5];
        for p in &paths {
            let shape = world(&s, p);
            let was = at(&s, p);
            let frame = Frame::of(&s, p).unwrap();
            let edits =
                Group::new(&s, std::slice::from_ref(p)).stretched(was, &frame, [1.0, 1.5, 1.0]);
            let t = edits[0].1;
            let start = s.get(p).unwrap().transform;
            assert_eq!((t.pos, t.rot), (start.pos, start.rot), "{p:?}");
            assert_eq!(t.scale, [1.0, 3.0, 0.5], "{p:?}");
            put(&mut s, edits);
            let want = turn::scaled(&shape, [1.0, 1.5, 1.0]);
            assert!(same(&world(&s, p), &want), "{p:?}");
        }
        let mut s = Scene::new("t");
        s.entities.push(entity("a", [0.0; 3], [0.0; 3], [1.0; 3]));
        let turned = [0.0, 90.0, 0.0];
        s.entities
            .push(entity("b", [2.0, 0.0, 0.0], turned, [1.0; 3]));
        let frame = Frame::of(&s, &[0]).unwrap();
        let edits =
            Group::new(&s, &[vec![0], vec![1]]).stretched(Vec3::ZERO, &frame, [3.0, 1.0, 1.0]);
        assert_eq!(edits[0].1.scale, [3.0, 1.0, 1.0]);
        assert_eq!(edits[1].1.scale, [1.0, 1.0, 3.0], "its Z lies along X");
        assert_eq!(edits[1].1.pos, [6.0, 0.0, 0.0]);
    }

    /// What a transform cannot hold: a stretch across an entity's axes. The
    /// place is exact, each axis has the length the stretch gives it, the
    /// rotation stays and the shear is left out (ADR 0101 §3).
    #[test]
    fn a_stretch_that_would_shear_keeps_the_rotation_and_the_lengths() {
        let mut s = Scene::new("t");
        let mut p = entity("p", [0.0; 3], [0.0, 45.0, 0.0], [1.0; 3]);
        p.children.push(Entity::new("kid").at([0.0, 0.0, 2.0]));
        s.entities.push(p);
        let kid = vec![0, 0];
        let was = at(&s, &kid);
        let shape = world(&s, &kid);
        let by = [2.0, 1.0, 1.0];
        let edits =
            Group::new(&s, std::slice::from_ref(&kid)).stretched(Vec3::ZERO, &Frame::WORLD, by);
        put(&mut s, edits);
        let t = s.get(&kid).unwrap().transform;
        assert!(near(at(&s, &kid), Vec3::new(was.x * 2.0, was.y, was.z)));
        assert_eq!(t.rot, [0.0; 3]);
        // At 45 degrees a direction stretched twice along X is √(5/2) long.
        let long = 2.5f32.sqrt();
        assert!((t.scale[0] - long).abs() < 1e-6 && (t.scale[2] - long).abs() < 1e-6);
        assert_eq!(t.scale[1], 1.0, "square to it: untouched");
        // The true picture is sheared: no transform is it.
        let k = turn::scaled(&turn::IDENTITY, [2.0, 1.0, 1.0]);
        let sheared = mul(&k, &shape);
        let (x, z) = (column(&sheared, 0), column(&sheared, 2));
        assert!(turn::dot(x, z).abs() > 1.0, "its axes are not square");
        let now = world(&s, &kid);
        for i in 0..3 {
            let (got, want) = (len(column(&now, i)), len(column(&sheared, i)));
            assert!((got - want).abs() < 1e-6, "axis {i}: {got} {want}");
        }
    }

    /// A mirrored entity stays mirrored, and none is flattened for good.
    #[test]
    fn stretching_keeps_mirrors_and_never_reaches_zero() {
        let mut s = Scene::new("t");
        s.entities
            .push(entity("m", [0.0; 3], [0.0; 3], [-1.0, 2.0, 1.0]));
        let g = Group::new(&s, &[vec![0]]);
        let t = g.stretched(Vec3::ZERO, &Frame::WORLD, [1.5, 1.0, 1e-9])[0].1;
        assert_eq!(t.scale, [-1.5, 2.0, 0.001]);
    }

    /// A parent and its child both selected: the parent changes and the
    /// child follows, in every operation.
    #[test]
    fn a_child_selected_with_its_parent_follows_it_once() {
        let (s, _) = family();
        let both = [vec![1, 0], vec![1], vec![4]];
        let g = Group::new(&s, &both);
        assert!(g.start(&[1, 0]).is_none() && g.start(&[1]).is_some());
        let c = middle(&s, &both);
        let k = Vec3::new(7.0, 0.0, -1.0);
        for (edits, map) in [
            (g.moved(v3(k)), (turn::IDENTITY, k)),
            (g.turned(c, Y, 90.0), (turn::about(Y, 90.0), Vec3::ZERO)),
            (
                g.stretched(c, &Frame::WORLD, [2.0; 3]),
                (turn::scaled(&turn::IDENTITY, [2.0; 3]), Vec3::ZERO),
            ),
        ] {
            let paths: Vec<_> = edits.iter().map(|e| e.0.clone()).collect();
            assert_eq!(paths, [vec![1], vec![4]]);
            let mut now = s.clone();
            put(&mut now, edits);
            for p in &both {
                let want = c + vec3(apply(&map.0, v3(at(&s, p) - c))) + map.1;
                assert!(near(at(&now, p), want), "{p:?}");
            }
        }
    }

    /// A move keeps the bits of the axes it does not touch, and lands on
    /// clean numbers for an entity with no parent.
    #[test]
    fn a_move_touches_only_the_axes_it_moves_on() {
        let mut s = Scene::new("t");
        s.entities.push(Entity::new("a").at([0.13, -0.0, 0.1]));
        let from = at(&s, &[0]);
        let to = Vec3::new(1.2, from.y, from.z);
        let pos = Group::new(&s, &[vec![0]]).moved(turn::between(from, to))[0]
            .1
            .pos;
        assert_eq!(pos.map(f32::to_bits), [1.2f32, -0.0, 0.1].map(f32::to_bits));
    }

    /// An entity's axes: turned by all above it, unit and square whatever
    /// the scales, pointing where the entity's do under a mirror.
    #[test]
    fn local_axes_go_through_the_parents() {
        let mut s = Scene::new("t");
        let mut p = entity("p", [0.0; 3], [0.0, 90.0, 0.0], [3.0, 1.0, 1.0]);
        p.children
            .push(entity("kid", [0.0; 3], [0.0, 45.0, 0.0], [2.0; 3]));
        s.entities.push(p);
        let f = Frame::of(&s, &[0, 0]).unwrap();
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert!(near(f.axes[0], Vec3::new(-h, 0.0, -h)), "{:?}", f.axes);
        assert!(near(f.axes[1], Y));
        for i in 0..3 {
            let (a, b) = (f.axes[i], f.axes[(i + 1) % 3]);
            assert!((a.dot(a) - 1.0).abs() < 1e-6 && a.dot(b).abs() < 1e-6);
        }
        s.entities[0].transform = Transform {
            scale: [-1.0, 1.0, 1.0],
            ..Transform::default()
        };
        s.entities[0].children[0].transform.rot = [0.0; 3];
        let f = Frame::of(&s, &[0, 0]).unwrap();
        assert!(near(f.axes[0], -X) && near(f.axes[2], Z), "{:?}", f.axes);
        assert_eq!(Frame::of(&s, &[7]), None);
    }

    /// An axis the drag does not move on has its bits: not what the sums
    /// leave of a zero.
    #[test]
    fn what_does_not_move_has_its_bits() {
        let mut s = Scene::new("t");
        s.entities
            .push(entity("a", [0.0; 3], [20.0, 30.0, 40.0], [1.0; 3]));
        s.entities
            .push(entity("b", [1.0, 0.0, 0.0], [0.0; 3], [1.0; 3]));
        let g = Group::new(&s, &[vec![0], vec![1]]);
        let own = Frame::of(&s, &[0]).unwrap();
        for (by, x) in [(2.0, 2.0), (0.5, 0.5), (1.0, 1.0)] {
            let to = g.stretched(Vec3::ZERO, &own, [by; 3])[1].1;
            assert_eq!(to.pos.map(f32::to_bits), [x, 0.0, 0.0].map(f32::to_bits));
        }
        // Under a quarter turn the world's X is the parent's Z.
        let mut p = entity("p", [0.0; 3], [0.0, 90.0, 0.0], [1.0; 3]);
        p.children.push(Entity::new("kid"));
        s.entities.push(p);
        let to = Group::new(&s, &[vec![2, 0]]).moved([3.0, 0.0, 0.0])[0].1;
        assert_eq!(to.pos.map(f32::to_bits), [0.0, 0.0, 3.0].map(f32::to_bits));
    }

    #[test]
    fn an_entity_under_a_flat_parent_stays() {
        let mut s = Scene::new("t");
        let mut p = entity("p", [0.0; 3], [0.0; 3], [1.0, 0.0, 1.0]);
        p.children.push(Entity::new("kid").at([1.0, 2.0, 3.0]));
        s.entities.push(p);
        assert!(Group::new(&s, &[vec![0, 0]]).moved(v3(X)).is_empty());
        assert_eq!(center([]), None);
    }
}
