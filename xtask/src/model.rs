//! `cargo xtask model inspect <file|models/name> [--fps N] [--once a,b] [--smooth] [--json]` —
//! bake a model master exactly like the asset pipeline does and report what
//! the engine will see: triangles, vertices, joints, clips, bounds and the
//! N64 budget. The deterministic acceptance gate for art coming out of
//! Blender (or any DCC): if `inspect` is happy, every target is.

use std::path::Path;
use std::process::ExitCode;

use trino_asset_pipeline::texel::ModelSurface;
use trino_asset_pipeline::topology::{
    Profile as TopoProfile, Severity as TopoSeverity, TopologyConfig, TopologyOptions,
    TopologyReport, analyze as analyze_topology,
};
use trino_asset_pipeline::trim::ModelTrim;
use trino_asset_pipeline::{ModelOptions, bake_model, clip_names};
use trino_core::Mesh;
use trino_core::perf::FRAME_30FPS_US;

const USAGE: &str = "xtask: usage:
  cargo xtask model inspect <file.glb|.gltf|.prim.ron|models/name> [--fps N] [--once clip,clip] [--smooth] [--mirror-x] [--submeshes] [--joint-bounds] [--anim] [--compressed] [--topology] [--strict] [--profile bends|rigid|prop] [--trim layout] [--json]
    (models/name: the manifest's file and options — root_motion, events, anim_fps, once, mirror_x, joint_bounds, submeshes, topology)
  cargo xtask model pose <models/name> [--clip C] [--time S] --name <new-model>
  cargo xtask model intake <file.glb|.gltf> [--as prop|character] [--height <metres>] [--json]
  cargo xtask model shot <file.glb|.gltf|.prim.ron|models/name> [--platform pc|n64|3ds|web] [--view front,side,back,three_quarter,top|az:el] [--camera x,y,z:tx,ty,tz:fov] [--size WxH] [--clip C [--time S]] [--material M] [--background r,g,b] [--out file.png] [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    if let ["pose", model, rest @ ..] = args {
        return pose(root, model, rest);
    }
    if let ["bend", rest @ ..] = args {
        return crate::model_bend::run(root, rest);
    }
    if let ["intake", rest @ ..] = args {
        return crate::intake::run(root, rest);
    }
    if let ["shot", rest @ ..] = args {
        return shot_cmd(root, rest);
    }
    let ["inspect", file, rest @ ..] = args else {
        eprintln!("{USAGE}\n{}", crate::model_bend::USAGE);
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
    let mut flag_trim: Option<String> = None;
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
            "--trim" => match it.next() {
                Some(v) => flag_trim = Some(v.to_string()),
                None => {
                    eprintln!("xtask: --trim needs a layout of assets/trims/");
                    return ExitCode::FAILURE;
                }
            },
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
    let mut palette = None;
    let (path, mut opts, mut topo_cfg) = match declared {
        Some(d) => {
            palette = d.palette;
            (d.source, d.opts, d.topology)
        }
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
    match inspect_with_topology(&path, &opts, &topo_cfg, show_topology, strict)
        .map(|mut r| {
            if anim {
                r.add_anim_metrics(&path, &opts);
            }
            if compressed {
                r.add_compression(&path, &opts);
            }
            match &palette {
                Some(p) => r.add_surf(&path, &opts, p),
                None => r.add_masks(&path),
            }
            r.add_trim(root, &path, &opts, flag_trim.as_deref());
            r.add_levels(root, file);
            r.add_relief(root, file, &path, &opts);
            r
        })
        .and_then(|mut r| {
            r.texel = texel_of(root, file)?;
            Ok(r)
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

/// The texel density of `models/<name>` on each platform (issue #363), when
/// the project declares `[art] texel_density`.
fn texel_of(root: &Path, file: &str) -> Result<Option<Vec<ModelSurface>>, String> {
    let Some(name) = file.strip_prefix("models/") else {
        return Ok(None);
    };
    let assets = root.join("assets");
    let manifest_path = assets.join("manifest.toml");
    if Path::new(file).exists() || !manifest_path.exists() {
        return Ok(None);
    }
    let manifest = trino_asset_pipeline::Manifest::load(&manifest_path)?;
    if !manifest.judges_texel_density() || !manifest.models.contains_key(name) {
        return Ok(None);
    }
    trino_asset_pipeline::texel::model(&assets, &manifest, name).map(Some)
}

/// The text lines of [`Report::texel`].
fn texel_text(surfaces: &[ModelSurface]) -> String {
    let mut s = String::from("  texel density, px/m (median, 5th to 95th percentile):\n");
    if surfaces.is_empty() {
        s += "    no textured surface\n";
    }
    for m in surfaces {
        let verdict = match (m.target, m.verdict) {
            (Some(t), Some(v)) => format!("  target {t:.0}: {}", v.label()),
            _ => "  not judged".into(),
        };
        s += &format!(
            "    {:<4} submesh {} {:<7} {} {}x{}: {:.1} ({:.1} to {:.1}), U/V stretch {:.2}{verdict}\n",
            m.platform.key(),
            m.submesh,
            m.use_.label(),
            m.texture,
            m.size.0,
            m.size.1,
            m.spread.median,
            m.spread.p5,
            m.spread.p95,
            m.spread.stretch,
        );
    }
    s
}

fn texel_json(surfaces: &[ModelSurface]) -> String {
    let list: Vec<serde_json::Value> = surfaces
        .iter()
        .map(|m| {
            serde_json::json!({
                "platform": m.platform.key(),
                "submesh": m.submesh,
                "use": m.use_.label(),
                "texture": m.texture,
                "width": m.size.0,
                "height": m.size.1,
                "px_per_m": m.spread.median,
                "p5": m.spread.p5,
                "p95": m.spread.p95,
                "stretch": m.spread.stretch,
                "area_m2": m.spread.area,
                "target": m.target,
                "verdict": m.verdict.map(|v| v.label()),
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// A model the manifest declares, as `model inspect` bakes it.
struct Declared {
    source: std::path::PathBuf,
    opts: ModelOptions,
    topology: TopologyConfig,
    palette: Option<DeclaredPalette>,
}

/// The surface palette a model names: its logical path and entry names.
struct DeclaredPalette {
    logical: String,
    warnings: Vec<String>,
    entries: Vec<(u8, String)>,
}

/// `models/<name>` → its master (PC source), manifest bake options and
/// validated topology config. Returns `Err` when the manifest itself fails to
/// load/validate (e.g. unknown topology check or missing reason).
fn declared_model(root: &Path, file: &str) -> Result<Option<Declared>, String> {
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
    let mut opts = decl.options();
    let palettes = trino_asset_pipeline::palette::PaletteMemo::default();
    opts.palette =
        manifest.palette_bake(&assets, trino_asset_pipeline::Platform::Pc, decl, &palettes)?;
    let palette = decl
        .palette
        .as_ref()
        .map(|logical| {
            let (def, _) = trino_asset_pipeline::palette::load_def(&assets, &manifest, logical)?;
            Ok::<_, String>(DeclaredPalette {
                warnings: trino_asset_pipeline::palette::warnings(&assets, &manifest, logical)?,
                logical: logical.clone(),
                entries: def
                    .by_index()
                    .iter()
                    .map(|e| (e.index, e.name.clone()))
                    .collect(),
            })
        })
        .transpose()?;
    Ok(Some(Declared {
        source,
        opts,
        topology: cfg,
        palette,
    }))
}

/// A palette model's surface values (`SURF`).
pub struct SurfReport {
    /// `None`: the file's masks, which no palette reads (entries by number).
    pub palette: Option<String>,
    /// Each surface of the palette, by index, and the vertices that are it.
    pub entries: Vec<(u8, String, usize)>,
    /// Least and most dirt, and the vertices with any (bytes).
    pub dirt: (u8, u8, usize),
    /// Least and most occlusion (255: none).
    pub occlusion: (u8, u8),
    /// Vertices with a free value.
    pub free: usize,
    pub facts: trino_asset_pipeline::SurfFacts,
}

impl SurfReport {
    /// The counts over `values`. Without a palette, `entries` starts empty and
    /// gets one for each number the values have.
    fn of(
        palette: Option<String>,
        entries: Vec<(u8, String, usize)>,
        values: impl Iterator<Item = [u8; 4]>,
        facts: trino_asset_pipeline::SurfFacts,
    ) -> SurfReport {
        let mut out = SurfReport {
            palette,
            entries,
            dirt: (u8::MAX, 0, 0),
            occlusion: (u8::MAX, 0),
            free: 0,
            facts,
        };
        for [entry, dirt, occlusion, free] in values {
            match out.entries.iter_mut().find(|e| e.0 == entry) {
                Some((.., n)) => *n += 1,
                None if out.palette.is_none() => out.entries.push((entry, String::new(), 1)),
                None => {}
            }
            out.dirt = (
                out.dirt.0.min(dirt),
                out.dirt.1.max(dirt),
                out.dirt.2 + usize::from(dirt > 0),
            );
            out.occlusion = (
                out.occlusion.0.min(occlusion),
                out.occlusion.1.max(occlusion),
            );
            out.free += usize::from(free > 0);
        }
        if out.palette.is_none() {
            out.entries.sort_by_key(|e| e.0);
        }
        out
    }

    fn json(&self) -> String {
        let entries: Vec<String> = self
            .entries
            .iter()
            .map(|(i, name, n)| {
                format!(
                    "{{\"entry\":{i},\"name\":{},\"vertices\":{n}}}",
                    quote(name)
                )
            })
            .collect();
        format!(
            "{{\"palette\":{},\"entries\":[{}],\"dirt\":{{\"min\":{},\"max\":{},\"vertices\":{}}},\"occlusion\":{{\"min\":{},\"max\":{}}},\"free_vertices\":{},\"from\":{{\"attributes\":{},\"color1\":{},\"none\":{}}},\"fractions\":{}}}",
            (self.palette.as_deref()).map_or_else(|| "null".to_string(), quote),
            entries.join(","),
            self.dirt.0,
            self.dirt.1,
            self.dirt.2,
            self.occlusion.0,
            self.occlusion.1,
            self.free,
            self.facts.attributes,
            self.facts.color1,
            self.facts.none,
            self.facts.fractions,
        )
    }

    fn text(&self) -> String {
        let mut s = match &self.palette {
            Some(palette) => format!("  surfaces of `{palette}`:\n"),
            None => "  surface masks (no palette declared):\n".to_string(),
        };
        for (i, name, n) in &self.entries {
            s += &match &self.palette {
                Some(_) => format!("    {i} `{name}`: {n} vertices\n"),
                None => format!("    entry {i}: {n} vertices\n"),
            };
        }
        s += &format!(
            "  dirt {} to {} ({} vertices), occlusion {} to {} (255: none), free value on {} \
             vertices\n",
            self.dirt.0, self.dirt.1, self.dirt.2, self.occlusion.0, self.occlusion.1, self.free
        );
        s
    }
}

pub struct Report {
    pub file: String,
    pub bytes: usize,
    pub verts: usize,
    pub tris: usize,
    pub joints: usize,
    /// The joints' names, in TMDL order (what a layer mask or `ik` names).
    pub joint_names: Vec<String>,
    /// The joints against the standard humanoid (issue #395); `None` when
    /// none has one of its names.
    pub humanoid: Option<trino_asset_pipeline::humanoid::HumanoidReport>,
    /// Vertices blending two joints (smooth skinning, `--smooth`).
    pub blended: usize,
    /// Vertices per color slot 0..=4 (TMDL `SLOT`, glTF `_SLOT`); `None`
    /// when the model has no slots.
    pub slots: Option<[usize; 5]>,
    /// A palette model's surfaces (`SURF`, issue #367); `None` without one.
    pub surf: Option<SurfReport>,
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
    /// Texel density per platform and submesh (issue #363); `None` without
    /// `[art] texel_density` or for a file outside the manifest.
    pub texel: Option<Vec<ModelSurface>>,
    /// The model's submeshes (TMDL `SUBM`, issue #177), in draw order: what
    /// `ModelComponent.materials` and `ModelParams::only_submesh` index.
    /// Empty for a model drawn as one batch.
    pub submeshes: Vec<SubmeshReport>,
    /// The data maps the glTF's own materials name, which no bake reads by
    /// itself: what to make sprites of and give `[models.x] maps` (#365).
    pub gltf_maps: Vec<(String, Vec<(&'static str, String)>)>,
    /// Baked-mesh topology analysis (issue #392).
    pub topology: TopologyReport,
    /// Print the full topology finding list in text output (`--topology`).
    pub show_topology: bool,
    /// Topology errors fail the gate (`--strict`).
    pub strict: bool,
    /// Submeshes textured with a trim sheet (issue #369): the strips their
    /// faces sit on. Their problems are in `errors` and `warnings`.
    pub trim: Vec<ModelTrim>,
    /// The levels of detail the bake makes of it (the manifest's `lods`,
    /// issue #376). Empty for a file, and for a model without any.
    pub levels: Vec<trino_asset_pipeline::lods::LevelReport>,
    /// The strip along the sharp edges (the manifest's `relief_edges`, issue
    /// #368). `None` for a model without one.
    pub relief: Option<ReliefReport>,
    /// The vertices and triangles the N64 draws, where they are not the
    /// measured mesh's (its relief strip, issue #368).
    pub n64: Option<(usize, usize)>,
}

/// What `relief_edges` did to the model `model inspect` baked.
pub struct ReliefReport {
    /// Triangles the strip added to the PC's bake.
    pub added: usize,
    /// The model's triangles without it.
    pub without: usize,
    /// What it added on each console that names `divisions`.
    pub added_on: Vec<(&'static str, usize)>,
    /// White over black of the material's height, in metres.
    pub depth: f32,
    pub width: f32,
    /// The strip's cuts per platform; 0: none there.
    pub divisions: Vec<(&'static str, u8)>,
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
    /// What the strip of `relief_edges` added: the model baked once more
    /// without it.
    pub fn add_relief(&mut self, root: &Path, file: &str, path: &Path, opts: &ModelOptions) {
        use trino_asset_pipeline::{Manifest, Platform};
        let (Some(relief), Some(name)) = (&opts.relief, file.strip_prefix("models/")) else {
            return;
        };
        let manifest = Manifest::load(&root.join("assets/manifest.toml"));
        let Ok(manifest) = manifest else { return };
        let Some(edges) = manifest
            .models
            .get(name)
            .and_then(|d| d.relief_edges.as_ref())
        else {
            return;
        };
        let plain = ModelOptions {
            relief: None,
            ..opts.clone()
        };
        // The N64 line is the N64's mesh: its own strip, or none.
        let decl = manifest.models.get(name);
        let n64_strip = decl.and_then(|d| d.options_for(Platform::N64, name).relief);
        let n64 = ModelOptions {
            relief: n64_strip,
            ..opts.clone()
        };
        match bake_model(path, &n64) {
            Ok(blob) => match trino_core::render3d::Mesh::from_tmdl(&blob) {
                Ok(mesh) => self.set_n64(mesh.vertex_count, mesh.index_count / 3),
                Err(e) => self.errors.push(format!("relief_edges: {e:?}")),
            },
            Err(e) => self.errors.push(format!("relief_edges: {e}")),
        }
        if let Ok(mesh) = trino_asset_pipeline::model::load_mesh_with(path, &plain) {
            let groove = trino_asset_pipeline::relief::grooves(&mesh, relief);
            self.warnings.extend(groove.map(str::to_string));
            if mesh.skeleton.is_some() {
                let mat = root
                    .join("assets")
                    .join(format!("{}.material.ron", edges.material));
                if trino_scene::MaterialDef::load(&mat).is_ok_and(|d| d.parallax.is_some()) {
                    self.warnings.push(
                        "relief_edges: the model is skinned, so it writes no march weights and \
                         tears under a material with `parallax`"
                            .into(),
                    );
                }
            }
        }
        match bake_model(path, &plain) {
            Ok(blob) => {
                let without = trino_asset_pipeline::model::tmdl_tris(&blob);
                let mut added_on = Vec::new();
                for platform in [Platform::N64, Platform::N3ds] {
                    if edges.divisions_on(platform) == 0 {
                        continue;
                    }
                    let strip = decl.and_then(|d| d.options_for(platform, name).relief);
                    let opts = ModelOptions {
                        relief: strip,
                        ..opts.clone()
                    };
                    match bake_model(path, &opts) {
                        Ok(blob) => {
                            let tris = trino_asset_pipeline::model::tmdl_tris(&blob);
                            added_on.push((platform.key(), tris.saturating_sub(without)));
                        }
                        Err(e) => self.errors.push(format!("relief_edges: {e}")),
                    }
                }
                self.relief = Some(ReliefReport {
                    added: self.tris.saturating_sub(without),
                    without,
                    added_on,
                    depth: relief.depth(),
                    width: relief.width,
                    divisions: Platform::ALL
                        .into_iter()
                        .map(|p| (p.key(), edges.divisions_on(p)))
                        .collect(),
                });
            }
            Err(e) => self.errors.push(format!("relief_edges: {e}")),
        }
    }

    /// What the N64 draws is not what was measured: price that.
    fn set_n64(&mut self, vertices: usize, triangles: usize) {
        self.n64 = Some((vertices, triangles));
        self.warnings.retain(|w| !w.starts_with(HEAVY));
        self.warnings
            .extend(heavy_draw(n64_draw_us(vertices, triangles)));
    }

    /// The N64's estimate for one draw.
    fn n64_us(&self) -> u32 {
        let (vertices, triangles) = self.n64.unwrap_or((self.verts, self.tris));
        n64_draw_us(vertices, triangles)
    }

    /// The levels the manifest asks for of `models/<name>`.
    pub fn add_levels(&mut self, root: &Path, file: &str) {
        let Some(name) = file.strip_prefix("models/") else {
            return;
        };
        if Path::new(file).exists() || !root.join("assets/manifest.toml").exists() {
            return;
        }
        match trino_asset_pipeline::lods::report(&root.join("assets"), name) {
            Ok(levels) => self.levels = levels,
            // (The sockets are of the same file: it would be said twice.)
            Err(e) => return self.errors.push(format!("lods: {e}")),
        }
        let loose = trino_asset_pipeline::lods::loose_sockets(&root.join("assets"), name);
        let loose = loose.unwrap_or_else(|e| {
            self.errors.push(format!("sockets: {e}"));
            Vec::new()
        });
        for (socket, off) in loose {
            let why = match off.is_finite() {
                true => format!("the mesh ends {:.1} mm from it", off * 1000.0),
                false => "it faces nowhere".to_string(),
            };
            self.warnings.push(format!(
                "socket `{socket}` holds no end of the mesh: {why}, and only what is within \
                 1 mm of its plane stays in every level (two parts with different levels will \
                 show a gap)"
            ));
        }
        for l in self.levels.iter().filter(|l| !l.drawn) {
            self.warnings.push(format!(
                "{} is never drawn: another level has no more triangles and is no farther \
                 from the model (give it a larger error, or ask for fewer levels)",
                l.path
            ));
        }
    }

    /// `--compressed`: every clip as `ANMC` would be (bytes, keys, worst error).
    pub fn add_compression(&mut self, path: &Path, opts: &ModelOptions) {
        let bounds = opts.anim_compression.unwrap_or_default();
        match trino_asset_pipeline::compression_report(path, opts, &bounds) {
            Ok(r) => self.compression = Some(r),
            Err(e) => self.warnings.push(format!("compression: {e}")),
        }
    }

    /// List a palette model's surfaces, dirt and occlusion.
    fn add_surf(&mut self, path: &Path, opts: &ModelOptions, palette: &DeclaredPalette) {
        let read = bake_model(path, opts)
            .and_then(|blob| Ok((blob, trino_asset_pipeline::surf_facts(path, opts)?)));
        let (blob, facts) = match read {
            Ok(r) => r,
            Err(e) => {
                self.errors.push(e);
                return;
            }
        };
        let Ok(mesh) = Mesh::from_tmdl(&blob) else {
            return;
        };
        let entries = (palette.entries.iter())
            .map(|(i, n)| (*i, n.clone(), 0))
            .collect();
        let values = (0..mesh.vertex_count).filter_map(|i| mesh.surf(i));
        let out = SurfReport::of(Some(palette.logical.clone()), entries, values, facts);
        self.warnings.extend(palette.warnings.iter().cloned());
        if facts.none > 0 {
            self.warnings.push(format!(
                "{} vertices have no surface value (`_ENTRY`, `_SURF` or `COLOR_1`): entry 0",
                facts.none
            ));
        }
        if facts.fractions > 0 {
            self.warnings.push(format!(
                "{} vertices have a `COLOR_1` green between two surfaces; the fraction is dropped",
                facts.fractions
            ));
        }
        self.surf = Some(out);
    }

    /// The surface masks of a glTF that no palette reads.
    fn add_masks(&mut self, path: &Path) {
        if !path.extension().is_some_and(|e| e == "glb" || e == "gltf") {
            return;
        }
        match trino_asset_pipeline::file_masks(path) {
            Ok(Some((values, facts))) => {
                let values = values.into_iter();
                self.surf = Some(SurfReport::of(None, Vec::new(), values, facts));
            }
            Ok(None) => {}
            Err(e) => self.warnings.push(format!("surface masks: {e}")),
        }
    }

    /// The UVs of every submesh textured with a sheet of a layout of the
    /// project at `root` (or, with `forced`, every face against that one).
    pub fn add_trim(
        &mut self,
        root: &Path,
        path: &Path,
        opts: &ModelOptions,
        forced: Option<&str>,
    ) {
        let (layouts, errors) = trino_scene::trim::load_layouts(root);
        // A layout that cannot be read is an error: its strips go unchecked.
        self.errors.extend(errors);
        if forced.is_some() && layouts.is_empty() {
            self.errors
                .push("--trim: the project has no layout under assets/trims/".into());
        }
        match trino_asset_pipeline::trim::check_model(path, opts, &layouts, forced) {
            Ok(found) => {
                for t in &found {
                    let (errors, warnings) = t.messages();
                    self.errors.extend(errors);
                    self.warnings.extend(warnings);
                }
                self.trim = found;
            }
            Err(e) => self.errors.push(format!("trim: {e}")),
        }
    }

    /// `,"trim":[..]` of the JSON; empty without a trim sheet.
    fn trim_json(&self) -> String {
        if self.trim.is_empty() {
            return String::new();
        }
        let list: Vec<serde_json::Value> = self
            .trim
            .iter()
            .map(|t| {
                let faces: Vec<serde_json::Value> = t
                    .issues
                    .iter()
                    .map(|i| {
                        serde_json::json!({
                            "face": i.face,
                            "at": i.at,
                            "error": i.problem.is_error(),
                            "message": i.message(t.density),
                        })
                    })
                    .collect();
                let strips: serde_json::Map<String, serde_json::Value> = t
                    .strips
                    .iter()
                    .map(|(n, c)| (n.clone(), (*c).into()))
                    .collect();
                serde_json::json!({
                    "layout": t.layout, "sheet": t.sheet,
                    "faces": t.faces(), "strips": strips, "issues": faces,
                })
            })
            .collect();
        format!(",\"trim\":{}", serde_json::Value::Array(list))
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

/// How [`heavy_draw`]'s warning starts.
const HEAVY: &str = "one draw costs";

/// The warning for a draw of `us` on the N64 that takes too much of a frame.
fn heavy_draw(us: u32) -> Option<String> {
    (us > FRAME_30FPS_US / 4).then(|| {
        format!(
            "{HEAVY} ~{:.1} ms on the N64 ({:.0}% of a 30 fps frame, calibrated \
             estimate) — decimate it, or add a low-poly `lod` level for distance",
            us as f32 / 1000.0,
            us as f32 / FRAME_30FPS_US as f32 * 100.0
        )
    })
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
        let levels: Vec<String> = self
            .levels
            .iter()
            .map(|l| {
                let starts = l.starts.iter().map(|(t, d)| format!("\"{}\":{d}", t.key()));
                format!(
                    "{{\"path\":{},\"triangles\":{},\"vertices\":{},\"bytes\":{},\"error_m\":{},\"allowed_m\":{},\"drawn\":{},\"starts_m\":{{{}}}}}",
                    quote(&l.path),
                    l.tris,
                    l.verts,
                    l.bytes,
                    l.error,
                    l.allowed,
                    l.drawn,
                    starts.collect::<Vec<_>>().join(",")
                )
            })
            .collect();
        let levels = levels.join(",");
        let relief = match &self.relief {
            Some(r) => {
                let divisions: Vec<String> = r
                    .divisions
                    .iter()
                    .map(|(p, n)| format!("\"{p}\":{n}"))
                    .collect();
                let consoles: Vec<String> = r
                    .added_on
                    .iter()
                    .map(|(p, n)| format!("\"{p}\":{n}"))
                    .collect();
                format!(
                    "\"relief_edges\":{{\"added_triangles\":{},\"added_on\":{{{}}},\"triangles_without\":{},\"width_m\":{},\"depth_m\":{},\"divisions\":{{{}}}}},",
                    r.added,
                    consoles.join(","),
                    r.without,
                    r.width,
                    r.depth,
                    divisions.join(",")
                )
            }
            None => String::new(),
        };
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
        // Only for a model that has some: the others report what they did.
        let humanoid = self.humanoid.as_ref().map_or(String::new(), |h| {
            format!(
                ",\"humanoid\":{{\"ok\":{},\"joints\":[{},{}],\"fingers\":[{},{}],\"face\":[{},{}],\"missing\":[{}],\"missing_optional\":[{}],\"other\":[{}]}}",
                h.is_humanoid,
                h.core_present,
                h.core_total,
                h.fingers_present,
                h.fingers_total,
                h.face_present,
                h.face_total,
                list(&h.missing_required),
                list(&h.missing_optional_core),
                list(&h.extras_unknown),
            )
        });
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
        // Only for a palette model, like `humanoid`.
        let surf = self
            .surf
            .as_ref()
            .map_or(String::new(), |s| format!(",\"surf\":{}", s.json()));
        let trim = self.trim_json();
        let texel = self.texel.as_ref().map_or(String::new(), |t| {
            format!("\"texel_density\":{},", texel_json(t))
        });
        format!(
            "{{\"ok\":{},\"file\":{},\"bytes\":{},\"anmc\":{},\"compression\":{compression},\"vertices\":{},\"triangles\":{},\"joints\":{},\"joint_names\":[{}]{humanoid}{surf},\"markers\":[{}],\"joint_bounds\":[{}],\"blended_vertices\":{},\"slot_vertices\":{},\"clips\":[{}],\"size\":[{},{},{}],\"min\":[{},{},{}],\"radius\":{},\"levels\":[{levels}],{relief}\"submeshes\":[{}],\"gltf_maps\":[{}],\"n64_draw_us\":{},\"n64_frame_percent\":{:.1},\"topology\":{topology},\"anim\":{anim},{texel}\"warnings\":[{}],\"errors\":[{}]{trim}}}",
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
            self.gltf_maps
                .iter()
                .map(|(material, maps)| {
                    let maps = maps.iter().map(|(field, of)| format!(",\"{field}\":{}", quote(of)));
                    format!("{{\"material\":{}{}}}", quote(material), maps.collect::<String>())
                })
                .collect::<Vec<_>>()
                .join(","),
            self.n64_us(),
            self.n64_us() as f32 / FRAME_30FPS_US as f32 * 100.0,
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
        let us = self.n64_us();
        s += &format!(
            "  N64 cost estimate: ~{:.1} ms per draw ({:.0}% of a 30 fps frame; \
             trino_core::perf::N64_COST)\n",
            us as f32 / 1000.0,
            us as f32 / FRAME_30FPS_US as f32 * 100.0
        );
        if let Some(t) = &self.texel {
            s += &texel_text(t);
            if self.surf.as_ref().is_some_and(|s| s.palette.is_some()) {
                s += "    palette surfaces: not measured (`span_m` is their size)\n";
            }
        }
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
        if let Some(r) = &self.relief {
            let divisions: Vec<String> = r
                .divisions
                .iter()
                .map(|(p, n)| match n {
                    0 => format!("{p} none"),
                    n => format!("{p} {n}"),
                })
                .collect();
            s += &format!(
                "  relief edges: +{} triangles ({} without it), {:.2} m wide, {:.0} mm deep; \
                 divisions: {}\n",
                r.added,
                r.without,
                r.width,
                r.depth * 1000.0,
                divisions.join(", ")
            );
            for (p, n) in &r.added_on {
                s += &format!("    on the {p}: +{n} triangles\n");
            }
        }
        if !self.levels.is_empty() {
            s += "  levels of detail (`lod: Auto` in a scene; from where, at the model's own \
                  size and 60 degrees of view):\n";
        }
        for l in &self.levels {
            let from = l
                .starts
                .iter()
                .map(|(t, d)| format!("{} {d:.1} m", t.label()));
            s += &format!(
                "    {}: {} triangles ({:.0}%), {} vertices, {:.1} KB, {:.1} mm off of the {:.1} \
                 allowed; {}\n",
                l.path,
                l.tris,
                100.0 * l.tris as f32 / self.tris.max(1) as f32,
                l.verts,
                l.bytes as f32 / 1024.0,
                l.error * 1000.0,
                l.allowed * 1000.0,
                match l.drawn {
                    true => from.collect::<Vec<_>>().join(", "),
                    false => "never drawn".to_string(),
                }
            );
        }
        if !self.gltf_maps.is_empty() {
            s += "  data maps its materials name (not baked by themselves: make them sprites \
                  with a `kind`, then `maps` on the model):\n";
            for (material, maps) in &self.gltf_maps {
                let maps = maps.iter().map(|(field, of)| format!("{field} `{of}`"));
                let maps: Vec<String> = maps.collect();
                s += &format!("    `{material}`: {}\n", maps.join(", "));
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
        if let Some(h) = &self.humanoid {
            s += &format!("  {}\n", h.summary());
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
        if let Some(surf) = &self.surf {
            s += &surf.text();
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
        for t in &self.trim {
            let strips: Vec<String> = t
                .strips
                .iter()
                .filter(|s| s.1 > 0)
                .map(|(n, c)| format!("{n} {c}"))
                .collect();
            s += &format!(
                "  trim `{}` ({}): {} faces; {}\n",
                t.layout,
                t.sheet,
                t.faces(),
                strips.join(", ")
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
    warnings.extend(heavy_draw(n64_draw_us(mesh.vertex_count, tris)));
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
        humanoid: Some(trino_asset_pipeline::humanoid::check(&joint_names))
            .filter(|h| h.looks_humanoid),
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
        surf: None,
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
        texel: None,
        gltf_maps: trino_asset_pipeline::gltf_map_names(path),
        topology,
        show_topology,
        strict,
        trim: Vec::new(),
        levels: Vec::new(),
        relief: None,
        n64: None,
    })
}

/// One camera view for `cargo xtask model shot`.
struct ViewSpec {
    label: String,
    camera: trino_scene::CameraDef,
    distance: f32,
    meters_per_pixel: f32,
}

fn parse_view_token(tok: &str) -> Result<(String, f32, f32), String> {
    match tok {
        // Models face +Z in Trino: az=0 places the eye on +Z looking at the face.
        "front" => Ok(("front".into(), 0.0, 0.0)),
        "back" => Ok(("back".into(), 180.0, 0.0)),
        "side" | "right" => Ok((tok.into(), 90.0, 0.0)),
        "left" => Ok(("left".into(), -90.0, 0.0)),
        "three_quarter" | "three-quarter" | "3/4" => Ok(("three_quarter".into(), 35.0, 20.0)),
        "top" => Ok(("top".into(), 0.0, 89.0)),
        "bottom" => Ok(("bottom".into(), 0.0, -89.0)),
        other => {
            let (az_s, el_s) = other.split_once(':').ok_or_else(|| {
                format!(
                    "--view `{other}`: expected front, side, back, three_quarter, top, left, \
                     right, bottom or az:el (degrees)"
                )
            })?;
            let az: f32 = az_s
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite())
                .ok_or_else(|| format!("--view `{other}`: invalid azimuth `{az_s}`"))?;
            let el: f32 = el_s
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite() && (-90.0..=90.0).contains(v))
                .ok_or_else(|| {
                    format!("--view `{other}`: invalid elevation `{el_s}` (-90..=90)")
                })?;
            Ok((other.into(), az, el))
        }
    }
}

pub(crate) fn parse_vec3(s: &str, label: &str) -> Result<[f32; 3], String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 3 {
        return Err(format!("{label}: expected x,y,z (got `{s}`)"));
    }
    let mut out = [0.0f32; 3];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{label}: invalid number `{p}`"))?;
    }
    Ok(out)
}

fn parse_camera_spec(s: &str) -> Result<trino_scene::CameraDef, String> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return Err(format!(
            "--camera `{s}`: expected x,y,z:tx,ty,tz:fov (degrees)"
        ));
    }
    let eye = parse_vec3(parts[0], "--camera eye")?;
    let target = parse_vec3(parts[1], "--camera target")?;
    let fov: f32 = parts[2]
        .parse()
        .ok()
        .filter(|v: &f32| v.is_finite() && *v > 0.0 && *v < 180.0)
        .ok_or_else(|| format!("--camera fov `{}`: expected 0..180 degrees", parts[2]))?;
    Ok(trino_scene::CameraDef { eye, target, fov })
}

fn parse_rgb(s: &str) -> Result<[u8; 3], String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 3 {
        return Err(format!("--background `{s}`: expected r,g,b (0..=255)"));
    }
    let mut out = [0u8; 3];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p
            .parse::<u8>()
            .map_err(|_| format!("--background `{s}`: invalid channel `{p}` (0..=255)"))?;
    }
    Ok(out)
}

/// Posed bounding box and sphere around its center for framing a model.
struct PosedBounds {
    min: [f32; 3],
    max: [f32; 3],
    center: [f32; 3],
    size: [f32; 3],
    radius: f32,
}

fn posed_bounds(mesh: &Mesh<'_>, anim: Option<trino_core::AnimRef>) -> PosedBounds {
    let mut joints = [trino_core::Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS];
    let jcount = if anim.is_some() {
        mesh.pose(anim, &mut joints)
    } else {
        0
    };
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut pts = Vec::with_capacity(mesh.vertex_count);
    for i in 0..mesh.vertex_count {
        let p = if jcount > 0 {
            mesh.posed_position(i, &joints, jcount)
        } else {
            mesh.position(i)
        };
        let a = [p.x, p.y, p.z];
        for k in 0..3 {
            min[k] = min[k].min(a[k]);
            max[k] = max[k].max(a[k]);
        }
        pts.push(a);
    }
    if pts.is_empty() {
        return PosedBounds {
            min: [0.0; 3],
            max: [0.0; 3],
            center: [0.0; 3],
            size: [0.0; 3],
            radius: 0.5,
        };
    }
    let center = [
        0.5 * (min[0] + max[0]),
        0.5 * (min[1] + max[1]),
        0.5 * (min[2] + max[2]),
    ];
    let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    let mut r2 = 0.0f32;
    for p in &pts {
        let dx = p[0] - center[0];
        let dy = p[1] - center[1];
        let dz = p[2] - center[2];
        r2 = r2.max(dx * dx + dy * dy + dz * dz);
    }
    PosedBounds {
        min,
        max,
        center,
        size,
        radius: r2.sqrt().max(1e-3),
    }
}

fn tile_dims(family: trino_core::Family, size: Option<(u32, u32)>) -> (u32, u32) {
    match family {
        trino_core::Family::Pc | trino_core::Family::Web => size.unwrap_or((512, 512)),
        trino_core::Family::N64 => (320, 240),
        trino_core::Family::N3ds => (400, 240),
    }
}

fn frame_view(
    label: String,
    az_deg: f32,
    el_deg: f32,
    bounds: &PosedBounds,
    tile_w: u32,
    tile_h: u32,
) -> ViewSpec {
    let fov_deg = 45.0f32;
    let aspect = tile_w.max(1) as f32 / tile_h.max(1) as f32;
    let half_v = (fov_deg * 0.5).to_radians();
    let half_h = (half_v.tan() * aspect).atan();
    let half = half_v.min(half_h);
    let dist = ((bounds.radius / half.sin()) * 1.15).max(bounds.radius + 0.1);
    let az = az_deg.to_radians();
    let el = el_deg.clamp(-89.0, 89.0).to_radians();
    let dir = [el.cos() * az.sin(), el.sin(), el.cos() * az.cos()];
    let eye = [
        bounds.center[0] + dir[0] * dist,
        bounds.center[1] + dir[1] * dist,
        bounds.center[2] + dir[2] * dist,
    ];
    let mpp = (2.0 * dist * half_v.tan()) / tile_h.max(1) as f32;
    ViewSpec {
        label,
        camera: trino_scene::CameraDef {
            eye,
            target: bounds.center,
            fov: fov_deg,
        },
        distance: dist,
        meters_per_pixel: mpp,
    }
}

fn stitch_horizontal(tiles: &[(u32, u32, Vec<u8>)]) -> (u32, u32, Vec<u8>) {
    if tiles.len() == 1 {
        return tiles[0].clone();
    }
    let w = tiles[0].0;
    let h = tiles[0].1;
    let total_w = w * tiles.len() as u32;
    let mut out = vec![0u8; (total_w * h * 4) as usize];
    let row_bytes = (w * 4) as usize;
    let dst_stride = (total_w * 4) as usize;
    for (k, (_, _, rgba)) in tiles.iter().enumerate() {
        let x_off = k * row_bytes;
        for y in 0..h as usize {
            let src = y * row_bytes;
            let dst = y * dst_stride + x_off;
            out[dst..dst + row_bytes].copy_from_slice(&rgba[src..src + row_bytes]);
        }
    }
    (total_w, h, out)
}

fn model_stem(file: &str) -> String {
    if let Some(short) = file.strip_prefix("models/") {
        return short.replace(['/', '\\'], "_");
    }
    let name = Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model");
    for suffix in [".prim.ron", ".glb", ".gltf"] {
        if let Some(s) = name.strip_suffix(suffix) {
            return s.to_string();
        }
    }
    name.to_string()
}

/// `cargo xtask model shot`: render one model alone through `post::shot_scenes`.
fn shot_cmd(root: &Path, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let result = (|| -> Result<(), String> {
        let family = match crate::web::take_value(&mut args, "--platform")? {
            Some(p) => crate::post::family_of(&p)?,
            None => trino_core::Family::Pc,
        };
        let view_arg = crate::web::take_value(&mut args, "--view")?;
        let cam_arg = crate::web::take_value(&mut args, "--camera")?;
        if view_arg.is_some() && cam_arg.is_some() {
            return Err("--camera and --view cannot be used together".into());
        }
        let size = match crate::web::take_value(&mut args, "--size")? {
            None => None,
            Some(s) => Some(
                s.split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
                    .filter(|&(w, h)| w > 0 && h > 0)
                    .ok_or_else(|| format!("--size {s}: expected WxH"))?,
            ),
        };
        let clip = crate::web::take_value(&mut args, "--clip")?;
        let time_arg = crate::web::take_value(&mut args, "--time")?;
        if time_arg.is_some() && clip.is_none() {
            return Err("--time requires --clip <name>".into());
        }
        let time: f32 = match time_arg {
            None => 0.0,
            Some(s) => s
                .parse::<f32>()
                .ok()
                .filter(|t| t.is_finite())
                .ok_or_else(|| format!("--time {s}: needs seconds"))?,
        };
        let material = crate::web::take_value(&mut args, "--material")?;
        let bg = match crate::web::take_value(&mut args, "--background")? {
            None => trino_scene::Environment::default().clear,
            Some(s) => parse_rgb(&s)?,
        };
        let out_arg = crate::web::take_value(&mut args, "--out")?;
        let [file] = args.as_slice() else {
            return Err(USAGE.to_string());
        };

        let platform = crate::ui_render::pipeline_platform(family);
        // Resolve declared `models/<name>` vs standalone file path.
        let (logical, source_path, tmdl, extras) = if let Some(short) = file.strip_prefix("models/")
            && !Path::new(file).exists()
        {
            let assets = root.join("assets");
            let m = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml"))?;
            let decl = m
                .models
                .get(short)
                .ok_or_else(|| format!("`{file}` is not a model of the manifest"))?;
            // A model left out of a platform's bake would draw nothing.
            if !decl.bakes_for(platform) {
                return Err(format!(
                    "`{file}` is not baked for {} (its `platforms` in the manifest)",
                    family.key()
                ));
            }
            let src = trino_asset_pipeline::resolve_source(&assets, platform, &decl.file)?;
            let palettes = trino_asset_pipeline::palette::PaletteMemo::default();
            let mut opts = m.model_options(&assets, platform, short, decl, &palettes)?;
            opts.grading = m.console_grading(&assets, platform, decl.grading.as_deref())?;
            let blob = bake_model(&src, &opts)?;
            (file.clone(), src, blob, Vec::new())
        } else {
            let p = if Path::new(file).is_absolute() {
                Path::new(file).to_path_buf()
            } else {
                let cwd_p = std::env::current_dir()
                    .unwrap_or_else(|_| root.to_path_buf())
                    .join(file);
                if cwd_p.exists() {
                    cwd_p
                } else {
                    root.join(file)
                }
            };
            let blob = bake_model(&p, &ModelOptions::default())?;
            let logical = "models/__model_shot__".to_string();
            let extra = crate::post::ExtraModel {
                logical: logical.clone(),
                tmdl: blob.clone(),
            };
            (logical, p, blob, vec![extra])
        };

        // Validate `--material` against the project's material library.
        let material = match material {
            None => None,
            Some(m) => {
                let key = if m.starts_with("materials/") {
                    m
                } else {
                    format!("materials/{m}")
                };
                let lib = trino_scene::Library::load(root);
                if !lib.materials.contains_key(&key) {
                    let avail: Vec<&str> = lib.materials.keys().map(String::as_str).collect();
                    return Err(format!(
                        "--material `{key}` not found (available: {})",
                        if avail.is_empty() {
                            "none".to_string()
                        } else {
                            avail.join(", ")
                        }
                    ));
                }
                Some(key)
            }
        };

        // Parse baked mesh, validate `--clip`, compute (posed) bounds.
        let mesh = Mesh::from_tmdl(&tmdl).map_err(|e| format!("baked blob invalid: {e:?}"))?;
        let anim_ref = match &clip {
            None => None,
            Some(c) => {
                let id = trino_core::ClipId::from_name(c);
                let found = (0..mesh.clip_count())
                    .filter_map(|i| mesh.clip(i))
                    .any(|cl| cl.id == id);
                if !found {
                    let avail = clip_names(&source_path);
                    return Err(format!(
                        "--clip `{c}` not found on `{file}` (available: {})",
                        if avail.is_empty() {
                            "none".to_string()
                        } else {
                            avail.join(", ")
                        }
                    ));
                }
                Some(trino_core::AnimRef::new(id, time))
            }
        };
        let bounds = posed_bounds(&mesh, anim_ref);
        let (tile_w, tile_h) = tile_dims(family, size);

        // Build view specs from `--camera` or `--view`.
        let views: Vec<ViewSpec> = if let Some(spec) = cam_arg {
            let cam = parse_camera_spec(&spec)?;
            let dx = cam.eye[0] - cam.target[0];
            let dy = cam.eye[1] - cam.target[1];
            let dz = cam.eye[2] - cam.target[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
            let half_v = (cam.fov * 0.5).to_radians();
            let mpp = (2.0 * dist * half_v.tan()) / tile_h.max(1) as f32;
            vec![ViewSpec {
                label: "custom".into(),
                camera: cam,
                distance: dist,
                meters_per_pixel: mpp,
            }]
        } else {
            let raw = view_arg.as_deref().unwrap_or("three_quarter");
            let mut list = Vec::new();
            for tok in raw.split(',').filter(|t| !t.is_empty()) {
                let (label, az, el) = parse_view_token(tok.trim())?;
                list.push(frame_view(label, az, el, &bounds, tile_w, tile_h));
            }
            if list.is_empty() {
                return Err("--view needs at least one view".into());
            }
            list
        };

        // Compose one in-memory `Scene` per view and render through `post::shot_scenes`.
        let mut scenes = Vec::with_capacity(views.len());
        for v in &views {
            let mut scene = trino_scene::Scene::new("model-shot");
            scene.environment.clear = bg;
            scene.environment.camera = v.camera;
            let mut ent = trino_scene::Entity::new("model");
            ent.model = Some(trino_scene::ModelComponent {
                path: logical.clone(),
                material: material.clone(),
                anim: clip.as_ref().map(|c| trino_scene::AnimComponent {
                    clip: c.clone(),
                    speed: 1.0,
                }),
                ..Default::default()
            });
            scene.entities.push(ent);
            scenes.push(scene);
        }

        let render_size = matches!(family, trino_core::Family::Pc | trino_core::Family::Web)
            .then_some((tile_w, tile_h));
        let rendered = crate::post::shot_scenes(
            root,
            &scenes,
            family,
            &crate::post::Look::default(),
            render_size,
            None,
            time,
            &extras,
            file,
        )?;
        let tiles: Vec<(u32, u32, Vec<u8>)> = rendered
            .into_iter()
            .map(|(w, h, rgba, _)| (w, h, rgba))
            .collect();
        let (out_w, out_h, out_rgba) = stitch_horizontal(&tiles);

        let out = out_arg.map_or_else(
            || {
                root.join("target/model-shot")
                    .join(format!("{}.png", model_stem(file)))
            },
            |o| {
                let p = Path::new(&o);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    root.join(p)
                }
            },
        );
        crate::ui_render::write_png(&out, out_w, out_h, &out_rgba)?;

        if json {
            let first = &views[0];
            let views_json: Vec<serde_json::Value> = views
                .iter()
                .map(|v| {
                    serde_json::json!({
                        "view": v.label,
                        "camera": {
                            "eye": v.camera.eye,
                            "target": v.camera.target,
                            "fov": v.camera.fov,
                        },
                        "distance": v.distance,
                        "meters_per_pixel": v.meters_per_pixel,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({
                    "model": file,
                    "platform": family.key(),
                    "out": out.display().to_string(),
                    "width": out_w,
                    "height": out_h,
                    "tile_width": tiles[0].0,
                    "tile_height": tiles[0].1,
                    "background": bg,
                    "clip": clip,
                    "time": time,
                    "material": material,
                    "bounds": {
                        "min": bounds.min,
                        "max": bounds.max,
                        "center": bounds.center,
                        "size": bounds.size,
                        "radius": bounds.radius,
                    },
                    "camera": {
                        "eye": first.camera.eye,
                        "target": first.camera.target,
                        "fov": first.camera.fov,
                    },
                    "scale": first.meters_per_pixel,
                    "views": views_json,
                })
            );
        } else {
            println!(
                "wrote {} ({out_w}x{out_h}, {} view(s) on {})",
                out.display(),
                views.len(),
                family.key()
            );
            println!(
                "  bounds: min ({:.3}, {:.3}, {:.3}) max ({:.3}, {:.3}, {:.3}) size {:.3} x {:.3} x {:.3} m (radius {:.3} m)",
                bounds.min[0],
                bounds.min[1],
                bounds.min[2],
                bounds.max[0],
                bounds.max[1],
                bounds.max[2],
                bounds.size[0],
                bounds.size[1],
                bounds.size[2],
                bounds.radius,
            );
            for v in &views {
                println!(
                    "  view `{}`: eye ({:.3}, {:.3}, {:.3}) target ({:.3}, {:.3}, {:.3}) fov {:.1} deg, scale {:.4} m/px",
                    v.label,
                    v.camera.eye[0],
                    v.camera.eye[1],
                    v.camera.eye[2],
                    v.camera.target[0],
                    v.camera.target[1],
                    v.camera.target[2],
                    v.camera.fov,
                    v.meters_per_pixel,
                );
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if json {
                println!("{}", serde_json::json!({ "error": e }));
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}
