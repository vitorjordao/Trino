//! A house with an interior in the editor (issue #377): wrap a selection in a
//! cell, and why the scene's camera draws a cell or not.

use trino_core::math3d::Mat34;
use trino_core::{Camera3, Vec2, Vec3};
use trino_scene::clip::top_level;
use trino_scene::{Entity, Resolved, VisComponent};

use crate::app::{App, Cmd};

/// How far past what it holds a new cell's faces are, in metres.
const MARGIN: f32 = 0.1;
/// The smallest side of a new cell, in metres.
const SMALLEST: f32 = 0.5;

fn point(a: [f32; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// The box (centre, size) around `items` of `resolved` the `paths` own, in the
/// space `into` takes the world to; `None` when they own nothing.
fn around(
    resolved: &Resolved,
    paths: &[Vec<usize>],
    into: &Mat34,
    bounds: &std::collections::BTreeMap<String, ([f32; 3], [f32; 3])>,
) -> Option<(Vec3, Vec3)> {
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    let owned = resolved
        .items
        .iter()
        .filter(|i| paths.iter().any(|p| i.owner.starts_with(p)));
    for item in owned {
        let (lo, hi) = match (&item.model, item.vis) {
            (Some((_, path)), _) => bounds
                .get(path)
                .map_or((Vec3::ZERO, Vec3::ZERO), |b| (point(b.0), point(b.1))),
            (None, Some(v)) => (-v.half(), v.half()),
            (None, None) => (Vec3::ZERO, Vec3::ZERO),
        };
        let to = into.mul(&item.matrix);
        for k in 0..8 {
            let corner = Vec3::new(
                if k & 1 == 0 { lo.x } else { hi.x },
                if k & 2 == 0 { lo.y } else { hi.y },
                if k & 4 == 0 { lo.z } else { hi.z },
            );
            let at = to.transform_point(corner);
            min = Vec3::new(min.x.min(at.x), min.y.min(at.y), min.z.min(at.z));
            max = Vec3::new(max.x.max(at.x), max.y.max(at.y), max.z.max(at.z));
        }
    }
    (min.x <= max.x).then(|| {
        let side = |d: f32| (d + 2.0 * MARGIN).max(SMALLEST);
        let size = max - min;
        (
            (min + max) * 0.5,
            Vec3::new(side(size.x), side(size.y), side(size.z)),
        )
    })
}

/// The doors the views show open (issue #377). Nothing of the scene changes:
/// the room is seen through the doorway and the leaves tagged `leaf:` go.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct DoorPreview {
    /// Every door.
    pub all: bool,
    /// Portals by their name path.
    pub some: std::collections::BTreeSet<String>,
}

impl DoorPreview {
    pub fn none(&self) -> bool {
        !self.all && self.some.is_empty()
    }

    fn shows(&self, resolved: &Resolved, door: &trino_core::DoorDef) -> bool {
        self.all || self.some.contains(&resolved.items[door.item as usize].name)
    }

    /// `resolved`'s cells with these doors open.
    pub(crate) fn cells(&self, resolved: &Resolved) -> trino_core::Cells<256> {
        let mut cells = resolved.cells();
        for door in resolved.doors.iter().filter(|d| self.shows(resolved, d)) {
            cells.set_open(door.portal, 1.0);
        }
        cells
    }

    /// `item` is a leaf of a door shown open.
    pub(crate) fn hides(&self, resolved: &Resolved, item: &trino_scene::DrawItem) -> bool {
        !self.none()
            && resolved
                .leaf_of(item)
                .is_some_and(|d| self.shows(resolved, &resolved.doors[d]))
    }
}

/// Why `camera` on a `screen`-sized view draws the cell the entity at `path`
/// is, or does not, and whether a level streamed from there loads its groups;
/// `level` is `resolved`'s cells as the views have them. `None` when it is no
/// cell.
pub(crate) fn why_cell(
    resolved: &Resolved,
    level: &trino_core::Cells<256>,
    path: &[usize],
    camera: &Camera3,
    screen: Vec2,
) -> Option<String> {
    let cells: Vec<_> = resolved
        .items
        .iter()
        .filter(|i| i.vis.is_some_and(|v| v.is_cell()))
        .collect();
    let index = cells.iter().position(|i| i.owner == path)?;
    let visible = level.visible(camera, screen);
    // Only a cell that names groups has something to load.
    let has_groups = resolved
        .cell_groups
        .get(index)
        .is_some_and(|g| !g.is_empty());
    let loads = if !has_groups {
        ""
    } else if index >= 64 || level.load_mask(visible, camera.eye) & (1u64 << index) != 0 {
        " Its groups load from there."
    } else {
        " Its groups do not load from there."
    };
    if level.cell_of(camera.eye) == Some(index as u8) {
        return Some(format!("Drawn: the scene camera is in it.{loads}"));
    }
    let seen = index >= 64 || visible & (1u64 << index) != 0;
    // Its doorways, each with its state and the cell on the other side.
    let doors: Vec<(&str, usize, bool)> = resolved
        .items
        .iter()
        .filter(|i| i.vis.is_some_and(|v| !v.is_cell()))
        .enumerate()
        .filter_map(|(n, item)| {
            let (a, b) = item.vis?.ends()?;
            let other = match (usize::from(a) == index, usize::from(b) == index) {
                (true, _) => usize::from(b),
                (_, true) => usize::from(a),
                _ => return None,
            };
            Some((item.name.as_str(), other, level.open(n as u8) > 0.0))
        })
        .collect();
    let through: Vec<String> = doors
        .iter()
        .filter(|(_, other, open)| *open && *other < 64 && visible & (1u64 << other) != 0)
        .map(|(name, ..)| format!("`{name}`"))
        .collect();
    let why = if doors.is_empty() {
        let state = if seen { "Drawn" } else { "Not drawn" };
        format!("{state}: no portal joins it to another cell.")
    } else if seen && !through.is_empty() {
        format!("Drawn: seen through {}.", through.join(", "))
    } else if seen {
        "Drawn: the camera is in no cell, so every cell is.".into()
    } else if doors.iter().all(|d| !d.2) {
        "Not drawn: every doorway to it is shut.".into()
    } else {
        "Not drawn: no open doorway to it is on the screen.".into()
    };
    Some(why + loads)
}

impl App {
    /// A new cell around the selected entities, which become its children.
    pub(crate) fn wrap_in_cell(&mut self, ctx: &eframe::egui::Context) -> Result<(), String> {
        let paths = top_level(&self.doc.selection());
        let Some(first) = paths.first() else {
            return Err("select what goes in the room".into());
        };
        let parent = first[..first.len() - 1].to_vec();
        if paths.iter().any(|p| p[..p.len() - 1] != parent[..]) {
            return Err("select entities that have one parent".into());
        }
        if self.doc.is_prefab() && paths.iter().any(|p| self.doc.is_root(p)) {
            return Err("a prefab has a single root".into());
        }
        let into = self
            .resolved
            .items
            .iter()
            .find(|i| !parent.is_empty() && i.owner == parent)
            .map_or(Mat34::IDENTITY, |i| i.matrix.inverse());
        let (center, size) = around(&self.resolved, &paths, &into, &self.lib.model_bounds)
            .ok_or("what is selected is drawn nowhere")?;
        let mut room = Entity::new("room").at([center.x, center.y, center.z]);
        room.vis = Some(VisComponent::cell([size.x, size.y, size.z]));
        self.run_one(
            Cmd::Create {
                parent: (!parent.is_empty()).then(|| parent.clone()),
                entity: Box::new(room),
            },
            ctx,
        )?;
        let room = self.doc.selection().first().cloned().ok_or("no room")?;
        self.doc.sync();
        self.move_to(paths, Some(room), usize::MAX)?;
        let moved = self.doc.selection();
        for path in &moved {
            if let Some(e) = self.doc.scene.get_mut(path) {
                for (pos, by) in e
                    .transform
                    .pos
                    .iter_mut()
                    .zip([center.x, center.y, center.z])
                {
                    *pos -= by;
                }
            }
        }
        let room = moved.first().map(|p| p[..p.len() - 1].to_vec());
        self.doc.select_only(room);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{Library, Scene, Target, resolve_for};

    const HOUSE: &str = r#"(version: 18, name: "t", entities: [
        (name: "street", transform: (pos: (0, 0, 50), rot: (0, 0, 0), scale: (1, 1, 1)),
         vis: Some(Cell(size: (1, 1, 1), exterior: true))),
        (name: "room", vis: Some(Cell(size: (4, 3, 4), groups: ["house"]))),
        (name: "door", transform: (pos: (0, 0, 2), rot: (0, 0, 0), scale: (1, 1, 1)),
         vis: Some(Portal(size: (1, 2, 0.2), a: "room", b: "street", open: false))),
    ])"#;

    #[test]
    fn a_cell_says_why_it_is_drawn() {
        let scene = Scene::from_ron(HOUSE).unwrap();
        let mut resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        let screen = Vec2::new(320.0, 240.0);
        let from = |z: f32| Camera3 {
            eye: Vec3::new(0.0, 0.0, z),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        };
        assert_eq!(
            why_cell(&resolved, &resolved.cells(), &[2], &from(8.0), screen),
            None
        );
        let why = |r: &Resolved, z: f32| why_cell(r, &r.cells(), &[1], &from(z), screen).unwrap();
        // The door starts shut and preloads from 8 m (it stands at z 2).
        assert_eq!(
            why(&resolved, 8.0),
            "Not drawn: every doorway to it is shut. Its groups load from there."
        );
        assert_eq!(
            why(&resolved, 40.0),
            "Not drawn: every doorway to it is shut. Its groups do not load from there."
        );
        assert_eq!(
            why(&resolved, 0.0),
            "Drawn: the scene camera is in it. Its groups load from there."
        );
        for item in &mut resolved.items {
            if let Some(trino_core::VisVolume::Opening { flags, .. }) = &mut item.vis {
                flags.0 &= !trino_core::VisFlags::CLOSED;
            }
        }
        assert_eq!(
            why(&resolved, 8.0),
            "Drawn: seen through `door`. Its groups load from there."
        );
    }

    /// The preview opens a door for the views and hides its leaf, and leaves
    /// the scene's own alone.
    #[test]
    fn a_previewed_door_is_seen_through_and_has_no_leaf() {
        let house = HOUSE.replace(
            "        (name: \"door\"",
            "        (name: \"leaf\", tags: [\"leaf:door\"], transform: (pos: (0, 0, 2), \
             rot: (0, 0, 0), scale: (1, 1, 1))),\n        (name: \"door\"",
        );
        let scene = Scene::from_ron(&house).unwrap();
        let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        let leaf = &resolved.items[2];
        assert_eq!((resolved.leaf_of(leaf), resolved.doors.len()), (Some(0), 1));
        let mut preview = DoorPreview::default();
        assert!(preview.none() && !preview.hides(&resolved, leaf));
        let shut = preview.cells(&resolved);
        assert_eq!(shut.open(0), 0.0);
        preview.some.insert("door".into());
        assert!(preview.hides(&resolved, leaf));
        assert!(!preview.hides(&resolved, &resolved.items[1]));
        assert_eq!(preview.cells(&resolved).open(0), 1.0);
        let all = DoorPreview {
            all: true,
            ..Default::default()
        };
        assert!(all.hides(&resolved, leaf));
    }
}
