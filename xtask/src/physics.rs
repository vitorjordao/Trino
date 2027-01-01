//! `cargo xtask physics <check|query|layers>` (issue #66): a scene's
//! collision as an agent sees it, without the editor.
//!
//! - `--platform pc|n64|3ds|web|n64_expanded|n3ds_new` (check and query):
//!   the scene as that platform resolves and bakes it (default `pc`).
//!   `check` names an entity whose collider is on the PC and not on a
//!   console the project builds.
//! - `physics check [scene.ron ...] [--platform p] [--json]` — every scene (default: all
//!   of `scenes/`): its solids, one-way platforms, ramps, mesh colliders,
//!   triggers and characters; problems (overlapping static solids, mesh
//!   colliders with no baked `collision`, degenerate collision triangles,
//!   unnamed triggers, unknown layers, ramps too steep for every character)
//!   and the collision-triangle budget per platform (`Caps::
//!   max_collision_tris`). Non-zero exit on an error.
//!   Since #115 also each cell's physics (solids, triggers, meshes, its
//!   grid) and the bytes of the scene's baked physics section (TSCN v10).
//!   Since #181 also the path each collider takes (`Collider::path`): a
//!   box turned about Y is exact (an info), a tilted or sheared box or a
//!   ramp off the axes collides as its bounding box (a warning), and two
//!   turned solids are tested rectangle against rectangle for overlap.
//! - `physics query <scene.ron> --ray x,y,z dx,dy,dz [--max m]`,
//!   `--cast sphere:r|capsule:r,h|box:x,y,z x,y,z x,y,z`,
//!   `--overlap x,y,z hx,hy,hz`, `--penetration sphere:r|capsule:r,h|box:x,y,z
//!   x,y,z` (every contact and the deepest: push the shape out by `normal *
//!   depth`), `--drop x,y,z [--character r,h,slope,step]
//!   [--fixed]` `[--mask bits] [--cells bits] [--json]` — what the engine's
//!   queries answer: the same per-cell grids (`CellWorld`, only the cells
//!   in `--cells` loaded; default all) and mesh instances a game builds.
//!   Casts are exact against boxes, ramps (their wedge), one-way boxes
//!   (from above) and meshes (#115); `--fixed` drops a `CharacterController
//!   <Fx>` on the fixed-point meshes (`FxMesh`).
//! - `physics layers [--json]`, `layers add <name>`, `layers remove <name>`,
//!   `layers set <a> <b> on|off` — `assets/physics.ron`, as the editor's
//!   Project › Physics matrix edits it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_core::Vec3;
use trino_core::physics::{
    self, BoundsReason, Box3, CastShape, CellPart, CellWorld, Character, CharacterController,
    ColliderPath, Fx, FxMesh, FxNode, FxTri, LAYER_ALL, MeshCollider, MeshInstance, MeshQuery,
    Penetration, Scalar, Shape, Solid, Surface, SurfaceKind, V3,
};
use trino_core::vis::NO_CELL;
use trino_scene::physics::PhysicsSettings;
use trino_scene::{Library, Scene, Target, resolve_for};

const USAGE: &str = "xtask: usage:\n  cargo xtask physics check [scene.ron ...] [--platform p] [--json]\n  \
     cargo xtask physics query <scene.ron> (--ray x,y,z dx,dy,dz [--max m] | \
     --cast sphere:r|capsule:r,h|box:hx,hy,hz x,y,z x,y,z | --overlap x,y,z hx,hy,hz | \
     --penetration sphere:r|capsule:r,h|box:hx,hy,hz x,y,z | \
     --drop x,y,z [--character r,h,slope,step] [--fixed]) [--mask bits] [--cells bits] \
     [--platform p] [--json]\n  \
     cargo xtask physics layers [--json] | layers add <name> | layers remove <name> | \
     layers set <a> <b> on|off";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    match args {
        ["check", rest @ ..] => check(root, rest),
        ["query", rest @ ..] => query(root, rest),
        ["layers", rest @ ..] => layers(root, rest),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// A scene's collision as one platform resolves and bakes it.
pub struct Level {
    /// Sorted by cell (the order of the scene's global indices).
    pub solids: Vec<Solid>,
    /// Entity name of each solid.
    pub solid_names: Vec<String>,
    /// The cell of each solid (`NO_CELL`: none).
    pub solid_cells: Vec<u8>,
    /// (entity, volume, cell), sorted by cell.
    pub triggers: Vec<(String, Solid, u8)>,
    /// (entity, model, its matrix, the baked TCOL blob if any).
    pub meshes: Vec<(String, String, trino_core::Mat34, Option<Vec<u8>>)>,
    pub mesh_cells: Vec<u8>,
    pub characters: Vec<(String, Vec3, Character)>,
    /// The path every collider takes in the engine (entity, path, the angle
    /// its matrix turns it by about Y), in the scene's order.
    pub paths: Vec<(String, ColliderPath, f32)>,
    pub warnings: Vec<String>,
}

impl Level {
    pub fn load(
        root: &Path,
        lib: &Library,
        scene: &Scene,
        target: Target,
    ) -> Result<Level, String> {
        let r = resolve_for(scene, lib, 0.0, target);
        let manifest = trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml"))?;
        let baked = trino_asset_pipeline::collision::bake_all(
            &root.join("assets"),
            &manifest,
            trino_asset_pipeline::Platform::of(target),
        )
        .unwrap_or_default();
        let mut level = Level {
            solids: Vec::new(),
            solid_names: Vec::new(),
            solid_cells: Vec::new(),
            triggers: Vec::new(),
            meshes: Vec::new(),
            mesh_cells: Vec::new(),
            characters: Vec::new(),
            paths: Vec::new(),
            warnings: r.warnings.clone(),
        };
        for item in &r.items {
            if let Some(ch) = item.character {
                let p = item.matrix;
                level.characters.push((
                    item.name.clone(),
                    Vec3::new(p.m[0][3], p.m[1][3], p.m[2][3]),
                    ch,
                ));
            }
            let Some(c) = item.collider else {
                continue;
            };
            level.paths.push((
                item.name.clone(),
                c.path(&item.matrix),
                authored_degrees(&item.matrix),
            ));
            if let Some(t) = c.world_trigger(&item.matrix) {
                level.triggers.push((item.name.clone(), t, item.cell));
            } else if let Some(s) = c.world_solid(&item.matrix) {
                level.solids.push(s);
                level.solid_names.push(item.name.clone());
                level.solid_cells.push(item.cell);
            } else if let Shape::Mesh { mesh, .. } = c.shape {
                level.mesh_cells.push(item.cell);
                let model = scene_mesh_model(scene, &item.name).unwrap_or_default();
                let blob = baked
                    .iter()
                    .find(|m| trino_core::asset_id(&m.logical) == mesh)
                    .map(|m| m.bytes.clone());
                level
                    .meshes
                    .push((item.name.clone(), model, item.matrix, blob));
            }
        }
        // The engine's order (`physics::gather_nodes`): stable by cell.
        let mut order: Vec<usize> = (0..level.solids.len()).collect();
        order.sort_by_key(|&i| level.solid_cells[i]);
        level.solids = order.iter().map(|&i| level.solids[i]).collect();
        level.solid_names = order
            .iter()
            .map(|&i| level.solid_names[i].clone())
            .collect();
        level.solid_cells = order.iter().map(|&i| level.solid_cells[i]).collect();
        level.triggers.sort_by_key(|t| t.2);
        Ok(level)
    }

    /// The per-cell parts a game loads (`physics::build_parts`, the
    /// bake's cell sizes), into `u16s` / `parts`.
    pub fn parts<'a>(
        &'a self,
        triggers: &'a [Solid],
        u16s: &'a mut Vec<u16>,
        parts: &'a mut Vec<CellPart<'a>>,
    ) -> &'a [CellPart<'a>] {
        let tc: Vec<u8> = self.triggers.iter().map(|t| t.2).collect();
        let n = physics::grids_size(&self.solids, &self.solid_cells, 0.0).unwrap_or(0);
        u16s.resize(n, 0);
        parts.resize(
            physics::part_count(&self.solid_cells, &tc),
            CellPart {
                cell: 0,
                base: 0,
                grid: None,
                trigger_base: 0,
                triggers: &[],
            },
        );
        physics::build_parts(
            &self.solids,
            &self.solid_cells,
            triggers,
            &tc,
            0.0,
            u16s,
            parts,
        )
        .unwrap_or(&[])
    }

    pub fn trigger_solids(&self) -> Vec<Solid> {
        self.triggers.iter().map(|t| t.1).collect()
    }

    /// The meshes with a baked blob, placed.
    pub fn instances(&self) -> Vec<(usize, MeshInstance<'_>)> {
        self.meshes
            .iter()
            .enumerate()
            .filter_map(|(i, (_, _, m, blob))| {
                let mesh = MeshCollider::parse(blob.as_ref()?).ok()?;
                Some((i, MeshInstance::new(mesh, *m)))
            })
            .collect()
    }
}

/// The model a `Mesh("models/x")` collider names, by entity path.
fn scene_mesh_model(scene: &Scene, name: &str) -> Option<String> {
    let mut found = None;
    scene.walk(|path, e| {
        if found.is_none()
            && let Some(c) = &e.collider
            && let trino_scene::ShapeDef::Mesh(m) = &c.shape
        {
            let full = scene.draw_name(path).unwrap_or_default();
            if full == name || name.ends_with(&format!("/{}", e.name)) || e.name == name {
                found = Some(m.clone());
            }
        }
    });
    found
}

fn scenes(root: &Path, files: &[&str]) -> Vec<PathBuf> {
    if files.is_empty() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(root.join("scenes"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.to_string_lossy().ends_with(".scene.ron"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        // (A part of a level collides in the level.)
        trino_scene::level::without_parts(v)
    } else {
        files.iter().map(|f| root.join(f)).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// The overlap volume of two boxes (0 when apart or touching).
fn overlap_volume(a: &trino_core::Aabb, b: &trino_core::Aabb) -> f32 {
    let d = |lo: f32, hi: f32| (hi - lo).max(0.0);
    d(a.min.x.max(b.min.x), a.max.x.min(b.max.x))
        * d(a.min.y.max(b.min.y), a.max.y.min(b.max.y))
        * d(a.min.z.max(b.min.z), a.max.z.min(b.max.z))
}

/// How deep two solids overlap when either is turned about Y: a separating-
/// axis test over both footprints' axes and the vertical span, the
/// shallowest axis (`None` when apart or touching). The bounds' volume
/// would call two boxes that only share a corner of their bounds overlapping.
fn turned_overlap(a: &Solid, b: &Solid) -> Option<f32> {
    /// A solid's footprint: its centre, two perpendicular unit axes and the
    /// halves along them.
    struct Foot {
        c: (f32, f32),
        axes: [(f32, f32); 2],
        half: [f32; 2],
    }
    let foot = |s: &Solid| {
        let c = s.aabb.center();
        if s.is_yawed() {
            let ((ax, az), (hu, hw)) = (s.yaw.axis(), s.yaw.half());
            Foot {
                c: (c.x, c.z),
                axes: [(ax, az), (-az, ax)],
                half: [hu, hw],
            }
        } else {
            let h = s.aabb.half();
            Foot {
                c: (c.x, c.z),
                axes: [(1.0, 0.0), (0.0, 1.0)],
                half: [h.x, h.z],
            }
        }
    };
    let (fa, fb) = (foot(a), foot(b));
    let mut depth = a.aabb.max.y.min(b.aabb.max.y) - a.aabb.min.y.max(b.aabb.min.y);
    for n in fa.axes.iter().chain(&fb.axes) {
        let dot = |v: &(f32, f32)| (n.0 * v.0 + n.1 * v.1).abs();
        let reach = |f: &Foot| dot(&f.axes[0]) * f.half[0] + dot(&f.axes[1]) * f.half[1];
        let d = (n.0 * (fb.c.0 - fa.c.0) + n.1 * (fb.c.1 - fa.c.1)).abs();
        depth = depth.min(reach(&fa) + reach(&fb) - d);
    }
    (depth > 0.0).then_some(depth)
}

/// The value of `--platform`.
fn platform(v: Option<&str>) -> Result<Target, String> {
    v.and_then(Target::parse)
        .ok_or_else(|| "--platform needs pc, n64, 3ds, web, n64_expanded or n3ds_new".into())
}

/// The entities whose collider is on the PC and not on one of `targets`
/// (left out there: `disabled`, or shown on the PC by a variant alone), each
/// with where it is missing.
fn missing_colliders(
    lib: &Library,
    scene: &Scene,
    targets: &[Target],
) -> Vec<(String, Vec<&'static str>)> {
    let names = |t: Target| {
        let items = resolve_for(scene, lib, 0.0, t).items.into_iter();
        items
            .filter(|i| i.collider.is_some())
            .map(|i| i.name)
            .collect::<Vec<_>>()
    };
    let pc = names(Target::Pc);
    let mut missing: Vec<(String, Vec<&'static str>)> = Vec::new();
    for &t in targets {
        let mut there = std::collections::BTreeMap::<String, usize>::new();
        for name in names(t) {
            *there.entry(name).or_default() += 1;
        }
        for name in &pc {
            match there.get_mut(name) {
                Some(n) if *n > 0 => *n -= 1,
                _ => match missing.iter_mut().find(|m| &m.0 == name) {
                    Some(m) if !m.1.contains(&t.label()) => m.1.push(t.label()),
                    Some(_) => {}
                    None => missing.push((name.clone(), vec![t.label()])),
                },
            }
        }
    }
    missing
}

/// The path's name in the report.
fn path_name(p: ColliderPath) -> &'static str {
    match p {
        ColliderPath::Box => "box",
        ColliderPath::Yawed(_) => "yawed",
        ColliderPath::OneWay => "one_way",
        ColliderPath::Wedge => "wedge",
        ColliderPath::Mesh => "mesh",
        ColliderPath::Trigger => "trigger",
        ColliderPath::Bounds(_) => "bounds",
    }
}

fn reason_name(r: BoundsReason) -> &'static str {
    match r {
        BoundsReason::Tilted => "tilted",
        BoundsReason::Sheared => "sheared",
        BoundsReason::Round => "round",
        BoundsReason::RampOffAxis => "ramp_off_axis",
    }
}

/// The turn the engine stores, in degrees, in the sense of `transform.rot.y`
/// (exact `atan2`: the core's is ~5e-3 off). A box looks the same every 90°,
/// so the stored turn is folded to ±45°: 60° is stored as -30°.
fn yaw_degrees(y: &physics::Yaw) -> f32 {
    let (ax, az) = y.axis();
    (-az).atan2(ax).to_degrees()
}

/// The angle a world matrix turns a box by about Y, as authored, in
/// (-180, 180] and the sense of `transform.rot.y`.
fn authored_degrees(m: &trino_core::Mat34) -> f32 {
    (-m.m[2][0]).atan2(m.m[0][0]).to_degrees()
}

/// A turn for people: the authored angle, and the stored one when folding
/// changed the box's angle (60° is stored as -30°: the same box).
fn turn_text(authored: f32, y: &physics::Yaw) -> String {
    let stored = yaw_degrees(y);
    // Equal modulo 360°, within the engine's own tolerance of a degree.
    let d = (authored - stored).rem_euclid(360.0);
    if d < 0.05 || d > 359.95 {
        format!("{authored:.1}°")
    } else {
        format!("{authored:.1}° (stored as {stored:.1}°: the same box, a box repeats every 90°)")
    }
}

fn check(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut only = None;
    let mut files = Vec::new();
    let mut it = args.iter().copied();
    while let Some(a) = it.next() {
        match a {
            "--json" => json = true,
            "--platform" => match platform(it.next()) {
                Ok(t) => only = Some(t),
                Err(e) => {
                    eprintln!("xtask: {e}\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            other if !other.starts_with("--") => files.push(other),
            _ => {}
        }
    }
    let shown = only.unwrap_or(Target::Pc);
    // Where a collider is looked for besides the PC.
    let lib = crate::scene::load_library(root);
    let built = trino_asset_pipeline::ship::built_platforms(root);
    let others: Vec<Target> = match only {
        Some(t) => vec![t],
        None => Target::EVERY
            .into_iter()
            .filter(|t| built.contains(&trino_asset_pipeline::Platform::of(*t)))
            .collect(),
    };
    let mut report = Vec::new();
    let mut failed = false;
    let layer_problems = match PhysicsSettings::load(root) {
        Ok(_) => Vec::new(),
        Err(e) => vec![e],
    };
    for e in &layer_problems {
        failed = true;
        if !json {
            eprintln!("error: {e}");
        }
    }
    for path in scenes(root, &files) {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let mut issues: Vec<(Severity, String)> = Vec::new();
        let scene = match Scene::load(&path) {
            Ok(s) => s,
            Err(e) => {
                failed = true;
                if !json {
                    eprintln!("error: {e}");
                }
                issues.push((Severity::Error, e));
                report.push(json!({ "scene": rel, "issues": issues_json(&issues) }));
                continue;
            }
        };
        let level = match Level::load(root, &lib, &scene, shown) {
            Ok(l) => l,
            Err(e) => {
                failed = true;
                if !json {
                    eprintln!("error: {rel}: {e}");
                }
                issues.push((Severity::Error, e));
                report.push(json!({ "scene": rel, "issues": issues_json(&issues) }));
                continue;
            }
        };
        for w in &level.warnings {
            let sev = if w.contains("collision layer") || w.contains("mesh collider") {
                Severity::Error
            } else {
                Severity::Warning
            };
            issues.push((sev, w.clone()));
        }
        for (name, on) in missing_colliders(&lib, &scene, &others) {
            issues.push((
                Severity::Warning,
                format!(
                    "`{name}`: its collider is on the PC and not on {}: the entity is left \
                     out there (a variant's `visible: Some(false)` keeps the collider, \
                     `disabled` does not)",
                    on.join(", ")
                ),
            ));
        }
        // Overlapping static solids (a ramp into a deck, a box inside a
        // wall: usually a typo in a size).
        for i in 0..level.solids.len() {
            for j in i + 1..level.solids.len() {
                let (a, b) = (&level.solids[i], &level.solids[j]);
                if a.layer & b.layer == 0 {
                    continue;
                }
                if a.is_yawed() || b.is_yawed() {
                    if let Some(d) = turned_overlap(a, b)
                        && d > 1e-3
                    {
                        issues.push((
                            Severity::Warning,
                            format!(
                                "solids `{}` and `{}` overlap ({d:.3} m deep, turned footprints)",
                                level.solid_names[i], level.solid_names[j]
                            ),
                        ));
                    }
                    continue;
                }
                let v = overlap_volume(&a.aabb, &b.aabb);
                if v > 1e-3 {
                    issues.push((
                        Severity::Warning,
                        format!(
                            "solids `{}` and `{}` overlap ({v:.3} m³)",
                            level.solid_names[i], level.solid_names[j]
                        ),
                    ));
                }
            }
        }
        for (name, model, _, blob) in &level.meshes {
            match blob {
                None => issues.push((
                    Severity::Error,
                    format!(
                        "{name}: mesh collider `{model}` has no baked collision (add \
                         `collision = \"visual\"`, `\"auto-hull\"` or a file to \
                         [models.{}] in the manifest)",
                        model.trim_start_matches("models/")
                    ),
                )),
                Some(b) => {
                    if let Err(e) = MeshCollider::parse(b) {
                        issues.push((Severity::Error, format!("{name}: bad TCOL: {e:?}")));
                    }
                }
            }
        }
        for (name, _, _) in &level.triggers {
            let leaf = name.rsplit('/').next().unwrap_or(name);
            if leaf.is_empty() || leaf.starts_with("Entity") {
                issues.push((
                    Severity::Error,
                    format!(
                        "trigger `{name}` has no name of its own: game code finds triggers \
                         by name or tag"
                    ),
                ));
            }
        }
        // The path each collider takes (ADR 0035 §24).
        for (name, path, authored) in &level.paths {
            match path {
                ColliderPath::Bounds(why @ (BoundsReason::Tilted | BoundsReason::Sheared)) => {
                    issues.push((
                        Severity::Warning,
                        format!(
                            "collider `{name}` is {} and collides as its bounding box: use a \
                             Ramp or a Mesh collider",
                            reason_name(*why)
                        ),
                    ));
                }
                ColliderPath::Bounds(BoundsReason::RampOffAxis) => issues.push((
                    Severity::Warning,
                    format!(
                        "ramp `{name}` is turned off the world axes: its slope goes to the \
                         nearest axis and it collides as its bounding box"
                    ),
                )),
                ColliderPath::Yawed(y) => {
                    let is_trigger = level.triggers.iter().any(|t| &t.0 == name);
                    issues.push((
                        Severity::Info,
                        format!(
                            "`{name}` is turned {} about Y: exact in rays, casts, overlaps \
                             and triggers{}",
                            turn_text(*authored, y),
                            if is_trigger {
                                ""
                            } else {
                                "; the engine's CharacterController meets its bounds"
                            }
                        ),
                    ));
                }
                _ => {}
            }
        }
        // Ramps nobody here can walk.
        for (i, s) in level.solids.iter().enumerate() {
            if let SurfaceKind::Ramp(_) = s.kind {
                let surf: Surface<f32> = s.into();
                let steepest_allowed = level
                    .characters
                    .iter()
                    .map(|c| c.2.max_slope_deg)
                    .fold(Character::DEFAULT.max_slope_deg, f32::max);
                let n = surf.normal();
                let deg = n.y.clamp(-1.0, 1.0).acos().to_degrees();
                if deg > steepest_allowed + 0.01 {
                    issues.push((
                        Severity::Info,
                        format!(
                            "ramp `{}` is {deg:.1}°: steeper than any character's limit \
                             ({steepest_allowed:.0}°), so it is a wall and a slide",
                            level.solid_names[i]
                        ),
                    ));
                }
            }
        }
        // Budgets.
        let tris: usize = level
            .meshes
            .iter()
            .filter_map(|m| m.3.as_ref())
            .filter_map(|b| MeshCollider::parse(b).ok())
            .map(|m| m.triangle_count())
            .sum();
        let mut budgets = Vec::new();
        for (target, caps) in [
            ("n64", trino_core::Caps::N64),
            ("3ds", trino_core::Caps::N3DS),
            ("pc", trino_core::Caps::PC),
            ("web", trino_core::Caps::WEB),
        ] {
            let of = trino_asset_pipeline::Platform::of(shown).key();
            if only.is_some() && target != of {
                continue;
            }
            let over = tris as u32 > caps.max_collision_tris;
            if over {
                issues.push((
                    Severity::Error,
                    format!(
                        "{tris} collision triangles: over the {target} budget of {} \
                         (simplify the collision meshes or use auto-hull)",
                        caps.max_collision_tris
                    ),
                ));
            }
            budgets.push(json!({
                "platform": target,
                "collision_tris": tris,
                "max_collision_tris": caps.max_collision_tris,
                "fits": !over,
            }));
        }
        let trig = level.trigger_solids();
        let (mut u16s, mut parts) = (Vec::new(), Vec::new());
        let parts = level.parts(&trig, &mut u16s, &mut parts);
        let mesh_records: Vec<(u8, u32)> = level.mesh_cells.iter().map(|&c| (c, 0)).collect();
        let section =
            (!parts.is_empty()).then(|| physics::section_bytes(parts, mesh_records.len()));
        let grid_cells: usize = parts
            .iter()
            .filter_map(|p| p.grid)
            .map(|g| g.raw().5.len() - 1)
            .sum();
        let grid_refs: usize = parts
            .iter()
            .filter_map(|p| p.grid)
            .map(|g| g.raw().6.len())
            .sum();
        let grid = (!level.solids.is_empty()).then_some((grid_cells, grid_refs));
        let cells_json: Vec<serde_json::Value> = parts
            .iter()
            .map(|p| {
                let meshes = level.mesh_cells.iter().filter(|&&c| c == p.cell).count();
                json!({
                    "cell": if p.cell == NO_CELL { serde_json::Value::Null } else { json!(p.cell) },
                    "solids": p.solids().len(),
                    "triggers": p.triggers.len(),
                    "meshes": meshes,
                    "first_index": p.base,
                    "grid": p.grid.map(|g| {
                        let (_, _, cell, nx, nz, st, rf) = g.raw();
                        json!({ "cell_size": cell, "nx": nx, "nz": nz, "refs": rf.len(), "bytes": (st.len() + rf.len()) * 2 })
                    }),
                })
            })
            .collect();
        let count =
            |k: fn(&SurfaceKind) -> bool| level.solids.iter().filter(|s| k(&s.kind)).count();
        let boxes = count(|k| *k == SurfaceKind::Solid);
        let one_way = count(|k| *k == SurfaceKind::OneWay);
        let ramps = count(|k| matches!(k, SurfaceKind::Ramp(_)));
        let mut path_counts = std::collections::BTreeMap::<&str, usize>::new();
        for (_, p, _) in &level.paths {
            *path_counts.entry(path_name(*p)).or_default() += 1;
        }
        failed |= issues.iter().any(|(s, _)| *s == Severity::Error);
        if !json {
            println!(
                "{rel}: {boxes} solid(s), {one_way} one-way, {ramps} ramp(s), {} mesh collider(s) \
                 ({tris} triangles), {} trigger(s), {} character(s){}",
                level.meshes.len(),
                level.triggers.len(),
                level.characters.len(),
                grid.map_or(String::new(), |(c, r)| format!(
                    "; {} cell part(s), grids {c} cells, {r} refs; baked section {} B",
                    parts.len(),
                    section.unwrap_or(0)
                ))
            );
            if !path_counts.is_empty() {
                let counts: Vec<String> = path_counts
                    .iter()
                    .map(|(k, n)| format!("{k} {n}"))
                    .collect();
                println!("  paths: {}", counts.join(", "));
            }
            for (name, p, authored) in &level.paths {
                match p {
                    ColliderPath::Yawed(y) => {
                        println!("  yawed: `{name}` {}", turn_text(*authored, y));
                    }
                    ColliderPath::Bounds(why) => {
                        println!("  bounds: `{name}` ({})", reason_name(*why));
                    }
                    _ => {}
                }
            }
            for (sev, msg) in &issues {
                println!("  {}: {msg}", sev.label());
            }
        }
        report.push(json!({
            "scene": rel,
            "platform": shown.key(),
            "solids": boxes,
            "one_way": one_way,
            "ramps": ramps,
            "meshes": level.meshes.iter().map(|(n, m, _, b)| json!({
                "entity": n,
                "model": m,
                "triangles": b.as_ref().and_then(|b| MeshCollider::parse(b).ok()).map(|m| m.triangle_count()),
            })).collect::<Vec<_>>(),
            "triggers": level.triggers.iter().map(|(n, _, _)| n.clone()).collect::<Vec<_>>(),
            "characters": level.characters.iter().map(|(n, at, c)| json!({
                "entity": n,
                "at": [at.x, at.y, at.z],
                "radius": c.radius,
                "height": c.height,
                "max_slope_deg": c.max_slope_deg,
                "step_height": c.step_height,
            })).collect::<Vec<_>>(),
            "paths": path_counts,
            "colliders": level.paths.iter().map(|(n, p, authored)| {
                let mut c = json!({ "entity": n, "path": path_name(*p) });
                match p {
                    ColliderPath::Yawed(y) => {
                        // The angle as authored, and the one the engine stores
                        // (a box repeats every 90°, so it folds to ±45°).
                        c["yaw_deg"] = json!(authored);
                        c["yaw_stored_deg"] = json!(yaw_degrees(y));
                    }
                    ColliderPath::Bounds(why) => c["reason"] = json!(reason_name(*why)),
                    _ => {}
                }
                c
            }).collect::<Vec<_>>(),
            "grid": grid.map(|(c, r)| json!({ "cells": c, "refs": r, "bytes": u16s.len() * 2 })),
            "cells": cells_json,
            "section_bytes": section,
            "budget": budgets,
            "issues": issues_json(&issues),
        }));
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": !failed,
                "layers": layer_problems,
                "scenes": report,
            }))
            .unwrap()
        );
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn issues_json(issues: &[(Severity, String)]) -> Vec<serde_json::Value> {
    issues
        .iter()
        .map(|(s, m)| json!({ "level": s.label(), "message": m }))
        .collect()
}

fn vec3(s: &str) -> Result<Vec3, String> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>().map_err(|e| format!("`{s}`: {e}")))
        .collect::<Result<_, _>>()?;
    match v.as_slice() {
        [x, y, z] => Ok(Vec3::new(*x, *y, *z)),
        _ => Err(format!("`{s}`: expected x,y,z")),
    }
}

fn cast_shape(s: &str) -> Result<CastShape, String> {
    let (kind, rest) = s
        .split_once(':')
        .ok_or(format!("`{s}`: expected kind:params"))?;
    let nums: Vec<f32> = rest
        .split(',')
        .map(|p| p.trim().parse::<f32>().map_err(|e| format!("`{s}`: {e}")))
        .collect::<Result<_, _>>()?;
    match (kind, nums.as_slice()) {
        ("sphere", [r]) => Ok(CastShape::Sphere { radius: *r }),
        ("capsule", [r, h]) => Ok(CastShape::Capsule {
            radius: *r,
            height: *h,
        }),
        ("box", [x, y, z]) => Ok(CastShape::Box {
            half: Vec3::new(*x, *y, *z),
        }),
        _ => Err(format!(
            "`{s}`: expected sphere:r, capsule:r,h or box:hx,hy,hz"
        )),
    }
}

fn query(root: &Path, args: &[&str]) -> ExitCode {
    match query_inner(root, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn query_inner(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut json = false;
    let mut file = None;
    let mut ray = None;
    let mut cast = None;
    let mut overlap = None;
    let mut penetration = None;
    let mut drop = None;
    let mut max = 100.0f32;
    let mut mask = LAYER_ALL;
    let mut cells = u64::MAX;
    let mut fixed = false;
    let mut character = Character::DEFAULT;
    let mut target = Target::Pc;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut next = || it.next().copied().ok_or(format!("`{a}` needs a value"));
        match *a {
            "--json" => json = true,
            "--fixed" => fixed = true,
            "--platform" => target = platform(Some(next()?))?,
            "--cells" => {
                let v = next()?;
                cells = if let Some(h) = v.strip_prefix("0x") {
                    u64::from_str_radix(h, 16)
                } else if let Some(b) = v.strip_prefix("0b") {
                    u64::from_str_radix(b, 2)
                } else {
                    v.parse()
                }
                .map_err(|e| format!("--cells: {e}"))?;
            }
            "--ray" => ray = Some((vec3(next()?)?, vec3(next()?)?)),
            "--cast" => cast = Some((cast_shape(next()?)?, vec3(next()?)?, vec3(next()?)?)),
            "--overlap" => overlap = Some((vec3(next()?)?, vec3(next()?)?)),
            "--penetration" => penetration = Some((cast_shape(next()?)?, vec3(next()?)?)),
            "--drop" => drop = Some(vec3(next()?)?),
            "--max" => max = next()?.parse().map_err(|e| format!("--max: {e}"))?,
            "--mask" => {
                let v = next()?;
                mask = if let Some(h) = v.strip_prefix("0x") {
                    u16::from_str_radix(h, 16)
                } else {
                    v.parse()
                }
                .map_err(|e| format!("--mask: {e}"))?;
            }
            "--character" => {
                let v: Vec<f32> = next()?
                    .split(',')
                    .map(|p| {
                        p.trim()
                            .parse::<f32>()
                            .map_err(|e| format!("--character: {e}"))
                    })
                    .collect::<Result<_, _>>()?;
                let [r, h, slope, step] = v.as_slice() else {
                    return Err("--character needs radius,height,max_slope_deg,step_height".into());
                };
                character = Character {
                    radius: *r,
                    height: *h,
                    max_slope_deg: *slope,
                    step_height: *step,
                };
            }
            other if file.is_none() && !other.starts_with("--") => file = Some(other),
            other => return Err(format!("unexpected `{other}`")),
        }
    }
    let file = file.ok_or("which scene?")?;
    let scene = Scene::load(&root.join(file))?;
    let lib = crate::scene::load_library(root);
    let level = Level::load(root, &lib, &scene, target)?;
    let trig = level.trigger_solids();
    let (mut u16s, mut parts) = (Vec::new(), Vec::new());
    let parts = level.parts(&trig, &mut u16s, &mut parts);
    let mut world = CellWorld::new(parts, &[], &[]).ok_or("the scene's cells don't fit")?;
    world.set_loaded(cells);
    let live = |cell: u8| cell == NO_CELL || (cell < 64 && cells & (1 << cell) != 0);
    let instances: Vec<(usize, MeshInstance<'_>)> = level
        .instances()
        .into_iter()
        .filter(|(i, _)| live(level.mesh_cells[*i]))
        .collect();
    let name_of = |i: usize| level.solid_names.get(i).cloned().unwrap_or_default();
    let kind_of = |i: usize| match level.solids.get(i).map(|s| s.kind) {
        Some(SurfaceKind::Solid) if level.solids[i].is_yawed() => "yawed",
        Some(SurfaceKind::Solid) => "solid",
        Some(SurfaceKind::OneWay) => "one_way",
        Some(SurfaceKind::Ramp(_)) => "ramp",
        None => "",
    };
    let out = if let Some((origin, dir)) = ray {
        let dir = dir.normalized();
        let solid = world.raycast(origin, dir, max, mask);
        let mut best = solid.map(|h| {
            json!({
                "t": h.t, "entity": name_of(h.index), "kind": kind_of(h.index),
                "normal": [h.normal.x, h.normal.y, h.normal.z],
            })
        });
        let mut best_t = solid.map_or(max, |h| h.t);
        for (mi, inst) in &instances {
            if let Some(h) = inst.raycast(origin, dir, best_t)
                && h.t < best_t
            {
                best_t = h.t;
                best = Some(json!({
                    "t": h.t, "entity": level.meshes[*mi].0, "kind": "mesh", "triangle": h.tri,
                    "normal": [h.normal.x, h.normal.y, h.normal.z],
                }));
            }
        }
        if let Some(b) = best.as_mut() {
            let p = origin + dir * best_t;
            b["point"] = json!([p.x, p.y, p.z]);
        }
        json!({ "query": "ray", "origin": [origin.x, origin.y, origin.z], "dir": [dir.x, dir.y, dir.z], "hit": best })
    } else if let Some((shape, from, to)) = cast {
        let solid = world.shape_cast(shape, from, to, mask);
        let mut hit = solid.map(|h| {
            json!({
                "t": h.t, "fraction": h.fraction, "entity": name_of(h.index), "kind": kind_of(h.index),
                "normal": [h.normal.x, h.normal.y, h.normal.z], "inside": h.inside,
            })
        });
        let mut best_t = solid.map_or(f32::INFINITY, |h| h.t);
        for (mi, inst) in &instances {
            if inst.layer & mask == 0 {
                continue;
            }
            if let Some(h) = inst.shape_cast(shape, from, to)
                && h.t < best_t
            {
                best_t = h.t;
                hit = Some(json!({
                    "t": h.t, "fraction": h.fraction, "entity": level.meshes[*mi].0, "kind": "mesh",
                    "triangle": h.index, "normal": [h.normal.x, h.normal.y, h.normal.z], "inside": h.inside,
                }));
            }
        }
        if let Some(h) = hit.as_mut() {
            let d = to - from;
            let p = from + d * h["fraction"].as_f64().unwrap_or(0.0) as f32;
            h["center"] = json!([p.x, p.y, p.z]);
        }
        json!({ "query": "cast", "shape": format!("{shape:?}"), "hit": hit })
    } else if let Some((c, h)) = overlap {
        let q = trino_core::Aabb::from_center_half(c, h);
        let mut ids = vec![0u16; level.solids.len().max(1)];
        let n = world.overlap_aabb(&q, mask, &mut ids);
        let triggers: Vec<String> = level
            .triggers
            .iter()
            .filter(|(_, t, c)| live(*c) && t.layer & mask != 0 && t.overlaps_aabb(&q))
            .map(|(n, _, _)| n.clone())
            .collect();
        let meshes: Vec<serde_json::Value> = instances
            .iter()
            .filter_map(|(mi, inst)| {
                let k = inst.overlap_shape(CastShape::Box { half: h }, c, &mut [0u32; 1]);
                (k > 0).then(|| json!({ "entity": level.meshes[*mi].0, "triangles": k }))
            })
            .collect();
        json!({
            "query": "overlap",
            "solids": ids[..n].iter().map(|&i| name_of(i as usize)).collect::<Vec<_>>(),
            "triggers": triggers,
            "meshes": meshes,
        })
    } else if let Some((shape, c)) = penetration {
        // Every solid the shape overlaps (statics, then their grids' order)
        // and the deepest mesh triangle: move by `normal * depth` to touch.
        let zero = Penetration {
            index: 0,
            normal: Vec3::ZERO,
            depth: 0.0,
        };
        let mut found = vec![zero; level.solids.len().max(1)];
        let total = world.penetration(shape, c, mask, &mut found);
        let mut contacts: Vec<serde_json::Value> = Vec::new();
        let mut deepest: Option<serde_json::Value> = None;
        let mut best = 0.0f32;
        for p in &found[..total.min(found.len())] {
            let v = json!({
                "entity": name_of(p.index), "kind": kind_of(p.index),
                "normal": [p.normal.x, p.normal.y, p.normal.z], "depth": p.depth,
            });
            if deepest.is_none() || p.depth > best {
                best = p.depth;
                deepest = Some(v.clone());
            }
            contacts.push(v);
        }
        for (mi, m) in instances.iter().filter(|(_, m)| m.layer & mask != 0) {
            if let Some(p) = m.penetration(shape, c) {
                let v = json!({
                    "entity": level.meshes[*mi].0, "kind": "mesh", "triangle": p.index,
                    "normal": [p.normal.x, p.normal.y, p.normal.z], "depth": p.depth,
                });
                if deepest.is_none() || p.depth > best {
                    best = p.depth;
                    deepest = Some(v.clone());
                }
                contacts.push(v);
            }
        }
        json!({
            "query": "penetration",
            "shape": format!("{shape:?}"),
            "contacts": contacts,
            "deepest": deepest,
        })
    } else if let Some(at) = drop {
        // A character dropped at `at` (its feet) settles for up to 4 s.
        let cfg = character.config(25.0, 30.0);
        let mut c = CharacterController::new(cfg, V3::new(at.x, at.y + cfg.half.y, at.z));
        c.cfg.mask = mask;
        if fixed {
            return drop_fixed(&level, &world, &instances, cfg, at, mask, json);
        }
        let meshes: Vec<&dyn MeshQuery<f32>> = instances
            .iter()
            .map(|(_, m)| m as &dyn MeshQuery<f32>)
            .collect();
        let mut rep = None;
        for _ in 0..240 {
            let r = c.step_in(1.0 / 60.0, &world, &meshes);
            rep = Some(r);
            if c.on_ground && c.vel.y == 0.0 && r.on_ground {
                break;
            }
        }
        let rep = rep.unwrap();
        let feet = Vec3::new(c.pos.x, c.pos.y - cfg.half.y, c.pos.z);
        json!({
            "query": "drop",
            "feet": [feet.x, feet.y, feet.z],
            "on_ground": c.on_ground,
            "sliding": rep.sliding,
            "ground": match (rep.standing_on, rep.mesh_ground) {
                (Some(i), _) => json!({ "entity": name_of(i), "kind": kind_of(i) }),
                (None, Some((m, t))) => json!({ "entity": level.meshes[instances[m].0].0, "kind": "mesh", "triangle": t }),
                _ => serde_json::Value::Null,
            },
            "normal": [c.ground_normal.x, c.ground_normal.y, c.ground_normal.z],
        })
    } else {
        return Err("give --ray, --cast, --overlap, --penetration or --drop".into());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("{}", human(&out));
    }
    Ok(())
}

/// `--drop --fixed`: the same drop on `CharacterController<Fx>`, the loaded
/// cells' solids as fixed-point surfaces and the meshes as `FxMesh`es.
fn drop_fixed(
    level: &Level,
    world: &CellWorld,
    instances: &[(usize, MeshInstance<'_>)],
    cfg: trino_core::physics::ControllerConfig<f32>,
    at: Vec3,
    mask: u16,
    json: bool,
) -> Result<(), String> {
    let fx = |v: V3<f32>| V3::new(Fx::from_f32(v.x), Fx::from_f32(v.y), Fx::from_f32(v.z));
    let mut ids = vec![0u16; level.solids.len().max(1)];
    let all = trino_core::Aabb::new(Vec3::ONE * -1.0e6, Vec3::ONE * 1.0e6);
    let n = world.overlap_bounds(&all, mask, &mut ids);
    let surfaces: Vec<Surface<Fx>> = ids[..n]
        .iter()
        .map(|&i| {
            let s = world.solid(i as usize).expect("loaded");
            Surface {
                aabb: Box3::from_aabb(&s.aabb),
                layer: s.layer,
                kind: s.kind,
            }
        })
        .collect();
    let mut bufs: Vec<(Vec<FxTri>, Vec<FxNode>)> = instances
        .iter()
        .map(|(_, m)| {
            let (t, n) = FxMesh::size(m);
            (vec![FxTri::default(); t], vec![FxNode::default(); n])
        })
        .collect();
    let meshes: Vec<FxMesh> = instances
        .iter()
        .zip(bufs.iter_mut())
        .map(|((_, m), (t, n))| FxMesh::build(m, t, n).expect("sized"))
        .collect();
    let dyn_meshes: Vec<&dyn MeshQuery<Fx>> =
        meshes.iter().map(|m| m as &dyn MeshQuery<Fx>).collect();
    let fcfg = trino_core::physics::ControllerConfig {
        half: fx(cfg.half),
        gravity: Fx::from_f32(cfg.gravity),
        max_fall: Fx::from_f32(cfg.max_fall),
        substep_hz: Fx::from_f32(cfg.substep_hz),
        max_substeps: cfg.max_substeps,
        step_height: Fx::from_f32(cfg.step_height),
        snap_down: Fx::from_f32(cfg.snap_down),
        max_slope_tan: Fx::from_f32(cfg.max_slope_tan),
        min_normal_y: cfg.min_normal_y,
        coyote_time: Fx::ZERO,
        jump_buffer: Fx::ZERO,
        mask,
    };
    let mut c = CharacterController::new(fcfg, fx(V3::new(at.x, at.y + cfg.half.y, at.z)));
    let mut rep = None;
    for _ in 0..240 {
        let r = c.step(Fx::from_f32(1.0 / 60.0), &surfaces, &dyn_meshes);
        rep = Some(r);
        if c.on_ground && c.vel.y == Fx::ZERO && r.on_ground {
            break;
        }
    }
    let rep = rep.unwrap();
    let p = c.pos.to_f32();
    let feet = [p.x, p.y - cfg.half.y, p.z];
    let out = json!({
        "query": "drop",
        "fixed_point": true,
        "feet": feet,
        "feet_bits": [c.pos.x.0, (c.pos.y - fcfg.half.y).0, c.pos.z.0],
        "on_ground": c.on_ground,
        "sliding": rep.sliding,
        "ground": match (rep.standing_on, rep.mesh_ground) {
            (Some(i), _) => json!({ "entity": level.solid_names[ids[i] as usize], "kind": "solid" }),
            (None, Some((m, t))) => json!({ "entity": level.meshes[instances[m].0].0, "kind": "mesh", "triangle": t }),
            _ => serde_json::Value::Null,
        },
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("{} (fixed point)", human(&out));
    }
    Ok(())
}

fn human(v: &serde_json::Value) -> String {
    let q = v["query"].as_str().unwrap_or("");
    match q {
        "ray" | "cast" => match &v["hit"] {
            serde_json::Value::Null => format!("{q}: no hit"),
            h => format!(
                "{q}: hit `{}` ({}) at t = {:.3}{}, normal {}",
                h["entity"].as_str().unwrap_or(""),
                h["kind"].as_str().unwrap_or(""),
                h["t"].as_f64().unwrap_or(0.0),
                h.get("point")
                    .map(|p| format!(", point {p}"))
                    .unwrap_or_default(),
                h["normal"]
            ),
        },
        "overlap" => format!("overlap: solids {} triggers {}", v["solids"], v["triggers"]),
        "penetration" => match &v["deepest"] {
            serde_json::Value::Null => "penetration: none".to_string(),
            d => format!(
                "penetration: {} contact(s), deepest `{}` ({}) {:.3} m along {}",
                v["contacts"].as_array().map_or(0, Vec::len),
                d["entity"].as_str().unwrap_or(""),
                d["kind"].as_str().unwrap_or(""),
                d["depth"].as_f64().unwrap_or(0.0),
                d["normal"]
            ),
        },
        "drop" => format!(
            "drop: feet at {}, {}, on {}",
            v["feet"],
            if v["on_ground"].as_bool() == Some(true) {
                "grounded"
            } else if v["sliding"].as_bool() == Some(true) {
                "sliding"
            } else {
                "in the air"
            },
            v["ground"]
        ),
        _ => v.to_string(),
    }
}

fn layers(root: &Path, args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|a| *a != "--json").collect();
    let mut s = match PhysicsSettings::load(root) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let changed = match args.as_slice() {
        [] => false,
        ["add", name] => {
            if s.layers.iter().any(|l| l == name) {
                eprintln!("xtask: layer `{name}` exists");
                return ExitCode::FAILURE;
            }
            s.layers.push(name.to_string());
            true
        }
        ["remove", name] => {
            let Some(i) = s.layers.iter().position(|l| l == name) else {
                eprintln!("xtask: no layer `{name}`");
                return ExitCode::FAILURE;
            };
            s.layers.remove(i);
            s.ignore.retain(|(a, b)| a != name && b != name);
            true
        }
        ["set", a, b, on @ ("on" | "off")] => {
            for n in [a, b] {
                if !s.layers.iter().any(|l| l == n) {
                    eprintln!("xtask: no layer `{n}`");
                    return ExitCode::FAILURE;
                }
            }
            s.set_collide(a, b, *on == "on");
            true
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let problems = s.problems();
    if !problems.is_empty() {
        eprintln!("xtask: {}", problems.join("; "));
        return ExitCode::FAILURE;
    }
    if changed && let Err(e) = s.save(root) {
        eprintln!("xtask: {e}");
        return ExitCode::FAILURE;
    }
    let masks = s.masks();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "file": trino_scene::physics::PHYSICS_FILE,
                "layers": s.layers.iter().zip(&masks).enumerate().map(|(i, (l, m))| json!({
                    "name": l, "bit": 1u32 << i, "mask": m,
                    "collides_with": s.layers.iter().filter(|o| s.collide(l, o)).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "ignore": s.ignore,
            }))
            .unwrap()
        );
    } else {
        for (i, (l, m)) in s.layers.iter().zip(&masks).enumerate() {
            let with: Vec<&str> = s
                .layers
                .iter()
                .filter(|o| s.collide(l, o))
                .map(String::as_str)
                .collect();
            println!(
                "{i:>2} {l:<12} mask {m:#06x}  collides with {}",
                with.join(", ")
            );
        }
    }
    ExitCode::SUCCESS
}
