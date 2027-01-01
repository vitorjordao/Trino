//! Trim sheets as data (issue #369, ADR 0125): `assets/trims/<layout>.trim.ron`
//! names the horizontal strips of a sheet, so a face can be checked against a
//! strip and one sheet swapped for another without touching a UV.
//!
//! ```ron
//! (
//!     size: (512, 512), density: 256,     // pixels, pixels per metre
//!     maps: [normal],                     // the maps every sheet has besides color
//!     strips: [
//!         (name: "cornice", y: 0,   h: 128, pad: 8),
//!         (name: "bevel",   y: 448, h: 32,  pad: 4, use: Bevel),
//!     ],
//!     sheets: [
//!         (color: "sprites/trim_stone", normal: "sprites/trim_kit_n"),
//!         (color: "sprites/trim_wood",  normal: "sprites/trim_kit_n"),
//!     ],                                  // a bare "sprites/x" is a color-only sheet
//! )
//! ```
//!
//! This module holds the format, its validation and the arithmetic: where a
//! mip level starts to read a neighbour strip ([`TrimLayout::bleed_level`]),
//! the distance at which that level appears ([`level_distance`]) and what is
//! wrong with a mesh's UVs ([`check_faces`]). It reads no image; the checks of
//! the sheets themselves are `trino_asset_pipeline::trim`.

use std::path::Path;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The newest layout version this build reads.
pub const TRIM_VERSION: u32 = 1;
/// The folder of a project's layouts.
pub const TRIM_DIR: &str = "assets/trims";
/// The file suffix of a layout.
pub const TRIM_SUFFIX: &str = ".trim.ron";
/// Strip offsets and heights are multiples of this: a block of every
/// compressed texture format.
pub const TRIM_ALIGN: u32 = 4;
/// The most strips of one layout.
pub const MAX_STRIPS: usize = 64;

/// A map a sheet may have besides its color. The names are the ones a
/// material's `maps` uses.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum TrimMap {
    Normal,
    Orm,
    Height,
}

impl TrimMap {
    pub const ALL: [TrimMap; 3] = [TrimMap::Normal, TrimMap::Orm, TrimMap::Height];

    pub fn name(self) -> &'static str {
        match self {
            TrimMap::Normal => "normal",
            TrimMap::Orm => "orm",
            TrimMap::Height => "height",
        }
    }
}

/// What a strip is for.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StripUse {
    /// A surface: mapped at the layout's density.
    #[default]
    Flat,
    /// A narrow chamfer whose rounding is painted: a face fills the strip's
    /// height whatever its width, so stretch and density are not reported.
    Bevel,
}

/// One horizontal band of the sheet, `y..y + h` rows from the top. The first
/// and last `pad` rows repeat the strip's border for the mip chain; faces map
/// onto what is between them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Strip {
    pub name: String,
    pub y: u32,
    pub h: u32,
    #[serde(default)]
    pub pad: u32,
    #[serde(default, rename = "use", skip_serializing_if = "is_flat")]
    pub usage: StripUse,
}

fn is_flat(u: &StripUse) -> bool {
    *u == StripUse::Flat
}

impl Strip {
    /// The rows faces may use, `top..bottom`, in layout pixels.
    pub fn used(&self) -> (u32, u32) {
        (
            self.y + self.pad,
            (self.y + self.h)
                .saturating_sub(self.pad)
                .max(self.y + self.pad),
        )
    }
}

/// One sheet of a layout: its color sprite and the sprites of its other maps.
/// Written as a bare `"sprites/x"` when it has only the color.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Sheet {
    pub color: String,
    pub normal: Option<String>,
    pub orm: Option<String>,
    pub height: Option<String>,
}

impl Sheet {
    pub fn map(&self, kind: TrimMap) -> Option<&str> {
        match kind {
            TrimMap::Normal => self.normal.as_deref(),
            TrimMap::Orm => self.orm.as_deref(),
            TrimMap::Height => self.height.as_deref(),
        }
    }

    /// Every sprite of the sheet, the color first.
    pub fn sprites(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.color.as_str())
            .chain(TrimMap::ALL.into_iter().filter_map(|k| self.map(k)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SheetFields {
    color: String,
    #[serde(default, deserialize_with = "crate::anim::bare")]
    normal: Option<String>,
    #[serde(default, deserialize_with = "crate::anim::bare")]
    orm: Option<String>,
    #[serde(default, deserialize_with = "crate::anim::bare")]
    height: Option<String>,
}

impl<'de> Deserialize<'de> for Sheet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Sheet, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Sheet;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("\"sprites/x\" or (color: \"sprites/x\", normal: ..)")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Sheet, E> {
                Ok(Sheet {
                    color: s.to_string(),
                    ..Sheet::default()
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Sheet, A::Error> {
                let f =
                    SheetFields::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(Sheet {
                    color: f.color,
                    normal: f.normal,
                    orm: f.orm,
                    height: f.height,
                })
            }
        }
        d.deserialize_any(V)
    }
}

impl Serialize for Sheet {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if self.normal.is_none() && self.orm.is_none() && self.height.is_none() {
            return s.serialize_str(&self.color);
        }
        let mut st = s.serialize_struct("Sheet", 4)?;
        st.serialize_field("color", &self.color)?;
        for (key, v) in [
            ("normal", &self.normal),
            ("orm", &self.orm),
            ("height", &self.height),
        ] {
            match v {
                Some(v) => st.serialize_field(key, v)?,
                None => st.skip_field(key)?,
            }
        }
        st.end()
    }
}

/// A layout and its sheets.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrimLayout {
    #[serde(default = "first_version")]
    pub version: u32,
    /// Pixels of the sheet the strips are measured in.
    pub size: (u32, u32),
    /// Pixels per metre a face is mapped at.
    pub density: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<TrimMap>,
    pub strips: Vec<Strip>,
    pub sheets: Vec<Sheet>,
}

fn first_version() -> u32 {
    1
}

impl TrimLayout {
    /// Parse and validate a layout.
    pub fn parse(text: &str) -> Result<TrimLayout, String> {
        let layout: TrimLayout = ron::from_str(text).map_err(|e| e.to_string())?;
        let problems = layout.problems();
        if problems.is_empty() {
            Ok(layout)
        } else {
            Err(problems.join("; "))
        }
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
            + "\n"
    }

    /// Everything wrong with the layout as text, each naming what it is about.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.version == 0 || self.version > TRIM_VERSION {
            out.push(format!(
                "version {} is not one this build reads (1..={TRIM_VERSION})",
                self.version
            ));
        }
        let (w, h) = self.size;
        if !(4..=8192).contains(&w) || !(4..=8192).contains(&h) {
            out.push(format!("size ({w}, {h}): each side is 4..=8192 pixels"));
        } else if !w.is_multiple_of(TRIM_ALIGN) || !h.is_multiple_of(TRIM_ALIGN) {
            out.push(format!(
                "size ({w}, {h}): each side is a multiple of {TRIM_ALIGN}"
            ));
        }
        if !(self.density.is_finite() && self.density >= 1.0 && self.density <= 65536.0) {
            out.push(format!(
                "density {}: pixels per metre, 1..=65536",
                self.density
            ));
        }
        for (i, m) in self.maps.iter().enumerate() {
            if self.maps[..i].contains(m) {
                out.push(format!("maps: `{}` is listed twice", m.name()));
            }
        }
        if self.strips.is_empty() {
            out.push("strips: a layout has at least one strip".into());
        }
        if self.strips.len() > MAX_STRIPS {
            out.push(format!("strips: at most {MAX_STRIPS}"));
        }
        for (i, s) in self.strips.iter().enumerate() {
            let name = &s.name;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                out.push(format!(
                    "strip `{name}`: a name is lowercase letters, digits and `_`"
                ));
            }
            if self.strips[..i].iter().any(|o| o.name == *name) {
                out.push(format!("strip `{name}` is declared twice"));
            }
            if s.h == 0 || u64::from(s.y) + u64::from(s.h) > u64::from(h) {
                out.push(format!(
                    "strip `{name}`: y {} + h {} is outside the sheet's {h} rows",
                    s.y, s.h
                ));
                continue;
            }
            if !s.y.is_multiple_of(TRIM_ALIGN) || !s.h.is_multiple_of(TRIM_ALIGN) {
                out.push(format!(
                    "strip `{name}`: y {} and h {} are multiples of {TRIM_ALIGN} \
                     (compression blocks)",
                    s.y, s.h
                ));
            }
            if u64::from(s.pad) * 2 >= u64::from(s.h) {
                out.push(format!(
                    "strip `{name}`: pad {} leaves no rows of its {} to map onto",
                    s.pad, s.h
                ));
            }
        }
        for (i, a) in self.strips.iter().enumerate() {
            for b in &self.strips[i + 1..] {
                if u64::from(a.y) < u64::from(b.y) + u64::from(b.h)
                    && u64::from(b.y) < u64::from(a.y) + u64::from(a.h)
                {
                    out.push(format!("strips `{}` and `{}` overlap", a.name, b.name));
                }
            }
        }
        if self.sheets.is_empty() {
            out.push("sheets: a layout has at least one sheet".into());
        }
        // Two sheets may share a map (the same reliefs), never a color.
        let mut colors: Vec<&str> = Vec::new();
        for sheet in &self.sheets {
            let color = &sheet.color;
            for kind in TrimMap::ALL {
                match (self.maps.contains(&kind), sheet.map(kind)) {
                    (true, None) => out.push(format!(
                        "sheet `{color}`: the layout has a `{}` map and this sheet none",
                        kind.name()
                    )),
                    (false, Some(_)) => out.push(format!(
                        "sheet `{color}`: a `{}` map the layout's `maps` does not list",
                        kind.name()
                    )),
                    _ => {}
                }
            }
            let mut own: Vec<&str> = Vec::new();
            for sprite in sheet.sprites() {
                if !sprite.starts_with("sprites/") || sprite.len() == "sprites/".len() {
                    out.push(format!(
                        "sheet `{color}`: `{sprite}` is not a sprite's logical path (sprites/<name>)"
                    ));
                }
                if own.contains(&sprite) {
                    out.push(format!("sheet `{color}`: `{sprite}` is used twice"));
                }
                own.push(sprite);
            }
            if colors.contains(&color.as_str()) {
                out.push(format!("sheet `{color}`: `{color}` is used twice"));
            }
            colors.push(color);
        }
        for sheet in &self.sheets {
            for map in TrimMap::ALL.into_iter().filter_map(|k| sheet.map(k)) {
                if map != sheet.color && colors.contains(&map) {
                    out.push(format!(
                        "sheet `{}`: `{map}` is a color sheet, so no map",
                        sheet.color
                    ));
                }
            }
        }
        out
    }

    pub fn strip(&self, name: &str) -> Option<&Strip> {
        self.strips.iter().find(|s| s.name == name)
    }

    /// The sheet whose color is `sprite`.
    pub fn sheet_of(&self, sprite: &str) -> Option<&Sheet> {
        self.sheets.iter().find(|s| s.color == sprite)
    }

    /// The sheet whose color sprite has the baked handle `id`.
    pub fn sheet_of_id(&self, id: u32) -> Option<&Sheet> {
        self.sheets
            .iter()
            .find(|s| trino_core::asset_id(&s.color) == id)
    }

    /// The first mip level at which bilinear sampling inside a strip's used
    /// rows reads rows of another strip, on a copy of the sheet `scale` times
    /// the layout's size (1 = the PC's). `None`: no level of the chain does.
    ///
    /// Level `L` averages `2^L` rows of the sheet into one, on a grid from
    /// the sheet's top, and a sample at row `v` reads the two level rows
    /// around `v / 2^L - 0.5`. For a strip on that grid this is the first
    /// `L` with `2^(L-1) > pad`. The sheet wraps: above row 0 is its bottom.
    pub fn bleed_level(&self, strip: &Strip, scale: f64, levels: u32) -> Option<u32> {
        let sheet_h = f64::from(self.size.1) * scale;
        let (y, h, pad) = (
            f64::from(strip.y) * scale,
            f64::from(strip.h) * scale,
            f64::from(strip.pad) * scale,
        );
        if h >= sheet_h {
            return None; // it wraps onto itself
        }
        const EPS: f64 = 1e-9;
        (0..levels).find(|&level| {
            let t = f64::from(1u32 << level.min(31));
            let first = ((y + pad) / t - 0.5 + EPS).floor();
            let at = (y + h - pad) / t - 0.5;
            let last = if (at - at.round()).abs() < EPS {
                at.round()
            } else {
                at.floor() + 1.0
            };
            first * t < y - EPS || (last + 1.0) * t > y + h + EPS
        })
    }
}

/// How far from the camera a head-on surface shows mip `level` with one texel
/// of it per pixel: `density` texels per metre, on a picture `lines` tall with
/// a vertical field of view of `fov_y_deg`. Trilinear filtering starts
/// mixing `level` in from the distance of `level - 1`.
pub fn level_distance(level: u32, density: f64, lines: u32, fov_y_deg: f64) -> f64 {
    let half = (fov_y_deg.to_radians() * 0.5).tan();
    f64::from(1u32 << level.min(31)) * f64::from(lines) / (2.0 * half * density)
}

/// Every layout of a project (`<root>/assets/trims/*.trim.ron`), by name, and
/// what could not be read. Both lists are in name order.
pub fn load_layouts(root: &Path) -> (Vec<(String, TrimLayout)>, Vec<String>) {
    let mut layouts = Vec::new();
    let mut errors = Vec::new();
    let dir = root.join(TRIM_DIR);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(TRIM_SUFFIX))
        })
        .collect();
    files.sort();
    for path in files {
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = file.trim_end_matches(TRIM_SUFFIX).to_string();
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| TrimLayout::parse(&t))
        {
            Ok(l) => layouts.push((name, l)),
            Err(e) => errors.push(format!("{TRIM_DIR}/{file}: {e}")),
        }
    }
    let mut owners: Vec<(&str, &str)> = Vec::new();
    for (name, layout) in &layouts {
        for sprite in layout.sheets.iter().map(|s| s.color.as_str()) {
            match owners.iter().find(|(s, _)| *s == sprite) {
                Some((_, first)) => errors.push(format!(
                    "{TRIM_DIR}/{name}{TRIM_SUFFIX}: `{sprite}` is already a sheet of `{first}`"
                )),
                None => owners.push((sprite, name)),
            }
        }
    }
    (layouts, errors)
}

/// The layout `sprite` is a color sheet of, by name, and that layout's color
/// sheets: what a sheet swap offers, and no other texture (issue #369).
pub fn sheets_for<'a>(
    layouts: &'a [(String, TrimLayout)],
    sprite: &str,
) -> Option<(&'a str, Vec<&'a str>)> {
    let (name, layout) = layouts.iter().find(|(_, l)| l.sheet_of(sprite).is_some())?;
    let sheets = layout.sheets.iter().map(|s| s.color.as_str()).collect();
    Some((name.as_str(), sheets))
}

/// A triangle of a mesh: positions in metres and UVs as the engine samples
/// them (0..1 spans the sheet, V down).
#[derive(Clone, Copy, Debug)]
pub struct TrimTriangle {
    /// The face's number, as the tool that made the list counts.
    pub face: usize,
    pub positions: [[f32; 3]; 3],
    pub uvs: [[f32; 2]; 3],
}

/// What is wrong with one face.
#[derive(Clone, Debug, PartialEq)]
pub enum FaceProblem {
    /// Its rows reach into two strips or more.
    Across(Vec<String>),
    /// It uses the padding rows of a strip.
    Padding(String),
    /// It leaves its strip into rows no strip has.
    Leaves(String),
    /// No strip at all.
    Outside,
    /// The picture is this many times longer one way than the other.
    Stretch(String, f64),
    /// Pixels per metre, far from the layout's.
    Density(String, f64),
}

impl FaceProblem {
    /// The face takes another strip's pixels (or none's): the gate fails.
    pub fn is_error(&self) -> bool {
        !matches!(self, FaceProblem::Stretch(..) | FaceProblem::Density(..))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FaceIssue {
    pub face: usize,
    /// The triangle's middle, to find it in a model.
    pub at: [f32; 3],
    pub problem: FaceProblem,
}

impl FaceIssue {
    pub fn message(&self, density: f32) -> String {
        let [x, y, z] = self.at;
        let what = match &self.problem {
            FaceProblem::Across(s) => format!(
                "lies across strips {}",
                s.iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
            FaceProblem::Padding(s) => format!("uses the padding of strip `{s}`"),
            FaceProblem::Leaves(s) => format!("leaves strip `{s}` into rows of no strip"),
            FaceProblem::Outside => "is on no strip".into(),
            FaceProblem::Stretch(s, r) => {
                format!("on strip `{s}` is stretched {r:.2} to 1")
            }
            FaceProblem::Density(s, d) => format!(
                "on strip `{s}` is mapped at {d:.0} px/m, the layout's density is {density}"
            ),
        };
        format!("face {} at ({x:.2}, {y:.2}, {z:.2}) {what}", self.face)
    }
}

/// How many times the longer axis may exceed the shorter one.
pub const STRETCH_LIMIT: f64 = 1.25;
/// A face's density within this factor of the layout's is not reported.
pub const DENSITY_LIMIT: f64 = 4.0 / 3.0;

/// The faces of `triangles` that do not sit on one strip of `layout`, or sit
/// there stretched or far from its density. Also the number of faces on each
/// strip (in the layout's order), those without a problem of the first kind.
pub fn check_faces(
    layout: &TrimLayout,
    triangles: impl Iterator<Item = TrimTriangle>,
) -> (Vec<FaceIssue>, Vec<usize>) {
    let mut issues = Vec::new();
    let mut count = vec![0usize; layout.strips.len()];
    let (w, h) = (f64::from(layout.size.0), f64::from(layout.size.1));
    // Half a texel: exporters round UVs, and a border is a border.
    const EPS: f64 = 0.5;
    for tri in triangles {
        let p = tri.positions.map(|p| p.map(f64::from));
        let at: [f32; 3] = std::array::from_fn(|k| ((p[0][k] + p[1][k] + p[2][k]) / 3.0) as f32);
        let mut uv = tri.uvs.map(|t| [f64::from(t[0]) * w, f64::from(t[1]) * h]);
        // A sheet repeats: bring the face's middle onto the first copy.
        let turns = ((uv[0][1] + uv[1][1] + uv[2][1]) / 3.0 / h).floor();
        for t in &mut uv {
            t[1] -= turns * h;
        }
        let lo = uv.iter().map(|t| t[1]).fold(f64::INFINITY, f64::min);
        let hi = uv.iter().map(|t| t[1]).fold(f64::NEG_INFINITY, f64::max);
        let mut add = |problem| {
            issues.push(FaceIssue {
                face: tri.face,
                at,
                problem,
            });
        };
        let mut touched: Vec<usize> = Vec::new();
        for turn in [-h, 0.0, h] {
            for (i, s) in layout.strips.iter().enumerate() {
                let (a, b) = (f64::from(s.y) + turn, f64::from(s.y + s.h) + turn);
                // A face of no height (U only) counts where it lies.
                let over = if hi - lo <= EPS {
                    lo >= a && lo < b
                } else {
                    hi.min(b) - lo.max(a) > EPS
                };
                if over && !touched.contains(&i) {
                    touched.push(i);
                }
            }
        }
        let strip = match touched.as_slice() {
            [] => {
                add(FaceProblem::Outside);
                continue;
            }
            &[i] => i,
            many => {
                let mut many = many.to_vec();
                many.sort_unstable();
                add(FaceProblem::Across(
                    many.iter()
                        .map(|&i| layout.strips[i].name.clone())
                        .collect(),
                ));
                continue;
            }
        };
        let s = &layout.strips[strip];
        // The copy of the strip the face is on.
        let middle = (lo + hi) * 0.5;
        let turn = [-h, 0.0, h]
            .into_iter()
            .find(|t| middle >= f64::from(s.y) + t && middle <= f64::from(s.y + s.h) + t)
            .unwrap_or(0.0);
        let (a, b) = (f64::from(s.y) + turn, f64::from(s.y + s.h) + turn);
        if lo < a - EPS || hi > b + EPS {
            add(FaceProblem::Leaves(s.name.clone()));
            continue;
        }
        let (top, bottom) = s.used();
        if lo < f64::from(top) + turn - EPS || hi > f64::from(bottom) + turn + EPS {
            add(FaceProblem::Padding(s.name.clone()));
            continue;
        }
        count[strip] += 1;
        if s.usage == StripUse::Bevel {
            continue;
        }
        let Some((long, short)) = texels_per_metre(p, uv) else {
            continue; // a face with no area
        };
        if short <= 0.0 || long / short > STRETCH_LIMIT {
            let ratio = if short > 0.0 { long / short } else { 999.0 };
            add(FaceProblem::Stretch(s.name.clone(), ratio));
        }
        let density = (long * short).sqrt();
        let want = f64::from(layout.density);
        if density > want * DENSITY_LIMIT || density * DENSITY_LIMIT < want {
            add(FaceProblem::Density(s.name.clone(), density));
        }
    }
    (issues, count)
}

/// The two singular values (largest first) of the map from a triangle's plane,
/// in metres, to its texels. `None` for a triangle with no area.
fn texels_per_metre(p: [[f64; 3]; 3], uv: [[f64; 2]; 3]) -> Option<(f64, f64)> {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let l1 = dot(e1, e1).sqrt();
    if l1 < 1e-6 {
        return None;
    }
    let along = dot(e2, e1) / l1;
    let across = (dot(e2, e2) - along * along).max(0.0).sqrt();
    if across < 1e-6 {
        return None;
    }
    // [t1 t2] * [[l1, along], [0, across]]^-1
    let t1 = [uv[1][0] - uv[0][0], uv[1][1] - uv[0][1]];
    let t2 = [uv[2][0] - uv[0][0], uv[2][1] - uv[0][1]];
    let a = t1[0] / l1;
    let c = t1[1] / l1;
    let b = (t2[0] - a * along) / across;
    let d = (t2[1] - c * along) / across;
    let q = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    let root = (q * q - 4.0 * det * det).max(0.0).sqrt();
    let long = ((q + root) * 0.5).sqrt();
    let short = ((q - root) * 0.5).max(0.0).sqrt();
    Some((long, short))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"(
        size: (512, 512), density: 256,
        strips: [
            (name: "cornice", y: 0, h: 128, pad: 8),
            (name: "plank", y: 128, h: 128, pad: 8),
            (name: "bevel", y: 448, h: 32, pad: 4, use: Bevel),
        ],
        sheets: ["sprites/trim_stone", "sprites/trim_wood"],
    )"#;

    fn layout() -> TrimLayout {
        TrimLayout::parse(TEXT).unwrap()
    }

    #[test]
    fn a_layout_round_trips() {
        let l = layout();
        assert_eq!(l.strips[2].usage, StripUse::Bevel);
        assert_eq!(l.sheets[1].color, "sprites/trim_wood");
        assert_eq!(TrimLayout::parse(&l.to_ron()).unwrap(), l);
        let with_maps = TrimLayout::parse(
            r#"(size: (64, 64), density: 64, maps: [normal, height],
                strips: [(name: "a", y: 0, h: 64)],
                sheets: [(color: "sprites/a", normal: "sprites/a_n", height: "sprites/a_h")])"#,
        )
        .unwrap();
        assert_eq!(with_maps.sheets[0].normal.as_deref(), Some("sprites/a_n"));
        assert_eq!(TrimLayout::parse(&with_maps.to_ron()).unwrap(), with_maps);
    }

    #[test]
    fn mistakes_name_what_is_wrong() {
        let err = |from: &str, to: &str| TrimLayout::parse(&TEXT.replace(from, to)).unwrap_err();
        assert!(err("y: 128, h: 128", "y: 124, h: 128").contains("`cornice` and `plank` overlap"));
        assert!(err("y: 128, h: 128", "y: 130, h: 128").contains("multiples of 4"));
        assert!(err("y: 448, h: 32", "y: 496, h: 32").contains("outside the sheet"));
        assert!(err("pad: 4,", "pad: 16,").contains("leaves no rows"));
        assert!(err("\"plank\"", "\"cornice\"").contains("declared twice"));
        assert!(err("density: 256", "density: 0").contains("density"));
        assert!(err("\"sprites/trim_wood\"", "\"sprites/trim_stone\"").contains("used twice"));
        assert!(err("\"sprites/trim_wood\"", "\"trim_wood\"").contains("logical path"));
        assert!(err("strips:", "maps: [normal], strips:").contains("has a `normal` map"),);
        assert!(err("pad: 8),", "pad: 8, paint: 1),").contains("paint"));
    }

    #[test]
    fn two_sheets_may_share_a_map_never_a_color() {
        let text = r#"(size: (64, 64), density: 64, maps: [normal],
            strips: [(name: "a", y: 0, h: 32, pad: 4)],
            sheets: [(color: "sprites/a", normal: "sprites/n"),
                     (color: "sprites/b", normal: "sprites/n")])"#;
        TrimLayout::parse(text).unwrap();
        let err =
            |from: &str, to: &str| TrimLayout::parse(&text.replacen(from, to, 1)).unwrap_err();
        assert!(err("\"sprites/n\")", "\"sprites/b\")").contains("is a color sheet"));
        assert!(err("\"sprites/n\")", "\"sprites/a\")").contains("used twice"));
        assert!(err("\"sprites/b\"", "\"sprites/a\"").contains("used twice"));
    }

    #[test]
    fn bleeding_starts_at_the_level_the_padding_gives() {
        let l = layout();
        let cornice = l.strip("cornice").unwrap();
        // pad 8: level 4 is still clean, level 5 reads the row above.
        assert_eq!(l.bleed_level(cornice, 1.0, 8), Some(5));
        assert_eq!(l.bleed_level(cornice, 1.0, 5), None);
        // pad 4: level 4.
        assert_eq!(l.bleed_level(l.strip("bevel").unwrap(), 1.0, 8), Some(4));
        // At an eighth, pad 8 is one texel (level 2), pad 4 half of one
        // (level 1).
        assert_eq!(l.bleed_level(cornice, 0.125, 5), Some(2));
        assert_eq!(l.bleed_level(l.strip("bevel").unwrap(), 0.125, 5), Some(1));
        // At a sixteenth, pad 4 is a quarter texel: level 0 already.
        assert_eq!(l.bleed_level(l.strip("bevel").unwrap(), 0.0625, 5), Some(0));
        // A strip that is the whole sheet has no neighbour.
        let whole = TrimLayout::parse(
            r#"(size: (64, 64), density: 64, strips: [(name: "a", y: 0, h: 64)],
                sheets: ["sprites/a"])"#,
        )
        .unwrap();
        assert_eq!(whole.bleed_level(&whole.strips[0], 1.0, 5), None);
    }

    #[test]
    fn the_distance_of_a_level() {
        // 1080 lines, 90 degrees: a pixel at d metres is d/540 m; at 270 px/m
        // level 0 is 1:1 at 2 m.
        assert!((level_distance(0, 270.0, 1080, 90.0) - 2.0).abs() < 1e-9);
        assert!((level_distance(3, 270.0, 1080, 90.0) - 16.0).abs() < 1e-9);
    }

    /// A 1 m wide, `height` m tall face on rows `v0..v1` of the 512 sheet.
    fn face(face: usize, height: f32, v0: f32, v1: f32) -> [TrimTriangle; 2] {
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, height, 0.0],
            [0.0, height, 0.0],
        ];
        let (a, b) = (v0 / 512.0, v1 / 512.0);
        let t = [[0.0, b], [0.5, b], [0.5, a], [0.0, a]];
        let tri = |i: [usize; 3], f| TrimTriangle {
            face: f,
            positions: i.map(|i| p[i]),
            uvs: i.map(|i| t[i]),
        };
        [tri([0, 1, 2], face), tri([0, 2, 3], face + 1)]
    }

    fn problems(height: f32, v0: f32, v1: f32) -> Vec<FaceProblem> {
        check_faces(&layout(), face(0, height, v0, v1).into_iter())
            .0
            .into_iter()
            .map(|i| i.problem)
            .collect()
    }

    #[test]
    fn faces_are_judged_against_the_strips() {
        // 112 used rows at 256 px/m: 0.4375 m.
        assert_eq!(problems(0.4375, 8.0, 120.0), []);
        // The same one sheet lower and one higher: a sheet repeats.
        assert_eq!(problems(0.4375, 520.0, 632.0), []);
        assert_eq!(problems(0.4375, -376.0, -264.0), []);
        let across = FaceProblem::Across(vec!["cornice".into(), "plank".into()]);
        assert_eq!(problems(0.4375, 72.0, 184.0), vec![across.clone(), across]);
        let padding = FaceProblem::Padding("cornice".into());
        assert_eq!(problems(0.4375, 0.0, 112.0), vec![padding.clone(), padding]);
        let outside = FaceProblem::Outside;
        assert_eq!(problems(0.25, 288.0, 352.0), vec![outside.clone(), outside]);
        // Twice as tall with the same rows: stretched, and at a density of
        // 256/sqrt(2).
        let two = problems(0.875, 8.0, 120.0);
        assert!(
            matches!(&two[0], FaceProblem::Stretch(s, r) if s == "cornice" && (r - 2.0).abs() < 0.01),
            "{two:?}"
        );
        assert!(
            matches!(&two[1], FaceProblem::Density(_, d) if (d - 181.0).abs() < 1.0),
            "{two:?}"
        );
        // A bevel's height is the strip's whatever the face's width.
        assert_eq!(problems(0.03, 452.0, 476.0), []);
        let (_, count) = check_faces(&layout(), face(0, 0.4375, 136.0, 248.0).into_iter());
        assert_eq!(count, [0, 2, 0]);
    }

    #[test]
    fn a_problem_names_face_and_strip() {
        let (issues, _) = check_faces(&layout(), face(6, 0.4375, 72.0, 184.0).into_iter());
        let m = issues[0].message(256.0);
        assert!(
            m.starts_with("face 6 at (0.67, 0.15, 0.00) lies across strips `cornice` and `plank`"),
            "{m}"
        );
        assert!(issues[0].problem.is_error());
    }

    #[test]
    fn layouts_load_by_name_and_a_sprite_belongs_to_one() {
        let dir = tempfile::tempdir().unwrap();
        let trims = dir.path().join(TRIM_DIR);
        std::fs::create_dir_all(&trims).unwrap();
        std::fs::write(trims.join("b.trim.ron"), TEXT).unwrap();
        std::fs::write(trims.join("a.trim.ron"), TEXT).unwrap();
        std::fs::write(trims.join("c.trim.ron"), "(").unwrap();
        let (layouts, errors) = load_layouts(dir.path());
        assert_eq!(
            layouts.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(
            errors[0].starts_with("assets/trims/c.trim.ron: "),
            "{errors:?}"
        );
        assert!(
            errors[1].contains("b.trim.ron: `sprites/trim_stone` is already a sheet of `a`"),
            "{errors:?}"
        );
    }
}
