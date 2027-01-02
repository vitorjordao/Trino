//! Live reload (`watch` feature): saving a master — or a scene that the
//! manifest bakes — rebakes in the background and reports exactly the
//! handles whose baked bytes changed. A save that breaks the bake is
//! reported and the watcher keeps going.

#![cfg(feature = "watch")]

mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use trino_asset_pipeline::watch::watch;
use trino_asset_pipeline::{Platform, bake_all, load_dir};
use trino_core::asset_id;

/// Next reported batch, or `None` after `timeout`.
fn next(rx: &mpsc::Receiver<Vec<u32>>, timeout: Duration) -> Option<Vec<u32>> {
    rx.recv_timeout(timeout).ok()
}

/// Wait until a batch containing `id` arrives (other batches are skipped:
/// editors may write in several steps).
fn wait_for(rx: &mpsc::Receiver<Vec<u32>>, id: u32) -> Vec<u32> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(batch) = next(rx, deadline - Instant::now())
            && batch.contains(&id)
        {
            return batch;
        }
    }
    panic!("no rebake reported handle {id:#010x} within 20 s");
}

#[test]
fn saving_a_master_or_a_scene_rebakes_only_what_changed() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    write_png(&assets.join("shared/sprites/a.png"), 1, 1, [255, 0, 0, 255]);
    write_png(&assets.join("shared/sprites/b.png"), 1, 1, [0, 0, 255, 255]);
    std::fs::create_dir_all(dir.path().join("scenes")).unwrap();
    let scene = dir.path().join("scenes/level.scene.ron");
    std::fs::write(
        &scene,
        r#"(version: 2, name: "level", entities: [(name: "start")])"#,
    )
    .unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        r#"version = 1
[sprites.a]
file = "sprites/a.png"
[sprites.b]
file = "sprites/b.png"
[scenes.level]
file = "scenes/level.scene.ron"
"#,
    )
    .unwrap();
    bake_all(&assets, Platform::Pc, &out).unwrap();

    let (tx, rx) = mpsc::channel();
    let guard = match watch(assets.clone(), Platform::Pc, out.clone(), move |ids| {
        let _ = tx.send(ids);
    }) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping: file watching unavailable here: {e}");
            return;
        }
    };

    // A master edit: only that sprite's handle, with the new pixels baked.
    let a = asset_id("sprites/a");
    write_png(&assets.join("shared/sprites/a.png"), 1, 1, [0, 255, 0, 255]);
    assert_eq!(wait_for(&rx, a), vec![a]);
    let baked = load_dir(&out, Some(&[a])).unwrap();
    assert_eq!(baked.sprites[0].rgba, [0, 255, 0, 255]);

    // A half-written master fails the rebake; the watcher survives it and
    // picks up the fixed file.
    std::fs::write(assets.join("shared/sprites/b.png"), b"\x89PNG trunc").unwrap();
    // Past the debounce window: the broken save gets a rebake of its own.
    std::thread::sleep(Duration::from_millis(600));
    let b = asset_id("sprites/b");
    write_png(&assets.join("shared/sprites/b.png"), 1, 1, [9, 9, 9, 255]);
    assert_eq!(wait_for(&rx, b), vec![b]);

    // Scenes live next to assets/: the watcher covers them too. Let the
    // sprite saves' trailing events settle first, so the scene edit alone
    // triggers this rebake.
    std::thread::sleep(Duration::from_millis(800));
    std::fs::write(
        &scene,
        r#"(version: 2, name: "level", entities: [(name: "start"), (name: "exit")])"#,
    )
    .unwrap();
    let level = asset_id("scenes/level");
    assert_eq!(wait_for(&rx, level), vec![level]);
    let blob = load_dir(&out, Some(&[level])).unwrap().blobs.remove(0);
    let parsed = trino_core::BakedScene::parse(Box::leak(blob.bytes.into_boxed_slice())).unwrap();
    assert_eq!(parsed.node_count(), 2);
    assert!(parsed.find("exit").is_some());

    // Dropping the guard stops watching: later edits report nothing.
    drop(guard);
    while next(&rx, Duration::from_millis(400)).is_some() {}
    write_png(&assets.join("shared/sprites/a.png"), 1, 1, [1, 1, 1, 255]);
    assert_eq!(next(&rx, Duration::from_secs(1)), None);
}

/// The watcher bakes through the record (issue #224): a save reports its own
/// asset's handle, and bakes nothing else.
#[test]
fn a_save_bakes_and_reports_only_its_own_asset() {
    use trino_asset_pipeline::{BakeMode, bake_recorded};
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    let mut manifest = String::from("version = 1\n");
    for n in ["a", "b", "c"] {
        write_png(
            &assets.join(format!("shared/{n}.png")),
            4,
            4,
            [9, 0, 0, 255],
        );
        manifest.push_str(&format!("[sprites.{n}]\nfile = \"{n}.png\"\n"));
    }
    std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
    let bake = || bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed).unwrap();
    assert_eq!(bake().rebaked.len(), 3);

    let (tx, rx) = mpsc::channel();
    let guard = match watch(assets.clone(), Platform::Pc, out.clone(), move |ids| {
        let _ = tx.send(ids);
    }) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping: file watching unavailable here: {e}");
            return;
        }
    };
    // A baked file no one asks to bake again keeps its time.
    let other = out.join(format!("{:08x}.sprite", asset_id("sprites/c")));
    let before = std::fs::metadata(&other).unwrap().modified().unwrap();
    let b = asset_id("sprites/b");
    write_png(&assets.join("shared/b.png"), 4, 4, [0, 9, 0, 255]);
    assert_eq!(wait_for(&rx, b), vec![b]);
    drop(guard);
    assert_eq!(
        std::fs::metadata(&other).unwrap().modified().unwrap(),
        before
    );
    assert_eq!(bake().rebaked, [""; 0], "the watcher left its record");
}

/// The editor and the game it runs watch one project and bake into one
/// folder: whoever bakes second finds nothing to write, and is told all the
/// same. Before, the running game reloaded or not by who came first.
#[test]
fn two_watchers_of_one_folder_both_hear_of_every_save() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    write_png(&assets.join("shared/a.png"), 4, 4, [9, 0, 0, 255]);
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n[sprites.a]\nfile = \"a.png\"\n",
    )
    .unwrap();
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let start = || {
        let (tx, rx) = mpsc::channel();
        watch(assets.clone(), Platform::Pc, out.clone(), move |ids| {
            let _ = tx.send(ids);
        })
        .map(|g| (g, rx))
    };
    let (Ok(one), Ok(two)) = (start(), start()) else {
        eprintln!("skipping: file watching unavailable here");
        return;
    };
    let a = asset_id("sprites/a");
    for shade in 1..=3 {
        write_png(&assets.join("shared/a.png"), 4, 4, [0, shade, 0, 255]);
        assert_eq!(wait_for(&one.1, a), vec![a]);
        assert_eq!(wait_for(&two.1, a), vec![a]);
        // Settled: nobody is told twice of one save.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(one.1.try_iter().count() + two.1.try_iter().count(), 0);
    }
}

/// What a game that reads its own files is told: every file of the project
/// that changed, by its path from the project's folder, whether the bake
/// reads it, fails on it or knows nothing of it.
#[test]
fn every_changed_file_is_named_from_the_projects_folder() {
    use trino_asset_pipeline::watch::{Changed, watch_project};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let assets = root.join("assets");
    for d in [
        "scenes/world",
        "prefabs",
        "levels",
        "other",
        "paint",
        "kits",
    ] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    write_png(&assets.join("shared/a.png"), 1, 1, [9, 0, 0, 255]);
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n[sprites.a]\nfile = \"a.png\"\n",
    )
    .unwrap();
    let out = root.join("target/out");
    // What every bake of the watcher's writes.
    let stamp = root.join("target/out.trino-stamp");
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let (tx, rx) = mpsc::channel();
    let also = ["levels".into(), "nowhere".into()];
    let guard = watch_project(assets.clone(), Platform::Pc, out, &also, move |c| {
        let _ = tx.send(c);
    });
    let Ok(_guard) = guard else {
        eprintln!("skipping: file watching unavailable here");
        return;
    };
    let told = |file: &str| -> Changed {
        let deadline = Instant::now() + Duration::from_secs(20);
        while let Ok(c) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if c.files.iter().any(|f| f == file) {
                return c;
            }
        }
        panic!("never told of {file}");
    };
    // No manifest entry bakes a scene here: still told.
    std::fs::write(root.join("scenes/world/b.scene.ron"), "(").unwrap();
    assert_eq!(told("scenes/world/b.scene.ron").ids, [0u32; 0]);
    let _ = std::fs::remove_file(&stamp);
    std::fs::write(root.join("levels/one.bin"), [1, 2]).unwrap();
    assert_eq!(told("levels/one.bin").ids, [0u32; 0]);
    assert!(!stamp.exists(), "it is not the bake's to read");
    // What the scenes' products read (issue #381).
    std::fs::write(root.join("paint/a.tpnt"), [1]).unwrap();
    assert_eq!(told("paint/a.tpnt").ids, [0u32; 0]);
    std::fs::write(root.join("kits/a.kit.ron"), "()").unwrap();
    assert_eq!(told("kits/a.kit.ron").ids, [0u32; 0]);
    // A master that no longer decodes fails the bake, and is told.
    std::fs::write(assets.join("shared/a.png"), b"\x89PNG trunc").unwrap();
    assert_eq!(told("assets/shared/a.png").ids, [0u32; 0]);
    write_png(&assets.join("shared/a.png"), 1, 1, [0, 9, 0, 255]);
    let mended = loop {
        let c = told("assets/shared/a.png");
        if !c.ids.is_empty() {
            break c;
        }
    };
    assert_eq!(mended.ids, [asset_id("sprites/a")]);
    assert!(stamp.exists());
    // An editor's half-written copy, and a folder nobody asked about.
    std::fs::write(root.join("levels/.one.bin.swp"), "x").unwrap();
    std::fs::write(root.join("levels/one.bin.tmp"), "x").unwrap();
    std::fs::write(root.join("other/c.txt"), "x").unwrap();
    std::fs::write(root.join("levels/last.bin"), "x").unwrap();
    let last = told("levels/last.bin");
    assert_eq!(last.files, ["levels/last.bin"]);
    std::fs::remove_file(root.join("levels/last.bin")).unwrap();
    told("levels/last.bin");
}

/// The system names a changed file by the path the folder was watched with,
/// or by its real one, as it likes: a project reached through a link, or by a
/// path with `..` in it (Windows: any path that is not the canonical one), is
/// told of the same names, and its scenes are still scenes.
#[test]
fn a_project_reached_by_another_path_names_its_files_the_same() {
    use trino_asset_pipeline::watch::{Changed, watch_project};
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    for d in [
        "scenes",
        "levels",
        "pc",
        "assets/shared",
        "assets/materials",
    ] {
        std::fs::create_dir_all(real.join(d)).unwrap();
    }
    std::fs::write(real.join("assets/manifest.toml"), "version = 1\n").unwrap();
    let mut ways = vec![real.clone(), real.join("pc/..")];
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ways.push(link);
    }
    for (i, root) in ways.iter().enumerate() {
        let out = dir.path().join(format!("out{i}"));
        bake_all(&root.join("assets"), Platform::Pc, &out).unwrap();
        let (tx, rx) = mpsc::channel::<Changed>();
        let also = ["levels".into()];
        let guard = watch_project(root.join("assets"), Platform::Pc, out, &also, move |c| {
            let _ = tx.send(c);
        });
        let Ok(_guard) = guard else {
            eprintln!("skipping: file watching unavailable here");
            return;
        };
        for file in [
            "scenes/a.scene.ron",
            "levels/one.bin",
            "assets/materials/m.mat.ron",
            "assets/shared/b.txt",
        ] {
            std::fs::write(real.join(file), format!("{i}")).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut told = Vec::new();
            while !told.iter().any(|f| f == file) {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(c) => told.extend(c.files),
                    Err(_) => panic!("{}: never told of {file}: {told:?}", root.display()),
                }
            }
        }
    }
}

/// A folder the project names that is a link, out of the project or to
/// another folder in it: its files are told by the name the project gave it.
#[cfg(unix)]
#[test]
fn a_watched_folder_that_is_a_link_keeps_the_name_it_was_given() {
    use trino_asset_pipeline::watch::{Changed, watch_project};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let elsewhere = dir.path().join("elsewhere/kept");
    for d in [
        &root.join("assets"),
        &root.join("pc"),
        &root.join("data/maps"),
        &elsewhere,
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(&elsewhere, root.join("levels")).unwrap();
    std::os::unix::fs::symlink(root.join("data/maps"), root.join("maps")).unwrap();
    std::fs::write(root.join("assets/manifest.toml"), "version = 1\n").unwrap();
    let out = root.join("target/out");
    bake_all(&root.join("assets"), Platform::Pc, &out).unwrap();
    let (tx, rx) = mpsc::channel::<Changed>();
    let also = ["levels".into(), "pc/../maps".into()];
    let guard = watch_project(root.join("assets"), Platform::Pc, out, &also, move |c| {
        let _ = tx.send(c);
    });
    let Ok(_guard) = guard else {
        eprintln!("skipping: file watching unavailable here");
        return;
    };
    // The system can tell late of the manifest written before the watcher,
    // and of one save in two batches. Nothing else is told: never a file by
    // the path the link leads to.
    let mut before = None;
    for (written, named) in [
        (elsewhere.join("one.bin"), "levels/one.bin"),
        (root.join("data/maps/two.bin"), "maps/two.bin"),
    ] {
        std::fs::write(written, "x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut told = Vec::new();
        while !told.iter().any(|f| f == named) {
            let left = deadline.saturating_duration_since(Instant::now());
            let batch = rx.recv_timeout(left);
            let batch = batch.unwrap_or_else(|_| panic!("never told of {named}: {told:?}"));
            told.extend(batch.files);
            let expected = |f: &str| f == named || f == "assets/manifest.toml" || before == Some(f);
            assert!(told.iter().all(|f| expected(f)), "{named}: {told:?}");
        }
        before = Some(named);
    }
}

/// A level the manifest has in a folder of the game's own (issue #337): a save
/// of one of its parts there bakes it, one that is listed only now too, and
/// a scene beside them that is in no level bakes nothing.
#[test]
fn a_part_saved_in_a_folder_of_the_games_own_bakes_its_level() {
    use trino_asset_pipeline::watch::{Changed, watch_project};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let level = |parts: &str| {
        let text = format!("(version: 17, name: \"bay\", parts: [{parts}], entities: [])");
        std::fs::write(root.join("levels/bay.scene.ron"), text).unwrap();
    };
    let scene = |file: &str, entity: &str| {
        let text = format!("(version: 11, name: \"s\", entities: [(name: \"{entity}\")])");
        std::fs::write(root.join(file), text).unwrap();
    };
    for d in ["assets", "levels/bay"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let manifest = "version = 1\n[scenes.bay]\nfile = \"levels/bay.scene.ron\"\n";
    std::fs::write(root.join("assets/manifest.toml"), manifest).unwrap();
    level("\"bay/north\"");
    for name in ["north", "south"] {
        scene(&format!("levels/bay/{name}.scene.ron"), "one");
    }
    let out = root.join("target/out");
    let stamp = root.join("target/out.trino-stamp");
    bake_all(&root.join("assets"), Platform::Pc, &out).unwrap();
    let (tx, rx) = mpsc::channel::<Changed>();
    let also = ["levels".into()];
    let guard = watch_project(root.join("assets"), Platform::Pc, out, &also, move |c| {
        let _ = tx.send(c);
    });
    let Ok(_guard) = guard else {
        eprintln!("skipping: file watching unavailable here");
        return;
    };
    // The handles baked and the files named until it was told of `file`, and
    // with `bakes` until something was baked: the system can tell of one save
    // in two batches, and the first may read half a file.
    let told = |file: &str, bakes: bool| -> (Vec<u32>, Vec<String>) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let (mut ids, mut files) = (Vec::new(), Vec::new());
        while let Ok(c) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            ids.extend(c.ids);
            files.extend(c.files);
            if files.iter().any(|f| f == file) && !(bakes && ids.is_empty()) {
                return (ids, files);
            }
        }
        panic!("waited for {file}, was told of {files:?} and baked {ids:?}");
    };
    let bay = asset_id("scenes/bay");
    scene("levels/bay/north.scene.ron", "two");
    assert_eq!(told("levels/bay/north.scene.ron", true).0, [bay]);
    // A second batch for the save before bakes the level once more, rightly:
    // only when this file alone was named does the stamp say what it did.
    let alone = (0..20).any(|n| {
        let _ = std::fs::remove_file(&stamp);
        scene("levels/bay/south.scene.ron", &format!("two-{n}"));
        let (ids, files) = told("levels/bay/south.scene.ron", false);
        assert_eq!(ids, [0u32; 0]);
        let alone = files.iter().all(|f| f == "levels/bay/south.scene.ron");
        assert!(!alone || !stamp.exists(), "it is in no level");
        alone
    });
    assert!(alone, "another file was named every time");
    level("\"bay/north\", \"bay/south\"");
    assert_eq!(told("levels/bay.scene.ron", true).0, [bay]);
    scene("levels/bay/south.scene.ron", "three");
    assert_eq!(told("levels/bay/south.scene.ron", true).0, [bay]);
}

/// `paint/` comes with a project's first stroke, `kits/` with its first kit:
/// made after the watcher started, they are followed all the same (issue
/// #381).
#[test]
fn a_folder_made_after_the_start_is_watched() {
    use trino_asset_pipeline::watch::{Changed, watch_project};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let assets = root.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("manifest.toml"), "version = 1\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let guard = watch_project(
        assets,
        Platform::Pc,
        root.join("target/out"),
        &[],
        move |c: Changed| {
            let _ = tx.send(c);
        },
    );
    let Ok(_guard) = guard else {
        eprintln!("skipping: file watching unavailable here");
        return;
    };
    std::fs::create_dir_all(root.join("paint")).unwrap();
    std::fs::write(root.join("beside.txt"), "not the bake's").unwrap();
    // The folder's watch is added after its event.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut told = false;
    let mut said: Vec<String> = Vec::new();
    while !told && Instant::now() < deadline {
        std::fs::write(root.join("paint/a.tpnt"), [1]).unwrap();
        while let Ok(c) = rx.recv_timeout(Duration::from_millis(500)) {
            told |= c.files.iter().any(|f| f == "paint/a.tpnt");
            said.extend(c.files);
            if told {
                break;
            }
        }
    }
    assert!(told, "never told of paint/a.tpnt: {said:?}");
    assert!(!said.iter().any(|f| f == "beside.txt"), "{said:?}");
}

/// A watch that ends takes its rebake with it: what was being baked is
/// finished and recorded, nothing else is begun (the editor closing a project
/// left a whole bake running, and a test's removed folder came back). Nor is a
/// scene written, with products to make (a wall with a mark) or without.
#[test]
fn a_watch_that_ends_stops_its_rebake() {
    use trino_asset_pipeline::{BakeMode, bake_recorded};
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let out = dir.path().join("out");
    let write = |file: &str, text: &str| {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "assets/shared/wall.prim.ron",
        "(version: 1, shape: Box(size: (4.0, 3.0, 0.2)))",
    );
    write("assets/materials/mark.material.ron", "(version: 1)");
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 0.1), \
        rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
        decal: Some((material: \"materials/mark\", size: (0.5, 0.5, 0.6)))),";
    // The scenes, with the wall at `x`.
    let scenes = |x: f32| {
        let wall = format!(
            "transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/wall\"))),"
        );
        // (`plain` has nothing static: no product unit to stop at.)
        for (name, fixed, more) in [("plain", "", ""), ("marked", "static: true, ", mark)] {
            let wall = format!("(name: \"wall\", {fixed}{wall}");
            write(
                &format!("scenes/{name}.scene.ron"),
                &format!("(version: 18, name: \"{name}\", entities: [{wall}{more}])"),
            );
        }
    };
    let mut manifest = String::from(
        "version = 1\n[models.wall]\nfile = \"wall.prim.ron\"\n\
         [scenes.plain]\nfile = \"scenes/plain.scene.ron\"\n\
         [scenes.marked]\nfile = \"scenes/marked.scene.ron\"\n",
    );
    // The model and the scenes are baked first: a stopped bake could not
    // write a scene whose model it never made.
    scenes(0.0);
    write("assets/manifest.toml", &manifest);
    bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed).unwrap();
    // More than every worker can have in hand at once.
    let count = 4 * std::thread::available_parallelism().map_or(4, |n| n.get());
    for i in 0..count {
        write_noise(&assets.join(format!("shared/sprites/{i}.png")), i as u32);
        manifest += &format!("[sprites.s{i}]\nfile = \"sprites/{i}.png\"\n");
    }
    let (tx, rx) = mpsc::channel();
    let guard = match watch(assets.clone(), Platform::Pc, out.clone(), move |ids| {
        let _ = tx.send(ids);
    }) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping: file watching unavailable here: {e}");
            return;
        }
    };
    scenes(0.1);
    std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
    let baked = || {
        let files = std::fs::read_dir(&out).unwrap().flatten();
        let names = files.map(|f| f.file_name().to_string_lossy().into_owned());
        names.filter(|n| n.ends_with(".sprite")).count()
    };
    let start = Instant::now();
    while baked() == 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "no rebake began");
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(guard);
    // This one takes its turn after the stopped bake has let the folder go.
    let rest = bake_recorded(&assets, Platform::Pc, &out, 2, BakeMode::Changed).unwrap();
    let left = rest.rebaked.iter().filter(|u| u.starts_with("sprites/"));
    let left = left.count();
    assert!(
        left > 0 && left < count,
        "{left} of {count} were left to bake"
    );
    let sprites = rest.entries.iter().filter(|e| e.kind == "sprite");
    assert_eq!(sprites.count(), count);
    assert_eq!(rx.try_recv().ok(), None, "a stopped rebake reports nothing");
    // The stopped bake wrote no scene: this one did, as a clean bake does.
    let scenes: Vec<_> = rest.entries.iter().filter(|e| e.format == "TSCN").collect();
    assert_eq!(scenes.len(), 2);
    for e in &scenes {
        assert!(e.changed, "the stopped bake wrote `{}`", e.logical);
    }
    let clean = dir.path().join("clean");
    let whole = bake_recorded(&assets, Platform::Pc, &clean, 2, BakeMode::Changed).unwrap();
    let products: Vec<_> = (whole.entries.iter())
        .filter(|e| e.logical.starts_with("scenes/"))
        .collect();
    assert!(products.len() > 2, "the mark made no product");
    for e in products {
        let read = |from: &std::path::Path| std::fs::read(from.join(&e.file)).unwrap();
        assert_eq!(read(&out), read(&clean), "{}", e.logical);
    }
}

/// A 128 x 128 picture with no order in it: its formats take their time.
fn write_noise(path: &std::path::Path, seed: u32) {
    write_png_with(path, 128, 128, |x, y| {
        let n = (seed << 14 | y << 7 | x).wrapping_mul(0x9E37_79B9);
        let n = (n ^ n >> 15).wrapping_mul(0x85EB_CA51);
        let [r, g, b, _] = (n ^ n >> 13).to_le_bytes();
        [r, g, b, 255]
    });
}
