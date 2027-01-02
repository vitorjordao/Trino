//! The brush on a lawn (issue #374, ADR 0130 §11): the density of a
//! foliage area painted, and single plants taken out, with the paint brush of
//! [`super::brush`]: its ring, size, strength, falloff and one step of undo a
//! stroke. The file is `paint/<scene>/<entity>.plants.ron`, the one `cargo
//! xtask foliage paint` writes.
//!
//! A lawn is read once on a thread (its file, the ground under it, where its
//! plants stand) and again when any of that changes; a stroke paints in memory
//! and the view draws the painted cells and the holes over the ground.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, Color32, Pos2, Stroke as Line};
use trino_asset_pipeline::paint::{PaintMesh, Tool, instance_path, named_paths};
use trino_asset_pipeline::plant_paint::{
    Local, MAX_CELLS, MAX_OUT, PLANTS_SUFFIX, PlantPaint, PlantStroke, pick_plant,
};
use trino_asset_pipeline::products::{self, Kind, foliage_identity};
use trino_core::{Mat34, Vec3};
use trino_scene::art::{FoliageArea, FoliageDef};

use super::brush::{PaintKind, PaintedFile, box_of, other_scenes, ray_box, ray_triangle, vec};
use crate::gizmo::Proj;
use crate::theme;
use crate::viewport::{ViewAction, ViewInput};

/// Most painted cells the view draws.
const DRAWN_CELLS: usize = 20_000;
/// Most painted cells whose ground height is worked out.
const HEIGHTS: usize = 4_096;

/// What the brush does to a lawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlantTool {
    #[default]
    Density,
    /// Take the paint off: the rules' plants again.
    Erase,
    Smooth,
    /// Take single plants out.
    Take,
}

impl PlantTool {
    pub const ALL: [(PlantTool, &str, &str); 4] = [
        (
            PlantTool::Density,
            "Density",
            "Paint how much grows: 0 is bare",
        ),
        (
            PlantTool::Erase,
            "Erase",
            "Take the paint off: the rules' plants again",
        ),
        (PlantTool::Smooth, "Smooth", "Soften the painted edges"),
        (
            PlantTool::Take,
            "Take out",
            "Take single plants out: a click takes the one nearest the cursor",
        ),
    ];
}

/// The brush's settings for lawns, beside [`super::brush::Settings`] (which
/// has its size, strength and falloff).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    pub tool: PlantTool,
    /// The share of the rules' density painted, 0 (bare) to 1.
    pub density: f32,
}

/// The lawn the brush is on.
#[derive(Clone)]
pub struct Lawn {
    pub owner: Vec<usize>,
    pub name: String,
    /// What its products are named by ([`foliage_identity`]).
    identity: String,
    pub matrix: Mat34,
    pub def: FoliageDef,
    /// Where the area reaches, in the entity's XZ.
    half: (f32, f32),
}

impl Lawn {
    /// The lawn of the selected entity, if it is written in the scene.
    pub fn of(input: &ViewInput<'_>) -> Option<Lawn> {
        let path = input.selected?;
        let written = input.scene.get(path)?.foliage.is_some();
        let (index, item) = (input.resolved.items.iter().enumerate())
            .find(|(_, i)| i.owner == path && !i.from_prefab)
            .filter(|_| written)?;
        let def = item.art.as_ref()?.foliage.clone()?;
        let half = match &def.area {
            FoliageArea::Box(size) => (size[0] * 0.5, size[2] * 0.5),
            FoliageArea::Map { size, .. } => (size[0] * 0.5, size[1] * 0.5),
            FoliageArea::Mesh(model) => input
                .project
                .model_by_id(trino_core::ModelId(trino_core::asset_id(model)))
                .map_or((8.0, 8.0), |m| {
                    (
                        m.min[0].abs().max(m.max[0].abs()),
                        m.min[2].abs().max(m.max[2].abs()),
                    )
                }),
        };
        Some(Lawn {
            owner: path.to_vec(),
            name: item.name.clone(),
            identity: foliage_identity(&input.resolved.items, index),
            matrix: item.matrix,
            def,
            half,
        })
    }

    /// Where the ground is, without anything to hit: a box's floor.
    fn floor(&self) -> f32 {
        let at = |y: f32| self.matrix.transform_point(Vec3::new(0.0, y, 0.0)).y;
        match self.def.area {
            FoliageArea::Box(size) => at(-size[1] * 0.5),
            _ => at(0.0),
        }
    }

    /// Where the ray under `at` meets the floor, if within the area or
    /// `margin` metres of it.
    fn on_floor(&self, proj: &Proj, at: Pos2, margin: f32) -> Option<Vec3> {
        let (from, dir) = proj.ray(at);
        if dir.y.abs() < 1e-5 {
            return None;
        }
        let t = (self.floor() - from.y) / dir.y;
        let hit = (t > 0.0).then(|| from + dir * t)?;
        let local = Local::new(&self.matrix);
        let l = local.point(hit);
        let m = local.length(margin);
        (l.x.abs() <= self.half.0 + m && l.z.abs() <= self.half.1 + m).then_some(hit)
    }
}

/// What a lawn's brush works on, as the thread read it.
struct Loaded {
    lawn: Lawn,
    path: String,
    named: bool,
    /// The file as it was, `None` when there was none.
    was: Option<Vec<u8>>,
    paint: PlantPaint,
    local: Local,
    /// The triangles under the lawn, and their boxes.
    ground: Vec<(PaintMesh, [f32; 3], [f32; 3])>,
    plants: Vec<Vec3>,
    /// The ground's height at painted cells.
    heights: HashMap<(i32, i32), f32>,
    /// Why its file is not painted over.
    refused: Option<String>,
}

impl Loaded {
    /// Where the ray under `at` meets the ground, or else the floor.
    fn hit(&self, proj: &Proj, at: Pos2) -> Option<Vec3> {
        let (from, dir) = proj.ray(at);
        let mut best: Option<f32> = None;
        for (mesh, lo, hi) in &self.ground {
            let Some(enters) = ray_box(from, dir, *lo, *hi) else {
                continue;
            };
            if best.is_some_and(|b| enters > b) {
                continue;
            }
            let p = |v: u16| vec(mesh.positions[usize::from(v)]);
            for t in mesh.indices.as_chunks::<3>().0 {
                if let Some(d) = ray_triangle(from, dir, t.map(p))
                    && best.is_none_or(|b| d < b)
                {
                    best = Some(d);
                }
            }
        }
        match best {
            Some(d) => Some(from + dir * d),
            None => self.lawn.on_floor(proj, at, f32::MAX / 4.0),
        }
    }

    /// The highest ground under `(x, z)` (world), from `top` down.
    fn under(&self, x: f32, z: f32, top: f32) -> Option<f32> {
        let (from, dir) = (Vec3::new(x, top, z), Vec3::new(0.0, -1.0, 0.0));
        let mut best: Option<f32> = None;
        for (mesh, lo, hi) in &self.ground {
            if x < lo[0] || x > hi[0] || z < lo[2] || z > hi[2] {
                continue;
            }
            let p = |v: u16| vec(mesh.positions[usize::from(v)]);
            for t in mesh.indices.as_chunks::<3>().0 {
                if let Some(d) = ray_triangle(from, dir, t.map(p))
                    && best.is_none_or(|b| d < b)
                {
                    best = Some(d);
                }
            }
        }
        best.map(|d| top - d)
    }

    /// The heights of the painted cells not known yet.
    fn measure(&mut self) {
        let cell = self.paint.cell;
        let top = self.lawn.floor() + 64.0;
        let new: Vec<(i32, i32)> = (self.paint.cells().map(|(x, z, _)| (x, z)))
            .filter(|c| !self.heights.contains_key(c))
            .take(HEIGHTS.saturating_sub(self.heights.len()))
            .collect();
        for (x, z) in new {
            let middle = Vec3::new((x as f32 + 0.5) * cell, 0.0, (z as f32 + 0.5) * cell);
            let at = self.local.world(middle);
            let y = self
                .under(at.x, at.z, top)
                .unwrap_or_else(|| self.lawn.floor());
            self.heights.insert((x, z), y);
        }
    }
}

/// What the read of a lawn is of: another one reads it again.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    scene: PathBuf,
    owner: Vec<usize>,
    rev: u64,
    products: u64,
}

/// What the thread needs of the editor.
struct Job {
    lawn: Lawn,
    root: PathBuf,
    scene_path: PathBuf,
    /// The project's scenes, relative to its root.
    scenes: Vec<PathBuf>,
    /// The paint of the scene's lawns, with their owners.
    lawns: Vec<(Vec<usize>, String)>,
    /// This lawn's stroke that no file could take yet.
    held: Option<PaintedFile>,
    /// The meshes under the lawn: where each stands and its TMDL.
    ground: Vec<(Mat34, Arc<Vec<u8>>)>,
    /// The scene's `TFOL` blobs: where plants stand now.
    plants: Vec<(String, Arc<Vec<u8>>)>,
}

fn read(job: Job) -> Loaded {
    let mut ground = Vec::new();
    for (matrix, tmdl) in &job.ground {
        if let Ok(mesh) = PaintMesh::from_tmdl(tmdl) {
            let world = mesh.placed(matrix);
            let (lo, hi) = box_of(world.positions.iter().copied().map(vec));
            ground.push((world, lo, hi));
        }
    }
    // This lawn's own: a plant of another is not its to take.
    let manifest = trino_asset_pipeline::Manifest::load(&job.root.join("assets/manifest.toml"));
    let relative = (job.scene_path.strip_prefix(&job.root)).unwrap_or(&job.scene_path);
    let relative = relative.to_string_lossy().replace('\\', "/");
    let own = manifest.ok().map(|m| {
        let scene = products::scene_name(&m, &relative);
        products::gen_name(scene, Kind::Foliage, &job.lawn.identity)
    });
    let mut plants = Vec::new();
    for (_, blob) in (job.plants.iter()).filter(|(name, _)| own.as_ref() == Some(name)) {
        let Ok(foliage) = trino_core::foliage::Foliage::parse(blob) else {
            continue;
        };
        for patch in foliage.patches() {
            for run in patch.runs() {
                plants.extend(run.plants().map(|p| p.pos));
            }
        }
    }
    // Which file: its own, as the command line picks it. A lawn that shares
    // one (a duplicate, a scene saved under another name) starts from what
    // it holds and writes a file of its own.
    let named = job.lawn.def.paint.clone();
    let scene = (job.scene_path.file_name().and_then(|n| n.to_str()))
        .map_or("scene", |n| n.trim_end_matches(".scene.ron"));
    let wanted = format!("paint/{scene}/{}", job.lawn.name.replace('/', "."));
    let others = other_scenes(&job.root, &job.scene_path, &job.scenes);
    let others = named_paths(&others);
    let lawns: HashSet<&str> = (job.lawns.iter())
        .filter(|(owner, _)| *owner != job.lawn.owner)
        .map(|(_, p)| p.as_str())
        .collect();
    let taken = |p: &str| lawns.contains(p) || others.contains(p);
    let file = |p: &str| job.root.join(format!("{p}{PLANTS_SUFFIX}"));
    // A stroke that no file holds yet is painted over, not lost.
    let held = job.held;
    let path = match &held {
        Some(k) => k.path.clone(),
        None => instance_path(named.as_deref(), &wanted, taken, |p| file(p).exists()),
    };
    let kept = (held.as_ref()).map_or(named.as_deref() == Some(path.as_str()), |k| k.named);
    let shows = named.as_deref().unwrap_or(&path);
    let shown = match &held {
        Some(k) => Some(k.now.clone()),
        None => std::fs::read(file(shows)).ok(),
    };
    let mut paint = PlantPaint::default();
    let mut refused = None;
    if let Some(bytes) = &shown {
        match std::str::from_utf8(bytes)
            .map_err(|_| "not UTF-8".to_string())
            .and_then(PlantPaint::parse)
        {
            Ok(p) => paint = p,
            Err(e) => refused = Some(format!("{shows}{PLANTS_SUFFIX}: {e}: not painting over it")),
        }
    }
    let was = match held {
        Some(k) => k.was,
        None => shown.filter(|_| kept),
    };
    let local = Local::new(&job.lawn.matrix);
    let mut loaded = Loaded {
        lawn: job.lawn,
        named: kept,
        path,
        was,
        paint,
        local,
        ground,
        plants,
        heights: HashMap::new(),
        refused,
    };
    loaded.measure();
    loaded
}

/// The paint of every lawn of the scene, with who names it: those written in
/// it (hidden on this platform too) and its prefabs' parts.
fn lawn_paints(input: &ViewInput<'_>) -> Vec<(Vec<usize>, String)> {
    let mut paints: Vec<(Vec<usize>, String)> = (input.resolved.items.iter())
        .filter_map(|i| {
            let paint = i.art.as_ref()?.foliage.as_ref()?.paint.clone()?;
            Some((i.owner.clone(), paint))
        })
        .collect();
    input.scene.walk(|owner, e| {
        if let Some(paint) = e.foliage.as_ref().and_then(|f| f.paint.clone()) {
            paints.push((owner.to_vec(), paint));
        }
    });
    paints
}

/// A stroke going on.
struct Going {
    stroke: PlantStroke,
    /// The paint at the press, which Esc brings back.
    before: PlantPaint,
    changed: bool,
    last: Option<Pos2>,
    /// The plant this press took: one a press, and Esc stands it again.
    took: Option<Vec3>,
    /// The file could not hold more of the stroke.
    full: bool,
}

/// A press whose lawn is not read yet.
struct Pressed {
    path: Vec<(Pos2, f32)>,
    released: bool,
}

#[derive(Default)]
pub struct PlantBrush {
    loaded: Option<(Key, Loaded)>,
    coming: Option<(Key, Receiver<Loaded>)>,
    going: Option<Going>,
    pressed: Option<Pressed>,
    /// Where the brush is on the ground, for the ring.
    at: Option<Vec3>,
    /// What to tell the person, once.
    pub said: Vec<String>,
    /// Where the panel was drawn: a press there is the panel's.
    panel: Option<egui::Rect>,
    /// The read whose file does not parse, and why: not read again until
    /// something moves.
    refused: Option<(Key, String)>,
    /// A read on its way is left there, for tests.
    #[cfg(test)]
    pub hold: bool,
}

impl PlantBrush {
    pub fn painting(&self) -> bool {
        self.going.is_some() || self.pressed.is_some()
    }

    /// Whether the lawn is read, for tests.
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        self.loaded.is_some() && self.coming.is_none()
    }

    /// Whether a read is on its way, for tests.
    #[cfg(test)]
    pub fn reading(&self) -> bool {
        self.coming.is_some()
    }

    /// The plants standing within `r` metres of `(x, z)`, for tests.
    #[cfg(test)]
    pub fn near(&self, x: f32, z: f32, r: f32) -> Vec<Vec3> {
        let plants = self.loaded.iter().flat_map(|(_, l)| &l.plants);
        plants
            .filter(|p| (p.x - x).powi(2) + (p.z - z).powi(2) <= r * r)
            .copied()
            .collect()
    }

    /// Drop what is read and any stroke: the files moved under it (undo).
    pub fn forget(&mut self) {
        self.loaded = None;
        self.coming = None;
        self.going = None;
        self.pressed = None;
    }

    fn key(lawn: &Lawn, input: &ViewInput<'_>) -> Key {
        Key {
            scene: input.scene_path.to_path_buf(),
            owner: lawn.owner.clone(),
            rev: input.scene_rev,
            products: input.products.map_or(0, |o| o.key),
        }
    }

    /// Read the lawn on a thread when what it is of moved.
    fn keep(&mut self, ctx: &egui::Context, lawn: &Lawn, input: &ViewInput<'_>) {
        let key = Self::key(lawn, input);
        if self.loaded.as_ref().is_some_and(|(k, _)| *k == key)
            || self.coming.as_ref().is_some_and(|(k, _)| *k == key)
            || self.refused.as_ref().is_some_and(|(k, _)| *k == key)
        {
            return;
        }
        // A stroke goes on over what it started on.
        if self.going.is_some() {
            return;
        }
        if self
            .loaded
            .as_ref()
            .is_some_and(|(k, _)| k.owner != key.owner || k.scene != key.scene)
        {
            self.loaded = None;
        }
        let reach = lawn.half.0.max(lawn.half.1) * 2.0;
        let center = lawn.matrix.transform_point(Vec3::ZERO);
        let ground = (input.resolved.items.iter())
            .filter_map(|item| {
                let (id, _) = item.model.as_ref()?;
                let asset = input.project.model_by_id(*id)?;
                let (lo, hi) = box_of((0..8u8).map(|k| {
                    let pick = |axis: usize| {
                        if k & (1 << axis) == 0 {
                            asset.min[axis]
                        } else {
                            asset.max[axis]
                        }
                    };
                    item.matrix
                        .transform_point(Vec3::new(pick(0), pick(1), pick(2)))
                }));
                let near = lo[0] <= center.x + reach
                    && hi[0] >= center.x - reach
                    && lo[2] <= center.z + reach
                    && hi[2] >= center.z - reach;
                near.then(|| (item.matrix, asset.tmdl.clone()))
            })
            .collect();
        let job = Job {
            lawn: lawn.clone(),
            root: input.project.root.clone(),
            scene_path: input.scene_path.to_path_buf(),
            scenes: crate::scenes::list_cached(&input.project.root).to_vec(),
            lawns: lawn_paints(input),
            held: (input.kept.iter())
                .find(|k| {
                    k.kind == PaintKind::Plants
                        && k.item == lawn.name
                        && k.owner_in(input.scene).as_ref() == Some(&lawn.owner)
                })
                .cloned(),
            ground,
            plants: input.products.map_or_else(Vec::new, |o| o.foliage.clone()),
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // (The view may be gone.)
            let _ = tx.send(read(job));
            ctx.request_repaint();
        });
        self.coming = Some((key, rx));
    }

    fn take_loaded(&mut self) {
        // A stroke keeps what it started on: what came waits for its end.
        if self.going.is_some() {
            return;
        }
        #[cfg(test)]
        if self.hold {
            return;
        }
        let Some((key, rx)) = &self.coming else {
            return;
        };
        match rx.try_recv() {
            Ok(mut loaded) => {
                let key = key.clone();
                self.coming = None;
                // A file it could not read is not painted over.
                if let Some(why) = loaded.refused.take() {
                    self.said.push(why.clone());
                    self.refused = Some((key, why));
                    self.pressed = None;
                    self.loaded = None;
                    return;
                }
                self.loaded = Some((key, loaded));
            }
            Err(TryRecvError::Disconnected) => {
                self.coming = None;
                self.pressed = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// One dab of the stroke at `at`.
    fn dab(
        loaded: &mut Loaded,
        going: &mut Going,
        proj: &Proj,
        at: Pos2,
        pressure: f32,
        brush: &super::brush::Settings,
        plants: Settings,
    ) {
        let Some(center) = loaded.hit(proj, at) else {
            return;
        };
        let local = loaded.local.point(center);
        if plants.tool == PlantTool::Take {
            // A hand that moves is not a second click.
            let within = brush.radius.min(0.5);
            if going.took.is_none()
                && let Some((plant, r)) = pick_plant(&loaded.plants, center.x, center.z, within)
            {
                if loaded.paint.out_full() {
                    going.full = true;
                    return;
                }
                going.took = Some(plant);
                loaded.plants.retain(|&p| p != plant);
                let at = loaded.local.point(plant);
                going.changed |= loaded.paint.take(at, loaded.local.length(r));
            }
            return;
        }
        let radius = loaded.local.length(brush.radius);
        let changed = going.stroke.dab(
            &mut loaded.paint,
            local,
            radius,
            brush.falloff,
            brush.strength * pressure,
        );
        going.full |= going.stroke.full;
        if changed {
            going.changed = true;
            // New cells take the dab's height.
            let cell = loaded.paint.cell;
            let at = |v: f32| (v / cell).floor() as i32;
            let reach = radius + cell;
            let x = at(local.x - reach)..=at(local.x + reach);
            let z = at(local.z - reach)..=at(local.z + reach);
            for new in loaded.paint.cells_in(x, z) {
                loaded.heights.entry(new).or_insert(center.y);
            }
        }
    }

    /// Dabs from the last one to `at`, close enough that a quick drag leaves
    /// no gap.
    fn stroke_to(
        &mut self,
        proj: &Proj,
        at: Pos2,
        pressure: f32,
        brush: &super::brush::Settings,
        plants: Settings,
    ) {
        let (Some((_, loaded)), Some(going)) = (&mut self.loaded, &mut self.going) else {
            return;
        };
        let Some(last) = going.last else {
            going.last = Some(at);
            Self::dab(loaded, going, proj, at, pressure, brush, plants);
            return;
        };
        if at == last {
            return;
        }
        let steps = ((at - last).length() / 6.0).ceil().clamp(1.0, 24.0) as u32;
        for k in 1..=steps {
            let to = last + (at - last) * (k as f32 / steps as f32);
            Self::dab(loaded, going, proj, to, pressure, brush, plants);
        }
        going.last = Some(at);
    }

    fn start(&mut self, plants: Settings) {
        let Some((_, loaded)) = &self.loaded else {
            return;
        };
        let (tool, value) = match plants.tool {
            PlantTool::Density => (
                Tool::Paint,
                (plants.density.clamp(0.0, 1.0) * 255.0).round(),
            ),
            PlantTool::Erase => (Tool::Erase, 0.0),
            PlantTool::Smooth => (Tool::Smooth, 0.0),
            PlantTool::Take => (Tool::Paint, 255.0),
        };
        self.going = Some(Going {
            stroke: PlantStroke::new(&loaded.paint, tool, value as u8),
            before: loaded.paint.clone(),
            changed: false,
            last: None,
            took: None,
            full: false,
        });
    }

    /// The stroke is over: what it painted, to write.
    fn end(&mut self) -> Option<ViewAction> {
        let going = self.going.take()?;
        let (_, loaded) = self.loaded.as_mut()?;
        if going.full {
            self.said.push(format!(
                "{}: its paint file is full ({MAX_CELLS} painted cells, {MAX_OUT} plants out): \
                 nothing more goes in",
                loaded.lawn.name
            ));
        }
        if !going.changed || loaded.paint == going.before {
            return None;
        }
        // A read on its way took the file before this stroke.
        self.coming = None;
        let now = loaded.paint.write().into_bytes();
        let was = loaded.was.replace(now.clone());
        let named = std::mem::replace(&mut loaded.named, true);
        Some(ViewAction::Paint(vec![PaintedFile {
            owner: loaded.lawn.owner.clone(),
            item: loaded.lawn.name.clone(),
            owner_name: String::new(),
            path: loaded.path.clone(),
            named,
            was,
            now,
            kind: PaintKind::Plants,
        }]))
    }

    /// The pointer on the view, while the brush is on a lawn. `true` when it
    /// is the brush's.
    #[allow(clippy::too_many_arguments)]
    pub fn input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        proj: &Proj,
        input: &ViewInput<'_>,
        lawn: &Lawn,
        brush: &super::brush::Settings,
        plants: Settings,
        actions: &mut Vec<ViewAction>,
    ) -> bool {
        self.keep(ui.ctx(), lawn, input);
        self.take_loaded();
        let key = Self::key(lawn, input);
        let (pos, down, alt, escape, away) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_down(),
                i.modifiers.alt,
                i.key_pressed(egui::Key::Escape),
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(false))),
            )
        });
        let pressure = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Touch { force, .. } => *force,
                _ => None,
            })
        });
        let pressure = pressure.map_or(1.0, |f| f.clamp(0.05, 1.0));
        // A scene that changed under a stroke has its entities elsewhere.
        let moved = self.going.is_some()
            && self
                .loaded
                .as_ref()
                .is_some_and(|(k, _)| k.rev != input.scene_rev);
        if moved {
            self.said
                .push("the scene changed under the brush: the stroke is dropped".to_string());
        }
        if self.painting() && (escape || away || moved) {
            if let (Some(going), Some((_, loaded))) = (self.going.take(), &mut self.loaded) {
                loaded.paint = going.before;
                loaded.plants.extend(going.took);
            }
            self.pressed = None;
            return true;
        }
        let pressed = ui.input(|i| i.pointer.primary_pressed())
            && response.contains_pointer()
            && pos.is_some_and(|p| !self.panel.is_some_and(|r| r.contains(p)));
        if !self.painting() && pressed && !alt {
            let Some(start) = pos else { return false };
            // Off the lawn, the click picks as always.
            if lawn.on_floor(proj, start, brush.radius).is_none()
                && self.loaded.as_ref().is_none_or(|(_, l)| {
                    l.hit(proj, start).is_none_or(|h| {
                        let p = l.local.point(h);
                        p.x.abs() > lawn.half.0 || p.z.abs() > lawn.half.1
                    })
                })
            {
                return false;
            }
            if let Some((_, why)) = self.refused.as_ref().filter(|(k, _)| *k == key) {
                self.said.push(why.clone());
                return true;
            }
            self.pressed = Some(Pressed {
                path: vec![(start, pressure)],
                released: false,
            });
        }
        if let Some(press) = &mut self.pressed {
            if !press.released {
                if let Some(at) = pos
                    && press.path.last().is_none_or(|(p, _)| *p != at)
                {
                    press.path.push((at, pressure));
                }
                press.released = !down;
            }
            // Wait for the lawn as the scene has it now: a stroke over an
            // older read is dropped, or writes over what came since.
            let current = self.loaded.as_ref().is_some_and(|(k, _)| {
                k.scene == key.scene && k.owner == key.owner && k.rev == key.rev
            });
            if !current {
                ui.ctx().request_repaint();
                return true;
            }
            let press = self.pressed.take().expect("just there");
            if self.going.is_none() {
                self.start(plants);
            }
            for (at, pressure) in press.path {
                self.stroke_to(proj, at, pressure, brush, plants);
            }
            if press.released {
                actions.extend(self.end());
            }
            ui.ctx().request_repaint();
            return true;
        }
        self.at = response
            .hover_pos()
            .and_then(|at| self.loaded.as_ref().and_then(|(_, l)| l.hit(proj, at)));
        if self.going.is_some() {
            if let Some(at) = pos {
                self.stroke_to(proj, at, pressure, brush, plants);
            }
            if !down {
                actions.extend(self.end());
            }
            ui.ctx().request_repaint();
            return true;
        }
        false
    }

    /// The painted cells, the holes and the ring.
    pub fn draw(
        &self,
        painter: &egui::Painter,
        proj: &Proj,
        brush: &super::brush::Settings,
        plants: Settings,
        hover: Option<Pos2>,
    ) {
        if let Some((_, l)) = &self.loaded {
            let cell = l.paint.cell;
            let floor = l.lawn.floor();
            for (x, z, v) in l.paint.cells().take(DRAWN_CELLS) {
                let y = l.heights.get(&(x, z)).copied().unwrap_or(floor);
                let corner = |dx: i32, dz: i32| {
                    let at = Vec3::new((x + dx) as f32 * cell, 0.0, (z + dz) as f32 * cell);
                    let w = l.local.world(at);
                    proj.project(Vec3::new(w.x, y + 0.02, w.z))
                };
                if let (Some(a), Some(b), Some(c), Some(d)) =
                    (corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1))
                {
                    let alpha = (u32::from(255 - v) * 120 / 255) as u8;
                    painter.add(egui::Shape::convex_polygon(
                        vec![a, b, c, d],
                        Color32::from_rgba_unmultiplied(230, 120, 60, alpha),
                        Line::NONE,
                    ));
                }
            }
            for hole in &l.paint.out {
                let (x, y, z) = hole.at;
                let w = l.local.world(Vec3::new(x, y, z));
                let rim = l.local.world(Vec3::new(x + hole.r, y, z));
                if let (Some(c), Some(r)) = (proj.project(w), proj.project(rim)) {
                    let radius = (r - c).length().max(3.0);
                    painter.circle_stroke(
                        c,
                        radius,
                        Line::new(1.5, Color32::from_rgb(240, 90, 90)),
                    );
                }
            }
        }
        let color = match plants.tool {
            PlantTool::Erase => Color32::from_rgb(230, 110, 110),
            PlantTool::Take => Color32::from_rgb(240, 90, 90),
            _ => Color32::from_rgb(240, 220, 150),
        };
        let right = Vec3::new(proj.view.m[0][0], proj.view.m[0][1], proj.view.m[0][2]);
        let radius_m = match plants.tool {
            PlantTool::Take => brush.radius.min(0.5),
            _ => brush.radius,
        };
        let (center, radius) = match self.at.and_then(|at| Some((at, proj.project(at)?))) {
            Some((at, center)) => {
                let rim = proj.project(at + right * radius_m);
                (center, rim.map_or(12.0, |p| (p - center).length()))
            }
            None => match hover {
                Some(at) => (at, 12.0),
                None => return,
            },
        };
        painter.circle_stroke(center, radius, Line::new(1.5, color));
        if brush.falloff > 0.0 && plants.tool != PlantTool::Take {
            let inner = radius * (1.0 - brush.falloff);
            painter.circle_stroke(center, inner, Line::new(1.0, color.gamma_multiply(0.45)));
        }
    }

    /// The lawn brush's rows of the brush panel.
    pub fn rows(ui: &mut egui::Ui, brush: &mut super::brush::Settings, plants: &mut Settings) {
        ui.horizontal(|ui| {
            for (tool, name, tip) in PlantTool::ALL {
                ui.selectable_value(&mut plants.tool, tool, name)
                    .on_hover_text(tip);
            }
        });
        if plants.tool == PlantTool::Density {
            ui.add(theme::view_slider(&mut plants.density, 0.0..=1.0).text("density"));
        }
        let radius = theme::view_slider(&mut brush.radius, 0.05..=20.0);
        ui.add(radius.logarithmic(true).text("size"));
        if plants.tool != PlantTool::Take {
            ui.add(theme::view_slider(&mut brush.strength, 0.0..=1.0).text("strength"));
            ui.add(theme::view_slider(&mut brush.falloff, 0.0..=1.0).text("falloff"));
        }
    }

    /// Where the panel was drawn.
    pub fn panel_at(&mut self, rect: Option<egui::Rect>) {
        self.panel = rect;
    }
}
