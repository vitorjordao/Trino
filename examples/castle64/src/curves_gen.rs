// @generated from `selftest.curve.ron` by `cargo xtask curve export`: edit that file, not this one.
use trino_core::curve::{Curve, CurveKey, Wrap};

pub const SELFTEST_KEYS: [CurveKey; 5] = [
    CurveKey::new(0.0, 0.0, 0.0, 0.0),
    CurveKey::new(0.25, 1.0, 0.6666666, -1.7142856),
    CurveKey::new(0.6, 0.4, -1.0909091, -1.0909091),
    CurveKey::new(0.8, 0.4, 2.7500002, f32::INFINITY),
    CurveKey::new(1.0, 1.5, 2.0, 0.0),
];

pub const SELFTEST: Curve<'static> = Curve::new(&SELFTEST_KEYS, Wrap::Clamp, Wrap::PingPong);
