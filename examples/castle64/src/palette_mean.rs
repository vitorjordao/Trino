//! The `palette mean` golden (issue #367, ADR 0123): a baked palette model on
//! the consoles, whose vertices hold each entry's mean color, drawn, probed and
//! kept as `tests/golden/{n64,3ds}/palette_mean.png`. The PC's side of
//! palettes is [`crate::surface_palette`], which draws the arrays themselves.

use trino_core::{
    Color, DEFAULT_LIGHT, GroupId, ModelId, ModelParams, Shading, Transform3, Vec2, Vec3,
};

use crate::selftest::{
    GroupHost, ProbeDraw, ProbeScene, load_until_ready, probe_camera, probe_frames,
};

/// The group of the consoles' palette wall (`[models.selftest_palette]`, made
/// by `tools/palette_wall.py` with `surfaces/selftest-console`).
pub const GROUP: GroupId = GroupId::from_name("selftest_palette");
/// What the wall's `walls` tint group is drawn in (color slot 1).
pub const TINT: Color = Color::rgb(96, 160, 255);
/// Its squares from the left: plaster in that tint, brick, moss, brick at 0.6
/// occlusion and moss under full dirt, as the consoles' bake folds each
/// entry's mean color into the vertices.
pub const COLORS: [[u8; 3]; 5] = [
    [84, 141, 224],
    [200, 96, 48],
    [64, 168, 80],
    [120, 58, 29],
    [24, 63, 30],
];
/// The distance between two squares' middles.
pub const STEP: f32 = 0.32;
/// A framebuffer's 16 bits and its dither.
const TOLERANCE: u8 = 12;

/// The consoles' palette wall, left on the screen for the host to keep as a
/// golden (`tests/golden/{n64,3ds}/palette_mean.png`); unload
/// [`GROUP`] after. Each square must have its color where the frame
/// can be read back (`Ok(false)` where it can't). Consoles only: the PC and
/// the Web bake no such model.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn picture(host: &mut dyn GroupHost) -> Result<bool, &'static str> {
    load_until_ready(host, GROUP)?;
    let renderer = host.parts().0;
    let caps = *renderer.caps();
    let screen = Vec2::new(caps.screen_width as f32, caps.screen_height as f32);
    let scene = ProbeScene {
        camera: probe_camera(),
        light: &DEFAULT_LIGHT,
        post: None,
    };
    let mut probes = [(0.0, 0.0); 5];
    for (i, probe) in probes.iter_mut().enumerate() {
        let at = Vec3::new((i as f32 - 2.0) * STEP, 0.0, 0.0);
        let p = scene
            .camera
            .world_to_screen(at, screen)
            .ok_or("palette mean: a square is not in the picture")?;
        *probe = (p.x, p.y);
    }
    let mut palette = [Color::WHITE; 4];
    palette[0] = TINT;
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        palette: Some(palette),
        ..ModelParams::DEFAULT
    };
    let draws = [ProbeDraw {
        model: ModelId::from_path("models/selftest_palette"),
        at: &Transform3::default(),
        params: &params,
    }];
    let mut seen = [Color::BLACK; 5];
    if !probe_frames(renderer, &scene, &draws, &probes, &mut seen) {
        return Ok(false);
    }
    for (got, [r, g, b]) in seen.into_iter().zip(COLORS) {
        let off = got
            .r
            .abs_diff(r)
            .max(got.g.abs_diff(g))
            .max(got.b.abs_diff(b));
        if off > TOLERANCE {
            return Err("palette mean: a square has not its entry's mean color");
        }
    }
    Ok(true)
}
