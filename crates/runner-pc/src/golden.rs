//! A game's own golden images (feature `golden`, issue #202): a frame of a
//! [`Headless`] run compared with a PNG committed in the project, within a
//! [`Tolerance`], and rewritten with `TRINO_BLESS=1`.
//!
//! ```ignore
//! // pc/tests/golden.rs, with `trino-runner-pc = { .., features = ["golden"] }`
//! // under [dev-dependencies]: the game's own build doesn't carry it.
//! use trino_runner_pc::golden::{Goldens, headless_or_skip};
//! use trino_runner_pc::headless::{AssetSource, HeadlessConfig, PlayersInput, SimProfile};
//!
//! #[test]
//! fn the_title_screen() {
//!     let root = trino_runner_pc::project_root!();
//!     let cfg = HeadlessConfig::new("my-game", SimProfile::N64)
//!         .assets(AssetSource::bake(root.join("assets"), root.join("target/golden/assets")));
//!     let Some(mut run) = headless_or_skip(cfg, my_game::MyGame::new) else {
//!         return;
//!     };
//!     for _ in 0..30 {
//!         run.step(&PlayersInput::NONE);
//!     }
//!     Goldens::new(&root, "pc").check("title", &run.frame()).unwrap();
//! }
//! ```
//!
//! The golden is `<root>/tests/golden/pc/title.png`; a frame that is too far
//! from it is written to `tests/golden/pc/actual/`, with a picture of the
//! difference. The names listed in `trino.toml`'s `[test] pc_goldens` must
//! all be compared by some test, or `cargo trino test pc` fails.
//!
//! The comparison is the `trino-golden` crate's, the one the console and
//! browser goldens go through.

pub use trino_golden::*;

use trino_core::{Game, Vec2};

use crate::headless::{Frame, Headless, HeadlessConfig, HeadlessError};

impl Picture for Frame {
    fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }
    fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// [`Headless::new`] for a test: `None` on a machine without a GPU adapter
/// (the test returns, and says so), a panic where `TRINO_REQUIRE_GPU` is set,
/// and a panic for any other failure.
pub fn headless_or_skip<G: Game>(
    cfg: HeadlessConfig,
    make: impl FnOnce(Vec2) -> G,
) -> Option<Headless<G>> {
    match Headless::new(cfg, make) {
        Ok(run) => Some(run),
        Err(e @ HeadlessError::NoGpu(_)) => {
            assert!(
                std::env::var_os("TRINO_REQUIRE_GPU").is_none(),
                "{e} (TRINO_REQUIRE_GPU is set)"
            );
            eprintln!("skipping: {e}");
            log("skipped: no GPU adapter");
            None
        }
        Err(e) => panic!("{e}"),
    }
}
