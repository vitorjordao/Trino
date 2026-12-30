//! The reference character with its springs, helpers and face on (issues #387,
//! #396, #397, #399): what the manifest declares, on the committed model.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::manifest::Manifest;
use trino_asset_pipeline::model::{bake_model, joint_names};
use trino_core::anim::Springs;
use trino_core::render3d::{Mesh, POSE_JOINTS};
use trino_core::{AnimRef, ClipId, Mat34, Vec3};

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
                    q = q + now[j].transform_point(back(&rest[j], p)) * w;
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
