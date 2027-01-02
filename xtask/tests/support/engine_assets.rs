//! The engine's own `assets/`, baked once for a whole test binary: a clean
//! bake is seconds of CPU, and `engine_checks` asks for one in most of its
//! tests. Without the old street (issue #361, `docs/OLD_STREET.md`): it is
//! bigger than all the rest together, and only its own tests draw it.
//!
//! A test that changes what is baked, or what bakes it, bakes its own.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use trino_asset_pipeline::profile::{Profile, select};
use trino_asset_pipeline::{Manifest, Platform, bake_all};

const LEFT_OUT: &str = "old_street";

/// The folder of this binary's one bake of `<root>/assets` for `platform`.
pub fn engine_assets(root: &Path, platform: Platform) -> &'static Path {
    static DIR: OnceLock<(Platform, PathBuf)> = OnceLock::new();
    let (of, dir) = DIR.get_or_init(|| {
        let assets = root.join("assets");
        let all = Manifest::load(&assets.join("manifest.toml")).unwrap_or_else(|e| panic!("{e}"));
        let mut groups = all.group_names();
        groups.retain(|g| !g.starts_with(LEFT_OUT));
        // For the process, from here on: every manifest it loads is this one.
        select(Some(Profile {
            name: "tests".into(),
            groups,
        }));
        let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("engine-assets")
            .join(env!("CARGO_CRATE_NAME"));
        let _ = std::fs::remove_dir_all(&out);
        bake_all(&assets, platform, &out).unwrap_or_else(|e| panic!("{e}"));
        (platform, out)
    });
    assert_eq!(*of, platform, "one platform for each test binary");
    dir
}
