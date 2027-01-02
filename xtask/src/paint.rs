//! `cargo xtask paint` (issue #372, ADR 0128): paint an instance's masks from
//! the command line, say what is painted, and carry paint over to a changed
//! model. The files are the editor's: `paint/<scene>/<entity>.tpnt`, and the
//! one `paint:` line on the entity.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::paint::{
    Channel, Paint, PaintMesh, Texel, Where, files_ending, fill, instance_path, named_in,
    texts_without, transfer,
};
use trino_asset_pipeline::products::{MeshSource, SourceMeshes};
use trino_scene::level::Level;
use trino_scene::{DrawItem, Entity, Resolved, Scene, Target, resolve_for};

const USAGE: &str = "usage:
  cargo xtask paint fill <scene.ron> <entity> --channel dirt|occlusion|wet|entry --value V
                         [--cover C] [--where \"y < 0.5 && ny > 0.7\"] [--json]
  cargo xtask paint info <scene.ron> [entity] [--json]
  cargo xtask paint transfer <scene.ron> [entity] [--dry-run] [--json]

<entity> is the name path the scene draws (`house`, `street/house-2/wall`).
V and C are amounts from 0 to 1 (`--channel entry`: the surface entry, 0 to 15);
`--cover 0` takes the paint off again. `--where` is on world x y z and the
normal's nx ny nz.";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let result = command(root, &mut args);
    match result {
        Ok((text, value)) => {
            if json {
                println!("{value}");
            } else {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json {
                println!("{}", json!({ "error": e }));
            } else {
                eprintln!("{e}");
            }
            ExitCode::FAILURE
        }
    }
}

fn command(root: &Path, args: &mut Vec<String>) -> Result<(String, Value), String> {
    let take = crate::web::take_value;
    let channel = take(args, "--channel")?;
    let value = take(args, "--value")?;
    let cover = take(args, "--cover")?;
    let condition = take(args, "--where")?;
    let dry_run = crate::web::take_flag(args, "--dry-run");
    if let Some(unknown) = args.iter().find(|a| a.starts_with("--")) {
        return Err(format!("unknown option `{unknown}`\n{USAGE}"));
    }
    let rest: Vec<&str> = args.iter().map(String::as_str).collect();
    match rest.as_slice() {
        ["fill", scene, entity] => {
            let channel = Channel::from_name(&channel.ok_or("fill needs --channel")?)?;
            let value = amount(channel, "--value", &value.ok_or("fill needs --value")?)?;
            let cover = match cover {
                Some(c) => amount(Channel::Dirt, "--cover", &c)?,
                None => 255,
            };
            let texel = Texel { value, cover };
            let condition = condition.as_deref().map(Where::parse).transpose()?;
            fill_one(
                &Project::open(root, scene)?,
                entity,
                channel,
                texel,
                condition,
            )
        }
        ["info", scene] => info(&Project::open(root, scene)?, None),
        ["info", scene, entity] => info(&Project::open(root, scene)?, Some(entity)),
        ["transfer", scene] => carry(&Project::open(root, scene)?, None, dry_run),
        ["transfer", scene, entity] => carry(&Project::open(root, scene)?, Some(entity), dry_run),
        _ => Err(USAGE.to_string()),
    }
}

/// `--value 0.8` as the byte the file holds.
fn amount(channel: Channel, option: &str, text: &str) -> Result<u8, String> {
    if channel == Channel::Entry && option == "--value" {
        return (text.parse::<u8>().ok().filter(|n| *n < 16))
            .ok_or_else(|| format!("{option} {text}: a surface entry is 0 to 15"));
    }
    (text.parse::<f32>().ok())
        .filter(|v| (0.0..=1.0).contains(v))
        .map(|v| (v * 255.0).round() as u8)
        .ok_or_else(|| format!("{option} {text}: an amount from 0 to 1"))
}

pub(crate) struct Project {
    pub(crate) root: PathBuf,
    /// The scene's file, and how it is named in messages and paint paths.
    pub(crate) file: PathBuf,
    pub(crate) name: String,
    pub(crate) level: Level,
    pub(crate) scene: Scene,
    pub(crate) lib: trino_scene::Library,
    pub(crate) resolved: Resolved,
    /// The project's other scenes and prefabs, which may name a paint file.
    pub(crate) others: Vec<String>,
    pub(crate) manifest: std::sync::Arc<Manifest>,
}

impl Project {
    pub(crate) fn open(root: &Path, scene: &str) -> Result<Project, String> {
        let file = root.join(scene);
        let level = Level::load(&file)?;
        let flat = level.clone().flat();
        let lib = crate::scene::load_library(root);
        let resolved = resolve_for(&flat, &lib, 0.0, Target::Pc);
        let stem = file.file_name().and_then(|n| n.to_str()).unwrap_or(scene);
        let name = stem.trim_end_matches(".scene.ron").to_string();
        let mut files = files_ending(root, ".scene.ron");
        files.extend(files_ending(&root.join("prefabs"), ".prefab.ron"));
        Ok(Project {
            others: texts_without(&files, &level.files(&file)),
            manifest: Manifest::load(&root.join("assets/manifest.toml"))?.into(),
            root: root.to_path_buf(),
            file,
            name,
            level,
            scene: flat,
            lib,
            resolved,
        })
    }

    fn item(&self, entity: &str) -> Result<&DrawItem, String> {
        let found = self.resolved.items.iter().find(|i| i.name == entity);
        let item = found.ok_or_else(|| {
            let near: Vec<&str> = (self.resolved.items.iter())
                .filter(|i| i.model.is_some() && i.name.contains(entity))
                .map(|i| i.name.as_str())
                .take(5)
                .collect();
            match near.is_empty() {
                true => format!("no entity `{entity}` is drawn by {}", self.file.display()),
                false => format!("no entity `{entity}`: there is {}", near.join(", ")),
            }
        })?;
        match item.model {
            Some(_) => Ok(item),
            None => Err(format!(
                "`{entity}` draws no model: there is nothing to paint"
            )),
        }
    }

    /// The painted items, or the one asked for.
    fn painted(&self, entity: Option<&str>) -> Result<Vec<&DrawItem>, String> {
        match entity {
            Some(e) => Ok(vec![self.item(e)?]),
            None => Ok((self.resolved.items.iter())
                .filter(|i| i.art.as_ref().is_some_and(|a| a.paint.is_some()))
                .collect()),
        }
    }

    /// The mesh paint is made on: the PC's bake of the item's model.
    fn mesh(&self, item: &DrawItem) -> Result<PaintMesh, String> {
        let (_, model) = item.model.as_ref().ok_or("no model")?;
        let assets = self.root.join("assets");
        let manifest = self.manifest.clone();
        let meshes = SourceMeshes::new(&assets, Target::Pc, manifest);
        let tmdl = meshes
            .tmdl(model)
            .ok_or_else(|| format!("`{model}` does not bake: see `cargo xtask assets pc`"))?;
        PaintMesh::from_tmdl(&tmdl).map_err(|e| format!("`{model}`: {e}"))
    }

    /// The `paint:` path of `item`, and whether the scene names it.
    fn paint_path(&self, item: &DrawItem) -> (String, bool) {
        match item.art.as_ref().and_then(|a| a.paint.clone()) {
            Some(path) => (path, true),
            None => (self.default_path(item), false),
        }
    }

    fn default_path(&self, item: &DrawItem) -> String {
        format!("paint/{}/{}", self.name, item.name.replace('/', "."))
    }

    /// The file `item` alone paints (`instance_path`), as the editor's brush
    /// picks it.
    fn own_path(&self, item: &DrawItem) -> String {
        let named = item.art.as_ref().and_then(|a| a.paint.as_deref());
        let lines = self.scene.paint_lines();
        let taken = |p: &str| {
            (self.resolved.items.iter()).any(|other| {
                !std::ptr::eq(other, item)
                    && other.art.as_ref().and_then(|a| a.paint.as_deref()) == Some(p)
            }) || (lines.iter()).any(|(owner, q)| *q == p && *owner != item.owner)
                || named_in(&self.others, p)
        };
        let exists = |p: &str| self.file_of(p).exists();
        instance_path(named, &self.default_path(item), taken, exists)
    }

    fn file_of(&self, path: &str) -> PathBuf {
        self.root.join(format!("{path}.tpnt"))
    }

    fn load(&self, path: &str) -> Result<Option<Paint>, String> {
        let file = self.file_of(path);
        let bytes = match std::fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let paint = Paint::parse(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Some(paint))
    }

    fn store(&self, path: &str, paint: &Paint) -> Result<(), String> {
        let file = self.file_of(path);
        let dir = file.parent().ok_or("no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        std::fs::write(&file, paint.write()).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Put the `paint:` line on the entity, comments and layout kept. `Err`:
    /// the line to write by hand.
    fn name_paint(&self, item: &DrawItem, path: &str) -> Result<(), String> {
        let line = format!("paint: Some(\"{path}\")");
        let by_hand = |why: &str| {
            let name = &item.name;
            format!("{why}: add `{line}` to `{name}` yourself, then fill again")
        };
        if !self.level.parts.is_empty() {
            return Err(by_hand("the scene is a level of several files"));
        }
        let mut scene = self.scene.clone();
        let entity = entity_mut(&mut scene, &item.owner)
            .ok_or_else(|| by_hand("the entity is not written in the scene"))?;
        let owner = self.scene.draw_name(&item.owner).unwrap_or_default();
        entity
            .set_paint(&owner, &item.name, path, &self.lib)
            .map_err(|e| format!("{e}, then fill again"))?;
        let disk = std::fs::read_to_string(&self.file)
            .map_err(|e| format!("{}: {e}", self.file.display()))?;
        std::fs::write(&self.file, scene.to_ron_over(&disk))
            .map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

/// The entity at an index path.
pub(crate) fn entity_mut<'a>(scene: &'a mut Scene, path: &[usize]) -> Option<&'a mut Entity> {
    let (first, rest) = path.split_first()?;
    let mut e = scene.entities.get_mut(*first)?;
    for &i in rest {
        e = e.children.get_mut(i)?;
    }
    Some(e)
}

fn changed(path: &str, paint: &Paint, mesh: &PaintMesh) -> Result<(), String> {
    if paint.matches(mesh) {
        return Ok(());
    }
    Err(format!(
        "{path}.tpnt was painted on another mesh: the model changed. Run `cargo xtask paint \
         transfer` first"
    ))
}

fn fill_one(
    project: &Project,
    entity: &str,
    channel: Channel,
    texel: Texel,
    condition: Option<Where>,
) -> Result<(String, Value), String> {
    let item = project.item(entity)?;
    let mesh = project.mesh(item)?;
    let shows = item.art.as_ref().and_then(|a| a.paint.clone());
    let path = project.own_path(item);
    let named = shows.as_ref() == Some(&path);
    // A file another instance names too stays as it is: this one starts from
    // a copy.
    let shared = shows.clone().filter(|_| !named);
    let mut paint = match project.load(shows.as_deref().unwrap_or(&path))? {
        Some(paint) => {
            changed(shows.as_deref().unwrap_or(&path), &paint, &mesh)?;
            paint
        }
        None => Paint::new(&mesh),
    };
    let world = mesh.placed(&item.matrix);
    let reached = fill(&mut paint, &world, channel, texel, condition.as_ref());
    if reached == 0 {
        return Err(format!(
            "the condition names none of `{entity}`'s {} vertices",
            mesh.positions.len()
        ));
    }
    let created = !project.file_of(&path).exists();
    project.store(&path, &paint)?;
    if !named && let Err(e) = project.name_paint(item, &path) {
        // A file nothing names would send the next fill to another one.
        if created {
            let _ = std::fs::remove_file(project.file_of(&path));
        }
        return Err(e);
    }
    let mut text = format!(
        "{entity}: {} on {reached} of {} vertices, {path}.tpnt",
        channel.name(),
        mesh.positions.len()
    );
    if let Some(shared) = &shared {
        text.push_str(&format!(
            " (a copy of {shared}.tpnt, which another instance names)"
        ));
    }
    let value = json!({
        "entity": entity,
        "channel": channel.name(),
        "vertices": reached,
        "of": mesh.positions.len(),
        "file": format!("{path}.tpnt"),
        "copied_from": shared.map(|p| format!("{p}.tpnt")),
    });
    Ok((text, value))
}

fn info(project: &Project, entity: Option<&str>) -> Result<(String, Value), String> {
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for item in project.painted(entity)? {
        let (path, named) = project.paint_path(item);
        let auto = (item.art.as_ref()).map_or(0, |a| a.auto_masks.len());
        let paint = match named {
            true => project.load(&path)?,
            false => None,
        };
        let Some(paint) = paint else {
            let why = match named {
                true => "the file is missing",
                false => "not painted",
            };
            lines.push(format!("{}: {why}, {auto} automatic mask(s)", item.name));
            rows.push(json!({
                "entity": item.name,
                "file": named.then(|| format!("{path}.tpnt")),
                "missing": named,
                "auto_masks": auto,
            }));
            continue;
        };
        let matches = paint.matches(&project.mesh(item)?);
        let channels: Vec<(&str, usize)> = (paint.channels())
            .map(|(c, _)| (c.name(), paint.covered(c)))
            .collect();
        let said: Vec<String> = channels.iter().map(|(n, c)| format!("{n} {c}")).collect();
        lines.push(format!(
            "{}: {path}.tpnt, {} vertices ({}), {auto} automatic mask(s){}",
            item.name,
            paint.vertices(),
            said.join(", "),
            match matches {
                true => "",
                false => ", MODEL CHANGED (paint transfer)",
            }
        ));
        rows.push(json!({
            "entity": item.name,
            "file": format!("{path}.tpnt"),
            "vertices": paint.vertices(),
            "channels": (channels.iter())
                .map(|(n, c)| json!({ "channel": n, "vertices": c }))
                .collect::<Vec<_>>(),
            "matches_model": matches,
            "auto_masks": auto,
        }));
    }
    if rows.is_empty() {
        lines.push("no instance of this scene is painted".to_string());
    }
    Ok((lines.join("\n"), json!({ "painted": rows })))
}

fn carry(
    project: &Project,
    entity: Option<&str>,
    dry_run: bool,
) -> Result<(String, Value), String> {
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    // Instances may share a file: each is carried once.
    let mut done: Vec<String> = Vec::new();
    for item in project.painted(entity)? {
        let (path, _) = project.paint_path(item);
        if done.contains(&path) {
            continue;
        }
        done.push(path.clone());
        let Some(paint) = project.load(&path)? else {
            lines.push(format!("{}: {path}.tpnt is missing", item.name));
            rows.push(
                json!({ "entity": item.name, "file": format!("{path}.tpnt"), "missing": true }),
            );
            continue;
        };
        let mesh = project.mesh(item)?;
        if paint.matches(&mesh) {
            continue;
        }
        let (carried, report) = transfer(&paint, &mesh);
        if !dry_run {
            project.store(&path, &carried)?;
        }
        lines.push(format!(
            "{}: {}{}",
            item.name,
            report.message(),
            match dry_run {
                true => " (not written)",
                false => "; look at it",
            }
        ));
        rows.push(json!({
            "entity": item.name,
            "file": format!("{path}.tpnt"),
            "vertices": report.vertices,
            "exact": report.exact,
            "moved": report.moved,
            "farthest": report.farthest,
            "unreached": report.unreached,
            "lost": report.lost,
            "written": !dry_run,
        }));
    }
    if rows.is_empty() {
        lines.push("every paint file matches its model".to_string());
    }
    Ok((lines.join("\n"), json!({ "carried": rows })))
}
