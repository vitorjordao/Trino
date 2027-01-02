//! Flatten a scene + library into what gets drawn: world matrices, resolved
//! materials, expanded prefab instances. The editor viewport renders this
//! list every frame; [`crate::codegen`] bakes it into game code.

use std::collections::HashSet;

use trino_core::physics::{Aabb, Collider, Shape};
use trino_core::{
    AnimRef, ClipId, MAX_CELLS, Mat34, ModelId, ModelParams, NO_CELL, ShadowPlane, SpriteId, Vec3,
    VisFlags, VisVolume,
};

use crate::art::{ArtItem, DecalOn, LodChain, MergeDef};
use crate::lod::{LodDraw, LodItem, auto_levels};
use crate::prefab::Around;
use crate::{Entity, Library, ModelComponent, Scene, Target, Variant};

/// Prefab nesting deeper than this is treated as a cycle.
pub const MAX_PREFAB_DEPTH: usize = 16;

/// One flattened entity.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawItem {
    /// Path of the **scene** entity this item belongs to (for prefab parts:
    /// the instance entity) — what clicking it selects.
    pub owner: Vec<usize>,
    /// Name path from the scene root (`house/door`, prefab parts included).
    pub name: String,
    pub tags: Vec<String>,
    pub matrix: Mat34,
    pub model: Option<(ModelId, String)>,
    pub params: ModelParams,
    /// Material logical path, when the entity uses one.
    pub material: Option<String>,
    pub sprite: Option<SpriteDraw>,
    /// Collision shape (local to `matrix`), `Auto` already resolved.
    pub collider: Option<Collider>,
    /// LOD levels for the resolved platform, sorted by distance.
    pub lod: Vec<LodItem>,
    /// Positional looping sound.
    pub sound: Option<trino_core::SoundSource>,
    /// Interior cell index ([`trino_core::NO_CELL`] = outside every cell).
    pub cell: u8,
    /// Cell or portal volume (world half extents; cell indices resolved).
    pub vis: Option<VisVolume>,
    /// The top of its box, when shadows land on it (`shadow(receive:
    /// true)`, ADR 0025).
    pub receiver: Option<ShadowPlane>,
    /// Its halo (`glow`, issue #64): the consoles' bloom.
    pub glow: Option<trino_core::Glow>,
    /// Its light in its own space (`light`, issue #176).
    pub light: Option<trino_core::SceneLight>,
    /// Its particle effect (`particles`, issue #339).
    pub particles: Option<crate::ParticlesComponent>,
    /// The camera it is (`camera`, issue #339), at `matrix`.
    pub camera: Option<trino_core::SceneCamera>,
    /// Its character body (`character`, issue #66).
    pub character: Option<trino_core::physics::Character>,
    /// The animation graph it plays (`anim_graph`, issue #65): a player
    /// keeps its instance and sets `params.anim` every frame.
    pub anim_graph: Option<crate::AnimGraphComponent>,
    /// True for parts that come from a prefab (not editable in place).
    pub from_prefab: bool,
    /// Its model's semantic slots (issue #96): `asset_id` of each
    /// `palettes.ron` name, 0 = none; `params.palette` holds their base
    /// colors. `trino_core::scene::semantic_params` swaps them per mode.
    pub semantic: [u32; 4],
    /// The names behind [`Self::semantic`] (the editor's Inspector and
    /// simulation).
    pub semantic_names: [Option<String>; 4],
    /// Its high-contrast outline (`outline`, issue #96): the model's
    /// bounding sphere in its own space unless a radius was authored.
    pub outline: Option<trino_core::scene::NodeOutline>,
    /// Its typed game data (`props`, issue #174), entity references made
    /// absolute name paths (`./x` expanded inside a prefab); the baked
    /// version is in [`Resolved::props`].
    pub props: Option<crate::PropsComponent>,
    /// The blocks after `props`, when it has several (issue #325): all of
    /// them are [`DrawItem::blocks`].
    pub more_props: Vec<crate::PropsComponent>,
    /// One surface per submesh of its model (`materials`, issue #177): empty
    /// for the usual single-surface model. Only the model's own draw uses
    /// them, and that of a level the bake made of it (another model as a LOD
    /// level draws with `params`).
    pub surfaces: Vec<trino_core::SubmeshSurface>,
    /// The stylized liquid its model is (a material's `liquid`, ADR 0073),
    /// on the platforms that draw liquids; `params` is its plain form. Then
    /// `surfaces` is empty.
    pub liquid: Option<trino_core::LiquidSurface>,
    /// The stylized toon surface its model carries (a material's `ramp` and/or
    /// `outline`, ADR 0115), on PC and Web; `None` on consoles.
    pub toon: Option<trino_core::ToonSurface>,
    /// The maps and layers its whole model is drawn with (a material's `maps`
    /// and `layers`, ADR 0121), on the PC and the Web. With one material per
    /// submesh they are in [`sets`](Self::sets).
    pub surface: Option<trino_core::Surface>,
    /// The same of each of [`surfaces`](Self::surfaces), by place; empty when
    /// none has any. The detail layer stays in `surfaces`.
    pub sets: Vec<Option<trino_core::Surface>>,
    /// Whole-model alpha cutoff (`0..=255`, ADR 0085 §6), on the PC and the
    /// Web (`Caps::draw_modes`); `None` on the consoles and when unset.
    pub alpha_cutoff: Option<u8>,
    /// What it says about how it is built (issue #381): `None` for an entity
    /// with none of those fields, its own or inherited.
    pub art: Option<Box<crate::art::ArtItem>>,
}

impl DrawItem {
    /// Its blocks of props in order, one or several.
    pub fn blocks(&self) -> impl Iterator<Item = &crate::PropsComponent> + Clone {
        self.props.iter().chain(&self.more_props)
    }

    /// [`blocks`](Self::blocks), each with where a message about it is:
    /// `post`, or `post [trigger #2]` when the entity has several.
    pub fn blocks_at(&self) -> impl Iterator<Item = (String, &crate::PropsComponent)> {
        let many = !self.more_props.is_empty();
        crate::props::numbered(self.blocks())
            .map(move |(nth, p)| (crate::props::at_block(&self.name, many, &p.kind, nth), p))
    }

    /// Does the item change as time goes, with nothing edited: a clip playing,
    /// water, a liquid?
    pub fn moves(&self) -> bool {
        self.params.anim.is_some() || self.params.water.is_some() || self.liquid.is_some()
    }

    /// Its surface as the player's accessibility settings see it (issue
    /// #96): the semantic slots in their color-vision mode.
    pub fn params_for(&self, access: &trino_core::scene::NodeAccess) -> ModelParams {
        trino_core::scene::semantic_params(&self.params, &self.semantic, access.data, access.cvd)
    }

    /// Draw its model `model` (the LOD pick) at `matrix` as `access` sees
    /// it: in high contrast its outline's ring first, then the model with
    /// `params` (from [`Self::params_for`], plus a pose). What
    /// `trino_core::scene::draw_nodes_with` does for an exported node.
    pub fn draw_with(
        &self,
        r: &mut dyn trino_core::Renderer,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        access: &trino_core::scene::NodeAccess,
    ) {
        let tag = self.lod_tag(trino_core::LodPick::Model(model));
        self.draw_tagged(r, model, matrix, params, access, tag);
    }

    /// [`draw_with`](Self::draw_with) for who knows which level `model` is.
    pub(crate) fn draw_tagged(
        &self,
        r: &mut dyn trino_core::Renderer,
        model: ModelId,
        matrix: &Mat34,
        given: &ModelParams,
        access: &trino_core::scene::NodeAccess,
        tag: trino_core::LodTag,
    ) {
        let params = given;
        if access.high_contrast
            && let (Some(camera), Some(o)) = (access.camera, &self.outline)
        {
            let material = trino_core::Material::VertexLit;
            o.at(matrix)
                .draw_posed(r, camera, model, matrix, material, params.anim);
        }
        let liquid = self.liquid.map(|l| l.over(r, params));
        let toon = if liquid.is_none() {
            self.toon.map(|t| t.over(r, params))
        } else {
            None
        };
        let maps = self.surface.map(|s| s.over(r, params));
        let params = liquid.as_ref().or(toon.as_ref()).or(maps.as_ref());
        let params = params.unwrap_or(given);
        if let Some(c) = self.alpha_cutoff {
            r.set_alpha_cutoff(Some(trino_core::surface::alpha_cutoff_f32(c)));
        }
        r.set_draw_lod(tag);
        match &self.model {
            Some(_) if self.is_own(model) && !self.surfaces.is_empty() => {
                let material = trino_core::Material::VertexLit;
                let named = self.named_surfaces(r);
                let surfaces = named.as_ref().unwrap_or(&self.surfaces);
                r.draw_model_submeshes(model, matrix, material, params, surfaces);
            }
            _ => r.draw_model_matrix(model, matrix, trino_core::Material::VertexLit, params),
        }
        if self.alpha_cutoff.is_some() {
            r.set_alpha_cutoff(None);
        }
        r.set_draw_lod(trino_core::LodTag::BASE);
    }

    /// Which level `pick` is of this item, for the `lod` view, told by what
    /// it draws: of two levels that share a mesh, the nearer one.
    pub fn lod_tag(&self, pick: trino_core::LodPick) -> trino_core::LodTag {
        let own = self.model.as_ref().map(|(id, _)| *id);
        if pick.model().is_some() && pick.model() == own {
            return trino_core::LodTag::BASE;
        }
        let level = self.lod.iter().position(|l| l.draw.pick() == pick);
        trino_core::LodTag {
            level: level.map_or(0, |i| i as u8 + 1),
            impostor: matches!(pick, trino_core::LodPick::Impostor(_)),
        }
    }

    /// [`surfaces`](Self::surfaces) with the ids `r` gives their maps and
    /// layers, `None` when none has any.
    fn named_surfaces(
        &self,
        r: &mut dyn trino_core::Renderer,
    ) -> Option<Vec<trino_core::SubmeshSurface>> {
        if self.sets.iter().all(Option::is_none) {
            return None;
        }
        let mut out = self.surfaces.clone();
        for (s, set) in out.iter_mut().zip(&self.sets) {
            if let Some(set) = set {
                s.layers = r.surface(set);
            }
        }
        Some(out)
    }

    /// Whether its material, whole or a submesh's, blends layers by the
    /// mesh's colors (`vertex_weights`): those colors are no look, so a painted
    /// mask recolors nothing there on the PC and the Web.
    pub fn colors_weigh_layers(&self) -> bool {
        let weighs = |s: &Option<trino_core::Surface>| {
            (s.as_ref().and_then(|s| s.layers.as_ref())).is_some_and(|l| l.vertex_weights)
        };
        weighs(&self.surface) || self.sets.iter().any(weighs)
    }

    /// A doorway's `stand_in` model: the game draws it while the door is
    /// covered, not with the scene.
    pub fn stand_in(&self) -> bool {
        self.vis
            .is_some_and(|v| !v.is_cell() && v.flags().has(trino_core::VisFlags::STAND_IN))
    }

    /// Whether this item becomes a game-side `SceneNode` (codegen, TSCN):
    /// 2D-only sprites stay in the editor.
    pub fn exported(&self) -> bool {
        self.sprite.is_none()
            || self.model.is_some()
            || self.vis.is_some()
            || self.glow.is_some()
            || self.light.is_some()
            || self.particles.is_some()
            || self.camera.is_some()
            || self.props.is_some()
    }
}

/// A sprite in screen space (2D accumulation of the entity chain).
#[derive(Clone, Debug, PartialEq)]
pub struct SpriteDraw {
    pub id: SpriteId,
    pub path: String,
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    /// Radians.
    pub rotation: f32,
    pub tint: [u8; 4],
    pub flip_x: bool,
    pub flip_y: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    pub items: Vec<DrawItem>,
    /// Missing prefabs/materials, cycles, stale overrides — never fatal.
    pub warnings: Vec<String>,
    /// Said and refusing nothing: the file does something, maybe not what was
    /// meant (a portal's cell name that fits two cells). `scene check` and the
    /// editor show them as warnings; no bake stops at one.
    pub notes: Vec<String>,
    /// Whose each of [`notes`](Self::notes) is, as [`Resolved::noted`] gives it.
    noted: Vec<Vec<usize>>,
    /// Whose each of [`warnings`](Self::warnings) is, in the same order: the
    /// entity's index path (a prefab part's is its instance's), empty for
    /// one that is the scene's. Ask with [`Resolved::warned`].
    warned: Vec<Vec<usize>>,
    /// How many of them come from the entities one by one, in the order of the
    /// tree, and how many with those of the portals, which come next. The rest
    /// are of what props refer to, and of the light.
    stages: [usize; 2],
    /// Per cell, in cell order: the asset groups its contents come from
    /// (`cell(groups: …)`, issue #56; empty for most).
    pub cell_groups: Vec<Vec<String>>,
    /// What each cell changes of the environment, in cell order.
    pub cell_envs: Vec<Option<trino_core::CellEnv>>,
    /// The doors: the portals that say `open: false`, `stand_in`, `preload`
    /// or `limit`. `item` is the index in `items`.
    pub doors: Vec<trino_core::DoorDef>,
    /// The scene's shadows (`environment.shadows`, `None` when off).
    pub shadows: Option<trino_core::ShadowSettings>,
    /// The scene's stereo 3D (`environment.stereo`, `None` when off).
    pub stereo: Option<trino_core::StereoSettings>,
    /// The scene's post-processing (`environment.post`, `None` when off;
    /// issue #64).
    pub post: Option<trino_core::PostSettings>,
    /// Whether the scene is lit in linear light
    /// (`environment.linear_light`), which its lights' shadows need.
    pub linear_light: bool,
    /// The props of the nodes that have any, references resolved to node
    /// indices (the index among the exported items: `BakedScene::node(i)`,
    /// the exported `NODES[i]`), ascending by node. What the TSCN's props
    /// section and the exported code carry (`crate::props::write_section`).
    /// A reference that is an error (see [`Resolved::props_errors`]) is
    /// unset here, element by element: the field keeps its type and a list
    /// its length.
    pub props: Vec<crate::NodeProps>,
    /// The props problems among [`Resolved::warnings`] (each is in both):
    /// broken, ambiguous or misplaced references, wrong types, bad values,
    /// refused overrides. `scene check`, the bake and `scene export` all
    /// refuse a scene that has any, on the platform it has them on.
    pub props_errors: Vec<String>,
    /// A run follows the ground (issue #370): what is the ground places it.
    pub follows_ground: bool,
}

impl Resolved {
    /// Whether `item` is a door's leaf or part of one.
    pub fn of_a_leaf(&self, item: &DrawItem) -> bool {
        let leaf = |i: &DrawItem| i.tags.iter().any(|t| t.starts_with("leaf:"));
        let holds = |i: &DrawItem| {
            let rest = item.name.strip_prefix(i.name.as_str());
            rest.is_some_and(|r| r.starts_with('/'))
        };
        leaf(item) || self.items.iter().any(|i| leaf(i) && holds(i))
    }

    /// The entity warning `i` is about: its index path, `None` when it is
    /// the scene's own.
    pub fn warned(&self, i: usize) -> Option<&[usize]> {
        self.warned
            .get(i)
            .map(Vec::as_slice)
            .filter(|p| !p.is_empty())
    }

    /// The entity note `i` is about: its index path.
    pub fn noted(&self, i: usize) -> Option<&[usize]> {
        self.noted
            .get(i)
            .map(Vec::as_slice)
            .filter(|p| !p.is_empty())
    }

    /// The warnings nobody has yet are `path`'s.
    fn warn_of(&mut self, path: &[usize]) {
        if self.warned.len() < self.warnings.len() {
            self.warned.resize(self.warnings.len(), path.to_vec());
        }
    }
}

impl Resolved {
    /// A copy of all but the items.
    pub fn but_items(&self) -> Resolved {
        Resolved {
            items: Vec::new(),
            warnings: self.warnings.clone(),
            warned: self.warned.clone(),
            notes: self.notes.clone(),
            noted: self.noted.clone(),
            stages: self.stages,
            cell_groups: self.cell_groups.clone(),
            cell_envs: self.cell_envs.clone(),
            doors: self.doors.clone(),
            shadows: self.shadows,
            stereo: self.stereo,
            post: self.post,
            linear_light: self.linear_light,
            props: self.props.clone(),
            props_errors: self.props_errors.clone(),
            follows_ground: self.follows_ground,
        }
    }

    /// Have the scene's settings `from` has: all that does not come from an
    /// entity.
    pub fn take_settings(&mut self, from: &Resolved) {
        // A new field does not compile until it is on one side or the other.
        let Resolved {
            items: _,
            warnings: _,
            warned: _,
            notes: _,
            noted: _,
            stages: _,
            cell_groups: _,
            cell_envs: _,
            doors: _,
            shadows,
            stereo,
            post,
            linear_light,
            props: _,
            props_errors: _,
            follows_ground: _,
        } = from;
        self.shadows = *shadows;
        self.stereo = *stereo;
        self.post = *post;
        self.linear_light = *linear_light;
    }

    /// The items of the entity at `path` and of all it holds: none when it is
    /// hidden. (Items are in the order of the tree.)
    pub fn under(&self, path: &[usize]) -> std::ops::Range<usize> {
        self.under_from(0, path)
    }

    /// [`under`](Self::under), looked for from the item `from` on, which must
    /// not come after it: quick when it is close, whatever the scene has.
    pub fn under_from(&self, from: usize, path: &[usize]) -> std::ops::Range<usize> {
        // How many of `items` come before the first that is not `before`.
        fn run(items: &[DrawItem], before: impl Fn(&DrawItem) -> bool) -> usize {
            let mut far = 1;
            while far < items.len() && before(&items[far]) {
                far *= 2;
            }
            items[..far.min(items.len())].partition_point(before)
        }
        let start = from + run(&self.items[from..], |i| i.owner.as_slice() < path);
        start..start + run(&self.items[start..], |i| i.owner.starts_with(path))
    }

    /// Name every surface its items draw with to `r` ([`Renderer::surface`]),
    /// before a warm-up: a renderer plans the pipelines of the kinds it has
    /// seen (a parallax, a ground of layers).
    ///
    /// [`Renderer::surface`]: trino_core::Renderer::surface
    pub fn name_surfaces(&self, r: &mut dyn trino_core::Renderer) {
        for item in &self.items {
            for set in item.surface.iter().chain(item.sets.iter().flatten()) {
                r.surface(set);
            }
        }
    }

    /// The surfaces blob and planar shadows land on
    /// (`Renderer::set_shadow_receivers`), in scene order.
    pub fn receivers(&self) -> Vec<ShadowPlane> {
        self.items.iter().filter_map(|i| i.receiver).collect()
    }

    /// The scene's cells and portals (see `trino_core::vis`).
    pub fn cells(&self) -> trino_core::Cells<256> {
        let mut cells = trino_core::Cells::from_placed(self.items.iter().filter_map(|i| {
            let at = i.matrix.transform_point(Vec3::ZERO);
            i.vis.map(|v| (at, trino_core::vis::turn_of(&i.matrix), v))
        }));
        for d in &self.doors {
            cells.set_preload(d.portal, d.preload);
        }
        cells
    }

    /// The environment a camera at `eye` is in: `scene`'s
    /// ([`Environment::cell_env`](crate::Environment::cell_env)) but for what
    /// its cell says, blended over `blend` metres of an open doorway.
    pub fn env_at(
        &self,
        scene: &trino_core::CellEnv,
        eye: Vec3,
        blend: f32,
    ) -> trino_core::CellEnv {
        if self.cell_envs.iter().all(Option::is_none) {
            return *scene;
        }
        self.env_in(&self.cells(), scene, eye, blend)
    }

    /// [`env_at`](Self::env_at) with the doors as `cells` has them.
    pub fn env_in(
        &self,
        cells: &trino_core::Cells<256>,
        scene: &trino_core::CellEnv,
        eye: Vec3,
        blend: f32,
    ) -> trino_core::CellEnv {
        if self.cell_envs.iter().all(Option::is_none) {
            return *scene;
        }
        let of = |c: u8| {
            self.cell_envs
                .get(usize::from(c))
                .copied()
                .flatten()
                .unwrap_or(*scene)
        };
        match cells.crossing(eye, blend) {
            Some((a, b, t)) => trino_core::vis::blend_env(&of(a), &of(b), t),
            None => cells.cell_of(eye).map_or(*scene, of),
        }
    }

    /// Visibility mask from `camera` on a `screen`-sized view — what the
    /// game computes with `Cells::visible` (all set without cells).
    pub fn visible_cells(&self, camera: &trino_core::Camera3, screen: trino_core::Vec2) -> u64 {
        if !self.items.iter().any(|i| i.vis.is_some()) {
            return u64::MAX;
        }
        self.cells().visible(camera, screen)
    }

    /// The exterior's cell (issue #377), if the scene has one.
    pub fn exterior_cell(&self) -> Option<u8> {
        let exterior = |v: VisVolume| v.flags().0 & VisFlags::EXTERIOR != 0;
        let found = self.items.iter().find(|i| i.vis.is_some_and(exterior));
        found.map(|i| i.cell)
    }

    /// Whether the scene's plants (issue #374) are drawn with the cells of
    /// `visible` ([`visible_cells`](Self::visible_cells)): they grow outdoors
    /// alone, so they are the exterior's.
    pub fn plants_seen(&self, visible: u64) -> bool {
        trino_core::vis::in_view(self.exterior_cell().unwrap_or(NO_CELL), visible)
    }

    /// Which of the [`doors`](Self::doors) `item` is a leaf of: its entity
    /// is tagged `leaf:<the portal's name>`, and the nearest portal of that
    /// name is its door. The engine moves no leaf (a game swings or hides
    /// it); the tools hide it while they show its door open.
    pub fn leaf_of(&self, item: &DrawItem) -> Option<usize> {
        let at = item.matrix.transform_point(Vec3::ZERO);
        let mut best: Option<(f32, usize)> = None;
        for want in item.tags.iter().filter_map(|t| t.strip_prefix("leaf:")) {
            for (d, door) in self.doors.iter().enumerate() {
                let portal = &self.items[door.item as usize];
                if portal.name.rsplit('/').next() != Some(want) {
                    continue;
                }
                let to = portal.matrix.transform_point(Vec3::ZERO) - at;
                let far = to.dot(to);
                if best.is_none_or(|(b, _)| far < b) {
                    best = Some((far, d));
                }
            }
        }
        best.map(|(_, d)| d)
    }

    /// The streamer for the cells' groups (see `trino_core::CellGroups`):
    /// what a game keeps a frame at a time with
    /// [`CellGroups::stream`](trino_core::CellGroups::stream). Groups past
    /// `G` are left out with a warning in `warnings`' style.
    pub fn cell_streamer<const G: usize>(
        &self,
        linger: u16,
    ) -> (trino_core::CellGroups<G>, Vec<String>) {
        let mut s = trino_core::CellGroups::new(linger);
        let mut dropped = Vec::new();
        for (cell, groups) in self.cell_groups.iter().enumerate() {
            for g in groups {
                if !s.add(cell as u8, trino_core::GroupId::from_name(g)) {
                    dropped.push(format!(
                        "cell {cell}: group `{g}` past {G} groups — not streamed"
                    ));
                }
            }
        }
        (s, dropped)
    }
}

/// A cell met on the way through the scene.
struct CellAt {
    /// Its name path.
    name: String,
    /// The prefab instances it is in ([`Ctx::within`]).
    within: Vec<u32>,
}

/// A portal waiting for its cells.
struct PortalAt {
    /// Its item.
    item: usize,
    /// The names of the cells it joins.
    ends: [String; 2],
    /// The prefab instances it is in ([`Ctx::within`]).
    within: Vec<u32>,
    /// What a door says: its preload and limit.
    door: Option<(f32, f32)>,
}

struct Ctx<'a> {
    lib: &'a Library,
    target: Target,
    time: f32,
    out: Resolved,
    /// The prefabs being expanded.
    around: Around,
    /// Cell the entities being visited belong to.
    cell: u8,
    /// A platform's variant hides what is being visited: its colliders and
    /// characters stay, nothing else does.
    unseen: bool,
    /// What the entities being visited inherit (issue #381).
    art: Inherited,
    /// Where `out.items` begins in the scene's list ([`resolve_part`]).
    base: usize,
    /// The cells so far, in index order.
    cells: Vec<CellAt>,
    /// The exterior's cell.
    exterior: Option<u8>,
    /// The scene's environment, what a cell's leaves out is taken from.
    environment: trino_core::CellEnv,
    /// Portals waiting for cell names.
    portals: Vec<PortalAt>,
    /// The prefab instances the entities being visited are in, outermost
    /// first: one number for each instance of the scene, whatever its name.
    within: Vec<u32>,
    /// How many instances were entered.
    instances: u32,
    /// Name path of the prefab instance's root the entities being visited
    /// belong to (what `./x` in a prop reference is relative to).
    scope: Option<String>,
    /// The names of the roots that are left out ([`resolve_without_into`]).
    away: Vec<String>,
    /// What runs that follow the ground stand on (issue #370); `None` until
    /// the items that are the ground are known.
    ground: Option<crate::kit::scene::Ground>,
    /// A run asked for the ground.
    wants_ground: bool,
    /// The props problems so far and whose each is.
    said: HashSet<(Vec<usize>, String)>,
}

impl Ctx<'_> {
    /// A props problem of the scene's entity at `owner`: a warning every tool
    /// shows, and an error for the ones that write the scene out
    /// ([`Resolved::props_errors`]). Once for each entity, whatever the names:
    /// two of one name may be in two files of a level. With no `owner`, once
    /// in the scene (what is wrong with a prefab, however many instances).
    fn props_problem(&mut self, owner: &[usize], message: String) {
        if self.said.insert((owner.to_vec(), message.clone())) {
            self.out.warnings.push(message.clone());
            self.out.props_errors.push(message);
        }
    }
}

impl<'a> Ctx<'a> {
    fn new(lib: &'a Library, time: f32, target: Target) -> Ctx<'a> {
        Ctx {
            lib,
            target,
            time,
            out: Resolved::default(),
            around: Around::default(),
            cell: NO_CELL,
            unseen: false,
            art: Inherited::default(),
            base: 0,
            cells: Vec::new(),
            exterior: None,
            environment: crate::Environment::default().cell_env(),
            portals: Vec::new(),
            within: Vec::new(),
            instances: 0,
            scope: None,
            away: Vec::new(),
            ground: None,
            wants_ground: false,
            said: HashSet::new(),
        }
    }
}

/// What an entity hands down to what is under it.
#[derive(Clone, Copy, Default)]
struct Inherited {
    /// `static`.
    fixed: bool,
    /// Under a door's leaf, or one.
    leaf: bool,
    merge: MergeDef,
    /// Item index of the proxy's root above.
    proxy_root: Option<u32>,
    /// Item index of the run entity whose pieces these are.
    run: Option<u32>,
    /// What the kit of the run above hides between two pieces, meters.
    hide: Option<f32>,
}

impl Inherited {
    /// With what `e`, drawn with `variant`, says of it. A door's leaf (a
    /// `leaf:<portal>` tag) moves with its door, and what it holds with it:
    /// none of it is `static`, whatever it or the house above says.
    fn with(mut self, e: &Entity, variant: Option<&Variant>) -> Inherited {
        self.leaf |= e.tags.iter().any(|t| t.starts_with("leaf:"));
        self.fixed = !self.leaf && e.fixed.unwrap_or(self.fixed);
        self.merge = variant
            .and_then(|v| v.merge)
            .or(e.merge)
            .unwrap_or(self.merge);
        self
    }
}

/// The item's [`ArtItem`], and what is wrong with the entity's fields, said
/// where it stands. `ctx.art` already holds what the entity hands down.
/// (`whole` is the entity as its file has it, `e` what this platform takes.)
fn art_of(
    ctx: &mut Ctx,
    whole: &Entity,
    e: &Entity,
    name: &str,
    variant: Option<&Variant>,
    above: Inherited,
) -> Option<Box<ArtItem>> {
    let mut problems = crate::art::problems_at(whole, ctx.lib, name);
    let Inherited { fixed, merge, .. } = ctx.art;
    // (Its own `static: true` is checked with its other fields.)
    if fixed && e.fixed.is_none() {
        let moving = crate::art::moving(e).into_iter();
        problems.extend(moving.map(|what| format!("{name}: `static` (inherited) with {what}")));
    }
    if e.proxy.is_some() {
        if !fixed && e.fixed.is_none() {
            problems.push(format!("{name}: `proxy` on an entity that is not `static`"));
        }
        if above.proxy_root.is_some() {
            problems.push(format!("{name}: `proxy` inside another proxy"));
        }
    }
    // (The exterior's cell is outdoors: plants belong there.)
    if e.foliage.is_some() && ctx.cell != NO_CELL && ctx.exterior != Some(ctx.cell) {
        problems.push(format!("{name}: `foliage` under an interior cell"));
    }
    ctx.out.warnings.extend(problems);

    let proxy = e
        .proxy
        .clone()
        .filter(|_| variant.and_then(|v| v.proxy) != Some(false));
    if proxy.is_some() && above.proxy_root.is_none() {
        ctx.art.proxy_root = Some((ctx.base + ctx.out.items.len()) as u32);
    }
    let decal = e
        .decal
        .clone()
        .filter(|_| variant.and_then(|v| v.decal) != Some(DecalOn::Off));
    let masks = variant.and_then(|v| v.masks) != Some(false);
    let density = variant.and_then(|v| v.foliage).unwrap_or(1.0);
    let foliage = e.foliage.clone().filter(|_| density > 0.0).map(|mut f| {
        f.density *= density;
        f
    });
    let art = ArtItem {
        fixed,
        merge,
        burn: decal.is_some() && variant.and_then(|v| v.decal) == Some(DecalOn::Burn),
        decal,
        paint: e.paint.clone().filter(|_| masks),
        auto_masks: if masks {
            e.auto_masks.clone()
        } else {
            Vec::new()
        },
        foliage,
        proxy,
        proxy_root: ctx.art.proxy_root,
        room: match &e.vis {
            Some(crate::VisComponent::Cell { size, .. }) => ctx.art.proxy_root.map(|_| *size),
            _ => None,
        },
        run: ctx.art.run,
        kit: e.kit.clone(),
    };
    (art != ArtItem::default()).then(|| Box::new(art))
}

#[derive(Clone, Copy)]
struct Parent2D {
    pos: [f32; 2],
    scale: [f32; 2],
    rot: f32,
}

impl Parent2D {
    const ROOT: Parent2D = Parent2D {
        pos: [0.0; 2],
        scale: [1.0; 2],
        rot: 0.0,
    };

    /// `t` under this parent.
    fn place(&self, t: &crate::Transform) -> Parent2D {
        Parent2D {
            pos: [
                self.pos[0] + t.pos[0] * self.scale[0],
                self.pos[1] + t.pos[1] * self.scale[1],
            ],
            scale: [self.scale[0] * t.scale[0], self.scale[1] * t.scale[1]],
            rot: self.rot + t.rot[2].to_radians(),
        }
    }
}

/// Resolve `scene` for the PC at animation time `time` (seconds; clips
/// play at `time * speed`).
pub fn resolve(scene: &Scene, lib: &Library, time: f32) -> Resolved {
    resolve_for(scene, lib, time, Target::Pc)
}

/// [`resolve`] for one platform: every entity's variant for `target`
/// (`platforms`) is applied — another model, material or scale, hidden, or
/// dropped with its subtree.
pub fn resolve_for(scene: &Scene, lib: &Library, time: f32, target: Target) -> Resolved {
    let mut out = Resolved::default();
    resolve_into(&mut out, scene, lib, time, target);
    out
}

/// [`resolve_for`] into what `out` was, whatever it was: a large scene's
/// items are megabytes, and their room is used again.
pub fn resolve_into(out: &mut Resolved, scene: &Scene, lib: &Library, time: f32, target: Target) {
    resolve_without_into(out, scene, lib, time, target, &[]);
}

/// [`resolve_into`] without the roots of the parts `away`, as
/// [`Entity::part`] numbers them: a level some of whose files an editor has
/// put away (issue #337). What names an entity of theirs is unset, and no
/// warning.
pub fn resolve_without_into(
    out: &mut Resolved,
    scene: &Scene,
    lib: &Library,
    time: f32,
    target: Target,
    away: &[u16],
) {
    let walk = |ctx: &mut Ctx, items: Vec<DrawItem>, away: &[u16]| {
        ctx.out = settings(scene);
        ctx.out.items = items;
        ctx.out.items.clear();
        for (i, e) in scene.entities.iter().enumerate() {
            if away.contains(&e.part) {
                ctx.away.push(e.name.clone());
                continue;
            }
            let root = Parent2D::ROOT;
            visit(ctx, e, &[i], &Mat34::IDENTITY, root, "", false);
        }
    };
    let fresh = || {
        let mut ctx = Ctx::new(lib, time, target);
        ctx.environment = scene.environment.cell_env();
        ctx
    };
    let mut ctx = fresh();
    walk(&mut ctx, std::mem::take(&mut out.items), away);
    // A run that follows the ground needs the ground, which is whatever the
    // items say it is: walk again with it.
    if ctx.wants_ground {
        let mut items = std::mem::take(&mut ctx.out.items);
        // The ground is the whole scene's, the parts put away too: putting a
        // file away moves no run of another.
        if !away.is_empty() {
            let mut all = fresh();
            walk(&mut all, items, &[]);
            items = std::mem::take(&mut all.out.items);
        }
        let ground = crate::kit::scene::ground_of(lib, &items);
        ctx = fresh();
        ctx.ground = Some(ground);
        walk(&mut ctx, items, away);
        ctx.out.follows_ground = true;
    }
    let alone = ctx.out.warnings.len();
    link_portals(&mut ctx);
    ctx.out.stages = [alone, ctx.out.warnings.len()];
    // With an exterior, what is in no cell is in it.
    if let Some(exterior) = ctx.exterior {
        for item in &mut ctx.out.items {
            if item.cell == NO_CELL {
                item.cell = exterior;
            }
        }
    }
    link_props(&mut ctx);
    static_referred(&mut ctx);
    if !ctx.out.linear_light
        && let Some(first) = ctx.out.items.iter().find(|i| i.casts())
    {
        ctx.out.warnings.push(format!(
            "{}: its light's shadow needs `environment.linear_light`, which is off",
            first.name
        ));
        let owner = first.owner.clone();
        ctx.out.warn_of(&owner);
    }
    *out = ctx.out;
}

/// A `static` model a prop refers to is refused (issue #378): what a game
/// looks up it moves or hides (a door's leaf), and merged geometry stays
/// where it was baked.
fn static_referred(ctx: &mut Ctx) {
    use crate::PropValue;
    fn walk(fields: &[crate::PropField<u32>], out: &mut Vec<u32>) {
        for f in fields {
            match &f.value {
                PropValue::Entity(n) => out.push(*n),
                PropValue::Entities(v) => out.extend_from_slice(v),
                PropValue::Struct(s) => walk(s, out),
                PropValue::Structs(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
    }
    let mut nodes = Vec::new();
    for p in &ctx.out.props {
        walk(&p.fields, &mut nodes);
    }
    nodes.sort_unstable();
    nodes.dedup();
    if nodes.is_empty() {
        return;
    }
    let found: Vec<(String, Vec<usize>)> = (ctx.out.items.iter())
        .filter(|i| i.exported())
        .enumerate()
        .filter(|(node, _)| nodes.binary_search(&(*node as u32)).is_ok())
        .map(|(_, item)| item)
        .filter(|i| i.model.is_some() && i.art.as_ref().is_some_and(|a| a.fixed))
        .map(|i| (i.name.clone(), i.owner.clone()))
        .collect();
    for (name, owner) in found {
        ctx.out.warnings.push(format!(
            "{name}: `static` with a prop that refers to it: what a game looks up it moves or hides, as a door's part"
        ));
        ctx.out.warn_of(&owner);
    }
}

/// What the scene's environment says, and nothing of its entities: nothing
/// else here reads it.
fn settings(scene: &Scene) -> Resolved {
    Resolved {
        shadows: scene.environment.core_shadows(),
        stereo: scene.environment.core_stereo(),
        post: scene.environment.core_post(),
        linear_light: scene.environment.core_linear_light().is_some(),
        ..Resolved::default()
    }
}

/// Bring `out`, what [`resolve_for`] gave, up to date after a change of the
/// scene's own fields (its environment, its groups) and of no entity (issue
/// #329). False, with `out` untouched, when it reaches the entities: whether
/// the light is linear, which a warning about one hangs on, or a cell with an
/// environment of its own, which takes what it leaves out from the scene's.
/// Then resolve it all.
pub fn resolve_environment(out: &mut Resolved, scene: &Scene) -> bool {
    let new = settings(scene);
    if new.linear_light != out.linear_light || out.cell_envs.iter().any(Option::is_some) {
        return false;
    }
    out.take_settings(&new);
    true
}

/// Bring `out`, what [`resolve_for`] gave with the same library, time and
/// target, up to date after a change inside the entity at `path` (it and
/// what it holds): only that part is resolved again (issue #329). Gives the
/// items it replaced, or `None`, with `out` untouched, when the change can
/// reach further (an entity more, less or renamed, props, cells and portals,
/// which lights cast, a warning that comes or goes). Then resolve it all.
pub fn resolve_part(
    out: &mut Resolved,
    scene: &Scene,
    lib: &Library,
    time: f32,
    target: Target,
    path: &[usize],
) -> Option<std::ops::Range<usize>> {
    let range = out.under(path);
    let first = out.items[range.clone()].first()?;
    // What its ancestors hand down.
    let (&at, above) = path.split_last()?;
    let mut list = &scene.entities;
    let (mut parent, mut p2, mut name) = (Mat34::IDENTITY, Parent2D::ROOT, String::new());
    let mut art = Inherited::default();
    let mut unseen = false;
    for &i in above {
        let e = list.get(i)?;
        p2 = p2.place(&e.transform);
        art = art.with(e, e.platforms.get(target));
        unseen |= !Variant::shows(e.platforms.get(target), e.visible);
        if !name.is_empty() {
            name.push('/');
        }
        name.push_str(&e.name);
        parent = parent.mul(&e.transform.matrix());
        if let Some(l) = e.loosen.filter(|_| e.run.is_none()) {
            let (seed, limits) = crate::kit::scene::loosening(lib, e, &name, &l, None);
            parent = crate::kit::loosen::loosen(&parent, seed, &limits);
        }
        list = &e.children;
    }
    let mut ctx = Ctx::new(lib, time, target);
    ctx.environment = scene.environment.cell_env();
    ctx.cell = first.cell;
    // (A proxy's root above is left unknown: its items then differ, and all
    // is resolved again.)
    ctx.art = art;
    ctx.unseen = unseen;
    ctx.base = range.start;
    ctx.out.items.reserve(range.len());
    visit(&mut ctx, list.get(at)?, path, &parent, p2, &name, false);
    // A run that follows the ground, here or elsewhere when this is ground.
    let ground =
        |i: &DrawItem| crate::kit::scene::is_ground(lib, &i.tags, i.collider.map(|c| c.layer));
    if ctx.wants_ground
        || (out.follows_ground
            && (out.items[range.clone()].iter().any(ground) || ctx.out.items.iter().any(ground)))
    {
        return None;
    }
    if !out.warns_the_same(path, &ctx) {
        return None;
    }
    // Nothing else but items: no list of the whole scene's (one a new kind of
    // component fills counts without being named here).
    let items = std::mem::take(&mut ctx.out.items);
    (ctx.out.warnings, ctx.out.warned) = Default::default();
    ctx.out.props_errors.clear();
    // A leaf of no door is said of the whole scene's doors.
    let doorless =
        |i: &DrawItem| i.tags.iter().any(|t| t.starts_with("leaf:")) && out.leaf_of(i).is_none();
    if items.iter().any(doorless) {
        return None;
    }
    let mut pairs = out.items[range.clone()].iter().zip(&items);
    if items.len() != range.len()
        || ctx.out != Resolved::default()
        || !pairs.all(|(a, b)| a.gives_way(b))
    {
        return None;
    }
    for (slot, item) in out.items[range.clone()].iter_mut().zip(items) {
        *slot = item;
    }
    Some(range)
}

impl Resolved {
    /// Does the entity at `path`, with what it holds, warn about the same
    /// things in `new`, which resolved it alone? (What is said of props and of
    /// the light hangs on what [`DrawItem::gives_way`] looks at. A portal with
    /// a warning is no volume of its item any more: nothing tells whether the
    /// entity still has it.)
    fn warns_the_same(&self, path: &[usize], new: &Ctx) -> bool {
        let [alone, portals] = self.stages;
        let mut portals = self.warned[alone..portals].iter();
        if portals.any(|w| w.starts_with(path)) {
            return false;
        }
        let all = &self.warned[..alone];
        let from = all.partition_point(|w| w.as_slice() < path);
        let len = all[from..].partition_point(|w| w.starts_with(path));
        let mut was = self.warnings[from..from + len].iter().peekable();
        for w in &new.out.warnings {
            if was.next_if(|x| *x == w).is_some() {
                continue;
            }
            // What is wrong with a prefab's props is said once, by the first
            // instance that shows it; the rest, by each entity that has it.
            let of_a_prefab = new.said.contains(&(Vec::new(), w.clone()));
            if !of_a_prefab || !self.warnings[..from].contains(w) {
                return false;
            }
        }
        was.next().is_none()
    }
}

impl DrawItem {
    /// Can `new` take this one's place with nothing else in the scene to
    /// resolve again?
    fn gives_way(&self, new: &DrawItem) -> bool {
        // First what something outside the item may be made from (names,
        // props, cells are), then what nothing is. A new field does not
        // compile until it is on one side or the other.
        let DrawItem {
            owner,
            name,
            cell,
            vis,
            from_prefab,
            props,
            more_props,
            art,
            tags: _,
            matrix: _,
            model: _,
            params: _,
            material: _,
            sprite: _,
            collider: _,
            lod: _,
            sound: _,
            receiver: _,
            glow: _,
            light: _,
            particles: _,
            camera: _,
            character: _,
            anim_graph: _,
            semantic: _,
            semantic_names: _,
            outline: _,
            surfaces: _,
            liquid: _,
            toon: _,
            surface: _,
            sets: _,
            alpha_cutoff: _,
        } = self;
        // (An item keeps its owner, so what is looked up by it stays. But:
        // one node more moves the numbers of those after it, the first
        // light that casts can have a warning, and a volume is linked to
        // others.)
        (owner, name, cell, from_prefab) == (&new.owner, &new.name, &new.cell, &new.from_prefab)
            && (props, more_props) == (&new.props, &new.more_props)
            // (`static`, `merge` and a proxy are inherited.)
            && art == &new.art
            && (vis, &new.vis) == (&None, &None)
            && self.exported() == new.exported()
            && self.casts() == new.casts()
    }

    /// Does its light throw shadows?
    fn casts(&self) -> bool {
        self.light.is_some_and(|l| l.shadow.strength > 0.0)
    }
}

/// Has it a collision, which a platform that only hides it keeps? Such an
/// entity is still there to be named ([`crate::clip::On`]).
pub(crate) fn is_solid(e: &Entity) -> bool {
    e.collider.is_some() || e.character.is_some()
}

/// What a platform that hides an entity keeps of it: its place, its
/// collision and what is under it, loosened and laid along a run as where it
/// is seen: a wall is in one place on every platform. The model stays for the
/// bounds of an `Auto` collider, and is not drawn.
fn collision_only(e: &Entity) -> Entity {
    let mut bare = Entity::new(e.name.as_str());
    bare.visible = e.visible;
    bare.tags = e.tags.clone();
    bare.transform = e.transform;
    bare.platforms = e.platforms.clone();
    bare.model = e.model.clone();
    bare.collider = e.collider.clone();
    bare.character = e.character.clone();
    bare.prefab = e.prefab.clone();
    bare.kit = e.kit.clone();
    bare.run = e.run.clone();
    bare.loosen = e.loosen;
    bare.fixed = e.fixed;
    bare.children = e.children.clone();
    bare
}

/// World half extents of a local box (`size` = full size) under `m`: the
/// axis-aligned box enclosing the transformed one.
fn world_half(m: &Mat34, size: [f32; 3]) -> Vec3 {
    let h = [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5];
    let row = |r: usize| (0..3).map(|c| m.m[r][c].abs() * h[c]).sum::<f32>();
    Vec3::new(row(0), row(1), row(2))
}

/// How a volume's box is turned.
enum Turn {
    /// Its world box is exact.
    None,
    /// About Y, by no multiple of 90°: these half extents, along its own axes.
    About(Vec3),
    /// Not about Y alone.
    Tilted,
}

/// The world box that encloses a volume of `size` under `m`, and how `m`
/// turns it.
fn volume_box(m: &Mat34, size: [f32; 3]) -> (Vec3, Turn) {
    const OFF: f32 = 1e-5;
    let column = |c: usize| Vec3::new(m.m[0][c], m.m[1][c], m.m[2][c]);
    let [x, y, z] = [0, 1, 2].map(column);
    let [lx, ly, lz] = [x, y, z].map(|v| v.dot(v).sqrt());
    let enclosing = world_half(m, size);
    // A box whose every axis lies along one of the world's is its own.
    let along = |v: Vec3, l: f32| [v.x, v.y, v.z].iter().filter(|c| c.abs() > OFF * l).count() <= 1;
    if along(x, lx) && along(y, ly) && along(z, lz) {
        return (enclosing, Turn::None);
    }
    let upright = y.y > 0.0
        && y.x.abs() <= OFF * ly
        && y.z.abs() <= OFF * ly
        && x.y.abs() <= OFF * lx
        && z.y.abs() <= OFF * lz
        && x.dot(z).abs() <= OFF * lx * lz;
    if !upright {
        return (enclosing, Turn::Tilted);
    }
    let local = Vec3::new(size[0] * 0.5 * lx, size[1] * 0.5 * ly, size[2] * 0.5 * lz);
    (enclosing, Turn::About(local))
}

/// Is `name` the path `full`, or its end?
pub(crate) fn name_matches(full: &str, name: &str) -> bool {
    full == name || full.ends_with(&format!("/{name}"))
}

/// The cells that `name` fits for a portal in the prefab instances `within`:
/// those of the innermost of its instances that has one, or else of the whole
/// scene, in the order of the tree (issue #360, ADR 0133). A portal takes the
/// first.
fn cells_named(cells: &[CellAt], within: &[u32], name: &str) -> Vec<usize> {
    let fits = |depth: usize| {
        let inside = &within[..depth];
        let all = cells.iter().enumerate();
        all.filter(|(_, c)| c.within.starts_with(inside) && name_matches(&c.name, name))
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    let levels = (0..=within.len()).rev().map(fits);
    levels
        .into_iter()
        .find(|f| !f.is_empty())
        .unwrap_or_default()
}

/// Resolve portal cell names to indices (cells may come after portals).
fn link_portals(ctx: &mut Ctx) {
    let portals = std::mem::take(&mut ctx.portals);
    // Of a door the bake cannot hold as written: said after the loop.
    let mut unfit = Vec::new();
    for portal in portals {
        let found = portal
            .ends
            .each_ref()
            .map(|n| cells_named(&ctx.cells, &portal.within, n));
        // A door's portal number is its place among the portals, which an
        // ignored one before it takes nothing from.
        let index = portal.door.map(|_| {
            let before = ctx.out.items[..portal.item].iter();
            before
                .filter(|i| i.vis.is_some_and(|v| !v.is_cell()))
                .count()
        });
        let item = &mut ctx.out.items[portal.item];
        let [Some(&ia), Some(&ib)] = found.each_ref().map(|f| f.first()) else {
            let missing = &portal.ends[usize::from(!found[0].is_empty())];
            item.vis = None;
            // (It may be in what is away.)
            if !ctx.away.is_empty() {
                continue;
            }
            ctx.out.warnings.push(format!(
                "{}: portal names unknown cell `{missing}` — portal ignored",
                item.name
            ));
            let owner = item.owner.clone();
            ctx.out.warn_of(&owner);
            continue;
        };
        if let Some(VisVolume::Portal { a, b, .. } | VisVolume::Opening { a, b, .. }) =
            &mut item.vis
        {
            (*a, *b) = (ia as u8, ib as u8);
        }
        if let (Some((preload, limit)), Some(index)) = (portal.door, index) {
            let mut said = Vec::new();
            for (what, value, max, unit) in [
                ("preload", preload, 63.75, "m"),
                ("limit", limit, 25.5, "s"),
            ] {
                if !(0.0..=max).contains(&value) {
                    let kept = value.clamp(0.0, max);
                    said.push(format!(
                        "{}: {what} {value} is outside 0 to {max} {unit} — it is baked as {kept}",
                        item.name
                    ));
                }
            }
            match u8::try_from(index) {
                Ok(number) => ctx.out.doors.push(trino_core::DoorDef {
                    item: portal.item as u32,
                    portal: number,
                    preload,
                    limit,
                }),
                Err(_) => said.push(format!(
                    "{}: portal {index} of the scene is past the 256 a door can name — it is \
                     no door",
                    item.name
                )),
            }
            unfit.extend(said.into_iter().map(|w| (w, item.owner.clone())));
        }
        for (name, found) in portal.ends.iter().zip(&found) {
            let joined = &ctx.cells[found[0]];
            // The whole path was written: there is no longer end of it.
            if joined.name == *name {
                continue;
            }
            let note = if found.len() > 1 {
                let all: Vec<String> = found
                    .iter()
                    .map(|&i| format!("`{}`", ctx.cells[i].name))
                    .collect();
                format!(
                    "{}: portal name `{name}` fits the cells {} — it joins `{}`; name one by a \
                     longer end of its path",
                    item.name,
                    all.join(", "),
                    joined.name
                )
            } else if !name.contains('/')
                && !portal.within.is_empty()
                && joined.within.iter().any(|w| !portal.within.contains(w))
            {
                // (Its own may have been taken out of this instance.)
                format!(
                    "{}: portal name `{name}` fits no cell of its own prefab instance — it \
                     joins `{}`, inside another one; name it by its path if that is meant",
                    item.name, joined.name
                )
            } else {
                continue;
            };
            ctx.out.notes.push(note);
            ctx.out.noted.push(item.owner.clone());
        }
    }
    for (warning, owner) in unfit {
        ctx.out.warnings.push(warning);
        ctx.out.warn_of(&owner);
    }
    // (A door may be in what is away.)
    if !ctx.away.is_empty() {
        return;
    }
    for i in 0..ctx.out.items.len() {
        let item = &ctx.out.items[i];
        let Some(tag) = item.tags.iter().find(|t| t.starts_with("leaf:")) else {
            continue;
        };
        if ctx.out.leaf_of(item).is_some() {
            continue;
        }
        let warning = format!(
            "{}: `{tag}` names no door — a portal that says `open: false`, `stand_in`, \
             `preload` or `limit`",
            item.name
        );
        let owner = item.owner.clone();
        ctx.out.warnings.push(warning);
        ctx.out.warn_of(&owner);
    }
}

/// The absolute name path a prop reference names (see [`crate::props`]):
/// `./x` is relative to the prefab instance's root, `""` stays unset.
pub(crate) fn absolute_ref(scope: Option<&str>, r: &str) -> Result<String, String> {
    match (r, scope) {
        (".", Some(s)) => Ok(s.to_string()),
        (r, Some(s)) if r.starts_with("./") => Ok(format!("{s}/{}", &r[2..])),
        (".", None) => Err("`.` is relative to a prefab, and this entity is not in one".into()),
        (r, None) if r.starts_with("./") => Err(format!(
            "`{r}` is relative to a prefab, and this entity is not in one"
        )),
        (r, _) => Ok(r.to_string()),
    }
}

/// Resolve every item's entity references to node indices, check the
/// props against each other and fill [`Resolved::props`] (issue #174).
fn link_props(ctx: &mut Ctx) {
    use crate::props::Name;
    use crate::schema::FieldSchema;
    use trino_core::props::NO_NODE;
    if ctx.out.items.iter().all(|i| i.props.is_none()) {
        return;
    }
    // Item index -> node index (the exported ones), name -> item indices.
    let mut node_of: Vec<Option<u32>> = Vec::with_capacity(ctx.out.items.len());
    let mut by_name: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
    let mut next = 0u32;
    for (i, item) in ctx.out.items.iter().enumerate() {
        node_of.push(item.exported().then(|| {
            next += 1;
            next - 1
        }));
        by_name.entry(item.name.as_str()).or_default().push(i);
    }
    // Item index -> where its blocks start among the section's entries.
    let mut entry = 0u32;
    let first_entry: Vec<u32> = ctx
        .out
        .items
        .iter()
        .zip(&node_of)
        .map(|(item, node)| {
            let first = entry;
            entry += node.map_or(0, |_| item.blocks().count() as u32);
            first
        })
        .collect();
    let items = &ctx.out.items;
    let away = &ctx.away;
    // The item and the node an entity's name path is, or why there is none
    // (no reason: it is in a part that is away).
    let find = |target: &str| -> Result<(usize, u32), Option<String>> {
        match by_name.get(target).map_or(&[][..], |v| v) {
            [] if away.iter().any(|a| Some(&**a) == target.split('/').next()) => Err(None),
            [] => Err(Some(format!(
                "`{target}`, which is not in the scene \
                 (a typo, or the entity is hidden or left out on this platform)"
            ))),
            [one] => match node_of[*one] {
                Some(n) => Ok((*one, n)),
                None => Err(Some(format!(
                    "`{target}`, which is not a scene node (a sprite-only entity)"
                ))),
            },
            many => Err(Some(format!(
                "`{target}`, but {} entities have that name",
                many.len()
            ))),
        }
    };
    let project = ctx.lib.props_schema.as_ref();
    let mut problems: Vec<String> = Vec::new();
    // Whose each problem is: an index into the items.
    let mut problem_of: Vec<usize> = Vec::new();
    let mut resolved: Vec<crate::NodeProps> = Vec::new();
    // kind -> key -> (type, first entity that has it).
    let mut schema: std::collections::BTreeMap<
        &str,
        std::collections::BTreeMap<std::borrow::Cow<str>, (crate::PropType, &str)>,
    > = Default::default();
    for (i, item) in ctx.out.items.iter().enumerate() {
        let Some(node) = node_of[i] else { continue };
        for (at, props) in item.blocks_at() {
            let mut fields = Vec::with_capacity(props.fields.len());
            let declared = project.and_then(|s| s.kind(&props.kind));
            for f in &props.fields {
                // One rule at every stage (ADR 0053 §3): a reference that cannot
                // be resolved is an error, and reads as unset, element by
                // element; the field and the list's length stay.
                let mut link = |key: &str, field: Option<&FieldSchema>, name: Name| {
                    let block;
                    let found = match name {
                        Name::Entity("") => return NO_NODE,
                        Name::Entity(r) => find(r).map(|(_, node)| node),
                        // (What the schema refuses it has said already.)
                        Name::Option(_) | Name::Block(_) if project.is_none() => {
                            let needs = format!("{at}: {}", crate::props::needs_schema(key));
                            if problems.last() != Some(&needs) {
                                problems.push(needs);
                            }
                            return NO_NODE;
                        }
                        Name::Option(o) => {
                            let options = field.map_or(&[][..], |f| &f.options);
                            let i = options.iter().position(|x| x == o);
                            return i.map_or(NO_NODE, |i| i as u32);
                        }
                        Name::Block(r) => {
                            let Some(field) = field.filter(|f| !f.block.is_empty()) else {
                                return NO_NODE;
                            };
                            if r.entity.is_empty() {
                                return NO_NODE;
                            }
                            block = crate::props::block_label(&field.block, r.nth);
                            find(&r.entity).and_then(|(item, _)| {
                                let mut all = crate::props::numbered(items[item].blocks());
                                let same = |(nth, p): (usize, &crate::PropsComponent)| {
                                    nth == r.nth && p.kind == field.block
                                };
                                all.position(same)
                                    .map(|i| first_entry[item] + i as u32)
                                    .ok_or_else(|| {
                                        Some(format!(
                                            "`{}`, which has no block `{block}`",
                                            r.entity
                                        ))
                                    })
                            })
                        }
                    };
                    found.unwrap_or_else(|why| {
                        if let Some(why) = why {
                            problems.push(format!("{at}: props `{key}` refers to {why}"));
                        }
                        NO_NODE
                    })
                };
                let field = declared.and_then(|k| k.field(&f.key));
                let value = f.value.bake(&f.key, field, &mut link);
                fields.push(crate::PropField {
                    key: f.key.clone(),
                    value,
                });
                // The type of a key is the type it has on every entity of its kind.
                // (The project's schema, when it has the key, was asked already.)
                if field.is_some() {
                    continue;
                }
                let of_kind = schema.entry(props.kind.as_str()).or_default();
                for (key, ty) in f.types() {
                    let known = of_kind.entry(key.clone());
                    let known = known.or_insert((ty, item.name.as_str()));
                    if known.0 != ty {
                        problems.push(format!(
                            "{at}: props `{key}` is {}, but `{}` has it as {} in kind `{}`",
                            ty.label(),
                            known.1,
                            known.0.label(),
                            props.kind
                        ));
                    }
                }
            }
            resolved.push(crate::NodeProps {
                node,
                kind: props.kind.clone(),
                enabled: props.enabled,
                fields,
            });
        }
        problem_of.resize(problems.len(), i);
    }
    // What the writer refuses is a `scene check` error first; this only
    // speaks when nothing above did.
    if problems.is_empty()
        && ctx.out.props_errors.is_empty()
        && let Err(e) = crate::props::write_section(&resolved)
    {
        problems.push(e);
    }
    for (i, p) in problems.into_iter().enumerate() {
        // (The writer's own is the whole scene's.)
        let owner = problem_of
            .get(i)
            .map(|&item| ctx.out.items[item].owner.clone())
            .unwrap_or_default();
        ctx.props_problem(&owner, p);
        ctx.out.warn_of(&owner);
    }
    ctx.out.props = resolved;
}

fn visit(
    ctx: &mut Ctx,
    e: &Entity,
    owner: &[usize],
    parent: &Mat34,
    p2: Parent2D,
    parent_name: &str,
    from_prefab: bool,
) {
    let variant = e.platforms.get(ctx.target);
    // The eye and `disabled` leave an entity out. A platform's `visible:
    // Some(false)` takes away its look, not its collision (ADR 0009 §1): the
    // entity and what it holds stay as far as they have a collider or a
    // character.
    let shown = Variant::shows(variant, e.visible);
    if Variant::removes(variant, e.visible) {
        return;
    }
    let outer_unseen = ctx.unseen;
    let unseen = outer_unseen || !shown;
    ctx.unseen = unseen;
    let whole = e;
    let bare;
    let e = if unseen {
        bare = collision_only(e);
        &bare
    } else {
        e
    };
    let mut transform = e.transform;
    if let Some(scale) = variant.and_then(|v| v.scale) {
        transform.scale = scale;
    }
    // The model as this platform sees it (borrowed when nothing changes).
    let swapped;
    let model_c: Option<&ModelComponent> = match (&e.model, variant) {
        (Some(m), Some(v)) if v.model.is_some() || v.material.is_some() => {
            let mut m = m.clone();
            if let Some(path) = &v.model {
                m.path = path.clone();
            }
            if let Some(mat) = &v.material {
                m.material = Some(mat.clone());
            }
            swapped = m;
            Some(&swapped)
        }
        (m, _) => m.as_ref(),
    };
    let model_c = model_c.filter(|_| !unseen);
    let name = if parent_name.is_empty() {
        e.name.clone()
    } else {
        format!("{parent_name}/{}", e.name)
    };
    // Loosen (issue #370) turns what is drawn, its collider and what it holds
    // alike. A run's entity hands it to its pieces instead.
    let loose = e
        .loosen
        .filter(|_| e.run.is_none())
        .map(|l| crate::kit::scene::loosening(ctx.lib, e, &name, &l, ctx.art.hide));
    let loosened = |m: Mat34| match &loose {
        Some((seed, limits)) => crate::kit::loosen::loosen(&m, *seed, limits),
        None => m,
    };
    // A scale variant changes this entity's own model (or instanced
    // prefab) only; its children and cells/portals keep the base transform.
    let base_matrix = loosened(parent.mul(&e.transform.matrix()));
    let matrix = match variant.and_then(|v| v.scale) {
        None => base_matrix,
        Some(_) => loosened(parent.mul(&transform.matrix())),
    };
    if let Some(p) = e.transform.quat_problem() {
        ctx.out.warnings.push(format!("{name}: {p}"));
    }
    let (here, own) = (p2.place(&e.transform), p2.place(&transform));

    let mut params = ModelParams::DEFAULT;
    let mut material = None;
    let mut surfaces: Vec<trino_core::SubmeshSurface> = Vec::new();
    let mut liquid = None;
    let mut toon = None;
    let mut surface = None;
    let mut sets: Vec<Option<trino_core::Surface>> = Vec::new();
    let mut own_liquid = false;
    let mut alpha_cutoff = None;
    // The consoles' is `params` alone: their scenes store no liquid, toon
    // surface, maps or alpha cutoff (`Caps::draw_modes` is false).
    let draws = matches!(ctx.target, crate::Target::Pc | crate::Target::Web);
    let model = model_c.map(|m| {
        params = match &m.material {
            Some(path) => match ctx.lib.materials.get(path) {
                Some(def) => {
                    own_liquid = def.liquid.is_some();
                    if draws {
                        if m.materials.is_empty() {
                            liquid = def.liquid_surface(m.tint);
                            if liquid.is_none() {
                                toon = def.toon_surface();
                            }
                        }
                        surface = ctx.lib.material_surface(def);
                        alpha_cutoff = def.alpha_cutoff_byte();
                    }
                    def.params(m.tint)
                }
                None => {
                    ctx.out
                        .warnings
                        .push(format!("{name}: unknown material `{path}`"));
                    crate::MaterialDef::default().params(m.tint)
                }
            },
            None => crate::MaterialDef::default().params(m.tint),
        };
        material = m.material.clone();
        // No material: the model's own maps, a submesh each.
        let own: &[Option<trino_core::Surface>] = match ctx.lib.model_maps.get(&m.path) {
            Some(own) if draws && m.material.is_none() => own,
            _ => &[],
        };
        if m.materials.is_empty() {
            match own {
                [] => {}
                [one] => surface = *one,
                all => {
                    surfaces.resize(all.len(), trino_core::SubmeshSurface::of(&params));
                    sets.extend_from_slice(all);
                }
            }
        }
        // One surface per submesh: entry `i`'s material, or the model's own.
        if m.materials.len() > trino_core::MAX_SUBMESHES {
            ctx.out.warnings.push(format!(
                "{name}: {} materials, a model has at most {} submeshes — the rest are ignored",
                m.materials.len(),
                trino_core::MAX_SUBMESHES
            ));
        }
        for (i, path) in m
            .materials
            .iter()
            .take(trino_core::MAX_SUBMESHES)
            .enumerate()
        {
            if path.is_empty() {
                surfaces.push(trino_core::SubmeshSurface::of(&params));
                sets.push(surface.or_else(|| own.get(i).copied().flatten()));
                continue;
            }
            let def = match ctx.lib.materials.get(path) {
                Some(def) => def,
                None => {
                    ctx.out
                        .warnings
                        .push(format!("{name}: unknown material `{path}`"));
                    surfaces.push(trino_core::SubmeshSurface::of(&params));
                    sets.push(surface);
                    continue;
                }
            };
            if def.water.is_some() {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` is a water surface — water is a whole \
                     model's, it is ignored on a submesh"
                ));
            }
            if def.liquid.is_some() {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` is a liquid — a liquid is a whole model's, \
                     its mean color is drawn on a submesh"
                ));
            }
            if def.toon_surface().is_some() {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` has toon shading (ramp/outline) — toon is a \
                     whole model's, ignored on a submesh"
                ));
            }
            if def.uv_scroll != (0.0, 0.0) {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` scrolls its texture — a scroll is a whole \
                     model's, it is ignored on a submesh"
                ));
            }
            if def.alpha_cutoff.is_some() {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` sets alpha_cutoff — alpha_cutoff is a whole \
                     model's, it is ignored on a submesh"
                ));
            }
            if def.order != 0 {
                ctx.out.warnings.push(format!(
                    "{name}: material `{path}` sets order — order is a whole model's, it is \
                     ignored on a submesh"
                ));
            }
            surfaces.push(trino_core::SubmeshSurface::of(&def.params(m.tint)));
            sets.push(ctx.lib.material_surface(def).filter(|_| draws));
        }
        if !m.materials.is_empty() {
            surface = None;
        }
        if sets.iter().all(Option::is_none) {
            sets.clear();
        }
        // (A liquid in the list has said so itself.)
        let listed = m.materials.iter().take(trino_core::MAX_SUBMESHES);
        let listed = listed
            .filter_map(|p| ctx.lib.materials.get(p))
            .any(|d| d.liquid.is_some());
        if own_liquid && !m.materials.is_empty() && !listed {
            ctx.out.warnings.push(format!(
                "{name}: material `{}` is a liquid — a liquid is a whole model's, with \
                 `materials` per submesh its mean color is drawn",
                m.material.as_deref().unwrap_or_default()
            ));
        }
        // One entry per submesh: a range with none is not drawn. Checked
        // where the model's submeshes are known (`Library::model_submeshes`, filled with the bounds).
        if !m.materials.is_empty() && !ctx.lib.model_bounds.is_empty() {
            let have = ctx.lib.model_submeshes.get(&m.path).copied().unwrap_or(0);
            let wanted = have.max(1);
            if m.materials.len() != wanted {
                ctx.out.warnings.push(format!(
                    "{name}: `materials` has {} entries, but `{}` has {} submesh{} — {}",
                    m.materials.len(),
                    m.path,
                    have,
                    if have == 1 { "" } else { "es" },
                    if m.materials.len() < wanted {
                        "the rest are not drawn"
                    } else if have == 0 {
                        "it is drawn as one batch (declare `submeshes = true` on it) and only \
                         the first entry applies"
                    } else {
                        "the extra entries draw nothing"
                    }
                ));
            }
        }
        if let Some(a) = &m.anim {
            params.anim = Some(AnimRef::new(ClipId::from_name(&a.clip), ctx.time * a.speed));
        }
        if let Some(s) = &e.shadow {
            params.shadow = s.core();
            params.flags = params
                .flags
                .when(s.unshadowed, trino_core::DrawFlags::NO_SHADOW_RECEIVE);
        }
        (m.model_id(), m.path.clone())
    });
    // Slot colors (issue #96): literal ones as they are, semantic ones at
    // their base color (the runtime swaps them per color-vision mode).
    let mut semantic = [0u32; 4];
    let mut semantic_names: [Option<String>; 4] = Default::default();
    if let Some(m) = model_c
        && !m.palette.is_empty()
    {
        let mut palette = [trino_core::Color::WHITE; 4];
        for slot in &m.palette {
            let Some(i) = slot.index() else {
                ctx.out.warnings.push(format!(
                    "{name}: palette slot {} (1 to 4) — ignored",
                    slot.slot
                ));
                continue;
            };
            palette[i] = match &slot.color {
                crate::SlotColor::Rgb([r, g, b]) => trino_core::Color::rgb(*r, *g, *b),
                crate::SlotColor::Semantic(n) => {
                    semantic[i] = trino_core::asset_id(n);
                    semantic_names[i] = Some(n.clone());
                    let base = ctx
                        .lib
                        .palettes
                        .as_ref()
                        .and_then(|p| p.color(n, trino_core::access::CvdMode::Off));
                    base.unwrap_or_else(|| {
                        ctx.out.warnings.push(format!(
                            "{name}: semantic color `{n}` is not in assets/palettes.ron — \
                             slot {} stays white",
                            slot.slot
                        ));
                        trino_core::Color::WHITE
                    })
                }
            };
        }
        params.palette = Some(palette);
    }
    // A palette's tints (issue #367): the file's, or the entity's over them.
    // The consoles take them too, their meshes' color slots being the tint
    // groups; all white is no palette at all, which costs them nothing.
    if let Some(m) = model_c {
        match ctx.lib.entity_palette(m) {
            Some(file) if m.palette.is_empty() => {
                let (colors, problems) = file.tinted(&m.palette_tint);
                let problems = problems.into_iter().map(|p| format!("{name}: {p}"));
                ctx.out.warnings.extend(problems);
                if colors != [trino_core::Color::WHITE; 4] {
                    params.palette = Some(colors);
                }
            }
            Some(_) if !m.palette_tint.is_empty() => ctx.out.warnings.push(format!(
                "{name}: palette and palette_tint both color the model: palette wins"
            )),
            None if !m.palette_tint.is_empty() => ctx.out.warnings.push(format!(
                "{name}: palette_tint on a model without a surface palette (the manifest's \
                 `palette`, or a material's `palette: (set: \"surfaces/<name>\")`) — ignored"
            )),
            _ => {}
        }
        for path in m.material.iter().chain(&m.materials) {
            let def = ctx.lib.materials.get(path);
            if let Some(def) = def
                && let Some(used) = &def.palette
                && ctx.lib.material_palette(def).is_none()
            {
                ctx.out.warnings.push(format!(
                    "{name}: unknown palette `{}` (assets/{}.palette.ron)",
                    used.set, used.set
                ));
            }
        }
    }
    let outline = match (&e.outline, &model) {
        (Some(o), Some((_, path))) => {
            let bounds = ctx.lib.model_bounds.get(path);
            let (center, radius) = match (o.radius, bounds) {
                (r, Some((min, max))) => {
                    let (min, max) = (crate::v3(*min), crate::v3(*max));
                    let half = (max - min) * 0.5;
                    let fit = half.dot(half).sqrt();
                    ((min + max) * 0.5, if r > 0.0 { r } else { fit })
                }
                (r, None) if r > 0.0 => (Vec3::ZERO, r),
                (_, None) => {
                    ctx.out.warnings.push(format!(
                        "{name}: an outline needs a radius or a model with known bounds — \
                         it draws none"
                    ));
                    (Vec3::ZERO, 0.0)
                }
            };
            (radius > 0.0).then(|| trino_core::scene::NodeOutline {
                color: trino_core::Color::rgb(o.color[0], o.color[1], o.color[2]),
                center,
                radius,
                pixels: o.pixels,
            })
        }
        (Some(_), None) => {
            ctx.out
                .warnings
                .push(format!("{name}: an outline needs a model — it draws none"));
            None
        }
        _ => None,
    };
    let sprite = e.sprite.as_ref().map(|s| SpriteDraw {
        id: s.sprite_id(),
        path: s.path.clone(),
        pos: own.pos,
        scale: own.scale,
        rotation: own.rot,
        tint: s.tint,
        flip_x: s.flip_x,
        flip_y: s.flip_y,
    });
    let mut lod: Vec<LodItem> = Vec::new();
    for l in model_c.into_iter().flat_map(|m| m.lod.iter()) {
        let Some(distance) = l.distance_on(ctx.target) else {
            continue;
        };
        let draw = match (&l.impostor, &l.path) {
            (Some(imp), _) => match ctx
                .lib
                .impostors
                .get(imp)
                .and_then(|per| per[ctx.target.base().index()])
            {
                Some(baked) => LodDraw::Impostor(imp.clone(), baked),
                None => {
                    ctx.out.warnings.push(format!(
                        "{name}: impostor `{imp}` is not baked for {} \
                         (cargo xtask impostor bake) — that level draws nothing",
                        ctx.target.label()
                    ));
                    LodDraw::Cull
                }
            },
            (None, Some(p)) => LodDraw::Model(ModelId(trino_core::asset_id(p)), p.clone()),
            (None, None) => LodDraw::Cull,
        };
        lod.push(LodItem::at(distance, draw));
    }
    lod.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    // (`auto_levels` gives its own in order: those of the bake before what a
    // person wrote, whose distance is of another kind.)
    if let Some(m) = model_c
        && let LodChain::Auto(auto) = &m.lod
    {
        let warnings = &mut ctx.out.warnings;
        let say = |w| warnings.push(format!("{name}: {w}"));
        lod = auto_levels(ctx.lib, ctx.target, &m.path, &matrix, auto, say);
    }
    // Variants are a look, not gameplay: the collider stays the PC one
    // (the base model's bounds, the base scale), hidden or not, so a game's
    // simulation is the same on every target. Only `disabled` removes it.
    let collider = e.collider.as_ref().map(|c| {
        let c = resolve_collider(ctx, &name, e.model.as_ref(), c);
        let s = |i: usize| e.transform.scale[i] / transform.scale[i];
        unscale_collider(ctx, &name, c, Vec3::new(s(0), s(1), s(2)))
    });
    // A receiver's box: its collider (where things stand), else its
    // model's bounds as drawn.
    let receiver = match &e.shadow {
        Some(s) if s.receive => {
            let bounds = model_c.and_then(|m| ctx.lib.model_bounds.get(&m.path));
            let world = match (&collider, bounds) {
                (Some(c), _) => Some(c.world_aabb(&base_matrix)),
                (None, Some((min, max))) => Some(
                    Aabb {
                        min: crate::v3(*min),
                        max: crate::v3(*max),
                    }
                    .transformed(&matrix),
                ),
                (None, None) => None,
            };
            if world.is_none() {
                ctx.out.warnings.push(format!(
                    "{name}: a shadow receiver needs a collider or a model with known \
                     bounds — it receives nothing"
                ));
            }
            world.map(|b| ShadowPlane::top_of(b.min, b.max))
        }
        _ => None,
    };
    let outer_cell = ctx.cell;
    let vis = match &e.vis {
        Some(crate::VisComponent::Cell {
            size,
            groups,
            exterior,
            environment,
        }) => {
            if ctx.cells.len() < MAX_CELLS {
                ctx.cell = ctx.cells.len() as u8;
                ctx.cells.push(CellAt {
                    name: name.clone(),
                    within: ctx.within.clone(),
                });
                ctx.out.cell_groups.push(groups.clone());
                ctx.out
                    .cell_envs
                    .push(environment.map(|e| e.over(&ctx.environment)));
                let (mut half, turn) = volume_box(&base_matrix, *size);
                let mut flags = 0;
                match turn {
                    Turn::None => {}
                    Turn::About(local) => {
                        half = local;
                        flags |= VisFlags::TURNED;
                    }
                    Turn::Tilted => {
                        ctx.out.notes.push(format!(
                            "{name}: a tilted cell keeps the box that encloses it: turn it \
                             about Y only"
                        ));
                        ctx.out.noted.push(owner.to_vec());
                    }
                }
                if *exterior {
                    flags |= VisFlags::EXTERIOR;
                    if !ctx.within.is_empty() {
                        ctx.out.warnings.push(format!(
                            "{name}: the exterior is the scene's, not a prefab's: a house \
                             placed twice would have two"
                        ));
                    }
                    if ctx.exterior.is_some() {
                        ctx.out
                            .warnings
                            .push(format!("{name}: a second exterior: a scene has one"));
                    } else {
                        ctx.exterior = Some(ctx.cell);
                    }
                }
                Some(match flags {
                    0 => VisVolume::Cell { half },
                    _ => VisVolume::Room {
                        half,
                        flags: VisFlags(flags),
                    },
                })
            } else {
                ctx.out.warnings.push(format!(
                    "{name}: more than {MAX_CELLS} cells — this one is ignored (give a house \
                     that is placed often one cell)"
                ));
                None
            }
        }
        Some(crate::VisComponent::Portal {
            size,
            a,
            b,
            open,
            preload,
            limit,
            stand_in,
        }) => {
            let door = !*open
                || *stand_in
                || *preload != crate::PORTAL_PRELOAD
                || *limit != crate::PORTAL_LIMIT;
            ctx.portals.push(PortalAt {
                item: ctx.out.items.len(),
                ends: [a.clone(), b.clone()],
                within: ctx.within.clone(),
                door: door.then_some((*preload, *limit)),
            });
            let (mut half, turn) = volume_box(&base_matrix, *size);
            let mut flags = 0;
            if let Turn::About(local) = turn {
                half = local;
                flags |= VisFlags::TURNED;
            }
            if !*open {
                flags |= VisFlags::CLOSED;
            }
            if *stand_in {
                flags |= VisFlags::STAND_IN;
            }
            Some(match flags {
                0 => VisVolume::Portal { half, a: 0, b: 0 },
                _ => VisVolume::Opening {
                    half,
                    a: 0,
                    b: 0,
                    flags: VisFlags(flags),
                },
            })
        }
        None => None,
    };
    let anim_graph = e.anim_graph.clone().filter(|_| model.is_some());
    let many = e.blocks().count() > 1;
    let mut blocks = Vec::new();
    for (nth, p) in crate::props::numbered(e.blocks()) {
        let at = crate::props::at_block(&name, many, &p.kind, nth);
        for problem in p.problems() {
            ctx.props_problem(owner, format!("{at}: {problem}"));
        }
        for problem in ctx.lib.props_schema.iter().flat_map(|s| s.check(p)) {
            ctx.props_problem(owner, format!("{at}: {problem}"));
        }
        let mut abs = p.clone();
        let scope = ctx.scope.clone();
        let mut bad = Vec::new();
        for f in &mut abs.fields {
            // A relative reference outside a prefab is an error and reads as
            // unset (`""`), element by element (the rule of `link_props`).
            let crate::PropField { key, value } = f;
            value.each_ref_mut(key, &mut |key, r| {
                *r = absolute_ref(scope.as_deref(), r).unwrap_or_else(|e| {
                    bad.push(format!("{at}: props `{key}` refers to {e}"));
                    String::new()
                });
            });
        }
        for m in bad {
            ctx.props_problem(owner, m);
        }
        blocks.push(abs);
    }
    let mut blocks = blocks.into_iter();
    for problem in e.light.iter().flat_map(|l| l.problems()) {
        ctx.out.warnings.push(format!("{name}: {problem}"));
    }
    // (What its file says wrong is so on a platform that hides it too.)
    ctx.out
        .warnings
        .extend(crate::carried_problems(whole, &name));
    let outer_art = ctx.art;
    ctx.art = outer_art.with(e, variant);
    let mut art = art_of(ctx, whole, e, &name, variant, outer_art);
    if unseen {
        // (Nothing of it is merged, painted or stood in for.)
        art = None;
        ctx.art.proxy_root = outer_art.proxy_root;
    }
    let at = ctx.out.items.len() as u32;
    let item = DrawItem {
        owner: owner.to_vec(),
        name: name.clone(),
        tags: e.tags.clone(),
        matrix,
        model,
        params,
        material,
        sprite,
        collider,
        lod,
        sound: e.sound.as_ref().map(|s| trino_core::SoundSource {
            sound: trino_core::SoundId::from_path(&s.path),
            radius: s.radius,
            volume: s.volume,
        }),
        cell: ctx.cell,
        vis,
        receiver,
        glow: e.glow.as_ref().map(|g| g.core()),
        light: e.light.as_ref().map(|l| l.core()),
        particles: e.particles.clone(),
        camera: e.camera.map(|c| c.core(0)),
        character: e.character.as_ref().map(|c| c.to_core()),
        anim_graph,
        from_prefab,
        semantic,
        semantic_names,
        outline,
        props: blocks.next(),
        more_props: blocks.collect(),
        surfaces,
        liquid,
        toon,
        surface,
        sets,
        alpha_cutoff,
        art,
    };
    // (What is not seen is an item only for its collision.)
    if !unseen || is_solid(e) {
        ctx.out.items.push(item);
    }

    if let Some(inst) = &e.prefab {
        if ctx.around.is_circle(&inst.path) {
            ctx.out.warnings.push(format!(
                "{name}: prefab cycle through `{}` ({}) — instance skipped",
                inst.path,
                ctx.around.trail()
            ));
        } else {
            match ctx.lib.expand(inst) {
                Ok((root, stale)) => {
                    for s in stale {
                        ctx.out.warnings.push(format!(
                            "{name}: override target `{s}` not found in `{}`",
                            inst.path
                        ));
                    }
                    let (said, props) = ctx.lib.instance_problems(inst);
                    for p in props {
                        ctx.props_problem(owner, format!("{name}: {p}"));
                    }
                    let said = said.into_iter().map(|p| format!("{name}: {p}"));
                    ctx.out.warnings.extend(said);
                    // (Once per variant, however many instances.)
                    let (said, props) = ctx.lib.variant_problems(&inst.path);
                    // A path from the scene root written in the prefab file
                    // names one entity for every instance (once per prefab,
                    // however many instances).
                    let refs = ctx.lib.absolute_refs(&inst.path);
                    for p in props.into_iter().chain(refs) {
                        ctx.props_problem(&[], p);
                    }
                    for p in said {
                        if !ctx.out.warnings.contains(&p) {
                            ctx.out.warnings.push(p);
                        }
                    }
                    let prefab = &ctx.lib.prefabs[&inst.path].root;
                    let added = ctx.around.enter(inst, prefab, &root);
                    // The prefab's parts name their own parts as `./x`.
                    let outer_scope = ctx.scope.replace(format!("{name}/{}", root.name));
                    // The instanced prefab is the object itself: it takes the
                    // variant's scale like a model would.
                    ctx.out.warn_of(owner);
                    ctx.within.push(ctx.instances);
                    ctx.instances += 1;
                    visit(ctx, &root, owner, &matrix, own, &name, true);
                    ctx.within.pop();
                    ctx.scope = outer_scope;
                    ctx.around.leave(added);
                }
                Err(err) => ctx.out.warnings.push(format!("{name}: {err}")),
            }
        }
    }

    if let Some(run) = &e.run {
        // (Its line is in its props, which an unseen one's copy has not.)
        place_run(ctx, whole, run, owner, at, &base_matrix, &name);
    }

    // (What a child warns about is the child's.)
    ctx.out.warn_of(owner);
    for (i, child) in e.children.iter().enumerate() {
        // Prefab parts keep pointing at the instance owner.
        let child_owner: Vec<usize> = if from_prefab {
            owner.to_vec()
        } else {
            let mut p = owner.to_vec();
            p.push(i);
            p
        };
        let out = ctx.around.go(ctx.around.file_of(child));
        visit(
            ctx,
            child,
            &child_owner,
            &base_matrix,
            here,
            &name,
            from_prefab,
        );
        ctx.around.back(out);
    }
    ctx.cell = outer_cell;
    ctx.art = outer_art;
    ctx.unseen = outer_unseen;
}

/// The pieces of the run of `e`, each an ordinary instance under it.
fn place_run(
    ctx: &mut Ctx,
    e: &Entity,
    run: &crate::art::RunDef,
    owner: &[usize],
    at: u32,
    world: &Mat34,
    name: &str,
) {
    if run.ground != crate::art::RunGround::None && ctx.ground.is_none() {
        ctx.wants_ground = true;
        return;
    }
    let none = crate::kit::scene::Ground::default();
    let ground = ctx.ground.as_ref().unwrap_or(&none);
    let expanded = match crate::kit::scene::run_pieces(ctx.lib, e, run, world, ground) {
        Ok(x) => x,
        Err(why) => {
            ctx.out.warnings.push(format!("{name}: {why}"));
            return;
        }
    };
    let said = expanded.problems.into_iter();
    ctx.out
        .warnings
        .extend(said.map(|p| format!("{name}: {p}")));
    ctx.out.warn_of(owner);
    let outer = ctx.art;
    // (An index into the whole list, also when only a part of it is resolved.)
    ctx.art.run = Some(ctx.base as u32 + at);
    ctx.art.hide = ctx.lib.kits.get(&run.kit).map(crate::kit::Kit::hide);
    let (mut segments, mut ends) = (0, 0);
    // How the last segment was loosened: its cap goes with it.
    let mut moved = None;
    for piece in expanded.pieces {
        let (kind, i) = match piece.kind {
            crate::run::PieceKind::Segment => {
                segments += 1;
                ("segment", segments - 1)
            }
            crate::run::PieceKind::Cap => ("cap", segments - 1),
            crate::run::PieceKind::End => {
                ends += 1;
                ("end", ends - 1)
            }
        };
        let mut one = Entity::new(format!("{kind}-{i}"));
        one.prefab = Some(crate::PrefabInstance::new(piece.prefab));
        let mut matrix = piece.matrix;
        if let Some(def) = &e.loosen {
            if piece.kind != crate::run::PieceKind::Cap || moved.is_none() {
                let path = format!("{name}/{}", one.name);
                let hide = ctx.art.hide;
                moved = Some(crate::kit::scene::loosening(
                    ctx.lib, &one, &path, def, hide,
                ));
            }
            if let Some((seed, limits)) = &moved {
                matrix = crate::kit::loosen::loosen(&matrix, *seed, limits);
            }
        }
        let from = ctx.out.items.len();
        visit(ctx, &one, owner, &matrix, Parent2D::ROOT, name, true);
        upright_colliders(ctx, from);
    }
    ctx.art = outer;
}

/// Give the run piece resolved from item `from` on boxes that collide as
/// they are drawn ([`crate::kit::scene::run_boxes`]). An item that draws
/// nothing takes the first box itself; one that draws keeps its sheared
/// matrix and hands its collider to items of their own, `<name>#collider`
/// (then `-2`, `-3`, ...), after the piece's, so no index into the list moves.
fn upright_colliders(ctx: &mut Ctx, from: usize) {
    let mut boxes = Vec::new();
    for item in &mut ctx.out.items[from..] {
        let Some(collider) = item.collider else {
            continue;
        };
        let Shape::Box { half } = collider.shape else {
            continue;
        };
        let Some(cut) = crate::kit::scene::run_boxes(&item.matrix, collider.offset, half) else {
            continue;
        };
        let bare = item.model.is_none() && item.sprite.is_none();
        for (k, (matrix, half)) in cut.into_iter().enumerate() {
            let collider = Collider {
                shape: Shape::Box { half },
                offset: Vec3::ZERO,
                ..collider
            };
            if k == 0 && bare {
                item.matrix = matrix;
                item.collider = Some(collider);
                continue;
            }
            let mut of = collider_item(item, matrix, collider);
            if k > 0 {
                of.name = format!("{}-{}", of.name, k + 1);
            }
            boxes.push(of);
        }
        if !bare {
            item.collider = None;
        }
    }
    ctx.out.items.extend(boxes);
}

/// The collider of `of` as an item of its own at `matrix`: it collides and
/// is found by `of`'s tags, and draws nothing.
fn collider_item(of: &DrawItem, matrix: Mat34, collider: Collider) -> DrawItem {
    DrawItem {
        owner: of.owner.clone(),
        name: format!("{}#collider", of.name),
        tags: of.tags.clone(),
        matrix,
        model: None,
        params: ModelParams::DEFAULT,
        material: None,
        sprite: None,
        collider: Some(collider),
        lod: Vec::new(),
        sound: None,
        cell: of.cell,
        vis: None,
        receiver: None,
        glow: None,
        light: None,
        particles: None,
        camera: None,
        character: None,
        anim_graph: None,
        from_prefab: true,
        semantic: [0; 4],
        semantic_names: Default::default(),
        outline: None,
        props: None,
        more_props: Vec::new(),
        surfaces: Vec::new(),
        liquid: None,
        toon: None,
        surface: None,
        sets: Vec::new(),
        alpha_cutoff: None,
        art: of.art.as_ref().map(|a| {
            Box::new(ArtItem {
                fixed: a.fixed,
                merge: a.merge,
                proxy_root: a.proxy_root,
                run: a.run,
                ..ArtItem::default()
            })
        }),
    }
}

/// Undo a variant's scale on a collider: `ratio` is base scale / variant
/// scale per axis. Boxes are exact; a sphere or capsule needs a uniform
/// ratio (else it keeps the variant's scale, with a warning).
fn unscale_collider(ctx: &mut Ctx, name: &str, c: Collider, ratio: Vec3) -> Collider {
    if ratio == Vec3::ONE || !(ratio.x.is_finite() && ratio.y.is_finite() && ratio.z.is_finite()) {
        return c;
    }
    let mul = |a: Vec3| Vec3::new(a.x * ratio.x, a.y * ratio.y, a.z * ratio.z);
    let uniform = ratio.x == ratio.y && ratio.y == ratio.z;
    let shape = match c.shape {
        Shape::Box { half } => Shape::Box { half: mul(half) },
        Shape::Ramp { half, dir } => Shape::Ramp {
            half: mul(half),
            dir,
        },
        Shape::Sphere { radius } if uniform => Shape::Sphere {
            radius: radius * ratio.x,
        },
        Shape::Capsule { radius, height } if uniform => Shape::Capsule {
            radius: radius * ratio.x,
            height: height * ratio.x,
        },
        other => {
            ctx.out.warnings.push(format!(
                "{name}: the {} variant scales unevenly, so its round collider differs \
                 from the PC one",
                ctx.target.label()
            ));
            return Collider { shape: other, ..c };
        }
    };
    Collider {
        shape,
        offset: mul(c.offset),
        ..c
    }
}

/// Authored collider -> engine collider (`Auto` = the model's box).
fn resolve_collider(
    ctx: &mut Ctx,
    name: &str,
    model: Option<&ModelComponent>,
    c: &crate::ColliderComponent,
) -> Collider {
    let offset = Vec3::new(c.offset[0], c.offset[1], c.offset[2]);
    let (shape, offset) = match c.shape {
        crate::ShapeDef::Box { size } => (
            Shape::Box {
                half: Vec3::new(size[0] * 0.5, size[1] * 0.5, size[2] * 0.5),
            },
            offset,
        ),
        crate::ShapeDef::Sphere { radius } => (Shape::Sphere { radius }, offset),
        crate::ShapeDef::Capsule { radius, height } => (Shape::Capsule { radius, height }, offset),
        crate::ShapeDef::Ramp { size, dir } => (
            Shape::Ramp {
                half: Vec3::new(size[0] * 0.5, size[1] * 0.5, size[2] * 0.5),
                dir: dir.to_core(),
            },
            offset,
        ),
        crate::ShapeDef::Mesh(ref path) => {
            let id = trino_core::asset_id(&crate::collision_blob_path(path));
            match ctx.lib.model_bounds.get(path) {
                Some((min, max)) => (
                    Shape::Mesh {
                        mesh: id,
                        half: Vec3::new(
                            (max[0] - min[0]) * 0.5,
                            (max[1] - min[1]) * 0.5,
                            (max[2] - min[2]) * 0.5,
                        ),
                    },
                    offset
                        + Vec3::new(
                            (max[0] + min[0]) * 0.5,
                            (max[1] + min[1]) * 0.5,
                            (max[2] + min[2]) * 0.5,
                        ),
                ),
                None => {
                    ctx.out.warnings.push(format!(
                        "{name}: mesh collider `{path}` has no known bounds (is it a \
                         manifest model?) — its box is 1x1x1 for overlaps"
                    ));
                    (
                        Shape::Mesh {
                            mesh: id,
                            half: Vec3::new(0.5, 0.5, 0.5),
                        },
                        offset,
                    )
                }
            }
        }
        crate::ShapeDef::Auto => {
            let bounds = model.and_then(|m| ctx.lib.model_bounds.get(&m.path));
            match bounds {
                Some((min, max)) => (
                    Shape::Box {
                        half: Vec3::new(
                            (max[0] - min[0]) * 0.5,
                            (max[1] - min[1]) * 0.5,
                            (max[2] - min[2]) * 0.5,
                        ),
                    },
                    offset
                        + Vec3::new(
                            (max[0] + min[0]) * 0.5,
                            (max[1] + min[1]) * 0.5,
                            (max[2] + min[2]) * 0.5,
                        ),
                ),
                None => {
                    ctx.out.warnings.push(format!(
                        "{name}: `Auto` collider needs a model with known bounds — \
                         using a 1x1x1 box (give it an explicit shape)"
                    ));
                    (
                        Shape::Box {
                            half: Vec3::new(0.5, 0.5, 0.5),
                        },
                        offset,
                    )
                }
            }
        }
    };
    let layer = match &c.layer {
        None => trino_core::physics::LAYER_DEFAULT,
        Some(l) => ctx.lib.physics.bit(l).unwrap_or_else(|| {
            ctx.out.warnings.push(format!(
                "{name}: no collision layer `{l}` in assets/physics.ron (layers: {}) — \
                 using the default",
                ctx.lib.physics.layers.join(", ")
            ));
            trino_core::physics::LAYER_DEFAULT
        }),
    };
    if c.one_way && !matches!(shape, Shape::Box { .. }) {
        ctx.out
            .warnings
            .push(format!("{name}: only a box collider can be one-way"));
    }
    Collider {
        shape,
        offset,
        trigger: c.trigger,
        layer,
        one_way: c.one_way && matches!(shape, Shape::Box { .. }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnimComponent, MaterialDef, ModelComponent, Prefab, PrefabInstance, ShadingDef};

    fn lib() -> Library {
        let mut lib = Library::default();
        lib.materials.insert(
            "materials/glow".into(),
            MaterialDef {
                shading: ShadingDef::Unlit,
                ..MaterialDef::default()
            },
        );
        let mut root = Entity::new("lamp");
        root.children.push(
            Entity::new("bulb")
                .at([0.0, 2.0, 0.0])
                .with_model(ModelComponent {
                    material: Some("materials/glow".into()),
                    ..ModelComponent::new("models/bulb")
                }),
        );
        lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
        lib
    }

    #[test]
    fn prefab_instances_expand_under_the_instance_transform() {
        let lib = lib();
        let mut scene = Scene::new("s");
        let mut inst = Entity::new("lamp-1").at([10.0, 0.0, 0.0]);
        inst.prefab = Some(PrefabInstance::new("prefabs/lamp"));
        scene.entities.push(inst);
        let r = resolve(&scene, &lib, 0.0);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        let bulb = r
            .items
            .iter()
            .find(|i| i.name == "lamp-1/lamp/bulb")
            .unwrap();
        assert_eq!(bulb.owner, vec![0], "prefab parts select the instance");
        assert!(bulb.from_prefab);
        assert_eq!(bulb.params.shading, trino_core::Shading::Unlit);
        let p = bulb.matrix.transform_point(trino_core::Vec3::ZERO);
        assert!((p.x - 10.0).abs() < 1e-4 && (p.y - 2.0).abs() < 1e-4);
    }

    #[test]
    fn cycles_and_missing_references_warn_instead_of_failing() {
        let mut lib = lib();
        let mut a = Entity::new("a");
        a.prefab = Some(PrefabInstance::new("prefabs/b"));
        let mut b = Entity::new("b");
        b.prefab = Some(PrefabInstance::new("prefabs/a"));
        lib.prefabs.insert("prefabs/a".into(), Prefab::new(a));
        lib.prefabs.insert("prefabs/b".into(), Prefab::new(b));
        let mut scene = Scene::new("s");
        let mut inst = Entity::new("loop");
        inst.prefab = Some(PrefabInstance::new("prefabs/a"));
        scene.entities.push(inst);
        let mut ghost = Entity::new("ghost").with_model(ModelComponent {
            material: Some("materials/nope".into()),
            ..ModelComponent::new("models/x")
        });
        ghost.prefab = Some(PrefabInstance::new("prefabs/missing"));
        scene.entities.push(ghost);
        let r = resolve(&scene, &lib, 0.0);
        assert!(
            r.warnings.iter().any(|w| w.contains("cycle")),
            "{:?}",
            r.warnings
        );
        assert!(r.warnings.iter().any(|w| w.contains("unknown material")));
        assert!(r.warnings.iter().any(|w| w.contains("unknown prefab")));
    }

    #[test]
    fn colliders_resolve_auto_from_model_bounds() {
        let mut lib = Library::default();
        lib.model_bounds
            .insert("models/crate".into(), ([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]));
        let mut scene = Scene::new("s");
        let mut a = Entity::new("crate").with_model(ModelComponent::new("models/crate"));
        a.collider = Some(crate::ColliderComponent::default());
        let mut b = Entity::new("coin");
        b.collider = Some(crate::ColliderComponent {
            shape: crate::ShapeDef::Sphere { radius: 0.5 },
            offset: [0.0, 1.0, 0.0],
            trigger: true,
            ..Default::default()
        });
        let mut c = Entity::new("mystery");
        c.collider = Some(crate::ColliderComponent::default());
        scene.entities.extend([a, b, c]);
        let r = resolve(&scene, &lib, 0.0);
        let crate_c = r.items[0].collider.unwrap();
        assert_eq!(
            crate_c.shape,
            Shape::Box {
                half: Vec3::new(1.0, 1.0, 1.0)
            }
        );
        assert_eq!(crate_c.offset, Vec3::new(0.0, 1.0, 0.0));
        assert!(r.items[1].collider.unwrap().trigger);
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].contains("mystery"));
    }

    #[test]
    fn hidden_subtrees_are_skipped_and_anim_time_scales() {
        let lib = Library::default();
        let mut scene = Scene::new("s");
        let mut hidden = Entity::new("hidden");
        hidden.visible = false;
        hidden.children.push(Entity::new("child"));
        scene.entities.push(hidden);
        scene
            .entities
            .push(Entity::new("robot").with_model(ModelComponent {
                anim: Some(AnimComponent {
                    clip: "walk".into(),
                    speed: 2.0,
                }),
                ..ModelComponent::new("models/robot")
            }));
        let r = resolve(&scene, &lib, 1.5);
        assert_eq!(r.items.len(), 1);
        let anim = r.items[0].params.anim.unwrap();
        assert_eq!(anim.clip, ClipId::from_name("walk"));
        assert!((anim.time - 3.0).abs() < 1e-6);
    }
}
