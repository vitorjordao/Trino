//! The street's scene, compiled in: the whole one on the PC and the Web
//! (`street_pc.rs`), the light copy on the consoles (`street_n64.rs`).

/// What an exported street leaves out when it has none.
#[allow(dead_code)]
mod defaults {
    pub const DOORS: &[trino_core::DoorDef] = &[];
    pub const CELL_ENVS: &[(u8, trino_core::vis::CellEnv)] = &[];
    pub const fn surface_sets() -> trino_core::SurfaceSets<'static> {
        trino_core::SurfaceSets::NONE
    }
    pub const WIND: Option<trino_core::wind::Wind> = None;
    pub static PLANTS: trino_core::foliage::PlantList = trino_core::foliage::PlantList {
        blobs: &[],
        cell: trino_core::vis::NO_CELL,
    };
}

/// `cargo xtask scene export scenes/old-street.scene.ron
/// examples/old-street/src/street_pc.rs`, and with `--platform n64` for
/// `street_n64.rs` (the 3DS takes the same variants). `xtask/tests/scene_codegen.rs` holds
/// both to the scene.
#[allow(clippy::all, dead_code, unused_imports)]
#[rustfmt::skip]
pub mod code {
    // Shadowed by the file's own constants of the same names.
    pub use super::defaults::*;
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    include!("street_n64.rs");
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    include!("street_pc.rs");
}
