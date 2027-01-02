//! The Scene view's transform tools (issue #332, ADR 0101): what the Move,
//! Rotate and Scale gizmo works along (world or local axes) and about (the
//! active entity or the selection's center), what a drag snaps to (steps,
//! the grid, vertices, surfaces) and what the view shows to place things by.
//!
//! | File | What |
//! |---|---|
//! | [`snap`] | steps and the grid: positions, angles, sizes, for any handle |
//! | [`handle`] | a point held under the mouse, along a line or on a plane |
//! | [`turn`] | rotations in 64 bits, and back to the angles people wrote |
//! | [`group`] | a selection moved, turned and stretched about a pivot |
//! | [`gizmo`], [`drag`] | the handles drawn, and a drag on one |
//! | [`knobs`] | the Shape tool: dots on colliders, lights, props and the sun |
//! | [`volume`] | a box, a ball, a capsule or a place, and what a dot does to it |
//! | [`points`] | a path: its line, a point moved, put in and taken out |
//! | [`prop_gizmo`] | the gizmos a project's schema gives its props |
//! | [`targets`] | the vertices and the surfaces a drag lands on |
//! | [`wire`] | the wireframe view |
//! | [`brush`] | masks painted on the selected instances |
//! | [`plant_brush`] | the same brush on a lawn: density, plants taken out |
//!
//! The viewport calls [`Tools`]; nothing here is worked out while no drag
//! goes on, but the center of the selection once per change of the scene
//! (not of what plays in it), and with vertex snap on the vertex under the
//! mouse.

pub mod brush;
pub mod drag;
pub mod gizmo;
pub mod group;
pub mod handle;
pub mod knobs;
pub mod plant_brush;
pub mod points;
pub mod prop_gizmo;
pub mod snap;
pub mod targets;
#[cfg(test)]
mod tests;
pub mod turn;
pub mod ui;
pub mod volume;
pub mod wire;

use std::path::PathBuf;

use eframe::egui::{self, Pos2};
use trino_core::{Mat34, Vec3};
use trino_scene::{Scene, Transform};

use crate::gizmo::{Proj, translation};
use crate::viewport::ViewInput;
use drag::Drag;
use gizmo::{Gizmo, GizmoMode, Handle};
use group::{Edits, Frame};
use snap::{Snap, Steps};
use targets::{Body, Shapes, Targets, Work};

/// The axes the tools work along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Space {
    #[default]
    World,
    /// The active entity's own.
    Local,
}

/// What the tools turn and stretch about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pivot {
    /// The active entity's origin.
    #[default]
    Active,
    /// The middle of the box around the selection.
    Center,
}

/// What the Scene view draws of the models.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Shaded,
    /// Their edges, everything seen through.
    Wireframe,
    /// None of them: the colliders alone.
    Colliders,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Shaded, Look::Wireframe, Look::Colliders];

    pub fn label(self) -> &'static str {
        match self {
            Look::Shaded => "Shaded",
            Look::Wireframe => "Wireframe",
            Look::Colliders => "Colliders only",
        }
    }
}

/// What the toggles and the keys held say together, this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub snap: Snap,
    pub vertex: bool,
    pub surface: bool,
    /// A face takes the one across from it along (Shift).
    pub both: bool,
}

/// What a selection's [`Body`] was gathered from.
type Of = ((u64, u64, bool), Vec<Vec<usize>>);

#[derive(Default)]
pub struct Tools {
    pub space: Space,
    pub pivot: Pivot,
    pub look: Look,
    /// Snap to steps (holding Ctrl inverts it).
    pub snap: bool,
    /// The project's steps ([`snap::FILE`]) and this session's own, if any.
    pub project: Steps,
    pub session: Option<Steps>,
    /// Drag by a vertex onto a vertex (or while V is held).
    pub vertex: bool,
    /// The Move tool's center goes over surfaces (or while Ctrl + Shift are
    /// held), and turns what it drags to face out of them.
    pub surface: bool,
    pub align: bool,
    drag: Option<Active>,
    /// The dot of the Shape tool being dragged.
    hold: Option<knobs::Hold>,
    body: Option<(Of, Body)>,
    shapes: Shapes,
    pub work: Work,
}

/// A drag going on.
struct Active {
    drag: Drag,
    /// Everything it can land on, once it asked.
    targets: Option<Targets>,
    /// The selection as it was, for the drags that can land.
    body: Option<Body>,
    /// Its points around the pivot, once it rested on a surface.
    points: Option<Vec<turn::V3>>,
    /// The active entity's up when the drag began.
    up: Vec3,
    moving: Vec<Vec<usize>>,
    /// Where it lands now, and out of what.
    mark: Option<(Vec3, Option<Vec3>)>,
    /// The scene's file, and what the drag last made of its entities, each
    /// by its name.
    file: PathBuf,
    left: Vec<Left>,
}

/// An entity as the drag last left it.
struct Left {
    name: String,
    path: Vec<usize>,
    now: Transform,
    /// Its parent in the world, which the drag does not change.
    above: Option<Mat34>,
}

impl Left {
    fn above(scene: &Scene, path: &[usize]) -> Option<Mat34> {
        crate::ops::world_matrix(scene, path.split_last()?.1)
    }
}

impl Active {
    /// Is the scene as the drag left it, with the same selection? Paths say
    /// where an entity is, not which one it is.
    fn holds(&self, input: &ViewInput) -> bool {
        self.file == input.scene_path
            && selected(input).eq(self.moving.iter().map(Vec::as_slice))
            && self.left.iter().all(|was| {
                let e = input.scene.get(&was.path);
                e.is_some_and(|e| e.name == was.name && e.transform == was.now)
                    && Left::above(input.scene, &was.path) == was.above
            })
    }

    fn leave(&mut self, edits: &Edits) {
        for (was, (_, now)) in self.left.iter_mut().zip(edits) {
            was.now = *now;
        }
    }
}

fn selected<'a>(input: &ViewInput<'a>) -> impl Iterator<Item = &'a [usize]> {
    let others = input.extra.iter().map(Vec::as_slice);
    input.selected.into_iter().chain(others)
}

impl Tools {
    pub fn steps(&self) -> Steps {
        self.session.unwrap_or(self.project)
    }

    /// Change the session's steps; back at the project's, there are none.
    pub fn set_steps(&mut self, steps: Steps) {
        self.session = (steps != self.project).then_some(steps);
    }

    /// Read the project's steps from its file's text (`None`: no file).
    /// What does not parse is said and the last good ones stay.
    pub fn read_project(&mut self, text: Option<&str>) -> Result<(), String> {
        self.project = text.map_or(Ok(Steps::default()), Steps::parse)?;
        // (A session's that say the same are no longer its own.)
        self.set_steps(self.steps());
        Ok(())
    }

    /// What the toggles and the keys held add up to.
    pub fn held(&self, ui: &egui::Ui) -> Held {
        let typing = ui.ctx().egui_wants_keyboard_input();
        // Ctrl + Shift is the surfaces' for the handle that goes over them;
        // for the others it is Ctrl.
        let slides = matches!(self.dragged(), None | Some(Handle::Free));
        ui.input(|i| {
            let (command, shift) = (i.modifiers.command, i.modifiers.shift);
            Held {
                snap: Snap {
                    on: self.snap ^ (command && !(shift && slides)),
                    steps: self.steps(),
                },
                vertex: self.vertex ^ (!typing && !command && i.key_down(egui::Key::V)),
                surface: self.surface ^ (command && shift),
                both: shift && !command,
            }
        })
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.hold.is_some()
    }

    /// The handle being dragged.
    pub fn dragged(&self) -> Option<Handle> {
        self.drag.as_ref().map(|d| d.drag.handle)
    }

    /// The tool of the drag going on, to its end: a tool's key meanwhile is
    /// for what comes after it.
    pub fn busy(&self) -> Option<GizmoMode> {
        let shape = self.hold.as_ref().map(|_| GizmoMode::Shape);
        self.drag.as_ref().map(|d| d.drag.mode).or(shape)
    }

    fn colliders(&self) -> bool {
        self.look == Look::Colliders
    }

    /// The selection as one body, gathered once per change of the scene, of
    /// the assets or of the selection.
    fn body(&mut self, input: &ViewInput) -> &Body {
        let colliders = self.colliders();
        let of = (input.scene_rev, input.project.generation, colliders);
        let same =
            |(was, paths): &Of| *was == of && selected(input).eq(paths.iter().map(Vec::as_slice));
        if !self.body.as_ref().is_some_and(|b| same(&b.0)) {
            let paths: Vec<_> = selected(input).map(<[usize]>::to_vec).collect();
            let (all, project) = (input.resolved, input.project);
            let body = Body::new(all, project, &paths, colliders, &mut self.work);
            self.body = Some(((of, paths), body));
        }
        // (Just put there.)
        &self.body.as_ref().expect("the body of this selection").1
    }

    /// The gizmo over the selection: where the drag has it, or at the
    /// pivot. None with nothing drawn selected. A scale is along an entity's
    /// own axes, so the Scale tool's are the active one's in either space.
    pub fn gizmo(&mut self, mode: GizmoMode, proj: &Proj, input: &ViewInput) -> Option<Gizmo> {
        if let Some(d) = &self.drag {
            return Some(d.drag.gizmo(proj));
        }
        let active = input.selected?;
        let own = &input.resolved.items[input.resolved.under(active)];
        let item = own.iter().find(|i| i.owner == active && !i.from_prefab)?;
        let mut origin = translation(&item.matrix);
        if self.pivot == Pivot::Center {
            origin = self.body(input).center().unwrap_or(origin);
        }
        let frame = if self.space == Space::Local || mode == GizmoMode::Scale {
            Frame::of(input.scene, active)?
        } else {
            Frame::WORLD
        };
        Some(Gizmo::new(proj, origin, frame))
    }

    /// The handle of `gizmo` under the mouse, and the vertex, for one.
    pub fn over(
        &mut self,
        gizmo: &Gizmo,
        mode: GizmoMode,
        proj: &Proj,
        input: &ViewInput,
        mouse: Pos2,
        held: &Held,
    ) -> Option<(Handle, Option<Vec3>)> {
        if held.vertex && mode == GizmoMode::Translate {
            self.body(input);
            let Tools {
                body, shapes, work, ..
            } = self;
            let body = body.as_ref().map(|b| &b.1);
            let v = body.and_then(|b| b.vertex(input.project, shapes, proj, mouse, work));
            if v.is_some() {
                return Some((Handle::Vertex, v));
            }
        }
        Some((gizmo.hit(proj, mode, mouse)?, None))
    }

    /// Begin a drag on what [`Tools::over`] found under `mouse`.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        gizmo: &Gizmo,
        mode: GizmoMode,
        (handle, vertex): (Handle, Option<Vec3>),
        proj: &Proj,
        input: &ViewInput,
        mouse: Pos2,
    ) -> bool {
        let Some(active) = input.selected else {
            return false;
        };
        let moving: Vec<_> = selected(input).map(<[usize]>::to_vec).collect();
        let scene = input.scene;
        let local = self.space == Space::Local;
        let Some(drag) = Drag::begin(
            mode, handle, gizmo, local, proj, mouse, scene, &moving, active, vertex,
        ) else {
            return false;
        };
        let up = Frame::of(scene, active).unwrap_or(Frame::WORLD).axes[1];
        // (As it is now: it moves with the drag.)
        let lands = matches!(handle, Handle::Free | Handle::Vertex);
        let body = lands.then(|| {
            self.body(input);
            self.body.take().expect("the body of this selection").1
        });
        let left = drag.starts().into_iter().filter_map(|(path, now)| {
            Some(Left {
                name: scene.get(&path)?.name.clone(),
                above: Left::above(scene, &path),
                path,
                now,
            })
        });
        self.drag = Some(Active {
            left: left.collect(),
            file: input.scene_path.to_path_buf(),
            drag,
            targets: None,
            body,
            points: None,
            up,
            moving,
            mark: None,
        });
        true
    }

    /// End a drag whose entities are no longer the ones it took, or not where
    /// it left them: deleted, reordered, undone, reloaded, another selection
    /// or another scene. What it did stays.
    pub fn check(&mut self, input: &ViewInput) {
        if self.drag.as_ref().is_some_and(|d| !d.holds(input)) {
            self.end();
        }
    }

    /// End the drag and put everything back: what it all was.
    pub fn cancel(&mut self) -> Option<Edits> {
        let was = self.drag.as_ref()?.drag.starts();
        self.end();
        Some(was)
    }

    /// What the selection becomes with the mouse at `mouse`.
    pub fn drag(
        &mut self,
        proj: &Proj,
        input: &ViewInput,
        mouse: Pos2,
        held: &Held,
    ) -> Option<Edits> {
        let edits = self.dragged_to(proj, input, mouse, held)?;
        if let Some(d) = &mut self.drag {
            d.leave(&edits);
        }
        Some(edits)
    }

    fn dragged_to(
        &mut self,
        proj: &Proj,
        input: &ViewInput,
        mouse: Pos2,
        held: &Held,
    ) -> Option<Edits> {
        let through = self.look == Look::Wireframe;
        let colliders = self.colliders();
        let Tools {
            drag,
            shapes,
            work,
            align,
            ..
        } = self;
        let d = drag.as_mut()?;
        d.mark = None;
        let project = input.project;
        let (vertex, surface) = (
            d.drag.handle == Handle::Vertex,
            d.drag.handle == Handle::Free && held.surface,
        );
        if vertex || surface {
            let targets = d.targets.get_or_insert_with(|| {
                let items = &input.resolved.items;
                Targets::new(items, project, &d.moving, colliders, work)
            });
            if vertex {
                if let Some(v) = targets.vertex(project, shapes, proj, mouse, through, work) {
                    d.mark = Some((v, None));
                    let shift = turn::between(d.drag.grabbed(), v);
                    return Some(d.drag.place(turn::IDENTITY, shift));
                }
            } else {
                let pivot = d.drag.pivot();
                let hit = targets
                    .surface(project, shapes, proj, mouse, work)
                    .or_else(|| targets::ground(proj, mouse, pivot));
                // Over nothing, it stays where it last was.
                let Some(hit) = hit else {
                    return Some(d.drag.edits());
                };
                d.mark = Some((hit.at, Some(hit.normal)));
                let points = d.points.get_or_insert_with(|| {
                    let body = d.body.as_ref();
                    body.map_or(Vec::new(), |b| b.around(project, shapes, pivot))
                });
                let up = align.then_some(d.up);
                let active = (turn::between(pivot, d.drag.active()), d.drag.active());
                let (by, to) = targets::rest(&hit, points, up, &held.snap, active);
                return Some(d.drag.place(by, turn::between(pivot, to)));
            }
        }
        Some(d.drag.update(proj, mouse, &held.snap))
    }

    /// The mouse let go.
    pub fn end(&mut self) {
        self.drag = None;
        self.hold = None;
        self.shapes.clear();
    }

    /// What the drag does, over the gizmo.
    pub fn feedback(&self, painter: &egui::Painter, proj: &Proj, mouse: Pos2, held: &Held) {
        if let Some(d) = &self.drag {
            // (Notches where it steps, not where it lands on something.)
            let snap = Snap {
                on: held.snap.on && d.mark.is_none(),
                ..held.snap
            };
            d.drag.feedback(painter, proj, mouse, &snap);
            if let Some((at, normal)) = d.mark {
                targets::mark(painter, proj, at, normal);
            }
        }
    }
}
