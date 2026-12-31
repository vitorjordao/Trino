#!/usr/bin/env python3
"""Trino art bench (GitHub issue #404).

Run the same small modeling briefs with and without a skill or tool, measure
checks, render fixed cameras, collect blind human votes, and build a Markdown
comparison table with checks and eyes strictly apart.

Python 3 standard library only outside Blender; runs on Linux, macOS, Windows.

Subcommands:
  setup <brief> --arm <arm> --rep <N> --dir <runs-dir> [--commit <rev>] [--mode archive|worktree]
  run   <run-dir> [--cmd <template>] [--cmd-preset <name>] [--timeout S] [--max-turns N] --yes
  score <run-dir> [--no-render] [--inspect-cmd ...] [--bend-cmd ...] [--silhouette-cmd ...] [--render-cmd ...]
  page  <runs-dir> --out <page.html> [--key <key.json>] [--seed N] [--pair-mode all|matched]
  table <runs-dir> [--votes <votes-dir>] [--key <key.json>] [--out <table.md>]
"""

import argparse
import base64
import datetime as dt
import hashlib
import html
import io
import json
import os
from pathlib import Path
import random
import re
import secrets
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import tarfile
import time

BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parent.parent
ARMS_FILE = BENCH_DIR / "arms.json"
BRIEFS_DIR = BENCH_DIR / "briefs"
PREP_GIVEN_SCRIPT = BENCH_DIR / "prep_given.py"
RENDER_FIXED_SCRIPT = BENCH_DIR / "render_fixed.py"

CREDENTIAL_GLOBS = (
    ".env",
    ".env.*",
    ".netrc",
    ".git-credentials",
    "credentials.json",
    "*.pem",
    "*.key",
)

SMALL_SAMPLE_RULE_TEXT = (
    "With three runs per arm, only a large difference counts — noise easily moves 1 of 3 runs. "
    "Stated rule: an arm counts as clearly better on a brief only when BOTH "
    "(a) on checks, it wins at least 2 more passes out of 3 (or its worst run beats the other arm's best run with no overlap), "
    "AND (b) on blind eyes (when votes exist), it wins at least 75% of decisive human votes (excluding 'same' and 'both bad') "
    "with at least 3 decisive votes and at most 25% of total votes marked 'both bad'. "
    "Anything smaller is recorded as inconclusive and needs more runs before changing a skill."
)


# ---------------------------------------------------------------------------
# Common I/O helpers (always UTF-8 and LF line endings on every OS)
# ---------------------------------------------------------------------------

def _utc_now() -> str:
    return dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def _write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def _write_json(path: Path, obj) -> None:
    _write_text(path, json.dumps(obj, indent=2, sort_keys=False) + "\n")


def _read_json(path: Path):
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f)


def _posix_rel(path: Path, base: Path) -> str:
    return path.resolve().relative_to(base.resolve()).as_posix()


def _load_arms(arms_path: Path = ARMS_FILE) -> dict:
    return _read_json(arms_path)


def _load_brief(brief_name: str, briefs_dir: Path = BRIEFS_DIR) -> tuple[dict, str, Path]:
    bdir = briefs_dir / brief_name
    jpath = bdir / "brief.json"
    mpath = bdir / "brief.md"
    if not jpath.is_file() or not mpath.is_file():
        available = sorted(p.name for p in briefs_dir.iterdir() if p.is_dir()) if briefs_dir.is_dir() else []
        raise SystemExit(f"unknown brief '{brief_name}' (available: {', '.join(available)})")
    return _read_json(jpath), mpath.read_text(encoding="utf-8"), bdir


def find_blender() -> str | None:
    """Locate Blender using the same search order as cargo xtask blender."""
    env_p = os.environ.get("TRINO_BLENDER")
    if env_p and os.path.isfile(env_p):
        return env_p
    exe = "blender.exe" if os.name == "nt" else "blender"
    found = shutil.which(exe)
    if found:
        return found
    candidates: list[Path] = []
    home = Path.home()
    opt = home / ".local" / "opt"
    if opt.is_dir():
        for entry in sorted(opt.iterdir()):
            if entry.name.startswith("blender"):
                candidates.append(entry / exe)
                if entry.is_dir():
                    for sub in sorted(entry.iterdir()):
                        if sub.is_dir():
                            candidates.append(sub / exe)
    if sys.platform == "darwin":
        candidates.append(Path("/Applications/Blender.app/Contents/MacOS/Blender"))
    if os.name == "nt":
        for root_env in ("ProgramFiles", "ProgramFiles(x86)"):
            pf = os.environ.get(root_env)
            if pf:
                bf = Path(pf) / "Blender Foundation"
                if bf.is_dir():
                    for entry in sorted(bf.iterdir()):
                        candidates.append(entry / exe)
    existing = [str(p) for p in candidates if p.is_file()]
    return existing[-1] if existing else None


def _split_cmd_template(template: str) -> list[str]:
    """Split a command template into tokens without breaking Windows backslashes."""
    # Always split with POSIX quoting rules so placeholders like '{prompt_file}' work
    # identically on Linux, macOS and Windows; paths are substituted AFTER splitting.
    return shlex.split(template, posix=True)


def _format_cmd_tokens(tokens: list[str], mapping: dict[str, str]) -> tuple[list[str], str | None]:
    """Substitute {placeholders} after tokenizing and handle trailing '< {prompt_file}'."""
    out: list[str] = []
    stdin_path: str | None = None
    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if tok == "<" and i + 1 < len(tokens):
            stdin_path = tokens[i + 1].format_map(mapping)
            i += 2
            continue
        out.append(tok.format_map(mapping))
        i += 1
    return out, stdin_path


# ---------------------------------------------------------------------------
# Skill patching for arms (e.g. planted bad change: no_loop_rule)
# ---------------------------------------------------------------------------

def _strip_markdown_section(text: str, heading: str) -> tuple[str, int]:
    """Remove a level-2 Markdown section (`## <heading>`) up to the next <= level-2 heading."""
    lines = text.splitlines(keepends=True)
    out: list[str] = []
    removed = 0
    skipping = False
    target = f"## {heading}".strip()
    for line in lines:
        stripped = line.strip()
        if not skipping:
            if stripped == target:
                skipping = True
                removed += 1
                continue
            out.append(line)
        else:
            if re.match(r"^#{1,2}\s+\S", stripped):
                skipping = False
                out.append(line)
    return "".join(out), removed


def _strip_markdown_blocks_containing(text: str, needles: list[str]) -> tuple[str, int]:
    """Remove list-item blocks (bullet or numbered item + indented continuations) matching any needle."""
    if not needles:
        return text, 0
    lines = text.splitlines(keepends=True)
    out: list[str] = []
    removed = 0
    i = 0
    n = len(lines)
    item_re = re.compile(r"^(\s*)(?:[-*+]|\d+\.)\s+")
    while i < n:
        m = item_re.match(lines[i])
        if m:
            indent = len(m.group(1))
            block = [lines[i]]
            j = i + 1
            while j < n:
                nxt = lines[j]
                if nxt.strip() == "":
                    break
                if item_re.match(nxt) and len(item_re.match(nxt).group(1)) <= indent:
                    break
                if len(nxt) - len(nxt.lstrip(" ")) > indent:
                    block.append(nxt)
                    j += 1
                else:
                    break
            joined = "".join(block)
            if any(needle in joined for needle in needles):
                removed += 1
                i = j
                continue
            out.extend(block)
            i = j
        else:
            if any(needle in lines[i] for needle in needles):
                removed += 1
                i += 1
                continue
            out.append(lines[i])
            i += 1
    return "".join(out), removed


def _apply_arm_to_workdir(work_dir: Path, arm_name: str, arms_cfg: dict) -> tuple[list[str], list[str]]:
    arms = arms_cfg.get("arms", {})
    if arm_name not in arms:
        raise SystemExit(f"unknown arm '{arm_name}' (available: {', '.join(sorted(arms))})")
    arm = arms[arm_name]

    removed: list[str] = []
    to_remove = list(arms_cfg.get("always_remove", [])) + list(arm.get("remove_paths", []))
    for rel in to_remove:
        target = (work_dir / rel).resolve()
        # Refuse path traversal outside work_dir.
        target.relative_to(work_dir.resolve())
        if target.is_dir():
            shutil.rmtree(target)
            removed.append(rel)
        elif target.is_file() or target.is_symlink():
            target.unlink()
            removed.append(rel)

    # Scrub any credential-like files and any stray runs/ folder.
    for pattern in CREDENTIAL_GLOBS:
        for match in work_dir.rglob(pattern):
            if match.is_file() or match.is_symlink():
                match.unlink()
                removed.append(_posix_rel(match, work_dir))

    patched: list[str] = []
    for spec in arm.get("patch_files", []):
        rel = spec["path"]
        fpath = (work_dir / rel).resolve()
        fpath.relative_to(work_dir.resolve())
        if not fpath.is_file():
            # Mirror files like .claude/skills/... may not exist in minimal test repos;
            # require canonical .agents/ paths to exist and match.
            if rel.startswith(".claude/"):
                continue
            raise RuntimeError(f"arm '{arm_name}' patch target missing: {rel}")
        original = fpath.read_text(encoding="utf-8")
        updated = original
        hits = 0
        for sec in spec.get("strip_sections", []):
            updated, cnt = _strip_markdown_section(updated, sec)
            if cnt == 0:
                raise RuntimeError(
                    f"arm '{arm_name}' failed to find section '## {sec}' in {rel} "
                    "(planted bad change would be a no-op)"
                )
            hits += cnt
        needles = spec.get("strip_blocks_containing", [])
        if needles:
            updated, cnt = _strip_markdown_blocks_containing(updated, needles)
            if cnt == 0:
                raise RuntimeError(
                    f"arm '{arm_name}' failed to match any block for {needles} in {rel}"
                )
            hits += cnt
        if hits > 0 and updated != original:
            _write_text(fpath, updated)
            patched.append(rel)

    return sorted(set(removed)), sorted(set(patched))


# ---------------------------------------------------------------------------
# Subcommand: setup
# ---------------------------------------------------------------------------

def _git_rev_parse(repo: Path, rev: str) -> str:
    p = subprocess.run(
        ["git", "-C", str(repo), "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if p.returncode != 0:
        raise SystemExit(f"git rev-parse failed for '{rev}' in {repo}: {p.stderr.strip()}")
    return p.stdout.strip()


def _extract_clean_copy(repo: Path, commit: str, work_dir: Path, mode: str) -> None:
    if work_dir.exists():
        raise SystemExit(f"work directory already exists: {work_dir}")
    if mode == "archive":
        work_dir.mkdir(parents=True, exist_ok=True)
        p = subprocess.run(
            ["git", "-C", str(repo), "archive", "--format=tar", commit],
            capture_output=True,
            check=False,
        )
        if p.returncode != 0:
            raise SystemExit(f"git archive failed: {p.stderr.decode('utf-8', 'replace').strip()}")
        with tarfile.open(fileobj=io.BytesIO(p.stdout), mode="r:") as tf:
            try:
                tf.extractall(work_dir, filter="data")
            except TypeError:
                tf.extractall(work_dir)
    elif mode == "worktree":
        work_dir.parent.mkdir(parents=True, exist_ok=True)
        p = subprocess.run(
            ["git", "-C", str(repo), "worktree", "add", "--detach", str(work_dir), commit],
            capture_output=True,
            text=True,
            check=False,
        )
        if p.returncode != 0:
            raise SystemExit(f"git worktree add failed: {p.stderr.strip()}")
        # Remove the .git pointer inside the copy so the agent cannot traverse into parent git config/hooks.
        git_ptr = work_dir / ".git"
        if git_ptr.is_file():
            git_ptr.unlink()
        subprocess.run(["git", "-C", str(repo), "worktree", "prune"], capture_output=True, check=False)
    else:
        raise SystemExit(f"unknown checkout mode: {mode}")


def _build_prompt(brief: dict, brief_md: str) -> str:
    out_blend = brief["outputs"]["blend"]
    out_glb = brief["outputs"]["glb"]
    lines = [
        brief_md.rstrip(),
        "",
        "## Session rules",
        "",
        "- Work only inside the current working directory.",
        f"- Write the exact output files `{out_blend}` and `{out_glb}` before finishing.",
        "- Do not skip visual inspection if Blender is available; keep your work reproducible.",
    ]
    given = brief.get("given")
    if given:
        lines.append(
            f"- The given base mesh is already prepared at `{given['file']}` "
            f"(object `{given['object_name']}`); do not move or deform it."
        )
    lines.append("")
    return "\n".join(lines)


def cmd_setup(args) -> int:
    repo = Path(args.repo).resolve() if args.repo else REPO_ROOT
    arms_cfg = _load_arms(Path(args.arms) if args.arms else ARMS_FILE)
    brief, brief_md, _ = _load_brief(args.brief, Path(args.briefs_dir) if args.briefs_dir else BRIEFS_DIR)
    if args.arm not in arms_cfg.get("arms", {}):
        raise SystemExit(
            f"unknown arm '{args.arm}' (available: {', '.join(sorted(arms_cfg.get('arms', {})))})"
        )

    commit = _git_rev_parse(repo, args.commit)
    runs_dir = Path(args.dir).resolve()
    run_dir = runs_dir / args.brief / args.arm / f"rep{args.rep}"
    if run_dir.exists():
        if not args.force:
            raise SystemExit(f"run directory already exists: {run_dir} (pass --force to replace)")
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True, exist_ok=True)

    work_dir = run_dir / "work"
    _extract_clean_copy(repo, commit, work_dir, args.mode)
    removed, patched = _apply_arm_to_workdir(work_dir, args.arm, arms_cfg)
    (work_dir / "out").mkdir(parents=True, exist_ok=True)

    given_status = None
    given = brief.get("given")
    if given:
        given_out = work_dir / given["file"]
        if args.skip_given:
            given_status = "skipped"
        else:
            blender = args.blender or find_blender()
            if not blender:
                raise SystemExit(
                    f"brief '{args.brief}' needs Blender to build '{given['file']}' from body_tools.py "
                    "(set TRINO_BLENDER or pass --skip-given for offline dry-run)"
                )
            p = subprocess.run(
                [
                    blender,
                    "--background",
                    "--factory-startup",
                    "--python",
                    str(PREP_GIVEN_SCRIPT),
                    "--",
                    "--repo",
                    str(work_dir),
                    "--kind",
                    given["kind"],
                    "--build",
                    given.get("build", "adult"),
                    "--tier",
                    given.get("tier", "full"),
                    "--out",
                    str(given_out),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            if p.returncode != 0 or not given_out.is_file():
                raise SystemExit(
                    f"prep_given.py failed (exit {p.returncode}):\n{p.stdout}\n{p.stderr}"
                )
            given_status = "ok"

    prompt_path = run_dir / "prompt.md"
    _write_text(prompt_path, _build_prompt(brief, brief_md))

    seed = args.seed if args.seed is not None else int(args.rep)
    run_id = f"{args.brief}__{args.arm}__rep{args.rep}"
    meta = {
        "schema": "trino-art-bench-run-v1",
        "run_id": run_id,
        "brief": args.brief,
        "arm": args.arm,
        "rep": int(args.rep),
        "seed": int(seed),
        "commit": commit,
        "checkout_mode": args.mode,
        "created_utc": _utc_now(),
        "work_dir": "work",
        "prompt_file": "prompt.md",
        "arm_removed_paths": removed,
        "arm_patched_files": patched,
        "given_status": given_status,
        "outputs": brief["outputs"],
    }
    _write_json(run_dir / "run.json", meta)
    print(f"setup ok: {run_dir}")
    return 0


# ---------------------------------------------------------------------------
# Subcommand: run
# ---------------------------------------------------------------------------

def _kill_process_group(proc: subprocess.Popen) -> None:
    """Terminate ONLY the process group started for this run."""
    if proc.poll() is not None:
        return
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                capture_output=True,
                check=False,
                timeout=10,
            )
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
    else:
        try:
            pgid = os.getpgid(proc.pid)
        except ProcessLookupError:
            return
        try:
            os.killpg(pgid, signal.SIGTERM)
        except ProcessLookupError:
            return
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                return
            time.sleep(0.05)
        try:
            os.killpg(pgid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def parse_agent_log_metrics(stdout_text: str) -> dict:
    """Extract tokens, cost_usd, num_turns and model from Claude Code JSON output (or NDJSON)."""
    result = {
        "format": None,
        "model": None,
        "num_turns": None,
        "cost_usd": None,
        "tokens": {
            "input": None,
            "output": None,
            "cache_read": None,
            "cache_creation": None,
            "total": None,
        },
    }
    text = stdout_text.strip()
    if not text:
        return result

    candidates = []
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            candidates.append(parsed)
        elif isinstance(parsed, list):
            candidates.extend(x for x in parsed if isinstance(x, dict))
    except json.JSONDecodeError:
        for line in text.splitlines():
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                obj = json.loads(line)
                if isinstance(obj, dict):
                    candidates.append(obj)
            except json.JSONDecodeError:
                pass

    if not candidates:
        return result

    # Prefer a Claude Code result envelope (type == "result" or has total_cost_usd / usage).
    chosen = None
    for obj in reversed(candidates):
        if obj.get("type") == "result" or "total_cost_usd" in obj or "cost_usd" in obj or "usage" in obj:
            chosen = obj
            break
    if chosen is None:
        return result

    result["format"] = "claude-json"
    if "total_cost_usd" in chosen and chosen["total_cost_usd"] is not None:
        result["cost_usd"] = float(chosen["total_cost_usd"])
    elif "cost_usd" in chosen and chosen["cost_usd"] is not None:
        result["cost_usd"] = float(chosen["cost_usd"])
    if "num_turns" in chosen and chosen["num_turns"] is not None:
        result["num_turns"] = int(chosen["num_turns"])
    if isinstance(chosen.get("model"), str):
        result["model"] = chosen["model"]

    usage = chosen.get("usage") if isinstance(chosen.get("usage"), dict) else {}
    in_tok = usage.get("input_tokens")
    out_tok = usage.get("output_tokens")
    cr_tok = usage.get("cache_read_input_tokens")
    cc_tok = usage.get("cache_creation_input_tokens")

    model_usage = chosen.get("modelUsage")
    if isinstance(model_usage, dict) and model_usage:
        if result["model"] is None:
            result["model"] = ",".join(sorted(model_usage.keys()))
        if in_tok is None:
            in_tok = sum(int(v.get("inputTokens", 0)) for v in model_usage.values() if isinstance(v, dict))
        if out_tok is None:
            out_tok = sum(int(v.get("outputTokens", 0)) for v in model_usage.values() if isinstance(v, dict))
        if cr_tok is None:
            cr_tok = sum(int(v.get("cacheReadInputTokens", 0)) for v in model_usage.values() if isinstance(v, dict))
        if cc_tok is None:
            cc_tok = sum(int(v.get("cacheCreationInputTokens", 0)) for v in model_usage.values() if isinstance(v, dict))
        if result["cost_usd"] is None:
            costs = [float(v["costUSD"]) for v in model_usage.values() if isinstance(v, dict) and "costUSD" in v]
            if costs:
                result["cost_usd"] = sum(costs)

    if any(v is not None for v in (in_tok, out_tok, cr_tok, cc_tok)):
        result["tokens"] = {
            "input": int(in_tok or 0),
            "output": int(out_tok or 0),
            "cache_read": int(cr_tok or 0),
            "cache_creation": int(cc_tok or 0),
            "total": int(in_tok or 0) + int(out_tok or 0) + int(cr_tok or 0) + int(cc_tok or 0),
        }
    return result


def cmd_run(args) -> int:
    if not args.yes:
        print(
            "refused: `bench.py run` executes an agent command (which costs money and time). "
            "Pass --yes to confirm starting this run.",
            file=sys.stderr,
        )
        return 2

    run_dir = Path(args.run_dir).resolve()
    run_meta_path = run_dir / "run.json"
    if not run_meta_path.is_file():
        raise SystemExit(f"missing run.json in {run_dir} — run `bench.py setup` first")
    run_meta = _read_json(run_meta_path)
    brief, _, _ = _load_brief(run_meta["brief"], Path(args.briefs_dir) if args.briefs_dir else BRIEFS_DIR)
    arms_cfg = _load_arms(Path(args.arms) if args.arms else ARMS_FILE)

    work_dir = run_dir / run_meta["work_dir"]
    prompt_file = run_dir / run_meta["prompt_file"]
    if not work_dir.is_dir() or not prompt_file.is_file():
        raise SystemExit(f"incomplete run directory: {run_dir}")

    timeout_s = float(args.timeout if args.timeout is not None else brief.get("timeout_seconds", 900))
    max_turns = int(args.max_turns if args.max_turns is not None else brief.get("max_turns", 40))

    if args.cmd:
        tokens = _split_cmd_template(args.cmd)
        cmd_template = args.cmd
    elif args.cmd_preset:
        presets = arms_cfg.get("cmd_presets", {})
        if args.cmd_preset not in presets:
            raise SystemExit(f"unknown --cmd-preset '{args.cmd_preset}'")
        tokens = list(presets[args.cmd_preset])
        cmd_template = " ".join(tokens)
    else:
        cmd_template = arms_cfg.get("default_cmd", "")
        if not cmd_template:
            raise SystemExit("no --cmd given and arms.json has no default_cmd")
        tokens = _split_cmd_template(cmd_template)

    mapping = {
        "prompt_file": str(prompt_file),
        "cwd": str(work_dir),
        "max_turns": str(max_turns),
        "model": args.model or "",
        "brief": run_meta["brief"],
        "arm": run_meta["arm"],
        "rep": str(run_meta["rep"]),
        "out_blend": str(work_dir / brief["outputs"]["blend"]),
        "out_glb": str(work_dir / brief["outputs"]["glb"]),
    }
    argv, stdin_path = _format_cmd_tokens(tokens, mapping)
    if not argv:
        raise SystemExit("empty command after parsing template")

    stdout_path = run_dir / "agent.stdout.log"
    stderr_path = run_dir / "agent.stderr.log"

    popen_kwargs: dict = {
        "cwd": str(work_dir),
        "stdout": subprocess.PIPE,
        "stderr": subprocess.PIPE,
    }
    if os.name == "nt":
        popen_kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
    else:
        popen_kwargs["start_new_session"] = True

    start_utc = _utc_now()
    t0 = time.monotonic()
    timed_out = False
    stdout_bytes = b""
    stderr_bytes = b""

    stdin_handle = None
    try:
        if stdin_path is not None:
            stdin_handle = open(stdin_path, "rb")
            popen_kwargs["stdin"] = stdin_handle
        elif args.cmd_preset == "claude":
            stdin_handle = open(prompt_file, "rb")
            popen_kwargs["stdin"] = stdin_handle
        else:
            popen_kwargs["stdin"] = subprocess.DEVNULL

        proc = subprocess.Popen(argv, **popen_kwargs)
        try:
            stdout_bytes, stderr_bytes = proc.communicate(timeout=timeout_s)
        except subprocess.TimeoutExpired:
            timed_out = True
            _kill_process_group(proc)
            try:
                stdout_bytes, stderr_bytes = proc.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                stdout_bytes = b""
                stderr_bytes = b"process group did not exit cleanly after kill\n"
        exit_code = proc.returncode if proc.returncode is not None else -1
    finally:
        if stdin_handle is not None:
            stdin_handle.close()

    wall_s = round(time.monotonic() - t0, 3)
    end_utc = _utc_now()

    stdout_text = stdout_bytes.decode("utf-8", errors="replace").replace("\r\n", "\n")
    stderr_text = stderr_bytes.decode("utf-8", errors="replace").replace("\r\n", "\n")
    _write_text(stdout_path, stdout_text)
    _write_text(stderr_path, stderr_text)

    parsed = parse_agent_log_metrics(stdout_text)
    blend_exists = (work_dir / brief["outputs"]["blend"]).is_file()
    glb_exists = (work_dir / brief["outputs"]["glb"]).is_file()

    exec_rec = {
        "schema": "trino-art-bench-exec-v1",
        "run_id": run_meta["run_id"],
        "cmd_template": cmd_template,
        "argv": argv,
        "start_utc": start_utc,
        "end_utc": end_utc,
        "wall_seconds": wall_s,
        "timeout_seconds": timeout_s,
        "max_turns": max_turns,
        "timed_out": timed_out,
        "exit_code": int(exit_code),
        "model": args.model or parsed["model"],
        "num_turns": parsed["num_turns"],
        "cost_usd": parsed["cost_usd"],
        "tokens": parsed["tokens"],
        "log_format": parsed["format"],
        "artifacts": {
            "blend": blend_exists,
            "glb": glb_exists,
        },
    }
    _write_json(run_dir / "exec.json", exec_rec)
    status = "timeout" if timed_out else f"exit={exit_code}"
    print(f"run finished ({status}, {wall_s:.2f}s): {run_dir}")
    return 0 if (not timed_out and exit_code == 0) else 1


# ---------------------------------------------------------------------------
# Subcommand: score
# ---------------------------------------------------------------------------

def _run_json_check_cmd(argv: list[str], cwd: Path) -> tuple[int, dict | None, str, str]:
    p = subprocess.run(argv, cwd=str(cwd), capture_output=True, text=True, check=False)
    out = p.stdout.strip()
    parsed = None
    if out:
        for line in reversed(out.splitlines()):
            line = line.strip()
            if line.startswith("{"):
                try:
                    parsed = json.loads(line)
                    break
                except json.JSONDecodeError:
                    pass
        if parsed is None:
            try:
                parsed = json.loads(out)
            except json.JSONDecodeError:
                parsed = None
    return p.returncode, parsed, p.stdout, p.stderr


def _checkout_has_model_bend(repo: Path) -> bool:
    model_rs = repo / "xtask" / "src" / "model.rs"
    if not model_rs.is_file():
        return False
    text = model_rs.read_text(encoding="utf-8", errors="replace")
    return bool(re.search(r'\[\s*"bend"\s*,', text))


def _score_model_inspect(
    repo: Path,
    glb_path: Path,
    profile: str,
    inspect_cmd: str | None,
    xtask_bin: str | None,
) -> tuple[dict, dict]:
    if not glb_path.is_file():
        missing = {"status": "fail", "ok": False, "error": f"missing {glb_path.name}"}
        return missing, {"status": "fail", "ok": False, "error": f"missing {glb_path.name}"}

    if inspect_cmd:
        argv, _ = _format_cmd_tokens(
            _split_cmd_template(inspect_cmd),
            {"glb": str(glb_path), "profile": profile, "cwd": str(repo)},
        )
    elif xtask_bin:
        argv = [xtask_bin, "model", "inspect", str(glb_path), "--json", "--topology", "--profile", profile]
    else:
        if not (repo / "xtask" / "src" / "model.rs").is_file():
            na = {"status": "not available", "reason": "cargo xtask model inspect not present in checkout"}
            return na, na
        argv = ["cargo", "xtask", "model", "inspect", str(glb_path), "--json", "--topology", "--profile", profile]

    try:
        rc, data, stdout, stderr = _run_json_check_cmd(argv, repo)
    except FileNotFoundError as exc:
        na = {"status": "not available", "reason": str(exc)}
        return na, na

    if data is None:
        fail = {
            "status": "fail",
            "ok": False,
            "exit_code": rc,
            "error": (stderr or stdout).strip()[-1000:],
        }
        return fail, {"status": "not available", "reason": "model inspect produced no JSON"}

    inspect_ok = bool(data.get("ok", False)) and rc == 0
    inspect_res = {
        "status": "pass" if inspect_ok else "fail",
        "ok": inspect_ok,
        "triangles": data.get("triangles"),
        "vertices": data.get("vertices"),
        "joints": data.get("joints"),
        "size": data.get("size"),
        "n64_draw_us": data.get("n64_draw_us"),
        "n64_frame_percent": data.get("n64_frame_percent"),
        "warnings": data.get("warnings", []),
        "errors": data.get("errors", []),
    }

    topo_raw = data.get("topology")
    if isinstance(topo_raw, dict):
        topo_ok = bool(topo_raw.get("ok", False))
        topo_res = {
            "status": "pass" if topo_ok else "fail",
            "ok": topo_ok,
            "profile": topo_raw.get("profile", profile),
            "islands": topo_raw.get("islands"),
            "open_borders": topo_raw.get("open_borders"),
            "hidden_open_borders": topo_raw.get("hidden_open_borders"),
            "non_manifold_edges": topo_raw.get("non_manifold_edges"),
            "slivers": topo_raw.get("slivers"),
            "doubled_triangles": topo_raw.get("doubled_triangles"),
            "two_sided_triangles": topo_raw.get("two_sided_triangles"),
            "inconsistent_orientation": topo_raw.get("inconsistent_orientation"),
            "findings_count": len(topo_raw.get("findings", [])),
        }
    else:
        topo_res = {"status": "not available", "reason": "model inspect JSON has no topology field"}

    return inspect_res, topo_res


def _score_model_bend(
    repo: Path,
    glb_path: Path,
    profile: str,
    bend_cmd: str | None,
    xtask_bin: str | None,
) -> dict:
    if not bend_cmd and not _checkout_has_model_bend(repo):
        return {"status": "not available", "reason": "cargo xtask model bend is not present in this checkout"}
    if not glb_path.is_file():
        return {"status": "fail", "ok": False, "error": f"missing {glb_path.name}"}

    if bend_cmd:
        argv, _ = _format_cmd_tokens(
            _split_cmd_template(bend_cmd),
            {"glb": str(glb_path), "profile": profile, "cwd": str(repo)},
        )
    elif xtask_bin:
        argv = [xtask_bin, "model", "bend", str(glb_path), "--json"]
    else:
        argv = ["cargo", "xtask", "model", "bend", str(glb_path), "--json"]

    try:
        rc, data, stdout, stderr = _run_json_check_cmd(argv, repo)
    except FileNotFoundError as exc:
        return {"status": "not available", "reason": str(exc)}
    if data is None:
        return {"status": "fail", "ok": False, "exit_code": rc, "error": (stderr or stdout).strip()[-1000:]}
    ok = bool(data.get("ok", rc == 0))
    return {"status": "pass" if ok else "fail", "ok": ok, "figures": data}


def _score_silhouette(
    repo: Path,
    brief: dict,
    brief_dir: Path,
    blend_path: Path,
    glb_path: Path,
    silhouette_cmd: str | None,
) -> dict:
    if silhouette_cmd:
        argv, _ = _format_cmd_tokens(
            _split_cmd_template(silhouette_cmd),
            {
                "blend": str(blend_path),
                "glb": str(glb_path),
                "sheet": str(brief.get("sheet") or ""),
                "cwd": str(repo),
            },
        )
        try:
            rc, data, stdout, stderr = _run_json_check_cmd(argv, repo)
        except FileNotFoundError as exc:
            return {"status": "not available", "reason": str(exc)}
        if data is None:
            return {"status": "fail", "ok": False, "exit_code": rc, "error": (stderr or stdout).strip()[-1000:]}
        ok = bool(data.get("ok", rc == 0))
        return {"status": "pass" if ok else "fail", "ok": ok, "figures": data}

    sheet = brief.get("sheet")
    if not sheet:
        return {"status": "not available", "reason": "brief has no model sheet"}
    sheet_path = Path(sheet) if Path(sheet).is_absolute() else (brief_dir / sheet)
    if not sheet_path.is_file():
        return {"status": "not available", "reason": f"sheet file not found: {sheet}"}
    ref_tools = repo / "tools" / "blender" / "ref_tools.py"
    if not ref_tools.is_file():
        return {"status": "not available", "reason": "tools/blender/ref_tools.py not present in checkout"}
    return {"status": "not available", "reason": "no silhouette runner configured for this brief"}


def _render_pictures(
    repo: Path,
    brief_json_path: Path,
    blend_path: Path,
    glb_path: Path,
    pictures_dir: Path,
    no_render: bool,
    render_cmd: str | None,
    blender_override: str | None,
) -> dict:
    if no_render:
        return {"status": "skipped", "reason": "--no-render"}
    if not blend_path.is_file() and not glb_path.is_file():
        return {"status": "fail", "reason": "neither out/model.blend nor out/model.glb exists"}

    pictures_dir.mkdir(parents=True, exist_ok=True)
    if render_cmd:
        argv, _ = _format_cmd_tokens(
            _split_cmd_template(render_cmd),
            {
                "repo": str(repo),
                "brief": str(brief_json_path),
                "blend": str(blend_path),
                "glb": str(glb_path),
                "out_dir": str(pictures_dir),
            },
        )
        p = subprocess.run(argv, cwd=str(repo), capture_output=True, text=True, check=False)
        meta_path = pictures_dir / "render_meta.json"
        if p.returncode != 0:
            return {"status": "fail", "exit_code": p.returncode, "error": (p.stderr or p.stdout).strip()[-1000:]}
        if meta_path.is_file():
            return _read_json(meta_path)
        return {"status": "ok", "source": "custom"}

    blender = blender_override or find_blender()
    if not blender:
        return {"status": "not available", "reason": "Blender not found ($TRINO_BLENDER / PATH)"}

    argv = [
        blender,
        "--background",
        "--factory-startup",
        "--python",
        str(RENDER_FIXED_SCRIPT),
        "--",
        "--repo",
        str(repo),
        "--brief",
        str(brief_json_path),
        "--blend",
        str(blend_path) if blend_path.is_file() else "",
        "--glb",
        str(glb_path) if glb_path.is_file() else "",
        "--out-dir",
        str(pictures_dir),
    ]
    p = subprocess.run(argv, cwd=str(repo), capture_output=True, text=True, check=False)
    meta_path = pictures_dir / "render_meta.json"
    if p.returncode != 0 or not meta_path.is_file():
        return {
            "status": "fail",
            "exit_code": p.returncode,
            "error": (p.stderr or p.stdout).strip()[-1000:],
        }
    return _read_json(meta_path)


def _evaluate_budget(brief: dict, inspect_res: dict, topo_res: dict, render_res: dict) -> dict:
    budget = brief.get("budget", {})
    figures = {}
    checks = {}

    tris = inspect_res.get("triangles")
    max_tris = budget.get("max_triangles")
    min_tris = budget.get("min_triangles", 1)
    figures["triangles"] = tris
    figures["max_triangles"] = max_tris
    figures["min_triangles"] = min_tris
    if tris is None:
        checks["triangles"] = False
    else:
        checks["triangles"] = (tris >= min_tris) and (max_tris is None or tris <= max_tris)

    islands = topo_res.get("islands")
    max_parts = budget.get("max_parts")
    figures["parts"] = islands
    figures["max_parts"] = max_parts
    if max_parts is not None:
        if islands is None:
            checks["parts"] = "not available"
        else:
            checks["parts"] = 1 <= islands <= max_parts

    joints = inspect_res.get("joints")
    max_joints = budget.get("max_joints")
    figures["joints"] = joints
    figures["max_joints"] = max_joints
    if max_joints is not None:
        if joints is None:
            checks["joints"] = "not available"
        else:
            checks["joints"] = joints <= max_joints

    quads_req = bool(budget.get("quads", False))
    min_qratio = float(budget.get("min_quad_ratio", 0.85))
    qstats = render_res.get("quad_stats") if isinstance(render_res, dict) else None
    figures["quads_required"] = quads_req
    figures["quad_ratio"] = qstats.get("quad_ratio") if isinstance(qstats, dict) else None
    figures["min_quad_ratio"] = min_qratio if quads_req else None
    if quads_req:
        if isinstance(qstats, dict) and qstats.get("total_faces", 0) > 0:
            checks["quads"] = float(qstats["quad_ratio"]) >= min_qratio
        else:
            checks["quads"] = "not available"
    else:
        checks["quads"] = True

    bool_results = [v for v in checks.values() if isinstance(v, bool)]
    ok = bool(bool_results) and all(bool_results)
    return {
        "status": "pass" if ok else "fail",
        "ok": ok,
        "checks": checks,
        "figures": figures,
    }


def cmd_score(args) -> int:
    run_dir = Path(args.run_dir).resolve()
    run_meta_path = run_dir / "run.json"
    if not run_meta_path.is_file():
        raise SystemExit(f"missing run.json in {run_dir}")
    run_meta = _read_json(run_meta_path)
    briefs_dir = Path(args.briefs_dir) if args.briefs_dir else BRIEFS_DIR
    brief, _, brief_dir = _load_brief(run_meta["brief"], briefs_dir)
    repo = Path(args.repo).resolve() if args.repo else REPO_ROOT

    work_dir = run_dir / run_meta["work_dir"]
    blend_path = work_dir / brief["outputs"]["blend"]
    glb_path = work_dir / brief["outputs"]["glb"]
    pictures_dir = run_dir / "pictures"
    profile = brief.get("profile", "prop")

    inspect_res, topo_res = _score_model_inspect(
        repo, glb_path, profile, args.inspect_cmd, args.xtask_bin
    )
    bend_res = _score_model_bend(repo, glb_path, profile, args.bend_cmd, args.xtask_bin)
    sil_res = _score_silhouette(repo, brief, brief_dir, blend_path, glb_path, args.silhouette_cmd)
    render_res = _render_pictures(
        repo,
        brief_dir / "brief.json",
        blend_path,
        glb_path,
        pictures_dir,
        args.no_render,
        args.render_cmd,
        args.blender,
    )
    budget_res = _evaluate_budget(brief, inspect_res, topo_res, render_res)

    checks = {
        "model_inspect": inspect_res,
        "topology": topo_res,
        "budget": budget_res,
        "model_bend": bend_res,
        "silhouette": sil_res,
    }
    # Overall check pass considers every check that actually ran (never penalizes "not available",
    # and never includes eyes).
    evaluated = [c for c in checks.values() if c.get("status") in ("pass", "fail")]
    checks_passed = bool(evaluated) and all(c["status"] == "pass" for c in evaluated)

    score = {
        "schema": "trino-art-bench-score-v1",
        "run_id": run_meta["run_id"],
        "brief": run_meta["brief"],
        "arm": run_meta["arm"],
        "rep": run_meta["rep"],
        "profile": profile,
        "scored_utc": _utc_now(),
        "checks_passed": checks_passed,
        "checks": checks,
        "pictures": render_res,
    }
    _write_json(run_dir / "score.json", score)
    verdict = "PASS" if checks_passed else "FAIL"
    print(f"score {verdict}: {run_dir}")
    return 0


# ---------------------------------------------------------------------------
# Discovery & Subcommand: page (blind side-by-side HTML + separate key file)
# ---------------------------------------------------------------------------

def _discover_runs(runs_dir: Path) -> list[dict]:
    found = []
    if not runs_dir.is_dir():
        return found
    for run_json in sorted(runs_dir.rglob("run.json")):
        rdir = run_json.parent
        meta = _read_json(run_json)
        exec_path = rdir / "exec.json"
        score_path = rdir / "score.json"
        found.append({
            "dir": rdir,
            "run": meta,
            "exec": _read_json(exec_path) if exec_path.is_file() else None,
            "score": _read_json(score_path) if score_path.is_file() else None,
        })
    found.sort(key=lambda r: (r["run"]["brief"], r["run"]["arm"], int(r["run"]["rep"])))
    return found


def _salted_hash(salt: str, text: str) -> str:
    return hashlib.sha256(f"{salt}:{text}".encode("utf-8")).hexdigest()[:16]


def _png_to_data_uri(path: Path) -> str | None:
    if not path.is_file():
        return None
    raw = path.read_bytes()
    b64 = base64.b64encode(raw).decode("ascii")
    return f"data:image/png;base64,{b64}"


def _placeholder_svg_uri(label: str) -> str:
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" width="480" height="240" viewBox="0 0 480 240">'
        '<rect width="480" height="240" fill="#1e2128"/>'
        f'<text x="240" y="125" fill="#9aa4b2" font-family="monospace" font-size="16" text-anchor="middle">'
        f"{html.escape(label)}</text></svg>"
    )
    b64 = base64.b64encode(svg.encode("utf-8")).decode("ascii")
    return f"data:image/svg+xml;base64,{b64}"


def _load_run_picture_uris(run_dir: Path) -> tuple[str, str]:
    pic_dir = run_dir / "pictures"
    solid = _png_to_data_uri(pic_dir / "sheet_solid.png")
    wire = _png_to_data_uri(pic_dir / "sheet_wire.png")
    if solid is None:
        solid_files = sorted(pic_dir.glob("*_solid.png")) if pic_dir.is_dir() else []
        if solid_files:
            solid = _png_to_data_uri(solid_files[0])
    if wire is None:
        wire_files = sorted(pic_dir.glob("*_wire.png")) if pic_dir.is_dir() else []
        if wire_files:
            wire = _png_to_data_uri(wire_files[0])
    if solid is None:
        solid = _placeholder_svg_uri("No solid render")
    if wire is None:
        wire = _placeholder_svg_uri("No wire render")
    return solid, wire


def _build_blind_html(pairs_payload: list[dict]) -> str:
    payload_json = json.dumps(pairs_payload, separators=(",", ":"))
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Trino Art Bench — Blind Review</title>
<style>
  :root {{
    --bg: #111318; --panel: #1a1e26; --border: #2c3340;
    --text: #e6ebf2; --muted: #9aa4b2; --accent: #5ba4ff;
    --picked: #254a7c; --warn: #7a2e2e;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; padding: 20px; background: var(--bg); color: var(--text);
    font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif;
  }}
  header {{
    display: flex; flex-wrap: wrap; gap: 12px; align-items: center;
    justify-content: space-between; border-bottom: 1px solid var(--border);
    padding-bottom: 12px; margin-bottom: 18px;
  }}
  h1 {{ font-size: 18px; margin: 0; }}
  .meta {{ color: var(--muted); font-size: 13px; }}
  .controls {{ display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }}
  button {{
    background: var(--panel); color: var(--text); border: 1px solid var(--border);
    border-radius: 6px; padding: 8px 14px; font-size: 14px; cursor: pointer;
  }}
  button:hover {{ border-color: var(--accent); }}
  button.active {{ background: var(--picked); border-color: var(--accent); }}
  button.warn.active {{ background: var(--warn); border-color: #d96b6b; }}
  button.primary {{ background: #265d9c; border-color: var(--accent); font-weight: 600; }}
  .brief-bar {{
    background: var(--panel); border: 1px solid var(--border); border-radius: 8px;
    padding: 12px 16px; margin-bottom: 16px; display: flex; justify-content: space-between;
    align-items: center; gap: 12px; flex-wrap: wrap;
  }}
  .grid {{
    display: grid; grid-template-columns: 1fr 1fr; gap: 16px; margin-bottom: 18px;
  }}
  @media (max-width: 900px) {{ .grid {{ grid-template-columns: 1fr; }} }}
  .card {{
    background: var(--panel); border: 1px solid var(--border); border-radius: 8px;
    padding: 12px; display: flex; flex-direction: column; gap: 8px;
  }}
  .card h2 {{ margin: 0; font-size: 15px; color: var(--muted); }}
  .card img {{
    width: 100%; height: auto; border-radius: 4px; background: #0b0d11; display: block;
  }}
  .vote-bar {{
    display: flex; flex-wrap: wrap; gap: 10px; align-items: center;
    justify-content: center; padding: 14px; background: var(--panel);
    border: 1px solid var(--border); border-radius: 8px;
  }}
  .done-box {{
    margin-top: 16px; text-align: center; color: var(--muted); font-size: 13px;
  }}
</style>
</head>
<body>
<header>
  <div>
    <h1>Trino Art Bench — Blind Pair Review</h1>
    <div class="meta" id="progress">Loading...</div>
  </div>
  <div class="controls">
    <button id="mode-solid" class="active" type="button">Solid</button>
    <button id="mode-wire" type="button">Wireframe</button>
    <button id="btn-prev" type="button">Prev</button>
    <button id="btn-next" type="button">Next</button>
    <button id="btn-download" class="primary" type="button">Download votes JSON</button>
  </div>
</header>

<div class="brief-bar">
  <div>
    <strong id="brief-title"></strong>
    <span class="meta" id="pair-code"></span>
  </div>
  <div class="meta">Keys: 1 Left · 2 Right · 3 Both bad · 4 Same · W Solid/Wire</div>
</div>

<div class="grid">
  <div class="card">
    <h2>Left</h2>
    <img id="img-left" alt="Left candidate">
  </div>
  <div class="card">
    <h2>Right</h2>
    <img id="img-right" alt="Right candidate">
  </div>
</div>

<div class="vote-bar">
  <button data-choice="left" type="button">1 · Left is better</button>
  <button data-choice="right" type="button">2 · Right is better</button>
  <button data-choice="both_bad" class="warn" type="button">3 · Both bad</button>
  <button data-choice="same" type="button">4 · Same</button>
</div>

<div class="done-box">
  Anonymous random voter ID: <code id="voter-id"></code> — downloaded JSON contains no name, browser info, or personal data.
</div>

<script>
(function() {{
  const PAIRS = {payload_json};
  function randomHex(bytes) {{
    const arr = new Uint8Array(bytes);
    crypto.getRandomValues(arr);
    return Array.from(arr, b => b.toString(16).padStart(2, "0")).join("");
  }}
  const voterId = "v_" + randomHex(8);
  const votes = Object.create(null);
  let idx = 0;
  let viewMode = "solid";

  const elProgress = document.getElementById("progress");
  const elBrief = document.getElementById("brief-title");
  const elPairCode = document.getElementById("pair-code");
  const elLeft = document.getElementById("img-left");
  const elRight = document.getElementById("img-right");
  const elVoter = document.getElementById("voter-id");
  const btnSolid = document.getElementById("mode-solid");
  const btnWire = document.getElementById("mode-wire");
  const choiceBtns = Array.from(document.querySelectorAll("[data-choice]"));

  elVoter.textContent = voterId;

  function render() {{
    if (!PAIRS.length) {{
      elProgress.textContent = "No pairs available.";
      return;
    }}
    const p = PAIRS[idx];
    const done = Object.keys(votes).length;
    elProgress.textContent = "Pair " + (idx + 1) + " of " + PAIRS.length + " (" + done + " voted)";
    elBrief.textContent = p.brief_title;
    elPairCode.textContent = " · id " + p.pair_id;
    elLeft.src = viewMode === "solid" ? p.left_solid : p.left_wire;
    elRight.src = viewMode === "solid" ? p.right_solid : p.right_wire;
    btnSolid.classList.toggle("active", viewMode === "solid");
    btnWire.classList.toggle("active", viewMode === "wire");
    const picked = votes[p.pair_id] || null;
    for (const b of choiceBtns) {{
      b.classList.toggle("active", b.dataset.choice === picked);
    }}
  }}

  function pick(choice) {{
    if (!PAIRS.length) return;
    votes[PAIRS[idx].pair_id] = choice;
    if (idx < PAIRS.length - 1) {{
      idx += 1;
    }}
    render();
  }}

  for (const b of choiceBtns) {{
    b.addEventListener("click", () => pick(b.dataset.choice));
  }}
  btnSolid.addEventListener("click", () => {{ viewMode = "solid"; render(); }});
  btnWire.addEventListener("click", () => {{ viewMode = "wire"; render(); }});
  document.getElementById("btn-prev").addEventListener("click", () => {{
    if (idx > 0) {{ idx -= 1; render(); }}
  }});
  document.getElementById("btn-next").addEventListener("click", () => {{
    if (idx < PAIRS.length - 1) {{ idx += 1; render(); }}
  }});

  document.addEventListener("keydown", (ev) => {{
    if (ev.target && (ev.target.tagName === "INPUT" || ev.target.tagName === "TEXTAREA")) return;
    if (ev.key === "1") pick("left");
    else if (ev.key === "2") pick("right");
    else if (ev.key === "3") pick("both_bad");
    else if (ev.key === "4") pick("same");
    else if (ev.key === "w" || ev.key === "W") {{
      viewMode = viewMode === "solid" ? "wire" : "solid";
      render();
    }} else if (ev.key === "ArrowLeft" && idx > 0) {{ idx -= 1; render(); }}
    else if (ev.key === "ArrowRight" && idx < PAIRS.length - 1) {{ idx += 1; render(); }}
  }});

  document.getElementById("btn-download").addEventListener("click", () => {{
    const out = {{
      schema: "trino-art-bench-votes-v1",
      voter_id: voterId,
      judge_type: "human",
      votes: PAIRS
        .filter(p => Object.prototype.hasOwnProperty.call(votes, p.pair_id))
        .map(p => ({{ pair_id: p.pair_id, choice: votes[p.pair_id] }}))
    }};
    const blob = new Blob([JSON.stringify(out, null, 2) + "\\n"], {{ type: "application/json" }});
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "votes_" + voterId + ".json";
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  }});

  render();
}})();
</script>
</body>
</html>
"""


def cmd_page(args) -> int:
    runs_dir = Path(args.runs_dir).resolve()
    briefs_dir = Path(args.briefs_dir) if args.briefs_dir else BRIEFS_DIR
    runs = _discover_runs(runs_dir)
    if not runs:
        raise SystemExit(f"no runs found in {runs_dir}")

    by_brief: dict[str, list[dict]] = {}
    all_arms: set[str] = set()
    for r in runs:
        by_brief.setdefault(r["run"]["brief"], []).append(r)
        all_arms.add(r["run"]["arm"])

    rng = random.Random(int(args.seed))
    salt = args.salt if args.salt else secrets.token_hex(16)

    raw_pairs: list[tuple[dict, dict]] = []
    for brief_name in sorted(by_brief.keys()):
        group = by_brief[brief_name]
        by_arm: dict[str, list[dict]] = {}
        for r in group:
            by_arm.setdefault(r["run"]["arm"], []).append(r)
        arm_names = sorted(by_arm.keys())
        for i in range(len(arm_names)):
            for j in range(i + 1, len(arm_names)):
                list_a = by_arm[arm_names[i]]
                list_b = by_arm[arm_names[j]]
                if args.pair_mode == "matched":
                    b_by_rep = {int(r["run"]["rep"]): r for r in list_b}
                    for ra in list_a:
                        rb = b_by_rep.get(int(ra["run"]["rep"]))
                        if rb is not None:
                            raw_pairs.append((ra, rb))
                else:
                    for ra in list_a:
                        for rb in list_b:
                            raw_pairs.append((ra, rb))

    if not raw_pairs:
        raise SystemExit(f"no cross-arm pairs found in {runs_dir} (need at least two arms for a brief)")

    rng.shuffle(raw_pairs)

    pairs_payload: list[dict] = []
    key_pairs: dict[str, dict] = {}
    brief_titles: dict[str, str] = {}

    for seq, (ra, rb) in enumerate(raw_pairs):
        brief_name = ra["run"]["brief"]
        if brief_name not in brief_titles:
            try:
                bjson, _, _ = _load_brief(brief_name, briefs_dir)
                brief_titles[brief_name] = bjson.get("title", brief_name)
            except SystemExit:
                brief_titles[brief_name] = brief_name

        if rng.choice([True, False]):
            left, right = ra, rb
        else:
            left, right = rb, ra

        pair_id = _salted_hash(salt, f"pair:{seq}:{left['run']['run_id']}:{right['run']['run_id']}")
        left_tok = _salted_hash(salt, f"side:{seq}:L:{left['run']['run_id']}")
        right_tok = _salted_hash(salt, f"side:{seq}:R:{right['run']['run_id']}")

        left_solid, left_wire = _load_run_picture_uris(left["dir"])
        right_solid, right_wire = _load_run_picture_uris(right["dir"])

        pairs_payload.append({
            "pair_id": pair_id,
            "brief_title": brief_titles[brief_name],
            "left_token": left_tok,
            "right_token": right_tok,
            "left_solid": left_solid,
            "left_wire": left_wire,
            "right_solid": right_solid,
            "right_wire": right_wire,
        })
        key_pairs[pair_id] = {
            "brief": brief_name,
            "left": {
                "token": left_tok,
                "run_id": left["run"]["run_id"],
                "arm": left["run"]["arm"],
                "rep": left["run"]["rep"],
            },
            "right": {
                "token": right_tok,
                "run_id": right["run"]["run_id"],
                "arm": right["run"]["arm"],
                "rep": right["run"]["rep"],
            },
        }

    html_doc = _build_blind_html(pairs_payload)
    # Guard: arm names must never leak into the blind page source.
    for arm_name in sorted(all_arms):
        if arm_name in html_doc:
            raise RuntimeError(f"blinding guard failed: arm name '{arm_name}' appeared in page HTML")

    out_path = Path(args.out).resolve()
    key_path = Path(args.key).resolve() if args.key else out_path.with_suffix(".key.json")

    _write_text(out_path, html_doc)
    _write_json(key_path, {
        "schema": "trino-art-bench-key-v1",
        "created_utc": _utc_now(),
        "seed": int(args.seed),
        "salt": salt,
        "pair_mode": args.pair_mode,
        "pairs": key_pairs,
    })
    print(f"page ok: {out_path} ({len(pairs_payload)} pairs, key: {key_path})")
    return 0


# ---------------------------------------------------------------------------
# Vote loading / merging & Subcommand: table
# ---------------------------------------------------------------------------

VALID_CHOICES = ("left", "right", "both_bad", "same")


def merge_votes(votes_dir: Path, key_path: Path | None) -> dict:
    """Load and merge anonymous vote JSON files from votes_dir using the separate blind key."""
    out = {
        "key_loaded": False,
        "files_read": 0,
        "human": [],
        "model": [],
    }
    if key_path is None or not key_path.is_file() or not votes_dir.is_dir():
        return out

    key_data = _read_json(key_path)
    pairs_map = key_data.get("pairs", {})
    out["key_loaded"] = True

    # Deduplicate per (judge_type, voter_id, pair_id); keep only anonymous fields.
    dedup: dict[tuple[str, str, str], dict] = {}
    for vfile in sorted(votes_dir.glob("*.json")):
        try:
            data = _read_json(vfile)
        except Exception:
            continue
        if not isinstance(data, dict) or not isinstance(data.get("votes"), list):
            continue
        out["files_read"] += 1
        voter_id = str(data.get("voter_id") or _salted_hash("anon", vfile.name))
        judge_type = "model" if data.get("judge_type") == "model" else "human"
        for entry in data["votes"]:
            if not isinstance(entry, dict):
                continue
            pid = entry.get("pair_id")
            choice = entry.get("choice")
            if pid not in pairs_map or choice not in VALID_CHOICES:
                continue
            pinfo = pairs_map[pid]
            left_arm = pinfo["left"]["arm"]
            right_arm = pinfo["right"]["arm"]
            if choice == "left":
                winner_arm = left_arm
                loser_arm = right_arm
            elif choice == "right":
                winner_arm = right_arm
                loser_arm = left_arm
            else:
                winner_arm = None
                loser_arm = None
            dedup[(judge_type, voter_id, pid)] = {
                "pair_id": pid,
                "brief": pinfo["brief"],
                "arms": tuple(sorted([left_arm, right_arm])),
                "choice": choice,
                "winner_arm": winner_arm,
                "loser_arm": loser_arm,
                "left_run_id": pinfo["left"]["run_id"],
                "right_run_id": pinfo["right"]["run_id"],
            }

    for (jtype, _vid, _pid), rec in sorted(dedup.items()):
        out[jtype].append(rec)
    return out


def _fmt_check_cell(check: dict | None) -> str:
    if not isinstance(check, dict):
        return "not scored"
    st = check.get("status", "not available")
    if st == "not available":
        return "not available"
    return st.upper()


def _summarize_eyes(records: list[dict]) -> dict[tuple[str, str, str], dict]:
    """Group vote records by (brief, arm_a, arm_b) where arm_a < arm_b."""
    grouped: dict[tuple[str, str, str], dict] = {}
    for rec in records:
        arm_a, arm_b = rec["arms"]
        key = (rec["brief"], arm_a, arm_b)
        st = grouped.setdefault(key, {
            "brief": rec["brief"],
            "arm_a": arm_a,
            "arm_b": arm_b,
            "wins_a": 0,
            "wins_b": 0,
            "same": 0,
            "both_bad": 0,
            "total": 0,
        })
        st["total"] += 1
        if rec["choice"] == "same":
            st["same"] += 1
        elif rec["choice"] == "both_bad":
            st["both_bad"] += 1
        elif rec["winner_arm"] == arm_a:
            st["wins_a"] += 1
        elif rec["winner_arm"] == arm_b:
            st["wins_b"] += 1
    return grouped


def _evaluate_small_sample_verdict(
    arm_a: str,
    runs_a: list[dict],
    arm_b: str,
    runs_b: list[dict],
    eye_stats: dict | None,
) -> tuple[str, str]:
    """Apply the stated decision rule to compare two arms on one brief."""
    pass_a = sum(1 for r in runs_a if r["score"] and r["score"].get("checks_passed"))
    pass_b = sum(1 for r in runs_b if r["score"] and r["score"].get("checks_passed"))
    n_a, n_b = len(runs_a), len(runs_b)

    # Check separation: >= 2 more passes, or zero overlap (best of loser < worst of winner on check pass).
    check_leader = None
    if pass_a - pass_b >= 2:
        check_leader = arm_a
    elif pass_b - pass_a >= 2:
        check_leader = arm_b
    elif n_a >= 3 and n_b >= 3:
        # Compare topology findings when both pass or fail equally: strict non-overlap on worst vs best.
        fa = [
            r["score"]["checks"]["topology"].get("findings_count")
            for r in runs_a
            if r["score"] and isinstance(r["score"]["checks"]["topology"].get("findings_count"), int)
        ]
        fb = [
            r["score"]["checks"]["topology"].get("findings_count")
            for r in runs_b
            if r["score"] and isinstance(r["score"]["checks"]["topology"].get("findings_count"), int)
        ]
        if len(fa) == n_a and len(fb) == n_b and pass_a == pass_b:
            if max(fa) < min(fb):
                check_leader = arm_a
            elif max(fb) < min(fa):
                check_leader = arm_b

    if eye_stats is None or eye_stats["total"] == 0:
        if check_leader is None:
            return "inconclusive", f"checks {arm_a} {pass_a}/{n_a} vs {arm_b} {pass_b}/{n_b}; no human votes"
        return (
            f"checks-only lead: {check_leader}",
            f"checks {arm_a} {pass_a}/{n_a} vs {arm_b} {pass_b}/{n_b}; awaiting blind human votes",
        )

    decisive = eye_stats["wins_a"] + eye_stats["wins_b"]
    both_bad_share = eye_stats["both_bad"] / eye_stats["total"] if eye_stats["total"] > 0 else 1.0
    eye_leader = None
    if decisive >= 3 and both_bad_share <= 0.25:
        if eye_stats["wins_a"] / decisive >= 0.75:
            eye_leader = arm_a
        elif eye_stats["wins_b"] / decisive >= 0.75:
            eye_leader = arm_b

    detail = (
        f"checks {arm_a} {pass_a}/{n_a} vs {arm_b} {pass_b}/{n_b}; "
        f"eyes {arm_a} {eye_stats['wins_a']} / {arm_b} {eye_stats['wins_b']} "
        f"(same {eye_stats['same']}, both bad {eye_stats['both_bad']})"
    )
    if check_leader and eye_leader and check_leader == eye_leader:
        return f"clear win: {check_leader}", detail
    return "inconclusive", detail


def _model_human_agreement(human_recs: list[dict], model_recs: list[dict]) -> tuple[int, int]:
    h_by_pair: dict[str, list[str]] = {}
    for r in human_recs:
        h_by_pair.setdefault(r["pair_id"], []).append(r["choice"])
    agree = 0
    total = 0
    for mr in model_recs:
        h_choices = h_by_pair.get(mr["pair_id"])
        if not h_choices:
            continue
        # Majority human choice on that pair
        counts = {c: h_choices.count(c) for c in set(h_choices)}
        top = max(counts.values())
        winners = [c for c, v in counts.items() if v == top]
        if len(winners) == 1:
            total += 1
            if mr["choice"] == winners[0]:
                agree += 1
    return agree, total


def _auto_find_key(runs_dir: Path) -> Path | None:
    for cand in (runs_dir / "page.key.json", runs_dir / "blind.key.json"):
        if cand.is_file():
            return cand
    keys = sorted(runs_dir.glob("*.key.json"))
    return keys[0] if keys else None


def build_table_markdown(runs_dir: Path, votes_dir: Path, key_path: Path | None) -> str:
    runs = _discover_runs(runs_dir)
    if not runs:
        raise SystemExit(f"no runs found in {runs_dir}")

    merged = merge_votes(votes_dir, key_path)
    commits = sorted({r["run"].get("commit", "?")[:10] for r in runs})
    briefs = sorted({r["run"]["brief"] for r in runs})
    arms = sorted({r["run"]["arm"] for r in runs})

    lines: list[str] = [
        "# Trino Art Bench Report",
        "",
        f"- **Commits:** {', '.join(commits)}",
        f"- **Briefs ({len(briefs)}):** {', '.join(briefs)}",
        f"- **Arms ({len(arms)}):** {', '.join(arms)}",
        f"- **Total runs:** {len(runs)}",
        "",
        "> **Checks and eyes are reported apart and never added together.**",
        "",
        "## 1. Automated checks (every run shown, worst included)",
        "",
        "| Brief | Arm | Rep | Overall | Inspect | Triangles / Budget | Topology (findings) | Bend | Silhouette | Quads | Time (s) | Tokens | Cost ($) |",
        "|---|---|---:|---|---|---:|---|---|---|---:|---:|---:|---:|",
    ]

    for r in runs:
        rm = r["run"]
        ex = r["exec"] or {}
        sc = r["score"]
        if sc:
            ch = sc["checks"]
            overall = "PASS" if sc.get("checks_passed") else "FAIL"
            insp = _fmt_check_cell(ch.get("model_inspect"))
            bf = ch.get("budget", {}).get("figures", {})
            tris = bf.get("triangles")
            max_t = bf.get("max_triangles")
            tris_cell = f"{tris} / {max_t}" if tris is not None else f"— / {max_t}"
            if ch.get("budget", {}).get("status") == "fail":
                tris_cell += " (FAIL)"
            topo = ch.get("topology", {})
            if topo.get("status") in ("pass", "fail"):
                topo_cell = f"{topo['status'].upper()} ({topo.get('findings_count', 0)})"
            else:
                topo_cell = _fmt_check_cell(topo)
            bend_cell = _fmt_check_cell(ch.get("model_bend"))
            sil_cell = _fmt_check_cell(ch.get("silhouette"))
            qr = bf.get("quad_ratio")
            if qr is not None:
                quad_cell = f"{qr * 100:.0f}%"
            elif bf.get("quads_required"):
                quad_cell = "not available"
            else:
                quad_cell = "n/a"
        else:
            overall = "not scored"
            insp = tris_cell = topo_cell = bend_cell = sil_cell = quad_cell = "not scored"

        wall = f"{ex['wall_seconds']:.1f}" if isinstance(ex.get("wall_seconds"), (int, float)) else "—"
        if ex.get("timed_out"):
            wall += " (TO)"
        toks = ex.get("tokens", {}) if isinstance(ex.get("tokens"), dict) else {}
        tok_cell = str(toks["total"]) if toks.get("total") is not None else "—"
        cost = ex.get("cost_usd")
        cost_cell = f"${cost:.4f}" if isinstance(cost, (int, float)) else "—"

        lines.append(
            f"| {rm['brief']} | {rm['arm']} | {rm['rep']} | {overall} | {insp} | "
            f"{tris_cell} | {topo_cell} | {bend_cell} | {sil_cell} | {quad_cell} | "
            f"{wall} | {tok_cell} | {cost_cell} |"
        )

    # Per-(brief, arm) check summary with worst explicitly shown.
    lines.extend([
        "",
        "### Checks summary by brief and arm (including worst run)",
        "",
        "| Brief | Arm | Runs | Check passes | Worst run | Triangles (min / med / max) | Topo findings (min / worst) |",
        "|---|---|---:|---:|---|---:|---:|",
    ])
    by_ba: dict[tuple[str, str], list[dict]] = {}
    for r in runs:
        by_ba.setdefault((r["run"]["brief"], r["run"]["arm"]), []).append(r)

    for (brief_name, arm_name) in sorted(by_ba.keys()):
        grp = by_ba[(brief_name, arm_name)]
        n = len(grp)
        passes = sum(1 for r in grp if r["score"] and r["score"].get("checks_passed"))
        # Worst run: failed before passed, then most topology findings, then highest triangles.
        def _worst_key(item):
            sc = item["score"]
            if not sc:
                return (0, 999999, 999999)
            passed = 1 if sc.get("checks_passed") else 0
            tf = sc["checks"]["topology"].get("findings_count")
            tf_val = tf if isinstance(tf, int) else 0
            tr = sc["checks"]["model_inspect"].get("triangles")
            tr_val = tr if isinstance(tr, int) else 0
            return (passed, -tf_val, -tr_val)

        worst = min(grp, key=_worst_key)
        w_st = "PASS" if (worst["score"] and worst["score"].get("checks_passed")) else "FAIL"
        worst_label = f"rep{worst['run']['rep']} ({w_st})"

        tri_vals = [
            r["score"]["checks"]["model_inspect"]["triangles"]
            for r in grp
            if r["score"] and isinstance(r["score"]["checks"]["model_inspect"].get("triangles"), int)
        ]
        if tri_vals:
            tri_summary = f"{min(tri_vals)} / {statistics.median(tri_vals):.0f} / {max(tri_vals)}"
        else:
            tri_summary = "—"

        topo_vals = [
            r["score"]["checks"]["topology"]["findings_count"]
            for r in grp
            if r["score"] and isinstance(r["score"]["checks"]["topology"].get("findings_count"), int)
        ]
        topo_summary = f"{min(topo_vals)} / {max(topo_vals)}" if topo_vals else "not available"

        lines.append(
            f"| {brief_name} | {arm_name} | {n} | {passes}/{n} | {worst_label} | {tri_summary} | {topo_summary} |"
        )

    # Section 2: Blind eyes (human votes, strictly separate from checks).
    lines.extend([
        "",
        "## 2. Blind eyes — human votes (separate from checks)",
        "",
    ])
    human_summary = _summarize_eyes(merged["human"])
    if not human_summary:
        lines.append("No human votes loaded (place downloaded anonymous vote JSON files in `votes/` and pass `--key`).")
    else:
        lines.extend([
            "| Brief | Arm A | Arm B | Arm A wins | Arm B wins | Same | Both bad | Total votes | Arm A decisive % |",
            "|---|---|---|---:|---:|---:|---:|---:|---:|",
        ])
        for (_b, _a, _c), st in sorted(human_summary.items()):
            dec = st["wins_a"] + st["wins_b"]
            pct = f"{(st['wins_a'] / dec) * 100:.0f}%" if dec > 0 else "—"
            lines.append(
                f"| {st['brief']} | {st['arm_a']} | {st['arm_b']} | "
                f"{st['wins_a']} | {st['wins_b']} | {st['same']} | {st['both_bad']} | {st['total']} | {pct} |"
            )

    # Optional separate section for model votes (per #404: reported apart, only after calibration vs humans).
    model_summary = _summarize_eyes(merged["model"])
    if model_summary:
        agree, compared = _model_human_agreement(merged["human"], merged["model"])
        lines.extend([
            "",
            "### Model votes (reported apart from human votes and checks)",
            "",
        ])
        if compared > 0:
            lines.append(f"Agreement with human majority on shared pairs: **{agree}/{compared}** ({agree / compared * 100:.0f}%).")
        else:
            lines.append(
                "Warning: no overlapping human votes to compare against — do not act on model votes alone."
            )
        lines.extend([
            "",
            "| Brief | Arm A | Arm B | Arm A wins | Arm B wins | Same | Both bad | Total votes |",
            "|---|---|---|---:|---:|---:|---:|---:|",
        ])
        for (_b, _a, _c), st in sorted(model_summary.items()):
            lines.append(
                f"| {st['brief']} | {st['arm_a']} | {st['arm_b']} | "
                f"{st['wins_a']} | {st['wins_b']} | {st['same']} | {st['both_bad']} | {st['total']} |"
            )

    # Section 3: Cost and time.
    lines.extend([
        "",
        "## 3. Cost and time",
        "",
        "| Arm | Runs | Total time (s) | Median time (s) | Total tokens | Total cost ($) |",
        "|---|---:|---:|---:|---:|---:|",
    ])
    grand_time = 0.0
    grand_tokens = 0
    grand_cost = 0.0
    has_any_cost = False
    has_any_tokens = False

    for arm_name in arms:
        grp = [r for r in runs if r["run"]["arm"] == arm_name]
        times = [
            float(r["exec"]["wall_seconds"])
            for r in grp
            if r["exec"] and isinstance(r["exec"].get("wall_seconds"), (int, float))
        ]
        toks = [
            int(r["exec"]["tokens"]["total"])
            for r in grp
            if r["exec"] and isinstance(r["exec"].get("tokens"), dict) and r["exec"]["tokens"].get("total") is not None
        ]
        costs = [
            float(r["exec"]["cost_usd"])
            for r in grp
            if r["exec"] and isinstance(r["exec"].get("cost_usd"), (int, float))
        ]
        t_sum = sum(times)
        t_med = statistics.median(times) if times else 0.0
        grand_time += t_sum
        if toks:
            has_any_tokens = True
            grand_tokens += sum(toks)
        if costs:
            has_any_cost = True
            grand_cost += sum(costs)
        lines.append(
            f"| {arm_name} | {len(grp)} | {t_sum:.1f} | {t_med:.1f} | "
            f"{sum(toks) if toks else '—'} | {f'${sum(costs):.4f}' if costs else '—'} |"
        )
    lines.append(
        f"| **Total** | **{len(runs)}** | **{grand_time:.1f}** | — | "
        f"**{grand_tokens if has_any_tokens else '—'}** | **{f'${grand_cost:.4f}' if has_any_cost else '—'}** |"
    )

    # Section 4: Decision rule and small-sample caveat.
    lines.extend([
        "",
        "## 4. Reading the table (small-sample rule)",
        "",
        SMALL_SAMPLE_RULE_TEXT,
        "",
    ])
    if len(arms) >= 2:
        lines.extend([
            "| Brief | Pair | Verdict (by stated rule) | Basis |",
            "|---|---|---|---|",
        ])
        for brief_name in briefs:
            b_arms = sorted({r["run"]["arm"] for r in runs if r["run"]["brief"] == brief_name})
            for i in range(len(b_arms)):
                for j in range(i + 1, len(b_arms)):
                    aa, ab = b_arms[i], b_arms[j]
                    ra = by_ba.get((brief_name, aa), [])
                    rb = by_ba.get((brief_name, ab), [])
                    es = human_summary.get((brief_name, aa, ab))
                    verdict, basis = _evaluate_small_sample_verdict(aa, ra, ab, rb, es)
                    lines.append(f"| {brief_name} | {aa} vs {ab} | {verdict} | {basis} |")
        lines.append("")

    return "\n".join(lines).rstrip() + "\n"


def cmd_table(args) -> int:
    runs_dir = Path(args.runs_dir).resolve()
    votes_dir = Path(args.votes).resolve() if args.votes else (runs_dir / "votes")
    key_path = Path(args.key).resolve() if args.key else _auto_find_key(runs_dir)
    md = build_table_markdown(runs_dir, votes_dir, key_path)
    if args.out:
        _write_text(Path(args.out).resolve(), md)
    else:
        sys.stdout.write(md)
    return 0


# ---------------------------------------------------------------------------
# CLI entrypoint
# ---------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="bench.py", description="Trino art bench (issue #404)")
    sub = p.add_subparsers(dest="subcommand", required=True)

    ps = sub.add_parser("setup", help="Prepare a clean isolated copy for one brief/arm/rep")
    ps.add_argument("brief", help="Brief name under briefs/")
    ps.add_argument("--arm", required=True, help="Arm name from arms.json")
    ps.add_argument("--rep", required=True, type=int, help="Repetition number (1, 2, 3...)")
    ps.add_argument("--dir", required=True, help="Runs root directory")
    ps.add_argument("--commit", default="HEAD", help="Git commit to snapshot (default: HEAD)")
    ps.add_argument("--mode", default="archive", choices=("archive", "worktree"))
    ps.add_argument("--seed", type=int, default=None, help="Optional explicit seed (default: rep)")
    ps.add_argument("--repo", default=None, help="Override git repo path")
    ps.add_argument("--arms", default=None, help="Override arms.json path")
    ps.add_argument("--briefs-dir", default=None, help="Override briefs directory")
    ps.add_argument("--blender", default=None, help="Override Blender executable path")
    ps.add_argument("--skip-given", action="store_true", help="Skip Blender setup of given head/body")
    ps.add_argument("--force", action="store_true", help="Overwrite existing run directory")
    ps.set_defaults(func=cmd_setup)

    pr = sub.add_parser("run", help="Run one agent session inside a prepared run directory")
    pr.add_argument("run_dir", help="Prepared run directory (<runs>/<brief>/<arm>/rep<N>)")
    pr.add_argument("--cmd", default=None, help="Agent command template with {prompt_file}, {cwd}, {max_turns}")
    pr.add_argument("--cmd-preset", default=None, help="Named command preset from arms.json")
    pr.add_argument("--model", default=None, help="Optional model name passed as {model} and recorded")
    pr.add_argument("--timeout", type=float, default=None, help="Wall-clock timeout in seconds")
    pr.add_argument("--max-turns", type=int, default=None, help="Turn limit passed as {max_turns}")
    pr.add_argument("--arms", default=None, help="Override arms.json path")
    pr.add_argument("--briefs-dir", default=None, help="Override briefs directory")
    pr.add_argument("--yes", action="store_true", help="Required confirmation before starting a paid run")
    pr.set_defaults(func=cmd_run)

    pc = sub.add_parser("score", help="Run checks and render fixed cameras for a finished run")
    pc.add_argument("run_dir", help="Run directory to score (re-runnable)")
    pc.add_argument("--repo", default=None, help="Override repo path for xtask/Blender tools")
    pc.add_argument("--briefs-dir", default=None, help="Override briefs directory")
    pc.add_argument("--xtask-bin", default=None, help="Prebuilt xtask binary path")
    pc.add_argument("--blender", default=None, help="Override Blender executable path")
    pc.add_argument("--no-render", action="store_true", help="Skip Blender fixed-camera renders")
    pc.add_argument("--inspect-cmd", default=None, help="Override model inspect command template")
    pc.add_argument("--bend-cmd", default=None, help="Override model bend command template")
    pc.add_argument("--silhouette-cmd", default=None, help="Override silhouette check command template")
    pc.add_argument("--render-cmd", default=None, help="Override fixed-camera render command template")
    pc.set_defaults(func=cmd_score)

    pp = sub.add_parser("page", help="Build a self-contained blind pair-review HTML page and separate key")
    pp.add_argument("runs_dir", help="Runs root directory")
    pp.add_argument("--out", required=True, help="Output self-contained HTML file")
    pp.add_argument("--key", default=None, help="Separate blind key JSON file (default: <out>.key.json)")
    pp.add_argument("--seed", type=int, default=404, help="PRNG seed for pair order and left/right flips")
    pp.add_argument("--salt", default=None, help="Optional salt (default: random 128-bit hex)")
    pp.add_argument("--pair-mode", default="all", choices=("all", "matched"), help="Cross-arm pairing mode")
    pp.add_argument("--briefs-dir", default=None, help="Override briefs directory")
    pp.set_defaults(func=cmd_page)

    pt = sub.add_parser("table", help="Build Markdown comparison table (checks and eyes strictly apart)")
    pt.add_argument("runs_dir", help="Runs root directory")
    pt.add_argument("--votes", default=None, help="Directory of anonymous vote JSONs (default: <runs-dir>/votes)")
    pt.add_argument("--key", default=None, help="Separate blind key JSON file")
    pt.add_argument("--out", default=None, help="Optional output Markdown path (default: stdout)")
    pt.set_defaults(func=cmd_table)

    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    sys.exit(main())
