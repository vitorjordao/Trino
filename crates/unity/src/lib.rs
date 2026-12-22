//! Reading and validating a Unity export (`trino-unity-export` v1).
//!
//! The format is `docs/unity/EXPORT_FORMAT.md`; the exporter that writes it
//! is the Unity package in `tools/unity/exporter/`. This crate is the other
//! side, for host tools only (no dependencies, std):
//!
//! - [`json`]: the format's JSON, parsed so its canonical form can be
//!   checked (numbers keep their text), and the canonical writer.
//! - [`tuxb`]: the binary container of meshes and clip samples.
//! - [`sha256`]: the hash that names a binary.
//! - [`export`]: a folder as data ([`Export`], [`Document`]), references
//!   resolved.
//! - [`check`]: the validator behind `cargo xtask unity check-export`
//!   (§12.2), which fails on the first group with errors and names the file
//!   and the id.
//!
//! The importer (`cargo xtask unity import`, #173) reads an export through
//! the same types.

pub mod check;
pub mod export;
pub mod json;
pub mod sha256;
pub mod tuxb;

pub use check::{Issue, Options, Report, Summary, check};
pub use export::{Document, Export, Reference, Resolved};
pub use json::Value;
