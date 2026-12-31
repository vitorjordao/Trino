# Trino Art Bench (`tools/art-bench/`)

Measure whether a skill (`character-art`, `blender-asset`) or a Blender helper actually
improves 3D art produced by an agent — on the same small briefs, with checks and blind human
eyes reported **apart** and never added together (GitHub issue #404).

Python 3 standard library only outside Blender; runs on Linux, macOS and Windows.

## The 8 briefs (`briefs/<name>/`)

Each brief is sized for one agent session and writes `out/model.blend` and `out/model.glb`:

| Brief | Profile | Quads | Max tris | Notes |
|---|---|---|---:|---|
| `hand_forearm` | `bends` | yes | 1 600 | First-version pair (#404) |
| `head` | `bends` | yes | 2 600 | Head without hair |
| `boot` | `bends` | yes | 1 200 | Single left ankle boot |
| `short_hair` | `rigid` | yes | 2 000 | Fitted on `given/head.blend` from `body_tools.py` |
| `coat` | `bends` | yes | 2 000 | Fitted on `given/body.blend` from `body_tools.py` |
| `dog_n64` | `rigid` | no | 400 | Rigid-part N64 quadruped |
| `lantern` | `prop` | no | 600 | Static handheld prop |
| `person_n64` | `rigid` | no | 350 | Five-part N64 person; first-version pair (#404) |

Start small: run the first-version pair (`hand_forearm` and `person_n64`) across two arms
(`with_skill` vs `without_skill`) with 3 repetitions each before running all 8 briefs.

## When to run it — and why never in CI

- **When to run:** before and after any change to `.agents/skills/character-art/`,
  `.agents/skills/blender-asset/`, or a helper in `tools/blender/` that claims to improve
  model quality. Paste the Markdown output of `bench.py table` into the pull request.
  A helper that does not help is marked so in the skill or removed.
- **Why never in CI:** real runs invoke paid LLM APIs and take minutes per repetition.
  `bench.py run` refuses to start without `--yes`. Only the offline tooling unit tests
  (`test_bench.py`, run via `cargo test -p xtask --test art_bench`) run in CI.

## Running and repeating a bench

All runs live under an untracked folder (for example `tools/art-bench/runs/exp1`, gitignored).

### 1. Setup clean copies (3 reps per arm)

```sh
for arm in with_skill without_skill; do
  for rep in 1 2 3; do
    python3 tools/art-bench/bench.py setup hand_forearm \
      --arm "$arm" --rep "$rep" --commit HEAD --dir tools/art-bench/runs/exp1
  done
done
```

Each `setup` extracts a clean copy of the stated commit (`git archive` by default, or
`--mode worktree`), strips `tools/art-bench/` and any credential files so the agent never
sees other runs or scores, removes/patches the paths listed for that arm in `arms.json`, and
(for `short_hair` and `coat`) runs `prep_given.py` in Blender to build `given/head.blend` or
`given/body.blend` from `tools/blender/body_tools.py`.

### 2. Run one agent session (`--yes` required)

```sh
python3 tools/art-bench/bench.py run tools/art-bench/runs/exp1/hand_forearm/with_skill/rep1 \
  --cmd "claude -p --output-format json --max-turns {max_turns} < {prompt_file}" \
  --timeout 900 --max-turns 40 --yes
```

`run` executes in the clean copy's own process group (killing only that process group on
timeout), saves `agent.stdout.log`, `agent.stderr.log` and `exec.json` (start/end UTC, wall
seconds, exit code, and tokens/cost parsed from Claude Code's `--output-format json`).

### 3. Score checks and render fixed cameras (re-runnable)

```sh
python3 tools/art-bench/bench.py score tools/art-bench/runs/exp1/hand_forearm/with_skill/rep1
```

`score` never modifies the model and can be re-run from the stored folder at any time. It
runs every check present in the checkout (`cargo xtask model inspect --json --topology`,
budget, `model bend`, silhouettes), records `not available` for checks absent from the
checkout, and renders the brief's fixed cameras (solid + wireframe) via `render_fixed.py`
and `tools/blender/qa_render.py` into `pictures/`.

### 4. Build the blind review page and collect votes

```sh
python3 tools/art-bench/bench.py page tools/art-bench/runs/exp1 \
  --out tools/art-bench/runs/exp1/review.html \
  --key tools/art-bench/runs/exp1/review.key.json \
  --seed 404
```

- `review.html` is **one self-contained HTML file** with embedded base64 images, randomized
  pair order and left/right flips, and salted hash IDs. No arm name appears in the HTML
  source; keep `review.key.json` separate until voting is done.
- Open `review.html` in a browser, pick `Left`, `Right`, `Both bad`, or `Same`, and click
  **Download votes JSON**. The downloaded file carries only a random anonymous `voter_id`
  (no name, no user agent, no personal data).
- Drop one or more downloaded vote JSONs into `tools/art-bench/runs/exp1/votes/`.

### 5. Build the Markdown table

```sh
python3 tools/art-bench/bench.py table tools/art-bench/runs/exp1 \
  --votes tools/art-bench/runs/exp1/votes \
  --key tools/art-bench/runs/exp1/review.key.json
```

Checks and eyes are printed in separate sections and never added together. Every run is
shown, including the worst run, alongside total cost and time.

### How to repeat a run from a stored folder

Every run directory stores `run.json` (`brief`, `arm`, `rep`, `seed`, `commit`,
`checkout_mode`) and `prompt.md`, plus `exec.json` (`cmd_template`, `timeout_seconds`,
`max_turns`, `model`). To repeat a run on another machine:

1. Read `brief`, `arm`, `rep`, `seed`, and `commit` from `<stored-run>/run.json`.
2. Run `bench.py setup <brief> --arm <arm> --rep <rep> --seed <seed> --commit <commit> --dir <new-runs-dir>`.
3. Run `bench.py run <new-run-dir> --cmd "<cmd_template from exec.json>" --timeout <timeout_seconds> --max-turns <max_turns> --yes`.
4. Run `bench.py score <new-run-dir>` (or re-run `bench.py score <stored-run>` directly to re-check an existing run's outputs).

## How to plant the bad change (`no_loop_rule`)

A bench that cannot detect a known regression is not trustworthy. `arms.json` includes the
planted bad-change arm `no_loop_rule`, which keeps `character-art` but strips:

- the `## Loops: what every part shares` section from `character-art/SKILL.md`,
- the loop-planning bullet (`QuadLoom`) and topology-reference pointer, and
- `character-art/references/topology/`.

Run `with_skill` vs `no_loop_rule` (3 reps each) on `hand_forearm` (and optionally `head`):

```sh
for arm in with_skill no_loop_rule; do
  for rep in 1 2 3; do
    python3 tools/art-bench/bench.py setup hand_forearm \
      --arm "$arm" --rep "$rep" --commit HEAD --dir tools/art-bench/runs/sensitivity
  done
done
```

Score, blind-judge, and generate the table. If `with_skill` does not separate from
`no_loop_rule` in checks or blind eyes, the bench is not sensitive enough yet — record that
finding in the PR before trusting other ablations.

## Small-sample decision rule

With three runs per arm, only a large difference counts — noise easily moves 1 of 3 runs.
An arm counts as clearly better on a brief only when **both**:

1. **Checks:** it wins at least **2 more** passes out of 3 (or its worst run beats the other
   arm's best run with no overlap), **and**
2. **Blind eyes** (when votes exist): it wins at least **75 %** of decisive human votes
   (excluding `same` and `both bad`), with at least **3** decisive votes and at most **25 %**
   of total votes marked `both bad`.

Anything smaller is reported as **inconclusive**. Model votes, if ever collected
(`"judge_type": "model"`), are printed in a separate subsection with their agreement rate
against human votes and are never used without human comparison first.
