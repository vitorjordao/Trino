//! The gizmos of a project's props (issues #175, #331): what
//! `assets/props.schema.ron` says of a field, drawn in the world from the
//! values of its block. The Shape tool ([`super::knobs`]) drags the same.

use eframe::egui::Color32;
use trino_core::path::{Path, PathPoints, PathShape};
use trino_core::{Mat34, Vec3};
use trino_scene::schema::{GizmoShape, PropGizmo};
use trino_scene::{PropField, PropValue};

use super::volume::{Form, Volume};
use crate::theme::c;

/// The space a gizmo is in: the entity's, in metres unless it is `scaled`.
pub fn frame(gizmo: &PropGizmo, entity: &Mat34) -> Mat34 {
    if gizmo.scaled {
        return *entity;
    }
    let mut m = *entity;
    for k in 0..3 {
        let len = (0..3).map(|i| m.m[i][k] * m.m[i][k]).sum::<f32>().sqrt();
        if len > 0.0 {
            for row in &mut m.m {
                row[k] /= len;
            }
        }
    }
    m
}

/// The place its `offset` names, when the block has it.
pub fn offset(gizmo: &PropGizmo, block: &[PropField]) -> Option<[f32; 3]> {
    let key = gizmo.offset.as_ref()?;
    match block.iter().find(|f| f.key == *key)?.value {
        PropValue::Vec3(p) => Some(p),
        _ => None,
    }
}

fn place(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// The field as something to drag; `None` for a path, and for a value that
/// isn't of the gizmo's type. Its numbers are the file's: a ball's or a
/// box's center is the offset, a point's is the point, its space beginning
/// at the offset.
pub fn volume(
    gizmo: &PropGizmo,
    value: &PropValue,
    block: &[PropField],
    entity: &Mat34,
) -> Option<Volume> {
    let mut center = offset(gizmo, block).unwrap_or_default();
    let mut frame = frame(gizmo, entity);
    let form = match (gizmo.shape, value) {
        (GizmoShape::Sphere, PropValue::F32(r)) => Form::Ball(r.abs()),
        (GizmoShape::Box, PropValue::Vec3(size)) => Form::Box(*size),
        (GizmoShape::Point, PropValue::Vec3(p)) => {
            let from = frame.transform_point(place(center));
            for (row, v) in frame.m.iter_mut().zip([from.x, from.y, from.z]) {
                row[3] = v;
            }
            center = *p;
            Form::Place
        }
        _ => return None,
    };
    Some(Volume {
        form,
        center,
        frame,
    })
}

/// Points in the world.
pub struct Placed(Vec<Vec3>);

impl PathPoints for Placed {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn get(&self, i: usize) -> Vec3 {
        self.0[i]
    }
}

/// The path a `Path` gizmo is through `points`, in the world: what the Scene
/// view draws, the Inspector measures and a game walks (ADR 0108). (The
/// points are placed and not the curve: under a scale that is not even the
/// two are different curves.)
pub fn path(
    gizmo: &PropGizmo,
    points: &[[f32; 3]],
    block: &[PropField],
    entity: &Mat34,
) -> Path<Placed> {
    let frame = frame(gizmo, entity);
    let from = place(offset(gizmo, block).unwrap_or_default());
    let at = |p: &[f32; 3]| frame.transform_point(from + place(*p));
    let shape = if gizmo.smooth.of(block) {
        PathShape::Smooth
    } else {
        PathShape::Straight
    };
    let points = Placed(points.iter().map(at).collect());
    Path::new(points, shape, gizmo.closed.of(block))
}

/// The lines a smooth segment is drawn with.
const CURVE_LINES: usize = 16;

/// What the Scene view draws for a field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    pub lines: Vec<[Vec3; 2]>,
    /// Lines with a head at their end.
    pub arrows: Vec<[Vec3; 2]>,
}

/// The lines of one field with a gizmo, in the world. Nothing for a value
/// that isn't the gizmo's type.
pub fn drawn(gizmo: &PropGizmo, value: &PropValue, block: &[PropField], entity: &Mat34) -> Drawn {
    let mut out = Drawn::default();
    if let PropValue::Vec3s(points) = value
        && gizmo.shape == GizmoShape::Path
    {
        let path = path(gizmo, points, block, entity);
        let steps = match path.shape {
            PathShape::Straight => 1,
            PathShape::Smooth => CURVE_LINES,
        };
        for segment in 0..path.segments() {
            let at = |k: usize| path.point(segment, k as f32 / steps as f32);
            for k in 0..steps {
                let (Some(a), Some(b)) = (at(k), at(k + 1)) else {
                    continue;
                };
                // (One head a segment, at its end.)
                if gizmo.arrow && k + 1 == steps {
                    out.arrows.push([a, b]);
                } else {
                    out.lines.push([a, b]);
                }
            }
        }
        return out;
    }
    let Some(v) = volume(gizmo, value, block, entity) else {
        return out;
    };
    out.lines = v.lines();
    let at = |p: Vec3| v.frame.transform_point(p);
    let center = place(v.center);
    match v.form {
        Form::Place => {
            let leg = [at(Vec3::ZERO), at(center)];
            if gizmo.arrow {
                out.arrows.push(leg);
            } else {
                out.lines.insert(0, leg);
            }
        }
        // Out along +Z, half as far again as its side.
        Form::Box([_, _, size]) if gizmo.arrow => {
            let tip = center + Vec3::new(0.0, 0.0, size * 0.75);
            out.arrows.push([at(center), at(tip)]);
        }
        Form::Ball(r) if gizmo.arrow => {
            let tip = center + Vec3::new(0.0, 0.0, r * 1.5);
            out.arrows.push([at(center), at(tip)]);
        }
        _ => {}
    }
    out
}

pub fn color(gizmo: &PropGizmo) -> Color32 {
    gizmo
        .color
        .map_or(c::PROPS, |[r, g, b]| Color32::from_rgb(r, g, b))
}

/// What is written beside it: its label, else the field's key.
pub fn label<'a>(gizmo: &'a PropGizmo, key: &'a str) -> &'a str {
    if gizmo.label.is_empty() {
        key
    } else {
        &gizmo.label
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::Transform;

    fn placed() -> Transform {
        Transform {
            pos: [1.0, 2.0, 3.0],
            rot: [0.0, 90.0, 0.0],
            scale: [3.0, 0.5, 2.0],
            ..Transform::default()
        }
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < 1e-3
    }

    fn of(shape: GizmoShape) -> PropGizmo {
        shape.into()
    }

    /// In metres around the entity, turned with it; its scale changes them
    /// only when the schema says so.
    #[test]
    fn a_gizmo_turns_with_its_entity_and_is_scaled_when_asked() {
        let (t, at) = (placed(), Vec3::new(1.0, 2.0, 3.0));
        let m = t.matrix();
        let ends = |g: &PropGizmo, v: PropValue| -> Vec<Vec3> {
            let d = drawn(g, &v, &[], &m);
            assert!(d.arrows.is_empty());
            d.lines.into_iter().flatten().collect()
        };
        let ball = ends(&of(GizmoShape::Sphere), PropValue::F32(4.0));
        assert_eq!(ball.len(), 3 * 48 * 2);
        assert!(
            ball.iter()
                .all(|p| ((*p - at).dot(*p - at).sqrt() - 4.0).abs() < 1e-3)
        );
        // Twelve edges; a quarter turn about Y puts the X size along Z.
        let mut size = of(GizmoShape::Box);
        for (scaled, half) in [(false, [3.0, 2.0, 1.0]), (true, [6.0, 1.0, 3.0])] {
            size.scaled = scaled;
            let corners = ends(&size, PropValue::Vec3([2.0, 4.0, 6.0]));
            assert_eq!(corners.len(), 24);
            for p in corners {
                let d = p - at;
                let got = Vec3::new(d.x.abs(), d.y.abs(), d.z.abs());
                assert!(near(got, Vec3::new(half[0], half[1], half[2])), "{got:?}");
            }
        }
        // Where the entity's own axes put a point.
        let unit = Transform {
            scale: [1.0; 3],
            ..t
        };
        let there = |p: Vec3| unit.matrix().transform_point(p);
        let to = there(Vec3::new(1.0, 0.0, 2.0));
        let line = ends(&of(GizmoShape::Point), PropValue::Vec3([1.0, 0.0, 2.0]));
        assert!(near(line[0], at) && near(line[1], to), "{line:?}");
        let path = PropValue::Vec3s(vec![[0.0; 3], [1.0, 0.0, 2.0], [0.0; 3]]);
        let path = ends(&of(GizmoShape::Path), path);
        assert_eq!(path.len(), 4);
        assert!(near(path[1], to) && near(path[2], to));
        // Another type is another gizmo's.
        let none = drawn(&of(GizmoShape::Sphere), &PropValue::I32(1), &[], &m);
        assert_eq!(none, Drawn::default());
        // A flat entity has no direction to give: no NaN.
        let flat = Transform {
            scale: [1.0, 0.0, 1.0],
            ..t
        };
        let d = drawn(
            &of(GizmoShape::Sphere),
            &PropValue::F32(1.0),
            &[],
            &flat.matrix(),
        );
        assert!(d.lines.iter().flatten().all(|p| p.x.is_finite()));
    }

    /// The offset is another field of the block, and nothing without it.
    #[test]
    fn an_offset_is_another_fields_value() {
        let m = Mat34::IDENTITY;
        let block = [
            PropField::new("center", PropValue::Vec3([1.0, 2.0, 0.0])),
            PropField::new("r", PropValue::F32(1.0)),
        ];
        let mean = |g: &PropGizmo, v: PropValue, block: &[PropField]| {
            let ends: Vec<Vec3> = drawn(g, &v, block, &m)
                .lines
                .into_iter()
                .flatten()
                .collect();
            ends.iter().fold(Vec3::ZERO, |a, b| a + *b) * (1.0 / ends.len() as f32)
        };
        for (shape, v) in [
            (GizmoShape::Sphere, PropValue::F32(1.0)),
            (GizmoShape::Box, PropValue::Vec3([1.0; 3])),
            (
                GizmoShape::Path,
                PropValue::Vec3s(vec![[-1.0; 3], [1.0; 3]]),
            ),
        ] {
            let mut g = of(shape);
            g.offset = Some("center".into());
            let at = mean(&g, v.clone(), &block);
            assert!(near(at, Vec3::new(1.0, 2.0, 0.0)), "{shape:?} {at:?}");
            for none in [&block[1..], &[]] {
                assert!(near(mean(&g, v.clone(), none), Vec3::ZERO), "{shape:?}");
            }
            g.offset = Some("r".into());
            assert!(near(mean(&g, v, &block), Vec3::ZERO), "not a place");
        }
        // A point is from its offset, which it does not change.
        let mut g = of(GizmoShape::Point);
        g.offset = Some("center".into());
        let line = drawn(&g, &PropValue::Vec3([0.0, 1.0, 0.0]), &block, &m).lines[0];
        assert!(near(line[0], Vec3::new(1.0, 2.0, 0.0)));
        assert!(near(line[1], Vec3::new(1.0, 3.0, 0.0)));
    }

    #[test]
    fn an_arrow_says_which_way() {
        let m = placed().matrix();
        let at = Vec3::new(1.0, 2.0, 3.0);
        let arrows = |shape: GizmoShape, v: PropValue| {
            let mut g = of(shape);
            let none = drawn(&g, &v, &[], &m);
            assert!(none.arrows.is_empty());
            g.arrow = true;
            drawn(&g, &v, &[], &m).arrows
        };
        // A quarter turn about Y: the entity's +Z is the world's +X.
        for (shape, v, far) in [
            (GizmoShape::Sphere, PropValue::F32(2.0), 3.0),
            (GizmoShape::Box, PropValue::Vec3([1.0, 1.0, 4.0]), 3.0),
            (GizmoShape::Point, PropValue::Vec3([0.0, 0.0, 5.0]), 5.0),
        ] {
            let a = arrows(shape, v);
            assert_eq!(a.len(), 1);
            assert!(near(a[0][0], at), "{shape:?} {a:?}");
            assert!(near(a[0][1], at + Vec3::new(far, 0.0, 0.0)), "{a:?}");
        }
        let path = PropValue::Vec3s(vec![[0.0; 3], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0]]);
        let a = arrows(GizmoShape::Path, path);
        assert_eq!(a.len(), 2);
        assert!(near(a[0][1], a[1][0]) && near(a[0][0], at));
    }

    /// What the view draws is what a game walks: its points and its two
    /// answers read from the baked scene, in the space of its node.
    #[test]
    fn a_path_is_drawn_where_a_game_walks_it() {
        use trino_scene::schema::GizmoSwitch;
        let points = "[(0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (4.5, 1.0, 0.5), (0.0, 0.0, 6.0)]";
        let mut lengths = Vec::new();
        for (closed, smooth) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut scene = trino_scene::Scene::from_ron(&format!(
                r#"(version: 11, name: "s", entities: [(name: "guard",
                    transform: (pos: (1.0, 2.0, 3.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                    props: Some((kind: "rail", fields: [
                        (key: "stops", value: Vec3s({points})),
                        (key: "loop", value: Bool({closed})),
                        (key: "round", value: Bool({smooth})),
                    ])))])"#
            ))
            .unwrap();
            // (An exact rotation: one of angles alone is a thousandth off in
            // a node's matrix, ADR 0035 §17, and so would the game be.)
            let q = trino_core::Quat::from_euler_degrees([10.0, 50.0, -20.0]);
            let t = &mut scene.entities[0].transform;
            (t.rot, t.quat) = ([10.0, 50.0, -20.0], Some([q.x, q.y, q.z, q.w]));
            let (blob, warnings) = trino_scene::bake::to_tscn(&scene, &Default::default());
            assert!(warnings.is_empty(), "{warnings:?}");
            let baked = trino_core::scene::BakedScene::parse(blob.leak()).unwrap();
            let props = baked.props(0).unwrap();
            let shape = match props.get_bool("round") {
                Some(true) => PathShape::Smooth,
                _ => PathShape::Straight,
            };
            let list = props.get_list("stops").unwrap();
            let game = Path::new(list, shape, props.get_bool("loop") == Some(true));

            let e = &scene.entities[0];
            let world = e.transform.matrix();
            let block = &e.props.as_ref().unwrap().fields;
            let mut g = of(GizmoShape::Path);
            g.closed = GizmoSwitch::Field("loop".into());
            g.smooth = GizmoSwitch::Field("round".into());
            let lines = drawn(&g, &block[0].value, block, &world).lines;
            let each = if smooth { CURVE_LINES } else { 1 };
            assert_eq!(lines.len(), game.segments() * each);
            assert_eq!(game.segments(), if closed { 4 } else { 3 });
            for (i, l) in lines.iter().enumerate() {
                for (k, end) in l.iter().enumerate() {
                    let t = (i % each + k) as f32 / each as f32;
                    let there = world.transform_point(game.point(i / each, t).unwrap());
                    assert!(
                        near(*end, there),
                        "{closed} {smooth} {i}: {end:?} {there:?}"
                    );
                }
            }
            let PropValue::Vec3s(stops) = &block[0].value else {
                unreachable!()
            };
            let shown = path(&g, stops, block, &world).length();
            assert!((shown - game.length()).abs() < 1e-3, "{shown}");
            lengths.push(shown);
        }
        // (Four paths, none of them another one's.)
        lengths.sort_by(f32::total_cmp);
        assert!(lengths.windows(2).all(|w| w[1] - w[0] > 0.1), "{lengths:?}");
    }

    /// Without options it is what it was, to the bit, whatever the block has.
    #[test]
    fn a_path_without_options_is_open_and_straight() {
        let m = placed().matrix();
        let stops = vec![
            [0.1, 0.0, 0.3],
            [4.0, 0.7, 0.0],
            [4.0, 0.7, 0.0],
            [0.0, 2.0, 6.0],
        ];
        let g = of(GizmoShape::Path);
        let unscaled = frame(&g, &m);
        let at = |p: [f32; 3]| unscaled.transform_point(place(p));
        let was: Vec<_> = stops.windows(2).map(|w| [at(w[0]), at(w[1])]).collect();
        let block = ["closed", "smooth"].map(|k| PropField::new(k, PropValue::Bool(true)));
        assert_eq!(drawn(&g, &PropValue::Vec3s(stops), &block, &m).lines, was);
        for few in [vec![], vec![[1.0; 3]]] {
            assert_eq!(drawn(&g, &PropValue::Vec3s(few), &[], &m), Drawn::default());
        }
    }

    /// Stretched by its entity, it is the curve through the places its points
    /// are at, and not the stretched curve.
    #[test]
    fn a_scaled_path_goes_through_its_points_in_the_world() {
        use trino_scene::schema::GizmoSwitch;
        let m = placed().matrix();
        let stops = [[0.0; 3], [2.0, 0.0, 0.0], [2.0, 0.0, 2.0], [5.0, 1.0, 2.0]];
        let mut g = of(GizmoShape::Path);
        (g.scaled, g.smooth, g.arrow) = (true, GizmoSwitch::Always(true), true);
        let world = stops.map(|p| m.transform_point(place(p)));
        let want = Path::new(&world[..], PathShape::Smooth, false);
        let d = drawn(&g, &PropValue::Vec3s(stops.to_vec()), &[], &m);
        assert_eq!(d.lines.len(), 3 * (CURVE_LINES - 1));
        for (i, l) in d.lines.iter().enumerate() {
            let each = CURVE_LINES - 1;
            let t = (i % each) as f32 / CURVE_LINES as f32;
            assert!(near(l[0], want.point(i / each, t).unwrap()), "{i}");
        }
        // A head a segment, where it ends.
        assert_eq!(d.arrows.len(), 3);
        for (a, end) in d.arrows.iter().zip(&world[1..]) {
            assert!(near(a[1], *end) && !near(a[0], *end), "{a:?}");
        }
        let long = path(&g, &stops, &[], &m).length();
        assert!((long - want.length()).abs() < 1e-3);
        g.scaled = false;
        assert!((path(&g, &stops, &[], &m).length() - long).abs() > 1.0);
    }

    #[test]
    fn its_color_and_its_label_are_the_schemas() {
        let mut g = of(GizmoShape::Sphere);
        assert_eq!((color(&g), label(&g, "sight")), (c::PROPS, "sight"));
        g.color = Some([1, 2, 3]);
        g.label = "Sees you".into();
        assert_eq!(color(&g), Color32::from_rgb(1, 2, 3));
        assert_eq!(label(&g, "sight"), "Sees you");
    }
}
