//! The bake record (issue #224): what each baked entry was made from, so a
//! development run bakes again only the entries something changed for.
//!
//! The record is a text file beside the baked folder
//! (`<out>.trino-record`, next to the stamp of [`crate::stamp`]), so the
//! folder itself holds what a clean bake writes and nothing else. Per unit
//! (a sprite, a sound, a model, a font, a raw blob, an animation graph, a
//! collision mesh, a group's bundle) it has:
//! - a hash of its settings: its manifest entry and those it reads (a LUT's,
//!   a graph's models');
//! - every file it read, by content hash, and every place looked at before
//!   the one that was found, as missing: an override that appears or goes
//!   away is a change like any other;
//! - the files it wrote, by content hash;
//! - what the bake reports for it (`index.toml`'s fields).
//!
//! A unit is reused when all of that still holds. Anything else, a record
//! that is missing, damaged or another pipeline's ([`tool_version`]), means
//! a bake: the rule is "skip only when sure".
//!
//! Hashes decide. On Unix a file's size and times save reading it again:
//! they are kept for files that had been still for two seconds when they
//! were hashed ([`SETTLED`]), so a file rewritten inside one tick of the
//! clock is never taken for the old one. Elsewhere there is no change time
//! to tell a file swapped for another of the same size and date, so every
//! listed file is read on every bake ([`TIMES_TELL`]).
//!
//! A long bake saves the record as it goes ([`Session::checkpoint`]): one
//! that is killed is taken up where it was.
//!
//! What costs next to nothing (the mix, the presets, UI screens, string
//! tables, particles, LUTs, scenes) has no unit: it bakes every time.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::bake::BakedEntry;
use crate::manifest::{Manifest, Platform};

mod config;
/// `build.rs`'s; `program` reads a lock file with it too.
#[allow(dead_code)] // `build.rs` uses the rest of it.
mod lock;
mod probe;
mod program;

/// How a recorded bake ([`crate::bake_recorded`]) treats the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BakeMode {
    /// Bake what changed since the record was written.
    #[default]
    Changed,
    /// Bake everything, and write the record anew.
    Full,
}

impl BakeMode {
    /// `$TRINO_BAKE`: `full` bakes everything (CI sets it); anything else,
    /// or nothing, only what changed.
    pub fn from_env() -> BakeMode {
        match std::env::var("TRINO_BAKE") {
            Ok(v) if v.eq_ignore_ascii_case("full") => BakeMode::Full,
            _ => BakeMode::Changed,
        }
    }
}

/// The record of a baked folder (`target/assets/pc` →
/// `target/assets/pc.trino-record`).
pub fn record_path(out_dir: &Path) -> PathBuf {
    let mut name = out_dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".trino-record");
    out_dir.with_file_name(name)
}

/// Wait for this program's turn at the baked folder; dropping it ends the
/// turn. The editor and the game it runs rebake one folder on the same save:
/// one after the other, the second finds the work done; at once, one could
/// read a file the other had only begun to write. The system lets the lock
/// go with the program that held it. `None` where there is no locking: the
/// bake goes on without.
pub(crate) fn turn(out_dir: &Path) -> Option<std::fs::File> {
    let path = record_path(out_dir).with_extension("trino-lock");
    std::fs::create_dir_all(path.parent()?).ok()?;
    // (Not cut to nothing on opening: it may be locked by the other.)
    let mut open = std::fs::File::options();
    let file = open.write(true).create(true).truncate(false);
    let file = file.open(path).ok()?;
    file.lock().ok()?;
    Some(file)
}

const HEADER: &str = "trino bake record v1";

/// How long a file must have been still before its size and times are
/// trusted to stand for its content: past the tick of the coarsest clock
/// (2 s on FAT).
const SETTLED: Duration = Duration::from_secs(2);

/// Whether equal size and times mean equal content. Unix has the change
/// time, which no program can set back; the others' times are all the
/// writer's to choose (an archive with fixed dates, a copy that keeps them).
const TIMES_TELL: bool = cfg!(unix);

/// How often a running bake saves the record.
const CHECKPOINT: Duration = Duration::from_secs(5);

/// What bakes:
/// - the pipeline's sources and the compiler (`build.rs`);
/// - the libraries it links, by the lock file of the workspace being built;
/// - what those libraries make of a few samples ([`probe`]), for the
///   options they were compiled with.
///
/// Two programs of one workspace (xtask, the game, the editor) that bake
/// the same bytes have the same version, whatever else they link.
///
/// When the libraries can't be told (a `[patch]` with a folder, `paths` in a
/// cargo configuration, a target folder moved away from its lock file,
/// another project's lock file), it is the program's own identity: rebuilt,
/// it bakes everything once.
fn tool_version(platform: Platform) -> String {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    let known = *KNOWN.get_or_init(|| {
        !env!("TRINO_PIPELINE_SOURCES").is_empty()
            && program::goes_by(
                env!("TRINO_PIPELINE_LOCK"),
                env!("TRINO_PIPELINE_LIBRARY_NAMES"),
            )
    });
    let made_of = if known {
        concat!(
            env!("TRINO_PIPELINE_SOURCES"),
            "-",
            env!("TRINO_PIPELINE_LIBRARIES")
        )
        .to_string()
    } else {
        let (len, time) = crate::stamp::tool();
        format!("program-{len}-{time}")
    };
    let compiler = env!("TRINO_PIPELINE_COMPILER");
    static PROBES: [OnceLock<String>; 2] = [OnceLock::new(), OnceLock::new()];
    let probe = PROBES[usize::from(platform == Platform::Web)]
        .get_or_init(|| hash_bytes(&probe::bytes(platform)));
    format!("{made_of}-{compiler}-{probe}")
}

/// One unit of a bake, as the record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Unit {
    /// Hash of the settings.
    settings: String,
    /// (path under `assets/`, content hash or `MISSING`).
    inputs: Vec<(String, String)>,
    /// (path under the baked folder, content hash).
    outputs: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    entries: Vec<SavedEntry>,
    /// A model's bind-pose box, as bits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bounds: Option<[u32; 6]>,
    /// A model's submeshes, when it has ranges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    submeshes: Option<usize>,
    /// A generated level's measured error, as bits (issue #376).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lod_error: Option<u32>,
    /// A model's triangles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tris: Option<usize>,
}

const MISSING: &str = "missing";

/// [`BakedEntry`] on disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedEntry {
    logical: String,
    id: u32,
    kind: String,
    file: String,
    format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_3ds: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n64_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compressed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ktx2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graded_3ds: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follows: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<String>,
}

impl SavedEntry {
    fn of(e: &BakedEntry) -> SavedEntry {
        SavedEntry {
            logical: e.logical.clone(),
            id: e.id,
            kind: e.kind.to_string(),
            file: e.file.clone(),
            format: e.format.clone(),
            preview_3ds: e.preview_3ds.clone(),
            n64_format: e.n64_format.clone(),
            compressed: e.compressed.clone(),
            ktx2: e.ktx2.clone(),
            graded: e.graded.clone(),
            graded_3ds: e.graded_3ds.clone(),
            follows: e.follows.clone(),
            of: e.of.clone(),
        }
    }

    /// The entry, unchanged by this bake.
    fn entry(&self) -> Option<BakedEntry> {
        let kind = ["sprite", "sound", "music", "model", "font", "blob"]
            .into_iter()
            .find(|k| *k == self.kind)?;
        Some(BakedEntry {
            logical: self.logical.clone(),
            id: self.id,
            kind,
            file: self.file.clone(),
            format: self.format.clone(),
            preview_3ds: self.preview_3ds.clone(),
            n64_format: self.n64_format.clone(),
            compressed: self.compressed.clone(),
            ktx2: self.ktx2.clone(),
            graded: self.graded.clone(),
            graded_3ds: self.graded_3ds.clone(),
            changed: false,
            groups: Vec::new(),
            follows: self.follows.clone(),
            of: self.of.clone(),
        })
    }
}

/// A file's size and times: a shortcut past hashing it, never the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stat {
    len: i64,
    /// Nanoseconds since 1970.
    modified: i64,
    /// The inode's change time (Unix): a file moved over another keeps its
    /// own modification time, not this.
    changed: i64,
}

impl Stat {
    fn of(m: &std::fs::Metadata) -> Option<Stat> {
        let modified = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            m.ctime()
                .checked_mul(1_000_000_000)?
                .checked_add(m.ctime_nsec())?
        };
        #[cfg(not(unix))]
        let changed = 0;
        Some(Stat {
            len: i64::try_from(m.len()).ok()?,
            modified: i64::try_from(modified.as_nanos()).ok()?,
            changed,
        })
    }

    /// Whether the file had been still for [`SETTLED`] at `now`.
    fn settled(&self, now: SystemTime) -> bool {
        now.duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_nanos()).ok())
            .is_some_and(|now| {
                now.saturating_sub(self.modified.max(self.changed)) > SETTLED.as_nanos() as i64
            })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct KnownFile {
    #[serde(flatten)]
    stat: Stat,
    hash: String,
}

#[derive(Default, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    tool: String,
    platform: String,
    #[serde(default)]
    units: BTreeMap<String, Unit>,
    /// Settled files, `in/<path under assets>` and `out/<path under the
    /// baked folder>`.
    #[serde(default)]
    files: BTreeMap<String, KnownFile>,
}

impl Record {
    fn parse(text: &str) -> Option<Record> {
        let (head, body) = text.split_once('\n')?;
        let sum = head.strip_prefix(HEADER)?.trim();
        (sum == hash_bytes(body.as_bytes())).then_some(())?;
        toml::from_str(body).ok()
    }

    fn text(&self) -> Option<String> {
        let body = toml::to_string(self).ok()?;
        Some(format!("{HEADER} {}\n{body}", hash_bytes(body.as_bytes())))
    }
}

/// SipHash with fixed keys: a change detector, not a signature. The
/// standard library may change it with the compiler, and so does
/// [`tool_version`].
fn hash_bytes(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.write_usize(bytes.len());
    format!("{:016x}", h.finish())
}

/// What a path holds now.
#[derive(Clone, Debug, PartialEq)]
enum Content {
    Missing,
    /// It can't be read, or it changed while it was: nothing is sure.
    Unsure,
    File {
        stat: Option<Stat>,
        settled: bool,
        hash: String,
    },
}

impl Content {
    fn hash(&self) -> Option<&str> {
        match self {
            Content::Missing => Some(MISSING),
            Content::Unsure => None,
            Content::File { hash, .. } => Some(hash),
        }
    }
}

/// What a unit baked: its report entries and, for a model, its box and how
/// many submeshes it has.
#[derive(Default)]
pub(crate) struct UnitBake {
    pub entries: Vec<BakedEntry>,
    pub bounds: Option<Bounds>,
    pub submeshes: usize,
    /// How far a generated level is from the full mesh, metres.
    pub lod_error: Option<f32>,
    pub tris: usize,
    /// Files it wrote that are no entry's (a scene's `.products`): kept and
    /// swept with it.
    pub extra: Vec<String>,
}

impl UnitBake {
    /// What a scene's bake asks of the model `blob`.
    pub fn of_model(blob: &[u8], lod_error: Option<f32>) -> UnitBake {
        UnitBake {
            entries: Vec::new(),
            bounds: crate::model::tmdl_bounds(blob),
            submeshes: crate::model::tmdl_submeshes(blob),
            lod_error,
            tris: crate::model::tmdl_tris(blob),
            extra: Vec::new(),
        }
    }
}

pub(crate) type Bounds = ([f32; 3], [f32; 3]);

/// One bake's view of the record. [`Session::off`] is a plain bake: no
/// record is read, kept or written.
pub(crate) struct Session<'a> {
    assets: &'a Path,
    out: &'a Path,
    platform: Platform,
    on: bool,
    old: Record,
    /// The record as it is on disk, and when this bake last wrote it.
    disk: Mutex<(String, Instant)>,
    /// [`TIMES_TELL`] and [`CHECKPOINT`], which the tests change.
    times_tell: bool,
    checkpoint: Duration,
    /// Paths hashed in this bake, by their key in [`Record::files`].
    seen: Mutex<HashMap<String, Content>>,
    /// The content hash of every baked file this bake wrote or kept.
    outputs: Mutex<BTreeMap<String, String>>,
    units: Mutex<BTreeMap<String, Unit>>,
    ran: Mutex<BTreeSet<String>>,
    /// Raised while the bake runs, it ends before the next unit that would
    /// bake ([`Session::until`]).
    stop: Option<&'a AtomicBool>,
}

/// What a unit answers in a bake that was told to stop.
pub(crate) const STOPPED: &str = "the bake was stopped";

impl<'a> Session<'a> {
    pub fn off(assets: &'a Path, platform: Platform, out: &'a Path) -> Session<'a> {
        Session {
            assets,
            out,
            platform,
            on: false,
            old: Record::default(),
            disk: Mutex::new((String::new(), Instant::now())),
            times_tell: TIMES_TELL,
            checkpoint: CHECKPOINT,
            seen: Mutex::default(),
            outputs: Mutex::default(),
            units: Mutex::default(),
            ran: Mutex::default(),
            stop: None,
        }
    }

    /// This bake, for as long as `stop` is not raised. What is done by then
    /// is recorded; the rest is the next bake's.
    pub fn until(mut self, stop: Option<&'a AtomicBool>) -> Session<'a> {
        self.stop = stop;
        self
    }

    /// [`Session::until`]'s flag, for work that asks it itself.
    pub(crate) fn stop_flag(&self) -> Option<&'a AtomicBool> {
        self.stop
    }

    /// An error ([`STOPPED`]) once the bake was told to stop.
    pub(crate) fn go_on(&self) -> Result<(), String> {
        match self.stop {
            Some(s) if s.load(Ordering::Relaxed) => Err(STOPPED.to_string()),
            _ => Ok(()),
        }
    }

    /// Whether a later bake can keep what this one makes.
    pub(crate) fn recording(&self) -> bool {
        self.on
    }

    pub fn open(
        assets: &'a Path,
        platform: Platform,
        out: &'a Path,
        mode: BakeMode,
    ) -> Session<'a> {
        let mut s = Session::off(assets, platform, out);
        s.on = true;
        let tool = tool_version(platform);
        if mode == BakeMode::Changed
            && let Ok(text) = std::fs::read_to_string(record_path(out))
            && let Some(old) = Record::parse(&text)
            && old.tool == tool
            && old.platform == platform.key()
        {
            s.old = old;
            s.disk = Mutex::new((text, Instant::now()));
        }
        s.old.tool = tool;
        s.old.platform = platform.key().to_string();
        s
    }

    /// The content at `path`, hashed at most once a bake.
    fn content(&self, key: &str, path: &Path) -> Content {
        if let Some(c) = self.seen.lock().unwrap().get(key) {
            return c.clone();
        }
        let c = self.read_content(key, path);
        self.seen
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_insert(c)
            .clone()
    }

    fn read_content(&self, key: &str, path: &Path) -> Content {
        let stat = || match std::fs::metadata(path) {
            Ok(m) if m.is_file() => Some(Stat::of(&m)),
            _ => None,
        };
        let Some(before) = stat() else {
            return Content::Missing;
        };
        if self.times_tell
            && let Some(known) = self.old.files.get(key)
            && Some(known.stat) == before
        {
            return Content::File {
                stat: before,
                settled: true,
                hash: known.hash.clone(),
            };
        }
        let now = SystemTime::now();
        let Ok(bytes) = std::fs::read(path) else {
            return Content::Unsure;
        };
        if stat() != Some(before) {
            return Content::Unsure;
        }
        Content::File {
            stat: before,
            settled: self.times_tell && before.is_some_and(|s| s.settled(now)),
            hash: hash_bytes(&bytes),
        }
    }

    fn input(&self, rel: &str) -> Content {
        self.content(&format!("in/{rel}"), &self.assets.join(rel))
    }

    /// Whether `unit` still describes the project and the baked folder.
    fn holds(&self, unit: &Unit, settings: &str) -> bool {
        unit.settings == settings
            && unit
                .inputs
                .iter()
                .all(|(p, h)| self.input(p).hash() == Some(h))
            && unit.outputs.iter().all(|(p, h)| {
                self.content(&format!("out/{p}"), &self.out.join(p)).hash() == Some(h)
            })
    }

    /// The recorded unit `key`, kept for this bake when it still holds.
    fn reuse(&self, key: &str, settings: &str) -> Option<Unit> {
        let unit = self.old.units.get(key)?;
        if !self.holds(unit, settings) {
            return None;
        }
        self.outputs
            .lock()
            .unwrap()
            .extend(unit.outputs.iter().cloned());
        self.units
            .lock()
            .unwrap()
            .insert(key.to_string(), unit.clone());
        Some(unit.clone())
    }

    /// The hashes of `inputs` before the bake reads them; `None` when one
    /// can't be told, or the list itself changed meanwhile (a glTF saved
    /// between being asked for its files and being hashed).
    fn fingerprint(
        &self,
        inputs: impl Fn() -> Option<Vec<String>>,
    ) -> Option<Vec<(String, String)>> {
        let list = inputs()?;
        let mut hashed = BTreeMap::new();
        for p in &list {
            hashed.insert(p.clone(), self.input(p).hash()?.to_string());
        }
        (inputs()? == list).then(|| hashed.into_iter().collect())
    }

    /// Bake the unit `key`, or keep what the record says it baked.
    /// `settings` is everything it depends on that is not a file; `inputs`
    /// lists the files (under `assets/`), `None` when they can't be told.
    pub fn unit(
        &self,
        key: &str,
        settings: &dyn std::fmt::Debug,
        inputs: impl Fn() -> Option<Vec<String>>,
        bake: impl FnOnce() -> Result<UnitBake, String>,
    ) -> Result<UnitBake, String> {
        if !self.on {
            return bake();
        }
        let settings = hash_bytes(format!("{settings:?}").as_bytes());
        if let Some(unit) = self.reuse(key, &settings)
            && let Some(entries) = unit.entries.iter().map(SavedEntry::entry).collect()
        {
            return Ok(UnitBake {
                entries,
                bounds: unit.bounds.map(|b| {
                    let f = b.map(f32::from_bits);
                    ([f[0], f[1], f[2]], [f[3], f[4], f[5]])
                }),
                submeshes: unit.submeshes.unwrap_or(0),
                lod_error: unit.lod_error.map(f32::from_bits),
                tris: unit.tris.unwrap_or(0),
                extra: Vec::new(),
            });
        }
        self.go_on()?;
        self.ran.lock().unwrap().insert(key.to_string());
        let inputs = self.fingerprint(inputs);
        let made = bake()?;
        if let Some(inputs) = inputs {
            let files = made.entries.iter().flat_map(|e| {
                [
                    Some(&e.file),
                    e.preview_3ds.as_ref(),
                    e.compressed.as_ref(),
                    e.ktx2.as_ref(),
                    e.graded.as_ref(),
                    e.graded_3ds.as_ref(),
                ]
                .into_iter()
                .flatten()
            });
            let files = files.chain(&made.extra);
            let known = self.outputs.lock().unwrap();
            let outputs: Option<Vec<_>> = files
                .map(|f| Some((f.clone(), known.get(f)?.clone())))
                .collect();
            drop(known);
            if let Some(outputs) = outputs {
                self.keep(
                    key,
                    Unit {
                        settings,
                        inputs,
                        outputs,
                        entries: made.entries.iter().map(SavedEntry::of).collect(),
                        bounds: made
                            .bounds
                            .map(|(a, b)| [a[0], a[1], a[2], b[0], b[1], b[2]].map(f32::to_bits)),
                        submeshes: (made.submeshes > 0).then_some(made.submeshes),
                        lod_error: made.lod_error.map(f32::to_bits),
                        tris: (made.tris > 0).then_some(made.tris),
                    },
                );
            }
        }
        Ok(made)
    }

    /// [`Session::unit`] for one generated file whose bytes the caller
    /// writes ([`Session::write`]) and reports: `file` under the baked
    /// folder. `Ok(None)`: there is nothing to bake for this platform.
    pub fn file_unit(
        &self,
        key: &str,
        file: &str,
        settings: &dyn std::fmt::Debug,
        inputs: impl Fn() -> Option<Vec<String>>,
        bake: impl FnOnce() -> Result<Option<Vec<u8>>, String>,
    ) -> Result<Option<Vec<u8>>, String> {
        if !self.on {
            return bake();
        }
        let settings = hash_bytes(format!("{settings:?}").as_bytes());
        if let Some(unit) = self.reuse(key, &settings) {
            if unit.outputs.is_empty() {
                return Ok(None);
            }
            if let Ok(bytes) = std::fs::read(self.out.join(file)) {
                return Ok(Some(bytes));
            }
        }
        self.go_on()?;
        self.ran.lock().unwrap().insert(key.to_string());
        let inputs = self.fingerprint(inputs);
        let made = bake()?;
        if let Some(inputs) = inputs {
            self.keep(
                key,
                Unit {
                    settings,
                    inputs,
                    outputs: made
                        .iter()
                        .map(|b| (file.to_string(), hash_bytes(b)))
                        .collect(),
                    entries: Vec::new(),
                    bounds: None,
                    submeshes: None,
                    lod_error: None,
                    tris: None,
                },
            );
        }
        Ok(made)
    }

    fn keep(&self, key: &str, unit: Unit) {
        self.units.lock().unwrap().insert(key.to_string(), unit);
        self.checkpoint();
    }

    /// Save the record of a bake still running, every [`CHECKPOINT`]. It is
    /// what [`Session::finish`] leaves after a failed bake: the units done
    /// so far and, as they were recorded, the ones not reached. Whatever
    /// the bake does after it is no danger: the next one takes nothing from
    /// a record without hashing the inputs and the baked files again.
    fn checkpoint(&self) {
        // One worker saves; the others go on.
        if let Ok(mut disk) = self.disk.try_lock()
            && disk.1.elapsed() >= self.checkpoint
        {
            self.save(&mut disk, false);
        }
    }

    /// The content hash of a file this bake wrote or kept (`None` for a
    /// plain bake).
    pub fn output_hash(&self, file: &str) -> Option<String> {
        self.outputs.lock().unwrap().get(file).cloned()
    }

    /// Write a baked file; whether its bytes changed.
    pub fn write(&self, file: &str, bytes: &[u8]) -> Result<bool, String> {
        let changed = crate::bake::write_if_changed(&self.out.join(file), bytes)?;
        if self.on {
            self.outputs
                .lock()
                .unwrap()
                .insert(file.to_string(), hash_bytes(bytes));
        }
        Ok(changed)
    }

    /// The units that baked, sorted (empty for a plain bake).
    pub fn ran(&self) -> Vec<String> {
        self.ran.lock().unwrap().iter().cloned().collect()
    }

    /// Remove the baked files no entry has any more (an asset that left the
    /// manifest, a texture whose format has no second file now): the folder
    /// is then a clean bake's.
    pub fn sweep(&self) {
        if !self.on {
            return;
        }
        let kept = self.outputs.lock().unwrap();
        let Ok(dir) = std::fs::read_dir(self.out) else {
            return;
        };
        for f in dir.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            // `<hash>.<kind>`: the names a bake gives its files.
            let ours = name.split_once('.').is_some_and(|(id, _)| {
                id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            });
            // (One of those, or the index, that a bake ended from outside had
            // half written: `index.toml.<pid>-<n>.part`.)
            let ours = ours || (name.starts_with("index.toml.") && name.ends_with(".part"));
            if ours && !kept.contains_key(&name) && f.path().is_file() {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    /// Write the record: the units that baked or were kept. Best effort,
    /// without it the next start bakes everything. Called after a failed
    /// bake too (`whole` false), so fixing one asset does not bake the
    /// others again: what the bake never got to stays as it was recorded,
    /// for the next one to check.
    pub fn finish(self, whole: bool) {
        if self.on {
            self.save(&mut self.disk.lock().unwrap(), whole);
        }
    }

    fn save(&self, disk: &mut (String, Instant), whole: bool) {
        // In this order while others bake: a unit is listed after its
        // files are hashed and written, so what it names is there.
        let ran = self.ran.lock().unwrap().clone();
        let mut units = self.units.lock().unwrap().clone();
        let outputs = self.outputs.lock().unwrap().clone();
        let seen = self.seen.lock().unwrap().clone();
        // An input saved while the bake ran: which bytes were baked is
        // anybody's guess, so its units are not recorded.
        let moved: BTreeSet<&str> = seen
            .iter()
            .filter_map(|(key, c)| {
                let rel = key.strip_prefix("in/")?;
                let now = match std::fs::metadata(self.assets.join(rel)) {
                    Ok(m) if m.is_file() => Some(Stat::of(&m)),
                    _ => None,
                };
                let then = match c {
                    Content::File { stat, .. } => Some(*stat),
                    _ => None,
                };
                (now != then).then_some(rel)
            })
            .collect();
        units.retain(|_, u| {
            u.inputs.iter().all(|(p, _)| !moved.contains(p.as_str()))
                && u.outputs.iter().all(|(p, h)| outputs.get(p) == Some(h))
        });
        if !whole {
            for (key, unit) in &self.old.units {
                if !ran.contains(key) {
                    units.entry(key.clone()).or_insert_with(|| unit.clone());
                }
            }
        }
        let files = seen
            .iter()
            .filter_map(|(key, c)| match c {
                Content::File {
                    stat: Some(stat),
                    settled: true,
                    hash,
                } => {
                    // A baked file this bake wrote over is not what was
                    // hashed.
                    if let Some(p) = key.strip_prefix("out/")
                        && outputs.get(p) != Some(hash)
                    {
                        return None;
                    }
                    Some((
                        key.clone(),
                        KnownFile {
                            stat: *stat,
                            hash: hash.clone(),
                        },
                    ))
                }
                _ => None,
            })
            .collect();
        let record = Record {
            tool: self.old.tool.clone(),
            platform: self.platform.key().to_string(),
            units,
            files,
        };
        let path = record_path(self.out);
        match record.text() {
            Some(text) if text == disk.0 => {}
            Some(text) => {
                // Whole or not at all: two runs may share a baked folder.
                let mut tmp = path.clone().into_os_string();
                tmp.push(format!(".{}", std::process::id()));
                let tmp = PathBuf::from(tmp);
                if std::fs::write(&tmp, &text).is_err() || std::fs::rename(&tmp, &path).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                } else {
                    disk.0 = text;
                }
            }
            None => {
                let _ = std::fs::remove_file(&path);
                disk.0.clear();
            }
        }
        disk.1 = Instant::now();
    }
}

/// The places [`crate::resolve_source`] looks at for `file`, down to the
/// one it finds, relative to `assets/`.
pub(crate) fn chain(assets: &Path, platform: Platform, file: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let keys = std::iter::once(platform)
        .chain(platform.fallback())
        .map(|p| p.key())
        .chain(std::iter::once("shared"));
    for key in keys {
        let rel = Path::new(key).join(file);
        let found = assets.join(&rel).is_file();
        out.push(rel.to_str()?.to_string());
        if found {
            break;
        }
    }
    Some(out)
}

/// [`chain`] of a model master and the files its glTF names (buffers and
/// images). `None`: they can't be told, so the model bakes every time.
pub(crate) fn model_inputs(assets: &Path, platform: Platform, file: &str) -> Option<Vec<String>> {
    let mut out = chain(assets, platform, file)?;
    let source = out.last()?.clone();
    if source.ends_with(".prim.ron") {
        return Some(out);
    }
    let doc = gltf::Gltf::open(assets.join(&source)).ok()?;
    let buffers = doc.buffers().filter_map(|b| match b.source() {
        gltf::buffer::Source::Uri(uri) => Some(uri),
        gltf::buffer::Source::Bin => None,
    });
    let images = doc.images().filter_map(|i| match i.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        gltf::image::Source::View { .. } => None,
    });
    for uri in buffers.chain(images).filter(|u| !u.starts_with("data:")) {
        // An escaped name or another scheme: the importer's to read.
        if uri.contains(['%', ':']) {
            return None;
        }
        let rel = Path::new(&source).parent()?.join(uri);
        out.push(rel.to_str()?.to_string());
    }
    Some(out)
}

/// The LUT a model bake on `platform` grades through (the PC's makes the
/// consoles' twin, with the N64's): its platform and its master.
pub(crate) fn grading_lut<'m>(
    manifest: &'m Manifest,
    platform: Platform,
    grading: Option<&str>,
) -> Option<(Platform, &'m str)> {
    let by = match platform {
        Platform::Pc => Platform::N64,
        Platform::N64 | Platform::N3ds => platform,
        Platform::Web => return None,
    };
    let decl = manifest.luts.get(grading?.strip_prefix("luts/")?)?;
    Some((by, &decl.file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            tool: "t".into(),
            platform: "pc".into(),
            units: BTreeMap::from([(
                "sprites/a \"b\"\n".to_string(),
                Unit {
                    settings: "s".into(),
                    inputs: vec![("pc/a.png".into(), MISSING.into())],
                    outputs: vec![("0.sprite".into(), "1".into())],
                    entries: Vec::new(),
                    bounds: Some([f32::NAN.to_bits(), 1, 2, 3, 4, u32::MAX]),
                    submeshes: Some(2),
                    lod_error: Some(0.25f32.to_bits()),
                    tris: Some(12),
                },
            )]),
            files: BTreeMap::from([(
                "in/shared/a.png".to_string(),
                KnownFile {
                    stat: Stat {
                        len: 1,
                        modified: i64::MAX,
                        changed: -1,
                    },
                    hash: "2".into(),
                },
            )]),
        }
    }

    #[test]
    fn a_record_reads_back_and_any_damage_drops_it() {
        let text = record().text().unwrap();
        assert_eq!(Record::parse(&text).unwrap(), record());
        for cut in (0..text.len()).filter(|i| text.is_char_boundary(*i)) {
            assert!(Record::parse(&text[..cut]).is_none(), "cut at {cut}");
        }
        for at in 0..text.len() {
            let mut bytes = text.clone().into_bytes();
            bytes[at] ^= 1;
            if let Ok(t) = String::from_utf8(bytes) {
                assert!(Record::parse(&t).is_none(), "byte {at} flipped");
            }
        }
        assert!(Record::parse("").is_none());
    }

    #[test]
    fn times_are_trusted_only_for_a_settled_file() {
        let at = |s: u64| UNIX_EPOCH + Duration::from_secs(s);
        let ns = |s: i64| s * 1_000_000_000;
        let stat = |modified, changed| Stat {
            len: 1,
            modified: ns(modified),
            changed: ns(changed),
        };
        assert!(stat(100, 100).settled(at(103)));
        assert!(!stat(100, 100).settled(at(102)), "two seconds is a tick");
        assert!(!stat(50, 100).settled(at(101)), "just moved here");
        assert!(!stat(200, 0).settled(at(100)), "from the future");
    }

    #[test]
    fn the_record_sits_beside_the_baked_folder() {
        assert_eq!(
            record_path(Path::new("target/assets/pc")),
            Path::new("target/assets/pc.trino-record")
        );
    }

    #[test]
    fn the_tool_version_names_the_compiler_and_the_platforms_libraries() {
        let v = tool_version(Platform::Pc);
        assert_eq!(v, tool_version(Platform::Pc));
        assert_ne!(v, tool_version(Platform::Web), "Basis bakes only there");
        assert!(v.contains(env!("TRINO_PIPELINE_COMPILER")), "{v}");
        // Known by its content or by itself, never by neither.
        let sources = env!("TRINO_PIPELINE_SOURCES");
        let content = !sources.is_empty() && v.starts_with(sources);
        assert_ne!(content, v.starts_with("program-"), "{v}");
        assert!(!content || v.contains(env!("TRINO_PIPELINE_LIBRARIES")));
    }

    /// A project folder with one input; `out` is its baked folder.
    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Folder {
            let f = Folder(tempfile::tempdir().unwrap());
            std::fs::create_dir_all(f.assets().join("shared")).unwrap();
            std::fs::create_dir_all(f.out()).unwrap();
            f.put("one");
            f
        }

        fn assets(&self) -> PathBuf {
            self.0.path().join("assets")
        }

        fn out(&self) -> PathBuf {
            self.0.path().join("baked")
        }

        fn master(&self) -> PathBuf {
            self.assets().join("shared/a.txt")
        }

        /// Write the master, dated an hour ago.
        fn put(&self, text: &str) {
            std::fs::write(self.master(), text).unwrap();
            let f = std::fs::File::options()
                .write(true)
                .open(self.master())
                .unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(3600))
                .unwrap();
        }
    }

    /// Copy the master into the unit `key`'s file, `during` running just
    /// before and just after it is read.
    fn copy(s: &Session, f: &Folder, key: &str, during: impl Fn(bool)) {
        let file = format!("{key}.blob");
        s.unit(
            key,
            &(),
            || Some(vec!["shared/a.txt".into()]),
            || {
                during(false);
                let bytes = std::fs::read(f.master()).unwrap();
                during(true);
                s.write(&file, &bytes)?;
                Ok(UnitBake {
                    entries: vec![BakedEntry {
                        logical: key.into(),
                        id: 0,
                        kind: "blob",
                        file: file.clone(),
                        format: "raw".into(),
                        preview_3ds: None,
                        n64_format: None,
                        compressed: None,
                        ktx2: None,
                        graded: None,
                        graded_3ds: None,
                        changed: true,
                        groups: Vec::new(),
                        follows: None,
                        of: None,
                    }],
                    ..UnitBake::default()
                })
            },
        )
        .unwrap();
    }

    /// The editor and the game it runs bake into one folder: a bake waits for
    /// the one that is at it, in this program or another.
    #[test]
    fn a_bake_waits_for_its_turn_at_the_folder() {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        let f = Folder::new();
        std::fs::write(f.assets().join("manifest.toml"), "version = 1\n").unwrap();
        let other = turn(&f.out()).expect("a lock on this system");
        let (tx, rx) = channel();
        let (assets, out) = (f.assets(), f.out());
        let bake = std::thread::spawn(move || {
            crate::bake_recorded(&assets, Platform::Pc, &out, 1, BakeMode::Changed).unwrap();
            tx.send(()).unwrap();
        });
        let early = rx.recv_timeout(Duration::from_millis(500));
        assert_eq!(early, Err(RecvTimeoutError::Timeout), "it did not wait");
        assert!(!f.out().join("index.toml").exists());
        drop(other);
        rx.recv_timeout(Duration::from_secs(60)).unwrap();
        bake.join().unwrap();
        assert!(f.out().join("index.toml").exists());
    }

    /// A game that loads a baked file while it is baked again reads the old
    /// bytes or the new ones, never the beginning of the new. (Windows may
    /// refuse to replace a file at the moment it is opened, and it is then
    /// written in place: not a promise there.)
    #[cfg(unix)]
    #[test]
    fn a_baked_file_is_replaced_whole() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let f = Folder::new();
        let path = f.out().join("0123abcd.blob");
        let bytes = |n: u8| vec![n; 4 << 20];
        crate::bake::write_if_changed(&path, &bytes(0)).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                for n in 1..40 {
                    assert!(crate::bake::write_if_changed(&path, &bytes(n)).unwrap());
                }
                assert!(!crate::bake::write_if_changed(&path, &bytes(39)).unwrap());
                done.store(true, Ordering::Relaxed);
            });
            while !done.load(Ordering::Relaxed) {
                let read = std::fs::read(&path).unwrap();
                assert_eq!(read.len(), 4 << 20);
                assert!(read.iter().all(|b| *b == read[0]));
            }
        });
        let left: Vec<_> = std::fs::read_dir(f.out()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    /// A bake that can't write a file whole says so and leaves the old one;
    /// the new one keeps the old one's permissions; and what a bake ended
    /// from outside had half written goes with the next.
    #[test]
    fn a_baked_file_that_cannot_be_written_stays_as_it_was() {
        use crate::bake::write_if_changed;
        let f = Folder::new();
        let names = |f: &Folder| -> Vec<String> {
            let dir = std::fs::read_dir(f.out()).unwrap().flatten();
            let mut names: Vec<_> = dir
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        // No room for the new file (here: for its longer name).
        #[cfg(unix)]
        {
            let long = f.out().join("x".repeat(250));
            std::fs::write(&long, "old").unwrap();
            assert!(write_if_changed(&long, b"new").is_err());
            assert_eq!(std::fs::read(&long).unwrap(), b"old");
            std::fs::remove_file(&long).unwrap();
        }
        // Its place is taken: nothing of the try is left.
        let taken = f.out().join("11111111.blob");
        std::fs::create_dir(&taken).unwrap();
        assert!(write_if_changed(&taken, b"new").is_err());
        assert_eq!(names(&f), ["11111111.blob"]);
        std::fs::remove_dir(&taken).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shared = f.out().join("0123abcd.blob");
            std::fs::write(&shared, "old").unwrap();
            std::fs::set_permissions(&shared, PermissionsExt::from_mode(0o660)).unwrap();
            assert!(write_if_changed(&shared, b"new").unwrap());
            let mode = std::fs::metadata(&shared).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o660);
        }

        std::fs::write(f.assets().join("manifest.toml"), "version = 1\n").unwrap();
        for half in [
            "0123abcd.blob.99-0.part",
            "index.toml.99-0.part",
            "mine.part",
        ] {
            std::fs::write(f.out().join(half), "ha").unwrap();
        }
        crate::bake_recorded(&f.assets(), Platform::Pc, &f.out(), 1, BakeMode::Changed).unwrap();
        assert_eq!(names(&f), ["index.toml", "mine.part"]);
    }

    /// A master saved while it bakes and put back after: its hash is the
    /// one taken before, its baked file is the other's.
    #[test]
    fn a_master_that_changes_while_it_bakes_is_not_recorded() {
        let f = Folder::new();
        let (assets, out) = (f.assets(), f.out());
        let open = || Session::open(&assets, Platform::Pc, &out, BakeMode::Changed);
        let s = open();
        copy(&s, &f, "a", |after| {
            let text = if after { "one" } else { "two" };
            std::fs::write(f.master(), text).unwrap();
        });
        s.finish(true);
        assert_eq!(std::fs::read(out.join("a.blob")).unwrap(), b"two");

        let s = open();
        copy(&s, &f, "a", |_| {});
        assert_eq!(s.ran(), ["a"]);
        s.finish(true);
        assert_eq!(std::fs::read(out.join("a.blob")).unwrap(), b"one");
        let s = open();
        copy(&s, &f, "a", |_| {});
        assert_eq!(s.ran(), [""; 0], "still now: kept");
    }

    /// The list of files is asked for, then they are hashed; a glTF saved in
    /// between names others.
    #[test]
    fn a_list_of_inputs_that_changes_while_it_is_hashed_is_not_trusted() {
        let f = Folder::new();
        let (assets, out) = (f.assets(), f.out());
        let s = Session::open(&assets, Platform::Pc, &out, BakeMode::Changed);
        let asked = std::cell::Cell::new(0);
        let list = || {
            asked.set(asked.get() + 1);
            Some(vec![format!("shared/{}.txt", asked.get())])
        };
        assert_eq!(s.fingerprint(list), None);
        let same = s.fingerprint(|| Some(vec!["shared/a.txt".into()]));
        assert_eq!(same.unwrap().len(), 1);
    }

    /// Off Unix, where a file's times are all the writer's to set: size and
    /// times that did not move are no answer, whatever the record says.
    #[test]
    fn where_times_do_not_tell_every_file_is_read() {
        let f = Folder::new();
        let (assets, out) = (f.assets(), f.out());
        let open = |tell| {
            let mut s = Session::open(&assets, Platform::Pc, &out, BakeMode::Changed);
            s.times_tell = tell;
            s
        };
        let s = open(true);
        copy(&s, &f, "a", |_| {});
        s.finish(true);
        // As a system without change times would have it: the file swapped,
        // everything the record can see of it the same.
        f.put("two");
        let now = Stat::of(&std::fs::metadata(f.master()).unwrap());
        let swap = |s: &mut Session| {
            s.old.files.insert(
                "in/shared/a.txt".into(),
                KnownFile {
                    stat: now.unwrap(),
                    hash: hash_bytes(b"one"),
                },
            );
        };
        let mut s = open(true);
        swap(&mut s);
        copy(&s, &f, "a", |_| {});
        assert_eq!(s.ran(), [""; 0], "times that tell are believed");
        let mut s = open(false);
        swap(&mut s);
        copy(&s, &f, "a", |_| {});
        assert_eq!(s.ran(), ["a"]);
        s.finish(true);
        let text = std::fs::read_to_string(record_path(&out)).unwrap();
        let files = Record::parse(&text).unwrap().files;
        assert!(files.is_empty(), "nothing to believe is written: {files:?}");
    }

    /// A bake that is killed (its session never finishes) leaves the units
    /// it was done with, and what an older bake recorded of the others.
    #[test]
    fn a_long_bake_saves_the_record_as_it_goes() {
        let f = Folder::new();
        let (assets, out) = (f.assets(), f.out());
        let open = |every| {
            let mut s = Session::open(&assets, Platform::Pc, &out, BakeMode::Changed);
            s.checkpoint = every;
            s
        };
        let s = open(CHECKPOINT);
        copy(&s, &f, "a", |_| {});
        drop(s);
        assert!(!record_path(&out).exists(), "too soon to save");

        let s = open(Duration::ZERO);
        copy(&s, &f, "a", |_| {});
        copy(&s, &f, "b", |_| {});
        drop(s);
        let s = open(Duration::ZERO);
        for key in ["a", "b", "c"] {
            copy(&s, &f, key, |_| {});
        }
        assert_eq!(s.ran(), ["c"], "a and b were done");
        drop(s);

        // The next one is killed in the middle of `b`.
        f.put("two");
        let s = open(Duration::ZERO);
        copy(&s, &f, "a", |_| {});
        s.ran.lock().unwrap().insert("b".into());
        std::fs::write(out.join("b.blob"), "tw").unwrap();
        s.save(&mut s.disk.lock().unwrap(), false);
        drop(s);
        let s = open(CHECKPOINT);
        for key in ["a", "b", "c"] {
            copy(&s, &f, key, |_| {});
        }
        assert_eq!(s.ran(), ["b", "c"]);
        s.finish(true);
        for file in ["a.blob", "b.blob", "c.blob"] {
            assert_eq!(std::fs::read(out.join(file)).unwrap(), b"two", "{file}");
        }
    }
}
