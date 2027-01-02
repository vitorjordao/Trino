//! The paint brush of the Scene view (issue #372, ADR 0128): masks painted on
//! the selected instances, over the triangles of the model they draw.
//!
//! The press hands the chosen instances to a thread that loads them (their
//! meshes, their files) while the pointer's way is kept; the stroke then
//! paints in memory: the painted instance draws the brush's own mask, made
//! from its automatic masks (worked out on the same thread) and the paint. When the button goes up the app writes the `.tpnt` files and
//! the scene's `paint:` lines as one undo step ([`ViewAction::Paint`]), and the
//! products take over once they are made again.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::theme;
use eframe::egui::{self, Color32, Pos2, Stroke as Line};
use trino_asset_pipeline::paint::{
    Channel, Paint, PaintMesh, Stroke, Texel, Tool, files_ending, fill, instance_path, mask_blob,
    named_paths, own_surfaces, paint_over, push_mask, texts_without, transfer,
};
use trino_asset_pipeline::products::masks::auto_surfaces;
use trino_asset_pipeline::products::{MapMeshes, World};
use trino_core::paint::{PLAIN_SURF, own_section};
use trino_core::{Mat34, ModelId, Vec3, asset_id};
use trino_scene::Resolved;
use trino_scene::art::AutoMask;

use super::plant_brush;
use crate::gizmo::Proj;
use crate::viewport::{ViewAction, ViewInput};

/// What the brush paints and how, kept from one stroke to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub channel: Channel,
    pub tool: Tool,
    /// The amount it paints, 0 to 1 (not for [`Channel::Entry`]).
    pub value: f32,
    /// The surface entry it paints, for [`Channel::Entry`].
    pub entry: u8,
    /// In world units.
    pub radius: f32,
    pub strength: f32,
    /// How much of the radius fades out, 0 to 1.
    pub falloff: f32,
    /// Also the sides turned away from the eye.
    pub through: bool,
    /// On a lawn that has a model too, paint its plants, not its masks.
    pub on_plants: bool,
    /// What it does to a lawn's plants.
    pub plants: plant_brush::Settings,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            channel: Channel::Dirt,
            tool: Tool::Paint,
            value: 1.0,
            entry: 1,
            radius: 0.75,
            strength: 1.0,
            falloff: 0.5,
            through: false,
            on_plants: true,
            plants: Default::default(),
        }
    }
}

impl Settings {
    fn byte(&self) -> u8 {
        match self.channel {
            Channel::Entry => self.entry.min(15),
            _ => (self.value.clamp(0.0, 1.0) * 255.0).round() as u8,
        }
    }
}

/// What a press hands the thread that loads its stroke.
struct Job {
    resolved: Resolved,
    /// The items of `resolved` to paint.
    chosen: Vec<usize>,
    /// The scene's own `paint:` lines.
    lines: Vec<(Vec<usize>, String)>,
    /// The strokes no paint file holds yet.
    kept: Vec<PaintedFile>,
    models: BTreeMap<String, Arc<Vec<u8>>>,
    /// The tmdl of each chosen item's model.
    own: HashMap<u32, Arc<Vec<u8>>>,
    root: PathBuf,
    scene_path: PathBuf,
    /// The project's scenes, relative to its root.
    scenes: Vec<PathBuf>,
    settings: Settings,
}

/// What the loading thread sends: the instances first, their automatic masks
/// once they are worked out.
enum Loaded {
    Instances(Vec<Instance>, Vec<String>),
    Auto(Surfaces),
}

/// A stroke whose instances are on their way.
struct Loading {
    /// Where the pointer has been since the press, and how hard.
    path: Vec<(Pos2, f32)>,
    released: bool,
    /// The Fill button's, not a stroke's.
    fill: bool,
}

/// The other scenes and prefabs of the project, which may name a paint file.
pub(super) fn other_scenes(root: &Path, scene_path: &Path, scenes: &[PathBuf]) -> Vec<String> {
    // The document's own files: the scene's, and its parts'.
    let mut own = vec![scene_path.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(scene_path)
        && let Ok(written) = trino_scene::Scene::from_ron(&text)
    {
        let part = |p: &String| trino_scene::level::part_file(scene_path, p);
        own.extend(written.parts.iter().map(part));
    }
    let mut files: Vec<PathBuf> = scenes.iter().map(|p| root.join(p)).collect();
    files.extend(files_ending(&root.join("prefabs"), ".prefab.ron"));
    texts_without(&files, &own)
}

/// Each instance's automatic surface, as the thread hands them back.
type Surfaces = Vec<(usize, Vec<[u8; 4]>)>;

/// One instance being painted.
struct Instance {
    item: usize,
    owner: Vec<usize>,
    name: String,
    model: ModelId,
    world: PaintMesh,
    /// The box around `world`.
    lo: [f32; 3],
    hi: [f32; 3],
    /// The `paint:` path, and whether the scene names it already.
    path: String,
    named: bool,
    /// The file it showed, another instance's too: its own starts as a copy.
    shared: Option<String>,
    /// The file as it was, `None` when there was none.
    was: Option<Vec<u8>>,
    paint: Paint,
    stroke: Stroke,
    /// What the model itself says of each vertex.
    own: Vec<[u8; 4]>,
    /// That, and the automatic masks over it once they are worked out.
    base: Vec<[u8; 4]>,
    auto: Vec<AutoMask>,
    /// It starts from a stroke no file holds yet.
    held: bool,
    changed: bool,
    /// The preview is behind the paint.
    stale: bool,
}

/// What a painted file holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintKind {
    /// Masks of a model's vertices (`.tpnt`).
    #[default]
    Mask,
    /// A lawn's density and taken out plants (`.plants.ron`, issue #374).
    Plants,
}

impl PaintKind {
    /// The file of the `paint:` path.
    pub fn file(self, path: &str) -> String {
        match self {
            PaintKind::Mask => format!("{path}.tpnt"),
            PaintKind::Plants => {
                format!("{path}{}", trino_asset_pipeline::plant_paint::PLANTS_SUFFIX)
            }
        }
    }
}

/// One painted file of a finished stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedFile {
    /// The entity's index path in the scene, and the item's name path.
    pub owner: Vec<usize>,
    pub item: String,
    /// The entity's draw name: what it is found by once the list moved. The
    /// editor fills it in when the stroke arrives.
    pub owner_name: String,
    /// The `paint:` path, without the extension.
    pub path: String,
    /// The scene names it already.
    pub named: bool,
    pub was: Option<Vec<u8>>,
    pub now: Vec<u8>,
    pub kind: PaintKind,
}

impl PaintedFile {
    /// Whether it is the item `item` of the entity at `owner`.
    fn is_of(&self, owner: &[usize], item: &str) -> bool {
        self.owner == owner && self.item == item
    }

    /// Whether `other` painted the same instance.
    pub fn same_instance(&self, other: &PaintedFile) -> bool {
        self.item == other.item && self.path == other.path
    }

    /// Where the entity is in `scene`: at its index path, or, once entities
    /// were added or deleted before it, wherever its name is now. `None`:
    /// deleted or renamed.
    pub fn owner_in(&self, scene: &trino_scene::Scene) -> Option<Vec<usize>> {
        match scene.draw_name(&self.owner) {
            Some(name) if name == self.owner_name => Some(self.owner.clone()),
            _ => scene.find_draw_name(&self.owner_name),
        }
    }
}

/// The mask an instance shows while it is painted, and until the products
/// have what was painted.
struct Preview {
    item: usize,
    id: u32,
    /// To upload; taken once it is.
    blob: Option<Vec<u8>>,
}

pub struct Brush {
    pub on: bool,
    pub settings: Settings,
    /// The instances of the stroke going on.
    stroke: Vec<Instance>,
    /// The scene they are places in ([`ViewInput::scene_rev`] at the press).
    over: u64,
    /// Where the stroke's last dab fell on screen.
    last: Option<Pos2>,
    /// Where the brush is over a surface, for the ring.
    at: Option<Vec3>,
    previews: Vec<Preview>,
    /// The products' key when the stroke ended: another one has its paint.
    ended_over: Option<u64>,
    /// The instances and automatic masks of the stroke, on their way.
    coming: Option<Receiver<Loaded>>,
    loading: Option<Loading>,
    /// Fill was pressed in the panel.
    pub fill: bool,
    /// Where the panel was drawn: a press there is the panel's.
    panel: egui::Rect,
    /// The brush on a lawn (issue #374).
    pub lawn: Box<plant_brush::PlantBrush>,
    /// Whether the selection is a lawn, and one with a model too.
    over_lawn: Option<bool>,
    /// Raised by every change of what the view draws.
    pub version: u64,
    /// What to tell the person, once.
    pub said: Vec<String>,
}

impl Default for Brush {
    fn default() -> Self {
        Brush {
            on: false,
            settings: Settings::default(),
            stroke: Vec::new(),
            over: 0,
            last: None,
            at: None,
            previews: Vec::new(),
            ended_over: None,
            coming: None,
            loading: None,
            fill: false,
            panel: egui::Rect::NOTHING,
            lawn: Default::default(),
            over_lawn: None,
            version: 0,
            said: Vec::new(),
        }
    }
}

impl Brush {
    /// The mask the brush draws over `item`, if it draws one.
    pub fn mask(&self, item: usize) -> Option<u32> {
        self.previews.iter().find(|p| p.item == item).map(|p| p.id)
    }

    /// The masks to give the renderer before it draws.
    pub fn uploads(&mut self) -> Vec<(u32, Vec<u8>)> {
        (self.previews.iter_mut())
            .filter_map(|p| p.blob.take().map(|b| (p.id, b)))
            .collect()
    }

    pub fn painting(&self) -> bool {
        !self.stroke.is_empty() || self.loading.is_some() || self.lawn.painting()
    }

    /// Whether the stroke's instances are here, for tests.
    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        !self.stroke.is_empty()
    }

    /// Whether the view still draws the brush's own masks over the
    /// products', for tests.
    #[cfg(test)]
    pub fn previewing(&self) -> bool {
        !self.previews.is_empty()
    }

    /// Whether the view draws the brush's mask `id`.
    pub fn shows(&self, id: u32) -> bool {
        self.previews.iter().any(|p| p.id == id)
    }

    /// The renderer lost what it held (another profile): send it again.
    pub fn forget(&mut self) {
        self.lawn.forget();
        self.stroke.clear();
        self.loading = None;
        self.coming = None;
        self.previews.clear();
        self.version += 1;
    }

    /// The products of key `key` are shown: once it is not the one the last
    /// stroke was painted over, theirs is the paint to draw.
    pub fn products(&mut self, key: Option<u64>) {
        if !self.painting() && !self.previews.is_empty() && key.is_some() && key != self.ended_over
        {
            self.previews.clear();
            self.version += 1;
        }
    }

    /// The items of the selected entities that draw a model.
    fn chosen(input: &ViewInput<'_>) -> Vec<usize> {
        let selected: Vec<&[usize]> = (input.selected.into_iter())
            .chain(input.extra.iter().map(Vec::as_slice))
            .collect();
        (input.resolved.items.iter().enumerate())
            .filter(|(_, item)| {
                item.model.is_some() && selected.iter().any(|s| item.owner.starts_with(s))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// How far the ray under `at` goes to the nearest box of the `chosen`
    /// items: what says whose a press is, before their meshes are read.
    fn nearest_box(input: &ViewInput<'_>, chosen: &[usize], proj: &Proj, at: Pos2) -> Option<f32> {
        let (from, dir) = proj.ray(at);
        let enters = chosen.iter().filter_map(|&i| {
            let item = &input.resolved.items[i];
            let model = item.model.as_ref().map(|(id, _)| *id);
            let asset = model.and_then(|id| input.project.model_by_id(id))?;
            let (lo, hi) = box_of(corners(&item.matrix, asset.min, asset.max));
            ray_box(from, dir, lo, hi)
        });
        enters.min_by(f32::total_cmp)
    }

    /// Load the `chosen` instances and their automatic masks away from the
    /// frame.
    fn load(&mut self, ctx: &egui::Context, input: &ViewInput<'_>, chosen: Vec<usize>) {
        let own = (chosen.iter())
            .filter_map(|&i| input.resolved.items[i].model.as_ref())
            .filter_map(|(id, _)| {
                let asset = input.project.model_by_id(*id)?;
                Some((id.0, asset.tmdl.clone()))
            })
            .collect();
        let job = Job {
            resolved: input.resolved.clone(),
            chosen,
            lines: (input.scene.paint_lines().into_iter())
                .map(|(owner, path)| (owner, path.to_string()))
                .collect(),
            // (Each where its entity is now; one with no entity matches no
            // item, and still keeps its file's name to itself.)
            kept: (input.kept.iter())
                .map(|k| PaintedFile {
                    owner: k.owner_in(input.scene).unwrap_or_default(),
                    ..k.clone()
                })
                .collect(),
            models: (input.project.models.values())
                .map(|m| (m.logical.clone(), m.tmdl.clone()))
                .collect(),
            own,
            root: input.project.root.clone(),
            scene_path: input.scene_path.to_path_buf(),
            scenes: crate::scenes::list_cached(&input.project.root).to_vec(),
            settings: self.settings,
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (instances, said) = gather(&job);
            let wanted: Vec<_> = (instances.iter())
                .filter(|i| !i.auto.is_empty())
                .map(|i| (i.item, i.world.clone(), i.auto.clone(), i.base.clone()))
                .collect();
            // (The stroke may be over.)
            let _ = tx.send(Loaded::Instances(instances, said));
            ctx.request_repaint();
            if wanted.is_empty() {
                return;
            }
            let meshes = MapMeshes {
                models: &job.models,
                project: &job.root,
            };
            let world = World::new(&job.resolved, &meshes);
            let made = (wanted.iter())
                .map(|(item, mesh, masks, own)| {
                    let item = *item;
                    let surf = auto_surfaces(&world, item as u32, mesh, masks, own.clone());
                    (item, surf)
                })
                .collect();
            let _ = tx.send(Loaded::Auto(made));
            ctx.request_repaint();
        });
        self.coming = Some(rx);
    }

    /// Take what the loading thread sent; instances that just arrived are
    /// painted over the way the pointer went meanwhile.
    fn take_loaded(&mut self, proj: &Proj, input: &ViewInput<'_>, actions: &mut Vec<ViewAction>) {
        loop {
            let got = match self.coming.as_ref().map(Receiver::try_recv) {
                Some(Ok(got)) => got,
                Some(Err(TryRecvError::Disconnected)) => {
                    self.coming = None;
                    // A thread that died leaves no stroke waiting for ever.
                    self.loading = None;
                    return;
                }
                _ => return,
            };
            match got {
                Loaded::Auto(made) => {
                    for (item, base) in made {
                        if let Some(i) = self.stroke.iter_mut().find(|i| i.item == item)
                            && i.base.len() == base.len()
                        {
                            i.base = base;
                            // Only a painted one has a preview to make again:
                            // the others show the products' mask.
                            i.stale |= i.changed;
                        }
                    }
                }
                Loaded::Instances(instances, said) => {
                    let Some(loading) = self.loading.take() else {
                        continue;
                    };
                    self.said.extend(said);
                    self.stroke = instances;
                    if loading.fill {
                        self.fill_all();
                    }
                    let mut path = loading.path.into_iter();
                    if let Some((at, pressure)) = path.next() {
                        self.last = Some(at);
                        self.dab(proj, at, pressure);
                        for (at, pressure) in path {
                            self.stroke_to(proj, at, pressure);
                        }
                    }
                    self.show();
                    if loading.released {
                        actions.extend(self.end(input));
                        return;
                    }
                }
            }
        }
    }

    /// Where the ray under `at` meets the nearest of the instances, on a side
    /// that faces it.
    fn hit(instances: &[Instance], proj: &Proj, at: Pos2) -> Option<Vec3> {
        let (from, dir) = proj.ray(at);
        let mut best: Option<f32> = None;
        for i in instances {
            let Some(enters) = ray_box(from, dir, i.lo, i.hi) else {
                continue;
            };
            if best.is_some_and(|b| enters > b) {
                continue;
            }
            let p = |v: u16| vec(i.world.positions[usize::from(v)]);
            let n = |v: u16| vec(i.world.normals[usize::from(v)]);
            for t in i.world.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(p);
                let says = n(t[0]) + n(t[1]) + n(t[2]);
                if says.dot(dir) >= 0.0 {
                    continue;
                }
                if let Some(d) = ray_triangle(from, dir, [a, b, c])
                    && best.is_none_or(|b| d < b)
                {
                    best = Some(d);
                }
            }
        }
        best.map(|d| from + dir * d)
    }

    fn dab(&mut self, proj: &Proj, at: Pos2, pressure: f32) {
        let Some(center) = Self::hit(&self.stroke, proj, at) else {
            return;
        };
        let s = self.settings;
        let eye = (!s.through).then(|| array(proj.eye));
        for i in &mut self.stroke {
            if box_distance(center, i.lo, i.hi) > s.radius {
                continue;
            }
            if i.stroke.dab(
                &mut i.paint,
                &i.world,
                array(center),
                s.radius,
                s.falloff,
                s.strength * pressure,
                eye,
            ) {
                i.changed = true;
                i.stale = true;
            }
        }
    }

    /// Dabs from the last one to `at`, close enough that a quick drag leaves
    /// no gap.
    fn stroke_to(&mut self, proj: &Proj, at: Pos2, pressure: f32) {
        let Some(last) = self.last else { return };
        if at == last {
            return;
        }
        let steps = ((at - last).length() / 6.0).ceil().clamp(1.0, 24.0) as u32;
        for k in 1..=steps {
            let to = last + (at - last) * (k as f32 / steps as f32);
            self.dab(proj, to, pressure);
        }
        self.last = Some(at);
    }

    /// The previews of the instances whose paint moved on.
    fn show(&mut self) {
        for i in &mut self.stroke {
            if !std::mem::take(&mut i.stale) {
                continue;
            }
            let mut surf = i.base.clone();
            for (v, s) in surf.iter_mut().enumerate() {
                paint_over(s, &i.paint, v);
            }
            let id = asset_id(&format!("brush/{}", i.path));
            let mut blob = mask_blob(i.model, &surf);
            // (A palette model's own surfaces, for a console view's twin.)
            if i.own.iter().any(|&s| s != PLAIN_SURF) {
                push_mask(&mut blob, own_section(i.model), &i.own);
            }
            let blob = Some(blob);
            self.version += 1;
            match self.previews.iter_mut().find(|p| p.item == i.item) {
                Some(p) => (p.id, p.blob) = (id, blob),
                None => self.previews.push(Preview {
                    item: i.item,
                    id,
                    blob,
                }),
            }
        }
    }

    /// The stroke is over: what it painted, to write.
    fn end(&mut self, input: &ViewInput<'_>) -> Option<ViewAction> {
        self.last = None;
        // (Automatic masks not here yet come with the products.)
        self.coming = None;
        self.ended_over = input.products.map(|o| o.key);
        let (mut changed, rest): (Vec<Instance>, Vec<Instance>) =
            (std::mem::take(&mut self.stroke).into_iter()).partition(|i| i.changed);
        // Freeing hundreds of untouched meshes is time off the frame.
        std::thread::spawn(move || drop(rest));
        for i in &mut changed {
            i.paint.trim();
        }
        // Nothing painted on an instance that had no file.
        changed.retain(|i| i.held || i.was.is_some() || i.shared.is_some() || !i.paint.is_empty());
        for i in &changed {
            if let Some(shared) = &i.shared {
                self.said.push(format!(
                    "{}: {shared}.tpnt is another instance's too: it has its own now, {}.tpnt",
                    i.name, i.path
                ));
            }
        }
        let files: Vec<PaintedFile> = (changed.iter().zip(written(&changed)))
            .filter(|(i, now)| i.held || i.was.as_deref() != Some(&now[..]))
            .map(|(i, now)| PaintedFile {
                owner: i.owner.clone(),
                item: i.name.clone(),
                owner_name: String::new(),
                path: i.path.clone(),
                named: i.named,
                was: i.was.clone(),
                now,
                kind: PaintKind::Mask,
            })
            .collect();
        (!files.is_empty()).then_some(ViewAction::Paint(files))
    }

    /// Fill the loaded instances with the channel's value.
    fn fill_all(&mut self) {
        let s = self.settings;
        let cover = match s.tool {
            Tool::Erase => 0,
            _ => 255,
        };
        let texel = Texel {
            value: s.byte(),
            cover,
        };
        for i in &mut self.stroke {
            if fill(&mut i.paint, &i.world, s.channel, texel, None) > 0 {
                i.changed = true;
                i.stale = true;
            }
        }
    }

    /// The pointer on the view, while the brush is on. `true` when it is the
    /// brush's: nothing is picked or box selected under it.
    pub fn input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        proj: &Proj,
        input: &ViewInput<'_>,
        actions: &mut Vec<ViewAction>,
    ) -> bool {
        // A lawn's plants are painted on the ground under it (issue #374).
        let lawn = plant_brush::Lawn::of(input);
        self.over_lawn = lawn
            .as_ref()
            .map(|l| !Self::chosen(input).is_empty() && !l.name.is_empty());
        let on_plants = lawn.filter(|_| self.over_lawn != Some(true) || self.settings.on_plants);
        if let Some(lawn) = on_plants {
            self.fill = false;
            let s = self.settings;
            let used = self
                .lawn
                .input(ui, response, proj, input, &lawn, &s, s.plants, actions);
            self.said.append(&mut self.lawn.said);
            return used;
        }
        if std::mem::take(&mut self.fill) && !self.painting() {
            if input.selected.is_none() {
                self.said.push("select what to fill".to_string());
            }
            let chosen = Self::chosen(input);
            if !chosen.is_empty() {
                self.over = input.scene_rev;
                self.previews.clear();
                self.load(ui.ctx(), input, chosen);
                self.loading = Some(Loading {
                    path: Vec::new(),
                    released: true,
                    fill: true,
                });
            }
        }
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
        // A pen's or a screen's force scales the strength.
        let pressure = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Touch { force, .. } => *force,
                _ => None,
            })
        });
        let pressure = pressure.map_or(1.0, |f| f.clamp(0.05, 1.0));
        // A scene reloaded from outside (or edited by a key) has its entities
        // elsewhere: the stroke's places are of the scene it started on.
        let moved = self.painting() && input.scene_rev != self.over;
        if moved {
            self.said
                .push("the scene changed under the brush: the stroke is dropped".to_string());
        }
        if self.painting() && (escape || away || moved) {
            // Esc puts the stroke back.
            self.forget();
            return true;
        }
        self.take_loaded(proj, input, actions);
        // The press itself, on the view and not on the panel over it.
        let pressed = ui.input(|i| i.pointer.primary_pressed())
            && response.contains_pointer()
            && pos.is_some_and(|p| !self.panel.contains(p));
        if !self.painting() && pressed && !alt {
            let Some(start) = pos else { return false };
            let chosen = Self::chosen(input);
            if Self::nearest_box(input, &chosen, proj, start).is_none() {
                if input.selected.is_none() {
                    self.said
                        .push("select the instance to paint, then drag on it".to_string());
                }
                return false;
            }
            self.over = input.scene_rev;
            self.previews.clear();
            self.load(ui.ctx(), input, chosen);
            self.loading = Some(Loading {
                path: vec![(start, pressure)],
                released: false,
                fill: false,
            });
        }
        if let Some(loading) = &mut self.loading {
            if !loading.released {
                if let Some(at) = pos
                    && loading.path.last().is_none_or(|(p, _)| *p != at)
                {
                    loading.path.push((at, pressure));
                }
                loading.released = !down;
            }
            self.at = None;
            ui.ctx().request_repaint();
            return true;
        }
        let over = response.hover_pos();
        self.at = if self.painting() {
            (over.or(pos)).and_then(|at| Self::hit(&self.stroke, proj, at))
        } else {
            // Before a press: the ring's size where it would land, by the box
            // of the instance under the pointer.
            over.and_then(|at| {
                let enters = Self::nearest_box(input, &Self::chosen(input), proj, at)?;
                let (from, dir) = proj.ray(at);
                Some(from + dir * enters)
            })
        };
        if self.painting() {
            if let Some(at) = pos {
                self.stroke_to(proj, at, pressure);
            }
            self.show();
            if !down {
                actions.extend(self.end(input));
            }
            ui.ctx().request_repaint();
            return true;
        }
        false
    }

    /// The ring where the brush would paint.
    pub fn draw(&self, painter: &egui::Painter, proj: &Proj, hover: Option<Pos2>) {
        let s = self.settings;
        if self.on_lawn() {
            self.lawn.draw(painter, proj, &s, s.plants, hover);
            return;
        }
        let right = Vec3::new(proj.view.m[0][0], proj.view.m[0][1], proj.view.m[0][2]);
        let (center, radius) = match self.at.and_then(|at| Some((at, proj.project(at)?))) {
            Some((at, center)) => {
                let rim = proj.project(at + right * s.radius);
                (center, rim.map_or(12.0, |p| (p - center).length()))
            }
            None => match hover {
                Some(at) => (at, 12.0),
                None => return,
            },
        };
        let color = match s.tool {
            Tool::Erase => Color32::from_rgb(230, 110, 110),
            _ => Color32::from_rgb(240, 220, 150),
        };
        painter.circle_stroke(center, radius, Line::new(1.5, color));
        if s.falloff > 0.0 {
            let inner = radius * (1.0 - s.falloff);
            painter.circle_stroke(center, inner, Line::new(1.0, color.gamma_multiply(0.45)));
        }
    }

    /// Whether the brush paints plants now.
    fn on_lawn(&self) -> bool {
        self.over_lawn
            .is_some_and(|model| !model || self.settings.on_plants)
    }

    /// The brush's settings, over the view's lower left corner.
    pub fn panel(&mut self, ui: &mut egui::Ui, view: egui::Rect) {
        const WIDTH: f32 = 220.0;
        let rect = egui::Rect::from_min_max(
            egui::pos2(
                view.min.x + 8.0,
                (view.max.y - 250.0).max(view.min.y + 48.0),
            ),
            egui::pos2(view.min.x + 8.0 + WIDTH, view.max.y - 8.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let shown = egui::Frame::new()
            .fill(crate::theme::c::BG1.gamma_multiply(0.92))
            .stroke(Line::new(1.0, crate::theme::c::BORDER))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(8))
            .show(&mut child, |ui| {
                ui.set_width(WIDTH - 18.0);
                let lawn = self.on_lawn();
                if self.over_lawn == Some(true) {
                    ui.horizontal(|ui| {
                        let on = &mut self.settings.on_plants;
                        ui.selectable_value(on, false, "Masks");
                        ui.selectable_value(on, true, "Plants");
                    });
                }
                let s = &mut self.settings;
                if lawn {
                    let mut plants = s.plants;
                    plant_brush::PlantBrush::rows(ui, s, &mut plants);
                    s.plants = plants;
                    return;
                }
                ui.horizontal(|ui| {
                    for (tool, name) in [
                        (Tool::Paint, "Paint"),
                        (Tool::Erase, "Erase"),
                        (Tool::Smooth, "Smooth"),
                    ] {
                        ui.selectable_value(&mut s.tool, tool, name);
                    }
                });
                ui.horizontal(|ui| {
                    for channel in [
                        Channel::Dirt,
                        Channel::Occlusion,
                        Channel::Wet,
                        Channel::Entry,
                    ] {
                        let name = match channel {
                            Channel::Occlusion => "Occl.",
                            c => c.name(),
                        };
                        ui.selectable_value(&mut s.channel, channel, name)
                            .on_hover_text(channel.name());
                    }
                });
                match s.channel {
                    Channel::Entry => {
                        ui.add(theme::view_slider(&mut s.entry, 0..=15).text("entry"));
                    }
                    _ => {
                        ui.add(theme::view_slider(&mut s.value, 0.0..=1.0).text("value"));
                    }
                }
                let radius = theme::view_slider(&mut s.radius, 0.05..=20.0);
                ui.add(radius.logarithmic(true).text("size"));
                ui.add(theme::view_slider(&mut s.strength, 0.0..=1.0).text("strength"));
                ui.add(theme::view_slider(&mut s.falloff, 0.0..=1.0).text("falloff"));
                ui.checkbox(&mut s.through, "Through").on_hover_text(
                    "Also paint the sides turned away from you. Without it only a side's \
                         facing is tested: one hidden behind another surface is painted",
                );
                if ui
                    .button("Fill")
                    .on_hover_text("The whole of each selected instance")
                    .clicked()
                {
                    self.fill = true;
                }
            });
        self.panel = shown.response.rect;
        self.lawn.panel_at(Some(self.panel));
    }
}

/// Each instance's file, in their order. Compressing them is the cost of a
/// stroke's end: it is shared among the processors.
fn written(instances: &[Instance]) -> Vec<Vec<u8>> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = instances.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (instances.chunks(chunk))
            .map(|some| {
                let paints: Vec<&Paint> = some.iter().map(|i| &i.paint).collect();
                scope.spawn(move || paints.into_iter().map(Paint::write).collect::<Vec<_>>())
            })
            .collect();
        (parts.into_iter())
            .flat_map(|p| p.join().expect("writing a paint file panicked"))
            .collect()
    })
}

/// The chosen instances that can be painted, loaded for a stroke, and what to
/// tell the person.
fn gather(job: &Job) -> (Vec<Instance>, Vec<String>) {
    let scene = job
        .scene_path
        .file_name()
        .and_then(|n| n.to_str())
        .map_or("scene", |n| n.trim_end_matches(".scene.ron"));
    let mut said = Vec::new();
    let mut out: Vec<Instance> = Vec::new();
    // Who names which file: an instance paints its own.
    let others = other_scenes(&job.root, &job.scene_path, &job.scenes);
    let others = named_paths(&others);
    let items = &job.resolved.items;
    let mut named_by: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(p) = item.art.as_ref().and_then(|a| a.paint.as_deref()) {
            named_by.entry(p).or_default().push(index);
        }
    }
    let mut claimed: HashSet<String> = HashSet::new();
    let mut meshes: HashMap<u32, PaintMesh> = HashMap::new();
    let s = job.settings;
    for &index in &job.chosen {
        let item = &items[index];
        let Some((model, _)) = &item.model else {
            continue;
        };
        let Some(tmdl) = job.own.get(&model.0) else {
            continue;
        };
        let own = match meshes.entry(model.0) {
            Entry::Occupied(e) => &*e.into_mut(),
            Entry::Vacant(e) => match PaintMesh::from_tmdl(tmdl) {
                Ok(mesh) => &*e.insert(mesh),
                Err(e) => {
                    said.push(format!("{}: {e}", item.name));
                    continue;
                }
            },
        };
        if item.colors_weigh_layers() {
            said.push(format!(
                "{}: its material blends layers by vertex color: paint does not show on \
                 those parts on the PC and the Web",
                item.name
            ));
        }
        let named = item.art.as_ref().and_then(|a| a.paint.as_deref());
        let wanted = format!("paint/{scene}/{}", item.name.replace('/', "."));
        let taken = |p: &str| {
            claimed.contains(p)
                || (named_by.get(p)).is_some_and(|of| of.iter().any(|&j| j != index))
                || (job.lines.iter()).any(|(owner, q)| q == p && *owner != item.owner)
                || others.contains(p)
                || (job.kept.iter()).any(|k| {
                    k.kind == PaintKind::Mask && k.path == p && !k.is_of(&item.owner, &item.name)
                })
        };
        let file = |p: &str| job.root.join(format!("{p}.tpnt"));
        // A stroke that no file holds yet is painted over, not lost.
        let held = (job.kept.iter())
            .find(|k| k.kind == PaintKind::Mask && k.is_of(&item.owner, &item.name));
        let path = match held {
            Some(k) => k.path.clone(),
            None => instance_path(named, &wanted, taken, |p| file(p).exists()),
        };
        let kept = named == Some(path.as_str());
        // What it shows now; its file, if that stays its file.
        let shown = match held {
            Some(k) => Some(k.now.clone()),
            None => named.and_then(|p| std::fs::read(file(p)).ok()),
        };
        let was = match held {
            Some(k) => k.was.clone(),
            None => shown.clone().filter(|_| kept),
        };
        let paint = match shown.as_deref().map(Paint::parse) {
            None => Paint::new(own),
            Some(Ok(paint)) if paint.matches(own) => paint,
            Some(Ok(paint)) => {
                let (carried, report) = transfer(&paint, own);
                said.push(format!(
                    "{}: its model changed, paint carried over ({}); look at it",
                    item.name,
                    report.message()
                ));
                carried
            }
            Some(Err(e)) => {
                let named = named.unwrap_or_default();
                said.push(format!("{named}.tpnt: {e}: not painting over it"));
                continue;
            }
        };
        let shared = named
            .filter(|_| !kept && held.is_none())
            .map(str::to_string);
        let world = own.placed(&item.matrix);
        let own_surf = own_surfaces(tmdl, own.positions.len());
        let (lo, hi) = box_of(world.positions.iter().copied().map(vec));
        claimed.insert(path.clone());
        out.push(Instance {
            item: index,
            owner: item.owner.clone(),
            name: item.name.clone(),
            model: *model,
            lo,
            hi,
            stroke: Stroke::new(&paint, s.channel, s.tool, s.byte()),
            own: own_surf.clone(),
            base: own_surf,
            auto: (item.art.as_ref()).map_or_else(Vec::new, |a| a.auto_masks.clone()),
            world,
            path,
            named: held.map_or(kept, |k| k.named),
            shared,
            held: held.is_some(),
            was,
            paint,
            changed: false,
            stale: false,
        });
    }
    (out, said)
}

/// The eight corners of the box `lo`..`hi` placed by `matrix`.
fn corners(matrix: &Mat34, lo: [f32; 3], hi: [f32; 3]) -> impl Iterator<Item = Vec3> + '_ {
    (0..8u8).map(move |k| {
        let pick = |axis: usize| {
            if k & (1 << axis) == 0 {
                lo[axis]
            } else {
                hi[axis]
            }
        };
        matrix.transform_point(Vec3::new(pick(0), pick(1), pick(2)))
    })
}

/// The box around `points`, empty (`lo` above `hi`) of none.
pub(super) fn box_of(points: impl Iterator<Item = Vec3>) -> ([f32; 3], [f32; 3]) {
    let none = ([f32::MAX; 3], [f32::MIN; 3]);
    points.map(array).fold(none, |(lo, hi), p| {
        (
            std::array::from_fn(|k| lo[k].min(p[k])),
            std::array::from_fn(|k| hi[k].max(p[k])),
        )
    })
}

/// How far along `dir` the ray enters the box, 0 from inside it. A flat box
/// (a plane's) has a millimeter of thickness.
pub(super) fn ray_box(from: Vec3, dir: Vec3, lo: [f32; 3], hi: [f32; 3]) -> Option<f32> {
    let (from, dir) = (array(from), array(dir));
    let (mut near, mut far) = (0.0f32, f32::MAX);
    for k in 0..3 {
        let (lo, hi) = (lo[k] - 1e-3, hi[k] + 1e-3);
        if dir[k].abs() < 1e-9 {
            if from[k] < lo || from[k] > hi {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo - from[k]) / dir[k], (hi - from[k]) / dir[k]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

/// How far `p` is from the box.
fn box_distance(p: Vec3, lo: [f32; 3], hi: [f32; 3]) -> f32 {
    let p = array(p);
    let d: [f32; 3] = std::array::from_fn(|k| (lo[k] - p[k]).max(p[k] - hi[k]).max(0.0));
    vec(d).dot(vec(d)).sqrt()
}

pub(super) fn vec([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

fn array(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// How far along `dir` the ray meets the triangle, from either side.
pub(super) fn ray_triangle(from: Vec3, dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = from - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

/// A stroke's files as the project keeps them, for a step of undo. `file` is
/// from the project's folder.
pub fn write(root: &Path, file: &str, bytes: Option<&[u8]>) -> Result<PathBuf, String> {
    let file = root.join(file);
    match bytes {
        Some(bytes) => {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        None => match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        },
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_and_a_dab_meet_only_the_boxes_in_their_way() {
        let (lo, hi) = box_of([[0.0, 0.0, 0.0], [1.0, 2.0, 1.0]].map(vec).into_iter());
        assert_eq!((lo, hi), ([0.0; 3], [1.0, 2.0, 1.0]));
        let down = Vec3::new(0.0, -1.0, 0.0);
        let enters = ray_box(Vec3::new(0.5, 5.0, 0.5), down, lo, hi).unwrap();
        assert!((enters - 3.0).abs() < 0.01, "{enters}");
        assert_eq!(ray_box(Vec3::new(2.0, 5.0, 0.5), down, lo, hi), None);
        // Behind the eye is not met; inside is met at once.
        assert_eq!(ray_box(Vec3::new(0.5, -1.0, 0.5), down, lo, hi), None);
        assert_eq!(ray_box(Vec3::new(0.5, 1.0, 0.5), down, lo, hi), Some(0.0));
        // A plane has no thickness and is met all the same.
        let flat = ([0.0; 3], [1.0, 0.0, 1.0]);
        assert!(ray_box(Vec3::new(0.5, 1.0, 0.5), down, flat.0, flat.1).is_some());
        assert_eq!(box_distance(Vec3::new(0.5, 1.0, 0.5), lo, hi), 0.0);
        assert_eq!(box_distance(Vec3::new(4.0, 2.0, 5.0), lo, hi), 5.0);
    }

    /// The brush's preview of an instance an automatic mask dirtied, its model
    /// saying `own` of its three vertices: the mask it would upload.
    fn preview_over(own: [u8; 4]) -> Vec<u8> {
        let world = PaintMesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            indices: vec![0, 1, 2],
        };
        let paint = Paint::new(&world);
        let mut brush = Brush::default();
        brush.stroke.push(Instance {
            item: 0,
            owner: vec![0],
            name: "wall".into(),
            model: ModelId(7),
            lo: [0.0; 3],
            hi: [1.0; 3],
            path: "paint/wall".into(),
            named: false,
            shared: None,
            was: None,
            stroke: Stroke::new(&paint, Channel::Dirt, Tool::Paint, 255),
            paint,
            own: vec![own; 3],
            // What `Loaded::Auto` leaves in it.
            base: vec![[own[0], 200, own[2], own[3]]; 3],
            auto: Vec::new(),
            world,
            held: false,
            changed: true,
            stale: true,
        });
        brush.show();
        brush.previews[0].blob.take().unwrap()
    }

    #[test]
    fn a_preview_adds_the_automatic_masks_over_the_models_own_surfaces() {
        // No palette: no section of the model's own, or the renderer would
        // take the automatic dirt for the model's and draw none of it.
        let blob = preview_over(PLAIN_SURF);
        let mask = trino_core::paint::MaskBlob::parse(&blob).unwrap();
        assert_eq!(mask.surf, [[0, 200, 255, 0]; 3]);
        assert_eq!(mask.meshes().count(), 1);
        // A palette's: its `SURF`, without the automatic dirt.
        let own = [2, 10, 255, 0];
        let blob = preview_over(own);
        let mask = trino_core::paint::MaskBlob::parse(&blob).unwrap();
        let held: Vec<_> = mask.meshes().collect();
        assert_eq!(held[1].0, own_section(ModelId(7)));
        assert_eq!(held[1].1, [own; 3]);
    }
}
