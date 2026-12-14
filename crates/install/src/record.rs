//! `install.txt`: what a managed install was made from.

use std::path::{Path, PathBuf};

/// The installer's record, saved as `key = value` lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallRecord {
    /// The managed checkout.
    pub engine: PathBuf,
    /// The branch it follows (`main` by default).
    pub channel: String,
    /// Where `origin` points.
    pub url: String,
    /// The `cargo` the build uses (the launcher puts its folder on `PATH`).
    pub cargo: Option<PathBuf>,
    /// The checkout's HEAD when it was last installed or updated.
    pub commit: String,
    /// The commit the editor binary was built from, written only after a
    /// build succeeded. Empty when no build ran (`--no-build`). A HEAD that
    /// differs from it is an update whose build never finished.
    pub built: String,
    /// When that was (Unix seconds).
    pub installed_unix: u64,
}

impl InstallRecord {
    /// The record as text.
    pub fn to_text(&self) -> String {
        let mut s =
            String::from("# Written by `cargo xtask install`; `cargo xtask update` keeps it.\n");
        s.push_str(&format!("engine = {}\n", self.engine.display()));
        s.push_str(&format!("channel = {}\n", self.channel));
        s.push_str(&format!("url = {}\n", self.url));
        if let Some(c) = &self.cargo {
            s.push_str(&format!("cargo = {}\n", c.display()));
        }
        s.push_str(&format!("commit = {}\n", self.commit));
        if !self.built.is_empty() {
            s.push_str(&format!("built = {}\n", self.built));
        }
        s.push_str(&format!("installed_unix = {}\n", self.installed_unix));
        s
    }

    /// Parse the text. Unknown keys, comments and bad lines are ignored; a
    /// record without an `engine` is `None`; a missing channel is `main`.
    pub fn parse(text: &str) -> Option<InstallRecord> {
        let mut r = InstallRecord {
            engine: PathBuf::new(),
            channel: String::new(),
            url: String::new(),
            cargo: None,
            commit: String::new(),
            built: String::new(),
            installed_unix: 0,
        };
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "engine" => r.engine = PathBuf::from(value),
                "channel" => r.channel = value.to_string(),
                "url" => r.url = value.to_string(),
                "cargo" if !value.is_empty() => r.cargo = Some(PathBuf::from(value)),
                "commit" => r.commit = value.to_string(),
                "built" => r.built = value.to_string(),
                "installed_unix" => r.installed_unix = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        if r.engine.as_os_str().is_empty() {
            return None;
        }
        if r.channel.is_empty() {
            r.channel = "main".into();
        }
        Some(r)
    }

    /// Read the record at `path`; `None` when it is missing or has no engine.
    pub fn load(path: &Path) -> Option<InstallRecord> {
        InstallRecord::parse(&std::fs::read_to_string(path).ok()?)
    }

    /// Write the record (a temporary file renamed over the old one).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::managed::write_file(path, &self.to_text(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> InstallRecord {
        InstallRecord {
            engine: PathBuf::from("/data/trino/engine"),
            channel: "feat/x".into(),
            url: "https://example.com/Trino.git".into(),
            cargo: Some(PathBuf::from("/home/u/.cargo/bin/cargo")),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            built: "0123456789abcdef0123456789abcdef01234567".into(),
            installed_unix: 1_790_000_000,
        }
    }

    #[test]
    fn the_text_round_trips() {
        let r = sample();
        assert_eq!(InstallRecord::parse(&r.to_text()), Some(r));
        let none = InstallRecord {
            cargo: None,
            built: String::new(),
            ..sample()
        };
        assert!(!none.to_text().contains("built"));
        assert_eq!(InstallRecord::parse(&none.to_text()), Some(none));
    }

    #[test]
    fn unknown_keys_and_bad_lines_are_ignored() {
        let r = InstallRecord::parse(
            "# comment\nnonsense\nfuture = 1\n  engine =  /e with space/engine \n=x\ninstalled_unix = soon\n",
        )
        .unwrap();
        assert_eq!(r.engine, Path::new("/e with space/engine"));
        assert_eq!(r.channel, "main");
        assert_eq!(r.installed_unix, 0);
        assert!(r.cargo.is_none());
        assert!(InstallRecord::parse("channel = main\n").is_none());
        assert!(InstallRecord::parse("").is_none());
    }

    #[test]
    fn a_value_may_hold_an_equals_sign() {
        let r = InstallRecord::parse("engine = /e\nurl = https://h/p?a=b\n").unwrap();
        assert_eq!(r.url, "https://h/p?a=b");
    }
}
