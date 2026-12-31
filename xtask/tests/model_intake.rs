//! `cargo xtask model intake` (issue #403) through the real binary: files with
//! one known defect each get the right verdict and its reason, and nothing on
//! disk changes.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

type P3 = [f32; 3];

/// Loose triangles; the writer gives each its own corners and flat normal, as
/// an exporter does at hard edges, so only the weld can tell they touch.
#[derive(Clone, Default)]
struct Soup(Vec<[P3; 3]>);

const AROUND: usize = 48;
const DOWN: usize = 32;

/// A point of the sphere 1 m across standing on the origin.
fn on_sphere(i: usize, j: usize) -> P3 {
    // The poles and the seam come out of the same numbers on both sides.
    if j == 0 {
        return [0.0, 1.0, 0.0];
    }
    if j == DOWN {
        return [0.0, 0.0, 0.0];
    }
    let (a, b) = (
        TAU * (i % AROUND) as f32 / AROUND as f32,
        PI * j as f32 / DOWN as f32,
    );
    [
        0.5 * b.sin() * a.cos(),
        0.5 + 0.5 * b.cos(),
        0.5 * b.sin() * a.sin(),
    ]
}

/// The sphere's rings `from..to`, faces out.
fn sphere(from: usize, to: usize) -> Soup {
    let mut out = Vec::new();
    for j in from..to {
        for i in 0..AROUND {
            let (a, b) = (on_sphere(i, j), on_sphere(i + 1, j));
            let (c, d) = (on_sphere(i, j + 1), on_sphere(i + 1, j + 1));
            if j > 0 {
                out.push([a, b, d]);
            }
            if j + 1 < DOWN {
                out.push([a, d, c]);
            }
        }
    }
    Soup(out)
}

impl Soup {
    fn map(mut self, f: impl Fn(P3) -> P3) -> Soup {
        for p in self.0.iter_mut().flatten() {
            *p = f(*p);
        }
        self
    }

    fn and(mut self, other: Soup) -> Soup {
        self.0.extend(other.0);
        self
    }
}

/// How a file's skin follows its two joints.
#[derive(Clone, Copy)]
enum Skin {
    /// Each triangle one joint.
    Parts,
    /// Every vertex both.
    Blend,
}

fn write(path: &Path, soup: &Soup, skin: Option<Skin>) {
    let n = soup.0.len() * 3;
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut push = |bytes: Vec<u8>, kind: &str, component: u32, count: usize, extra: Value| {
        views.push(json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len() }));
        let mut a = json!({ "bufferView": views.len() - 1, "componentType": component,
                            "count": count, "type": kind });
        if let (Some(a), Some(e)) = (a.as_object_mut(), extra.as_object()) {
            a.extend(e.clone());
        }
        accessors.push(a);
        bin.extend(bytes);
    };
    let floats = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();

    let corners: Vec<P3> = soup.0.iter().flatten().copied().collect();
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &corners {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let flat: Vec<f32> = corners.iter().flatten().copied().collect();
    push(
        floats(&flat),
        "VEC3",
        5126,
        n,
        json!({ "min": lo, "max": hi }),
    );
    let mut normals = Vec::new();
    for [a, b, c] in &soup.0 {
        let (u, v) = (
            [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
            [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
        );
        let m = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let l = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt().max(1e-12);
        for _ in 0..3 {
            normals.extend(m.map(|x| x / l));
        }
    }
    push(floats(&normals), "VEC3", 5126, n, json!({}));
    let mut attributes = json!({ "POSITION": 0, "NORMAL": 1 });
    let mut nodes = vec![json!({ "mesh": 0, "name": "thing" })];
    let mut doc = json!({ "asset": { "version": "2.0", "generator": "trino test" }, "scene": 0 });
    let mut roots = vec![0];
    if let Some(skin) = skin {
        let joints: Vec<u8> = (0..n).flat_map(|_| [0, 1, 0, 0]).collect();
        push(joints, "VEC4", 5121, n, json!({}));
        let weights: Vec<f32> = (0..n)
            .flat_map(|v| match skin {
                Skin::Blend => [0.5, 0.5, 0.0, 0.0],
                Skin::Parts if v < n / 2 => [1.0, 0.0, 0.0, 0.0],
                Skin::Parts => [0.0, 1.0, 0.0, 0.0],
            })
            .collect();
        push(floats(&weights), "VEC4", 5126, n, json!({}));
        attributes["JOINTS_0"] = json!(2);
        attributes["WEIGHTS_0"] = json!(3);
        nodes[0]["skin"] = json!(0);
        nodes.push(json!({ "name": "hips", "children": [2] }));
        nodes.push(json!({ "name": "head", "translation": [0.0, 0.5, 0.0] }));
        roots.push(1);
        doc["skins"] = json!([{ "joints": [1, 2] }]);
    }
    doc["scenes"] = json!([{ "nodes": roots }]);
    doc["nodes"] = json!(nodes);
    doc["meshes"] = json!([{ "primitives": [{ "attributes": attributes }] }]);
    doc["accessors"] = json!(accessors);
    doc["bufferViews"] = json!(views);
    doc["buffers"] = json!([{ "byteLength": bin.len() }]);

    let mut text = serde_json::to_vec(&doc).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut glb = b"glTF".to_vec();
    for v in [2, 28 + text.len() + bin.len(), text.len()] {
        glb.extend((v as u32).to_le_bytes());
    }
    glb.extend(b"JSON");
    glb.extend(text);
    glb.extend((bin.len() as u32).to_le_bytes());
    glb.extend(b"BIN\0");
    glb.extend(bin);
    std::fs::write(path, glb).unwrap();
}

struct Bench(tempfile::TempDir);

impl Bench {
    fn new() -> Bench {
        Bench(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap())
    }

    fn file(&self, name: &str, soup: &Soup, skin: Option<Skin>) -> PathBuf {
        let path = self.0.path().join(name);
        write(&path, soup, skin);
        path
    }

    fn run(&self, path: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["model", "intake"])
            .arg(path)
            .args(args)
            .current_dir(self.0.path())
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask")
    }

    fn ask(&self, path: &Path, args: &[&str]) -> Value {
        let o = self.run(path, &[args, &["--json"]].concat());
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
    }
}

#[track_caller]
fn expect(v: &Value, verdict: &str, reason: &[&str]) {
    assert_eq!(v["verdict"], verdict, "{v:#}");
    let said = v["reason"].as_str().unwrap();
    assert!(!said.contains('\n'), "one line: {said}");
    for r in reason {
        assert!(said.contains(r), "`{r}` is not in: {said}");
    }
}

/// A face standing on the sphere's skin: three faces share its foot.
fn fin() -> Soup {
    let (a, b) = (on_sphere(0, DOWN / 2), on_sphere(1, DOWN / 2));
    Soup(vec![[a, b, [0.53, 0.5, 0.03]]])
}

/// The third file: everything `mesh_tools.clean` mends, at once.
fn battered() -> Soup {
    let mut s = sphere(0, DOWN);
    // Two faces of one square away (a hole of four edges), one turned round,
    // one twice.
    let mid = s.0.len() / 2;
    s.0.drain(mid..mid + 2);
    s.0[mid + 200].swap(1, 2);
    s.0.push(s.0[mid + 400]);
    // The lower rings a hair away from the others, and a speck beside it.
    for t in &mut s.0 {
        if t.iter().all(|p| p[1] < 0.2) {
            for p in t {
                p[1] -= 4e-5;
            }
        }
    }
    s.and(sphere(0, DOWN).map(|p| [0.7 + p[0] * 0.01, 0.5 + p[1] * 0.01, p[2] * 0.01]))
}

#[test]
fn five_files_with_known_defects_get_their_verdicts() {
    let b = Bench::new();

    let v = b.ask(&b.file("whole.glb", &sphere(0, DOWN), None), &[]);
    expect(&v, "ready", &["`prop` profile"]);
    assert_eq!(v["topology"]["islands"], 1, "{v:#}");
    assert_eq!(v["topology"]["inner_faces"]["found"], 0, "{v:#}");

    let v = b.ask(&b.file("fin.glb", &sphere(0, DOWN).and(fin()), None), &[]);
    expect(&v, "far", &["at 1080p", "at 240p", "three faces"]);
    // One pixel covers the defect there: size = 2 d tan(30) / lines.
    let far = &v["far"];
    let at = |k: &str| far[k].as_f64().unwrap();
    for (lines, key) in [(1080.0, "from_m_1080p"), (240.0, "from_m_240p")] {
        let pixel = 2.0 * at(key) * 30f64.to_radians().tan() / lines;
        assert!((pixel / at("defect_m") - 1.0).abs() < 1e-3, "{far:#}");
    }
    assert!(at("model_pixels") >= 16.0, "{far:#}");

    let v = b.ask(&b.file("battered.glb", &battered(), None), &[]);
    let mends = ["weld", "small holes", "specks", "doubled", "turn the faces"];
    expect(&v, "clean", &mends);

    let v = b.ask(&b.file("bowl.glb", &sphere(DOWN / 2, DOWN), None), &[]);
    expect(&v, "shape", &["open border of 48 edges"]);

    let loose = Soup(
        sphere(0, DOWN)
            .0
            .iter()
            .map(|t| {
                let mid = [0, 1, 2].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
                t.map(|p| [0, 1, 2].map(|k| mid[k] + 0.6 * (p[k] - mid[k])))
            })
            .collect(),
    );
    let v = b.ask(&b.file("loose.glb", &loose, None), &[]);
    expect(&v, "no", &["loose triangles", "100%"]);
}

/// Each mend alone, so that none hides behind another in the third file.
#[test]
fn each_defect_is_told_apart() {
    let b = Bench::new();
    let whole = || sphere(0, DOWN);
    let n = whole().0.len();
    let ask = |name: &str, s: Soup, args: &[&str]| b.ask(&b.file(name, &s, None), args);

    let mut s = whole();
    s.0.drain(n / 2..n / 2 + 2);
    expect(&ask("hole.glb", s, &[]), "clean", &["fill the small holes"]);
    let mut s = whole();
    s.0.push(s.0[7]);
    expect(&ask("twice.glb", s, &[]), "clean", &["1 doubled face"]);
    let mut s = whole();
    s.0[n / 2].swap(0, 1);
    expect(&ask("turned.glb", s, &[]), "clean", &["3 edge(s)"]);
    let mut s = whole();
    s.0.iter_mut().for_each(|t| t.swap(0, 1));
    expect(
        &ask("inside_out.glb", s.clone(), &[]),
        "clean",
        &["point inward"],
    );
    // A small part turned inside out beside a whole one.
    let small = s.map(|p| [2.0 + p[0] * 0.2, p[1] * 0.2, p[2] * 0.2]);
    let v = ask("half.glb", whole().and(small.clone()), &[]);
    expect(&v, "clean", &["50% of its faces point inward"]);
    // Inside a bigger one it is a cavity, as it should be.
    let cavity = small.map(|p| [p[0] - 2.0, p[1] + 0.4, p[2]]);
    expect(&ask("hollow.glb", whole().and(cavity), &[]), "ready", &[]);

    // The scale: as asked, and with no height asked, a size nobody meant.
    let big = whole().map(|p| p.map(|x| x * 180.0));
    expect(
        &ask("cm.glb", big.clone(), &["--height", "1.8"]),
        "clean",
        &["scale by 0.0100", "not 1.8 m"],
    );
    expect(&ask("cm.glb", big, &[]), "clean", &["--height"]);
    let v = ask("right.glb", whole(), &["--height", "1"]);
    expect(&v, "ready", &[]);

    // Two closed parts are a prop of parts; one inside the other is paid for.
    let apart = whole().and(whole().map(|p| [p[0] + 2.0, p[1], p[2]]));
    expect(&ask("two.glb", apart, &[]), "ready", &["`rigid` profile"]);
    let nested = whole().and(whole().map(|p| [p[0] * 0.5, 0.25 + p[1] * 0.5, p[2] * 0.5]));
    let v = ask("nested.glb", nested, &[]);
    let inner = &v["topology"]["inner_faces"];
    assert!(inner["found"].as_u64().unwrap() > 0, "{v:#}");
    assert!(inner["found"].as_u64() < inner["tested"].as_u64(), "{v:#}");
}

/// A character that bends is never `ready` here: no bend test ran.
#[test]
fn a_character_that_bends_is_never_ready() {
    let b = Bench::new();
    let whole = sphere(0, DOWN);
    let still = b.file("still.glb", &whole, None);
    expect(
        &b.ask(&still, &["--as", "character"]),
        "shape",
        &["no skeleton", "needs model bend"],
    );
    let soft = b.file("soft.glb", &whole, Some(Skin::Blend));
    let v = b.ask(&soft, &[]);
    expect(&v, "clean", &["needs model bend"]);
    assert_eq!(v["as"], "character", "a skeleton says so by itself");
    assert_eq!(v["skeleton"]["names"], json!(["hips", "head"]));
    assert_eq!(v["skeleton"]["humanoid"]["ok"], false);
    assert!(
        v["skeleton"]["humanoid"]["summary"]
            .as_str()
            .unwrap()
            .starts_with("humanoid: no, "),
        "{v:#}"
    );
    assert_eq!(v["skin"]["most_weights"], 2);
    // Rigid parts don't bend: their profile is enough.
    let parts = b.file("parts.glb", &whole, Some(Skin::Parts));
    expect(&b.ask(&parts, &[]), "ready", &["`rigid` profile"]);
    // The far verdict is for things that stay still.
    let fin = b.file("fin.glb", &whole.and(fin()), Some(Skin::Blend));
    expect(&b.ask(&fin, &[]), "shape", &["three faces", "model bend"]);
    // A standard VRM 1.0 humanoid (lamplighter) reports `humanoid: yes`.
    let lamplighter = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/shared/models/lamplighter/lamplighter.glb");
    let lv = b.ask(&lamplighter, &[]);
    assert_eq!(lv["skeleton"]["humanoid"]["ok"], true, "{lv:#}");
    let lout = b.run(&lamplighter, &[]);
    assert!(lout.status.success());
    assert!(
        String::from_utf8_lossy(&lout.stdout).contains("  humanoid: yes, "),
        "{}",
        String::from_utf8_lossy(&lout.stdout)
    );
}

fn tree(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(tree(&p));
        } else {
            let when = e.metadata().unwrap().modified().unwrap();
            out.insert(p.clone(), (std::fs::read(&p).unwrap(), when));
        }
    }
    out
}

#[test]
fn intake_writes_nothing_and_prints_what_it_judged_by() {
    let b = Bench::new();
    // A whole project around the file, with the model in its manifest.
    let models = b.0.path().join("assets/shared/models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(
        b.0.path().join("assets/manifest.toml"),
        "version = 1\n[models.thing]\nfile = \"models/thing.glb\"\n",
    )
    .unwrap();
    std::fs::write(
        b.0.path().join("trino.toml"),
        "[project]\nname = \"g\"\ntitle = \"G\"\nplatforms = [\"pc\"]\n",
    )
    .unwrap();
    let file = models.join("thing.glb");
    write(&file, &battered(), None);
    let before = tree(b.0.path());
    let o = b.run(&file, &["--height", "2"]);
    b.ask(&file, &[]);
    assert_eq!(before, tree(b.0.path()));

    let text = String::from_utf8_lossy(&o.stdout);
    for part in [
        "thresholds: ",
        "weld_m 0.0001",
        "hole_edges 8",
        "pc: ",
        "web: ",
        "3ds: ",
        "n64: ",
        "ms a draw",
        "after welding",
        "no textures",
    ] {
        assert!(text.contains(part), "`{part}`: {text}");
    }
    assert!(
        text.lines().last().unwrap().starts_with("  clean: "),
        "{text}"
    );
}

#[test]
fn a_file_that_does_not_open_is_no_and_a_wrong_call_fails() {
    let b = Bench::new();
    let bad = b.0.path().join("bad.glb");
    std::fs::write(&bad, b"glTF, or so it says").unwrap();
    expect(&b.ask(&bad, &[]), "no", &["does not open"]);

    let fine = b.file("fine.glb", &sphere(0, DOWN), None);
    for args in [&["--as", "tree"][..], &["--height", "0"], &["--wat"]] {
        let o = b.run(&fine, args);
        assert!(!o.status.success() && o.stdout.is_empty(), "{args:?}");
    }
    assert!(!b.run(&b.0.path().join("none.glb"), &[]).status.success());
}
