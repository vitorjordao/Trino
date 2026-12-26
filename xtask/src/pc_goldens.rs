//! `[test] pc_goldens` in `trino.toml` (issue #202): the frames a project's
//! own tests compare through `trino_runner_pc::golden`. The comparison is
//! the tests'; this checks that each listed golden really went through one,
//! by the lines the tests leave in the file `TRINO_GOLDEN_LOG` names.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::project::Project;

pub struct Log {
    path: PathBuf,
    names: Vec<String>,
}

impl Log {
    /// An empty log for the run about to start; `None` when the project
    /// lists no PC golden.
    pub fn begin(project: &Project) -> Result<Option<Log>, String> {
        let names = project.test.pc_goldens.clone();
        if names.is_empty() {
            return Ok(None);
        }
        // Absolute: each test binary runs in its own package's folder.
        let path = std::path::absolute(project.root.join("target/pc-goldens.log"))
            .map_err(|e| e.to_string())?;
        let at = |e: std::io::Error| format!("{}: {e}", path.display());
        std::fs::create_dir_all(path.parent().unwrap()).map_err(at)?;
        std::fs::write(&path, "").map_err(at)?;
        Ok(Some(Log { path, names }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// After tests that passed: what became of each listed golden.
    pub fn finish(&self) -> ExitCode {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let require_gpu = std::env::var_os("TRINO_REQUIRE_GPU").is_some();
        match verdict(&self.names, &text, require_gpu) {
            Ok(msg) => {
                println!("[pc] {msg}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("[pc] TEST FAIL: {e}");
                ExitCode::FAILURE
            }
        }
    }
}

/// `log` holds what the tests did. A machine without a GPU skips its goldens,
/// unless `require_gpu`.
fn verdict(names: &[String], log: &str, require_gpu: bool) -> Result<String, String> {
    let done = |what: &str, name: &str| log.lines().any(|l| l == format!("{what} pc/{name}"));
    let missing: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| !done("compared", n) && !done("blessed", n))
        .collect();
    if missing.is_empty() {
        let blessed = names.iter().filter(|n| done("blessed", n)).count();
        return Ok(match blessed {
            0 => format!("{} golden frame(s) match", names.len()),
            n => format!("{n} golden frame(s) blessed: look at them before committing"),
        });
    }
    let missing = missing.join(", ");
    if !require_gpu && log.lines().any(|l| l.starts_with("skipped")) {
        return Ok(format!(
            "golden frames not compared, no GPU adapter here: {missing}"
        ));
    }
    Err(format!(
        "trino.toml [test] pc_goldens: no test compared {missing}. A test does it with \
         trino_runner_pc::golden::Goldens::new(&root, \"pc\").check(\"<name>\", &frame)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_listed_golden_must_have_been_compared() {
        let both = names(&["title", "level"]);
        let log = "compared pc/title\ncompared pc/level\ncompared pc/other\n";
        assert!(verdict(&both, log, true).unwrap().contains("2 golden"));
        // One left out, one whose name only begins alike, one of a console.
        for log in [
            "compared pc/title\n",
            "compared pc/title\ncompared pc/level2\n",
            "compared pc/title\ncompared n64/level\n",
            "",
        ] {
            let e = verdict(&both, log, false).unwrap_err();
            assert!(e.contains("no test compared") && e.contains("level"), "{e}");
        }
        let blessed = "blessed pc/title\nblessed pc/level\n";
        assert!(verdict(&both, blessed, true).unwrap().contains("2 golden"));
    }

    #[test]
    fn a_machine_without_a_gpu_says_so_unless_one_is_required() {
        let one = names(&["title"]);
        let log = "skipped: no GPU adapter\n";
        let msg = verdict(&one, log, false).unwrap();
        assert!(
            msg.contains("not compared") && msg.contains("title"),
            "{msg}"
        );
        assert!(verdict(&one, log, true).is_err());
    }
}
