//! # trino-render-wgpu
//!
//! The engine's wgpu renderer, shared by two backends: `trino-platform-pc`
//! (a winit window on Vulkan/Metal/DX12/GL) and `trino-platform-web` (a
//! canvas on WebGPU, or WebGL2 where the browser has no WebGPU).
//!
//! Rendering always goes through an internal offscreen framebuffer at the
//! resolution of the active [`SimProfile`] (320x240 for N64, 400x240 for
//! 3DS), then blits to the window or canvas with nearest-neighbor integer
//! upscaling — the foundation of the console-simulation modes and of
//! golden-image tests (which read the offscreen target back instead of
//! presenting it).

pub mod dynres;
/// MEASUREMENT ONLY (package 7, not committed): 1 no parallax, 2 no levels.
pub static BENCH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub mod frame_report;
pub mod pacing;
pub mod quality;
pub mod renderer;
pub mod sim;
pub mod trace_host;
#[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
pub mod tracy;

pub use frame_report::{FrameLog, FrameMeter, FrameSample, QualityNote};
pub use renderer::debug_view::{
    parse_range as parse_view_range, parse_view, view_named, view_says,
};
pub use renderer::{
    AoView, Bench, Calibration, CompressedFormat, MSAA_SAMPLES, MemoryPolicy, MeshUpload,
    N64Estimate, PaletteArray, PcFrameTimes, PcRenderer, PendingRead, PostView, RendererError,
    ShadowView, SpriteAlpha, SpriteMemory, StereoView, VideoMemory, WebBackend,
};
pub use sim::SimProfile;
