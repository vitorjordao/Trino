//! Issue #374: `environment.wind` in a scene, its checks, its bake (TSCN v29)
//! and its exported code.

use trino_core::BakedScene;
use trino_core::scene::{TSCN_WIND_VERSION, TscnView};
use trino_core::wind::Wind;
use trino_scene::bake::to_tscn;
use trino_scene::{Library, Scene, WindDef, codegen};

const STILL: &str = r#"(version: 18, name: "yard", environment: (clear: (1, 2, 3)), entities: [
    (name: "post", model: Some((path: "models/crate"))),
])"#;

fn windy(wind: &str) -> String {
    STILL.replace(
        "clear: (1, 2, 3)",
        &format!("clear: (1, 2, 3), wind: Some({wind})"),
    )
}

fn baked(text: &str) -> Vec<u8> {
    let scene = Scene::from_ron(text).expect("scene");
    to_tscn(&scene, &Library::default()).0
}

fn version(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[4], b[5]])
}

#[test]
fn a_wind_is_a_v29_blob_and_without_one_nothing_changes() {
    let still = baked(STILL);
    assert!(version(&still) < TSCN_WIND_VERSION);
    assert_eq!(TscnView::parse(&still).map(|_| ()), Ok(()));
    let blown = baked(&windy(
        "(direction: (0.0, -2.0), strength: 0.5, gust: 0.25)",
    ));
    assert_eq!(version(&blown), TSCN_WIND_VERSION);
    assert_eq!(TSCN_WIND_VERSION, 29);
    let parsed = BakedScene::parse(blown.leak()).expect("TSCN");
    assert_eq!(parsed.node_count(), 1);
    let wind = parsed.wind().expect("wind");
    assert_eq!(
        wind,
        Wind {
            direction: trino_core::Vec2::new(0.0, -1.0),
            strength: 0.5,
            gust: 0.25,
            ..Wind::BREEZE
        }
    );
    assert_eq!(BakedScene::parse(still.leak()).unwrap().wind(), None);
}

#[test]
fn a_v29_blob_keeps_the_suns_cascades() {
    let both = baked(&windy("()").replace(
        "clear: (1, 2, 3)",
        "clear: (1, 2, 3), shadows: Some((cascades: 3))",
    ));
    assert_eq!(version(&both), TSCN_WIND_VERSION);
    let parsed = BakedScene::parse(both.leak()).expect("TSCN");
    assert_eq!(parsed.wind(), Some(Wind::BREEZE));
    assert_eq!(parsed.shadows().expect("shadows").cascades, 3);
}

#[test]
fn a_wind_round_trips_and_says_what_is_wrong() {
    let scene = Scene::from_ron(&windy("()")).unwrap();
    assert_eq!(scene.environment.wind, Some(WindDef::default()));
    assert_eq!(scene.environment.core_wind(), Some(Wind::BREEZE));
    assert!(WindDef::default().problems().is_empty());
    assert_eq!(Scene::from_ron(&scene.to_ron()).unwrap(), scene);
    let plain = Scene::from_ron(STILL).unwrap();
    assert!(!plain.to_ron().contains("wind"));
    let bad = WindDef {
        direction: (0.0, 0.0),
        strength: 9.0,
        gust: -1.0,
    };
    let said = bad.problems().join("\n");
    for field in ["direction", "strength 9", "gust -1"] {
        assert!(said.contains(field), "{said}");
    }
    // Held to its range where it is used.
    let held = bad.core();
    assert_eq!((held.strength, held.gust), (Wind::MAX_STRENGTH, 0.0));
}

#[test]
fn exported_code_has_the_wind_only_when_there_is_one() {
    let lib = Library::default();
    let code = |text: &str| codegen::to_rust(&Scene::from_ron(text).unwrap(), &lib).0;
    assert!(!code(STILL).contains("WIND"));
    let blown = code(&windy("(strength: 0.5)"));
    assert!(
        blown.contains("pub const WIND: Option<trino_core::wind::Wind>"),
        "{blown}"
    );
    assert!(blown.contains("strength: 0.5"));
}
