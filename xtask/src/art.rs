//! `cargo xtask art status|check|review|approve|reopen <name> [part] [--json]`
//! — manage model art plans (`art/<name>/plan.ron`), part dumps, gates and
//! human approvals (issue #389).
//!
//! Exit codes:
//! - `0`: ok (`status`, `check` all gates pass, `review`/`approve`/`reopen` succeeded)
//! - `1`: refusal or failed gate (`check` gate failed/stale/not run, `approve`/`review` refused)
//! - `2`: bad plan file, unknown part, concurrent edit or invalid CLI usage

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use trino_asset_pipeline::art::{
    self, Approval, ArtError, ArtPlan, CheckSummary, GateContext, GateOutcome, GateRegistry,
    GateStatus, LoadedDump, LoadedPlan, Part, PartEdit, PartState,
};

const USAGE: &str = "xtask: usage:
  cargo xtask art status  <name> [part] [--json]
  cargo xtask art check   <name> [part] [--json]
  cargo xtask art review  <name> <part> [--note \"...\"] [--json]
  cargo xtask art approve <name> <part> [--by <who>] [--reason \"...\"] [--agent] [--json]
  cargo xtask art reopen  <name> <part> [--reason \"...\"] [--json]";

const EXIT_REFUSED: u8 = 1;
const EXIT_BAD_FILE: u8 = 2;

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let Some((&sub, rest)) = args.split_first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(EXIT_BAD_FILE);
    };
    match sub {
        "status" => cmd_status(root, rest),
        "check" => cmd_check(root, rest),
        "approve" => cmd_approve(root, rest),
        "review" => cmd_review(root, rest),
        "reopen" => cmd_reopen(root, rest),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("xtask: unknown art subcommand `{other}`\n{USAGE}");
            ExitCode::from(EXIT_BAD_FILE)
        }
    }
}

fn valid_plan_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name != "."
}

fn load_plan_or_exit(root: &Path, name: &str, json: bool) -> Result<LoadedPlan, ExitCode> {
    if !valid_plan_name(name) {
        emit_error(
            json,
            &format!("invalid plan name `{name}` (use a simple folder name under art/)"),
        );
        return Err(ExitCode::from(EXIT_BAD_FILE));
    }
    let path = art::plan_path(root, name);
    ArtPlan::load(&path).map_err(|e| {
        emit_error(json, &e.to_string());
        ExitCode::from(EXIT_BAD_FILE)
    })
}

fn emit_error(json: bool, msg: &str) {
    if json {
        let payload = serde_json::json!({ "ok": false, "error": msg });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else {
        eprintln!("error: {msg}");
    }
}

fn require_part<'a>(plan: &'a ArtPlan, part_name: &str, json: bool) -> Result<&'a Part, ExitCode> {
    plan.part(part_name).ok_or_else(|| {
        let known: Vec<&str> = plan.parts.iter().map(|p| p.name.as_str()).collect();
        emit_error(
            json,
            &format!(
                "unknown part `{part_name}` (known parts: {})",
                if known.is_empty() {
                    "(none)".into()
                } else {
                    known.join(", ")
                }
            ),
        );
        ExitCode::from(EXIT_BAD_FILE)
    })
}

struct PartInspect {
    dump: Option<LoadedDump>,
    effective_state: PartState,
    changed_since_approval: bool,
}

fn inspect_part(root: &Path, plan_name: &str, part: &Part) -> Result<PartInspect, String> {
    let dump_path = art::part_dump_path(root, plan_name, &part.name);
    let dump = art::load_part_dump(&dump_path)?;
    let changed_since_approval = match (&part.approval, &dump) {
        (Some(a), Some(d)) if !a.fingerprint.is_empty() => a.fingerprint != d.fingerprint,
        _ => false,
    };
    let effective_state = if part.state == PartState::Approved && changed_since_approval {
        PartState::Review
    } else {
        part.state
    };
    Ok(PartInspect {
        dump,
        effective_state,
        changed_since_approval,
    })
}

// ---------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct StatusReport {
    plan: String,
    model: String,
    brief: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<String>,
    approved: Vec<String>,
    waiting_for_review: Vec<String>,
    doing: Vec<String>,
    next: Vec<String>,
    blocked: Vec<BlockedPart>,
    parts: Vec<StatusPart>,
    budgets: BTreeMap<String, BudgetStatus>,
}

#[derive(Serialize)]
struct BlockedPart {
    part: String,
    waiting_on: Vec<String>,
}

#[derive(Serialize)]
struct StatusPart {
    name: String,
    state: String,
    effective_state: String,
    display_state: String,
    changed_since_approval: bool,
    dump_present: bool,
    dump_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    triangles_budget: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    triangles_actual: Option<u32>,
    needs: Vec<String>,
    gates: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<Approval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize)]
struct BudgetStatus {
    planned_triangles: u32,
    built_triangles: u32,
    budget_triangles: u32,
    budget_joints: u32,
    over_budget: bool,
}

fn cmd_status(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut pos = Vec::new();
    for &a in args {
        match a {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                emit_error(json, &format!("unknown flag `{flag}`\n{USAGE}"));
                return ExitCode::from(EXIT_BAD_FILE);
            }
            v => pos.push(v),
        }
    }
    let (name, filter_part) = match pos.as_slice() {
        [n] => (*n, None),
        [n, p] => (*n, Some(*p)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(EXIT_BAD_FILE);
        }
    };

    let loaded = match load_plan_or_exit(root, name, json) {
        Ok(l) => l,
        Err(c) => return c,
    };
    if let Some(p) = filter_part
        && let Err(c) = require_part(&loaded.plan, p, json)
    {
        return c;
    }

    let mut inspected: BTreeMap<&str, PartInspect> = BTreeMap::new();
    for part in &loaded.plan.parts {
        match inspect_part(root, name, part) {
            Ok(info) => {
                inspected.insert(part.name.as_str(), info);
            }
            Err(e) => {
                emit_error(json, &e);
                return ExitCode::from(EXIT_BAD_FILE);
            }
        }
    }

    let mut approved = Vec::new();
    let mut waiting_for_review = Vec::new();
    let mut doing = Vec::new();
    let mut next = Vec::new();
    let mut blocked = Vec::new();

    for part in &loaded.plan.parts {
        let info = &inspected[part.name.as_str()];
        match info.effective_state {
            PartState::Approved => approved.push(part.name.clone()),
            PartState::Review => waiting_for_review.push(part.name.clone()),
            PartState::Doing => doing.push(part.name.clone()),
            PartState::Todo => {
                let waiting_on: Vec<String> = part
                    .needs
                    .iter()
                    .filter(|dep| {
                        inspected
                            .get(dep.as_str())
                            .is_none_or(|d| d.effective_state != PartState::Approved)
                    })
                    .cloned()
                    .collect();
                if waiting_on.is_empty() {
                    next.push(part.name.clone());
                } else {
                    blocked.push(BlockedPart {
                        part: part.name.clone(),
                        waiting_on,
                    });
                }
            }
        }
    }

    let mut budgets = BTreeMap::new();
    for (target, budget) in &loaded.plan.targets {
        let mut planned = 0u32;
        let mut built = 0u32;
        for part in &loaded.plan.parts {
            if part.tier.is_none() || part.tier.as_deref() == Some(target.as_str()) {
                planned = planned.saturating_add(part.triangles.unwrap_or(0));
                if let Some(d) = &inspected[part.name.as_str()].dump {
                    built = built.saturating_add(d.dump.counts.triangles);
                }
            }
        }
        budgets.insert(
            target.clone(),
            BudgetStatus {
                planned_triangles: planned,
                built_triangles: built,
                budget_triangles: budget.triangles,
                budget_joints: budget.joints,
                over_budget: planned > budget.triangles || built > budget.triangles,
            },
        );
    }

    let mut parts_out = Vec::new();
    for part in &loaded.plan.parts {
        if let Some(f) = filter_part
            && part.name != f
        {
            continue;
        }
        let info = &inspected[part.name.as_str()];
        let display_state = if info.changed_since_approval {
            "Review (changed since approval)".to_string()
        } else {
            info.effective_state.as_str().to_string()
        };
        let dump_status = if info.dump.is_none() {
            "not built here".to_string()
        } else if info.changed_since_approval {
            "changed since approval".to_string()
        } else {
            "ok".to_string()
        };
        parts_out.push(StatusPart {
            name: part.name.clone(),
            state: part.state.as_str().to_string(),
            effective_state: info.effective_state.as_str().to_string(),
            display_state,
            changed_since_approval: info.changed_since_approval,
            dump_present: info.dump.is_some(),
            dump_status,
            fingerprint: info.dump.as_ref().map(|d| d.fingerprint.clone()),
            triangles_budget: part.triangles,
            triangles_actual: info.dump.as_ref().map(|d| d.dump.counts.triangles),
            needs: part.needs.clone(),
            gates: part.gates.iter().map(|g| g.slug().to_string()).collect(),
            approval: part.approval.clone(),
            note: part.note.clone(),
        });
    }

    let report = StatusReport {
        plan: name.to_string(),
        model: loaded.plan.model.clone(),
        brief: loaded.plan.brief.clone(),
        sheet: loaded.plan.sheet.clone(),
        approved,
        waiting_for_review,
        doing,
        next,
        blocked,
        parts: parts_out,
        budgets,
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        print_status_text(&report);
    }
    ExitCode::SUCCESS
}

fn print_status_text(r: &StatusReport) {
    println!("Art plan `{}` ({})", r.plan, r.model);
    println!("  brief: {}", r.brief);
    if let Some(sheet) = &r.sheet {
        println!("  sheet: {sheet}");
    }
    println!(
        "  approved ({}): {}",
        r.approved.len(),
        join_or_none(&r.approved)
    );
    println!(
        "  waiting for review ({}): {}",
        r.waiting_for_review.len(),
        join_or_none(&r.waiting_for_review)
    );
    if !r.doing.is_empty() {
        println!("  doing ({}): {}", r.doing.len(), join_or_none(&r.doing));
    }
    println!("  next ({}): {}", r.next.len(), join_or_none(&r.next));
    if !r.blocked.is_empty() {
        let items: Vec<String> = r
            .blocked
            .iter()
            .map(|b| format!("{} (needs: {})", b.part, b.waiting_on.join(", ")))
            .collect();
        println!("  blocked ({}): {}", r.blocked.len(), items.join("; "));
    }
    println!("parts:");
    for p in &r.parts {
        let tris = match (p.triangles_actual, p.triangles_budget) {
            (Some(a), Some(b)) => format!("{a}/{b} tris"),
            (Some(a), None) => format!("{a} tris"),
            (None, Some(b)) => format!("-/{b} tris"),
            (None, None) => "- tris".into(),
        };
        let mut extras = Vec::new();
        if !p.dump_present {
            extras.push("not built here".to_string());
        }
        if let Some(a) = &p.approval
            && p.effective_state == "Approved"
        {
            extras.push(format!("by {} on {}", a.by, a.at));
        }
        if let Some(note) = &p.note {
            extras.push(format!("note: {note}"));
        }
        let suffix = if extras.is_empty() {
            String::new()
        } else {
            format!(" [{}]", extras.join("; "))
        };
        println!("  {:<16} {:<32} {tris}{suffix}", p.name, p.display_state);
    }
    if !r.budgets.is_empty() {
        println!("budgets:");
        for (target, b) in &r.budgets {
            let flag = if b.over_budget { " OVER BUDGET" } else { "" };
            println!(
                "  {:<6} planned {}/{} tris, built {}/{} tris, joints budget {}{flag}",
                target,
                b.planned_triangles,
                b.budget_triangles,
                b.built_triangles,
                b.budget_triangles,
                b.budget_joints
            );
        }
    }
}

fn join_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".into()
    } else {
        items.join(", ")
    }
}

// ---------------------------------------------------------------------------
// check
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct CheckReport {
    plan: String,
    ok: bool,
    reopened: Vec<String>,
    parts: Vec<CheckSummary>,
}

fn cmd_check(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut pos = Vec::new();
    for &a in args {
        match a {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                emit_error(json, &format!("unknown flag `{flag}`\n{USAGE}"));
                return ExitCode::from(EXIT_BAD_FILE);
            }
            v => pos.push(v),
        }
    }
    let (name, filter_part) = match pos.as_slice() {
        [n] => (*n, None),
        [n, p] => (*n, Some(*p)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(EXIT_BAD_FILE);
        }
    };

    let loaded = match load_plan_or_exit(root, name, json) {
        Ok(l) => l,
        Err(c) => return c,
    };
    if let Some(p) = filter_part
        && let Err(c) = require_part(&loaded.plan, p, json)
    {
        return c;
    }

    let registry = GateRegistry::default_runners();
    let mut summaries = Vec::new();
    let mut edits: Vec<(&str, PartEdit)> = Vec::new();
    let mut reopened = Vec::new();
    let mut all_ok = true;

    for part in &loaded.plan.parts {
        if let Some(f) = filter_part
            && part.name != f
        {
            continue;
        }
        let info = match inspect_part(root, name, part) {
            Ok(i) => i,
            Err(e) => {
                emit_error(json, &e);
                return ExitCode::from(EXIT_BAD_FILE);
            }
        };

        let mut part_reopened = false;
        if part.state == PartState::Approved && info.changed_since_approval {
            part_reopened = true;
            reopened.push(part.name.clone());
            edits.push((
                part.name.as_str(),
                PartEdit {
                    state: PartState::Review,
                    approval: None,
                    note: None,
                },
            ));
        }

        let ctx = GateContext {
            root,
            plan_name: name,
            plan: &loaded.plan,
            part,
            dump: info.dump.as_ref(),
        };
        let mut gate_outcomes = Vec::new();
        for &gate in &part.gates {
            gate_outcomes.push(registry.evaluate(gate, &ctx));
        }
        let part_ok = gate_outcomes.iter().all(|g| g.status == GateStatus::Pass);
        if !part_ok {
            all_ok = false;
        }

        let state_label = if info.changed_since_approval {
            "Review (changed since approval)".to_string()
        } else {
            info.effective_state.as_str().to_string()
        };
        let summary = CheckSummary {
            plan: name.to_string(),
            part: part.name.clone(),
            state: state_label,
            reopened: part_reopened,
            dump_present: info.dump.is_some(),
            fingerprint: info.dump.as_ref().map(|d| d.fingerprint.clone()),
            ok: part_ok,
            gates: gate_outcomes,
        };
        let summary_path = art::check_summary_path(root, name, &part.name);
        if let Err(e) = art::write_json_atomic(&summary_path, &summary) {
            emit_error(json, &format!("failed to write check summary: {e}"));
            return ExitCode::from(EXIT_BAD_FILE);
        }
        summaries.push(summary);
    }

    if !edits.is_empty()
        && let Err(e) = art::save_edits_atomic(&loaded, &edits)
    {
        emit_error(json, &e.to_string());
        return ExitCode::from(EXIT_BAD_FILE);
    }

    let report = CheckReport {
        plan: name.to_string(),
        ok: all_ok,
        reopened,
        parts: summaries,
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        for p in &report.parts {
            let dump_note = if !p.dump_present {
                " [not built here]"
            } else if p.reopened {
                " [reopened -> Review]"
            } else {
                ""
            };
            let verdict = if p.ok { "ok" } else { "FAILED" };
            println!("{} ({}){dump_note}: {verdict}", p.part, p.state);
            for g in &p.gates {
                println!(
                    "  gate {:<12} {:<8} {}",
                    g.gate,
                    g.status.as_str(),
                    g.summary
                );
            }
        }
    }

    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_REFUSED)
    }
}

// ---------------------------------------------------------------------------
// approve
// ---------------------------------------------------------------------------

fn cmd_approve(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut flag_agent = false;
    let mut by: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut pos = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--json" => json = true,
            "--agent" => flag_agent = true,
            "--by" => {
                let Some(&v) = args.get(i + 1) else {
                    emit_error(json, "--by needs a name");
                    return ExitCode::from(EXIT_BAD_FILE);
                };
                by = Some(v.to_string());
                i += 1;
            }
            "--reason" => {
                let Some(&v) = args.get(i + 1) else {
                    emit_error(json, "--reason needs text");
                    return ExitCode::from(EXIT_BAD_FILE);
                };
                reason = Some(v.to_string());
                i += 1;
            }
            flag if flag.starts_with('-') => {
                emit_error(json, &format!("unknown flag `{flag}`\n{USAGE}"));
                return ExitCode::from(EXIT_BAD_FILE);
            }
            v => pos.push(v),
        }
        i += 1;
    }

    let [name, part_name] = pos.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(EXIT_BAD_FILE);
    };

    let loaded = match load_plan_or_exit(root, name, json) {
        Ok(l) => l,
        Err(c) => return c,
    };
    let part = match require_part(&loaded.plan, part_name, json) {
        Ok(p) => p,
        Err(c) => return c,
    };

    // Human-approval guard: agents may never approve unless the plan explicitly
    // sets `agent_may_approve: true` for this part.
    let env_agent = std::env::var("TRINO_AGENT")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    let claude_env = std::env::var_os("CLAUDECODE").is_some_and(|v| !v.is_empty());
    let is_agent = flag_agent || env_agent || claude_env;
    if is_agent && !part.agent_may_approve {
        emit_error(
            json,
            &format!(
                "approval is a person's: part `{part_name}` does not allow agent approval \
                 (`agent_may_approve: true` is not set). Run `cargo xtask art review {name} {part_name} --note \"why it passes\"` instead."
            ),
        );
        return ExitCode::from(EXIT_REFUSED);
    }

    let reason = reason
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());

    let who = match by {
        Some(w) if !w.trim().is_empty() => w.trim().to_string(),
        Some(_) => {
            emit_error(json, "--by must not be empty");
            return ExitCode::from(EXIT_REFUSED);
        }
        None => match git_user_name(root) {
            Some(u) => u,
            None => {
                emit_error(
                    json,
                    "could not read `git config user.name`; pass `--by <who>`",
                );
                return ExitCode::from(EXIT_REFUSED);
            }
        },
    };

    let info = match inspect_part(root, name, part) {
        Ok(i) => i,
        Err(e) => {
            emit_error(json, &e);
            return ExitCode::from(EXIT_BAD_FILE);
        }
    };

    // Run/read all gates for this part.
    let registry = GateRegistry::default_runners();
    let ctx = GateContext {
        root,
        plan_name: name,
        plan: &loaded.plan,
        part,
        dump: info.dump.as_ref(),
    };
    let outcomes: Vec<GateOutcome> = part
        .gates
        .iter()
        .map(|&g| registry.evaluate(g, &ctx))
        .collect();
    let failing: Vec<&GateOutcome> = outcomes
        .iter()
        .filter(|g| g.status != GateStatus::Pass)
        .collect();

    if reason.is_none() {
        if info.dump.is_none() {
            let dump_path = art::part_dump_path(root, name, part_name);
            emit_error(
                json,
                &format!(
                    "cannot approve `{part_name}`: not built here (missing {}); build the part or pass `--reason \"...\"`",
                    dump_path.display()
                ),
            );
            return ExitCode::from(EXIT_REFUSED);
        }
        if !failing.is_empty() {
            let lines: Vec<String> = failing
                .iter()
                .map(|g| format!("{} [{}]: {}", g.gate, g.status.as_str(), g.summary))
                .collect();
            emit_error(
                json,
                &format!(
                    "cannot approve `{part_name}` while {} gate(s) do not pass:\n  - {}\nPass `--reason \"...\"` to record an override.",
                    failing.len(),
                    lines.join("\n  - ")
                ),
            );
            return ExitCode::from(EXIT_REFUSED);
        }
    }

    let approval = Approval {
        by: who.clone(),
        at: today_utc_iso(),
        fingerprint: info
            .dump
            .as_ref()
            .map(|d| d.fingerprint.clone())
            .unwrap_or_default(),
        reason: reason.clone(),
    };
    let edit = PartEdit {
        state: PartState::Approved,
        approval: Some(Some(approval.clone())),
        note: None,
    };

    if let Err(e) = art::save_edits_atomic(&loaded, &[(&part.name, edit)]) {
        let code = match e {
            ArtError::ConcurrentChange { .. } => EXIT_BAD_FILE,
            _ => EXIT_BAD_FILE,
        };
        emit_error(json, &e.to_string());
        return ExitCode::from(code);
    }

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "plan": name,
            "part": part_name,
            "state": "Approved",
            "approval": approval,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else {
        let why = match &approval.reason {
            Some(r) => format!(" (reason: {r})"),
            None => String::new(),
        };
        println!(
            "approved `{part_name}` in `{name}` by {} on {}{why}",
            approval.by, approval.at
        );
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// review
// ---------------------------------------------------------------------------

fn cmd_review(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut note: Option<String> = None;
    let mut pos = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--json" => json = true,
            "--note" => {
                let Some(&v) = args.get(i + 1) else {
                    emit_error(json, "--note needs text");
                    return ExitCode::from(EXIT_BAD_FILE);
                };
                note = Some(v.to_string());
                i += 1;
            }
            flag if flag.starts_with('-') => {
                emit_error(json, &format!("unknown flag `{flag}`\n{USAGE}"));
                return ExitCode::from(EXIT_BAD_FILE);
            }
            v => pos.push(v),
        }
        i += 1;
    }

    let [name, part_name] = pos.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(EXIT_BAD_FILE);
    };

    let loaded = match load_plan_or_exit(root, name, json) {
        Ok(l) => l,
        Err(c) => return c,
    };
    let part = match require_part(&loaded.plan, part_name, json) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let info = match inspect_part(root, name, part) {
        Ok(i) => i,
        Err(e) => {
            emit_error(json, &e);
            return ExitCode::from(EXIT_BAD_FILE);
        }
    };

    if part.state == PartState::Approved && !info.changed_since_approval {
        emit_error(
            json,
            &format!(
                "part `{part_name}` is already Approved; run `cargo xtask art reopen {name} {part_name}` first"
            ),
        );
        return ExitCode::from(EXIT_REFUSED);
    }

    let note_clean = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    let edit = PartEdit {
        state: PartState::Review,
        approval: if part.approval.is_some() {
            Some(None)
        } else {
            None
        },
        note: note_clean.as_ref().map(|n| Some(n.clone())),
    };

    if let Err(e) = art::save_edits_atomic(&loaded, &[(&part.name, edit)]) {
        emit_error(json, &e.to_string());
        return ExitCode::from(EXIT_BAD_FILE);
    }

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "plan": name,
            "part": part_name,
            "state": "Review",
            "note": note_clean,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else if let Some(n) = &note_clean {
        println!("moved `{part_name}` in `{name}` to Review: {n}");
    } else {
        println!("moved `{part_name}` in `{name}` to Review");
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// reopen
// ---------------------------------------------------------------------------

fn cmd_reopen(root: &Path, args: &[&str]) -> ExitCode {
    let mut json = false;
    let mut reason: Option<String> = None;
    let mut pos = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--json" => json = true,
            "--reason" | "--note" => {
                let Some(&v) = args.get(i + 1) else {
                    emit_error(json, &format!("{} needs text", args[i]));
                    return ExitCode::from(EXIT_BAD_FILE);
                };
                reason = Some(v.to_string());
                i += 1;
            }
            flag if flag.starts_with('-') => {
                emit_error(json, &format!("unknown flag `{flag}`\n{USAGE}"));
                return ExitCode::from(EXIT_BAD_FILE);
            }
            v => pos.push(v),
        }
        i += 1;
    }

    let [name, part_name] = pos.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(EXIT_BAD_FILE);
    };

    let loaded = match load_plan_or_exit(root, name, json) {
        Ok(l) => l,
        Err(c) => return c,
    };
    let part = match require_part(&loaded.plan, part_name, json) {
        Ok(p) => p,
        Err(c) => return c,
    };

    let reason_clean = reason
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    let edit = PartEdit {
        state: PartState::Todo,
        approval: if part.approval.is_some() {
            Some(None)
        } else {
            None
        },
        note: match &reason_clean {
            Some(r) => Some(Some(r.clone())),
            None if part.note.is_some() => Some(None),
            None => None,
        },
    };

    if let Err(e) = art::save_edits_atomic(&loaded, &[(&part.name, edit)]) {
        emit_error(json, &e.to_string());
        return ExitCode::from(EXIT_BAD_FILE);
    }

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "plan": name,
            "part": part_name,
            "state": "Todo",
            "note": reason_clean,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
    } else if let Some(r) = &reason_clean {
        println!("reopened `{part_name}` in `{name}` -> Todo: {r}");
    } else {
        println!("reopened `{part_name}` in `{name}` -> Todo");
    }
    ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// Helpers: git user.name and UTC ISO date
// ---------------------------------------------------------------------------

fn git_user_name(root: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["config", "user.name"])
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Today's UTC date formatted as `YYYY-MM-DD` (Howard Hinnant's civil-from-days).
fn today_utc_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
