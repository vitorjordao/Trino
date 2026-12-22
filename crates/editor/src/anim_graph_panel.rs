//! The Animation tab's **Graph** mode (issue #65): author and drive an
//! animation graph — `assets/anim/<name>.anim.ron`, the file `cargo xtask
//! anim check|simulate` reads and an agent writes.
//!
//! - a canvas of states (dragged around: the file's `layout`) and the
//!   transitions between them, the live state lit and the fade drawn;
//! - the parameters, driving a live `AnimGraphInstance` the preview poses
//!   (and carries by its root motion);
//! - the selected state (its clip, or a blend space's points with the
//!   weights now), the selected transition (from, to, blend, its condition
//!   as RON), add / remove / rename, the start state;
//! - the graph's `check` issues against the model's clips.
//!
//! Every edit saves the file at once; an outside edit to it (an agent, a
//! text editor) reloads here. The preview runs the same runtime the
//! consoles do (`trino_core::anim`), so what plays here plays there.

use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{self, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use trino_core::AnimRef;
use trino_core::anim::{AnimGraph, AnimGraphInstance, RootPose};
use trino_scene::anim::{
    self as sa, AnimGraphDef, ClipFacts, CondDef, From, Issue, Level, ParamDef, StateDef,
    TransitionDef,
};

use crate::theme::{self, c, icon};

/// The base's (`layer` 0) or a layer's states.
pub fn states_in(def: &AnimGraphDef, layer: usize) -> &Vec<(String, StateDef)> {
    match layer.checked_sub(1).and_then(|l| def.layers.get(l)) {
        Some(l) => &l.states,
        None => &def.states,
    }
}

pub fn states_in_mut(def: &mut AnimGraphDef, layer: usize) -> &mut Vec<(String, StateDef)> {
    match layer.checked_sub(1).filter(|&l| l < def.layers.len()) {
        Some(l) => &mut def.layers[l].states,
        None => &mut def.states,
    }
}

pub fn transitions_in(def: &AnimGraphDef, layer: usize) -> &Vec<TransitionDef> {
    match layer.checked_sub(1).and_then(|l| def.layers.get(l)) {
        Some(l) => &l.transitions,
        None => &def.transitions,
    }
}

pub fn transitions_in_mut(def: &mut AnimGraphDef, layer: usize) -> &mut Vec<TransitionDef> {
    match layer.checked_sub(1).filter(|&l| l < def.layers.len()) {
        Some(l) => &mut def.layers[l].transitions,
        None => &mut def.transitions,
    }
}

fn layout_in(def: &AnimGraphDef, layer: usize) -> &Vec<(String, (f32, f32))> {
    match layer.checked_sub(1).and_then(|l| def.layers.get(l)) {
        Some(l) => &l.layout,
        None => &def.layout,
    }
}

fn layout_in_mut(def: &mut AnimGraphDef, layer: usize) -> &mut Vec<(String, (f32, f32))> {
    match layer.checked_sub(1).filter(|&l| l < def.layers.len()) {
        Some(l) => &mut def.layers[l].layout,
        None => &mut def.layout,
    }
}

fn start_in_mut(def: &mut AnimGraphDef, layer: usize) -> &mut Option<String> {
    match layer.checked_sub(1).filter(|&l| l < def.layers.len()) {
        Some(l) => &mut def.layers[l].start,
        None => &mut def.start,
    }
}

fn start_index_in(def: &AnimGraphDef, layer: usize) -> usize {
    match layer.checked_sub(1).and_then(|l| def.layers.get(l)) {
        Some(l) => l.start_index(),
        None => def.start_index(),
    }
}

/// What is selected on the canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sel {
    State(usize),
    Transition(usize),
}

/// A graph open for editing and its live instance.
pub struct GraphEdit {
    pub name: String,
    pub file: PathBuf,
    pub def: AnimGraphDef,
    /// The text last written or read (an outside edit differs from it).
    saved: String,
    /// The file's text does not parse (someone is editing it): the panel
    /// shows the graph it last read and writes nothing over the file.
    broken: bool,
    checked: Instant,
    pub issues: Vec<Issue>,
    /// The baked graph and its instance (`None` while the graph has errors).
    tang: Option<Vec<u8>>,
    pub inst: Option<AnimGraphInstance>,
    /// Root motion the preview has been carried by (wrapped to stay in view).
    pub carried: RootPose,
    pub selected: Option<Sel>,
    /// The machine the canvas shows: 0 the base, `k` the graph's layer
    /// `k - 1` (issue #112).
    pub layer: usize,
    /// The model's joint names (layer masks), and its rest-pose joints
    /// (the mask picker's skeleton): set by the Animation tab.
    pub joints: Vec<String>,
    pub rest: Vec<(trino_core::Vec3, Option<usize>)>,
    /// The mask is picked in the 3D preview (issue #136) instead of on the
    /// 2D skeleton; the preview's click lands in `mask_pick` (joint,
    /// subtree).
    pub mask_in_3d: bool,
    pub mask_pick: Option<(usize, bool)>,
    /// Where the preview drew each joint last frame (panel points; `None`
    /// behind the camera): tests and hooks click them.
    pub mask_points: Vec<Option<egui::Pos2>>,
    /// The 2D blend space editor's dragged point and the view's span when
    /// the drag started (the scale stays put under the pointer).
    drag2d: Option<(usize, f32)>,
    /// The fold report of the previewed tier.
    pub folds: Vec<sa::FoldNote>,
    cond_text: String,
    cond_error: Option<String>,
    /// The transition `cond_text` is the text of: (machine, index).
    cond_for: Option<(usize, usize)>,
    /// The condition field had the keyboard last frame.
    cond_focus: bool,
    /// A name field being typed in: (what it edits, the text so far).
    edit: Option<(String, String)>,
    /// A refusal to show (a name taken, a parameter in use).
    pub note: Option<String>,
    /// Edited in memory (a drag, typing) and not written yet: the panel
    /// writes it once the pointer and the keyboard are free.
    pub unsaved: bool,
    /// A text field of the panel has the keyboard this frame.
    typing: bool,
    /// The graph as last written or read, and the ones before it (undo).
    last_def: AnimGraphDef,
    history: Vec<AnimGraphDef>,
    /// What the live instance was baked from: parameters, states per
    /// machine and the baked clip table. The same shape keeps the instance.
    bake_shape: Vec<String>,
    /// Name the next added state gets.
    pub new_name: String,
    new_param: String,
    new_kind: usize,
    /// Rebake and reset the instance at the next frame.
    dirty: bool,
    /// The clip facts the last bake used (model generation).
    baked_for: Option<u64>,
}

impl GraphEdit {
    pub fn open(root: &std::path::Path, name: &str) -> Result<GraphEdit, String> {
        let file = sa::graph_file(root, name);
        let saved =
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let def = AnimGraphDef::from_ron(&saved).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(GraphEdit {
            name: name.to_string(),
            file,
            last_def: def.clone(),
            history: Vec::new(),
            def,
            saved,
            broken: false,
            checked: Instant::now(),
            issues: Vec::new(),
            tang: None,
            inst: None,
            carried: RootPose::IDENTITY,
            selected: None,
            layer: 0,
            joints: Vec::new(),
            rest: Vec::new(),
            mask_in_3d: false,
            mask_pick: None,
            mask_points: Vec::new(),
            drag2d: None,
            folds: Vec::new(),
            cond_text: String::new(),
            cond_error: None,
            cond_for: None,
            cond_focus: false,
            edit: None,
            note: None,
            unsaved: false,
            typing: false,
            bake_shape: Vec::new(),
            new_name: "state".into(),
            new_param: "param".into(),
            new_kind: 0,
            dirty: true,
            baked_for: None,
        })
    }

    /// Write the file (and remember it, so the reload check ignores it).
    /// The comment block that opens the file stays: the serializer would
    /// drop it, and a graph's header is where its author explains it.
    pub fn save(&mut self) -> Result<(), String> {
        // The undo step is the graph as last written, and it is only a step
        // once this write went through.
        let step = (self.def != self.last_def).then(|| self.last_def.clone());
        self.write_def()?;
        if let Some(prev) = step {
            self.history.push(prev);
            if self.history.len() > 64 {
                self.history.remove(0);
            }
            self.last_def = self.def.clone();
        }
        Ok(())
    }

    fn write_def(&mut self) -> Result<(), String> {
        let previous = std::fs::read_to_string(&self.file).unwrap_or_else(|_| self.saved.clone());
        // The file is the source of truth. Text someone left unparsable is
        // theirs to fix, and an edit this panel has not read yet (an
        // agent's, in the half second between two polls) comes first: the
        // graph in memory is never written over either.
        // (A refused write is said once: the edit is no longer pending, or
        // the panel would try again, and say so again, on every frame.)
        if self.broken {
            self.unsaved = false;
            return Err(
                "the file does not parse: fix it in a text editor first (nothing was written)"
                    .into(),
            );
        }
        if previous != self.saved {
            self.unsaved = false;
            self.checked = Instant::now() - std::time::Duration::from_secs(2);
            return Err("the file changed on disk: it was reloaded, nothing was written".into());
        }
        let text = self.def.to_ron_with_header(&previous);
        // Never write what would not read back.
        match AnimGraphDef::from_ron(&text) {
            Ok(back) if back.to_ron() == self.def.to_ron() => {}
            Ok(_) => return Err("the graph does not round-trip through its text".into()),
            Err(e) => return Err(format!("the graph would not read back: {e}")),
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.file, &text).map_err(|e| format!("{}: {e}", self.file.display()))?;
        self.saved = text;
        self.unsaved = false;
        self.dirty = true;
        Ok(())
    }

    /// Step back to the graph as it was before the last write; `Ok(false)`
    /// with nothing to undo.
    pub fn undo(&mut self) -> Result<bool, String> {
        let Some(prev) = self.history.last().cloned() else {
            return Ok(false);
        };
        let before = (self.def.clone(), self.last_def.clone());
        self.def = prev.clone();
        self.last_def = prev;
        // A refused write (the file changed, or does not parse) undoes
        // nothing: the graph shown and the step both stay.
        if let Err(e) = self.write_def() {
            (self.def, self.last_def) = before;
            return Err(e);
        }
        self.history.pop();
        self.normalize();
        Ok(true)
    }

    /// Keep what is shown inside the graph: after an edit that removed a
    /// layer, a state or a transition (an agent's, or this panel's), the
    /// shown machine and the selection may point past the end.
    pub fn normalize(&mut self) {
        if self.layer > self.def.layers.len() {
            self.layer = 0;
            self.selected = None;
            self.drag2d = None;
            self.cond_for = None;
        }
        match self.selected {
            Some(Sel::State(i)) if i >= states_in(&self.def, self.layer).len() => {
                self.selected = None
            }
            Some(Sel::Transition(i)) if i >= transitions_in(&self.def, self.layer).len() => {
                self.selected = None;
                self.cond_for = None;
            }
            _ => {}
        }
        if self.cond_for.is_some_and(|(l, i)| {
            l != self.layer || i >= transitions_in(&self.def, self.layer).len()
        }) {
            self.cond_for = None;
        }
    }

    /// Write what an edit left in memory (a typed condition, an event name
    /// not yet saved) before the selection moves: it would never be read
    /// again. `true` when the graph changed and wants saving.
    pub fn flush(&mut self) -> bool {
        let mut changed = self.commit_cond();
        changed |= self.unsaved;
        changed
    }

    /// Apply the condition text if it is valid and not what the transition
    /// has (the click that ends the edit may change the selection first).
    fn commit_cond(&mut self) -> bool {
        let Some((layer, i)) = self.cond_for else {
            return false;
        };
        if layer != self.layer {
            return false;
        }
        let Ok(cond) = ron::from_str::<CondDef>(&self.cond_text) else {
            return false;
        };
        match transitions_in_mut(&mut self.def, layer).get_mut(i) {
            Some(t) if t.when != cond => {
                t.when = cond;
                true
            }
            _ => false,
        }
    }

    /// Select a state or a transition (or nothing), keeping what was being
    /// typed. `true` when that wants the graph saved.
    pub fn select(&mut self, sel: Option<Sel>) -> bool {
        if self.selected == sel {
            return false;
        }
        let changed = self.flush();
        self.selected = sel;
        self.cond_for = None;
        self.note = None;
        changed
    }

    /// Show another machine (0 the base, `k` layer `k - 1`).
    pub fn switch_layer(&mut self, layer: usize) -> bool {
        let changed = self.flush();
        self.layer = layer.min(self.def.layers.len());
        self.selected = None;
        self.cond_for = None;
        self.drag2d = None;
        self.note = None;
        changed
    }

    /// Reload an outside edit (checked twice a second). `true` when it did.
    pub fn poll_file(&mut self) -> bool {
        if self.checked.elapsed().as_secs_f32() < 0.5 {
            return false;
        }
        self.checked = Instant::now();
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) => {
                // Deleted or moved away: there is no broken text left to
                // protect, and the next write puts the graph back.
                if e.kind() == std::io::ErrorKind::NotFound {
                    self.broken = false;
                }
                return false;
            }
        };
        if text == self.saved {
            return false;
        }
        self.saved = text.clone();
        match AnimGraphDef::from_ron(&text) {
            Ok(def) => {
                self.broken = false;
                // Undo steps back through this panel's own writes: one from
                // before an outside edit would erase that edit.
                self.history.clear();
                self.last_def = def.clone();
                self.def = def;
                self.dirty = true;
                self.unsaved = false;
                self.edit = None;
                self.drag2d = None;
                self.cond_for = None;
                // The shown layer, state or transition may be gone.
                self.normalize();
                true
            }
            Err(e) => {
                self.broken = true;
                self.issues = vec![Issue {
                    level: Level::Error,
                    at: "file".into(),
                    message: e,
                }];
                self.tang = None;
                self.inst = None;
                false
            }
        }
    }

    /// The model's joints as masks resolve them (names and parents, from
    /// the rest skeleton).
    pub fn joint_list(&self) -> Vec<sa::Joint> {
        self.joints
            .iter()
            .enumerate()
            .map(|(j, n)| sa::Joint {
                name: n.clone(),
                parent: self.rest.get(j).and_then(|r| r.1).filter(|&p| p < j),
            })
            .collect()
    }

    /// Check and bake against the model's clips; a new instance keeps the
    /// parameters it can.
    pub fn rebake(&mut self, clips: Option<&[ClipFacts]>, sounds: &[String], generation: u64) {
        if !self.dirty && self.baked_for == Some(generation) {
            return;
        }
        self.dirty = false;
        self.baked_for = Some(generation);
        let has = |s: &str| sounds.iter().any(|x| x == &format!("sounds/{s}"));
        let list = self.joint_list();
        let joints = (!list.is_empty()).then_some(list.as_slice());
        self.issues = sa::check_with(&self.def, clips, joints, &has);
        let old = self.inst.take().zip(self.tang.take());
        self.tang = clips.and_then(|c| sa::to_tang_with(&self.def, c, joints, &has).ok());
        if let Some(g) = self.tang.as_deref().and_then(|b| AnimGraph::parse(b).ok()) {
            let shape = bake_shape(&self.def, &g);
            let same = shape == self.bake_shape;
            self.bake_shape = shape;
            let mut inst = AnimGraphInstance::new(&g);
            if let Some((prev, bytes)) = old {
                if same {
                    // The same states, parameters and clips: an edit to a
                    // speed, a blend or a transition keeps the preview
                    // playing where it was, so it can be watched.
                    inst = prev;
                } else if let Ok(pg) = AnimGraph::parse(&bytes) {
                    // Keep the values the panel had set.
                    for i in 0..pg.param_count() {
                        let (id, kind, _) = pg.param_info(i);
                        if kind != trino_core::anim::ParamKind::Trigger
                            && let Some(j) = g.param(id)
                        {
                            inst.set_float(j, prev.param(i));
                        }
                    }
                }
            }
            self.inst = Some(inst);
        } else {
            self.bake_shape.clear();
        }
    }

    /// Start the preview over (a new instance at the next bake).
    pub fn restart(&mut self) {
        self.inst = None;
        self.carried = RootPose::IDENTITY;
        self.bake_shape.clear();
        self.dirty = true;
    }

    pub fn graph(&self) -> Option<AnimGraph<'_>> {
        self.tang.as_deref().and_then(|b| AnimGraph::parse(b).ok())
    }

    /// Advance the live instance (`dt` seconds) and the carried root.
    pub fn tick(&mut self, dt: f32) {
        let Some(bytes) = self.tang.clone() else {
            return;
        };
        let Ok(g) = AnimGraph::parse(&bytes) else {
            return;
        };
        if let Some(inst) = &mut self.inst {
            inst.update(&g, dt);
            let d = inst.root_motion();
            self.carried = self.carried.then(RootPose {
                x: d.translation.x,
                z: d.translation.z,
                yaw: d.yaw,
            });
            // Keep the preview in view: back to the start past 4 m.
            if self.carried.x * self.carried.x + self.carried.z * self.carried.z > 16.0 {
                self.carried = RootPose::IDENTITY;
            }
        }
    }

    /// The pose to draw now.
    pub fn pose(&self) -> Option<AnimRef> {
        let g = self.graph()?;
        Some(self.inst.as_ref()?.anim(&g))
    }

    /// The whole layered pose (issue #112) for a graph that has layers, a
    /// 2D space or inertia: the preview pushes it into its renderer's pose
    /// table, which folds it to the previewed look's tier. `None`: the
    /// `AnimRef` is the pose.
    pub fn layered_pose(&self) -> Option<trino_core::anim::AnimPose> {
        if !self.def.uses_v2() {
            return None;
        }
        let g = self.graph()?;
        Some(self.inst.as_ref()?.pose(&g))
    }

    /// Set a parameter of the live instance by name.
    pub fn set_param(&mut self, name: &str, v: f32) -> bool {
        let Some(bytes) = self.tang.clone() else {
            return false;
        };
        let (Ok(g), Some(inst)) = (AnimGraph::parse(&bytes), self.inst.as_mut()) else {
            return false;
        };
        inst.set(&g, name, v)
    }

    /// A live parameter's value by name.
    pub fn param(&self, name: &str) -> Option<f32> {
        let g = self.graph()?;
        Some(self.inst.as_ref()?.param(g.param_named(name)?))
    }

    /// The live state's index in the shown machine (base or layer).
    pub fn live_state(&self) -> Option<usize> {
        let g = self.graph()?;
        let lo = g.states_of(self.layer).0;
        self.inst
            .as_ref()
            .and_then(|i| i.layer_state(self.layer).checked_sub(lo))
    }

    /// The shown machine mid-crossfade: (from, progress), local indices.
    pub fn live_fade(&self) -> Option<(usize, f32)> {
        let g = self.graph()?;
        let lo = g.states_of(self.layer).0;
        let (f, k) = self.inst.as_ref()?.layer_transition(self.layer)?;
        Some((f.checked_sub(lo)?, k))
    }

    /// Where state `i` is drawn (its `layout` entry, else a grid).
    pub fn pos(&self, i: usize) -> Pos2 {
        let name = &states_in(&self.def, self.layer)[i].0;
        match layout_in(&self.def, self.layer)
            .iter()
            .find(|(n, _)| n == name)
        {
            Some((_, (x, y))) => Pos2::new(*x, *y),
            None => Pos2::new(24.0 + (i % 3) as f32 * 210.0, 36.0 + (i / 3) as f32 * 96.0),
        }
    }

    fn set_pos(&mut self, i: usize, p: Pos2) {
        let name = states_in(&self.def, self.layer)[i].0.clone();
        let v = (p.x.round(), p.y.round());
        match layout_in_mut(&mut self.def, self.layer)
            .iter_mut()
            .find(|(n, _)| *n == name)
        {
            Some(e) => e.1 = v,
            None => layout_in_mut(&mut self.def, self.layer).push((name, v)),
        }
    }

    /// Rename state `i` everywhere (transitions, start, layout).
    pub fn rename_state(&mut self, i: usize, to: &str) -> Result<(), String> {
        let to = to.trim();
        if to.is_empty()
            || states_in(&self.def, self.layer)
                .iter()
                .any(|(n, _)| n == to)
        {
            return Err(format!("`{to}`: empty or already a state"));
        }
        let from = std::mem::replace(
            &mut states_in_mut(&mut self.def, self.layer)[i].0,
            to.to_string(),
        );
        for t in transitions_in_mut(&mut self.def, self.layer) {
            if t.from == From::State(from.clone()) {
                t.from = From::State(to.to_string());
            }
            if t.to == from {
                t.to = to.to_string();
            }
        }
        if start_in_mut(&mut self.def, self.layer).as_deref() == Some(from.as_str()) {
            *start_in_mut(&mut self.def, self.layer) = Some(to.to_string());
        }
        for (n, _) in layout_in_mut(&mut self.def, self.layer) {
            if *n == from {
                *n = to.to_string();
            }
        }
        Ok(())
    }

    /// Remove state `i` and every transition to or from it.
    pub fn remove_state(&mut self, i: usize) {
        let (name, _) = states_in_mut(&mut self.def, self.layer).remove(i);
        // The shown machine's transitions (a layer's are its own).
        transitions_in_mut(&mut self.def, self.layer)
            .retain(|t| t.to != name && t.from != From::State(name.clone()));
        layout_in_mut(&mut self.def, self.layer).retain(|(n, _)| *n != name);
        if start_in_mut(&mut self.def, self.layer).as_deref() == Some(name.as_str()) {
            *start_in_mut(&mut self.def, self.layer) = None;
        }
        self.selected = None;
        self.cond_for = None;
    }

    /// Add a state (a clip, or a blend space over the first float
    /// parameter); returns its index.
    pub fn add_state(&mut self, blend: bool, clips: &[String]) -> usize {
        self.add_state_kind(if blend { 1 } else { 0 }, clips)
    }

    /// The float parameter `name`, made when missing. When `name` is taken
    /// by a bool or a trigger, a free `name-2`, `name-3` ... is made instead
    /// (the old one is not a float a blend space can read).
    fn float_param(&mut self, name: &str) -> String {
        let mut candidate = name.to_string();
        let mut k = 2;
        loop {
            match self.def.param(&candidate) {
                Some(ParamDef::Float(_)) => return candidate,
                None => {
                    self.def
                        .params
                        .push((candidate.clone(), ParamDef::Float(0.0)));
                    return candidate;
                }
                Some(_) => {
                    candidate = format!("{name}-{k}");
                    k += 1;
                }
            }
        }
    }

    /// Mark the graph for a rebake (the model's joints changed).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Add a state of `kind` (0 clip, 1 a 1D blend space, 2 a 2D one over
    /// `x` and `y`: three clips in a triangle); returns its index.
    pub fn add_state_kind(&mut self, kind: usize, clips: &[String]) -> usize {
        self.flush();
        let mut name = self.new_name.trim().to_string();
        if name.is_empty() {
            name = "state".into();
        }
        let base = name.clone();
        let mut k = 2;
        while states_in(&self.def, self.layer)
            .iter()
            .any(|(n, _)| *n == name)
        {
            name = format!("{base}-{k}");
            k += 1;
        }
        let clip = clips.first().cloned().unwrap_or_default();
        let blend = kind == 1;
        let state = if kind == 2 {
            let (x, y) = (self.float_param("x"), self.float_param("y"));
            let at = |i: usize| clips.get(i).or(clips.first()).cloned().unwrap_or_default();
            StateDef::Blend2D {
                x,
                y,
                points: vec![(0.0, 0.0, at(0)), (1.0, 0.0, at(1)), (0.0, 1.0, at(2))],
                speed: 1.0,
                speed_param: None,
                root_motion: true,
            }
        } else if blend {
            let first = self
                .def
                .params
                .iter()
                .find(|(_, p)| matches!(p, ParamDef::Float(_)))
                .map(|(n, _)| n.clone());
            let param = match first {
                Some(p) => p,
                None => self.float_param("speed"),
            };
            StateDef::Blend1D {
                param,
                points: clips
                    .iter()
                    .take(2)
                    .enumerate()
                    .map(|(i, c)| (i as f32, c.clone()))
                    .collect(),
                wrap: None,
                speed: 1.0,
                speed_param: None,
                root_motion: true,
            }
        } else {
            StateDef::Clip {
                clip,
                looping: None,
                speed: 1.0,
                speed_param: None,
                root_motion: true,
                events: Vec::new(),
            }
        };
        states_in_mut(&mut self.def, self.layer).push((name, state));
        let i = states_in(&self.def, self.layer).len() - 1;
        self.selected = Some(Sel::State(i));
        self.cond_for = None;
        i
    }

    /// Add a transition from state `from` to the next state, on `Finished`.
    pub fn add_transition(&mut self, from: usize) -> usize {
        self.flush();
        let n = states_in(&self.def, self.layer).len();
        let to = (from + 1) % n.max(1);
        let names = states_in(&self.def, self.layer);
        let (from, to) = (names[from].0.clone(), names[to].0.clone());
        transitions_in_mut(&mut self.def, self.layer).push(TransitionDef {
            from: From::State(from),
            to,
            when: CondDef::Finished,
            blend: 0.15,
            mode: Default::default(),
        });
        let i = transitions_in(&self.def, self.layer).len() - 1;
        self.selected = Some(Sel::Transition(i));
        self.cond_for = None;
        i
    }
}

impl GraphEdit {
    /// Whether a state or a transition is selected (what Delete removes).
    pub fn can_delete(&self) -> bool {
        match self.selected {
            Some(Sel::State(i)) => i < states_in(&self.def, self.layer).len(),
            Some(Sel::Transition(i)) => i < transitions_in(&self.def, self.layer).len(),
            None => false,
        }
    }

    /// There is a write to take back.
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// Remove the selected state (with its transitions) or transition.
    /// `true` when something was removed (save it).
    pub fn delete_selected(&mut self) -> bool {
        if !self.can_delete() {
            return false;
        }
        match self.selected {
            Some(Sel::State(i)) => self.remove_state(i),
            Some(Sel::Transition(i)) => {
                transitions_in_mut(&mut self.def, self.layer).remove(i);
                self.selected = None;
                self.cond_for = None;
            }
            None => {}
        }
        true
    }
}

/// What an instance's indices mean: the parameters (name, kind), every
/// machine's state names and the baked clip table. Two bakes with the same
/// shape can share one instance.
fn bake_shape(def: &AnimGraphDef, g: &AnimGraph) -> Vec<String> {
    let mut out: Vec<String> = def
        .params
        .iter()
        .map(|(n, p)| {
            let k = match p {
                ParamDef::Float(_) => 'f',
                ParamDef::Bool(_) => 'b',
                ParamDef::Trigger => 't',
            };
            format!("p{k}{n}")
        })
        .collect();
    for (m, machine) in def.machines().iter().enumerate() {
        out.push(format!("m{m}:{}", machine.states.len()));
        out.extend(machine.states.iter().map(|(n, _)| format!("s{m}{n}")));
    }
    out.extend((0..g.clip_count()).map(|i| format!("c{:?}", g.clip(i).id)));
    out
}

/// A short label for a condition (the canvas's arrows).
pub fn cond_label(c: &CondDef) -> String {
    match c {
        CondDef::Always => "always".into(),
        CondDef::Trigger(p) => format!("{p}!"),
        CondDef::Finished => "finished".into(),
        CondDef::Param(p) => p.clone(),
        CondDef::Not(x) => format!("not {}", cond_label(x)),
        CondDef::And(v) => v.iter().map(cond_label).collect::<Vec<_>>().join(" & "),
        CondDef::Or(v) => v.iter().map(cond_label).collect::<Vec<_>>().join(" | "),
        CondDef::Greater(p, v) => format!("{p} > {v}"),
        CondDef::Less(p, v) => format!("{p} < {v}"),
        CondDef::After(s) => format!("after {s} s"),
    }
}

/// A condition as the RON the transition editor shows.
fn cond_ron(c: &CondDef) -> String {
    ron::to_string(c).unwrap_or_default()
}

const BOX: Vec2 = Vec2::new(132.0, 38.0);

/// How far a transition's line sits from the straight one between the same
/// two boxes: `k` of `n` edges leaving the same state for the same state
/// spread out (`n == 1`: the base offset, which also keeps A to B and B to A
/// apart).
fn edge_offset(k: usize, n: usize) -> f32 {
    7.0 + (k as f32 - (n as f32 - 1.0) * 0.5) * 10.0
}

/// The canvas: states, transitions, the live state and the fade; drag a
/// state to move it, click to select. Returns whether the graph changed
/// (the layout moved, or a typed edit was kept as the selection moved):
/// save it.
pub fn canvas(ui: &mut egui::Ui, rect: Rect, g: &mut GraphEdit) -> bool {
    g.normalize();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, c::BG0);
    // A faint grid.
    let mut x = rect.min.x;
    while x < rect.max.x {
        p.line_segment(
            [Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)],
            (1.0, c::BG1),
        );
        x += 24.0;
    }
    let origin = rect.min.to_vec2();
    let n = states_in(&g.def, g.layer).len();
    let boxes: Vec<Rect> = (0..n)
        .map(|i| Rect::from_min_size(g.pos(i) + origin, BOX))
        .collect();
    let any = Rect::from_min_size(rect.min + Vec2::new(6.0, 6.0), Vec2::new(44.0, 20.0));
    let live = g.live_state();
    let fading = g.live_fade();
    // Transitions: a line between box edges, an arrowhead, its condition.
    let mut hit: Option<Sel> = None;
    let mut hit_d = f32::MAX;
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    // The ends of each transition (None: a dangling one, listed but not
    // drawn), and how many share the same two ends.
    let ends: Vec<Option<(Option<usize>, usize)>> = transitions_in(&g.def, g.layer)
        .iter()
        .map(|t| {
            let to = states_in(&g.def, g.layer)
                .iter()
                .position(|(nm, _)| *nm == t.to)?;
            let from = match &t.from {
                From::Any => None,
                From::State(f) => Some(
                    states_in(&g.def, g.layer)
                        .iter()
                        .position(|(nm, _)| nm == f)?,
                ),
            };
            Some((from, to))
        })
        .collect();
    for (ti, t) in transitions_in(&g.def, g.layer).iter().enumerate() {
        let Some((from, to)) = ends[ti] else {
            continue;
        };
        // Parallel transitions (same ends) sit apart; this is the k-th.
        let same = |o: &Option<(Option<usize>, usize)>| *o == Some((from, to));
        let total = ends.iter().filter(|o| same(o)).count();
        let k = ends[..ti].iter().filter(|o| same(o)).count();
        let selected = g.selected == Some(Sel::Transition(ti));
        let active = fading.is_some_and(|(f, _)| {
            matches!(&t.from, From::State(name) if states_in(&g.def, g.layer).get(f).is_some_and(|s| s.0 == *name))
                && Some(to) == live
        });
        let col = if selected {
            c::ACCENT_TEXT
        } else if active {
            c::PLAY
        } else {
            c::TEXT_FAINT
        };
        let width = if selected { 2.5 } else { 1.5 };
        if from == Some(to) {
            // A self-transition: a loop over the box's top edge.
            let r = boxes[to];
            let cx = r.center().x + (k as f32 - (total as f32 - 1.0) * 0.5) * 30.0;
            let ctr = Pos2::new(cx, r.min.y - 7.0);
            let rad = 12.0;
            p.circle_stroke(ctr, rad, Stroke::new(width, col));
            let tip = Pos2::new(cx + 9.0, r.min.y);
            let head = tip + Vec2::new(0.0, -9.0);
            let n2 = Vec2::new(4.5, 0.0);
            p.add(egui::Shape::convex_polygon(
                vec![tip, head + n2, head - n2],
                col,
                Stroke::NONE,
            ));
            p.text(
                ctr - Vec2::new(0.0, rad + 7.0),
                egui::Align2::CENTER_CENTER,
                cond_label(&t.when),
                egui::FontId::proportional(10.5),
                col,
            );
            if let Some(pt) = pointer {
                let d = ((pt - ctr).length() - rad).abs();
                if d < 6.0 && pt.y < r.min.y && d < hit_d {
                    hit = Some(Sel::Transition(ti));
                    hit_d = d;
                }
            }
            continue;
        }
        let a = match from {
            None => any.center(),
            Some(i) => boxes[i].center(),
        };
        let b = boxes[to].center();
        let d = (b - a).normalized();
        let side = Vec2::new(-d.y, d.x) * edge_offset(k, total);
        let (a, b) = (a + side, b + side);
        let end = edge(boxes[to], a, b);
        p.line_segment([a, end], Stroke::new(width, col));
        let head = end - d * 9.0;
        let n2 = Vec2::new(-d.y, d.x) * 4.5;
        p.add(egui::Shape::convex_polygon(
            vec![end, head + n2, head - n2],
            col,
            Stroke::NONE,
        ));
        let mid = a + (end - a) * 0.5;
        p.text(
            mid,
            egui::Align2::CENTER_CENTER,
            cond_label(&t.when),
            egui::FontId::proportional(10.5),
            col,
        );
        if let Some(pt) = pointer {
            let dist = seg_dist(pt, a, end);
            if dist < 6.0 && dist < hit_d {
                hit = Some(Sel::Transition(ti));
                hit_d = dist;
            }
        }
    }
    if transitions_in(&g.def, g.layer)
        .iter()
        .any(|t| t.from == From::Any)
    {
        p.rect_filled(any, 10.0, c::BG3);
        p.text(
            any.center(),
            egui::Align2::CENTER_CENTER,
            "any",
            egui::FontId::proportional(11.0),
            c::TEXT_WEAK,
        );
    }
    let start = start_index_in(&g.def, g.layer);
    for (i, r) in boxes.iter().enumerate() {
        let (name, s) = &states_in(&g.def, g.layer)[i];
        let on = live == Some(i);
        let sel = g.selected == Some(Sel::State(i));
        p.rect_filled(*r, 7.0, if on { c::ACCENT_SOFT } else { c::BG2 });
        p.rect_stroke(
            *r,
            7.0,
            Stroke::new(
                if sel { 2.0 } else { 1.0 },
                if sel { c::ACCENT_TEXT } else { c::BORDER },
            ),
            egui::StrokeKind::Inside,
        );
        let glyph = match s {
            StateDef::Clip { .. } => icon::FILM_STRIP,
            StateDef::Blend1D { .. } => icon::SLIDERS_HORIZONTAL,
            StateDef::Blend2D { .. } => icon::GRID_FOUR,
        };
        // The start state carries a flag (the editor's fonts have no arrows).
        let star = if i == start {
            format!("  {}", icon::FLAG_CHECKERED)
        } else {
            String::new()
        };
        p.text(
            r.left_center() + Vec2::new(8.0, -6.0),
            egui::Align2::LEFT_CENTER,
            format!("{glyph} {name}{star}"),
            egui::FontId::proportional(12.5),
            if on { c::TEXT } else { c::TEXT_WEAK },
        );
        let sub = match s {
            StateDef::Clip { clip, .. } => clip.clone(),
            StateDef::Blend1D { param, points, .. } => format!("{param}: {} clips", points.len()),
            StateDef::Blend2D { x, y, points, .. } => {
                format!("{x} × {y}: {} clips", points.len())
            }
        };
        p.text(
            r.left_center() + Vec2::new(8.0, 8.0),
            egui::Align2::LEFT_CENTER,
            sub,
            egui::FontId::proportional(10.5),
            c::TEXT_FAINT,
        );
        if on && let Some(inst) = &g.inst {
            // The state's clock as a bar under it.
            let k = (inst.clock() / 1.0).fract().abs();
            let bar = Rect::from_min_size(
                r.left_bottom() + Vec2::new(4.0, -4.0),
                Vec2::new((r.width() - 8.0) * k, 2.0),
            );
            p.rect_filled(bar, 1.0, c::PLAY);
        }
        if let Some(pt) = pointer
            && r.contains(pt)
        {
            hit = Some(Sel::State(i));
        }
    }
    let mut moved = false;
    if resp.drag_started() {
        moved |= g.select(hit);
    }
    if resp.dragged()
        && let Some(Sel::State(i)) = g.selected
    {
        let np = g.pos(i) + resp.drag_delta();
        let np = Pos2::new(
            np.x.clamp(0.0, (rect.width() - BOX.x).max(0.0)),
            np.y.clamp(0.0, (rect.height() - BOX.y).max(0.0)),
        );
        g.set_pos(i, np);
    }
    if resp.drag_stopped() && matches!(g.selected, Some(Sel::State(_))) {
        moved = true;
    }
    if resp.clicked() {
        moved |= g.select(hit);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Other,
            true,
            format!("Graph canvas: {n} states"),
        )
    });
    moved
}

/// Where the segment a→b enters `r` (the arrow's tip).
fn edge(r: Rect, a: Pos2, b: Pos2) -> Pos2 {
    let mut t = 1.0f32;
    let d = b - a;
    for (lo, hi, o, dd) in [(r.min.x, r.max.x, a.x, d.x), (r.min.y, r.max.y, a.y, d.y)] {
        if dd.abs() > 1e-3 {
            for edge in [lo, hi] {
                let k = (edge - o) / dd;
                if k > 0.0 && k < t {
                    let q = a + d * k;
                    if q.x >= r.min.x - 0.5
                        && q.x <= r.max.x + 0.5
                        && q.y >= r.min.y - 0.5
                        && q.y <= r.max.y + 0.5
                    {
                        t = k;
                    }
                }
            }
        }
    }
    a + d * t
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let k = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * k - p).length()
}

/// A combo box as wide as what is left of the row (at most 200 px) over
/// `items`; returns the picked index.
fn pick(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    current: &str,
    items: &[String],
) -> Option<usize> {
    let w = ui.available_width().min(200.0);
    pick_w(ui, id, label, current, items, w)
}

fn pick_w(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    current: &str,
    items: &[String],
    w: f32,
) -> Option<usize> {
    let mut out = None;
    let w = w.max(30.0);
    theme::fixed_width(ui, w, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(current)
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                for (i, it) in items.iter().enumerate() {
                    if ui.selectable_label(it == current, it).clicked() {
                        out = Some(i);
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, label));
    });
    out
}

/// The side panel: parameters, the selection, adding, the issues. Returns
/// whether the graph changed (save it).
pub fn controls(ui: &mut egui::Ui, g: &mut GraphEdit, clips: &[String]) -> bool {
    g.normalize();
    g.typing = false;
    let mut changed = layers_ui(ui, g, clips);
    // ---- parameters: live values (and the list itself) ----
    theme::component(
        ui,
        "graph-params",
        icon::SLIDERS,
        c::ACCENT,
        "Parameters",
        |ui| {
            let params = g.def.params.clone();
            let mut remove = None;
            for (pi, (name, kind)) in params.iter().enumerate() {
                ui.horizontal(|ui| {
                    match kind {
                        ParamDef::Float(_) => {
                            let mut v = g.param(name).unwrap_or(0.0);
                            let (lo, hi) = float_range(&g.def, name);
                            ui.spacing_mut().slider_width =
                                (ui.available_width() - 150.0).clamp(30.0, 140.0);
                            ui.label(RichText::new(name).color(c::TEXT_WEAK));
                            if ui.add(egui::Slider::new(&mut v, lo..=hi)).changed() {
                                g.set_param(name, v);
                            }
                        }
                        ParamDef::Bool(_) => {
                            let mut on = g.param(name).unwrap_or(0.0) != 0.0;
                            if ui.checkbox(&mut on, name.as_str()).changed() {
                                g.set_param(name, on as u8 as f32);
                            }
                        }
                        ParamDef::Trigger => {
                            let r = ui
                                .button(format!("{} {name}", icon::LIGHTNING))
                                .on_hover_text("Fire the trigger");
                            let label = format!("Fire {name}");
                            r.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label)
                            });
                            if r.clicked() {
                                g.set_param(name, 1.0);
                            }
                        }
                    }
                    if theme::named_icon_button(
                        ui,
                        icon::TRASH,
                        &format!("Remove parameter {name}"),
                    )
                    .clicked()
                    {
                        remove = Some(pi);
                    }
                });
            }
            if let Some(pi) = remove {
                let name = g.def.params[pi].0.clone();
                let users = g.def.param_users(&name);
                if users.is_empty() {
                    g.def.params.remove(pi);
                    g.note = None;
                    changed = true;
                } else {
                    // Removing it would leave these pointing at nothing.
                    g.note = Some(format!(
                        "`{name}` is still used by {}: change those first",
                        users.join(", ")
                    ));
                }
            }
            if let Some(note) = &g.note {
                ui.add(egui::Label::new(RichText::new(note).size(11.0).color(c::WARN)).wrap());
            }
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 170.0).max(40.0);
                ui.add(egui::TextEdit::singleline(&mut g.new_param).desired_width(w));
                let kinds = ["Float".to_string(), "Bool".into(), "Trigger".into()];
                if let Some(k) = pick_w(
                    ui,
                    "graph-param-kind",
                    "Parameter kind",
                    &kinds[g.new_kind].clone(),
                    &kinds,
                    80.0,
                ) {
                    g.new_kind = k;
                }
                if ui
                    .button(format!("{} Add", icon::PLUS))
                    .on_hover_text("Add a parameter")
                    .clicked()
                {
                    let n = g.new_param.trim().to_string();
                    if !n.is_empty() && g.def.param(&n).is_none() {
                        let p = match g.new_kind {
                            1 => ParamDef::Bool(false),
                            2 => ParamDef::Trigger,
                            _ => ParamDef::Float(0.0),
                        };
                        g.def.params.push((n, p));
                        changed = true;
                    }
                }
            });
        },
    );

    // ---- the states as a list (the canvas's twin: keyboard, screen readers, tests) ----
    theme::component(
        ui,
        "graph-states",
        icon::TREE_STRUCTURE,
        c::TEXT,
        "States",
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for i in 0..states_in(&g.def, g.layer).len() {
                    let name = states_in(&g.def, g.layer)[i].0.clone();
                    let on = g.selected == Some(Sel::State(i));
                    let live = g.live_state() == Some(i);
                    let text = if live {
                        RichText::new(&name).color(c::PLAY)
                    } else {
                        RichText::new(&name)
                    };
                    if ui
                        .add(
                            egui::Button::new(text)
                                .selected(on)
                                .frame_when_inactive(false),
                        )
                        .clicked()
                    {
                        changed |= g.select(Some(Sel::State(i)));
                    }
                }
            });
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 190.0).max(40.0);
                ui.add(egui::TextEdit::singleline(&mut g.new_name).desired_width(w));
                let named = |ui: &mut egui::Ui, text: String, name: &str| {
                    let r = ui.button(text).on_hover_text(name);
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                    });
                    r.clicked()
                };
                if named(ui, format!("{} Clip", icon::PLUS), "Add a clip state") {
                    g.add_state(false, clips);
                    changed = true;
                }
                if named(ui, format!("{} Blend", icon::PLUS), "Add a blend space") {
                    g.add_state(true, clips);
                    changed = true;
                }
                if named(ui, format!("{} 2D", icon::PLUS), "Add a 2D blend space") {
                    g.add_state_kind(2, clips);
                    changed = true;
                }
            });
        },
    );

    // ---- the transitions as a list: every one can be picked here, the ones
    // the canvas can't show too (a state to itself, the same two states
    // twice, one to a state that is gone) ----
    theme::component(
        ui,
        "graph-transitions",
        icon::ARROW_RIGHT,
        c::PREFAB,
        "Transitions",
        |ui| {
            let n = transitions_in(&g.def, g.layer).len();
            if n == 0 {
                ui.label(
                    RichText::new("none: a state's Transition button adds one")
                        .size(11.0)
                        .color(c::TEXT_FAINT),
                );
            }
            for i in 0..n {
                let t = &transitions_in(&g.def, g.layer)[i];
                let from = match &t.from {
                    From::Any => "any".to_string(),
                    From::State(s) => s.clone(),
                };
                let known = |name: &str| states_in(&g.def, g.layer).iter().any(|(n, _)| n == name);
                let dangling = !known(&t.to) || matches!(&t.from, From::State(s) if !known(s));
                let label = format!("{i}: {from} to {} ({})", t.to, cond_label(&t.when));
                let text = if dangling {
                    RichText::new(label).color(c::ERROR)
                } else {
                    RichText::new(label)
                };
                let on = g.selected == Some(Sel::Transition(i));
                let r = ui.add(
                    egui::Button::new(text)
                        .selected(on)
                        .frame_when_inactive(false)
                        .truncate(),
                );
                let name = format!("Transition {i}");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
                if r.clicked() {
                    changed |= g.select(Some(Sel::Transition(i)));
                }
            }
        },
    );

    // ---- the selection ----
    match g.selected {
        Some(Sel::State(i)) if i < states_in(&g.def, g.layer).len() => {
            changed |= state_ui(ui, g, i, clips)
        }
        Some(Sel::Transition(i)) if i < transitions_in(&g.def, g.layer).len() => {
            changed |= transition_ui(ui, g, i)
        }
        _ => {}
    }

    // ---- issues ----
    let errors = g.issues.iter().filter(|i| i.level == Level::Error).count();
    let title = if g.issues.is_empty() {
        "Check: ok".to_string()
    } else {
        format!(
            "Check: {errors} error(s), {} warning(s)",
            g.issues.len() - errors
        )
    };
    theme::component(
        ui,
        "graph-issues",
        icon::CHECK_CIRCLE,
        if errors > 0 { c::ERROR } else { c::OK },
        &title,
        |ui| {
            if g.issues.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "{} names, kinds, clips and reachability",
                        icon::CHECK_CIRCLE
                    ))
                    .color(c::OK),
                );
            }
            for i in &g.issues {
                let col = if i.level == Level::Error {
                    c::ERROR
                } else {
                    c::WARN
                };
                ui.add(
                    egui::Label::new(RichText::new(format!("{}: {}", i.at, i.message)).color(col))
                        .wrap(),
                );
            }
            ui.label(
                RichText::new(format!("Same checks: cargo xtask anim check {}", g.name))
                    .size(11.0)
                    .color(c::TEXT_FAINT),
            );
        },
    );
    // ---- what the previewed look's tier folds (issue #112) ----
    if !g.folds.is_empty() {
        let n = g.folds.len();
        theme::component(
            ui,
            "graph-folds",
            icon::STACK,
            c::WARN,
            &format!("This look folds the pose ({n})"),
            |ui| {
                for f in &g.folds {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{}: {}", f.at, f.message)).color(c::TEXT_WEAK),
                        )
                        .wrap(),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "Every tier: cargo xtask anim check {} --platform n64",
                        g.name
                    ))
                    .size(11.0)
                    .color(c::TEXT_FAINT),
                );
            },
        );
    }
    // What a drag or the keyboard changed in memory is written once the
    // pointer and the keyboard are free, not on every frame of the edit.
    let busy = g.typing || ui.input(|i| i.pointer.any_down());
    if g.unsaved && !busy {
        changed = true;
    }
    changed
}

/// Widgets that change a value continuously (a drag, a slider, typing) note
/// it here; the panel writes the file once the edit is over, not on every
/// frame of it.
#[derive(Default)]
struct Soft {
    changed: bool,
    typing: bool,
}

impl Soft {
    fn note(&mut self, r: &egui::Response) {
        self.changed |= r.changed();
        self.typing |= r.has_focus();
    }

    fn finish(self, g: &mut GraphEdit) {
        g.unsaved |= self.changed;
        g.typing |= self.typing;
    }
}

/// A single-line text field over a value the panel rebuilds every frame
/// (a name in the graph): the text typed so far lives in `buf` (under
/// `key`, what it edits) while the field has the keyboard, and the result
/// comes back once, when it loses it (Enter or a click away; Escape drops
/// the edit). Binding a `TextEdit` to a string rebuilt each frame loses
/// every character typed.
pub fn buffered_text(
    ui: &mut egui::Ui,
    buf: &mut Option<(String, String)>,
    key: &str,
    current: &str,
    width: f32,
) -> (egui::Response, Option<String>) {
    let mut text = match buf {
        Some((k, t)) if k == key => t.clone(),
        _ => current.to_string(),
    };
    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(width));
    let mut out = None;
    if r.lost_focus() {
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !cancelled && text != current {
            out = Some(text);
        }
        if matches!(buf, Some((k, _)) if k == key) {
            *buf = None;
        }
    } else if r.has_focus() || r.changed() {
        *buf = Some((key.to_string(), text));
    } else if matches!(buf, Some((k, _)) if k == key) {
        // Not typing here any more (the field went away and came back).
        *buf = None;
    }
    (r, out)
}

/// The machines (the base and each layer), the selected layer's settings
/// and its joint mask. Returns whether the graph changed.
fn layers_ui(ui: &mut egui::Ui, g: &mut GraphEdit, clips: &[String]) -> bool {
    let mut changed = false;
    let mut soft = Soft::default();
    theme::component(ui, "graph-layers", icon::STACK, c::ACCENT, "Layers", |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut pick = None;
            let names: Vec<String> = std::iter::once("Base".to_string())
                .chain(g.def.layers.iter().map(|l| l.name.clone()))
                .collect();
            for (k, n) in names.iter().enumerate() {
                let r = ui.add(
                    egui::Button::new(n.as_str())
                        .selected(g.layer == k)
                        .frame_when_inactive(false),
                );
                let label = format!("Layer {n}");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                if r.clicked() {
                    pick = Some(k);
                }
            }
            if let Some(k) = pick {
                changed |= g.switch_layer(k);
            }
            let r = ui.button(format!("{} Layer", icon::PLUS)).on_hover_text(
                "A layer over the others: its own states, on the joints of its mask",
            );
            r.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add a layer")
            });
            if r.clicked() && g.def.layers.len() < trino_core::anim::graph::MAX_LAYERS {
                let mut name = "layer".to_string();
                let mut k = 2;
                while g.def.layers.iter().any(|l| l.name == name) {
                    name = format!("layer-{k}");
                    k += 1;
                }
                let clip = clips.first().cloned().unwrap_or_default();
                g.flush();
                g.def.layers.push(sa::LayerDef::starter(&name, &clip));
                g.switch_layer(g.def.layers.len());
                changed = true;
            }
        });
        if g.layer == 0 {
            ui.label(
                RichText::new("The base moves every joint; layers above it play on their masks.")
                    .size(11.0)
                    .color(c::TEXT_FAINT),
            );
            return;
        }
        let li = g.layer - 1;
        if li >= g.def.layers.len() {
            // The layer is gone (an outside edit): back to the base.
            g.normalize();
            return;
        }
        let floats: Vec<String> = g
            .def
            .params
            .iter()
            .filter(|(_, p)| matches!(p, ParamDef::Float(_)))
            .map(|(n, _)| n.clone())
            .collect();
        let mut remove = false;
        {
            let taken: Vec<String> = g.def.layers.iter().map(|l| l.name.clone()).collect();
            let Some(l) = g.def.layers.get_mut(li) else {
                return;
            };
            theme::prop(ui, "Name", |ui| {
                let key = format!("layer-name:{li}");
                let w = ui.available_width();
                let (r, done) = buffered_text(ui, &mut g.edit, &key, &l.name, w);
                g.typing |= r.has_focus();
                if let Some(text) = done {
                    let text = text.trim().to_string();
                    if text.is_empty() || taken.contains(&text) {
                        g.note = Some(format!("`{text}`: empty or already a layer"));
                    } else {
                        l.name = text;
                        g.note = None;
                        changed = true;
                    }
                }
            });
            let modes = ["Override".to_string(), "Additive".into()];
            let cur = (l.mode == sa::LayerModeDef::Additive) as usize;
            theme::prop(ui, "Mode", |ui| {
                if let Some(k) = pick(
                    ui,
                    "graph-layer-mode",
                    "Layer mode",
                    &modes[cur].clone(),
                    &modes,
                ) {
                    l.mode = if k == 1 {
                        sa::LayerModeDef::Additive
                    } else {
                        sa::LayerModeDef::Override
                    };
                    changed = true;
                }
            });
            let mut opts = vec!["value".to_string()];
            opts.extend(floats.iter().cloned());
            let cur = match &l.weight {
                sa::WeightDef::Param(p) => p.clone(),
                sa::WeightDef::Value(_) => "value".into(),
            };
            theme::prop(ui, "Weight", |ui| {
                if let Some(k) = pick(ui, "graph-layer-weight", "Layer weight", &cur, &opts) {
                    l.weight = if k == 0 {
                        sa::WeightDef::Value(1.0)
                    } else {
                        sa::WeightDef::Param(opts[k].clone())
                    };
                    changed = true;
                }
            });
            if let sa::WeightDef::Value(v) = &mut l.weight {
                theme::prop(ui, "Value", |ui| {
                    soft.note(&ui.add(egui::Slider::new(v, 0.0..=1.0)));
                });
            }
        }
        if let Some(note) = &g.note {
            ui.label(RichText::new(note).size(11.0).color(c::WARN));
        }
        // The mask: click the skeleton's joints, or tick them.
        let joints = g.joints.clone();
        if joints.is_empty() {
            ui.label(
                RichText::new("The model's joint names are unknown: the mask can't be edited here")
                    .size(11.0)
                    .color(c::TEXT_FAINT),
            );
        } else {
            let list = g.joint_list();
            let mask = g.def.layers[li].mask.clone();
            let all = mask.is_empty();
            let bits = sa::mask_bits(&mask, &list).unwrap_or(0);
            ui.label(
                RichText::new(if all {
                    "Mask: every joint (click joints to pick some; Shift: a joint and all under it)"
                        .to_string()
                } else {
                    format!(
                        "Mask: {} of {} joints ({})",
                        bits.count_ones().min(joints.len() as u32),
                        joints.len(),
                        mask.join(", ")
                    )
                })
                .color(c::TEXT_WEAK),
            );
            ui.horizontal(|ui| {
                ui.selectable_value(&mut g.mask_in_3d, false, "Skeleton")
                    .on_hover_text("The rest skeleton seen from the front");
                ui.selectable_value(&mut g.mask_in_3d, true, "In the preview")
                    .on_hover_text(
                        "Click joints on the model in the 3D preview (Shift: a subtree)",
                    );
            });
            let picked = if g.mask_in_3d {
                ui.label(
                    RichText::new(
                        "Click a joint in the preview to toggle it; Shift+click toggles it and every joint under it. The preview holds still while you pick.",
                    )
                    .size(11.0)
                    .color(c::TEXT_FAINT),
                );
                g.mask_pick.take()
            } else {
                mask_view(ui, &g.rest, &joints, bits)
            };
            if let Some((j, subtree)) = picked {
                sa::mask_toggle(&mut g.def.layers[li].mask, &list, j, subtree);
                changed = true;
            }
            ui.horizontal_wrapped(|ui| {
                for (j, n) in joints.iter().enumerate() {
                    let mut on = j < sa::MAX_MASK_JOINTS && bits & (1u128 << j) != 0;
                    if ui.checkbox(&mut on, n.as_str()).changed() {
                        sa::mask_toggle(&mut g.def.layers[li].mask, &list, j, false);
                        changed = true;
                    }
                }
            });
        }
        if ui
            .button(format!("{} Delete layer", icon::TRASH))
            .on_hover_text("Remove the layer, its states and transitions")
            .clicked()
        {
            remove = true;
        }
        if remove {
            g.def.layers.remove(li);
            g.switch_layer(0);
            changed = true;
        }
    });
    soft.finish(g);
    changed
}

/// The model's rest skeleton seen from the front: a dot per joint (lit
/// when in the mask), a line to its parent. Returns the clicked joint.
fn mask_view(
    ui: &mut egui::Ui,
    rest: &[(trino_core::Vec3, Option<usize>)],
    joints: &[String],
    bits: u128,
) -> Option<(usize, bool)> {
    let w = (ui.available_width() - 4.0).max(80.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 150.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, c::BG0);
    if rest.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for (v, _) in rest {
        lo = lo.min(Vec2::new(v.x, v.y));
        hi = hi.max(Vec2::new(v.x, v.y));
    }
    let span = (hi - lo).max(Vec2::splat(1e-3));
    // A diagram, not a drawing: each axis fills the box (a biped is tall
    // and narrow; uniform scale piles its legs' labels on each other).
    let kx = (rect.width() - 140.0).max(40.0) / span.x;
    let ky = (rect.height() - 24.0) / span.y;
    let mid = rect.center();
    let c0 = (lo + hi) * 0.5;
    // Front view: the model faces +Z, its left (+X) on the screen's right.
    let at = |v: trino_core::Vec3| Pos2::new(mid.x + (v.x - c0.x) * kx, mid.y - (v.y - c0.y) * ky);
    let on = |j: usize| j < sa::MAX_MASK_JOINTS && bits & (1u128 << j) != 0;
    for (j, (v, parent)) in rest.iter().enumerate() {
        if let Some(pj) = parent {
            p.line_segment([at(*v), at(rest[*pj].0)], (1.5, c::BORDER));
        }
        let _ = j;
    }
    let mut clicked = None;
    let pointer = resp.interact_pointer_pos();
    for (j, (v, _)) in rest.iter().enumerate() {
        let q = at(*v);
        p.circle_filled(q, 5.0, if on(j) { c::ACCENT } else { c::BG3 });
        if let Some(name) = joints.get(j) {
            // Labels away from the middle: the left side's to the left.
            let left = q.x < mid.x - 1.0;
            p.text(
                q + Vec2::new(if left { -7.0 } else { 7.0 }, 0.0),
                if left {
                    egui::Align2::RIGHT_CENTER
                } else {
                    egui::Align2::LEFT_CENTER
                },
                name,
                egui::FontId::proportional(9.5),
                c::TEXT_FAINT,
            );
        }
        if resp.clicked()
            && let Some(pt) = pointer
            && (pt - q).length() < 8.0
        {
            clicked = Some((j, ui.input(|i| i.modifiers.shift)));
        }
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Layer mask"));
    clicked
}

/// A float parameter's slider range: around a blend space's points, else 0..5.
fn float_range(def: &AnimGraphDef, name: &str) -> (f32, f32) {
    let mut lo: f32 = 0.0;
    let mut hi: f32 = 5.0;
    for (_, s) in def.machines().iter().flat_map(|m| m.states.iter()) {
        if let StateDef::Blend2D { x, y, points, .. } = s
            && (x == name || y == name)
        {
            let v = points.iter().map(|p| if x == name { p.0 } else { p.1 });
            lo = v.clone().fold(lo, f32::min) * 1.25;
            hi = v.fold(f32::MIN, f32::max).max(0.1) * 1.25;
        }
        if let StateDef::Blend1D {
            param,
            points,
            wrap,
            ..
        } = s
            && param == name
            && let (Some(a), Some(b)) = (points.first(), points.last())
        {
            lo = a.0.min(0.0);
            hi = match wrap {
                Some(w) => a.0 + w,
                None => b.0 + (b.0 - a.0).max(1.0) * 0.25,
            };
        }
    }
    (lo, hi.max(lo + 0.1))
}

fn state_ui(ui: &mut egui::Ui, g: &mut GraphEdit, i: usize, clips: &[String]) -> bool {
    let mut changed = false;
    let name = states_in(&g.def, g.layer)[i].0.clone();
    let floats: Vec<String> = g
        .def
        .params
        .iter()
        .filter(|(_, p)| matches!(p, ParamDef::Float(_)))
        .map(|(n, _)| n.clone())
        .collect();
    let layer = g.layer;
    let weights = g.graph().zip(g.inst.as_ref()).map(|(gr, inst)| {
        let mut cbuf = [trino_core::anim::Contribution::NONE; 6];
        let n = inst.layer_contributions(&gr, layer, &mut cbuf);
        cbuf[..n]
            .iter()
            .map(|x| (gr.clip(x.clip).id, x.weight))
            .collect::<Vec<_>>()
    });
    let live = g.live_state() == Some(i);
    let blend_value = match &states_in(&g.def, g.layer)[i].1 {
        StateDef::Blend1D { param, .. } => g.param(param),
        _ => None,
    };
    let blend_xy = match &states_in(&g.def, g.layer)[i].1 {
        StateDef::Blend2D { x, y, .. } => Some((
            x.clone(),
            y.clone(),
            g.param(x).unwrap_or(0.0),
            g.param(y).unwrap_or(0.0),
        )),
        _ => None,
    };
    let mut set_xy: Option<(f32, f32)> = None;
    let mut drag2d = g.drag2d;
    let mut rename: Option<String> = None;
    let mut removed = false;
    let mut soft = Soft::default();
    theme::component(
        ui,
        "graph-state",
        icon::FILM_STRIP,
        c::MODEL,
        &format!("State {name}"),
        |ui| {
            theme::prop(ui, "Name", |ui| {
                let key = format!("state-name:{layer}:{name}");
                let w = ui.available_width();
                let (r, done) = buffered_text(ui, &mut g.edit, &key, &name, w);
                soft.typing |= r.has_focus();
                rename = done;
            });
            if let Some(note) = &g.note {
                ui.label(RichText::new(note).size(11.0).color(c::WARN));
            }
            let (_, s) = &mut states_in_mut(&mut g.def, g.layer)[i];
            match s {
                StateDef::Clip {
                    clip,
                    looping,
                    speed,
                    speed_param,
                    root_motion,
                    events,
                } => {
                    theme::prop(ui, "Clip", |ui| {
                        if let Some(k) = pick(ui, "graph-clip", "State clip", &clip.clone(), clips)
                        {
                            *clip = clips[k].clone();
                            changed = true;
                        }
                    });
                    let loops = ["clip's".to_string(), "loop".into(), "once".into()];
                    let cur = match looping {
                        None => 0,
                        Some(true) => 1,
                        Some(false) => 2,
                    };
                    theme::prop(ui, "Loop", |ui| {
                        if let Some(k) = pick(
                            ui,
                            "graph-loop",
                            "Loop override",
                            &loops[cur].clone(),
                            &loops,
                        ) {
                            *looping = [None, Some(true), Some(false)][k];
                            changed = true;
                        }
                    });
                    theme::prop(ui, "Speed", |ui| {
                        soft.note(
                            &ui.add(egui::DragValue::new(speed).range(0.0..=10.0).speed(0.01)),
                        );
                    });
                    let mut opts = vec!["none".to_string()];
                    opts.extend(floats.iter().cloned());
                    theme::prop(ui, "× param", |ui| {
                        let cur = speed_param.clone().unwrap_or_else(|| "none".into());
                        if let Some(k) =
                            pick(ui, "graph-speed-param", "Speed parameter", &cur, &opts)
                        {
                            *speed_param = (k > 0).then(|| opts[k].clone());
                            changed = true;
                        }
                    });
                    changed |= ui.checkbox(root_motion, "Root motion").changed();
                    let mut remove = None;
                    for (k, (t, n)) in events.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            soft.note(
                                &ui.add(
                                    egui::DragValue::new(t)
                                        .range(0.0..=60.0)
                                        .speed(0.01)
                                        .suffix(" s"),
                                ),
                            );
                            let w = (ui.available_width() - 30.0).max(40.0);
                            soft.note(&ui.add(egui::TextEdit::singleline(n).desired_width(w)));
                            if theme::named_icon_button(ui, icon::TRASH, "Remove state event")
                                .clicked()
                            {
                                remove = Some(k);
                            }
                        });
                    }
                    if let Some(k) = remove {
                        events.remove(k);
                        changed = true;
                    }
                    if ui
                        .button(format!("{} State event", icon::FLAG))
                        .on_hover_text("An event of this state (the clip's own are in Clips mode)")
                        .clicked()
                    {
                        events.push((0.0, "event".into()));
                        changed = true;
                    }
                }
                StateDef::Blend1D {
                    param,
                    points,
                    wrap,
                    speed,
                    speed_param,
                    root_motion,
                } => {
                    theme::prop(ui, "Param", |ui| {
                        if let Some(k) = pick(
                            ui,
                            "graph-blend-param",
                            "Blend parameter",
                            &param.clone(),
                            &floats,
                        ) {
                            *param = floats[k].clone();
                            changed = true;
                        }
                    });
                    // The blend space: its points on a line, the value now, the weights.
                    blend_bar(ui, points, *wrap, blend_value.filter(|_| live));
                    if let Some(w) = weights.as_ref().filter(|_| live) {
                        let text: Vec<String> = w
                            .iter()
                            .map(|(id, k)| {
                                let n = clips
                                    .iter()
                                    .find(|c| trino_core::ClipId::from_name(c) == *id)
                                    .cloned()
                                    .unwrap_or_default();
                                format!("{n} {:.0}%", k * 100.0)
                            })
                            .collect();
                        ui.label(
                            RichText::new(text.join(" · "))
                                .monospace()
                                .color(c::TEXT_WEAK),
                        );
                    }
                    let mut remove = None;
                    for (k, (val, clip)) in points.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            soft.note(&ui.add(egui::DragValue::new(val).speed(0.01)));
                            let w = ui.available_width() - 36.0;
                            if let Some(j) = pick_w(
                                ui,
                                &format!("graph-point-{k}"),
                                "Point clip",
                                &clip.clone(),
                                clips,
                                w,
                            ) {
                                *clip = clips[j].clone();
                                changed = true;
                            }
                            if theme::named_icon_button(ui, icon::TRASH, "Remove point").clicked() {
                                remove = Some(k);
                            }
                        });
                    }
                    if let Some(k) = remove {
                        points.remove(k);
                        changed = true;
                    }
                    if ui.button(format!("{} Point", icon::PLUS)).clicked() {
                        let v = points.last().map_or(0.0, |p| p.0 + 1.0);
                        points.push((v, clips.first().cloned().unwrap_or_default()));
                        changed = true;
                    }
                    let mut w = wrap.unwrap_or(0.0);
                    theme::prop(ui, "Wrap", |ui| {
                        let r = ui
                            .add(egui::DragValue::new(&mut w).range(0.0..=720.0))
                            .on_hover_text(
                                "A circular parameter's period (360 for an angle); 0 = none",
                            );
                        if r.changed() {
                            *wrap = (w > 0.0).then_some(w);
                        }
                        soft.note(&r);
                    });
                    theme::prop(ui, "Speed", |ui| {
                        soft.note(
                            &ui.add(egui::DragValue::new(speed).range(0.0..=10.0).speed(0.01)),
                        );
                    });
                    let mut opts = vec!["none".to_string()];
                    opts.extend(floats.iter().cloned());
                    theme::prop(ui, "× param", |ui| {
                        let cur = speed_param.clone().unwrap_or_else(|| "none".into());
                        if let Some(k) = pick(
                            ui,
                            "graph-blend-speed-param",
                            "Speed parameter",
                            &cur,
                            &opts,
                        ) {
                            *speed_param = (k > 0).then(|| opts[k].clone());
                            changed = true;
                        }
                    });
                    changed |= ui.checkbox(root_motion, "Root motion").changed();
                }
                StateDef::Blend2D {
                    x,
                    y,
                    points,
                    speed,
                    speed_param,
                    root_motion,
                } => {
                    theme::prop(ui, "X", |ui| {
                        if let Some(k) =
                            pick(ui, "graph-2d-x", "Blend x parameter", &x.clone(), &floats)
                        {
                            *x = floats[k].clone();
                            changed = true;
                        }
                    });
                    theme::prop(ui, "Y", |ui| {
                        if let Some(k) =
                            pick(ui, "graph-2d-y", "Blend y parameter", &y.clone(), &floats)
                        {
                            *y = floats[k].clone();
                            changed = true;
                        }
                    });
                    // The plane: points (drag them), the baked triangles,
                    // the parameters' dot (drag it to drive the preview).
                    let value = blend_xy.as_ref().map(|b| (b.2, b.3));
                    let w = weights.as_ref().filter(|_| live);
                    match blend_2d(ui, points, value, w.map(|v| v.as_slice()), &mut drag2d) {
                        Blend2DEdit::None => {}
                        Blend2DEdit::Moved => changed = true,
                        Blend2DEdit::Value(vx, vy) => set_xy = Some((vx, vy)),
                    }
                    let mut remove = None;
                    for (k, (px, py, clip)) in points.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            soft.note(&ui.add(egui::DragValue::new(px).speed(0.01).prefix("x ")));
                            soft.note(&ui.add(egui::DragValue::new(py).speed(0.01).prefix("y ")));
                            let w = ui.available_width() - 36.0;
                            if let Some(j) = pick_w(
                                ui,
                                &format!("graph-point2-{k}"),
                                "Point clip",
                                &clip.clone(),
                                clips,
                                w,
                            ) {
                                *clip = clips[j].clone();
                                changed = true;
                            }
                            if theme::named_icon_button(ui, icon::TRASH, "Remove point").clicked() {
                                remove = Some(k);
                            }
                        });
                    }
                    if let Some(k) = remove {
                        points.remove(k);
                        changed = true;
                    }
                    if ui.button(format!("{} Point", icon::PLUS)).clicked() {
                        let n = points.len() as f32;
                        points.push((n.cos(), n.sin(), clips.first().cloned().unwrap_or_default()));
                        changed = true;
                    }
                    theme::prop(ui, "Speed", |ui| {
                        soft.note(
                            &ui.add(egui::DragValue::new(speed).range(0.0..=10.0).speed(0.01)),
                        );
                    });
                    let mut opts = vec!["none".to_string()];
                    opts.extend(floats.iter().cloned());
                    theme::prop(ui, "× param", |ui| {
                        let cur = speed_param.clone().unwrap_or_else(|| "none".into());
                        if let Some(k) =
                            pick(ui, "graph-2d-speed-param", "Speed parameter", &cur, &opts)
                        {
                            *speed_param = (k > 0).then(|| opts[k].clone());
                            changed = true;
                        }
                    });
                    changed |= ui.checkbox(root_motion, "Root motion").changed();
                }
            }
            ui.horizontal(|ui| {
                if ui
                    .button(format!("{} Start here", icon::FLAG_CHECKERED))
                    .on_hover_text("The graph's start state")
                    .clicked()
                {
                    *start_in_mut(&mut g.def, g.layer) = Some(name.clone());
                    changed = true;
                }
                if ui
                    .button(format!("{} Transition", icon::ARROW_RIGHT))
                    .on_hover_text("A transition from this state")
                    .clicked()
                {
                    g.add_transition(i);
                    changed = true;
                }
                if ui
                    .button(format!("{} Delete", icon::TRASH))
                    .on_hover_text("Remove the state and its transitions")
                    .clicked()
                {
                    removed = true;
                }
            });
        },
    );
    g.drag2d = drag2d;
    if let (Some((vx, vy)), Some((x, y, ..))) = (set_xy, blend_xy) {
        g.set_param(&x, vx);
        g.set_param(&y, vy);
    }
    if removed {
        // The state is gone: a rename typed in the same frame has no state.
        g.remove_state(i);
        changed = true;
    } else if let Some(to) = rename {
        match g.rename_state(i, &to) {
            Ok(()) => {
                g.note = None;
                changed = true;
            }
            Err(e) => g.note = Some(e),
        }
    }
    soft.finish(g);
    changed
}

/// Half the 2D blend space view's extent in blend units: the points' reach
/// with a margin (at least 1.25), or `frozen` while a drag holds the scale.
fn view_span(points: &[(f32, f32, String)], frozen: Option<f32>) -> f32 {
    if let Some(s) = frozen {
        return s;
    }
    let mut span = 1.0f32;
    for q in points {
        span = span.max(q.0.abs()).max(q.1.abs());
    }
    span * 1.25
}

/// What the 2D blend space view did.
enum Blend2DEdit {
    None,
    /// A point was dragged (save the graph).
    Moved,
    /// The parameters' dot was dragged: drive the preview there.
    Value(f32, f32),
}

/// A 2D blend space: its points on a plane (drag one to move it), the
/// Delaunay triangles the bake will use, the parameters' value (drag it to
/// set them) and the live weights by each point.
fn blend_2d(
    ui: &mut egui::Ui,
    points: &mut [(f32, f32, String)],
    value: Option<(f32, f32)>,
    weights: Option<&[(trino_core::ClipId, f32)]>,
    drag: &mut Option<(usize, f32)>,
) -> Blend2DEdit {
    let w = (ui.available_width() - 4.0).max(120.0);
    let side = w.min(220.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, side), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, c::BG0);
    // The view fits the points, but not while one is being dragged: the
    // scale it started with stays, or a point near the edge widens the view
    // under the pointer and runs away from it.
    let span = view_span(points, drag.map(|d| d.1));
    let mid = rect.center();
    let k = (side * 0.5 - 8.0) / span;
    let at = |x: f32, y: f32| Pos2::new(mid.x + x * k, mid.y - y * k);
    let back = |q: Pos2| ((q.x - mid.x) / k, (mid.y - q.y) / k);
    p.line_segment([at(-span, 0.0), at(span, 0.0)], (1.0, c::BG2));
    p.line_segment([at(0.0, -span), at(0.0, span)], (1.0, c::BG2));
    if let Ok(tris) = sa::triangulate(points) {
        for t in tris {
            let v = t.map(|i| at(points[i as usize].0, points[i as usize].1));
            for e in 0..3 {
                p.line_segment([v[e], v[(e + 1) % 3]], (1.0, c::BORDER));
            }
        }
    }
    let mut out = Blend2DEdit::None;
    let pointer = resp.interact_pointer_pos();
    if resp.drag_started()
        && let Some(pt) = pointer
    {
        *drag = points
            .iter()
            .position(|q| (at(q.0, q.1) - pt).length() < 8.0)
            .map(|i| (i, span));
    }
    if resp.dragged()
        && let Some(pt) = pointer
    {
        match drag.map(|d| d.0) {
            Some(i) if i < points.len() => {
                let (x, y) = back(pt);
                points[i].0 = (x * 100.0).round() / 100.0;
                points[i].1 = (y * 100.0).round() / 100.0;
            }
            _ => {
                let (x, y) = back(pt);
                out = Blend2DEdit::Value(x, y);
            }
        }
    }
    if resp.drag_stopped() {
        if drag.is_some() {
            out = Blend2DEdit::Moved;
        }
        *drag = None;
    }
    if resp.clicked()
        && let Some(pt) = pointer
    {
        let (x, y) = back(pt);
        out = Blend2DEdit::Value(x, y);
    }
    for q in points.iter() {
        let c0 = at(q.0, q.1);
        let wt = weights
            .and_then(|w| {
                w.iter()
                    .find(|x| x.0 == trino_core::ClipId::from_name(&q.2))
            })
            .map_or(0.0, |x| x.1);
        p.circle_filled(
            c0,
            4.0 + 5.0 * wt,
            if wt > 0.0 { c::PLAY } else { c::ACCENT },
        );
        p.text(
            c0 + Vec2::new(7.0, -7.0),
            egui::Align2::LEFT_BOTTOM,
            if wt > 0.0 {
                format!("{} {:.0}%", q.2, wt * 100.0)
            } else {
                q.2.clone()
            },
            egui::FontId::proportional(10.0),
            c::TEXT_WEAK,
        );
    }
    if let Some((x, y)) = value {
        let q = at(x.clamp(-span, span), y.clamp(-span, span));
        p.circle_stroke(q, 6.0, Stroke::new(2.0, c::PLAY));
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "2D blend space"));
    out
}

/// A blend space's points on a line, the parameter's value marked.
fn blend_bar(ui: &mut egui::Ui, points: &[(f32, String)], wrap: Option<f32>, value: Option<f32>) {
    let w = (ui.available_width() - 4.0).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::hover());
    let p = ui.painter_at(rect);
    let (Some(a), Some(b)) = (points.first(), points.last()) else {
        return;
    };
    let lo = a.0;
    let hi = match wrap {
        Some(w) => a.0 + w,
        None => b.0.max(a.0 + 1e-3),
    };
    let x_of =
        |v: f32| rect.min.x + 10.0 + (rect.width() - 20.0) * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let y = rect.min.y + 12.0;
    p.line_segment(
        [
            Pos2::new(rect.min.x + 10.0, y),
            Pos2::new(rect.max.x - 10.0, y),
        ],
        (2.0, c::BG3),
    );
    for (v, clip) in points {
        let x = x_of(*v);
        p.circle_filled(Pos2::new(x, y), 4.0, c::ACCENT);
        p.text(
            Pos2::new(x, y + 12.0),
            egui::Align2::CENTER_CENTER,
            clip,
            egui::FontId::proportional(10.0),
            c::TEXT_WEAK,
        );
    }
    if let Some(v) = value {
        let x = x_of(v);
        p.line_segment(
            [Pos2::new(x, rect.min.y + 2.0), Pos2::new(x, y + 6.0)],
            (2.0, c::PLAY),
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Blend space"));
}

fn transition_ui(ui: &mut egui::Ui, g: &mut GraphEdit, i: usize) -> bool {
    let mut changed = false;
    let mut soft = Soft::default();
    // The field shows the selected transition's condition: another one when
    // the selection or the list moved under it, and the canonical text again
    // once the edit is over.
    if cond_stale(
        g.cond_for,
        (g.layer, i),
        g.cond_focus,
        g.cond_error.is_some(),
        &g.cond_text,
        &cond_ron(&transitions_in(&g.def, g.layer)[i].when),
    ) {
        g.cond_for = Some((g.layer, i));
        g.cond_text = cond_ron(&transitions_in(&g.def, g.layer)[i].when);
        g.cond_error = None;
    }
    let names: Vec<String> = states_in(&g.def, g.layer)
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    let mut froms = vec!["any".to_string()];
    froms.extend(names.iter().cloned());
    let mut remove = false;
    theme::component(
        ui,
        "graph-transition",
        icon::ARROW_RIGHT,
        c::PREFAB,
        &format!("Transition {i}"),
        |ui| {
            let t = &mut transitions_in_mut(&mut g.def, g.layer)[i];
            let cur = match &t.from {
                From::Any => "any".to_string(),
                From::State(s) => s.clone(),
            };
            theme::prop(ui, "From", |ui| {
                if let Some(k) = pick(ui, "graph-from", "Transition from", &cur, &froms) {
                    t.from = if k == 0 {
                        From::Any
                    } else {
                        From::State(froms[k].clone())
                    };
                    changed = true;
                }
            });
            theme::prop(ui, "To", |ui| {
                if let Some(k) = pick(ui, "graph-to", "Transition to", &t.to.clone(), &names) {
                    t.to = names[k].clone();
                    changed = true;
                }
            });
            theme::prop(ui, "Blend", |ui| {
                soft.note(
                    &ui.add(
                        egui::DragValue::new(&mut t.blend)
                            .range(0.0..=5.0)
                            .speed(0.01)
                            .suffix(" s"),
                    ),
                );
            });
            let modes = ["Crossfade".to_string(), "Inertial".into()];
            let cur = (t.mode == sa::TransitionMode::Inertial) as usize;
            theme::prop(ui, "Mode", |ui| {
                if let Some(k) = pick(
                    ui,
                    "graph-mode",
                    "Transition mode",
                    &modes[cur].clone(),
                    &modes,
                )
                .map(|k| k == 1)
                {
                    t.mode = if k {
                        sa::TransitionMode::Inertial
                    } else {
                        sa::TransitionMode::Crossfade
                    };
                    changed = true;
                }
            });
            ui.label(RichText::new("When (RON): Trigger(\"x\"), Finished, Param(\"x\"), Not(..), And([..]), Greater(\"x\", 1.0), After(0.5)").size(11.0).color(c::TEXT_FAINT));
            let r = ui.add(
                egui::TextEdit::singleline(&mut g.cond_text)
                    .desired_width(ui.available_width())
                    .font(egui::TextStyle::Monospace),
            );
            g.cond_focus = r.has_focus();
            soft.typing |= r.has_focus();
            if r.lost_focus() || r.changed() {
                match ron::from_str::<CondDef>(&g.cond_text) {
                    Ok(cond) => {
                        g.cond_error = None;
                        if cond != t.when && r.lost_focus() {
                            t.when = cond;
                            changed = true;
                        }
                    }
                    Err(e) => g.cond_error = Some(e.to_string()),
                }
            }
            if let Some(e) = &g.cond_error {
                ui.label(RichText::new(e).color(c::ERROR).size(11.0));
            }
            if ui.button(format!("{} Delete", icon::TRASH)).clicked() {
                remove = true;
            }
        },
    );
    if remove {
        transitions_in_mut(&mut g.def, g.layer).remove(i);
        g.selected = None;
        g.cond_for = None;
        changed = true;
    }
    soft.finish(g);
    changed
}

/// Whether the condition field must be refilled from the transition: it was
/// filled for another one (or none), or the edit is over (no keyboard, no
/// parse error pending) and the text is not the transition's own.
fn cond_stale(
    for_: Option<(usize, usize)>,
    now: (usize, usize),
    focused: bool,
    has_error: bool,
    text: &str,
    current: &str,
) -> bool {
    for_ != Some(now) || (!focused && !has_error && text != current)
}

/// A graph file in the picker: its name, and why it can't be opened when
/// it has a syntax error (it is listed anyway, or it would vanish).
#[derive(Clone, Debug, PartialEq)]
pub struct GraphEntry {
    pub name: String,
    pub error: Option<String>,
}

/// The `model: "..."` a graph's text names, read without parsing it: a file
/// with a syntax error still says whose it is.
fn model_of_text(text: &str) -> Option<String> {
    let line = text
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("model:"))?;
    let rest = line["model:".len()..].trim_start().strip_prefix('"')?;
    let name = &rest[..rest.find('"')?];
    Some(if name.starts_with("models/") {
        name.to_string()
    } else {
        format!("models/{name}")
    })
}

/// Graphs whose model is `model`, and the files that don't parse (which
/// belong to it, or to no model that can be told).
pub fn graphs_for(root: &std::path::Path, model: &str) -> Vec<GraphEntry> {
    let mut out = Vec::new();
    for (name, path) in sa::graph_files(root) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        match AnimGraphDef::from_ron(&text) {
            Ok(def) if def.model_path() == model => out.push(GraphEntry { name, error: None }),
            Ok(_) => {}
            Err(e) => {
                if model_of_text(&text).is_none_or(|m| m == model) {
                    out.push(GraphEntry {
                        name,
                        error: Some(e),
                    });
                }
            }
        }
    }
    out
}

/// [`graphs_for`], kept: the picker draws every frame, the files are read
/// again twice a second (the cadence of the open graph's reload check).
#[derive(Default)]
pub struct GraphList {
    key: Option<(std::path::PathBuf, String)>,
    at: Option<Instant>,
    entries: Vec<GraphEntry>,
}

impl GraphList {
    pub fn get(&mut self, root: &std::path::Path, model: &str) -> &[GraphEntry] {
        let key = (root.to_path_buf(), model.to_string());
        let fresh = self.key.as_ref() == Some(&key)
            && self.at.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5);
        if !fresh {
            self.entries = graphs_for(root, model);
            self.key = Some(key);
            self.at = Some(Instant::now());
        }
        &self.entries
    }

    /// Names listed by the last [`get`](Self::get) (tests).
    #[cfg(test)]
    pub fn names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.name.clone()).collect()
    }

    /// Read the files again at the next [`get`](Self::get).
    pub fn invalidate(&mut self) {
        self.at = None;
    }
}

/// The canvas moved a state: the layout is written when the drag ends.
pub fn layout_moved(g: &mut GraphEdit) -> Result<(), String> {
    g.save()
}

/// For tests and hooks: select a state or a transition by spec
/// (`state:<name>` / `transition:<i>`).
pub fn select_spec(g: &mut GraphEdit, spec: &str) {
    // Several, comma-separated: `layer:upper,state:aim`.
    if spec.contains(',') {
        for part in spec.split(',') {
            select_spec(g, part.trim());
        }
        return;
    }
    // The mask picked in the 3D preview (issue #136).
    if spec == "mask3d" {
        g.mask_in_3d = true;
        return;
    }
    if let Some(n) = spec.strip_prefix("layer:") {
        let layer = g
            .def
            .layers
            .iter()
            .position(|l| l.name == n)
            .map_or(0, |i| i + 1);
        g.switch_layer(layer);
        return;
    }
    if let Some(n) = spec.strip_prefix("state:") {
        // In the machine the canvas shows (`layer:upper,state:aim`).
        g.selected = states_in(&g.def, g.layer)
            .iter()
            .position(|(s, _)| s == n)
            .map(Sel::State);
    } else if let Some(i) = spec
        .strip_prefix("transition:")
        .and_then(|i| i.parse().ok())
    {
        g.selected = (i < transitions_in(&g.def, g.layer).len()).then_some(Sel::Transition(i));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYERS: &str = include_str!("../../../assets/anim/strider_layers.anim.ron");

    /// A project folder (its own `assets/anim/`) holding `text` as graph `g`.
    fn project(text: &str) -> (tempfile::TempDir, GraphEdit) {
        let tmp = tempfile::tempdir().unwrap();
        let file = sa::graph_file(tmp.path(), "g");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        let g = GraphEdit::open(tmp.path(), "g").unwrap();
        (tmp, g)
    }

    /// One frame of the side panel, headless.
    fn frame(g: &mut GraphEdit) -> bool {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let clips: Vec<String> = ["idle", "walk", "run"].map(String::from).to_vec();
        let mut changed = false;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            changed = controls(ui, g, &clips);
        });
        changed
    }

    #[test]
    fn an_outside_edit_that_removes_the_shown_layer_does_not_panic() {
        let (_tmp, mut g) = project(LAYERS);
        g.switch_layer(1);
        g.selected = Some(Sel::State(1));
        assert_eq!(g.layer, 1);
        frame(&mut g);
        // An agent rewrites the file without layers.
        let mut plain = g.def.clone();
        plain.layers.clear();
        std::fs::write(&g.file, plain.to_ron()).unwrap();
        g.checked = Instant::now() - std::time::Duration::from_secs(2);
        assert!(g.poll_file());
        assert_eq!((g.layer, g.selected), (0, None), "back to the base");
        frame(&mut g);
        // And the panel itself survives a layer index past the end (the file
        // changed between the poll and the draw).
        g.layer = 2;
        g.selected = Some(Sel::Transition(9));
        frame(&mut g);
        assert_eq!((g.layer, g.selected), (0, None));
    }

    /// Ctrl+Z steps back through the panel's own writes only: a step from
    /// before an agent's edit would write the old graph over it. And a file
    /// left unparsable, or changed since the last poll, is never written.
    #[test]
    fn undo_and_saves_never_write_over_an_outside_edit() {
        let (_tmp, mut g) = project(LAYERS);
        let poll = |g: &mut GraphEdit| {
            g.checked = Instant::now() - std::time::Duration::from_secs(2);
            g.poll_file()
        };
        // The panel's own edit: one undo step.
        g.def.params.push(("mine".into(), ParamDef::Bool(false)));
        g.save().unwrap();
        assert!(g.can_undo());
        // An agent rewrites the file; the panel reloads it.
        let mut theirs = g.def.clone();
        theirs.params.push(("theirs".into(), ParamDef::Bool(true)));
        std::fs::write(&g.file, theirs.to_ron()).unwrap();
        assert!(poll(&mut g));
        assert!(!g.can_undo(), "no step back past the outside edit");
        assert_eq!(g.undo(), Ok(false));
        let on_disk = std::fs::read_to_string(&g.file).unwrap();
        assert!(on_disk.contains("theirs"), "{on_disk}");

        // An outside edit the panel has not read yet wins over a save.
        let mut later = theirs.clone();
        later.params.push(("later".into(), ParamDef::Bool(true)));
        std::fs::write(&g.file, later.to_ron()).unwrap();
        g.def.params.clear();
        let e = g.save().unwrap_err();
        assert!(e.contains("changed on disk"), "{e}");
        assert!(std::fs::read_to_string(&g.file).unwrap().contains("later"));
        assert!(g.poll_file(), "the refused save asked for a reload");
        assert!(g.def.params.iter().any(|(n, _)| n == "later"));

        // A file that does not parse is shown as an error and left alone.
        let broken = "(model: \"models/strider\", states: [oops";
        std::fs::write(&g.file, broken).unwrap();
        assert!(!poll(&mut g));
        g.def.params.clear();
        g.unsaved = true;
        let e = g.save().unwrap_err();
        assert!(e.contains("does not parse"), "{e}");
        assert!(!g.unsaved, "said once, not on every frame");
        assert_eq!(std::fs::read_to_string(&g.file).unwrap(), broken);
        // A refused undo keeps its step and the graph shown.
        g.history.push(later.clone());
        let shown = g.def.clone();
        assert!(g.undo().is_err());
        assert_eq!((g.history.len(), &g.def), (1, &shown));
        g.history.clear();
        // The broken file deleted: nothing left to protect, the panel's
        // graph is written again.
        std::fs::remove_file(&g.file).unwrap();
        assert!(!poll(&mut g));
        g.save().unwrap();
        assert!(g.file.is_file());
        std::fs::write(&g.file, broken).unwrap();
        assert!(!poll(&mut g));
        // Fixed outside: the panel reads it and writes again.
        std::fs::write(&g.file, later.to_ron()).unwrap();
        assert!(poll(&mut g));
        g.def.params.push(("again".into(), ParamDef::Bool(false)));
        g.save().unwrap();
        assert!(std::fs::read_to_string(&g.file).unwrap().contains("again"));
    }

    #[test]
    fn removing_a_layers_state_leaves_the_base_transitions_alone() {
        let mut def = AnimGraphDef::from_ron(LAYERS).unwrap();
        // The layer gets a state named like a base one, with transitions.
        let upper = &mut def.layers[0];
        upper.states.push((
            "hop".into(),
            StateDef::Clip {
                clip: "hop".into(),
                looping: None,
                speed: 1.0,
                speed_param: None,
                root_motion: false,
                events: Vec::new(),
            },
        ));
        for (f, t) in [("aim", "hop"), ("hop", "aim")] {
            upper.transitions.push(TransitionDef {
                from: From::State(f.into()),
                to: t.into(),
                when: CondDef::Finished,
                blend: 0.1,
                mode: Default::default(),
            });
        }
        let base_before = def.transitions.clone();
        let layer_before = def.layers[0].transitions.len();
        let (_tmp, mut g) = project(&def.to_ron());
        g.switch_layer(1);
        let hop = states_in(&g.def, 1)
            .iter()
            .position(|(n, _)| n == "hop")
            .unwrap();
        g.remove_state(hop);
        assert_eq!(g.def.transitions, base_before, "the base keeps its hop");
        assert_eq!(
            g.def.layers[0].transitions.len(),
            layer_before - 2,
            "the two that touched the removed state went"
        );
        assert!(
            g.def.layers[0]
                .transitions
                .iter()
                .all(|t| t.to != "hop" && t.from != From::State("hop".into()))
        );
        let issues = sa::check(&g.def, None, &|_| true);
        assert!(
            !issues.iter().any(|i| i.message.contains("no such state")),
            "no dangling transition: {issues:?}"
        );
    }

    #[test]
    fn saving_keeps_the_files_header_comments_and_can_be_undone() {
        let (_tmp, mut g) = project(LAYERS);
        assert!(LAYERS.starts_with("// The strider shooting"));
        let header = sa::leading_comments(LAYERS).to_string();
        g.new_name = "dance".into();
        g.add_state(false, &["idle".to_string()]);
        g.save().unwrap();
        let text = std::fs::read_to_string(&g.file).unwrap();
        assert!(text.starts_with(&header), "{text}");
        assert!(
            AnimGraphDef::from_ron(&text)
                .unwrap()
                .state("dance")
                .is_some()
        );
        // Writing again changes nothing about the header.
        g.save().unwrap();
        assert!(
            std::fs::read_to_string(&g.file)
                .unwrap()
                .starts_with(&header)
        );
        // Undo takes the state back, header and all.
        assert!(g.can_undo());
        assert_eq!(g.undo(), Ok(true));
        let text = std::fs::read_to_string(&g.file).unwrap();
        assert!(text.starts_with(&header));
        assert!(g.def.state("dance").is_none());
        assert_eq!(g.undo(), Ok(false), "nothing before the first write");
    }

    #[test]
    fn delete_removes_the_selected_state_or_transition() {
        let (_tmp, mut g) = project(LAYERS);
        assert!(!g.can_delete() && !g.delete_selected());
        let n = g.def.transitions.len();
        g.selected = Some(Sel::Transition(0));
        assert!(g.can_delete() && g.delete_selected());
        assert_eq!(g.def.transitions.len(), n - 1);
        assert_eq!(g.selected, None);
        let hop = g.def.states.iter().position(|(n, _)| n == "hop").unwrap();
        g.selected = Some(Sel::State(hop));
        assert!(g.delete_selected());
        assert!(g.def.state("hop").is_none());
        assert!(
            g.def
                .transitions
                .iter()
                .all(|t| t.to != "hop" && t.from != From::State("hop".into()))
        );
    }

    #[test]
    fn made_up_parameters_take_a_free_name_of_the_right_kind() {
        let mut def = AnimGraphDef::from_ron(LAYERS).unwrap();
        def.params.clear();
        def.params.push(("x".into(), ParamDef::Bool(false)));
        def.params.push(("speed".into(), ParamDef::Trigger));
        let (_tmp, mut g) = project(&def.to_ron());
        let clips: Vec<String> = ["idle", "walk", "run"].map(String::from).to_vec();
        g.layer = 0;
        let i = g.add_state_kind(2, &clips);
        let StateDef::Blend2D { x, y, .. } = &states_in(&g.def, 0)[i].1 else {
            panic!("a 2D state")
        };
        assert_eq!((x.as_str(), y.as_str()), ("x-2", "y"));
        assert_eq!(g.def.param("x-2"), Some(&ParamDef::Float(0.0)));
        assert_eq!(g.def.param("x"), Some(&ParamDef::Bool(false)), "untouched");
        // A second 2D state reuses the floats just made.
        let j = g.add_state_kind(2, &clips);
        let StateDef::Blend2D { x, .. } = &states_in(&g.def, 0)[j].1 else {
            panic!()
        };
        assert_eq!(x, "x-2");
        // A blend state with no float parameter gets `speed-2`: `speed`
        // is a trigger and `x-2` was made as the first float, so it is
        // reused; drop it and the name is free again.
        g.def.params.retain(|(n, _)| n != "x-2" && n != "y");
        g.def.states.clear();
        let k = g.add_state_kind(1, &clips);
        let StateDef::Blend1D { param, .. } = &states_in(&g.def, 0)[k].1 else {
            panic!("a blend state")
        };
        assert_eq!(param, "speed-2");
        assert_eq!(g.def.param("speed"), Some(&ParamDef::Trigger));
    }

    #[test]
    fn the_hook_selects_states_of_the_layer_it_shows() {
        let (_tmp, mut g) = project(LAYERS);
        select_spec(&mut g, "layer:upper,state:shoot");
        assert_eq!(g.layer, 1);
        assert_eq!(g.selected, Some(Sel::State(1)), "shoot, in the upper layer");
        select_spec(&mut g, "layer:upper,transition:1");
        assert_eq!(g.selected, Some(Sel::Transition(1)));
        select_spec(&mut g, "layer:nope,state:hop");
        assert_eq!((g.layer, g.selected), (0, Some(Sel::State(1))));
    }

    #[test]
    fn the_condition_field_follows_the_selection_and_the_transition() {
        let now = (0, 2);
        // Filled for another transition, or none: refill.
        assert!(cond_stale(None, now, false, false, "", "Finished"));
        assert!(cond_stale(Some((0, 1)), now, false, false, "A", "A"));
        assert!(cond_stale(Some((1, 2)), now, false, false, "A", "A"));
        // The same one, untouched: keep.
        assert!(!cond_stale(
            Some(now),
            now,
            false,
            false,
            "Finished",
            "Finished"
        ));
        // The transition changed under it and the field is idle: refill.
        assert!(cond_stale(
            Some(now),
            now,
            false,
            false,
            "Finished",
            "Always"
        ));
        // Being typed in, or holding text that doesn't parse: leave it.
        assert!(!cond_stale(Some(now), now, true, false, "Fin", "Always"));
        assert!(!cond_stale(Some(now), now, false, true, "Fin", "Always"));
    }

    #[test]
    fn a_typed_condition_is_kept_when_the_selection_moves_first() {
        let (_tmp, mut g) = project(LAYERS);
        g.selected = Some(Sel::Transition(0));
        frame(&mut g);
        assert_eq!(g.cond_for, Some((0, 0)));
        // Text typed, then the click lands elsewhere before the field
        // reports losing the keyboard.
        g.cond_text = "Trigger(\"hop\")".into();
        g.def.transitions[0].when = CondDef::Always;
        g.cond_text = "Param(\"speed\")".into();
        assert!(
            g.select(Some(Sel::Transition(1))),
            "the edit asks to be saved"
        );
        assert_eq!(g.def.transitions[0].when, CondDef::Param("speed".into()));
        // Text that doesn't parse is not applied (the old condition stays).
        g.cond_for = Some((0, 1));
        let before = g.def.transitions[1].when.clone();
        g.cond_text = "Param(".into();
        g.select(Some(Sel::State(0)));
        assert_eq!(g.def.transitions[1].when, before);
    }

    #[test]
    fn the_2d_view_keeps_its_scale_while_a_point_is_dragged() {
        let mut pts = vec![
            (0.0, 0.0, "a".to_string()),
            (1.0, 0.0, "b".to_string()),
            (0.0, 1.0, "c".to_string()),
        ];
        let start = view_span(&pts, None);
        assert_eq!(start, 1.25);
        // The dragged point nears the view's edge: unfrozen the scale would
        // grow with it (and the point would outrun the pointer).
        pts[1].0 = 1.2;
        assert!(view_span(&pts, None) > start);
        assert_eq!(view_span(&pts, Some(start)), start);
    }

    #[test]
    fn the_picker_lists_graphs_that_do_not_parse() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("assets/anim");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("good.anim.ron"), LAYERS).unwrap();
        std::fs::write(
            dir.join("broken.anim.ron"),
            "AnimGraph(\n    model: \"models/strider\",\n    oops oops\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("other.anim.ron"),
            "AnimGraph(\n    model: \"models/robot\",\n    oops\n",
        )
        .unwrap();
        let list = graphs_for(tmp.path(), "models/strider");
        let names: Vec<_> = list
            .iter()
            .map(|e| (e.name.as_str(), e.error.is_some()))
            .collect();
        assert_eq!(names, [("broken", true), ("good", false)], "{list:?}");
        // The robot's broken file is the robot's.
        let robot: Vec<_> = graphs_for(tmp.path(), "models/robot")
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(robot, ["other"]);
        assert_eq!(
            model_of_text("AnimGraph(\n  model: \"strider\",\n  models: [\"x\"]"),
            Some("models/strider".into())
        );
        // The cache holds a read for a moment and `invalidate` drops it.
        let mut cache = GraphList::default();
        assert_eq!(cache.get(tmp.path(), "models/strider").len(), 2);
        std::fs::remove_file(dir.join("broken.anim.ron")).unwrap();
        assert_eq!(cache.get(tmp.path(), "models/strider").len(), 2, "cached");
        cache.invalidate();
        assert_eq!(cache.get(tmp.path(), "models/strider").len(), 1);
    }
}
