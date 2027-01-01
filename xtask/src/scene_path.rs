//! `cargo xtask scene path <scene.ron> <entity> [--key k] [--step m] [--within entity]`: the
//! points of a path an entity's `props` hold (issue #338, ADR 0108), placed in the world and
//! sampled by the engine's own [`trino_core::path::Path`], for a tool that is not the engine.
//! `tools/blender/ground_tools.py` builds a road on it (issue #375, ADR 0131).
//!
//! The points are placed as the editor places them: at the entity, in metres along its axes
//! unless the gizmo is `scaled`, from the gizmo's `offset`. Straight or smooth, open or closed,
//! come from `assets/props.schema.ron`; `--smooth` and `--closed` say so without a schema.
//! `--within` gives the samples in another entity's own space (the ground's, when it does not
//! stand at the origin). `--json` prints one object on stdout and nothing else.

use std::path::Path;
use std::process::ExitCode;

use trino_core::path::{Path as Route, PathShape};
use trino_core::{Mat34, Vec3};
use trino_scene::schema::PropGizmo;
use trino_scene::{DrawItem, PropField, PropValue, Resolved, Scene, Target, resolve_for};

pub const USAGE: &str = "cargo xtask scene path <scene.ron> <entity> [--key k] [--step m] [--within entity] \
[--platform pc|n64|3ds|web] [--smooth] [--closed] [--json]";

/// No path is sampled finer than this many places.
const MOST: usize = 100_000;

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    match work(root, args) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Asked<'a> {
    scene: &'a str,
    entity: &'a str,
    key: Option<&'a str>,
    within: Option<&'a str>,
    step: f32,
    target: Target,
    smooth: bool,
    closed: bool,
    json: bool,
}

fn asked<'a>(args: &[&'a str]) -> Result<Asked<'a>, String> {
    let (mut files, mut key, mut within) = (Vec::new(), None, None);
    let (mut step, mut target) = (0.5_f32, Target::Pc);
    let (mut smooth, mut closed, mut json) = (false, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .copied()
                .ok_or(format!("{a} needs a value\nusage: {USAGE}"))
        };
        match *a {
            "--key" => key = Some(value()?),
            "--within" => within = Some(value()?),
            "--step" => {
                let v = value()?;
                step = v
                    .parse()
                    .ok()
                    .filter(|s: &f32| s.is_finite() && *s > 0.0)
                    .ok_or(format!("--step needs metres above 0, not `{v}`"))?;
            }
            "--platform" => {
                let v = value()?;
                target = Target::parse(v).ok_or(format!("--platform: `{v}` is no platform"))?;
            }
            "--smooth" => smooth = true,
            "--closed" => closed = true,
            "--json" => json = true,
            other if !other.starts_with("--") && files.len() < 2 => files.push(other),
            other => return Err(format!("unexpected `{other}`\nusage: {USAGE}")),
        }
    }
    let [scene, entity] = files[..] else {
        return Err(format!("usage: {USAGE}"));
    };
    Ok(Asked {
        scene,
        entity,
        key,
        within,
        step,
        target,
        smooth,
        closed,
        json,
    })
}

fn entity<'a>(resolved: &'a Resolved, name: &str) -> Result<&'a DrawItem, String> {
    let mut found = resolved.items.iter().filter(|i| i.name == name);
    match (found.next(), found.next()) {
        (Some(item), None) => Ok(item),
        (Some(_), Some(_)) => Err(format!("several entities are named `{name}`")),
        (None, _) => Err(format!(
            "no entity `{name}` (a name path such as `street/lane`; a hidden one is not there)"
        )),
    }
}

/// A list of points an entity's blocks hold.
struct Found<'a> {
    /// `kind.key`, as messages name it.
    label: String,
    key: &'a str,
    points: &'a [[f32; 3]],
    block: &'a [PropField],
    gizmo: Option<&'a PropGizmo>,
}

fn is_path(g: Option<&PropGizmo>) -> bool {
    g.is_some_and(|g| g.shape == trino_scene::schema::GizmoShape::Path)
}

fn field<'a>(
    lib: &'a trino_scene::Library,
    item: &'a DrawItem,
    key: Option<&str>,
) -> Result<Found<'a>, String> {
    let mut all: Vec<Found> = Vec::new();
    for block in item.blocks() {
        let kind = lib.props_schema.as_ref().and_then(|s| s.kind(&block.kind));
        for f in &block.fields {
            let PropValue::Vec3s(points) = &f.value else {
                continue;
            };
            if key.is_some_and(|k| k != f.key) {
                continue;
            }
            all.push(Found {
                label: format!("{}.{}", block.kind, f.key),
                key: &f.key,
                points,
                block: &block.fields,
                gizmo: kind
                    .and_then(|k| k.field(&f.key))
                    .and_then(|f| f.gizmo.as_ref()),
            });
        }
    }
    // Among several, the ones the schema draws as paths.
    if all.len() > 1 && all.iter().any(|f| is_path(f.gizmo)) {
        all.retain(|f| is_path(f.gizmo));
    }
    if all.len() > 1 {
        let names: Vec<_> = all.iter().map(|f| f.label.as_str()).collect();
        return Err(format!(
            "`{}` has several lists of points ({}): say which with --key, or give the entity one",
            item.name,
            names.join(", ")
        ));
    }
    all.pop().ok_or_else(|| match key {
        Some(k) => format!("`{}` has no list of points `{k}` (a Vec3s)", item.name),
        None => format!(
            "`{}` has no list of points (a Vec3s in its props)",
            item.name
        ),
    })
}

/// The space the points are in: the editor's (`tools/prop_gizmo.rs`).
fn space(gizmo: Option<&PropGizmo>, block: &[PropField], entity: &Mat34) -> Mat34 {
    let mut m = *entity;
    if !gizmo.is_some_and(|g| g.scaled) {
        for k in 0..3 {
            let len = trino_core::math3d::sqrt((0..3).map(|i| m.m[i][k] * m.m[i][k]).sum());
            if len > 0.0 {
                for row in &mut m.m {
                    row[k] /= len;
                }
            }
        }
    }
    let offset = gizmo
        .and_then(|g| g.offset.as_ref())
        .and_then(|key| block.iter().find(|f| f.key == *key));
    let offset = match offset.map(|f| &f.value) {
        Some(PropValue::Vec3(p)) => Vec3::new(p[0], p[1], p[2]),
        _ => Vec3::ZERO,
    };
    let from = m.transform_point(offset);
    for (row, v) in m.m.iter_mut().zip([from.x, from.y, from.z]) {
        row[3] = v;
    }
    m
}

/// Places every `step` metres at most, each segment in equal parts, so a point of the path
/// (a corner) is always one of them. A closed path does not repeat its first place.
fn sample(path: &Route<&[Vec3]>, step: f32) -> Result<Vec<Vec3>, String> {
    let (mut out, mut before): (Vec<Vec3>, f32) = (Vec::new(), 0.0);
    let push = |out: &mut Vec<Vec3>, p: Vec3| {
        let d = out.last().map(|q| p - *q);
        if d.is_none_or(|d| d.dot(d) > 1e-10) {
            out.push(p);
        }
    };
    for segment in 0..path.segments() {
        let len = path.segment_length(segment);
        // A hair over a whole number of steps is that number: the core's sine makes a turned
        // 4 m segment 4.000001 m.
        let n = (len / step * (1.0 - 1e-5)).ceil().max(1.0);
        if !n.is_finite() || out.len() as f32 + n > MOST as f32 {
            return Err(format!(
                "the path is over {MOST} places at --step {step}: take a longer step"
            ));
        }
        for k in 0..n as usize {
            if let Some(at) = path.at_distance(before + len * k as f32 / n) {
                push(&mut out, at.position);
            }
        }
        before += len;
    }
    if !path.closed
        && let Some(end) = path.point(path.segments().saturating_sub(1), 1.0)
    {
        push(&mut out, end);
    }
    Ok(out)
}

/// To 0.1 mm, so that the text does not carry the noise of an `f32` written as an `f64`.
fn rounded(v: f32) -> f64 {
    (f64::from(v) * 1e4).round() / 1e4 + 0.0
}

fn list(points: &[Vec3]) -> Vec<[f64; 3]> {
    points
        .iter()
        .map(|p| [rounded(p.x), rounded(p.y), rounded(p.z)])
        .collect()
}

fn work(root: &Path, args: &[&str]) -> Result<String, String> {
    let a = asked(args)?;
    let scene = Scene::load(&root.join(a.scene))?;
    let lib = crate::scene::load_library(root);
    if let Some(e) = lib.errors.first() {
        return Err(e.clone());
    }
    let resolved = resolve_for(&scene, &lib, 0.0, a.target);
    let item = entity(&resolved, a.entity)?;
    let found = field(&lib, item, a.key)?;
    let space = space(found.gizmo, found.block, &item.matrix);
    let world: Vec<Vec3> = found
        .points
        .iter()
        .map(|p| space.transform_point(Vec3::new(p[0], p[1], p[2])))
        .collect();
    let smooth = a.smooth || found.gizmo.is_some_and(|g| g.smooth.of(found.block));
    let closed = a.closed || found.gizmo.is_some_and(|g| g.closed.of(found.block));
    let shape = if smooth {
        PathShape::Smooth
    } else {
        PathShape::Straight
    };
    let path = Route::new(world.as_slice(), shape, closed);
    if path.segments() == 0 {
        return Err(format!("`{}`: a path needs two points", found.label));
    }
    let length = path.length();
    if !length.is_finite() {
        return Err(format!("`{}`: its points are not numbers", found.label));
    }
    let mut samples = sample(&path, a.step)?;
    let mut points = world.clone();
    if let Some(name) = a.within {
        let m = entity(&resolved, name)?.matrix;
        let axis = |k: usize| Vec3::new(m.m[0][k], m.m[1][k], m.m[2][k]);
        if axis(0).cross(axis(1)).dot(axis(2)) == 0.0 {
            return Err(format!(
                "`{name}` is scaled to nothing: no space to be within"
            ));
        }
        let inv = m.inverse();
        for p in samples.iter_mut().chain(&mut points) {
            *p = inv.transform_point(*p);
        }
    }
    if a.json {
        let out = serde_json::json!({
            "entity": a.entity,
            "key": found.key,
            "smooth": smooth,
            "closed": closed,
            "length": rounded(length),
            "points": list(&points),
            "samples": list(&samples),
        });
        return Ok(out.to_string());
    }
    Ok(format!(
        "path `{}` of `{}`: {} points, {}, {}, {:.2} m, {} samples",
        found.key,
        a.entity,
        points.len(),
        if smooth { "smooth" } else { "straight" },
        if closed { "closed" } else { "open" },
        length,
        samples.len()
    ))
}
