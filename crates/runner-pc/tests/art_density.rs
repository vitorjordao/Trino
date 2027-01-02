//! The target `TRINO_VIEW=density` holds surfaces to in a game's window: the
//! project's `[art]` for the PC, read after its bake (issue #363).

use trino_core::DebugView;
use trino_platform_pc::{PcRenderer, SimProfile};

#[test]
fn a_games_renderer_takes_the_projects_target() {
    let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
        assert!(
            std::env::var("TRINO_REQUIRE_GPU").is_err(),
            "TRINO_REQUIRE_GPU set but there is no GPU"
        );
        eprintln!("skipping GPU test: no GPU");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let default = r.debug_view_spread(DebugView::Density);
    assert_eq!(default, trino_core::debug_view::DEFAULT_DENSITY);
    let write = |art: &str| {
        std::fs::write(
            dir.path().join("manifest.toml"),
            format!("version = 1\n{art}"),
        )
        .unwrap()
    };
    write("");
    trino_runner_pc::art_density(dir.path(), &mut r);
    assert_eq!(r.debug_view_spread(DebugView::Density), default);
    write("[art]\ntexel_density = { pc = 300, n64 = 32 }\ntolerance = 0.1\n");
    trino_runner_pc::art_density(dir.path(), &mut r);
    assert_eq!(r.debug_view_spread(DebugView::Density), (300.0, 0.1));
    // `TRINO_VIEW=density` asks before the project's target is read, and says
    // the one it draws against.
    r.ask_view("density");
    write("[art]\ntexel_density = { pc = 200 }\n");
    trino_runner_pc::art_density(dir.path(), &mut r);
    let said = r.take_view_notice().expect("a line for the log");
    assert!(said.contains("target 200 px/m ±25 %"), "{said}");
    assert_eq!(r.take_view_notice(), None, "once");
    // What was asked goes before the project's.
    r.set_debug_view_density(64.0, 0.25);
    assert_eq!(r.debug_view_spread(DebugView::Density), (64.0, 0.25));
}
