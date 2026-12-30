//! Runtime tests of `trino_core::anim::face` (issue #397, ADR 0117):
//! TFAC parsing and validation, expression blending/clamping/fading,
//! eyelid closure dominance, gaze with arbitrary bone roll and hierarchy,
//! automatic life, clip events, console cells, `FaceBlob` live reload,
//! distance culling, and replay `state_hash` invariance.

use trino_core::anim::face::{
    self, CELL_BYTES, ENTRY_BYTES, EVENT_RECORD_BYTES, EXPR_BYTES, EYE_LEFT, EYE_RIGHT, FaceError,
    HAS_CELLS, HAS_POSES, HEADER_BYTES, JOINT_BYTES, LID_UP, MAGIC, MIRRORED, NO_PARENT, VERSION,
    affine_inverse,
};
use trino_core::caps::Caps;
use trino_core::math3d::Quat;
use trino_core::render::{AnimRef, Material, ModelId, ModelParams, Renderer, SpriteId};
use trino_core::render3d::Camera3;
use trino_core::replay::StateHasher;
use trino_core::{
    BlobId, EventId, Expr, ExprId, Face, FaceBlob, FaceRig, FaceTier, Mat34, Transform3, Vec3,
    Vowel, asset_id,
};

fn translate(p: Vec3) -> Mat34 {
    Mat34::from_trs(p, Quat::IDENTITY, Vec3::ONE)
}

fn len(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

struct RigBuilder {
    flags: u16,
    model: ModelId,
    distance: f32,
    blink: [f32; 2],
    close: f32,
    open: f32,
    glance: [f32; 2],
    glance_angle: f32,
    yaw_limit: f32,
    pitch_limit: f32,
    lids: f32,
    head_inverse: Mat34,
    head_position: Vec3,
    eye_center: Vec3,
    joint_count: u16,
    head: u16,
    joints: Vec<(u16, u8, u8, [f32; 9], f32)>,
    exprs: Vec<(u32, u16, u16)>,
    entries: Vec<(u8, [f32; 3], [f32; 3])>,
    eyes: Vec<(u32, u32)>,
    mouth: Vec<(u32, u32)>,
    events: Vec<(u32, u32, f32, f32)>,
}

impl RigBuilder {
    fn new(joint_count: u16) -> Self {
        let head_pos = Vec3::new(0.0, 1.5, 0.0);
        let head_bind = translate(head_pos);
        RigBuilder {
            flags: HAS_POSES | HAS_CELLS,
            model: ModelId::from_path("models/hero"),
            distance: 14.0,
            blink: [2.0, 4.0],
            close: 0.07,
            open: 0.11,
            glance: [0.8, 2.0],
            glance_angle: 3.0f32.to_radians(),
            yaw_limit: 28.0f32.to_radians(),
            pitch_limit: 20.0f32.to_radians(),
            lids: 0.35,
            head_inverse: affine_inverse(&head_bind).unwrap(),
            head_position: head_pos,
            eye_center: Vec3::new(0.0, 1.55, 0.08),
            joint_count,
            head: 0,
            joints: Vec::new(),
            exprs: Vec::new(),
            entries: Vec::new(),
            eyes: Vec::new(),
            mouth: Vec::new(),
            events: Vec::new(),
        }
    }

    fn add_joint(&mut self, joint: u16, parent: u8, flags: u8, rest_rot: Quat, scale: f32) -> u8 {
        let bind = Mat34::from_trs(Vec3::ZERO, rest_rot, Vec3::new(scale, scale, scale));
        let inv = affine_inverse(&bind).unwrap();
        let inv_scale = 1.0 / scale;
        let mut turn = [0.0f32; 9];
        for r in 0..3 {
            for c in 0..3 {
                turn[r * 3 + c] = inv.m[r][c] / inv_scale;
            }
        }
        let slot = self.joints.len() as u8;
        self.joints.push((joint, parent, flags, turn, inv_scale));
        slot
    }

    fn add_pose(&mut self, name: &str, items: &[(u8, [f32; 3], [f32; 3])]) {
        let first = self.entries.len() as u16;
        for &(slot, turn_deg, shift_cm) in items {
            self.entries.push((
                slot,
                turn_deg.map(f32::to_radians),
                shift_cm.map(|c| c * 0.01),
            ));
        }
        self.exprs
            .push((ExprId::from_name(name).0, first, items.len() as u16));
    }

    fn build(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.model.0.to_le_bytes());
        let mut floats = vec![
            self.distance,
            self.blink[0],
            self.blink[1],
            self.close,
            self.open,
            self.glance[0],
            self.glance[1],
            self.glance_angle,
            self.yaw_limit,
            self.pitch_limit,
            self.lids,
        ];
        floats.extend(self.head_inverse.m.as_flattened());
        floats.extend([
            self.head_position.x,
            self.head_position.y,
            self.head_position.z,
        ]);
        floats.extend([self.eye_center.x, self.eye_center.y, self.eye_center.z]);
        for v in floats {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for n in [
            self.joint_count as usize,
            self.joints.len(),
            self.exprs.len(),
            self.entries.len(),
            self.eyes.len(),
            self.mouth.len(),
            self.events.len(),
            self.head as usize,
        ] {
            out.extend_from_slice(&(n as u16).to_le_bytes());
        }
        assert_eq!(out.len(), HEADER_BYTES);
        for (j, p, f, turn, inv_scale) in &self.joints {
            out.extend_from_slice(&j.to_le_bytes());
            out.extend_from_slice(&[*p, *f]);
            for v in turn.iter().chain([inv_scale]) {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (id, first, count) in &self.exprs {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&first.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
        }
        for (slot, t, m) in &self.entries {
            out.extend_from_slice(&[*slot, 0, 0, 0]);
            for v in t.iter().chain(m.iter()) {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (n, s) in self.eyes.iter().chain(&self.mouth) {
            out.extend_from_slice(&n.to_le_bytes());
            out.extend_from_slice(&s.to_le_bytes());
        }
        for (ev, ex, w, s) in &self.events {
            out.extend_from_slice(&ev.to_le_bytes());
            out.extend_from_slice(&ex.to_le_bytes());
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&s.to_le_bytes());
        }
        assert_eq!(
            out.len(),
            HEADER_BYTES
                + self.joints.len() * JOINT_BYTES
                + self.exprs.len() * EXPR_BYTES
                + self.entries.len() * ENTRY_BYTES
                + (self.eyes.len() + self.mouth.len()) * CELL_BYTES
                + self.events.len() * EVENT_RECORD_BYTES
        );
        out
    }
}

fn sample_rig() -> Vec<u8> {
    // Joints: 0=head, 1=eye_l, 2=eye_r, 3=lid_up_l, 4=lid_up_r, 5=jaw, 6=lower_lip (child of jaw)
    let mut b = RigBuilder::new(7);
    let _eye_l = b.add_joint(1, NO_PARENT, EYE_LEFT, Quat::IDENTITY, 1.0);
    let _eye_r = b.add_joint(2, NO_PARENT, EYE_RIGHT, Quat::IDENTITY, 1.0);
    // Give lid_up_l an arbitrary bone roll (90 deg around Z, 30 deg around Y) and scale 2.0
    let rolled = Quat::angle_axis(0.5, Vec3::new(0.0, 1.0, 0.0))
        * Quat::angle_axis(1.5707964, Vec3::new(0.0, 0.0, 1.0));
    let lid_l = b.add_joint(3, NO_PARENT, LID_UP, rolled, 2.0);
    let lid_r = b.add_joint(4, NO_PARENT, LID_UP, Quat::IDENTITY, 1.0);
    let jaw = b.add_joint(5, NO_PARENT, 0, Quat::IDENTITY, 1.0);
    let lip_low = b.add_joint(6, jaw, 0, Quat::IDENTITY, 1.0);

    b.add_pose("blink_l", &[(lid_l, [38.0, 0.0, 0.0], [0.0, 0.0, 0.0])]);
    b.add_pose("blink_r", &[(lid_r, [38.0, 0.0, 0.0], [0.0, 0.0, 0.0])]);
    b.add_pose(
        "joy",
        &[
            (lid_l, [25.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            (lid_r, [25.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            (lip_low, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ],
    );
    b.add_pose(
        "surprise",
        &[
            (lid_l, [-15.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            (jaw, [20.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ],
    );
    b.add_pose("a", &[(jaw, [24.0, 0.0, 0.0], [0.0, -0.5, 0.0])]);
    b.add_pose("o", &[(jaw, [16.0, 0.0, 0.0], [0.0, 0.0, 0.5])]);
    b.add_pose(
        "custom_smirk",
        &[(lip_low, [0.0, 0.0, 0.0], [0.4, 0.2, 0.0])],
    );

    let s = |name: &str| SpriteId::from_path(name).0;
    b.eyes = vec![
        (ExprId::from_name("neutral").0, s("sprites/e_neutral")),
        (ExprId::from_name("blink").0, s("sprites/e_blink")),
        (Expr::BLINK_L.0, s("sprites/e_wink_l")),
        (Expr::JOY.0, s("sprites/e_joy")),
        (Expr::ANGER.0, s("sprites/e_anger")),
        (ExprId::from_name("look_l").0, s("sprites/e_look_l")),
        (ExprId::from_name("look_r").0, s("sprites/e_look_r")),
    ];
    b.mouth = vec![
        (ExprId::from_name("neutral").0, s("sprites/m_neutral")),
        (Expr::JOY.0, s("sprites/m_joy")),
        (Vowel::A.expr().0, s("sprites/m_a")),
        (Vowel::O.expr().0, s("sprites/m_o")),
    ];
    b.events = vec![(
        EventId::from_name("face:joy:0.8:0.25").0,
        Expr::JOY.0,
        0.8,
        0.25,
    )];
    b.build()
}

#[test]
fn parse_validates_magic_version_length_and_values() {
    let valid = sample_rig();
    let rig = FaceRig::parse(&valid).expect("valid TFAC parses");
    assert_eq!(rig.flags(), HAS_POSES | HAS_CELLS);
    assert_eq!(rig.joint_count(), 7);
    assert_eq!(rig.face_joint_count(), 6);
    assert!(rig.has_pose(Expr::JOY));
    assert!(rig.has_pose(ExprId::from_name("custom_smirk")));

    assert_eq!(FaceRig::parse(b"NOPE").unwrap_err(), FaceError::Magic);
    assert_eq!(
        FaceRig::parse(&valid[..HEADER_BYTES - 1]).unwrap_err(),
        FaceError::Length
    );

    let mut bad_ver = valid.clone();
    bad_ver[4..6].copy_from_slice(&99u16.to_le_bytes());
    assert_eq!(FaceRig::parse(&bad_ver).unwrap_err(), FaceError::Version);

    let mut extra_byte = valid.clone();
    extra_byte.push(0);
    assert_eq!(FaceRig::parse(&extra_byte).unwrap_err(), FaceError::Length);

    // Inverted blink range -> Value error
    let mut bad_range = valid.clone();
    bad_range[16..20].copy_from_slice(&5.0f32.to_le_bytes());
    bad_range[20..24].copy_from_slice(&2.0f32.to_le_bytes());
    assert_eq!(FaceRig::parse(&bad_range).unwrap_err(), FaceError::Value);

    // NaN distance -> Value error
    let mut nan_dist = valid.clone();
    nan_dist[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(FaceRig::parse(&nan_dist).unwrap_err(), FaceError::Value);

    // Parent >= self in joint table -> Value error
    let mut bad_parent = valid.clone();
    bad_parent[HEADER_BYTES + 2] = 0; // slot 0 cannot have parent 0
    assert_eq!(FaceRig::parse(&bad_parent).unwrap_err(), FaceError::Value);
}

#[test]
fn weights_clamp_fade_speak_and_evict_weakest_past_capacity() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let mut face = Face::new(1);
    face.life(false);

    face.set(Expr::JOY, 2.5);
    assert_eq!(face.weight(Expr::JOY), 1.0);
    face.set(Expr::JOY, -0.5);
    assert_eq!(face.weight(Expr::JOY), 0.0);

    // Fade over 0.4 s
    face.fade(Expr::JOY, 0.8, 0.4);
    assert_eq!(face.weight(Expr::JOY), 0.0);
    face.update(&rig, &Mat34::IDENTITY, 0.2);
    assert!((face.weight(Expr::JOY) - 0.4).abs() < 1e-4);
    face.update(&rig, &Mat34::IDENTITY, 0.2);
    assert!((face.weight(Expr::JOY) - 0.8).abs() < 1e-4);

    // speak() sets one vowel and zeroes the others
    face.speak(Vowel::A, 0.9);
    assert_eq!(face.weight(Vowel::A.expr()), 0.9);
    face.speak(Vowel::O, 0.6);
    assert_eq!(face.weight(Vowel::A.expr()), 0.0);
    assert_eq!(face.weight(Vowel::O.expr()), 0.6);

    // Fill past MAX_ACTIVE: weakest target gets evicted
    let mut many = Face::new(2);
    many.life(false);
    for i in 0..face::MAX_ACTIVE {
        let name = format!("e{i}");
        many.set(ExprId::from_name(&name), (i + 1) as f32 / 20.0);
    }
    let extra = ExprId::from_name("extra_strong");
    many.set(extra, 1.0);
    assert_eq!(many.weight(extra), 1.0);
    assert_eq!(many.weight(ExprId::from_name("e0")), 0.0);
}

#[test]
fn apply_is_independent_of_bone_roll_composes_children_and_clamps_eyelids() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let mut face = Face::new(7);
    face.life(false);

    // Build rest-pose matrices matching sample_rig()
    let rolled = Quat::angle_axis(0.5, Vec3::new(0.0, 1.0, 0.0))
        * Quat::angle_axis(1.5707964, Vec3::new(0.0, 0.0, 1.0));
    let rest = [
        translate(Vec3::new(0.0, 1.5, 0.0)),
        translate(Vec3::new(0.03, 1.55, 0.08)),
        translate(Vec3::new(-0.03, 1.55, 0.08)),
        Mat34::from_trs(
            Vec3::new(0.03, 1.55, 0.08),
            rolled,
            Vec3::new(2.0, 2.0, 2.0),
        ),
        translate(Vec3::new(-0.03, 1.55, 0.08)),
        translate(Vec3::new(0.0, 1.48, 0.02)),
        translate(Vec3::new(0.0, 1.45, 0.07)),
    ];

    // 1. Bone-roll independence: blink_l (rolled + scaled 2x) and blink_r (unrolled)
    // must rotate a model-space +Z forward vector by the exact same +38 deg about +X!
    face.set(Expr::BLINK_L, 1.0);
    face.set(Expr::BLINK_R, 1.0);
    let mut posed = rest;
    assert!(face.apply(&rig, &mut posed));
    // Direction in model space: posed * bind_inv * (0, 0, 1)
    let dir_of = |j: usize| {
        let delta = posed[j].mul(&affine_inverse(&rest[j]).unwrap());
        delta.transform_dir(Vec3::new(0.0, 0.0, 1.0))
    };
    let dl = dir_of(3);
    let dr = dir_of(4);
    let expected = Quat::angle_axis(38.0f32.to_radians(), Vec3::new(1.0, 0.0, 0.0))
        .rotate(Vec3::new(0.0, 0.0, 1.0));
    assert!(len(dl - expected) < 1e-4, "left {dl:?} vs {expected:?}");
    assert!(len(dr - expected) < 1e-4, "right {dr:?} vs {expected:?}");

    // 2. Closed lid stays closed even with surprise (-15 deg) or joy (+25 deg) added!
    face.set(Expr::SURPRISE, 1.0);
    let mut posed_surprised = rest;
    assert!(face.apply(&rig, &mut posed_surprised));
    for (a, b) in posed_surprised[3]
        .m
        .as_flattened()
        .iter()
        .zip(posed[3].m.as_flattened())
    {
        assert!(
            (a - b).abs() < 1e-5,
            "closed lid must not open under surprise"
        );
    }

    // 3. Two closing sources (blink_l 0.8 + joy 1.0) never pass the closed 38 deg pose!
    face.set(Expr::SURPRISE, 0.0);
    face.set(Expr::BLINK_L, 0.8);
    face.set(Expr::JOY, 1.0);
    let mut posed_both = rest;
    assert!(face.apply(&rig, &mut posed_both));
    let db = {
        let delta = posed_both[3].mul(&affine_inverse(&rest[3]).unwrap());
        delta.transform_dir(Vec3::new(0.0, 0.0, 1.0))
    };
    // Rotating (0,0,1) around +X moves y negative; should not go below expected.y!
    assert!(
        db.y >= expected.y - 1e-4,
        "blink + joy passed closed: db={db:?}, closed={expected:?}"
    );

    // 4. Hierarchy: jaw (joint 5) rotates +24 deg on Vowel::A; child lip_low (joint 6) follows it!
    let mut jaw_face = Face::new(8);
    jaw_face.life(false);
    jaw_face.speak(Vowel::A, 1.0);
    let mut posed_jaw = rest;
    assert!(jaw_face.apply(&rig, &mut posed_jaw));
    let jaw_delta = posed_jaw[5].mul(&affine_inverse(&rest[5]).unwrap());
    let lip_pos = Vec3::new(
        posed_jaw[6].m[0][3],
        posed_jaw[6].m[1][3],
        posed_jaw[6].m[2][3],
    );
    let lip_expected = jaw_delta.transform_point(Vec3::new(0.0, 1.45, 0.07));
    assert!(
        len(lip_pos - lip_expected) < 1e-4,
        "child lip did not follow jaw: {lip_pos:?} vs {lip_expected:?}"
    );
}

#[test]
fn gaze_turns_eyes_and_upper_lids_and_respects_limits() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let mut face = Face::new(3);
    face.life(false);

    // Look far to the character's left (+X) and down (-Y) in world space
    face.look_at(Vec3::new(10.0, -10.0, 1.0));
    let head_world = translate(Vec3::new(0.0, 1.5, 0.0));
    for _ in 0..30 {
        face.update(&rig, &head_world, 1.0 / 30.0);
    }
    let (yaw, pitch) = face.gaze();
    let (ly, lp) = rig.gaze_limits();
    assert!(
        (yaw - ly).abs() < 1e-4,
        "yaw clamped to +limit: {yaw} vs {ly}"
    );
    assert!(
        (pitch + lp).abs() < 1e-4,
        "pitch clamped to -limit: {pitch} vs -{lp}"
    );

    // Upper lid follows downward gaze (+X rotation)
    let rest = [Mat34::IDENTITY; 7];
    let mut posed = rest;
    assert!(face.apply(&rig, &mut posed));
    // lid_up_r (joint 4, unrolled) rotated about +X by -pitch * lids = +lp * 0.35
    let lid_dir = posed[4].transform_dir(Vec3::new(0.0, 0.0, 1.0));
    let want_angle = lp * 0.35;
    let want =
        Quat::angle_axis(want_angle, Vec3::new(1.0, 0.0, 0.0)).rotate(Vec3::new(0.0, 0.0, 1.0));
    assert!(len(lid_dir - want) < 1e-4, "lid {lid_dir:?} vs {want:?}");

    // look_ahead brings gaze back to zero
    face.look_ahead();
    for _ in 0..30 {
        face.update(&rig, &head_world, 1.0 / 30.0);
    }
    assert_eq!(face.gaze(), (0.0, 0.0));
}

#[test]
fn automatic_life_blinks_and_glances_from_seed_and_stops_when_disabled() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let head = Mat34::IDENTITY;

    let mut a = Face::new(42);
    let mut b = Face::new(42);
    let mut c = Face::new(99);
    let mut saw_blink = false;
    let mut saw_glance = false;
    let mut differed_from_other_seed = false;

    for _ in 0..400 {
        a.update(&rig, &head, 1.0 / 60.0);
        b.update(&rig, &head, 1.0 / 60.0);
        c.update(&rig, &head, 1.0 / 60.0);
        assert_eq!(a.blinking(), b.blinking());
        assert_eq!(a.gaze(), b.gaze());
        if a.blinking() > 0.5 {
            saw_blink = true;
        }
        if a.gaze().0.abs() > 1e-3 {
            saw_glance = true;
        }
        if (a.blinking() - c.blinking()).abs() > 0.05 || (a.gaze().0 - c.gaze().0).abs() > 1e-3 {
            differed_from_other_seed = true;
        }
    }
    assert!(saw_blink, "life must blink within ~6.6 s");
    assert!(saw_glance, "life must glance");
    assert!(
        differed_from_other_seed,
        "different seeds must not blink in lockstep"
    );

    a.life(false);
    assert_eq!(a.blinking(), 0.0);
    for _ in 0..200 {
        a.update(&rig, &head, 1.0 / 60.0);
        assert_eq!(a.blinking(), 0.0);
    }
}

#[test]
fn console_cells_pick_blink_then_strongest_then_gaze_then_neutral() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let head = translate(Vec3::new(0.0, 1.5, 0.0));
    let sp = |n: &str| Some(SpriteId::from_path(n));

    let mut face = Face::new(1);
    face.life(false);
    assert_eq!(face.cell_eyes(&rig), sp("sprites/e_neutral"));
    assert_eq!(face.cell_mouth(&rig), sp("sprites/m_neutral"));

    // Gaze picks look_l when looking left
    face.look_dir(Vec3::new(1.0, 0.0, 0.5));
    for _ in 0..20 {
        face.update(&rig, &head, 1.0 / 30.0);
    }
    assert_eq!(face.cell_eyes(&rig), sp("sprites/e_look_l"));

    // Mirrored rig swaps look_l / look_r
    let mut mirrored = bytes.clone();
    let flags = HAS_POSES | HAS_CELLS | MIRRORED;
    mirrored[6..8].copy_from_slice(&flags.to_le_bytes());
    let rig_m = FaceRig::parse(&mirrored).unwrap();
    assert_eq!(face.cell_eyes(&rig_m), sp("sprites/e_look_r"));

    // Expression beats gaze
    face.set(Expr::JOY, 0.6);
    face.set(Expr::ANGER, 0.8);
    assert_eq!(face.cell_eyes(&rig), sp("sprites/e_anger"));
    // Mouth has joy but not anger, so joy wins on mouth
    assert_eq!(face.cell_mouth(&rig), sp("sprites/m_joy"));
    // Vowel beats weaker joy
    face.speak(Vowel::A, 0.9);
    assert_eq!(face.cell_mouth(&rig), sp("sprites/m_a"));

    // Blink beats expression; single-eye blink picks wink if authored
    face.set(Expr::BLINK_L, 0.9);
    assert_eq!(face.cell_eyes(&rig), sp("sprites/e_wink_l"));
    face.set(Expr::BLINK_R, 0.9);
    assert_eq!(face.cell_eyes(&rig), sp("sprites/e_blink"));
}

#[test]
fn clip_events_drive_expressions_by_name_and_by_event_id() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let mut face = Face::new(1);
    face.life(false);

    assert!(!face.event("sfx:step"));
    assert!(face.event("face:anger:0.75:0.5"));
    face.update(&rig, &Mat34::IDENTITY, 0.25);
    assert!((face.weight(Expr::ANGER) - 0.375).abs() < 1e-4);

    assert!(!face.clip_event(&rig, EventId::from_name("sfx:step")));
    assert!(face.clip_event(&rig, EventId::from_name("face:joy:0.8:0.25")));
    face.update(&rig, &Mat34::IDENTITY, 0.25);
    assert!((face.weight(Expr::JOY) - 0.8).abs() < 1e-4);
}

struct MockPlatform {
    id: BlobId,
    blob: Option<&'static [u8]>,
}

impl trino_core::Platform for MockPlatform {
    fn now_micros(&self) -> u64 {
        0
    }
    fn blob(&self, id: BlobId) -> Option<&'static [u8]> {
        (id == self.id).then_some(self.blob).flatten()
    }
    fn log(&self, _msg: &str) {}
}

#[test]
fn face_blob_reloads_when_platform_bytes_change() {
    let id = BlobId::from_path("face/hero");
    let valid: &'static [u8] = Box::leak(sample_rig().into_boxed_slice());
    let broken: &'static [u8] = Box::leak(b"BAD!".to_vec().into_boxed_slice());
    let mut plat = MockPlatform { id, blob: None };
    let mut fb = FaceBlob::new("hero");

    assert!(fb.get(&plat).is_none());
    assert!(fb.error.is_none());

    plat.blob = Some(broken);
    assert!(fb.get(&plat).is_none());
    assert_eq!(fb.error, Some(FaceError::Magic));

    plat.blob = Some(valid);
    assert!(fb.get(&plat).is_some());
    assert!(fb.error.is_none());
}

struct MockRenderer {
    caps: &'static Caps,
    eye: Vec3,
    pushed: usize,
    drawn: Vec<(ModelId, Option<SpriteId>)>,
}

impl Renderer for MockRenderer {
    fn caps(&self) -> &'static Caps {
        self.caps
    }
    fn begin_frame(&mut self, _clear: trino_core::Color) {}
    fn draw_sprite(
        &mut self,
        _sprite: SpriteId,
        _pos: trino_core::Vec2,
        _params: &trino_core::SpriteParams,
    ) {
    }
    fn draw_model(
        &mut self,
        _model: ModelId,
        _transform: &Transform3,
        _material: Material,
        _params: &ModelParams,
    ) {
    }
    fn end_frame(&mut self) {}
    fn camera_eye(&self) -> Option<Vec3> {
        Some(self.eye)
    }
    fn pose_joints(&self, _model: ModelId, _anim: &AnimRef, out: &mut [Mat34]) -> usize {
        for m in out.iter_mut().take(7) {
            *m = Mat34::IDENTITY;
        }
        7
    }
    fn push_joint_pose(
        &mut self,
        _model: ModelId,
        _joints: &[Mat34],
        _bounds: Option<(Vec3, Vec3)>,
    ) -> Option<AnimRef> {
        self.pushed += 1;
        Some(AnimRef::new(trino_core::ClipId(1), 0.0))
    }
    fn draw_model_matrix(
        &mut self,
        model: ModelId,
        _matrix: &Mat34,
        _material: Material,
        params: &ModelParams,
    ) {
        self.drawn.push((model, params.texture));
    }
}

#[test]
fn distance_culls_pose_face_and_falls_back_to_neutral_cells() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();
    let mut face = Face::new(1);
    face.life(false);
    face.set(Expr::JOY, 0.8);
    face.speak(Vowel::A, 1.0);

    let model = ModelId::from_path("models/hero");
    let eyes = ModelId::from_path("models/hero_eyes");
    let mouth = ModelId::from_path("models/hero_mouth");
    let base_anim = Some(AnimRef::new(trino_core::ClipId(asset_id("idle")), 0.25));

    // Joints tier (PC): near pushes, far does nothing and returns base_anim
    let mut pc = MockRenderer {
        caps: &Caps::PC,
        eye: Vec3::new(0.0, 1.5, 2.0),
        pushed: 0,
        drawn: Vec::new(),
    };
    let near = pc.pose_face(model, base_anim, &Mat34::IDENTITY, &rig, &face);
    assert_ne!(near, base_anim);
    assert_eq!(pc.pushed, 1);
    pc.draw_face_cells(
        eyes,
        mouth,
        &Mat34::IDENTITY,
        &rig,
        &face,
        &ModelParams::DEFAULT,
    );
    assert!(pc.drawn.is_empty(), "joints tier does not draw cell plates");

    pc.eye = Vec3::new(0.0, 1.5, 30.0); // past distance 14.0
    let far = pc.pose_face(model, base_anim, &Mat34::IDENTITY, &rig, &face);
    assert_eq!(far, base_anim);
    assert_eq!(pc.pushed, 1, "past distance nothing is pushed");

    // Cells tier (N64): pose_face does nothing, draw_face_cells picks joy/a near and neutral far
    let mut n64 = MockRenderer {
        caps: &Caps::N64,
        eye: Vec3::new(0.0, 1.5, 2.0),
        pushed: 0,
        drawn: Vec::new(),
    };
    let res = n64.pose_face(model, base_anim, &Mat34::IDENTITY, &rig, &face);
    assert_eq!(res, base_anim);
    assert_eq!(n64.pushed, 0);
    let head = Transform3 {
        position: Vec3::new(0.0, 1.5, 0.0),
        ..Transform3::default()
    }
    .matrix();
    n64.draw_face_cells(eyes, mouth, &head, &rig, &face, &ModelParams::DEFAULT);
    assert_eq!(
        n64.drawn,
        vec![
            (eyes, Some(SpriteId::from_path("sprites/e_joy"))),
            (mouth, Some(SpriteId::from_path("sprites/m_a"))),
        ]
    );

    n64.drawn.clear();
    n64.eye = Vec3::new(0.0, 1.5, 30.0);
    n64.draw_face_cells(eyes, mouth, &head, &rig, &face, &ModelParams::DEFAULT);
    assert_eq!(
        n64.drawn,
        vec![
            (eyes, Some(SpriteId::from_path("sprites/e_neutral"))),
            (mouth, Some(SpriteId::from_path("sprites/m_neutral"))),
        ]
    );
    let _ = Camera3::DEFAULT;
}

#[test]
fn face_is_presentation_only_and_stays_out_of_replay_state_hash() {
    let bytes = sample_rig();
    let rig = FaceRig::parse(&bytes).unwrap();

    struct Sim {
        x: i32,
        y: i32,
        face: Face,
    }
    impl Sim {
        fn step(&mut self, rig: Option<&FaceRig<'_>>, dt: f32) {
            self.x = self.x.wrapping_add(3);
            self.y = self.y.wrapping_sub(1);
            if let Some(r) = rig {
                self.face.set(Expr::JOY, (self.x % 10) as f32 * 0.1);
                self.face.update(r, &Mat34::IDENTITY, dt);
            }
        }
        fn state_hash(&self) -> u64 {
            let mut h = StateHasher::new();
            h.i32(self.x);
            h.i32(self.y);
            h.value()
        }
    }

    let mut with_face = Sim {
        x: 0,
        y: 0,
        face: Face::new(12345),
    };
    let mut without_face = Sim {
        x: 0,
        y: 0,
        face: Face::new(99999),
    };
    for _ in 0..120 {
        with_face.step(Some(&rig), 1.0 / 60.0);
        without_face.step(None, 1.0 / 30.0);
        assert_eq!(with_face.state_hash(), without_face.state_hash());
    }
    assert_ne!(with_face.face, without_face.face);
}

#[test]
fn caps_face_tier_matches_target_capabilities() {
    assert_eq!(Caps::PC.face_tier, FaceTier::Joints);
    assert_eq!(Caps::WEB.face_tier, FaceTier::Joints);
    assert_eq!(Caps::N64.face_tier, FaceTier::Cells);
    assert_eq!(Caps::N3DS.face_tier, FaceTier::Cells);
}
