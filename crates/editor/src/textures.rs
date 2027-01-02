//! Texture formats in the editor (issue #52): what each platform bakes a
//! sprite or font atlas to, measured like the bake (`texture::choose`) on a
//! worker thread, and the project's texture memory per platform for the
//! Platform budget. Both are keyed on the manifest's text and the project
//! generation, so a write from the inspector, an agent's edit or a master
//! change recomputes them; nothing is measured on the UI thread.

use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use trino_asset_pipeline::Platform;
use trino_asset_pipeline::texture::{
    self, BcFormat, N3dsFormat, N64Format, Source, TexKind, TextureReport, TextureSettings,
};

/// What the content is measured at: the project generation and a hash of
/// the manifest text.
pub type Key = (u64, u64);

pub fn key(manifest: &Path, generation: u64) -> Key {
    let text = std::fs::read_to_string(manifest).unwrap_or_default();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    (generation, h.finish())
}

/// One platform's column of the inspector.
pub struct Column {
    pub platform: Platform,
    /// The manifest's `formats` entry for this platform (`None`: default).
    pub declared: Option<String>,
    /// The bake's decision, or why the bake fails.
    pub report: Result<TextureReport, String>,
    /// The master this platform bakes from (an override may differ).
    pub width: u32,
    pub height: u32,
    pub master: Vec<u8>,
    /// What the platform samples: the resolved (or failing declared)
    /// format decoded, or why it isn't modeled.
    pub decoded: Result<Vec<u8>, String>,
}

/// A texture as every platform bakes it.
pub struct Inspection {
    pub logical: String,
    pub settings: TextureSettings,
    /// The manifest's own `quality` (`None`: the default, normal).
    pub quality: Option<String>,
    /// A sprite's mipmap chain (`None`: a font, which takes none).
    pub mipmaps: Option<Option<trino_core::mip::MipAlpha>>,
    /// The manifest's `flip_green` (a normal map).
    pub flip_green: bool,
    pub columns: Vec<Column>,
}

/// The project's texture memory per platform (every sprite and font atlas:
/// the consoles load them all at boot).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub textures: usize,
    pub pc_bytes: u64,
    /// The same textures as RGBA8 (what BCn saves).
    pub pc_rgba8: u64,
    pub n3ds_bytes: u64,
    pub n3ds_budget: u64,
    /// The largest single TMEM load and its texture.
    pub n64_max: Option<(String, u64)>,
    /// The Web: what a browser downloads (KTX2 files, raw RGBA8) and the
    /// VRAM once transcoded, against `Caps::WEB`.
    pub web_download: u64,
    pub web_vram: u64,
    pub web_budget: u64,
    /// Textures whose bake fails, per platform (PC, N64, 3DS, Web).
    pub errors: [usize; 4],
}

/// What of a data map (issue #365) the preview shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapView {
    /// The texels: a normal map with its blue rebuilt, one channel as gray.
    #[default]
    Map,
    /// A normal map under a light from the upper left: bumps stand out, and a
    /// map with its green turned shows them as dents.
    Lit,
    /// One channel as gray.
    Channel(usize),
}

impl MapView {
    /// The views of a kind, each with its name; empty for a color.
    pub fn of(kind: TexKind) -> &'static [(&'static str, MapView)] {
        use MapView::{Channel, Lit, Map};
        match kind {
            TexKind::Color | TexKind::Height | TexKind::Mask => &[],
            TexKind::Normal => &[("Directions", Map), ("Lit", Lit)],
            TexKind::Orm => &[
                ("All", Map),
                ("Occlusion", Channel(0)),
                ("Roughness", Channel(1)),
                ("Metal", Channel(2)),
            ],
            TexKind::Nrh => &[
                ("Directions", Map),
                ("Lit", Lit),
                ("Roughness", Channel(2)),
                ("Height", Channel(3)),
            ],
        }
    }

    /// `rgba` of a `kind`, as this view shows it. (A color as it is.)
    pub fn picture(self, kind: TexKind, rgba: &[u8]) -> Vec<u8> {
        if !kind.is_data() {
            return rgba.to_vec();
        }
        let px = rgba.as_chunks::<4>().0;
        let one = matches!(kind, TexKind::Height)
            || (kind == TexKind::Mask && px.iter().all(|p| p[1] == p[2] && p[1] == 0));
        let show = |p: &[u8; 4]| -> [u8; 3] {
            let n = || trino_core::mip::decode_normal([p[0], p[1]]);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            match self {
                MapView::Channel(c) => [p[c.min(3)]; 3],
                MapView::Lit if kind.has_normal() => {
                    let [x, y, z] = n();
                    let light = (-0.5 * x + 0.6 * y + 0.62 * z).max(0.0);
                    [byte(0.15 + 0.85 * light); 3]
                }
                _ if kind.has_normal() => [p[0], p[1], byte(0.5 + 0.5 * n()[2])],
                _ if one => [p[0]; 3],
                _ => [p[0], p[1], p[2]],
            }
        };
        let shown = px.iter().map(show);
        shown.flat_map(|[r, g, b]| [r, g, b, 255]).collect()
    }
}

/// Previews uploaded to egui (master, decoded per column).
pub struct Shown {
    /// What of a data map they show.
    view: MapView,
    pub master: Vec<egui::TextureHandle>,
    pub decoded: Vec<Option<egui::TextureHandle>>,
}

type Job<T> = (Key, Receiver<T>);

/// The inspector's state and the budget's totals, with their workers.
#[derive(Default)]
pub struct Textures {
    /// The finished inspection and the key it was measured at.
    pub current: Option<(Key, Inspection, Shown)>,
    pending: Option<(String, Job<Inspection>)>,
    pub totals: Option<(Key, Totals)>,
    totals_pending: Option<Job<Totals>>,
    /// The preview's platform (index into `Platform::ALL`) and zoom.
    pub preview: usize,
    pub zoom: f32,
    /// What of a data map the preview shows.
    pub view: MapView,
    /// `min_psnr` being typed, before it is written.
    pub min_psnr_edit: Option<f64>,
    /// Errors already written to the Console.
    pub logged: std::collections::HashSet<String>,
    /// A sprite's `cvd_icon` as the manifest has it, and the key and
    /// sprite it was read at (issue #96; read apart from the format
    /// measurements).
    icon: Option<(Key, String, Option<Option<String>>)>,
}

impl Textures {
    /// The icon last read, for the sprite it was read for (tests).
    #[cfg(test)]
    pub fn icon_shown(&self) -> Option<(&str, Option<&str>)> {
        self.icon
            .as_ref()
            .map(|(_, l, i)| (l.as_str(), i.as_ref().and_then(Option::as_deref)))
    }

    /// `logical`'s color-vision icon in the manifest under `assets`, re-read
    /// when the manifest changes.
    pub fn icon(&mut self, assets: &Path, logical: &str, key: Key) -> Option<Option<String>> {
        if !self
            .icon
            .as_ref()
            .is_some_and(|(k, l, _)| *k == key && l == logical)
        {
            // `None`: a data map, which has no color to double.
            let icon = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml"))
                .ok()
                .and_then(|m| {
                    let decl = m.sprites.get(logical.strip_prefix("sprites/")?)?;
                    Some((!decl.tex_kind().is_data()).then(|| decl.cvd_icon.clone()))
                })
                .unwrap_or(Some(None));
            self.icon = Some((key, logical.to_string(), icon));
        }
        self.icon.as_ref().and_then(|(_, _, i)| i.clone())
    }

    /// The inspector previewing `Platform::ALL[preview]` at 1×.
    pub fn new(preview: usize) -> Self {
        Textures {
            preview,
            zoom: 1.0,
            ..Default::default()
        }
    }

    /// The inspection of `logical`, (re)measured when the key moved.
    /// `None` while the worker runs (it repaints when done). Returns the
    /// errors the Console hasn't shown yet too: those of the platforms the
    /// project ships on (`ships`). The panel shows every platform's.
    pub fn inspect(
        &mut self,
        ctx: &egui::Context,
        assets: &Path,
        logical: &str,
        key: Key,
        ships: crate::budget::Ships,
    ) -> (Option<&Inspection>, Vec<String>) {
        let mut new_errors = Vec::new();
        let fresh = self
            .current
            .as_ref()
            .is_some_and(|(k, i, _)| *k == key && i.logical == logical);
        if !fresh {
            let running = self
                .pending
                .as_ref()
                .is_some_and(|(l, (k, _))| l == logical && *k == key);
            if !running {
                let (tx, rx) = channel();
                let (assets, l, ctx2) = (assets.to_path_buf(), logical.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(measure(&assets, &l));
                    ctx2.request_repaint();
                });
                self.pending = Some((logical.to_string(), (key, rx)));
            }
            if let Some((_, (k, rx))) = &self.pending {
                match rx.try_recv() {
                    Ok(insp) => {
                        let shown = upload(ctx, &insp, self.view);
                        let shipped = |p: Platform| match p {
                            Platform::Pc => true,
                            Platform::N64 => ships.n64,
                            Platform::N3ds => ships.n3ds,
                            Platform::Web => ships.web,
                        };
                        for c in insp.columns.iter().filter(|c| shipped(c.platform)) {
                            if let Err(e) = &c.report
                                && self.logged.insert(e.clone())
                            {
                                new_errors.push(e.clone());
                            }
                        }
                        self.current = Some((*k, insp, shown));
                        self.pending = None;
                        self.min_psnr_edit = None;
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => self.pending = None,
                }
            }
        }
        if let Some((_, insp, shown)) = &mut self.current
            && shown.view != self.view
        {
            *shown = upload(ctx, insp, self.view);
        }
        let shown = self
            .current
            .as_ref()
            .filter(|(_, i, _)| i.logical == logical)
            .map(|(_, i, _)| i);
        (shown, new_errors)
    }

    /// Is a worker measuring a newer state than the one shown?
    pub fn measuring(&self) -> bool {
        self.pending.is_some()
    }

    /// The project's totals, recomputed on a worker when the key moved
    /// (the last ones stay shown meanwhile).
    pub fn totals(&mut self, ctx: &egui::Context, assets: &Path, key: Key) -> Option<&Totals> {
        let stale = self.totals.as_ref().is_none_or(|(k, _)| *k != key);
        let running = self.totals_pending.as_ref().is_some_and(|(k, _)| *k == key);
        if stale && !running {
            let (tx, rx) = channel();
            let (assets, ctx2) = (assets.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(totals(&assets));
                ctx2.request_repaint();
            });
            self.totals_pending = Some((key, rx));
        }
        if let Some((k, rx)) = &self.totals_pending {
            match rx.try_recv() {
                Ok(t) => {
                    self.totals = Some((*k, t));
                    self.totals_pending = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.totals_pending = None,
            }
        }
        self.totals.as_ref().map(|(_, t)| t)
    }
}

/// Measure `logical` on every platform, like the bake.
pub fn measure(assets: &Path, logical: &str) -> Inspection {
    let manifest = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml"));
    let name = logical.split_once('/').map_or(logical, |(_, n)| n);
    let mut settings = TextureSettings::default();
    let quality = manifest.as_ref().ok().and_then(|m| {
        if logical.starts_with("fonts/") {
            m.fonts.get(name).and_then(|d| d.quality.clone())
        } else {
            m.sprites.get(name).and_then(|d| d.quality.clone())
        }
    });
    let mipmaps = manifest.as_ref().ok().and_then(|m| {
        let name = logical.strip_prefix("sprites/")?;
        Some(m.sprites.get(name)?.chain())
    });
    let flip_green = manifest.as_ref().is_ok_and(|m| {
        logical
            .strip_prefix("sprites/")
            .and_then(|n| m.sprites.get(n))
            .is_some_and(|d| d.flip_green)
    });
    // (A data map has columns where it is baked: the PC and the Web.)
    let baked = |p: &Platform| {
        manifest
            .as_ref()
            .is_ok_and(|m| texture::bakes_on(m, logical, *p))
    };
    let columns = Platform::ALL
        .into_iter()
        .filter(|p| manifest.is_err() || baked(p))
        .map(|platform| {
            let failed = |e: String| Column {
                platform,
                declared: None,
                report: Err(e.clone()),
                width: 0,
                height: 0,
                master: Vec::new(),
                decoded: Err(e),
            };
            let manifest = match &manifest {
                Ok(m) => m,
                Err(e) => return failed(e.clone()),
            };
            let declared = if logical.starts_with("fonts/") {
                manifest
                    .fonts
                    .get(name)
                    .and_then(|d| d.formats.get(platform.key()))
            } else {
                manifest
                    .sprites
                    .get(name)
                    .and_then(|d| d.formats.get(platform.key()))
            }
            .cloned();
            let (s, m) = match texture::master(assets, manifest, logical, platform) {
                Ok(v) => v,
                Err(e) => return failed(e),
            };
            if platform == Platform::Pc {
                settings = s.clone();
            }
            let report = texture::choose(
                platform, logical, m.source, &s, m.width, m.height, &m.rgba,
            )
            .map(|c| {
                let mut r = texture::report(platform, c, m.width, m.height);
                r.normal = r.kind.has_normal().then(|| m.check_normal(r.kind));
                r
            });
            // A failing declared format still shows what it would sample.
            let shown = match &report {
                Ok(r) => Some(r.format.clone()),
                Err(_) => s.format.clone().filter(|f| f != "auto"),
            };
            let decoded = match shown {
                Some(f) => decode(platform, (m.source, s.kind), &f, m.width, m.height, &m.rgba),
                None => Err("no format to preview".into()),
            };
            Column {
                platform,
                declared,
                report,
                width: m.width,
                height: m.height,
                master: m.rgba,
                decoded,
            }
        })
        .collect();
    Inspection {
        logical: logical.to_string(),
        settings,
        quality,
        mipmaps,
        flip_green,
        columns,
    }
}

/// What `platform` samples from `rgba` in `format` (staged like the bake).
pub fn decode(
    platform: Platform,
    (source, kind): (Source, TexKind),
    format: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, String> {
    let unknown = || format!("`{format}` is not a {} format", platform.key());
    match platform {
        Platform::Pc if format == "RGBA8" => Ok(rgba.to_vec()),
        Platform::Pc => {
            let f = BcFormat::parse(format).ok_or_else(unknown)?;
            if !BcFormat::fits(width, height) {
                return Err(format!("{width}x{height} is not whole 4x4 blocks"));
            }
            Ok(f.preview(width, height, rgba))
        }
        Platform::N3ds => Ok(N3dsFormat::parse(format)
            .ok_or_else(unknown)?
            .preview(width, height, rgba)),
        Platform::N64 => {
            let f = N64Format::parse(format).ok_or_else(unknown)?;
            f.preview(width, height, &texture::n64::stage(source, f, rgba))
        }
        Platform::Web if format == "RGBA8" => Ok(rgba.to_vec()),
        Platform::Web => {
            let mode = texture::Ktx2Mode::parse(format).ok_or_else(unknown)?;
            if !BcFormat::fits(width, height) {
                return Err(format!("{width}x{height} is not whole 4x4 blocks"));
            }
            let encoded = match kind.mip() {
                Some(mean) => texture::ktx2::encode_mipmapped(mode, width, height, rgba, mean)?,
                None => texture::ktx2::encode_cached(mode, width, height, rgba)?,
            };
            Ok(encoded.decoded)
        }
    }
}

/// `rgba` (`w` × `h`, unmultiplied) as an image no bigger than `max` a
/// side: each `k` × `k` block becomes one texel, its color weighted by
/// alpha. An image within `max` comes back as it is.
///
/// Previews go through it: a texture past the GPU's limit fails the upload
/// (a 256×2776 font atlas on a 2048 adapter), and a grid of full-size
/// thumbnails is video memory nobody sees.
pub fn fit(max: usize, w: usize, h: usize, rgba: &[u8]) -> egui::ColorImage {
    // (A buffer shorter than its size says: nothing to show, not a panic.)
    let Some(rgba) = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .and_then(|bytes| rgba.get(..bytes))
        .filter(|_| w > 0 && h > 0)
    else {
        return egui::ColorImage::filled([1, 1], egui::Color32::TRANSPARENT);
    };
    let k = w.max(h).div_ceil(max.max(1)).max(1);
    if k == 1 {
        return egui::ColorImage::from_rgba_unmultiplied([w, h], rgba);
    }
    let (nw, nh) = (w.div_ceil(k), h.div_ceil(k));
    let mut out = Vec::with_capacity(nw * nh * 4);
    for by in 0..nh {
        for bx in 0..nw {
            // (64 bits: a block of a very long strip sums past 32.)
            let (mut c, mut a, mut n) = ([0u64; 3], 0u64, 0u64);
            for y in (by * k)..((by + 1) * k).min(h) {
                for x in (bx * k)..((bx + 1) * k).min(w) {
                    let p = &rgba[(y * w + x) * 4..][..4];
                    let alpha = u64::from(p[3]);
                    for (sum, v) in c.iter_mut().zip(p) {
                        *sum += u64::from(*v) * alpha;
                    }
                    a += alpha;
                    n += 1;
                }
            }
            let color = |sum: u64| (sum + a / 2).checked_div(a).unwrap_or(0) as u8;
            out.extend([
                color(c[0]),
                color(c[1]),
                color(c[2]),
                ((a + n / 2) / n) as u8,
            ]);
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([nw, nh], &out)
}

/// The longest side a preview texture may have on this GPU.
pub fn max_side(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side)
}

fn upload(ctx: &egui::Context, insp: &Inspection, view: MapView) -> Shown {
    let max = max_side(ctx);
    let kind = insp.settings.kind;
    // (What another kind's view was is this one's first.)
    let known = MapView::of(kind).iter().any(|(_, v)| *v == view);
    let drawn = if known { view } else { MapView::Map };
    let image = |name: String, w: u32, h: u32, rgba: &[u8]| {
        ctx.load_texture(
            name,
            fit(max, w as usize, h as usize, &drawn.picture(kind, rgba)),
            egui::TextureOptions::NEAREST,
        )
    };
    let tag = |p: Platform| p.key();
    Shown {
        view,
        master: insp
            .columns
            .iter()
            .map(|c| {
                image(
                    format!("tex-master-{}", tag(c.platform)),
                    c.width.max(1),
                    c.height.max(1),
                    if c.master.is_empty() {
                        &[0; 4]
                    } else {
                        &c.master
                    },
                )
            })
            .collect(),
        decoded: insp
            .columns
            .iter()
            .map(|c| {
                c.decoded.as_ref().ok().map(|d| {
                    image(
                        format!("tex-decoded-{}", tag(c.platform)),
                        c.width,
                        c.height,
                        d,
                    )
                })
            })
            .collect(),
    }
}

/// Every texture of the project on every platform, summed.
pub fn totals(assets: &Path) -> Totals {
    let mut t = Totals {
        n3ds_budget: trino_core::Caps::N3DS.texture_memory_bytes as u64,
        web_budget: trino_core::Caps::WEB.texture_memory_bytes as u64,
        ..Default::default()
    };
    let Ok(entries) = texture::report_project(assets, &Platform::ALL) else {
        return t;
    };
    t.textures = entries.len();
    for e in entries {
        for (platform, r) in &e.platforms {
            let Ok(r) = r else {
                let i = Platform::ALL.iter().position(|p| p == platform);
                t.errors[i.unwrap_or_default()] += 1;
                continue;
            };
            match platform {
                Platform::Pc => {
                    t.pc_bytes += r.bytes;
                    t.pc_rgba8 += r.rgba8_bytes();
                }
                Platform::N3ds => t.n3ds_bytes += r.memory_bytes,
                Platform::N64 => {
                    if t.n64_max.as_ref().is_none_or(|(_, b)| r.memory_bytes > *b) {
                        t.n64_max = Some((e.logical.clone(), r.memory_bytes));
                    }
                }
                Platform::Web => {
                    t.web_download += r.bytes;
                    t.web_vram += r.memory_bytes;
                }
            }
        }
    }
    t
}

/// `1.5 KB`, `340 KB`, `2.4 MB`.
pub fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// The manifest table of a texture: (`sprites`|`fonts`, name).
pub fn table(logical: &str) -> Result<(&str, &str), String> {
    match logical.split_once('/') {
        Some((kind @ ("sprites" | "fonts"), name)) => Ok((kind, name)),
        _ => Err(format!("`{logical}` is not a sprite or font")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_like_people_write_them() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(3 * 1_048_576), "3.0 MB");
    }

    /// A preview never passes the GPU's side limit: a tall font atlas is
    /// averaged down by whole blocks, transparent texels lending no color,
    /// and an image within the limit is untouched.
    #[test]
    fn previews_fit_the_gpus_texture_limit() {
        let (w, h) = (4usize, 8usize);
        let mut rgba = vec![0u8; w * h * 4];
        for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // Left half opaque red, right half transparent green.
            let left = i % w < 2;
            p.copy_from_slice(if left {
                &[200, 0, 0, 255]
            } else {
                &[0, 255, 0, 0]
            });
        }
        let same = fit(16, w, h, &rgba);
        assert_eq!(same.size, [w, h]);
        assert_eq!(
            same,
            egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba),
            "untouched"
        );
        let small = fit(4, w, h, &rgba);
        assert_eq!(small.size, [2, 4], "blocks of 2 x 2");
        assert_eq!(small.pixels[0].to_srgba_unmultiplied(), [200, 0, 0, 255]);
        assert_eq!(small.pixels[1].a(), 0, "nothing but transparent texels");
        // A buffer shorter than its size, or no size at all: a blank
        // texel, never a panic in the frame that draws it.
        assert_eq!(fit(4, w, h, &rgba[..10]).size, [1, 1]);
        assert_eq!(fit(4, 0, 8, &[]).size, [1, 1]);
        assert_eq!(fit(4, usize::MAX, 8, &rgba).size, [1, 1]);
        let one = fit(1, w, h, &rgba);
        assert_eq!(one.size, [1, 1]);
        let [r, g, _, a] = one.pixels[0].to_srgba_unmultiplied();
        assert!(r >= 198 && g <= 2, "the opaque half's color, got {r},{g}");
        assert!((126..=129).contains(&a), "half covered, got {a}");
    }

    #[test]
    fn tables_name_sprites_and_fonts_only() {
        assert_eq!(table("sprites/hero"), Ok(("sprites", "hero")));
        assert_eq!(table("fonts/trino5x7"), Ok(("fonts", "trino5x7")));
        assert!(table("models/crate").is_err());
    }

    /// The engine's own photo card on every platform: the declared 3DS
    /// RGBA8 is lossless, the PC's `auto` picks a BCn, and every column
    /// decodes at the master's size.
    #[test]
    fn the_photo_card_is_measured_like_the_bake() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let insp = measure(&assets, "sprites/selftest_photo");
        let col = |p| insp.columns.iter().find(|c| c.platform == p).unwrap();
        let n3ds = col(Platform::N3ds).report.as_ref().unwrap();
        assert_eq!((n3ds.format.as_str(), n3ds.auto), ("RGBA8", false));
        assert_eq!(n3ds.psnr, Some(f64::INFINITY));
        let pc = col(Platform::Pc).report.as_ref().unwrap();
        assert!(pc.auto, "the PC defaults to auto");
        for c in &insp.columns {
            if let Ok(d) = &c.decoded {
                assert_eq!(d.len(), c.master.len(), "{:?}", c.platform);
            }
        }
        // A font atlas measures too (its own source kind).
        let font = measure(&assets, "fonts/trino5x7");
        assert!(font.columns.iter().all(|c| c.width > 0), "atlas decoded");
    }

    /// A PC game's sprite with no N64 format is no error of the Console: the
    /// project does not ship there.
    #[test]
    fn a_platform_not_shipped_is_not_reported() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path();
        std::fs::create_dir_all(assets.join("shared/sprites")).unwrap();
        let file = std::fs::File::create(assets.join("shared/sprites/a.png")).unwrap();
        let mut png = png::Encoder::new(file, 8, 8);
        png.set_color(png::ColorType::Rgba);
        let mut data = png.write_header().unwrap();
        data.write_image_data(&[200; 8 * 8 * 4]).unwrap();
        data.finish().unwrap();
        let manifest = assets.join("manifest.toml");
        std::fs::write(
            &manifest,
            "version = 1\n[sprites.a]\nfile = \"sprites/a.png\"\n",
        )
        .unwrap();
        let ctx = egui::Context::default();
        let of_n64 = |ships| {
            let mut textures = Textures::new(0);
            let key = key(&manifest, 0);
            loop {
                let (done, errors) = textures.inspect(&ctx, assets, "sprites/a", key, ships);
                if done.is_some() {
                    return errors.iter().any(|e| e.contains("for n64"));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        use crate::budget::Ships;
        assert!(of_n64(Ships::ALL), "it is an error where the project ships");
        let pc = Ships {
            n64: false,
            n3ds: false,
            web: false,
        };
        assert!(!of_n64(pc));
    }
}
