//! `cargo xtask unity import <export-dir>` (issue #173): reads the neutral
//! export of #172 and writes Trino's own files: scenes, prefabs, model
//! masters and manifest entries, materials, textures, and a report.
//!
//! The pieces:
//!
//! - [`convert`]: a document of the export as entities (transforms, prefab
//!   instances, colliders, props by the rules file);
//! - [`assets`], [`mesh`]: models, materials and textures;
//! - [`audit`]: the written scene resolved by the engine and compared with
//!   Unity's world positions, 1 mm;
//! - [`rules`], [`names`], [`math`], [`report`]: the rules file, naming, the
//!   rotation conversion and the report.
//!
//! Everything a run makes is bytes in a plan first; the plan is then compared
//! with the disk and only what changed is written, so re-running over an
//! existing project leaves it as it was.

mod assets;
mod audit;
mod convert;
mod maps;
mod math;
mod mesh;
mod names;
mod report;
mod rules;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use trino_scene::{
    Entity, Environment, FogDef, Library, Prefab, Scene, physics::PhysicsSettings, resolve,
};
use trino_unity::{Export, Options};

use assets::Assets;
use convert::{Mode, Shared, convert_doc};
use report::{MergeGroup, Report, SceneBudget};
use rules::Rules;

pub const USAGE: &str = "\
usage: cargo xtask unity import <export-dir> [--project <dir>] [--rules <file.ron>]
                                [--strict] [--json] [--plant <entity>=<mm>]
  reads a Unity export (docs/unity/EXPORT_FORMAT.md) and writes scenes/, prefabs/,
  assets/materials/, assets/shared/models and sprites, manifest entries and
  assets/unity-import/report.txt into the project (default: the current folder).
  Each scene is resolved by the engine and every entity's world position compared
  with Unity's: 1 mm, or the import fails and names the entity.
  --rules   what each of the project's classes becomes (docs/unity/IMPORT.md)
  --strict  a class with no rule fails the import
  --plant   moves one entity by <mm> before the audit and writes nothing: a check
            that the audit catches an error";

/// The project folder the files are tracked in.
const INDEX: &str = "assets/unity-import/index.txt";
const REPORT: &str = "assets/unity-import/report.txt";
const BEGIN: &str =
    "# >>> trino unity import (generated: edits between these lines are overwritten) >>>";
const END: &str = "# <<< trino unity import <<<";

pub struct Args {
    pub export: PathBuf,
    pub project: PathBuf,
    pub rules: Option<PathBuf>,
    pub strict: bool,
    pub json: bool,
    pub plant: Option<(String, f64)>,
}

pub fn run(rest: &[&str]) -> ExitCode {
    match parse(rest) {
        Ok(args) => match import(&args) {
            Ok(report) => {
                if args.json {
                    print!("{}", report.json());
                } else {
                    print!("{}", report.text(false));
                    println!("\n{}", report.disk_text());
                }
                if report.errors() == 0 {
                    ExitCode::SUCCESS
                } else {
                    eprintln!("xtask unity import: {} error(s)", report.errors());
                    ExitCode::FAILURE
                }
            }
            Err(e) => {
                eprintln!("xtask unity import: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("xtask unity import: {e}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn parse(rest: &[&str]) -> Result<Args, String> {
    let mut export = None;
    let mut project = std::env::var("TRINO_PROJECT")
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    let mut rules = None;
    let (mut strict, mut json) = (false, false);
    let mut plant = None;
    let mut it = rest.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = |what: &str| {
            it.next()
                .map(|v| v.to_string())
                .ok_or_else(|| format!("{what} needs a value"))
        };
        match *a {
            "--project" => project = Some(PathBuf::from(value("--project")?)),
            "--rules" => rules = Some(PathBuf::from(value("--rules")?)),
            "--strict" => strict = true,
            "--json" => json = true,
            "--plant" => {
                let v = value("--plant")?;
                let (name, mm) = v
                    .rsplit_once('=')
                    .ok_or("--plant needs <entity name path>=<millimetres>")?;
                let mm: f64 = mm.parse().map_err(|_| format!("`{mm}` is not a number"))?;
                plant = Some((name.to_string(), mm));
            }
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            dir if export.is_none() => export = Some(PathBuf::from(dir)),
            extra => return Err(format!("unexpected argument {extra}")),
        }
    }
    let export = export.ok_or("import needs the export folder")?;
    Ok(Args {
        export,
        project: project.unwrap_or_else(|| PathBuf::from(".")),
        rules,
        strict,
        json,
        plant,
    })
}

/// A file to write: its bytes, by project-relative path (`/`).
type Plan = BTreeMap<String, Vec<u8>>;

/// The whole import. The report says what happened; an `Err` is a run that
/// could not start (a bad export, a bad rules file).
pub fn import(args: &Args) -> Result<Report, String> {
    if !args.project.join("trino.toml").is_file() {
        return Err(format!(
            "{} is not a Trino project (no trino.toml): give --project <dir>, or run from the project's folder",
            args.project.display()
        ));
    }
    if !args.export.is_dir() {
        return Err(format!("{} is not a folder", args.export.display()));
    }
    let checked = trino_unity::check(&args.export, &Options::default());
    if !checked.ok() {
        return Err(format!(
            "the export is not valid (cargo xtask unity check-export says):\n{}",
            checked.text()
        ));
    }
    let export = Export::load(&args.export)?;
    let rules = match &args.rules {
        Some(p) => Rules::load(p)?,
        None => Rules::default(),
    };
    let layers: Vec<String> = export
        .project
        .arr("layers")
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();

    let mut prefab_wanted = Vec::new();
    for d in &export.documents {
        if d.kind == "prefabs" || d.kind == "models" {
            prefab_wanted.push((d.guid.clone(), convert::file_stem(&d.path)));
        }
    }
    let prefab_names: HashMap<String, String> = names::assign(&prefab_wanted)
        .into_iter()
        .map(|(g, n)| (g, format!("prefabs/{n}")))
        .collect();

    let mut sh = Shared {
        export: &export,
        rules: &rules,
        assets: Assets::new(&export),
        report: Report::default(),
        layers,
        prefabs: HashMap::new(),
        prefab_names,
        used_layers: BTreeSet::new(),
        unmapped: BTreeSet::new(),
    };
    for d in export.documents.iter().filter(|d| d.kind == "prefabs") {
        sh.ensure_prefab(d);
    }

    let mut plan = Plan::new();
    let mut scene_files: Vec<(String, String)> = Vec::new();
    let mut budgets = Vec::new();
    let scenes: Vec<&trino_unity::Document> = export.scenes().collect();
    let slugs: Vec<(String, String)> = scenes
        .iter()
        .map(|d| (d.guid.clone(), convert::file_stem(&d.path)))
        .collect();
    let scene_names = names::assign(&slugs);
    let mut planted = false;

    for doc in scenes {
        let slug = scene_names[&doc.guid].clone();
        let name = convert::file_stem(&doc.path);
        let mut forced: HashSet<String> = HashSet::new();
        let mut round = 0;
        let (out, result, scene, lib) = loop {
            let out = convert_doc(&mut sh, doc, Mode::Scene, &forced);
            let mut scene = Scene::new(slug.clone());
            scene.entities = out.roots.clone();
            scene.environment = environment(&mut sh.report, doc, &out.env, &name);
            let lib = library(&sh);
            let result = audit::audit(&scene, &lib, &out.audit);
            round += 1;
            let mut grew = false;
            for (k, _) in &result.failures {
                if let Some(root) = &out.audit[*k].instance
                    && forced.insert(root.clone())
                {
                    grew = true;
                }
            }
            if result.failures.is_empty() || !grew || round >= 6 {
                break (out, result, scene, lib);
            }
        };
        let scope = format!("scene {name}");
        for k in &result.missing {
            sh.report.warn(
                "audit_missing",
                &scope,
                format!(
                    "`{}` has no entity in the resolved scene: not audited",
                    out.audit[*k].expected
                ),
            );
        }
        for (k, mm) in &result.failures {
            sh.report.error(
                "audit",
                &scope,
                format!(
                    "`{}` is {mm:.2} mm from Unity's `{}` (the limit is {} mm)",
                    out.audit[*k].expected,
                    out.audit[*k].unity_path,
                    audit::LIMIT_MM
                ),
            );
        }
        if result.worst_basis > 5e-3 {
            sh.report.info(
                "rotation_error",
                &scope,
                format!(
                    "the engine's approximate rotation differs from Unity's by up to {:.4} in a \
                     matrix element (about {:.2} degrees): the engine's `sin` and `cos`",
                    result.worst_basis,
                    result.worst_basis.asin().to_degrees()
                ),
            );
        }
        sh.report.audits.push((
            name.clone(),
            result.checked,
            result.worst_mm,
            result.worst_at.clone(),
        ));
        // The audit's own proof: a planted error must be caught.
        if let Some((entity, mm)) = &args.plant {
            let mut bad = scene.clone();
            if !audit::plant(&mut bad, entity, *mm) {
                continue;
            }
            planted = true;
            let r = audit::audit(&bad, &lib, &out.audit);
            for (k, e) in &r.failures {
                sh.report.error(
                    "audit",
                    &scope,
                    format!(
                        "planted error: `{}` is {e:.2} mm from Unity's (the limit is {} mm)",
                        out.audit[*k].expected,
                        audit::LIMIT_MM
                    ),
                );
            }
            if r.failures.is_empty() {
                sh.report.info(
                    "audit",
                    &scope,
                    format!("planted {mm} mm on `{entity}`: within the limit, not an error"),
                );
            }
            continue;
        }
        sh.report.count("scenes", 1);
        sh.report.count("prefab_instances", out.kept);
        sh.report.count("unpacked_instances", out.unpacked);
        let b = budget(&sh, &scene, &lib, &out, &name);
        budgets.push(b);
        let file = format!("scenes/{slug}.scene.ron");
        plan.insert(file.clone(), (scene.to_ron() + "\n").into_bytes());
        scene_files.push((slug.clone(), file));
        for (suffix, list) in [
            ("lights", &out.extras.lights),
            ("physics-extra", &out.extras.physics),
        ] {
            if !list.is_empty() {
                let body = format!(
                    "// What scene `{name}` has that the engine has no place for yet.\n[\n{}\n]\n",
                    list.iter()
                        .map(|l| format!("    {l},"))
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                plan.insert(format!("scenes/{slug}.{suffix}.ron"), body.into_bytes());
            }
        }
    }
    if let Some((entity, _)) = &args.plant {
        if !planted {
            sh.report.error(
                "audit",
                "plant",
                format!("no entity `{entity}` in any scene (a name path from the scene root)"),
            );
        }
        sh.report.budgets.clear();
        return Ok(sh.report);
    }

    if args.strict && !sh.unmapped.is_empty() {
        let list: Vec<&str> = sh.unmapped.iter().map(String::as_str).collect();
        sh.report.error(
            "strict",
            "rules",
            format!("{} class(es) have no rule: {}", list.len(), list.join(", ")),
        );
    }
    if !sh.unmapped.is_empty() {
        let list: Vec<&str> = sh.unmapped.iter().map(String::as_str).collect();
        sh.report.warn(
            "unmapped_classes",
            "rules",
            format!("classes with no rule: {}", list.join(", ")),
        );
    }

    // Prefabs, materials, models, sprites.
    let mut prefab_files: Vec<(&String, &convert::PrefabInfo)> = sh.prefabs.iter().collect();
    prefab_files.sort_by(|a, b| a.1.logical.cmp(&b.1.logical));
    for (_, info) in &prefab_files {
        let name = info
            .logical
            .strip_prefix("prefabs/")
            .unwrap_or(&info.logical);
        plan.insert(
            format!("prefabs/{name}.prefab.ron"),
            (Prefab::new(info.root.clone()).to_ron() + "\n").into_bytes(),
        );
    }
    sh.report.count("prefabs", prefab_files.len());
    for (name, ron) in &sh.assets.materials {
        plan.insert(
            format!("assets/materials/{name}.material.ron"),
            ron.clone().into_bytes(),
        );
    }
    sh.report.count("materials", sh.assets.materials.len());
    for (name, e) in &sh.assets.models {
        plan.insert(format!("assets/shared/models/{name}.glb"), e.glb.clone());
    }
    sh.report.count("models", sh.assets.models.len());
    for (name, png) in &sh.assets.sprites {
        plan.insert(format!("assets/shared/sprites/{name}.png"), png.clone());
    }
    sh.report.count("textures", sh.assets.sprites.len());

    // Collision layers.
    let physics = physics_settings(&mut sh);
    let physics_file = "assets/physics.ron";
    let old_index = read_index(&args.project);
    let physics_is_ours =
        old_index.contains(physics_file) || !args.project.join(physics_file).exists();
    if let Some(p) = &physics {
        if physics_is_ours {
            plan.insert(physics_file.to_string(), p.to_ron().into_bytes());
        } else {
            sh.report.info(
                "physics_layers",
                "project",
                "assets/physics.ron exists and is yours: left as it is (the layers the \
                 colliders use are named in the scenes)",
            );
        }
    }

    // The manifest: a generated block, the rest of the file is the project's.
    let manifest = manifest_block(&sh, &scene_files);
    let manifest_path = args.project.join("assets/manifest.toml");
    let old_manifest = std::fs::read_to_string(&manifest_path).unwrap_or_default();
    // (The rule of every write of a manifest: none is left that will not load.)
    let merged = merge_manifest(&old_manifest, &manifest, &sh).and_then(|text| {
        trino_asset_pipeline::manifest::edit::loads(&manifest_path, &old_manifest, &text)?;
        Ok(text)
    });
    match merged {
        Ok(text) => {
            plan.insert("assets/manifest.toml".to_string(), text.into_bytes());
        }
        Err(e) => sh.report.error("manifest", "assets/manifest.toml", e),
    }

    sh.report.budgets = budgets;
    // The report and the index of what is generated.
    plan.insert(REPORT.to_string(), sh.report.text(true).into_bytes());
    let owned: BTreeSet<&String> = plan
        .keys()
        .filter(|k| *k != "assets/manifest.toml")
        .collect();
    let mut index = String::from(
        "# Files `cargo xtask unity import` writes; a re-run removes the ones it no longer makes.\n",
    );
    for k in &owned {
        if k.as_str() != REPORT {
            index.push_str(k);
            index.push('\n');
        }
    }
    plan.insert(INDEX.to_string(), index.into_bytes());

    let mut report = sh.report;
    // An import with an error writes nothing: a half-written project is
    // worse than none.
    if report.errors() == 0 {
        write_plan(&args.project, &plan, &old_index, &mut report)?;
    } else {
        report.not_written = true;
    }
    Ok(report)
}

/// The prefabs and materials the written files hold, as the audit needs them.
fn library(sh: &Shared) -> Library {
    let mut lib = Library::default();
    for info in sh.prefabs.values() {
        lib.prefabs
            .insert(info.logical.clone(), Prefab::new(info.root.clone()));
    }
    lib
}

/// The scene's environment from the sun, the main camera and the render
/// settings.
fn environment(
    report: &mut Report,
    doc: &trino_unity::Document,
    facts: &convert::SceneFacts,
    name: &str,
) -> Environment {
    let scope = format!("scene {name}");
    let mut env = Environment::default();
    let rs = doc.json.at("render_settings");
    let floats = |v: &trino_unity::Value| v.floats().unwrap_or_default();
    let bytes = |c: &[f64], k: f64| -> [u8; 3] {
        let b = |i: usize| (c.get(i).copied().unwrap_or(0.0) * k).clamp(0.0, 1.0);
        [
            (b(0) * 255.0).round() as u8,
            (b(1) * 255.0).round() as u8,
            (b(2) * 255.0).round() as u8,
        ]
    };
    if let Some((world, c)) = &facts.sun {
        let (x, y, z) = (world[0][2], world[1][2], world[2][2]);
        let n = (x * x + y * y + z * z).sqrt().max(1e-12);
        env.light.dir = [(x / n) as f32, (y / n) as f32, (z / n) as f32];
        env.light.color = bytes(&c[..3], 1.0);
        if (c[3] - 1.0).abs() > 1e-6 {
            report.info(
                "light_intensity",
                &scope,
                format!(
                    "the sun's intensity {} is not used: its color is kept as it is",
                    c[3]
                ),
            );
        }
    } else {
        report.info(
            "no_sun",
            &scope,
            "no directional light: the default light stays",
        );
    }
    match rs.str("ambient_mode") {
        Some("flat") => {
            env.light.ambient_color = bytes(&floats(rs.at("ambient_sky")), 1.0);
            env.light.ambient = rs.at("ambient_intensity").as_f64().unwrap_or(1.0) as f32;
        }
        Some("trilight") => {
            env.light.ambient_color = bytes(&floats(rs.at("ambient_sky")), 1.0);
            env.light.ground_color = Some(bytes(&floats(rs.at("ambient_ground")), 1.0));
            env.light.ambient = rs.at("ambient_intensity").as_f64().unwrap_or(1.0) as f32;
            report.info(
                "ambient_equator",
                &scope,
                "sky and ground are kept; the equator color fits environment.linear_light's Trilight (PC and Web)",
            );
        }
        Some(other) => report.info(
            "ambient",
            &scope,
            format!("ambient mode `{other}` (sky-lit or custom) has no equivalent: the default ambient stays"),
        ),
        None => {}
    }
    if rs.at("fog").as_bool() == Some(true) {
        match rs.str("fog_mode") {
            Some("linear") => {
                env.fog = Some(FogDef {
                    color: bytes(&floats(rs.at("fog_color")), 1.0),
                    near: rs.at("fog_start").as_f64().unwrap_or(0.0) as f32,
                    far: rs.at("fog_end").as_f64().unwrap_or(100.0) as f32,
                });
            }
            Some(other) => report.warn(
                "fog",
                &scope,
                format!("{other} fog has no equivalent (the engine's fog is linear): no fog"),
            ),
            None => {}
        }
    }
    if let Some((world, fov, ortho)) = &facts.camera {
        let eye = [world[0][3], world[1][3], world[2][3]];
        let f = [world[0][2], world[1][2], world[2][2]];
        let n = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt().max(1e-12);
        env.camera.eye = [eye[0] as f32, eye[1] as f32, eye[2] as f32];
        env.camera.target = [
            (eye[0] + f[0] / n * 10.0) as f32,
            (eye[1] + f[1] / n * 10.0) as f32,
            (eye[2] + f[2] / n * 10.0) as f32,
        ];
        env.camera.fov = *fov as f32;
        if *ortho {
            report.warn(
                "camera",
                &scope,
                "the camera is orthographic: the engine's is a perspective one; its fov is kept",
            );
        }
    }
    if let Some(bg) = &facts.camera_clear {
        env.clear = bytes(&bg[..3], 1.0);
    }
    if rs.at("skybox").get("guid").is_some() {
        report.info(
            "skybox",
            &scope,
            "the skybox material has no equivalent: the clear color is used",
        );
    }
    env
}

fn physics_settings(sh: &mut Shared) -> Option<PhysicsSettings> {
    if sh.used_layers.is_empty() {
        return None;
    }
    let matrix: Vec<u64> = sh
        .export
        .project
        .arr("collision_matrix")
        .iter()
        .map(|v| v.as_u64().unwrap_or(u32::MAX as u64))
        .collect();
    let mut idx: Vec<usize> = vec![0];
    idx.extend(sh.used_layers.iter().copied().filter(|i| *i != 0));
    let name_of = |i: usize| -> String {
        if i == 0 {
            "world".to_string()
        } else {
            sh.rules
                .layer(sh.layers.get(i).map_or("", String::as_str))
                .unwrap_or_else(|| format!("layer-{i}"))
        }
    };
    let layers: Vec<String> = idx.iter().map(|i| name_of(*i)).collect();
    if layers.len() > trino_scene::physics::MAX_LAYERS {
        sh.report.error(
            "physics_layers",
            "project",
            format!(
                "the colliders use {} layers; the engine has {}: merge some in the rules file",
                layers.len(),
                trino_scene::physics::MAX_LAYERS
            ),
        );
        return None;
    }
    let mut ignore = Vec::new();
    for (a, &ia) in idx.iter().enumerate() {
        for (b, &ib) in idx.iter().enumerate().skip(a) {
            if a == b {
                continue;
            }
            let collides =
                |x: usize, y: usize| matrix.get(x).is_none_or(|row| row & (1u64 << y) != 0);
            if !collides(ia, ib) || !collides(ib, ia) {
                ignore.push((layers[a].clone(), layers[b].clone()));
            }
        }
    }
    Some(PhysicsSettings {
        version: trino_scene::physics::PHYSICS_VERSION,
        layers,
        ignore,
    })
}

/// The budget of a written scene: what the engine will draw and collide.
fn budget(
    sh: &Shared,
    scene: &Scene,
    lib: &Library,
    out: &convert::DocOut,
    name: &str,
) -> SceneBudget {
    let resolved = resolve(scene, lib, 0.0);
    let tris = |path: &str| -> u64 {
        sh.assets
            .models
            .get(path.strip_prefix("models/").unwrap_or(path))
            .map_or(0, |m| m.triangles)
    };
    let collision: HashMap<u32, u64> = sh
        .assets
        .models
        .values()
        .filter(|m| m.collision.is_some())
        .map(|m| {
            (
                trino_core::asset_id(&trino_scene::collision_blob_path(&format!(
                    "models/{}",
                    m.name
                ))),
                m.triangles,
            )
        })
        .collect();
    let mut b = SceneBudget {
        scene: name.to_string(),
        entities: resolved.items.len(),
        ..SceneBudget::default()
    };
    let mut groups: BTreeMap<(String, [i32; 3]), (usize, u64)> = BTreeMap::new();
    for item in &resolved.items {
        if let Some((_, path)) = &item.model {
            b.draws += 1;
            let t = tris(path);
            b.triangles += t;
            if out.statics.contains(&item.name)
                && let Some(mat) = &item.material
            {
                let p = [
                    item.matrix.m[0][3],
                    item.matrix.m[1][3],
                    item.matrix.m[2][3],
                ];
                let cell = [
                    (p[0] / 16.0).floor() as i32,
                    (p[1] / 16.0).floor() as i32,
                    (p[2] / 16.0).floor() as i32,
                ];
                let g = groups.entry((mat.clone(), cell)).or_default();
                g.0 += 1;
                g.1 += t;
            }
        }
        if let Some(c) = &item.collider
            && let trino_core::physics::Shape::Mesh { mesh, .. } = c.shape
        {
            b.collision_triangles += collision.get(&mesh).copied().unwrap_or(0);
        }
    }
    b.merge_groups = groups
        .into_iter()
        .filter(|(_, (n, _))| *n > 1)
        .map(|((material, cell), (members, triangles))| MergeGroup {
            material,
            cell,
            members,
            triangles,
        })
        .collect();
    b
}

// ----------------------------------------------------------------------
// The manifest
// ----------------------------------------------------------------------

/// The generated `[models.*]`, `[scenes.*]` and `[sprites.*]` entries.
fn manifest_block(sh: &Shared, scenes: &[(String, String)]) -> String {
    let mut s = String::new();
    s.push_str(BEGIN);
    s.push('\n');
    for (name, e) in &sh.assets.models {
        s.push_str(&format!(
            "\n[models.{name}]\nfile = \"models/{name}.glb\"\n"
        ));
        if let Some(t) = &e.texture {
            s.push_str(&format!("texture = \"{t}\"\n"));
        }
        if let Some(c) = e.collision {
            s.push_str(&format!("collision = \"{c}\"\n"));
        }
        if e.collision_only {
            s.push_str("platforms = [\"pc\"]\n");
        }
    }
    for (name, file) in scenes {
        s.push_str(&format!("\n[scenes.{name}]\nfile = \"{file}\"\n"));
    }
    for name in sh.assets.sprites.keys() {
        s.push_str(&format!(
            "\n[sprites.{name}]\nfile = \"sprites/{name}.png\"\n"
        ));
        if let Some(kind) = sh.assets.sprite_kinds.get(name) {
            s.push_str(&format!("kind = \"{kind}\"\n"));
        }
    }
    s.push_str(&format!("\n{END}\n"));
    s
}

/// The manifest with the generated block replaced; the rest is untouched.
/// A name the project's own part already declares is an error.
fn merge_manifest(old: &str, block: &str, sh: &Shared) -> Result<String, String> {
    let (before, after) = match (old.find(BEGIN), old.find(END)) {
        (Some(b), Some(e)) if e > b => {
            let end = e + END.len();
            let end = if old[end..].starts_with('\n') {
                end + 1
            } else {
                end
            };
            (
                old[..b].trim_end().to_string(),
                old[end..].trim_start().to_string(),
            )
        }
        _ => (old.trim_end().to_string(), String::new()),
    };
    let mine = format!("{before}\n{after}");
    if !mine.trim().is_empty() {
        let table: toml::Table = mine
            .parse()
            .map_err(|e| format!("the manifest does not parse: {e}"))?;
        let has = |section: &str, name: &str| {
            table
                .get(section)
                .and_then(|t| t.as_table())
                .is_some_and(|t| t.contains_key(name))
        };
        let mut clashes = Vec::new();
        for name in sh.assets.models.keys() {
            if has("models", name) {
                clashes.push(format!("models.{name}"));
            }
        }
        for name in sh.assets.sprites.keys() {
            if has("sprites", name) {
                clashes.push(format!("sprites.{name}"));
            }
        }
        if !clashes.is_empty() {
            return Err(format!(
                "the manifest already declares {} outside the generated block",
                clashes.join(", ")
            ));
        }
    }
    let mut out = String::new();
    if before.trim().is_empty() {
        out.push_str("version = 1\n");
    } else {
        out.push_str(&before);
        out.push('\n');
    }
    if !after.is_empty() {
        out.push('\n');
        out.push_str(after.trim_end());
        out.push('\n');
    }
    out.push('\n');
    out.push_str(block);
    Ok(out)
}

// ----------------------------------------------------------------------
// The disk
// ----------------------------------------------------------------------

fn read_index(project: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(project.join(INDEX))
        .map(|t| {
            t.lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Writes what differs, removes what the last run made and this one did not.
fn write_plan(
    project: &Path,
    plan: &Plan,
    old_index: &BTreeSet<String>,
    report: &mut Report,
) -> Result<(), String> {
    for (rel, bytes) in plan {
        let path = project.join(rel);
        if std::fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
            report.unchanged += 1;
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        report.written.push(rel.clone());
    }
    for old in old_index {
        if !plan.contains_key(old) {
            let path = project.join(old);
            if path.is_file() && std::fs::remove_file(&path).is_ok() {
                report.removed.push(old.clone());
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _entity(_: &Entity) {}
