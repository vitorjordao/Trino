//! Story files as a project's bake sees them (issue #380).

use std::path::PathBuf;

use trino_asset_pipeline::{Manifest, Platform, story};

#[test]
fn two_stories_of_one_name_are_refused_and_one_bakes_past_a_broken_one() {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects/story-names");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("stories")).unwrap();
    std::fs::create_dir_all(root.join("assets/shared")).unwrap();
    std::fs::write(
        root.join("assets/manifest.toml"),
        "version = 1\n[sprites.a]\nfile = \"a.png\"\n",
    )
    .unwrap();
    let file = std::fs::File::create(root.join("assets/shared/a.png")).unwrap();
    let mut png = png::Encoder::new(file, 4, 4);
    png.set_color(png::ColorType::Rgba);
    png.write_header()
        .unwrap()
        .write_image_data(&[255; 64])
        .unwrap();
    let story = |name: &str| {
        format!(
            "(name: \"{name}\", panels: [(layers: [(image: \"sprites/a\", depth: 1.0)], \
             hold: Input)])"
        )
    };
    std::fs::write(root.join("stories/a.story.ron"), story("same")).unwrap();
    std::fs::write(root.join("stories/b.story.ron"), story("same")).unwrap();
    let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let error = story::bake(&root, &manifest, Platform::Pc).unwrap_err();
    assert!(error.contains("already named same"), "{error}");
    let a = root.join("stories/a.story.ron");
    let checked = story::check(&root, &manifest, &a, &[Platform::Pc]);
    let said: Vec<_> = checked.issues.iter().map(|i| &i.message).collect();
    assert!(
        said.iter()
            .any(|m| *m == "stories/b.story.ron is also named same"),
        "{said:?}"
    );

    std::fs::write(root.join("stories/b.story.ron"), "(panels: 3)").unwrap();
    assert!(story::bake(&root, &manifest, Platform::Pc).is_err());
    let one = story::bake_one(
        &root,
        &manifest,
        Platform::Pc,
        &root.join("stories/a.story.ron"),
    )
    .unwrap();
    assert_eq!(one.0, "stories/same");
}
