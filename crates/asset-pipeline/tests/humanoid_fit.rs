//! A clip of one standard humanoid on another's proportions (issue #395,
//! `humanoid_fit::fit`), judged by the engine's own measure of a planted foot.

mod common;

use common::humanoid::{Body, Humanoid, about, short, tall, upper_body_graph};
use trino_asset_pipeline::anim::{ClipMetrics, Limits, clip_metrics, stance_drift};
use trino_asset_pipeline::humanoid_fit::{Fitted, fit};
use trino_asset_pipeline::model::{ClipData, MeshData, load_mesh_with};
use trino_asset_pipeline::{ModelOptions, bake_model, humanoid, joints};

fn load(h: &Humanoid) -> MeshData {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("h.gltf");
    h.write(&file);
    let opts = ModelOptions {
        anim_fps: 30.0,
        ..ModelOptions::default()
    };
    load_mesh_with(&file, &opts).unwrap()
}

/// `body` playing `clip`, measured (metrics, drift over a whole step).
fn play(body: &MeshData, clip: &ClipData) -> (ClipMetrics, f32) {
    let mut body = body.clone();
    body.skeleton.as_mut().unwrap().clips = vec![clip.clone()];
    let tmdl = body.encode().unwrap();
    (
        clip_metrics(&tmdl, &clip.name, Limits::default()).unwrap(),
        stance_drift(&tmdl, &clip.name).unwrap(),
    )
}

fn clip<'a>(data: &'a MeshData, name: &str) -> &'a ClipData {
    let clips = &data.skeleton.as_ref().unwrap().clips;
    clips.iter().find(|c| c.name == name).unwrap()
}

/// `from`'s walk on `to`, with the feet where the measure wants them.
fn check(from: &Humanoid, to: &Humanoid) -> Fitted {
    let (a, b) = (load(from), load(to));
    let (source, _) = play(&a, clip(&a, "walk"));
    assert!(source.foot_slide < 0.01, "the fixture: {source:?}");
    let fitted = fit(&a, &b, "walk").unwrap();
    let (m, drift) = play(&b, &fitted.clip);
    assert!(m.foot_slide < 0.01, "slides {} m a frame", m.foot_slide);
    assert!(drift < 0.01, "slides {drift} m a step");
    let k = to.leg() / from.leg();
    let depth = source.lowest.min(0.0) * k - 0.001;
    assert!(m.lowest > depth, "{} m under the floor", -m.lowest);
    assert!((fitted.leg_scale - k).abs() < 1e-4);
    let speed = source.speed * k;
    assert!(
        (m.speed - speed).abs() < 0.03 * speed,
        "{} m/s, the source's to scale is {speed}",
        m.speed
    );
    fitted
}

#[test]
fn a_walk_goes_to_other_legs_with_its_feet_planted() {
    let (a, b) = (load(&tall()), load(&short()));
    let fitted = check(&tall(), &short());
    assert!(fitted.warnings.is_empty(), "{:?}", fitted.warnings);
    // The turns alone, with the hips to scale, slide: it is the feet's
    // correction that plants them.
    let mut copy = clip(&a, "walk").clone();
    let rest = |d: &MeshData| d.skeleton.as_ref().unwrap().joints.clone();
    let (ra, rb) = (rest(&a), rest(&b));
    for frame in &mut copy.frames {
        for (j, t) in frame.iter_mut().enumerate() {
            for k in 0..3 {
                t.t[k] = rb[j].rest.t[k] + (t.t[k] - ra[j].rest.t[k]) * fitted.leg_scale;
            }
        }
    }
    let (m, _) = play(&b, &copy);
    assert!(m.foot_slide > 0.01, "a plain copy slides {}", m.foot_slide);
    // And back up, from the short one's own walk.
    let walks = Humanoid {
        walk: true,
        ..short()
    };
    check(&walks, &tall());
}

#[test]
fn everything_but_the_legs_turns_as_it_did() {
    let (a, b) = (load(&tall()), load(&short()));
    let fitted = fit(&a, &b, "walk").unwrap();
    let source = clip(&a, "walk");
    assert_eq!(fitted.clip.frames.len(), source.frames.len());
    assert!(fitted.driven.iter().all(|d| *d));
    for (j, name) in b.joint_names.iter().enumerate() {
        if ["Leg", "Foot"].iter().any(|leg| name.ends_with(leg)) {
            continue;
        }
        for (f, (x, y)) in source.frames.iter().zip(&fitted.clip.frames).enumerate() {
            let same: f32 = x[j].r.iter().zip(&y[j].r).map(|(p, q)| p * q).sum();
            assert!(same.abs() > 0.99999, "{name} in frame {f}: {:?}", y[j].r);
        }
    }
}

#[test]
fn the_joints_own_axes_and_what_hangs_over_them_do_not_matter() {
    let b = Humanoid {
        axes: about([0.0, 0.0, 1.0], 90.0),
        armature: Some((about([1.0, 0.0, 0.0], -90.0), 0.01)),
        ..short()
    };
    check(&tall(), &b);
}

#[test]
fn a_foot_without_toes_rolls_over_its_tip() {
    let b = Humanoid {
        toes: false,
        ..short()
    };
    let fitted = check(&tall(), &b);
    // The heel still rises: the foot is not just kept flat.
    let data = load(&b);
    let foot = data.joint_names.iter().position(|n| n == "leftFoot");
    let rest = fitted.clip.frames[0][foot.unwrap()].r;
    let most = fitted.clip.frames.iter().fold(1.0f32, |m, f| {
        let r = f[foot.unwrap()].r;
        m.min(r.iter().zip(&rest).map(|(a, b)| a * b).sum::<f32>().abs())
    });
    assert!(most < 0.99, "{most}");
}

#[test]
fn hips_sink_until_the_legs_reach_the_ground() {
    // Knees that rest bent have leg to spare standing up; straight ones, with
    // the hips as high, cannot reach the ends of the same step.
    let a = Humanoid {
        knee: 0.12,
        drop: 0.02,
        ..tall()
    };
    let fitted = check(&a, &short());
    assert!(fitted.sink > 0.005, "{}", fitted.sink);
    assert!(fitted.sink < 0.05, "{}", fitted.sink);
    assert_eq!(check(&tall(), &tall()).sink, 0.0);
}

#[test]
fn what_cannot_be_fitted_says_why() {
    let handless = Humanoid {
        without: vec!["leftHand", "rightFoot"],
        ..short()
    };
    let (a, b) = (load(&tall()), load(&short()));
    let e = fit(&a, &load(&handless), "walk").unwrap_err();
    assert!(
        e.starts_with("--to:") && e.contains("leftHand") && e.contains("rightFoot"),
        "{e}"
    );
    assert!(
        fit(&load(&handless), &b, "still")
            .unwrap_err()
            .starts_with("--from:")
    );
    let e = fit(&a, &b, "jump").unwrap_err();
    assert!(e.contains("`jump`") && e.contains("walk"), "{e}");
}

#[test]
fn arms_that_rest_elsewhere_get_a_warning() {
    let b = Humanoid {
        arms_out: true,
        ..short()
    };
    let fitted = check(&tall(), &b);
    let said = fitted.warnings.join("\n");
    assert!(
        said.contains("`leftUpperArm` rests 90 degrees apart"),
        "{said}"
    );
    assert!(!said.contains("Leg"), "{said}");
}

/// Names in common are what a mask needs: one graph, no edit, two builds whose
/// joints are not even in the same places of the list.
#[test]
fn one_graph_with_an_upper_body_mask_plays_on_both() {
    let dir = tempfile::tempdir().unwrap();
    let headless = Humanoid {
        walk: true,
        without: vec!["head"],
        ..short()
    };
    let still = Humanoid {
        still: true,
        ..tall()
    };
    let bodies = [("models/tall", still), ("models/short", headless)].map(|(path, h)| {
        let file = dir.path().join("h.gltf");
        h.write(&file);
        let opts = ModelOptions::default();
        Body {
            path: path.to_string(),
            tmdl: bake_model(&file, &opts).unwrap(),
            joints: joints(&file, &opts).unwrap(),
        }
    });
    let at = |b: &Body| b.joints.iter().position(|j| j.name == "leftUpperArm");
    assert_ne!(at(&bodies[0]), at(&bodies[1]));
    upper_body_graph(&bodies, "walk", "still", "spine");
}

#[test]
fn the_report_counts_what_the_fixture_has() {
    let r = humanoid::check(&load(&tall()).joint_names);
    assert!(r.is_humanoid);
    assert_eq!((r.core_present, r.fingers_present), (17, 0));
    let bird = humanoid::check(&["root", "wing_l", "wing_r"]);
    assert!(!bird.looks_humanoid && !bird.is_humanoid);
}
