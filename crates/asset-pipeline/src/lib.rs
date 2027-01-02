//! # trino-asset-pipeline
//!
//! Bakes master assets into per-platform native data, shared by `xtask`,
//! the PC app (bake-on-start in dev) and the editor (Fase 3).
//!
//! ## Model
//!
//! - Masters live in `assets/shared/`; `assets/<platform>/` holds overrides.
//!   Resolution rule: override wins, else shared, else **error** — never a
//!   silent fallback.
//! - `assets/manifest.toml` declares every asset under a **logical path**
//!   (`sprites/player`). The handle is `trino_core::asset_id(logical_path)`,
//!   computed identically at compile time (games), bake time (here) and load
//!   time (platforms). The bake fails on hash collisions.
//! - Formats are per-platform; a format the target cannot represent is a
//!   bake error (e.g. RGBA8 texture on N64).
//!
//! Baked output goes to `<out_dir>/` as `<hash-hex>.sprite` / `.sound`
//! plus `index.toml` (the manifest of what was baked, used by loaders and
//! by snapshot tests).

pub mod access;
pub mod anim;
pub mod anim_compress;
pub mod anim_graph;
pub mod ao;
pub mod art;
pub mod audio;
pub mod bake;
pub mod bend;
mod camera_check;
pub mod collision;
pub mod console_models;
pub mod editor_config;
pub mod face;
pub mod font;
pub mod groups;
pub mod humanoid;
pub mod humanoid_fit;
pub mod i18n;
pub mod impostor;
pub mod intake;
pub mod loader;
pub mod lods;
pub mod lut;
pub mod lz4;
pub mod manifest;
pub mod memory;
pub mod model;
pub mod net;
pub mod origin;
pub mod paint;
pub mod palette;
pub mod par;
pub mod particles;
pub mod plant_paint;
pub mod primitive;
pub mod products;
pub mod profile;
pub mod quality;
pub mod record;
pub mod relief;
pub mod resolve;
pub mod rig;
pub mod saves;
pub mod scene_check;
pub mod services;
pub mod ship;
pub mod simplify;
pub mod springs;
pub mod stamp;
pub mod story;
pub mod texel;
pub mod texture;
pub mod tier;
pub mod topology;
pub mod trim;
pub mod tuning;
pub mod ui;
#[cfg(feature = "watch")]
pub mod watch;

pub use ao::{AoBake, AoDecl, bake_vertex_ao};
pub use bake::{
    BakeError, BakeOptions, BakeReport, Blocks, bake_all, bake_all_with, bake_for_run,
    bake_recorded, bake_with_options,
};
pub use bake::{decode_master, decode_png};
pub use font::{BakedFont, FontDecl, bake_font};
pub use groups::{BundleBuilder, Compression, GroupDecl};
pub use loader::{
    AssetError, BundleLoad, CompressedSprite, LoadedAssets, LoadedBlob, LoadedFont, LoadedModel,
    LoadedSound, LoadedSprite, generated_lods, load_boot, load_boot_report, load_dir,
    load_dir_report, parse_baked, texture_formats,
};
pub use manifest::{Manifest, Platform};
pub use model::{
    MeshData, ModelMapsMap, ModelOptions, SkinBudget, SubmeshData, SurfFacts, bake_model,
    bake_model_tmdl, bake_scene, bake_scene_for, clip_names, compression_report, file_masks,
    gltf_buffers, gltf_map_names, joint_names, joints, manifest_model_bounds, manifest_model_facts,
    maps_by_submesh, material_names, platform_model_facts, surf_facts,
};
pub use primitive::{Pivot, Primitive, Shape};
pub use record::BakeMode;
pub use resolve::resolve_source;
pub use stamp::{Baked, bake_and_stamp, bake_changed_and_stamp, bake_if_stale, bake_if_stale_on};
pub use texture::{BcFormat, N3dsFormat, N64Format};
pub use tier::{TierBlob, tier_twins};
