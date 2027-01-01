//! Portal/cell visibility for interiors: a level is split into **cells**
//! (rooms, boxes in world space) joined by **portals** (doorways). From the
//! camera's cell, a cell is visible only if a chain of portals leads to it
//! *through the screen*: each portal's projected rectangle narrows the view
//! for the cells behind it. Everything in an invisible cell is skipped
//! before the T&L — the way to keep a building inside the N64's 4 000
//! triangles when distance LOD is not enough.
//!
//! Authored in scenes (`cell` / `portal` components); nodes carry the cell
//! they belong to ([`crate::scene::SceneNode::cell`], [`NO_CELL`] = always
//! drawn: the exterior, the sky). Fixed capacity, no allocation: up to
//! [`MAX_CELLS`] cells (a `u64` mask) and `P` portals.
//!
//! A house with an interior (issue #377, ADR 0133) adds: a portal's state
//! ([`Cells::set_open`], nothing is seen or reached through a shut one), the
//! exterior as a cell, cells and portals turned about Y, and the preload of
//! the room behind a shut door ([`Cells::neighbors_near`]). The door itself
//! is [`crate::door::Door`]. A level with none of these behaves as before.
//!
//! A cell can also name the asset groups its contents come from (issue #56):
//! [`CellGroups`] keeps those of the cells in view, and of the rooms one
//! doorway further, loaded.

use crate::math::{Color, Vec2, Vec3, clamp_or};
use crate::math3d::{Mat34, sqrt};
use crate::physics::Aabb;
use crate::render3d::{Camera3, Fog};
use crate::scene::SceneNode;
use crate::{GroupHolder, GroupId, LoadState, Platform};

/// A node outside every cell: drawn whenever drawn at all.
pub const NO_CELL: u8 = 0xFF;
/// Cells per level (one bit each in the visibility mask).
pub const MAX_CELLS: usize = 64;

/// Whether a node in `cell` draws under the visibility mask `visible`.
#[inline]
pub fn in_view(cell: u8, visible: u64) -> bool {
    (cell as usize) >= MAX_CELLS || visible & (1u64 << cell) != 0
}

/// What a turned or stateful volume is ([`VisVolume::Room`],
/// [`VisVolume::Opening`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct VisFlags(pub u8);

impl VisFlags {
    pub const NONE: VisFlags = VisFlags(0);
    /// `half` is along the volume's own axes, turned about Y as its node's
    /// matrix is.
    pub const TURNED: u8 = 1;
    /// A room: the exterior, the cell of every point in no other cell.
    pub const EXTERIOR: u8 = 2;
    /// An opening: it starts shut.
    pub const CLOSED: u8 = 2;
    /// An opening: its node's model is drawn by the game while its door is
    /// [`covered`](crate::door::Door::covered), not by the scene.
    pub const STAND_IN: u8 = 4;

    pub const fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
}

/// The visibility role of a scene node (see the module docs).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum VisVolume {
    /// A room: the world box (local half extents around the node origin).
    Cell { half: Vec3 },
    /// A doorway between cells `a` and `b` (indices in cell order).
    Portal { half: Vec3, a: u8, b: u8 },
    /// A [`Cell`](VisVolume::Cell) with [`VisFlags`].
    Room { half: Vec3, flags: VisFlags },
    /// A [`Portal`](VisVolume::Portal) with [`VisFlags`].
    Opening {
        half: Vec3,
        a: u8,
        b: u8,
        flags: VisFlags,
    },
}

impl VisVolume {
    /// The flags of a room or an opening; none for the plain forms.
    pub const fn flags(&self) -> VisFlags {
        match self {
            VisVolume::Room { flags, .. } | VisVolume::Opening { flags, .. } => *flags,
            VisVolume::Cell { .. } | VisVolume::Portal { .. } => VisFlags::NONE,
        }
    }

    /// The cell indices a portal or an opening joins.
    pub const fn ends(&self) -> Option<(u8, u8)> {
        match self {
            VisVolume::Portal { a, b, .. } | VisVolume::Opening { a, b, .. } => Some((*a, *b)),
            VisVolume::Cell { .. } | VisVolume::Room { .. } => None,
        }
    }

    pub const fn half(&self) -> Vec3 {
        match self {
            VisVolume::Cell { half }
            | VisVolume::Portal { half, .. }
            | VisVolume::Room { half, .. }
            | VisVolume::Opening { half, .. } => *half,
        }
    }

    /// Whether it is a room (a cell), not a doorway.
    pub const fn is_cell(&self) -> bool {
        matches!(self, VisVolume::Cell { .. } | VisVolume::Room { .. })
    }
}

/// No turn: the local X axis is the world's.
pub const NO_TURN: [f32; 2] = [1.0, 0.0];

/// The direction of `matrix`'s local X axis on the ground plane, as
/// `[x, z]`: how a volume with [`VisFlags::TURNED`] is turned.
pub fn turn_of(matrix: &Mat34) -> [f32; 2] {
    let (x, z) = (matrix.m[0][0], matrix.m[2][0]);
    let length = sqrt(x * x + z * z);
    if length > 0.0 {
        [x / length, z / length]
    } else {
        NO_TURN
    }
}

/// Bits, not floats: `[1.0, 0.0]` and nothing else is not turned.
#[inline]
fn turned(turn: [f32; 2]) -> bool {
    turn[0].to_bits() != NO_TURN[0].to_bits() || turn[1].to_bits() << 1 != 0
}

/// `p - center` along the axes of a box turned by `turn`.
#[inline]
fn local(p: Vec3, center: Vec3, turn: [f32; 2]) -> Vec3 {
    let d = p - center;
    Vec3::new(
        d.x * turn[0] + d.z * turn[1],
        d.y,
        d.z * turn[0] - d.x * turn[1],
    )
}

/// A box's center and half extents.
#[inline]
fn center_half(b: &Aabb) -> (Vec3, Vec3) {
    ((b.min + b.max) * 0.5, (b.max - b.min) * 0.5)
}

/// One portal: its world box and the two cells it joins.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Portal {
    pub bounds: Aabb,
    pub a: u8,
    pub b: u8,
}

/// Screen rectangle (min, max) in pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct ScreenRect {
    min: Vec2,
    max: Vec2,
}

impl ScreenRect {
    fn intersect(&self, o: &ScreenRect) -> Option<ScreenRect> {
        let min = Vec2::new(self.min.x.max(o.min.x), self.min.y.max(o.min.y));
        let max = Vec2::new(self.max.x.min(o.max.x), self.max.y.min(o.max.y));
        (min.x < max.x && min.y < max.y).then_some(ScreenRect { min, max })
    }

    fn union(&self, o: &ScreenRect) -> ScreenRect {
        ScreenRect {
            min: Vec2::new(self.min.x.min(o.min.x), self.min.y.min(o.min.y)),
            max: Vec2::new(self.max.x.max(o.max.x), self.max.y.max(o.max.y)),
        }
    }

    fn contains(&self, o: &ScreenRect) -> bool {
        self.min.x <= o.min.x
            && self.min.y <= o.min.y
            && self.max.x >= o.max.x
            && self.max.y >= o.max.y
    }
}

/// The cells and portals of a level.
#[derive(Clone, Copy, Debug)]
pub struct Cells<const P: usize> {
    cells: [Aabb; MAX_CELLS],
    cell_count: usize,
    portals: [Portal; P],
    portal_count: usize,
    /// Each cell's and portal's turn ([`NO_TURN`]: its box is the world's).
    turn: [[f32; 2]; MAX_CELLS],
    portal_turn: [[f32; 2]; P],
    /// How open each portal is, 0 shut to 255.
    open: [u8; P],
    /// How near a shut portal the eye loads what is behind it, in quarters
    /// of a metre (8 m unless said).
    preload: [u8; P],
    /// The exterior's index, [`NO_CELL`] without one.
    exterior: u8,
}

impl<const P: usize> Default for Cells<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const P: usize> Cells<P> {
    pub const fn new() -> Self {
        Cells {
            cells: [Aabb::EMPTY; MAX_CELLS],
            cell_count: 0,
            portals: [Portal {
                bounds: Aabb::EMPTY,
                a: 0,
                b: 0,
            }; P],
            portal_count: 0,
            turn: [NO_TURN; MAX_CELLS],
            portal_turn: [NO_TURN; P],
            open: [u8::MAX; P],
            preload: [32; P],
            exterior: NO_CELL,
        }
    }

    /// Build from scene nodes: `Cell` volumes in node order become cells
    /// 0, 1, 2…; `Portal` volumes join them (extra ones past capacity are
    /// dropped).
    /// Works on exported node slices and on `BakedScene::nodes()`.
    pub fn from_nodes<N: core::borrow::Borrow<SceneNode>>(
        nodes: impl IntoIterator<Item = N>,
    ) -> Self {
        Self::from_placed(nodes.into_iter().filter_map(|n| {
            let n = n.borrow();
            n.vis
                .map(|v| (n.position(), turn_of_volume(&n.matrix, v), v))
        }))
    }

    /// Build from (world center, volume) pairs, in cell order. None of them
    /// is turned: a turned volume goes through [`from_placed`](Self::from_placed).
    pub fn from_volumes(volumes: impl IntoIterator<Item = (Vec3, VisVolume)>) -> Self {
        Self::from_placed(volumes.into_iter().map(|(c, v)| (c, NO_TURN, v)))
    }

    /// Build from (world center, turn, volume), in cell order. The turn
    /// ([`turn_of`]) is read for volumes with [`VisFlags::TURNED`].
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn from_placed(volumes: impl IntoIterator<Item = (Vec3, [f32; 2], VisVolume)>) -> Self {
        let mut c = Self::new();
        for (center, turn, v) in volumes {
            let flags = v.flags();
            let turn = if flags.has(VisFlags::TURNED) {
                turn
            } else {
                NO_TURN
            };
            let bounds = Aabb::from_center_half(center, v.half());
            match v.ends() {
                None => {
                    if let Some(i) = c.add_cell(bounds) {
                        c.turn[i as usize] = turn;
                        if flags.has(VisFlags::EXTERIOR) {
                            c.exterior = i;
                        }
                    }
                }
                Some((a, b)) => {
                    let i = c.portal_count;
                    if c.add_portal(Portal { bounds, a, b }) {
                        c.portal_turn[i] = turn;
                        if flags.has(VisFlags::CLOSED) {
                            c.open[i] = 0;
                        }
                    }
                }
            }
        }
        c
    }

    pub fn add_cell(&mut self, bounds: Aabb) -> Option<u8> {
        if self.cell_count == MAX_CELLS {
            return None;
        }
        self.cells[self.cell_count] = bounds;
        self.cell_count += 1;
        Some((self.cell_count - 1) as u8)
    }

    pub fn add_portal(&mut self, portal: Portal) -> bool {
        if self.portal_count == P {
            return false;
        }
        self.portals[self.portal_count] = portal;
        self.portal_count += 1;
        true
    }

    pub fn cell_count(&self) -> usize {
        self.cell_count
    }

    pub fn portal_count(&self) -> usize {
        self.portal_count
    }

    /// The cells and portals there are, as slices.
    pub(crate) fn level(&self) -> Level<'_> {
        Level {
            cells: &self.cells[..self.cell_count],
            turn: &self.turn[..self.cell_count],
            portals: &self.portals[..self.portal_count],
            portal_turn: &self.portal_turn[..self.portal_count],
            open: &self.open[..self.portal_count],
            preload: &self.preload[..self.portal_count],
            exterior: self.exterior,
        }
    }

    /// The first cell containing `p`, the exterior when none does and the
    /// level has one.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn cell_of(&self, p: Vec3) -> Option<u8> {
        self.level().cell_of(p)
    }

    /// The exterior's cell.
    pub fn exterior(&self) -> Option<u8> {
        self.level().exterior()
    }

    /// Portal `i`: its box (along its own axes when it is turned) and the
    /// cells it joins.
    pub fn portal(&self, i: u8) -> Option<&Portal> {
        self.portals[..self.portal_count].get(i as usize)
    }

    /// The index among a scene's portals of the portal at node `node`.
    pub fn portal_index<N: core::borrow::Borrow<SceneNode>>(
        nodes: impl IntoIterator<Item = N>,
        node: usize,
    ) -> Option<u8> {
        let mut index = 0usize;
        for (i, n) in nodes.into_iter().enumerate() {
            let portal = n.borrow().vis.is_some_and(|v| !v.is_cell());
            if i == node {
                return (portal && index < P).then_some(index as u8);
            }
            index += usize::from(portal);
        }
        None
    }

    /// How open portal `i` is: 0 shuts it (nothing is seen or reached
    /// through it), anything more shows the whole doorway (what hides the
    /// rest of it is the door's model). Portals start open, but for those
    /// the scene shuts.
    pub fn set_open(&mut self, i: u8, amount: f32) {
        if let Some(open) = self.open[..self.portal_count].get_mut(i as usize) {
            *open = openness(amount);
        }
    }

    /// How open portal `i` is, 0 to 1 (0 for a portal the level lacks).
    pub fn open(&self, i: u8) -> f32 {
        self.open[..self.portal_count]
            .get(i as usize)
            .map_or(0.0, |&o| o as f32 / 255.0)
    }

    /// How near the shut portal `i` the eye loads the room behind it, in
    /// metres (to a quarter, at most 63.75).
    pub fn set_preload(&mut self, i: u8, metres: f32) {
        if let Some(preload) = self.preload[..self.portal_count].get_mut(i as usize) {
            *preload = (clamp_or(metres, 0.0, 63.75) * 4.0) as u8;
        }
    }

    /// The cells one portal away from those in `mask` (and not in it): the
    /// rooms a step through a doorway brings into view. A shut portal leads
    /// nowhere.
    pub fn neighbors(&self, mask: u64) -> u64 {
        self.level().neighbors(mask)
    }

    /// [`neighbors`](Self::neighbors), plus the rooms behind the shut
    /// portals `eye` is within the preload distance of: what a level loads
    /// so a door can open on a room that is there.
    pub fn neighbors_near(&self, mask: u64, eye: Vec3) -> u64 {
        self.level().neighbors_near(mask, eye)
    }

    /// The cells whose groups [`CellGroups::stream_at`] asks for when
    /// `visible` is in view from `eye`.
    pub fn load_mask(&self, visible: u64, eye: Vec3) -> u64 {
        self.level().load_at(visible, eye)
    }

    /// Where the eye is on its way through an open doorway, for what is
    /// blended there ([`blend_env`]): `(a, b, t)`, the portal's cells and how
    /// far from `a` to `b` the eye is, when it is within `blend` metres of
    /// the portal's plane (its thinnest side) and within `blend` of its
    /// opening. Beside the opening `t` goes to the side's own end (0 or 1),
    /// so nothing jumps as the eye steps past the jamb.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn crossing(&self, eye: Vec3, blend: f32) -> Option<(u8, u8, f32)> {
        self.level().crossing(eye, blend)
    }

    /// Bit mask of cells visible from `camera` on a `screen`-sized view.
    /// A camera outside every cell (exterior) sees all of them; a level
    /// without cells is all-visible.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn visible(&self, camera: &Camera3, screen: Vec2) -> u64 {
        self.level().visible(camera, screen)
    }
}

/// `amount` open, 0 to 1, as 0 to 255: anything above shut is not shut.
fn openness(amount: f32) -> u8 {
    let x = clamp_or(amount, 0.0, 1.0) * 255.0;
    let n = x as u8;
    n + u8::from((n as f32) < x)
}

/// A level's cells and portals as slices: what [`Cells`] asks of itself, so
/// that the search is compiled once whatever the portal capacity.
#[derive(Clone, Copy)]
pub(crate) struct Level<'a> {
    cells: &'a [Aabb],
    turn: &'a [[f32; 2]],
    portals: &'a [Portal],
    portal_turn: &'a [[f32; 2]],
    open: &'a [u8],
    preload: &'a [u8],
    exterior: u8,
}

impl<'a> Level<'a> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub(crate) fn cell_of(&self, p: Vec3) -> Option<u8> {
        let exterior = self.exterior as usize;
        (0..self.cells.len())
            .find(|&i| i != exterior && self.cell_holds(i, p))
            .map(|i| i as u8)
            .or(self.exterior())
    }

    fn cell_holds(&self, i: usize, p: Vec3) -> bool {
        let b = &self.cells[i];
        if !turned(self.turn[i]) {
            return b.contains(p);
        }
        let (c, h) = center_half(b);
        let l = local(p, c, self.turn[i]);
        l.x >= -h.x && l.x <= h.x && l.y >= -h.y && l.y <= h.y && l.z >= -h.z && l.z <= h.z
    }

    pub(crate) fn exterior(&self) -> Option<u8> {
        (self.exterior != NO_CELL).then_some(self.exterior)
    }

    pub(crate) fn neighbors(&self, mask: u64) -> u64 {
        self.across(mask, None, true)
    }

    pub(crate) fn neighbors_near(&self, mask: u64, eye: Vec3) -> u64 {
        self.across(mask, Some(eye), true)
    }

    /// The rooms behind the rooms a door is about to show: what is one
    /// doorway beyond `mask`, but not beyond the exterior (which has every
    /// house of the street behind it).
    pub(crate) fn beyond(&self, mask: u64) -> u64 {
        let outside = self.exterior().map_or(0, |e| 1u64 << e);
        self.neighbors(mask & !outside)
    }

    /// The cells across the portals of `mask`'s cells: the open ones when
    /// `open`, and with `eye` the shut ones it is near.
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn across(&self, mask: u64, eye: Option<Vec3>, open: bool) -> u64 {
        let mut out = 0;
        for (i, p) in self.portals.iter().enumerate() {
            if (p.a as usize) >= MAX_CELLS || (p.b as usize) >= MAX_CELLS {
                continue;
            }
            let taken = if self.open[i] == 0 {
                eye.is_some_and(|eye| self.near(i, eye))
            } else {
                open
            };
            if !taken {
                continue;
            }
            if mask & (1u64 << p.a) != 0 {
                out |= 1u64 << p.b;
            }
            if mask & (1u64 << p.b) != 0 {
                out |= 1u64 << p.a;
            }
        }
        out & !mask
    }

    /// Whether `p` is in portal `i`'s box.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn portal_holds(&self, i: usize, p: Vec3) -> bool {
        let (c, h) = center_half(&self.portals[i].bounds);
        let l = local(p, c, self.portal_turn[i]);
        l.x.max(-l.x) <= h.x && l.y.max(-l.y) <= h.y && l.z.max(-l.z) <= h.z
    }

    /// The rooms behind the exterior's portals `eye` is near, open or shut.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn entries(&self, eye: Vec3) -> u64 {
        let mut out = 0;
        for (i, p) in self.portals.iter().enumerate() {
            let room = if p.a == self.exterior { p.b } else { p.a };
            let outside = p.a == self.exterior || p.b == self.exterior;
            if outside && (room as usize) < MAX_CELLS && self.near(i, eye) {
                out |= 1u64 << room;
            }
        }
        out
    }

    /// Whether `eye` is within portal `i`'s preload distance of its box.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn near(&self, i: usize, eye: Vec3) -> bool {
        let reach = self.preload[i] as f32 * 0.25;
        let (c, h) = center_half(&self.portals[i].bounds);
        let l = local(eye, c, self.portal_turn[i]);
        let past = |v: f32, half: f32| (v.max(-v) - half).max(0.0);
        let (x, y, z) = (past(l.x, h.x), past(l.y, h.y), past(l.z, h.z));
        self.preload[i] != 0 && x * x + y * y + z * z <= reach * reach
    }

    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub(crate) fn crossing(&self, eye: Vec3, blend: f32) -> Option<(u8, u8, f32)> {
        let mut best: Option<(u8, u8)> = None;
        // Of the doorway taken: how far from it, and beside it, the eye is.
        let (mut near, mut at, mut beside) = (f32::MAX, 0.0, 0.0);
        for (i, p) in self.portals.iter().enumerate() {
            let (a, b) = (p.a as usize, p.b as usize);
            if self.open[i] == 0 || a >= self.cells.len() || b >= self.cells.len() {
                continue;
            }
            let (c, h) = center_half(&p.bounds);
            let l = local(eye, c, self.portal_turn[i]);
            // Which side of the plane `b` is: told by whichever room is a box.
            let (room, sign) = if p.b == self.exterior {
                (a, -1.0)
            } else {
                (b, 1.0)
            };
            let r = local(center_half(&self.cells[room]).0, c, self.portal_turn[i]);
            let past = [
                l.x.max(-l.x) - h.x,
                l.y.max(-l.y) - h.y,
                l.z.max(-l.z) - h.z,
            ];
            let (d, over, toward) = if h.x <= h.y && h.x <= h.z {
                (l.x, past[1].max(past[2]), r.x)
            } else if h.z <= h.y {
                (l.z, past[0].max(past[1]), r.z)
            } else {
                (l.y, past[0].max(past[2]), r.y)
            };
            let (far, over) = (d.max(-d), over.max(0.0));
            if far < blend && over < blend && far + over < near {
                near = far + over;
                beside = over;
                at = if toward * sign < 0.0 { -d } else { d };
                best = Some((p.a, p.b));
            }
        }
        best.map(|(a, b)| {
            let t = clamp_or(0.5 + at / (2.0 * blend), 0.0, 1.0);
            let end = if at < 0.0 { 0.0 } else { 1.0 };
            (a, b, t + (end - t) * (beside / blend))
        })
    }

    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub(crate) fn visible(&self, camera: &Camera3, screen: Vec2) -> u64 {
        let Some(start) = self.cell_of(camera.eye) else {
            return u64::MAX;
        };
        let view = camera.view();
        let near = camera.near_plane();
        let half_fov = camera.fov_y * 0.5;
        let focal = crate::math3d::cos(half_fov) / crate::math3d::sin(half_fov) * screen.y * 0.5;
        let full = ScreenRect {
            min: Vec2::ZERO,
            max: screen,
        };
        // With an exterior, a point in no box is the street's, and so is one
        // in a doorway that spans the gap between two boxes: an eye in a
        // portal there starts from the cells it joins, open or shut (a door
        // may close on who stands in it).
        let mut from: u64 = 0;
        if Some(start) == self.exterior() {
            for (i, p) in self.portals.iter().enumerate() {
                let (a, b) = (p.a as usize, p.b as usize);
                if a < self.cells.len() && b < self.cells.len() && self.portal_holds(i, camera.eye)
                {
                    from |= 1u64 << a | 1u64 << b;
                }
            }
        }
        if from == 0 {
            from = 1u64 << start;
        }
        let mut mask = from;
        // The screen area each reached cell has been explored through. A
        // cell reached again through a view that is not inside it (a
        // second, wider doorway) is explored again with the union, so
        // rooms seen only through that doorway are not lost.
        let mut seen = [full; MAX_CELLS];
        // Depth-first over (cell, clip rect); fixed stack and step budget.
        // Running out of either returns everything visible (conservative),
        // or with an exterior everything open doorways reach: a shut room
        // stays shut.
        const STACK: usize = 32;
        const STEPS: usize = 256;
        let mut stack = [(0u8, full); STACK];
        let mut top = 0;
        let mut first = from;
        while first != 0 {
            if top == STACK {
                return self.reachable(from);
            }
            stack[top] = (first.trailing_zeros() as u8, full);
            first &= first - 1;
            top += 1;
        }
        let mut steps = 0;
        while top > 0 {
            steps += 1;
            if steps > STEPS {
                return self.reachable(from);
            }
            top -= 1;
            let (cell, clip) = stack[top];
            for (i, p) in self.portals.iter().enumerate() {
                let next = if p.a == cell {
                    p.b
                } else if p.b == cell {
                    p.a
                } else {
                    continue;
                };
                if next as usize >= self.cells.len() || self.open[i] == 0 {
                    continue;
                }
                let corners = corners(&p.bounds, self.portal_turn[i]);
                let outdoors = self.exterior != NO_CELL;
                let Some(rect) = project(&view, focal, near, screen, &corners, outdoors) else {
                    continue; // behind the camera
                };
                let Some(narrow) = rect.intersect(&clip) else {
                    continue; // off screen through this chain
                };
                let bit = 1u64 << next;
                let explore = if mask & bit == 0 {
                    mask |= bit;
                    seen[next as usize] = narrow;
                    narrow
                } else if seen[next as usize].contains(&narrow) {
                    continue; // nothing new through this chain
                } else {
                    seen[next as usize] = seen[next as usize].union(&narrow);
                    seen[next as usize]
                };
                if top == STACK {
                    return self.reachable(from);
                }
                stack[top] = (next, explore);
                top += 1;
            }
        }
        mask
    }

    /// What the search answers when it runs out of room: every cell, or with
    /// an exterior those open portals lead to from `from`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn reachable(&self, from: u64) -> u64 {
        if self.exterior == NO_CELL {
            return u64::MAX;
        }
        let mut mask = from;
        loop {
            let more = self.neighbors(mask);
            if more == 0 {
                return mask;
            }
            mask |= more;
        }
    }

    /// Portal `i`.
    pub(crate) fn portal(&self, i: u8) -> Option<&'a Portal> {
        self.portals.get(i as usize)
    }

    /// [`Cells::load_mask`].
    #[inline(never)]
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn load_at(&self, visible: u64, eye: Vec3) -> u64 {
        let outside = self.exterior().map_or(0, |e| 1u64 << e);
        let mut doors = self.across(visible & !outside, Some(eye), false);
        if visible & outside != 0 {
            doors |= self.entries(eye);
        }
        visible | self.neighbors(visible & !outside) | doors | self.beyond(doors)
    }
}

/// Asset groups streamed by cell (issue #56, the scene's `cell(groups: …)`):
/// each cell names the groups its contents come from, and
/// [`stream`](Self::stream) keeps loaded those of the cells in view and of
/// their portal neighbours (a room starts loading a doorway before it
/// shows), and unloads a group once no such cell has named it for `linger`
/// frames (a camera standing in a doorway does not reload a room every
/// frame). Groups the level `requires` as a whole stay out of it. Up to `G`
/// (at most 64) distinct groups; fixed size, no allocation.
#[derive(Clone, Debug)]
pub struct CellGroups<const G: usize> {
    groups: [GroupId; G],
    count: usize,
    /// Per cell, its groups as bits (bit i = `groups[i]`).
    cells: [u64; MAX_CELLS],
    /// Per group: frames since a wanted cell last named it; `NOT_HELD`
    /// when this streamer has not asked for it (or let it go).
    idle: [u16; G],
    linger: u16,
}

const NOT_HELD: u16 = u16::MAX;

impl<const G: usize> CellGroups<G> {
    pub const fn new(linger: u16) -> Self {
        const { assert!(G <= 64, "a u64 holds the group bits") };
        CellGroups {
            groups: [GroupId(0); G],
            count: 0,
            cells: [0; MAX_CELLS],
            idle: [NOT_HELD; G],
            linger: if linger == NOT_HELD {
                NOT_HELD - 1
            } else {
                linger
            },
        }
    }

    /// `cell`'s contents come from `group`. False when the cell is past
    /// [`MAX_CELLS`] or `G` groups are taken.
    pub fn add(&mut self, cell: u8, group: GroupId) -> bool {
        if cell as usize >= MAX_CELLS {
            return false;
        }
        let i = match self.groups[..self.count].iter().position(|g| *g == group) {
            Some(i) => i,
            None if self.count < G => {
                self.groups[self.count] = group;
                self.count += 1;
                self.count - 1
            }
            None => return false,
        };
        self.cells[cell as usize] |= 1u64 << i;
        true
    }

    /// The distinct groups the cells name, in first-named order.
    pub fn groups(&self) -> &[GroupId] {
        &self.groups[..self.count]
    }

    /// The groups the cells in `mask` name, as bits over [`groups`](Self::groups).
    pub fn wanted(&self, mask: u64) -> u64 {
        let mut bits = 0;
        let mut m = mask;
        while m != 0 {
            let cell = m.trailing_zeros() as usize;
            m &= m - 1;
            bits |= self.cells[cell];
        }
        bits
    }

    /// Whether every group the cells in `mask` name is `Ready` on `platform`.
    pub fn ready<P: Platform + ?Sized>(&self, platform: &P, mask: u64) -> bool {
        self.each(self.wanted(mask))
            .all(|g| platform.group_state(g) == LoadState::Ready)
    }

    /// Once a frame, after the visibility pass: load the groups of the cells
    /// in `visible` and of their neighbours in `cells`, unload those that
    /// lingered unwanted. True when the visible cells' groups are all
    /// `Ready` (their contents draw); a room still loading draws without
    /// them, as a group's assets do until it is ready.
    pub fn stream<P: Platform + ?Sized, const C: usize>(
        &mut self,
        platform: &mut P,
        cells: &Cells<C>,
        visible: u64,
    ) -> bool {
        let load = visible | cells.neighbors(visible);
        self.stream_cells(platform, load, visible)
    }

    /// [`stream`](Self::stream) for a level with doors: also the rooms behind
    /// the shut portals `eye` is near ([`Cells::neighbors_near`]), and what
    /// is one doorway beyond those, so that an opening door shows loaded
    /// rooms. The exterior in view does not load every room with an open door
    /// or a window on it, only those whose portal `eye` is near (and those it
    /// sees): a level with an exterior streams with this one.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn stream_at<P: Platform + ?Sized, const C: usize>(
        &mut self,
        platform: &mut P,
        cells: &Cells<C>,
        visible: u64,
        eye: Vec3,
    ) -> bool {
        let load = cells.load_mask(visible, eye);
        self.stream_cells(platform, load, visible)
    }

    /// The linger of `seconds` at `fps` frames a second.
    pub const fn linger_for(seconds: f32, fps: f32) -> u16 {
        let frames = (seconds * fps) as u16;
        if frames == NOT_HELD {
            NOT_HELD - 1
        } else {
            frames
        }
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn stream_cells<P: Platform + ?Sized>(
        &mut self,
        platform: &mut P,
        load: u64,
        visible: u64,
    ) -> bool {
        let want = self.wanted(load);
        for i in 0..self.count {
            if want & (1u64 << i) != 0 {
                self.idle[i] = 0;
                platform.load_group_for(self.groups[i], GroupHolder::Cells);
            } else if self.idle[i] != NOT_HELD {
                self.idle[i] += 1;
                if self.idle[i] > self.linger {
                    platform.unload_group_for(self.groups[i], GroupHolder::Cells);
                    self.idle[i] = NOT_HELD;
                }
            }
        }
        self.ready(platform, visible)
    }

    /// The cells of `mask` whose groups are all `Ready` (a cell naming no
    /// group always is): the cells whose physics a streamed level turns on
    /// (`physics::CellWorld::set_loaded`, issue #115).
    pub fn ready_cells<P: Platform + ?Sized>(&self, platform: &P, mask: u64) -> u64 {
        let mut ready = 0;
        let mut m = mask;
        while m != 0 {
            let cell = m.trailing_zeros() as usize;
            m &= m - 1;
            if self
                .each(self.cells[cell])
                .all(|g| platform.group_state(g) == LoadState::Ready)
            {
                ready |= 1u64 << cell;
            }
        }
        ready
    }

    /// Unload every group this streamer holds (leaving the level).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn release<P: Platform + ?Sized>(&mut self, platform: &mut P) {
        for i in 0..self.count {
            if self.idle[i] != NOT_HELD {
                platform.unload_group_for(self.groups[i], GroupHolder::Cells);
                self.idle[i] = NOT_HELD;
            }
        }
    }

    /// Whether this streamer holds `group` (asked for it, not yet let go).
    pub fn holds(&self, group: GroupId) -> bool {
        self.groups[..self.count]
            .iter()
            .zip(&self.idle)
            .any(|(g, idle)| *g == group && *idle != NOT_HELD)
    }

    fn each(&self, bits: u64) -> impl Iterator<Item = GroupId> + '_ {
        (0..self.count)
            .filter(move |i| bits & (1u64 << i) != 0)
            .map(|i| self.groups[i])
    }
}

/// The eight corners of a box turned by `turn` about its center.
fn corners(b: &Aabb, turn: [f32; 2]) -> [Vec3; 8] {
    let (c, h) = center_half(b);
    core::array::from_fn(|i| {
        let (x, y, z) = (i & 1 == 0, i & 2 == 0, i & 4 == 0);
        if !turned(turn) {
            // (The box's own numbers, bit for bit.)
            return Vec3::new(
                if x { b.min.x } else { b.max.x },
                if y { b.min.y } else { b.max.y },
                if z { b.min.z } else { b.max.z },
            );
        }
        let (x, z) = (if x { -h.x } else { h.x }, if z { -h.z } else { h.z });
        Vec3::new(
            c.x + x * turn[0] - z * turn[1],
            if y { b.min.y } else { b.max.y },
            c.z + x * turn[1] + z * turn[0],
        )
    })
}

/// Screen rectangle of a box's corners, `None` if entirely behind the
/// camera. A box crossing the near plane covers the whole screen
/// (conservative). With `outdoors` (a level with an exterior) a box wholly
/// between the eye and the near plane does too: a doorway the camera is about
/// to pass is not behind it.
fn project(
    view: &Mat34,
    focal: f32,
    near: f32,
    screen: Vec2,
    corners: &[Vec3; 8],
    outdoors: bool,
) -> Option<ScreenRect> {
    let center = screen * 0.5;
    let mut min = Vec2::new(f32::MAX, f32::MAX);
    let mut max = Vec2::new(f32::MIN, f32::MIN);
    let mut behind = 0;
    let mut ahead = false;
    for &p in corners {
        let v = view.transform_point(p);
        if v.z <= near {
            ahead |= v.z > 0.0;
            behind += 1;
            continue;
        }
        let s = Vec2::new(center.x + v.x * focal / v.z, center.y - v.y * focal / v.z);
        min = Vec2::new(min.x.min(s.x), min.y.min(s.y));
        max = Vec2::new(max.x.max(s.x), max.y.max(s.y));
    }
    match behind {
        8 if !(outdoors && ahead) => None,
        0 => Some(ScreenRect { min, max }),
        _ => Some(ScreenRect {
            min: Vec2::ZERO,
            max: screen,
        }),
    }
}

fn turn_of_volume(matrix: &Mat34, v: VisVolume) -> [f32; 2] {
    if v.flags().has(VisFlags::TURNED) {
        turn_of(matrix)
    } else {
        NO_TURN
    }
}

/// What a room changes of the scene's environment (a cell's `environment`),
/// whole: what the scene leaves out takes the scene's value.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CellEnv {
    pub ambient: f32,
    pub ambient_color: Color,
    /// The room's fog; [`Fog::NONE`]: none in the room.
    pub fog: Fog,
    /// Exposure in stops, over the scene's (PC and Web).
    pub exposure: f32,
}

/// The environment `t` of the way from `from` to `to`
/// ([`Cells::crossing`]). A side without fog fades the other's out by
/// pushing it away.
pub fn blend_env(from: &CellEnv, to: &CellEnv, t: f32) -> CellEnv {
    if t <= 0.0 {
        return *from;
    }
    if t >= 1.0 {
        return *to;
    }
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let channel = |a: u8, b: u8| (mix(a as f32, b as f32) + 0.5) as u8;
    let color = |a: Color, b: Color| Color {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: channel(a.a, b.a),
    };
    // No fog is the other side's, sixteen times further off.
    let away = |f: Fog| Fog {
        color: f.color,
        near: f.near * 16.0 + 16.0,
        far: f.far * 16.0 + 32.0,
    };
    let fog = if from.fog.enabled() || to.fog.enabled() {
        let a = if from.fog.enabled() {
            from.fog
        } else {
            away(to.fog)
        };
        let b = if to.fog.enabled() {
            to.fog
        } else {
            away(from.fog)
        };
        Fog {
            color: color(a.color, b.color),
            near: mix(a.near, b.near),
            far: mix(a.far, b.far),
        }
    } else {
        Fog::NONE
    };
    CellEnv {
        ambient: mix(from.ambient, to.ambient),
        ambient_color: color(from.ambient_color, to.ambient_color),
        fog,
        exposure: mix(from.exposure, to.exposure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three 4x3x4 rooms in a row along +X (A: x 0..4, B: 4..8, C: 8..12)
    /// with 1 m wide doorways at z = 2 between them.
    fn level() -> Cells<8> {
        let mut c = Cells::new();
        for i in 0..3 {
            let x = i as f32 * 4.0;
            c.add_cell(Aabb::new(
                Vec3::new(x, 0.0, 0.0),
                Vec3::new(x + 4.0, 3.0, 4.0),
            ));
        }
        for (x, a, b) in [(4.0, 0, 1), (8.0, 1, 2)] {
            c.add_portal(Portal {
                bounds: Aabb::new(Vec3::new(x - 0.1, 0.0, 1.5), Vec3::new(x + 0.1, 2.0, 2.5)),
                a,
                b,
            });
        }
        c
    }

    fn cam(eye: Vec3, target: Vec3) -> Camera3 {
        Camera3 {
            eye,
            target,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        }
    }

    const SCREEN: Vec2 = Vec2::new(320.0, 240.0);

    #[test]
    fn looking_through_the_doors_sees_the_chain() {
        let c = level();
        // In A at the door's height, looking down the doorways: all three.
        let m = c.visible(
            &cam(Vec3::new(1.0, 1.0, 2.0), Vec3::new(12.0, 1.0, 2.0)),
            SCREEN,
        );
        assert_eq!(m & 0b111, 0b111);
    }

    #[test]
    fn looking_away_sees_only_the_own_room() {
        let c = level();
        let m = c.visible(
            &cam(Vec3::new(2.0, 1.0, 2.0), Vec3::new(-5.0, 1.0, 2.0)),
            SCREEN,
        );
        assert_eq!(m & 0b111, 0b001);
    }

    #[test]
    fn a_narrow_view_through_a_door_can_still_hide_the_far_room() {
        let c = level();
        // In A near the side wall, looking diagonally at the A/B door: B is
        // visible through it, but C's door is outside that narrowed view.
        let m = c.visible(
            &cam(Vec3::new(3.0, 1.0, 0.3), Vec3::new(4.0, 1.0, 2.0)),
            SCREEN,
        );
        assert_eq!(m & 0b011, 0b011, "own room + the room behind the door");
        assert_eq!(m & 0b100, 0, "the far room is hidden: {m:b}");
    }

    #[test]
    fn the_portal_rect_narrows_the_view_for_rooms_behind_it() {
        // Same rooms, but the B/C door is off to the side (z 0..0.5).
        let mut c: Cells<8> = Cells::new();
        for i in 0..3 {
            let x = i as f32 * 4.0;
            c.add_cell(Aabb::new(
                Vec3::new(x, 0.0, 0.0),
                Vec3::new(x + 4.0, 3.0, 4.0),
            ));
        }
        c.add_portal(Portal {
            bounds: Aabb::new(Vec3::new(3.9, 0.0, 1.5), Vec3::new(4.1, 2.0, 2.5)),
            a: 0,
            b: 1,
        });
        c.add_portal(Portal {
            bounds: Aabb::new(Vec3::new(7.9, 0.0, 0.0), Vec3::new(8.1, 2.0, 0.5)),
            a: 1,
            b: 2,
        });
        let view = cam(Vec3::new(1.0, 1.0, 2.0), Vec3::new(9.0, 1.0, 2.0));
        // The far door is on screen (~12 deg off axis, the half fov is
        // ~36 deg), but outside the A/B doorway's ~9.5 deg slice.
        let m = c.visible(&view, SCREEN);
        assert_eq!(m & 0b111, 0b011, "{m:b}");
        // Step into B, facing the side door: C shows, A is behind.
        let m = c.visible(
            &cam(Vec3::new(5.0, 1.0, 2.0), Vec3::new(8.0, 1.0, 0.5)),
            SCREEN,
        );
        assert_eq!(m & 0b111, 0b110, "{m:b}");
    }

    #[test]
    fn a_second_wider_doorway_is_explored_too() {
        // A and B share two doorways: a slit at z 0.1..0.2 (listed first,
        // so B is reached through it first) and a wide door at z 1..3.
        // C lies behind B, seen from A only through the wide door.
        let mut c: Cells<8> = Cells::new();
        for i in 0..3 {
            let x = i as f32 * 4.0;
            c.add_cell(Aabb::new(
                Vec3::new(x, 0.0, 0.0),
                Vec3::new(x + 4.0, 3.0, 4.0),
            ));
        }
        let door = |x: f32, z0: f32, z1: f32, a, b| Portal {
            bounds: Aabb::new(Vec3::new(x - 0.1, 0.0, z0), Vec3::new(x + 0.1, 2.0, z1)),
            a,
            b,
        };
        c.add_portal(door(4.0, 0.1, 0.2, 0, 1));
        c.add_portal(door(4.0, 1.0, 3.0, 0, 1));
        c.add_portal(door(8.0, 1.5, 2.5, 1, 2));
        let m = c.visible(
            &cam(Vec3::new(1.0, 1.0, 2.0), Vec3::new(12.0, 1.0, 2.0)),
            SCREEN,
        );
        assert_eq!(m & 0b111, 0b111, "{m:b}");
    }

    #[test]
    fn neighbors_are_one_doorway_away() {
        let c = level();
        assert_eq!(c.neighbors(0b001), 0b010);
        assert_eq!(c.neighbors(0b010), 0b101);
        assert_eq!(c.neighbors(0b011), 0b100);
        assert_eq!(c.neighbors(0), 0);
    }

    /// Groups load as asked (Ready at once) and go when unloaded.
    #[derive(Default)]
    struct Streams {
        loaded: std::vec::Vec<GroupId>,
        loads: usize,
        unloads: usize,
    }

    impl Platform for Streams {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn load_group(&mut self, g: GroupId) -> LoadState {
            if !self.loaded.contains(&g) {
                self.loaded.push(g);
                self.loads += 1;
            }
            LoadState::Ready
        }
        fn unload_group(&mut self, g: GroupId) {
            self.loaded.retain(|x| *x != g);
            self.unloads += 1;
        }
        fn group_state(&self, g: GroupId) -> LoadState {
            if self.loaded.contains(&g) {
                LoadState::Ready
            } else {
                LoadState::Unloaded
            }
        }
    }

    #[test]
    fn cell_groups_follow_the_view_and_linger() {
        let c = level();
        let (a, b, kitchen) = (
            GroupId::from_name("hall"),
            GroupId::from_name("study"),
            GroupId::from_name("kitchen"),
        );
        let mut s: CellGroups<4> = CellGroups::new(3);
        assert!(s.add(0, a) && s.add(1, b) && s.add(2, kitchen) && s.add(2, a));
        assert!(!s.add(64, a), "past the mask");
        assert_eq!(s.groups(), &[a, b, kitchen]);
        assert_eq!(s.wanted(0b100), 0b101, "the kitchen names two");

        let mut p = Streams::default();
        // In the hall: it and the study (a doorway away) load, not the kitchen.
        assert!(s.stream(&mut p, &c, 0b001));
        assert!(p.loaded.contains(&a) && p.loaded.contains(&b));
        assert!(!p.loaded.contains(&kitchen) && !s.holds(kitchen));
        // Into the kitchen: the hall stays (it names `a` too), the kitchen
        // loads, the study (its neighbour) stays wanted.
        assert!(s.stream(&mut p, &c, 0b100));
        assert!(p.loaded.contains(&kitchen) && p.loaded.contains(&b));
        // Back in the hall: the kitchen lingers `linger` frames, then goes.
        for _ in 0..3 {
            s.stream(&mut p, &c, 0b001);
            assert!(p.loaded.contains(&kitchen), "lingers");
        }
        s.stream(&mut p, &c, 0b001);
        assert!(!p.loaded.contains(&kitchen) && !s.holds(kitchen));
        assert_eq!(p.unloads, 1);
        // A flicker back within the linger reloads nothing.
        let loads = p.loads;
        s.stream(&mut p, &c, 0b001);
        assert_eq!(p.loads, loads);

        s.release(&mut p);
        assert!(p.loaded.is_empty());
        assert!(!s.ready(&p, 0b001));
    }

    #[test]
    fn a_room_still_loading_is_not_ready() {
        struct Slow;
        impl Platform for Slow {
            fn now_micros(&self) -> u64 {
                0
            }
            fn log(&self, _: &str) {}
            fn load_group(&mut self, _: GroupId) -> LoadState {
                LoadState::Loading { progress: 40 }
            }
            fn group_state(&self, _: GroupId) -> LoadState {
                LoadState::Loading { progress: 40 }
            }
        }
        let c = level();
        let mut s: CellGroups<2> = CellGroups::new(0);
        s.add(1, GroupId::from_name("study"));
        assert!(!s.stream(&mut Slow, &c, 0b010));
        // A cell without groups is ready at once, its loading neighbour
        // or not.
        assert!(s.stream(&mut Slow, &c, 0b100));
    }

    #[test]
    fn in_view_masks() {
        assert!(in_view(NO_CELL, 0));
        assert!(in_view(3, 0b1000) && !in_view(2, 0b1000));
        assert!(in_view(63, 1 << 63));
    }

    #[test]
    fn exterior_and_empty_levels_see_everything() {
        let c = level();
        assert_eq!(
            c.visible(&cam(Vec3::new(-10.0, 1.0, 2.0), Vec3::ZERO), SCREEN),
            u64::MAX
        );
        let none: Cells<1> = Cells::new();
        assert_eq!(none.visible(&cam(Vec3::ZERO, Vec3::ONE), SCREEN), u64::MAX);
        assert_eq!(c.cell_of(Vec3::new(5.0, 1.0, 1.0)), Some(1));
        assert_eq!(c.cell_of(Vec3::new(50.0, 1.0, 1.0)), None);
    }
}
