//! The paint brush of the Scene view (issue #372, ADR 0128): masks painted on
//! the selected instances, over the triangles of the model they draw.
//!
//! A stroke paints in memory and shows at once: the painted instance draws the
//! brush's own mask, made from its automatic masks (worked out on a thread)
//! and the paint. When the button goes up the app writes the `.tpnt` files and
//! the scene's `paint:` lines as one undo step ([`ViewAction::Paint`]), and the
//! products take over once they are made again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Color32, Pos2, Stroke as Line};
use trino_asset_pipeline::paint::{
    Channel, PLAIN, Paint, PaintMesh, Stroke, Texel, Tool, files_ending, fill, instance_path,
    mask_blob, named_in, paint_over, texts_without, transfer,
};
use trino_asset_pipeline::products::masks::auto_surfaces;
use trino_asset_pipeline::products::{MapMeshes, World};
use trino_core::{ModelId, Vec3, asset_id};
use trino_scene::art::AutoMask;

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

/// The other scenes and prefabs of the project, which may name a paint file.
fn other_scenes(input: &ViewInput<'_>) -> Vec<String> {
    let root = &input.project.root;
    // The document's own files: the scene's, and its parts'.
    let mut own = vec![input.scene_path.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(input.scene_path)
        && let Ok(written) = trino_scene::Scene::from_ron(&text)
    {
        let part = |p: &String| trino_scene::level::part_file(input.scene_path, p);
        own.extend(written.parts.iter().map(part));
    }
    let mut files: Vec<PathBuf> = crate::scenes::list_cached(root)
        .iter()
        .map(|p| root.join(p))
        .collect();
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
    /// The `paint:` path, and whether the scene names it already.
    path: String,
    named: bool,
    /// The file it showed, another instance's too: its own starts as a copy.
    shared: Option<String>,
    /// The file as it was, `None` when there was none.
    was: Option<Vec<u8>>,
    paint: Paint,
    stroke: Stroke,
    /// Its automatic masks, [`PLAIN`] until they are worked out.
    base: Vec<[u8; 4]>,
    auto: Vec<AutoMask>,
    changed: bool,
    /// The preview is behind the paint.
    stale: bool,
}

/// One painted file of a finished stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedFile {
    /// The entity's index path in the scene, and the item's name path.
    pub owner: Vec<usize>,
    pub item: String,
    /// The `paint:` path, without the extension.
    pub path: String,
    /// The scene names it already.
    pub named: bool,
    pub was: Option<Vec<u8>>,
    pub now: Vec<u8>,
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
    /// The automatic masks of the stroke, on their way.
    coming: Option<Receiver<Surfaces>>,
    /// Fill was pressed in the panel.
    pub fill: bool,
    /// Where the panel was drawn: a press there is the panel's.
    panel: egui::Rect,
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
            fill: false,
            panel: egui::Rect::NOTHING,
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

    /// The selected instances that draw a model, loaded for a stroke.
    fn gather(&mut self, input: &ViewInput<'_>) -> Vec<Instance> {
        let chosen: Vec<&[usize]> = (input.selected.into_iter())
            .chain(input.extra.iter().map(Vec::as_slice))
            .collect();
        let scene = input
            .scene_path
            .file_name()
            .and_then(|n| n.to_str())
            .map_or("scene", |n| n.trim_end_matches(".scene.ron"));
        let mut out: Vec<Instance> = Vec::new();
        // Who names which file: an instance paints its own.
        let lines = input.scene.paint_lines();
        let others = other_scenes(input);
        for (index, item) in input.resolved.items.iter().enumerate() {
            let under = |sel: &&[usize]| item.owner.starts_with(sel);
            if !chosen.iter().any(under) {
                continue;
            }
            let Some((model, _)) = &item.model else {
                continue;
            };
            let Some(asset) = input.project.model_by_id(*model) else {
                continue;
            };
            let own = match PaintMesh::from_tmdl(&asset.tmdl) {
                Ok(mesh) => mesh,
                Err(e) => {
                    self.said.push(format!("{}: {e}", item.name));
                    continue;
                }
            };
            if item.colors_weigh_layers() {
                self.said.push(format!(
                    "{}: its material blends layers by vertex color: paint does not show on \
                     those parts on the PC and the Web",
                    item.name
                ));
            }
            let named = item.art.as_ref().and_then(|a| a.paint.as_deref());
            let wanted = format!("paint/{scene}/{}", item.name.replace('/', "."));
            let taken = |p: &str| {
                let items = input.resolved.items.iter().enumerate();
                out.iter().any(|i| i.path == p)
                    || items.filter(|(j, _)| *j != index).any(|(_, other)| {
                        other.art.as_ref().and_then(|a| a.paint.as_deref()) == Some(p)
                    })
                    || (lines.iter()).any(|(owner, q)| *q == p && *owner != item.owner)
                    || named_in(&others, p)
            };
            let file = |p: &str| input.project.root.join(format!("{p}.tpnt"));
            let path = instance_path(named, &wanted, taken, |p| file(p).exists());
            let kept = named == Some(path.as_str());
            // What it shows now; its file, if that stays its file.
            let shown = named.and_then(|p| std::fs::read(file(p)).ok());
            let was = shown.clone().filter(|_| kept);
            let paint = match shown.as_deref().map(Paint::parse) {
                None => Paint::new(&own),
                Some(Ok(paint)) if paint.matches(&own) => paint,
                Some(Ok(paint)) => {
                    let (carried, report) = transfer(&paint, &own);
                    self.said.push(format!(
                        "{}: its model changed, paint carried over ({}); look at it",
                        item.name,
                        report.message()
                    ));
                    carried
                }
                Some(Err(e)) => {
                    let named = named.unwrap_or_default();
                    self.said
                        .push(format!("{named}.tpnt: {e}: not painting over it"));
                    continue;
                }
            };
            let shared = named.filter(|_| !kept).map(str::to_string);
            let s = self.settings;
            out.push(Instance {
                item: index,
                owner: item.owner.clone(),
                name: item.name.clone(),
                model: *model,
                world: own.placed(&item.matrix),
                stroke: Stroke::new(&paint, s.channel, s.tool, s.byte()),
                base: vec![PLAIN; own.positions.len()],
                auto: (item.art.as_ref()).map_or_else(Vec::new, |a| a.auto_masks.clone()),
                path,
                named: kept,
                shared,
                was,
                paint,
                changed: false,
                stale: false,
            });
        }
        out
    }

    /// The automatic masks of `instances`, worked out away from the frame.
    fn work_out_auto(&mut self, ctx: &egui::Context, input: &ViewInput<'_>) {
        let wanted: Vec<(usize, PaintMesh, Vec<AutoMask>)> = (self.stroke.iter())
            .filter(|i| !i.auto.is_empty())
            .map(|i| (i.item, i.world.clone(), i.auto.clone()))
            .collect();
        self.coming = None;
        if wanted.is_empty() {
            return;
        }
        let resolved = input.resolved.clone();
        let models: BTreeMap<String, Arc<Vec<u8>>> = (input.project.models.values())
            .map(|m| (m.logical.clone(), m.tmdl.clone()))
            .collect();
        let root: PathBuf = input.project.root.clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let meshes = MapMeshes {
                models: &models,
                project: &root,
            };
            let world = World::new(&resolved, &meshes);
            let made = wanted
                .iter()
                .map(|(item, mesh, masks)| {
                    (*item, auto_surfaces(&world, *item as u32, mesh, masks))
                })
                .collect();
            // (The stroke may be over.)
            let _ = tx.send(made);
            ctx.request_repaint();
        });
        self.coming = Some(rx);
    }

    fn take_auto(&mut self) {
        let Some(made) = self.coming.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
        };
        self.coming = None;
        for (item, base) in made {
            if let Some(i) = self.stroke.iter_mut().find(|i| i.item == item)
                && i.base.len() == base.len()
            {
                i.base = base;
                i.stale = true;
            }
        }
    }

    /// Where the ray under `at` meets the nearest of the instances, on a side
    /// that faces it.
    fn hit(instances: &[Instance], proj: &Proj, at: Pos2) -> Option<Vec3> {
        let (from, dir) = proj.ray(at);
        let mut best: Option<f32> = None;
        for i in instances {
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
            let blob = Some(mask_blob(i.model, &surf));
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
        self.coming = None;
        self.ended_over = input.products.map(|o| o.key);
        let said = &mut self.said;
        let files: Vec<PaintedFile> = (std::mem::take(&mut self.stroke).into_iter())
            .filter(|i| i.changed)
            .filter_map(|i| {
                let mut paint = i.paint;
                paint.trim();
                // Nothing painted on an instance that had no file.
                if i.was.is_none() && i.shared.is_none() && paint.is_empty() {
                    return None;
                }
                if let Some(shared) = &i.shared {
                    said.push(format!(
                        "{}: {shared}.tpnt is another instance's too: it has its own now, {}.tpnt",
                        i.name, i.path
                    ));
                }
                let now = paint.write();
                (i.was.as_deref() != Some(&now[..])).then_some(PaintedFile {
                    owner: i.owner,
                    item: i.name,
                    path: i.path,
                    named: i.named,
                    was: i.was,
                    now,
                })
            })
            .collect();
        (!files.is_empty()).then_some(ViewAction::Paint(files))
    }

    /// Fill the selected instances with the channel's value.
    fn fill_selected(&mut self, input: &ViewInput<'_>) -> Option<ViewAction> {
        let s = self.settings;
        let cover = match s.tool {
            Tool::Erase => 0,
            _ => 255,
        };
        let texel = Texel {
            value: s.byte(),
            cover,
        };
        self.stroke = self.gather(input);
        for i in &mut self.stroke {
            if fill(&mut i.paint, &i.world, s.channel, texel, None) > 0 {
                i.changed = true;
                i.stale = true;
            }
        }
        self.show();
        self.end(input)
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
        self.take_auto();
        if std::mem::take(&mut self.fill) && !self.painting() {
            if input.selected.is_none() {
                self.said.push("select what to fill".to_string());
            }
            actions.extend(self.fill_selected(input));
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
            self.stroke.clear();
            self.previews.clear();
            self.version += 1;
            return true;
        }
        // The press itself, on the view and not on the panel over it.
        let pressed = ui.input(|i| i.pointer.primary_pressed())
            && response.contains_pointer()
            && pos.is_some_and(|p| !self.panel.contains(p));
        if !self.painting() && pressed && !alt {
            let start = pos;
            let instances = self.gather(input);
            let on_one = start.is_some_and(|at| Self::hit(&instances, proj, at).is_some());
            if instances.is_empty() || !on_one {
                if input.selected.is_none() {
                    self.said
                        .push("select the instance to paint, then drag on it".to_string());
                }
                return false;
            }
            self.stroke = instances;
            self.over = input.scene_rev;
            self.last = start;
            self.previews.clear();
            self.work_out_auto(ui.ctx(), input);
            if let Some(at) = start {
                self.dab(proj, at, pressure);
            }
        }
        self.at = response
            .hover_pos()
            .or(pos.filter(|_| self.painting()))
            .and_then(|at| {
                if self.painting() {
                    Self::hit(&self.stroke, proj, at)
                } else {
                    None
                }
            });
        if self.painting() {
            if let (Some(at), Some(last)) = (pos, self.last)
                && at != last
            {
                // Dabs close enough that a quick drag leaves no gap.
                let steps = ((at - last).length() / 6.0).ceil().clamp(1.0, 24.0) as u32;
                for k in 1..=steps {
                    self.dab(
                        proj,
                        last + (at - last) * (k as f32 / steps as f32),
                        pressure,
                    );
                }
                self.last = Some(at);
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
                let s = &mut self.settings;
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
                        ui.add(egui::Slider::new(&mut s.entry, 0..=15).text("entry"));
                    }
                    _ => {
                        ui.add(egui::Slider::new(&mut s.value, 0.0..=1.0).text("value"));
                    }
                }
                let radius = egui::Slider::new(&mut s.radius, 0.05..=20.0);
                ui.add(radius.logarithmic(true).text("size"));
                ui.add(egui::Slider::new(&mut s.strength, 0.0..=1.0).text("strength"));
                ui.add(egui::Slider::new(&mut s.falloff, 0.0..=1.0).text("falloff"));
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
    }
}

fn vec([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

fn array(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// How far along `dir` the ray meets the triangle, from either side.
fn ray_triangle(from: Vec3, dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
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

/// A stroke's files as the project keeps them, for a step of undo.
pub fn write(root: &Path, path: &str, bytes: Option<&[u8]>) -> Result<PathBuf, String> {
    let file = root.join(format!("{path}.tpnt"));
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
