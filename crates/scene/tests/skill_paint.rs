//! The `scene-authoring` skill's painted-mask example (issue #372) is what an
//! agent copies into a scene: it parses.

use std::path::Path;

use trino_scene::Scene;

#[test]
fn the_skills_painted_mask_example_parses() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.agents/skills/scene-authoring/SKILL.md");
    let skill = std::fs::read_to_string(path).unwrap();
    let section = skill.split("## Painted masks").nth(1).expect("the section");
    let example = section
        .split("```ron\n")
        .nth(1)
        .and_then(|block| block.split("\n```").next())
        .expect("its example");
    let scene = format!("(version: 18, name: \"skill\", entities: [\n{example}\n])");
    let scene = Scene::from_ron(&scene).unwrap_or_else(|e| panic!("{e}\n{example}"));
    let entity = &scene.entities[0];
    assert_eq!(entity.auto_masks.len(), 4);
    assert_eq!(entity.paint.as_deref(), Some("paint/town/house-3"));
}
