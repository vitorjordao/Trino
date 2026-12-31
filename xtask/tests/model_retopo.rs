//! Retopology by wrapping tests (issue #402):
//!
//! 1. `retopo_tools_and_trial_report_exist` (plain `#[test]`, no Blender):
//!    verifies `tools/blender/wrap_tools.py`, `tools/blender/retopo_trial.py`,
//!    `docs/art/retopology/README.md`, and every edge-loop PNG referenced by
//!    the report exist and are valid PNGs.
//! 2. `retopo_head_passes_topology_twice_by_skill_steps` (`#[ignore = "needs Blender"]`):
//!    takes a dense sculpted head (different build from the base), runs ONLY
//!    the steps documented in `.agents/skills/character-art/SKILL.md` twice,
//!    verifies deterministic identical output, passes `topo_check` and
//!    `cargo xtask model inspect --topology --strict --profile bends`, and
//!    confirms negative fixtures fail the same gates.
//! 3. `wrap_preserves_hand_loops_and_body_bends` (`#[ignore = "needs Blender"]`):
//!    verifies `wrap_tools.wrap` preserves hand borders/joint loops and body
//!    mirror symmetry/bend loops (`bend_tools.bend_quads`).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn find_blender() -> Option<PathBuf> {
    let exe = format!("blender{}", std::env::consts::EXE_SUFFIX);
    let mut at: Vec<PathBuf> = std::env::var_os("TRINO_BLENDER")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        at.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    let dirs = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    if let Some(home) = std::env::var_os("HOME") {
        for d in dirs(&Path::new(&home).join(".local/opt")) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("blender"))
            {
                at.push(d.join(&exe));
                at.extend(dirs(&d).into_iter().map(|s| s.join(&exe)));
            }
        }
    }
    at.into_iter().find(|p| p.is_file())
}

fn run_inspect(glb: &Path) -> (bool, Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "model",
            "inspect",
            &glb.display().to_string(),
            "--topology",
            "--strict",
            "--profile",
            "bends",
            "--json",
        ])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask model inspect");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let line = stdout.lines().last().unwrap_or("{}");
    let json: Value = serde_json::from_str(line).unwrap_or_else(|e| {
        panic!("invalid inspect json ({e}):\nstdout: {stdout}\nstderr: {stderr}")
    });
    (out.status.success(), json, stderr)
}

#[test]
fn retopo_tools_and_trial_report_exist() {
    let r = root();
    assert!(r.join("tools/blender/wrap_tools.py").is_file());
    assert!(r.join("tools/blender/retopo_trial.py").is_file());

    let readme = std::fs::read_to_string(r.join("docs/art/retopology/README.md"))
        .expect("read docs/art/retopology/README.md");
    assert!(
        readme.contains("QuadriFlow"),
        "report must compare QuadriFlow"
    );
    assert!(readme.contains("QuadLoom") && readme.contains("not run"));
    assert!(readme.contains("LCQRemesh") && readme.contains("not run"));
    assert!(
        readme.contains("## Decision"),
        "report must state a decision"
    );

    for png in [
        "head_edges.png",
        "hand_edges.png",
        "body_edges.png",
        "elbow_bend.png",
    ] {
        assert!(
            readme.contains(png),
            "docs/art/retopology/README.md should embed {png}"
        );
        let bytes = std::fs::read(r.join("docs/art/retopology").join(png))
            .unwrap_or_else(|e| panic!("missing docs/art/retopology/{png}: {e}"));
        assert!(bytes.len() > 2048, "{png} unexpectedly tiny");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{png} is not a PNG");
    }

    let skill = std::fs::read_to_string(r.join(".agents/skills/character-art/SKILL.md"))
        .expect("read character-art SKILL.md");
    assert!(
        skill.contains("wrap_tools.py") && skill.contains("cap_part"),
        "character-art skill must document wrap_tools.py and cap_part"
    );
}

#[test]
#[ignore = "needs Blender"]
fn retopo_head_passes_topology_twice_by_skill_steps() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let script = tmp.path().join("run_skill_head.py");
    let py = r#"
import bmesh, bpy, json, math, os, sys
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree

args = sys.argv[sys.argv.index("--") + 1:]
repo, out_dir = args[0], args[1]

def clear_scene():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for col in (bpy.data.meshes, bpy.data.materials, bpy.data.armatures):
        for item in list(col):
            if item.users == 0:
                col.remove(item)

def load_ns():
    ns = {"__name__": "trino_tools", "REPO": repo}
    for f in ("body_tools.py", "wrap_tools.py", "topo_check.py", "trino_export.py"):
        exec(open(os.path.join(repo, "tools", "blender", f), encoding="utf-8").read(), ns)
    return ns

def make_dense_head(ns):
    t_tgt = ns["proportions"]("heroic", height=1.86, heads=6.8, wide=1.10, eye_radius=0.0170)
    tgt = ns["part"]("head", t_tgt, tier="full")
    tgt.name = "dense_head"
    tgt = ns["cap_part"](tgt, drop=("eyeball_l", "eyeball_r"))
    m = tgt.modifiers.new("Sub", "SUBSURF")
    m.levels = 2
    m.render_levels = 2
    bpy.context.view_layer.update()
    ev = tgt.evaluated_get(bpy.context.evaluated_depsgraph_get())
    me = bpy.data.meshes.new_from_object(ev)
    old = tgt.data
    tgt.modifiers.clear()
    tgt.data = me
    if old.users == 0:
        bpy.data.meshes.remove(old)

    lm, hs = t_tgt["landmarks"], t_tgt["head_scale"]
    nv = len(tgt.data.vertices)
    co = np.empty(nv * 3, dtype=np.float64)
    tgt.data.vertices.foreach_get("co", co)
    co = co.reshape(nv, 3)
    ax, y, z = np.abs(co[:, 0]), co[:, 1], co[:, 2]
    front_w = np.clip((-y) / (0.08 * hs), 0.0, 1.0)
    g = lambda v, c, r: np.exp(-((v - c) / r) ** 2)
    co[:, 1] -= 0.0055 * hs * g(ax, 0.032 * hs, 0.036 * hs) * g(z, lm["brow"][2] + 0.004 * hs, 0.014 * hs) * front_w
    cheek = g(ax, 0.068 * hs, 0.025 * hs) * g(z, lm["nose_tip"][2] + 0.010 * hs, 0.022 * hs) * front_w
    co[:, 0] += np.sign(co[:, 0]) * 0.0065 * hs * cheek
    co[:, 1] -= 0.0045 * hs * cheek
    co[:, 0] += np.sign(co[:, 0]) * 0.0070 * hs * g(ax, 0.062 * hs, 0.024 * hs) * g(z, lm["chin"][2] + 0.030 * hs, 0.024 * hs)
    chin = g(ax, 0.0, 0.024 * hs) * g(z, lm["chin"][2] + 0.008 * hs, 0.018 * hs) * front_w
    co[:, 1] -= 0.0060 * hs * chin
    co[:, 2] -= 0.0040 * hs * chin
    co[:, 1] -= 0.0045 * hs * g(ax, 0.0, 0.014 * hs) * g(z, lm["nose_tip"][2] + 0.012 * hs, 0.022 * hs) * front_w
    co[:, 2] += 0.0060 * hs * g(z, lm["skull_top"][2] - 0.025 * hs, 0.055 * hs)
    tgt.data.vertices.foreach_set("co", co.astype(np.float32).ravel())
    tgt.data.update()

    bvh = BVHTree.FromPolygons([tuple(v.co) for v in tgt.data.vertices], [tuple(p.vertices) for p in tgt.data.polygons])
    keys = ("skull_top", "brow", "eye_l", "nose_tip", "mouth", "chin", "ear_l", "neck_top", "neck")
    tgt_lm = {}
    for k in keys:
        p = np.asarray(lm[k], dtype=np.float64).copy()
        if k == "chin":
            p[1] -= 0.0060 * hs; p[2] -= 0.0040 * hs
        elif k == "nose_tip":
            p[1] -= 0.0040 * hs
        elif k == "brow":
            p[1] -= 0.0050 * hs
        elif k == "skull_top":
            p[2] += 0.0060 * hs
        if k not in ("neck", "neck_top"):
            loc, _, _, _ = bvh.find_nearest(Vector(p.tolist()))
            if loc is not None:
                p = np.array([loc.x, loc.y, loc.z], dtype=np.float64)
        tgt_lm[k] = p.tolist()
    return tgt, tgt_lm

def run_once(tag):
    clear_scene()
    ns = load_ns()
    target, target_landmarks = make_dense_head(ns)

    # Measure un-wrapped adult base distance to confirm wrapping genuinely closes the gap.
    t = ns["proportions"]("adult")
    base = ns["part"]("head", t, tier="full")
    bvh_t = BVHTree.FromPolygons([tuple(v.co) for v in target.data.vertices], [tuple(p.vertices) for p in target.data.polygons])
    before_mm = float(np.mean([bvh_t.find_nearest(v.co)[3] for v in base.data.vertices]) * 1000.0)

    # ---- Exact steps from `.agents/skills/character-art/SKILL.md` ----
    rep = ns["wrap"](base, target, (t["landmarks"], target_landmarks), out="retopo_head")
    chk = ns["topo_check"](
        "retopo_head",
        profile="bends",
        plan={"joints": {}, "loose_pieces": ["eyeball_l", "eyeball_r"], "open_borders": {"neck": 24}},
    )
    closed = ns["cap_part"]("retopo_head", drop=("eyeball_l", "eyeball_r"), out="retopo_head_closed")
    glb_path = os.path.join(out_dir, f"head_{tag}.glb")
    ns["export_glb"]([closed.name], glb_path, animations=False)

    # Also export the uncapped head once as a negative fixture for #392 `model inspect --strict`.
    if tag == "run1":
        ns["export_glb"](["retopo_head"], os.path.join(out_dir, "head_uncapped.glb"), animations=False)

    co = np.empty(len(closed.data.vertices) * 3, dtype=np.float32)
    closed.data.vertices.foreach_get("co", co)
    return {
        "before_mean_mm": round(before_mm, 3),
        "wrap": rep,
        "topo_errors": [(e["check"], e["region"], e["message"]) for e in chk["errors"] if e["check"] != "density"],
        "topo_numbers": chk["numbers"],
        "coords_hex": co.tobytes().hex()[:128],
        "coords_len": len(co),
        "glb": glb_path,
    }

r1 = run_once("run1")
r2 = run_once("run2")
with open(os.path.join(out_dir, "report.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump({"run1": r1, "run2": r2}, f, indent=2)
print("SKILL_HEAD_OK")
"#;
    std::fs::write(&script, py).expect("write script");

    let out = Command::new(&blender)
        .args([
            "--background",
            "--factory-startup",
            "--python-exit-code",
            "1",
            "--python",
        ])
        .arg(&script)
        .arg("--")
        .arg(root())
        .arg(tmp.path())
        .output()
        .expect("spawn Blender");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("SKILL_HEAD_OK"),
        "Blender skill head script failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let rep: Value = serde_json::from_str(
        &std::fs::read_to_string(tmp.path().join("report.json")).expect("read report.json"),
    )
    .expect("parse report.json");

    let glb1 = std::fs::read(tmp.path().join("head_run1.glb")).expect("read head_run1.glb");
    let glb2 = std::fs::read(tmp.path().join("head_run2.glb")).expect("read head_run2.glb");
    assert_eq!(
        glb1, glb2,
        "two independent runs must produce byte-identical GLB"
    );

    for tag in ["run1", "run2"] {
        let r = &rep[tag];
        let before = r["before_mean_mm"].as_f64().unwrap();
        let after = r["wrap"]["distance_mean_mm"].as_f64().unwrap();
        let p95 = r["wrap"]["distance_p95_mm"].as_f64().unwrap();
        assert!(
            before > 15.0 && after < 1.5 && after < before * 0.1 && p95 < 5.0,
            "{tag}: expected wrap to close gap sharply (before={before} mm, mean={after} mm, p95={p95} mm)"
        );
        assert_eq!(
            r["wrap"]["folded_faces"].as_u64(),
            Some(0),
            "{tag}: folded faces"
        );
        assert_eq!(
            r["wrap"]["symmetry_mm"].as_f64(),
            Some(0.0),
            "{tag}: mirror symmetry"
        );
        assert_eq!(
            r["wrap"]["open_edges"].as_u64(),
            Some(24),
            "{tag}: neck border edges"
        );
        assert_eq!(
            r["topo_errors"].as_array().unwrap().len(),
            0,
            "{tag}: unexpected topo_check errors: {}",
            r["topo_errors"]
        );

        let (ok, inspect_json, insp_err) = run_inspect(&tmp.path().join(format!("head_{tag}.glb")));
        assert!(
            ok && inspect_json["topology"]["ok"].as_bool() == Some(true),
            "{tag}: model inspect --topology --strict --profile bends failed: {inspect_json}\n{insp_err}"
        );
        assert_eq!(
            inspect_json["topology"]["findings"]
                .as_array()
                .unwrap()
                .len(),
            0,
            "{tag}: expected zero #392 findings: {inspect_json}"
        );
    }

    // Honest negative fixture: uncapped head with loose eyeballs must fail `--strict --profile bends`.
    let (neg_ok, neg_json, _) = run_inspect(&tmp.path().join("head_uncapped.glb"));
    assert!(
        !neg_ok && neg_json["topology"]["ok"].as_bool() == Some(false),
        "uncapped head with open neck and loose eyeballs must fail --strict: {neg_json}"
    );
}

#[test]
#[ignore = "needs Blender"]
fn wrap_preserves_hand_loops_and_body_bends() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let script = tmp.path().join("run_hand_body.py");
    let py = r#"
import bpy, json, os, sys
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
repo, out_dir = args[0], args[1]

ns = {"__name__": "trino_tools", "REPO": repo}
for f in ("body_tools.py", "wrap_tools.py", "topo_check.py", "rig_tools.py", "bend_tools.py"):
    exec(open(os.path.join(repo, "tools", "blender", f), encoding="utf-8").read(), ns)

# 1. Hand wrap preserves 12-edge wrist border, 0 folded faces, and 3 loops on all 10 finger/thumb joints.
for o in list(bpy.data.objects):
    bpy.data.objects.remove(o, do_unlink=True)
t_base = ns["proportions"]("adult")
t_tgt = ns["proportions"]("heroic", height=1.92, hand=1.18, limb=1.15)
base_h = ns["part"]("hand", t_base, tier="full", side="l")
tgt_h = ns["part"]("hand", t_tgt, tier="full", side="l")
tgt_h.name = "tgt_hand"

def hand_lm(obj, t):
    wr, along, wide, back = ns["_hand_frame"](t, 1)
    h = t["hand"]
    names = json.loads(obj.get("trino_regions", '["none"]'))
    reg = np.zeros(len(obj.data.polygons), dtype=np.int32)
    obj.data.attributes["region"].data.foreach_get("value", reg)
    co = np.empty(len(obj.data.vertices) * 3, dtype=np.float64)
    obj.data.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    out = {"wrist": wr.tolist(), "palm_b": (wr + along * h["length"] * 0.28 + back * h["thick"]).tolist()}
    for fn in ("thumb", "index", "middle", "ring", "little"):
        rid = names.index(f"{fn}_l")
        vids = sorted({vi for p, r in zip(obj.data.polygons, reg) if r == rid for vi in p.vertices})
        pts = co[vids]
        proj = (pts - wr) @ along
        out[f"{fn}_0"] = pts[proj <= np.percentile(proj, 15)].mean(axis=0).tolist()
        out[f"{fn}_1"] = pts[proj >= np.percentile(proj, 92)].mean(axis=0).tolist()
    return out

s_lm, d_lm = hand_lm(base_h, t_base), hand_lm(tgt_h, t_tgt)
tgt_h = ns["cap_part"](tgt_h, drop=())
m = tgt_h.modifiers.new("Sub", "SUBSURF")
m.levels = 1
m.render_levels = 1
bpy.context.view_layer.update()

h_rep = ns["wrap"](base_h, tgt_h, (s_lm, d_lm), out="w_hand", mirror=False)
hj = {k: v for k, v in json.loads(bpy.data.objects["w_hand"]["trino_joints"]).items()
      if k.startswith("left") and any(f in k for f in ("Thumb", "Index", "Middle", "Ring", "Little"))}
h_tc = ns["topo_check"]("w_hand", profile="bends", plan={"joints": hj, "open_borders": {"palm_l": 12}, "uneven": True})

# 2. Body wrap onto a different build keeps symmetry, regions, all joint loops, and clean 120 deg elbow bend.
for o in list(bpy.data.objects):
    bpy.data.objects.remove(o, do_unlink=True)
t_b2 = ns["proportions"]("slim", height=1.68, wide=0.92, limb=0.90)
base_b = ns["body"](t_base, tier="full", name="base_body")
tgt_b = ns["body"](t_b2, tier="full", name="tgt_body")
tgt_b = ns["cap_part"](tgt_b, drop=("eyeball_l", "eyeball_r"))
m = tgt_b.modifiers.new("Sub", "SUBSURF")
m.levels = 1
m.render_levels = 1
bpy.context.view_layer.update()

b_rep = ns["wrap"](base_b, tgt_b, (t_base["landmarks"], t_b2["landmarks"]), out="w_body")
arm = ns["humanoid"](bpy.data.objects["w_body"], tier="full")
bq = ns["bend_quads"](bpy.data.objects["w_body"], arm, {"leftLowerArm": ("X", 120)})
b_tc = ns["topo_check"]("w_body", profile="bends", plan={"loose_pieces": ["eyeball_l", "eyeball_r"], "min_joint_loops": 2})

with open(os.path.join(out_dir, "hb.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump({
        "hand": {"wrap": h_rep, "joint_loops": h_tc["numbers"]["joint_loops"]},
        "body": {"wrap": b_rep, "elbow_120": bq, "joint_loops": b_tc["numbers"]["joint_loops"]},
    }, f, indent=2)
print("HAND_BODY_OK")
"#;
    std::fs::write(&script, py).expect("write script");

    let out = Command::new(&blender)
        .args([
            "--background",
            "--factory-startup",
            "--python-exit-code",
            "1",
            "--python",
        ])
        .arg(&script)
        .arg("--")
        .arg(root())
        .arg(tmp.path())
        .output()
        .expect("spawn Blender");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("HAND_BODY_OK"),
        "Blender hand/body wrap test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let rep: Value = serde_json::from_str(
        &std::fs::read_to_string(tmp.path().join("hb.json")).expect("read hb.json"),
    )
    .expect("parse hb.json");

    // Hand assertions.
    let hw = &rep["hand"]["wrap"];
    assert_eq!(
        hw["folded_faces"].as_u64(),
        Some(0),
        "hand folded_faces: {hw}"
    );
    assert_eq!(
        hw["open_edges"].as_u64(),
        Some(12),
        "hand wrist border: {hw}"
    );
    assert!(
        hw["distance_mean_mm"].as_f64().unwrap() < 1.5,
        "hand mean dist: {hw}"
    );
    for (jn, cnt) in rep["hand"]["joint_loops"].as_object().unwrap() {
        assert!(
            cnt.as_u64().unwrap() >= 3,
            "hand joint {jn} loops={cnt} < 3"
        );
    }

    // Body assertions.
    let bw = &rep["body"]["wrap"];
    assert_eq!(
        bw["folded_faces"].as_u64(),
        Some(0),
        "body folded_faces: {bw}"
    );
    assert_eq!(bw["symmetry_mm"].as_f64(), Some(0.0), "body symmetry: {bw}");
    assert!(
        bw["distance_mean_mm"].as_f64().unwrap() < 1.5,
        "body mean dist: {bw}"
    );
    for (jn, cnt) in rep["body"]["joint_loops"].as_object().unwrap() {
        assert!(
            cnt.as_u64().unwrap() >= 2,
            "body joint {jn} loops={cnt} < 2"
        );
    }
    let bq = &rep["body"]["elbow_120"];
    assert!(
        bq["max_angle_change_deg"].as_f64().unwrap() < 90.0,
        "wrapped body 120 deg elbow distortion too high: {bq}"
    );
}
