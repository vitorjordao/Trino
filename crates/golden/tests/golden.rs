//! The comparison through its public API: what passes, what doesn't, what a
//! failure says and leaves on disk, and the PNG forms a golden may come in.

use std::path::Path;

use trino_golden::{Goldens, Outcome, Tolerance, distance, read_png, write_png};

type Img = (u32, u32, Vec<u8>);

/// 20x10, every pixel its own color.
fn picture() -> Img {
    let px = (0..200u32).flat_map(|i| [i as u8, 100, (200 - i) as u8, 255]);
    (20, 10, px.collect())
}

/// `img` with channel `c` of pixel (x, y) moved by `by`.
fn moved(img: &Img, x: u32, y: u32, c: usize, by: u8) -> Img {
    let mut out = img.clone();
    let i = ((y * img.0 + x) * 4) as usize + c;
    out.2[i] = out.2[i].wrapping_add(by);
    out
}

fn goldens(root: &Path) -> Goldens {
    // Not the environment's: these tests must not bless themselves.
    Goldens::new(root, "pc").bless(false)
}

#[test]
fn a_golden_is_missing_then_blessed_then_compared() {
    let dir = tempfile::tempdir().unwrap();
    let g = goldens(dir.path());
    let img = picture();
    let e = g.check("menu/title", &img).unwrap_err().to_string();
    // As the system writes it: a message is a path to copy.
    let at = |parts: &[&str]| {
        parts
            .iter()
            .fold(dir.path().to_path_buf(), |d, p| d.join(p))
    };
    let file = at(&["tests", "golden", "pc", "menu", "title.png"]);
    let actual = at(&["tests", "golden", "pc", "actual", "menu", "title.png"]);
    assert!(e.contains("missing") && e.contains("TRINO_BLESS=1"), "{e}");
    assert!(e.contains(&file.display().to_string()), "{e}");
    assert!(e.contains(&actual.display().to_string()), "{e}");
    assert_eq!(read_png(&actual).unwrap(), img, "what it would become");
    assert!(!file.exists(), "a check never writes the golden");

    let blessed = g.clone().bless(true).check("menu/title", &img);
    assert_eq!(blessed, Ok(Outcome::Blessed));
    assert_eq!(read_png(&file).unwrap(), img);
    assert!(!actual.exists(), "an old failure's picture is gone");
    let same = g.check("menu/title", &img);
    assert_eq!(
        same,
        Ok(Outcome::Matches {
            mean: 0.0,
            far: 0.0
        })
    );
}

#[test]
fn a_failure_says_how_far_and_leaves_both_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let g = goldens(dir.path());
    let img = picture();
    g.clone().bless(true).check("title", &img).unwrap();
    // One pixel of another color and one a step away.
    let new = moved(&moved(&img, 7, 3, 1, 120), 0, 0, 0, 3);
    let e = g.check("title", &new).unwrap_err();
    let text = e.to_string();
    for part in [
        "`title` differs (2 of 200 pixels)",
        "mean difference 0.615 (limit 1)",
        "0.500% of pixels far off (limit 0.100%)",
        "x 7 y 3: [67, 220, 133] drawn, [67, 100, 133] in the golden",
        "TRINO_BLESS=1",
    ] {
        assert!(text.contains(part), "no `{part}` in:\n{text}");
    }
    assert_eq!(format!("{e:?}"), text, "an unwrap reads the same");
    assert!(text.contains(&g.path("title").display().to_string()));
    assert!(text.contains(&g.actual_path("title").display().to_string()));
    assert!(text.contains(&g.diff_path("title").display().to_string()));
    assert_eq!(read_png(&g.actual_path("title")).unwrap(), new);
    assert_eq!(read_png(&g.path("title")).unwrap(), img, "untouched");
    let (w, h, diff) = read_png(&g.diff_path("title")).unwrap();
    assert_eq!((w, h), (20, 10));
    let at = |x: usize, y: usize| &diff[(y * 20 + x) * 4..][..4];
    assert_eq!(at(7, 3), [255, 32, 32, 255], "another color");
    assert_eq!(at(0, 0), [230, 200, 0, 255], "a small step");
    // Pixel 21: (21 + 100 + 179) / 12.
    assert_eq!(at(1, 1), [25, 25, 25, 255], "the golden, dark");
    // Passing again takes the failure's pictures away.
    g.check("title", &img).unwrap();
    assert!(!g.actual_path("title").exists() && !g.diff_path("title").exists());
}

#[test]
fn the_tolerance_is_a_mean_and_a_share_of_far_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let img = picture();
    let g = goldens(dir.path());
    g.clone().bless(true).check("t", &img).unwrap();
    // +2 everywhere: mean 2, none far. The limit itself passes.
    let mut step = img.clone();
    step.2.chunks_mut(4).for_each(|p| p[1] += 2);
    let at = |mean, far| g.clone().tolerance(Tolerance { mean, far });
    let passed = at(2.0, 0.0).check("t", &step);
    assert_eq!(
        passed,
        Ok(Outcome::Matches {
            mean: 2.0,
            far: 0.0
        })
    );
    assert!(at(1.9, 1.0).check("t", &step).is_err(), "over the mean");
    // 32 apart is a step, 33 another color; whatever the channel.
    for c in 0..3 {
        assert!(at(9.0, 0.0).check("t", &moved(&img, 4, 5, c, 32)).is_ok());
        let far = moved(&img, 4, 5, c, 33);
        assert!(at(9.0, 0.0).check("t", &far).is_err(), "channel {c}");
        assert!(at(9.0, 0.005).check("t", &far).is_ok(), "1 of 200");
    }
    // Alpha only counts when every byte must be equal.
    let alpha = moved(&img, 1, 1, 3, 200);
    assert!(g.check("t", &alpha).is_ok());
    let exact = g.clone().tolerance(Tolerance::EXACT);
    assert!(exact.check("t", &alpha).is_err());
    assert!(exact.check("t", &moved(&img, 19, 9, 2, 1)).is_err());
    assert!(exact.check("t", &img).is_ok());
    assert_eq!(distance(&step.2, &img.2), (2.0, 0.0));
}

#[test]
fn another_size_or_a_broken_picture_never_passes() {
    let dir = tempfile::tempdir().unwrap();
    let g = goldens(dir.path()).tolerance(Tolerance {
        mean: 255.0,
        far: 1.0,
    });
    g.clone().bless(true).check("t", &picture()).unwrap();
    // As many pixels, another shape.
    let (_, _, px) = picture();
    let e = g.check("t", &(10, 20, px.clone())).unwrap_err().to_string();
    assert!(e.contains("10x20 drawn, 20x10 in"), "{e}");
    assert!(g.actual_path("t").is_file());
    for bad in [(20, 10, px[..400].to_vec()), (0, 0, Vec::new())] {
        let e = g.check("t", &bad).unwrap_err().to_string();
        assert!(e.contains("not a"), "{e}");
        let blessed = g.clone().bless(true).check("t", &bad);
        assert!(blessed.is_err(), "nor is it blessed");
    }
    std::fs::write(g.path("t"), b"not a png").unwrap();
    let e = g.check("t", &picture()).unwrap_err().to_string();
    assert!(e.contains("t.png"), "names the file: {e}");
}

/// Optimizers drop what a PNG doesn't need: the alpha of an opaque picture,
/// the colors of a gray one, or everything but a palette.
#[test]
fn a_golden_reads_the_same_in_any_png_form() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, color, depth, palette: Option<Vec<u8>>, data: &[u8]| {
        let path = dir.path().join(name);
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 1);
        e.set_color(color);
        e.set_depth(depth);
        if let Some(p) = palette {
            e.set_palette(p);
        }
        e.write_header().unwrap().write_image_data(data).unwrap();
        read_png(&path).unwrap()
    };
    use png::{BitDepth::*, ColorType::*};
    let color = vec![10, 20, 30, 255, 40, 50, 60, 255];
    let rgb = [10, 20, 30, 40, 50, 60];
    assert_eq!(write("rgb", Rgb, Eight, None, &rgb), (2, 1, color.clone()));
    let indexed = write("pal", Indexed, One, Some(rgb.to_vec()), &[0b0100_0000]);
    assert_eq!(indexed, (2, 1, color));
    let gray = vec![7, 7, 7, 255, 9, 9, 9, 255];
    assert_eq!(write("g", Grayscale, Eight, None, &[7, 9]).2, gray);
    let wide = [7, 0, 9, 0];
    assert_eq!(write("g16", Grayscale, Sixteen, None, &wide).2, gray);
    let ga = write("ga", GrayscaleAlpha, Eight, None, &[7, 1, 9, 2]).2;
    assert_eq!(ga, [7, 7, 7, 1, 9, 9, 9, 2]);
    let e = write_png(&dir.path().join("rgb/x.png"), 1, 1, &[0; 4]).unwrap_err();
    assert!(e.contains("rgb"), "a folder that can't be made: {e}");
}
