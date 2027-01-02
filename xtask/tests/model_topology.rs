//! Topology gate over every shipped model in the engine's `assets/manifest.toml`
//! and `examples/solid-eleven/assets/manifest.toml` (issue #392): every model
//! passes its topology profile, or declares an explicit exception with a real
//! reason in its manifest entry.

use std::path::{Path, PathBuf};

use trino_asset_pipeline::topology::{Severity, TopologyOptions, analyze_tmdl};
use trino_asset_pipeline::{
    Manifest, Platform, bake_model, joint_names, material_names, resolve_source,
};
use trino_core::Mesh;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn check_manifest(project_root: &Path, label: &str, failures: &mut Vec<String>) {
    let assets = project_root.join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml"))
        .unwrap_or_else(|e| panic!("{label}: manifest load failed: {e}"));
    for (name, decl) in &manifest.models {
        let source = resolve_source(&assets, Platform::Pc, &decl.file)
            .unwrap_or_else(|e| panic!("{label}: models/{name}: {e}"));
        let opts = decl.options();
        let blob = bake_model(&source, &opts)
            .unwrap_or_else(|e| panic!("{label}: models/{name}: bake failed: {e}"));
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        let jnames = joint_names(&source, &opts).unwrap_or_default();
        let mnames = material_names(&source);
        let smnames: Vec<String> = (0..mesh.submesh_count())
            .filter_map(|i| mesh.submesh(i))
            .enumerate()
            .map(|(i, s)| {
                if s.material != trino_core::NO_MATERIAL {
                    mnames
                        .get(s.material as usize)
                        .cloned()
                        .unwrap_or_else(|| format!("submesh_{i}"))
                } else {
                    format!("submesh_{i}")
                }
            })
            .collect();
        let cfg = decl
            .topology
            .config(name)
            .unwrap_or_else(|e| panic!("{label}: {e}"));
        let report = analyze_tmdl(
            &blob,
            &TopologyOptions {
                profile: cfg.profile,
                allow: &cfg.allow,
                reason: cfg.reason.as_deref(),
                weld_eps: None,
                joint_names: &jnames,
                submesh_names: &smnames,
            },
        )
        .unwrap();
        if !report.passes() {
            let errs: Vec<String> = report
                .findings
                .iter()
                .filter(|f| !f.allowed && f.severity == Severity::Error)
                .map(|f| format!("    [{}] {}", f.check.as_str(), f.message))
                .collect();
            failures.push(format!(
                "{label}: models/{name} (profile `{}`, {} islands, {} tris):\n{}",
                report.profile.as_str(),
                report.islands.len(),
                mesh.index_count / 3,
                errs.join("\n")
            ));
        }
        // Every allowed check must actually occur on the model (no stale bulk-allows).
        // A level of detail inherits its model's, and may have shed one.
        let authored = decl.generated.is_none();
        for &chk in cfg.allow.iter().filter(|_| authored) {
            let used = report
                .findings
                .iter()
                .any(|f| f.check == chk && f.severity == Severity::Error);
            if !used {
                failures.push(format!(
                    "{label}: models/{name}: unused topology allow `{}`",
                    chk.as_str()
                ));
            }
        }
    }
}

#[test]
fn every_shipped_model_passes_its_profile() {
    let mut failures = Vec::new();
    check_manifest(&root(), "engine", &mut failures);
    check_manifest(
        &root().join("examples/solid-eleven"),
        "solid-eleven",
        &mut failures,
    );
    assert!(
        failures.is_empty(),
        "{} model(s) failed their topology profile:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Adding or editing `[models.x] topology = { ... }` must not change a single
/// baked byte, nor cause the bake record (ADR 0064) to re-bake the model.
#[test]
fn topology_manifest_key_changes_no_baked_byte_and_keeps_bake_record() {
    let tmp = tempfile::tempdir().unwrap();
    let assets = tmp.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/models")).unwrap();
    std::fs::copy(
        root().join("assets/shared/models/cube.glb"),
        assets.join("shared/models/cube.glb"),
    )
    .unwrap();
    let base_manifest = "version = 1\n\n[models.cube]\nfile = \"models/cube.glb\"\n";
    let topo_manifest = "version = 1\n\n[models.cube]\nfile = \"models/cube.glb\"\n\
        topology = { profile = \"prop\", allow = [\"open-borders\"], reason = \"test\" }\n";

    // Clean bake without topology.
    std::fs::write(assets.join("manifest.toml"), base_manifest).unwrap();
    let out_a = tmp.path().join("out_a");
    trino_asset_pipeline::bake_all(&assets, Platform::Pc, &out_a).unwrap();

    // Clean bake with topology: every file must be byte-identical.
    std::fs::write(assets.join("manifest.toml"), topo_manifest).unwrap();
    let out_b = tmp.path().join("out_b");
    trino_asset_pipeline::bake_all(&assets, Platform::Pc, &out_b).unwrap();

    let id = trino_core::asset_id("models/cube");
    let model_a = std::fs::read(out_a.join(format!("{id:08x}.model"))).unwrap();
    let model_b = std::fs::read(out_b.join(format!("{id:08x}.model"))).unwrap();
    assert_eq!(model_a, model_b, "baked TMDL bytes must not change");
    assert_eq!(
        std::fs::read_to_string(out_a.join("index.toml")).unwrap(),
        std::fs::read_to_string(out_b.join("index.toml")).unwrap(),
        "index.toml must not change"
    );

    // Recorded bake: bake without topology, then add topology and re-run —
    // zero units may be re-baked.
    let rec_out = tmp.path().join("rec");
    std::fs::write(assets.join("manifest.toml"), base_manifest).unwrap();
    trino_asset_pipeline::bake_recorded(
        &assets,
        Platform::Pc,
        &rec_out,
        1,
        trino_asset_pipeline::BakeMode::Changed,
    )
    .unwrap();
    std::fs::write(assets.join("manifest.toml"), topo_manifest).unwrap();
    let second = trino_asset_pipeline::bake_recorded(
        &assets,
        Platform::Pc,
        &rec_out,
        1,
        trino_asset_pipeline::BakeMode::Changed,
    )
    .unwrap();
    assert!(
        second.rebaked.is_empty(),
        "adding `topology` must not re-bake any unit: {:?}",
        second.rebaked
    );
    assert!(
        second.entries.iter().all(|e| !e.changed),
        "adding `topology` must not change any baked entry"
    );
    let rec_bytes = std::fs::read(rec_out.join(format!("{id:08x}.model"))).unwrap();
    assert_eq!(rec_bytes, model_a);
}
