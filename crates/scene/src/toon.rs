//! Stylized toon shading in a material file (`ramp:` and `outline:` in
//! `assets/materials/*.material.ron`, issue #400, ADR 0115): serde mirrors of
//! [`trino_core::Ramp`] and [`trino_core::HullOutline`].
//!
//! ```ron
//! (
//!     version: 1,
//!     ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03, bias: Vertex),
//!     outline: (color: "#2a1c20", px: 1.5, width: Vertex),
//! )
//! ```
//!
//! Colors accept either `"#rrggbb"` hex strings or `(r, g, b)` byte triples,
//! and save as `"#rrggbb"`.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use trino_core::{Color, HullOutline, OutlineWidth, Ramp, RampBias};

/// Mirror of [`trino_core::RampBias`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RampBiasDef {
    #[default]
    None,
    Vertex,
}

impl RampBiasDef {
    pub const ALL: [RampBiasDef; 2] = [RampBiasDef::None, RampBiasDef::Vertex];

    pub fn core(self) -> RampBias {
        match self {
            RampBiasDef::None => RampBias::None,
            RampBiasDef::Vertex => RampBias::Vertex,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RampBiasDef::None => "Uniform",
            RampBiasDef::Vertex => "Per-vertex (_RAMP)",
        }
    }
}

/// Mirror of [`trino_core::Ramp`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct RampDef {
    /// Shadow tint multiplied onto the base color below the threshold.
    #[serde(deserialize_with = "de_rgb", serialize_with = "ser_rgb")]
    pub shade: [u8; 3],
    /// Diffuse threshold in `0..=1` (default `0.45`).
    pub at: f32,
    /// Half-width of the smoothstep transition around `at` (`0` = hard edge).
    pub soft: f32,
    /// Uniform threshold or shifted per vertex from TMDL `TOON` (`_RAMP`).
    pub bias: RampBiasDef,
}

impl Default for RampDef {
    fn default() -> Self {
        let d = Ramp::DEFAULT;
        RampDef {
            shade: [d.shade.r, d.shade.g, d.shade.b],
            at: d.at,
            soft: d.soft,
            bias: RampBiasDef::None,
        }
    }
}

impl RampDef {
    pub fn core(self) -> Ramp {
        Ramp {
            shade: Color::rgb(self.shade[0], self.shade[1], self.shade[2]),
            at: self.at,
            soft: self.soft,
            bias: self.bias.core(),
        }
    }

    /// What is out of range, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !(0.0..=1.0).contains(&self.at) {
            out.push(format!("ramp at {} is outside 0..=1", self.at));
        }
        if !(0.0..=1.0).contains(&self.soft) {
            out.push(format!("ramp soft {} is outside 0..=1", self.soft));
        }
        out
    }
}

/// Mirror of [`trino_core::OutlineWidth`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OutlineWidthDef {
    #[default]
    Even,
    Vertex,
}

impl OutlineWidthDef {
    pub const ALL: [OutlineWidthDef; 2] = [OutlineWidthDef::Even, OutlineWidthDef::Vertex];

    pub fn core(self) -> OutlineWidth {
        match self {
            OutlineWidthDef::Even => OutlineWidth::Even,
            OutlineWidthDef::Vertex => OutlineWidth::Vertex,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OutlineWidthDef::Even => "Even",
            OutlineWidthDef::Vertex => "Per-vertex (_LINE)",
        }
    }
}

fn is_default_min_px(v: &f32) -> bool {
    *v == HullOutline::DEFAULT.min_px
}

fn is_default_max_px(v: &f32) -> bool {
    *v == HullOutline::DEFAULT.max_px
}

/// Mirror of [`trino_core::HullOutline`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct HullOutlineDef {
    /// Unlit color of the outline (fog still applies).
    #[serde(deserialize_with = "de_rgb", serialize_with = "ser_rgb")]
    pub color: [u8; 3],
    /// Nominal line width in pixels at 1080p (default `1.5`).
    pub px: f32,
    /// Uniform width or modulated per vertex by TMDL `TOON` (`_LINE`).
    pub width: OutlineWidthDef,
    /// Far / low-resolution floor in screen pixels (default `0.75`).
    #[serde(skip_serializing_if = "is_default_min_px")]
    pub min_px: f32,
    /// Near ceiling in pixels at 1080p (default `4.0`).
    #[serde(skip_serializing_if = "is_default_max_px")]
    pub max_px: f32,
}

impl Default for HullOutlineDef {
    fn default() -> Self {
        let d = HullOutline::DEFAULT;
        HullOutlineDef {
            color: [d.color.r, d.color.g, d.color.b],
            px: d.px,
            width: OutlineWidthDef::Even,
            min_px: d.min_px,
            max_px: d.max_px,
        }
    }
}

impl HullOutlineDef {
    pub fn core(self) -> HullOutline {
        HullOutline {
            color: Color::rgb(self.color[0], self.color[1], self.color[2]),
            px: self.px,
            width: self.width.core(),
            min_px: self.min_px,
            max_px: self.max_px,
        }
    }

    /// What is out of range, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !(0.0..=64.0).contains(&self.px) {
            out.push(format!("outline px {} is outside 0..=64", self.px));
        }
        if !(0.0..=64.0).contains(&self.min_px) {
            out.push(format!("outline min_px {} is outside 0..=64", self.min_px));
        }
        if !(0.0..=64.0).contains(&self.max_px) {
            out.push(format!("outline max_px {} is outside 0..=64", self.max_px));
        }
        if self.min_px.is_finite() && self.max_px.is_finite() && self.max_px < self.min_px {
            out.push(format!(
                "outline max_px {} is smaller than min_px {}",
                self.max_px, self.min_px
            ));
        }
        out
    }
}

/// Parse `"#rrggbb"` (case-insensitive) into `[r, g, b]`.
pub fn parse_hex_rgb(s: &str) -> Result<[u8; 3], String> {
    let hex = s
        .strip_prefix('#')
        .ok_or_else(|| format!("expected `#rrggbb` hex color, got `{s}`"))?;
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(format!("expected `#rrggbb` (6 hex digits), got `{s}`"));
    }
    let byte = |range: std::ops::Range<usize>| {
        u8::from_str_radix(&hex[range], 16).map_err(|_| format!("invalid hex color `{s}`"))
    };
    Ok([byte(0..2)?, byte(2..4)?, byte(4..6)?])
}

/// Format `[r, g, b]` as `"#rrggbb"`.
pub fn format_hex_rgb([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn ser_rgb<S: Serializer>(rgb: &[u8; 3], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format_hex_rgb(*rgb))
}

fn de_rgb<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 3], D::Error> {
    struct Visitor;
    impl<'de> de::Visitor<'de> for Visitor {
        type Value = [u8; 3];
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a `#rrggbb` hex string or `(r, g, b)` byte triple")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<[u8; 3], E> {
            parse_hex_rgb(v).map_err(E::custom)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<[u8; 3], A::Error> {
            let r = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(0, &self))?;
            let g = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(1, &self))?;
            let b = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(2, &self))?;
            Ok([r, g, b])
        }
    }
    d.deserialize_any(Visitor)
}
