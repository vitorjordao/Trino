//! Orbit camera, projection helpers (the same math as
//! `trino_core::render3d::tessellate`, so overlays line up with rendered
//! pixels) and the axis widget. The transform gizmo is [`crate::tools`]'.

use crate::theme::c;
use crate::tools::gizmo::AXIS_COLORS;
use crate::tools::turn;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use trino_core::{Camera3, Mat34, Vec3};

// --------------------------------------------------------------- camera --

/// The farthest a sphere is framed from.
const FARTHEST: f32 = 400.0;

/// Editor orbit camera with critically-damped smoothing (every move eases).
#[derive(Clone, Copy, Debug)]
pub struct OrbitCam {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub fov: f32,
    /// Near-orthographic projection (Numpad 5 / the axis widget's centre):
    /// see [`OrbitCam::camera`].
    pub ortho: bool,
    /// Fly mode (RMB + WASD/QE) speed, world units per second.
    pub fly_speed: f32,
    /// Flythrough velocity (world units per second), eased toward what the
    /// keys ask: starts and stops are soft, as in Unity.
    fly_vel: Vec3,
    /// Seconds the flythrough keys have been held: the speed grows by
    /// [`FLY_ACCEL`] per second.
    fly_held: f32,
    goal_target: Vec3,
    goal_yaw: f32,
    goal_pitch: f32,
    goal_dist: f32,
}

/// Pitch limit: just short of the poles, where `look_at` has no up.
pub const MAX_PITCH: f32 = 1.54;
/// Radians of orbit per pixel dragged over the view, and of mouselook in
/// the flythrough: Unity's Scene view turns 0.003 rad per pixel in both.
pub const ORBIT_PER_PX: f32 = 0.003;
/// Radians per pixel dragged on the axis widget (a small target: a short
/// drag turns the view a long way).
pub const WIDGET_ORBIT_PER_PX: f32 = 0.008;
/// Flythrough: Shift multiplies the speed by this (Unity's 5).
pub const FLY_BOOST: f32 = 5.0;
/// Flythrough: the speed multiplies by this for every second the keys are
/// held (Unity's camera acceleration), up to [`FLY_ACCEL_MAX`] times.
pub const FLY_ACCEL: f32 = 1.8;
pub const FLY_ACCEL_MAX: f32 = 16.0;
/// Flythrough: how fast the velocity follows the keys (1/s).
const FLY_EASE: f32 = 14.0;
/// The slowest and fastest flythrough speed the wheel sets (world units
/// per second).
pub const FLY_SPEED_RANGE: (f32, f32) = (0.25, 200.0);
/// Alt + right drag: the orbit distance changes by this share per pixel
/// (Unity's 0.3 %; Shift triples it).
const ZOOM_DRAG_PER_PX: f32 = 0.003;
/// Near-orthographic mode: the eye backs off to at least this far (world
/// units), and at least `ORTHO_FACTOR` times the orbit distance.
const ORTHO_MIN_PULL: f32 = 2000.0;
const ORTHO_FACTOR: f32 = 100.0;
/// The orbit distance a Scene view opens at.
pub const DEFAULT_DIST: f32 = 12.0;

/// What the renderer draws the Scene view with. In perspective, the camera
/// itself. The engine has no orthographic projection (the consoles don't
/// need one), so the near-orthographic mode puts the eye very far back with
/// a field of view so narrow that the view at the target keeps its size.
/// At that distance a 32-bit depth buffer of `1 - NEAR/z` would resolve
/// only metres, so the world is drawn scaled down around the target
/// (`world`, applied to every model matrix): the eye is 1 unit away and
/// depth keeps millimetres. The picture is the same (a perspective is
/// scale-invariant); [`OrbitCam::camera`] is the unscaled equivalent the
/// overlays and picking use.
#[derive(Clone, Copy, Debug)]
pub struct RenderCam {
    pub camera: Camera3,
    /// World to render space (identity in perspective).
    pub world: Mat34,
    /// Render units per world unit (1 in perspective).
    pub scale: f32,
    /// How much farther the eye is than the orbit distance (0 in
    /// perspective): distance-based effects (fog) shift by it.
    pub pull: f32,
}

impl RenderCam {
    /// A camera drawn as is (perspective, unscaled world).
    pub fn plain(camera: Camera3) -> Self {
        RenderCam {
            camera,
            world: Mat34::IDENTITY,
            scale: 1.0,
            pull: 0.0,
        }
    }

    /// A fog range (world units from the orbit eye) in render space.
    /// Screen-space AO in render space: its radius and bias are lengths.
    pub fn ao(&self, ao: trino_core::AmbientOcclusion) -> trino_core::AmbientOcclusion {
        trino_core::AmbientOcclusion {
            radius: ao.radius * self.scale,
            bias: ao.bias * self.scale,
            ..ao
        }
    }

    /// The lights of a frame in render space, and their shadows: positions,
    /// reaches and biases are lengths.
    pub fn lamps(
        &self,
        picker: &trino_core::LightPicker,
    ) -> (Vec<trino_core::LocalLight>, Vec<trino_core::LightShadow>) {
        let s = self.scale;
        let at = |p| self.world.transform_point(p);
        let lights = picker.lights().iter().map(|l| trino_core::LocalLight {
            pos: at(l.pos),
            radius: l.radius * s,
            ..*l
        });
        let shadows = picker.shadows().map(|l| trino_core::LightShadow {
            pos: at(l.pos),
            radius: l.radius * s,
            bias: l.bias * s,
            near: l.near * s,
            ..l
        });
        (lights.collect(), shadows.collect())
    }

    pub fn fog(&self, fog: trino_core::Fog) -> trino_core::Fog {
        if fog.far <= fog.near {
            return fog;
        }
        trino_core::Fog {
            near: (fog.near + self.pull) * self.scale,
            far: (fog.far + self.pull) * self.scale,
            ..fog
        }
    }
}

impl Default for OrbitCam {
    fn default() -> Self {
        let mut cam = OrbitCam {
            target: Vec3::new(0.0, 0.5, 0.0),
            yaw: 0.6,
            pitch: 0.45,
            dist: DEFAULT_DIST,
            fov: 55f32.to_radians(),
            ortho: false,
            fly_speed: 6.0,
            fly_vel: Vec3::ZERO,
            fly_held: 0.0,
            goal_target: Vec3::ZERO,
            goal_yaw: 0.0,
            goal_pitch: 0.0,
            goal_dist: 0.0,
        };
        cam.snap_goals();
        cam
    }
}

/// The six views of the axis widget: `k < 3` looks from the +k side
/// (X right, Y top, Z back), `k + 3` from the -k side. Yaw and pitch of the
/// orbit eye; the top and bottom views keep the current yaw.
pub fn axis_view(idx: usize, yaw: f32) -> (f32, f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    match idx {
        0 => (FRAC_PI_2, 0.0),
        3 => (-FRAC_PI_2, 0.0),
        1 => (yaw, MAX_PITCH),
        4 => (yaw, -MAX_PITCH),
        2 => (PI, 0.0),
        _ => (0.0, 0.0),
    }
}

/// Which of the six [`axis_view`]s a yaw/pitch looks from, if any.
pub fn aligned_axis(yaw: f32, pitch: f32) -> Option<usize> {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    const EPS: f32 = 0.01;
    if pitch >= MAX_PITCH - EPS {
        return Some(1);
    }
    if pitch <= -MAX_PITCH + EPS {
        return Some(4);
    }
    if pitch.abs() > EPS {
        return None;
    }
    let y = yaw.rem_euclid(TAU);
    let near = |a: f32| (y - a).abs() < EPS || (y - a - TAU).abs() < EPS;
    [(0, FRAC_PI_2), (3, 3.0 * FRAC_PI_2), (2, PI), (5, 0.0)]
        .into_iter()
        .find(|&(_, a)| near(a))
        .map(|(k, _)| k)
}

impl OrbitCam {
    fn snap_goals(&mut self) {
        self.goal_target = self.target;
        self.goal_yaw = self.yaw;
        self.goal_pitch = self.pitch;
        self.goal_dist = self.dist;
    }

    fn offset(yaw: f32, pitch: f32) -> Vec3 {
        Vec3::new(
            pitch.cos() * yaw.sin(),
            pitch.sin(),
            -pitch.cos() * yaw.cos(),
        )
    }

    /// The orbit eye: where a perspective view looks from (and what LOD
    /// distances are measured from, in either projection).
    pub fn eye(&self) -> Vec3 {
        self.target + Self::offset(self.yaw, self.pitch) * self.dist
    }

    /// The camera the overlays project with. In the near-orthographic mode
    /// its eye is [`RenderCam::pull`] farther back with a narrow field of
    /// view, so the target's plane keeps its size on screen.
    pub fn camera(&self) -> Camera3 {
        let (dist, fov) = self.projection();
        Camera3 {
            eye: self.target + Self::offset(self.yaw, self.pitch) * dist,
            target: self.target,
            fov_y: fov,
            ..Camera3::DEFAULT
        }
    }

    /// The camera and world transform the renderer draws with.
    pub fn render_cam(&self) -> RenderCam {
        let camera = self.camera();
        if !self.ortho {
            return RenderCam::plain(camera);
        }
        let d = camera.eye - camera.target;
        let len = d.dot(d).sqrt();
        let s = 1.0 / len;
        RenderCam {
            camera: Camera3 {
                eye: d * s,
                target: Vec3::ZERO,
                fov_y: camera.fov_y,
                ..Camera3::DEFAULT
            },
            world: Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(s, s, s),
                -self.target * s,
            ),
            scale: s,
            pull: len - self.dist,
        }
    }

    /// Eye distance and vertical field of view of [`camera`](Self::camera).
    fn projection(&self) -> (f32, f32) {
        if !self.ortho {
            return (self.dist, self.fov);
        }
        let pull = (self.dist * ORTHO_FACTOR).max(ORTHO_MIN_PULL);
        // The renderer's focal is the core's cot(fov/2) (an approximation:
        // ~1% off near zero), so solve for the angle whose core cotangent
        // keeps the target plane exactly as big as in perspective.
        let cot = |h: f32| trino_core::math3d::cos(h) / trino_core::math3d::sin(h);
        let want = cot(self.fov * 0.5) * pull / self.dist;
        let mut h = (1.0 / want).atan();
        for _ in 0..3 {
            h *= cot(h) / want;
        }
        (pull, h * 2.0)
    }

    /// Advance smoothing; true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        let k = 1.0 - (-dt * 16.0).exp();
        let lerp = |a: f32, b: f32| a + (b - a) * k;
        self.target = self.target + (self.goal_target - self.target) * k;
        self.yaw = lerp(self.yaw, self.goal_yaw);
        self.pitch = lerp(self.pitch, self.goal_pitch);
        self.dist = lerp(self.dist, self.goal_dist);
        let d = self.goal_target - self.target;
        let moving = d.dot(d) > 1e-8
            || (self.goal_yaw - self.yaw).abs() > 1e-4
            || (self.goal_pitch - self.pitch).abs() > 1e-4
            || (self.goal_dist - self.dist).abs() > 1e-4 * self.goal_dist.max(1.0);
        if !moving {
            self.snap_goals();
        }
        moving
    }

    /// Orbit around the target by a drag over the view, as Unity's
    /// Alt + left drag does: what faces the viewer follows the pointer
    /// (drag right and the eye goes around to the left; drag down and it
    /// rises).
    pub fn orbit(&mut self, delta: Vec2) {
        self.orbit_by(delta, ORBIT_PER_PX);
    }

    /// [`orbit`](Self::orbit) at `per_px` radians per pixel (the axis
    /// widget turns faster than the view).
    pub fn orbit_by(&mut self, delta: Vec2, per_px: f32) {
        self.goal_yaw -= delta.x * per_px;
        self.goal_pitch = (self.goal_pitch + delta.y * per_px).clamp(-MAX_PITCH, MAX_PITCH);
        // Orbit responds immediately (smoothing only on discrete moves).
        self.yaw = self.goal_yaw;
        self.pitch = self.goal_pitch;
    }

    pub fn pan(&mut self, delta: Vec2, viewport_h: f32) {
        let view = self.camera().view();
        let right = Vec3::new(view.m[0][0], view.m[0][1], view.m[0][2]);
        let up = Vec3::new(view.m[1][0], view.m[1][1], view.m[1][2]);
        let world_per_px = 2.0 * self.dist * (self.fov * 0.5).tan() / viewport_h.max(1.0);
        let shift = (right * -delta.x + up * delta.y) * world_per_px;
        self.goal_target += shift;
        self.target = self.goal_target;
    }

    pub fn zoom(&mut self, scroll: f32) {
        self.goal_dist = (self.goal_dist * (-scroll * 0.0015).exp()).clamp(0.3, 600.0);
    }

    /// Alt + right drag, as in Unity: the drag's longer axis decides —
    /// right or down zooms in, left or up zooms out — immediately. `fast`
    /// (Shift) triples it.
    pub fn zoom_drag(&mut self, delta: Vec2, fast: bool) {
        let along = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        };
        let amount = along.signum() * delta.length() * if fast { 3.0 } else { 1.0 };
        self.goal_dist = (self.goal_dist * (-amount * ZOOM_DRAG_PER_PX).exp()).clamp(0.3, 600.0);
        self.dist = self.goal_dist;
    }

    /// Flythrough mouselook: turn the view around the eye (mouse right turns
    /// right, mouse up looks up); the orbit target moves, the eye stays.
    pub fn look(&mut self, delta: Vec2) {
        self.settle();
        let eye = self.eye();
        self.yaw -= delta.x * ORBIT_PER_PX;
        self.pitch = (self.pitch + delta.y * ORBIT_PER_PX).clamp(-MAX_PITCH, MAX_PITCH);
        self.target = eye - Self::offset(self.yaw, self.pitch) * self.dist;
        self.snap_goals();
    }

    /// The view's right and forward vectors and the world's up: what a
    /// flythrough direction (right, up, forward) moves along.
    fn fly_axes(&self) -> (Vec3, Vec3, Vec3) {
        let forward = -Self::offset(self.yaw, self.pitch);
        let right = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        (right, Vec3::new(0.0, 1.0, 0.0), forward)
    }

    /// Flythrough movement at a constant speed: `dir` is (right, world up,
    /// forward) in -1..=1, forward along the view vector. Moves eye and
    /// target together. [`fly_step`](Self::fly_step) is the eased,
    /// accelerating one the Scene view drives.
    #[cfg(test)]
    pub fn fly(&mut self, dir: Vec3, dt: f32, boost: bool) {
        self.settle();
        let (right, up, forward) = self.fly_axes();
        let speed = self.fly_speed * if boost { FLY_BOOST } else { 1.0 };
        let step = (right * dir.x + up * dir.y + forward * dir.z) * (speed * dt);
        self.target += step;
        self.snap_goals();
    }

    /// One frame of the flythrough, as Unity's: the velocity eases toward
    /// `dir` (right, world up, forward; zero lets it coast to a stop) at the
    /// fly speed, which grows while the keys stay held ([`FLY_ACCEL`]) and
    /// with `boost` (Shift, [`FLY_BOOST`]). Returns true while the camera
    /// still moves.
    pub fn fly_step(&mut self, dir: Vec3, dt: f32, boost: bool) -> bool {
        let len = dir.dot(dir).sqrt();
        let want = if len > 0.0 {
            self.fly_held += dt;
            let accel = FLY_ACCEL.powf(self.fly_held).min(FLY_ACCEL_MAX);
            let speed = self.fly_speed * accel * if boost { FLY_BOOST } else { 1.0 };
            let (right, up, forward) = self.fly_axes();
            (right * dir.x + up * dir.y + forward * dir.z) * (speed / len)
        } else {
            self.fly_held = 0.0;
            Vec3::ZERO
        };
        let k = 1.0 - (-dt * FLY_EASE).exp();
        self.fly_vel = self.fly_vel + (want - self.fly_vel) * k;
        let v = self.fly_vel;
        if len == 0.0 && v.dot(v) < 1e-6 {
            self.fly_vel = Vec3::ZERO;
            return false;
        }
        self.settle();
        self.target += v * dt;
        self.snap_goals();
        true
    }

    /// Stop the flythrough at once (the view lost the pointer or the keys).
    pub fn fly_stop(&mut self) {
        self.fly_vel = Vec3::ZERO;
        self.fly_held = 0.0;
    }

    /// The flythrough's speed right now, world units per second.
    #[cfg(test)]
    pub fn fly_velocity(&self) -> f32 {
        self.fly_vel.dot(self.fly_vel).sqrt()
    }

    /// Scroll while flying: change the fly speed (scroll up = faster).
    pub fn fly_speed_scroll(&mut self, scroll: f32) {
        self.fly_speed =
            (self.fly_speed * (scroll * 0.003).exp()).clamp(FLY_SPEED_RANGE.0, FLY_SPEED_RANGE.1);
    }

    /// Pan by an arrow key, as Unity does in an orthographic view (where
    /// moving along the view shows nothing): `dir` is (right, up) in
    /// -1..=1, at the fly speed scaled to the view's size.
    pub fn pan_keys(&mut self, dir: Vec2, dt: f32, boost: bool) {
        self.settle();
        let view = self.camera().view();
        let right = Vec3::new(view.m[0][0], view.m[0][1], view.m[0][2]);
        let up = Vec3::new(view.m[1][0], view.m[1][1], view.m[1][2]);
        let speed = self.dist * if boost { FLY_BOOST } else { 1.0 };
        self.target += (right * dir.x + up * dir.y) * (speed * dt);
        self.snap_goals();
    }

    /// Finish any easing at once (fly mode takes over from the goals).
    pub fn settle(&mut self) {
        self.target = self.goal_target;
        self.yaw = self.goal_yaw;
        self.pitch = self.goal_pitch;
        self.dist = self.goal_dist;
    }

    /// Ease to frame a sphere. The sphere's centre becomes the orbit centre,
    /// so the next orbit turns around the framed object.
    pub fn focus(&mut self, center: Vec3, radius: f32) {
        self.goal_target = center;
        self.goal_dist = self.distance_for(radius).clamp(0.6, FARTHEST);
    }

    fn distance_for(&self, radius: f32) -> f32 {
        radius.max(0.25) / (self.fov * 0.5).sin() * 1.3
    }

    /// Whether [`focus`](Self::focus) can get far enough back to see a sphere of
    /// this radius whole.
    pub fn fits(&self, radius: f32) -> bool {
        self.distance_for(radius) <= FARTHEST
    }

    /// Ease to a canonical view (Blender numpad style).
    pub fn view_from(&mut self, yaw: f32, pitch: f32) {
        // Shortest way around.
        let mut y = yaw;
        while y - self.goal_yaw > std::f32::consts::PI {
            y -= std::f32::consts::TAU;
        }
        while self.goal_yaw - y > std::f32::consts::PI {
            y += std::f32::consts::TAU;
        }
        self.goal_yaw = y;
        self.goal_pitch = pitch;
    }

    /// The axis widget's click: look from that axis (an [`axis_view`]
    /// index), or from the opposite side when the view already looks from
    /// it (Blender's flip). Judged on where the camera is heading, so a
    /// second click during the ease flips too. Returns the view chosen.
    pub fn snap_to_axis(&mut self, idx: usize) -> usize {
        let idx = if aligned_axis(self.goal_yaw, self.goal_pitch) == Some(idx) {
            (idx + 3) % 6
        } else {
            idx
        };
        let (yaw, pitch) = axis_view(idx, self.goal_yaw);
        self.view_from(yaw, pitch);
        idx
    }

    /// Match a game camera (eye/target).
    pub fn look_from(&mut self, eye: Vec3, target: Vec3) {
        let d = eye - target;
        let dist = d.dot(d).sqrt().max(0.3);
        self.goal_target = target;
        self.goal_dist = dist;
        self.goal_pitch = (d.y / dist).clamp(-1.0, 1.0).asin();
        self.goal_yaw = d.x.atan2(-d.z);
    }

    /// Where the view is going, once its ease has ended.
    pub fn settled(&self) -> OrbitCam {
        OrbitCam {
            target: self.goal_target,
            yaw: self.goal_yaw,
            pitch: self.goal_pitch,
            dist: self.goal_dist,
            ..*self
        }
    }

    /// Be there at once (as near `target` as asked, however near that is).
    pub fn put(&mut self, eye: Vec3, target: Vec3) {
        self.look_from(eye, target);
        self.fly_stop();
        self.target = self.goal_target;
        (self.yaw, self.pitch) = (self.goal_yaw, self.goal_pitch);
        self.dist = self.goal_dist;
    }

    /// Where it is going: another one once somebody moves the view.
    pub fn goal(&self) -> [f32; 7] {
        let t = self.goal_target;
        let ortho = f32::from(u8::from(self.ortho));
        [
            t.x,
            t.y,
            t.z,
            self.goal_yaw,
            self.goal_pitch,
            self.goal_dist,
            ortho,
        ]
    }

    /// The view's rotation as an entity's Euler angles (degrees, the
    /// scene's convention): an object given it faces where the view looks
    /// (its +Z along the view, +Y up). GameObject › Align With View.
    pub fn rotation_deg(&self) -> [f32; 3] {
        rotation_of(&self.camera())
    }
}

/// [`OrbitCam::rotation_deg`] of any camera, its roll with it.
pub fn rotation_of(camera: &Camera3) -> [f32; 3] {
    let m = camera.view().m;
    // The view matrix's rows are the camera's right, up and forward:
    // its transpose is the camera's own rotation.
    let rot: turn::M3 = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(m[j][i])));
    turn::to_euler(&rot, [0.0; 3])
}

// ----------------------------------------------------------- projection --

/// Maps world points to panel pixels for one rendered image.
#[derive(Clone, Copy, PartialEq)]
pub struct Proj {
    pub view: Mat34,
    pub eye: Vec3,
    focal: f32,
    half: Vec2,
    /// Where the image is drawn in the panel.
    pub rect: Rect,
    /// Panel pixels per internal pixel.
    scale: f32,
}

const NEAR: f32 = 0.05;

impl Proj {
    pub fn new(cam: &Camera3, internal: (u32, u32), rect: Rect) -> Self {
        let half_fov = cam.fov_y * 0.5;
        // Same focal as tessellate (core sin/cos for bit-level agreement).
        let focal = trino_core::math3d::cos(half_fov) / trino_core::math3d::sin(half_fov)
            * internal.1 as f32
            * 0.5;
        Proj {
            view: cam.view(),
            eye: cam.eye,
            focal,
            half: Vec2::new(internal.0 as f32 * 0.5, internal.1 as f32 * 0.5),
            rect,
            scale: rect.width() / internal.0 as f32,
        }
    }

    pub fn depth(&self, p: Vec3) -> f32 {
        self.view.transform_point(p).z
    }

    pub fn project(&self, p: Vec3) -> Option<Pos2> {
        let v = self.view.transform_point(p);
        if v.z <= NEAR {
            return None;
        }
        let ix = self.half.x + v.x * self.focal / v.z;
        let iy = self.half.y - v.y * self.focal / v.z;
        Some(self.rect.min + Vec2::new(ix, iy) * self.scale)
    }

    /// World-space ray through a panel position.
    pub fn ray(&self, pos: Pos2) -> (Vec3, Vec3) {
        let i = (pos - self.rect.min) / self.scale;
        let dx = (i.x - self.half.x) / self.focal;
        let dy = -(i.y - self.half.y) / self.focal;
        let m = &self.view.m;
        let r = Vec3::new(m[0][0], m[0][1], m[0][2]);
        let u = Vec3::new(m[1][0], m[1][1], m[1][2]);
        let f = Vec3::new(m[2][0], m[2][1], m[2][2]);
        (self.eye, (r * dx + u * dy + f).normalized())
    }

    pub fn forward(&self) -> Vec3 {
        let m = &self.view.m;
        Vec3::new(m[2][0], m[2][1], m[2][2])
    }

    /// World length that spans `px` panel pixels at point `p`.
    pub fn world_per_px(&self, p: Vec3, px: f32) -> f32 {
        let z = self.depth(p).max(NEAR);
        px / self.scale * z / self.focal
    }

    /// Whether `m` puts a point within `px` pixels of `mouse`, give or take
    /// the last digits: made once, for many points.
    pub fn within(&self, m: &Mat34, mouse: Pos2, px: f32) -> impl Fn(Vec3) -> bool + use<> {
        let m = self.view.mul(m);
        let at = (mouse - self.rect.min) / self.scale - self.half;
        let (r, f) = (px / self.scale, self.focal);
        move |p| {
            let v = m.transform_point(p);
            let (x, y, r) = (v.x * f - at.x * v.z, v.y * f + at.y * v.z, r * v.z);
            v.z > NEAR && x * x + y * y <= r * r
        }
    }

    /// Ray ∩ horizontal plane y = h (None when parallel / behind).
    pub fn ground_point(&self, pos: Pos2, h: f32) -> Option<Vec3> {
        self.plane_point(pos, Vec3::new(0.0, h, 0.0), Vec3::new(0.0, 1.0, 0.0))
    }

    /// Ray ∩ the plane through `at` with normal `n` (None when parallel /
    /// behind).
    pub fn plane_point(&self, pos: Pos2, at: Vec3, n: Vec3) -> Option<Vec3> {
        let (o, d) = self.ray(pos);
        let den = d.dot(n);
        if den.abs() < 1e-5 {
            return None;
        }
        let t = (at - o).dot(n) / den;
        (t > 0.0).then(|| o + d * t)
    }
}

/// Where an asset dropped at `pos` lands: on the ground (y = 0) under the
/// cursor, else a little ahead of the eye. In the near-orthographic view the
/// eye is kilometres back and its rays run almost parallel, so a ground hit
/// far from what the view looks at (or none) falls back to the plane through
/// the orbit target that faces the camera.
pub fn drop_point(proj: &Proj, pos: Pos2, cam: &OrbitCam) -> Vec3 {
    let ground = proj.ground_point(pos, 0.0);
    if !cam.ortho {
        return ground.unwrap_or_else(|| {
            let (o, d) = proj.ray(pos);
            o + d * 6.0
        });
    }
    let near_target = |p: &Vec3| {
        let d = *p - cam.target;
        d.dot(d).sqrt() <= cam.dist * 4.0
    };
    ground
        .filter(near_target)
        .or_else(|| proj.plane_point(pos, cam.target, proj.forward()))
        .unwrap_or(cam.target)
}

// ----------------------------------------------------------- matrices --

pub fn translation(m: &Mat34) -> Vec3 {
    Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
}

/// General affine inverse.
pub fn inverse(m: &Mat34) -> Mat34 {
    let a = &m.m;
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let id = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
    let mut r = [[0.0f32; 4]; 3];
    r[0][0] = (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * id;
    r[0][1] = (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * id;
    r[0][2] = (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * id;
    r[1][0] = (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * id;
    r[1][1] = (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * id;
    r[1][2] = (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * id;
    r[2][0] = (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * id;
    r[2][1] = (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * id;
    r[2][2] = (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * id;
    for row in &mut r {
        row[3] = -(row[0] * a[0][3] + row[1] * a[1][3] + row[2] * a[2][3]);
    }
    Mat34 { m: r }
}

/// Where a ray enters a sphere: 0 from inside it. `d` has length 1.
pub fn ray_sphere(o: Vec3, d: Vec3, center: Vec3, radius: f32) -> Option<f32> {
    let to = center - o;
    let along = to.dot(d);
    let out = to - d * along;
    let half = radius * radius - out.dot(out);
    if half < 0.0 {
        return None;
    }
    let half = half.sqrt();
    (along + half >= 0.0).then(|| (along - half).max(0.0))
}

/// Ray vs oriented box (`min..max` in the space of `world`). Returns the
/// distance along the ray.
pub fn ray_obb(o: Vec3, d: Vec3, world: &Mat34, min: [f32; 3], max: [f32; 3]) -> Option<f32> {
    let inv = inverse(world);
    let lo = inv.transform_point(o);
    let ld = inv.transform_dir(d);
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for (k, (o, d)) in [(lo.x, ld.x), (lo.y, ld.y), (lo.z, ld.z)]
        .into_iter()
        .enumerate()
    {
        // Thin boxes (planes) get a little thickness to stay clickable.
        let (mn, mx) = if max[k] - min[k] < 0.02 {
            (min[k] - 0.01, max[k] + 0.01)
        } else {
            (min[k], max[k])
        };
        if d.abs() < 1e-9 {
            if o < mn || o > mx {
                return None;
            }
        } else {
            let (a, b) = ((mn - o) / d, (mx - o) / d);
            let (a, b) = if a < b { (a, b) } else { (b, a) };
            t0 = t0.max(a);
            t1 = t1.min(b);
            if t0 > t1 {
                return None;
            }
        }
    }
    // Local t equals world t only without scale; recompute in world.
    let hit_local = lo + ld * t0;
    let hit = world.transform_point(hit_local);
    let dv = hit - o;
    Some(dv.dot(dv).sqrt())
}

/// The 12 edges of a box, projected (for wireframe overlays).
pub fn box_lines(proj: &Proj, world: &Mat34, min: [f32; 3], max: [f32; 3]) -> Vec<[Pos2; 2]> {
    let corner = |i: usize| {
        Vec3::new(
            if i & 1 == 0 { min[0] } else { max[0] },
            if i & 2 == 0 { min[1] } else { max[1] },
            if i & 4 == 0 { min[2] } else { max[2] },
        )
    };
    let pts: Vec<Option<Pos2>> = (0..8)
        .map(|i| proj.project(world.transform_point(corner(i))))
        .collect();
    let mut out = Vec::new();
    for a in 0..8usize {
        for bit in [1usize, 2, 4] {
            let b = a | bit;
            if b != a
                && let (Some(p), Some(q)) = (pts[a], pts[b])
            {
                out.push([p, q]);
            }
        }
    }
    out
}

// ------------------------------------------------------- axis widget --

/// What the orientation widget asks of the camera.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum AxisEvent {
    /// An axis tip was clicked: look from it ([`OrbitCam::snap_to_axis`],
    /// which flips to the other side when the view already looks from it).
    Snap(usize),
    /// The widget is being dragged: orbit like a drag on the view.
    Orbit(Vec2),
    /// The centre (or the projection label) was clicked.
    ToggleOrtho,
}

/// What a point on the widget lands on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AxisHit {
    Tip(usize),
    Center,
    /// The disc around them (dragging there orbits).
    Disc,
}

pub const AXIS_WIDGET_RADIUS: f32 = 34.0;
const AXIS_TIP_LEN: f32 = 24.0;
const AXIS_TIP_R: f32 = 7.0;
const AXIS_CENTER_R: f32 = 5.0;

/// The six tips (an [`axis_view`] index each) for a view matrix, back to
/// front, with their depth (> 0: pointing away from the viewer).
pub fn axis_tips(view: &Mat34, center: Pos2) -> Vec<(usize, Pos2, f32)> {
    let (rx, ry, rz) = (view.m[0], view.m[1], view.m[2]);
    let mut items = Vec::with_capacity(6);
    for k in 0..3usize {
        let v = Vec2::new(rx[k], -ry[k]) * AXIS_TIP_LEN; // screen-space axis
        items.push((k, center + v, rz[k]));
        items.push((k + 3, center - v, -rz[k]));
    }
    items.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    items
}

/// Hit test: the front-most tip under `pos` wins, then the centre, then
/// the disc. Looking down an axis puts both of its tips on the centre, so
/// there a click flips the view; elsewhere it toggles the projection.
pub fn axis_hit(tips: &[(usize, Pos2, f32)], center: Pos2, pos: Pos2) -> Option<AxisHit> {
    if let Some(&(idx, _, _)) = tips
        .iter()
        .rev()
        .find(|(_, tip, _)| (pos - *tip).length() <= AXIS_TIP_R + 1.0)
    {
        return Some(AxisHit::Tip(idx));
    }
    let d = (pos - center).length();
    if d <= AXIS_CENTER_R + 2.0 {
        Some(AxisHit::Center)
    } else if d <= AXIS_WIDGET_RADIUS {
        Some(AxisHit::Disc)
    } else {
        None
    }
}

/// The XYZ orientation widget (top-right of the scene view), Blender-style:
/// click a tip to look from that axis (again to look from the other side),
/// drag anywhere on it to orbit, click the centre (or the label below) to
/// switch between perspective and orthographic.
pub fn axis_widget(ui: &egui::Ui, proj: &Proj, center: Pos2, ortho: bool) -> Option<AxisEvent> {
    let disc = Rect::from_center_size(center, Vec2::splat(AXIS_WIDGET_RADIUS * 2.0));
    let resp = ui.interact(
        disc,
        ui.id().with("axis-widget"),
        egui::Sense::click_and_drag(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "View orientation")
    });
    let label_rect = Rect::from_center_size(
        center + Vec2::new(0.0, AXIS_WIDGET_RADIUS + 12.0),
        Vec2::new(46.0, 16.0),
    );
    let name = if ortho { "Ortho" } else { "Persp" };
    let label = ui.interact(
        label_rect,
        ui.id().with("axis-widget-projection"),
        egui::Sense::click(),
    );
    label.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            format!("Projection: {name} (5)"),
        )
    });
    let label = label.on_hover_text("Perspective / orthographic (5)");

    let tips = axis_tips(&proj.view, center);
    let dragging = resp.dragged_by(egui::PointerButton::Primary);
    let hover = if dragging {
        None
    } else {
        resp.hover_pos().and_then(|p| axis_hit(&tips, center, p))
    };
    if dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if matches!(hover, Some(AxisHit::Tip(_) | AxisHit::Center)) || label.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let painter = ui.painter();
    let disc_fill = if dragging || hover.is_some() {
        c::BG3.gamma_multiply(0.7)
    } else {
        c::BG0.gamma_multiply(0.55)
    };
    painter.circle_filled(center, AXIS_WIDGET_RADIUS, disc_fill);
    let center_hot = hover == Some(AxisHit::Center) || label.hovered();
    let draw_center = || {
        let (fill, stroke) = if dragging {
            (c::ACCENT, c::ACCENT_TEXT)
        } else if center_hot {
            (c::TEXT, Color32::WHITE)
        } else {
            (c::TEXT_WEAK.gamma_multiply(0.8), c::TEXT_WEAK)
        };
        let r = if center_hot || dragging {
            AXIS_CENTER_R + 1.0
        } else {
            AXIS_CENTER_R
        };
        if ortho {
            // A square centre: the parallel projection.
            painter.rect(
                Rect::from_center_size(center, Vec2::splat(r * 1.8)),
                1.5,
                fill,
                Stroke::new(1.0, stroke),
                egui::StrokeKind::Middle,
            );
        } else {
            painter.circle(center, r, fill, Stroke::new(1.0, stroke));
        }
    };
    let mut center_drawn = false;
    for &(idx, tip, depth) in &tips {
        if depth < 0.0 && !center_drawn {
            draw_center();
            center_drawn = true;
        }
        let k = idx % 3;
        let positive = idx < 3;
        let col = AXIS_COLORS[k];
        if positive {
            painter.line_segment([center, tip], Stroke::new(2.0, col));
        }
        let hovered = hover == Some(AxisHit::Tip(idx));
        let fill = if positive {
            col
        } else {
            col.gamma_multiply(0.35)
        };
        painter.circle(
            tip,
            if hovered {
                AXIS_TIP_R + 1.0
            } else {
                AXIS_TIP_R
            },
            fill,
            Stroke::new(1.0, if hovered { Color32::WHITE } else { col }),
        );
        if positive || hovered {
            painter.text(
                tip,
                egui::Align2::CENTER_CENTER,
                if positive {
                    ["X", "Y", "Z"][k]
                } else {
                    ["-X", "-Y", "-Z"][k]
                },
                egui::FontId::new(if positive { 10.0 } else { 8.5 }, crate::theme::bold()),
                if positive { c::BG0 } else { Color32::WHITE },
            );
        }
    }
    if !center_drawn {
        draw_center();
    }
    painter.rect_filled(
        label_rect,
        4.0,
        if label.hovered() {
            c::BG3.gamma_multiply(0.9)
        } else {
            c::BG0.gamma_multiply(0.55)
        },
    );
    painter.text(
        label_rect.center(),
        egui::Align2::CENTER_CENTER,
        name,
        egui::FontId::proportional(10.5),
        if label.hovered() {
            c::TEXT
        } else {
            c::TEXT_WEAK
        },
    );

    if label.clicked() {
        return Some(AxisEvent::ToggleOrtho);
    }
    if dragging {
        let delta = resp.drag_delta();
        return (delta != Vec2::ZERO).then_some(AxisEvent::Orbit(delta));
    }
    if resp.clicked() {
        return match resp
            .interact_pointer_pos()
            .and_then(|p| axis_hit(&tips, center, p))
        {
            Some(AxisHit::Tip(idx)) => Some(AxisEvent::Snap(idx)),
            Some(AxisHit::Center) => Some(AxisEvent::ToggleOrtho),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where it enters, not where the center is: a surface before that is
    /// before everything in the sphere.
    #[test]
    fn a_ray_enters_a_sphere_at_its_near_side() {
        let (o, d) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.0, 0.0, 1.0));
        let enters = |x: f32, z: f32| ray_sphere(o, d, Vec3::new(1.0 + x, 2.0, 3.0 + z), 5.0);
        assert_eq!(enters(0.0, 20.0), Some(15.0));
        assert_eq!(enters(3.0, 20.0), Some(16.0), "off the middle");
        assert_eq!(enters(5.1, 20.0), None, "beside it");
        assert_eq!(enters(0.0, 4.0), Some(0.0), "from inside");
        assert_eq!(enters(0.0, -4.0), Some(0.0), "with the center behind");
        assert_eq!(enters(0.0, -5.1), None, "behind");
    }

    #[test]
    fn projection_and_ray_agree() {
        let cam = Camera3 {
            eye: Vec3::new(3.0, 4.0, -6.0),
            target: Vec3::ZERO,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let proj = Proj::new(
            &cam,
            (640, 360),
            Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(640.0, 360.0)),
        );
        let p = Vec3::new(0.5, 0.25, -0.3);
        let s = proj.project(p).unwrap();
        let (o, d) = proj.ray(s);
        // The point lies on the ray through its own projection.
        let v = p - o;
        let along = v.dot(d);
        let off = v - d * along;
        assert!(off.dot(off).sqrt() < 1e-2, "{off:?}");
    }

    /// A camera on -Z looking at the origin, rendered 1:1 into a 320x240 panel.
    fn front_proj() -> Proj {
        let cam = Camera3 {
            eye: Vec3::new(0.0, 0.0, -10.0),
            target: Vec3::ZERO,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        Proj::new(
            &cam,
            (320, 240),
            Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 240.0)),
        )
    }

    fn close(a: Vec3, b: Vec3, eps: f32) -> bool {
        let d = a - b;
        d.dot(d).sqrt() < eps
    }

    #[test]
    fn orbit_camera_moves_clamps_and_settles() {
        let mut cam = OrbitCam::default();
        let eye = cam.eye();
        let d = eye - cam.target;
        assert!(
            (d.dot(d).sqrt() - cam.dist).abs() < 1e-3,
            "eye at orbit distance"
        );
        assert_eq!(cam.camera().target, cam.target);

        // Orbit is immediate, and pitch stops short of the poles.
        cam.orbit(Vec2::new(0.0, 10_000.0));
        assert_eq!(cam.pitch, 1.54);
        cam.orbit(Vec2::new(0.0, -20_000.0));
        assert_eq!(cam.pitch, -1.54);

        // Zoom eases toward a clamped goal; step reports motion until it settles.
        cam.zoom(-1.0e6);
        let mut frames = 0;
        while cam.step(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 1000, "smoothing must converge");
        }
        assert!(frames > 0);
        assert!(
            (cam.dist - 600.0).abs() < 0.1,
            "zoom-out clamps at 600: {}",
            cam.dist
        );
        assert!(!cam.step(1.0 / 60.0), "a settled camera stays still");

        // Focus frames a sphere: farther for a bigger one.
        cam.focus(Vec3::new(1.0, 2.0, 3.0), 1.0);
        while cam.step(0.1) {}
        let small = cam.dist;
        assert!(close(cam.target, Vec3::new(1.0, 2.0, 3.0), 1e-3));
        cam.focus(Vec3::ZERO, 4.0);
        while cam.step(0.1) {}
        assert!(cam.dist > small * 3.0, "{} vs {small}", cam.dist);
    }

    #[test]
    fn orbit_camera_views_take_the_short_way_and_match_a_game_camera() {
        let mut cam = OrbitCam::default();
        cam.orbit(Vec2::new(-(3.0 - cam.yaw) / ORBIT_PER_PX, 0.0));
        assert!((cam.yaw - 3.0).abs() < 1e-4);
        // -3.0 rad is 0.28 rad away going forward through +π, not 6 rad back.
        cam.view_from(-3.0, 0.2);
        while cam.step(0.1) {}
        assert!(
            (cam.yaw - (-3.0 + std::f32::consts::TAU)).abs() < 1e-3,
            "{}",
            cam.yaw
        );
        assert!((cam.pitch - 0.2).abs() < 1e-3);

        let (eye, target) = (Vec3::new(4.0, 3.0, -5.0), Vec3::new(0.0, 1.0, 0.0));
        cam.look_from(eye, target);
        while cam.step(0.1) {}
        assert!(close(cam.eye(), eye, 1e-2), "{:?}", cam.eye());
        assert!(close(cam.target, target, 1e-3));

        // Pan shifts the target sideways in view space, immediately.
        let before = cam.target;
        cam.pan(Vec2::new(100.0, 0.0), 240.0);
        let moved = cam.target - before;
        assert!(moved.dot(moved) > 0.01);
        let fwd = cam.target - cam.eye();
        assert!(moved.dot(fwd).abs() < 1e-2, "pan stays in the view plane");
    }

    /// Eye direction (unit, from the target) of a settled camera.
    fn eye_dir(cam: &OrbitCam) -> Vec3 {
        (cam.eye() - cam.target) * (1.0 / cam.dist)
    }

    #[test]
    fn axis_widget_clicks_look_from_an_axis_then_flip_to_the_other_side() {
        let expect = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
        ];
        for idx in 0..6 {
            let mut cam = OrbitCam::default();
            // First click: look from that axis.
            assert_eq!(cam.snap_to_axis(idx), idx);
            while cam.step(0.1) {}
            assert!(
                close(eye_dir(&cam), expect[idx], 0.05),
                "{idx}: {:?}",
                eye_dir(&cam)
            );
            assert_eq!(aligned_axis(cam.yaw, cam.pitch), Some(idx));
            // Clicking the active axis flips to the opposite one (+X <-> -X).
            let flipped = (idx + 3) % 6;
            assert_eq!(cam.snap_to_axis(idx), flipped);
            while cam.step(0.1) {}
            assert!(close(eye_dir(&cam), expect[flipped], 0.05), "{idx} flipped");
            // And back again.
            assert_eq!(cam.snap_to_axis(flipped), idx);
        }
        // The flip reads where the camera is heading: a double click flips
        // even before the first ease has finished.
        let mut cam = OrbitCam::default();
        cam.snap_to_axis(0);
        cam.step(1.0 / 60.0);
        assert_eq!(cam.snap_to_axis(0), 3);
        // A view off every axis is not aligned; clicking an axis there
        // never flips.
        assert_eq!(aligned_axis(0.6, 0.45), None);
        assert_eq!(aligned_axis(std::f32::consts::FRAC_PI_2, 0.2), None);
        let mut cam = OrbitCam::default();
        assert_eq!(cam.snap_to_axis(2), 2);
        // Yaw is compared modulo a full turn.
        assert_eq!(
            aligned_axis(std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU, 0.0),
            Some(0)
        );
        assert_eq!(aligned_axis(-std::f32::consts::TAU, 0.0), Some(5));
    }

    #[test]
    fn dragging_the_axis_widget_orbits_like_dragging_the_view() {
        let mut cam = OrbitCam::default();
        let (yaw, pitch, target, dist) = (cam.yaw, cam.pitch, cam.target, cam.dist);
        cam.orbit(Vec2::new(50.0, -25.0));
        assert!((cam.yaw - (yaw - 50.0 * ORBIT_PER_PX)).abs() < 1e-6);
        assert!((cam.pitch - (pitch - 25.0 * ORBIT_PER_PX)).abs() < 1e-6);
        // Immediate, around the same target, at the same distance.
        assert!(!cam.step(1.0 / 60.0), "an orbit doesn't ease");
        assert_eq!(cam.target, target);
        assert_eq!(cam.dist, dist);
        // The widget's tips follow the view: after a quarter turn from the
        // front, +X points at the viewer (centre) and +Z to the side.
        let mut cam = OrbitCam::default();
        cam.snap_to_axis(5);
        while cam.step(0.1) {}
        let c = Pos2::new(100.0, 100.0);
        let tip = |cam: &OrbitCam, idx: usize| {
            axis_tips(&cam.camera().view(), c)
                .into_iter()
                .find(|t| t.0 == idx)
                .unwrap()
                .1
        };
        assert!((tip(&cam, 0) - c).x > 20.0, "front view: +X to the right");
        // A drag to the left brings what was on the right to the front,
        // as turning a globe by hand does.
        cam.orbit(Vec2::new(-std::f32::consts::FRAC_PI_2 / ORBIT_PER_PX, 0.0));
        assert!((tip(&cam, 0) - c).length() < 1.0, "{:?}", tip(&cam, 0));
        assert!((tip(&cam, 2) - c).x.abs() > 20.0);
        // The widget turns the same way, faster.
        let mut slow = OrbitCam::default();
        let mut fast = OrbitCam::default();
        slow.orbit(Vec2::new(10.0, 0.0));
        fast.orbit_by(Vec2::new(10.0, 0.0), WIDGET_ORBIT_PER_PX);
        let yaw = OrbitCam::default().yaw;
        assert!(fast.yaw < slow.yaw && slow.yaw < yaw);
    }

    /// Unity's Alt + left drag: what faces the viewer follows the pointer.
    #[test]
    fn orbit_drags_the_front_of_the_scene_with_the_pointer() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 360.0));
        let mut cam = OrbitCam::default();
        cam.snap_to_axis(5);
        while cam.step(0.1) {}
        // A point between the eye and the target: on the front of whatever
        // the view orbits.
        let front = cam.target + (cam.eye() - cam.target) * 0.25;
        let at = |cam: &OrbitCam| {
            Proj::new(&cam.camera(), (640, 360), rect)
                .project(front)
                .unwrap()
        };
        let start = at(&cam);
        cam.orbit(Vec2::new(60.0, 0.0));
        assert!(
            at(&cam).x > start.x + 5.0,
            "drag right: the front goes right"
        );
        let mut cam2 = cam;
        cam2.orbit(Vec2::new(0.0, 60.0));
        assert!(
            at(&cam2).y > at(&cam).y + 5.0,
            "drag down: the front goes down"
        );
        assert!(cam2.eye().y > cam.eye().y, "and the eye rises");
    }

    /// Unity's Alt + right drag: right or down zooms in, left or up out,
    /// whichever axis the drag is longer on; Shift is faster.
    #[test]
    fn zoom_drag_follows_the_longer_axis() {
        let mut cam = OrbitCam::default();
        let dist = cam.dist;
        cam.zoom_drag(Vec2::new(40.0, 3.0), false);
        assert!(cam.dist < dist, "right zooms in");
        assert!(!cam.step(1.0 / 60.0), "immediately");
        let near = cam.dist;
        cam.zoom_drag(Vec2::new(2.0, 40.0), false);
        assert!(cam.dist < near, "down zooms in");
        cam.zoom_drag(Vec2::new(-80.0, 5.0), false);
        cam.zoom_drag(Vec2::new(5.0, -80.0), false);
        assert!(cam.dist > dist, "left and up zoom out");
        let (mut a, mut b) = (OrbitCam::default(), OrbitCam::default());
        a.zoom_drag(Vec2::new(30.0, 0.0), false);
        b.zoom_drag(Vec2::new(30.0, 0.0), true);
        assert!(b.dist < a.dist, "Shift zooms faster");
        cam.zoom_drag(Vec2::new(-1.0e6, 0.0), false);
        assert_eq!(cam.dist, 600.0);
        cam.zoom_drag(Vec2::new(1.0e6, 0.0), false);
        assert_eq!(cam.dist, 0.3);
    }

    /// The flythrough the Scene view drives: soft starts and stops, a speed
    /// that grows while the keys are held, Shift for a boost.
    #[test]
    fn the_flythrough_eases_accelerates_and_coasts_to_a_stop() {
        let fwd = Vec3::new(0.0, 0.0, 1.0);
        let dt = 1.0 / 60.0;
        let mut cam = OrbitCam::default();
        let eye = cam.eye();
        assert!(cam.fly_step(fwd, dt, false));
        let first = cam.fly_velocity();
        assert!(
            first > 0.0 && first < cam.fly_speed,
            "a soft start: {first}"
        );
        for _ in 0..30 {
            cam.fly_step(fwd, dt, false);
        }
        let half_second = cam.fly_velocity();
        assert!(half_second > cam.fly_speed, "{half_second}");
        for _ in 0..90 {
            cam.fly_step(fwd, dt, false);
        }
        assert!(
            cam.fly_velocity() > half_second * 1.5,
            "held keys keep accelerating: {}",
            cam.fly_velocity()
        );
        // It went along the view, and the target with the eye.
        let view = OrbitCam::default().camera().view();
        let along = Vec3::new(view.m[2][0], view.m[2][1], view.m[2][2]);
        let moved = cam.eye() - eye;
        let len = moved.dot(moved).sqrt();
        assert!(close(moved * (1.0 / len), along, 1e-3), "{moved:?}");
        assert!(close(
            cam.eye() - cam.target,
            eye - OrbitCam::default().target,
            1e-3
        ));
        // Released: it coasts and stops, and the next start is slow again.
        let mut frames = 0;
        while cam.fly_step(Vec3::ZERO, dt, false) {
            frames += 1;
            assert!(frames < 600, "the flythrough must come to rest");
        }
        assert!(frames > 2, "a soft stop");
        assert_eq!(cam.fly_velocity(), 0.0);
        assert!(!cam.step(dt), "nothing left to ease");
        cam.fly_step(fwd, dt, false);
        assert!(cam.fly_velocity() < first * 1.01);
        // The acceleration is capped, and Shift multiplies the speed.
        let (mut slow, mut fast) = (OrbitCam::default(), OrbitCam::default());
        for _ in 0..3000 {
            slow.fly_step(fwd, dt, false);
            fast.fly_step(fwd, dt, true);
        }
        let top = slow.fly_speed * FLY_ACCEL_MAX;
        assert!((slow.fly_velocity() - top).abs() < top * 0.01);
        assert!((fast.fly_velocity() - top * FLY_BOOST).abs() < top * FLY_BOOST * 0.01);
        // A diagonal is no faster than a straight line.
        let (mut a, mut b) = (OrbitCam::default(), OrbitCam::default());
        for _ in 0..20 {
            a.fly_step(fwd, dt, false);
            b.fly_step(Vec3::new(1.0, 0.0, 1.0), dt, false);
        }
        assert!((a.fly_velocity() - b.fly_velocity()).abs() < 1e-3);
        // Stopping at once (the view lost the pointer).
        a.fly_stop();
        assert_eq!(a.fly_velocity(), 0.0);
    }

    /// GameObject › Align With View: an object given the view's rotation
    /// faces where the view looks.
    #[test]
    fn the_views_rotation_points_an_object_along_the_view() {
        for (yaw, pitch) in [(0.6, 0.45), (2.5, -0.3), (-1.2, 1.0), (0.0, 0.0)] {
            let mut cam = OrbitCam::default();
            cam.view_from(yaw, pitch);
            while cam.step(0.1) {}
            let rot = cam.rotation_deg();
            let m = Mat34::from_rotation_scale_translation(
                Vec3::new(
                    rot[0].to_radians(),
                    rot[1].to_radians(),
                    rot[2].to_radians(),
                ),
                Vec3::ONE,
                Vec3::ZERO,
            );
            let fwd = (cam.target - cam.eye()) * (1.0 / cam.dist);
            assert!(
                close(m.transform_dir(Vec3::new(0.0, 0.0, 1.0)), fwd, 0.02),
                "{yaw} {pitch}: {rot:?}"
            );
            let up = m.transform_dir(Vec3::new(0.0, 1.0, 0.0));
            assert!(up.y > 0.0, "the object stays upright: {up:?}");
        }
    }

    /// Arrow keys in an orthographic view pan it (moving along the view
    /// would show nothing).
    #[test]
    fn arrow_keys_pan_an_orthographic_view() {
        let mut cam = OrbitCam {
            ortho: true,
            ..OrbitCam::default()
        };
        let (eye, target) = (cam.eye(), cam.target);
        cam.pan_keys(Vec2::new(1.0, 0.0), 0.1, false);
        let moved = cam.target - target;
        assert!(moved.dot(moved) > 1e-4);
        let fwd = target - eye;
        assert!(moved.dot(fwd).abs() < 1e-2, "in the view plane");
        assert!(close(cam.eye() - eye, moved, 1e-3));
    }

    #[test]
    fn axis_widget_hit_test_prefers_the_front_tip_then_the_centre() {
        let c = Pos2::new(100.0, 100.0);
        // Off-axis: the centre is free and toggles the projection.
        let cam = OrbitCam::default();
        let tips = axis_tips(&cam.camera().view(), c);
        assert_eq!(axis_hit(&tips, c, c), Some(AxisHit::Center));
        for &(idx, p, _) in &tips {
            assert_eq!(axis_hit(&tips, c, p), Some(AxisHit::Tip(idx)));
        }
        assert_eq!(
            axis_hit(&tips, c, c + Vec2::new(0.0, 31.0)),
            Some(AxisHit::Disc)
        );
        assert_eq!(axis_hit(&tips, c, c + Vec2::new(0.0, 40.0)), None);
        // Looking from +Z: both Z tips sit on the centre and the front one
        // (+Z, toward the viewer) takes the click, so clicking it flips.
        let mut cam = OrbitCam::default();
        cam.snap_to_axis(2);
        while cam.step(0.1) {}
        let tips = axis_tips(&cam.camera().view(), c);
        assert_eq!(axis_hit(&tips, c, c), Some(AxisHit::Tip(2)));
        assert_eq!(cam.snap_to_axis(2), 5);
    }

    #[test]
    fn orthographic_keeps_the_target_plane_and_renders_what_it_projects() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 360.0));
        let mut cam = OrbitCam::default();
        let persp = Proj::new(&cam.camera(), (640, 360), rect);
        cam.ortho = true;
        let ortho_cam = cam.camera();
        let ortho = Proj::new(&ortho_cam, (640, 360), rect);
        let d = ortho_cam.eye - ortho_cam.target;
        assert!(d.dot(d).sqrt() >= ORTHO_MIN_PULL - 1.0, "the eye backs off");
        // The plane through the target keeps its size on screen.
        let view = cam.camera().view();
        let right = Vec3::new(view.m[0][0], view.m[0][1], view.m[0][2]);
        let up = Vec3::new(view.m[1][0], view.m[1][1], view.m[1][2]);
        for p in [cam.target, cam.target + right * 3.0, cam.target + up * -2.0] {
            let (a, b) = (persp.project(p).unwrap(), ortho.project(p).unwrap());
            assert!((a - b).length() < 0.5, "{a:?} vs {b:?}");
        }
        // Parallel: a point 5 m behind the target lands (almost) where its
        // front counterpart does; in perspective it moves toward the centre.
        let fwd = ortho.forward();
        let (front, back) = (
            cam.target + right * 3.0,
            cam.target + right * 3.0 + fwd * 5.0,
        );
        let shift = |p: &Proj| (p.project(front).unwrap() - p.project(back).unwrap()).length();
        assert!(shift(&ortho) < 1.0, "{}", shift(&ortho));
        assert!(shift(&persp) > 20.0, "{}", shift(&persp));

        // The renderer's camera over the scaled world projects the same
        // pixels as the overlay camera does over the real one.
        let rc = cam.render_cam();
        let drawn = Proj::new(&rc.camera, (640, 360), rect);
        for p in [cam.target, back, Vec3::new(3.0, -1.0, 7.0)] {
            let (a, b) = (
                ortho.project(p).unwrap(),
                drawn.project(rc.world.transform_point(p)).unwrap(),
            );
            assert!((a - b).length() < 0.5, "{p:?}: {a:?} vs {b:?}");
        }
        // Depth stays well resolved: the target is one render unit away.
        assert!((drawn.depth(rc.world.transform_point(cam.target)) - 1.0).abs() < 1e-3);
        // Fog ranges shift by the pull-back and scale with the world.
        let fog = rc.fog(trino_core::Fog {
            color: trino_core::Color::rgb(0, 0, 0),
            near: 10.0,
            far: 20.0,
        });
        let at = |w: f32| (w + rc.pull) * rc.scale;
        assert!((fog.near - at(10.0)).abs() < 1e-6 && (fog.far - at(20.0)).abs() < 1e-6);
        // Perspective draws as is.
        cam.ortho = false;
        let rc = cam.render_cam();
        assert_eq!(rc.scale, 1.0);
        assert_eq!(rc.camera.eye, cam.eye());
        // Zooming an orthographic view changes what the overlay camera
        // shows (the view's cache key reads it).
        cam.ortho = true;
        let before = cam.camera();
        cam.zoom(500.0);
        while cam.step(0.1) {}
        assert!(cam.camera().fov_y < before.fov_y);
    }

    #[test]
    fn drops_land_near_what_an_orthographic_view_looks_at() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 360.0));
        let mut cam = OrbitCam::default();
        cam.focus(Vec3::new(2.0, 1.0, 3.0), 1.0);
        cam.snap_to_axis(5);
        while cam.step(0.1) {}
        assert!(close(cam.target, Vec3::new(2.0, 1.0, 3.0), 1e-3));
        cam.ortho = true;
        let proj = Proj::new(&cam.camera(), (640, 360), rect);
        // Above and below the horizon of a front view: both land on the
        // plane through the target, under the cursor.
        for y in [100.0, 260.0] {
            let at = Pos2::new(400.0, y);
            let p = drop_point(&proj, at, &cam);
            let d = p - cam.target;
            assert!(d.dot(d).sqrt() < cam.dist * 2.0, "{y}: {p:?}");
            assert!((proj.project(p).unwrap() - at).length() < 0.5);
        }
        // Looking down, the ground under the cursor wins.
        cam.snap_to_axis(1);
        while cam.step(0.1) {}
        let proj = Proj::new(&cam.camera(), (640, 360), rect);
        let p = drop_point(&proj, Pos2::new(300.0, 200.0), &cam);
        assert!(p.y.abs() < 1e-3, "{p:?}");
        // Perspective keeps the ground hit wherever it is.
        cam.ortho = false;
        cam.snap_to_axis(5);
        while cam.step(0.1) {}
        let proj = Proj::new(&cam.camera(), (640, 360), rect);
        let p = drop_point(&proj, Pos2::new(320.0, 190.0), &cam);
        assert!(p.y.abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn fly_mode_looks_around_the_eye_and_moves_along_the_view() {
        let mut cam = OrbitCam::default();
        let eye = cam.eye();
        let view = cam.camera().view();
        let right = Vec3::new(view.m[0][0], view.m[0][1], view.m[0][2]);
        let fwd = Vec3::new(view.m[2][0], view.m[2][1], view.m[2][2]);
        // Mouselook: the eye stays, mouse right turns right, mouse up looks up.
        cam.look(Vec2::new(80.0, 0.0));
        assert!(close(cam.eye(), eye, 1e-3));
        let new_fwd = (cam.target - cam.eye()) * (1.0 / cam.dist);
        assert!(new_fwd.dot(right) > 0.05, "{new_fwd:?}");
        let before = (cam.target - cam.eye()).y;
        cam.look(Vec2::new(0.0, -40.0));
        assert!((cam.target - cam.eye()).y > before, "looks up");
        assert!(!cam.step(1.0 / 60.0), "fly mode doesn't ease");

        // W: forward along the view vector at fly speed; D: right; E: up.
        let mut cam = OrbitCam::default();
        let (eye, target) = (cam.eye(), cam.target);
        cam.fly(Vec3::new(0.0, 0.0, 1.0), 0.5, false);
        let moved = cam.eye() - eye;
        assert!(close(moved, fwd * (cam.fly_speed * 0.5), 1e-3), "{moved:?}");
        assert!(
            close(cam.target - target, moved, 1e-4),
            "target travels along"
        );
        let eye = cam.eye();
        cam.fly(Vec3::new(1.0, 0.0, 0.0), 1.0, false);
        assert!(close(cam.eye() - eye, right * cam.fly_speed, 1e-3));
        let eye = cam.eye();
        cam.fly(Vec3::new(0.0, -1.0, 0.0), 1.0, true);
        assert!(close(
            cam.eye() - eye,
            Vec3::new(0.0, -cam.fly_speed * FLY_BOOST, 0.0),
            1e-3
        ));
        // The wheel sets the speed, within limits.
        let speed = cam.fly_speed;
        cam.fly_speed_scroll(100.0);
        assert!(cam.fly_speed > speed);
        cam.fly_speed_scroll(-1.0e6);
        assert_eq!(cam.fly_speed, FLY_SPEED_RANGE.0);

        // Flying takes over from an ease in progress instead of fighting it.
        let mut cam = OrbitCam::default();
        cam.focus(Vec3::new(5.0, 0.0, 5.0), 1.0);
        cam.fly(Vec3::new(0.0, 0.0, 1.0), 0.1, false);
        let (eye, target) = (cam.eye(), cam.target);
        while cam.step(0.1) {}
        assert!(close(cam.eye(), eye, 1e-4) && close(cam.target, target, 1e-4));
    }

    #[test]
    fn framing_an_object_makes_it_the_orbit_pivot() {
        let mut cam = OrbitCam::default();
        // Framing an object makes it the orbit centre: orbiting afterwards
        // turns around it, at the same distance.
        let center = Vec3::new(4.0, 1.0, -3.0);
        cam.focus(center, 1.0);
        while cam.step(0.1) {}
        cam.orbit(Vec2::new(120.0, 30.0));
        assert!(close(cam.target, center, 1e-3));
        let d = cam.eye() - center;
        assert!((d.dot(d).sqrt() - cam.dist).abs() < 1e-3);
    }

    #[test]
    fn projection_helpers_reject_points_behind_and_hit_the_ground() {
        let proj = front_proj();
        let c = proj.project(Vec3::ZERO).unwrap();
        assert!((c.x - 160.0).abs() < 1e-3 && (c.y - 120.0).abs() < 1e-3);
        assert!(proj.project(Vec3::new(0.0, 0.0, -20.0)).is_none(), "behind");
        assert!((proj.depth(Vec3::ZERO) - 10.0).abs() < 1e-3);
        assert!(close(proj.forward(), Vec3::new(0.0, 0.0, 1.0), 1e-4));
        // Y is up in the world and down on screen.
        assert!(proj.project(Vec3::new(0.0, 1.0, 0.0)).unwrap().y < c.y);
        // World size of 100 px doubles at twice the depth.
        let near = proj.world_per_px(Vec3::ZERO, 100.0);
        let far = proj.world_per_px(Vec3::new(0.0, 0.0, 10.0), 100.0);
        assert!((far / near - 2.0).abs() < 1e-3);
        // A ray below the horizon meets y = -1 in front; the centre ray is parallel.
        let g = proj.ground_point(Pos2::new(160.0, 200.0), -1.0).unwrap();
        assert!((g.y + 1.0).abs() < 1e-4 && g.z > -10.0);
        assert!(proj.ground_point(Pos2::new(160.0, 120.0), -1.0).is_none());
        assert!(
            proj.ground_point(Pos2::new(160.0, 20.0), -1.0).is_none(),
            "behind"
        );
    }

    #[test]
    fn affine_inverse_and_box_wireframe() {
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.3, -0.7, 1.1),
            Vec3::new(2.0, 0.5, 1.5),
            Vec3::new(4.0, -2.0, 7.0),
        );
        let p = Vec3::new(0.25, -1.5, 3.0);
        let back = inverse(&m).transform_point(m.transform_point(p));
        assert!(close(back, p, 1e-4), "{back:?}");
        assert!(close(translation(&m), Vec3::new(4.0, -2.0, 7.0), 1e-6));
        // A singular matrix inverts to zero instead of NaN.
        let z = inverse(&Mat34 { m: [[0.0; 4]; 3] });
        assert!(z.m.iter().flatten().all(|v| v.is_finite()));

        let proj = front_proj();
        assert_eq!(
            box_lines(&proj, &Mat34::IDENTITY, [-1.0; 3], [1.0; 3]).len(),
            12
        );
        // A box straddling the eye loses the edges it cannot project.
        let around_eye = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(0.0, 0.0, -10.0),
        );
        assert!(box_lines(&proj, &around_eye, [-1.0; 3], [1.0; 3]).len() < 12);
        // A flat plane stays clickable (thickened).
        let t = ray_obb(
            Vec3::new(0.0, 5.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
            &Mat34::IDENTITY,
            [-1.0, 0.0, -1.0],
            [1.0, 0.0, 1.0],
        );
        assert!((t.unwrap() - 4.99).abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn ray_hits_box_in_front() {
        let m =
            Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(0.0, 0.0, 5.0));
        let t = ray_obb(
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 1.0),
            &m,
            [-0.5; 3],
            [0.5; 3],
        )
        .unwrap();
        assert!((t - 4.5).abs() < 1e-3);
        assert!(
            ray_obb(
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                &m,
                [-0.5; 3],
                [0.5; 3]
            )
            .is_none()
        );
    }
}
