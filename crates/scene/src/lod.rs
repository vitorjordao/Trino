//! An entity's levels of detail, as a platform draws them: which one from
//! where ([`DrawItem::lod_in`]), its change on the screen
//! ([`DrawItem::draw_lod`]), and the chain `lod: Auto` stands for
//! ([`auto_levels`], issue #376, ADR 0132).

use trino_core::scene::{LOD_LINES, LodFrom, NodeAccess, lod_start};
use trino_core::{LodPick, LodState, Mat34, ModelId, ModelParams, Renderer, Vec3};

use crate::art::AutoLod;
use crate::{DrawItem, Library, Target};

/// One resolved LOD level.
#[derive(Clone, Debug, PartialEq)]
pub struct LodItem {
    /// Where it starts on the resolved platform. For a level of `lod: Auto`
    /// (one with a [`reach`](Self::reach)) it is for the nominal picture:
    /// [`trino_core::scene::lod_start`] says where that is in another.
    pub distance: f32,
    /// How far the object reaches from its origin, when `lod: Auto` worked the
    /// distance out; 0 for one written by hand.
    pub reach: f32,
    pub draw: LodDraw,
}

impl LodItem {
    /// A level written by hand.
    pub fn at(distance: f32, draw: LodDraw) -> LodItem {
        LodItem {
            distance,
            reach: 0.0,
            draw,
        }
    }

    /// Where it starts under `scales` (the renderer's `lod_bias`, `lod_view`).
    pub fn start(&self, scales: (f32, f32)) -> f32 {
        lod_start(self.distance, self.reach, scales, false)
    }
}

/// What a resolved LOD level draws.
#[derive(Clone, Debug, PartialEq)]
pub enum LodDraw {
    Model(ModelId, String),
    /// `impostors/<name>` and its baked descriptor for the platform.
    Impostor(String, trino_core::Impostor),
    Cull,
}

impl LodDraw {
    pub fn pick(&self) -> LodPick {
        match self {
            LodDraw::Model(id, _) => LodPick::Model(*id),
            LodDraw::Impostor(_, imp) => LodPick::Impostor(*imp),
            LodDraw::Cull => LodPick::None,
        }
    }
}

/// What an item draws this frame ([`DrawItem::lod_step`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodNow {
    pub pick: LodPick,
    /// Its place in the chain, 0 for the entity's own model.
    pub level: u8,
    /// What it still fades from.
    pub from: Option<LodFrom>,
}

impl DrawItem {
    /// Model to draw for a camera at `eye` (LOD applied; `None` for an
    /// impostor level too — see [`lod_from`](Self::lod_from)).
    pub fn model_from(&self, eye: Vec3) -> Option<ModelId> {
        self.lod_from(eye).model()
    }

    /// What to draw for a camera at `eye`: what the game's
    /// `SceneNode::lod_from` picks for the same node.
    pub fn lod_from(&self, eye: Vec3) -> LodPick {
        self.lod_in(eye, (1.0, 1.0))
    }

    /// [`lod_from`](Self::lod_from) with the LOD starts multiplied by `bias`
    /// (`SceneNode::lod_from_biased`; the quality preset's `lod_bias`).
    pub fn lod_from_biased(&self, eye: Vec3, bias: f32) -> LodPick {
        self.lod_in(eye, (bias, 1.0))
    }

    /// What a picture of `scales` (the renderer's `lod_bias` and `lod_view`)
    /// draws with nothing in mind of what it drew before.
    pub fn lod_in(&self, eye: Vec3, scales: (f32, f32)) -> LodPick {
        self.pick_from(self.away_sq(eye), scales, None).0
    }

    /// What to draw at `distance` from the camera (the editor's LOD
    /// preview slider).
    pub fn lod_at(&self, distance: f32) -> LodPick {
        self.lod_at_in(distance, (1.0, 1.0))
    }

    /// [`lod_at`](Self::lod_at) in a picture of `scales`.
    pub fn lod_at_in(&self, distance: f32, scales: (f32, f32)) -> LodPick {
        self.pick_from(distance * distance, scales, None).0
    }

    /// Index of the level drawn at `distance` (`None` = the base model).
    pub fn level_at(&self, distance: f32) -> Option<usize> {
        let (_, level) = self.pick_from(distance * distance, (1.0, 1.0), None);
        (level as usize).checked_sub(1)
    }

    /// Is `model` its own mesh, or a level the bake made of it? Those are drawn
    /// under its materials.
    pub fn is_own(&self, model: ModelId) -> bool {
        self.model.as_ref().is_some_and(|(own, _)| *own == model)
            || self
                .lod
                .iter()
                .any(|l| l.reach > 0.0 && matches!(&l.draw, LodDraw::Model(id, _) if *id == model))
    }

    /// One frame on: what it draws for a camera at `eye`, knowing what it drew
    /// last (`state` and the seconds since), and where `fades` what it still
    /// fades from. What `trino_core::scene::draw_nodes_opts` does for a node.
    pub fn lod_step(
        &self,
        state: Option<(&mut LodState, f32)>,
        eye: Vec3,
        scales: (f32, f32),
        fades: bool,
    ) -> LodNow {
        let (d, Some((state, dt))) = (self.away_sq(eye), state) else {
            let (pick, level) = self.pick_from(self.away_sq(eye), scales, None);
            return LodNow {
                pick,
                level,
                from: None,
            };
        };
        let (pick, wanted) = self.pick_from(d, scales, state.level());
        let of = |level: u8| match level.checked_sub(1) {
            None => self.own_pick(),
            Some(k) => {
                let level = self.lod.get(k as usize);
                level.map_or(LodPick::None, |l| l.draw.pick())
            }
        };
        let (level, from) = state.advance(wanted, dt, fades && !self.lod.is_empty());
        LodNow {
            pick: if level == wanted { pick } else { of(level) },
            level,
            from: from.map(|(before, amount)| LodFrom {
                pick: of(before),
                level: before,
                amount,
            }),
        }
    }

    /// Draw what [`lod_step`](Self::lod_step) said: the level, and while it
    /// changes the one before in the pixels the new one has not. An impostor
    /// is a billboard in the entity's plain tint.
    pub fn draw_lod(
        &self,
        r: &mut dyn Renderer,
        now: &LodNow,
        matrix: &Mat34,
        eye: Vec3,
        params: &ModelParams,
        access: &NodeAccess,
    ) {
        let draw = |r: &mut dyn Renderer, pick: LodPick, level: u8| match pick {
            LodPick::Model(id) => {
                let tag = trino_core::LodTag::level(level);
                self.draw_tagged(r, id, matrix, params, access, tag)
            }
            LodPick::Impostor(imp) => imp.draw(r, matrix, eye, params.tint),
            LodPick::None => {}
        };
        if let Some(from) = &now.from {
            r.set_lod_fade(Some(from.fade(true)));
            draw(r, from.pick, from.level);
            r.set_lod_fade(Some(from.fade(false)));
        }
        draw(r, now.pick, now.level);
        if now.from.is_some() {
            r.set_lod_fade(None);
        }
    }

    fn away_sq(&self, eye: Vec3) -> f32 {
        let d = self.matrix.transform_point(Vec3::ZERO) - eye;
        d.dot(d)
    }

    fn own_pick(&self) -> LodPick {
        self.model
            .as_ref()
            .map_or(LodPick::None, |(id, _)| LodPick::Model(*id))
    }

    /// `trino_core::Lods::pick_from` over these levels.
    fn pick_from(&self, dist_sq: f32, scales: (f32, f32), last: Option<u8>) -> (LodPick, u8) {
        let mut now = (self.own_pick(), 0);
        let last = last.unwrap_or(0) as usize;
        let mut before = 0.0f32;
        for (i, l) in self.lod.iter().enumerate() {
            let mut start = lod_start(l.distance, l.reach, scales, last > i);
            if l.reach > 0.0 {
                start = start.max(before);
                before = start;
            }
            if dist_sq >= start * start {
                now = (l.draw.pick(), (i + 1).min(u8::MAX as usize) as u8);
            } else if l.reach == 0.0 {
                break;
            }
        }
        now
    }
}

/// Metres at one metre's distance that a pixel of the nominal picture covers,
/// inverted: `lines / (2 tan 30°)`.
fn pixels_per_metre() -> f32 {
    const TAN_30: f32 = 0.577_350_26;
    LOD_LINES / (2.0 * TAN_30)
}

/// From how far `lod: Auto` draws a level `error` metres from its model in a
/// picture of `lines` lines under 60 degrees: a model with the box `bounds` at
/// its own size, one pixel of error.
pub fn auto_start(error: f32, bounds: &crate::ModelBounds, lines: f32) -> f32 {
    error * pixels_per_metre() * lines / LOD_LINES + reach_of(&Mat34::IDENTITY, bounds)
}

/// The levels `lod: Auto` stands for on the model `path` placed by `matrix`:
/// each level the bake made of it, from where the nearest point it can have is
/// far enough that its error is `pixels` of the nominal picture (the picker
/// moves it for another: [`trino_core::scene::lod_view`]). Problems go to
/// `say`.
pub fn auto_levels(
    lib: &Library,
    target: Target,
    path: &str,
    matrix: &Mat34,
    auto: &AutoLod,
    mut say: impl FnMut(String),
) -> Vec<LodItem> {
    let mut out = Vec::new();
    let Some(bounds) = lib.model_bounds.get(path) else {
        // (No fact known of the model: another check says it is not there.)
        return out;
    };
    let (far, reach) = auto_scale(matrix, bounds, auto.pixels);
    let own = lib.own_lods[target.base().index()].get(path);
    match own.or_else(|| lib.model_lods.get(path)) {
        Some(levels) => out.extend(levels.iter().map(|l| LodItem {
            distance: (l.error * far).max(1e-3),
            reach,
            draw: LodDraw::Model(ModelId(trino_core::asset_id(&l.path)), l.path.clone()),
        })),
        None => say(format!(
            "`lod: Auto` needs levels, and the manifest gives `{path}` none \
             (`lods = {{ levels = 3, error = [..] }}` in its entry)"
        )),
    }
    if let Some(name) = &auto.impostor {
        let baked = lib.impostors.get(name);
        match baked.and_then(|per| per[target.base().index()]) {
            Some(imp) => {
                // A texel of its atlas is the error it has at best, and it is
                // the chain's last: never before the level above it. Its size
                // stands where a mesh has its reach (the baked record has one
                // place for both), and the distance makes up for it.
                let own = imp.size / f32::from(imp.tile.max(1)) * far;
                let last = out.last().map_or(0.0, |l: &LodItem| l.distance);
                out.push(LodItem {
                    distance: (own.max(last) + reach - imp.size).max(1e-3),
                    reach: imp.size.max(1e-3),
                    draw: LodDraw::Impostor(name.to_string(), imp),
                });
            }
            None => say(format!(
                "impostor `{name}` is not baked for {} (cargo xtask impostor bake)",
                target.label()
            )),
        }
    }
    if let Some(cull) = auto.cull.filter(|c| *c > 0.0) {
        out.push(LodItem::at(cull, LodDraw::Cull));
    }
    out
}

/// The distance and the reach of one level: `error` metres from a model with
/// the box `bounds`, placed by `matrix`, drawn from where that is `pixels` (0: one)
/// of the nominal picture.
pub fn auto_level(
    matrix: &Mat34,
    bounds: &crate::ModelBounds,
    error: f32,
    pixels: f32,
) -> (f32, f32) {
    let (far, reach) = auto_scale(matrix, bounds, pixels);
    ((error * far).max(1e-3), reach)
}

/// How far a metre of error goes, and how far the object reaches (never 0:
/// that is what tells these levels from those written by hand).
fn auto_scale(matrix: &Mat34, bounds: &crate::ModelBounds, pixels: f32) -> (f32, f32) {
    let pixels = if pixels > 0.0 { pixels } else { 1.0 };
    let far = pixels_per_metre() * matrix.max_scale() / pixels;
    (far, reach_of(matrix, bounds).max(1e-3))
}

/// The farthest a point of the box is from the origin of `matrix`.
fn reach_of(matrix: &Mat34, bounds: &crate::ModelBounds) -> f32 {
    let (lo, hi) = (bounds.0, bounds.1);
    let mut far = 0.0f32;
    for k in 0..8 {
        let pick = |i: usize| if k >> i & 1 == 0 { lo[i] } else { hi[i] };
        let p = matrix.transform_dir(Vec3::new(pick(0), pick(1), pick(2)));
        far = far.max(p.dot(p));
    }
    trino_core::math3d::sqrt(far)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::{Impostor, Lods, SpriteId};

    const IMP: Impostor = Impostor {
        sprite: SpriteId(7),
        views: 8,
        cols: 4,
        tile: 64,
        size: 3.0,
        center: Vec3::new(0.0, 1.0, 0.0),
    };

    fn lib() -> Library {
        let mut lib = Library::default();
        let bounds = ([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]);
        lib.model_bounds.insert("models/hut".into(), bounds);
        let level = |k: usize, error: f32, tris: usize| crate::ModelLod {
            path: format!("models/hut.lod{k}"),
            error,
            tris,
        };
        let levels = vec![level(1, 0.01, 400), level(2, 0.04, 90)];
        lib.model_lods.insert("models/hut".into(), levels);
        lib.impostors.insert("impostors/hut".into(), [Some(IMP); 4]);
        lib
    }

    fn auto(a: AutoLod, matrix: &Mat34) -> (Vec<LodItem>, Vec<String>) {
        let mut said = Vec::new();
        let l = auto_levels(&lib(), Target::Pc, "models/hut", matrix, &a, |s| {
            said.push(s)
        });
        (l, said)
    }

    const PLAIN: AutoLod = AutoLod {
        pixels: 1.0,
        cull: None,
        impostor: None,
    };

    #[test]
    fn a_level_starts_where_its_error_is_a_pixel() {
        let (levels, said) = auto(PLAIN, &Mat34::IDENTITY);
        assert_eq!((levels.len(), said.len()), (2, 0));
        for (l, error) in levels.iter().zip([0.01f32, 0.04]) {
            // The nearest point of the object, at the level's start.
            let near = l.start((1.0, 1.0)) - l.reach;
            let pixels = error / near * 1080.0 / (2.0 * (30.0f32).to_radians().tan());
            assert!((pixels - 1.0).abs() < 1e-3, "{pixels}");
        }
        // Two metres up and one each way: the corner.
        assert!((levels[0].reach - 6.0f32.sqrt()).abs() < 1e-3);
        // Twice as large is twice as far; two pixels allowed, half.
        let big = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 0.7, 0.0),
            Vec3::new(2.0, 2.0, 2.0),
            Vec3::new(5.0, 0.0, 9.0),
        );
        // (The core's sine and cosine of a turn are a thousandth off.)
        let (l, _) = auto(PLAIN, &big);
        assert!((l[0].distance / levels[0].distance - 2.0).abs() < 5e-3);
        assert!((l[0].reach / levels[0].reach - 2.0).abs() < 5e-3);
        let (l, _) = auto(
            AutoLod {
                pixels: 2.0,
                ..PLAIN
            },
            &Mat34::IDENTITY,
        );
        assert!((l[0].distance / levels[0].distance - 0.5).abs() < 1e-4);
    }

    #[test]
    fn the_impostor_is_last_and_the_cull_after_it() {
        let a = AutoLod {
            cull: Some(300.0),
            impostor: Some("impostors/hut".into()),
            ..PLAIN
        };
        let (l, said) = auto(a.clone(), &Mat34::IDENTITY);
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(l.len(), 4);
        assert_eq!(l[2].reach, IMP.size);
        // A texel of it is a pixel there: 3 m over 64 texels.
        let near = l[2].start((1.0, 1.0)) - l[0].reach;
        assert!((near - 3.0 / 64.0 * 935.3).abs() < 0.1, "{near}");
        assert_eq!(l[3], LodItem::at(300.0, LodDraw::Cull));
        // Not baked for the platform: said, and the chain goes on without it.
        let a = AutoLod {
            impostor: Some("impostors/none".into()),
            ..a
        };
        let (l, said) = auto(a, &Mat34::IDENTITY);
        assert_eq!(l.len(), 3);
        assert!(said[0].contains("impostors/none"), "{said:?}");
    }

    #[test]
    fn a_model_without_levels_is_said() {
        let mut lib = lib();
        lib.model_lods.clear();
        let mut said = Vec::new();
        let m = Mat34::IDENTITY;
        let say = |s| said.push(s);
        let l = auto_levels(&lib, Target::N64, "models/hut", &m, &PLAIN, say);
        assert!(l.is_empty());
        assert!(said[0].contains("`models/hut`"), "{said:?}");
        // Nothing known of the model: nothing to say here.
        lib.model_bounds.clear();
        let say = |s| panic!("{s}");
        assert!(auto_levels(&lib, Target::N64, "models/hut", &m, &PLAIN, say).is_empty());
    }

    /// The impostor is the chain's last in every picture: in one of few lines,
    /// for an object ten times its size, its own numbers would bring it
    /// before the last mesh.
    #[test]
    fn an_impostor_never_comes_before_the_last_mesh() {
        let a = AutoLod {
            impostor: Some("impostors/hut".into()),
            ..PLAIN
        };
        let mut ten = Mat34::IDENTITY;
        (0..3).for_each(|k| ten.m[k][k] = 10.0);
        for scales in [(1.0, 1.0), (1.0, 0.22), (0.7, 0.22), (2.0, 3.0)] {
            let l = auto(a.clone(), &ten).0;
            let last = l[1].start(scales);
            let levels: Vec<_> = l.iter().map(as_level).collect();
            let lods = Lods::Auto(Vec::leak(levels));
            let mut drawn = Vec::new();
            for k in 0..4000 {
                let d = k as f32 * 0.0005 * last;
                let (pick, level) = lods.pick_from(None, d * d, scales.0, scales.1, None);
                let imp = matches!(pick, LodPick::Impostor(_));
                assert!(!imp || d >= last, "{scales:?}: at {d} m, before {last}");
                assert!(drawn.last().is_none_or(|b| *b <= level));
                drawn.push(level);
            }
        }
    }

    fn as_level(l: &LodItem) -> (trino_core::LodLevel, f32) {
        let level = match &l.draw {
            LodDraw::Model(id, _) => trino_core::LodLevel::model(l.distance, Some(*id)),
            LodDraw::Impostor(_, i) => trino_core::LodLevel::impostor(l.distance, *i),
            LodDraw::Cull => trino_core::LodLevel::model(l.distance, None),
        };
        (level, l.reach)
    }

    /// The editor and the scene player step a chain as the games' nodes do.
    #[test]
    fn an_item_steps_as_a_node_does() {
        let a = AutoLod {
            cull: Some(90.0),
            impostor: Some("impostors/hut".into()),
            ..PLAIN
        };
        let mut lib = lib();
        let mut scene = crate::Scene::new("t");
        scene
            .entities
            .push(crate::Entity::new("hut").with_model(crate::ModelComponent::new("models/hut")));
        let mut item = crate::resolve(&scene, &lib, 0.0).items.remove(0);
        item.lod = auto(a, &item.matrix).0;
        let levels: Vec<_> = item.lod.iter().map(as_level).collect();
        let lods = Lods::Auto(Vec::leak(levels));
        let base = Some(ModelId(trino_core::asset_id("models/hut")));
        let (mut ours, mut theirs) = (LodState::NEW, LodState::NEW);
        let mut changed = 0;
        for k in 0..2000u32 {
            // Out and back, with a breath on it.
            let t = k as f32 / 1000.0;
            let out = if t < 1.0 { t } else { 2.0 - t };
            let d = 2.0 + 120.0 * out + 0.3 * (k as f32 * 0.9).sin();
            let (eye, scales) = (Vec3::new(0.0, 0.0, d), (1.2, 0.8));
            let now = item.lod_step(Some((&mut ours, 0.016)), eye, scales, true);
            let node = theirs.step(&lods, base, d * d, scales, 0.016, true);
            assert_eq!((now.pick, now.level, now.from), node, "at {d}");
            assert_eq!(
                item.lod_in(eye, scales),
                lods.pick_from(base, d * d, 1.2, 0.8, None).0
            );
            changed += (now.from.is_some_and(|f| f.amount == 0)) as u32;
        }
        assert_eq!(changed, 8, "each of four borders, out and back");
        lib.model_lods.clear();
    }
}
