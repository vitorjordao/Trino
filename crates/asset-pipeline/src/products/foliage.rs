//! Foliage: plants scattered in patches (issue #374, ADR 0130).
//!
//! The PC and the Web draw plants instanced: an area becomes one `TFOL` blob.
//! The consoles have no instancing: an area's plants are merged into one mesh
//! a patch, under [`trino_core::Caps::max_foliage_tris`] triangles a scene (0:
//! the target grows nothing).

use std::collections::BTreeMap;

use trino_core::math3d::Quat;
use trino_core::physics::Aabb;
use trino_core::{
    Color, Mat34, ModelId, ModelParams, NO_CELL, Vec3, VisFlags, VisVolume, asset_id,
};
use trino_scene::art::{FoliageArea, FoliageDef};
use trino_scene::foliage::{
    Area, DensityMap, FoliageRules, Hit, MAP_REACH, Plant, ScatterWorld, encode, foli_chunk,
    rules_path, scatter,
};
use trino_scene::{DrawItem, Library, Resolved, Target};

use super::{GenBlob, GenModel, GenNode, Input, Kind, Problem, Products, StageReport, World};
use crate::model::MeshData;
use crate::plant_paint::{Holes, Local, PLANTS_SUFFIX, PlantPaint};

/// Side of a lookup cell of the triangles under the plants, metres.
const BIN: f32 = 1.0;
/// A triangle over more bins than this is tested for every point.
const WIDE_BINS: i64 = 4096;
/// Where a console's merged patch stops being drawn, metres.
const CONSOLE_FAR: f32 = 60.0;

/// An area of the scene: its entity and what it asks for.
struct Asked<'a> {
    item: usize,
    def: &'a FoliageDef,
    /// `<entity name>|<which of that name>`: what its products are named by.
    identity: String,
}

/// What the products of the area `items[at]` are named by, `<name>|<which of
/// that name>`: with [`gen_name`](super::gen_name), the area's own `TFOL`.
pub fn identity(items: &[DrawItem], at: usize) -> String {
    let grows = |i: &&DrawItem| i.art.as_ref().is_some_and(|a| a.foliage.is_some());
    let name = &items[at].name;
    let before = (items[..at].iter())
        .filter(grows)
        .filter(|i| i.name == *name);
    format!("{name}|{}", before.count())
}

pub(crate) fn run(input: &Input<'_, '_>, out: &mut Products) {
    let mut areas = Vec::new();
    for (i, item) in input.resolved.items.iter().enumerate() {
        let Some(def) = item.art.as_ref().and_then(|a| a.foliage.as_ref()) else {
            continue;
        };
        areas.push(Asked {
            item: i,
            def,
            identity: identity(&input.resolved.items, i),
        });
    }
    if areas.is_empty() {
        return;
    }
    let target = input.req.target;
    let most = trino_scene::budget::caps_of(target).max_foliage_tris;
    let mut report = StageReport {
        stage: "foliage".into(),
        inputs: areas.len() as u32,
        ..StageReport::default()
    };
    if most == 0 {
        report.decisions.push(format!(
            "nothing grows on {}: its `Caps::max_foliage_tris` is 0",
            target.label()
        ));
        out.report.stages.push(report);
        return;
    }
    let rooms = rooms(&input.resolved.items);
    let mut meshes = Species::default();
    let mut rules_read: BTreeMap<String, Result<FoliageRules, String>> = BTreeMap::new();
    let mut tris = 0u64;
    let mut blobs = Vec::new();
    for asked in &areas {
        let item = &input.resolved.items[asked.item];
        let mut problem = |message: String| {
            out.problems.push(Problem {
                owner: item.owner.clone(),
                message: format!("{}: {message}", item.name),
            });
        };
        let rules = rules_read
            .entry(asked.def.rules.clone())
            .or_insert_with(|| read_rules(input, &asked.def.rules));
        let rules = match rules {
            Ok(rules) => rules,
            Err(e) => {
                problem(e.clone());
                continue;
            }
        };
        // A model its manifest keeps off this target is not planted there,
        // as the author asked; any other without a mesh is a mistake.
        let absent: Vec<bool> = rules
            .species
            .iter()
            .map(|s| {
                let name = s.model.strip_prefix("models/").unwrap_or(&s.model);
                input
                    .req
                    .manifest
                    .models
                    .get(name)
                    .is_some_and(|d| !d.bakes_for(target))
            })
            .collect();
        // (A name nothing has keeps plants off nothing: say so.)
        for said in unmatched_keep_off(rules, input.resolved, input.req.lib) {
            report.decisions.push(format!("{}: {said}", item.name));
        }
        let mut missing = false;
        for (s, &absent) in rules.species.iter().zip(&absent) {
            if absent {
                let said = format!(
                    "`{}` is not baked for {}: not planted",
                    s.model,
                    target.label()
                );
                if !report.decisions.contains(&said) {
                    report.decisions.push(said);
                }
            } else if let Some(mesh) = meshes.get(input, &s.model) {
                // (A console's merged patch holds vertex colors alone.)
                let textured =
                    mesh.texture.is_some() || mesh.submeshes.iter().any(|m| m.texture.is_some());
                if most != u32::MAX && textured {
                    problem(format!(
                        "`{}` is textured, and {}'s merged patches carry vertex colors only: \
                         paint it with vertex colors, or keep it off that console (`platforms` \
                         on its [models.*] entry)",
                        s.model,
                        target.label()
                    ));
                    missing = true;
                }
            } else {
                problem(format!("no mesh of `{}` on {}", s.model, target.label()));
                missing = true;
            }
        }
        if missing {
            continue;
        }
        let mut planted = match plant(input, item, asked.def, rules, &rooms) {
            Ok(planted) => planted,
            Err(e) => {
                problem(e);
                continue;
            }
        };
        planted.retain(|p| !absent[p.species as usize]);
        let of_area: u64 = planted
            .iter()
            .map(|p| meshes.tris(&rules.species[p.species as usize].model))
            .sum();
        tris += of_area;
        report.decisions.push(format!(
            "{}: {} plants, {} triangles",
            item.name,
            planted.len(),
            of_area
        ));
        if planted.is_empty() {
            continue;
        }
        if most == u32::MAX {
            let name = input.name(&asked.identity);
            let radius: Vec<f32> = rules
                .species
                .iter()
                .map(|s| meshes.radius(&s.model))
                .collect();
            let bytes = encode(rules, &planted, &radius);
            report.bytes += bytes.len() as u64;
            blobs.push(asset_id(&name));
            out.blobs.push(GenBlob {
                id: asset_id(&name),
                name,
                format: "TFOL",
                bytes,
                groups: input.groups(),
            });
        } else {
            match merged(input, item, asked, rules, &planted, &mut meshes, out) {
                Ok((patches, bytes)) => {
                    report.draws_after += patches;
                    report.bytes += bytes;
                }
                Err(e) => out.problems.push(Problem {
                    owner: item.owner.clone(),
                    message: format!("{}: {e}", item.name),
                }),
            }
        }
    }
    // A baked scene says which blobs are its plants (TSCN v26).
    if !blobs.is_empty() {
        out.chunks
            .insert(trino_core::foliage::FOLI_TAG, foli_chunk(&blobs));
    }
    report.tris_out = tris;
    if tris > u64::from(most) {
        out.problems.push(Problem {
            owner: input.resolved.items[areas[0].item].owner.clone(),
            message: format!(
                "foliage: {tris} triangles of plants on {}, the most is {most} \
                 (`Caps::max_foliage_tris`): lower an area's `platforms.{}.foliage`",
                target.label(),
                // The variant block's field, not the manifest's key.
                match target {
                    Target::N3ds => "n3ds",
                    t => t.key(),
                }
            ),
        });
    }
    out.report.stages.push(report);
}

impl Input<'_, '_> {
    fn name(&self, identity: &str) -> String {
        super::gen_name(self.req.scene, Kind::Foliage, identity)
    }

    /// Plants are out of doors: they load with the scene's own groups.
    fn groups(&self) -> Vec<String> {
        super::groups_for(
            self.req.manifest,
            &format!("scenes/{}", self.req.scene),
            &self.resolved.cell_groups,
            None,
        )
    }
}

fn read_rules(input: &Input<'_, '_>, logical: &str) -> Result<FoliageRules, String> {
    let path = rules_path(logical)
        .ok_or_else(|| format!("`foliage` rules `{logical}` is not a `foliage/<name>` path"))?;
    let bytes = input
        .req
        .meshes
        .side(&path)
        .ok_or_else(|| format!("no `{path}`"))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| format!("{path}: not UTF-8"))?;
    FoliageRules::from_ron(text).map_err(|problems| {
        let all: Vec<String> = problems.iter().map(ToString::to_string).collect();
        format!("{path}: {}", all.join("; "))
    })
}

/// What is said of each `keep_off` name of `rules` that nothing in the scene
/// answers to.
pub(crate) fn unmatched_keep_off(
    rules: &FoliageRules,
    resolved: &Resolved,
    lib: &Library,
) -> Vec<String> {
    let leaves = resolved.items.iter().any(is_leaf);
    let mut said = Vec::new();
    for name in &rules.keep_off {
        let layer = lib.physics.bit(name).unwrap_or(0);
        let matched = (name == "door" && leaves)
            || resolved.items.iter().any(|it| {
                it.tags.iter().any(|t| t == name)
                    || it.collider.as_ref().is_some_and(|c| c.layer & layer != 0)
            });
        if !matched {
            said.push(format!(
                "`keep_off` `{name}` is no tag or collider layer of anything in the scene"
            ));
        }
    }
    said
}

/// A door's or gate's leaf (issue #377): it swings.
pub(super) fn is_leaf(item: &DrawItem) -> bool {
    item.tags.iter().any(|t| t.starts_with("leaf:"))
}

/// Per item: whether `is` holds of it or of an entity it is inside (a child, a
/// part of a prefab, a piece of a run).
pub(super) fn within(items: &[DrawItem], is: impl Fn(&DrawItem) -> bool) -> Vec<bool> {
    let heads: Vec<&DrawItem> = items.iter().filter(|i| is(i)).collect();
    let inside = |item: &DrawItem, head: &DrawItem| {
        let rest = item.name.strip_prefix(head.name.as_str());
        item.owner.starts_with(&head.owner) && rest.is_some_and(|r| r.starts_with('/'))
    };
    items
        .iter()
        .map(|i| is(i) || heads.iter().any(|h| inside(i, h)))
        .collect()
}

/// The plants of one area.
fn plant(
    input: &Input<'_, '_>,
    item: &DrawItem,
    def: &FoliageDef,
    rules: &FoliageRules,
    rooms: &[Aabb],
) -> Result<Vec<Plant>, String> {
    let map;
    let triangles;
    let (area, reach): (Area<'_>, f32) = match &def.area {
        FoliageArea::Box(size) => (
            Area::Box {
                place: item.matrix,
                size: *size,
            },
            0.0,
        ),
        FoliageArea::Map { file, size } => {
            map = density_map(input, file)?;
            (
                Area::Map {
                    place: item.matrix,
                    size: *size,
                    map: &map,
                },
                MAP_REACH,
            )
        }
        FoliageArea::Mesh(model) => {
            triangles = area_triangles(input, model, &item.matrix)?;
            (
                Area::Mesh {
                    triangles: &triangles,
                },
                0.0,
            )
        }
    };
    let (mut min, mut max) = bounds(&area);
    let margin = rules.margin;
    min = Vec3::new(min.x - margin, min.y - reach - margin, min.z - margin);
    max = Vec3::new(max.x + margin, max.y + reach + margin, max.z + margin);
    let mut under = Under::new(input, rules, &Aabb { min, max }, rooms);
    if let Some(path) = &def.paint {
        under.hand = Some(hand(input, path, &item.matrix)?);
    }
    let planted = scatter(rules, &area, def.density, def.seed, &under, usize::MAX)?;
    Ok(planted.plants)
}

fn density_map(input: &Input<'_, '_>, file: &str) -> Result<DensityMap, String> {
    let path = format!("assets/foliage/{file}");
    let bytes = input
        .req
        .meshes
        .side(&path)
        .ok_or_else(|| format!("no density map `{path}`"))?;
    let (width, height, rgba) = crate::bake::decode_png_bytes(&bytes, &path)?;
    Ok(DensityMap {
        width,
        height,
        data: rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect(),
    })
}

/// What a person painted on an area, and where that is in the world.
struct Hand {
    paint: PlantPaint,
    holes: Holes,
    local: Local,
}

fn hand(input: &Input<'_, '_>, path: &str, matrix: &Mat34) -> Result<Hand, String> {
    let file = format!("{path}{PLANTS_SUFFIX}");
    let bytes = input
        .req
        .meshes
        .side(&file)
        .ok_or_else(|| format!("no painted file `{file}`"))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    let paint = PlantPaint::parse(text).map_err(|e| format!("{file}: {e}"))?;
    Ok(Hand {
        holes: Holes::new(&paint),
        local: Local::new(matrix),
        paint,
    })
}

/// The triangles of the area mesh `model`, placed.
fn area_triangles(
    input: &Input<'_, '_>,
    model: &str,
    matrix: &Mat34,
) -> Result<Vec<[Vec3; 3]>, String> {
    let bytes = input
        .req
        .meshes
        .tmdl(model)
        .ok_or_else(|| format!("no mesh of the area `{model}`"))?;
    let mesh = MeshData::from_tmdl(&bytes)?;
    let mirrors = matrix.mirrors();
    Ok(mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let mut p = t.map(|i| {
                let [x, y, z] = mesh.positions[i as usize];
                super::place(matrix, Vec3::new(x, y, z))
            });
            if mirrors {
                p.swap(1, 2);
            }
            p
        })
        .collect())
}

/// The world box of an area.
fn bounds(area: &Area<'_>) -> (Vec3, Vec3) {
    let mut points: Vec<Vec3> = Vec::new();
    match area {
        Area::Box { place, size } => points = corners(place, Vec3::new(size[0], size[1], size[2])),
        Area::Map { place, size, .. } => points = corners(place, Vec3::new(size[0], 0.0, size[1])),
        Area::Mesh { triangles } => points.extend(triangles.iter().flatten().copied()),
    }
    around(&points)
}

/// The corners of a box of full size `size` under `m`.
fn corners(m: &Mat34, size: Vec3) -> Vec<Vec3> {
    (0..8)
        .map(|c| {
            let side = |bit: u32, v: f32| if c & bit != 0 { v * 0.5 } else { v * -0.5 };
            m.transform_point(Vec3::new(side(1, size.x), side(2, size.y), side(4, size.z)))
        })
        .collect()
}

fn around(points: &[Vec3]) -> (Vec3, Vec3) {
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for p in points {
        min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
        max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
    }
    (min, max)
}

/// The boxes of the interior cells: nothing grows in them. (A room flagged
/// `EXTERIOR` is the out of doors.)
fn rooms(items: &[DrawItem]) -> Vec<Aabb> {
    items
        .iter()
        .filter_map(|item| match item.vis {
            Some(v @ (VisVolume::Cell { half } | VisVolume::Room { half, .. }))
                if v.flags().0 & VisFlags::EXTERIOR == 0 =>
            {
                // A turned room's half extents are along its own axes.
                let half = if v.flags().0 & VisFlags::TURNED != 0 {
                    let row = |r: usize| {
                        let m = &item.matrix.m[r];
                        m[0].abs() * half.x + m[1].abs() * half.y + m[2].abs() * half.z
                    };
                    Vec3::new(row(0), row(1), row(2))
                } else {
                    half
                };
                let c = item.matrix.transform_point(Vec3::ZERO);
                Some(Aabb {
                    min: c - half,
                    max: c + half,
                })
            }
            _ => None,
        })
        .collect()
}

/// Triangles by the XZ cell they cover.
#[derive(Default)]
struct Bins {
    cells: BTreeMap<(i32, i32), Vec<u32>>,
    wide: Vec<u32>,
    triangles: Vec<[Vec3; 3]>,
    /// Beside each triangle: the heights its thing spans.
    spans: Vec<(f32, f32)>,
}

impl Bins {
    /// Keep `t`, findable within `grow` metres of it across XZ.
    fn add(&mut self, t: [Vec3; 3], grow: f32, span: (f32, f32)) {
        let (min, max) = around(&t);
        let index = self.triangles.len() as u32;
        self.triangles.push(t);
        self.spans.push(span);
        let at = |v: f32| (v / BIN).floor() as i32;
        let (x0, x1) = (at(min.x - grow), at(max.x + grow));
        let (z0, z1) = (at(min.z - grow), at(max.z + grow));
        if (i64::from(x1) - i64::from(x0) + 1) * (i64::from(z1) - i64::from(z0) + 1) > WIDE_BINS {
            self.wide.push(index);
            return;
        }
        for x in x0..=x1 {
            for z in z0..=z1 {
                self.cells.entry((x, z)).or_default().push(index);
            }
        }
    }

    /// The triangles that may reach `(x, z)`.
    fn near(&self, x: f32, z: f32) -> impl Iterator<Item = (&[Vec3; 3], (f32, f32))> {
        let key = ((x / BIN).floor() as i32, (z / BIN).floor() as i32);
        let here = self.cells.get(&key).map_or(&[][..], Vec::as_slice);
        here.iter()
            .chain(&self.wide)
            .map(|&i| (&self.triangles[i as usize], self.spans[i as usize]))
    }
}

/// Twice the signed area, across XZ, of `a`, `b` and `(x, z)`.
fn edge(a: Vec3, b: Vec3, x: f32, z: f32) -> f32 {
    (b.x - a.x) * (z - a.z) - (b.z - a.z) * (x - a.x)
}

/// The height of `t` at `(x, z)`, when the triangle covers the point.
fn height(t: &[Vec3; 3], x: f32, z: f32) -> Option<f32> {
    let area = edge(t[0], t[1], t[2].x, t[2].z);
    if area.abs() < 1e-9 {
        return None;
    }
    let w = [
        edge(t[1], t[2], x, z) / area,
        edge(t[2], t[0], x, z) / area,
        edge(t[0], t[1], x, z) / area,
    ];
    w.iter()
        .all(|&w| w >= 0.0)
        .then(|| t[0].y * w[0] + t[1].y * w[1] + t[2].y * w[2])
}

/// The distance across XZ from `(x, z)` to `t`, squared (0 inside it).
fn distance2(t: &[Vec3; 3], x: f32, z: f32) -> f32 {
    if height(t, x, z).is_some() {
        return 0.0;
    }
    let to_side = |a: Vec3, b: Vec3| {
        let (dx, dz) = (b.x - a.x, b.z - a.z);
        let len = dx * dx + dz * dz;
        let k = if len > 0.0 {
            (((x - a.x) * dx + (z - a.z) * dz) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (ex, ez) = (a.x + dx * k - x, a.z + dz * k - z);
        ex * ex + ez * ez
    };
    to_side(t[0], t[1])
        .min(to_side(t[1], t[2]))
        .min(to_side(t[2], t[0]))
}

/// Whether `p` is at a height a thing spanning `low..=high` keeps plants off.
fn level(p: Vec3, low: f32, high: f32, margin: f32) -> bool {
    p.y >= low - 0.5 && p.y <= high + margin + 0.25
}

/// What the scatter of one area asks of the scene.
struct Under<'a> {
    ground: Bins,
    off: Bins,
    /// Colliders with no model that plants keep off.
    off_boxes: Vec<Aabb>,
    rooms: &'a [Aabb],
    hand: Option<Hand>,
}

impl<'a> Under<'a> {
    fn new(
        input: &Input<'_, '_>,
        rules: &FoliageRules,
        area: &Aabb,
        rooms: &'a [Aabb],
    ) -> Under<'a> {
        let world: &World<'_> = input.world;
        let mut under = Under {
            ground: Bins::default(),
            off: Bins::default(),
            off_boxes: Vec::new(),
            rooms,
            hand: None,
        };
        let touches = |min: Vec3, max: Vec3| {
            min.x <= area.max.x && max.x >= area.min.x && min.z <= area.max.z && max.z >= area.min.z
        };
        let mut near = Vec::new();
        // (What covers a mesh area stands above it.)
        let mut with_cover = *area;
        with_cover.max.y += trino_scene::foliage::COVER_REACH;
        world.in_box(&with_cover, &mut near);
        // (Nothing grows on a leaf: it swings away from under the plant.)
        let leaf = within(&input.resolved.items, is_leaf);
        let stands = |i: u32| world.solid(i) && !leaf.get(i as usize).is_some_and(|l| *l);
        for &i in near.iter().filter(|&&i| stands(i)) {
            world.triangles(i, &mut |p, _, _, _| {
                let (min, max) = around(&p);
                if touches(min, max) {
                    under.ground.add(p, 0.0, (min.y, max.y));
                }
            });
        }
        if rules.keep_off.is_empty() {
            return under;
        }
        let layers = rules
            .keep_off
            .iter()
            .filter_map(|n| input.req.lib.physics.bit(n))
            .fold(0u16, |bits, b| bits | b);
        let margin = rules.margin;
        let tagged = within(&input.resolved.items, |i| {
            i.tags.iter().any(|t| rules.keep_off.contains(t))
        });
        let doors = rules.keep_off.iter().any(|n| n == "door");
        for (i, item) in input.resolved.items.iter().enumerate() {
            let named = tagged[i]
                || (doors && leaf[i])
                || item
                    .collider
                    .as_ref()
                    .is_some_and(|c| c.layer & layers != 0);
            if !named {
                continue;
            }
            if item.model.is_some() {
                // The whole thing's heights, so that what stands inside a
                // house is under its roof whether or not it has a floor.
                let mut all = Vec::new();
                let mut span = (f32::MAX, f32::MIN);
                world.triangles(i as u32, &mut |p, _, _, _| {
                    let (min, max) = around(&p);
                    span = (span.0.min(min.y), span.1.max(max.y));
                    all.push(p);
                });
                let grown = Vec3::new(margin, 0.0, margin);
                for p in all {
                    let (min, max) = around(&p);
                    if touches(min - grown, max + grown) {
                        under.off.add(p, margin, span);
                    }
                }
            } else if let Some(c) = &item.collider {
                under.off_boxes.push(c.world_aabb(&item.matrix));
            }
        }
        under
    }
}

impl ScatterWorld for Under<'_> {
    fn ground(&self, x: f32, z: f32, top: f32, bottom: f32) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for (t, _) in self.ground.near(x, z) {
            if let Some(y) = height(t, x, z)
                && y <= top
                && y >= bottom
                && best.is_none_or(|b| y > b.y)
            {
                best = Some(Hit {
                    y,
                    normal: (t[1] - t[0]).cross(t[2] - t[0]),
                });
            }
        }
        best
    }

    fn keep_off(&self, p: Vec3, _names: &[String], margin: f32) -> bool {
        let close = self.off.near(p.x, p.z).any(|(t, (low, high))| {
            level(p, low, high, margin) && distance2(t, p.x, p.z) <= margin * margin
        });
        close
            || self.off_boxes.iter().any(|b| {
                level(p, b.min.y, b.max.y, margin)
                    && p.x >= b.min.x - margin
                    && p.x <= b.max.x + margin
                    && p.z >= b.min.z - margin
                    && p.z <= b.max.z + margin
            })
    }

    fn painted(&self, p: Vec3) -> f32 {
        self.hand.as_ref().map_or(1.0, |h| {
            let at = h.local.point(p);
            if h.holes.takes(at) {
                0.0
            } else {
                h.paint.share(at.x, at.z)
            }
        })
    }

    fn indoors(&self, p: Vec3) -> bool {
        // (A room's floor is its box's bottom face: a hair of room for it.)
        const E: f32 = 0.01;
        self.rooms.iter().any(|r| {
            p.x >= r.min.x - E
                && p.x <= r.max.x + E
                && p.y >= r.min.y - E
                && p.y <= r.max.y + E
                && p.z >= r.min.z - E
                && p.z <= r.max.z + E
        })
    }
}

/// The species' meshes, read once.
#[derive(Default)]
struct Species(BTreeMap<String, Option<MeshData>>);

impl Species {
    fn get(&mut self, input: &Input<'_, '_>, model: &str) -> Option<&MeshData> {
        self.0
            .entry(model.to_string())
            .or_insert_with(|| {
                let bytes = input.req.meshes.tmdl(model)?;
                MeshData::from_tmdl(&bytes).ok()
            })
            .as_ref()
    }

    /// The farthest vertex of a model already read from its pivot.
    fn radius(&self, model: &str) -> f32 {
        self.0.get(model).and_then(Option::as_ref).map_or(0.0, |m| {
            let far = m.positions.iter().map(|p| {
                let [x, y, z] = *p;
                x * x + y * y + z * z
            });
            far.fold(0.0f32, f32::max).sqrt()
        })
    }

    /// Triangles of a model already read.
    fn tris(&self, model: &str) -> u64 {
        self.0
            .get(model)
            .and_then(Option::as_ref)
            .map_or(0, |m| (m.indices.len() / 3) as u64)
    }
}

/// A patch mesh being filled.
#[derive(Default)]
struct Patch {
    mesh: MeshData,
    plants: u32,
}

impl Patch {
    /// Append `source` as `plant` places it, about `centre`.
    fn add(&mut self, source: &MeshData, plant: &Plant, centre: Vec3) {
        let [r, g, b] = plant.tint;
        let placed = trino_core::foliage::Plant {
            pos: plant.pos,
            up: plant.up,
            yaw: plant.yaw,
            scale: plant.scale,
            tint: Color::rgb(r, g, b),
            rank: 0,
        };
        let m = placed.matrix();
        let normals = m.normal_map();
        let base = self.mesh.positions.len() as u32;
        for (i, &[x, y, z]) in source.positions.iter().enumerate() {
            let p = m.transform_point(Vec3::new(x, y, z)) - centre;
            self.mesh.positions.push([p.x, p.y, p.z]);
            let [nx, ny, nz] = source.normals[i];
            let n = normals.apply(Vec3::new(nx, ny, nz)).normalized();
            self.mesh.normals.push([n.x, n.y, n.z]);
            let c = source.colors[i];
            let mul = |a: u8, b: u8| ((u32::from(a) * u32::from(b) + 127) / 255) as u8;
            self.mesh
                .colors
                .push([mul(c[0], r), mul(c[1], g), mul(c[2], b), c[3]]);
        }
        self.mesh
            .indices
            .extend(source.indices.iter().map(|&i| base + i));
        self.plants += 1;
    }
}

/// A console's area: one mesh a patch, as ordinary nodes. Returns the patch
/// meshes made and their bytes.
fn merged(
    input: &Input<'_, '_>,
    item: &DrawItem,
    asked: &Asked<'_>,
    rules: &FoliageRules,
    planted: &[Plant],
    species: &mut Species,
    out: &mut Products,
) -> Result<(u32, u64), String> {
    let mut patches: BTreeMap<(i32, i32), Vec<&Plant>> = BTreeMap::new();
    for p in planted {
        let (px, pz) = p.patch();
        patches.entry((pz, px)).or_default().push(p);
    }
    let size = trino_core::foliage::PATCH_SIZE;
    let (mut made, mut bytes) = (0, 0);
    for ((pz, px), list) in patches {
        let low = list.iter().map(|p| p.pos.y).fold(f32::MAX, f32::min);
        let centre = Vec3::new((px as f32 + 0.5) * size, low, (pz as f32 + 0.5) * size);
        let mut parts = vec![Patch::default()];
        for plant in list {
            let model = &rules.species[plant.species as usize].model;
            let Some(source) = species.get(input, model) else {
                continue;
            };
            // (A mesh's indices are 16 bits.)
            let full = parts.last().is_some_and(|p| {
                p.plants > 0 && p.mesh.positions.len() + source.positions.len() > 65_535
            });
            if full {
                parts.push(Patch::default());
            }
            if let Some(part) = parts.last_mut() {
                part.add(source, plant, centre);
            }
        }
        for (k, part) in parts.into_iter().enumerate() {
            let name = input.name(&format!("{}|{px},{pz}|{k}", asked.identity));
            let tmdl = part.mesh.encode()?;
            let mut hash = super::key::Fnv::new();
            hash.bytes(&tmdl);
            made += 1;
            bytes += tmdl.len() as u64;
            let model = out.models.len();
            out.nodes.push(GenNode {
                name: format!("{} plants {px},{pz}", item.name),
                matrix: Mat34::from_trs(centre, Quat::IDENTITY, Vec3::new(1.0, 1.0, 1.0)),
                model: Some(model),
                cell: input.resolved.exterior_cell().unwrap_or(NO_CELL),
                material: None,
                params: ModelParams {
                    double_sided: true,
                    ..ModelParams::DEFAULT
                },
                surface: None,
                lod: vec![(CONSOLE_FAR, 0.0, None)],
                blob: None,
                alpha_cutoff: None,
                root: None,
                authored: None,
            });
            out.models.push(GenModel {
                id: ModelId(asset_id(&name)),
                name,
                kind: Kind::Foliage,
                hash: hash.0,
                tris: (part.mesh.indices.len() / 3) as u32,
                from: part.plants,
                groups: input.groups(),
                tmdl,
            });
        }
    }
    Ok((made, bytes))
}
