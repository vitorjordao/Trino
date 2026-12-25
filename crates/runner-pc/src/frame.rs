//! The per-frame body every PC host shares: [`run`](crate::run)'s window
//! loop, `apps/pc`'s own loop and the [headless harness](crate::headless).
//!
//! What differs between them stays with each host: where the input comes
//! from (devices, a recording, a bot, a netplay session), what happens to the
//! requests a game makes (rebinding, display, saves), and the clock. What a
//! frame does with the game is here once, so the three can't drift apart:
//! the asset groups pumped, the update, the player's access settings applied,
//! the render, each in its trace zone.
//!
//! Generic over the game and the update hook: no dynamic dispatch and no
//! allocation added to a frame.

use std::path::Path;
use std::time::Instant;

use trino_core::Game;
use trino_platform_pc::{FrameMeter, PcAudio, PcPlatform, PcRenderer};

use crate::GroupLoader;

/// What a frame that took `elapsed` seconds is to the game: the update's
/// `dt` (cut at `max_dt`, or `TRINO_FIXED_DT`'s `fixed`) and the uncut time
/// for `PcPlatform::set_frame_seconds`: `None` under a fixed step and in a
/// replay, whose frames don't last what this machine's clock says.
pub fn clock(elapsed: f32, max_dt: f32, fixed: Option<f32>, replay: bool) -> (f32, Option<f32>) {
    let dt = fixed.unwrap_or_else(|| trino_core::frame_time::frame_dt(elapsed, max_dt));
    (dt, (fixed.is_none() && !replay).then_some(elapsed))
}

/// The host's clocks for one [`game_frame`]: µs of update and of render.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameTimes {
    pub update_us: u32,
    pub render_us: u32,
}

/// One frame of `game`: pump `groups` (zone `groups`), run `update` (zone
/// `update`; the host's own: a plain `update_with`, a netplay session, a
/// hot-reloaded dylib, with whatever records it), then apply the player's
/// access settings and render (zone `render`) unless `render` is false.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn game_frame<G: Game + ?Sized>(
    groups: Option<&mut GroupLoader>,
    renderer: &mut PcRenderer,
    audio: &mut PcAudio,
    platform: &mut PcPlatform,
    game: &mut G,
    update: impl FnOnce(&mut G, &mut PcPlatform, &mut PcAudio),
    render: bool,
) -> GameTimes {
    if let Some(groups) = groups {
        let zone = trino_core::trace::Zone::begin("groups");
        groups.pump(renderer, audio, platform);
        zone.end();
    }
    let zone = trino_core::trace::Zone::begin("update");
    let t_update = Instant::now();
    update(game, platform, audio);
    zone.end();
    let update_us = micros_since(t_update);
    if !render {
        return GameTimes {
            update_us,
            render_us: 0,
        };
    }
    let zone = trino_core::trace::Zone::begin("render");
    let t_render = Instant::now();
    renderer.apply_access(&trino_core::Platform::access(platform));
    game.render(renderer);
    let render_us = micros_since(t_render);
    zone.end();
    GameTimes {
        update_us,
        render_us,
    }
}

/// The frame just drawn into `meter`: its stats, GPU T&L rejects, memory,
/// pipelines built and post passes (the `TRINO_FRAME:` line's sums).
#[inline]
pub fn record_frame(meter: &mut FrameMeter, renderer: &PcRenderer, platform: &PcPlatform) {
    meter.record(
        &trino_core::Renderer::stats(renderer),
        &renderer.pc_gpu_rejects(),
    );
    meter.record_memory(&trino_core::Platform::memory(platform));
    let times = renderer.frame_times();
    meter.record_pipes(times.pipelines);
    meter.record_post(times.post_passes, times.bloom_levels);
}

/// `TRINO_SCREENSHOT=<x.png>`: the frame just drawn, written and reported
/// (`TRINO_SCREENSHOT: <path>`). Nothing without the variable.
pub fn screenshot_from_env(renderer: &PcRenderer) {
    let Ok(path) = std::env::var("TRINO_SCREENSHOT") else {
        return;
    };
    let (w, h) = renderer.internal_size();
    let rgba = renderer.read_offscreen();
    match crate::write_png(Path::new(&path), w, h, &rgba) {
        Ok(()) => println!("TRINO_SCREENSHOT: {path}"),
        Err(e) => eprintln!("TRINO_SCREENSHOT {path}: {e}"),
    }
}

/// µs since `t0`, saturated.
pub(crate) fn micros_since(t0: Instant) -> u32 {
    t0.elapsed().as_micros().min(u32::MAX as u128) as u32
}
