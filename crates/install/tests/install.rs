//! The managed install end to end, offline: a bare "remote" repository in a
//! scratch folder under `target/test-projects/`, a fake engine tree in it,
//! the install in a `Layout::at` root, `sh` as the build.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use trino_install::{
    Applied, ApplyOptions, Build, InstallOptions, InstallRecord, Layout, Probe, UpdateState, apply,
    check, check_install, engine_state, install, is_managed, uninstall, update_install,
};

/// A scratch folder under `target/test-projects` (never the system temp dir).
fn scratch() -> TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-projects")
        .canonicalize()
        .unwrap_or_else(|_| {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-projects");
            std::fs::create_dir_all(&p).unwrap();
            p.canonicalize().unwrap()
        });
    tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(root)
        .unwrap()
}

/// git with a fixed identity and dates; panics on failure, returns stdout.
fn gitc(dir: &Path, date_n: u32, args: &[&str]) -> String {
    let date = format!("2026-01-{:02}T12:00:00Z", date_n.clamp(1, 28));
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The "remote": a bare repository and a working tree that pushes to it.
struct Remote {
    bare: PathBuf,
    work: PathBuf,
    n: u32,
}

impl Remote {
    fn new(root: &Path) -> Remote {
        let bare = root.join("remote.git");
        let work = root.join("work");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        gitc(&bare, 1, &["init", "--bare", "-b", "main"]);
        // Partial clones need the server to allow filters.
        gitc(&bare, 1, &["config", "uploadpack.allowFilter", "true"]);
        gitc(&work, 1, &["init", "-b", "main"]);
        gitc(
            &work,
            1,
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );
        // A tiny engine tree.
        for (path, text) in [
            ("README.md", "fake engine\n"),
            ("Cargo.toml", "[workspace]\n"),
            ("crates/editor/src/main.rs", "fn main() {}\n"),
        ] {
            let p = work.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let icon = work.join("crates/editor/assets/icon.png");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(icon, b"\x89PNG fake").unwrap();
        let mut r = Remote { bare, work, n: 1 };
        r.commit_files(&[], "initial");
        r
    }

    /// A commit on the current branch of the working tree, pushed.
    fn commit(&mut self, file: &str, text: &str, subject: &str) {
        self.commit_files(&[(file, text)], subject);
    }

    fn commit_files(&mut self, files: &[(&str, &str)], subject: &str) {
        self.n += 1;
        for (f, t) in files {
            std::fs::write(self.work.join(f), t).unwrap();
        }
        gitc(&self.work, self.n, &["add", "-A"]);
        gitc(
            &self.work,
            self.n,
            &["commit", "-m", subject, "--allow-empty"],
        );
        let branch = gitc(&self.work, self.n, &["branch", "--show-current"]);
        gitc(&self.work, self.n, &["push", "origin", &branch]);
    }

    fn tip(&self, branch: &str) -> String {
        gitc(
            &self.bare,
            1,
            &["rev-parse", &format!("refs/heads/{branch}")],
        )
    }

    fn url(&self) -> String {
        format!("file://{}", self.bare.display())
    }
}

struct Fixture {
    _tmp: TempDir,
    remote: Remote,
    layout: Layout,
    cargo: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = scratch();
    let remote = Remote::new(tmp.path());
    let layout = Layout::at(&tmp.path().join("home"));
    let cargo = tmp.path().join("fakecargo/bin/cargo");
    Fixture {
        _tmp: tmp,
        remote,
        layout,
        cargo,
    }
}

fn build_ok() -> Build {
    Build::Command(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p target/release && echo built >> target/release/trino-editor".into(),
    ])
}

fn build_fails() -> Build {
    Build::Command(vec!["sh".into(), "-c".into(), "echo boom; exit 1".into()])
}

impl Fixture {
    fn opts(&self, channel: &str) -> InstallOptions {
        InstallOptions {
            url: self.remote.url(),
            channel: channel.into(),
            cargo: self.cargo.clone(),
            build: build_ok(),
            desktop: true,
        }
    }

    fn install(&self, channel: &str) -> InstallRecord {
        install(&self.opts(channel), &self.layout, &mut |_| {}).expect("install")
    }

    fn engine(&self) -> &Path {
        &self.layout.engine
    }

    fn head(&self) -> String {
        gitc(self.engine(), 1, &["rev-parse", "HEAD"])
    }

    fn refs(&self) -> String {
        gitc(self.engine(), 1, &["for-each-ref"])
    }

    /// How many times the build ran (it appends a line each time).
    fn builds(&self) -> usize {
        std::fs::read_to_string(self.layout.editor_binary())
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }

    fn apply(&self, build: Build, force: bool) -> Result<Applied, String> {
        apply(
            self.engine(),
            "main",
            &ApplyOptions { build, force },
            &mut |_| {},
        )
    }
}

#[test]
fn install_writes_the_checkout_launcher_menu_entry_and_record() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let mut lines = Vec::new();
    let rec = install(&f.opts("main"), &f.layout, &mut |l| {
        lines.push(l.to_string())
    })
    .unwrap();
    assert!(lines.iter().any(|l| l.contains("cloning")), "{lines:?}");

    assert_eq!(InstallRecord::load(&f.layout.record), Some(rec.clone()));
    assert_eq!(rec.channel, "main");
    assert_eq!(rec.commit, f.remote.tip("main"));
    assert_eq!(rec.engine, f.layout.engine);
    assert_eq!(rec.cargo.as_deref(), Some(f.cargo.as_path()));
    assert_eq!(f.head(), rec.commit);
    assert_eq!(f.builds(), 1);

    let mode = std::fs::metadata(&f.layout.launcher)
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0, "the launcher is executable");
    let sh = std::fs::read_to_string(&f.layout.launcher).unwrap();
    assert!(sh.contains(&f.layout.engine.display().to_string()), "{sh}");
    assert!(
        sh.contains(&format!("{}:$PATH", f.cargo.parent().unwrap().display())),
        "{sh}"
    );
    assert!(sh.contains(&f.layout.editor_binary().display().to_string()));

    let desktop = std::fs::read_to_string(f.layout.desktop_entry().unwrap()).unwrap();
    assert!(desktop.contains("Name=Trino Editor"));
    assert!(desktop.contains(&f.layout.launcher.display().to_string()));
    assert_eq!(
        std::fs::read(f.layout.icon().unwrap()).unwrap(),
        b"\x89PNG fake"
    );

    assert!(is_managed(&f.layout, f.engine()));
    assert!(!is_managed(&f.layout, f.layout.data_dir.as_path()));
}

#[test]
fn install_without_a_desktop_or_a_build_writes_only_the_rest() {
    let f = fixture();
    let rec = install(
        &InstallOptions {
            desktop: false,
            build: Build::Skip,
            ..f.opts("main")
        },
        &f.layout,
        &mut |_| {},
    )
    .unwrap();
    assert!(f.layout.launcher.is_file());
    assert!(!f.layout.desktop_entry().unwrap().exists());
    assert!(!f.layout.editor_binary().exists());
    assert_eq!(rec.commit, f.remote.tip("main"));
}

#[test]
fn installing_again_retargets_the_checkout() {
    let mut f = fixture();
    f.install("main");
    f.remote.commit("a.txt", "two", "second");
    let rec = f.install("main");
    assert_eq!(rec.commit, f.remote.tip("main"));
    assert_eq!(f.head(), rec.commit);
    assert_eq!(f.builds(), 2);
}

#[test]
fn the_check_tells_up_to_date_from_available() {
    let mut f = fixture();
    f.install("main");
    let s = check(f.engine(), "main", Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::UpToDate);
    assert_eq!(s.current, s.latest);
    assert!(s.changes.is_empty() && !s.dirty);
    assert_eq!(s.branch.as_deref(), Some("main"));

    f.remote.commit("a.txt", "two", "add two");
    let before = f.refs();
    let s = check(f.engine(), "main", Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::Available);
    assert_eq!(s.latest, f.remote.tip("main"));
    assert_eq!(s.behind, None);
    assert!(s.changes.is_empty());
    assert_eq!(f.refs(), before, "a remote probe writes nothing");

    let s = check(f.engine(), "main", Probe::Fetch).unwrap();
    assert_eq!(s.state, UpdateState::Available);
    assert_eq!((s.behind, s.ahead), (Some(1), Some(0)));
    assert_eq!(s.changes.len(), 1);
    assert_eq!(s.changes[0].subject, "add two");
    assert_eq!(s.changes[0].date, "2026-01-03");
    assert_eq!(s.latest, f.remote.tip("main"));
    // The checkout itself did not move.
    assert_ne!(f.head(), s.latest);
}

#[test]
fn apply_fast_forwards_builds_and_then_has_nothing_to_do() {
    let mut f = fixture();
    f.install("main");
    let old = f.head();
    f.remote.commit("a.txt", "two", "add two");
    f.remote.commit("b.txt", "three", "add three");

    let mut lines = Vec::new();
    let a = apply(
        f.engine(),
        "main",
        &ApplyOptions {
            build: build_ok(),
            force: false,
        },
        &mut |l| lines.push(l.to_string()),
    )
    .unwrap();
    assert!(a.changed);
    assert_eq!(a.from, old[..7]);
    assert_eq!(a.to, f.remote.tip("main")[..7]);
    assert_eq!(a.changes.len(), 2);
    assert_eq!(a.changes[0].subject, "add three");
    assert_eq!(f.head(), f.remote.tip("main"));
    assert_eq!(f.builds(), 2);
    assert!(lines.iter().any(|l| l.contains("building")), "{lines:?}");
    assert!(!engine_state(f.engine()).unwrap().dirty);

    let b = f.apply(build_ok(), false).unwrap();
    assert!(!b.changed);
    assert_eq!(f.builds(), 2, "nothing to do, nothing built");
}

#[test]
fn a_dirty_tree_is_refused_and_left_alone() {
    let mut f = fixture();
    f.install("main");
    let old = f.head();
    f.remote.commit("a.txt", "two", "add two");
    std::fs::write(f.engine().join("README.md"), "edited\n").unwrap();
    // An untracked file is not a change.
    std::fs::write(f.engine().join("scratch.txt"), "x").unwrap();

    let e = f.apply(build_ok(), true).unwrap_err();
    assert!(e.contains("README.md"), "{e}");
    assert_eq!(f.head(), old);
    assert_eq!(f.builds(), 1);
    assert!(engine_state(f.engine()).unwrap().dirty);
    assert!(install(&f.opts("main"), &f.layout, &mut |_| {}).is_err());
}

#[test]
fn a_failed_build_rolls_the_checkout_back() {
    let mut f = fixture();
    f.install("main");
    let old = f.head();
    f.remote.commit("a.txt", "two", "add two");

    let e = f.apply(build_fails(), false).unwrap_err();
    assert!(e.contains("boom"), "{e}");
    assert_eq!(f.head(), old);
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "main");
    assert!(!engine_state(f.engine()).unwrap().dirty);
    assert!(!f.engine().join("a.txt").exists());

    // The next try, with a build that works, lands.
    let a = f.apply(build_ok(), false).unwrap();
    assert!(a.changed);
    assert_eq!(f.head(), f.remote.tip("main"));
}

#[test]
fn a_failed_build_restores_a_detached_head_too() {
    let mut f = fixture();
    f.install("main");
    let old = f.head();
    gitc(f.engine(), 1, &["checkout", "--detach"]);
    f.remote.commit("a.txt", "two", "add two");
    assert!(f.apply(build_fails(), true).is_err());
    assert_eq!(f.head(), old);
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "");
}

#[test]
fn a_diverged_checkout_needs_force() {
    let mut f = fixture();
    f.install("main");
    std::fs::write(f.engine().join("mine.txt"), "mine").unwrap();
    gitc(f.engine(), 5, &["add", "mine.txt"]);
    gitc(f.engine(), 5, &["commit", "-m", "mine"]);
    let mine = f.head();
    f.remote.commit("a.txt", "two", "add two");

    let s = check(f.engine(), "main", Probe::Fetch).unwrap();
    assert_eq!(s.state, UpdateState::Available);
    assert_eq!((s.behind, s.ahead), (Some(1), Some(1)));

    let e = f.apply(build_ok(), false).unwrap_err();
    assert!(e.contains("update by hand"), "{e}");
    assert_eq!(f.head(), mine);
    assert_eq!(f.builds(), 1);

    let a = f.apply(build_ok(), true).unwrap();
    assert!(a.changed);
    assert_eq!(f.head(), f.remote.tip("main"));
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "main");
}

#[test]
fn another_branch_is_moved_only_with_force() {
    let mut f = fixture();
    f.install("main");
    gitc(f.engine(), 1, &["checkout", "-b", "wip"]);
    let wip = f.head();
    f.remote.commit("a.txt", "two", "add two");
    let e = f.apply(build_ok(), false).unwrap_err();
    assert!(e.contains("wip"), "{e}");
    assert_eq!(f.head(), wip);
    f.apply(build_ok(), true).unwrap();
    assert_eq!(f.head(), f.remote.tip("main"));
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "main");
}

#[test]
fn local_commits_on_top_of_the_tip_are_ahead_and_not_applied() {
    let f = fixture();
    f.install("main");
    std::fs::write(f.engine().join("mine.txt"), "mine").unwrap();
    gitc(f.engine(), 5, &["add", "mine.txt"]);
    gitc(f.engine(), 5, &["commit", "-m", "mine"]);
    let mine = f.head();

    let s = check(f.engine(), "main", Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::Ahead);
    assert_eq!((s.behind, s.ahead), (Some(0), Some(1)));
    let a = f.apply(build_ok(), true).unwrap();
    assert!(!a.changed);
    assert_eq!(f.head(), mine);
    assert_eq!(f.builds(), 1);
}

#[test]
fn a_deleted_channel_switches_the_install_to_main() {
    let mut f = fixture();
    // feat/x branches off, then main moves on.
    gitc(&f.remote.work, 2, &["checkout", "-b", "feat/x"]);
    f.remote.commit("x.txt", "x", "feature work");
    gitc(&f.remote.work, 3, &["checkout", "main"]);
    f.remote.commit("a.txt", "two", "main moves on");

    let rec = f.install("feat/x");
    assert_eq!(rec.channel, "feat/x");
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "feat/x");
    let (r, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(r.channel, "feat/x");
    assert_eq!(s.state, UpdateState::UpToDate);

    gitc(&f.remote.bare, 1, &["branch", "-D", "feat/x"]);
    let (r, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(r.channel, "main");
    assert_eq!(s.channel, "main");
    assert_eq!(s.latest, f.remote.tip("main"));
    assert_eq!(
        InstallRecord::load(&f.layout.record).unwrap().channel,
        "main",
        "the switch is saved"
    );

    // And updating lands on main.
    let a = update_install(&f.layout, build_ok(), &mut |_| {}).unwrap();
    assert!(a.changed);
    assert_eq!(f.head(), f.remote.tip("main"));
    let rec = InstallRecord::load(&f.layout.record).unwrap();
    assert_eq!(rec.commit, f.head());
    assert_eq!(rec.channel, "main");
    assert_eq!(gitc(f.engine(), 1, &["branch", "--show-current"]), "main");
}

#[test]
fn a_missing_main_is_a_channel_gone_error() {
    let f = fixture();
    f.install("main");
    let s = check(f.engine(), "no-such-branch", Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::ChannelGone);
    assert!(s.latest.is_empty());
    assert!(
        apply(
            f.engine(),
            "no-such-branch",
            &ApplyOptions {
                build: Build::Skip,
                force: true
            },
            &mut |_| {}
        )
        .is_err()
    );
    assert!(check(f.engine(), "--upload-pack=x", Probe::Remote).is_err());
}

#[test]
fn update_install_updates_and_rewrites_the_launcher_and_record() {
    let mut f = fixture();
    let old = f.install("main");
    f.remote.commit("a.txt", "two", "add two");
    std::fs::remove_file(&f.layout.launcher).unwrap();

    let a = update_install(&f.layout, build_ok(), &mut |_| {}).unwrap();
    assert!(a.changed);
    let rec = InstallRecord::load(&f.layout.record).unwrap();
    assert_ne!(rec.commit, old.commit);
    assert_eq!(rec.commit, f.remote.tip("main"));
    assert_eq!(rec.url, old.url);
    assert!(f.layout.launcher.is_file(), "the launcher is back");

    // Nothing new: no change, no build.
    let b = update_install(&f.layout, build_ok(), &mut |_| {}).unwrap();
    assert!(!b.changed);
    assert_eq!(f.builds(), 2);
}

/// An update stopped while it built (the editor was closed, the machine lost
/// power) leaves the checkout at the new commit and the old binary. The
/// next check says so and the next update builds, though no commit is new.
#[test]
fn an_update_stopped_before_its_build_finished_is_built_again() {
    let mut f = fixture();
    f.install("main");
    f.remote.commit("a.txt", "two", "add two");
    // What a killed update leaves: the fast-forward without the build.
    gitc(f.engine(), 1, &["fetch", "--quiet", "origin"]);
    gitc(
        f.engine(),
        1,
        &["merge", "--quiet", "--ff-only", "origin/main"],
    );
    assert_eq!(f.head(), f.remote.tip("main"));
    assert_eq!(f.builds(), 1);

    let (rec, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::NeedsBuild);
    assert_ne!(rec.built, f.head());

    // `--no-build` leaves it stale; a real update builds and says so.
    let a = update_install(&f.layout, Build::Skip, &mut |_| {}).unwrap();
    assert!(!a.changed);
    let (_, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::NeedsBuild);
    let a = update_install(&f.layout, build_ok(), &mut |_| {}).unwrap();
    assert!(a.changed, "a new editor to restart into");
    assert_eq!(f.builds(), 2);
    let (rec, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::UpToDate);
    assert_eq!(rec.built, f.head());

    // A failed build rolls the checkout back to the commit that was built.
    f.remote.commit("b.txt", "three", "add three");
    assert!(update_install(&f.layout, build_fails(), &mut |_| {}).is_err());
    let (rec, s) = check_install(&f.layout, Probe::Remote).unwrap();
    assert_eq!(s.state, UpdateState::Available);
    assert_eq!(rec.built, f.head());
}

#[test]
fn an_install_without_a_build_gets_its_first_one_from_update() {
    let f = fixture();
    install(
        &InstallOptions {
            build: Build::Skip,
            ..f.opts("main")
        },
        &f.layout,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(f.builds(), 0);
    let a = update_install(&f.layout, build_ok(), &mut |_| {}).unwrap();
    assert!(!a.changed);
    assert_eq!(f.builds(), 1);
}

#[test]
fn uninstall_removes_what_install_wrote() {
    let f = fixture();
    f.install("main");
    let desktop = f.layout.desktop_entry().unwrap();
    let icon = f.layout.icon().unwrap();

    // A checkout outside the data folder is never deleted.
    let outside = scratch();
    std::fs::write(outside.path().join("keep.txt"), "x").unwrap();
    let bad = Layout {
        engine: outside.path().to_path_buf(),
        ..f.layout.clone()
    };
    let e = uninstall(&bad, false).unwrap_err();
    assert!(e.contains("refusing"), "{e}");
    assert!(outside.path().join("keep.txt").exists());
    assert!(f.layout.launcher.exists(), "nothing was removed");
    let same = Layout {
        engine: f.layout.data_dir.clone(),
        ..f.layout.clone()
    };
    assert!(uninstall(&same, false).is_err());
    assert!(f.layout.record.exists());

    // Keeping the engine leaves the clone.
    let kept = uninstall(&f.layout, true).unwrap();
    assert!(kept.contains(&f.layout.launcher) && kept.contains(&desktop) && kept.contains(&icon));
    assert!(f.layout.engine.join(".git").exists());
    assert!(!f.layout.record.exists());

    f.install("main");
    let removed = uninstall(&f.layout, false).unwrap();
    assert!(removed.contains(&f.layout.engine));
    for p in [
        &f.layout.launcher,
        &desktop,
        &icon,
        &f.layout.record,
        &f.layout.engine,
    ] {
        assert!(!p.exists(), "{}", p.display());
    }
    assert!(!is_managed(&f.layout, &f.layout.engine));
    // Nothing left to remove is fine.
    assert!(uninstall(&f.layout, false).unwrap().is_empty());
}

#[test]
fn an_unreachable_remote_is_an_error_not_a_hang() {
    let f = fixture();
    let t = Instant::now();
    let e = install(
        &InstallOptions {
            url: f.layout.data_dir.join("no-such-repo").display().to_string(),
            ..f.opts("main")
        },
        &f.layout,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(e.contains("git"), "{e}");
    assert!(!f.layout.record.exists());

    f.install("main");
    gitc(
        f.engine(),
        1,
        &["remote", "set-url", "origin", "/no/such/remote"],
    );
    assert!(check(f.engine(), "main", Probe::Remote).is_err());
    assert!(check_install(&f.layout, Probe::Fetch).is_err());
    assert!(update_install(&f.layout, build_ok(), &mut |_| {}).is_err());
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}

#[test]
fn without_a_record_there_is_nothing_to_check() {
    let f = fixture();
    let e = check_install(&f.layout, Probe::Remote).unwrap_err();
    assert!(e.contains("cargo xtask install"), "{e}");
    assert!(update_install(&f.layout, Build::Skip, &mut |_| {}).is_err());
}
