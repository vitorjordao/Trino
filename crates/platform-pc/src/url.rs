//! [`Platform::open_url`](trino_core::Platform::open_url) on the PC (issue
//! #200): the address goes to the system's default-browser launcher, which is
//! a program of its own (`xdg-open`, `open`, `rundll32`), never a shell, so
//! nothing in the address is ever read as a command. The address has passed
//! [`trino_core::url::check`] before it gets here.
//!
//! The launcher sits behind [`UrlOpener`] so a test, a headless run or a
//! host with a store overlay can answer instead.

use std::process::{Command, Stdio};
use trino_core::OpenUrlError;

/// Something that opens an address for the player.
pub trait UrlOpener {
    /// Hand `url` (already checked) to the system. `Ok` once it was
    /// handed over; the page loads on its own time.
    fn open(&mut self, url: &str) -> Result<(), OpenUrlError>;
}

/// The operating systems with a launcher of their own; a test picks one
/// whatever it runs on ([`launcher`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    /// Linux and the BSDs: `xdg-open`.
    Unix,
    /// macOS: `open`.
    MacOs,
    /// Windows: the URL protocol handler, through `rundll32`.
    Windows,
}

impl Os {
    /// The OS this build runs on.
    pub const fn current() -> Os {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Unix
        }
    }
}

/// The program and arguments that open `url` on `os`. No shell is involved,
/// so `&`, `;`, `$` and quotes in the address stay data. (`cmd /c start`
/// would read `&` as a second command, which is why Windows goes through
/// `url.dll` instead.)
pub fn launcher(os: Os, url: &str) -> (&'static str, Vec<String>) {
    match os {
        Os::Unix => ("xdg-open", vec![url.to_string()]),
        Os::MacOs => ("open", vec![url.to_string()]),
        Os::Windows => (
            "rundll32",
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        ),
    }
}

/// Runs a launcher program with the address as its last argument.
#[derive(Clone, Debug)]
pub struct CommandOpener {
    program: String,
    args: Vec<String>,
}

impl CommandOpener {
    /// The default browser's launcher on this OS.
    pub fn system() -> CommandOpener {
        let (program, args) = launcher(Os::current(), "");
        // Keep the program and its fixed arguments; the address is appended.
        let mut args = args;
        args.pop();
        CommandOpener {
            program: program.to_string(),
            args,
        }
    }

    /// Any launcher: `program` with `args`, then the address.
    pub fn new(program: impl Into<String>, args: Vec<String>) -> CommandOpener {
        CommandOpener {
            program: program.into(),
            args,
        }
    }
}

impl UrlOpener for CommandOpener {
    fn open(&mut self, url: &str) -> Result<(), OpenUrlError> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| OpenUrlError::Failed)?;
        // Reap it: a launcher that exits must not stay a zombie for the
        // game's whole run.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// Accepts every address and opens nothing: headless runs, whose machine
/// is nobody's.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullOpener;

impl UrlOpener for NullOpener {
    fn open(&mut self, _url: &str) -> Result<(), OpenUrlError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_os_gets_its_launcher_with_the_address_as_one_argument() {
        let url = "https://example.com/?a=1&b=2;c=$d";
        assert_eq!(launcher(Os::Unix, url), ("xdg-open", vec![url.to_string()]));
        assert_eq!(launcher(Os::MacOs, url), ("open", vec![url.to_string()]));
        let (prog, args) = launcher(Os::Windows, url);
        assert_eq!(prog, "rundll32");
        assert_eq!(args, ["url.dll,FileProtocolHandler", url]);
    }

    #[test]
    fn the_system_opener_is_this_os_launcher_without_the_address() {
        let o = CommandOpener::system();
        let (prog, args) = launcher(Os::current(), "x");
        assert_eq!(o.program, prog);
        assert_eq!(o.args, args[..args.len() - 1]);
    }

    #[test]
    fn a_missing_launcher_is_failed_not_a_panic() {
        let mut o = CommandOpener::new("/nonexistent/trino-launcher", vec![]);
        assert_eq!(o.open("https://example.com/"), Err(OpenUrlError::Failed));
    }

    /// The address reaches the launcher as one argument, untouched: a
    /// script that writes its arguments to a file proves it with a hostile
    /// address and no shell in between.
    #[cfg(unix)]
    #[test]
    fn the_address_reaches_the_program_as_data() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args.txt");
        let script = dir.path().join("launcher.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let url = "https://example.com/?a=1&b=2;touch${IFS}pwned";
        let mut o = CommandOpener::new(script.to_string_lossy(), vec!["--new-tab".into()]);
        assert_eq!(o.open(url), Ok(()));
        let mut got = String::new();
        for _ in 0..200 {
            got = std::fs::read_to_string(&out).unwrap_or_default();
            if got.lines().count() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(got, format!("--new-tab\n{url}\n"));
        assert!(!dir.path().join("pwned").exists());
    }

    #[test]
    fn the_null_opener_accepts_and_does_nothing() {
        assert_eq!(NullOpener.open("https://example.com/"), Ok(()));
    }
}
