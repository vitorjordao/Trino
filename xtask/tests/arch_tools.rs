//! The building helpers (issue #371, ADR 0127): every one has an example in the skill, and
//! in a real Blender `arch-smoke` passes with the same bytes twice.

use std::path::Path;
use std::process::Command;

fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn every_building_helper_has_an_example_in_the_skill() {
    let tools = read("tools/blender/arch_tools.py");
    let public: Vec<&str> = tools
        .lines()
        .filter_map(|l| l.strip_prefix("def ")?.split('(').next())
        .filter(|name| !name.starts_with('_'))
        .collect();
    assert!(public.len() >= 11, "{public:?}");
    // `arch-smoke` runs these blocks as written (its `skill_examples` gate).
    let skill = read(".agents/skills/blender-asset/references/buildings.md");
    let code: String = skill
        .split("```python\n")
        .skip(1)
        .filter_map(|b| b.split("\n```").next())
        .collect::<Vec<_>>()
        .join("\n");
    for name in public.into_iter().chain(["part_sheet"]) {
        assert!(
            code.contains(&format!("{name}(")),
            "no example of `{name}` in references/buildings.md"
        );
    }
}

#[test]
#[ignore = "needs Blender"]
fn arch_smoke_passes_with_the_same_bytes_twice() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["blender", "arch-smoke", "--json"])
        .output()
        .expect("running xtask");
    let text = String::from_utf8_lossy(&out.stdout);
    let report: serde_json::Value = serde_json::from_str(text.trim())
        .unwrap_or_else(|e| panic!("{e}: {text}\n{}", String::from_utf8_lossy(&out.stderr)));
    assert!(report["skipped"].is_null(), "Blender is needed: {report}");
    assert_eq!(report["ok"], true, "{report}");
    assert!(out.status.success());
    let same: Vec<&str> = report["same_bytes"]
        .as_array()
        .expect("a list of files")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for file in ["house.glb", "house_n64.glb", "examples/panel_n.png"] {
        assert!(same.contains(&file), "{file} is not in {same:?}");
    }
}
