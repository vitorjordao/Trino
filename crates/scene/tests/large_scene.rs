//! Reading and saving a large level (issue #329): the time a file takes
//! grows with the file, not with its square.

use std::time::{Duration, Instant};

use trino_scene::{Entity, ModelComponent, Scene};

fn level(n: usize) -> Scene {
    let mut s = Scene::new("large");
    for i in 0..n {
        let e = Entity::new(format!("part-{i}")).at([i as f32, 0.5, 0.25]);
        s.entities
            .push(e.with_model(ModelComponent::new("models/crate")));
    }
    s
}

/// The best of three, against what else the machine runs.
fn took(mut f: impl FnMut()) -> Duration {
    let one = |_| {
        let t = Instant::now();
        f();
        t.elapsed()
    };
    (0..3).map(one).min().unwrap()
}

#[test]
fn reading_and_saving_grow_with_the_file() {
    let cost = |n: usize| {
        let mut s = level(n);
        let disk = s.to_ron();
        let read = took(|| assert_eq!(Scene::from_ron(&disk).unwrap().entities.len(), n));
        s.entities[n / 2].transform.pos[0] = -1.0;
        let save = took(|| assert!(s.to_ron_over(&disk).contains("-1.0")));
        (read, save)
    };
    let (small, large) = (cost(400), cost(3_200));
    // Eight times the entities: about eight times the time, 64 by the square.
    for (what, a, b) in [("read", small.0, large.0), ("save", small.1, large.1)] {
        assert!(b < a * 28, "{what}: {a:?} for 400, {b:?} for 3200");
    }
}

/// The version is read from the start of the text when it is there, however
/// the file is laid out, and found where it is when it is not.
#[test]
fn a_version_is_found_wherever_it_is() {
    let ok = |t: &str| Scene::from_ron(t).unwrap_or_else(|e| panic!("{t}: {e}"));
    for text in [
        "(version: 11, name: \"a\")",
        "// a level\n( /* v */ version : 11 , name: \"a\")",
        "Scene(version: 9, name: \"a\")",
        "(name: \"a\", version: 11)",
        "(version: 0xB, name: \"a\")",
    ] {
        assert_eq!(ok(text).version, trino_scene::SCENE_VERSION, "{text}");
        assert_eq!(ok(text).name, "a");
    }
    let err = |t: &str| Scene::from_ron(t).unwrap_err();
    assert!(err("(version: 99, name: \"a\")").contains("newer than this engine"));
    assert!(err("(name: \"a\")").contains("scene parse error"));
    assert!(err("(version: 11, name: \"a\"").contains("scene parse error"));
    assert!(err("(version: 11 11, name: \"a\")").contains("scene parse error"));
}
