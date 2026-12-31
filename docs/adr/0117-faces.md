# ADR 0117: Faces — joint poses on PC/Web, expression cells on consoles

Status: accepted (December 2026). Issue #397. Format: `TFAC` v1 (`face/<name>` blob, baked from
`assets/art/<name>.face.ron`, riding `asset_pipeline::ui::bake`).

## Context

Characters in Trino need blink, gaze, speech vowels and expressions (`brow_up`, `brow_down`,
`joy`, `anger`, `sorrow`, `surprise`, `blink_l`, `blink_r`, `a`, `i`, `u`, `e`, `o`, plus any
game-specific expression) driven by one game API on every target.

Two constraints shape the design:
- **PC and Web** have up to 128 joints and four weights per vertex (ADR 0055) and accept
  runtime model-space joint matrices via `Renderer::push_joint_pose` (ADR 0078).
- **N64 and 3DS** keep the 32-joint limb budget and tight RAM/ROM ceilings; they cannot carry
  ~25 face joints or morph target deltas, and classic 240p/240p handheld characters read better
  with crisp swapped eye/mouth drawings anyway.

## Decisions

### 1. Why joints and not morph targets (and what would reopen ADR 0055)

- **Eyelids rotate around the eyeball.** A linear morph target moves lid vertices along chords
  that cut into the spherical eyeball mid-blink unless split into many intermediate shapes. A
  lid joint placed at the eyeball center sweeps vertices on an arc at constant radius, clearing
  the eyeball across all 5 steps of a blink with one rotation.
- **Zero new vertex/shader paths.** Joints reuse the existing `SKW4` skinning, `push_joint_pose`,
  shadows, outlines, markers, and both GPU and CPU T&L paths with zero shader or TMDL changes.
  Morph targets would require per-vertex delta streams in TMDL, a second skinning pass in both
  CPU and GPU T&L (and WebGL2), and memory per morph × vertex, while contributing nothing on
  the consoles.
- **Fits inside ADR 0055's 128-joint budget.** A standard humanoid (22 body + 30 fingers = 52
  joints, ADR 0116) plus ~21 face joints and 2 eye joints totals ~75 joints, well below 128.
- **What would reopen ADR 0055:** Author the reference character's full face (#387) with joints
  first. Only if a documented list of required expressions (such as a sharp cheek/nose sneer or
  asymmetric lip curl) cannot be reached by joints, with side-by-side renders and vertex/memory
  numbers proving why, should an issue be opened to revisit morph targets.

### 2. One authored file (`assets/art/<name>.face.ron`), split at bake (`TFAC` v1)

Each character has `assets/art/<name>.face.ron` naming its model, optional `head` joint,
PC/Web `poses` (rotation vectors in degrees, moves in centimetres, in glTF rest space +Y up,
+Z forward, independent of bone roll), `gaze` (`left`/`right` eye joints, yaw/pitch limits,
`lid_up` follow factor), console `eyes` and `mouth` sprite maps, `life` (blink/glance timing),
and cull `distance`. Optional fields serialize bare; unknown fields are errors.

The bake produces `face/<name>` (`TFAC` v1, validated with no panics, fuzzed by `tfac`):
- **Web** writes `HAS_POSES` only (no cell table).
- **N64 and 3DS** write `HAS_CELLS` only (no joint/pose tables; `joint_count = 0`). When a
  wide-skeleton PC model has `platforms = ["pc", "web"]`, the console bake still reads its
  rest-pose head transform so console variants share the same `face/<name>` blob.
- **PC** writes both `HAS_POSES | HAS_CELLS` so the PC's console simulation profiles
  (`SimProfile::N64`, `SimProfile::N3ds`) and the editor's side-by-side Face panel render the
  exact console cells from the same bake.

`mirror_x` models set the `MIRRORED` flag and mirror pose rotation Y/Z and shift X at bake time
(matching `S·M·S` in TMDL), so authored glTF poses work identically on mirrored characters.

### 3. Runtime (`trino_core::anim::face`, `no_std`, zero allocations)

- `ExprId` is `const fn` FNV-1a of the expression name, with `Expr::*` and `Vowel::*`
  constants; custom game names work identically.
- `Face` is a small fixed-size value (`MAX_ACTIVE = 16` slots) owned by the game: `set`,
  `fade`, `speak`, `look_at`/`look_dir`/`look_ahead`, `life(bool)`, `update(&rig, &head_world,
  dt)`, `event(&str)`, `clip_event(&rig, EventId)`, `apply(&rig, joints)`, `cell_eyes`,
  `cell_mouth`.
- **Additive poses and eyelid closure:** Same-named weights clamp to `0..=1`; multiple
  expressions sum their rest-space rotation vectors and shifts before forming one quaternion
  per joint. Eyelid closure (`blink_l`/`blink_r` plus automatic blink) runs last via
  `toward_closed`: two closing sources (e.g. blink + joy) never pass the closed pose, and a
  fully closed lid stays closed regardless of any opening expression added (e.g. surprise).
- **Tiers by `Caps::face_tier`:** `FaceTier::Joints` on PC native and Web; `FaceTier::Cells`
  on N64, 3DS and the PC's console profiles.
- **Default `Renderer` convenience (no `GAME_API_VERSION` bump):**
  - `Renderer::camera_eye(&self) -> Option<Vec3>` (implemented by PC/Web, N64, 3DS).
  - `Renderer::pose_face(model, anim, world, &rig, &face) -> Option<AnimRef>` poses face joints
    on the `Joints` tier and pushes once via `push_joint_pose`; past `rig.distance()` from the
    camera, or on the `Cells` tier, nothing is evaluated and `anim` is returned unchanged. The
    joints-tier body is compiled out on `target_os = "none"` and `"horizon"`.
  - `Renderer::draw_face_cells(eyes, mouth, head_world, &rig, &face, &params)` draws the eye
    and mouth plates on the `Cells` tier with `ModelParams::texture` swapped to the chosen cell
    (neutral past `distance`); no-op on `Joints`. Plates are ordinary textured models, so zero
    backend rendering changes are required.
- Games combining faces with helper/spring joints call `pose_joints`, `face.apply`, the spring
  pass, and one `push_joint_pose`.

### 4. Clip events (`face:<expr>:<weight>[:<seconds>]`)

Animation clips carry hashed `EventId`s, not strings, on all targets. Rather than shipping
strings to consoles, the bake scans all `face:` events in `assets/manifest.toml` and stores
`(EventId, ExprId, weight, fade_seconds)` records inside `TFAC`. At runtime `face.clip_event(
&rig, ev.id)` resolves any `face:` event in O(events) with zero string storage or float parsing
on consoles; `face.event(&str)` stays available for tools and scripts.

### 5. Presentation only (replays and saves)

`Face` depends on the head's animated world matrix, frame `dt`, and its own blink/glance seed;
nothing in simulation reads it back. Games MUST keep `Face` out of `Game::state_hash` and
saves so replays match identically with faces on, off, or across tiers.

### 6. Tools and editor

- `cargo xtask face list|check|shot`: validates joints, sprites (with near-candidate
  suggestions), required expression names, clip events, and N64 TMEM (`<= 32x32` CI4 target;
  overflows are errors); renders head-framed single views or `--sheet` expression grids on any
  platform.
- Editor Animation tab › **Face**: expression sliders, 2D gaze pad, automatic life toggle, and
  PC (Joints) + N64/3DS (Cells) previews side by side.

## Cost

Measured via `cargo test --release -p trino-platform-pc --test face bench_faces_1_and_10 -- --ignored --nocapture`
(8-joint procedural head on host CPU + headless GPU):

- Pending measurement (updated in this commit).
- Past `distance`: `pose_face` returns `anim` immediately with zero joint posing and zero
  `push_joint_pose` calls.
- Console binary cost: `Face::apply` and `pose_face`'s body are compiled out on
  `target_os = "none"` / `"horizon"`; console builds link only `TFAC` cell/event lookup and
  the `faces` self-test step (200-byte `.rodata` fixture, `optimize(size)`).
