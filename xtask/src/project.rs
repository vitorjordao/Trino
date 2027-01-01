//! Which game a console build packages: the engine's own demo (castle64,
//! `apps/n64` + `apps/3ds`), or an **external project** described by a
//! `trino.toml` at its root (BACKLOG P1 #3).
//!
//! An external project is a cargo workspace with its own `assets/`, a game
//! crate, and one thin host crate per console built on the platform crates'
//! entry macros (`trino_platform_n64::n64_main!`,
//! `trino_platform_3ds::n3ds_main!`). The engine still owns everything
//! native: the shims, the target spec, the Docker image, the emulators.
//! Outputs land in the project's own `target/{n64,3ds}/`.
//!
//! Selection, first match wins: `--project <dir>`, `$TRINO_PROJECT`, a
//! `trino.toml` in the current directory (so `cargo run --manifest-path
//! engine/Cargo.toml -p xtask -- build n64` from a project root just
//! works), else the engine itself.
//!
//! ```toml
//! [project]
//! name = "my-game"        # output file stem (.z64 / .3dsx)
//! title = "My Game"         # ROM header (≤ 20 ASCII chars) + 3DS menu
//! description = "A console game"
//! author = "Studio"
//! platforms = ["pc", "n64", "3ds", "web"]  # optional; missing = pc, n64, 3ds
//!
//! [pc]
//! package = "my-game-pc"  # desktop host crate (optional; default <name>-pc)
//!
//! [n64]
//! package = "my-game-n64" # staticlib crate (cargo -p)
//! save = "eeprom16k"             # ed64romconfig save type
//! rtc = true              # declare the cartridge clock (Platform::unix_seconds).
//!                         # Default: on unless the save is an EEPROM (the
//!                         # EverDrive can't have both); self-test ROMs always
//!                         # declare it unless it is false
//! pak = "rumble"          # what the four controllers hold: "rumble" (the
//!                         # default, Platform::rumble), "controller" or "none"
//! rsp_arena_kb = 384      # RSP mesh copies' own RDRAM, reserved at boot
//!                         # (optional; GitHub #110: size it from the
//!                         # self-test's `TRINO_HEAP … rsp=` peak)
//!
//! [3ds]
//! package = "my-game-3ds" # bin crate (cargo -p)
//! bin = "my-game-3ds"     # the ELF's name
//! icon = "assets/platform/3ds/icon.png"   # 48x48 PNG (optional)
//! speedup = true          # New 3DS: 804 MHz + L2 at boot (default; false
//!                         # keeps the old 3DS's clock, issue #54)
//!
//! [web]                   # optional, every field too (issue #47)
//! package = "my-game-web" # cdylib host crate (default <name>-web)
//! canvas_id = "trino-canvas"
//! page_title = "My Game"  # the page's <title> (default: title)
//! template = "web/index.html" # the project's own page (default: the engine's)
//! files = "web/files"     # a folder copied beside the page (default: none)
//!
//! [threads]             # optional (issue #101): `auto` = all CPUs − 1, `N`, `-N`
//! build = "auto"          # bakes, cargo jobs, RSP/picasso assembly (`--threads`)
//! runtime = "auto"        # PC: shader precompile workers, group decoding
//!
//! [test]
//! pc_goldens = ["title"]           # tests/golden/pc/<name>.png: `test pc` fails unless a
//!                                 # test compares each (trino_runner_pc::golden)
//! n64_goldens = ["level"]         # TRINO_FB dumps compared in order
//! n3ds_goldens = ["level"]        # (tests/golden/<n64|3ds>/<name>.png)
//! n64_max_frame_us = 33333       # gate on TRINO_FRAME lines (30 fps)
//! watch = ["game", "n64", "assets"]       # dirs `watch n64|3ds` follows
//! ```
//!
//! `platforms` gates every platform command: an explicit `build n64` on a
//! project without `"n64"` fails naming the field, and the batch commands
//! (`build all`, `assets all`, `test all`) skip it. The `[n64]` / `[3ds]`
//! sections are only required for the platforms the project lists.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// A platform a project can target (`[project] platforms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Pc,
    N64,
    N3ds,
    /// A web browser (issue #47): `build|run|test web`.
    Web,
}

impl Target {
    /// Every platform, in the order batch commands visit them.
    pub const ALL: [Target; 4] = [Target::Pc, Target::N64, Target::N3ds, Target::Web];

    /// What a `trino.toml` without `platforms` targets: the three a project
    /// targeted before the Web existed (the Web needs a `web` host crate,
    /// so it is opted into by name).
    pub const DEFAULT: [Target; 3] = [Target::Pc, Target::N64, Target::N3ds];

    /// The spelling `trino.toml` and the command line use.
    pub fn key(self) -> &'static str {
        match self {
            Target::Pc => "pc",
            Target::N64 => "n64",
            Target::N3ds => "3ds",
            Target::Web => "web",
        }
    }

    /// `pc`, `n64`, `3ds`, `web` (and the command line's `n3ds` alias).
    pub fn parse(s: &str) -> Option<Target> {
        match s {
            "pc" => Some(Target::Pc),
            "n64" => Some(Target::N64),
            "3ds" | "n3ds" => Some(Target::N3ds),
            "web" => Some(Target::Web),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    /// Engine checkout: shims, target spec, docker/, emulators.
    pub engine: PathBuf,
    /// Project root: `assets/`, `target/`, `tests/golden/`.
    pub root: PathBuf,
    /// `true` for the engine's own demo: castle64's goldens and perf gates
    /// apply.
    pub is_engine: bool,
    pub name: String,
    pub title: String,
    pub description: String,
    pub author: String,
    /// `[project] platforms`, deduplicated in [`Target::ALL`] order; every
    /// platform when the field is missing (and for the engine itself).
    pub platforms: Vec<Target>,
    /// `trino.toml` (None for the engine's own demo): named by the errors.
    pub manifest: Option<PathBuf>,
    /// Desktop host crate (`[pc] package`, default `<name>-pc`).
    pub pc_package: String,
    pub n64_package: String,
    pub n64_save: String,
    /// `[n64] rsp_arena_kb`: KB the ROM reserves for RSP mesh copies at boot
    /// (`N64Host::boot`; `None` = they take the heap).
    pub n64_rsp_arena_kb: Option<u32>,
    /// `[n64] rtc`: the ROM header declares the Joybus clock
    /// (`ed64romconfig --rtc`, Bongo-Kart #182). `None`: on unless the save
    /// is an EEPROM (`n64::n64_header_flags`).
    pub n64_rtc: Option<bool>,
    /// `[n64] pak` (default `rumble`): the accessory the header declares in
    /// all four ports (`--controllerN n64,pak=…`, Bongo-Kart #180).
    pub n64_pak: String,
    pub n3ds_package: String,
    pub n3ds_bin: String,
    pub n3ds_icon: Option<PathBuf>,
    /// `[3ds] speedup` (default true): a New 3DS turns on its 804 MHz clock
    /// and L2 cache at boot and reports the expanded tier (ADR 0020).
    /// `false` puts a `no_speedup` file in the RomFS; `--speedup on|off`
    /// overrides it for one command.
    pub n3ds_speedup: bool,
    /// `[3ds] save_name` (default `[project] name`; the engine's castle64:
    /// `castle64`): the SD folder `sdmc:/3ds/trino/<save_name>/` holding the
    /// game's save (GitHub #119), staged as the RomFS's `save_name` file.
    /// Self-test builds append `-selftest`. Lowercase letters, digits, `-`,
    /// `_` and `.`, at most 32 characters.
    pub n3ds_save_name: String,
    /// `--trace` (issue #62): console builds compile the engine's zones in
    /// (`trino-core/trace`) and the test runs collect them; a separate build
    /// from the gated one, whose perf numbers are reported, never gated.
    pub trace: bool,
    /// `--prof rsp|sample` (issue #79): an instrumented N64 build that also
    /// times every RSP command or samples the CPU. Implies [`Self::trace`].
    pub prof: Option<ProfMode>,
    /// The Web host crate (`[web] package`, default `<name>-web`), the
    /// page's canvas id and title (`[web] canvas_id`, `page_title`).
    pub web_package: String,
    pub web_canvas_id: String,
    pub web_title: String,
    /// The project's own page and the folder of loose files that go beside
    /// it (`[web] template`, `files`; `crate::web_page`), from its root.
    pub web_template: Option<PathBuf>,
    pub web_files: Option<PathBuf>,
    /// `[package.<name>]`: content profiles for `cargo xtask package`.
    pub package_profiles: BTreeMap<String, PackageProfile>,
    /// The profile `package --profile` picked (`crate::package::profile`).
    pub active: Option<crate::package::profile::Active>,
    pub test: TestConfig,
    pub watch: Vec<String>,
    /// How `cargo xtask package pc` ships the desktop game (`[pc]`'s
    /// packaging keys, issue #61).
    pub ship: PcShip,
    /// `[steam] app_id` (issue #61): the Steam backend, `services export
    /// steam`, `package pc --steam`'s SteamPipe scripts.
    pub steam_app_id: Option<u32>,
    /// `[steam] depots`: `windows`, `linux`, `macos` → depot id (default
    /// app id + 1, + 2, + 3).
    pub steam_depots: BTreeMap<String, u32>,
    /// `[itch] target` (`user/game`): `package pc --itch`'s butler channels.
    pub itch_target: Option<String>,
    /// `[3ds]`'s `.cia` keys (`package 3ds --cia`).
    pub cia: CiaConfig,
    /// Rust toolchain for the console builds (`cargo +<nightly>`):
    /// `$TRINO_NIGHTLY`, else `[toolchain] nightly`, else `nightly`.
    /// Pin it: N64 frame times move with code layout, so two nightlies
    /// give two different emulated timings for the same source.
    pub nightly: String,
    /// `[threads] build` (issue #101): the build's worker budget, before
    /// `--threads` and `$TRINO_THREADS` ([`crate::threads`]).
    pub build_threads: trino_core::ThreadSetting,
    /// `[threads] runtime`: the PC host's precompile and load workers
    /// (written into a package's marker; `TRINO_THREADS` overrides it).
    pub runtime_threads: trino_core::ThreadSetting,
}

/// The desktop package's metadata (`[pc]`: `icon`, `identifier`,
/// `publisher`, `version`, `features`, `crash_upload`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcShip {
    /// A square PNG (256 × 256 or bigger): the window, the `.exe`, the
    /// `.app` and the AppImage's icon.
    pub icon: Option<PathBuf>,
    /// Reverse-DNS id (`com.example.game`): macOS's bundle id, Linux's app
    /// id. Default `org.trino.<name>`.
    pub identifier: String,
    /// The company in the `.exe`'s version info and the user data folder
    /// (default `[project] author`, else the title).
    pub publisher: String,
    /// The version stamped in (default the PC crate's).
    pub version: Option<String>,
    /// Cargo features of the PC crate in a package build (default
    /// `["gamepad"]` when the crate has the feature).
    pub features: Option<Vec<String>>,
    /// Where a player's crash reports go once they agreed (`https://…`;
    /// none: reports stay on disk).
    pub crash_upload: Option<String>,
    /// The look a package starts with (`native`, `n64`, `3ds`; default
    /// native: the PC's own resolution and quality presets).
    pub profile: String,
}

/// The 3DS `.cia` keys (`[3ds] product_code`, `unique_id`, `banner`,
/// `banner_audio`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CiaConfig {
    pub product_code: Option<String>,
    pub unique_id: Option<String>,
    pub banner: Option<PathBuf>,
    pub banner_audio: Option<PathBuf>,
}

/// `[toolchain]`: the nightly the console builds use.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolchainSection {
    #[serde(default)]
    pub nightly: Option<String>,
}

/// `$TRINO_NIGHTLY` over `pinned` over the floating `nightly`.
fn nightly_from(env: Option<String>, pinned: Option<String>) -> String {
    env.filter(|s| !s.is_empty())
        .or(pinned)
        .unwrap_or_else(|| "nightly".into())
}

/// `[package.<name>]` (issue #201): a content profile, picked with `cargo
/// xtask package <target> --profile <name>`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackageProfile {
    /// The asset groups the package takes besides `boot`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// Cargo features of the packaged host crate, besides its own.
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestConfig {
    /// What the project's own tests compare on the PC (issue #202).
    #[serde(default)]
    pub pc_goldens: Vec<String>,
    #[serde(default)]
    pub n64_goldens: Vec<String>,
    #[serde(default)]
    pub n3ds_goldens: Vec<String>,
    #[serde(default)]
    pub n64_max_frame_us: Option<u32>,
    /// Mean per-channel distance allowed by the 3DS golden (Azahar's pixels
    /// depend on the host OpenGL). Default 3.0.
    #[serde(default)]
    pub n3ds_golden_mean: Option<f32>,
    #[serde(default)]
    pub watch: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    project: ProjectSection,
    #[serde(default)]
    pc: Option<PcSection>,
    #[serde(default)]
    n64: Option<N64Section>,
    #[serde(default, rename = "3ds")]
    n3ds: Option<N3dsSection>,
    #[serde(default)]
    web: Option<WebSection>,
    #[serde(default)]
    test: TestConfig,
    #[serde(default)]
    toolchain: ToolchainSection,
    #[serde(default)]
    steam: Option<SteamSection>,
    #[serde(default)]
    itch: Option<ItchSection>,
    #[serde(default)]
    package: BTreeMap<String, PackageProfile>,
    #[serde(default)]
    threads: ThreadsSection,
    /// `[players]` and `[net]` (issue #67): validated by
    /// `trino_asset_pipeline::net::ProjectNet`, which the PC/Web bake reads.
    #[serde(default)]
    #[allow(dead_code)]
    players: Option<toml::Value>,
    #[serde(default)]
    #[allow(dead_code)]
    net: Option<toml::Value>,
    /// `[editor]` (ADR 0100): validated by
    /// `trino_asset_pipeline::editor_config`, which the editor reads.
    #[serde(default)]
    #[allow(dead_code)]
    editor: Option<toml::Value>,
}

/// `[threads]` (issue #101): `auto`, `N` or `-N` each.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ThreadsSection {
    #[serde(default)]
    build: Option<String>,
    #[serde(default)]
    runtime: Option<String>,
}

fn thread_setting(key: &str, v: Option<&str>) -> Result<trino_core::ThreadSetting, String> {
    match v {
        None => Ok(trino_core::ThreadSetting::Auto),
        Some(s) => trino_core::ThreadSetting::parse(s).ok_or_else(|| {
            format!(
                "[threads] {key} = \"{s}\": use \"auto\", a count (\"4\") or all but N (\"-2\")"
            )
        }),
    }
}

/// `[steam]` (issue #61).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SteamSection {
    app_id: u32,
    #[serde(default)]
    depots: BTreeMap<String, u32>,
}

/// `[itch]` (issue #61).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItchSection {
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectSection {
    name: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    /// Missing = every platform (the behavior before the field existed).
    #[serde(default)]
    platforms: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PcSection {
    #[serde(default)]
    package: Option<String>,
    /// `[pc.quality]` (issue #55): validated by
    /// `trino_asset_pipeline::quality::ProjectQuality`, which the bake, the
    /// PC host and `xtask quality` read.
    #[serde(default)]
    #[allow(dead_code)]
    quality: Option<PcQuality>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    features: Option<Vec<String>>,
    #[serde(default)]
    crash_upload: Option<String>,
    #[serde(default)]
    profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct PcQuality {
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    presets: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct N64Section {
    package: String,
    #[serde(default = "default_save")]
    save: String,
    #[serde(default)]
    rsp_arena_kb: Option<u32>,
    #[serde(default)]
    rtc: Option<bool>,
    #[serde(default = "default_pak")]
    pak: String,
}

fn default_pak() -> String {
    "rumble".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct N3dsSection {
    package: String,
    bin: String,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default = "default_speedup")]
    speedup: bool,
    #[serde(default)]
    save_name: Option<String>,
    #[serde(default)]
    product_code: Option<String>,
    #[serde(default)]
    unique_id: Option<String>,
    #[serde(default)]
    banner: Option<String>,
    #[serde(default)]
    banner_audio: Option<String>,
}

fn default_speedup() -> bool {
    true
}

/// The default 3DS save folder of a project called `name`: lowercase, with
/// `_` for anything FAT or `savedir` would not keep (as the PC's save name
/// is the project's name in the templates).
fn save_name_of(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '-' | '_' | '.') => c,
            _ => '_',
        })
        .take(32)
        .collect();
    if s.is_empty() || s.chars().all(|c| c == '.') {
        "game".into()
    } else {
        s
    }
}

/// A 3DS save folder name (`[3ds] save_name`, GitHub #119): what the SD
/// card's FAT takes on every console and what `trino_platform_3ds::savedir`
/// keeps as is.
fn check_save_name(name: &str) -> Result<String, String> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && !name.chars().all(|c| c == '.')
        && name
            .chars()
            .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '_' | '.'));
    if ok {
        Ok(name.to_string())
    } else {
        Err(format!(
            "[3ds] save_name `{name}`: the 3DS save folder takes lowercase letters, \
             digits, `-`, `_` and `.` (1 to 32); set [3ds] save_name to one \
             (it defaults to [project] name)"
        ))
    }
}

/// `[web]`: every field optional.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct WebSection {
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    canvas_id: Option<String>,
    #[serde(default)]
    page_title: Option<String>,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    files: Option<String>,
}

/// The page's canvas id unless `[web] canvas_id` says otherwise.
pub const DEFAULT_CANVAS_ID: &str = "trino-canvas";

fn default_save() -> String {
    "eeprom16k".into()
}

/// `[project] platforms`: missing = all; otherwise known names, at least
/// one, returned deduplicated in [`Target::ALL`] order.
fn parse_platforms(list: Option<&[String]>) -> Result<Vec<Target>, String> {
    let Some(list) = list else {
        return Ok(Target::DEFAULT.to_vec());
    };
    let mut out = Vec::new();
    for name in list {
        // `n3ds` is a command-line alias, not a manifest spelling.
        let t = Target::parse(name)
            .filter(|_| name != "n3ds")
            .ok_or_else(|| {
                format!(
                    "[project] platforms: unknown platform `{name}` (use \"pc\", \"n64\", \"3ds\", \"web\")"
                )
            })?;
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.is_empty() {
        return Err(
            "[project] platforms is empty: list at least one of \"pc\", \"n64\", \"3ds\" \
             (or remove the field to target all three)"
                .into(),
        );
    }
    out.sort();
    Ok(out)
}

/// The engine checkout xtask was built from.
pub fn engine_root() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("engine root");
    strip_verbatim(root)
}

/// canonicalize() yields \\?\C:\... on Windows; mingw-built devkitPro tools
/// and docker path conversion reject the verbatim prefix.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p,
    }
}

impl Project {
    /// The game's binary in the project's desktop crate, when that is known
    /// (the engine's own app is `trino-pc`).
    pub fn pc_bin(&self) -> Option<trino_asset_pipeline::ship::PcBin> {
        if self.is_engine {
            return None;
        }
        trino_asset_pipeline::ship::pc_bin(&self.root, &self.pc_package, &self.name)
    }

    /// `--bin <name>` for `cargo run -p <the desktop crate>` when the crate
    /// has several binaries (the game beside its tools) and cargo can't
    /// choose; nothing otherwise.
    pub fn pc_bin_flag(&self) -> Vec<String> {
        match self.pc_bin() {
            Some(bin) if bin.needs_flag => vec!["--bin".into(), bin.name],
            _ => Vec::new(),
        }
    }

    /// `--features` of the package's profile, on the host crate `package`.
    pub fn profile_features(&self, package: &str) -> Vec<String> {
        let Some(a) = self.active.as_ref().filter(|a| !a.features.is_empty()) else {
            return Vec::new();
        };
        let all: Vec<_> = a
            .features
            .iter()
            .map(|f| format!("{package}/{f}"))
            .collect();
        vec!["--features".into(), all.join(",")]
    }

    /// `-<profile>` in a package's file names; nothing without a profile.
    pub fn profile_suffix(&self) -> String {
        self.active
            .as_ref()
            .map_or(String::new(), |a| format!("-{}", a.name))
    }

    /// The packaged files hold nothing the profile leaves out.
    pub fn audit(&self, dir: &Path) -> Result<(), String> {
        self.active.as_ref().map_or(Ok(()), |a| a.audit(dir))
    }

    /// The cargo arguments of a `--trace` build: the engine's zones compiled
    /// in through `trino-core`'s feature (every game and host links it).
    pub fn trace_features(&self) -> Vec<String> {
        if !self.trace {
            return Vec::new();
        }
        let mut f = String::from("trino-core/trace");
        if let Some(feature) = self.prof.and_then(ProfMode::feature) {
            f.push_str(",trino-platform-n64/");
            f.push_str(feature);
        }
        vec!["--features".into(), f]
    }

    /// The engine's own demo: castle64 through `apps/n64` and `apps/3ds`.
    pub fn engine() -> Self {
        let engine = engine_root();
        Project {
            root: engine.clone(),
            engine,
            is_engine: true,
            name: "trino".into(),
            title: "Trino".into(),
            description: "Trino castle64".into(),
            author: "Trino".into(),
            platforms: Target::ALL.to_vec(),
            manifest: None,
            pc_package: "trino-app-pc".into(),
            n64_package: "trino-app-n64".into(),
            n64_save: default_save(),
            n64_rsp_arena_kb: None,
            n64_rtc: None,
            n64_pak: default_pak(),
            n3ds_package: "trino-app-3ds".into(),
            n3ds_bin: "trino-3ds".into(),
            n3ds_icon: None,
            n3ds_speedup: true,
            n3ds_save_name: "castle64".into(),
            trace: false,
            prof: None,
            web_package: "trino-app-web".into(),
            web_canvas_id: DEFAULT_CANVAS_ID.into(),
            web_title: "Trino".into(),
            web_template: None,
            web_files: None,
            package_profiles: BTreeMap::new(),
            active: None,
            test: TestConfig::default(),
            ship: PcShip {
                identifier: "org.trino.castle64".into(),
                publisher: "Trino".into(),
                profile: "native".into(),
                ..PcShip::default()
            },
            steam_app_id: None,
            steam_depots: BTreeMap::new(),
            itch_target: None,
            cia: CiaConfig::default(),
            watch: [
                "examples",
                "assets",
                "ui",
                "stories",
                "apps",
                "crates/platform-n64",
                "crates/platform-3ds",
            ]
            .map(String::from)
            .to_vec(),
            nightly: nightly_from(std::env::var("TRINO_NIGHTLY").ok(), None),
            build_threads: trino_core::ThreadSetting::Auto,
            runtime_threads: trino_core::ThreadSetting::Auto,
        }
    }

    /// Parse `<dir>/trino.toml`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let root = strip_verbatim(
            dir.canonicalize()
                .map_err(|e| format!("project {}: {e}", dir.display()))?,
        );
        let path = root.join("trino.toml");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut p = Self::parse(&text, root, engine_root())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        p.manifest = Some(path);
        Ok(p)
    }

    pub(crate) fn parse(text: &str, root: PathBuf, engine: PathBuf) -> Result<Self, String> {
        let f: File = toml::from_str(text).map_err(|e| e.to_string())?;
        trino_asset_pipeline::editor_config::EditorConfig::parse(text)?;
        trino_asset_pipeline::quality::ProjectQuality::parse(text)?;
        trino_asset_pipeline::net::ProjectNet::parse(text)?;
        if f.project.name.is_empty()
            || !f
                .project
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "project.name `{}`: use [A-Za-z0-9_-] (it names the output files)",
                f.project.name
            ));
        }
        if !f.project.title.is_ascii() || f.project.title.len() > 20 {
            return Err(format!(
                "project.title `{}`: the N64 ROM header holds ≤ 20 ASCII characters",
                f.project.title
            ));
        }
        let platforms = parse_platforms(f.project.platforms.as_deref())?;
        let build_threads = thread_setting("build", f.threads.build.as_deref())?;
        let runtime_threads = thread_setting("runtime", f.threads.runtime.as_deref())?;
        let wants = |t: Target| platforms.contains(&t);
        if wants(Target::N64) && f.n64.is_none() {
            return Err(
                "[n64] is missing: add it (package = \"<crate>\"), or leave \"n64\" out of \
                 [project] platforms"
                    .into(),
            );
        }
        if wants(Target::N3ds) && f.n3ds.is_none() {
            return Err(
                "[3ds] is missing: add it (package, bin), or leave \"3ds\" out of \
                 [project] platforms"
                    .into(),
            );
        }
        let n64 = f.n64.unwrap_or(N64Section {
            package: String::new(),
            save: default_save(),
            rsp_arena_kb: None,
            rtc: None,
            pak: default_pak(),
        });
        if !matches!(n64.pak.as_str(), "rumble" | "controller" | "none") {
            return Err(format!(
                "[n64] pak = \"{}\": expected \"rumble\", \"controller\" or \"none\"",
                n64.pak
            ));
        }
        let n3ds = f.n3ds.unwrap_or(N3dsSection {
            package: String::new(),
            bin: String::new(),
            icon: None,
            speedup: true,
            save_name: None,
            product_code: None,
            unique_id: None,
            banner: None,
            banner_audio: None,
        });
        let n3ds_save_name = match n3ds.save_name.as_deref() {
            Some(name) => check_save_name(name)?,
            None => save_name_of(&f.project.name),
        };
        let web = f.web.unwrap_or_default();
        let web_package = web
            .package
            .unwrap_or_else(|| format!("{}-web", f.project.name));
        let web_canvas_id = web.canvas_id.unwrap_or_else(|| DEFAULT_CANVAS_ID.into());
        let inside = |key, value: Option<String>| {
            value
                .map(|v| crate::web_page::inside_project(key, v))
                .transpose()
        };
        let web_template = inside("template", web.template)?;
        let web_files = inside("files", web.files)?;
        let web_title = web.page_title.unwrap_or_else(|| f.project.title.clone());
        let watch = f.test.watch.clone().unwrap_or_else(|| {
            ["game", "n64", "n3ds", "3ds", "assets", "ui", "stories"]
                .iter()
                .filter(|d| root.join(d).is_dir())
                .map(|d| d.to_string())
                .collect()
        });
        if let Some(prof) = f.pc.as_ref().and_then(|p| p.profile.as_deref()) {
            trino_asset_pipeline::ship::validate("pc.profile", prof)?;
        }
        let pc = f.pc.unwrap_or(PcSection {
            package: None,
            quality: None,
            icon: None,
            identifier: None,
            publisher: None,
            version: None,
            features: None,
            crash_upload: None,
            profile: None,
        });
        for (key, value) in [
            ("pc.identifier", pc.identifier.as_deref()),
            ("pc.crash_upload", pc.crash_upload.as_deref()),
        ] {
            if let Some(v) = value {
                trino_asset_pipeline::ship::validate(key, v)?;
            }
        }
        let ship = PcShip {
            icon: pc.icon.map(|i| root.join(i)),
            identifier: pc
                .identifier
                .unwrap_or_else(|| format!("org.trino.{}", f.project.name.replace('_', "-"))),
            publisher: pc
                .publisher
                .or_else(|| Some(f.project.author.clone()).filter(|a| !a.is_empty()))
                .unwrap_or_else(|| f.project.title.clone()),
            version: pc.version,
            features: pc.features,
            crash_upload: pc.crash_upload,
            profile: pc.profile.unwrap_or_else(|| "native".into()),
        };
        let steam_app_id = f.steam.as_ref().map(|s| s.app_id);
        let mut steam_depots = BTreeMap::new();
        if let Some(st) = &f.steam {
            for (k, os) in ["windows", "linux", "macos"].iter().enumerate() {
                let id = st
                    .depots
                    .get(*os)
                    .copied()
                    .unwrap_or(st.app_id + 1 + k as u32);
                steam_depots.insert(os.to_string(), id);
            }
            if let Some(bad) = st
                .depots
                .keys()
                .find(|k| !["windows", "linux", "macos"].contains(&k.as_str()))
            {
                return Err(format!(
                    "[steam] depots: unknown OS `{bad}` (windows, linux, macos)"
                ));
            }
        }
        let cia = CiaConfig {
            product_code: n3ds.product_code,
            unique_id: n3ds.unique_id,
            banner: n3ds.banner.map(|b| root.join(b)),
            banner_audio: n3ds.banner_audio.map(|b| root.join(b)),
        };
        Ok(Project {
            n3ds_icon: n3ds.icon.map(|i| root.join(i)),
            is_engine: root == engine,
            engine,
            pc_package: pc
                .package
                .unwrap_or_else(|| format!("{}-pc", f.project.name)),
            ship,
            steam_app_id,
            steam_depots,
            itch_target: f.itch.map(|i| i.target),
            cia,
            name: f.project.name,
            title: f.project.title,
            description: f.project.description,
            author: f.project.author,
            platforms,
            manifest: None,
            n64_package: n64.package,
            n64_save: n64.save,
            n64_rsp_arena_kb: n64.rsp_arena_kb,
            n64_rtc: n64.rtc,
            n64_pak: n64.pak,
            n3ds_package: n3ds.package,
            n3ds_bin: n3ds.bin,
            n3ds_speedup: n3ds.speedup,
            n3ds_save_name,
            trace: false,
            prof: None,
            web_package,
            web_canvas_id,
            web_title,
            web_template,
            web_files,
            package_profiles: f.package,
            active: None,
            test: f.test,
            watch,
            root,
            nightly: nightly_from(std::env::var("TRINO_NIGHTLY").ok(), f.toolchain.nightly),
            build_threads,
            runtime_threads,
        })
    }

    /// `--project <dir>` (removed from `args`), `$TRINO_PROJECT`, a
    /// `trino.toml` in the current directory, else the engine.
    pub fn select(args: &mut Vec<String>) -> Result<Self, String> {
        if let Some(i) = args.iter().position(|a| a == "--project") {
            if i + 1 >= args.len() {
                return Err("--project needs a directory".into());
            }
            let dir = PathBuf::from(args.remove(i + 1));
            args.remove(i);
            return Self::load(&dir);
        }
        if let Ok(dir) = std::env::var("TRINO_PROJECT")
            && !dir.is_empty()
        {
            return Self::load(Path::new(&dir));
        }
        if let Ok(cwd) = std::env::current_dir()
            && cwd.join("trino.toml").is_file()
        {
            return Self::load(&cwd);
        }
        Ok(Self::engine())
    }

    /// `Ok` when the project targets `t`; otherwise an error that names
    /// the `trino.toml` field to change.
    pub fn require(&self, t: Target) -> Result<(), String> {
        if self.platforms.contains(&t) {
            return Ok(());
        }
        let file = self
            .manifest
            .as_ref()
            .map_or_else(|| "trino.toml".to_string(), |m| m.display().to_string());
        let listed = self
            .platforms
            .iter()
            .map(|p| format!("\"{}\"", p.key()))
            .collect::<Vec<_>>()
            .join(", ");
        Err(format!(
            "project `{}` does not target {}: {file} has [project] platforms = [{listed}] \
             (add \"{}\" there to build it)",
            self.name,
            t.key(),
            t.key()
        ))
    }

    /// What a batch command (`build all`, `assets all`, `test all`) does on
    /// each platform: `(platform, runs)`, in [`Target::ALL`] order — the
    /// platforms the project leaves out are skipped.
    pub fn batch(&self) -> Vec<(Target, bool)> {
        Target::ALL
            .iter()
            .map(|t| (*t, self.platforms.contains(t)))
            .collect()
    }

    /// Output ROM / app: `target/n64/<name>.z64`, `target/3ds/<name>.3dsx`.
    pub fn rom(&self) -> PathBuf {
        self.root.join(format!("target/n64/{}.z64", self.name))
    }

    pub fn app_3dsx(&self) -> PathBuf {
        self.root.join(format!("target/3ds/{}.3dsx", self.name))
    }

    /// The staticlib cargo writes for the N64 host crate, relative to the
    /// project root (the in-container working directory).
    pub fn n64_staticlib(&self) -> String {
        format!(
            "target/mips-nintendo64-none/release/lib{}.a",
            self.n64_package.replace('-', "_")
        )
    }

    pub fn n3ds_elf(&self) -> PathBuf {
        self.root.join(format!(
            "target/armv6k-nintendo-3ds/release/{}.elf",
            self.n3ds_bin
        ))
    }
}

/// What an instrumented N64 build measures beyond the trace's zones and the
/// backend counters (`--prof`, `TRINO_PROF`; issue #79, ADR 0038).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfMode {
    /// The zones and counters alone: the same build as `--trace`.
    Scopes,
    /// Drain after every RSP command and time it (`TRINO_PROF_RSP:` lines).
    Rsp,
    /// Sample the CPU's PC from a timer interrupt (`TRINO_PROF_SAMPLE:`).
    Sample,
}

impl ProfMode {
    pub fn parse(s: &str) -> Result<ProfMode, String> {
        match s {
            "scopes" | "counters" => Ok(ProfMode::Scopes),
            "rsp" => Ok(ProfMode::Rsp),
            "sample" => Ok(ProfMode::Sample),
            other => Err(format!("--prof {other}: expected scopes, rsp or sample")),
        }
    }

    /// `trino-platform-n64`'s feature for this mode, if it has one.
    pub fn feature(self) -> Option<&'static str> {
        match self {
            ProfMode::Scopes => None,
            ProfMode::Rsp => Some("prof-rsp"),
            ProfMode::Sample => Some("prof-sample"),
        }
    }

    /// Take `--prof <mode>` out of `args`; else `TRINO_PROF` when the
    /// command is an N64 `build`, `run` or `test` (the variable stays
    /// harmless for every other command).
    pub fn take(args: &mut Vec<String>) -> Result<Option<ProfMode>, String> {
        if let Some(i) = args.iter().position(|a| a == "--prof") {
            let v = args
                .get(i + 1)
                .cloned()
                .ok_or("--prof needs scopes, rsp or sample")?;
            args.drain(i..i + 2);
            return ProfMode::parse(&v).map(Some);
        }
        let n64 = matches!(
            (
                args.first().map(String::as_str),
                args.get(1).map(String::as_str)
            ),
            (Some("build" | "run" | "test"), Some("n64"))
        );
        match std::env::var("TRINO_PROF") {
            Ok(v) if n64 && !v.trim().is_empty() && v.trim() != "off" => {
                ProfMode::parse(v.trim()).map(Some)
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn prof_modes_parse_and_choose_features() {
        assert_eq!(ProfMode::parse("rsp"), Ok(ProfMode::Rsp));
        assert_eq!(ProfMode::parse("counters"), Ok(ProfMode::Scopes));
        assert!(ProfMode::parse("gpu").is_err());
        let mut args: Vec<String> = ["test", "n64", "--prof", "sample"]
            .map(String::from)
            .to_vec();
        assert_eq!(ProfMode::take(&mut args), Ok(Some(ProfMode::Sample)));
        assert_eq!(args, ["test", "n64"]);
        let mut p = Project::engine();
        assert!(p.trace_features().is_empty(), "a plain build");
        p.trace = true;
        assert_eq!(p.trace_features(), ["--features", "trino-core/trace"]);
        p.prof = Some(ProfMode::Rsp);
        assert_eq!(
            p.trace_features(),
            ["--features", "trino-core/trace,trino-platform-n64/prof-rsp"]
        );
        p.prof = Some(ProfMode::Scopes);
        assert_eq!(p.trace_features(), ["--features", "trino-core/trace"]);
    }

    use super::*;

    const SAMPLE: &str = r#"
[project]
name = "my-game"
title = "My Game"
author = "Studio"

[n64]
package = "my-game-n64"

[3ds]
package = "my-game-3ds"
bin = "my-game-3ds"
icon = "assets/icon.png"

[test]
pc_goldens = ["title", "menu/options"]
n64_goldens = ["level"]
n64_max_frame_us = 33333
watch = ["game"]
"#;

    #[test]
    fn parses_a_project() {
        let p = Project::parse(SAMPLE, "/g".into(), "/e".into()).unwrap();
        assert!(!p.is_engine);
        assert_eq!(p.n64_save, "eeprom16k");
        assert_eq!(p.n64_rsp_arena_kb, None, "the heap, unless asked");
        let arena = SAMPLE.replace(
            "package = \"my-game-n64\"",
            "package = \"my-game-n64\"\nrsp_arena_kb = 256",
        );
        let a = Project::parse(&arena, "/g".into(), "/e".into()).unwrap();
        assert_eq!(a.n64_rsp_arena_kb, Some(256));
        assert_eq!(
            p.n64_staticlib(),
            "target/mips-nintendo64-none/release/libmy_game_n64.a"
        );
        assert_eq!(p.rom(), PathBuf::from("/g/target/n64/my-game.z64"));
        assert_eq!(
            p.n3ds_elf(),
            PathBuf::from("/g/target/armv6k-nintendo-3ds/release/my-game-3ds.elf")
        );
        assert_eq!(p.n3ds_icon, Some(PathBuf::from("/g/assets/icon.png")));
        assert_eq!(p.test.pc_goldens, ["title", "menu/options"]);
        assert_eq!(p.test.n64_goldens, ["level"]);
        assert_eq!(p.test.n64_max_frame_us, Some(33333));
        assert_eq!(p.watch, ["game"]);
        assert!(p.n3ds_speedup, "the New 3DS speedup is on unless opted out");
        // Rumble Paks unless told otherwise; the clock unless the save is an
        // EEPROM (the EverDrive can't have both), and always in a self-test
        // ROM (Bongo-Kart #180, #182).
        assert_eq!(p.n64_rtc, None);
        assert_eq!(
            crate::n64::n64_header_flags(&p, false),
            " --controller1 n64,pak=rumble --controller2 n64,pak=rumble \
             --controller3 n64,pak=rumble --controller4 n64,pak=rumble"
        );
        assert!(crate::n64::n64_header_flags(&p, true).starts_with(" --rtc --controller1"));
        let sram = SAMPLE.replace(
            "package = \"my-game-n64\"",
            "package = \"my-game-n64\"\nsave = \"sram256k\"",
        );
        let sram = Project::parse(&sram, "/g".into(), "/e".into()).unwrap();
        assert!(crate::n64::n64_header_flags(&sram, false).starts_with(" --rtc "));
        let plain = SAMPLE.replace(
            "package = \"my-game-n64\"",
            "package = \"my-game-n64\"\nrtc = false\npak = \"controller\"",
        );
        let c = Project::parse(&plain, "/g".into(), "/e".into()).unwrap();
        assert_eq!(
            crate::n64::n64_header_flags(&c, true),
            " --controller1 n64,pak=controller --controller2 n64,pak=controller \
             --controller3 n64,pak=controller --controller4 n64,pak=controller"
        );
        let bad = SAMPLE.replace(
            "package = \"my-game-n64\"",
            "package = \"my-game-n64\"\npak = \"transfer\"",
        );
        let e = Project::parse(&bad, "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("[n64] pak"), "{e}");
    }

    /// `[threads]` (issue #101): `auto` by default, counts and `-N`
    /// parsed, a typo named.
    #[test]
    fn thread_budgets_parse_with_auto_by_default() {
        use trino_core::ThreadSetting as T;
        let p = Project::parse(SAMPLE, "/g".into(), "/e".into()).unwrap();
        assert_eq!((p.build_threads, p.runtime_threads), (T::Auto, T::Auto));
        let full = format!("{SAMPLE}\n[threads]\nbuild = \"6\"\nruntime = \"-2\"\n");
        let p = Project::parse(&full, "/g".into(), "/e".into()).unwrap();
        assert_eq!(
            (p.build_threads, p.runtime_threads),
            (T::Count(6), T::AllBut(2))
        );
        let bad = format!("{SAMPLE}\n[threads]\nbuild = \"lots\"\n");
        let e = Project::parse(&bad, "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("[threads] build") && e.contains("lots"), "{e}");
    }

    /// `[editor]` (ADR 0100) is the editor's: every command takes a project
    /// that has it, and a wrong one is said here too.
    #[test]
    fn the_editors_table_is_taken_and_checked() {
        let with = |table: &str| {
            let text = format!("{SAMPLE}\n[editor]\n{table}\n");
            Project::parse(&text, "/g".into(), "/e".into())
        };
        assert!(with("after_save = [\"cargo\", \"run\", \"-p\", \"levels\"]").is_ok());
        for wrong in ["after_save = \"cargo run\"", "after_saves = [\"cargo\"]"] {
            let Err(e) = with(wrong) else {
                panic!("taken: {wrong}");
            };
            assert!(e.contains("after_save"), "{e}");
        }
    }

    /// The shipping keys (issue #61): `[pc]`'s packaging, `[steam]`,
    /// `[itch]`, `[3ds]`'s `.cia`; defaults and the checks on them.
    #[test]
    fn shipping_keys_parse_with_defaults_and_checks() {
        let p = Project::parse(SAMPLE, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.ship.identifier, "org.trino.my-game");
        assert_eq!(p.ship.profile, "native");
        assert_eq!(p.ship.icon, None);
        assert_eq!(p.steam_app_id, None);
        assert!(p.steam_depots.is_empty());
        let full = format!(
            "{SAMPLE}\n[steam]\napp_id = 480\ndepots = {{ linux = 900 }}\n\n[itch]\ntarget = \"me/game\"\n"
        )
        .replace(
            "[3ds]\n",
            "[3ds]\nproduct_code = \"CTR-P-ABCD\"\nunique_id = \"0xFF123\"\nbanner = \"b.png\"\n",
        )
        .replace(
            "[n64]",
            "[pc]\nicon = \"icon.png\"\nidentifier = \"com.ex.game\"\npublisher = \"Ex\"\n\
             version = \"2.0.0\"\nfeatures = [\"gamepad\", \"steam\"]\nprofile = \"n64\"\n\
             crash_upload = \"https://c.ex.com/r\"\n\n[n64]",
        );
        let p = Project::parse(&full, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.ship.icon, Some(PathBuf::from("/g/icon.png")));
        assert_eq!(p.ship.identifier, "com.ex.game");
        assert_eq!(p.ship.publisher, "Ex");
        assert_eq!(p.ship.version.as_deref(), Some("2.0.0"));
        assert_eq!(
            p.ship.features.as_deref(),
            Some(&["gamepad".to_string(), "steam".into()][..])
        );
        assert_eq!(p.ship.profile, "n64");
        assert_eq!(p.ship.crash_upload.as_deref(), Some("https://c.ex.com/r"));
        assert_eq!(p.steam_app_id, Some(480));
        assert_eq!(p.steam_depots["windows"], 481, "app id + 1 by default");
        assert_eq!(p.steam_depots["linux"], 900);
        assert_eq!(p.steam_depots["macos"], 483);
        assert_eq!(p.itch_target.as_deref(), Some("me/game"));
        assert_eq!(p.cia.product_code.as_deref(), Some("CTR-P-ABCD"));
        assert_eq!(p.cia.banner, Some(PathBuf::from("/g/b.png")));
        for (bad, why) in [
            ("[pc]\nidentifier = \"nodots\"\n\n[n64]", "reverse-DNS"),
            (
                "[pc]\ncrash_upload = \"http://example.com\"\n\n[n64]",
                "https://",
            ),
            (
                "[pc]\nprofile = \"gameboy\"\n\n[n64]",
                "native, n64, 3ds or web",
            ),
        ] {
            let e = Project::parse(&SAMPLE.replace("[n64]", bad), "/g".into(), "/e".into())
                .unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        let e = Project::parse(
            &format!("{SAMPLE}\n[steam]\napp_id = 1\ndepots = {{ dos = 2 }}\n"),
            "/g".into(),
            "/e".into(),
        )
        .unwrap_err();
        assert!(e.contains("unknown OS `dos`"), "{e}");
    }

    #[test]
    fn the_new_3ds_speedup_can_be_opted_out() {
        let off = SAMPLE.replace("[3ds]\n", "[3ds]\nspeedup = false\n");
        assert_ne!(off, SAMPLE);
        let p = Project::parse(&off, "/g".into(), "/e".into()).unwrap();
        assert!(!p.n3ds_speedup);
        assert!(Project::engine().n3ds_speedup);
    }

    /// GitHub #119: each game's 3DS save folder is named after it, as its
    /// PC and Web saves are.
    #[test]
    fn the_3ds_save_folder_is_the_projects_own() {
        let p = Project::parse(SAMPLE, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.n3ds_save_name, p.name);
        assert_eq!(Project::engine().n3ds_save_name, "castle64");
        let named = SAMPLE.replace("[3ds]\n", "[3ds]\nsave_name = \"my-save\"\n");
        let p = Project::parse(&named, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.n3ds_save_name, "my-save");
        let bad = SAMPLE.replace("[3ds]\n", "[3ds]\nsave_name = \"My Save\"\n");
        let e = Project::parse(&bad, "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("save_name"), "{e}");
        // A project name FAT wouldn't keep gets a folder that it does.
        assert_eq!(save_name_of("My Game!"), "my_game_");
    }

    #[test]
    fn nightly_pin_env_over_file_over_floating() {
        let pinned = Some("nightly-2026-01-02".to_string());
        assert_eq!(nightly_from(None, None), "nightly");
        assert_eq!(nightly_from(None, pinned.clone()), "nightly-2026-01-02");
        assert_eq!(
            nightly_from(Some("nightly-2026-03-04".into()), pinned.clone()),
            "nightly-2026-03-04"
        );
        assert_eq!(
            nightly_from(Some(String::new()), pinned),
            "nightly-2026-01-02"
        );
        let with = format!("{SAMPLE}\n[toolchain]\nnightly = \"nightly-2026-05-06\"\n");
        let p = Project::parse(&with, "/g".into(), "/e".into()).unwrap();
        if std::env::var("TRINO_NIGHTLY").is_err() {
            assert_eq!(p.nightly, "nightly-2026-05-06");
        }
    }

    #[test]
    fn the_pc_section_takes_a_quality_table() {
        let with = format!(
            "{SAMPLE}\n[pc]\npackage = \"desk\"\n\n[pc.quality]\ndefault = \"medium\"\n\
             presets = \"assets/quality.ron\"\n"
        );
        let p = Project::parse(&with, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.pc_package, "desk");
        // Only the quality: the package keeps its default.
        let only = format!("{SAMPLE}\n[pc.quality]\ndefault = \"auto\"\n");
        let p = Project::parse(&only, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.pc_package, "my-game-pc");
        for bad in ["default = \"epic\"", "level = 2"] {
            let text = format!("{SAMPLE}\n[pc.quality]\n{bad}\n");
            assert!(
                Project::parse(&text, "/g".into(), "/e".into()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_bad_names_and_titles() {
        let bad = SAMPLE.replace("my-game\"\ntitle", "my game\"\ntitle");
        assert!(Project::parse(&bad, "/g".into(), "/e".into()).is_err());
        let long = SAMPLE.replace("My Game", "A title far too long for the N64");
        assert!(Project::parse(&long, "/g".into(), "/e".into()).is_err());
        let accent = SAMPLE.replace("My Game", "My Game ç");
        assert!(Project::parse(&accent, "/g".into(), "/e".into()).is_err());
    }

    /// A manifest written before `platforms` existed parses as it always
    /// did and targets the three platforms of then (the Web is opted into
    /// by name: it needs a `web` host crate).
    #[test]
    fn a_manifest_without_platforms_targets_everything() {
        let p = Project::parse(SAMPLE, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.platforms, Target::DEFAULT);
        assert_eq!(p.web_package, "my-game-web");
        assert_eq!(p.web_canvas_id, "trino-canvas");
        assert_eq!(p.web_title, "My Game");
        assert_eq!(p.pc_package, "my-game-pc");
        assert_eq!(p.n64_package, "my-game-n64");
        assert_eq!(p.n3ds_bin, "my-game-3ds");
        assert_eq!(
            p.batch().last(),
            Some(&(Target::Web, false)),
            "the Web is skipped unless listed"
        );
        for t in Target::DEFAULT {
            p.require(t).unwrap();
        }
        let e = p.require(Target::Web).unwrap_err();
        assert!(e.contains("does not target web"), "{e}");
    }

    fn with_platforms(list: &str) -> String {
        SAMPLE.replace(
            "author = \"Studio\"\n",
            &format!("author = \"Studio\"\nplatforms = {list}\n"),
        )
    }

    #[test]
    fn platforms_parse_dedupe_and_sort() {
        let p = Project::parse(
            &with_platforms(r#"["3ds", "pc", "3ds"]"#),
            "/g".into(),
            "/e".into(),
        )
        .unwrap();
        assert_eq!(p.platforms, [Target::Pc, Target::N3ds]);
        assert_eq!(
            p.batch(),
            [
                (Target::Pc, true),
                (Target::N64, false),
                (Target::N3ds, true),
                (Target::Web, false)
            ]
        );
        let pc = format!(
            "{}\n[pc]\npackage = \"desk\"\n",
            with_platforms(r#"["pc"]"#)
        );
        let p = Project::parse(&pc, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.pc_package, "desk");
    }

    #[test]
    fn console_sections_are_only_required_for_listed_platforms() {
        // PC only: no [n64] and no [3ds] at all.
        let pc_only = "[project]\nname = \"my-game\"\ntitle = \"My Game\"\nplatforms = [\"pc\"]\n";
        let p = Project::parse(pc_only, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.platforms, [Target::Pc]);
        assert!(p.n64_package.is_empty() && p.n3ds_package.is_empty());
        // Listed but missing: the error says which section and the way out.
        let n64 = pc_only.replace(r#"["pc"]"#, r#"["pc", "n64"]"#);
        let e = Project::parse(&n64, "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("[n64] is missing"), "{e}");
        assert!(e.contains("[project] platforms"), "{e}");
        let n3ds = pc_only.replace(r#"["pc"]"#, r#"["3ds"]"#);
        let e = Project::parse(&n3ds, "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("[3ds] is missing"), "{e}");
        // Without the field every section is needed, as before.
        let e = Project::parse(
            &pc_only.replace("platforms = [\"pc\"]\n", ""),
            "/g".into(),
            "/e".into(),
        )
        .unwrap_err();
        assert!(e.contains("[n64] is missing"), "{e}");
    }

    #[test]
    fn bad_platform_lists_are_rejected() {
        for (list, needle) in [
            (r#"["pc", "wii"]"#, "unknown platform `wii`"),
            (r#"["n3ds"]"#, "unknown platform `n3ds`"),
            ("[]", "platforms is empty"),
        ] {
            let e = Project::parse(&with_platforms(list), "/g".into(), "/e".into()).unwrap_err();
            assert!(e.contains(needle), "{list}: {e}");
        }
        let e = Project::parse(&with_platforms("\"pc\""), "/g".into(), "/e".into()).unwrap_err();
        assert!(e.contains("platforms"), "{e}");
    }

    #[test]
    fn requiring_a_missing_platform_names_the_field_and_the_file() {
        let mut p = Project::parse(
            &with_platforms(r#"["pc", "3ds"]"#),
            "/g".into(),
            "/e".into(),
        )
        .unwrap();
        p.manifest = Some("/g/trino.toml".into());
        p.require(Target::Pc).unwrap();
        p.require(Target::N3ds).unwrap();
        let e = p.require(Target::N64).unwrap_err();
        assert!(e.contains("does not target n64"), "{e}");
        assert!(
            e.contains(r#"/g/trino.toml has [project] platforms = ["pc", "3ds"]"#),
            "{e}"
        );
        assert!(e.contains(r#"add "n64""#), "{e}");
    }

    #[test]
    fn targets_parse_their_command_line_spellings() {
        for t in Target::ALL {
            assert_eq!(Target::parse(t.key()), Some(t));
        }
        assert_eq!(Target::parse("n3ds"), Some(Target::N3ds));
        assert_eq!(Target::parse("xbox"), None);
    }

    #[test]
    fn engine_default_matches_the_in_repo_apps() {
        let p = Project::engine();
        assert!(p.is_engine);
        assert_eq!(p.platforms, Target::ALL);
        assert_eq!(
            p.n64_staticlib(),
            "target/mips-nintendo64-none/release/libtrino_app_n64.a"
        );
        assert!(p.rom().ends_with("target/n64/trino.z64"));
        assert!(p.n3ds_elf().ends_with("release/trino-3ds.elf"));
        assert_eq!(p.web_package, "trino-app-web");
    }

    #[test]
    fn the_web_section_names_the_host_canvas_and_title() {
        let text = with_platforms(r#"["pc", "web"]"#)
            + "
[web]
package = \"game-www\"
canvas_id = \"stage\"
page_title = \"My Game ' Web\"
";
        let p = Project::parse(&text, "/g".into(), "/e".into()).unwrap();
        assert_eq!(p.platforms, [Target::Pc, Target::Web]);
        p.require(Target::Web).unwrap();
        assert_eq!(
            (
                p.web_package.as_str(),
                p.web_canvas_id.as_str(),
                p.web_title.as_str()
            ),
            ("game-www", "stage", "My Game ' Web")
        );
        let bad = text.replace("canvas_id", "canvas");
        assert!(Project::parse(&bad, "/g".into(), "/e".into()).is_err());
    }
}
