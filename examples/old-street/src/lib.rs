//! A walk from the old street into house A and back (issue #361): the
//! character controller on the scene's collision, a door moved by
//! [`Door::step`], and the house's rooms streamed by cell.
//!
//! [`Sim`] reads only what this crate holds: the walk's colliders
//! (`scenes/walk-street.scene.ron`, baked to `walk.tscn`), the ground mesh cut
//! from the drawn cobbles (`ground.tcol`) and the door's constants. So a
//! recording ends on the same hash on every target, with or without assets. The
//! street's own scene is presentation: what is drawn, its cells and portals, and
//! the groups they stream. It is compiled in on every target (`scene export`):
//! a baked scene must be `'static`, so it could not sit in the street's asset
//! group, and in `boot` it would need models that only that group holds.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
// Without `draw` the game is its simulation, and what only drawing reads is idle.
#![cfg_attr(not(feature = "draw"), allow(dead_code, unused_imports))]

pub mod bot;
mod scale;
mod sim;
#[cfg(feature = "draw")]
mod street;

use core::fmt::Write as _;

use trino_core::math::clamp_or;
use trino_core::math3d::{cos, sin, sqrt};
use trino_core::physics::{Aabb, MeshInstance, Solid};
#[cfg(feature = "draw")]
use trino_core::vis::{CellEnv, CellGroups, Cells, blend_env};
use trino_core::{
    Audio, Camera3, Color, Game, InputState, Light, Mat34, Material, ModelId, Platform, Rect,
    Renderer, StateHasher, TextBuf, TextParams, Vec2, Vec3,
};
#[cfg(feature = "draw")]
use trino_core::{GroupId, LightPicker, LightView, LoadState};

pub use scale::DRAW_SCALE;
use scale::Scale;
pub use sim::{DOOR_DELAY, MAX_SOLIDS, Sim, Walls, ground, leaf_solid};
#[cfg(feature = "draw")]
use street::code;

/// The groups the street's scene asks for (`requires`): its models and textures and
/// the marks on its walls. A texture whose group is not loaded draws white, so the
/// game loads every one.
#[cfg(feature = "draw")]
pub const REQUIRES: &[GroupId] = street::code::REQUIRES;
/// The tag of house A's door leaves (`leaf:<portal name>`, ADR 0133).
const LEAF_TAG: &str = "leaf:doorway";
/// The node that is the house's room cell.
const ROOM_CELL: &str = "house-a/room";

/// The hinge of house A's door: where the leaf turns, at the floor.
pub const HINGE: Vec3 = Vec3::new(3.17, 1.914, 8.105);
/// The leaf's width in metres.
pub const LEAF_WIDTH: f32 = 1.146;
/// The leaf's yaw, degrees: shut (along -z, in the doorway), and how far it
/// swings into the room.
const LEAF_SHUT: f32 = 90.0;
const SWING: f32 = -96.0;

/// The character model, and what scales it to about 1.6 m.
const BODY_MODEL: &str = "models/robot";
const BODY_SCALE: f32 = 0.8;

/// The N64 draws the far land (`models/street_far_low`) as a flat band of the
/// hills' color up to their skyline: the mesh, split for fog and clipped at
/// the near plane, cost 10 ms of CPU a frame (`docs/OLD_STREET.md`).
const FAR_BAND: bool = cfg!(target_os = "none");
const FAR_LAND: ModelId = ModelId::from_path("models/street_far_low");
/// The far hills' color, as the N64 drew them.
const HILLS: Color = Color::rgb(80, 86, 46);
/// How high their skyline stands over the horizon, as a slope.
const SKYLINE: f32 = 0.1;

/// The screen row of the far hills' skyline, on a screen `height` tall.
fn skyline(camera: &Camera3, height: f32) -> f32 {
    let d = camera.target - camera.eye;
    let flat = sqrt(d.x * d.x + d.z * d.z).max(1e-3);
    let pitch = d.y / flat;
    // The skyline's angle above the view's, and half the view's, as slopes.
    // (Looking all but straight down, the denominator would cross zero.)
    let above = (SKYLINE - pitch) / (1.0 + SKYLINE * pitch).max(1e-3);
    let half = sin(camera.fov_y * 0.5) / cos(camera.fov_y * 0.5);
    // (`f32::clamp` would link its panic's float printing: 27 KB of N64 RAM.)
    clamp_or(height * 0.5 * (1.0 - above / half), 0.0, height)
}

/// Sky while the street is not loaded.
const SKY: Color = Color::rgb(168, 192, 218);

/// The yaw of the door leaf at `amount` (0 shut, 1 open), radians.
pub fn leaf_yaw(amount: f32) -> f32 {
    (LEAF_SHUT + SWING * amount).to_radians()
}

/// The swing of a leaf in its own frame. The PC's leaf has its origin at the
/// hinge, the consoles' light one at the doorway's middle.
fn swing(model: Option<ModelId>, amount: f32) -> Mat34 {
    let low = Some(ModelId::from_path("models/street_door_low"));
    let hinge = Vec3::new(if model == low { -0.6 } else { 0.0 }, 0.0, 0.0);
    let turn = Vec3::new(0.0, (SWING * amount).to_radians(), 0.0);
    let one = Vec3::new(1.0, 1.0, 1.0);
    let about = Mat34::from_rotation_scale_translation(turn, one, Vec3::ZERO);
    let back = about.transform_point(hinge);
    Mat34::from_rotation_scale_translation(turn, one, hinge - back)
}

/// What the street's scene is here: its cells, portals and streamed groups.
#[cfg(feature = "draw")]
struct View {
    cells: Cells<8>,
    groups: CellGroups<8>,
    portal: Option<u8>,
    room: Option<u8>,
    stand_in: Option<usize>,
}

#[cfg(feature = "draw")]
impl View {
    fn new() -> View {
        let mut cells = Cells::<8>::from_nodes(code::NODES.iter().copied());
        let mut portal = None;
        for door in code::DOORS {
            cells.set_preload(door.portal, door.preload);
            portal = portal.or(Some(door.portal));
        }
        let mut room = None;
        let mut stand_in = None;
        for (i, node) in code::NODES.iter().enumerate() {
            if node.name.ends_with(ROOM_CELL) {
                room = cells.cell_of(node.position());
            }
            if node.is_stand_in() {
                stand_in = Some(i);
            }
        }
        let mut groups = CellGroups::<8>::new(CellGroups::<8>::linger_for(2.0, 60.0));
        for (cell, group) in code::CELL_GROUPS {
            groups.add(*cell, *group);
        }
        View {
            cells,
            groups,
            portal,
            room,
            stand_in,
        }
    }

    /// `eye` is in the room.
    fn indoors(&self, eye: Vec3) -> bool {
        self.room.is_some() && self.cells.cell_of(eye) == self.room
    }

    /// The room's environment where the eye is on its way through the doorway.
    fn env(&self, eye: Vec3) -> CellEnv {
        let light = code::LIGHT;
        let outside = CellEnv {
            ambient: light.ambient,
            ambient_color: light.ambient_color,
            fog: light.fog,
            exposure: 0.0,
        };
        let of = |cell: u8| {
            code::CELL_ENVS
                .iter()
                .find(|(c, _)| *c == cell)
                .map_or(outside, |(_, env)| *env)
        };
        match self.cells.crossing(eye, 1.0) {
            Some((from, to, t)) => blend_env(&of(from), &of(to), t),
            None => self.cells.cell_of(eye).map_or(outside, of),
        }
    }
}

/// What the last drawn frame did with the room behind the door.
#[derive(Clone, Copy, Default, Debug)]
pub struct Shown {
    /// The door was not shut.
    pub open: bool,
    /// The room's groups were loaded (or it streams none).
    pub loaded: bool,
    /// A stand-in (or the shut leaf) covered the doorway.
    pub covered: bool,
    /// The room's cell was drawn.
    pub room_drawn: bool,
    /// The eye is in the room.
    pub indoors: bool,
}

/// MEASUREMENT ONLY (package 7, not committed): 1 draws every cell, 2 leaves
/// the decals out, 4 draws every levelled node as a change of level does.
pub static BENCH_OFF: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// 1..=4: a still camera of the scene (street, wall, threshold, inside).
pub static BENCH_CAM: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn bench_off(bit: u32) -> bool {
    BENCH_OFF.load(core::sync::atomic::Ordering::Relaxed) & bit != 0
}

/// The game: the simulation, and what this machine shows of it.
pub struct OldStreetGame {
    pub sim: Sim,
    mesh: MeshInstance<'static>,
    walls: Walls,
    #[cfg(feature = "draw")]
    view: Option<View>,
    screen: Vec2,
    scale: Scale,
    shown: Shown,
    covered: bool,
    room_ready: bool,
    near_door: bool,
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    frames: u32,
}

/// A console says how far the walk is this often (a second of play): its
/// frames are slow enough for a silent replay to read as a hang to an
/// emulator's idle limit.
#[cfg(any(target_os = "none", target_os = "horizon"))]
const PROGRESS_FRAMES: u32 = 60;

impl OldStreetGame {
    pub fn new(screen: Vec2) -> Self {
        OldStreetGame {
            sim: Sim::new(),
            mesh: sim::ground(),
            walls: Walls::load(),
            #[cfg(feature = "draw")]
            view: None,
            screen,
            scale: Scale(DRAW_SCALE),
            shown: Shown::default(),
            covered: false,
            room_ready: false,
            near_door: false,
            #[cfg(any(target_os = "none", target_os = "horizon"))]
            frames: 0,
        }
    }

    /// Draw at `k` times the street's size, as the N64 does at [`DRAW_SCALE`]:
    /// the picture is the same. For tests.
    pub fn set_draw_scale(&mut self, k: f32) {
        self.scale = Scale(k);
    }

    /// What the last `render` did with the room behind the door.
    pub fn shown(&self) -> Shown {
        self.shown
    }

    /// The street is on this machine and its group is loaded.
    pub fn street_ready(&self) -> bool {
        #[cfg(feature = "draw")]
        return self.view.is_some();
        #[cfg(not(feature = "draw"))]
        false
    }

    /// The camera behind the character, no further than the first wall.
    pub fn camera(&self) -> Camera3 {
        let cam = BENCH_CAM.load(core::sync::atomic::Ordering::Relaxed);
        if cam != 0 {
            let (pos, rot, fov): ([f32; 3], [f32; 3], f32) = match cam {
                1 => ([-0.9, 1.006, -9.0], [-11.261, 3.312, 0.0], 52.0),
                2 => ([1.9, 3.414, 3.45], [5.416, 31.43, 0.0], 50.0),
                3 => ([0.1, 3.214, 7.1], [2.321, 90.774, 0.0], 50.0),
                _ => ([7.3, 3.464, 3.65], [5.278, -43.128, 0.0], 62.0),
            };
            let m = Mat34::from_rotation_scale_translation(
                Vec3::new(rot[0].to_radians(), rot[1].to_radians(), rot[2].to_radians()),
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(pos[0], pos[1], pos[2]),
            );
            let eye = Vec3::new(pos[0], pos[1], pos[2]);
            let forward = m.transform_dir(Vec3::new(0.0, 0.0, 1.0));
            return Camera3 {
                eye,
                target: eye + forward * 10.0,
                fov_y: fov.to_radians(),
                up: m.transform_dir(Vec3::new(0.0, 1.0, 0.0)),
                ..Camera3::DEFAULT
            };
        }
        let mut solids = [Solid::new(Aabb::EMPTY, 0); sim::MAX_SOLIDS];
        let n = self.sim.camera_solids(&self.walls, &mut solids);
        let (eye, target) = self.sim.camera(&self.mesh, &solids[..n]);
        Camera3 {
            eye,
            target,
            fov_y: 55f32.to_radians(),
            ..Camera3::DEFAULT
        }
    }

    fn draw_body(&self, r: &mut dyn Renderer) {
        let b = &self.sim.body;
        let feet = Vec3::from(b.pos) - Vec3::new(0.0, b.cfg.half.y, 0.0);
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, self.sim.facing, 0.0),
            Vec3::new(BODY_SCALE, BODY_SCALE, BODY_SCALE),
            feet,
        );
        let m = self.scale.matrix(m);
        let clip = if self.sim.moving { "walk" } else { "idle" };
        let params = trino_core::ModelParams {
            shadow: self
                .scale
                .cast(trino_core::ShadowCast::Auto { blob_radius: 0.35 }),
            anim: Some(trino_core::AnimRef::new(
                trino_core::ClipId::from_name(clip),
                self.sim.walk_time,
            )),
            ..trino_core::ModelParams::DEFAULT
        };
        r.draw_model_matrix(
            trino_core::ModelId::from_path(BODY_MODEL),
            &m,
            Material::VertexLit,
            &params,
        );
    }

    /// Stream the street and its rooms for where the camera is, and say
    /// whether the door is covered. Presentation: nothing here is hashed.
    #[cfg(feature = "draw")]
    fn stream(&mut self, platform: &mut dyn Platform) {
        let mut ready = true;
        for &group in REQUIRES {
            ready &= platform.load_group(group) == LoadState::Ready;
        }
        if self.view.is_none() && ready {
            self.view = Some(View::new());
        }
        let camera = self.camera();
        let amount = self.sim.door.amount();
        if let Some(v) = &mut self.view {
            if let Some(portal) = v.portal {
                v.cells.set_open(portal, amount);
            }
            let visible = match bench_off(1) {
                true => !0,
                false => v.cells.visible(&camera, self.screen),
            };
            v.groups.stream_at(platform, &v.cells, visible, camera.eye);
            let room = v.room.map_or(0, |cell| 1 << cell);
            self.room_ready = v.groups.ready_cells(platform, room) == room;
            // The door the scene knows, following the simulation's.
            let mut door = self.sim.door;
            door.portal = v.portal.unwrap_or(0);
            door.cover(&v.cells, &v.groups, platform);
            self.covered = door.covered();
        }
    }

    #[cfg(feature = "draw")]
    fn draw_street(&mut self, r: &mut dyn Renderer, camera: &Camera3) {
        // `camera` is the street's; what the renderer gets goes through `scale`.
        let scale = self.scale;
        let Some(v) = &mut self.view else {
            return;
        };
        let amount = self.sim.door.amount();
        if let Some(portal) = v.portal {
            v.cells.set_open(portal, amount);
        }
        let light = code::LIGHT;
        let env = v.env(camera.eye);
        // The room is lit by its own lamp, and the sun comes in only as far as
        // the door is open: the sun's one shadow map would leak a line at
        // the foot of a shut leaf (ADR 0133).
        let sun = if v.indoors(camera.eye) { amount } else { 1.0 };
        let dim = |c: u8| (f32::from(c) * sun) as u8;
        let light = Light {
            color: Color::rgb(dim(light.color.r), dim(light.color.g), dim(light.color.b)),
            ambient: env.ambient,
            ambient_color: env.ambient_color,
            fog: scale.fog(env.fog),
            ..light
        };
        r.set_light(&light);
        // Linear light, screen-space AO and post: the consoles draw none.
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        {
            let linear = code::LINEAR_LIGHT.map(|l| trino_core::lit::LinearLight {
                sun: l.sun * sun,
                ..l
            });
            r.set_linear_light(linear.as_ref());
            r.set_ambient_occlusion(code::AO.as_ref());
            let post = code::POST.map(|mut p| {
                p.exposure *= env.exposure.exp2();
                p
            });
            r.set_post(post.as_ref());
        }
        r.set_shadows(code::SHADOWS.map(|s| scale.shadows(s)).as_ref());
        scale.set_receivers(r, code::RECEIVERS);
        let visible = match bench_off(1) {
            true => !0,
            false => v.cells.visible(camera, self.screen),
        };
        let root = scale.root();
        // The scene's lamps of the cells in view: the fire, the candle and
        // the lantern of the room.
        let mut lamps = LightPicker::new();
        lamps.pick(
            &LightView::new(&scale.camera(*camera), self.screen),
            r.caps(),
            f32::INFINITY,
            // The root moves a lamp, not its reach.
            trino_core::node_lights(code::NODES, code::LIGHTS, &root, visible).map(|mut l| {
                l.light.radius = scale.length(l.light.radius);
                l
            }),
        );
        lamps.apply(r);
        let node_view = trino_core::scene::NodeView {
            root: &root,
            time: self.sim.walk_time,
            eye: camera.eye,
            visible,
            access: &trino_core::scene::NodeAccess::NONE,
        };
        let sets = code::surface_sets();
        for node in code::NODES {
            if node.model.is_none() || (FAR_BAND && node.model == Some(FAR_LAND)) {
                continue;
            }
            // The leaves, where the simulation has the door. Swung, the room's
            // own face of it would stand inside it.
            let mut node = *node;
            node.params.shadow = scale.cast(node.params.shadow);
            if amount > 0.0 && node.tags.contains(LEAF_TAG) {
                if Some(node.cell) == v.room {
                    continue;
                }
                node.matrix = node.matrix.mul(&swing(node.model, amount));
            }
            if bench_off(2) && node.name.contains("/decal-") {
                continue;
            }
            if bench_off(4) && matches!(node.lod, trino_core::Lods::Auto(_)) {
                for out in [true, false] {
                    r.set_lod_fade(Some(trino_core::LodFade { amount: 128, out }));
                    trino_core::scene::draw_nodes_surfaced(
                        r,
                        core::slice::from_ref(&node),
                        &node_view,
                        sets,
                    );
                }
                r.set_lod_fade(None);
                continue;
            }
            trino_core::scene::draw_nodes_surfaced(
                r,
                core::slice::from_ref(&node),
                &node_view,
                sets,
            );
        }
        // While the door waits for its room, the stand-in fills the doorway.
        let mut covered = false;
        if self.covered
            && let Some(s) = v.stand_in.map(|i| code::NODES[i])
            && let Some(model) = s.model
        {
            let m = scale.matrix(s.matrix);
            r.draw_model_matrix(model, &m, Material::VertexLit, &s.params);
            covered = true;
        }
        self.shown = Shown {
            open: amount > 0.0,
            loaded: self.room_ready,
            covered,
            room_drawn: v.room.is_some_and(|c| visible & (1 << c) != 0),
            indoors: v.indoors(camera.eye),
        };
    }
}

impl Game for OldStreetGame {
    fn update(&mut self, input: &InputState, _audio: &mut dyn Audio, dt: f32) {
        self.sim.update(input, dt, &self.mesh, &self.walls);
        self.near_door = self.sim.near_door();
    }

    fn update_with(
        &mut self,
        platform: &mut dyn Platform,
        input: &InputState,
        audio: &mut dyn Audio,
        dt: f32,
    ) {
        self.update(input, audio, dt);
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            self.frames = self.frames.wrapping_add(1);
            if self.frames.is_multiple_of(PROGRESS_FRAMES) {
                let mut line = trino_core::TextBuf::<48>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!("TRINO_PROGRESS: walk frame {}\n", self.frames),
                );
                platform.log(line.as_str());
            }
        }
        #[cfg(feature = "draw")]
        self.stream(platform);
        #[cfg(not(feature = "draw"))]
        let _ = platform;
    }

    fn render(&mut self, r: &mut dyn Renderer) {
        let camera = self.camera();
        #[cfg(feature = "draw")]
        let clear = self.view.as_ref().map_or(SKY, |_| code::CLEAR);
        #[cfg(not(feature = "draw"))]
        let clear = SKY;
        r.begin_frame(clear);
        r.set_camera(&self.scale.camera(camera));
        #[cfg(feature = "draw")]
        let drawn = self.view.is_some();
        #[cfg(not(feature = "draw"))]
        let drawn = false;
        if drawn {
            if FAR_BAND {
                // Before any 3D: 2D writes no depth, so the street draws over it.
                let y = skyline(&camera, self.screen.y);
                r.fill_rect(Rect::new(0.0, y, self.screen.x, self.screen.y - y), HILLS);
            }
            #[cfg(feature = "draw")]
            self.draw_street(r, &camera);
        } else {
            r.set_light(&Light::DEFAULT);
            r.draw_text(
                trino_core::FontId::from_path("fonts/trino5x7"),
                Vec2::new(8.0, 8.0),
                "loading the street",
                &TextParams::DEFAULT,
            );
        }
        self.draw_body(r);
        if self.near_door {
            let mut line = TextBuf::<32>::new();
            let _ = write!(
                line,
                "A: {} the door",
                if self.sim.door_wanted { "shut" } else { "open" }
            );
            r.draw_text(
                trino_core::FontId::from_path("fonts/trino5x7"),
                Vec2::new(8.0, self.screen.y - 20.0),
                line.as_str(),
                &TextParams::DEFAULT,
            );
        }
        r.end_frame();
    }

    fn resize(&mut self, screen: Vec2) {
        self.screen = screen;
    }

    fn state_hash(&self) -> Option<u64> {
        let mut h = StateHasher::new();
        self.sim.write_hash(&mut h);
        Some(h.value())
    }

    fn state_size(&self) -> usize {
        trino_core::snapshot::size_of_copy::<Sim>()
    }

    fn save_state(&self, out: &mut [u8]) -> Option<usize> {
        trino_core::snapshot::save_copy(&self.sim, out)
    }

    fn load_state(&mut self, bytes: &[u8]) -> bool {
        trino_core::snapshot::load_copy(&mut self.sim, bytes)
    }

    /// [`Sim`] is plain data: no address of the process in it.
    fn portable_state(&self) -> bool {
        true
    }
}

#[cfg(feature = "hot-reload")]
trino_game_api::export_game!(OldStreetGame);

#[cfg(test)]
mod tests {
    use super::*;

    /// The band starts where the far hills' skyline stands: above the middle
    /// for a level camera, higher when it looks down.
    #[test]
    fn the_far_skyline_follows_the_cameras_pitch() {
        let at = |drop: f32| {
            let camera = Camera3 {
                eye: Vec3::new(0.0, drop, 4.0),
                target: Vec3::ZERO,
                fov_y: 1.0,
                ..Camera3::DEFAULT
            };
            skyline(&camera, 240.0)
        };
        let level = at(0.0);
        assert!(
            (level - (120.0 - 120.0 * SKYLINE / 0.5463)).abs() < 0.5,
            "{level}"
        );
        assert!(at(1.0) < level && at(-1.0) > level);
        assert_eq!(at(40.0), 0.0);
    }
}
