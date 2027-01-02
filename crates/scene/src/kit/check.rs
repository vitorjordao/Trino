//! `cargo xtask kit check`: the footprint, origin and foundation of each
//! part, the borders that must match where two parts meet, and the faces that
//! would lie in one plane.

use std::collections::{BTreeMap, BTreeSet};

use trino_core::math3d::sqrt;
use trino_core::texel_density;
use trino_core::{ModelId, Vec3};

use super::geom::{Meshes, PartFace, PartGeom, Socket, Tri, models_of, part_geom};
use super::place::{Placement, is_side, mate, placed};
use super::{Kit, Part, TOL};
use crate::trim::{TrimLayout, TrimTriangle, check_faces};
use crate::{Library, Target};

/// Faces this close and facing the same way z-fight, meters (the N64's 16-bit
/// depth shows it at distances where the PC does not).
pub const ZFIGHT: f32 = 0.01;
/// The smallest shared area that is a z-fight, square meters: parts that only
/// touch share none.
const AREA: f32 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub level: Level,
    /// The part (or run) the message is about (the first of two).
    pub part: String,
    pub message: String,
}

/// What one instance of a variant costs on a platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Cost {
    pub target: Target,
    pub tris: u32,
    pub draws: u32,
    pub materials: Vec<String>,
    pub textures: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub part: String,
    pub prefab: String,
    pub costs: Vec<Cost>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub problems: Vec<Problem>,
    pub variants: Vec<Variant>,
}

impl Report {
    pub fn errors(&self) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(|p| p.level == Level::Error)
    }

    fn say(&mut self, level: Level, part: &str, message: String) {
        let problem = Problem {
            level,
            part: part.to_string(),
            message,
        };
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }
}

struct Made<'k> {
    part: &'k Part,
    prefab: &'k str,
    geom: PartGeom,
}

/// What a kit's `texel_density` and `trims` are checked against: the
/// project's pictures as the PC bakes them and its trim layouts.
pub struct Art<'a> {
    /// A sprite's logical path and size by its handle.
    pub picture: &'a dyn Fn(u32) -> Option<(String, (u32, u32))>,
    /// [`crate::trim::load_layouts`] of the project, and what it could not
    /// read.
    pub layouts: &'a [(String, TrimLayout)],
    pub layout_errors: &'a [String],
    /// `[art] tolerance`.
    pub tolerance: f32,
    /// The palette a model's manifest entry declares, by the model's path.
    pub model_palette: &'a dyn Fn(&str) -> Option<String>,
    /// Why the project has no palette of the kit's `palette` name.
    pub palette_error: Option<&'a str>,
    /// A platform's baked model without its relief strip (`relief_edges`),
    /// where it has one: the strip moves points and keeps their UVs, so the
    /// sheets are held to the mesh as authored.
    pub uncut: &'a dyn Fn(Target, ModelId) -> Option<&'a [u8]>,
}

/// Check `kit` on each of `targets`, the first being the one the messages do
/// not name (the PC). `meshes` gives a platform's baked model.
///
/// `texel_density` is held by the PC's pictures only (a console's are smaller
/// on purpose, and `[art]` has their targets), and a warning says so when the
/// PC is not among `targets`; `trims` by the first platform judged, the UVs
/// being one for all.
pub fn check<'m>(
    kit: &Kit,
    lib: &Library,
    targets: &[Target],
    meshes: &dyn Fn(Target, ModelId) -> Option<&'m [u8]>,
    art: &Art,
) -> Report {
    let mut report = Report::default();
    let asked = kit.targets(targets);
    palette(
        kit,
        lib,
        &asked,
        art.model_palette,
        art.palette_error,
        &mut report,
    );
    let layout = layout_of(kit, art, &mut report);
    if kit.texel_density.is_some() && !targets.contains(&Target::Pc) {
        report.say(
            Level::Warning,
            "kit",
            "`texel_density` is held by the PC's pictures: not checked without `pc`".into(),
        );
    }
    let mut sheet_faces = 0usize;
    // Geometry already judged: a platform that draws the same is not judged
    // twice.
    let mut seen: Vec<Vec<Option<PartGeom>>> = Vec::new();
    let mut rows: BTreeMap<(String, String), Vec<Cost>> = BTreeMap::new();
    for (n, &target) in kit.targets(targets).iter().enumerate() {
        let of = |id: ModelId| meshes(target, id);
        let tag = if n == 0 {
            String::new()
        } else {
            format!("[{}] ", target.key())
        };
        let mut made = Vec::new();
        let mut geoms = Vec::new();
        for part in &kit.parts {
            for prefab in &part.prefabs {
                match part_geom(lib, prefab, target, &of) {
                    Ok(geom) => {
                        rows.entry((part.name.clone(), prefab.clone()))
                            .or_default()
                            .push(cost(target, &geom));
                        geoms.push(Some(geom.clone()));
                        made.push(Made { part, prefab, geom });
                    }
                    Err(e) => {
                        geoms.push(None);
                        report.say(
                            Level::Error,
                            &part.name,
                            format!("{tag}part `{}` ({prefab}): {e}", part.name),
                        );
                    }
                }
            }
        }
        for run in &kit.runs {
            for prefab in run.segments.iter().chain(&run.cap).chain(&run.ends) {
                // (What does not load is `runs`' to say.)
                let geom = part_geom(lib, prefab, target, &of).ok();
                if let Some(geom) = &geom {
                    rows.entry((run.name.clone(), prefab.clone()))
                        .or_default()
                        .push(cost(target, geom));
                }
                geoms.push(geom);
            }
        }
        if seen.contains(&geoms) {
            continue;
        }
        let first = seen.is_empty();
        seen.push(geoms);
        for m in &made {
            part_alone(kit, m, &tag, &mut report);
            if target == Target::Pc {
                density(kit, m, art, &mut report);
            }
            if first && let Some((name, layout)) = layout {
                let uncut = part_geom(lib, m.prefab, target, &|id| {
                    (art.uncut)(target, id).or_else(|| of(id))
                });
                let faces = uncut.as_ref().map_or(&m.geom.faces, |g| &g.faces);
                sheet_faces += trims(m, faces, name, layout, art, &tag, &mut report);
            }
        }
        joins(kit, &made, &tag, &mut report);
        runs(kit, lib, target, &of, &tag, &mut report);
    }
    if let Some((name, _)) = layout
        && sheet_faces == 0
    {
        report.say(
            Level::Warning,
            "kit",
            format!("`trims`: no part of the kit draws a sheet of `{name}`"),
        );
    }
    let parts = kit
        .parts
        .iter()
        .flat_map(|p| p.prefabs.iter().map(move |f| (p.name.clone(), f.clone())));
    let runs = kit.runs.iter().flat_map(|r| {
        let pieces = r.segments.iter().chain(&r.cap).chain(&r.ends);
        pieces.map(move |f| (r.name.clone(), f.clone()))
    });
    report.variants = parts
        .chain(runs)
        .map(|key| Variant {
            costs: rows.get(&key).cloned().unwrap_or_default(),
            part: key.0,
            prefab: key.1,
        })
        .collect();
    report
}

fn cost(target: Target, geom: &PartGeom) -> Cost {
    Cost {
        target,
        tris: geom.tris.len() as u32,
        draws: geom.draws,
        materials: geom.materials.iter().cloned().collect(),
        textures: geom.textures.len() as u32,
    }
}

/// The trim layout `trims` names (`doorway`, or `trims/doorway`).
fn layout_of<'a>(
    kit: &Kit,
    art: &Art<'a>,
    report: &mut Report,
) -> Option<(&'a str, &'a TrimLayout)> {
    let named = kit.trims.as_deref()?;
    let name = named.strip_prefix("trims/").unwrap_or(named);
    for e in art.layout_errors {
        report.say(Level::Error, "kit", format!("`trims`: {e}"));
    }
    let found = art.layouts.iter().find(|(n, _)| n == name);
    if found.is_none() {
        let have: Vec<&str> = art.layouts.iter().map(|(n, _)| n.as_str()).collect();
        report.say(
            Level::Error,
            "kit",
            format!(
                "`trims`: no layout `{name}` under {}/ (the project has: {})",
                crate::trim::TRIM_DIR,
                if have.is_empty() {
                    "none".into()
                } else {
                    have.join(", ")
                }
            ),
        );
    }
    found.map(|(n, l)| (n.as_str(), l))
}

/// `palette`: the project has it, a model of a part or a run that declares a
/// palette declares the kit's, and some model draws its surfaces. A model
/// without one is a material of its own (glass, a trim sheet).
fn palette(
    kit: &Kit,
    lib: &Library,
    targets: &[Target],
    model_palette: &dyn Fn(&str) -> Option<String>,
    error: Option<&str>,
    report: &mut Report,
) {
    let Some(want) = kit.palette.as_deref() else {
        return;
    };
    if let Some(e) = error {
        report.say(Level::Error, "kit", format!("`palette`: {e}"));
        return;
    }
    let parts = kit
        .parts
        .iter()
        .flat_map(|p| p.prefabs.iter().map(move |f| (&p.name, f)));
    let runs = kit
        .runs
        .iter()
        .flat_map(|r| (r.segments.iter().chain(&r.cap).chain(&r.ends)).map(move |f| (&r.name, f)));
    let mut said = BTreeSet::new();
    let mut drawn = false;
    for (owner, prefab) in parts.chain(runs) {
        for &target in targets {
            for (_, model) in models_of(lib, prefab, target) {
                match model_palette(&model) {
                    Some(own) if own == want => drawn = true,
                    Some(own) if said.insert((owner.clone(), model.clone())) => report.say(
                        Level::Error,
                        owner,
                        format!(
                            "part `{owner}` ({prefab}): {model} is a model of the palette \
                             `{own}`, and the kit's is `{want}`"
                        ),
                    ),
                    _ => {}
                }
            }
        }
    }
    if !drawn {
        report.say(
            Level::Warning,
            "kit",
            format!("`palette`: no part of the kit draws the surfaces of `{want}`"),
        );
    }
}

/// `texel_density`: each textured submesh of a part gets the kit's pixels per
/// meter, by its area-weighted median (ADR 0120).
fn density(kit: &Kit, m: &Made, art: &Art, report: &mut Report) {
    let Some(want) = kit.texel_density else {
        return;
    };
    // (model, submesh, texture) -> (px/m, area) of each triangle.
    let mut of = BTreeMap::<(&str, usize, u32), Vec<(f32, f32)>>::new();
    let mut unknown = BTreeSet::new();
    for f in &m.geom.faces {
        let Some((_, size)) = (art.picture)(f.texture) else {
            unknown.insert((f.model.as_str(), f.submesh));
            continue;
        };
        if let Some(d) = texel_density::triangle(f.positions, f.uvs, size) {
            let key = (f.model.as_str(), f.submesh, f.texture);
            of.entry(key).or_default().push((d.px_per_m, d.area));
        }
    }
    for (model, submesh) in unknown {
        report.say(
            Level::Warning,
            &m.part.name,
            format!(
                "{}: {model} submesh {submesh} draws a texture the project does not declare: \
                 its density is not checked",
                who(m)
            ),
        );
    }
    for ((model, submesh, texture), mut all) in of {
        all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let half: f64 = all.iter().map(|&(_, w)| f64::from(w)).sum::<f64>() * 0.5;
        let mut seen = 0.0f64;
        let median = all
            .iter()
            .find(|&&(_, w)| {
                seen += f64::from(w);
                seen >= half
            })
            .map_or(0.0, |&(v, _)| v);
        let verdict = texel_density::verdict(median, want, art.tolerance);
        if verdict == texel_density::Verdict::Ok {
            continue;
        }
        let Some((sprite, (w, h))) = (art.picture)(texture) else {
            continue;
        };
        report.say(
            Level::Warning,
            &m.part.name,
            format!(
                "{}: {model} submesh {submesh} ({sprite} {w}x{h}) gets {median:.0} px/m, {} the \
                 kit's texel_density {want} (±{:.0} %)",
                who(m),
                verdict.label(),
                art.tolerance * 100.0,
            ),
        );
    }
}

/// `trims`: the faces of a part that draw a sheet of the kit's layout sit on
/// one strip each (ADR 0125). How many there were.
fn trims(
    m: &Made,
    faces_of: &[PartFace],
    name: &str,
    layout: &TrimLayout,
    art: &Art,
    tag: &str,
    report: &mut Report,
) -> usize {
    let faces: Vec<TrimTriangle> = faces_of
        .iter()
        .enumerate()
        .filter(|(_, f)| layout.sheet_of_id(f.texture).is_some())
        .map(|(face, f)| TrimTriangle {
            face,
            positions: f.positions.map(|p| [p.x, p.y, p.z]),
            uvs: f.uvs.map(|t| [t.x, t.y]),
        })
        .collect();
    let (issues, _) = check_faces(layout, faces.iter().copied());
    for (level, error) in [(Level::Error, true), (Level::Warning, false)] {
        let mut of = issues.iter().filter(|i| i.problem.is_error() == error);
        let Some(first) = of.next() else {
            continue;
        };
        let more = of.count();
        let more = match more {
            0 => String::new(),
            n => format!(", and {n} more"),
        };
        let sprite = (art.picture)(faces_of[first.face].texture)
            .map_or_else(String::new, |(s, _)| format!(" ({s})"));
        report.say(
            level,
            &m.part.name,
            format!(
                "{tag}{}: trim `{name}`{sprite}: {}{more}",
                who(m),
                first.message(layout.density)
            ),
        );
    }
    faces.len()
}

fn who(m: &Made) -> String {
    format!("part `{}` ({})", m.part.name, m.prefab)
}

fn part_alone(kit: &Kit, m: &Made, tag: &str, report: &mut Report) {
    let (part, geom) = (m.part, &m.geom);
    let foundation = part.kind == "foundation";
    let [fx, fy, fz] = kit.footprint;
    let half_x = fx * part.cells[0] as f32 / 2.0;
    let half_z = fz * part.cells[2] as f32 / 2.0;
    let height = fy * part.cells[1] as f32;
    let over = part.overhang + TOL;
    let mut out = [
        ("-x", -half_x - over - geom.min.x),
        ("+x", geom.max.x - half_x - over),
        ("-z", -half_z - over - geom.min.z),
        ("+z", geom.max.z - half_z - over),
        ("above", geom.max.y - height - over),
        ("below", if foundation { 0.0 } else { -over - geom.min.y }),
    ];
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    if out[0].1 > 0.0 {
        report.say(
            Level::Error,
            &part.name,
            format!(
                "{tag}{}: reaches {:.2} m past its footprint ({}): is its origin in the middle \
                 of its floor?",
                who(m),
                out[0].1,
                out[0].0
            ),
        );
    }
    let grid = kit.socket_grid();
    let off = |v: f32| {
        let r = v.rem_euclid(grid);
        r.min(grid - r) > TOL
    };
    for s in &geom.sockets {
        if off(s.pos.x) || off(s.pos.y) || off(s.pos.z) {
            report.say(
                Level::Error,
                &part.name,
                format!(
                    "{tag}{}: socket `{}` at ({:.2}, {:.2}, {:.2}) is off the kit's {grid} m \
                     grid: its origin is off, or the socket is",
                    who(m),
                    s.name,
                    s.pos.x,
                    s.pos.y,
                    s.pos.z
                ),
            );
        }
    }
    if geom.sockets.is_empty() {
        report.say(
            Level::Warning,
            &part.name,
            format!(
                "{tag}{}: no `snap.<type>` socket, so nothing snaps to it",
                who(m)
            ),
        );
    }
    // A socket no join names is a socket nothing snaps to.
    let reached = |kind: &str| {
        kit.joins.iter().flat_map(|(a, b)| [a, b]).any(|side| {
            kit.join_side(side)
                .is_some_and(|(parts, s)| s == kind && parts.iter().any(|p| p.name == part.name))
        })
    };
    let mut kinds: Vec<&str> = geom.sockets.iter().map(|s| s.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    for kind in kinds.into_iter().filter(|k| !reached(k)) {
        report.say(
            Level::Warning,
            &part.name,
            format!(
                "{tag}{}: no join reaches its socket `snap.{kind}`, so nothing snaps there",
                who(m)
            ),
        );
    }
    if foundation && kit.foundation > 0.0 && geom.min.y > -kit.foundation + TOL {
        report.say(
            Level::Error,
            &part.name,
            format!(
                "{tag}{}: its foundation reaches {:.2} m down, the kit asks for {:.2} m",
                who(m),
                -geom.min.y.min(0.0),
                kit.foundation
            ),
        );
    }
    if let Some((at, n)) = first_zfight(&geom.tris, &geom.tris, true) {
        report.say(
            Level::Error,
            &part.name,
            format!(
                "{tag}{}: {n} pair(s) of faces lie in one plane and overlap, one at \
                 ({:.2}, {:.2}, {:.2}): they will z-fight",
                who(m),
                at.x,
                at.y,
                at.z
            ),
        );
    }
}

fn joins(kit: &Kit, made: &[Made], tag: &str, report: &mut Report) {
    let mut done = BTreeSet::new();
    for (a, b) in &kit.joins {
        let (Some((pa, ta)), Some((pb, tb))) = (kit.join_side(a), kit.join_side(b)) else {
            continue;
        };
        let variants = |(parts, kind): (&[&Part], &str),
                        (others, other): (&[&Part], &str),
                        report: &mut Report|
         -> Vec<usize> {
            let mut out = Vec::new();
            for (i, m) in made.iter().enumerate() {
                if !parts.iter().any(|p| p.name == m.part.name) {
                    continue;
                }
                // A declared end piece of a lateral join of two socket types (a
                // roof's verge) takes part from its one end only.
                let end_piece = m.part.end_piece
                    && other != kind
                    && others.iter().any(|p| p.name == m.part.name)
                    && m.geom.sockets.iter().any(|s| s.kind == other && is_side(s));
                if m.geom.sockets.iter().any(|s| s.kind == kind) {
                    out.push(i);
                } else if !end_piece {
                    report.say(
                        Level::Error,
                        &m.part.name,
                        format!(
                            "{tag}{}: the join ({a}, {b}) needs a socket `snap.{kind}` and it \
                             has none",
                            who(m)
                        ),
                    );
                }
            }
            out
        };
        let va = variants((&pa, ta), (&pb, tb), report);
        let vb = variants((&pb, tb), (&pa, ta), report);
        for &i in &va {
            for &j in &vb {
                // (The same two variants over the same two socket types are
                // one pair, whichever way round.)
                let mut key = [(i, ta), (j, tb)];
                key.sort();
                if !done.insert(key) {
                    continue;
                }
                pair(kit, &made[i], ta, &made[j], tb, tag, a, b, report);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pair(
    kit: &Kit,
    a: &Made,
    ta: &str,
    b: &Made,
    tb: &str,
    tag: &str,
    side_a: &str,
    side_b: &str,
    report: &mut Report,
) {
    let mut mated = false;
    // The worst difference of the borders, and the first z-fight.
    let mut border: Option<(f32, String)> = None;
    let mut fight: Option<(Vec3, usize)> = None;
    let mut no_border = None;
    for sa in a.geom.sockets.iter().filter(|s| s.kind == ta) {
        for sb in b.geom.sockets.iter().filter(|s| s.kind == tb) {
            let Some(at) = mate(sa, sb) else {
                continue;
            };
            mated = true;
            let other = placed(&b.geom, &at);
            let sb_world = at.socket(sb);
            if is_side(sa) {
                let half = reach(kit, a.part).max(reach(kit, b.part));
                let pa = profile(&a.geom, sa, sa, half);
                let pb = profile(&other, &sb_world, sa, half);
                match (pa.is_empty(), pb.is_empty()) {
                    (false, false) => {
                        let (gap, at) = difference(&pa, &pb);
                        if gap > TOL && border.as_ref().is_none_or(|w| gap > w.0) {
                            let at = format!("{gap:.2} m apart at u {:.2}, v {:.2}", at[0], at[1]);
                            border = Some((gap, at));
                        }
                    }
                    (true, false) => no_border = Some(who(a)),
                    (false, true) => no_border = Some(who(b)),
                    // Neither has an edge there: fine while the two still
                    // meet (face against face, or a mount on a face, its
                    // socket inside the wall), a hole when there is room
                    // between them.
                    (true, true) => {
                        if let Some(short) = apart(&a.geom, &other, sa) {
                            no_border = Some(who(if short == 0 { a } else { b }));
                        }
                    }
                }
            }
            if let Some((at, n)) = first_zfight(&a.geom.tris, &other.tris, false)
                && fight.is_none()
            {
                fight = Some((at, n));
            }
        }
    }
    let both = format!("{} and {}", who(a), who(b));
    let join = format!("where `{side_a}` meets `{side_b}`");
    if !mated {
        report.say(
            Level::Error,
            &a.part.name,
            format!(
                "{tag}{both}: no socket `{ta}` of the one can meet a socket `{tb}` of the other \
                 (a side meets a side, a top a bottom)"
            ),
        );
    }
    if let Some(empty) = no_border {
        report.say(
            Level::Error,
            &a.part.name,
            format!("{tag}{both}: {empty} has no border {join}: it stops short of the socket"),
        );
    }
    if let Some((_, at)) = border {
        report.say(
            Level::Error,
            &a.part.name,
            format!("{tag}{both}: their borders do not match {join}: {at}"),
        );
    }
    if let Some((at, n)) = fight {
        report.say(
            Level::Error,
            &a.part.name,
            format!(
                "{tag}{both}: {n} pair(s) of faces lie in one plane and overlap {join}, one at \
                 ({:.2}, {:.2}, {:.2}): they will z-fight",
                at.x, at.y, at.z
            ),
        );
    }
}

/// How far along a socket's plane `part` may have a border: its own size, not
/// one cell's (a roof two cells deep, an eave past its footprint).
fn reach(kit: &Kit, part: &Part) -> f32 {
    let x = kit.footprint[0] * part.cells[0] as f32;
    let z = kit.footprint[2] * part.cells[2] as f32;
    x.max(z) / 2.0 + part.overhang
}

/// How far back over the last segment a run's end piece may reach, meters.
const END_LIP: f32 = 0.05;

/// A run's segments and cap: as long as the run says; any two segments meet
/// end to end with the same border and no face in another's; an end starts
/// where the run stops.
fn runs<'m>(
    kit: &Kit,
    lib: &Library,
    target: Target,
    meshes: &Meshes<'m>,
    tag: &str,
    report: &mut Report,
) {
    for run in &kit.runs {
        let at = format!("run `{}`", run.name);
        let length = run.length.unwrap_or(kit.footprint[0]);
        let load = |prefab: &str, report: &mut Report| match part_geom(lib, prefab, target, meshes)
        {
            Ok(geom) => Some(geom),
            Err(e) => {
                report.say(
                    Level::Error,
                    &run.name,
                    format!("{tag}{at} ({prefab}): {e}"),
                );
                None
            }
        };
        // A segment and the cap over it are placed alike, so both must be
        // exactly as long as the run's segments: a short one opens every joint.
        let as_long = |what: &str, prefab: &str, geom: &PartGeom, report: &mut Report| {
            let half = length / 2.0;
            for (end, reach) in [("-x", -geom.min.x), ("+x", geom.max.x)] {
                if (reach - half).abs() > TOL {
                    report.say(
                        Level::Error,
                        &run.name,
                        format!(
                            "{tag}{at} ({prefab}): the {what}'s {end} end is {reach:.2} m from \
                             its origin, a segment of {length} m ends {half:.2} m from it"
                        ),
                    );
                }
            }
        };
        let mut segments = Vec::new();
        for prefab in &run.segments {
            let Some(geom) = load(prefab, report) else {
                continue;
            };
            as_long("segment", prefab, &geom, report);
            segments.push((prefab, geom));
        }
        if let Some(prefab) = &run.cap
            && let Some(geom) = load(prefab, report)
        {
            as_long("cap", prefab, &geom, report);
        }
        // An end starts where the last segment stops (a lip of a few
        // centimeters over it is fine) and is no longer than a segment.
        if let Some(prefab) = &run.ends
            && let Some(geom) = load(prefab, report)
        {
            let (from, to) = (geom.min.x, geom.max.x);
            if from > TOL || from < -END_LIP || to > length + TOL {
                report.say(
                    Level::Error,
                    &run.name,
                    format!(
                        "{tag}{at} ({prefab}): the end reaches from x {from:.2} to {to:.2} m; it \
                         starts at its origin (at most {END_LIP} m back over the segment) and \
                         is no longer than a segment of {length} m"
                    ),
                );
            }
        }
        let socket = |x: f32, facing: f32| Socket {
            kind: "run".into(),
            name: "run".into(),
            pos: Vec3::new(x, 0.0, 0.0),
            facing: Vec3::new(facing, 0.0, 0.0),
        };
        let (end, start) = (socket(length / 2.0, 1.0), socket(length / 2.0, -1.0));
        let next = Placement {
            cos: 1.0,
            sin: 0.0,
            at: Vec3::new(length, 0.0, 0.0),
        };
        let half = kit.footprint[2].max(kit.footprint[0]);
        for (a, ga) in &segments {
            for (b, gb) in &segments {
                let other = placed(gb, &next);
                let pa = profile(ga, &end, &end, half);
                let pb = profile(&other, &start, &end, half);
                let open = pa.is_empty() != pb.is_empty();
                let (gap, _) = difference(&pa, &pb);
                if open || (!pa.is_empty() && gap > TOL) {
                    let how = if open {
                        "one of them has no border there".to_string()
                    } else {
                        format!("{gap:.2} m apart")
                    };
                    report.say(
                        Level::Error,
                        &run.name,
                        format!(
                            "{tag}{at}: the border of {a}'s +x end does not match {b}'s -x end: \
                             {how}"
                        ),
                    );
                }
                if let Some((at_, _)) = first_zfight(&ga.tris, &other.tris, false) {
                    report.say(
                        Level::Error,
                        &run.name,
                        format!(
                            "{tag}{at}: {a} and {b} end to end have faces in one plane that \
                             overlap, at ({:.2}, {:.2}, {:.2}): they will z-fight",
                            at_.x, at_.y, at_.z
                        ),
                    );
                }
            }
        }
    }
}

/// Is there room between `a` and `b` (placed on `a`) across `socket`, a
/// socket of `a`? Then which of the two stops farther from its plane.
fn apart(a: &PartGeom, b: &PartGeom, socket: &Socket) -> Option<usize> {
    let along = |geom: &PartGeom, sign: f32| {
        (geom.tris.iter().flat_map(|t| t.0))
            .map(|v| (v - socket.pos).dot(socket.facing) * sign)
            .fold(f32::MIN, f32::max)
    };
    let (reach_a, start_b) = (along(a, 1.0), -along(b, -1.0));
    (start_b - reach_a > TOL).then(|| usize::from(-reach_a < start_b))
}

/// A border edge of a part in the plane of a socket, in that plane: `u` along
/// it, `v` up from the socket.
type Segment = [[f32; 2]; 2];

/// The border of `geom` in the plane of `socket`, drawn in the frame of
/// `frame` (so that both sides of a join are in one frame): the edges in the
/// plane that are open, or where a face in the plane meets one that is not.
fn profile(geom: &PartGeom, socket: &Socket, frame: &Socket, half: f32) -> Vec<Segment> {
    let n = socket.facing;
    let p0 = socket.pos;
    let side = |v: Vec3| (v - p0).dot(n).abs() <= TOL;
    let mut welded: Vec<Vec3> = Vec::new();
    let mut cells: BTreeMap<[i32; 3], Vec<usize>> = BTreeMap::new();
    let mut weld = |v: Vec3| -> usize {
        let c = [v.x, v.y, v.z].map(|x| (x / TOL).floor() as i32);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = cells.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) else {
                        continue;
                    };
                    for &i in list {
                        let d = welded[i] - v;
                        if d.dot(d) < (TOL / 2.0) * (TOL / 2.0) {
                            return i;
                        }
                    }
                }
            }
        }
        welded.push(v);
        cells.entry(c).or_default().push(welded.len() - 1);
        welded.len() - 1
    };
    // Each edge: how many faces in the plane and how many out of it use it.
    let mut edges: BTreeMap<(usize, usize), (u32, u32)> = BTreeMap::new();
    for t in &geom.tris {
        let flat = t.0.iter().all(|&v| side(v));
        let v = t.0.map(&mut weld);
        for k in 0..3 {
            let (i, j) = (v[k], v[(k + 1) % 3]);
            if i == j {
                continue;
            }
            let e = edges.entry((i.min(j), i.max(j))).or_default();
            if flat {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
    }
    // The frame's right, so that `u` runs the same way for both sides.
    let right = Vec3::new(frame.facing.z, 0.0, -frame.facing.x);
    let flat2 = |v: Vec3| [(v - frame.pos).dot(right), v.y - frame.pos.y];
    edges
        .into_iter()
        .filter(|&((i, j), (inside, outside))| {
            side(welded[i])
                && side(welded[j])
                && (inside + outside == 1 || (inside > 0 && outside > 0))
        })
        .map(|((i, j), _)| [flat2(welded[i]), flat2(welded[j])])
        .filter(|s| s.iter().all(|p| p[0].abs() <= half + TOL))
        .collect()
}

fn distance(p: [f32; 2], s: &Segment) -> f32 {
    let (a, b) = (s[0], s[1]);
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0] * d[0] + d[1] * d[1];
    let t = if len > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let e = [a[0] + d[0] * t - p[0], a[1] + d[1] * t - p[1]];
    sqrt(e[0] * e[0] + e[1] * e[1])
}

/// How far two borders are apart at their worst, and where.
fn difference(a: &[Segment], b: &[Segment]) -> (f32, [f32; 2]) {
    let mut worst = (0.0, [0.0; 2]);
    for (from, to) in [(a, b), (b, a)] {
        for s in from {
            for k in 0..=4 {
                let t = k as f32 / 4.0;
                let p = [
                    s[0][0] + (s[1][0] - s[0][0]) * t,
                    s[0][1] + (s[1][1] - s[0][1]) * t,
                ];
                let d = to.iter().map(|x| distance(p, x)).fold(f32::MAX, f32::min);
                if d > worst.0 {
                    worst = (d, p);
                }
            }
        }
    }
    worst
}

struct Face {
    tri: Tri,
    n: Vec3,
    min: Vec3,
    max: Vec3,
}

fn faces(tris: &[Tri]) -> Vec<Face> {
    tris.iter()
        .filter_map(|&tri| {
            let n = tri.normal()?;
            let [a, b, c] = tri.0;
            let min = Vec3::new(
                a.x.min(b.x).min(c.x),
                a.y.min(b.y).min(c.y),
                a.z.min(b.z).min(c.z),
            );
            let max = Vec3::new(
                a.x.max(b.x).max(c.x),
                a.y.max(b.y).max(c.y),
                a.z.max(b.z).max(c.z),
            );
            Some(Face { tri, n, min, max })
        })
        .collect()
}

/// The area two triangles of one plane share.
fn shared_area(a: &Face, b: &Face) -> f32 {
    let e1 = (a.tri.0[1] - a.tri.0[0]).normalized();
    let e2 = a.n.cross(e1);
    let flat = |t: &Tri| {
        t.0.map(|v| {
            let d = v - a.tri.0[0];
            [d.dot(e1), d.dot(e2)]
        })
    };
    let clip_by = flat(&a.tri);
    let mut poly: Vec<[f32; 2]> = flat(&b.tri).to_vec();
    for k in 0..3 {
        let (p, q) = (clip_by[k], clip_by[(k + 1) % 3]);
        // (`a` in its own basis turns the positive way.)
        let inside = |v: [f32; 2]| (q[0] - p[0]) * (v[1] - p[1]) - (q[1] - p[1]) * (v[0] - p[0]);
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let (s, e) = (poly[i], poly[(i + 1) % poly.len()]);
            let (ds, de) = (inside(s), inside(e));
            if ds >= 0.0 {
                out.push(s);
            }
            if (ds >= 0.0) != (de >= 0.0) {
                let t = ds / (ds - de);
                out.push([s[0] + (e[0] - s[0]) * t, s[1] + (e[1] - s[1]) * t]);
            }
        }
        poly = out;
        if poly.len() < 3 {
            return 0.0;
        }
    }
    let twice: f32 = (0..poly.len())
        .map(|i| {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            p[0] * q[1] - q[0] * p[1]
        })
        .sum();
    twice.abs() / 2.0
}

/// A point of the first pair of faces of `a` and `b` that z-fight, and how
/// many pairs do. With `same`, `a` is `b` and each pair is looked at once.
fn first_zfight(a: &[Tri], b: &[Tri], same: bool) -> Option<(Vec3, usize)> {
    let fa = faces(a);
    let fb = faces(b);
    let mut first = None;
    let mut count = 0;
    for (i, x) in fa.iter().enumerate() {
        for (j, y) in fb.iter().enumerate() {
            if same && j <= i {
                continue;
            }
            if x.max.x + ZFIGHT < y.min.x
                || y.max.x + ZFIGHT < x.min.x
                || x.max.y + ZFIGHT < y.min.y
                || y.max.y + ZFIGHT < x.min.y
                || x.max.z + ZFIGHT < y.min.z
                || y.max.z + ZFIGHT < x.min.z
                || x.n.dot(y.n) < 0.999
            {
                continue;
            }
            let near = |f: &Face, t: &Tri| {
                t.0.iter()
                    .all(|&v| (v - f.tri.0[0]).dot(f.n).abs() < ZFIGHT)
            };
            if near(x, &y.tri) && near(y, &x.tri) && shared_area(x, y) > AREA {
                let [p, q, r] = y.tri.0;
                first.get_or_insert((p + q + r) * (1.0 / 3.0));
                count += 1;
            }
        }
    }
    first.map(|at| (at, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri(p: [[f32; 3]; 3]) -> Tri {
        Tri(p.map(|v| Vec3::new(v[0], v[1], v[2])))
    }

    #[test]
    fn faces_in_one_plane_fight_only_where_they_overlap_and_face_alike() {
        let a = tri([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        // A neighbor across the edge: one plane, no shared area.
        let beside = tri([[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]);
        let over = tri([[0.1, 0.1, 0.005], [0.9, 0.1, 0.005], [0.1, 0.9, 0.005]]);
        let back = tri([[0.1, 0.1, 0.0], [0.1, 0.9, 0.0], [0.9, 0.1, 0.0]]);
        let apart = tri([[0.1, 0.1, 0.05], [0.9, 0.1, 0.05], [0.1, 0.9, 0.05]]);
        assert!(first_zfight(&[a], &[beside], false).is_none());
        assert!(first_zfight(&[a], &[over], false).is_some());
        assert!(first_zfight(&[a], &[back], false).is_none());
        assert!(first_zfight(&[a], &[apart], false).is_none());
        // Within one mesh, each pair once: a triangle never fights itself.
        assert!(first_zfight(&[a, beside], &[a, beside], true).is_none());
        assert_eq!(first_zfight(&[a, a], &[a, a], true).map(|f| f.1), Some(1));
    }

    #[test]
    fn only_a_declared_end_piece_may_lack_the_socket_of_one_end() {
        let kit = Kit::from_ron(
            "(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0, parts: [\
             (name: \"roof\", kind: \"roof\", prefabs: [\"p\"]), \
             (name: \"verge\", kind: \"roof\", prefabs: [\"q\"], end_piece: true), \
             (name: \"broken\", kind: \"roof\", prefabs: [\"r\"])], \
             joins: [(\"roof.right\", \"roof.left\"), (\"roof.top\", \"roof.bottom\")])",
        )
        .unwrap();
        let socket = |kind: &str, pos: Vec3, facing: Vec3| Socket {
            kind: kind.into(),
            name: format!("snap.{kind}"),
            pos,
            facing,
        };
        let (x, y) = (Vec3::new(1.5, 0.0, 0.0), Vec3::new(0.0, 3.0, 0.0));
        let up = Vec3::new(0.0, 1.0, 0.0);
        let geom = |sockets| PartGeom {
            faces: Vec::new(),
            tris: Vec::new(),
            sockets,
            min: Vec3::ZERO,
            max: Vec3::ZERO,
            draws: 1,
            materials: BTreeSet::new(),
            textures: BTreeSet::new(),
        };
        let both = [
            socket("right", x, x.normalized()),
            socket("left", x * -1.0, x.normalized() * -1.0),
            socket("top", y, up),
            socket("bottom", Vec3::ZERO, up * -1.0),
        ];
        // The verge has no right end, and neither a top.
        let made = [
            Made {
                part: &kit.parts[0],
                prefab: "p",
                geom: geom(both.to_vec()),
            },
            Made {
                part: &kit.parts[1],
                prefab: "q",
                geom: geom(vec![both[1].clone(), both[3].clone()]),
            },
            // A middle part that lost `snap.right`: no end piece, so said.
            Made {
                part: &kit.parts[2],
                prefab: "r",
                geom: geom(vec![both[1].clone(), both[2].clone(), both[3].clone()]),
            },
        ];
        let mut report = Report::default();
        joins(&kit, &made, "", &mut report);
        let missing: Vec<&str> = report
            .problems
            .iter()
            .filter(|p| p.message.contains("needs a socket"))
            .map(|p| p.message.as_str())
            .collect();
        // The side the verge lacks is its end; the top it lacks is a mistake, and
        // so is the side the middle part lacks.
        let of = |part: &str, socket: &str| {
            missing
                .iter()
                .any(|m| m.contains(part) && m.contains(socket))
        };
        assert_eq!(missing.len(), 2, "{missing:#?}");
        assert!(of("verge", "`snap.top`"), "{missing:#?}");
        assert!(of("broken", "`snap.right`"), "{missing:#?}");
    }

    #[test]
    fn a_border_past_one_cell_is_still_compared() {
        // A part two cells deep: its side is 6 m long, and only the far end
        // of the other's is higher.
        let kit = Kit::from_ron(
            "(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0, parts: [\
             (name: \"slab\", kind: \"slab\", prefabs: [\"p\"], cells: (1, 1, 2))], \
             joins: [(\"slab.side\", \"slab.side\")])",
        )
        .unwrap();
        let side = |far: f32| {
            let quad = |x: f32| {
                let p = |y: f32, z: f32| Vec3::new(x, y, z);
                [
                    Tri([p(0.0, -3.0), p(0.0, 3.0), p(1.0, 3.0)]),
                    Tri([p(0.0, -3.0), p(1.0, 3.0), p(far, -3.0)]),
                ]
            };
            let socket = |x: f32, facing: f32| Socket {
                kind: "side".into(),
                name: "snap.side".into(),
                pos: Vec3::new(x, 0.0, 0.0),
                facing: Vec3::new(facing, 0.0, 0.0),
            };
            PartGeom {
                faces: Vec::new(),
                tris: quad(1.5).to_vec(),
                sockets: vec![socket(1.5, 1.0)],
                min: Vec3::ZERO,
                max: Vec3::ZERO,
                draws: 1,
                materials: BTreeSet::new(),
                textures: BTreeSet::new(),
            }
        };
        let (a, b) = (side(1.0), side(1.4));
        let made = |geom| Made {
            part: &kit.parts[0],
            prefab: "p",
            geom,
        };
        let mut report = Report::default();
        // (Mated, `b` is turned: its far end meets the near end of `a`.)
        pair(
            &kit,
            &made(a),
            "side",
            &made(b),
            "side",
            "",
            "slab.side",
            "slab.side",
            &mut report,
        );
        assert!(
            report
                .problems
                .iter()
                .any(|p| p.message.contains("borders do not match")),
            "{:?}",
            report.problems
        );
    }

    #[test]
    fn two_walls_that_both_stop_short_of_their_sockets_are_said() {
        let kit = Kit::from_ron(
            "(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0, parts: [\
             (name: \"wall\", kind: \"wall\", prefabs: [\"p\"])], \
             joins: [(\"wall.side\", \"wall.side\")])",
        )
        .unwrap();
        // A wall face `half` to each side, its sockets at 1.5.
        let check = |half: f32| {
            let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
            let socket = |x: f32, facing: f32| Socket {
                kind: "side".into(),
                name: "snap.side".into(),
                pos: Vec3::new(x, 0.0, 0.0),
                facing: Vec3::new(facing, 0.0, 0.0),
            };
            let made = || Made {
                part: &kit.parts[0],
                prefab: "p",
                geom: PartGeom {
                    faces: Vec::new(),
                    tris: vec![
                        Tri([v(-half, 0.0), v(half, 0.0), v(half, 3.0)]),
                        Tri([v(-half, 0.0), v(half, 3.0), v(-half, 3.0)]),
                    ],
                    sockets: vec![socket(1.5, 1.0), socket(-1.5, -1.0)],
                    min: Vec3::ZERO,
                    max: Vec3::ZERO,
                    draws: 1,
                    materials: BTreeSet::new(),
                    textures: BTreeSet::new(),
                },
            };
            let mut report = Report::default();
            pair(
                &kit,
                &made(),
                "side",
                &made(),
                "side",
                "",
                "wall.side",
                "wall.side",
                &mut report,
            );
            report.problems
        };
        assert!(check(1.5).is_empty(), "{:?}", check(1.5));
        let short = check(1.45);
        assert!(
            short.iter().any(|p| p.message.contains("stops short")),
            "{short:?}"
        );
    }

    #[test]
    fn a_mount_on_a_face_is_no_seam_but_must_not_float() {
        let kit = Kit::from_ron(
            "(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0, parts: [\
             (name: \"wall\", kind: \"wall\", prefabs: [\"p\"]), \
             (name: \"balcony\", kind: \"balcony\", prefabs: [\"q\"])], \
             joins: [(\"wall.face\", \"balcony.back\")])",
        )
        .unwrap();
        // Both sockets at the middle of the wall, 0.2 m inside its face; the
        // balcony starts `from` out of it.
        let check = |from: f32| {
            // A square at `z` that looks toward `facing`.
            let quad = |z: f32, facing: f32| {
                let v = |x: f32, y: f32| Vec3::new(x, y, z);
                let (w, e) = (-1.5 * facing, 1.5 * facing);
                [
                    Tri([v(w, 0.0), v(e, 0.0), v(e, 3.0)]),
                    Tri([v(w, 0.0), v(e, 3.0), v(w, 3.0)]),
                ]
            };
            let made = |part: usize, kind: &str, facing: f32, tris: Vec<Tri>| Made {
                part: &kit.parts[part],
                prefab: "p",
                geom: PartGeom {
                    faces: Vec::new(),
                    tris,
                    sockets: vec![Socket {
                        kind: kind.into(),
                        name: format!("snap.{kind}"),
                        pos: Vec3::ZERO,
                        facing: Vec3::new(0.0, 0.0, facing),
                    }],
                    min: Vec3::ZERO,
                    max: Vec3::ZERO,
                    draws: 1,
                    materials: BTreeSet::new(),
                    textures: BTreeSet::new(),
                },
            };
            let mut report = Report::default();
            pair(
                &kit,
                &made(0, "face", 1.0, quad(0.2, 1.0).to_vec()),
                "face",
                &made(1, "back", -1.0, quad(from, -1.0).to_vec()),
                "back",
                "",
                "wall.face",
                "balcony.back",
                &mut report,
            );
            report.problems
        };
        assert!(check(0.2).is_empty(), "{:?}", check(0.2));
        let floating = check(0.3);
        assert!(
            (floating.iter()).any(|p| p.message.contains("balcony") && p.message.contains("short")),
            "{floating:?}"
        );
    }

    #[test]
    fn borders_differ_by_their_farthest_point() {
        let square = |w: f32| {
            vec![
                [[0.0, 0.0], [w, 0.0]],
                [[w, 0.0], [w, 1.0]],
                [[w, 1.0], [0.0, 1.0]],
                [[0.0, 1.0], [0.0, 0.0]],
            ]
        };
        assert!(difference(&square(1.0), &square(1.0)).0 < 1e-6);
        let (gap, at) = difference(&square(1.0), &square(1.25));
        assert!((gap - 0.25).abs() < 1e-5 && at[0] >= 1.0, "{gap} {at:?}");
    }

    #[test]
    fn a_kits_palette_is_the_one_its_palette_models_declare() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("prefabs")).unwrap();
        for (prefab, model) in [("town", "town"), ("glass", "glass"), ("farm", "farm")] {
            std::fs::write(
                dir.path().join(format!("prefabs/{prefab}.prefab.ron")),
                format!(
                    r#"(version: 13, root: (name: "{prefab}", model: Some((path: "models/{model}"))))"#
                ),
            )
            .unwrap();
        }
        let lib = Library::load(dir.path());
        let of = |model: &str| match model {
            "models/town" => Some("surfaces/town".to_string()),
            "models/farm" => Some("surfaces/farm".to_string()),
            _ => None,
        };
        let say = |prefabs: &str, error: Option<&str>| {
            let kit = Kit::from_ron(&format!(
                r#"(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 4.0,
                    palette: "surfaces/town",
                    parts: [(name: "wall", kind: "wall", prefabs: [{prefabs}])])"#
            ))
            .unwrap();
            let mut report = Report::default();
            palette(&kit, &lib, &Target::ALL, &of, error, &mut report);
            (report.problems.iter())
                .map(|p| (p.level, p.message.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(say(r#""prefabs/town", "prefabs/glass""#, None), []);
        // Once for a model, whatever the platforms.
        let other = say(r#""prefabs/town", "prefabs/farm""#, None);
        assert_eq!(other.len(), 1, "{other:?}");
        assert!(other[0].0 == Level::Error && other[0].1.contains("surfaces/farm"));
        let unused = say(r#""prefabs/glass""#, None);
        assert_eq!(unused.len(), 1, "{unused:?}");
        assert!(unused[0].0 == Level::Warning && unused[0].1.contains("no part"));
        let missing = say(r#""prefabs/town""#, Some("no such palette"));
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert!(missing[0].0 == Level::Error && missing[0].1.contains("no such palette"));
    }
}
