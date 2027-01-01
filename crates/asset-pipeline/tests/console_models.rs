//! The models of a console's image and what its scenes are told of them
//! (issue #376, ADR 0132), through the public API: each baked once, a level
//! nothing draws left out, and a level's distance from the console's own mesh.

use std::path::Path;

use trino_asset_pipeline::console_models::{self, ConsoleModels};
use trino_asset_pipeline::model::{ModelSources, bake_model_measured, tmdl_bounds, tmdl_tris};
use trino_asset_pipeline::products::console_scene;
use trino_asset_pipeline::{
    Manifest, Platform, bake_scene_for, platform_model_facts, resolve_source,
};
use trino_core::{BakedScene, asset_id};

fn write(root: &Path, file: &str, text: &str) {
    let at = root.join(file);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

fn ball(segments: u32) -> String {
    format!("(shape: Sphere(radius: 1.0), color: (200, 180, 160, 255), segments: {segments})")
}

/// A ball whose N64 master is a coarser and a smaller one, and a box no level is lighter
/// than, both with levels; and a scene that draws `entities`.
fn project(entities: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "assets/shared/models/ball.prim.ron", &ball(32));
    write(
        root,
        "assets/n64/models/ball.prim.ron",
        &ball(12).replace("1.0", "0.9"),
    );
    let cube = "(shape: Box(size: (1.0, 1.0, 1.0)), color: (200, 180, 160, 255))";
    write(root, "assets/shared/models/cube.prim.ron", cube);
    write(
        root,
        "assets/manifest.toml",
        "version = 1\n\
         [models.ball]\nfile = \"models/ball.prim.ron\"\nlods = { error = [0.05, 0.2] }\n\
         ao = { strength = 0.5, distance = 0.5, rays = 16 }\n\
         [models.cube]\nfile = \"models/cube.prim.ron\"\nlods = { error = [0.01, 0.05] }\n\
         [models.fine]\nfile = \"models/ball.prim.ron\"\nlods = { error = [0.05] }\n\
         platforms = [\"pc\"]\n\
         [scenes.yard]\nfile = \"scenes/yard.scene.ron\"\n",
    );
    let scene = format!("(version: 18, name: \"yard\", entities: [{entities}])");
    write(root, "scenes/yard.scene.ron", &scene);
    dir
}

fn image(dir: &Path, platform: Platform) -> (Manifest, ConsoleModels) {
    let assets = dir.join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let models = console_models::bake(&assets, &manifest, platform).unwrap();
    (manifest, models)
}

#[test]
fn a_level_nothing_draws_is_not_in_the_image() {
    let dir = project("");
    for platform in [Platform::N64, Platform::N3ds] {
        let (manifest, made) = image(dir.path(), platform);
        // (What the manifest asks for, the two boxes' levels among it.)
        assert_eq!(manifest.models.len(), 8);
        let names: Vec<_> = made.models.iter().map(|m| m.logical.as_str()).collect();
        let want = ["ball", "ball.lod1", "ball.lod2", "cube"];
        assert_eq!(names, want.map(|n| format!("models/{n}")), "{platform:?}");
        assert!(made.blobs.keys().eq(names));
        assert_eq!(made.left_out, ["models/cube.lod1", "models/cube.lod2"]);
        // What is there is what the bake of it alone gives.
        for m in &made.models {
            let decl = &manifest.models[m.logical.strip_prefix("models/").unwrap()];
            let assets = dir.path().join("assets");
            let source = resolve_source(&assets, platform, &decl.file).unwrap();
            let opts = decl.options_for(platform, "x");
            let alone = bake_model_measured(&source, &opts).unwrap().0;
            assert!(made.blobs[&m.logical] == alone, "{}", m.logical);
            assert_eq!(m.id, asset_id(&m.logical));
        }
    }
}

#[test]
fn a_scene_naming_an_absent_level_is_refused() {
    let level = |of: &str| {
        format!(
            "(name: \"far\", model: Some((path: \"models/{of}\", \
             lod: [(distance: 20.0, path: Some(\"models/{of}.lod1\"))])))"
        )
    };
    for (of, fine) in [("ball", true), ("cube", false)] {
        let dir = project(&level(of));
        let (manifest, models) = image(dir.path(), Platform::N64);
        let assets = dir.path().join("assets");
        let decl = &manifest.scenes["yard"];
        let made = console_scene(&assets, &manifest, decl, Platform::N64, &models);
        match made {
            Ok(_) => assert!(fine, "{of}"),
            Err(e) => {
                assert!(!fine, "{e}");
                assert!(e.contains("`far` draws `models/cube.lod1`"), "{e}");
            }
        }
    }
}

/// A model the console does not have is no fault of a scene that draws it by
/// `lod: Auto` elsewhere.
#[test]
fn a_model_of_another_platform_stops_no_scene() {
    let dir = project("(name: \"fine\", model: Some((path: \"models/fine\", lod: Auto)))");
    let (manifest, models) = image(dir.path(), Platform::N64);
    assert!(!models.blobs.contains_key("models/fine"));
    let assets = dir.path().join("assets");
    let decl = &manifest.scenes["yard"];
    console_scene(&assets, &manifest, decl, Platform::N64, &models).unwrap();
}

/// The N64's ball is another mesh with other levels: a scene's distances are
/// its own, and the box of a collider is every platform's.
#[test]
fn a_console_measures_its_own_levels() {
    let auto = "(name: \"ball\", model: Some((path: \"models/ball\", lod: Auto)))";
    let dir = project(auto);
    let assets = dir.path().join("assets");
    let (manifest, models) = image(dir.path(), Platform::N64);
    let pc = platform_model_facts(&assets, Platform::Pc);
    let n64 = platform_model_facts(&assets, Platform::N64);
    assert_eq!(n64.bounds["models/ball"], pc.bounds["models/ball"]);
    let own = tmdl_bounds(&models.blobs["models/ball"]).unwrap();
    assert!(own.1[1] < 0.95 && pc.bounds["models/ball"].1[1] > 0.95);
    // The image has no `fine` (a PC model), so no levels of it either.
    assert!(models.facts.lods["models/fine"].is_empty());
    for model in ["models/ball", "models/cube"] {
        assert_eq!(models.facts.lods[model], n64.lods[model], "{model}");
    }
    assert_ne!(n64.lods["models/ball"], pc.lods["models/ball"]);
    for l in &n64.lods["models/ball"] {
        assert_eq!(l.tris, tmdl_tris(&models.blobs[&l.path]), "{}", l.path);
    }
    let starts = |blob: Vec<u8>| -> Vec<f32> {
        let scene = BakedScene::parse(Vec::leak(blob)).unwrap();
        let ball = scene.find("ball").unwrap();
        ball.lod.iter().map(|l| l.distance).collect()
    };
    let decl = &manifest.scenes["yard"];
    let built = console_scene(&assets, &manifest, decl, Platform::N64, &models).unwrap();
    let built = starts(built.tscn.into_iter().next().unwrap().bytes);
    // A metre at one metre covers 1080 / (2 tan 30°) pixels.
    let want = n64.lods["models/ball"].iter().map(|l| l.error * 935.307);
    assert_eq!(built.len(), n64.lods["models/ball"].len());
    for (got, want) in built.iter().zip(want) {
        assert!((got - want).abs() < 1e-3 * want, "{got} for {want}");
    }
    let alone = |p| starts(bake_scene_for(&assets, "scenes/yard.scene.ron", p).unwrap());
    assert_eq!(alone(Platform::N64), built);
    assert_ne!(alone(Platform::Pc), built);
}

/// An entity may name a level for itself, with a collider that fits it: on
/// every platform the same box, the PC's.
#[test]
fn an_entity_drawing_a_level_has_its_box_on_a_console() {
    let named = |of: &str| {
        format!(
            "(name: \"{of}\", model: Some((path: \"models/{of}.lod1\")), \
             collider: Some((shape: Auto))),"
        )
    };
    let dir = project(&(named("ball") + &named("same") + &named("desk")));
    let assets = dir.path().join("assets");
    // One with an N64 master of its own, one without, and one that only the PC
    // bakes: no console's image has it, and its collider is there all the same.
    let same = "file = \"models/same.prim.ron\"\nlods = { error = [0.05] }\n";
    let more = format!("[models.same]\n{same}[models.desk]\n{same}platforms = [\"pc\"]\n");
    let text = std::fs::read_to_string(assets.join("manifest.toml")).unwrap() + &more;
    write(&assets, "manifest.toml", &text);
    write(&assets, "shared/models/same.prim.ron", &ball(32));
    let pc = platform_model_facts(&assets, Platform::Pc);
    for platform in [Platform::N64, Platform::N3ds, Platform::Web] {
        let facts = platform_model_facts(&assets, platform);
        assert_eq!(facts.bounds, pc.bounds, "{platform:?}");
    }
    let solids = |blob: Vec<u8>| -> Vec<_> {
        let scene = BakedScene::parse(Vec::leak(blob)).unwrap();
        let of = |n: trino_core::SceneNode| n.collider.map(|c| c.world_aabb(&n.matrix));
        scene.nodes().filter_map(of).collect()
    };
    let want = solids(bake_scene_for(&assets, "scenes/yard.scene.ron", Platform::Pc).unwrap());
    assert_eq!(want.len(), 3);
    for platform in [Platform::N64, Platform::N3ds] {
        let (manifest, models) = image(dir.path(), platform);
        assert!(!models.blobs.contains_key("models/desk.lod1"));
        let decl = &manifest.scenes["yard"];
        // (A warning would be the error of this bake.)
        let made = console_scene(&assets, &manifest, decl, platform, &models).unwrap();
        let blob = made.tscn.into_iter().next().unwrap().bytes;
        assert_eq!(solids(blob), want, "{platform:?}");
    }
}

/// `model inspect` tells from where each platform draws a level, by its own
/// master.
#[test]
fn a_report_starts_a_level_by_each_platforms_master() {
    let dir = project("");
    let assets = dir.path().join("assets");
    let report = trino_asset_pipeline::lods::report(&assets, "ball").unwrap();
    let pc = platform_model_facts(&assets, Platform::Pc);
    let n64 = platform_model_facts(&assets, Platform::N64);
    let bounds = pc.bounds["models/ball"];
    for l in &report {
        let error = |f: &trino_asset_pipeline::model::ModelFacts| {
            let levels = &f.lods["models/ball"];
            levels.iter().find(|m| m.path == l.path).unwrap().error
        };
        assert_ne!(error(&pc), error(&n64));
        let of = |e| trino_asset_pipeline::lods::starts(e, &bounds);
        let want = [
            of(error(&pc))[0],
            of(error(&pc))[1],
            of(error(&pc))[2],
            of(error(&n64))[3],
        ];
        assert_eq!(l.starts, want, "{}", l.path);
    }
}

/// A model and its levels read the master, and trace its occlusion, once.
#[test]
fn a_model_and_its_levels_read_their_master_once() {
    let dir = project("");
    let assets = dir.path().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let names = ["ball", "ball.lod1", "ball.lod2"];
    let sources = ModelSources::new(&manifest, names);
    let bake = |name: &str| {
        let decl = &manifest.models[name];
        let source = resolve_source(&assets, Platform::Pc, &decl.file).unwrap();
        let opts = decl.options_for(Platform::Pc, name);
        let made = sources.bake(&manifest, name, &source, &opts).unwrap();
        assert!(made == bake_model_measured(&source, &opts).unwrap());
        sources.done(&manifest, name);
    };
    std::thread::scope(|s| {
        names
            .map(|n| s.spawn(move || bake(n)))
            .map(|t| t.join().unwrap())
    });
    assert_eq!(sources.read(), 1);
}

/// What baking a model once, and reading its master once, is worth: the
/// engine's own models, all with levels. Each pair does the old work (the
/// facts again for each scene, each level from the file) and the new.
#[test]
#[ignore = "a measurement: run it alone, with --nocapture"]
fn bake_cost() {
    use std::time::Instant;
    let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let text = std::fs::read_to_string(engine.join("manifest.toml")).unwrap();
    let mut out = String::new();
    for line in text.lines() {
        out += line;
        out.push('\n');
        if line.starts_with("[models.") && line.matches('.').count() == 1 {
            out += "lods = { levels = 3 }\n";
        }
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    for entry in std::fs::read_dir(&engine).unwrap() {
        let from = entry.unwrap().path();
        if from.is_dir() {
            copy(
                &from,
                &dir.path().join("assets").join(from.file_name().unwrap()),
            );
        }
    }
    write(dir.path(), "assets/manifest.toml", &out);
    let assets = dir.path().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    for round in 0..3 {
        let t = Instant::now();
        let made = console_models::bake(&assets, &manifest, Platform::N64).unwrap();
        let once = ms(t);
        let t = Instant::now();
        let facts = platform_model_facts(&assets, Platform::N64);
        let again = ms(t);
        // The same facts either way, but for a model the image does not have.
        for (name, levels) in made.facts.lods.iter().filter(|(_, l)| !l.is_empty()) {
            assert_eq!(Some(levels), facts.lods.get(name), "{name}");
        }
        println!(
            "round {round}: {} models in the N64's image and their facts {once:.0} ms; \
             the facts again, as each scene asked {again:.0} ms",
            made.models.len(),
        );
        for (name, decl) in &manifest.models {
            if decl.ao.is_none() || decl.generated.is_some() {
                continue;
            }
            let names: Vec<_> = (0..=3)
                .map(|n| {
                    if n == 0 {
                        name.clone()
                    } else {
                        format!("{name}.lod{n}")
                    }
                })
                .collect();
            let of = |n: &String| {
                let d = &manifest.models[n];
                let source = resolve_source(&assets, Platform::Pc, &d.file).unwrap();
                (source, d.options_for(Platform::Pc, n))
            };
            let t = Instant::now();
            for n in &names {
                let (source, opts) = of(n);
                bake_model_measured(&source, &opts).unwrap();
            }
            let apart = ms(t);
            let t = Instant::now();
            let sources = ModelSources::new(&manifest, names.iter().map(String::as_str));
            for n in &names {
                let (source, opts) = of(n);
                sources.bake(&manifest, n, &source, &opts).unwrap();
            }
            println!(
                "  {name}: four files read {apart:.1} ms, one {:.1} ms",
                ms(t)
            );
        }
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let at = to.join(path.file_name().unwrap());
        match path.is_dir() {
            true => copy(&path, &at),
            false => drop(std::fs::copy(&path, at).unwrap()),
        }
    }
}
