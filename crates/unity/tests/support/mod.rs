//! Pieces the validator's integration tests share: JSON built in code with
//! the number texts the format writes, and the parts of a document that every
//! export holds (a scene's `render_settings`, a full `project.json`).

#![allow(dead_code)]

use trino_unity::json::{Value, n, obj, s};

pub fn num(text: &str) -> Value {
    Value::Num(text.to_string())
}

pub fn nums(texts: &[&str]) -> Value {
    Value::Arr(texts.iter().map(|t| num(t)).collect())
}

pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Arr(items.into_iter().collect())
}

pub fn color(r: &str, g: &str, b: &str) -> Value {
    nums(&[r, g, b, "1"])
}

/// `render_settings` of a scene (§6.4) with every field.
pub fn render_settings() -> Value {
    obj([
        ("fog", Value::Bool(false)),
        ("fog_mode", s("exponential_squared")),
        ("fog_color", color("0.5", "0.5", "0.5")),
        ("fog_density", num("0.01")),
        ("fog_start", num("0")),
        ("fog_end", num("300")),
        ("ambient_mode", s("skybox")),
        ("ambient_sky", color("0.2", "0.3", "0.5")),
        ("ambient_equator", color("0.1", "0.1", "0.1")),
        ("ambient_ground", color("0.05", "0.05", "0.05")),
        ("ambient_intensity", num("1")),
        ("skybox", Value::Null),
        ("sun", Value::Null),
        ("subtractive_shadow_color", color("0.42", "0.478", "0.627")),
        ("reflection_mode", s("skybox")),
        ("reflection_intensity", num("1")),
        ("reflection_bounces", n(1)),
        ("custom_reflection", Value::Null),
    ])
}

pub mod universe;
