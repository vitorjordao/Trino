//! A scene of the PC and Web bake: its TSCN, and the files its products add
//! (a `gen:` unit of the record, ADR 0064).

use std::path::Path;

use trino_scene::Target;

use super::{
    DirMeshes, PRODUCTS_VERSION, Products, Request, Stages, generate_or_stop, key, load_saved,
    resolve_scene, save_text, wanted, write_tscn,
};
use crate::bake::BakedEntry;
use crate::manifest::BlobDecl;
use crate::model::ModelFacts;
use crate::record::{STOPPED, Session, UnitBake};
use crate::{Manifest, Platform};

/// What every scene of one bake is made from.
pub(crate) struct SceneBake<'a, 's> {
    pub assets_root: &'a Path,
    pub out_dir: &'a Path,
    pub manifest: &'a Manifest,
    pub platform: Platform,
    pub session: &'a Session<'s>,
    pub facts: &'a ModelFacts,
    /// The models this bake wrote, `(logical path, file)`.
    pub models: &'a [(String, String)],
}

impl SceneBake<'_, '_> {
    /// Bake the scene `logical` (`scenes/<name>`, handle `id`): its
    /// products' entries, then its TSCN's.
    pub fn bake(&self, logical: &str, id: u32, decl: &BlobDecl) -> Result<Vec<BakedEntry>, String> {
        // (A scene is no unit of the record: it asks itself, before it reads
        // the project's library.)
        self.session.go_on()?;
        let project = self.assets_root.parent().unwrap_or(Path::new(""));
        let lib = crate::model::scene_library(self.assets_root, &decl.file, self.facts.clone())?;
        let target: Target = self.platform.into();
        let (scene, mut resolved) = resolve_scene(project, &decl.file, &lib, target, None)?;
        let mut entries = Vec::new();
        let mut made = Products::default();
        if wanted(&resolved) {
            let meshes = DirMeshes::new(self.out_dir, project, self.models.iter().cloned());
            let req = Request {
                scene: logical.strip_prefix("scenes/").unwrap_or(logical),
                target,
                lib: &lib,
                manifest: self.manifest,
                meshes: &meshes,
                stages: Stages::ALL,
                cancel: self.session.stop_flag(),
            };
            // (The key holds everything read: no file is an input.)
            let settings = (PRODUCTS_VERSION, key(&resolved, &req));
            let side = format!("{id:08x}.products");
            let mut fresh = None;
            let unit = self.session.unit(
                &format!("gen:{logical}"),
                &settings,
                || Some(Vec::new()),
                || {
                    // (A stop must not record a scene with no products.)
                    let made = generate_or_stop(&resolved, &req).ok_or(STOPPED)?;
                    let unit = self.write(&made, logical, decl, &side);
                    fresh = Some(made);
                    unit
                },
            )?;
            entries = unit.entries;
            made = match fresh {
                Some(made) => made,
                // (A unit kept: what applies is in its side file.)
                None => {
                    let path = self.out_dir.join(&side);
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    load_saved(&text, &resolved)?
                }
            };
        }
        if decl.blob {
            self.session.go_on()?;
            let blob = write_tscn(&decl.file, &scene, &mut resolved, &made)?;
            let file = format!("{id:08x}.blob");
            let changed = self.session.write(&file, &blob)?;
            // A baked scene is a blob to every loader (`Platform::blob`).
            entries.push(BakedEntry {
                logical: logical.to_string(),
                id,
                kind: "blob",
                file,
                format: "TSCN".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            });
        }
        Ok(entries)
    }

    /// The unit's files: every model and blob, and what [`load_saved`] reads.
    fn write(
        &self,
        made: &Products,
        logical: &str,
        decl: &BlobDecl,
        side: &str,
    ) -> Result<UnitBake, String> {
        if let Some(p) = made.problems.first() {
            return Err(format!("scene `{}`: {}", decl.file, p.message));
        }
        let mut entries = Vec::new();
        let mut put = |name: &str,
                       id: u32,
                       kind: &'static str,
                       format: &str,
                       bytes: &[u8],
                       groups: &[String]|
         -> Result<(), String> {
            let file = format!("{id:08x}.{kind}");
            let changed = self.session.write(&file, bytes)?;
            entries.push(BakedEntry {
                logical: name.to_string(),
                id,
                kind,
                file,
                format: format.to_string(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: Some(groups.to_vec()),
                of: Some(logical.to_string()),
            });
            Ok(())
        };
        for m in &made.models {
            put(&m.name, m.id.0, "model", "TMDL", &m.tmdl, &m.groups)?;
        }
        for b in &made.blobs {
            put(&b.name, b.id, "blob", b.format, &b.bytes, &b.groups)?;
        }
        // Only a recorded bake reads it again: a package holds no side file.
        let mut extra = Vec::new();
        if self.session.recording() {
            self.session.write(side, save_text(made)?.as_bytes())?;
            extra.push(side.to_string());
        }
        Ok(UnitBake {
            entries,
            extra,
            ..UnitBake::default()
        })
    }
}
