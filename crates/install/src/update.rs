//! Is the engine behind `origin/<channel>`, and moving the checkout there.

use std::path::Path;

use crate::build::{self, Build};
use crate::git::{FETCH, LOCAL, LONG, NETWORK, git, git_ok};

/// The checkout's HEAD and whether the tree is clean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineState {
    /// HEAD's full hash.
    pub commit: String,
    /// HEAD's abbreviated hash (7 characters or more).
    pub short: String,
    /// The checked-out branch; `None` when HEAD is detached.
    pub branch: Option<String>,
    /// A tracked file is modified or staged (untracked files don't count).
    pub dirty: bool,
    /// HEAD's committer date, `YYYY-MM-DD`.
    pub date: String,
    /// HEAD's subject line.
    pub subject: String,
}

/// One commit in a change list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub short: String,
    pub date: String,
    pub subject: String,
}

/// How much of the remote an update check looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// `git ls-remote` only: nothing is written to the checkout.
    Remote,
    /// Also fetch the channel, so the counts and the change list are known.
    Fetch,
}

/// Where the checkout stands against the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateState {
    UpToDate,
    /// The checkout holds the channel's tip and more.
    Ahead,
    /// The channel has commits the checkout lacks.
    Available,
    /// `origin` has no such branch (any more).
    ChannelGone,
    /// A managed install whose checkout is at the channel's tip, but whose
    /// editor was built from another commit: an update that was stopped
    /// while it built. Only [`check_install`](crate::check_install) reports
    /// it; an update builds again.
    NeedsBuild,
}

impl UpdateState {
    /// A stable name for JSON and logs.
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateState::UpToDate => "up-to-date",
            UpdateState::Ahead => "ahead",
            UpdateState::Available => "available",
            UpdateState::ChannelGone => "channel-gone",
            UpdateState::NeedsBuild => "needs-build",
        }
    }
}

/// The result of [`check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatus {
    pub channel: String,
    /// The checkout's HEAD (full hash).
    pub current: String,
    /// The channel's tip on the remote (full hash; empty for `ChannelGone`).
    pub latest: String,
    pub state: UpdateState,
    /// Commits on the channel the checkout lacks; `None` when not fetched.
    pub behind: Option<usize>,
    /// Commits in the checkout the channel lacks; `None` when not known.
    pub ahead: Option<usize>,
    /// The new commits, newest first (after a fetch; at most 50).
    pub changes: Vec<Change>,
    pub dirty: bool,
    pub branch: Option<String>,
}

/// What [`apply`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// False when there was nothing to do (no build ran).
    pub changed: bool,
    /// The checkout's HEAD before and after (abbreviated).
    pub from: String,
    pub to: String,
    pub changes: Vec<Change>,
}

/// Options of [`apply`].
#[derive(Clone, Debug)]
pub struct ApplyOptions {
    pub build: Build,
    /// Allow moving a checkout that has its own commits or another branch
    /// (they stay in the reflog). Without it that is an error.
    pub force: bool,
}

fn check_channel(channel: &str) -> Result<(), String> {
    let bad = channel.is_empty()
        || channel.starts_with('-')
        || channel.contains("..")
        || channel.chars().any(|c| c.is_whitespace() || c.is_control());
    if bad {
        Err(format!("`{channel}` is not a branch name"))
    } else {
        Ok(())
    }
}

/// Read the checkout's HEAD, branch and tree state.
pub fn engine_state(engine: &Path) -> Result<EngineState, String> {
    let head = git(
        engine,
        &["log", "-1", "--format=%H%x09%h%x09%cs%x09%s", "HEAD"],
        LOCAL,
    )?;
    let mut f = head.splitn(4, '\t');
    let (Some(commit), Some(short), Some(date)) = (f.next(), f.next(), f.next()) else {
        return Err(format!("cannot read HEAD of {}", engine.display()));
    };
    let subject = f.next().unwrap_or("").to_string();
    let branch = git(engine, &["branch", "--show-current"], LOCAL)?;
    let dirty = !tracked_changes(engine)?.is_empty();
    Ok(EngineState {
        commit: commit.to_string(),
        short: short.to_string(),
        branch: (!branch.is_empty()).then_some(branch),
        dirty,
        date: date.to_string(),
        subject,
    })
}

/// Modified or staged tracked files, as `git status --porcelain` lines.
fn tracked_changes(engine: &Path) -> Result<Vec<String>, String> {
    let out = git(
        engine,
        &["status", "--porcelain", "--untracked-files=no"],
        LOCAL,
    )?;
    Ok(out.lines().map(str::to_string).collect())
}

fn count(engine: &Path, range: &str) -> Result<usize, String> {
    let out = git(engine, &["rev-list", "--count", range], LOCAL)?;
    out.trim()
        .parse()
        .map_err(|_| format!("git rev-list --count {range} printed `{out}`"))
}

/// Compare the checkout with `origin/<channel>`.
///
/// `ls-remote` finds the tip; a tip the checkout already holds is
/// `UpToDate` (equal) or `Ahead` (an ancestor of HEAD). Otherwise it is
/// `Available`, and with [`Probe::Fetch`] the channel is fetched into
/// `refs/remotes/origin/<channel>` and the counts and changes filled in.
pub fn check(engine: &Path, channel: &str, probe: Probe) -> Result<UpdateStatus, String> {
    check_channel(channel)?;
    let st = engine_state(engine)?;
    let full = format!("refs/heads/{channel}");
    let listing = git(engine, &["ls-remote", "origin", &full], NETWORK)?;
    let latest = listing.lines().find_map(|l| {
        let mut p = l.split_whitespace();
        let (hash, name) = (p.next()?, p.next()?);
        (name == full).then(|| hash.to_string())
    });
    let mut s = UpdateStatus {
        channel: channel.to_string(),
        current: st.commit.clone(),
        latest: latest.clone().unwrap_or_default(),
        state: UpdateState::ChannelGone,
        behind: None,
        ahead: None,
        changes: Vec::new(),
        dirty: st.dirty,
        branch: st.branch.clone(),
    };
    let Some(latest) = latest else {
        return Ok(s);
    };
    if latest == st.commit {
        s.state = UpdateState::UpToDate;
        s.behind = Some(0);
        s.ahead = Some(0);
        return Ok(s);
    }
    let held = git_ok(
        engine,
        &["cat-file", "-e", &format!("{latest}^{{commit}}")],
        LOCAL,
    )?;
    if held
        && git_ok(
            engine,
            &["merge-base", "--is-ancestor", &latest, "HEAD"],
            LOCAL,
        )?
    {
        s.state = UpdateState::Ahead;
        s.behind = Some(0);
        s.ahead = Some(count(engine, &format!("{latest}..HEAD"))?);
        return Ok(s);
    }
    s.state = UpdateState::Available;
    if probe == Probe::Fetch {
        let spec = format!("+{full}:refs/remotes/origin/{channel}");
        git(
            engine,
            &["fetch", "--quiet", "--no-tags", "origin", &spec],
            FETCH,
        )?;
        let tracking = format!("origin/{channel}");
        s.latest = git(
            engine,
            &["rev-parse", &format!("refs/remotes/{tracking}")],
            LOCAL,
        )?;
        s.behind = Some(count(engine, &format!("HEAD..{tracking}"))?);
        s.ahead = Some(count(engine, &format!("{tracking}..HEAD"))?);
        s.changes = changes(engine, &format!("HEAD..{tracking}"))?;
    }
    Ok(s)
}

fn changes(engine: &Path, range: &str) -> Result<Vec<Change>, String> {
    let out = git(
        engine,
        &[
            "log",
            "--first-parent",
            "-n",
            "50",
            "--format=%h%x09%cs%x09%s",
            range,
        ],
        LOCAL,
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            Some(Change {
                short: f.next()?.to_string(),
                date: f.next()?.to_string(),
                subject: f.next().unwrap_or("").to_string(),
            })
        })
        .collect())
}

/// Fetch the channel, move the checkout to it and rebuild; a failed build
/// puts the checkout back where it was.
///
/// A dirty tree is refused. A checkout on the channel's branch is
/// fast-forwarded; one with its own commits, or on another branch or
/// detached, is moved (`checkout -B`) only with `opts.force`. When the
/// checkout is already at or past the tip nothing happens (no build).
pub fn apply(
    engine: &Path,
    channel: &str,
    opts: &ApplyOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<Applied, String> {
    check_channel(channel)?;
    progress("checking the checkout");
    let dirty = tracked_changes(engine)?;
    if !dirty.is_empty() {
        let mut list: Vec<String> = dirty.iter().take(10).map(|l| format!("  {l}")).collect();
        if dirty.len() > 10 {
            list.push(format!("  ... and {} more", dirty.len() - 10));
        }
        return Err(format!(
            "{} has uncommitted changes; commit or discard them first:\n{}",
            engine.display(),
            list.join("\n")
        ));
    }
    progress(&format!("fetching origin/{channel}"));
    let status = check(engine, channel, Probe::Fetch)?;
    let short = |hash: &str| hash.chars().take(7).collect::<String>();
    match status.state {
        UpdateState::ChannelGone => {
            return Err(format!("origin has no branch `{channel}` any more"));
        }
        UpdateState::UpToDate | UpdateState::Ahead | UpdateState::NeedsBuild => {
            progress("already up to date");
            let s = short(&status.current);
            return Ok(Applied {
                changed: false,
                from: s.clone(),
                to: s,
                changes: Vec::new(),
            });
        }
        UpdateState::Available => {}
    }
    let old = status.current.clone();
    let old_branch = status.branch.clone();
    let tracking = format!("origin/{channel}");
    progress(&format!(
        "updating {} to {}",
        short(&old),
        short(&status.latest)
    ));
    let on_channel = old_branch.as_deref() == Some(channel);
    let ff = on_channel && git(engine, &["merge", "--ff-only", &tracking], LONG).is_ok();
    if !ff {
        if !opts.force {
            return Err(if on_channel {
                format!(
                    "{} has commits of its own that `{channel}` lacks; update by hand: \
                     `git -C {} rebase {tracking}` or `git -C {} reset --hard {tracking}`",
                    engine.display(),
                    engine.display(),
                    engine.display()
                )
            } else {
                format!(
                    "{} is on {}, not `{channel}`; update by hand: `git -C {} checkout -B {channel} {tracking}`",
                    engine.display(),
                    old_branch.as_deref().map_or_else(
                        || "a detached HEAD".to_string(),
                        |b| format!("branch `{b}`")
                    ),
                    engine.display()
                )
            });
        }
        progress(&format!(
            "moving the checkout to {tracking} (what it had stays in the reflog)"
        ));
        git(engine, &["checkout", "-B", channel, &tracking], LONG)?;
    }
    if let Err(e) = build::run(engine, &opts.build, progress) {
        progress("the build failed: restoring the previous checkout");
        let restore = match &old_branch {
            Some(b) => git(engine, &["checkout", "-B", b, &old], LONG),
            None => git(engine, &["checkout", "--detach", &old], LONG),
        };
        return Err(match restore {
            Ok(_) => format!("{e}\nthe checkout is back at {}", short(&old)),
            Err(r) => format!("{e}\nand restoring {} failed: {r}", short(&old)),
        });
    }
    let now = engine_state(engine)?;
    Ok(Applied {
        changed: true,
        from: short(&old),
        to: now.short,
        changes: status.changes,
    })
}
