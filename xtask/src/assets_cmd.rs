//! Asset groups and RAM from the command line (issue #56, ADR 0022): what
//! the editor's Assets panel and Memory tab show, for agents and CI.
//!
//! - `assets report [--platform p] [--tier base|expanded] [--json]`: per
//!   console and tier, the RAM left for assets (`[memory]`), each group's
//!   bytes once loaded and on the medium (from the last bake, when there
//!   is one), and the scenarios: boot, boot plus each group, each scene's
//!   `requires`. Fails when a scenario does not fit, like strict mode.
//! - `assets check [--json]`: every scene's `requires` and cell groups are
//!   declared, every asset a scene draws is in boot or in one of them, and
//!   each scene's groups fit every console tier with all its rooms loaded
//!   (an exterior camera sees every cell). A scene is a file of `scenes/`, a
//!   level with its parts, or one the manifest names; a level the manifest
//!   names only the parts of is loaded in pieces, and each piece has to fit.
//! - `assets group <logical> <g1,g2|boot> [--json]`: put an asset in groups
//!   (declaring new ones), the editor's group chips.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use trino_asset_pipeline::memory::{self, MemoryPlan, show_bytes};
use trino_asset_pipeline::{Manifest, Platform, groups};
use trino_core::HwTier;
use trino_scene::level::{Level, parts_of, real_files, without_parts};
use trino_scene::{Entity, Library, Scene};

const USAGE: &str = "xtask: usage:\n  cargo xtask assets report [--platform n64|3ds|pc|web] \
                     [--tier base|expanded] [--json]\n  cargo xtask assets check [--json]\n  \
                     cargo xtask assets credits [--out CREDITS.md] [--json]\n  \
                     cargo xtask assets group <sprites/x|models/x|..> <group[,group..]|boot> [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let rest: Vec<&str> = args.iter().copied().filter(|a| *a != "--json").collect();
    let result = match rest.as_slice() {
        ["report", opts @ ..] => report(root, opts, json),
        ["check"] => check(root, json),
        ["credits", opts @ ..] => credits(root, opts, json),
        ["group", logical, groups] => group(root, logical, groups, json),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The console tiers a report covers by default: every tier with a RAM
/// ceiling.
fn consoles() -> Vec<(Platform, HwTier)> {
    let mut out = Vec::new();
    for p in [Platform::N64, Platform::N3ds] {
        for t in [HwTier::Base, HwTier::Expanded] {
            out.push((p, t));
        }
    }
    out
}

fn parse_tier(s: &str) -> Option<HwTier> {
    match s {
        "base" => Some(HwTier::Base),
        "expanded" => Some(HwTier::Expanded),
        _ => None,
    }
}

/// A project scene: its file (relative to the root) and contents.
struct SceneFile {
    file: String,
    /// The manifest's scenes that are this one, by the `file` each has there.
    declared: Vec<String>,
    /// Or why it cannot be read: a problem of this one, and the rest go on.
    scene: Result<Scene, String>,
    /// Why the bake refuses it, when the manifest names it.
    unbaked: Vec<String>,
    /// A level the game never has loaded whole: the manifest names some of its
    /// parts as scenes of their own, and not the level (ADR 0105 §4). Its
    /// groups are never in RAM together, so no budget is held to their sum.
    in_pieces: bool,
    /// Of a level with parts that are in the list too.
    split: Option<Split>,
    /// The other parts of one in pieces: nothing says when they are in RAM.
    no_budget: Vec<String>,
}

/// A level by what says its mistakes: its row, or the one a part has.
struct Split {
    /// Its own file and the parts with no row, in the groups of all of it.
    own: Scene,
    /// The parts with a row, in the same groups.
    pieces: Scene,
    /// What only they ask for.
    requires: Vec<String>,
}

impl Split {
    fn of(level: &Level, is_piece: impl Fn(&Path) -> bool) -> Split {
        let piece: Vec<bool> = level.parts.iter().map(|p| is_piece(&p.file)).collect();
        let half = |pieces: bool| {
            let mut half = level.clone();
            let is = |e: &Entity| usize::from(e.part).checked_sub(1).is_some_and(|i| piece[i]);
            half.scene.entities.retain(|e| is(e) == pieces);
            half.flat()
        };
        let parts = level.parts.iter().zip(&piece).filter(|(_, piece)| !**piece);
        let own = parts.flat_map(|(part, _)| &part.own.requires);
        let own: BTreeSet<&String> = own.chain(&level.scene.requires).collect();
        let (own_half, pieces) = (half(false), half(true));
        let only = own_half.requires.iter().filter(|g| !own.contains(g));
        Split {
            requires: only.cloned().collect(),
            own: own_half,
            pieces,
        }
    }
}

impl SceneFile {
    /// Why it cannot be read or baked. Each has the file's name in it.
    fn errors(&self) -> &[String] {
        match &self.scene {
            // (And so it does not bake.)
            Err(why) => std::slice::from_ref(why),
            Ok(_) => &self.unbaked,
        }
    }

    /// Its groups and assets against the manifest. A level has what is wrong in
    /// its parts: a part with a row of its own says it there.
    fn problems(&self, lib: &Library, manifest: &Manifest) -> Vec<String> {
        let of = |scene: &Scene| groups::scene_problems(scene, lib, manifest);
        let mut all = self.scene.as_ref().map(of).unwrap_or_default();
        if let Some(split) = &self.split {
            let mut asks = Scene::new("");
            asks.requires = split.requires.clone();
            let of = |scene: &Scene| -> BTreeSet<String> { of(scene).into_iter().collect() };
            let (own, pieces, asks) = (of(&split.own), of(&split.pieces), of(&asks));
            all.retain(|p| !asks.contains(p) && (own.contains(p) || !pieces.contains(p)));
        }
        all
    }
}

/// `scenes/*.scene.ron`, sorted, then the other files the manifest names, each
/// once under whatever names. A part of a level is in the level, and in the list
/// only when the manifest names it too, as a scene the game loads by itself.
fn scenes(root: &Path, manifest: &Manifest) -> Vec<SceneFile> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join("scenes"))
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.to_string_lossy().ends_with(".scene.ron"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut declared: BTreeMap<Vec<PathBuf>, Vec<String>> = BTreeMap::new();
    for scene in manifest.scenes.values() {
        let file = root.join(&scene.file);
        let names = declared.entry(real_files(&file)).or_default();
        names.push(scene.file.clone());
        files.push(file);
    }
    let mut known = BTreeSet::new();
    files.retain(|f| known.insert(real_files(f)));
    let whole: BTreeSet<PathBuf> = without_parts(files.clone()).into_iter().collect();
    let named = |p: &Path| {
        let file = p.strip_prefix(root).unwrap_or(p).to_string_lossy();
        file.replace(std::path::MAIN_SEPARATOR, "/")
    };
    let row = |p: PathBuf| {
        let names = declared.get(&real_files(&p)).cloned().unwrap_or_default();
        if names.is_empty() && !whole.contains(&p) {
            return None;
        }
        let parts = parts_of(std::slice::from_ref(&p));
        let parts: Vec<PathBuf> = parts.into_iter().flat_map(|(_, parts)| parts).collect();
        let is_declared = |f: &&PathBuf| declared.contains_key(&real_files(f));
        let pieces: BTreeSet<&Path> = parts.iter().filter(is_declared).map(|f| &**f).collect();
        let rest = parts.iter().filter(|f| !pieces.contains(f.as_path()));
        let in_pieces = names.is_empty() && !pieces.is_empty();
        let level = Level::load(&p);
        let whole = level.as_ref().ok().filter(|_| !pieces.is_empty());
        Some(SceneFile {
            file: named(&p),
            declared: names,
            unbaked: Vec::new(),
            in_pieces,
            split: whole.map(|level| Split::of(level, |f| pieces.contains(f))),
            scene: level.map(Level::flat),
            no_budget: match in_pieces {
                true => rest.map(|f| named(f)).collect(),
                false => Vec::new(),
            },
        })
    };
    files.into_iter().filter_map(row).collect()
}

/// The memory plan of each of `targets`. A scene that does not bake is in none
/// of them, and has why.
fn plans(
    root: &Path,
    targets: &[(Platform, HwTier)],
    scenes: &mut [SceneFile],
) -> Result<Vec<MemoryPlan>, String> {
    let rows = scenes.iter().enumerate();
    let rows = rows.flat_map(|(i, s)| s.declared.iter().map(move |file| (file.clone(), i)));
    let rows: BTreeMap<String, usize> = rows.collect();
    let mut plans = Vec::new();
    for (platform, tier) in targets {
        let (plan, unbaked) = memory::plan_of_the_rest(&root.join("assets"), *platform, *tier)?;
        plans.push(plan);
        for (file, why) in unbaked {
            // (The manifest is another one by now: said, and not here.)
            let Some(row) = rows.get(&file) else {
                return Err(why);
            };
            let scene = &mut scenes[*row];
            // (The same under each name, and on each platform but for what one
            // alone has.)
            let why = why.replace(&file, &scene.file);
            if !scene.unbaked.contains(&why) {
                scene.unbaked.push(why);
            }
        }
    }
    Ok(plans)
}

/// A group's bundle from the last bake on `platform`: (bytes once loaded,
/// bytes on the medium — the bundle and the files it names).
fn on_disk(root: &Path, platform: Platform, group: &str) -> Option<(u64, u64)> {
    let bundle = match platform {
        Platform::Pc => root.join(format!("target/assets/pc/groups/{group}.tbnd")),
        Platform::N64 => root.join(format!("target/n64/filesystem/groups/{group}.tbnd")),
        Platform::N3ds => root.join(format!("target/3ds/romfs/groups/{group}.tbnd")),
        Platform::Web => std::fs::read_dir(root.join("target/web/assets"))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().ends_with(&format!(".{group}.tbnd")))?,
    };
    let bytes = std::fs::read(&bundle).ok()?;
    let b = trino_core::bundle::Bundle::parse(&bytes).ok()?;
    let fsdir = bundle.parent()?.parent()?;
    let mut raw = 0;
    let mut stored = bytes.len() as u64;
    for e in b.entries() {
        raw += e.raw as u64;
        if let Some(path) = b.path(&e) {
            let file = path.split('\t').next().unwrap_or(path);
            stored += std::fs::metadata(fsdir.join(file)).map_or(0, |m| m.len());
        }
    }
    Some((raw, stored))
}

fn report(root: &Path, opts: &[&str], json: bool) -> Result<bool, String> {
    let mut targets = consoles();
    let mut it = opts.iter();
    while let Some(a) = it.next() {
        match *a {
            "--platform" => {
                let p = it
                    .next()
                    .and_then(|p| Platform::parse(p))
                    .ok_or("--platform needs n64, 3ds, pc or web")?;
                targets = [HwTier::Base, HwTier::Expanded]
                    .into_iter()
                    .filter(|t| matches!(p, Platform::N64 | Platform::N3ds) || *t == HwTier::Base)
                    .map(|t| (p, t))
                    .collect();
            }
            "--tier" => {
                let t = it
                    .next()
                    .and_then(|t| parse_tier(t))
                    .ok_or("--tier needs base or expanded")?;
                targets.retain(|(_, tier)| *tier == t);
                if targets.is_empty() {
                    targets = consoles().into_iter().filter(|(_, x)| *x == t).collect();
                }
            }
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    let manifest = Manifest::load(&root.join("assets/manifest.toml"))?;
    let mut scenes = scenes(root, &manifest);
    let plans = plans(root, &targets, &mut scenes)?;
    let errors: Vec<&String> = scenes.iter().flat_map(SceneFile::errors).collect();
    let lib = crate::scene::load_library(root);
    let extra: Vec<(String, Vec<String>)> = scenes
        .iter()
        .filter(|s| !s.in_pieces)
        .filter_map(|s| s.scene.as_ref().ok())
        .flat_map(|scene| {
            let loads = groups::scene_loads(scene, &lib).into_iter();
            loads.map(|(load, all)| match load.as_str() {
                "" => (format!("scene {}", scene.name), all),
                load => (format!("scene {}, {load}", scene.name), all),
            })
        })
        .collect();
    let mut ok = errors.is_empty();
    let mut reports = Vec::new();
    for plan in plans {
        let r = PlanReport::new(root, plan, &extra);
        ok &= r.fits();
        reports.push(r);
    }
    if json {
        let list: Vec<serde_json::Value> = reports.iter().map(PlanReport::json).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": ok,
                "errors": errors,
                "platforms": list,
            }))
            .unwrap()
        );
    } else {
        for r in &reports {
            r.print();
        }
        for e in &errors {
            eprintln!("error: {e}");
        }
    }
    Ok(ok)
}

struct GroupRow {
    name: String,
    assets: usize,
    bytes: u64,
    on_disk: Option<(u64, u64)>,
}

struct PlanReport {
    plan: MemoryPlan,
    groups: Vec<GroupRow>,
    /// (name, resident bytes).
    scenarios: Vec<(String, u64)>,
}

impl PlanReport {
    fn new(root: &Path, plan: MemoryPlan, extra: &[(String, Vec<String>)]) -> Self {
        let groups = plan
            .groups
            .iter()
            .map(|g| GroupRow {
                name: g.clone(),
                assets: plan
                    .assets
                    .iter()
                    .filter(|a| a.groups.iter().any(|x| x == g))
                    .count(),
                bytes: plan.group_bytes(g),
                on_disk: (g != trino_asset_pipeline::groups::BOOT)
                    .then(|| on_disk(root, plan.platform, g))
                    .flatten(),
            })
            .collect();
        PlanReport {
            scenarios: plan.scenarios(extra),
            plan,
            groups,
        }
    }

    fn fits(&self) -> bool {
        !self.plan.limited() || self.scenarios.iter().all(|(_, b)| *b <= self.plan.budget())
    }

    fn label(&self) -> String {
        format!(
            "{} {}",
            memory::platform_label(self.plan.platform),
            self.plan.tier.key()
        )
    }

    fn print(&self) {
        let p = &self.plan;
        if p.limited() {
            println!(
                "[{}] {} RAM - {} engine reserve - {} game = {} for assets",
                self.label(),
                show_bytes(p.ram),
                show_bytes(p.reserve),
                show_bytes(p.game),
                show_bytes(p.budget())
            );
        } else {
            println!("[{}] no RAM ceiling", self.label());
        }
        println!(
            "  {:<24} {:>6} {:>10} {:>16}",
            "group", "assets", "in RAM", "baked (stored)"
        );
        for g in &self.groups {
            let disk = g
                .on_disk
                .map_or_else(|| "-".to_string(), |(_, stored)| show_bytes(stored));
            println!(
                "  {:<24} {:>6} {:>10} {:>16}",
                g.name,
                g.assets,
                show_bytes(g.bytes),
                disk
            );
        }
        println!("  {:<31} {:>10}  of the budget", "scenario", "in RAM");
        for (name, bytes) in &self.scenarios {
            let verdict = if !p.limited() {
                String::new()
            } else if *bytes <= p.budget() {
                format!("{:>3}%", bytes * 100 / p.budget().max(1))
            } else {
                format!("OVER by {}", show_bytes(bytes - p.budget()))
            };
            println!("  {:<31} {:>10}  {verdict}", name, show_bytes(*bytes));
        }
    }

    fn json(&self) -> serde_json::Value {
        let p = &self.plan;
        serde_json::json!({
            "platform": p.platform.key(),
            "tier": p.tier.key(),
            "ram": p.limited().then_some(p.ram),
            "reserve": p.reserve,
            "game": p.game,
            "budget": p.limited().then_some(p.budget()),
            "groups": self.groups.iter().map(|g| serde_json::json!({
                "name": g.name,
                "assets": g.assets,
                "bytes": g.bytes,
                "baked_raw": g.on_disk.map(|d| d.0),
                "baked_stored": g.on_disk.map(|d| d.1),
            })).collect::<Vec<_>>(),
            "scenarios": self.scenarios.iter().map(|(name, bytes)| serde_json::json!({
                "name": name,
                "bytes": bytes,
                "fits": !p.limited() || *bytes <= p.budget(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// Every console tier whose RAM does not fit what `scene` can hold at once
/// ([`groups::scene_loads`]): the first of its loads too big for the tier.
fn over_budget(scene: &Scene, lib: &Library, plans: &[MemoryPlan]) -> Vec<String> {
    let loads = groups::scene_loads(scene, lib);
    let first = |p: &MemoryPlan| {
        loads.iter().find_map(|(name, all)| {
            let refs: Vec<&str> = all.iter().map(String::as_str).collect();
            let why = p.check(&refs).err()?;
            Some(match name.as_str() {
                "" => why,
                name => format!("{name}: {why}"),
            })
        })
    };
    plans.iter().filter_map(first).collect()
}

fn check(root: &Path, json: bool) -> Result<bool, String> {
    let manifest = Manifest::load(&root.join("assets/manifest.toml"))?;
    let lib = crate::scene::load_library(root);
    let mut scenes = scenes(root, &manifest);
    let plans = plans(root, &consoles(), &mut scenes)?;
    let mut problems = 0;
    let mut rows = Vec::new();
    for s in &scenes {
        let mut p = s.problems(&lib, &manifest);
        if let Ok(scene) = s.scene.as_ref()
            && !s.in_pieces
        {
            p.extend(over_budget(scene, &lib, &plans));
        }
        let mut p: Vec<String> = p.iter().map(|p| format!("{}: {p}", s.file)).collect();
        p.extend(s.errors().iter().cloned());
        let none = Scene::new("");
        let scene = s.scene.as_ref().unwrap_or(&none);
        rows.push(serde_json::json!({
            "file": s.file,
            "in_pieces": s.in_pieces,
            "no_budget": s.no_budget,
            "requires": scene.requires,
            "cell_groups": scene.cell_groups().into_iter().map(|(c, g)| serde_json::json!({ "cell": c, "groups": g })).collect::<Vec<_>>(),
            "problems": p,
        }));
        if !json {
            if p.is_empty() {
                let pieces = if s.in_pieces {
                    ", loaded in pieces"
                } else {
                    ""
                };
                println!("ok  {} (requires {:?}{pieces})", s.file, scene.requires);
            } else {
                for e in &p {
                    eprintln!("error: {e}");
                }
            }
            for part in &s.no_budget {
                println!(
                    "note: {} is loaded in pieces and its part {part} is declared by no scene of \
                     the manifest, so no RAM budget is held to it (add `[scenes.<name>]` with \
                     that file)",
                    s.file
                );
            }
        }
        problems += p.len();
    }
    let levels = idle_levels(&manifest, &lib, &scenes);
    if !json {
        for l in &levels {
            println!("note: {l}");
        }
    }
    let origin = trino_asset_pipeline::origin::check_origins(root, &manifest);
    if !json {
        for e in &origin.errors {
            eprintln!("error: {}", e.message);
        }
        for w in &origin.warnings {
            eprintln!("warning: {}", w.message);
        }
    }
    problems += origin.errors.len();
    let ok = problems == 0;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": ok,
                "groups": manifest.group_names(),
                "scenes": rows,
                "idle_levels": levels,
                "origin_errors": origin.errors,
                "origin_warnings": origin.warnings,
            }))
            .unwrap()
        );
    } else if origin.warnings.is_empty() {
        println!(
            "{} scene(s), {} group(s), {} problem(s)",
            scenes.len(),
            manifest.group_names().len(),
            problems
        );
    } else {
        println!(
            "{} scene(s), {} group(s), {} problem(s), {} warning(s)",
            scenes.len(),
            manifest.group_names().len(),
            problems,
            origin.warnings.len()
        );
    }
    Ok(ok)
}

/// The generated levels of detail (`lods`) no scene of the project draws on a
/// console that has their model: each takes room in the image, and memory once
/// its group loads. A game that draws them from code is right to have them, so
/// it is said and is no error.
fn idle_levels(manifest: &Manifest, lib: &Library, scenes: &[SceneFile]) -> Vec<String> {
    let mut drawn = BTreeSet::new();
    for scene in scenes.iter().filter_map(|s| s.scene.as_ref().ok()) {
        for target in [Platform::N64, Platform::N3ds].map(Platform::target) {
            let resolved = trino_scene::resolve_for(scene, lib, 0.0, target);
            for item in &resolved.items {
                drawn.extend(item.model.as_ref().map(|m| m.0.0));
                drawn.extend(item.lod.iter().filter_map(|l| match &l.draw {
                    trino_scene::LodDraw::Model(m, _) => Some(m.0),
                    _ => None,
                }));
            }
        }
    }
    let mut out = Vec::new();
    for (name, decl) in manifest.models.iter().filter(|(_, d)| d.lods.is_some()) {
        let tier = |p| trino_asset_pipeline::tier::model_tier(decl, p);
        if tier(Platform::N64).is_none() && tier(Platform::N3ds).is_none() {
            continue;
        }
        let levels = manifest.models.iter().filter(|(_, d)| {
            let of = d.generated.as_ref().map(|g| g.of.as_str());
            of == Some(name)
        });
        let logical = |n: &String| format!("models/{n}");
        let idle: Vec<String> = levels
            .map(|(n, _)| logical(n))
            .filter(|l| !drawn.contains(&trino_core::asset_id(l)))
            .collect();
        if !idle.is_empty() {
            out.push(format!(
                "no scene draws {} on a console (`lod: Auto` on models/{name}): they still go in \
                 the images of the consoles that have the model, unless they are no lighter than \
                 the level before",
                idle.join(", ")
            ));
        }
    }
    out
}

fn credits(root: &Path, opts: &[&str], json: bool) -> Result<bool, String> {
    let mut out_path: Option<PathBuf> = None;
    let mut it = opts.iter();
    while let Some(a) = it.next() {
        match *a {
            "--out" => {
                let p = it.next().ok_or("--out needs a path")?;
                let path = PathBuf::from(p);
                out_path = Some(if path.is_absolute() {
                    path
                } else {
                    root.join(path)
                });
            }
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    let manifest = Manifest::load(&root.join("assets/manifest.toml"))?;
    let credits = trino_asset_pipeline::origin::Credits::from_manifest(&manifest);
    let md = credits.markdown();
    let written = if let Some(path) = out_path {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, &md).map_err(|e| format!("{}: {e}", path.display()))?;
        Some(path.display().to_string())
    } else {
        None
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "written": written,
                "asset_count": credits.asset_count,
                "groups": credits.groups,
                "markdown": md,
            }))
            .unwrap()
        );
    } else if let Some(w) = written {
        println!(
            "wrote {w} ({} asset(s), {} group(s))",
            credits.asset_count,
            credits.groups.len()
        );
    } else {
        print!("{md}");
    }
    Ok(true)
}

fn group(root: &Path, logical: &str, groups: &str, json: bool) -> Result<bool, String> {
    let path = root.join("assets/manifest.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let list: Vec<String> = groups
        .split(',')
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
        .collect();
    let edited = trino_asset_pipeline::manifest::edit::set_groups(&text, logical, &list)?;
    let asked = logical.split_once('/').unwrap_or_default();
    let manifest = trino_asset_pipeline::manifest::edit::write(&path, &text, &edited, &[asked])?;
    // (Written, and something else in it still keeps it from loading.)
    let Some(manifest) = manifest else {
        if let Err(e) = Manifest::load(&path) {
            eprintln!("warning: {logical} is written, and the manifest still does not load: {e}");
        }
        return Ok(false);
    };
    let now = manifest.groups_of(logical);
    if json {
        println!(
            "{}",
            serde_json::json!({ "asset": logical, "groups": now, "declared": manifest.group_names() })
        );
    } else {
        println!("{logical}: groups {now:?}");
    }
    Ok(true)
}
