//! The managed install: clone, build, launcher, menu entry, record, update,
//! uninstall.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::build::{self, Build};
use crate::git::{self, LOCAL, LONG, git};
use crate::layout::Layout;
use crate::record::InstallRecord;
use crate::update::{
    Applied, ApplyOptions, Probe, UpdateState, UpdateStatus, apply, check, engine_state,
};

/// The branch an install falls back to when its own is deleted upstream.
const MAIN: &str = "main";

/// What [`install`] needs.
#[derive(Clone, Debug)]
pub struct InstallOptions {
    /// Where the engine comes from (a URL or a local path).
    pub url: String,
    /// The branch to follow.
    pub channel: String,
    /// The `cargo` the launcher puts on `PATH` and the record keeps.
    pub cargo: PathBuf,
    pub build: Build,
    /// Write the application menu entry and icon (Linux).
    pub desktop: bool,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Write `text` to `path` through a temporary file, creating the folder;
/// `exec` sets the unix execute bits.
pub(crate) fn write_file(path: &Path, text: &str, exec: bool) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    if exec {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("cannot make {} executable: {e}", tmp.display()))?;
    }
    #[cfg(not(unix))]
    let _ = exec;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot write {}: {e}", path.display())
    })
}

/// `name` on `PATH`, with `.exe` on Windows.
fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    std::env::split_paths(&paths)
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

/// The `cargo` to build with: `$CARGO`, else the one on `PATH`, else
/// `~/.cargo/bin/cargo`, else plain `cargo`.
pub fn default_cargo() -> PathBuf {
    if let Some(c) = std::env::var_os("CARGO").filter(|c| !c.is_empty()) {
        return PathBuf::from(c);
    }
    if let Some(p) = find_in_path("cargo") {
        return p;
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if let Some(home) = home {
        let p = Path::new(&home)
            .join(".cargo")
            .join("bin")
            .join(if cfg!(windows) { "cargo.exe" } else { "cargo" });
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("cargo")
}

/// A bare program name (`cargo`) resolved on `PATH`; a path stays as it is.
pub fn resolve_cargo(cargo: &Path) -> PathBuf {
    let bare = cargo.parent().is_none_or(|p| p.as_os_str().is_empty());
    if bare && let Some(found) = cargo.to_str().and_then(find_in_path) {
        return found;
    }
    cargo.to_path_buf()
}

fn cargo_dir(cargo: &Path) -> Option<&Path> {
    cargo.parent().filter(|d| !d.as_os_str().is_empty())
}

/// Escape for the inside of a `"..."` string in `sh`.
fn sh_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The launcher's text: sets `TRINO_ENGINE`, puts cargo's folder first on
/// `PATH` (the editor builds and runs games with it) and runs the editor.
/// `unix` picks a `sh` script, else a Windows `.cmd`.
pub fn launcher_text(unix: bool, engine: &Path, binary: &Path, cargo_dir: Option<&Path>) -> String {
    if unix {
        let mut s = String::from(
            "#!/bin/sh\n# Trino Editor launcher, written by `cargo xtask install`. Edits are overwritten on update.\n",
        );
        s.push_str(&format!(
            "TRINO_ENGINE=\"{}\"; export TRINO_ENGINE\n",
            sh_escape(&engine.to_string_lossy())
        ));
        if let Some(d) = cargo_dir {
            s.push_str(&format!(
                "PATH=\"{}:$PATH\"; export PATH\n",
                sh_escape(&d.to_string_lossy())
            ));
        }
        s.push_str(&format!(
            "exec \"{}\" \"$@\"\n",
            sh_escape(&binary.to_string_lossy())
        ));
        s
    } else {
        // cmd: `%` doubles inside a .cmd file; a path has no `"`.
        let esc = |p: &Path| p.to_string_lossy().replace('%', "%%");
        let mut s = String::from(
            "@echo off\r\nrem Trino Editor launcher, written by `cargo xtask install`. Edits are overwritten on update.\r\n",
        );
        s.push_str(&format!("set \"TRINO_ENGINE={}\"\r\n", esc(engine)));
        if let Some(d) = cargo_dir {
            s.push_str(&format!("set \"PATH={};%PATH%\"\r\n", esc(d)));
        }
        s.push_str(&format!("\"{}\" %*\r\n", esc(binary)));
        s
    }
}

/// A path as the `Exec` key of a desktop entry takes it (Desktop Entry
/// Specification, "The Exec key"): quoted when it holds a reserved
/// character, with `"`, `` ` ``, `$` and `\` escaped, then every `\`
/// doubled for the file's string syntax; `%` doubled.
fn exec_quote(path: &str) -> String {
    let reserved = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '\\'
                    | '>'
                    | '<'
                    | '~'
                    | '|'
                    | '&'
                    | ';'
                    | '$'
                    | '*'
                    | '?'
                    | '#'
                    | '('
                    | ')'
                    | '`'
            )
    };
    let path = path.replace('%', "%%");
    if !path.chars().any(reserved) {
        return path;
    }
    let mut o = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => {
                o.push_str("\\\\");
                o.push(c);
            }
            '\\' => o.push_str("\\\\\\\\"),
            _ => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The application menu entry for a launcher at `launcher`.
pub fn desktop_entry_text(launcher: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Trino Editor\n\
         Comment=Game engine editor for N64, 3DS, PC and the Web\n\
         Exec={} %f\n\
         Icon=trino-editor\n\
         Terminal=false\n\
         Categories=Development;IDE;Graphics;\n\
         StartupWMClass=trino-editor\n\
         StartupNotify=true\n",
        exec_quote(&launcher.to_string_lossy())
    )
}

fn write_launcher(layout: &Layout, cargo: Option<&Path>) -> Result<(), String> {
    let text = launcher_text(
        !cfg!(windows),
        &layout.engine,
        &layout.editor_binary(),
        cargo.and_then(cargo_dir),
    );
    write_file(&layout.launcher, &text, true)
}

fn write_desktop(layout: &Layout, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    let (Some(entry), Some(apps)) = (layout.desktop_entry(), layout.applications_dir.as_ref())
    else {
        return Ok(());
    };
    write_file(&entry, &desktop_entry_text(&layout.launcher), false)?;
    progress(&format!("wrote {}", entry.display()));
    let icon_src = layout
        .engine
        .join("crates")
        .join("editor")
        .join("assets")
        .join("icon.png");
    if let (Some(dest), true) = (layout.icon(), icon_src.is_file()) {
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        std::fs::copy(&icon_src, &dest)
            .map_err(|e| format!("cannot copy the icon to {}: {e}", dest.display()))?;
    }
    // Best effort: menus pick the entry up without it, a little later.
    let _ = Command::new("update-desktop-database")
        .arg(apps)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

/// A local path becomes absolute (git runs from another folder); a URL stays.
/// Absolute, not canonical: on Windows a canonical path starts with `\\?\`,
/// which git reads as a host name ("hostname contains invalid characters").
fn resolve_url(url: &str) -> String {
    let p = Path::new(url);
    if !url.contains("://")
        && p.exists()
        && let Ok(abs) = std::path::absolute(p)
    {
        return abs.to_string_lossy().into_owned();
    }
    url.to_string()
}

/// Install the editor: clone (or retarget an existing managed checkout),
/// build, write the launcher, the menu entry and the record.
pub fn install(
    opts: &InstallOptions,
    layout: &Layout,
    progress: &mut dyn FnMut(&str),
) -> Result<InstallRecord, String> {
    if opts.channel.is_empty() || opts.channel.starts_with('-') {
        return Err(format!("`{}` is not a branch name", opts.channel));
    }
    let url = resolve_url(&opts.url);
    let engine = &layout.engine;
    if engine.join(".git").exists() {
        progress(&format!("updating the checkout in {}", engine.display()));
        let st = engine_state(engine)?;
        if st.dirty {
            return Err(format!(
                "{} has uncommitted changes; commit or discard them, or run `cargo xtask uninstall` first",
                engine.display()
            ));
        }
        git(engine, &["remote", "set-url", "origin", &url], LOCAL)?;
        let spec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", opts.channel);
        git(
            engine,
            &["fetch", "--quiet", "--no-tags", "origin", &spec],
            LONG,
        )?;
        git(
            engine,
            &[
                "checkout",
                "-B",
                &opts.channel,
                &format!("origin/{}", opts.channel),
            ],
            LONG,
        )?;
    } else {
        if engine.exists() && std::fs::read_dir(engine).is_ok_and(|mut d| d.next().is_some()) {
            return Err(format!(
                "{} exists and is not a git checkout; remove it first",
                engine.display()
            ));
        }
        let parent = engine.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        progress(&format!(
            "cloning {url} ({}) into {}; this can take a few minutes",
            opts.channel,
            engine.display()
        ));
        git::clone(parent, &url, &opts.channel, engine, progress)?;
    }
    build::run(engine, &opts.build, progress)?;
    let head = engine_state(engine)?.commit;
    let cargo = resolve_cargo(&opts.cargo);
    write_launcher(layout, Some(&cargo))?;
    progress(&format!("wrote {}", layout.launcher.display()));
    if opts.desktop {
        write_desktop(layout, progress)?;
    }
    let record = InstallRecord {
        engine: engine.clone(),
        channel: opts.channel.clone(),
        url,
        cargo: Some(cargo),
        built: if opts.build == Build::Skip {
            String::new()
        } else {
            head.clone()
        },
        commit: head,
        installed_unix: now_unix(),
    };
    record.save(&layout.record)?;
    Ok(record)
}

/// The editor binary was built from another commit than `head`: an update
/// (or an install over an old checkout) moved the checkout and was stopped,
/// or failed, before its build finished. An install that never built
/// (`--no-build`) is not stale: it has no binary to be wrong.
fn build_is_stale(record: &InstallRecord, head: &str) -> bool {
    !record.built.is_empty() && record.built != head
}

/// The installed record and where its channel stands. When the channel was
/// deleted upstream and is not `main`, the record switches to `main` (and is
/// saved) and the check runs again there.
pub fn check_install(
    layout: &Layout,
    probe: Probe,
) -> Result<(InstallRecord, UpdateStatus), String> {
    let mut record = InstallRecord::load(&layout.record).ok_or_else(|| {
        format!(
            "no install record at {}; run `cargo xtask install`",
            layout.record.display()
        )
    })?;
    let mut status = check(&record.engine, &record.channel, probe)?;
    if status.state == UpdateState::ChannelGone && record.channel != MAIN {
        record.channel = MAIN.into();
        record.save(&layout.record)?;
        status = check(&record.engine, &record.channel, probe)?;
    }
    if status.state == UpdateState::UpToDate && build_is_stale(&record, &status.current) {
        status.state = UpdateState::NeedsBuild;
    }
    Ok((record, status))
}

/// Update the install: check (following `main` when the channel is gone),
/// then [`apply`] with `force`, then rewrite the launcher and the record.
/// An install made with `--no-build` gets its first build here, and one
/// whose last update never finished building is built again (reported as a
/// change: there is a new editor to restart into).
pub fn update_install(
    layout: &Layout,
    build: Build,
    progress: &mut dyn FnMut(&str),
) -> Result<Applied, String> {
    let (mut record, status) = check_install(layout, Probe::Remote)?;
    if status.state == UpdateState::ChannelGone {
        return Err(format!("origin has no branch `{}`", record.channel));
    }
    let opts = ApplyOptions {
        build: build.clone(),
        force: true,
    };
    let mut applied = apply(&record.engine, &record.channel, &opts, progress)?;
    let head = engine_state(&record.engine)?.commit;
    let stale = build_is_stale(&record, &head);
    if !applied.changed && (stale || !layout.editor_binary().is_file()) {
        progress(if stale {
            "the editor was not built from this commit yet"
        } else {
            "the editor is not built yet"
        });
        build::run(&record.engine, &build, progress)?;
        applied.changed = stale && build != Build::Skip;
    }
    if let Build::Cargo { cargo } = &build {
        record.cargo = Some(resolve_cargo(cargo));
    }
    write_launcher(layout, record.cargo.as_deref())?;
    // (Every build above succeeded, or this line is not reached.)
    if build != Build::Skip {
        record.built = head.clone();
    }
    record.commit = head;
    record.installed_unix = now_unix();
    record.save(&layout.record)?;
    Ok(applied)
}

/// True when `engine` is the checkout this layout's record manages.
pub fn is_managed(layout: &Layout, engine: &Path) -> bool {
    let Some(record) = InstallRecord::load(&layout.record) else {
        return false;
    };
    match (record.engine.canonicalize(), engine.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Remove the launcher, the menu entry, the icon, the record and (unless
/// `keep_engine`) the managed checkout; returns what went. Refuses a
/// checkout that is not inside the layout's data folder, before removing
/// anything.
pub fn uninstall(layout: &Layout, keep_engine: bool) -> Result<Vec<PathBuf>, String> {
    if !keep_engine && layout.engine.exists() {
        let engine = layout
            .engine
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", layout.engine.display()))?;
        let data = layout
            .data_dir
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", layout.data_dir.display()))?;
        if engine == data || !engine.starts_with(&data) {
            return Err(format!(
                "refusing to delete {}: it is not inside {}",
                layout.engine.display(),
                layout.data_dir.display()
            ));
        }
    }
    let mut removed = Vec::new();
    let files = [
        Some(layout.launcher.clone()),
        layout.desktop_entry(),
        layout.icon(),
        Some(layout.record.clone()),
    ];
    for f in files.into_iter().flatten() {
        match std::fs::remove_file(&f) {
            Ok(()) => removed.push(f),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot remove {}: {e}", f.display())),
        }
    }
    if !keep_engine && layout.engine.exists() {
        std::fs::remove_dir_all(&layout.engine)
            .map_err(|e| format!("cannot remove {}: {e}", layout.engine.display()))?;
        removed.push(layout.engine.clone());
    }
    // The data folder goes too once it is empty.
    if std::fs::remove_dir(&layout.data_dir).is_ok() {
        removed.push(layout.data_dir.clone());
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--from <folder>`: git gets an absolute path it can read as one (on
    /// Windows a canonical path, `\\?\C:\...`, reads as a host name), and
    /// a URL or a path that does not exist is handed on as written.
    #[test]
    fn a_local_source_is_an_absolute_path_git_can_read() {
        let here = resolve_url(".");
        assert!(Path::new(&here).is_absolute(), "{here}");
        assert!(!here.starts_with(r"\\?\"), "{here}");
        assert_eq!(
            Path::new(&here),
            std::env::current_dir().unwrap().join(".").as_path()
        );
        for url in ["https://example.com/trino.git", "no/such/folder/here"] {
            assert_eq!(resolve_url(url), url);
        }
    }

    #[test]
    fn the_unix_launcher_quotes_its_paths() {
        let t = launcher_text(
            true,
            Path::new("/d/a \"b\"/$x/`y`/engine"),
            Path::new("/d/engine/target/release/trino-editor"),
            Some(Path::new("/home/u/.cargo/bin")),
        );
        assert!(t.starts_with("#!/bin/sh\n"));
        assert!(t.contains(r#"TRINO_ENGINE="/d/a \"b\"/\$x/\`y\`/engine"; export TRINO_ENGINE"#));
        assert!(t.contains("PATH=\"/home/u/.cargo/bin:$PATH\"; export PATH\n"));
        assert!(t.ends_with("exec \"/d/engine/target/release/trino-editor\" \"$@\"\n"));
        let bare = launcher_text(true, Path::new("/e"), Path::new("/e/b"), None);
        assert!(!bare.contains("PATH="));
    }

    #[test]
    fn the_windows_launcher_is_a_cmd_file() {
        let t = launcher_text(
            false,
            Path::new("C:\\a%b\\engine"),
            Path::new("C:\\a%b\\engine\\target\\release\\trino-editor.exe"),
            Some(Path::new("C:\\cargo\\bin")),
        );
        assert!(t.contains("set \"TRINO_ENGINE=C:\\a%%b\\engine\"\r\n"));
        assert!(t.contains("set \"PATH=C:\\cargo\\bin;%PATH%\"\r\n"));
        assert!(t.contains("trino-editor.exe\" %*\r\n"));
    }

    #[test]
    fn the_desktop_exec_is_quoted_by_the_spec() {
        assert_eq!(
            exec_quote("/home/u/.local/bin/trino-editor"),
            "/home/u/.local/bin/trino-editor"
        );
        assert_eq!(
            exec_quote("/home/a b/.local/bin/trino-editor"),
            "\"/home/a b/.local/bin/trino-editor\""
        );
        // `$` is escaped for the Exec syntax, then the backslash doubled.
        assert_eq!(exec_quote("/a b/$c"), "\"/a b/\\\\$c\"");
        assert_eq!(exec_quote("/a b/50%"), "\"/a b/50%%\"");
        let d = desktop_entry_text(Path::new("/h/my bin/trino-editor"));
        assert!(d.contains("Exec=\"/h/my bin/trino-editor\" %f\n"));
        for key in [
            "Type=Application",
            "Name=Trino Editor",
            "Icon=trino-editor",
            "Terminal=false",
            "Categories=Development;IDE;Graphics;",
            "StartupWMClass=trino-editor",
            "StartupNotify=true",
        ] {
            assert!(d.contains(key), "{key}");
        }
    }

    #[test]
    fn a_bare_cargo_resolves_through_path_and_a_path_stays() {
        let p = Path::new("/opt/rust/bin/cargo");
        assert_eq!(resolve_cargo(p), p);
        assert_eq!(cargo_dir(p), Some(Path::new("/opt/rust/bin")));
        assert_eq!(cargo_dir(Path::new("cargo")), None);
    }
}
