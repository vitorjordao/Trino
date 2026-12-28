//! The exact rotation of a transform (`quat`, issue #327, ADR 0096): its bits
//! in the file, the matrix it gives, and the authoring-side read of a scene.

use std::collections::BTreeMap;

use trino_core::{EulerOrder, Quat, Vec3};
use trino_scene::{
    Entity, Library, Override, Prefab, PrefabInstance, Scene, Transform, TransformOverride,
    authored, resolve, rotation_mismatches,
};

/// Rotations no arithmetic would give back: not unit, signed zeros, the
/// smallest numbers, neighbors of 1.
const ODD: [[f32; 4]; 7] = [
    [-0.0, 0.0, -0.0, 1.0],
    [0.3, -0.2, 0.5, 0.8],
    [1.0e-45, -1.0e-40, 1.175_494_4e-38, -1.0],
    [0.0, 0.707_106_77, 0.0, 0.707_106_9],
    [3.0e7, 1.234_567_9e-7, -2.5e-20, 16_777_217.0],
    [0.999_999_94, 1.000_000_1, -0.1, f32::MIN_POSITIVE],
    [f32::MAX, f32::MIN, 1.0 / 3.0, -2.0 / 3.0],
];

fn bits<const N: usize>(v: [f32; N]) -> [u32; N] {
    v.map(f32::to_bits)
}

fn quats(e: &Entity) -> Option<[u32; 4]> {
    e.transform.quat.map(bits)
}

fn one(name: &str, quat: [f32; 4]) -> Entity {
    let mut e = Entity::new(name);
    e.transform.quat = Some(quat);
    e
}

/// xorshift: any bits, the same ones every run.
struct Any(u64);

impl Any {
    fn bits(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }

    /// Any finite `f32`, subnormals and signed zeros too.
    fn f32(&mut self) -> f32 {
        loop {
            let v = f32::from_bits(self.bits());
            if v.is_finite() {
                return v;
            }
        }
    }
}

#[test]
fn the_bits_come_back_after_a_save_that_edited_something_else() {
    let mut s = Scene::new("bits");
    for (i, q) in ODD.iter().enumerate() {
        s.entities.push(one(&format!("e{i}"), *q));
    }
    s.entities.push(Entity::new("other"));
    let disk = s.to_ron();
    let back = Scene::from_ron(&disk).unwrap();
    let mut edited = back.clone();
    edited.entities[ODD.len()]
        .transform
        .set_rot([1.0, 2.0, 3.0]);
    let saved = edited.to_ron_over(&disk);
    let again = Scene::from_ron(&saved).unwrap();
    for (i, q) in ODD.iter().enumerate() {
        assert_eq!(quats(&back.entities[i]), Some(bits(*q)), "{q:?}");
        assert_eq!(quats(&again.entities[i]), Some(bits(*q)), "{q:?}");
    }
    assert_eq!(again.entities[ODD.len()].transform.quat, None);
    // As a person or a tool writes them, on one line, kept as they are.
    let hand = r#"(version: 12, name: "h", entities: [
    (name: "a", transform: (pos: (0, 0, 0), rot: (0, 90, 0), quat: (-0.0, 0.70710677, 0, 0.7071069), scale: (1, 1, 1))), // a
    (name: "b"),
])"#;
    let mut s = Scene::from_ron(hand).unwrap();
    let q = [-0.0, 0.707_106_77, 0.0, 0.707_106_9];
    assert_eq!(quats(&s.entities[0]), Some(bits(q)));
    s.entities[1].visible = false;
    let saved = s.to_ron_over(hand);
    let line = |t: &str| t.lines().nth(1).unwrap().to_string();
    assert_eq!(line(&saved), line(hand));
}

/// `f32`s in RON are exact both ways: the positions and scales of a scene as
/// well.
#[test]
fn any_position_rotation_and_scale_comes_back_with_its_bits() {
    let mut any = Any(0x9e37_79b9_7f4a_7c15);
    let mut s = Scene::new("any");
    for i in 0..4000 {
        let mut e = Entity::new(format!("e{i}"));
        e.transform = Transform {
            pos: std::array::from_fn(|_| any.f32()),
            rot: std::array::from_fn(|_| any.f32()),
            quat: Some(std::array::from_fn(|_| any.f32())),
            scale: std::array::from_fn(|_| any.f32()),
        };
        s.entities.push(e);
    }
    s.entities[0].transform.pos = [-0.0, 0.0, f32::from_bits(1)];
    let back = Scene::from_ron(&s.to_ron()).unwrap();
    for (a, b) in s.entities.iter().zip(&back.entities) {
        let (a, b) = (&a.transform, &b.transform);
        assert_eq!(bits(a.pos), bits(b.pos));
        assert_eq!(bits(a.rot), bits(b.rot));
        assert_eq!(bits(a.scale), bits(b.scale));
        assert_eq!(a.quat.map(bits), b.quat.map(bits));
    }
}

/// A file says the lowest version that holds it: without an exact rotation it
/// is the file it was.
#[test]
fn only_a_file_with_an_exact_rotation_has_the_new_version() {
    let mut s = Scene::new("v");
    s.entities.push(Entity::new("a"));
    let plain = s.to_ron();
    assert!(plain.contains("version: 11,") && !plain.contains("quat"));
    s.entities[0].children.push(one("b", ODD[0]));
    let exact = s.to_ron();
    assert!(exact.contains("version: 12,"), "{exact}");
    // Over the old file, and back again to its bytes.
    let over = s.to_ron_over(&plain);
    assert!(over.contains("version: 12,"), "{over}");
    s.entities[0].children.clear();
    assert_eq!(s.to_ron_over(&over), plain);
    // Every older version migrates to no exact rotation.
    for v in 2..=11 {
        let old = Scene::from_ron(&plain.replace("version: 11", &format!("version: {v}")));
        assert_eq!(old.as_ref(), Ok(&s), "v{v}");
    }
    assert!(Scene::from_ron("(version: 13, name: \"n\")").is_err());

    let mut p = Prefab::new(Entity::new("p"));
    assert!(p.to_ron().contains("version: 9,"));
    let mut inst = Entity::new("i");
    inst.prefab = Some(PrefabInstance::new("prefabs/x"));
    inst.prefab.as_mut().unwrap().overrides.push(Override {
        transform: TransformOverride {
            quat: Some(ODD[1]),
            ..Default::default()
        },
        ..Default::default()
    });
    p.root.children.push(inst);
    let text = p.to_ron();
    assert!(text.contains("version: 10,"), "{text}");
    assert_eq!(Prefab::from_ron(&text), Ok(p));
}

#[test]
fn turning_changes_both_forms_and_the_same_angles_change_nothing() {
    let mut t = Transform {
        rot: [10.0, 20.0, 30.0],
        quat: Some(ODD[1]),
        ..Default::default()
    };
    t.set_rot([10.0, 20.0, 30.0]);
    assert_eq!(t.quat.map(bits), Some(bits(ODD[1])));
    t.set_rot([10.0, 21.0, 30.0]);
    let q = Quat::from_euler_degrees([10.0, 21.0, 30.0]);
    assert_eq!(t.rot, [10.0, 21.0, 30.0]);
    assert_eq!(t.quat, Some([q.x, q.y, q.z, q.w]));
    // One without an exact rotation stays without.
    let mut t = Transform::default();
    t.set_rot([10.0, 21.0, 30.0]);
    assert_eq!((t.rot, t.quat), ([10.0, 21.0, 30.0], None));
}

/// `m * p` in 64 bits, for a unit quaternion worked out in 64 bits.
fn exact(q: [f64; 4], p: [f64; 3]) -> [f64; 3] {
    let [x, y, z, w] = q;
    let n = 2.0 / (x * x + y * y + z * z + w * w);
    [
        (1.0 - n * (y * y + z * z)) * p[0]
            + n * (x * y - w * z) * p[1]
            + n * (x * z + w * y) * p[2],
        n * (x * y + w * z) * p[0]
            + (1.0 - n * (x * x + z * z)) * p[1]
            + n * (y * z - w * x) * p[2],
        n * (x * z - w * y) * p[0]
            + n * (y * z + w * x) * p[1]
            + (1.0 - n * (x * x + y * y)) * p[2],
    ]
}

#[test]
fn a_part_far_from_its_parent_is_nearer_its_place_with_the_quaternion() {
    let at = [812.5f32, -40.25, 655.0];
    let (mut worst_exact, mut worst_angles) = (0.0f64, 0.0f64);
    let mut closer = 0;
    let mut any = Any(77);
    for _ in 0..200 {
        let raw: [f32; 4] = std::array::from_fn(|_| (any.bits() % 2001) as f32 / 1000.0 - 1.0);
        let q = Transform {
            quat: Some(raw),
            ..Default::default()
        };
        let q = q.exact_rotation().unwrap();
        let e = q.to_euler(EulerOrder::Xyz);
        let place = |quat| {
            let mut far = Entity::new("far").at(at);
            far.model = Some(trino_scene::ModelComponent::new("models/x"));
            let mut parent = Entity::new("parent");
            parent.transform.rot = [e.x, e.y, e.z].map(f32::to_degrees);
            parent.transform.quat = quat;
            parent.children.push(far);
            let mut s = Scene::new("far");
            s.entities.push(parent);
            let r = resolve(&s, &Library::default(), 0.0);
            assert_eq!(r.warnings, [""; 0]);
            r.items[1].matrix.transform_point(Vec3::ZERO)
        };
        let want = exact([q.x, q.y, q.z, q.w].map(f64::from), at.map(f64::from));
        let off = |p: Vec3| {
            let d = [p.x, p.y, p.z].map(f64::from);
            (0..3).map(|i| (d[i] - want[i]).powi(2)).sum::<f64>().sqrt()
        };
        let (a, b) = (off(place(Some([q.x, q.y, q.z, q.w]))), off(place(None)));
        closer += usize::from(a < b);
        (worst_exact, worst_angles) = (worst_exact.max(a), worst_angles.max(b));
    }
    println!("at 1 km: {worst_exact:.6} m with `quat`, {worst_angles:.6} m with `rot`");
    assert!(worst_exact < 4e-4, "{worst_exact}");
    assert!(worst_angles > 4.0 * worst_exact, "{worst_angles}");
    assert!(closer > 190, "{closer} of 200");
}

/// A quaternion of any length is the rotation it names, not a scale.
#[test]
fn a_quaternion_that_is_not_unit_does_not_scale() {
    let unit = Transform {
        quat: Some([0.0, 0.6, 0.0, 0.8]),
        ..Default::default()
    };
    for k in [1.0e-30f32, 1.0e-3, 3.0, 1.0e30] {
        let t = Transform {
            quat: Some([0.0, 0.6 * k, 0.0, 0.8 * k]),
            ..Default::default()
        };
        for (a, b) in t.matrix().m.iter().zip(&unit.matrix().m) {
            for (a, b) in a.iter().zip(b) {
                assert!((a - b).abs() < 1e-6, "{k}");
            }
        }
    }
}

/// What is no rotation goes by the angles and says so, and two rotations in
/// one transform are said, on hidden entities and overrides too.
#[test]
fn bad_and_contradicting_rotations_are_said() {
    let turned = Transform {
        rot: [0.0, 90.0, 0.0],
        ..Default::default()
    };
    for bad in [[0.0; 4], [f32::NAN, 0.0, 0.0, 1.0], [f32::INFINITY; 4]] {
        let mut e = Entity::new("e");
        e.transform = Transform {
            quat: Some(bad),
            ..turned
        };
        assert_eq!(e.transform.matrix(), turned.matrix());
        let mut s = Scene::new("s");
        s.entities.push(e);
        let r = resolve(&s, &Library::default(), 0.0);
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].starts_with("e: its `quat` is not a rotation"));
    }

    let ok = Quat::from_euler_degrees([10.0, 20.0, 30.0]);
    let quat = [ok.x, ok.y, ok.z, ok.w];
    let with = |name: &str, y: f32, sign: f32| {
        // (`q` and `-q` are one rotation.)
        let mut e = one(name, quat.map(|v| v * sign));
        e.transform.rot = [10.0, y, 30.0];
        e
    };
    let mut hidden = with("hidden", 20.0, 1.0);
    hidden.visible = false;
    hidden.children.push(with("wrong", 21.0, 1.0));
    hidden.children.push(with("near", 20.05, 1.0));
    hidden.children.push(with("negated", 20.0, -1.0));
    let mut root = Entity::new("p");
    root.children.push(Entity::new("part"));
    let prefabs = BTreeMap::from([("prefabs/p".to_string(), Prefab::new(root))]);
    let mut inst = Entity::new("inst");
    inst.prefab = Some(PrefabInstance::new("prefabs/p"));
    inst.prefab.as_mut().unwrap().overrides.push(Override {
        target: "part".into(),
        transform: TransformOverride {
            rot: Some([0.0; 3]),
            quat: Some(quat),
            ..Default::default()
        },
        ..Default::default()
    });
    hidden.children.push(inst);
    let mut out = Vec::new();
    rotation_mismatches(&hidden, "", &prefabs, &mut out);
    assert_eq!(out.len(), 2, "{out:?}");
    let said = &out[0];
    assert!(
        said.starts_with("hidden/wrong: `rot` and `quat` are "),
        "{said}"
    );
    assert!(out[1].starts_with("hidden/inst: the override of `part`: "));
}

/// An override of the turn is one override with two forms.
#[test]
fn an_override_replaces_both_forms_of_a_part() {
    let mut part = one("part", ODD[1]);
    part.transform.rot = [1.0, 2.0, 3.0];
    let over = |o: TransformOverride| o.over(part.transform);
    let kept = over(TransformOverride {
        pos: Some([1.0; 3]),
        ..Default::default()
    });
    assert_eq!((kept.rot, kept.quat), ([1.0, 2.0, 3.0], Some(ODD[1])));
    let angles = over(TransformOverride {
        rot: Some([0.0, 90.0, 0.0]),
        ..Default::default()
    });
    assert_eq!((angles.rot, angles.quat), ([0.0, 90.0, 0.0], None));
    let q = [0.0, 0.5, 0.0, 0.866_025_4];
    let exact = over(TransformOverride {
        quat: Some(q),
        ..Default::default()
    });
    assert_eq!(exact.quat, Some(q));
    assert!((exact.rot[1] - 60.0).abs() < 1e-3, "{:?}", exact.rot);
}

/// Everything a project's own bake needs, with no `resolve`: hidden entities,
/// what is under them, prefab parts, names shared by siblings.
#[test]
fn authored_has_every_entity_with_its_parent_and_exact_place() {
    let mut lamp = one("lamp", ODD[0]);
    lamp.children.push(one("bulb", ODD[1]));
    lamp.children[0].visible = false;
    let mut holder = Entity::new("holder");
    holder.children.push(Entity::new("slot"));
    holder.children[0].prefab = Some(PrefabInstance::new("prefabs/lamp"));
    let mut lib = Library::default();
    lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(lamp));
    lib.prefabs
        .insert("prefabs/holder".into(), Prefab::new(holder));

    let mut s = Scene::new("s");
    let mut off = one("off", ODD[2]);
    off.visible = false;
    off.children.push(one("twin", ODD[3]));
    off.children.push(one("twin", ODD[5]));
    s.entities.push(off);
    let mut inst = Entity::new("inst");
    inst.prefab = Some(PrefabInstance::new("prefabs/holder"));
    inst.children.push(Entity::new("own"));
    s.entities.push(inst);
    let mut lost = Entity::new("lost");
    lost.prefab = Some(PrefabInstance::new("prefabs/none"));
    s.entities.push(lost);

    let all = authored(&s, &lib);
    let list: Vec<_> = all
        .entities
        .iter()
        .map(|e| (e.name.as_str(), e.parent, e.prefab_root, e.shown))
        .collect();
    let want = [
        ("off", None, None, false),
        ("off/twin", Some(0), None, false),
        ("off/twin", Some(0), None, false),
        ("inst", None, None, true),
        ("inst/holder", Some(3), Some(4), true),
        ("inst/holder/slot", Some(4), Some(4), true),
        ("inst/holder/slot/lamp", Some(5), Some(6), true),
        ("inst/holder/slot/lamp/bulb", Some(6), Some(6), false),
        ("inst/own", Some(3), None, true),
        ("lost", None, None, true),
    ];
    assert_eq!(list, want);
    let place = |i: usize| quats(&all.entities[i].entity);
    assert_eq!(place(2), Some(bits(ODD[5])));
    assert_eq!(place(7), Some(bits(ODD[1])));
    assert_eq!(all.entities[2].owner, [0, 1]);
    assert_eq!(all.entities[7].owner, [1]);
    assert_eq!(all.problems, ["lost: unknown prefab `prefabs/none`"]);
    // What is shown, in the order the drawing has it.
    let r = resolve(&s, &lib, 0.0);
    let drawn: Vec<&str> = r.items.iter().map(|i| i.name.as_str()).collect();
    let shown = all.entities.iter().filter(|e| e.shown);
    assert_eq!(shown.map(|e| e.name.as_str()).collect::<Vec<_>>(), drawn);
}
