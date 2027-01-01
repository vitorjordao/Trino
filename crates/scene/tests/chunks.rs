//! TSCN v22's chunk directory (issue #377, ADR 0133): tables of a blob by
//! tag, which later versions add to without new environment bytes.

use trino_core::scene::{
    BakedScene, SceneError, TSCN_CHUNKS_VERSION, TSCN_ENV_V19_BYTES, TSCN_HEADER, TscnView,
};
use trino_scene::{Library, Scene, Target, bake, resolve_for};

const SCENE: &str = r#"(version: 16, name: "s", entities: [
    (name: "lamp", transform: (pos: (0.0, 2.0, 0.0), rot: (0.0, 30.0, 0.0), scale: (1.0, 1.0, 1.0)),
        light: Some(())),
    (name: "crate", collider: Some((shape: Box(size: (1.0, 1.0, 1.0)))),
        props: Some((kind: "Crate", fields: [(key: "hits", value: I32(3))]))),
])"#;

fn baked(chunks: &bake::Chunks) -> Vec<u8> {
    let scene = Scene::from_ron(SCENE).unwrap();
    let lib = Library::default();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let (blob, warnings) = bake::to_tscn_of(&scene, &resolved, chunks);
    assert!(warnings.is_empty(), "{warnings:?}");
    blob
}

fn chunked() -> Vec<u8> {
    let mut chunks = bake::Chunks::default();
    chunks.insert(*b"ZZZ9", vec![9; 5]);
    chunks.insert(*b"AAA1", vec![1, 2, 3]);
    chunks.insert(*b"none", Vec::new());
    baked(&chunks)
}

fn parse(blob: &[u8]) -> Result<BakedScene, SceneError> {
    BakedScene::parse(blob.to_vec().leak())
}

fn word(blob: &[u8], at: usize) -> usize {
    u32::from_le_bytes(blob[at..at + 4].try_into().unwrap()) as usize
}

/// Where the directory's records start: its pointer ends the environment, and
/// the data table ends the blob with the directory last.
fn directory(blob: &[u8]) -> (usize, usize) {
    let pointer = TSCN_HEADER + TSCN_ENV_V19_BYTES;
    let len = word(blob, pointer + 4);
    (pointer, blob.len() - len + 4)
}

#[test]
fn a_blob_without_chunks_is_the_one_it_was() {
    let scene = Scene::from_ron(SCENE).unwrap();
    let (before, _) = bake::to_tscn_for(&scene, &Library::default(), Target::Pc);
    let blob = baked(&bake::Chunks::default());
    assert_eq!(blob, before);
    assert!(parse(&blob).unwrap().version() < TSCN_CHUNKS_VERSION);
    assert_eq!(parse(&blob).unwrap().chunk(*b"AAA1"), None);
}

#[test]
fn chunks_are_read_back_by_tag_and_the_rest_of_the_blob_with_them() {
    let blob = chunked();
    let scene = parse(&blob).unwrap();
    assert_eq!(scene.version(), TSCN_CHUNKS_VERSION);
    assert_eq!(scene.chunk(*b"AAA1"), Some(&[1, 2, 3][..]));
    assert_eq!(scene.chunk(*b"ZZZ9"), Some(&[9; 5][..]));
    assert_eq!(scene.chunk(*b"none"), None);
    assert_eq!(scene.chunk(*b"BBB1"), None);
    assert_eq!(
        TscnView::parse(&blob).unwrap().chunk(*b"ZZZ9"),
        Some(&[9; 5][..])
    );
    scene.validate_props().unwrap();
    scene.validate_surfaces().unwrap();
    scene.validate_lights().unwrap();
    scene.validate_tables().unwrap();
    assert_eq!(scene.lights().len(), 1);
    assert_eq!(scene.props(1).map(|p| p.kind()), Some("Crate"));
    let plain = parse(&baked(&bake::Chunks::default())).unwrap();
    let nodes = |s: BakedScene| s.nodes().map(|n| format!("{n:?}")).collect::<Vec<_>>();
    assert_eq!(nodes(scene), nodes(plain));
}

#[test]
fn a_directory_that_leaves_the_blob_or_is_out_of_order_is_refused() {
    let blob = chunked();
    let (pointer, records) = directory(&blob);
    let with = |at: usize, value: u32| {
        let mut bad = blob.clone();
        bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
        bad
    };
    for bad in [
        with(pointer, u32::MAX),                          // the directory's offset
        with(pointer + 4, u32::MAX),                      // and its length
        with(pointer + 4, 3),                             // shorter than its count
        with(records - 4, 3),                             // more records than it holds
        with(records - 4, u32::MAX),                      //
        with(records + 4, u32::MAX),                      // a chunk's offset
        with(records + 8, u32::MAX),                      // and its length
        with(records, u32::from_le_bytes(*b"ZZZ9")),      // two of one tag
        with(records + 12, u32::from_le_bytes(*b"AAA0")), // descending
    ] {
        assert_eq!(parse(&bad).unwrap_err(), SceneError::BadChunks);
        assert_eq!(TscnView::parse(&bad).unwrap_err(), SceneError::BadChunks);
    }
    // Cut anywhere, it is an error and no panic.
    for len in 0..blob.len() {
        assert!(parse(&blob[..len]).is_err(), "{len}");
    }
}

/// The fuzz target's seed with a directory is what the writer writes
/// (`TRINO_BLESS=1` writes it again).
#[test]
fn the_fuzzers_seed_is_a_blob_with_a_directory() {
    let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds/tscn/chunks_v22");
    let blob = chunked();
    if std::env::var_os("TRINO_BLESS").is_some() {
        std::fs::write(&seed, &blob).unwrap();
    }
    assert_eq!(std::fs::read(&seed).ok(), Some(blob), "{}", seed.display());
}
