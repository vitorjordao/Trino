#!/usr/bin/env python3
"""End-to-end and unit tests for tools/art-bench/bench.py (issue #404).

Runs entirely offline with Python 3 standard library only (no LLM API calls,
no Blender required). Invoked directly or via `cargo test -p xtask --test art_bench`.
"""

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib

BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parent.parent
BENCH_PY = BENCH_DIR / "bench.py"

sys.path.insert(0, str(BENCH_DIR))
import bench  # noqa: E402


def _make_minimal_cube_glb() -> bytes:
    """Build a valid minimal glTF 2.0 binary (.glb) containing one unit cube (12 tris)."""
    verts = [
        -0.5, 0.0, -0.5,  0.5, 0.0, -0.5,  0.5, 1.0, -0.5, -0.5, 1.0, -0.5,
        -0.5, 0.0,  0.5,  0.5, 0.0,  0.5,  0.5, 1.0,  0.5, -0.5, 1.0,  0.5,
    ]
    indices = [
        0, 2, 1, 0, 3, 2,  4, 5, 6, 4, 6, 7,
        0, 1, 5, 0, 5, 4,  2, 3, 7, 2, 7, 6,
        0, 4, 7, 0, 7, 3,  1, 2, 6, 1, 6, 5,
    ]
    vbuf = struct.pack("<" + "f" * len(verts), *verts)
    ibuf = struct.pack("<" + "H" * len(indices), *indices)
    bin_data = vbuf + ibuf
    while len(bin_data) % 4 != 0:
        bin_data += b"\x00"

    gltf = {
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0, "name": "Cube"}],
        "meshes": [{
            "name": "Cube",
            "primitives": [{"attributes": {"POSITION": 0}, "indices": 1}],
        }],
        "buffers": [{"byteLength": len(bin_data)}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": len(vbuf), "target": 34962},
            {"buffer": 0, "byteOffset": len(vbuf), "byteLength": len(ibuf), "target": 34963},
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 8,
                "type": "VEC3",
                "min": [-0.5, 0.0, -0.5],
                "max": [0.5, 1.0, 0.5],
            },
            {
                "bufferView": 1,
                "componentType": 5123,
                "count": 36,
                "type": "SCALAR",
            },
        ],
    }
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "

    total_len = 12 + 8 + len(json_bytes) + 8 + len(bin_data)
    header = struct.pack("<III", 0x46546C67, 2, total_len)
    c0 = struct.pack("<II", len(json_bytes), 0x4E4F534A) + json_bytes
    c1 = struct.pack("<II", len(bin_data), 0x004E4942) + bin_data
    return header + c0 + c1


def _make_tiny_png(rgb=(80, 140, 220)) -> bytes:
    """Create a valid 2x2 RGB PNG using only Python stdlib zlib/struct."""
    def _chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    w, h = 2, 2
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", zlib.compress(raw)) + _chunk(b"IEND", b"")


def _init_temp_git_repo(root: Path) -> str:
    """Create a tiny self-contained git repo with the real skills + a fake credential file."""
    root.mkdir(parents=True, exist_ok=True)
    # Copy canonical skill files so arm removals and no_loop_rule patches run against the real text.
    for rel in (
        ".agents/skills/character-art/SKILL.md",
        ".agents/skills/character-art/references/topology/hand.md",
        ".agents/skills/blender-asset/SKILL.md",
    ):
        src = REPO_ROOT / rel
        dst = root / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(src.read_text(encoding="utf-8"), encoding="utf-8", newline="\n")

    # Add a bench file and a dummy tracked .env to verify setup strips both.
    (root / "tools" / "art-bench").mkdir(parents=True, exist_ok=True)
    (root / "tools" / "art-bench" / "secret_scores.json").write_text("{\"leak\": true}\n", encoding="utf-8")
    (root / ".env").write_text("API_KEY=should-never-appear\n", encoding="utf-8")
    (root / "README.md").write_text("fixture repo\n", encoding="utf-8")

    env = dict(os.environ)
    env.update({
        "GIT_AUTHOR_NAME": "Art Bench Test",
        "GIT_AUTHOR_EMAIL": "bench@example.invalid",
        "GIT_COMMITTER_NAME": "Art Bench Test",
        "GIT_COMMITTER_EMAIL": "bench@example.invalid",
    })
    subprocess.run(["git", "init", "-q", str(root)], check=True, env=env)
    subprocess.run(["git", "-C", str(root), "add", "-A"], check=True, env=env)
    subprocess.run(["git", "-C", str(root), "commit", "-q", "-m", "init fixture"], check=True, env=env)
    sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True, env=env).strip()
    return sha


def _write_fake_agent_script(path: Path) -> None:
    """Fake agent script that writes a minimal cube .glb, a .blend placeholder, and Claude JSON."""
    cube_hex = _make_minimal_cube_glb().hex()
    code = f"""import json, os, pathlib, sys
prompt_path = sys.argv[1]
assert os.path.isfile(prompt_path), f"missing prompt: {{prompt_path}}"
out = pathlib.Path("out")
out.mkdir(parents=True, exist_ok=True)
(out / "model.glb").write_bytes(bytes.fromhex("{cube_hex}"))
(out / "model.blend").write_text("FAKE_BLEND\\n", encoding="utf-8", newline="\\n")
# Emit Claude Code --output-format json shape
payload = {{
    "type": "result",
    "subtype": "success",
    "is_error": False,
    "num_turns": 6,
    "total_cost_usd": 0.125,
    "model": "fake-art-model-1",
    "usage": {{
        "input_tokens": 1200,
        "output_tokens": 450,
        "cache_read_input_tokens": 300,
        "cache_creation_input_tokens": 50
    }}
}}
print(json.dumps(payload))
"""
    path.write_text(code, encoding="utf-8", newline="\n")


def _write_stub_inspect_script(path: Path) -> None:
    """Stub for `model inspect --json --topology` that fails runs in `without_skill` arm via path marker."""
    code = """import json, pathlib, sys
glb = pathlib.Path(sys.argv[1])
profile = sys.argv[2]
assert glb.is_file(), f"missing glb: {glb}"
# Make `without_skill` fail topology/budget so the table exercises both PASS and FAIL runs.
is_bad = "without_skill" in glb.as_posix()
report = {
    "ok": True,
    "file": glb.as_posix(),
    "vertices": 24,
    "triangles": 420 if not is_bad else 2400,
    "joints": 4,
    "size": [0.12, 0.45, 0.08],
    "n64_draw_us": 5000,
    "n64_frame_percent": 15.0,
    "warnings": [],
    "errors": [],
    "topology": {
        "profile": profile,
        "ok": not is_bad,
        "islands": 1 if not is_bad else 3,
        "open_borders": 0 if not is_bad else 2,
        "hidden_open_borders": 0,
        "non_manifold_edges": 0 if not is_bad else 1,
        "slivers": 0,
        "doubled_triangles": 0,
        "two_sided_triangles": 0,
        "inconsistent_orientation": 0,
        "findings": [] if not is_bad else [{"check": "open-borders", "severity": "error"}]
    }
}
print(json.dumps(report))
"""
    path.write_text(code, encoding="utf-8", newline="\n")


def _write_stub_render_script(path: Path) -> None:
    """Stub fixed-camera renderer writing valid solid/wire PNGs and render_meta.json."""
    png_solid_hex = _make_tiny_png((70, 150, 220)).hex()
    png_wire_hex = _make_tiny_png((210, 210, 210)).hex()
    code = f"""import json, pathlib, sys
out_dir = pathlib.Path(sys.argv[1])
glb_path = sys.argv[2]
out_dir.mkdir(parents=True, exist_ok=True)
(out_dir / "sheet_solid.png").write_bytes(bytes.fromhex("{png_solid_hex}"))
(out_dir / "sheet_wire.png").write_bytes(bytes.fromhex("{png_wire_hex}"))
is_bad = "without_skill" in glb_path.replace("\\\\", "/")
meta = {{
    "status": "ok",
    "source": "blend",
    "solid_sheet": "sheet_solid.png",
    "wire_sheet": "sheet_wire.png",
    "cameras": [{{"name": "front", "solid": "sheet_solid.png", "wire": "sheet_wire.png"}}],
    "quad_stats": {{
        "objects": ["Hand"],
        "quads": 190 if not is_bad else 40,
        "tris": 10 if not is_bad else 160,
        "ngons": 0,
        "total_faces": 200,
        "quad_ratio": 0.95 if not is_bad else 0.20
    }}
}}
(out_dir / "render_meta.json").write_text(json.dumps(meta, indent=2) + "\\n", encoding="utf-8", newline="\\n")
"""
    path.write_text(code, encoding="utf-8", newline="\n")


class TestArtBench(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.repo = self.tmp / "repo"
        self.sha = _init_temp_git_repo(self.repo)
        self.runs = self.tmp / "runs"

    def tearDown(self):
        self._tmp.cleanup()

    def test_all_eight_briefs_and_arms_valid(self):
        expected_briefs = {
            "hand_forearm", "head", "boot", "short_hair",
            "coat", "dog_n64", "lantern", "person_n64",
        }
        briefs_dir = BENCH_DIR / "briefs"
        found = {p.name for p in briefs_dir.iterdir() if p.is_dir()}
        self.assertEqual(found, expected_briefs)
        for name in sorted(expected_briefs):
            bj = json.loads((briefs_dir / name / "brief.json").read_text(encoding="utf-8"))
            bmd = (briefs_dir / name / "brief.md").read_text(encoding="utf-8")
            self.assertEqual(bj["name"], name)
            self.assertIn(bj["profile"], ("bends", "rigid", "prop"))
            self.assertEqual(bj["outputs"]["blend"], "out/model.blend")
            self.assertEqual(bj["outputs"]["glb"], "out/model.glb")
            self.assertIn("out/model.blend", bmd)
            self.assertIn("out/model.glb", bmd)
            self.assertGreaterEqual(len(bj["cameras"]), 4)
            self.assertIn("max_triangles", bj["budget"])
            if name in ("short_hair", "coat"):
                self.assertIsNotNone(bj["given"])
                self.assertIn("body_tools.py", bmd)
            else:
                self.assertIsNone(bj["given"])

        arms = json.loads((BENCH_DIR / "arms.json").read_text(encoding="utf-8"))
        self.assertTrue({"with_skill", "without_skill", "no_loop_rule"}.issubset(arms["arms"].keys()))

    def test_setup_isolation_and_arm_mutations(self):
        # 1. with_skill keeps skills, removes bench + credentials.
        rc = bench.main([
            "setup", "hand_forearm", "--arm", "with_skill", "--rep", "1",
            "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
        ])
        self.assertEqual(rc, 0)
        w_with = self.runs / "hand_forearm" / "with_skill" / "rep1" / "work"
        self.assertTrue((w_with / ".agents/skills/character-art/SKILL.md").is_file())
        self.assertFalse((w_with / "tools/art-bench").exists())
        self.assertFalse((w_with / ".env").exists())

        # 2. without_skill removes character-art and blender-asset skills.
        rc = bench.main([
            "setup", "hand_forearm", "--arm", "without_skill", "--rep", "1",
            "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
        ])
        self.assertEqual(rc, 0)
        w_no = self.runs / "hand_forearm" / "without_skill" / "rep1" / "work"
        self.assertFalse((w_no / ".agents/skills/character-art").exists())
        self.assertFalse((w_no / ".agents/skills/blender-asset").exists())

        # 3. no_loop_rule keeps character-art/SKILL.md but removes the loop section & topology refs.
        rc = bench.main([
            "setup", "hand_forearm", "--arm", "no_loop_rule", "--rep", "1",
            "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
        ])
        self.assertEqual(rc, 0)
        w_nl = self.runs / "hand_forearm" / "no_loop_rule" / "rep1" / "work"
        skill_text = (w_nl / ".agents/skills/character-art/SKILL.md").read_text(encoding="utf-8")
        self.assertNotIn("## Loops: what every part shares", skill_text)
        self.assertNotIn("QuadLoom", skill_text)
        self.assertIn("## Tiers: the same character three times", skill_text)
        self.assertFalse((w_nl / ".agents/skills/character-art/references/topology").exists())

        # 4. worktree checkout mode also yields an isolated clean copy without .git pointer.
        rc = bench.main([
            "setup", "person_n64", "--arm", "with_skill", "--rep", "1", "--mode", "worktree",
            "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
        ])
        self.assertEqual(rc, 0)
        w_wt = self.runs / "person_n64" / "with_skill" / "rep1" / "work"
        self.assertFalse((w_wt / ".git").exists())
        self.assertFalse((w_wt / "tools/art-bench").exists())

    def test_run_refuses_without_yes_and_kills_process_group_on_timeout(self):
        bench.main([
            "setup", "person_n64", "--arm", "with_skill", "--rep", "1",
            "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
        ])
        run_dir = self.runs / "person_n64" / "with_skill" / "rep1"
        marker = run_dir / "work" / "should_not_exist.txt"

        # Refusal without --yes: must not execute the command.
        rc = bench.main([
            "run", str(run_dir),
            "--cmd", f'"{sys.executable}" -c "open(r\'{marker}\', \'w\').write(\'ran\')"',
        ])
        self.assertNotEqual(rc, 0)
        self.assertFalse(marker.exists())
        self.assertFalse((run_dir / "exec.json").exists())

        # Timeout kills the started process group cleanly and records timed_out=True.
        sleeper = self.tmp / "sleeper.py"
        sleeper.write_text(
            "import subprocess, sys, time\n"
            "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\n"
            "time.sleep(30)\n",
            encoding="utf-8",
            newline="\n",
        )
        rc = bench.main([
            "run", str(run_dir),
            "--cmd", f'"{sys.executable}" "{sleeper}"',
            "--timeout", "0.6",
            "--yes",
        ])
        self.assertEqual(rc, 1)
        ex = json.loads((run_dir / "exec.json").read_text(encoding="utf-8"))
        self.assertTrue(ex["timed_out"])
        self.assertLess(ex["wall_seconds"], 10.0)

    def test_full_pipeline_setup_run_score_page_votes_table(self):
        fake_agent = self.tmp / "fake_agent.py"
        stub_inspect = self.tmp / "stub_inspect.py"
        stub_render = self.tmp / "stub_render.py"
        _write_fake_agent_script(fake_agent)
        _write_stub_inspect_script(stub_inspect)
        _write_stub_render_script(stub_render)

        # Create 3 reps x 2 arms on hand_forearm.
        for arm in ("with_skill", "without_skill"):
            for rep in (1, 2, 3):
                self.assertEqual(0, bench.main([
                    "setup", "hand_forearm", "--arm", arm, "--rep", str(rep),
                    "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
                ]))
                rdir = self.runs / "hand_forearm" / arm / f"rep{rep}"
                self.assertEqual(0, bench.main([
                    "run", str(rdir),
                    "--cmd", f'"{sys.executable}" "{fake_agent}" "{{prompt_file}}"',
                    "--timeout", "30",
                    "--max-turns", "12",
                    "--yes",
                ]))
                ex = json.loads((rdir / "exec.json").read_text(encoding="utf-8"))
                self.assertEqual(ex["exit_code"], 0)
                self.assertFalse(ex["timed_out"])
                self.assertEqual(ex["model"], "fake-art-model-1")
                self.assertAlmostEqual(ex["cost_usd"], 0.125, places=6)
                self.assertEqual(ex["tokens"]["total"], 2000)
                self.assertTrue(ex["artifacts"]["glb"])
                self.assertTrue(ex["artifacts"]["blend"])

                # Score (and verify re-runnable without modifying model.glb).
                glb_before = (rdir / "work" / "out" / "model.glb").read_bytes()
                score_args = [
                    "score", str(rdir),
                    "--repo", str(self.repo),
                    "--inspect-cmd", f'"{sys.executable}" "{stub_inspect}" "{{glb}}" "{{profile}}"',
                    "--render-cmd", f'"{sys.executable}" "{stub_render}" "{{out_dir}}" "{{glb}}"',
                ]
                self.assertEqual(0, bench.main(score_args))
                sc1 = json.loads((rdir / "score.json").read_text(encoding="utf-8"))
                self.assertEqual(0, bench.main(score_args))
                sc2 = json.loads((rdir / "score.json").read_text(encoding="utf-8"))
                self.assertEqual(glb_before, (rdir / "work" / "out" / "model.glb").read_bytes())
                self.assertEqual(sc1["checks"], sc2["checks"])
                # Checks absent in checkout are recorded as "not available".
                self.assertEqual(sc1["checks"]["model_bend"]["status"], "not available")
                self.assertEqual(sc1["checks"]["silhouette"]["status"], "not available")
                if arm == "with_skill":
                    self.assertTrue(sc1["checks_passed"])
                else:
                    self.assertFalse(sc1["checks_passed"])

        # Build blind HTML page + separate key file.
        page_html = self.runs / "review.html"
        key_json = self.runs / "review.key.json"
        self.assertEqual(0, bench.main([
            "page", str(self.runs),
            "--out", str(page_html),
            "--key", str(key_json),
            "--seed", "404",
            "--pair-mode", "matched",
        ]))
        html_text = page_html.read_text(encoding="utf-8")
        key_data = json.loads(key_json.read_text(encoding="utf-8"))
        self.assertEqual(len(key_data["pairs"]), 3)
        # Blinding guarantee: arm names must NEVER appear anywhere in page.html.
        self.assertNotIn("with_skill", html_text)
        self.assertNotIn("without_skill", html_text)
        self.assertNotIn("no_loop_rule", html_text)
        self.assertIn("data:image/png;base64,", html_text)
        self.assertIn("both_bad", html_text)
        self.assertNotIn("navigator.userAgent", html_text)

        # Write two anonymous human vote files + one model vote file into votes/.
        votes_dir = self.runs / "votes"
        votes_dir.mkdir(parents=True, exist_ok=True)
        h1_votes = []
        h2_votes = []
        m1_votes = []
        for pid, pinfo in key_data["pairs"].items():
            # Pick whichever side corresponds to with_skill.
            ws_side = "left" if pinfo["left"]["arm"] == "with_skill" else "right"
            h1_votes.append({"pair_id": pid, "choice": ws_side})
            h2_votes.append({"pair_id": pid, "choice": ws_side})
            m1_votes.append({"pair_id": pid, "choice": ws_side})

        (votes_dir / "votes_v_aaaa111122223333.json").write_text(json.dumps({
            "schema": "trino-art-bench-votes-v1",
            "voter_id": "v_aaaa111122223333",
            "judge_type": "human",
            "votes": h1_votes,
        }, indent=2) + "\n", encoding="utf-8", newline="\n")
        (votes_dir / "votes_v_bbbb444455556666.json").write_text(json.dumps({
            "schema": "trino-art-bench-votes-v1",
            "voter_id": "v_bbbb444455556666",
            "judge_type": "human",
            "votes": h2_votes,
        }, indent=2) + "\n", encoding="utf-8", newline="\n")
        (votes_dir / "votes_model_1.json").write_text(json.dumps({
            "schema": "trino-art-bench-votes-v1",
            "voter_id": "model_stub",
            "judge_type": "model",
            "votes": m1_votes,
        }, indent=2) + "\n", encoding="utf-8", newline="\n")

        # Generate Markdown table.
        table_md = self.runs / "table.md"
        self.assertEqual(0, bench.main([
            "table", str(self.runs),
            "--votes", str(votes_dir),
            "--key", str(key_json),
            "--out", str(table_md),
        ]))
        md = table_md.read_text(encoding="utf-8")
        # LF line endings only.
        self.assertNotIn("\r\n", page_html.read_bytes().decode("utf-8"))
        self.assertNotIn("\r\n", table_md.read_bytes().decode("utf-8"))

        # Checks and eyes are in separate sections and never added together.
        self.assertIn("Checks and eyes are reported apart and never added together", md)
        self.assertIn("## 1. Automated checks (every run shown, worst included)", md)
        self.assertIn("## 2. Blind eyes — human votes (separate from checks)", md)
        self.assertIn("### Model votes (reported apart from human votes and checks)", md)
        self.assertIn("Agreement with human majority on shared pairs: **3/3** (100%)", md)
        self.assertIn("## 3. Cost and time", md)
        self.assertIn("$0.7500", md)  # 6 runs x $0.125
        self.assertIn("With three runs per arm, only a large difference counts", md)
        self.assertIn("clear win: with_skill", md)
        # All 6 runs appear individually.
        for arm in ("with_skill", "without_skill"):
            for rep in (1, 2, 3):
                self.assertIn(f"| hand_forearm | {arm} | {rep} |", md)

    def test_small_sample_rule_marks_small_difference_inconclusive(self):
        # 2/3 vs 1/3 passes is only a 1-run difference -> must be inconclusive.
        def _fake_run(passed):
            return {
                "score": {
                    "checks_passed": passed,
                    "checks": {"topology": {"findings_count": 0 if passed else 2}},
                }
            }

        verdict, _ = bench._evaluate_small_sample_verdict(
            "with_skill",
            [_fake_run(True), _fake_run(True), _fake_run(False)],
            "without_skill",
            [_fake_run(True), _fake_run(False), _fake_run(False)],
            {"wins_a": 2, "wins_b": 1, "same": 0, "both_bad": 0, "total": 3},
        )
        self.assertEqual(verdict, "inconclusive")

        # High both_bad (>25%) also blocks a clear win even with 3/3 vs 0/3 checks.
        verdict2, _ = bench._evaluate_small_sample_verdict(
            "with_skill",
            [_fake_run(True), _fake_run(True), _fake_run(True)],
            "without_skill",
            [_fake_run(False), _fake_run(False), _fake_run(False)],
            {"wins_a": 3, "wins_b": 0, "same": 0, "both_bad": 2, "total": 5},
        )
        self.assertEqual(verdict2, "inconclusive")

    def test_no_loop_rule_fails_loudly_when_section_missing(self):
        # Honest failure fixture: if the skill heading changes so the planted bad change
        # would be a no-op, _apply_arm_to_workdir must raise instead of silently passing.
        work = self.tmp / "broken_skill_work"
        skill = work / ".agents" / "skills" / "character-art" / "SKILL.md"
        skill.parent.mkdir(parents=True, exist_ok=True)
        skill.write_text("# character-art\n\nNo loops section here.\n", encoding="utf-8", newline="\n")
        arms_cfg = json.loads((BENCH_DIR / "arms.json").read_text(encoding="utf-8"))
        with self.assertRaises(RuntimeError):
            bench._apply_arm_to_workdir(work, "no_loop_rule", arms_cfg)

    def test_parse_agent_log_metrics_formats(self):
        # NDJSON stream-json where the final line carries modelUsage.
        ndjson = (
            '{"type":"assistant","message":"working"}\n'
            '{"type":"result","num_turns":4,"modelUsage":{"claude-test":'
            '{"inputTokens":500,"outputTokens":200,"cacheReadInputTokens":100,'
            '"cacheCreationInputTokens":50,"costUSD":0.042}}}\n'
        )
        parsed = bench.parse_agent_log_metrics(ndjson)
        self.assertEqual(parsed["format"], "claude-json")
        self.assertEqual(parsed["model"], "claude-test")
        self.assertEqual(parsed["num_turns"], 4)
        self.assertAlmostEqual(parsed["cost_usd"], 0.042, places=6)
        self.assertEqual(parsed["tokens"]["total"], 850)

        # Plain text without JSON returns null metrics cleanly.
        plain = bench.parse_agent_log_metrics("done writing out/model.glb\n")
        self.assertIsNone(plain["format"])
        self.assertIsNone(plain["cost_usd"])
        self.assertIsNone(plain["tokens"]["total"])

    def test_given_briefs_setup_and_prompt(self):
        for brief_name, given_file in (("short_hair", "given/head.blend"), ("coat", "given/body.blend")):
            rc = bench.main([
                "setup", brief_name, "--arm", "with_skill", "--rep", "1",
                "--dir", str(self.runs), "--repo", str(self.repo), "--commit", self.sha,
                "--skip-given",
            ])
            self.assertEqual(rc, 0)
            rdir = self.runs / brief_name / "with_skill" / "rep1"
            meta = json.loads((rdir / "run.json").read_text(encoding="utf-8"))
            self.assertEqual(meta["given_status"], "skipped")
            prompt = (rdir / "prompt.md").read_text(encoding="utf-8")
            self.assertIn(given_file, prompt)

    def test_vote_dedup_and_choice_unflipping(self):
        key_path = self.tmp / "blind.key.json"
        key_path.write_text(json.dumps({
            "pairs": {
                "p1": {
                    "brief": "hand_forearm",
                    "left": {"arm": "without_skill", "run_id": "r_no", "rep": 1},
                    "right": {"arm": "with_skill", "run_id": "r_yes", "rep": 1},
                },
                "p2": {
                    "brief": "hand_forearm",
                    "left": {"arm": "with_skill", "run_id": "r_yes2", "rep": 2},
                    "right": {"arm": "without_skill", "run_id": "r_no2", "rep": 2},
                },
            }
        }), encoding="utf-8", newline="\n")
        vdir = self.tmp / "votes"
        vdir.mkdir()
        # Same voter votes twice on p1 (latest file wins), plus invalid choice ignored.
        (vdir / "01_a.json").write_text(json.dumps({
            "voter_id": "v_same",
            "judge_type": "human",
            "votes": [
                {"pair_id": "p1", "choice": "left"},
                {"pair_id": "p2", "choice": "bogus_choice"},
            ],
        }), encoding="utf-8", newline="\n")
        (vdir / "02_a.json").write_text(json.dumps({
            "voter_id": "v_same",
            "judge_type": "human",
            "votes": [
                {"pair_id": "p1", "choice": "right"},
                {"pair_id": "p2", "choice": "both_bad"},
            ],
        }), encoding="utf-8", newline="\n")
        merged = bench.merge_votes(vdir, key_path)
        self.assertEqual(len(merged["human"]), 2)
        summary = bench._summarize_eyes(merged["human"])
        st = summary[("hand_forearm", "with_skill", "without_skill")]
        self.assertEqual(st["wins_a"], 1)  # p1 right == with_skill
        self.assertEqual(st["wins_b"], 0)
        self.assertEqual(st["both_bad"], 1)
        self.assertEqual(st["total"], 2)


if __name__ == "__main__":
    unittest.main()
