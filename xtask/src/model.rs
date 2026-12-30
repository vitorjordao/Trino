//! `cargo xtask model inspect <file|models/name> [--fps N] [--once a,b] [--smooth] [--json]` —
//! bake a model master exactly like the asset pipeline does and report what
//! the engine will see: triangles, vertices, joints, clips, bounds and the
//! N64 budget. The deterministic acceptance gate for art coming out of
//! Blender (or any DCC): if `inspect` is happy, every target is.

use std::path::Path;
use std::process::ExitCode;

use trino_asset_pipeline::topology::{
    Profile as TopoProfile, Severity as TopoSeverity, TopologyConfig, TopologyOptions,
    TopologyReport, analyze as analyze_topology,
};
use trino_asset_pipeline::{ModelOptions, bake_model, clip_names};
use trino_core::Mesh;
use trino_core::perf::FRAME_30FPS_US;

const USAGE: &str = "xtask: usage:
  cargo xtask model inspect <file.glb|.gltf|.prim.ron|models/name> [--fps N] [--once clip,clip] [--smooth] [--mirror-x] [--submeshes] [--joint-bounds] [--anim] [--compressed] [--topology] [--strict] [--profile bends|rigid|prop] [--json]
    (models/name: the manifest's file and options — root_motion, events, anim_fps, once, mirror_x, joint_bounds, submeshes, topology)
  cargo xtask model pose <models/name> [--clip C] [--time S] --name <new-model>";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    if let ["pose", model, rest @ ..] = args {
        return pose(root, model, rest);
    }
    let ["inspect", file, rest @ ..] = args else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let mut json = false;
    let mut anim = false;
    let mut compressed = false;
    let mut show_topology = false;
    let mut strict = false;
    let mut cli_profile: Option<TopoProfile> = None;
    let mut flag_smooth = false;
    let mut flag_mirror_x = false;
    let mut flag_submeshes = false;
    let mut flag_joint_bounds = false;
    let mut flag_fps: Option<f32> = None;
    let mut flag_once: Option<Vec<String>> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match *a {
            "--json" => json = true,
            "--anim" => anim = true,
            "--compressed" => compressed = true,
            "--topology" => show_topology = true,
            "--strict" => strict = true,
            "--profile" => match it.next() {
                Some(v) => match TopoProfile::parse(v) {
                    Some(p) => cli_profile = Some(p),
                    None => {
                        eprintln!(
                            "xtask: unknown --profile `{v}` (valid: {})",
                            TopoProfile::valid_list()
                        );
                        return ExitCode::FAILURE;
                    }
                },
                None => {
                    eprintln!(
                        "xtask: --profile needs a profile ({})",
                        TopoProfile::valid_list()
                    );
                    return ExitCode::FAILURE;
                }
            },
            "--smooth" => flag_smooth = true,
            "--mirror-x" => flag_mirror_x = true,
            "--submeshes" => flag_submeshes = true,
            "--joint-bounds" => flag_joint_bounds = true,
            "--fps" => match it.next().and_then(|v| v.parse().ok()) {
                Some(v) => flag_fps = Some(v),
                None => {
                    eprintln!("xtask: --fps needs a number");
                    return ExitCode::FAILURE;
                }
            },
            "--once" => {
                flag_once = Some(
                    it.next()
                        .map(|v| v.split(',').map(String::from).collect())
                        .unwrap_or_default(),
                );
            }
            other => {
                eprintln!("xtask: unknown flag `{other}`");
                return ExitCode::FAILURE;
            }
        }
    }
    // `models/<name>`: the manifest's master, bake options and topology rules.
    let declared = match declared_model(root, file) {
        Ok(d) => d,
        Err(e) => {
            if json {
                println!("{{\"ok\":false,\"error\":{}}}", quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            return ExitCode::FAILURE;
        }
    };
    let (path, mut opts, mut topo_cfg) = match declared {
        Some((p, o, cfg)) => (p, o, cfg),
        None => {
            let p = if Path::new(file).is_absolute() {
                Path::new(file).to_path_buf()
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| root.to_path_buf())
                    .join(file)
            };
            (p, ModelOptions::default(), TopologyConfig::default())
        }
    };
    if flag_smooth {
        opts.smooth = true;
    }
    if flag_mirror_x {
        opts.mirror_x = true;
    }
    if flag_submeshes {
        opts.submeshes = true;
    }
    if flag_joint_bounds {
        opts.joint_bounds = true;
    }
    if let Some(fps) = flag_fps {
        opts.anim_fps = fps;
    }
    if let Some(once) = flag_once {
        opts.once = once;
    }
    if let Some(p) = cli_profile {
        topo_cfg.profile = Some(p);
    }
    match inspect_with_topology(&path, &opts, &topo_cfg, show_topology, strict).map(|mut r| {
        if anim {
            r.add_anim_metrics(&path, &opts);
        }
        if compressed {
            r.add_compression(&path, &opts);
        }
        r
    }) {
        Ok(report) => {
            if json {
                println!("{}", report.json());
            } else {
                print!("{}", report.text());
            }
            if report.errors.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            if json {
                println!("{{\"ok\":false,\"error\":{}}}", quote(&e));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

/// `models/<name>` → its master (PC source), manifest bake options and
/// validated topology config. Returns `Err` when the manifest itself fails to
/// load/validate (e.g. unknown topology check or missing reason).
fn declared_model(
    root: &Path,
    file: &str,
) -> Result<Option<(std::path::PathBuf, ModelOptions, TopologyConfig)>, String> {
    let Some(short) = file.strip_prefix("models/") else {
        return Ok(None);
    };
    if Path::new(file).exists() {
        return Ok(None);
    }
    let assets = root.join("assets");
    let manifest_path = assets.join("manifest.toml");
    if !manifest_path.exists() {
        return Ok(None);
    }
    let manifest = trino_asset_pipeline::Manifest::load(&manifest_path)?;
    let Some(decl) = manifest.models.get(short) else {
        return Ok(None);
    };
    let source = trino_asset_pipeline::resolve_source(
        &assets,
        trino_asset_pipeline::Platform::Pc,
        &decl.file,
    )?;
    let cfg = decl.topology.config(short)?;
    Ok(Some((source, decl.options(), cfg)))
}

pub struct Report {
    pub file: String,
    pub bytes: usize,
    pub verts: usize,
    pub tris: usize,
    pub joints: usize,
    /// The joints' names, in TMDL order (what a layer mask or `ik` names).
    pub joint_names: Vec<String>,
    /// Vertices blending two joints (smooth skinning, `--smooth`).
    pub blended: usize,
    /// Vertices per color slot 0..=4 (TMDL `SLOT`, glTF `_SLOT`); `None`
    /// when the model has no slots.
    pub slots: Option<[usize; 5]>,
    pub clips: Vec<(String, f32, usize, bool)>,
    pub size: [f32; 3],
    pub min: [f32; 3],
    pub radius: f32,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    /// The model's markers (`MRKR`): name, joint (`None`: model space) and
    /// where it sits at the rest pose, in the joint's space.
    pub markers: Vec<(String, Option<usize>, [f32; 3])>,
    /// A box per joint (`JBND`, manifest `joint_bounds` or `--joint-bounds`):
    /// joint, `(min, max)` in the joint's space. Empty when not baked.
    pub joint_bounds: Vec<(usize, [f32; 3], [f32; 3])>,
    /// Per-clip measurements (`--anim`).
    pub anim: Option<Vec<trino_asset_pipeline::anim::ClipMetrics>>,
    /// Per-clip keyframe compression (`--compressed`): what `ANMC` costs
    /// and errs, at the manifest's bounds or the default ones.
    pub compression: Option<Vec<trino_asset_pipeline::anim_compress::ClipReport>>,
    /// The baked clips are `ANMC` (the manifest asks for it).
    pub anmc: bool,
    /// The model's submeshes (TMDL `SUBM`, issue #177), in draw order: what
    /// `ModelComponent.materials` and `ModelParams::only_submesh` index.
    /// Empty for a model drawn as one batch.
    pub submeshes: Vec<SubmeshReport>,
    /// Baked-mesh topology analysis (issue #392).
    pub topology: TopologyReport,
    /// Print the full topology finding list in text output (`--topology`).
    pub show_topology: bool,
    /// Topology errors fail the gate (`--strict`).
    pub strict: bool,
}

/// One submesh of a model, as `model inspect` lists it.
pub struct SubmeshReport {
    pub tris: usize,
    /// The baked texture's sprite handle (`None`: the draw's, or untextured).
    pub texture: Option<u32>,
    /// The glTF material it came from and that material's name.
    pub material: Option<(u32, String)>,
    /// Every vertex it uses is opaque (the N64's RSP can take it).
    pub opaque: bool,
    pub radius: f32,
}

/// `model pose <models/x> [--clip C] [--time S] --name <new>`: bake a pose
/// into a static model (`trino_asset_pipeline::anim::export_pose`, the
/// editor's Animation › Console pose).
fn pose(root: &Path, model: &str, rest: &[&str]) -> ExitCode {
    let (mut clip, mut time, mut name) = (None, 0.0f32, None);
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let Some(v) = it.next() else {
            eprintln!("xtask: {flag} needs a value\n{USAGE}");
            return ExitCode::FAILURE;
        };
        match *flag {
            "--clip" => clip = Some(v.to_string()),
            "--time" => match v.parse() {
                Ok(t) => time = t,
                Err(_) => {
                    eprintln!("xtask: --time needs seconds");
                    return ExitCode::FAILURE;
                }
            },
            "--name" => name = Some(v.to_string()),
            other => {
                eprintln!("xtask: unknown flag `{other}`\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(name) = name else {
        eprintln!("xtask: model pose needs --name <new-model>\n{USAGE}");
        return ExitCode::FAILURE;
    };
    match trino_asset_pipeline::anim::export_pose(
        &root.join("assets"),
        model,
        clip.as_deref(),
        time,
        &name,
    ) {
        Ok(e) => {
            println!(
                "wrote assets/{} ({} tris, {} vertices, N64 ~{:.1} ms per draw){}",
                e.file,
                e.tris,
                e.verts,
                e.n64_us as f32 / 1000.0,
                if e.manifest_changed {
                    format!(" — declared [models.{name}]")
                } else {
                    String::new()
                }
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

impl Report {
    /// `--compressed`: every clip as `ANMC` would be (bytes, keys, worst error).
    pub fn add_compression(&mut self, path: &Path, opts: &ModelOptions) {
        let bounds = opts.anim_compression.unwrap_or_default();
        match trino_asset_pipeline::compression_report(path, opts, &bounds) {
            Ok(r) => self.compression = Some(r),
            Err(e) => self.warnings.push(format!("compression: {e}")),
        }
    }

    /// Measure every clip (`--anim`): their warnings join the report's.
    pub fn add_anim_metrics(&mut self, path: &Path, opts: &ModelOptions) {
        let Ok(blob) = bake_model(path, opts) else {
            return;
        };
        let names: Vec<String> = self.clips.iter().map(|c| c.0.clone()).collect();
        let m = trino_asset_pipeline::anim::all_metrics(
            &blob,
            &names,
            trino_asset_pipeline::anim::Limits::default(),
        );
        for c in &m {
            for w in &c.warnings {
                self.warnings.push(format!("clip `{}`: {w}", c.name));
            }
        }
        self.anim = Some(m);
    }
}

fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

/// Estimated emulated-N64 microseconds of one draw (T&L + sort + submit).
fn n64_draw_us(vertices: usize, triangles: usize) -> u32 {
    trino_core::perf::N64_COST.mesh_draw_us(vertices as u32, triangles as u32)
}

impl Report {
    pub fn json(&self) -> String {
        let clips: Vec<String> = self
            .clips
            .iter()
            .map(|(n, d, f, l)| {
                format!(
                    "{{\"name\":{},\"seconds\":{d},\"frames\":{f},\"loop\":{l}}}",
                    quote(n)
                )
            })
            .collect();
        let list = |v: &[String]| v.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",");
        let markers: Vec<String> = self
            .markers
            .iter()
            .map(|(n, j, p)| {
                format!(
                    "{{\"name\":{},\"joint\":{},\"position\":[{},{},{}]}}",
                    quote(n),
                    j.map_or("null".into(), |j| j.to_string()),
                    p[0],
                    p[1],
                    p[2]
                )
            })
            .collect();
        let boxes: Vec<String> = self
            .joint_bounds
            .iter()
            .map(|(j, lo, hi)| format!("{{\"joint\":{j},\"min\":{lo:?},\"max\":{hi:?}}}"))
            .collect();
        let anim = match &self.anim {
            None => "null".to_string(),
            Some(m) => format!(
                "[{}]",
                m.iter()
                    .map(|c| format!(
                        "{{\"name\":{},\"speed\":{},\"distance_per_cycle\":{},\"foot_slide\":{},\"lowest\":{},\"feet\":{:?},\"root_motion\":{},\"root_distance\":{},\"root_foot_slide\":{},\"events\":[{}],\"warnings\":[{}]}}",
                        quote(&c.name),
                        c.speed,
                        c.distance_per_cycle,
                        c.foot_slide,
                        c.lowest,
                        c.feet,
                        c.root_motion,
                        c.root_distance,
                        c.root_foot_slide.map_or("null".into(), |v| v.to_string()),
                        c.events
                            .iter()
                            .map(|(t, id)| format!("{{\"at\":{t},\"id\":{id}}}"))
                            .collect::<Vec<_>>()
                            .join(","),
                        list(&c.warnings)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        let compression = match &self.compression {
            None => "null".to_string(),
            Some(c) => format!(
                "[{}]",
                c.iter()
                    .map(|r| format!(
                        "{{\"name\":{},\"frames\":{},\"raw_bytes\":{},\"bytes\":{},\"keys\":{},\"constants\":{},\"max_rotation_deg\":{},\"max_translation\":{},\"max_scale\":{}}}",
                        quote(&r.name),
                        r.frames,
                        r.raw_bytes,
                        r.bytes,
                        r.keys,
                        r.constants,
                        r.max_rotation_deg,
                        r.max_translation,
                        r.max_scale
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        let topology = {
            let t = &self.topology;
            let findings: Vec<String> = t
                .findings
                .iter()
                .map(|f| {
                    format!(
                        "{{\"check\":{},\"severity\":{},\"allowed\":{},\"message\":{},\"position\":[{},{},{}],\"joint\":{},\"count\":{}}}",
                        quote(f.check.as_str()),
                        quote(f.severity.as_str()),
                        f.allowed,
                        quote(&f.message),
                        f.position[0],
                        f.position[1],
                        f.position[2],
                        f.joint.as_deref().map_or("null".into(), quote),
                        f.count
                    )
                })
                .collect();
            let island_details: Vec<String> = t
                .islands
                .iter()
                .map(|i| {
                    format!(
                        "{{\"triangles\":{},\"center\":[{},{},{}],\"joint\":{}}}",
                        i.triangles,
                        i.center[0],
                        i.center[1],
                        i.center[2],
                        i.joint.as_deref().map_or("null".into(), quote),
                    )
                })
                .collect();
            let borders: Vec<String> = t
                .open_borders
                .iter()
                .map(|b| {
                    format!(
                        "{{\"edges\":{},\"length\":{},\"center\":[{},{},{}],\"joint\":{},\"closed_loop\":{},\"hidden\":{}}}",
                        b.edges,
                        b.length,
                        b.center[0],
                        b.center[1],
                        b.center[2],
                        b.joint.as_deref().map_or("null".into(), quote),
                        b.closed_loop,
                        b.hidden,
                    )
                })
                .collect();
            let allowed: Vec<String> = t.allowed.iter().map(|c| quote(c.as_str())).collect();
            format!(
                "{{\"profile\":{},\"ok\":{},\"welded_vertices\":{},\"weld_eps\":{},\"islands\":{},\"island_details\":[{}],\"open_borders\":{},\"hidden_open_borders\":{},\"open_border_loops\":[{}],\"non_manifold_edges\":{},\"slivers\":{},\"doubled_triangles\":{},\"two_sided_triangles\":{},\"inconsistent_orientation\":{},\"allowed\":[{}],\"reason\":{},\"findings\":[{}]}}",
                quote(t.profile.as_str()),
                t.passes(),
                t.welded_vertices,
                t.weld_eps,
                t.islands.len(),
                island_details.join(","),
                t.visible_open_borders(),
                t.hidden_open_borders(),
                borders.join(","),
                t.non_manifold_edges,
                t.slivers,
                t.doubled_triangles,
                t.two_sided_triangles,
                t.inconsistent_orientation,
                allowed.join(","),
                t.reason.as_deref().map_or("null".into(), quote),
                findings.join(","),
            )
        };
        format!(
            "{{\"ok\":{},\"file\":{},\"bytes\":{},\"anmc\":{},\"compression\":{compression},\"vertices\":{},\"triangles\":{},\"joints\":{},\"joint_names\":[{}],\"markers\":[{}],\"joint_bounds\":[{}],\"blended_vertices\":{},\"slot_vertices\":{},\"clips\":[{}],\"size\":[{},{},{}],\"min\":[{},{},{}],\"radius\":{},\"submeshes\":[{}],\"n64_draw_us\":{},\"n64_frame_percent\":{:.1},\"topology\":{topology},\"anim\":{anim},\"warnings\":[{}],\"errors\":[{}]}}",
            self.errors.is_empty(),
            quote(&self.file),
            self.bytes,
            self.anmc,
            self.verts,
            self.tris,
            self.joints,
            list(&self.joint_names),
            markers.join(","),
            boxes.join(","),
            self.blended,
            self.slots.map_or("null".into(), |c| format!("{c:?}")),
            clips.join(","),
            self.size[0],
            self.size[1],
            self.size[2],
            self.min[0],
            self.min[1],
            self.min[2],
            self.radius,
            self.submeshes
                .iter()
                .map(|r| format!(
                    "{{\"triangles\":{},\"texture\":{},\"material\":{},\"material_name\":{},\"opaque\":{},\"radius\":{}}}",
                    r.tris,
                    r.texture.map_or("null".into(), |t| t.to_string()),
                    r.material.as_ref().map_or("null".into(), |m| m.0.to_string()),
                    r.material.as_ref().map_or("null".into(), |m| quote(&m.1)),
                    r.opaque,
                    r.radius
                ))
                .collect::<Vec<_>>()
                .join(","),
            n64_draw_us(self.verts, self.tris),
            n64_draw_us(self.verts, self.tris) as f32 / FRAME_30FPS_US as f32 * 100.0,
            list(&self.warnings),
            list(&self.errors),
        )
    }

    pub fn text(&self) -> String {
        let mut s = format!("{}\n", self.file);
        s += &format!(
            "  {} triangles, {} vertices, {} KB baked\n",
            self.tris,
            self.verts,
            self.bytes / 1024
        );
        s += &format!(
            "  size {:.3} × {:.3} × {:.3} m (min y {:.3}), bounding radius {:.3}\n",
            self.size[0], self.size[1], self.size[2], self.min[1], self.radius
        );
        let us = n64_draw_us(self.verts, self.tris);
        s += &format!(
            "  N64 cost estimate: ~{:.1} ms per draw ({:.0}% of a 30 fps frame; \
             trino_core::perf::N64_COST)\n",
            us as f32 / 1000.0,
            us as f32 / FRAME_30FPS_US as f32 * 100.0
        );
        s += &format!(
            "  topology: {}\n",
            self.topology.summary_line(!self.show_topology)
        );
        if self.show_topology {
            if let Some(reason) = &self.topology.reason
                && !self.topology.allowed.is_empty()
            {
                let names: Vec<&str> = self.topology.allowed.iter().map(|c| c.as_str()).collect();
                s += &format!(
                    "    profile `{}` (allow [{}]: {reason})\n",
                    self.topology.profile.as_str(),
                    names.join(", ")
                );
            } else {
                s += &format!("    profile `{}`\n", self.topology.profile.as_str());
            }
            for f in &self.topology.findings {
                let tag = if f.allowed {
                    "allowed"
                } else if self.strict && f.severity == TopoSeverity::Error {
                    "error"
                } else {
                    "warning"
                };
                s += &format!("    [{tag}] {}: {}\n", f.check.as_str(), f.message);
            }
        }
        if !self.submeshes.is_empty() {
            s += &format!(
                "  {} submeshes, one draw each (ModelParams::only_submesh(i); \
                 ModelComponent.materials[i]):\n",
                self.submeshes.len()
            );
            for (i, r) in self.submeshes.iter().enumerate() {
                let material = match &r.material {
                    Some((n, name)) => format!("glTF material {n} `{name}`"),
                    None => "the default material".to_string(),
                };
                s += &format!(
                    "    submesh {i}: {} triangles, {material}, {}, {}, bounding radius {:.3}\n",
                    r.tris,
                    match r.texture {
                        Some(t) => format!("baked texture {t:#010x}"),
                        None => "no baked texture".to_string(),
                    },
                    if r.opaque {
                        "opaque (RSP-eligible)"
                    } else {
                        "has translucent vertices"
                    },
                    r.radius
                );
            }
        }
        if self.joints > 0 && self.blended > 0 {
            s += &format!(
                "  smooth skeleton: {} joint(s), {} vertices blend two joints\n",
                self.joints, self.blended
            );
        } else if self.joints > 0 {
            s += &format!("  rigid skeleton: {} joint(s)\n", self.joints);
        }
        if !self.joint_names.is_empty() {
            let names: Vec<String> = self
                .joint_names
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{i} {n}"))
                .collect();
            s += &format!("  joints (layer masks, ik): {}\n", names.join(", "));
        }
        for (name, joint, p) in &self.markers {
            let at = joint.map_or("model space".to_string(), |j| {
                match self.joint_names.get(j).filter(|n| !n.is_empty()) {
                    Some(n) => format!("joint {j} {n}"),
                    None => format!("joint {j}"),
                }
            });
            s += &format!(
                "  marker `{name}`: {at}, at ({:.3}, {:.3}, {:.3}) in its space at rest\n",
                p[0], p[1], p[2]
            );
        }
        for (j, lo, hi) in &self.joint_bounds {
            let name = self.joint_names.get(*j).filter(|n| !n.is_empty());
            s += &format!(
                "  joint {j}{} box: ({:.3}, {:.3}, {:.3}) to ({:.3}, {:.3}, {:.3}) in its own space\n",
                name.map_or(String::new(), |n| format!(" {n}")),
                lo[0],
                lo[1],
                lo[2],
                hi[0],
                hi[1],
                hi[2]
            );
        }
        if let Some(c) = self.slots {
            s += &format!(
                "  color slots: {} vertices keep their color; slots 1-4 have {} / {} / {} / {} \
                 (recolored per draw by ModelParams::palette)\n",
                c[0], c[1], c[2], c[3], c[4]
            );
        }
        for (n, d, f, l) in &self.clips {
            s += &format!(
                "  clip `{n}`: {d:.2} s, {f} frames, {}\n",
                if *l { "loops" } else { "plays once" }
            );
        }
        for c in self.anim.iter().flatten() {
            s += &format!(
                "  clip `{}`: stride {:.2} m/s, {:.2} m per cycle, foot slide {:.1} cm, \
                 lowest y {:.3}, feet {:?}\n",
                c.name,
                c.speed,
                c.distance_per_cycle,
                c.foot_slide * 100.0,
                c.lowest,
                c.feet
            );
            if let Some(slide) = c.root_foot_slide {
                s += &format!(
                    "  clip `{}`: root motion {:.2} m per cycle; carried by it the foot slides \
                     {:.1} cm\n",
                    c.name,
                    c.root_distance,
                    slide * 100.0
                );
            }
            if !c.events.is_empty() {
                let at: Vec<String> = c.events.iter().map(|(t, _)| format!("{t:.2} s")).collect();
                s += &format!("  clip `{}`: events at {}\n", c.name, at.join(", "));
            }
        }
        if let Some(c) = &self.compression {
            let (raw, packed) = c
                .iter()
                .fold((0, 0), |a, r| (a.0 + r.raw_bytes, a.1 + r.bytes));
            for r in c {
                s += &format!(
                    "  clip `{}` compressed: {} -> {} bytes ({} keys, {} constant tracks), worst {:.3} deg, {:.2} mm, scale {:.4}\n",
                    r.name,
                    r.raw_bytes,
                    r.bytes,
                    r.keys,
                    r.constants,
                    r.max_rotation_deg,
                    r.max_translation * 1000.0,
                    r.max_scale
                );
            }
            s += &format!(
                "  clips: {raw} -> {packed} bytes ({:.0}%){}\n",
                100.0 * packed as f32 / raw.max(1) as f32,
                if self.anmc {
                    " — baked compressed (manifest anim_compression)"
                } else {
                    " — not baked so (manifest: anim_compression = true)"
                }
            );
        }
        // `--topology` listed those above, with their severity.
        let listed = |w: &str| self.show_topology && w.starts_with("topology (");
        for w in self.warnings.iter().filter(|w| !listed(w)) {
            s += &format!("  warning: {w}\n");
        }
        for e in &self.errors {
            s += &format!("  error: {e}\n");
        }
        if self.errors.is_empty() {
            s += "  OK — bakes for PC, N64 and 3DS\n";
        }
        s
    }
}

pub fn inspect_with_topology(
    path: &Path,
    opts: &ModelOptions,
    topo_cfg: &TopologyConfig,
    show_topology: bool,
    strict: bool,
) -> Result<Report, String> {
    let blob = bake_model(path, opts)?;
    let mesh = Mesh::from_tmdl(&blob).map_err(|e| format!("baked blob invalid: {e:?}"))?;
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for i in 0..mesh.vertex_count {
        let p = mesh.position(i);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            min[k] = min[k].min(v);
            max[k] = max[k].max(v);
        }
    }
    let names = clip_names(path);
    let mut clips = Vec::new();
    for n in 0..mesh.clip_count() {
        let c = mesh.clip(n).unwrap();
        let name = names
            .iter()
            .find(|s| trino_core::ClipId::from_name(s) == c.id)
            .cloned()
            .unwrap_or_else(|| format!("{:#010x}", c.id.0));
        clips.push((name, c.duration(), c.frame_count, c.looping));
    }
    let tris = mesh.index_count / 3;
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    // The N64 budget is CPU time, not a triangle count: the calibrated
    // cost model says what one draw costs (Caps::max_tris_per_frame is the
    // rasterizer's cap, which the T&L never gets near).
    let us = n64_draw_us(mesh.vertex_count, tris);
    if us > FRAME_30FPS_US / 4 {
        warnings.push(format!(
            "one draw costs ~{:.1} ms on the N64 ({:.0}% of a 30 fps frame, calibrated \
             estimate) — decimate it, or add a low-poly `lod` level for distance",
            us as f32 / 1000.0,
            us as f32 / FRAME_30FPS_US as f32 * 100.0
        ));
    }
    if min[1] < -0.01 && max[1] > 0.01 && min[1].abs() > 0.25 * (max[1] - min[1]) {
        warnings.push(format!(
            "origin is not at the base (min y = {:.2}): props and characters usually stand on y = 0",
            min[1]
        ));
    }
    if mesh.joint_count() > 0 && mesh.clip_count() == 0 {
        warnings.push("skeleton without clips — did the export include animations?".into());
    }
    if !names.is_empty() && mesh.clip_count() == 0 {
        warnings
            .push("the file names animations but none baked (do they target scene nodes?)".into());
    }
    let (_, radius) = mesh.bounds().unwrap_or((trino_core::Vec3::ZERO, 0.0));
    let material_names = trino_asset_pipeline::material_names(path);
    let joint_names = trino_asset_pipeline::joint_names(path, opts).unwrap_or_default();
    let submeshes: Vec<SubmeshReport> = (0..mesh.submesh_count())
        .filter_map(|i| mesh.submesh(i))
        .map(|r| SubmeshReport {
            tris: (r.index_count / 3) as usize,
            texture: r.texture.map(|t| t.0),
            material: (r.material != trino_core::NO_MATERIAL).then(|| {
                let name = material_names
                    .get(r.material as usize)
                    .cloned()
                    .unwrap_or_else(|| format!("#{}", r.material));
                (r.material, name)
            }),
            opaque: r.opaque,
            radius: r.bounds.1,
        })
        .collect();
    let submesh_names: Vec<String> = submeshes
        .iter()
        .enumerate()
        .map(|(i, s)| {
            s.material
                .as_ref()
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| format!("submesh_{i}"))
        })
        .collect();
    let topology = analyze_topology(
        &mesh,
        &TopologyOptions {
            profile: topo_cfg.profile,
            allow: &topo_cfg.allow,
            reason: topo_cfg.reason.as_deref(),
            weld_eps: None,
            joint_names: &joint_names,
            submesh_names: &submesh_names,
        },
    );
    // Keep existing callers (e.g. Blender exporter, tests) untouched unless
    // `--topology` or `--strict` was requested.
    if show_topology || strict {
        for f in &topology.findings {
            if f.allowed {
                continue;
            }
            let line = format!("topology ({}): {}", f.check.as_str(), f.message);
            if strict && f.severity == TopoSeverity::Error {
                errors.push(line);
            } else {
                warnings.push(line);
            }
        }
    }
    Ok(Report {
        file: path.display().to_string(),
        bytes: blob.len(),
        verts: mesh.vertex_count,
        tris,
        joints: mesh.joint_count(),
        joint_names,
        blended: (0..mesh.vertex_count)
            .filter(|&i| mesh.blend_of(i).is_some())
            .count(),
        slots: mesh.has_slots().then(|| {
            let mut c = [0; 5];
            for i in 0..mesh.vertex_count {
                c[mesh.slot(i) as usize] += 1;
            }
            c
        }),
        clips,
        markers: mesh
            .markers()
            .map(|k| {
                (
                    k.name.to_string(),
                    k.joint,
                    [k.local.m[0][3], k.local.m[1][3], k.local.m[2][3]],
                )
            })
            .collect(),
        joint_bounds: (0..mesh.joint_count())
            .filter_map(|j| {
                let (lo, hi) = mesh.joint_bounds(j)?;
                Some((j, [lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]))
            })
            .collect(),
        size: [max[0] - min[0], max[1] - min[1], max[2] - min[2]],
        min,
        radius,
        warnings,
        errors,
        anim: None,
        compression: None,
        anmc: mesh.compressed_clips(),
        submeshes,
        topology,
        show_topology,
        strict,
    })
}
