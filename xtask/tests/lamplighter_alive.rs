//! The reference character with its springs, helpers and face on (issues #387,
//! #396, #397, #399): what the manifest declares, on the committed model.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::manifest::Manifest;
use trino_asset_pipeline::model::{bake_model, joint_names};
use trino_asset_pipeline::{Platform, decode_png, face as pipeline_face, resolve_source};
use trino_core::anim::Springs;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Light, Mesh, POSE_JOINTS};
use trino_core::{
    AnimRef, ClipId, Color, Expr, Face, FaceRig, FaceTier, Mat34, Material, ModelId, ModelParams,
    Renderer, SpriteId, Vec3, Vowel,
};
use trino_render_wgpu::{PcRenderer, SimProfile};
use trino_scene::face::FaceDef;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The baked model and its joints' names.
fn lamplighter() -> (Vec<u8>, Vec<String>) {
    let manifest = Manifest::load(&root().join("assets/manifest.toml")).unwrap();
    let decl = &manifest.models["lamplighter"];
    let file = root().join("assets/shared").join(&decl.file);
    let opts = decl.options_for(Platform::Pc, "lamplighter");
    let blob = bake_model(&file, &opts).unwrap();
    (blob, joint_names(&file, &opts).unwrap())
}

fn place(m: &Mat34) -> Vec3 {
    Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
}

/// The inverse of a turn and a move.
fn back(m: &Mat34, p: Vec3) -> Vec3 {
    let d = p - place(m);
    let c = |k: usize| m.m[0][k] * d.x + m.m[1][k] * d.y + m.m[2][k] * d.z;
    Vec3::new(c(0), c(1), c(2))
}

fn length(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

/// Where `p` is along the bone `a`..`b` (0 to 1) and how far from it.
fn from_bone(p: Vec3, a: Vec3, b: Vec3) -> (f32, f32) {
    let ab = b - a;
    let t = (p - a).dot(ab) / ab.dot(ab);
    (t, length(p - (a + ab * t.clamp(0.0, 1.0))))
}

const BINS: usize = 6;

/// How far the coat's tails go into the legs at worst over three cycles of
/// `clip` at `speed`, with the springs on or off, and how far the springs moved
/// a tail in the second before, when the character starts; in meters.
fn coat_in_legs(clip: &str, period: f32, speed: f32, springs_on: bool) -> (f32, f32) {
    let (blob, names) = lamplighter();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let joint = |n: &str| names.iter().position(|x| x == n).unwrap();
    let bones = [
        ("leftUpperLeg", "leftLowerLeg"),
        ("rightUpperLeg", "rightLowerLeg"),
        ("leftLowerLeg", "leftFoot"),
        ("rightLowerLeg", "rightFoot"),
    ]
    .map(|(a, b)| (joint(a), joint(b)));
    let mut rest = [Mat34::IDENTITY; POSE_JOINTS];
    let n = mesh.pose_world(None, &mut rest);
    let share = |i: usize, f: &dyn Fn(usize) -> bool| -> f32 {
        let of = mesh.influences(i);
        of.iter().filter(|(j, _)| f(*j)).map(|(_, w)| w).sum()
    };
    // The legs' own radius along each bone, from their skin at rest.
    let mut radius = [[(0.0f32, 0u32); BINS]; 4];
    let mut coat = Vec::new();
    for i in 0..mesh.vertex_count {
        if share(i, &|j| names[j].starts_with("cloth_coat")) > 0.5 {
            coat.push(i);
            continue;
        }
        for (k, &(a, b)) in bones.iter().enumerate() {
            if share(i, &|j| j == a) > 0.5 {
                let (t, d) = from_bone(mesh.position(i), place(&rest[a]), place(&rest[b]));
                if (0.0..1.0).contains(&t) {
                    let r = &mut radius[k][(t * BINS as f32) as usize];
                    *r = (r.0 + d, r.1 + 1);
                }
            }
        }
    }
    assert!(coat.len() > 100, "{} vertices of the coat", coat.len());
    let rig = mesh.spring_rig().unwrap();
    let mut springs = Springs::<64>::new();
    let (mut worst, mut swing) = (0.0f32, 0.0f32);
    let tip = joint("cloth_coat_2_2");
    let dt = 1.0 / 60.0;
    for frame in 0..(3.0 * period / dt) as usize + 60 {
        let time = frame as f32 * dt;
        let mut now = [Mat34::IDENTITY; POSE_JOINTS];
        let anim = AnimRef::new(ClipId::from_name(clip), time % period);
        assert_eq!(mesh.pose_world(Some(anim), &mut now), n);
        if springs_on {
            let mut world = Mat34::IDENTITY;
            // (It stands for a fifth of a second.)
            world.m[2][3] = (time - 0.2).max(0.0) * speed;
            let posed = place(&now[tip]);
            springs.update(&rig, &mut now[..n], &world, Vec3::ZERO, dt);
            if frame < 60 {
                swing = swing.max(length(place(&now[tip]) - posed));
            }
        }
        if frame < 60 {
            continue; // (the start of the run)
        }
        for &i in &coat {
            let p = mesh.position(i);
            let mut q = Vec3::ZERO;
            for (j, w) in mesh.influences(i) {
                if w > 0.0 {
                    q += now[j].transform_point(back(&rest[j], p)) * w;
                }
            }
            for (k, &(a, b)) in bones.iter().enumerate() {
                let (t, d) = from_bone(q, place(&now[a]), place(&now[b]));
                if (0.0..1.0).contains(&t) {
                    let (sum, count) = radius[k][(t * BINS as f32) as usize];
                    if count > 0 {
                        worst = worst.max(sum / count as f32 - d);
                    }
                }
            }
        }
    }
    (worst, swing)
}

#[test]
fn the_coat_stays_out_of_the_legs_in_the_run() {
    for (clip, period, speed) in [("run", 0.65, 3.0), ("walk", 1.0, 1.3)] {
        let (clip_only, _) = coat_in_legs(clip, period, speed, false);
        let (sprung, swing) = coat_in_legs(clip, period, speed, true);
        let mm = |m: f32| m * 1e3;
        println!(
            "{clip}: clip {:.1} mm, springs {:.1} mm, swing at the start {:.1} mm",
            mm(clip_only),
            mm(sprung),
            mm(swing)
        );
        // (The walk's own clip is 6.4 mm in: the springs add nothing to it.)
        assert!(
            sprung <= clip_only.max(0.004) + 0.001,
            "{clip}: {:.1} mm",
            mm(sprung)
        );
        assert!(swing > 0.01, "{clip}: the coat hangs like a board");
    }
}

/// Count bright sclera-like pixels in the frame (high luminance, low saturation
/// on the face): open eyes show white sclera, a blink replaces them with dark
/// lid lines over skin.
fn bright_eye_pixels(rgba: &[u8]) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|px| {
            let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
            r >= 210 && g >= 205 && b >= 195 && (r - b).abs() < 30
        })
        .count()
}

/// Fraction of pixels whose RGB moved by more than 4/255.
fn changed_pixels(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(p, q)| {
            (p[0] as i32 - q[0] as i32).abs() > 4
                || (p[1] as i32 - q[1] as i32).abs() > 4
                || (p[2] as i32 - q[2] as i32).abs() > 4
        })
        .count()
}

#[test]
fn console_face_cells_change_blink_and_rest_past_distance() {
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let def = FaceDef::load(&assets.join("art/lamplighter.face.ron")).unwrap();
    assert!(!def.eyes.is_empty() && !def.mouth.is_empty());

    let light = Light {
        dir: Vec3::new(-0.25, -0.35, -0.9),
        ambient: 0.45,
        ..DEFAULT_LIGHT
    };
    let head_target = Vec3::new(0.0, 1.60, 0.08);

    for (platform, profile, body_name) in [
        (Platform::N64, SimProfile::N64, "lamplighter_n64"),
        (Platform::N3ds, SimProfile::N3ds, "lamplighter_3ds"),
    ] {
        let mut r = match pollster::block_on(PcRenderer::new_headless(profile)) {
            Ok(r) => r,
            Err(e) => {
                if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                    panic!("{profile:?}: headless GPU required: {e}");
                }
                return;
            }
        };
        assert_eq!(r.caps().face_tier, FaceTier::Cells);

        let tfac = pipeline_face::bake(&root(), &manifest, platform, &def)
            .unwrap()
            .expect("console TFAC must bake");
        let rig = FaceRig::parse(&tfac).unwrap();

        let upload = |r: &mut PcRenderer, short: &str| -> ModelId {
            let decl = &manifest.models[short];
            assert!(
                decl.bakes_for(platform),
                "models/{short} must bake for {}",
                platform.key()
            );
            let src = resolve_source(&assets, platform, &decl.file).unwrap();
            let opts = decl.options_for(platform, short);
            let tmdl = bake_model(&src, &opts).unwrap();
            let id = ModelId::from_path(&format!("models/{short}"));
            r.upload_mesh(id, tmdl);
            id
        };
        let body = upload(&mut r, body_name);
        let eyes = upload(&mut r, "lamplighter_face_eyes");
        let mouth = upload(&mut r, "lamplighter_face_mouth");

        for sp_logical in def.sprites() {
            let sp_short = sp_logical.strip_prefix("sprites/").unwrap();
            let sp_decl = &manifest.sprites[sp_short];
            let sp_src = resolve_source(&assets, platform, &sp_decl.file).unwrap();
            let (w, h, rgba) = decode_png(&sp_src).unwrap();
            r.upload_sprite(SpriteId::from_path(sp_logical), w, h, &rgba);
        }

        let head_world = Mat34::IDENTITY.mul(&rig.head_rest());
        let mut draw = |face: &Face, dist: f32, fov_deg: f32| -> Vec<u8> {
            let cam = Camera3 {
                eye: Vec3::new(head_target.x, head_target.y, head_target.z + dist),
                target: head_target,
                fov_y: fov_deg.to_radians(),
                ..Camera3::DEFAULT
            };
            r.begin_frame(Color::rgb(28, 32, 42));
            r.set_camera(&cam);
            r.set_light(&light);
            r.draw_model_matrix(
                body,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            r.draw_face_cells(eyes, mouth, &head_world, &rig, face, &ModelParams::DEFAULT);
            r.end_frame();
            r.read_offscreen()
        };

        let mut neutral = Face::new(7);
        neutral.life(false);
        let img_neutral = draw(&neutral, 0.55, 32.0);

        // 1. Expressions change the rendered picture.
        let mut joy = neutral;
        joy.set(Expr::JOY, 1.0);
        let img_joy = draw(&joy, 0.55, 32.0);
        assert!(
            changed_pixels(&img_neutral, &img_joy) > 20,
            "{profile:?}: joy must visibly change the face"
        );

        let mut anger = neutral;
        anger.set(Expr::ANGER, 1.0);
        let img_anger = draw(&anger, 0.55, 32.0);
        assert!(
            changed_pixels(&img_neutral, &img_anger) > 20,
            "{profile:?}: anger must visibly change the face"
        );
        assert!(
            changed_pixels(&img_joy, &img_anger) > 20,
            "{profile:?}: joy and anger must look different"
        );

        let mut vowel_a = neutral;
        vowel_a.speak(Vowel::A, 1.0);
        let img_a = draw(&vowel_a, 0.55, 32.0);
        assert!(
            changed_pixels(&img_neutral, &img_a) > 10,
            "{profile:?}: vowel A must visibly open the mouth"
        );

        // 2. A blink closes the eyes (visibly removes the bright sclera pixels).
        let mut blink = neutral;
        blink.set(Expr::BLINK_L, 1.0);
        blink.set(Expr::BLINK_R, 1.0);
        let img_blink = draw(&blink, 0.55, 32.0);
        let open_white = bright_eye_pixels(&img_neutral);
        let shut_white = bright_eye_pixels(&img_blink);
        assert!(
            open_white > 20 && shut_white * 2 < open_white,
            "{profile:?}: blink must close the eyes (open sclera px={open_white}, blink={shut_white})"
        );

        // 3. Past `rig.distance()` (14 m), the face shows neutral even when
        //    framed tightly with a telephoto camera so any cell swap would show.
        let mut expressive = neutral;
        expressive.set(Expr::JOY, 1.0);
        expressive.speak(Vowel::A, 1.0);
        let far_dist = rig.distance() + 2.0;
        let far_neutral = draw(&neutral, far_dist, 1.6);
        let far_expr = draw(&expressive, far_dist, 1.6);
        assert_eq!(
            far_neutral,
            far_expr,
            "{profile:?}: past distance ({far_dist} m > {} m) the face must show neutral",
            rig.distance()
        );
        // Same telephoto check inside distance must still differ (keeps the far assertion honest).
        let mid_dist = rig.distance() - 4.0;
        let mid_neutral = draw(&neutral, mid_dist, 2.5);
        let mid_expr = draw(&expressive, mid_dist, 2.5);
        assert!(
            changed_pixels(&mid_neutral, &mid_expr) > 20,
            "{profile:?}: inside distance ({mid_dist} m) expressions must still show"
        );
    }
}
