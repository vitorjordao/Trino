//! Face bakes (issue #397, ADR 0117): every `assets/art/<name>.face.ron`
//! becomes the blob `face/<name>` (`TFAC`): joint poses for the PC and the
//! Web, drawings for the consoles (the PC has both, for its console
//! profiles). Rides the UI bake ([`crate::ui::bake`]), so the PC and Web
//! packs, the N64 and 3DS images, the memory plan and live reload all carry
//! it, with no manifest entry.

use std::path::Path;

use trino_scene::face;
pub use trino_scene::face::{FaceDef, FaceJoint, FaceModel, Parts, to_tfac};

use crate::manifest::{Manifest, Platform};
use crate::record::{Session, model_inputs};

/// What a face bakes to on `platform`.
pub fn parts(platform: Platform) -> Parts {
    match platform {
        Platform::Pc => Parts {
            poses: true,
            cells: true,
        },
        Platform::Web => Parts {
            poses: true,
            cells: false,
        },
        Platform::N64 | Platform::N3ds => Parts {
            poses: false,
            cells: true,
        },
    }
}

/// The `face:` clip events of every model, sorted, each once: the table a
/// rig looks events up in.
pub fn events(manifest: &Manifest) -> Vec<String> {
    let mut out: Vec<String> = manifest
        .models
        .values()
        .flat_map(|m| m.events.values().flatten())
        .filter(|e| e.name.starts_with("face:"))
        .map(|e| e.name.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The manifest's sprites as a face names them.
pub fn sprite_names(manifest: &Manifest) -> Vec<String> {
    manifest
        .sprites
        .keys()
        .map(|n| format!("sprites/{n}"))
        .collect()
}

/// The platform whose bake of the model says where the head and the joints
/// are: the PC's (the drawings are placed by it on every target), else the
/// platform's own.
fn source_of(decl: &crate::manifest::ModelDecl, platform: Platform) -> Platform {
    if platform != Platform::Web && decl.bakes_for(Platform::Pc) {
        Platform::Pc
    } else {
        platform
    }
}

/// Whether a face bakes for `platform`: its model bakes there, or the
/// platform draws cells, the face defines them, and the PC model supplies
/// the rest-pose head transform (wide-skeleton characters are
/// `platforms = ["pc", "web"]` with console variants, ADR 0055).
fn active_for(
    decl: &crate::manifest::ModelDecl,
    platform: Platform,
    def: &FaceDef,
) -> bool {
    decl.bakes_for(platform)
        || (parts(platform).cells
            && !(def.eyes.is_empty() && def.mouth.is_empty())
            && decl.bakes_for(Platform::Pc))
}

/// The joints of the face's model as `platform` needs them; `None` when the
/// model is not on that platform. Not in the manifest is an error.
pub fn model_facts(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
    def: &FaceDef,
) -> Result<Option<FaceModel>, String> {
    let model = def.model_path();
    let short = model.strip_prefix("models/").unwrap_or(&model);
    let Some(decl) = manifest.models.get(short) else {
        // A package's content profile takes a face out with its model.
        if manifest.left_out.holds(&model) {
            return Ok(None);
        }
        let known: Vec<String> = manifest
            .models
            .keys()
            .map(|m| format!("models/{m}"))
            .collect();
        return Err(format!(
            "model `{model}` is not in the manifest{}",
            face::near(&model, known.iter().map(String::as_str))
        ));
    };
    if !active_for(decl, platform, def) {
        return Ok(None);
    }
    let from = source_of(decl, platform);
    let source = crate::resolve_source(&root.join("assets"), from, &decl.file)?;
    crate::model::face_model(&source, &decl.options_for(from, short)).map(Some)
}

/// Bake one face for `platform`; `Ok(None)` when its model is not on that
/// platform.
pub fn bake(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
    def: &FaceDef,
) -> Result<Option<Vec<u8>>, String> {
    let Some(model) = model_facts(root, manifest, platform, def)? else {
        return Ok(None);
    };
    let events = events(manifest);
    let sprites = sprite_names(manifest);
    let errors: Vec<String> = face::check(def, Some(&model), Some(&sprites), &events)
        .into_iter()
        .filter(|i| i.error)
        .map(|i| i.text)
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    face::to_tfac(def, Some(&model), &events, parts(platform)).map(Some)
}

/// Every face of the project for `platform`: (logical `face/<name>`, blob).
pub fn bake_all(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    bake_through(root, manifest, platform, None)
}

/// [`bake_all`], keeping the faces the bake record vouches for.
pub(crate) fn bake_through(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
    session: Option<&Session>,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let assets = root.join("assets");
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (name, path) in face::face_files(root) {
        let r = FaceDef::load(&path).and_then(|def| {
            let make = || bake(root, manifest, platform, &def);
            let Some(s) = session else {
                return make();
            };
            let model = def.model_path();
            let short = model.strip_prefix("models/").unwrap_or(&model);
            let decl = manifest.models.get(short);
            let inputs = || {
                let mut files = vec![format!("art/{name}.face.ron")];
                if let Some(d) = decl.filter(|d| active_for(d, platform, &def)) {
                    files.extend(model_inputs(&assets, source_of(d, platform), &d.file)?);
                }
                Some(files)
            };
            let logical = face::blob_path(&name);
            let file = format!("{:08x}.blob", trino_core::asset_id(&logical));
            let settings = (&def, events(manifest), sprite_names(manifest), decl);
            s.file_unit(&logical, &file, &settings, inputs, make)
        });
        match r {
            Ok(Some(bytes)) => out.push((face::blob_path(&name), bytes)),
            Ok(None) => {}
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors.join("\n"))
    }
}
