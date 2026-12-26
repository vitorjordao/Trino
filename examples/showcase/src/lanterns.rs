//! `scenes/lanterns.scene.ron` as exported code: twenty lamps, and the ones
//! the target picks for the frame (issue #176, ADR 0088). A test picture
//! (`xtask/tests/scene_lights.rs`, the browser self-test's `scene_lights`
//! golden), left out of the consoles' builds.
//!
//! ```text
//! cargo xtask scene export scenes/lanterns.scene.ron examples/showcase/src/lanterns_gen.rs
//! ```

use trino_core::{LightPicker, LightView, Mat34, Renderer, Vec2, scene};

// (`include!` keeps the generated file out of rustfmt's reach.)
#[allow(clippy::all)]
mod gen_code {
    include!("lanterns_gen.rs");
}
pub use gen_code::*;

/// Draw the scene from its camera once.
pub fn frame(r: &mut dyn Renderer) {
    let caps = *r.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let mut lamps = LightPicker::new();
    let sources = trino_core::node_lights(NODES, LIGHTS, &Mat34::IDENTITY, u64::MAX);
    lamps.pick(
        &LightView::new(&CAMERA, screen),
        &caps,
        f32::INFINITY,
        sources,
    );
    r.begin_frame(CLEAR);
    r.set_camera(&CAMERA);
    r.set_light(&LIGHT);
    r.set_linear_light(LINEAR_LIGHT.as_ref());
    lamps.apply(r);
    scene::draw_nodes(r, NODES, &Mat34::IDENTITY, 0.0, CAMERA.eye);
    r.end_frame();
}
