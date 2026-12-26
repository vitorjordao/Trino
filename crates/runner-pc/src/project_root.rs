/// Project root for `RunConfig::new` in a desktop host (`pc/src/main.rs`):
/// `<CARGO_MANIFEST_DIR>/..` during development, and an empty path when
/// compiled by `cargo xtask package pc` (`TRINO_PACKAGED=1`) so the build
/// machine's folder is not embedded in the shipped executable (issue #283).
#[macro_export]
macro_rules! project_root {
    () => {
        match ::core::option_env!("TRINO_PACKAGED") {
            Some(_) => ::std::path::PathBuf::new(),
            None => ::std::path::Path::new(::core::env!("CARGO_MANIFEST_DIR")).join(".."),
        }
    };
}
