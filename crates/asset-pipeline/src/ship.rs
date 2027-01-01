//! How a project ships (issue #61): `trino.toml`'s packaging keys — `[pc]`
//! `icon`, `identifier`, `publisher`, `version`, `features`, `profile`,
//! `crash_upload`; `[steam] app_id`; `[itch] target` — read and **edited in
//! place** (comments and order kept, `toml_edit`), so the editor's Project ›
//! Packaging page and `cargo xtask package config set` write the same
//! bytes, and `cargo xtask package pc` reads what either wrote.

use std::path::{Path, PathBuf};

use crate::Platform;

/// The keys `set` accepts, with what each takes.
pub const KEYS: [(&str, &str); 10] = [
    (
        "pc.icon",
        "a square PNG under the project (assets/platform/pc/icon.png)",
    ),
    ("pc.identifier", "reverse-DNS id (com.example.game)"),
    ("pc.publisher", "the company in the .exe's version info"),
    (
        "pc.version",
        "the stamped version (default: the pc crate's)",
    ),
    (
        "pc.features",
        "the pc crate's features in a package (gamepad,steam)",
    ),
    ("pc.profile", "native, n64, 3ds or web"),
    (
        "pc.crash_upload",
        "https:// endpoint for crash reports (players opt in)",
    ),
    ("steam.app_id", "the Steam app id (480 = Spacewar)"),
    ("itch.target", "butler's user/game"),
    (
        "project.title",
        "the game's title (20 ASCII characters: the N64 header)",
    ),
];

/// The packaging keys as `trino.toml` has them (empty = unset).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ship {
    pub name: String,
    pub title: String,
    pub icon: String,
    pub identifier: String,
    pub publisher: String,
    pub version: String,
    pub features: Vec<String>,
    pub profile: String,
    pub crash_upload: String,
    pub steam_app_id: Option<u32>,
    pub itch_target: String,
    /// `[pc] package`: the desktop host crate (empty: `<name>-pc`).
    pub package: String,
    /// `[project] platforms` as written (`pc`, `n64`, `3ds`, `web`); empty
    /// when the field is missing (the project then targets pc, n64 and 3ds).
    pub platforms: Vec<String>,
}

pub fn path(root: &Path) -> PathBuf {
    root.join("trino.toml")
}

/// The platforms the project at `root` builds: `trino.toml [project]
/// platforms`, and pc, n64 and 3ds without that field. A folder with no
/// `trino.toml` (the engine's own), or one that says nothing readable, is
/// held to all of them.
pub fn built_platforms(root: &Path) -> Vec<Platform> {
    let Ok(ship) = std::fs::read_to_string(path(root))
        .and_then(|t| Ship::parse(&t).map_err(std::io::Error::other))
    else {
        return Platform::ALL.to_vec();
    };
    let listed = |p: &Platform| match ship.platforms.is_empty() {
        true => *p != Platform::Web,
        false => ship.platforms.iter().any(|n| n == p.key()),
    };
    let built: Vec<Platform> = Platform::ALL.into_iter().filter(listed).collect();
    match built.is_empty() {
        true => Platform::ALL.to_vec(),
        false => built,
    }
}

impl Ship {
    /// `<root>/trino.toml`'s keys (a project without one: all empty).
    pub fn load(root: &Path) -> Result<Ship, String> {
        match std::fs::read_to_string(path(root)) {
            Ok(t) => Ship::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ship::default()),
            Err(e) => Err(format!("{}: {e}", path(root).display())),
        }
    }

    pub fn parse(text: &str) -> Result<Ship, String> {
        let doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("trino.toml: {e}"))?;
        let s = |t: &str, k: &str| -> String {
            doc.get(t)
                .and_then(|t| t.get(k))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let features = doc
            .get("pc")
            .and_then(|t| t.get("features"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let platforms = doc
            .get("project")
            .and_then(|t| t.get("platforms"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Ship {
            platforms,
            name: s("project", "name"),
            title: s("project", "title"),
            icon: s("pc", "icon"),
            identifier: s("pc", "identifier"),
            publisher: s("pc", "publisher"),
            version: s("pc", "version"),
            features,
            profile: s("pc", "profile"),
            crash_upload: s("pc", "crash_upload"),
            steam_app_id: doc
                .get("steam")
                .and_then(|t| t.get("app_id"))
                .and_then(|v| v.as_integer())
                .and_then(|v| u32::try_from(v).ok()),
            itch_target: s("itch", "target"),
            package: s("pc", "package"),
        })
    }

    /// The desktop host crate `cargo run -p` takes: `[pc] package`, else
    /// `<name>-pc` (what `cargo xtask run pc --project` runs). `None` when
    /// the project has no name either.
    pub fn pc_package(&self) -> Option<String> {
        if !self.package.is_empty() {
            Some(self.package.clone())
        } else if !self.name.is_empty() {
            Some(format!("{}-pc", self.name))
        } else {
            None
        }
    }
}

/// The game's binary in a project's desktop crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcBin {
    pub name: String,
    /// `cargo run -p <package>` can't pick it alone: the crate has several
    /// binaries and no `default-run` (a game beside its screenshot and
    /// video tools), so the command needs `--bin <name>`.
    pub needs_flag: bool,
}

impl PcBin {
    /// `-p <package>` and, when cargo needs it, `--bin <name>`.
    pub fn run_args(bin: Option<&PcBin>, package: &str) -> Vec<String> {
        let mut args = vec!["-p".to_string(), package.to_string()];
        if let Some(b) = bin.filter(|b| b.needs_flag) {
            args.extend(["--bin".to_string(), b.name.clone()]);
        }
        args
    }
}

/// The binary that is the game in the desktop crate `package` of the
/// project at `root`: `default-run`, else the only binary, else the one
/// built from `src/main.rs`, else the one named like the project or the
/// crate. `None` when the crate's manifest was not found (cargo then
/// reports what is wrong).
pub fn pc_bin(root: &Path, package: &str, project: &str) -> Option<PcBin> {
    let manifest = package_manifest(root, package)?;
    let doc: toml::Table = std::fs::read_to_string(&manifest).ok()?.parse().ok()?;
    let pkg = doc.get("package")?.as_table()?;
    if let Some(name) = pkg.get("default-run").and_then(|v| v.as_str()) {
        return Some(PcBin {
            name: name.to_string(),
            needs_flag: false,
        });
    }
    let dir = manifest.parent()?;
    let main = Path::new("src/main.rs");
    // (name, path): the declared binaries, then the ones cargo finds.
    let mut bins: Vec<(String, PathBuf)> = Vec::new();
    for bin in doc
        .get("bin")
        .and_then(|b| b.as_array())
        .into_iter()
        .flatten()
    {
        let name = bin.get("name").and_then(|n| n.as_str()).unwrap_or(package);
        let path = match bin.get("path").and_then(|p| p.as_str()) {
            // (`./src/main.rs` is `src/main.rs`: compared by components.)
            Some(p) => Path::new(p)
                .components()
                .filter(|c| !matches!(c, std::path::Component::CurDir))
                .collect(),
            None if name == package => main.to_path_buf(),
            None => PathBuf::from(format!("src/bin/{name}.rs")),
        };
        bins.push((name.to_string(), path));
    }
    if pkg
        .get("autobins")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
    {
        let mut found: Vec<(String, PathBuf)> = Vec::new();
        if dir.join(main).is_file() {
            found.push((package.to_string(), main.to_path_buf()));
        }
        let mut extra: Vec<(String, PathBuf)> = std::fs::read_dir(dir.join("src/bin"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let name = path.file_stem()?.to_str()?.to_string();
                if path.is_file() && path.extension().is_some_and(|x| x == "rs") {
                    Some((name.clone(), PathBuf::from(format!("src/bin/{name}.rs"))))
                } else if path.join("main.rs").is_file() {
                    Some((
                        name.clone(),
                        PathBuf::from(format!("src/bin/{name}/main.rs")),
                    ))
                } else {
                    None
                }
            })
            .collect();
        extra.sort();
        found.extend(extra);
        for (name, path) in found {
            if !bins.iter().any(|(n, p)| *n == name || *p == path) {
                bins.push((name, path));
            }
        }
    }
    let named = |want: &str| bins.iter().find(|(n, _)| n == want);
    let game = bins
        .iter()
        .find(|(_, p)| p == main)
        .or_else(|| named(project))
        .or_else(|| named(package))
        .or_else(|| named(package.strip_suffix("-pc").unwrap_or(package)))
        .or(bins.first())?;
    Some(PcBin {
        name: game.0.clone(),
        needs_flag: bins.len() > 1,
    })
}

/// `Cargo.toml` of the crate named `package`: the project's own, or one of
/// its workspace members (`dir/*` patterns too).
fn package_manifest(root: &Path, package: &str) -> Option<PathBuf> {
    let named = |manifest: &Path| -> bool {
        std::fs::read_to_string(manifest)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|d| Some(d.get("package")?.get("name")?.as_str()? == package))
            .unwrap_or(false)
    };
    let top = root.join("Cargo.toml");
    if named(&top) {
        return Some(top);
    }
    let doc: toml::Table = std::fs::read_to_string(&top).ok()?.parse().ok()?;
    let members = doc.get("workspace")?.get("members")?.as_array()?;
    for member in members.iter().filter_map(|m| m.as_str()) {
        let dirs: Vec<PathBuf> = match member.strip_suffix("/*") {
            Some(parent) => {
                let mut dirs: Vec<PathBuf> = std::fs::read_dir(root.join(parent))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .collect();
                dirs.sort();
                dirs
            }
            None => vec![root.join(member)],
        };
        if let Some(found) = dirs
            .into_iter()
            .map(|d| d.join("Cargo.toml"))
            .find(|m| named(m))
        {
            return Some(found);
        }
    }
    None
}

/// Why `value` can't be `key` (the same checks `cargo xtask package` makes
/// when it reads `trino.toml`).
pub fn validate(key: &str, value: &str) -> Result<(), String> {
    match key {
        "pc.identifier" if !value.is_empty() => {
            if value.split('.').count() < 2
                || !value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            {
                return Err(format!(
                    "[pc] identifier `{value}`: a reverse-DNS id like com.example.game"
                ));
            }
        }
        "pc.crash_upload" if !value.is_empty() => {
            if !value.starts_with("https://")
                && !value.starts_with("http://127.0.0.1")
                && !value.starts_with("http://localhost")
            {
                return Err(format!(
                    "[pc] crash_upload `{value}`: use https:// (plain http only to localhost)"
                ));
            }
        }
        "pc.profile" if !value.is_empty() => {
            if !matches!(value, "native" | "n64" | "3ds" | "web") {
                return Err(format!("[pc] profile `{value}`: native, n64, 3ds or web"));
            }
        }
        "steam.app_id" if !value.is_empty() => {
            value
                .parse::<u32>()
                .map_err(|_| format!("[steam] app_id `{value}`: a number"))?;
        }
        "project.title" => {
            if value.is_empty() || !value.is_ascii() || value.len() > 20 {
                return Err(format!(
                    "project.title `{value}`: the N64 ROM header holds ≤ 20 ASCII characters"
                ));
            }
        }
        k if !KEYS.iter().any(|(x, _)| *x == k) => {
            return Err(format!(
                "unknown key `{k}` ({})",
                KEYS.iter().map(|k| k.0).collect::<Vec<_>>().join(", ")
            ));
        }
        _ => {}
    }
    Ok(())
}

/// `text` with `key` set to `value` (empty removes it; `pc.features` takes
/// a comma-separated list), comments and order kept. A table that doesn't
/// exist yet is appended.
pub fn set(text: &str, key: &str, value: &str) -> Result<String, String> {
    validate(key, value)?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("trino.toml: {e}"))?;
    let (table, field) = key.split_once('.').ok_or(format!("unknown key `{key}`"))?;
    if !doc.contains_key(table) {
        if value.is_empty() {
            return Ok(doc.to_string());
        }
        doc[table] = toml_edit::table();
    }
    let t = doc[table]
        .as_table_mut()
        .ok_or(format!("trino.toml: `{table}` is not a table"))?;
    if value.is_empty() {
        t.remove(field);
        return Ok(doc.to_string());
    }
    let item = match key {
        "steam.app_id" => toml_edit::value(value.parse::<i64>().map_err(|e| e.to_string())?),
        "pc.features" => {
            let mut a = toml_edit::Array::new();
            for f in value.split(',').map(str::trim).filter(|f| !f.is_empty()) {
                a.push(f);
            }
            toml_edit::value(a)
        }
        _ => toml_edit::value(value),
    };
    t[field] = item;
    Ok(doc.to_string())
}

/// [`set`] on `<root>/trino.toml`.
pub fn set_in(root: &Path, key: &str, value: &str) -> Result<(), String> {
    let p = path(root);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let out = set(&text, key, value)?;
    std::fs::write(&p, out).map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# My game\n[project]\nname = \"g\"\ntitle = \"G\"\n\n# The desktop host.\n[pc]\npackage = \"g-pc\"\n\n[n64]\npackage = \"g-n64\"\n";

    /// The desktop crate Play and `run pc --project` use.
    #[test]
    fn the_pc_package_defaults_to_the_projects_name() {
        assert_eq!(
            Ship::parse(SAMPLE).unwrap().pc_package().as_deref(),
            Some("g-pc")
        );
        let named = Ship::parse("[project]\nname = \"kart\"\n[pc]\npackage = \"desk\"\n").unwrap();
        assert_eq!(named.pc_package().as_deref(), Some("desk"));
        let plain = Ship::parse("[project]\nname = \"kart\"\n").unwrap();
        assert_eq!(plain.pc_package().as_deref(), Some("kart-pc"));
        assert_eq!(Ship::parse("").unwrap().pc_package(), None);
    }

    /// A desktop crate with the game beside its tools: `cargo run -p`
    /// refuses to choose, so Play names the game's binary.
    #[test]
    fn the_games_binary_is_named_when_cargo_cannot_choose() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"game\", \"hosts/*\"]\n",
        );
        write("game/Cargo.toml", "[package]\nname = \"kart\"\n");
        // One binary: cargo picks it; its name is still known.
        write(
            "hosts/pc/Cargo.toml",
            "[package]\nname = \"kart-pc\"\n[[bin]]\nname = \"kart\"\npath = \"src/main.rs\"\n",
        );
        write("hosts/pc/src/main.rs", "fn main() {}\n");
        let one = pc_bin(root, "kart-pc", "kart").unwrap();
        assert_eq!((one.name.as_str(), one.needs_flag), ("kart", false));
        assert_eq!(PcBin::run_args(Some(&one), "kart-pc"), ["-p", "kart-pc"]);
        // The game and two tools: the one from src/main.rs.
        write(
            "hosts/pc/Cargo.toml",
            "[package]\nname = \"kart-pc\"\n\
             [[bin]]\nname = \"kart-shots\"\npath = \"src/bin/shots.rs\"\n\
             [[bin]]\nname = \"kart\"\npath = \"src/main.rs\"\n",
        );
        write("hosts/pc/src/bin/shots.rs", "fn main() {}\n");
        write("hosts/pc/src/bin/video.rs", "fn main() {}\n");
        let game = pc_bin(root, "kart-pc", "kart").unwrap();
        assert_eq!((game.name.as_str(), game.needs_flag), ("kart", true));
        assert_eq!(
            PcBin::run_args(Some(&game), "kart-pc"),
            ["-p", "kart-pc", "--bin", "kart"]
        );
        // A path spelled `./src/main.rs` is the same file: the game is not
        // listed a second time under the crate's name.
        write(
            "hosts/pc/Cargo.toml",
            "[package]\nname = \"kart-pc\"\n\
             [[bin]]\nname = \"kart-shots\"\npath = \"./src/bin/shots.rs\"\n\
             [[bin]]\nname = \"kart\"\npath = \"./src/main.rs\"\n",
        );
        let dotted = pc_bin(root, "kart-pc", "kart").unwrap();
        assert_eq!((dotted.name.as_str(), dotted.needs_flag), ("kart", true));
        // Undeclared binaries count too (cargo finds src/bin/*.rs).
        write("hosts/pc/Cargo.toml", "[package]\nname = \"kart-pc\"\n");
        let auto = pc_bin(root, "kart-pc", "kart").unwrap();
        assert_eq!((auto.name.as_str(), auto.needs_flag), ("kart-pc", true));
        // `default-run` settles it for cargo.
        write(
            "hosts/pc/Cargo.toml",
            "[package]\nname = \"kart-pc\"\ndefault-run = \"video\"\n",
        );
        let chosen = pc_bin(root, "kart-pc", "kart").unwrap();
        assert_eq!((chosen.name.as_str(), chosen.needs_flag), ("video", false));
        // A crate that is not in the workspace: cargo says so itself.
        assert_eq!(pc_bin(root, "nobody-pc", "kart"), None);
        assert_eq!(PcBin::run_args(None, "nobody-pc"), ["-p", "nobody-pc"]);
    }

    #[test]
    fn set_keeps_comments_and_reads_back() {
        let t = set(SAMPLE, "pc.identifier", "com.ex.g").unwrap();
        let t = set(&t, "pc.features", "gamepad, steam").unwrap();
        let t = set(&t, "steam.app_id", "480").unwrap();
        let t = set(&t, "itch.target", "me/g").unwrap();
        assert!(t.starts_with("# My game\n[project]"), "{t}");
        assert!(
            t.contains("# The desktop host.\n[pc]\npackage = \"g-pc\"\nidentifier = \"com.ex.g\""),
            "{t}"
        );
        assert!(t.contains("[steam]\napp_id = 480"), "{t}");
        let s = Ship::parse(&t).unwrap();
        assert_eq!(s.identifier, "com.ex.g");
        assert_eq!(s.features, ["gamepad", "steam"]);
        assert_eq!(s.steam_app_id, Some(480));
        assert_eq!(s.itch_target, "me/g");
        assert_eq!((s.name.as_str(), s.title.as_str()), ("g", "G"));
        // Empty removes.
        let t = set(&t, "pc.identifier", "").unwrap();
        assert_eq!(Ship::parse(&t).unwrap().identifier, "");
        assert!(t.contains("[n64]\npackage = \"g-n64\""));
    }

    #[test]
    fn set_refuses_what_package_would() {
        for (k, v, why) in [
            ("pc.identifier", "x", "reverse-DNS"),
            ("pc.crash_upload", "http://ex.com", "https://"),
            ("pc.profile", "gb", "native"),
            ("steam.app_id", "abc", "a number"),
            (
                "project.title",
                "A title far longer than twenty",
                "20 ASCII",
            ),
            ("pc.nope", "1", "unknown key"),
        ] {
            let e = set(SAMPLE, k, v).unwrap_err();
            assert!(e.contains(why), "{k}: {e}");
        }
    }
}
