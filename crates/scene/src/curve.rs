//! Keyframe curves as text: `<name>.curve.ron` (a [`CurveDef`]), read into the
//! core's [`trino_core::curve`] keys and written as `const` Rust data
//! (`cargo xtask curve export`), so a curve an artist or an agent tunes in a
//! text file evaluates the same on every target (issue #183). The core is
//! `no_std` with no parser: the file is turned into data at build time, and
//! what runs on a console is [`Curve::evaluate`](trino_core::Curve::evaluate)
//! over a `static` array of keys.
//!
//! ```ron
//! (
//!     version: 1,
//!     pre: Clamp,           // optional: Clamp (default), Loop or PingPong
//!     post: Clamp,
//!     keys: [
//!         (time: 0.0, value: 0.0),
//!         (time: 0.4, value: 1.0, out: Flat),
//!         (time: 1.0, value: 0.2, in: Slope(-1.5), out: Step),
//!     ],
//! )
//! ```
//!
//! A key's `in` (the slope arriving) and `out` (the slope leaving) say how
//! it bends, each one of:
//!
//! | Tangent | Meaning |
//! |---|---|
//! | `Auto` (default) | the slope through its neighbours ([`trino_core::curve::auto_tangents`]): a central difference, flat at the first and last key |
//! | `Flat` | zero: an ease in or out |
//! | `Linear` | the straight slope to the previous key (`in`) or the next (`out`); flat at an end |
//! | `Slope(s)` | `s`, value per unit of time |
//! | `Step` | infinite: the segment holds its left key's value until the right key |

use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use trino_core::curve::{CurveKey, Wrap};

/// The file format's version (the first field of every file).
pub const CURVE_VERSION: u32 = 1;
/// A curve file's extension.
pub const CURVE_EXT: &str = ".curve.ron";

/// What a curve does outside its keys.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WrapDef {
    #[default]
    Clamp,
    Loop,
    PingPong,
}

impl From<WrapDef> for Wrap {
    fn from(w: WrapDef) -> Wrap {
        match w {
            WrapDef::Clamp => Wrap::Clamp,
            WrapDef::Loop => Wrap::Loop,
            WrapDef::PingPong => Wrap::PingPong,
        }
    }
}

/// How a key's in or out tangent is chosen (see the module docs).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum TangentDef {
    #[default]
    Auto,
    Flat,
    Linear,
    Slope(f32),
    Step,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KeyDef {
    pub time: f32,
    pub value: f32,
    /// The slope arriving at the key (`in` in the file).
    #[serde(default, rename = "in")]
    pub in_tangent: TangentDef,
    /// The slope leaving the key.
    #[serde(default)]
    pub out: TangentDef,
}

/// A curve file. A RON format an editor may round-trip denies unknown fields.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CurveDef {
    pub version: u32,
    #[serde(default)]
    pub pre: WrapDef,
    #[serde(default)]
    pub post: WrapDef,
    pub keys: Vec<KeyDef>,
}

impl CurveDef {
    pub fn from_ron(text: &str) -> Result<CurveDef, String> {
        let def: CurveDef = ron::from_str(text).map_err(|e| format!("curve parse error: {e}"))?;
        if def.version != CURVE_VERSION {
            return Err(format!(
                "curve version {} (this engine reads {CURVE_VERSION})",
                def.version
            ));
        }
        Ok(def)
    }

    pub fn to_ron(&self) -> String {
        crate::to_ron_pretty(self)
    }

    pub fn load(path: &Path) -> Result<CurveDef, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The core's keys with every tangent resolved. Errors name the key: no
    /// keys, a time or a value that is not finite, times that do not strictly
    /// increase, a `Slope` that is not finite, two keys so far apart that the
    /// slope between them is not.
    pub fn keys(&self) -> Result<Vec<CurveKey>, String> {
        let k = &self.keys;
        if k.is_empty() {
            return Err("a curve needs at least one key".into());
        }
        let finite = |v: f32| v.is_finite();
        for (i, key) in k.iter().enumerate() {
            if !finite(key.time) || !finite(key.value) {
                return Err(format!("key {i}: time and value must be finite"));
            }
            for t in [key.in_tangent, key.out] {
                if matches!(t, TangentDef::Slope(s) if !finite(s)) {
                    return Err(format!("key {i}: a Slope must be finite (use Step)"));
                }
            }
            if i > 0 && key.time <= k[i - 1].time {
                return Err(format!(
                    "key {i}: time {} is not after key {} ({})",
                    key.time,
                    i - 1,
                    k[i - 1].time
                ));
            }
        }
        // (An infinite one would read as a `Step`, a NaN as nothing.)
        let slope = |a: usize, b: usize| {
            let s = (k[b].value - k[a].value) / (k[b].time - k[a].time);
            let far = || format!("key {b}: the slope from key {a} is not a finite number");
            finite(s).then_some(s).ok_or_else(far)
        };
        let n = k.len();
        let resolve = |t: TangentDef, i: usize, toward: Option<usize>| match (t, toward) {
            (TangentDef::Slope(s), _) => Ok(s),
            (TangentDef::Step, _) => Ok(f32::INFINITY),
            (TangentDef::Linear, Some(j)) => slope(i.min(j), i.max(j)),
            (TangentDef::Auto, _) if i > 0 && i + 1 < n => slope(i - 1, i + 1),
            (TangentDef::Flat | TangentDef::Linear | TangentDef::Auto, _) => Ok(0.0),
        };
        let key = |(i, key): (usize, &KeyDef)| {
            let prev = i.checked_sub(1);
            let next = (i + 1 < n).then_some(i + 1);
            let (from, to) = (
                resolve(key.in_tangent, i, prev)?,
                resolve(key.out, i, next)?,
            );
            Ok(CurveKey::new(key.time, key.value, from, to))
        };
        k.iter().enumerate().map(key).collect()
    }

    /// The curve as `no_std` Rust: `<NAME>_KEYS` (a `[CurveKey; N]`) and
    /// `<NAME>` (a `Curve<'static>`), both `const`. `name` is a Rust constant
    /// name (`UPPER_SNAKE_CASE`); `source` is the file name written in the
    /// header, so a reader knows what to edit and `xtask curve export` what to
    /// regenerate.
    pub fn to_rust(&self, name: &str, source: &str) -> Result<String, String> {
        let ok = name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && name.chars().next().is_some_and(|c| !c.is_ascii_digit());
        if !ok {
            return Err(format!(
                "`{name}` is not a constant name (UPPER_SNAKE_CASE)"
            ));
        }
        let keys = self.keys()?;
        let f = |v: f32| {
            if v == f32::INFINITY {
                "f32::INFINITY".to_string()
            } else if v == f32::NEG_INFINITY {
                "f32::NEG_INFINITY".to_string()
            } else {
                format!("{v:?}")
            }
        };
        let wrap = |w: WrapDef| format!("Wrap::{w:?}");
        let mut out = String::new();
        let _ = writeln!(
            out,
            "// @generated from `{source}` by `cargo xtask curve export`: edit that file, not this one."
        );
        let _ = writeln!(out, "use trino_core::curve::{{Curve, CurveKey, Wrap}};\n");
        let _ = writeln!(out, "pub const {name}_KEYS: [CurveKey; {}] = [", keys.len());
        for k in &keys {
            let _ = writeln!(
                out,
                "    CurveKey::new({}, {}, {}, {}),",
                f(k.time),
                f(k.value),
                f(k.in_tangent),
                f(k.out_tangent)
            );
        }
        let _ = writeln!(out, "];\n");
        let _ = writeln!(
            out,
            "pub const {name}: Curve<'static> = Curve::new(&{name}_KEYS, {}, {});",
            wrap(self.pre),
            wrap(self.post)
        );
        Ok(out)
    }
}

/// `<dir>/<stem>.curve.ron` → the constant name `<STEM>` (`size_over_life` →
/// `SIZE_OVER_LIFE`; characters that are not letters or digits become `_`).
pub fn const_name(file: &Path) -> Option<String> {
    let stem = file.file_name()?.to_str()?.strip_suffix(CURVE_EXT)?;
    let name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two keys as far apart as numbers go have no slope between them: one
    /// that is not finite would read as a `Step`, or as nothing.
    #[test]
    fn a_slope_that_is_not_a_number_is_an_error() {
        use TangentDef::*;
        let keys = |tangent, points: &[(f32, f32)]| {
            let key = |&(time, value): &(f32, f32)| KeyDef {
                time,
                value,
                in_tangent: tangent,
                out: tangent,
            };
            CurveDef {
                version: CURVE_VERSION,
                pre: WrapDef::Clamp,
                post: WrapDef::Clamp,
                keys: points.iter().map(key).collect(),
            }
            .keys()
        };
        let far = [(-3e38, -3e38), (0.0, 0.0), (3e38, 3e38)];
        let said = |a, b| {
            Err(format!(
                "key {b}: the slope from key {a} is not a finite number"
            ))
        };
        assert_eq!(keys(Auto, &far), said(0, 2));
        assert_eq!(
            keys(Linear, &[(-3e38, 0.0), (3e38, 1.0)]).unwrap()[0].out_tangent,
            0.0
        );
        assert_eq!(keys(Linear, &[(0.0, 0.0), (1e-30, 1e30)]), said(0, 1));
        for own in [Flat, Step, Slope(1.0)] {
            assert_eq!(
                keys(own, &far).unwrap().len(),
                3,
                "{own:?} asks for no slope"
            );
        }
    }

    const EXAMPLE: &str = r#"(
        version: 1,
        post: Loop,
        keys: [
            (time: 0.0, value: 0.0),
            (time: 1.0, value: 2.0),
            (time: 3.0, value: 6.0, in: Linear, out: Flat),
            (time: 4.0, value: 6.0, in: Slope(-0.5), out: Step),
        ],
    )"#;

    #[test]
    fn a_curve_file_resolves_its_tangents() {
        let def = CurveDef::from_ron(EXAMPLE).unwrap();
        assert_eq!((def.pre, def.post), (WrapDef::Clamp, WrapDef::Loop));
        let k = def.keys().unwrap();
        let t = |i: usize| (k[i].in_tangent, k[i].out_tangent);
        // The first key's Auto is flat.
        assert_eq!(t(0), (0.0, 0.0));
        // Key 1, Auto: (value[2] - value[0]) / (time[2] - time[0]) = 6 / 3 = 2.
        assert_eq!(t(1), (2.0, 2.0));
        // Key 2: in Linear = the slope back to key 1 = (6 - 2) / (3 - 1) = 2; out Flat = 0.
        assert_eq!(t(2), (2.0, 0.0));
        // Key 3: in Slope(-0.5), out Step = infinity.
        assert_eq!(t(3), (-0.5, f32::INFINITY));
        // Linear out at the last key and in at the first are flat.
        let edge = CurveDef::from_ron(
            "(version: 1, keys: [(time: 0, value: 1, in: Linear), (time: 1, value: 3, out: Linear)])",
        )
        .unwrap()
        .keys()
        .unwrap();
        assert_eq!((edge[0].in_tangent, edge[1].out_tangent), (0.0, 0.0));
        // Linear out of key 0 is the chord to key 1.
        let chord = CurveDef::from_ron(
            "(version: 1, keys: [(time: 0, value: 1, out: Linear), (time: 2, value: 5, in: Linear)])",
        )
        .unwrap()
        .keys()
        .unwrap();
        assert_eq!((chord[0].out_tangent, chord[1].in_tangent), (2.0, 2.0));
    }

    #[test]
    fn auto_is_the_cores_auto_tangents() {
        let def = CurveDef::from_ron(
            "(version: 1, keys: [(time: 0, value: 0), (time: 1, value: 1), \
             (time: 3, value: 9), (time: 3.5, value: 4)])",
        )
        .unwrap();
        let mut core: Vec<CurveKey> = def
            .keys
            .iter()
            .map(|k| CurveKey::new(k.time, k.value, 0.0, 0.0))
            .collect();
        trino_core::curve::auto_tangents(&mut core);
        assert_eq!(def.keys().unwrap(), core);
    }

    #[test]
    fn a_bad_file_says_what_is_wrong() {
        let err = |text: &str| CurveDef::from_ron(text).and_then(|d| d.keys()).unwrap_err();
        assert!(err("(version: 2, keys: [(time: 0, value: 0)])").contains("version 2"));
        assert!(err("(version: 1, keys: [])").contains("at least one"));
        assert!(
            err("(version: 1, keys: [(time: 1, value: 0), (time: 1, value: 1)])")
                .contains("key 1: time 1 is not after key 0")
        );
        assert!(
            err("(version: 1, keys: [(time: 0, value: 0, out: Slope(inf))])").contains("finite")
        );
        // A misspelt field is an error, not a silent default.
        assert!(
            err("(version: 1, keys: [(time: 0, value: 0, tangent: Flat)])").contains("tangent")
        );
        assert!(err("(version: 1, wrap: Loop, keys: [(time: 0, value: 0)])").contains("wrap"));
    }

    #[test]
    fn the_file_round_trips() {
        let def = CurveDef::from_ron(EXAMPLE).unwrap();
        assert_eq!(CurveDef::from_ron(&def.to_ron()).unwrap(), def);
    }

    #[test]
    fn export_writes_const_rust_with_the_resolved_keys() {
        let def = CurveDef::from_ron(
            "(version: 1, pre: PingPong, keys: [(time: 0, value: 0, out: Flat), \
             (time: 0.5, value: 1.5, in: Step, out: Slope(0.25))])",
        )
        .unwrap();
        let code = def.to_rust("SIZE", "size.curve.ron").unwrap();
        assert_eq!(
            code,
            "// @generated from `size.curve.ron` by `cargo xtask curve export`: edit that file, not this one.\n\
             use trino_core::curve::{Curve, CurveKey, Wrap};\n\
             \n\
             pub const SIZE_KEYS: [CurveKey; 2] = [\n\
             \x20   CurveKey::new(0.0, 0.0, 0.0, 0.0),\n\
             \x20   CurveKey::new(0.5, 1.5, f32::INFINITY, 0.25),\n\
             ];\n\
             \n\
             pub const SIZE: Curve<'static> = Curve::new(&SIZE_KEYS, Wrap::PingPong, Wrap::Clamp);\n"
        );
        assert!(def.to_rust("size", "x").is_err());
        assert!(def.to_rust("1ST", "x").is_err());
        assert!(def.to_rust("", "x").is_err());
    }

    #[test]
    fn the_constant_name_comes_from_the_file() {
        let n = |p: &str| const_name(Path::new(p));
        assert_eq!(
            n("assets/size_over_life.curve.ron").as_deref(),
            Some("SIZE_OVER_LIFE")
        );
        assert_eq!(n("x/fire-glow.curve.ron").as_deref(), Some("FIRE_GLOW"));
        assert_eq!(n("x/a.ron"), None);
        assert_eq!(n("x/.curve.ron"), None);
    }
}
