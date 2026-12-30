//! The body's fit through every animation: each clip sampled densely,
//! mirrored, and crossfaded into every other, on the PC's 15-part body and
//! the consoles' 9-part one, measured against the solids the meshes are
//! built from (`BODY` in `tools/blender/solid_eleven_anim.py`).
//!
//! The rules, each a way a rigid-part body goes wrong:
//! 1. **Attached:** every joint's pivot lies inside its parent's parts and
//!    on or inside its own, so a limb never floats off the body (the old head did, 4 cm
//!    over the collar).
//! 2. **Hidden stays hidden:** a part's surface that sits inside its
//!    parent at rest (a neck in the collar, a shirt tucked into the shorts,
//!    a shin's top in the knee) stays inside in every pose; skin may show
//!    through cloth by 1 cm at most, cloth through cloth by 3 cm (the old
//!    thighs cut through the shorts, the arms through the sleeves). The
//!    band within 1.5 cm of the parent's surface is the seam: a limb comes
//!    out there and may show more as it turns.
//! 3. **No holes:** a face left out of a mesh stays covered by another part.
//! 4. **No interpenetration:** a visible surface never sinks more than
//!    2.5 cm into another part (arms through the chest, a foot through
//!    the other shin), except right at the joint that bends it, or where a
//!    third part covers the point (a shorts corner in a leg, under the
//!    shorts leg).
//! 5. **Turf:** nothing goes under the ground, and in clips with a foot
//!    down the lowest point stays within 10 cm of it.
//! 6. **Hair over the skull:** every outer face of every PC hair style
//!    stays 2 mm or more off the skull, so skin never shows through hair
//!    (the old cap's front and sides crossed the forehead). The PC body
//!    wears every style at once for rules 1–5 (styles never judge each
//!    other, and a style never hides or covers the bald skull).
//!
//! The geometry and rules 1 to 5 are `trino_asset_pipeline::bend::fit`, for
//! any body of rigid parts; the solids, the poses and the tolerances are here.
//!
//! `cargo test -p solid-eleven fit -- --nocapture` prints the closest call
//! of each rule per clip.

use super::anim::{
    AnimState, Part, Pose, Solid, Tint, body_matrix, clip, joint_matrices, lying, mask, plant,
    route, sample_masked, switch, tier,
};
use super::clips_gen::{CLIPS, ClipName, HAIR, JOINTS, PARTS, SKELETON};
use trino_asset_pipeline::bend::fit::{
    FitReport, FrustumSolid, RigidFitChecker, RigidFitRules, RigidPartDef, depth_in_planes,
    frustum_planes, surface_clearance, to_local,
};
use trino_core::{Mat34, Vec3};

/// How far skin may show through cloth (m), and cloth through cloth.
const TOL_SKIN: f32 = 0.010;
const TOL_SAME: f32 = 0.030;
/// The band along a parent's surface where a child comes out (see rule 2).
const SEAM: f32 = 0.015;
/// How deep a visible surface may sink into another part.
const SINK: f32 = 0.025;
/// How deep inside another part a point is out of sight (rule 4).
const BURIED: f32 = 0.005;
/// Around the joint that bends two parts, they may press into each other
/// (wider at the shoulder: a raised arm bunches into it).
const JOINT_ZONE: f32 = 0.09;
const SHOULDER_ZONE: f32 = 0.13;
/// Samples per clip.
const STEPS: usize = 48;

fn to_frustum(s: &Solid) -> FrustumSolid {
    FrustumSolid {
        y0: s.y0,
        y1: s.y1,
        w0: s.w0,
        d0: s.d0,
        w1: s.w1,
        d1: s.d1,
        cx: s.cx,
        cz: s.cz,
        skip: s.skip,
    }
}

fn tint_group(t: Tint) -> u8 {
    match t {
        Tint::Skin => 0,
        Tint::Shirt => 1,
        Tint::Shorts => 2,
        Tint::Socks => 3,
        Tint::Hair => 4,
    }
}

fn name_of(p: &Part) -> String {
    let joint = [
        "pelvis",
        "torso",
        "head",
        "arm_l",
        "arm_r",
        "forearm_l",
        "forearm_r",
        "thigh_l",
        "thigh_r",
        "shin_l",
        "shin_r",
    ][p.joint];
    format!("{:?}@{joint}", p.tint)
}

fn skeleton_parents() -> Vec<Option<usize>> {
    SKELETON
        .iter()
        .map(|&(p, _)| (p != usize::MAX).then_some(p))
        .collect()
}

fn rules() -> RigidFitRules {
    use super::anim::joint::{ARM_L, ARM_R, PELVIS};
    let mut joint_zones = vec![JOINT_ZONE; JOINTS];
    joint_zones[ARM_L] = SHOULDER_ZONE;
    joint_zones[ARM_R] = SHOULDER_ZONE;
    RigidFitRules {
        tol_diff_group: TOL_SKIN,
        tol_same_group: TOL_SAME,
        seam: SEAM,
        sink: SINK,
        buried: BURIED,
        hole_tol: 0.005,
        rest_cover: 0.003,
        rest_overlap: 0.005,
        attach_parent: 0.005,
        attach_own: -0.001,
        ground_below: 0.02,
        ground_above: 0.10,
        root_joint: PELVIS,
        isolated_group: Some(tint_group(Tint::Hair)),
        joint_zones,
    }
}

struct BodyMeta {
    parts: Vec<Part>,
    mask: u16,
}

impl BodyMeta {
    fn new(tier_bit: u8) -> BodyMeta {
        let parts: Vec<Part> = PARTS
            .iter()
            .chain(HAIR.iter())
            .copied()
            .filter(|p| p.tiers & tier_bit != 0)
            .collect();
        let mut mask = 0u16;
        for p in &parts {
            mask |= 1 << p.joint;
            let mut j = p.joint;
            while SKELETON[j].0 != usize::MAX {
                j = SKELETON[j].0;
                mask |= 1 << j;
            }
        }
        assert_eq!(mask & !mask::ALL, 0);
        BodyMeta { parts, mask }
    }

    fn matrices(&self, pose: &Pose, snap: bool) -> [Mat34; JOINTS] {
        let mut m = [Mat34::IDENTITY; JOINTS];
        joint_matrices(
            &body_matrix(Vec3::ZERO, 0.0, 1.0, 1.0),
            pose,
            &mut m,
            self.mask,
        );
        plant(&mut m, self.mask, snap, 0.0);
        m
    }

    fn part_defs(&self) -> Vec<RigidPartDef> {
        self.parts
            .iter()
            .map(|p| RigidPartDef {
                name: name_of(p),
                joint: p.joint,
                group: tint_group(p.tint),
                solids: p.solids.iter().map(to_frustum).collect(),
            })
            .collect()
    }
}

/// A pose and where it came from.
struct Probe {
    label: String,
    clip: Option<ClipName>,
    pose: Pose,
    snap: bool,
}

fn probes(m: u16) -> Vec<Probe> {
    let mut out = Vec::new();
    for name in ClipName::ALL {
        let c = clip(name);
        for mirror in [false, true] {
            for k in 0..=STEPS {
                let t = c.seconds * k as f32 / STEPS as f32;
                out.push(Probe {
                    label: format!(
                        "{}{} t={:.2}",
                        c.name,
                        if mirror { " mirrored" } else { "" },
                        t
                    ),
                    clip: Some(name),
                    pose: sample_masked(name, t, mirror, m),
                    snap: c.grounded,
                });
            }
        }
    }
    // Crossfades the game makes, frame by frame as it plays them.
    for a in ClipName::ALL {
        for b in ClipName::ALL {
            for fa in [0.3f32, 0.7, 1.0] {
                if !switches(a, b, fa) {
                    continue;
                }
                let mut st = AnimState::new(a);
                st.time = clip(a).seconds * fa;
                switch(&mut st, b, false, false);
                let mut f = 0;
                while st.fade > 0.0 {
                    out.push(Probe {
                        label: format!(
                            "{} -> {} frame {f} (from t {fa:.1})",
                            clip(a).name,
                            clip(b).name
                        ),
                        clip: None,
                        pose: st.pose_masked(m),
                        snap: st.grounded(),
                    });
                    st.advance(1.0 / 60.0, 1.0);
                    f += 1;
                }
            }
        }
    }
    // Kicks on the graph's strike layers over every gait (issue #136).
    let kicks = super::graph::KickLayers::load();
    for k in super::graph::KICKS {
        for (gait, speed) in [
            (ClipName::Idle, 0.0f32),
            (ClipName::Walk, 1.6),
            (ClipName::Jog, 3.5),
            (ClipName::Jog, 4.6),
            (ClipName::Sprint, 6.5),
            (ClipName::Sprint, 9.0),
            (ClipName::Dribble, 5.0),
        ] {
            let mut st = AnimState::new(gait);
            st.speed = speed;
            let dt = 1.0 / 60.0;
            for f in 0..60 {
                crate::render::kick_layer(&mut st, (f < 40).then_some(k), dt);
                st.advance(dt, 1.0);
                if f % 2 == 0 {
                    out.push(Probe {
                        label: format!(
                            "{} over {} at {speed} m/s frame {f}",
                            clip(k).name,
                            clip(gait).name
                        ),
                        clip: None,
                        pose: st.pose_with(m, &kicks),
                        snap: st.grounded(),
                    });
                }
            }
        }
    }
    out
}

fn switches(a: ClipName, b: ClipName, from: f32) -> bool {
    use ClipName::*;
    let official = |c| matches!(c, Idle | Walk | Jog | RefPoint | RefCard | FlagUp);
    let player = |c| !matches!(c, RefPoint | RefCard | FlagUp);
    if a == b || !(official(a) && official(b) || player(a) && player(b)) {
        return false;
    }
    if b == GetUp {
        return lying(a) && from >= 1.0;
    }
    let mut st = AnimState::new(a);
    st.time = clip(a).seconds * from;
    route(&st, b) == b
}

/// Clips with a foot planted (the lowest point stays near the turf).
fn grounded(c: ClipName) -> bool {
    !matches!(
        c,
        ClipName::Celebrate
            | ClipName::Header
            | ClipName::Slide
            | ClipName::Down
            | ClipName::GkDive
            | ClipName::Sprint
            | ClipName::Jog
    )
}

struct Checker {
    meta: BodyMeta,
    inner: RigidFitChecker,
}

impl Checker {
    fn new(tier_bit: u8, rep: &mut FitReport) -> Checker {
        let meta = BodyMeta::new(tier_bit);
        let rest = meta.matrices(&Pose::REST, true);
        let active: Vec<bool> = (0..JOINTS).map(|j| meta.mask & (1 << j) != 0).collect();
        let inner = RigidFitChecker::new(
            skeleton_parents(),
            meta.part_defs(),
            &rest,
            &active,
            rules(),
            rep,
        );
        Checker { meta, inner }
    }

    fn probe(&self, rep: &mut FitReport, key: &str, probe: &Probe) {
        let m = self.meta.matrices(&probe.pose, probe.snap);
        let is_grounded = probe.clip.is_some_and(grounded);
        self.inner
            .check_pose(rep, key, &probe.label, &m, is_grounded);
    }
}

fn check(tier_bit: u8) -> FitReport {
    let mut rep = FitReport::new();
    let checker = Checker::new(tier_bit, &mut rep);
    for probe in probes(checker.meta.mask) {
        let key = match probe.clip {
            Some(c) => clip(c).name.to_string(),
            None => "crossfades".to_string(),
        };
        checker.probe(&mut rep, &key, &probe);
    }
    rep
}

/// The rules a pose a real match shows breaks (empty: it fits): for the
/// match scenarios, which check the frames they play.
pub(crate) fn pose_breaches(full: bool, pose: &Pose, snap: bool, label: &str) -> Vec<String> {
    static CHECKERS: std::sync::OnceLock<[Checker; 2]> = std::sync::OnceLock::new();
    let checkers = CHECKERS.get_or_init(|| {
        let mut sink = FitReport::new();
        [
            Checker::new(tier::FULL, &mut sink),
            Checker::new(tier::NEAR, &mut sink),
        ]
    });
    let checker = &checkers[if full { 0 } else { 1 }];
    let mut rep = FitReport::new();
    checker.probe(
        &mut rep,
        "frame",
        &Probe {
            label: label.to_string(),
            clip: None,
            pose: *pose,
            snap,
        },
    );
    rep.into_values()
        .filter(|w| w.amount > 0.0)
        .map(|w| w.detail)
        .collect()
}

fn print_and_assert(tier_name: &str, rep: &FitReport) {
    let mut bad = Vec::new();
    println!("body fit, {tier_name}: rule, clip, margin (m, < 0 = within the rule), closest call");
    for ((rule, key), w) in rep {
        println!("  {rule} {key:<22} {:>+7.3}  {}", w.amount, w.detail);
        if w.amount > 0.0 {
            bad.push(format!("rule {rule} {key}: {}", w.detail));
        }
    }
    assert!(
        bad.is_empty(),
        "{tier_name}: {} breaches:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn the_pc_body_fits_through_every_clip() {
    print_and_assert("pc", &check(tier::FULL));
}

#[test]
fn the_console_body_fits_through_every_clip() {
    print_and_assert("consoles (near)", &check(tier::NEAR));
}

/// Far players: the near body without arms, kit legs and all; this tier's
/// own table (no shorts legs) is what's drawn when a kit has no baked leg.
#[test]
fn the_far_console_body_fits_through_every_clip() {
    print_and_assert("consoles (far)", &check(tier::FAR));
}

/// Rule 6: the closest any outer face (all but the underside, which meets
/// the skull at the hairline) of `hair` comes to the skull `skull`, in m
/// (> 0: clear of it), and where.
fn hair_clearance(hair: &[Solid], skull: &[Solid]) -> (f32, Vec3) {
    let h: Vec<FrustumSolid> = hair.iter().map(to_frustum).collect();
    let s: Vec<FrustumSolid> = skull.iter().map(to_frustum).collect();
    surface_clearance(&h, &s, &[0, 1, 3, 4, 5], 8)
}

#[test]
fn every_hair_style_stays_clear_of_the_skull() {
    let skull = PARTS
        .iter()
        .find(|p| {
            p.tint == Tint::Skin && p.joint == super::anim::joint::HEAD && p.tiers == tier::FULL
        })
        .unwrap()
        .solids;
    for h in HAIR.iter() {
        let (gap, at) = hair_clearance(h.solids, skull);
        println!(
            "hair {:?}: {gap:.4} m off the skull (closest at {at:?})",
            h.model
        );
        assert!(
            gap >= 0.002,
            "a hair style's outer face comes within {gap:.4} m of the skull at {at:?}"
        );
    }
    let mut cap: Vec<Solid> = HAIR[0].solids.to_vec();
    for s in cap.iter_mut() {
        s.w0 -= 0.04;
        s.d0 -= 0.04;
        s.w1 -= 0.04;
        s.d1 -= 0.04;
    }
    assert!(hair_clearance(&cap, skull).0 < 0.0);
}

#[test]
fn the_shorts_legs_stay_inside_the_shorts_sides() {
    use super::anim::joint::{PELVIS, THIGH_L, THIGH_R};
    for (tier_bit, name) in [(tier::FULL, "pc"), (tier::NEAR, "near"), (tier::FAR, "far")] {
        let mut sink = FitReport::new();
        let checker = Checker::new(tier_bit, &mut sink);
        let body = checker.inner.body();
        let shorts = checker
            .meta
            .parts
            .iter()
            .position(|p| p.joint == PELVIS && p.tint == Tint::Shorts)
            .unwrap();
        for (label, clip, t) in [
            ("rest", None, 0.0),
            ("jog", Some(ClipName::Jog), 0.25),
            ("sprint", Some(ClipName::Sprint), 0.25),
        ] {
            let pose = match clip {
                None => Pose::REST,
                Some(c) => sample_masked(c, clip_secs(c) * t, false, checker.meta.mask),
            };
            let m = checker.meta.matrices(&pose, true);
            let half = |y: f32| {
                let l = to_local(&m[PELVIS], Vec3::new(0.0, y, 0.0));
                let s = &checker.meta.parts[shorts].solids[0];
                let f = ((l.y - s.y0) / (s.y1 - s.y0)).clamp(0.0, 1.0);
                (s.w0 + (s.w1 - s.w0) * f) * 0.5
            };
            for (pi, p) in checker.meta.parts.iter().enumerate() {
                if !(p.tint == Tint::Shorts && (p.joint == THIGH_L || p.joint == THIGH_R)) {
                    continue;
                }
                for smp in body.samples() {
                    if smp.part != pi
                        || body.depth(&m, shorts, m[p.joint].transform_point(smp.local)) < -0.03
                    {
                        continue;
                    }
                    let w = m[p.joint].transform_point(smp.local);
                    let pelvis_x = m[PELVIS].m[0][3];
                    let out = (w.x - pelvis_x).abs() - half(w.y);
                    assert!(
                        out <= 0.004,
                        "{name} {label}: a shorts leg sticks {out:.3} m out past the shorts' side"
                    );
                }
            }
        }
    }
}

fn clip_secs(c: ClipName) -> f32 {
    clip(c).seconds
}

#[test]
fn every_clip_and_the_body_are_covered() {
    assert_eq!(CLIPS.len(), ClipName::ALL.len());
    for p in PARTS.iter() {
        assert!(p.tiers != 0 && !p.solids.is_empty());
        assert!(p.joint < JOINTS);
    }
}

#[test]
fn the_plane_test_matches_the_frustum() {
    let s = Solid {
        y0: 0.0,
        y1: 1.0,
        w0: 2.0,
        d0: 2.0,
        w1: 1.0,
        d1: 1.0,
        cx: 0.0,
        cz: 0.0,
        skip: 0,
    };
    let pl = frustum_planes(&to_frustum(&s));
    assert!(depth_in_planes(&pl, Vec3::new(0.0, 0.5, 0.0)) > 0.4);
    assert!(depth_in_planes(&pl, Vec3::new(0.7, 0.5, 0.0)) > 0.0);
    assert!(depth_in_planes(&pl, Vec3::new(0.8, 0.5, 0.0)) < 0.0);
    assert!(depth_in_planes(&pl, Vec3::new(0.0, 0.5, -0.8)) < 0.0);
    assert!(depth_in_planes(&pl, Vec3::new(0.0, 1.01, 0.0)) < 0.0);
    let mut floating = check_floating_head();
    assert!(
        floating.any(|d| d < 0.0),
        "a floating head must fail rule 1"
    );
}

fn check_floating_head() -> impl Iterator<Item = f32> {
    let mut sink = FitReport::new();
    let checker = Checker::new(tier::FULL, &mut sink);
    let mut pose = Pose::REST;
    pose.root = Vec3::ZERO;
    let m = checker.meta.matrices(&pose, true);
    let pivot = m[super::anim::joint::HEAD].transform_point(Vec3::new(0.0, 0.06, 0.0));
    let torso = checker
        .inner
        .body()
        .depth_joint(&m, super::anim::joint::TORSO, pivot);
    core::iter::once(torso)
}
