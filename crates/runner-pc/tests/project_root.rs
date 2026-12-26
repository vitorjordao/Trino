//! `trino_runner_pc::project_root!()` (issue #283): returns
//! `<CARGO_MANIFEST_DIR>/..` during development and an empty path when
//! `TRINO_PACKAGED=1` so the build machine's directory is never embedded in
//! the shipped executable.

use std::path::Path;
use std::process::Command;

fn rustc() -> String {
    std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into())
}

#[test]
fn project_root_macro_drops_manifest_dir_in_packaged_builds_and_keeps_it_in_dev() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let macro_file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/project_root.rs");
    let src = dir.path().join("check.rs");
    let macro_path = macro_file.display().to_string().replace('\\', "/");
    std::fs::write(
        &src,
        format!(
            "#[path = \"{macro_path}\"]\n\
             mod pr;\n\
             fn main() {{\n\
                 let root = project_root!();\n\
                 print!(\"{{}}\", root.display());\n\
             }}\n"
        ),
    )
    .unwrap();

    let secret = "/secret/build-machine/my-game/pc";

    // 1. Packaged (`TRINO_PACKAGED=1`, optimized as `--profile dist` does):
    //    prints empty path and leaves zero bytes of `CARGO_MANIFEST_DIR` in the binary.
    let pkg_exe = dir
        .path()
        .join(format!("packaged{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(rustc())
        .args(["--edition", "2024", "-C", "opt-level=3", "-o"])
        .arg(&pkg_exe)
        .arg(&src)
        .env("CARGO_MANIFEST_DIR", secret)
        .env("TRINO_PACKAGED", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(&pkg_exe).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    let bytes = std::fs::read(&pkg_exe).unwrap();
    assert!(
        !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "packaged binary still embeds CARGO_MANIFEST_DIR `{secret}`"
    );

    // 2. Development (no `TRINO_PACKAGED`): returns `<CARGO_MANIFEST_DIR>/..`.
    let dev_exe = dir
        .path()
        .join(format!("dev{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(rustc())
        .args(["--edition", "2024", "-o"])
        .arg(&dev_exe)
        .arg(&src)
        .env("CARGO_MANIFEST_DIR", secret)
        .env_remove("TRINO_PACKAGED")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(&dev_exe).output().unwrap();
    assert!(run.status.success());
    let printed = String::from_utf8_lossy(&run.stdout).replace('\\', "/");
    assert_eq!(printed, format!("{secret}/.."));
}
