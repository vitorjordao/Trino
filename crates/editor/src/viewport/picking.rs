//! What a click in the Scene view takes (#414): the boxes of the index choose
//! what it may be on, and the triangles that are drawn decide. A click again
//! at the same place goes on to what is behind.

use eframe::egui::Pos2;
use trino_core::math3d::Mat34;
use trino_core::render3d::Mesh;
use trino_core::{AnimRef, LodPick, Renderer, Vec3};
use trino_scene::DrawItem;

use super::{Sight, ViewInput, Viewport};
use crate::dress::{Drawn, ray_mesh};
use crate::gizmo::{self, Proj};
use crate::project::ModelAsset;
use crate::tools::Look;

impl Viewport {
    /// The items a click at `pos` goes through, the first the one it takes:
    /// the boxes of the index choose them, and what is drawn of each decides.
    /// The triangles of one are gone through only when asked that far.
    pub(super) fn under<'a, 'b>(
        &self,
        proj: &Proj,
        input: &'a ViewInput<'b>,
        look: Look,
        gone: &dyn Fn(usize) -> bool,
        pos: Pos2,
    ) -> impl Iterator<Item = usize> + use<'a, 'b> {
        let sight = self.sight(input);
        let any_scale = Renderer::caps(&*self.renderer).any_scale;
        let ray = proj.ray(pos);
        let items = &input.resolved.items;
        let posed = |i: usize| {
            let item = &items[i];
            let asset = input.project.model_by_id(item.model.as_ref()?.0)?;
            let sphere = || asset.posed_sphere(pose(input, item));
            enters(ray, &item.matrix, asset, sphere)
        };
        let models = |id| input.project.bounds_of(id);
        // (A pin that does not show takes no click.)
        let pinned = |i: usize| {
            let owner = items[i].owner.as_slice();
            let chosen = input.selected == Some(owner) || input.extra.iter().any(|p| p == owner);
            self.choice.pins || chosen
        };
        let found = (input.index).under(proj, items, &models, look, gone, &posed, &pinned, pos);
        in_order(found.pins, found.boxes, move |i, enters| {
            met(input, &sight, look, any_scale, ray, &items[i], enters)
        })
    }
}

/// The pose `item` is drawn in.
fn pose(input: &ViewInput, item: &DrawItem) -> Option<AnimRef> {
    item.params.anim.filter(|_| input.animate)
}

/// Where the ray enters the bound of `asset` under `world`: its box, or for a
/// model with a skeleton the sphere around the pose `posed` gives, which takes
/// the triangles out of the box they rest in.
pub(super) fn enters(
    (o, d): (Vec3, Vec3),
    world: &Mat34,
    asset: &ModelAsset,
    posed: impl FnOnce() -> Option<(Vec3, f32)>,
) -> Option<f32> {
    if asset.joints == 0 {
        return gizmo::ray_obb(o, d, world, asset.min, asset.max);
    }
    let (center, radius) = posed()?;
    let center = world.transform_point(center);
    gizmo::ray_sphere(o, d, center, radius * world.max_stretch())
}

/// Where the ray meets what is drawn of `item`, whose box it enters at
/// `enters`: its nearest triangle, or the box where there is none to ask (a
/// collider, a picture of a model, a model with no triangles or not loaded).
/// `None`: it goes by, or nothing of the item is drawn.
fn met(
    input: &ViewInput,
    sight: &Sight,
    look: Look,
    any_scale: bool,
    (o, d): (Vec3, Vec3),
    item: &DrawItem,
    enters: f32,
) -> Option<f32> {
    if look == Look::Colliders {
        return Some(enters);
    }
    let own = item.model.as_ref()?.0;
    // (The wireframe view draws each model's own mesh, both sides of it.)
    let wire = look == Look::Wireframe;
    let drawn = match sight.pick(input, item)? {
        _ if wire => own,
        LodPick::Model(id) => id,
        LodPick::Impostor(_) => return Some(enters),
        LodPick::None => return None,
    };
    let Some(asset) = input.project.model_by_id(drawn) else {
        return Some(enters);
    };
    let Ok(mesh) = Mesh::from_tmdl(&asset.tmdl) else {
        return Some(enters);
    };
    if mesh.index_count < 3 {
        return Some(enters);
    }
    let drawn = Drawn {
        matrix: &item.matrix,
        anim: pose(input, item),
        // (As `DrawItem::draw_with`: a LOD level has one material.)
        surfaces: if drawn == own && !wire {
            &item.surfaces
        } else {
            &[]
        },
        double_sided: wire || item.params.double_sided,
        any_scale,
    };
    ray_mesh(o, d, &mesh, &drawn).map(|(t, _)| t)
}

/// What the pointer meets, nearest first: the pins whose circle it is in (they
/// are drawn over everything), then what the boxes chose, in the order its
/// surfaces are met. `met` says where the ray meets what is drawn of an item,
/// given where it enters its box; it is asked only as far as the caller goes.
pub fn in_order(
    pins: Vec<(f32, usize)>,
    boxes: Vec<(f32, usize)>,
    mut met: impl FnMut(usize, f32) -> Option<f32>,
) -> impl Iterator<Item = usize> {
    let mut boxes = boxes.into_iter().peekable();
    // What was met and is not given yet, the nearest last.
    let mut ahead: Vec<(f32, usize)> = Vec::new();
    let behind = std::iter::from_fn(move || {
        while let Some(&(enters, i)) = boxes.peek() {
            // (Every box from here on begins behind that surface.)
            if ahead.last().is_some_and(|(t, _)| *t <= enters) {
                break;
            }
            boxes.next();
            if let Some(t) = met(i, enters) {
                let further = |(a, b): &(f32, usize)| a.total_cmp(&t).then(b.cmp(&i)).is_gt();
                ahead.insert(ahead.partition_point(further), (t, i));
            }
        }
        ahead.pop().map(|(_, i)| i)
    });
    pins.into_iter().map(|(_, i)| i).chain(behind)
}

/// The click before: where it was, the ray it was along (another view has
/// another), the thing it was on and what it selected there. Its paths are of
/// the scene as it is now: instances opened and closed move them
/// ([`Taken::each_path`]).
#[derive(Clone, Debug)]
pub struct Taken {
    pub at: Pos2,
    pub ray: (Vec3, Vec3),
    pub thing: Vec<usize>,
    pub path: Vec<usize>,
}

impl Taken {
    /// Whether a click at `at`, with `ray` there now, is at the same place,
    /// with what that one selected still selected.
    pub fn again(&self, at: Pos2, ray: (Vec3, Vec3), selected: Option<&[usize]>) -> bool {
        let near = |a: Vec3, b: Vec3| (a - b).dot(a - b) < 1e-4;
        self.at.distance(at) <= 3.0
            && near(self.ray.0, ray.0)
            && near(self.ray.1, ray.1)
            && selected == Some(&self.path[..])
    }

    /// The paths kept, for what moves them.
    pub fn each_path(&mut self, f: &mut dyn FnMut(&mut Vec<usize>)) {
        f(&mut self.thing);
        f(&mut self.path);
    }
}

/// What a click selects, of the items `hits` gives nearest first: the thing it
/// is on and the path selected. `thing` is what an item counts as going behind
/// (an entity, or an instance with its parts open), `owner` what selects it,
/// `part` the part of an instance a click on it takes (none for what is not the
/// selected instance), and `again` the click before, when this one is at the
/// same place: it goes on to the next thing behind, and after the last to the
/// first.
pub fn take(
    hits: impl Iterator<Item = usize>,
    thing: impl Fn(usize) -> Vec<usize>,
    owner: impl Fn(usize) -> Vec<usize>,
    part: impl Fn(usize) -> Option<Vec<usize>>,
    again: Option<&Taken>,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let select = |i: usize| (thing(i), part(i).unwrap_or_else(|| owner(i)));
    let mut hits = hits.peekable();
    let first = *hits.peek()?;
    let Some(before) = again else {
        return Some(select(first));
    };
    // A thing counts where it is first met: one that is met again behind
    // another would send the cycle back to it.
    let mut met: Vec<Vec<usize>> = Vec::new();
    let mut passed = false;
    for i in hits {
        let its = thing(i);
        if met.contains(&its) {
            continue;
        }
        if passed {
            return Some(select(i));
        }
        if its == before.thing {
            // The part of an instance comes before what is behind it.
            if before.path == before.thing && part(i).is_some() {
                return Some(select(i));
            }
            passed = true;
        }
        met.push(its);
    }
    Some(select(first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_decide_the_order_and_only_as_far_as_asked() {
        // Boxes entered at 1, 2, 3 and 9; the first is met far in, the second
        // missed.
        let boxes = vec![(1.0, 0), (2.0, 1), (3.0, 2), (9.0, 3)];
        let asked = std::cell::RefCell::new(Vec::new());
        let met = |i: usize, t: f32| {
            asked.borrow_mut().push(i);
            [Some(5.0), None, Some(3.5), Some(t)][i]
        };
        let mut hits = in_order(vec![(20.0, 7)], boxes, met);
        assert_eq!(hits.next(), Some(7), "a pin is over everything");
        assert_eq!(asked.borrow().len(), 0);
        assert_eq!(hits.next(), Some(2));
        assert_eq!(
            *asked.borrow(),
            [0, 1, 2],
            "what begins behind is not asked"
        );
        assert_eq!(hits.next(), Some(0));
        assert_eq!(hits.next(), Some(3));
        assert_eq!(hits.next(), None);
    }

    #[test]
    fn a_click_again_goes_behind_and_round() {
        let owner = |i: usize| vec![i / 10];
        // The hits: two items of the entity 1, then 2, then 3.
        let hits = || [10, 11, 20, 30].into_iter();
        let none = |_| None;
        let taken = |thing: usize, path: &[usize]| Taken {
            at: Pos2::ZERO,
            ray: (Vec3::ZERO, Vec3::ZERO),
            thing: vec![thing],
            path: path.to_vec(),
        };
        let click = |before: Option<&Taken>| take(hits(), owner, owner, none, before).unwrap().1;
        assert_eq!(click(None), [1]);
        assert_eq!(click(Some(&taken(1, &[1]))), [2]);
        assert_eq!(click(Some(&taken(2, &[2]))), [3]);
        assert_eq!(click(Some(&taken(3, &[3]))), [1]);
        // What was taken is no longer there: the first.
        assert_eq!(click(Some(&taken(8, &[8]))), [1]);
        // An instance that is selected gives its part first.
        let part = |i: usize| (i < 20).then(|| vec![1, 0]);
        let click = |before: &Taken| take(hits(), owner, owner, part, Some(before)).unwrap().1;
        assert_eq!(click(&taken(1, &[1])), [1, 0]);
        assert_eq!(click(&taken(1, &[1, 0])), [2]);
    }

    #[test]
    fn a_thing_counts_where_it_is_first_met() {
        let owner = |i: usize| vec![i / 10];
        // The entity 1, then 2, then 1 again, and 3 behind it all.
        let hits = || [10, 20, 11, 30].into_iter();
        let mut before: Option<Taken> = None;
        let mut taken = Vec::new();
        for _ in 0..4 {
            let (thing, path) = take(hits(), owner, owner, |_| None, before.as_ref()).unwrap();
            taken.push(path[0]);
            before = Some(Taken {
                at: Pos2::ZERO,
                ray: (Vec3::ZERO, Vec3::ZERO),
                thing,
                path,
            });
        }
        assert_eq!(taken, [1, 2, 3, 1]);
    }
}
