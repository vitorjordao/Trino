//! The fuzz targets on the stable toolchain, on every PR (issue #68):
//! each over its committed seeds, its crash reproducers and a deterministic
//! mutation run, plus the guards that keep the target list complete.
//!
//! A failure prints the input's file under `target/fuzz-smoke/<target>/`:
//! `cargo xtask fuzz repro <file>` replays it, and the fix commits it to
//! `fuzz/regressions/<target>/` so this test replays it from then on.

use std::collections::BTreeSet;

use trino_fuzz::{TARGETS, mutate};

/// Mutations per target (`TRINO_FUZZ_ITERS` raises it locally).
fn iters() -> usize {
    std::env::var("TRINO_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400)
}

#[test]
fn every_target_survives_its_seeds_regressions_and_mutations() {
    std::panic::set_hook(Box::new(|_| {}));
    let out = trino_fuzz::repo_root().join("target/fuzz-smoke");
    let mut failures = Vec::new();
    for t in TARGETS {
        let mut inputs = trino_fuzz::seeds(t.name);
        assert!(
            !inputs.is_empty(),
            "{}: no committed seeds (cargo xtask fuzz corpus --commit-seeds)",
            t.name
        );
        for (path, bytes) in trino_fuzz::regressions(t.name) {
            if let Err(e) = trino_fuzz::run_caught(t, &bytes) {
                failures.push(format!(
                    "{}: regression {} panics again: {e}",
                    t.name,
                    path.display()
                ));
            }
            inputs.push(bytes);
        }
        inputs.push(Vec::new());
        let mut rng = mutate::Rng::new(trino_core::asset_id(t.name) as u64);
        let mut all = inputs.clone();
        for k in 0..trino_fuzz::iters_for(t.name, iters()) {
            let a = &inputs[k % inputs.len()];
            let b = &inputs[rng.below(inputs.len())];
            all.push(mutate::mutate(&mut rng, a, b, t.max_len));
        }
        for input in all {
            if let Err(e) = trino_fuzz::run_caught(t, &input) {
                let dir = out.join(t.name);
                let _ = std::fs::create_dir_all(&dir);
                let file = dir.join(format!("crash-{:08x}", trino_core::save::checksum(&input)));
                let _ = std::fs::write(&file, &input);
                failures.push(format!(
                    "{}: {} ({} bytes): {e}",
                    t.name,
                    file.display(),
                    input.len()
                ));
                break;
            }
        }
    }
    let _ = std::panic::take_hook();
    assert!(
        failures.is_empty(),
        "fuzz smoke failures:\n{}",
        failures.join("\n")
    );
}

/// The random run may never touch the word that matters: every word of the
/// `props` seeds (one has each type of issue #326) is replaced by the values
/// next to it and by those that break an index, a count, an order in time. The
/// target asserts what the validator promises of what it accepts.
#[test]
fn the_props_target_meets_every_word_of_its_seeds_wrong() {
    let target = trino_fuzz::find("props").expect("the target");
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("four bytes"));
    let (mut accepted, mut refused) = (0, 0);
    for seed in trino_fuzz::seeds("props") {
        for at in (0..seed.len() - 3).step_by(4) {
            let own = word(&seed[at..at + 4]);
            let near = [own.wrapping_sub(1), own.wrapping_add(1)];
            let floats = [f32::MAX, -1.0, f32::INFINITY, f32::NAN].map(f32::to_bits);
            let far = [0, 1, 2, 5, 0x7FFF_FFFF, u32::MAX - 1, u32::MAX];
            for new in near.into_iter().chain(floats).chain(far) {
                let mut data = seed.clone();
                data[at..at + 4].copy_from_slice(&new.to_le_bytes());
                if let Err(e) = trino_fuzz::run_caught(target, &data) {
                    panic!("word {} from {own:#x} to {new:#x}: {e}", at / 4);
                }
                match trino_core::PropsSection::parse(&data) {
                    Ok(_) => accepted += 1,
                    Err(_) => refused += 1,
                }
            }
        }
    }
    // (Both happen, or the values tell nothing.)
    assert!(accepted > 100 && refused > 1000, "{accepted} and {refused}");
}

/// Every four-letter magic the engine parses has a target that names it:
/// a new format without one fails here (the `engine-feature` checklist).
#[test]
fn every_binary_format_has_a_target() {
    let root = trino_fuzz::repo_root();
    let covered: BTreeSet<&str> = TARGETS
        .iter()
        .flat_map(|t| t.formats.iter().copied())
        .collect();
    let mut magics = BTreeSet::new();
    let mut files = Vec::new();
    for d in [
        "crates/core/src",
        "crates/platform-web/src",
        "crates/asset-pipeline/src",
    ] {
        collect_rs(&root.join(d), &mut files);
    }
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for line in text.lines() {
            let l = line.trim();
            // `pub const X_MAGIC: &[u8; 4] = b"ABCD";` / `MAGIC: [u8; 4] = *b"ABCD"`,
            // whatever its name.
            if l.starts_with("pub const")
                && l.contains("[u8; 4] =")
                && let Some(i) = l.find("b\"")
            {
                magics.insert(l[i + 2..i + 6].to_string());
            }
        }
    }
    assert!(magics.len() >= 18, "found only {magics:?}");
    let missing: Vec<&String> = magics
        .iter()
        .filter(|m| !covered.contains(m.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "formats without a fuzz target (crates/fuzz/src/lib.rs TARGETS): {missing:?}"
    );
}

/// A package's sprite of blocks alone is among the committed seeds, whole:
/// the mutations start from a file the loader takes.
#[test]
fn a_block_sprite_is_a_seed_of_the_pc_loader() {
    use trino_asset_pipeline::texture::bc::BLOCKS;
    let seeds = trino_fuzz::seeds("pc_asset");
    let mut files = seeds.iter().filter_map(|s| s.strip_prefix(&[0]));
    let file = files.find(|f| f.starts_with(BLOCKS));
    let file = file.expect("no TBCS seed in fuzz/seeds/pc_asset");
    let read = trino_asset_pipeline::parse_baked("sprite", file.to_vec()).unwrap();
    assert!(read.sprites[0].compressed.is_some() && read.sprites[0].mipmaps);
}

fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `fuzz/` (cargo-fuzz) has one binary per target and nothing else.
#[test]
fn cargo_fuzz_has_a_binary_per_target() {
    let root = trino_fuzz::repo_root();
    let manifest = std::fs::read_to_string(root.join("fuzz/Cargo.toml")).unwrap();
    let bins: BTreeSet<String> = manifest
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("name = \"")
                .and_then(|r| r.strip_suffix('"'))
        })
        .filter(|n| *n != "trino-fuzz-targets")
        .map(String::from)
        .collect();
    let names: BTreeSet<String> = TARGETS.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(
        bins, names,
        "fuzz/Cargo.toml [[bin]]s vs trino_fuzz::TARGETS"
    );
    for t in TARGETS {
        let src = std::fs::read_to_string(root.join(format!("fuzz/fuzz_targets/{}.rs", t.name)))
            .unwrap_or_else(|_| panic!("fuzz/fuzz_targets/{}.rs", t.name));
        assert!(
            src.contains(&format!("\"{}\"", t.name)),
            "{} runs another target",
            t.name
        );
    }
}

/// The seeds of the `unity_check` target are exports the validator accepts
/// (so the fuzzer starts from a valid one), and the same export with a clip
/// of an absurd length is refused by name: it once overflowed the validator's
/// frame count (a panic in the dev profile).
#[test]
fn the_unity_check_seeds_are_valid_and_a_huge_clip_is_a_named_failure() {
    use trino_fuzz::host_targets::unity_files;
    use trino_fuzz::seedgen::unity_export_seed;
    use trino_unity::{Options, check};

    let out = trino_fuzz::repo_root().join("target/test-projects");
    for (huge, name) in [(false, "seed"), (true, "huge")] {
        let dir = out.join(format!("fuzz-unity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, bytes) in unity_files(&unity_export_seed(huge)) {
            let path = dir.join(&file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let report = check(&dir, &Options::default());
        let _ = std::fs::remove_dir_all(&dir);
        if huge {
            assert!(report.has("bad_clip_time"), "{}", report.text());
            assert_eq!(report.failed, Some("animation"), "{}", report.text());
        } else {
            assert!(report.ok(), "{}", report.text());
        }
    }
    // The committed seeds are those two.
    assert_eq!(trino_fuzz::seeds("unity_check").len(), 2);
}
