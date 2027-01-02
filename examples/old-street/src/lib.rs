//! A walk from the old street into house A and back (issue #361): the
//! character controller on the scene's collision, a door moved by
//! [`Door::step`], and the house's rooms streamed by cell.
//!
//! [`Sim`] reads only what this crate holds: the walk's colliders
//! (`scenes/walk-street.scene.ron`, exported to `walk_gen`), the ground mesh cut
//! from the drawn cobbles (`ground.tcol`) and the door's constants. So a
//! recording ends on the same hash on every target, with or without assets. The
//! street's own scene is presentation: what is drawn, its cells and portals, and
//! the groups they stream. It is compiled in on every target (`scene export`):
//! a baked scene must be `'static`, so it could not sit in the street's asset
//! group, and in `boot` it would need models that only that group holds.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]

pub mod bot;
mod sim;
mod street;
#[rustfmt::skip]
// The whole export, of which the walk reads its colliders.
#[allow(dead_code)]
mod walk_gen;

use core::fmt::Write as _;

use trino_core::physics::{Aabb, MeshInstance, Solid};
use trino_core::vis::{CellEnv, CellGroups, Cells, blend_env};
use trino_core::{
    Audio, Camera3, Color, Game, GroupId, InputState, Light, LightPicker, LightView, LoadState,
    Mat34, Material, ModelId, Platform, Renderer, StateHasher, TextBuf, TextParams, Vec2, Vec3,
};

pub use sim::{DOOR_DELAY, MAX_SOLIDS, Sim, ground, leaf_solid};
use street::code;

/// The street scene's assets.
pub const STREET_GROUP: &str = "old_street";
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

/// Sky while the street is not loaded.
const SKY: Color = Color::rgb(168, 192, 218);

/// MEASUREMENT: the N64 draws the world this much smaller.
#[cfg(target_os = "none")]
pub const DRAW_SCALE: f32 = match option_env!("TRINO_WALK_SCALE") {
    Some("2") => 0.5,
    Some("4") => 0.25,
    Some("8") => 0.125,
    Some("16") => 0.0625,
    _ => 1.0,
};
#[cfg(not(target_os = "none"))]
pub const DRAW_SCALE: f32 = 1.0;

fn scaled(v: Vec3) -> Vec3 {
    v * DRAW_SCALE
}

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
struct View {
    cells: Cells<8>,
    groups: CellGroups<8>,
    portal: Option<u8>,
    room: Option<u8>,
    stand_in: Option<usize>,
}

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
    /// Draws the street made, its nodes with a model.
    pub nodes: u32,
}

/// The game: the simulation, and what this machine shows of it.
pub struct OldStreetGame {
    pub sim: Sim,
    mesh: MeshInstance<'static>,
    view: Option<View>,
    screen: Vec2,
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
            view: None,
            screen,
            shown: Shown::default(),
            covered: false,
            room_ready: false,
            near_door: false,
            #[cfg(any(target_os = "none", target_os = "horizon"))]
            frames: 0,
        }
    }

    /// What the last `render` did with the room behind the door.
    pub fn shown(&self) -> Shown {
        self.shown
    }

    /// The street is on this machine and its group is loaded.
    pub fn street_ready(&self) -> bool {
        self.view.is_some()
    }

    /// The camera behind the character, no further than the first wall.
    pub fn camera(&self) -> Camera3 {
        let mut solids = [Solid::new(Aabb::EMPTY, 0); sim::MAX_SOLIDS];
        let n = self.sim.camera_solids(&mut solids);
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
        let k = BODY_SCALE * DRAW_SCALE;
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, self.sim.facing, 0.0),
            Vec3::new(k, k, k),
            scaled(feet),
        );
        let clip = if self.sim.moving { "walk" } else { "idle" };
        let params = trino_core::ModelParams {
            shadow: trino_core::ShadowCast::Auto {
                blob_radius: 0.35 * DRAW_SCALE,
            },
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

    fn draw_street(&mut self, r: &mut dyn Renderer, camera: &Camera3) {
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
            fog: trino_core::Fog {
                near: env.fog.near * DRAW_SCALE,
                far: env.fog.far * DRAW_SCALE,
                ..env.fog
            },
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
        let shadows = code::SHADOWS.map(|s| trino_core::ShadowSettings {
            distance: s.distance * DRAW_SCALE,
            ..s
        });
        r.set_shadows(shadows.as_ref());
        r.set_shadow_receivers(code::RECEIVERS);
        let visible = v.cells.visible(camera, self.screen);
        let root = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(DRAW_SCALE, DRAW_SCALE, DRAW_SCALE),
            Vec3::ZERO,
        );
        // The scene's lamps of the cells in view: the fire, the candle and
        // the lantern of the room.
        let mut lamps = LightPicker::new();
        lamps.pick(
            &LightView::new(camera, self.screen),
            r.caps(),
            f32::INFINITY,
            trino_core::node_lights(code::NODES, code::LIGHTS, &root, visible),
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
        let mut nodes = 0;
        for node in code::NODES {
            if node.model.is_none() {
                continue;
            }
            // The leaves, where the simulation has the door. Swung, the room's
            // own face of it would stand inside it.
            let mut node = *node;
            if amount > 0.0 && node.tags.contains(LEAF_TAG) {
                if Some(node.cell) == v.room {
                    continue;
                }
                node.matrix = node.matrix.mul(&swing(node.model, amount));
            }
            trino_core::scene::draw_nodes_surfaced(
                r,
                core::slice::from_ref(&node),
                &node_view,
                sets,
            );
            nodes += 1;
        }
        // While the door waits for its room, the stand-in fills the doorway.
        let mut covered = false;
        if self.covered
            && let Some(s) = v.stand_in.map(|i| code::NODES[i])
            && let Some(model) = s.model
        {
            let m = root.mul(&s.matrix);
            r.draw_model_matrix(model, &m, Material::VertexLit, &s.params);
            covered = true;
        }
        self.shown = Shown {
            open: amount > 0.0,
            loaded: self.room_ready,
            covered,
            nodes,
        };
    }
}

impl Game for OldStreetGame {
    fn update(&mut self, input: &InputState, _audio: &mut dyn Audio, dt: f32) {
        self.sim.update(input, dt, &self.mesh);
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
        let ready = platform.load_group(GroupId::from_name(STREET_GROUP)) == LoadState::Ready;
        if self.view.is_none() && ready {
            self.view = Some(View::new());
        }
        let camera = self.camera();
        let amount = self.sim.door.amount();
        if let Some(v) = &mut self.view {
            if let Some(portal) = v.portal {
                v.cells.set_open(portal, amount);
            }
            let visible = v.cells.visible(&camera, self.screen);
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

    fn render(&mut self, r: &mut dyn Renderer) {
        let camera = self.camera();
        let clear = self.view.as_ref().map_or(SKY, |_| code::CLEAR);
        r.begin_frame(clear);
        r.set_camera(&Camera3 {
            eye: scaled(camera.eye),
            target: scaled(camera.target),
            ..camera
        });
        match self.view {
            Some(_) => self.draw_street(r, &camera),
            None => {
                r.set_light(&Light::DEFAULT);
                r.draw_text(
                    trino_core::FontId::from_path("fonts/trino5x7"),
                    Vec2::new(8.0, 8.0),
                    "loading the street",
                    &TextParams::DEFAULT,
                );
            }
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

    fn state_hash(&self) -> Option<u64> {
        let mut h = StateHasher::new();
        self.sim.write_hash(&mut h);
        Some(h.value())
    }

    fn state_size(&self) -> usize {
        core::mem::size_of::<Sim>()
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
