//! A material's `liquid` (issue #259, ADR 0073): RON, `scene check`'s words,
//! what each platform's scene stores, and what reaches the renderer.

use trino_core::scene::{TSCN_BASE_VERSION, TSCN_LIQUID_VERSION, draw_nodes};
use trino_core::{
    BakedScene, Color, LayersId, Liquid, LiquidPlane, LiquidWave, Mat34, Material, ModelId,
    ModelParams, Renderer, SpriteId, Transform3, Vec2, Vec3,
};
use trino_scene::{
    Entity, Library, LiquidDef, LiquidPlaneDef, LiquidWaveDef, MaterialDef, ModelComponent, Scene,
    Target, bake, codegen, resolve, resolve_for,
};

fn slime() -> LiquidDef {
    LiquidDef {
        mask: "sprites/cells".into(),
        plane: LiquidPlaneDef::Ground,
        painted: true,
        deep: [0, 40, 0],
        mid: [20, 100, 20],
        light: [120, 200, 60],
        glow: 0.25,
        tear: (0.31, 0.17),
        waves: [
            LiquidWaveDef {
                direction: 0.05,
                crests: 0.4,
                turns: 0.3,
                height: 0.03,
            },
            LiquidWaveDef {
                direction: 0.3,
                crests: 0.7,
                turns: 0.45,
                height: 0.01,
            },
        ],
        ..LiquidDef::default()
    }
}

fn lib() -> Library {
    let mut lib = Library::default();
    let slime = MaterialDef {
        tint: [255, 255, 255, 200],
        gloss: 90,
        liquid: Some(Box::new(slime())),
        ..MaterialDef::default()
    };
    lib.materials.insert("materials/slime".into(), slime);
    lib
}

/// A marker, a pool under the slime, a rock.
fn scene() -> Scene {
    let mut s = Scene::new("s");
    s.entities.push(Entity::new("marker"));
    let mut pool = ModelComponent::new("models/pool");
    pool.material = Some("materials/slime".into());
    s.entities.push(Entity::new("pool").with_model(pool));
    s.entities
        .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
    s
}

fn baked(target: Target) -> (BakedScene, u16) {
    let (blob, warnings) = bake::to_tscn_for(&scene(), &lib(), target);
    assert!(warnings.is_empty(), "{warnings:?}");
    let version = u16::from_le_bytes([blob[4], blob[5]]);
    let b = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    b.validate_surfaces().unwrap();
    (b, version)
}

#[test]
fn a_file_says_only_what_it_changes() {
    let m = MaterialDef::from_ron(
        "(version: 1, liquid: Some((mask: \"sprites/cells\", speed: 0.5, mid_cut: (0.3, 0.0))))",
    )
    .unwrap();
    let l = m.liquid.as_ref().unwrap().core();
    assert_eq!(l.mask, SpriteId::from_path("sprites/cells"));
    assert_eq!((l.speed, l.cuts[0].at, l.cuts[0].width), (0.5, 0.3, 0.0));
    let rest = Liquid {
        mask: l.mask,
        speed: l.speed,
        cuts: [l.cuts[0], Liquid::DEFAULT.cuts[1]],
        ..Liquid::DEFAULT
    };
    assert_eq!(l, rest);
    assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
    // Each wave says what it changes too.
    let m = MaterialDef::from_ron(
        "(version: 1, liquid: Some((waves: [(height: 0.05), \
         (direction: 0.25, crests: 0.3, turns: 0.2, height: 0.02)])))",
    )
    .unwrap();
    let [a, b] = m.liquid.as_ref().unwrap().core().waves;
    let first = Liquid::DEFAULT.waves[0];
    assert_eq!(
        a,
        LiquidWave {
            height: 0.05,
            ..first
        }
    );
    assert_eq!((b.direction, b.crests), (0.25, 0.3));
    assert_eq!((b.turns, b.height), (0.2, 0.02));
    assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
    // A material without one keeps its text; a misspelt field is an error.
    assert!(!MaterialDef::default().to_ron().contains("liquid"));
    let e = MaterialDef::from_ron("(version: 1, liquid: Some((sped: 1.0)))").unwrap_err();
    assert!(e.contains("sped"), "{e}");
}

/// Each number set apart, by its place in the file, reaches the core's.
#[test]
fn every_field_reaches_the_core() {
    let base = LiquidDef::default();
    assert_eq!(base.core(), Liquid::DEFAULT);
    let count = base.clone().values().len();
    assert_eq!(count, 83, "a new number needs its line in `values`");
    let mut seen = std::collections::HashSet::new();
    for i in 0..count {
        let mut l = base.clone();
        let mut values = l.values();
        *values[i].1 += 0.5;
        let name = values[i].0.clone();
        drop(values);
        let packed = l.core().pack();
        assert_ne!(packed, Liquid::DEFAULT.pack(), "{name} changes nothing");
        assert!(seen.insert(packed), "{name} is another field's");
    }
    let l = slime().core();
    assert_eq!((l.plane, l.painted), (LiquidPlane::Ground, true));
    assert_eq!(
        (l.deep, l.light),
        (Color::rgb(0, 40, 0), Color::rgb(120, 200, 60))
    );
    let colors = LiquidDef {
        streak_color: [1, 2, 3],
        foam_color: [4, 5, 6],
        ..LiquidDef::default()
    }
    .core();
    assert_eq!(colors.streaks.color, Color::rgb(1, 2, 3));
    assert_eq!(colors.foam.color, Color::rgb(4, 5, 6));
}

#[test]
fn scene_check_names_what_is_wrong() {
    let m = |l: LiquidDef| MaterialDef {
        liquid: Some(Box::new(l)),
        ..MaterialDef::default()
    };
    assert!(m(slime()).problems().is_empty());
    let p = m(LiquidDef::default()).problems();
    assert!(
        p.len() == 1 && p[0].contains("mask") && p[0].contains("mean color"),
        "{p:?}"
    );
    let mut odd = slime();
    odd.reads[2].flow.1 = f32::NAN;
    odd.foam_rim = 3.0;
    let p = m(odd).problems();
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(p[0].contains("reads[2].flow.v") && p[1].contains("foam_rim 3"));
    let both = MaterialDef {
        texture: Some("sprites/a".into()),
        water: Some(Default::default()),
        ..m(slime())
    };
    let p = both.problems();
    assert!(p.iter().any(|p| p.contains("water and liquid")), "{p:?}");
    assert!(p.iter().any(|p| p.contains("texture, detail")), "{p:?}");
    let clamped = MaterialDef {
        wrap: trino_scene::WrapDef::Clamp,
        ..m(slime())
    };
    let p = clamped.problems();
    assert!(p.len() == 1 && p[0].contains("wrap"), "{p:?}");
    // A puddle on a floor is a decal, and drawn as one.
    let puddle = MaterialDef {
        decal: true,
        ..m(slime())
    };
    assert!(puddle.problems().is_empty());
}

/// `scene check` speaks where the mix breaks what the vertices say, and only
/// there: the same numbers, asked of the core.
#[test]
fn scene_check_names_sums_that_break_the_border() {
    use trino_core::layers::Texel;
    use trino_core::liquid::LiquidVertex;
    for (body, tear, word) in [
        ((0.5, 0.5), (0.3, 0.3), None),
        ((0.5, 0.5), (0.7, 0.3), None),
        // More than 1, but `tear` leaves it room.
        ((0.6, 0.45), (0.3, 0.3), None),
        ((1.0, 1.0), (0.3, 0.3), Some("body adds up to 2")),
        ((0.5, 0.5), (0.9, 0.35), Some("tear adds up to 1.25")),
    ] {
        let l = LiquidDef {
            body,
            tear,
            ..slime()
        };
        let keep = |cut: f32, texel: f32| {
            let v = LiquidVertex {
                cut,
                ..LiquidVertex::PLAIN
            };
            l.core()
                .mix(&[Texel::new(texel, texel, texel, 1.0); 4], &v)
                .keep
        };
        let breaks = keep(1.0, 0.0) < -1e-4 || keep(0.0, 1.0) > 1e-4;
        assert_eq!(breaks, word.is_some(), "{body:?} {tear:?}");
        let p = l.problems();
        assert_eq!(p.len(), breaks as usize, "{p:?}");
        assert!(p.iter().all(|p| p.contains(word.unwrap())), "{p:?}");
        // Without a border there is nothing to break.
        let whole = LiquidDef {
            painted: false,
            ..l
        };
        assert!(whole.problems().is_empty());
    }
}

#[test]
fn the_pc_and_the_web_store_the_liquid_and_the_consoles_its_color() {
    // (0 + 40 + 120) / 4, (40 + 200 + 200) / 4, (0 + 40 + 60) / 4.
    let mean = Color::rgba(40, 110, 25, 200);
    for target in [Target::Pc, Target::Web] {
        let (b, version) = baked(target);
        assert_eq!(version, TSCN_LIQUID_VERSION);
        let node = b.node(1);
        let l = node.liquid().expect("a liquid");
        assert_eq!(l.liquid, slime().core().quantized());
        assert_eq!(l.tint, Color::rgba(255, 255, 255, 200));
        assert_eq!((node.params.tint, node.params.gloss), (mean, 90));
        assert!(b.node(0).liquid().is_none() && b.node(2).liquid().is_none());
    }
    for target in [
        Target::N64,
        Target::N3ds,
        Target::N64Expanded,
        Target::N3dsNew,
    ] {
        let (b, version) = baked(target);
        assert_eq!(version, TSCN_BASE_VERSION, "{target:?}");
        assert!(b.node(1).surfaces.is_none());
        assert_eq!(b.node(1).params.tint, mean);
        assert!(
            resolve_for(&scene(), &lib(), 0.0, target).items[1]
                .liquid
                .is_none()
        );
    }
}

#[test]
fn exported_code_carries_the_same_block() {
    let (code, warnings) = codegen::to_rust(&scene(), &lib());
    assert!(warnings.is_empty(), "{warnings:?}");
    let block = baked(Target::Pc).0.node(1).surfaces.unwrap();
    assert!(
        code.contains(&format!("surfaces: Some(&{block:?})")),
        "{code}"
    );
    let (code, _) = codegen::to_rust_for(&scene(), &lib(), Target::N64);
    assert!(!code.contains("a liquid"));
}

/// A target that keeps what it is given; it draws liquids or doesn't.
struct Log {
    liquids: Option<Vec<Liquid>>,
    draws: Vec<(ModelId, ModelParams)>,
}

impl Renderer for Log {
    fn caps(&self) -> &trino_core::Caps {
        &trino_core::Caps::PC
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(&mut self, m: ModelId, _: &Transform3, _: Material, p: &ModelParams) {
        self.draws.push((m, *p));
    }
    fn end_frame(&mut self) {}
    fn liquid(&mut self, l: &Liquid) -> LayersId {
        let Some(table) = &mut self.liquids else {
            return LayersId::NONE;
        };
        table.push(*l);
        LayersId::of_liquid(table.len() - 1)
    }
}

/// The scene drawn from its blob and from its file.
fn drawn(liquids: bool) -> [Log; 2] {
    let log = || Log {
        liquids: liquids.then(Vec::new),
        draws: Vec::new(),
    };
    let (mut a, mut b) = (log(), log());
    let nodes: Vec<_> = baked(Target::Pc).0.nodes().collect();
    draw_nodes(&mut a, &nodes, &Mat34::IDENTITY, 0.0, Vec3::ZERO);
    for item in &resolve(&scene(), &lib(), 0.0).items {
        if let Some((id, _)) = item.model {
            let access = trino_core::scene::NodeAccess::NONE;
            let params = item.params_for(&access);
            item.draw_with(&mut b, id, &item.matrix, &params, &access);
        }
    }
    [a, b]
}

#[test]
fn a_scene_draws_the_liquid_where_there_is_one_and_its_color_elsewhere() {
    let [a, b] = drawn(true);
    assert_eq!(a.draws, b.draws, "the blob and the file draw the same");
    assert_eq!(a.draws.len(), 2);
    let pool = a.draws[0].1;
    assert_eq!(pool.layers, LayersId::of_liquid(0));
    assert_eq!(pool.tint, Color::rgba(255, 255, 255, 200));
    assert_eq!(pool.gloss, 90);
    assert_eq!(a.liquids.unwrap(), vec![slime().core().quantized()]);
    assert!(a.draws[1].1.layers.is_none(), "the rock is a rock");

    let [a, b] = drawn(false);
    assert_eq!(a.draws, b.draws);
    let pool = a.draws[0].1;
    assert!(pool.layers.is_none());
    assert_eq!(pool.tint, Color::rgba(40, 110, 25, 200));
    // A quarter of (40, 110, 25), rounded.
    assert_eq!(pool.emissive, Color::rgb(10, 28, 6));
}

#[test]
fn only_what_moves_keeps_a_view_drawing() {
    let moves = |target| -> Vec<bool> {
        let r = trino_scene::resolve_for(&scene(), &lib(), 0.0, target);
        r.items.iter().map(|i| i.moves()).collect()
    };
    assert_eq!(moves(Target::Pc), [false, true, false], "the pool alone");
    assert_eq!(moves(Target::N64), [false; 3], "a flat color stands");
}

#[test]
fn a_liquid_on_a_submesh_is_its_color_and_says_so() {
    let mut s = scene();
    s.entities[1].model.as_mut().unwrap().materials = vec!["materials/slime".into(), "".into()];
    let r = resolve(&s, &lib(), 0.0);
    assert!(
        r.warnings.len() == 1 && r.warnings[0].contains("whole model's"),
        "{:?}",
        r.warnings
    );
    assert!(r.items[1].liquid.is_none());
    assert_eq!(r.items[1].surfaces[0].tint, Color::rgba(40, 110, 25, 200));

    // The model's own material is lost to the list as well, whatever is in it.
    for list in [vec!["".into()], vec!["".into(), "materials/rock".into()]] {
        s.entities[1].model.as_mut().unwrap().materials = list;
        let mut lib = lib();
        lib.materials
            .insert("materials/rock".into(), MaterialDef::default());
        let r = resolve(&s, &lib, 0.0);
        assert!(
            r.warnings.len() == 1
                && r.warnings[0].contains("materials/slime")
                && r.warnings[0].contains("whole model's"),
            "{:?}",
            r.warnings
        );
        assert!(r.items[1].liquid.is_none());
    }
}

/// `TRINO_WRITE_SEED=<dir>` writes the fuzz seed `tscn` starts from for v15:
/// `fuzz/seeds/tscn/liquid_v15`.
#[test]
fn the_fuzz_seed_is_a_v15_scene() {
    let blob = bake::to_tscn(&scene(), &lib()).0;
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::Path::new(&dir).join("liquid_v15"), &blob).unwrap();
        return;
    }
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fuzz/seeds/tscn/liquid_v15"
    );
    assert!(std::fs::read(seed).unwrap() == blob, "{seed} is stale");
}
