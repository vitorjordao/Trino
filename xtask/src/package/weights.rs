//! What a package weighs, by kind of asset (issue #309, ADR 0093): textures by
//! the form they ship in, sounds, music, models, scenes and so on, and the
//! program beside them.
//!
//! The numbers add up to the archive's files. A loose file counts whole. A
//! pack or a bundle is deflated as one stream, so no asset has a size of its
//! own in the zip: its share is what it deflates to alone, scaled so that the
//! parts make what the file weighs.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use trino_core::bundle::{Bundle, EntryKind};

use super::web::Row;

/// The files that are no asset: the executable or the module, the page, the
/// icon, the asset index, and the project's own (`[web] files`).
pub const PROGRAM: &str = "program";

/// One kind of the package's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Weight {
    pub kind: String,
    /// Assets (a texture in two groups' bundles counts twice), or files.
    pub count: usize,
    /// As the package's files hold them.
    pub bytes: u64,
    /// Of the zip.
    pub zipped: u64,
}

/// An asset inside a file: its kind, the bytes the file holds.
type Part<'a> = (String, &'a [u8]);

/// Each asset's logical path, by handle, from a bake's `index.toml` (none
/// when there is no such file).
pub fn names(index: &Path) -> BTreeMap<u32, String> {
    let text = std::fs::read_to_string(index).unwrap_or_default();
    let doc: toml::Table = text.parse().unwrap_or_default();
    let assets = doc.get("asset").and_then(toml::Value::as_array);
    let mut out = BTreeMap::new();
    for a in assets.into_iter().flatten() {
        let id = a.get("id").and_then(toml::Value::as_integer);
        let logical = a.get("logical").and_then(toml::Value::as_str);
        if let (Some(id), Some(l)) = (id, logical) {
            out.insert(id as u32, l.to_string());
        }
    }
    out
}

/// A texture's kind by its first bytes.
fn texture(head: &[u8]) -> &'static str {
    use trino_asset_pipeline::texture::{bc, ktx2};
    if head.starts_with(&ktx2::KTX2_MAGIC) {
        "textures (KTX2)"
    } else if head.starts_with(bc::BLOCKS) || head.starts_with(bc::BESIDE_MASTER) {
        "textures (BC)"
    } else {
        "textures (RGBA8)"
    }
}

/// A blob's kind: the section of its logical path (`scenes`, `collision`,
/// `ui`, ...).
fn blob(id: u32, names: &BTreeMap<u32, String>) -> String {
    let section = names.get(&id).and_then(|l| l.split_once('/'));
    section.map_or("blobs", |(s, _)| s).to_string()
}

fn bundle_parts<'a>(
    bytes: &'a [u8],
    names: &BTreeMap<u32, String>,
) -> Result<Vec<Part<'a>>, String> {
    let b = Bundle::parse(bytes).map_err(|e| e.label().to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for e in b.entries() {
        let mut stored = b.stored(&e).unwrap_or_default();
        // Entries with the same bytes share one payload.
        if !seen.insert((e.offset, e.stored)) {
            stored = &[];
        }
        let kind = match e.kind {
            EntryKind::Sprite => {
                let mut raw = vec![0u8; e.raw as usize];
                let from = b.stored(&e).unwrap_or_default();
                trino_core::bundle::decode(&e, from, &mut raw).map_err(|e| e.label())?;
                texture(&raw).into()
            }
            EntryKind::SpriteBc => "textures (BC)".into(),
            EntryKind::SpriteKtx2 => "textures (KTX2)".into(),
            EntryKind::SpritePreview3ds => "textures (3DS preview)".into(),
            EntryKind::Sound => "sounds".into(),
            EntryKind::Music => "music".into(),
            EntryKind::Model | EntryKind::ModelGraded => "models".into(),
            EntryKind::Font => "fonts".into(),
            EntryKind::Blob => blob(e.id, names),
        };
        out.push((kind, stored));
    }
    Ok(out)
}

fn pack_parts<'a>(bytes: &'a [u8], names: &BTreeMap<u32, String>) -> Result<Vec<Part<'a>>, String> {
    use trino_platform_web::pack::{Kind, parse};
    let entries = parse(bytes)?.into_iter().filter(|e| e.kind != Kind::Group);
    Ok(entries
        .map(|e| {
            let kind = match e.kind {
                Kind::Sprite => texture(e.bytes).into(),
                Kind::SpriteKtx2 => "textures (KTX2)".into(),
                Kind::Sound => "sounds".into(),
                Kind::Music => "music".into(),
                Kind::Model => "models".into(),
                Kind::Font => "fonts".into(),
                Kind::Blob | Kind::Mixer | Kind::Group => blob(e.id, names),
            };
            (kind, e.bytes)
        })
        .collect())
}

/// What `path`, a file of a package, holds. Only what is in `assets`, the
/// folder the packager writes, is opened: a file of the project may have the
/// same extension and any content.
fn parts<'a>(
    path: &str,
    assets: &str,
    bytes: &'a [u8],
    names: &BTreeMap<u32, String>,
) -> Result<Vec<Part<'a>>, String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let whole = |kind: &str| Ok(vec![(kind.to_string(), bytes)]);
    let inside = path
        .strip_prefix(assets)
        .is_some_and(|r| r.starts_with('/'));
    if !inside {
        return whole(PROGRAM);
    }
    let id = name.split('.').next().unwrap_or("");
    let id = u32::from_str_radix(id, 16).unwrap_or(0);
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "pak" => pack_parts(bytes, names),
        "tbnd" => bundle_parts(bytes, names),
        "sprite" if name.ends_with(".3ds.sprite") => whole("textures (3DS preview)"),
        "sprite" | "bc" => whole(texture(bytes)),
        "sound" => whole(match names.get(&id) {
            Some(l) if l.starts_with("music/") => "music",
            _ => "sounds",
        }),
        "model" => whole("models"),
        "font" => whole("fonts"),
        "blob" | "mixer" => whole(&blob(id, names)),
        _ => whole(PROGRAM),
    }
    .map_err(|e| format!("{path}: {e}"))
}

fn deflated(bytes: &[u8]) -> u64 {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let done = enc.write_all(bytes).and_then(|()| enc.finish());
    done.map_or(bytes.len(), |z| z.len().min(bytes.len())) as u64
}

/// Split `total` in proportion to `shares`; the parts add up to it.
fn split(total: u64, shares: &[u64]) -> Vec<u64> {
    let all: u128 = shares.iter().map(|&s| u128::from(s)).sum();
    let (mut seen, mut given) = (0u128, 0u64);
    let part = |&s: &u64| {
        seen += u128::from(s);
        let upto = (u128::from(total) * seen)
            .checked_div(all)
            .unwrap_or_default() as u64;
        let mine = upto - given;
        given = upto;
        mine
    };
    shares.iter().map(part).collect()
}

/// The archive's `files` by kind, the heaviest first. They are read from
/// `dir`, which was zipped under `prefix`; the baked assets are in its
/// folder `assets` (`/` between names).
pub fn by_kind(
    files: &[Row],
    dir: &Path,
    prefix: &str,
    assets: &str,
    names: &BTreeMap<u32, String>,
) -> Result<Vec<Weight>, String> {
    let mut out: BTreeMap<String, Weight> = BTreeMap::new();
    for f in files {
        let rel = match prefix {
            "" => &f.path[..],
            p => f.path[..].strip_prefix(p).unwrap_or(&f.path),
        };
        let rel = rel.trim_start_matches('/');
        let path = dir.join(rel);
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut parts = parts(rel, assets, &bytes, names)?;
        if parts.is_empty() {
            // A bundle of a group nothing is in.
            parts.push((PROGRAM.into(), &bytes));
        }
        let alone = match parts.len() {
            1 => vec![1],
            _ => {
                trino_asset_pipeline::par::map_ordered(crate::threads::build(), &parts, |(_, b)| {
                    deflated(b)
                })
            }
        };
        let held: Vec<u64> = match parts.len() {
            1 => vec![1],
            _ => parts.iter().map(|(_, b)| b.len() as u64).collect(),
        };
        let shares = split(f.bytes, &held)
            .into_iter()
            .zip(split(f.zipped, &alone));
        for ((kind, _), (bytes, zipped)) in parts.into_iter().zip(shares) {
            let w = out.entry(kind.clone()).or_insert(Weight {
                kind,
                count: 0,
                bytes: 0,
                zipped: 0,
            });
            w.count += 1;
            w.bytes += bytes;
            w.zipped += zipped;
        }
    }
    let mut out: Vec<Weight> = out.into_values().collect();
    out.sort_by(|a, b| b.zipped.cmp(&a.zipped).then_with(|| a.kind.cmp(&b.kind)));
    Ok(out)
}

/// The table `package` prints.
pub fn lines(weights: &[Weight]) -> Vec<String> {
    let total: u64 = weights.iter().map(|w| w.zipped).sum();
    let head =
        "[package] what the zip holds:        zipped  share      unpacked  count".to_string();
    let row = |w: &Weight| {
        format!(
            "  {:<28} {:>14} {:>5.1}% {:>13} {:>6}",
            w.kind,
            w.zipped,
            w.zipped as f64 * 100.0 / total.max(1) as f64,
            w.bytes,
            w.count
        )
    };
    std::iter::once(head)
        .chain(weights.iter().map(row))
        .collect()
}

pub fn json(weights: &[Weight]) -> serde_json::Value {
    let one = |w: &Weight| {
        serde_json::json!({ "kind": w.kind, "count": w.count, "bytes": w.bytes,
            "zipped": w.zipped })
    };
    weights.iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_asset_pipeline::groups::{BundleBuilder, Compression};
    use trino_platform_web::pack::{self, Kind};

    fn noise(n: usize) -> Vec<u8> {
        let mut rng = trino_core::Rng::new(n as u64);
        (0..n).map(|_| rng.next_u32() as u8).collect()
    }

    fn of<'a>(w: &'a [Weight], kind: &str) -> &'a Weight {
        let found = w.iter().find(|w| w.kind == kind);
        found.unwrap_or_else(|| panic!("no {kind} in {w:?}"))
    }

    /// Every kind is told from the others, in a pack, a bundle and loose
    /// files, and the kinds add up to the archive.
    #[test]
    fn the_kinds_add_up_to_the_zip() {
        let d = tempfile::tempdir().unwrap();
        let (dir, at) = (d.path().join("g"), d.path().join("g.zip"));
        std::fs::create_dir_all(dir.join("assets/pc/groups")).unwrap();
        let write = |rel: &str, b: &[u8]| std::fs::write(dir.join(rel), b).unwrap();
        write("game", &noise(3000));
        let ktx2 = [
            &trino_asset_pipeline::texture::ktx2::KTX2_MAGIC[..],
            &noise(500),
        ]
        .concat();
        let raw = [&b"TSPR"[..], &vec![9; 4000]].concat();
        write(
            "assets/trino.pak",
            &pack::write(&[
                (Kind::SpriteKtx2, 1, ktx2.clone()),
                (Kind::Sprite, 2, raw.clone()),
                (Kind::Music, 3, noise(701)),
                (Kind::Blob, 4, noise(300)),
                (Kind::Group, 5, b"level1".to_vec()),
            ]),
        );
        let mut b = BundleBuilder::new("level1", Compression::Lz4);
        b.add_inline(EntryKind::SpriteKtx2, 6, None, &ktx2);
        b.add_inline(EntryKind::SpriteKtx2, 7, None, &ktx2);
        b.add_inline(EntryKind::Model, 8, None, &noise(900));
        write("assets/trino.level1.tbnd", &b.finish());
        write("assets/pc/00000009.sprite", &raw);
        write("assets/pc/0000000a.bc", b"TBCSxxxxxxxx");
        write("assets/pc/0000000b.sound", &noise(200));
        write("assets/pc/index.toml", b"version = 1\n");
        // The project's own, named like ours: never opened.
        std::fs::create_dir_all(dir.join("demo/assets")).unwrap();
        write("demo/assets/data.pak", b"PACK, of another tool");

        super::super::zip::zip_dir(&dir, "g", &at).unwrap();
        let files = super::super::zip::sizes(&std::fs::read(&at).unwrap()).unwrap();
        let names = BTreeMap::from([(4, "scenes/one".to_string()), (11, "music/b".into())]);
        let w = by_kind(&files, &dir, "g", "assets", &names).unwrap();
        let sum = |f: fn(&Weight) -> u64| w.iter().map(f).sum::<u64>();
        assert_eq!(
            sum(|w| w.zipped),
            files.iter().map(|f| f.zipped).sum::<u64>()
        );
        assert_eq!(sum(|w| w.bytes), files.iter().map(|f| f.bytes).sum::<u64>());
        assert!(w.is_sorted_by(|a, b| a.zipped >= b.zipped));

        assert_eq!(of(&w, "textures (KTX2)").count, 3);
        assert_eq!(of(&w, "textures (RGBA8)").count, 2);
        assert_eq!(of(&w, "textures (BC)").count, 1);
        assert_eq!((of(&w, "music").count, of(&w, "scenes").count), (2, 1));
        assert_eq!((of(&w, "models").count, of(&w, PROGRAM).count), (1, 3));
        // Four thousand equal bytes weigh next to nothing in the zip; the
        // same payload in two entries is there once.
        assert!(of(&w, "textures (RGBA8)").zipped < 200, "{w:?}");
        let k = of(&w, "textures (KTX2)").zipped;
        assert!((900..1200).contains(&k), "two payloads of 512: {k}");
        let m = of(&w, "models").zipped;
        assert!((850..1000).contains(&m), "{m}");
    }

    #[test]
    fn a_split_loses_no_byte() {
        assert_eq!(split(10, &[1, 1, 1]).iter().sum::<u64>(), 10);
        assert_eq!(split(7, &[0, 5, 0, 9]), [0, 2, 0, 5]);
        assert_eq!(split(7, &[0, 0]), [0, 0]);
    }
}
