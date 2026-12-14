//! A managed install of the Trino editor that follows the engine's `main`
//! branch (or another channel), with an update check and a self-update.
//!
//! The install is a git clone the installer owns (the *managed checkout*,
//! [`Layout::engine`]), never the user's development checkout: updating
//! never touches work in progress. Around it:
//!
//! - [`Layout`]: where everything goes (data folder, launcher, desktop
//!   entry, icon), per OS or under any root for tests;
//! - [`InstallRecord`]: `install.txt`, what was installed from where;
//! - [`check`] / [`apply`]: is `origin/<channel>` ahead of the checkout, and
//!   fast-forward + rebuild with a rollback when the build fails;
//! - [`install`], [`check_install`], [`update_install`], [`uninstall`]: the
//!   managed install on top of those.
//!
//! Everything runs the system's `git` through [`git`], which never waits on
//! a credential prompt and times out; the build runs `cargo` and streams
//! its output to a progress callback. No dependencies.

mod build;
mod layout;
mod managed;
mod record;
mod update;

pub mod git;

pub use build::Build;
pub use layout::{Layout, Os};
pub use managed::{
    InstallOptions, check_install, default_cargo, desktop_entry_text, install, is_managed,
    launcher_text, resolve_cargo, uninstall, update_install,
};
pub use record::InstallRecord;
pub use update::{
    Applied, ApplyOptions, Change, EngineState, Probe, UpdateState, UpdateStatus, apply, check,
    engine_state,
};
