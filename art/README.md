# Art plans (`art/<name>/plan.ron`)

An art plan records the parts of a multi-part 3D model, their references, triangle
budgets, border contracts, quality gates and who approved each part. Plans live under
`art/<name>/plan.ron` — outside `assets/` — so they never enter an asset bake or a
release package.

Props may skip all of this; plans are for models built part by part across sessions.

## Format

Optional fields may be omitted and are written bare (not wrapped in `Some(...)`).
Unknown fields and invalid contracts fail with file, line and column.

```ron
// art/example/plan.ron
(
    model: "models/example",
    brief: "Hero character; camera gets to half a metre in dialogue",
    sheet: "art/example/sheet.png",
    targets: {
        "pc": (triangles: 12000, joints: 90),
        "n64": (triangles: 500, joints: 12),
    },
    parts: [
        // Each border name is a contract shared by the parts that meet there.
        (
            name: "head",
            refs: ["art/example/ref/head.png"],
            triangles: 2600,
            borders: { "neck": 16 },
            gates: [Inspect, Topology, Silhouette],
            state: Approved,
            approval: (
                by: "Vitor",
                at: "2026-12-30",
                fingerprint: "0123456789abcdef0123456789abcdef",
            ),
        ),
        (
            name: "torso",
            triangles: 3200,
            borders: { "neck": 16, "wrist": 12 },
            gates: [Inspect, Topology],
            needs: ["head"],
            state: Review,
            note: "neck border matches 16 edges and silhouette passes",
        ),
        (
            name: "hand",
            mirrored: true,
            triangles: 900,
            borders: { "wrist": 12 },
            needs: ["torso"],
            gates: [Inspect, Bend, Weights],
            state: Todo,
        ),
    ],
    origin: Original, // or Generated(tool: "...", ...) / Downloaded(author: "...", source: "...", license: "CC0-1.0")
)
```

## Commands

```sh
cargo xtask art status  <name> [part] [--json]
cargo xtask art check   <name> [part] [--json]
cargo xtask art review  <name> <part> [--note "why it passes"] [--json]
cargo xtask art approve <name> <part> [--by <who>] [--reason "..."] [--agent] [--json]
cargo xtask art reopen  <name> <part> [--reason "..."] [--json]
```

- **Status** (`status`) starts a session: prints what is approved, waiting for a person,
  ready next (parts whose `needs` are all approved), blocked, and totals vs target budgets.
  It never edits `plan.ron`.
- **Part dumps & fingerprints:** Blender's `tools/blender/art_tools.py::part_dump(obj, path)`
  writes a canonical JSON dump under `target/art/<name>/parts/<part>.part.json` (generated,
  not committed). Moving one vertex changes its FNV-1a 128-bit fingerprint and sends an
  approved part back to `Review (changed since approval)` (`check` writes the state back;
  a missing dump is reported as `not built here` and never reopens).
- **Gates:** each gate reads or writes `target/art/<name>/<part>/<gate>.json`
  (`{ ok, summary, fingerprint, numbers, pictures }`); `check` runs `Inspect` itself and
  writes `target/art/<name>/<part>/check.json`. Stale or missing gate results block
  `approve` unless `--reason "..."` is recorded.
- **Approval is a person's:** when `--agent`, `TRINO_AGENT=1` or `CLAUDECODE` is set,
  `approve` refuses unless the part declares `agent_may_approve: true`. Agents use
  `art review <name> <part> --note "..."` instead.
- **Surgical edits:** `check`, `review`, `approve` and `reopen` edit only the changed
  fields of that part's tuple, keeping comments, formatting and field order intact.
