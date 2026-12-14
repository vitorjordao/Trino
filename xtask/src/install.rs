//! `cargo xtask install | update | uninstall`: a managed install of the
//! editor that follows `main` (crate `trino-install`, shared with the
//! editor's own update check).
//!
//! The install is a clone the installer owns, never the checkout xtask runs
//! in. `TRINO_INSTALL_ROOT=<dir>` puts every path under `<dir>` (tests, dry
//! runs). With `--json` stdout holds one JSON object and nothing else:
//! progress and the build's output go to stderr.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use trino_install::{
    Applied, Build, Change, InstallOptions, InstallRecord, Layout, Probe, UpdateStatus,
    check_install, default_cargo, engine_state, git, install, uninstall, update_install,
};

pub const USAGE: &str = "\
usage: cargo xtask install [--channel <branch>] [--from <url|path>] [--no-desktop] [--no-build] [--json]
       cargo xtask install status [--json]
       cargo xtask update [--check] [--no-build] [--json]
       cargo xtask uninstall [--keep-engine]";

/// `no_build` is `--no-build`, which `main` parses for every command.
pub fn run(repo_root: &Path, cmd: &str, rest: &[&str], no_build: bool) -> ExitCode {
    match dispatch(repo_root, cmd, rest, no_build) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask {cmd}: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Args<'a> {
    rest: &'a [&'a str],
}

impl<'a> Args<'a> {
    fn flag(&self, name: &str) -> bool {
        self.rest.contains(&name)
    }

    fn value(&self, name: &str) -> Result<Option<&'a str>, String> {
        match self.rest.iter().position(|a| *a == name) {
            None => Ok(None),
            Some(i) => self
                .rest
                .get(i + 1)
                .filter(|v| !v.starts_with("--"))
                .map(|v| Some(*v))
                .ok_or_else(|| format!("{name} needs a value")),
        }
    }

    /// Fails on anything that is not one of `flags` (valued ones listed in
    /// `valued`) or a leading `sub` word.
    fn check(&self, flags: &[&str], valued: &[&str], sub: &[&str]) -> Result<(), String> {
        let mut skip = false;
        for (i, a) in self.rest.iter().enumerate() {
            if skip {
                skip = false;
            } else if valued.contains(a) {
                skip = true;
            } else if flags.contains(a) || (i == 0 && sub.contains(a)) {
            } else {
                return Err(format!("unexpected argument `{a}`\n{USAGE}"));
            }
        }
        Ok(())
    }
}

fn dispatch(repo_root: &Path, cmd: &str, rest: &[&str], no_build: bool) -> Result<(), String> {
    let args = Args { rest };
    let json = args.flag("--json");
    match cmd {
        "install" if rest.first() == Some(&"status") => {
            args.check(&["--json"], &[], &["status"])?;
            status(&layout()?, json)
        }
        "install" => {
            args.check(&["--json", "--no-desktop"], &["--channel", "--from"], &[])?;
            do_install(repo_root, &args, no_build, json)
        }
        "update" => {
            args.check(&["--json", "--check"], &[], &[])?;
            if args.flag("--check") {
                update_check(&layout()?, json)
            } else {
                do_update(&layout()?, no_build, json)
            }
        }
        "uninstall" => {
            args.check(&["--keep-engine"], &[], &[])?;
            do_uninstall(&layout()?, args.flag("--keep-engine"))
        }
        _ => Err(USAGE.into()),
    }
}

fn layout() -> Result<Layout, String> {
    match std::env::var_os("TRINO_INSTALL_ROOT").filter(|v| !v.is_empty()) {
        Some(root) => Ok(Layout::at(&PathBuf::from(root))),
        None => Layout::for_user().ok_or_else(|| {
            "cannot tell where to install: no home folder in the environment".into()
        }),
    }
}

fn say(text: &str) {
    eprintln!("  {text}");
}

fn print_json(v: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into())
    );
}

fn path_json(p: &Path) -> Value {
    json!(p.display().to_string())
}

fn do_install(repo_root: &Path, args: &Args, no_build: bool, json: bool) -> Result<(), String> {
    let layout = layout()?;
    let channel = args.value("--channel")?.unwrap_or("main").to_string();
    let url = match args.value("--from")? {
        Some(u) => u.to_string(),
        None => git::remote_url(repo_root).map_err(|e| {
            format!("cannot tell where to clone the engine from ({e}); pass --from <url|path>")
        })?,
    };
    let cargo = default_cargo();
    let opts = InstallOptions {
        url,
        channel,
        cargo: cargo.clone(),
        build: if no_build {
            Build::Skip
        } else {
            Build::Cargo { cargo }
        },
        desktop: !args.flag("--no-desktop"),
    };
    let rec = install(&opts, &layout, &mut |l| say(l))?;
    if json {
        let mut v = install_json(&layout, &rec);
        v["built"] = json!(!no_build);
        print_json(&v);
        return Ok(());
    }
    println!(
        "Installed the Trino editor ({} @ {}).",
        rec.channel,
        rec.commit.chars().take(7).collect::<String>()
    );
    println!("  checkout:    {}", layout.engine.display());
    println!("  launcher:    {}", layout.launcher.display());
    if let Some(d) = layout.desktop_entry().filter(|d| d.is_file()) {
        println!("  menu entry:  {}", d.display());
    }
    if no_build {
        println!("The editor is not built yet: `cargo xtask update` builds it.");
    }
    let on_path = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d == layout.bin_dir));
    println!(
        "Start it with `trino-editor`{} or \"Trino Editor\" in the application menu.",
        if on_path {
            String::new()
        } else {
            format!(" (add {} to your PATH first)", layout.bin_dir.display())
        }
    );
    println!("Update it with `cargo xtask update`, remove it with `cargo xtask uninstall`.");
    Ok(())
}

fn install_json(layout: &Layout, rec: &InstallRecord) -> Value {
    json!({
        "installed": true,
        "engine": path_json(&rec.engine),
        "channel": rec.channel,
        "url": rec.url,
        "commit": rec.commit,
        "cargo": rec.cargo.as_deref().map(path_json),
        "installed_unix": rec.installed_unix,
        "launcher": path_json(&layout.launcher),
        "desktop_entry": layout.desktop_entry().filter(|d| d.is_file()).map(|d| path_json(&d)),
        "editor": path_json(&layout.editor_binary()),
        "editor_built": layout.editor_binary().is_file(),
    })
}

/// What is installed, from the record and the checkout (no network).
fn status(layout: &Layout, json: bool) -> Result<(), String> {
    let Some(rec) = InstallRecord::load(&layout.record) else {
        if json {
            print_json(&json!({
                "installed": false,
                "record": path_json(&layout.record),
            }));
        } else {
            println!(
                "The Trino editor is not installed here (no {}). Install it with `cargo xtask install`.",
                layout.record.display()
            );
        }
        return Ok(());
    };
    let state = engine_state(&rec.engine);
    if json {
        let mut v = install_json(layout, &rec);
        match &state {
            Ok(s) => {
                v["head"] = json!(s.commit);
                v["short"] = json!(s.short);
                v["branch"] = json!(s.branch);
                v["dirty"] = json!(s.dirty);
                v["date"] = json!(s.date);
                v["subject"] = json!(s.subject);
            }
            Err(e) => v["error"] = json!(e),
        }
        print_json(&v);
        return Ok(());
    }
    println!("Trino editor, installed from {}", rec.url);
    println!("  checkout:  {}", rec.engine.display());
    println!("  channel:   {}", rec.channel);
    match state {
        Ok(s) => {
            println!("  version:   {} {} {}", s.short, s.date, s.subject);
            if s.dirty {
                println!("  warning:   the checkout has uncommitted changes");
            }
        }
        Err(e) => println!("  checkout:  unreadable ({e})"),
    }
    println!(
        "  editor:    {}",
        if layout.editor_binary().is_file() {
            "built"
        } else {
            "not built"
        }
    );
    println!("  launcher:  {}", layout.launcher.display());
    Ok(())
}

fn change_json(c: &Change) -> Value {
    json!({ "short": c.short, "date": c.date, "subject": c.subject })
}

fn status_json(rec: &InstallRecord, s: &UpdateStatus) -> Value {
    json!({
        "installed": true,
        "channel": s.channel,
        "state": s.state.as_str(),
        "current": s.current,
        "latest": s.latest,
        "behind": s.behind,
        "ahead": s.ahead,
        "changes": s.changes.iter().map(change_json).collect::<Vec<_>>(),
        "dirty": s.dirty,
        "branch": s.branch,
        "engine": path_json(&rec.engine),
    })
}

fn update_check(layout: &Layout, json: bool) -> Result<(), String> {
    let (rec, s) = check_install(layout, Probe::Fetch)?;
    if json {
        print_json(&status_json(&rec, &s));
        return Ok(());
    }
    use trino_install::UpdateState::*;
    match s.state {
        UpToDate => println!("The editor is up to date ({}).", s.channel),
        Ahead => println!(
            "The checkout is {} commit(s) ahead of {}: nothing to update.",
            s.ahead.unwrap_or(0),
            s.channel
        ),
        ChannelGone => println!("origin has no branch `{}` any more.", s.channel),
        NeedsBuild => println!(
            "The checkout is up to date ({}), but the editor was not built from it: \
             the last update did not finish. Run `cargo xtask update` to build it.",
            s.channel
        ),
        Available => {
            let n = s
                .behind
                .map_or(String::new(), |n| format!("{n} new commit(s) on "));
            println!("An update is available: {n}{}.", s.channel);
            for c in &s.changes {
                println!("  {} {} {}", c.short, c.date, c.subject);
            }
            println!("Run `cargo xtask update` to install it.");
        }
    }
    if s.dirty {
        println!(
            "Note: the checkout has uncommitted changes; an update refuses until they are gone."
        );
    }
    Ok(())
}

fn do_update(layout: &Layout, no_build: bool, json: bool) -> Result<(), String> {
    let rec = InstallRecord::load(&layout.record).ok_or_else(|| {
        format!(
            "no install record at {}; run `cargo xtask install`",
            layout.record.display()
        )
    })?;
    let build = if no_build {
        Build::Skip
    } else {
        Build::Cargo {
            cargo: rec.cargo.clone().unwrap_or_else(default_cargo),
        }
    };
    let applied = update_install(layout, build, &mut |l| say(l))?;
    let channel = InstallRecord::load(&layout.record).map_or(rec.channel, |r| r.channel);
    if json {
        print_json(&applied_json(&channel, &applied));
        return Ok(());
    }
    if applied.changed {
        println!(
            "Updated the editor {} -> {} ({channel}).",
            applied.from, applied.to
        );
        for c in &applied.changes {
            println!("  {} {} {}", c.short, c.date, c.subject);
        }
    } else {
        println!("The editor is up to date ({channel}).");
    }
    Ok(())
}

fn applied_json(channel: &str, a: &Applied) -> Value {
    json!({
        "channel": channel,
        "changed": a.changed,
        "from": a.from,
        "to": a.to,
        "changes": a.changes.iter().map(change_json).collect::<Vec<_>>(),
    })
}

fn do_uninstall(layout: &Layout, keep_engine: bool) -> Result<(), String> {
    let removed = uninstall(layout, keep_engine)?;
    if removed.is_empty() {
        println!("Nothing to remove.");
    }
    for p in &removed {
        println!("removed {}", p.display());
    }
    Ok(())
}
