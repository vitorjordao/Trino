//! The deformation test (`trino_asset_pipeline::bend`, issue #393): limbs
//! thin as the formula of linear blending says, one loop is told from three,
//! a part that crosses another in one frame of one clip is found with the
//! clip and the time, feet that sink or float and borders that open too, and
//! a model's own settings change no baked byte.

mod common;

use std::path::Path;

use common::Gltf;
use trino_asset_pipeline::bend::sheet::render_sheet_rgba;
use trino_asset_pipeline::bend::{
    BendDecl, BendInput, BendLimitsOverride, BendMode, BendOptions, BendReport, JointBend, RomSpec,
    analyze,
};
use trino_asset_pipeline::{Manifest, ModelOptions, Platform, SkinBudget, bake_model};

type Weights = Vec<(u16, f32)>;

/// One material's triangles.
#[derive(Default)]
struct Skin {
    name: &'static str,
    pos: Vec<[f32; 3]>,
    nrm: Vec<[f32; 3]>,
    on: Vec<Weights>,
    idx: Vec<u16>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Closed,
    Open,
}

impl Skin {
    fn new(name: &'static str) -> Skin {
        Skin {
            name,
            ..Skin::default()
        }
    }

    /// A tube along `axis` (0 x, 1 y, 2 z) from `at`: a ring at each distance.
    fn tube(
        &mut self,
        at: [f32; 3],
        axis: usize,
        radius: f32,
        sides: usize,
        ends: Ends,
        rings: &[(f32, Weights)],
    ) {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let base = self.pos.len();
        for (far, on) in rings {
            for s in 0..sides {
                let a = s as f32 / sides as f32 * std::f32::consts::TAU;
                let mut n = [0.0; 3];
                (n[u], n[v]) = (a.cos(), a.sin());
                let mut p = at;
                p[axis] += far;
                p[u] += n[u] * radius;
                p[v] += n[v] * radius;
                self.pos.push(p);
                self.nrm.push(n);
                self.on.push(on.clone());
            }
        }
        let up = rings[1].0 > rings[0].0;
        let mut tri = |a: usize, b: usize, c: usize| {
            let t = if up { [a, b, c] } else { [a, c, b] };
            self.idx.extend(t.map(|i| (base + i) as u16));
        };
        for r in 0..rings.len() - 1 {
            for s in 0..sides {
                let (a, b) = (r * sides + s, r * sides + (s + 1) % sides);
                tri(a, b, a + sides);
                tri(b, b + sides, a + sides);
            }
        }
        if ends == Ends::Closed {
            let last = (rings.len() - 1) * sides;
            for s in 1..sides - 1 {
                tri(0, s + 1, s);
                tri(last, last + s, last + s + 1);
            }
        }
    }
}

struct Rig {
    /// Name, parent, where in the model.
    joints: Vec<(&'static str, Option<usize>, [f32; 3])>,
    skins: Vec<Skin>,
    clips: Vec<Clip>,
}

/// A clip of one joint: turned about z (degrees) or moved along y (metres),
/// one value a frame at 10 fps.
struct Clip {
    name: &'static str,
    joint: usize,
    turn: bool,
    keys: Vec<f32>,
}

const FPS: f32 = 10.0;

impl Rig {
    fn write(&self, path: &Path) {
        let mut g = Gltf::new();
        let mut prims = Vec::new();
        for s in &self.skins {
            let p = g.f32s("VEC3", s.pos.as_flattened());
            let n = g.f32s("VEC3", s.nrm.as_flattened());
            let slot = |k: usize| move |w: &Weights| w.get(k).copied().unwrap_or((0, 0.0));
            let four = |w: &Weights| [0, 1, 2, 3].map(|k| slot(k)(w));
            let j: Vec<u16> = s.on.iter().flat_map(|w| four(w).map(|x| x.0)).collect();
            let w: Vec<f32> = s.on.iter().flat_map(|w| four(w).map(|x| x.1)).collect();
            let (j, w) = (g.u16s("VEC4", &j), g.f32s("VEC4", &w));
            let i = g.u16s("SCALAR", &s.idx);
            prims.push(format!(
                r#"{{"attributes": {{"POSITION": {p}, "NORMAL": {n}, "JOINTS_0": {j}, "WEIGHTS_0": {w}}}, "indices": {i}, "material": {}}}"#,
                prims.len()
            ));
        }
        let ibm: Vec<f32> = (self.joints.iter())
            .flat_map(|(_, _, [x, y, z])| {
                let r = |a: f32, b: f32, c: f32| [a, b, c, 0.0];
                let t = [-x, -y, -z, 1.0];
                [r(1.0, 0.0, 0.0), r(0.0, 1.0, 0.0), r(0.0, 0.0, 1.0), t].concat()
            })
            .collect();
        let ibm = g.f32s("MAT4", &ibm);
        let list = |v: Vec<String>| v.join(",\n");
        let of = |p: usize| (0..self.joints.len()).filter(move |&k| self.joints[k].1 == Some(p));
        let local = |j: usize| {
            let (_, parent, at) = self.joints[j];
            let from = parent.map_or([0.0; 3], |p| self.joints[p].2);
            [at[0] - from[0], at[1] - from[1], at[2] - from[2]]
        };
        let mut nodes: Vec<String> = (0..self.joints.len())
            .map(|j| {
                let kids: Vec<String> = of(j).map(|k| k.to_string()).collect();
                let kids = match kids.is_empty() {
                    true => String::new(),
                    false => format!(r#", "children": [{}]"#, kids.join(",")),
                };
                let name = self.joints[j].0;
                format!(
                    r#"{{"name": "{name}", "translation": {:?}{kids}}}"#,
                    local(j)
                )
            })
            .collect();
        nodes.push(r#"{"name": "body", "mesh": 0, "skin": 0}"#.into());
        let clips: Vec<String> = (self.clips.iter())
            .map(|c| {
                let times: Vec<f32> = (0..c.keys.len()).map(|k| k as f32 / FPS).collect();
                let t = g.f32s("SCALAR", &times);
                let (kind, out) = if c.turn {
                    let half = |d: f32| d.to_radians() * 0.5;
                    let q = c.keys.iter().flat_map(|&d| [0.0, 0.0, half(d).sin(), half(d).cos()]);
                    ("rotation", g.f32s("VEC4", &q.collect::<Vec<f32>>()))
                } else {
                    let [x, y, z] = local(c.joint);
                    let p = c.keys.iter().flat_map(|&d| [x, y + d, z]);
                    ("translation", g.f32s("VEC3", &p.collect::<Vec<f32>>()))
                };
                format!(
                    r#"{{"name": "{}", "samplers": [{{"input": {t}, "output": {out}}}], "channels": [{{"sampler": 0, "target": {{"node": {}, "path": "{kind}"}}}}]}}"#,
                    c.name, c.joint
                )
            })
            .collect();
        let materials = list(
            (self.skins.iter())
                .map(|s| format!(r#"{{"name": "{}"}}"#, s.name))
                .collect(),
        );
        let joints: Vec<String> = (0..self.joints.len()).map(|j| j.to_string()).collect();
        let clips = match clips.is_empty() {
            true => String::new(),
            false => format!(",\n\"animations\": [{}]", list(clips)),
        };
        g.write(
            path,
            &format!(
                r#""scene": 0, "scenes": [{{"nodes": [0, {}]}}],
"nodes": [{}],
"materials": [{materials}],
"skins": [{{"joints": [{}], "inverseBindMatrices": {ibm}}}],
"meshes": [{{"primitives": [{}]}}]{clips}"#,
                self.joints.len(),
                list(nodes),
                joints.join(","),
                list(prims)
            ),
        );
    }

    fn input(&self, platform: Platform) -> BendInput {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rig.gltf");
        self.write(&path);
        BendInput::bake(&path, &smooth(platform)).unwrap()
    }

    fn bend(&self, opts: &BendOptions) -> BendReport {
        analyze(&self.input(Platform::Pc), opts).unwrap()
    }
}

fn smooth(platform: Platform) -> ModelOptions {
    ModelOptions {
        smooth: true,
        weights: 4,
        submeshes: true,
        anim_fps: FPS,
        budget: SkinBudget::of(platform),
        ..ModelOptions::default()
    }
}

/// An arm along +x with its elbow at x = 1. `rings` are measured from the
/// elbow, with the forearm's share of each.
fn arm(rings: &[(f32, f32)]) -> Rig {
    let mut skin = Skin::new("skin");
    let rings: Vec<(f32, Weights)> = rings
        .iter()
        .map(|&(x, w)| (1.0 + x, vec![(0, 1.0 - w), (1, w)]))
        .collect();
    skin.tube([0.0; 3], 0, 0.1, 24, Ends::Closed, &rings);
    Rig {
        joints: vec![
            ("leftUpperArm", None, [0.0; 3]),
            ("leftLowerArm", Some(0), [1.0, 0.0, 0.0]),
            ("leftHand", Some(1), [2.0, 0.0, 0.0]),
        ],
        skins: vec![skin],
        clips: Vec::new(),
    }
}

/// One range of one joint.
fn only(joint: &str, axis: &str, deg: f32, kind: &str) -> BendOptions {
    let rom = format!(
        "(version: 1, joints: [(joint: \"{joint}\", axis: {axis}, min_deg: 0.0, max_deg: {deg:.1}, kind: {kind})])"
    );
    BendOptions {
        mode: BendMode::RangeOnly,
        rom: RomSpec::parse(&rom).unwrap(),
        rom_steps: 1,
        ..BendOptions::default()
    }
}

fn joint<'a>(r: &'a BendReport, name: &str) -> &'a JointBend {
    r.joints
        .iter()
        .find(|j| j.joint == name)
        .unwrap_or_else(|| panic!("no {name}:\n{}", r.text()))
}

/// Equal weights as far from the elbow as it is measured.
const EVEN: [(f32, f32); 6] = [
    (-0.95, 0.0),
    (-0.4, 0.5),
    (-0.2, 0.5),
    (0.2, 0.5),
    (0.4, 0.5),
    (0.95, 1.0),
];

#[test]
fn a_cylinder_thins_as_the_formula_says() {
    let input = arm(&EVEN).input(Platform::Pc);
    for deg in [30.0f32, 60.0, 90.0, 120.0, 150.0] {
        let floor = (deg.to_radians() * 0.5).cos();
        let r = analyze(&input, &only("leftLowerArm", "Hinge", deg, "Bend")).unwrap();
        let j = joint(&r, "leftLowerArm");
        let width = j.width_ratio.unwrap();
        assert!((j.floor - floor).abs() < 1e-5);
        assert!(
            (width / floor - 1.0).abs() < 0.01,
            "bent {deg}: {width} against {floor}"
        );

        let r = analyze(&input, &only("leftLowerArm", "Twist", deg, "Twist")).unwrap();
        let j = joint(&r, "leftLowerArm");
        let area = j.area_ratio.unwrap();
        assert!((j.floor - floor * floor).abs() < 1e-5);
        assert!(
            (area / (floor * floor) - 1.0).abs() < 0.01,
            "twisted {deg}: {area}"
        );
    }
}

#[test]
fn one_loop_at_the_elbow_is_told_from_three() {
    let bend = only("leftLowerArm", "Hinge", 90.0, "Bend");
    let ends = [(-0.95, 0.0), (0.95, 1.0)];
    let with = |loops: &[(f32, f32)]| {
        let rings = [&ends[..1], loops, &ends[1..]].concat();
        joint(&arm(&rings).bend(&bend), "leftLowerArm").clone()
    };
    let one = with(&[(0.0, 0.5)]);
    let three = with(&[(-0.12, 0.0), (0.0, 0.5), (0.12, 1.0)]);
    let (a, b) = (one.kept.unwrap(), three.kept.unwrap());
    assert!(b > a + 0.08, "one keeps {a}, three keep {b}");
    // At the crease itself both are at the floor: loops cannot help there.
    for j in [&one, &three] {
        assert!((j.width_ratio.unwrap() - j.floor).abs() < 0.08, "{j:?}");
    }
}

#[test]
fn past_the_floor_it_asks_for_a_helper_joint_and_for_loops_only_before_it() {
    let r = arm(&EVEN).bend(&only("leftLowerArm", "Hinge", 150.0, "Bend"));
    let j = joint(&r, "leftLowerArm");
    assert!(!r.ok && j.advice.contains("helper joint"), "{}", r.text());
    assert!(!j.advice.contains("more loops"), "{}", j.advice);
}

#[test]
fn each_platform_bends_with_the_weights_it_draws_with() {
    // Three joints on the crease: the consoles keep the two heaviest.
    let mut rig = arm(&EVEN);
    let mid = rig.skins[0].on.len() / 2;
    rig.skins[0].on[mid] = vec![(0, 0.4), (1, 0.35), (2, 0.25)];
    let bend = only("leftLowerArm", "Hinge", 90.0, "Bend");
    let of = |p| analyze(&rig.input(p), &bend).unwrap();
    assert_eq!(of(Platform::Pc).weights, 4);
    assert_eq!(of(Platform::Web).weights, 4);
    assert_eq!(
        (
            of(Platform::N64).weights,
            of(Platform::N64).platform.as_str()
        ),
        (2, "n64")
    );
    assert_eq!(of(Platform::N3ds).weights, 2);
}

/// The arm in a sleeve that hangs from the upper arm and ends past the elbow.
fn sleeved(clips: Vec<Clip>) -> Rig {
    let mut rig = arm(&[
        (-0.95, 0.0),
        (-0.1, 0.0),
        (0.0, 0.5),
        (0.1, 1.0),
        (0.95, 1.0),
    ]);
    let mut sleeve = Skin::new("sleeve");
    let ring = |x: f32| (x, vec![(0, 1.0)]);
    sleeve.tube(
        [0.0; 3],
        0,
        0.14,
        24,
        Ends::Open,
        &[0.2, 0.6, 1.0, 1.3].map(ring),
    );
    rig.skins.push(sleeve);
    rig.clips = clips;
    rig
}

fn wave(name: &'static str, bent: Option<usize>) -> Clip {
    let keys = (0..12)
        .map(|f| if Some(f) == bent { 35.0 } else { 2.0 })
        .collect();
    Clip {
        name,
        joint: 1,
        turn: true,
        keys,
    }
}

#[test]
fn a_sleeve_that_crosses_an_arm_in_one_frame_is_found() {
    let opts = BendOptions {
        mode: BendMode::ClipOnly("wave".into()),
        pairs: vec![["sleeve".into(), "skin".into()]],
        ..BendOptions::default()
    };
    let r = sleeved(vec![wave("calm", None), wave("wave", Some(7))]).bend(&opts);
    let p = &r.pairs[0];
    assert!(!p.ok && !r.ok && p.poses == 1, "{}", r.text());
    assert_eq!(p.clip.as_deref(), Some("wave"));
    assert!((p.time.unwrap() - 0.7).abs() < 1e-3, "{:?}", p.time);
    assert!(p.depth > 0.01 && p.depth < 0.2, "{}", p.depth);
    assert!(r.text().contains("clip `wave` at 0.70 s"), "{}", r.text());

    // The other clip never does, and says so.
    let calm = BendOptions {
        mode: BendMode::ClipOnly("calm".into()),
        ..opts
    };
    let r = sleeved(vec![wave("calm", None), wave("wave", Some(7))]).bend(&calm);
    assert!(r.pairs[0].ok && r.pairs[0].depth == 0.0, "{}", r.text());
}

#[test]
fn a_name_that_is_no_part_is_an_error_that_says_it() {
    let opts = BendOptions {
        pairs: vec![["sleeve".into(), "coat".into()]],
        ..BendOptions::default()
    };
    let e = analyze(&sleeved(Vec::new()).input(Platform::Pc), &opts).unwrap_err();
    assert!(e.contains("`coat`"), "{e}");
    let opts = BendOptions {
        mode: BendMode::ClipOnly("jump".into()),
        ..BendOptions::default()
    };
    let e = analyze(
        &sleeved(vec![wave("wave", None)]).input(Platform::Pc),
        &opts,
    )
    .unwrap_err();
    assert!(e.contains("`jump`") && e.contains("wave"), "{e}");
}

/// A block on the ground that a clip moves up and down.
fn post(clips: Vec<Clip>) -> Rig {
    let mut skin = Skin::new("skin");
    let ring = |y: f32| (y, vec![(0, 1.0)]);
    skin.tube(
        [0.0; 3],
        1,
        0.2,
        8,
        Ends::Closed,
        &[0.0, 0.5, 1.0].map(ring),
    );
    Rig {
        joints: vec![("hips", None, [0.0, 0.5, 0.0])],
        skins: vec![skin],
        clips,
    }
}

#[test]
fn feet_that_sink_or_float_are_found_with_their_time() {
    let clip = |name, keys: &[f32]| Clip {
        name,
        joint: 0,
        turn: false,
        keys: keys.to_vec(),
    };
    let rig = post(vec![
        clip("walk", &[0.0, 0.005, 0.0, -0.005]),
        clip("squat", &[0.0, 0.0, -0.06, 0.0]),
        clip("hop", &[0.0, 0.2, 0.1, 0.0]),
    ]);
    let mut opts = BendOptions::default();
    let r = rig.bend(&opts);
    let of = |r: &BendReport, n: &str| {
        r.clips
            .iter()
            .find(|c| c.name == n)
            .unwrap()
            .failures
            .join(", ")
    };
    assert_eq!(of(&r, "walk"), "");
    assert!(
        of(&r, "squat").contains("sinks 60.0 mm into the ground at 0.20 s"),
        "{}",
        r.text()
    );
    assert!(
        of(&r, "hop").contains("floats 200.0 mm over the ground at 0.10 s"),
        "{}",
        r.text()
    );

    // A clip that says it jumps may float.
    opts.airborne.push("hop".into());
    assert_eq!(of(&rig.bend(&opts), "hop"), "");
    opts.airborne.push("fly".into());
    assert!(rig.bend(&opts).warnings.iter().any(|w| w.contains("`fly`")));
}

#[test]
fn borders_that_touch_at_rest_and_part_are_found() {
    // An arm of two open tubes that meet a little before the elbow.
    let build = |same: bool| {
        let mut rig = arm(&EVEN);
        let (mut upper, mut lower) = (Skin::new("upper"), Skin::new("lower"));
        let on = |w: f32| vec![(0u16, 1.0 - w), (1, w)];
        let shared = |own: f32| if same { 0.5 } else { own };
        upper.tube(
            [0.0; 3],
            0,
            0.1,
            16,
            Ends::Open,
            &[(0.1, on(0.0)), (0.9, on(shared(0.0)))],
        );
        lower.tube(
            [0.0; 3],
            0,
            0.1,
            16,
            Ends::Open,
            &[(0.9, on(shared(1.0))), (1.9, on(1.0))],
        );
        rig.skins = vec![upper, lower];
        rig.bend(&only("leftLowerArm", "Hinge", 45.0, "Bend"))
    };
    let torn = build(false);
    assert!(
        torn.tears.iter().any(|t| !t.ok && t.gap > 0.02),
        "{}",
        torn.text()
    );
    assert!(
        joint(&torn, "leftLowerArm")
            .advice
            .contains("both sides of the seam")
    );
    let whole = build(true);
    assert!(whole.tears.iter().all(|t| t.ok), "{}", whole.text());
}

#[test]
fn crossfades_past_the_cap_are_counted_not_forgotten() {
    let clips = ["a", "b", "c"].map(|n| wave(n, Some(3))).into();
    let rig = sleeved(clips);
    let mut opts = BendOptions::default();
    let r = rig.bend(&opts);
    // Three pairs of clips, four phases, three weights.
    assert_eq!((r.crossfades, r.crossfades_skipped), (36, 0));
    opts.max_crossfades = 10;
    let r = rig.bend(&opts);
    assert_eq!((r.crossfades, r.crossfades_skipped), (10, 26));
    assert!(r.text().contains("26 skipped"), "{}", r.text());
    opts.max_frames_per_clip = 5;
    let r = rig.bend(&opts);
    assert_eq!(r.clips[0].step, 3);
    assert!(r.text().contains("1 in 3 tested"), "{}", r.text());
}

#[test]
fn a_bad_range_file_names_the_joint() {
    let parse = |range: &str| {
        RomSpec::parse(&format!(
            "(\n version: 1,\n joints: [\n  (joint: \"jaw\", axis: Hinge, min_deg: 0.0, max_deg: 30.0, kind: Bend),\n  {range},\n ],\n)"
        ))
        .unwrap_err()
    };
    for (bad, why) in [
        (
            "(joint: \"leftHand\", axis: Hnge, min_deg: 0.0, max_deg: 9.0, kind: Bend)",
            "Hnge",
        ),
        (
            "(joint: \"leftHand\", axis: Hinge, min_deg: 0.0, kind: Bend)",
            "max_deg",
        ),
        (
            "(joint: \"leftHand\", axis: Hinge, min_deg: 50.0, max_deg: 9.0, kind: Bend)",
            "exceeds",
        ),
        (
            "(joint: \"leftHand\", axis: Hinge, min_deg: 0.0, max_deg: 400.0, kind: Bend)",
            "360",
        ),
    ] {
        let e = parse(bad);
        assert!(e.contains("`leftHand`") && e.contains(why), "{bad}: {e}");
    }
}

#[test]
fn the_humanoid_range_is_the_issues() {
    let rom = RomSpec::humanoid();
    let max = |joint: &str, axis: &str| {
        (rom.joints.iter())
            .find(|r| r.joint == joint && r.axis.label() == axis)
            .map(|r| (r.min_deg, r.max_deg))
    };
    for side in ["left", "right"] {
        assert_eq!(max(&format!("{side}LowerArm"), "hinge"), Some((0.0, 150.0)));
        assert_eq!(max(&format!("{side}LowerLeg"), "hinge"), Some((0.0, 140.0)));
        assert_eq!(
            max(&format!("{side}LowerArm"), "twist"),
            Some((-85.0, 85.0))
        );
        assert_eq!(
            max(&format!("{side}UpperLeg"), "forward"),
            Some((0.0, 110.0))
        );
        assert_eq!(max(&format!("{side}Hand"), "hinge"), Some((-70.0, 70.0)));
        for axis in ["up", "forward", "across"] {
            assert!(
                max(&format!("{side}UpperArm"), axis).is_some(),
                "{side} {axis}"
            );
        }
        assert!(rom.combos.iter().any(|c| c.name == format!("{side}_fist")));
    }
    assert_eq!(max("neck", "yaw"), Some((-60.0, 60.0)));
    assert!(max("jaw", "hinge").is_some());
}

#[test]
fn a_models_settings_need_a_reason_and_change_no_baked_byte() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shared/models/arm.gltf");
    arm(&EVEN).write(&file);
    let manifest = |bend: &str| {
        let path = dir.path().join("manifest.toml");
        let text = format!(
            "version = 1\n\n[models.arm]\nfile = \"models/arm.gltf\"\nskinning = \"smooth4\"\n{bend}\n"
        );
        std::fs::write(&path, text).unwrap();
        Manifest::load(&path)
    };
    let bake = |m: &Manifest| {
        bake_model(&file, &m.models["arm"].options_for(Platform::Pc, "arm")).unwrap()
    };
    let plain_manifest = manifest("").unwrap();
    let plain = bake(&plain_manifest);
    let own = manifest(
        "bend = { pairs = [[\"skin\", \"*Hand\"]], airborne = [\"jump\"], limits = { reason = \"a stump\", min_width_ratio = 0.2 } }",
    )
    .unwrap();
    assert_eq!(bake(&own), plain);
    // Constant Debug output keeps the bake record hash identical (no re-bakes).
    assert_eq!(
        format!("{:?}", own.models["arm"]),
        format!("{:?}", plain_manifest.models["arm"])
    );

    let decl = own.models["arm"].bend.as_ref().unwrap();
    let opts = BendOptions::default().with_decl(decl);
    assert_eq!(opts.limits.min_width_ratio, 0.2);
    assert_eq!(opts.limits.max_tear, BendOptions::default().limits.max_tear);
    assert_eq!((opts.pairs.len(), opts.airborne.len()), (1, 1));

    for bad in [
        "limits = { reason = \" \", max_tear = 0.1 }",
        "limits = { max_tear = 0.1 }",
    ] {
        let e = manifest(&format!("bend = {{ {bad} }}")).unwrap_err();
        assert!(e.contains("reason"), "{e}");
    }
    let e = manifest("bend = { limits = { reason = \"x\", max_tear = -1.0 } }").unwrap_err();
    assert!(e.contains("max_tear") && e.contains("arm"), "{e}");
}

#[test]
fn a_wider_limit_lets_the_same_pose_pass() {
    let mut opts = only("leftLowerArm", "Hinge", 130.0, "Bend");
    let rig = arm(&EVEN);
    assert!(!rig.bend(&opts).ok);
    opts = opts.with_decl(&BendDecl {
        limits: Some(BendLimitsOverride {
            reason: "a stump".into(),
            min_width_ratio: Some(0.3),
            min_area_ratio: Some(0.1),
            max_bad_tris: Some(1000),
            max_flipped_tris: Some(1000),
            min_tri_area_ratio: None,
            max_tri_area_ratio: None,
            min_tri_angle_deg: None,
            max_tear: None,
            max_penetration: None,
            ground_sink: None,
            ground_float: None,
        }),
        ..BendDecl::default()
    });
    let r = rig.bend(&opts);
    assert!(r.ok, "{}", r.text());
}

#[test]
fn the_sheet_draws_each_joint_and_what_broke_in_red() {
    let red = |deg: f32| {
        let mut opts = only("leftLowerArm", "Hinge", deg, "Bend");
        opts.sheet = true;
        let r = arm(&EVEN).bend(&opts);
        let sheet = r.sheet.as_ref().unwrap();
        assert_eq!(sheet.tiles.len(), 1);
        assert!(sheet.tiles[0].title.contains("leftLowerArm"));
        let (w, h, rgba) = render_sheet_rgba("arm", sheet);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        // The bright red of a triangle, below the words.
        let red = |p: &&[u8; 4]| p[0] > 120 && p[1] < 60 && p[2] < 60;
        let from = (w * 80 * 4) as usize;
        rgba[from..].as_chunks::<4>().0.iter().filter(red).count()
    };
    assert_eq!(red(10.0), 0);
    assert!(red(150.0) > 50, "{}", red(150.0));
    assert!(
        arm(&EVEN)
            .bend(&only("leftLowerArm", "Hinge", 9.0, "Bend"))
            .sheet
            .is_none()
    );
}

/// A body of tubes with the humanoid's names: about 6000 triangles.
fn body() -> Rig {
    let mut joints: Vec<(&'static str, Option<usize>, [f32; 3])> = vec![
        ("hips", None, [0.0, 1.0, 0.0]),
        ("spine", Some(0), [0.0, 1.15, 0.0]),
        ("chest", Some(1), [0.0, 1.3, 0.0]),
        ("neck", Some(2), [0.0, 1.5, 0.0]),
        ("head", Some(3), [0.0, 1.6, 0.0]),
    ];
    let mut skin = Skin::new("skin");
    // Rings along a chain of joints, blended across a hand's width of each.
    let chain = |at: &[(f32, u16)], end: f32, step: f32| -> Vec<(f32, Weights)> {
        let n = (end / step).round() as usize;
        (0..=n)
            .map(|k| {
                let d = end * k as f32 / n as f32;
                let mut on: Weights = vec![(at[0].1, 1.0)];
                for w in at.windows(2) {
                    let s = ((d - w[1].0) / 0.08 + 0.5).clamp(0.0, 1.0);
                    if s > 0.0 {
                        on = vec![(w[0].1, 1.0 - s), (w[1].1, s)];
                    }
                }
                (d, on)
            })
            .collect()
    };
    let trunk = [(0.0, 0), (0.25, 1), (0.4, 2), (0.6, 3), (0.7, 4)];
    skin.tube(
        [0.0, 0.9, 0.0],
        1,
        0.13,
        24,
        Ends::Closed,
        &chain(&trunk, 0.9, 0.03),
    );
    let arms = [
        ["leftUpperArm", "leftLowerArm", "leftHand"],
        ["rightUpperArm", "rightLowerArm", "rightHand"],
    ];
    let legs = [
        ["leftUpperLeg", "leftLowerLeg", "leftFoot"],
        ["rightUpperLeg", "rightLowerLeg", "rightFoot"],
    ];
    for (side, (arm, leg)) in [1.0f32, -1.0].into_iter().zip(arms.into_iter().zip(legs)) {
        let first = joints.len();
        for (k, n) in arm.into_iter().enumerate() {
            let parent = if k == 0 { 2 } else { first + k - 1 };
            joints.push((n, Some(parent), [side * (0.2 + 0.27 * k as f32), 1.42, 0.0]));
        }
        let at = |k: usize| (first + k) as u16;
        let rings = chain(&[(0.0, at(0)), (0.27, at(1)), (0.54, at(2))], 0.7, 0.02);
        let rings: Vec<_> = rings.into_iter().map(|(d, w)| (d * side, w)).collect();
        skin.tube([side * 0.2, 1.42, 0.0], 0, 0.045, 20, Ends::Closed, &rings);
        let first = joints.len();
        for (k, n) in leg.into_iter().enumerate() {
            let parent = if k == 0 { 0 } else { first + k - 1 };
            joints.push((n, Some(parent), [side * 0.1, 0.9 - 0.42 * k as f32, 0.0]));
        }
        let at = |k: usize| (first + k) as u16;
        let rings = chain(&[(0.0, at(0)), (0.42, at(1)), (0.84, at(2))], 0.9, 0.022);
        let rings: Vec<_> = rings.into_iter().map(|(d, w)| (-d, w)).collect();
        skin.tube([side * 0.1, 0.9, 0.0], 1, 0.07, 22, Ends::Closed, &rings);
    }
    let turn = |name, joint: usize, deg: f32| Clip {
        name,
        joint,
        turn: true,
        keys: (0..20).map(|f| deg * (f as f32 * 0.3).sin()).collect(),
    };
    Rig {
        clips: vec![
            turn("idle", 2, 5.0),
            turn("wave", 6, 40.0),
            turn("nod", 4, 20.0),
        ],
        joints,
        skins: vec![skin],
    }
}

#[test]
fn the_whole_test_of_a_character_fits_in_ci() {
    let input = body().input(Platform::Pc);
    let opts = BendOptions {
        pairs: vec![["*LowerArm".into(), "chest".into()]],
        ..BendOptions::default()
    };
    let r = analyze(&input, &opts).unwrap();
    println!(
        "{} triangles, {} poses: {} ms on {} threads",
        r.triangles, r.poses, r.elapsed_ms, opts.threads
    );
    print!("{}", r.text());
    assert!((5000..9000).contains(&r.triangles), "{}", r.triangles);
    assert_eq!(r.clips.len(), 3);
    // It has no fingers and no jaw, and says so.
    assert!(r.not_in_skeleton.iter().any(|n| n == "jaw"));
    assert!(r.elapsed_ms < 20_000, "{} ms", r.elapsed_ms);
    // Every joint of the range that it has is cut.
    for j in r.joints.iter().filter(|j| j.joint.contains("Lower")) {
        assert!(j.width_ratio.is_some(), "{}", j.joint);
    }

    // The same numbers whatever the number of threads.
    let one = analyze(&input, &BendOptions { threads: 1, ..opts }).unwrap();
    let rows = |r: &BendReport| {
        r.text()
            .lines()
            .skip(1)
            .map(String::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(&one), rows(&r));
}

#[test]
fn helper_joints_run_in_range_poses() {
    // A forearm with a mid-twist helper joint (`twist_mid`) weighted in the middle.
    // Twisting `leftLowerArm` by 140 deg splits into two 70 deg twists when the
    // baked `HLPR` rule runs, preserving cross-section area well above the unhelped
    // 140 deg twist.
    let mut skin = Skin::new("skin");
    let rings: Vec<(f32, Weights)> = [
        (0.05, vec![(0, 1.0)]),
        (0.70, vec![(0, 1.0)]),
        (0.85, vec![(0, 0.5), (2, 0.5)]),
        (1.00, vec![(2, 1.0)]),
        (1.15, vec![(2, 0.5), (1, 0.5)]),
        (1.30, vec![(1, 1.0)]),
        (1.95, vec![(1, 1.0)]),
    ]
    .into_iter()
    .collect();
    skin.tube([0.0; 3], 0, 0.1, 24, Ends::Closed, &rings);
    let rig = Rig {
        joints: vec![
            ("leftUpperArm", None, [0.0; 3]),
            ("leftLowerArm", Some(0), [1.0, 0.0, 0.0]),
            ("twist_mid", Some(0), [1.0, 0.0, 0.0]),
            ("leftHand", Some(1), [2.0, 0.0, 0.0]),
        ],
        skins: vec![skin],
        clips: Vec::new(),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("helped.gltf");
    rig.write(&path);

    let without = BendInput::bake(&path, &smooth(Platform::Pc)).unwrap();
    let mut with_opts = smooth(Platform::Pc);
    with_opts.helpers.insert(
        "twist_mid".into(),
        trino_asset_pipeline::model::HelperDecl::Twist {
            from: "leftLowerArm".into(),
            axis: "x".into(),
            share: 0.5,
        },
    );
    let with = BendInput::bake(&path, &with_opts).unwrap();

    let bend = only("leftLowerArm", "Twist", 140.0, "Twist");
    let a_without = joint(&analyze(&without, &bend).unwrap(), "leftLowerArm")
        .area_ratio
        .unwrap();
    let a_with = joint(&analyze(&with, &bend).unwrap(), "leftLowerArm")
        .area_ratio
        .unwrap();
    assert!(
        a_with > a_without + 0.35,
        "helper must preserve area in ROM twist: with={a_with:.3}, without={a_without:.3}"
    );
}
