//! The pause menu against its golden, `tests/golden/pc/pause.png`: the
//! game runs with no window, on its own clock, so the frame is always the
//! same one. `TRINO_BLESS=1 cargo test -p {{name}}-pc` writes the golden
//! again after a change that is meant: look at it, then commit it.

use trino_runner_pc::golden::{Goldens, headless_or_skip};
use trino_runner_pc::headless::{AssetSource, Button, HeadlessConfig, InputState, PlayersInput, SimProfile};

#[test]
fn the_pause_menu_matches_its_golden() {
    let root = trino_runner_pc::project_root!();
    let config = HeadlessConfig::new("{{name}}", SimProfile::N64).assets(AssetSource::bake(
        root.join("assets"),
        root.join("target/golden/assets"),
    ));
    // A machine without a GPU skips it; TRINO_REQUIRE_GPU=1 fails instead.
    let Some(mut run) = headless_or_skip(config, {{game_new}}) else {
        return;
    };
    // snippet: game-golden
    // A on the title's Play, Start in the game: each held for a frame.
    for button in [None, Some(Button::A), None, Some(Button::Start), None] {
        let mut pad = InputState::IDLE;
        if let Some(button) = button {
            pad.set(button, true);
        }
        run.step(&PlayersInput::single(pad));
    }
    Goldens::new(&root, "pc")
        .check("pause", &run.frame())
        .unwrap();
    // snippet: end
}
