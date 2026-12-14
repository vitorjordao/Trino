//! Where a managed install keeps its files.

use std::path::{Path, PathBuf};

/// The OS family a layout follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    /// The OS this binary runs on (anything unix-like but macOS is `Linux`).
    pub fn host() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// The paths of one install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The installer's folder; the managed checkout and the record live in it.
    pub data_dir: PathBuf,
    /// The managed checkout (a git clone of the engine).
    pub engine: PathBuf,
    /// `install.txt` ([`crate::InstallRecord`]).
    pub record: PathBuf,
    /// Where the launcher goes.
    pub bin_dir: PathBuf,
    /// The launcher: a `sh` script, or `trino-editor.cmd` on Windows.
    pub launcher: PathBuf,
    /// Linux: where `trino-editor.desktop` goes.
    pub applications_dir: Option<PathBuf>,
    /// Linux: where the 256x256 icon goes.
    pub icon_dir: Option<PathBuf>,
}

impl Layout {
    /// The current user's layout, or `None` without a home folder.
    pub fn for_user() -> Option<Layout> {
        Layout::resolve(Os::host(), &|key| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
    }

    /// The layout of `os` from an environment lookup (empty values count as
    /// unset). `for_user` with the environment injected, for tests.
    pub fn resolve(os: Os, env: &dyn Fn(&str) -> Option<PathBuf>) -> Option<Layout> {
        let home = || {
            env(if os == Os::Windows {
                "USERPROFILE"
            } else {
                "HOME"
            })
        };
        match os {
            Os::Linux => {
                let home = home()?;
                // The XDG spec ignores a relative base directory.
                let data = env("XDG_DATA_HOME")
                    .filter(|p| p.is_absolute())
                    .unwrap_or_else(|| home.join(".local/share"));
                Some(Layout::build(
                    os,
                    data.join("trino"),
                    home.join(".local/bin"),
                    Some(data.join("applications")),
                    Some(data.join("icons/hicolor/256x256/apps")),
                ))
            }
            Os::MacOs => {
                let home = home()?;
                Some(Layout::build(
                    os,
                    home.join("Library/Application Support/trino"),
                    home.join(".local/bin"),
                    None,
                    None,
                ))
            }
            Os::Windows => {
                let data = env("LOCALAPPDATA")?.join("trino");
                let bin = data.join("bin");
                Some(Layout::build(os, data, bin, None, None))
            }
        }
    }

    /// Everything under `root` (tests, dry runs): `share/trino`, `bin`,
    /// `share/applications` and the icon theme's folder.
    pub fn at(root: &Path) -> Layout {
        Layout::build(
            Os::host(),
            root.join("share/trino"),
            root.join("bin"),
            Some(root.join("share/applications")),
            Some(root.join("share/icons/hicolor/256x256/apps")),
        )
    }

    fn build(
        os: Os,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        applications_dir: Option<PathBuf>,
        icon_dir: Option<PathBuf>,
    ) -> Layout {
        let launcher = bin_dir.join(if os == Os::Windows {
            "trino-editor.cmd"
        } else {
            "trino-editor"
        });
        Layout {
            engine: data_dir.join("engine"),
            record: data_dir.join("install.txt"),
            launcher,
            bin_dir,
            applications_dir,
            icon_dir,
            data_dir,
        }
    }

    /// The built editor inside the managed checkout.
    pub fn editor_binary(&self) -> PathBuf {
        let name = if cfg!(windows) {
            "trino-editor.exe"
        } else {
            "trino-editor"
        };
        self.engine.join("target").join("release").join(name)
    }

    /// `trino-editor.desktop`, where the layout has a menu.
    pub fn desktop_entry(&self) -> Option<PathBuf> {
        self.applications_dir
            .as_ref()
            .map(|d| d.join("trino-editor.desktop"))
    }

    /// The installed icon, where the layout has an icon theme.
    pub fn icon(&self) -> Option<PathBuf> {
        self.icon_dir.as_ref().map(|d| d.join("trino-editor.png"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<PathBuf> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| PathBuf::from(v))
        }
    }

    #[test]
    fn linux_follows_xdg_then_home() {
        let l = Layout::resolve(Os::Linux, &env(&[("HOME", "/home/u")])).unwrap();
        assert_eq!(l.data_dir, Path::new("/home/u/.local/share/trino"));
        assert_eq!(l.engine, Path::new("/home/u/.local/share/trino/engine"));
        assert_eq!(
            l.record,
            Path::new("/home/u/.local/share/trino/install.txt")
        );
        assert_eq!(l.launcher, Path::new("/home/u/.local/bin/trino-editor"));
        assert_eq!(
            l.desktop_entry().unwrap(),
            Path::new("/home/u/.local/share/applications/trino-editor.desktop")
        );
        assert_eq!(
            l.icon().unwrap(),
            Path::new("/home/u/.local/share/icons/hicolor/256x256/apps/trino-editor.png")
        );

        // (An absolute path on the machine running the test: `/data` is
        // relative on Windows, and a relative XDG_DATA_HOME is ignored.)
        let data = if cfg!(windows) { "C:\\data" } else { "/data" };
        let x = Layout::resolve(
            Os::Linux,
            &env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", data)]),
        )
        .unwrap();
        assert_eq!(x.data_dir, Path::new(data).join("trino"));
        assert_eq!(
            x.applications_dir.unwrap(),
            Path::new(data).join("applications")
        );
        assert_eq!(x.launcher, Path::new("/home/u/.local/bin/trino-editor"));

        // A relative XDG_DATA_HOME is ignored; no home, no layout.
        let r = Layout::resolve(
            Os::Linux,
            &env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "rel")]),
        )
        .unwrap();
        assert_eq!(r.data_dir, Path::new("/home/u/.local/share/trino"));
        assert!(Layout::resolve(Os::Linux, &env(&[])).is_none());
    }

    #[test]
    fn macos_and_windows_have_no_menu_entry() {
        let m = Layout::resolve(Os::MacOs, &env(&[("HOME", "/Users/u")])).unwrap();
        assert_eq!(
            m.data_dir,
            Path::new("/Users/u/Library/Application Support/trino")
        );
        assert_eq!(m.launcher, Path::new("/Users/u/.local/bin/trino-editor"));
        assert!(m.applications_dir.is_none() && m.icon().is_none());

        let w = Layout::resolve(Os::Windows, &env(&[("LOCALAPPDATA", "C:/L")])).unwrap();
        assert_eq!(w.data_dir, Path::new("C:/L/trino"));
        assert_eq!(w.bin_dir, Path::new("C:/L/trino/bin"));
        assert_eq!(w.launcher, Path::new("C:/L/trino/bin/trino-editor.cmd"));
        assert!(w.desktop_entry().is_none());
        assert!(Layout::resolve(Os::Windows, &env(&[("HOME", "/h")])).is_none());
    }

    #[test]
    fn at_puts_everything_under_the_root() {
        let l = Layout::at(Path::new("/r"));
        assert_eq!(l.data_dir, Path::new("/r/share/trino"));
        assert_eq!(l.engine, Path::new("/r/share/trino/engine"));
        assert_eq!(l.record, Path::new("/r/share/trino/install.txt"));
        assert_eq!(l.bin_dir, Path::new("/r/bin"));
        assert_eq!(
            l.applications_dir.as_deref(),
            Some(Path::new("/r/share/applications"))
        );
        assert_eq!(
            l.icon_dir.as_deref(),
            Some(Path::new("/r/share/icons/hicolor/256x256/apps"))
        );
        assert!(
            l.editor_binary()
                .starts_with("/r/share/trino/engine/target/release")
        );
    }
}
