//! Stylized toon shading on the reference character (issue #400, ADR 0115):
//!
//! 1. `lamplighter_outline_width_varies_under_25_percent_from_2m_to_20m`:
//!    normal GPU-gated test measuring `HullOutline` width around the posed
//!    arm-out lamplighter from 2 m to 20 m beside `access::Outline`.
//! 2. `lamplighter_cheek_shadow_8_lights_sheet` (`#[ignore]`): draws the
//!    lamplighter's head under 8 lights around it with its own normals (row 0)
//!    and sphere-transferred normals (row 1), writes a 2x8 sheet to
//!    `docs/art/lamplighter/tools/cheek_shadow.png`, and counts connected
//!    components of the shaded area on the face's front per light.
//! 3. `lamplighter_toon_vs_plain_1080p` (`#[ignore]`): PC 1080p side-by-side
//!    render of the plain lamplighter beside the toon-shaded lamplighter into
//!    `docs/art/lamplighter/tools/toon_compare.png`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;

use trino_asset_pipeline::manifest::Manifest;
use trino_asset_pipeline::model::bake_model;
use trino_asset_pipeline::{Platform, decode_png, resolve_source};
use trino_core::access::{Outline, draw_outlined};
use trino_core::render3d::{Camera3, Light, Mesh};
use trino_core::{
    AnimRef, ClipId, Color, DEFAULT_LIGHT, HullOutline, Mat34, Material, ModelId, ModelParams,
    OutlineWidth, Ramp, RampBias, Renderer, Shading, SpriteId, ToonSurface, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const LAMP_OWN: ModelId = ModelId(0x400A_0001);
const LAMP_SPHERE: ModelId = ModelId(0x400A_0002);
const GROUND: ModelId = ModelId(0x400A_0003);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(w: u32, h: u32) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(w, h);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
}

/// Bake the lamplighter GLB at `glb_path` using the manifest's PC options,
/// optionally enabling welded `outline_normals` for smooth hull extrusion.
fn bake_lamplighter(glb_path: &Path, outline_normals: bool) -> Vec<u8> {
    let manifest = Manifest::load(&root().join("assets/manifest.toml")).unwrap();
    let decl = &manifest.models["lamplighter"];
    let mut opts = decl.options_for(Platform::Pc, "lamplighter");
    opts.outline_normals = outline_normals;
    bake_model(glb_path, &opts).unwrap()
}

/// Upload the PC lamplighter's default texture (when declared in manifest.toml).
fn upload_lamplighter_texture(r: &mut PcRenderer) {
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    if let Some(tex) = &manifest.models["lamplighter"].texture
        && let Some(short) = tex.strip_prefix("sprites/")
        && let Some(sdecl) = manifest.sprites.get(short)
    {
        let src = resolve_source(&assets, Platform::Pc, &sdecl.file).unwrap();
        let (w, h, rgba) = decode_png(&src).unwrap();
        r.upload_sprite(SpriteId::from_path(tex), w, h, &rgba);
    }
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

/// Export the PC lamplighter from `tools/blender/lamplighter.py` into `out_dir`
/// with optional `--sphere-normals` / `--toon-attrs`.
fn export_lamplighter_variant(
    blender: &Path,
    out_dir: &Path,
    sphere_normals: bool,
    toon_attrs: bool,
) -> PathBuf {
    let mut cmd = Command::new(blender);
    cmd.args([
        "--background",
        "--factory-startup",
        "--python-exit-code",
        "3",
        "--python",
    ])
    .arg(root().join("tools/blender/lamplighter.py"))
    .arg("--")
    .arg("pc")
    .arg("--out")
    .arg(out_dir)
    .current_dir(root());
    if sphere_normals {
        cmd.arg("--sphere-normals");
    }
    if toon_attrs {
        cmd.arg("--toon-attrs");
    }
    let out = cmd.output().expect("spawn blender");
    assert!(
        out.status.success(),
        "lamplighter.py failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let glb = out_dir.join("lamplighter.glb");
    assert!(glb.is_file(), "missing exported {}", glb.display());
    glb
}

/// Measure silhouette outline pixel thickness around the lamplighter in an
/// arm-out pose (`reach` clip at peak extension) from 2 m to 20 m:
/// `HullOutline` stays under 25 % variation, compared beside `access::Outline`.
#[test]
fn lamplighter_outline_width_varies_under_25_percent_from_2m_to_20m() {
    let _gpu = gpu();
    let (w, h) = (960u32, 1080u32);
    let Some(mut r) = headless(w, h) else {
        return;
    };

    let glb = root().join("assets/shared/models/lamplighter/lamplighter.glb");
    let blob = bake_lamplighter(&glb, true);
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let reach_id = ClipId::from_name("reach");
    let reach_dur = mesh
        .find_clip(reach_id)
        .expect("lamplighter must have a `reach` clip")
        .duration();
    // Peak extension of the left arm in `reach` (`lamplighter.py`: key at 0.45).
    let pose = Some(AnimRef::new(reach_id, reach_dur * 0.45));
    r.upload_mesh(LAMP_OWN, blob);

    let line_c = Color::rgb(255, 0, 220);
    let bg = Color::rgb(10, 10, 20);
    let hull = HullOutline {
        color: line_c,
        px: 4.0,
        width: OutlineWidth::Even,
        min_px: 0.75,
        max_px: 8.0,
    };
    let light = Light {
        dir: Vec3::new(0.45, -0.55, -0.70),
        ..DEFAULT_LIGHT
    };

    let is_line = |px: &[u8]| {
        px[0].abs_diff(line_c.r) <= 4
            && px[1].abs_diff(line_c.g) <= 4
            && px[2].abs_diff(line_c.b) <= 4
    };
    let is_bg = |px: &[u8]| {
        px[0].abs_diff(bg.r) <= 3 && px[1].abs_diff(bg.g) <= 3 && px[2].abs_diff(bg.b) <= 3
    };

    // The line's width across itself, at every pixel of the character that
    // touches it: the distance to the nearest pixel of the background. A run
    // along the row reads a slanted edge as a thicker line. Only where the way
    // there is all line: a line inside the character has no width to compare.
    let measure = |img: &[u8]| -> (f32, f32, f32, usize) {
        const REACH: i32 = 14;
        let px = |x: i32, y: i32| &img[((y * w as i32 + x) * 4) as usize..][..4];
        let mut widths = Vec::new();
        for y in REACH..h as i32 - REACH {
            for x in REACH..w as i32 - REACH {
                let here = px(x, y);
                let beside = [(1, 0), (-1, 0), (0, 1), (0, -1)];
                if is_bg(here)
                    || is_line(here)
                    || !beside.iter().any(|&(i, j)| is_line(px(x + i, y + j)))
                {
                    continue;
                }
                let near = (-REACH..=REACH)
                    .flat_map(|j| (-REACH..=REACH).map(move |i| (i, j)))
                    .filter(|&(i, j)| is_bg(px(x + i, y + j)))
                    .min_by_key(|&(i, j)| i * i + j * j);
                let Some((i, j)) = near else { continue };
                let steps = i.abs().max(j.abs());
                let line_only = (1..steps).all(|k| {
                    let at = |d: i32| (d as f32 * k as f32 / steps as f32).round() as i32;
                    is_line(px(x + at(i), y + at(j)))
                });
                if line_only && i * i + j * j <= REACH * REACH {
                    widths.push(((i * i + j * j) as f32).sqrt() - 1.0);
                }
            }
        }
        assert!(!widths.is_empty(), "no outline edges measured");
        widths.sort_by(|a, b| a.total_cmp(b));
        let n = widths.len();
        (widths[n / 2], widths[n / 10], widths[(n * 9) / 10], n)
    };

    // Measure vertical outline run length along the top and bottom silhouette
    // edges of the outstretched arm (columns to the left of the torso).
    let measure_arm = |img: &[u8]| -> (f32, f32) {
        let (mut top_runs, mut bot_runs) = (Vec::new(), Vec::new());
        // Find overall horizontal bounds of the character.
        let mut x_min = w;
        let mut x_max = 0u32;
        for y in 0..h {
            let row = |x: u32| &img[((y * w + x) * 4) as usize..][..4];
            if let Some(first) = (0..w).find(|&x| !is_bg(row(x))) {
                x_min = x_min.min(first);
            }
            if let Some(last) = (0..w).rev().find(|&x| !is_bg(row(x))) {
                x_max = x_max.max(last);
            }
        }
        // The outstretched left arm occupies the leftmost ~35% of the character's
        // width (columns clearly separated from the torso).
        let arm_end = x_min + ((x_max.saturating_sub(x_min)) as f32 * 0.35) as u32;
        for x in x_min..arm_end {
            let col = |y: u32| &img[((y * w + x) * 4) as usize..][..4];
            let Some(first) = (0..h).find(|&y| !is_bg(col(y))) else {
                continue;
            };
            let Some(last) = (0..h).rev().find(|&y| !is_bg(col(y))) else {
                continue;
            };
            if last <= first + 2 {
                continue;
            }
            let top = (first..=last).take_while(|&y| is_line(col(y))).count() as f32;
            let bot = (first..=last)
                .rev()
                .take_while(|&y| is_line(col(y)))
                .count() as f32;
            top_runs.push(top);
            bot_runs.push(bot);
        }
        let med = |v: &mut Vec<f32>| {
            if v.is_empty() {
                0.0
            } else {
                v.sort_by(|a, b| a.total_cmp(b));
                v[v.len() / 2]
            }
        };
        (med(&mut top_runs), med(&mut bot_runs))
    };

    let distances = [2.0f32, 4.0, 8.0, 14.0, 20.0];
    let mut hull_medians = Vec::new();
    let mut acc_medians = Vec::new();
    println!(
        "dist(m) | HullOutline med (p10..p90) arm(top/bot) | access::Outline med (p10..p90) arm(top/bot)"
    );
    for &dist in &distances {
        // Front-three-quarter angle so the raised/outstretched left arm projects
        // clearly outside the torso silhouette.
        let yaw = 22.0f32.to_radians();
        let cam = Camera3 {
            eye: Vec3::new(-dist * yaw.sin(), 0.98, dist * yaw.cos()),
            target: Vec3::new(0.0, 0.98, 0.0),
            fov_y: 55.0f32.to_radians(),
            ..Camera3::DEFAULT
        };

        // 1. HullOutline
        r.begin_frame(bg);
        r.set_camera(&cam);
        r.set_light(&light);
        let p = ToonSurface::with_outline(hull).over(
            &mut r,
            &ModelParams {
                anim: pose,
                ..ModelParams::DEFAULT
            },
        );
        r.draw_model_matrix(LAMP_OWN, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        let hull_img = r.read_offscreen();
        let hm = measure(&hull_img);
        let ha = measure_arm(&hull_img);
        hull_medians.push(hm.0);
        // Around the body, a pixel to each side of the 4 asked for. Farther off
        // the line closes gaps narrower than itself (fingers, the strap).
        assert!(
            dist > 4.0 || (hm.1 >= 2.9 && hm.2 <= 5.1),
            "at {dist} m the line goes from {} to {} px around the character",
            hm.1,
            hm.2
        );

        // 2. access::Outline beside it (same 4 px target, scaled about bounding sphere)
        let ring = Outline::new(line_c, Vec3::new(0.0, 0.95, 0.0), 1.05).with_pixels(4.0);
        r.begin_frame(bg);
        r.set_camera(&cam);
        r.set_light(&light);
        let ap = ModelParams {
            anim: pose,
            ..ModelParams::DEFAULT
        };
        draw_outlined(
            &mut r,
            &cam,
            LAMP_OWN,
            &Transform3::default(),
            Material::VertexLit,
            &ap,
            Some(&ring),
        );
        r.end_frame();
        let acc_img = r.read_offscreen();
        let am = measure(&acc_img);
        let aa = measure_arm(&acc_img);
        acc_medians.push(am.0);

        if std::env::var("TRINO_EVIDENCE").is_ok() && (dist - 2.0).abs() < 0.1 {
            let dir = root().join("target/evidence/toon");
            write_png(&dir.join("lamplighter_arm_hull_2m.png"), w, h, &hull_img);
            write_png(&dir.join("lamplighter_arm_access_2m.png"), w, h, &acc_img);
        }

        println!(
            "{dist:6.1}  | {:5.2} ({:4.1}..{:4.1}) arm {:3.0}/{:3.0}     | {:5.2} ({:4.1}..{:4.1}) arm {:3.0}/{:3.0}",
            hm.0, hm.1, hm.2, ha.0, ha.1, am.0, am.1, am.2, aa.0, aa.1
        );
    }

    let spread_of = |v: &[f32]| {
        let lo = v.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        (hi - lo) / lo.max(1e-3)
    };
    let hull_spread = spread_of(&hull_medians);
    let acc_spread = spread_of(&acc_medians);
    println!(
        "HullOutline 2m..20m medians={hull_medians:?}, spread={:.1}% (access::Outline medians={acc_medians:?}, spread={:.1}%)",
        hull_spread * 100.0,
        acc_spread * 100.0
    );
    assert!(
        hull_spread < 0.25,
        "HullOutline width variation {:.1}% >= 25% around the lamplighter: {hull_medians:?}",
        hull_spread * 100.0
    );
}

/// Count 4-connected components of `mask` (`w * h` bools), returning
/// `(components_ge_min_px, total_raw_components, total_true_pixels)`.
fn connected_components(mask: &[bool], w: usize, h: usize, min_px: usize) -> (usize, usize, usize) {
    let mut seen = vec![false; w * h];
    let mut q = VecDeque::new();
    let (mut major, mut raw, mut total) = (0usize, 0usize, 0usize);
    for idx in 0..(w * h) {
        if !mask[idx] || seen[idx] {
            continue;
        }
        raw += 1;
        seen[idx] = true;
        q.push_back(idx);
        let mut size = 0usize;
        while let Some(cur) = q.pop_front() {
            size += 1;
            let (cx, cy) = (cur % w, cur / w);
            for (nx, ny) in [
                (cx.wrapping_sub(1), cy),
                (cx + 1, cy),
                (cx, cy.wrapping_sub(1)),
                (cx, cy + 1),
            ] {
                if nx < w && ny < h {
                    let ni = ny * w + nx;
                    if mask[ni] && !seen[ni] {
                        seen[ni] = true;
                        q.push_back(ni);
                    }
                }
            }
        }
        total += size;
        if size >= min_px {
            major += 1;
        }
    }
    (major, raw, total)
}

/// Keep only the largest 4-connected component of `mask` (isolates the face
/// front skin cleanly from the neck below the jaw/collar).
fn largest_component(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut seen = vec![false; w * h];
    let mut q = VecDeque::new();
    let mut best: Vec<usize> = Vec::new();
    for idx in 0..(w * h) {
        if !mask[idx] || seen[idx] {
            continue;
        }
        seen[idx] = true;
        q.push_back(idx);
        let mut comp = Vec::new();
        while let Some(cur) = q.pop_front() {
            comp.push(cur);
            let (cx, cy) = (cur % w, cur / w);
            for (nx, ny) in [
                (cx.wrapping_sub(1), cy),
                (cx + 1, cy),
                (cx, cy.wrapping_sub(1)),
                (cx, cy + 1),
            ] {
                if nx < w && ny < h {
                    let ni = ny * w + nx;
                    if mask[ni] && !seen[ni] {
                        seen[ni] = true;
                        q.push_back(ni);
                    }
                }
            }
        }
        if comp.len() > best.len() {
            best = comp;
        }
    }
    let mut out = vec![false; w * h];
    for i in best {
        out[i] = true;
    }
    out
}

/// Issue #400 evidence sheet: draws the lamplighter's head on PC with the toon
/// ramp under 8 lights around it — row 0 with the head's own normals, row 1
/// with sphere-transferred normals — writes `docs/art/lamplighter/tools/cheek_shadow.png`
/// (2x8 sheet), and measures connected components of the shaded area on the
/// face's front per light.
#[test]
#[ignore = "evidence sheet + needs Blender"]
fn lamplighter_cheek_shadow_8_lights_sheet() {
    let _gpu = gpu();
    let Some(blender) = find_blender() else {
        eprintln!("skipping: no Blender (set TRINO_BLENDER)");
        return;
    };
    let (cw, ch) = (256u32, 256u32);
    let Some(mut r) = headless(cw, ch) else {
        return;
    };

    let own_glb = root().join("assets/shared/models/lamplighter/lamplighter.glb");
    let tmp = tempfile::tempdir().unwrap();
    let sphere_glb = export_lamplighter_variant(&blender, tmp.path(), true, false);

    let own_blob = bake_lamplighter(&own_glb, false);
    let sphere_blob = bake_lamplighter(&sphere_glb, false);
    assert_ne!(
        own_blob, sphere_blob,
        "sphere-transferred normals must differ from the head's own normals"
    );
    r.upload_mesh(LAMP_OWN, own_blob);
    r.upload_mesh(LAMP_SPHERE, sphere_blob);
    upload_lamplighter_texture(&mut r);

    // Front-on head close-up camera.
    let cam = Camera3 {
        eye: Vec3::new(0.0, 1.60, 0.56),
        target: Vec3::new(0.0, 1.59, 0.0),
        fov_y: 30.0f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let bg = Color::rgb(196, 204, 210);
    let idle = Some(AnimRef::new(ClipId::from_name("idle"), 0.0));

    // Unlit skin mask on the face's front (accepting soft blush and baked AO
    // around `SKIN = (222, 168, 132)`), clipped above the chin/neck border
    // and restricted to the largest connected face skin region.
    r.begin_frame(bg);
    r.set_camera(&cam);
    r.set_light(&DEFAULT_LIGHT);
    r.draw_model_matrix(
        LAMP_OWN,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &ModelParams {
            anim: idle,
            shading: Shading::Unlit,
            ..ModelParams::DEFAULT
        },
    );
    r.end_frame();
    let unlit = r.read_offscreen();
    let skin = [222u8, 168, 132];
    let mut raw_skin = vec![false; (cw * ch) as usize];
    // Exclude neck below chin (chin sits around row 188 of 256).
    let chin_cut = (ch as f32 * 0.76) as u32;
    for y in 0..chin_cut {
        for x in 0..cw {
            let px = &unlit[((y * cw + x) * 4) as usize..][..4];
            if px[0].abs_diff(skin[0]) <= 36
                && px[1].abs_diff(skin[1]) <= 36
                && px[2].abs_diff(skin[2]) <= 36
                && px[0] > px[1] + 24
                && px[1] > px[2] + 14
            {
                raw_skin[(y * cw + x) as usize] = true;
            }
        }
    }
    let face_mask = largest_component(&raw_skin, cw as usize, ch as usize);
    let skin_total = face_mask.iter().filter(|&&b| b).count();
    assert!(
        skin_total > 4000,
        "face skin mask too small ({skin_total} px)"
    );
    // Cheek / mid-face skin band (below the eyes down to the chin: rows
    // 52%..76% of the cell), so eye sockets/eyeballs do not artificially sever
    // a single continuous shadow edge running across the cheek.
    let cheek_y0 = (ch as f32 * 0.52) as usize;
    let mut cheek_mask = vec![false; (cw * ch) as usize];
    for y in cheek_y0..chin_cut as usize {
        for x in 0..cw as usize {
            let i = y * cw as usize + x;
            if face_mask[i] {
                cheek_mask[i] = true;
            }
        }
    }
    let cheek_total = cheek_mask.iter().filter(|&&b| b).count();
    assert!(
        cheek_total > 2000,
        "cheek mask too small ({cheek_total} px)"
    );

    let ramp = Ramp {
        shade: Color::rgb(172, 128, 140),
        at: 0.45,
        soft: 0.02,
        bias: RampBias::None,
    };
    let is_shaded = |px: &[u8], base: &[u8]| {
        let bf = [
            base[0] as f32 / 255.0,
            base[1] as f32 / 255.0,
            base[2] as f32 / 255.0,
        ];
        let lit_rgb = ramp.shade(bf, 1.0).map(|c| c * 255.0);
        let shd_rgb = ramp.shade(bf, 0.0).map(|c| c * 255.0);
        let d_lit: f32 = (0..3).map(|c| (px[c] as f32 - lit_rgb[c]).powi(2)).sum();
        let d_shd: f32 = (0..3).map(|c| (px[c] as f32 - shd_rgb[c]).powi(2)).sum();
        d_shd < d_lit
    };

    // 8 light directions evenly around the head (azimuth 0 deg = straight onto
    // the +Z face; 90 deg = from character's left; 180 deg = backlit; 270 deg =
    // from character's right), with a gentle downward key angle (-0.25 Y).
    let angles_deg = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
    let pad = 2u32;
    let sw = cw * 8 + pad * 7;
    let sh = ch * 2 + pad;
    let mut sheet = vec![32u8; (sw * sh * 4) as usize];
    for px in sheet.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }

    let mut own_cheek = Vec::new();
    let mut sph_cheek = Vec::new();
    let mut own_face = Vec::new();
    let mut sph_face = Vec::new();
    println!(
        "azimuth | own normals: cheek comps (raw) / face comps | sphere normals: cheek comps (raw) / face comps"
    );
    for (col, &deg) in angles_deg.iter().enumerate() {
        let rad = deg.to_radians();
        // Light travels toward the head: at 0 deg it comes from +Z, so dir = (0, -0.25, -1).
        let light = Light {
            dir: Vec3::new(-rad.sin(), -0.25, -rad.cos()).normalized(),
            color: Color::WHITE,
            ambient: 0.35,
            ambient_color: Color::WHITE,
            ..DEFAULT_LIGHT
        };

        for (row, model_id) in [LAMP_OWN, LAMP_SPHERE].into_iter().enumerate() {
            r.begin_frame(bg);
            r.set_camera(&cam);
            r.set_light(&light);
            let p = ToonSurface::with_ramp(ramp).over(
                &mut r,
                &ModelParams {
                    anim: idle,
                    ..ModelParams::DEFAULT
                },
            );
            r.draw_model_matrix(model_id, &Mat34::IDENTITY, Material::VertexLit, &p);
            r.end_frame();
            let img = r.read_offscreen();

            // Copy cell into 2x8 sheet.
            let ox = col as u32 * (cw + pad);
            let oy = row as u32 * (ch + pad);
            for y in 0..ch {
                let src = ((y * cw) * 4) as usize;
                let dst = (((oy + y) * sw + ox) * 4) as usize;
                sheet[dst..dst + (cw * 4) as usize]
                    .copy_from_slice(&img[src..src + (cw * 4) as usize]);
            }

            // Connected components of shaded area on the cheek band and whole face front.
            let mut shaded_face = vec![false; (cw * ch) as usize];
            let mut shaded_cheek = vec![false; (cw * ch) as usize];
            for i in 0..(cw * ch) as usize {
                if face_mask[i] && is_shaded(&img[i * 4..i * 4 + 4], &unlit[i * 4..i * 4 + 4]) {
                    shaded_face[i] = true;
                    if cheek_mask[i] {
                        shaded_cheek[i] = true;
                    }
                }
            }
            let fc = connected_components(&shaded_face, cw as usize, ch as usize, 8);
            let cc = connected_components(&shaded_cheek, cw as usize, ch as usize, 8);
            if row == 0 {
                own_face.push(fc);
                own_cheek.push(cc);
            } else {
                sph_face.push(fc);
                sph_cheek.push(cc);
            }
        }
        let (oc, of) = (own_cheek[col], own_face[col]);
        let (sc, sf) = (sph_cheek[col], sph_face[col]);
        println!(
            "{deg:5.0} deg | cheek {:4}/{cheek_total} ({:4.1}%) c={} ({} raw) face c={} | cheek {:4}/{cheek_total} ({:4.1}%) c={} ({} raw) face c={}",
            oc.2,
            100.0 * oc.2 as f32 / cheek_total as f32,
            oc.0,
            oc.1,
            of.0,
            sc.2,
            100.0 * sc.2 as f32 / cheek_total as f32,
            sc.0,
            sc.1,
            sf.0,
        );
    }

    let out_path = root().join("docs/art/lamplighter/tools/cheek_shadow.png");
    write_png(&out_path, sw, sh, &sheet);
    println!("wrote {}", out_path.display());

    for (i, &deg) in angles_deg.iter().enumerate() {
        assert!(
            sph_cheek[i].0 <= 1,
            "sphere normals at {deg} deg had {} shaded components (>=8 px, {} raw) on the cheek",
            sph_cheek[i].0,
            sph_cheek[i].1
        );
    }
}

/// PC 1080p side-by-side look at the lamplighter: plain Gouraud on the left,
/// toon ramp + inverted-hull outline (with sphere face normals and `_RAMP`/
/// `_LINE` attributes) on the right. Writes
/// `docs/art/lamplighter/tools/toon_compare.png`.
#[test]
#[ignore = "1080p evidence + needs Blender"]
fn lamplighter_toon_vs_plain_1080p() {
    let _gpu = gpu();
    let Some(blender) = find_blender() else {
        eprintln!("skipping: no Blender (set TRINO_BLENDER)");
        return;
    };
    let (w, h) = (1920u32, 1080u32);
    let Some(mut r) = headless(w, h) else {
        return;
    };

    let own_glb = root().join("assets/shared/models/lamplighter/lamplighter.glb");
    let tmp = tempfile::tempdir().unwrap();
    let toon_glb = export_lamplighter_variant(&blender, tmp.path(), true, true);

    r.upload_mesh(LAMP_OWN, bake_lamplighter(&own_glb, false));
    r.upload_mesh(LAMP_SPHERE, bake_lamplighter(&toon_glb, true));
    upload_lamplighter_texture(&mut r);
    let manifest = Manifest::load(&root().join("assets/manifest.toml")).unwrap();
    if let Some(gdecl) = manifest.models.get("ground") {
        let gfile = root().join("assets/shared").join(&gdecl.file);
        let gopts = gdecl.options_for(Platform::Pc, "ground");
        if let Ok(gblob) = bake_model(&gfile, &gopts) {
            r.upload_mesh(GROUND, gblob);
        }
    }

    // Same palette and key light direction as `scenes/lamplighter.scene.ron`.
    let clear = Color::rgb(196, 204, 210);
    let light = Light {
        dir: Vec3::new(0.45, -0.55, -0.70).normalized(),
        color: Color::rgb(255, 244, 228),
        ambient: 0.70,
        ambient_color: Color::rgb(206, 216, 232),
        ..DEFAULT_LIGHT
    };
    let cam = Camera3 {
        eye: Vec3::new(0.0, 1.00, 3.30),
        target: Vec3::new(0.0, 0.90, 0.0),
        fov_y: 35.0f32.to_radians(),
        ..Camera3::DEFAULT
    };

    let idle = Some(AnimRef::new(ClipId::from_name("idle"), 0.0));
    let toon_surf = ToonSurface {
        ramp: Some(Ramp {
            shade: Color::rgb(178, 138, 148),
            at: 0.45,
            soft: 0.03,
            bias: RampBias::Vertex,
        }),
        outline: Some(HullOutline {
            color: Color::rgb(42, 28, 32),
            px: 1.5,
            width: OutlineWidth::Vertex,
            min_px: 0.75,
            max_px: 4.0,
        }),
    };

    r.begin_frame(clear);
    r.set_camera(&cam);
    r.set_light(&light);
    // Ground plane.
    r.draw_model_matrix(
        GROUND,
        &Transform3 {
            position: Vec3::new(0.0, 0.0, 0.0),
            scale: Vec3::new(4.0, 1.0, 4.0),
            ..Transform3::default()
        }
        .matrix(),
        Material::VertexLit,
        &ModelParams {
            tint: Color::rgb(255, 214, 255),
            ..ModelParams::DEFAULT
        },
    );
    let turn = Vec3::new(0.0, -15.0f32.to_radians(), 0.0);
    // Screen-left (+X when looking from +Z toward -Z): plain Gouraud lamplighter.
    let plain_p = ModelParams {
        anim: idle,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(
        LAMP_OWN,
        &Transform3 {
            position: Vec3::new(0.50, 0.0, 0.0),
            rotation: turn,
            ..Transform3::default()
        }
        .matrix(),
        Material::VertexLit,
        &plain_p,
    );
    // Screen-right (-X): toon lamplighter (ramp + hull outline + sphere face normals + _RAMP/_LINE).
    let toon_p = toon_surf.over(&mut r, &plain_p);
    r.draw_model_matrix(
        LAMP_SPHERE,
        &Transform3 {
            position: Vec3::new(-0.50, 0.0, 0.0),
            rotation: turn,
            ..Transform3::default()
        }
        .matrix(),
        Material::VertexLit,
        &toon_p,
    );
    r.end_frame();
    let img = r.read_offscreen();

    let out_path = root().join("docs/art/lamplighter/tools/toon_compare.png");
    write_png(&out_path, w, h, &img);
    println!("wrote {}", out_path.display());
}
