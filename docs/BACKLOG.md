# Trino — ranked backlog

The October 2026 backlog (18 items plus hygiene) is **done**: see the record below. The
format and ABI decisions are in `docs/adr/0005-backlog-pass-formats-and-services.md`.

The ranked list after it is what the pass itself surfaced. Ranking is by **what blocks
shipping a 3D game first**, then by cost:
- S: up to 1 day
- M: up to 1 week
- L: more than 1 week

## Next — ranked

- **Relief edges left-overs (S–M, #368, ADR 0124):** a strip of quads along the edges instead of
  bisection (fewer triangles on boxes and walls); the layers' height (slot alphas) as the source;
  parallax on a skinned model with a strip (it marches whole and tears at grazing angles, ADR
  0124 §6: the march's share needs a stream beside the joints); the shell on the edges
  as a feature of its own, if the strip's edges are not enough (ADR 0124, "The comparison with C
  and D"). From its review: many
  separate stones hit the vertex and triangle limits with a message that does not name
  `relief_edges`; the bake time grows with points times sharp edges (100 cubes: 1.3 s); the
  editor reads a relieved model's master a second time to count the strip. A palette model with
  `relief_edges` and a parallax has a hard step at the strip (whole triangles march or not, ADR
  0124 §6): the ramp needs the share in a stream a palette draw leaves free.

- **Texel density left-overs (S–M, #363, ADR 0120):** the `density` debug view (#362's
  shaders; the formula and the CPU colors are in `trino_core::texel_density`), layers
- **Texel density left-overs (S, #363, ADR 0120):** the `density` view in a console's
  look and its per-model targets (ADR 0119 §3), layers
  named by materials so scenes can have them (#188), trim strip names (#369).

### P0 — blocks a real N64 release

1. **N64 render throughput: grow the RSP path** (M). castle64 is CPU-light now.
   - castle64 frame, emulated N64 ms (update + render − begin, queue drained):

     | Scene | Before the plan | CPU T&L, same ROM | **RSP T&L (ADR 0007)** |
     |---|---|---|---|
     | hub | 76.1 | 38.0 | **13.1** |
     | green-hills | 37.3 | 19.4 | **7.3** |
     | lava-land | 49.1 | 21.1 | **7.3** |
     | sky-tower | 31.2 | 18.5 | **7.2** |
     | throne | 43.4 | 15.4 | **8.4** |

     The CPU T&L column comes from the same ROM as the RSP column (`cpu-*` scenes,
     with RSP draws switched off). Both are measured with the queue drained at the end
     of each frame. "Before" predates the drain, which only adds time, so the
     76.1 → 13.1 comparison is conservative.
   - Next, best first:
     - **(a)** Measure on real hardware. ares doesn't model RDP fill time, so the RDP
       may now bind first.
     - **(b)** Near/guard-band clipping on the RSP. The draws that still clip (big
       floors and walls) are the hub's remaining 4.6 ms of CPU T&L.
     - **(c)** Overlay coverage: done for Flat, fog, colored light, emissive,
       double-sided, textures, rigid skeletons and water with its ripples and rings
       (GitHub #69, ADR 0018). Left: palettes, smooth skins.
     - ~~**(d)** An RSP term in `N64_COST`~~: **done** (#69, ADR 0018 §7): RSP triangles,
       water surfaces priced apart (`RspWork`), and the RSP draws' CPU side in
       `scene budget`.
     - **(e)** Merge the hub's static blocks (2b): authored scenes merge their `static` pieces since
       #378 (ADR 0134); castle64's hub is Rust data, so it is left as it is.
2. **Freeze `TSCN` v1 at the first release** (S). Until then the layout may still grow.
   Afterwards, every change bumps the version and adds a migration (ADR 0005 §3).

### P1 — the next quality and reach jump

- **Surface palettes, left over (#367, ADR 0123)** (M). Asset groups for a palette's layers
  (they are in `boot` only), a debug view of the surfaces and weights (#362), a dithered
  level-of-detail change, editing a palette in the editor.

- **Profiler follow-ups (#62, ADR 0030; #79, ADR 0038)** (S–M each).
  - A trace from a real N64 (SummerCart64) and a real 3DS (3dslink), and the hardware's
    ISViewer/USB print cost per line (#123; ares: ~310 µs a line).
  - Zones on other threads (the PC's T&L workers, the audio stream, the 3DS worker core)
    with a track per thread instead of the shared ring's try-lock (#130).
  - ~~The rest of #79: named scopes inside the N64 renderer's hot paths with an A/B over
    layouts (`perf ab`), backend counters (memo hits, rspq words), the RSP cost report~~:
    **done** (#79, ADR 0038: `--prof scopes|rsp|sample`, `perf report|ab`, `rsp count`,
    the Profiler's Reports and A/B views).
  - ~~The trace flush on the N64 costs ~115 ms per 60 frames over ISViewer~~: **done**
    (#79): the play loop prints a 60-frame ring over the next 60 frames; a binary channel
    stays an option for hardware (#123).
  - `memo_evict` counts a store over any other key, stale or live: a memo that thrashes
    and one that overwrites dead entries look alike. A live/stale split (a frame stamp
    per slot, traced builds only) would tell them apart.
  - The 3DS `--trace` ring overflows on the timed scenes (`events lost`, a second
    `<scene>#2` session); a ring sized per scene, or a flush per frame like the N64's.

- **Shipping follow-ups (#61, ADR 0029)** (S–M each).
  - Minidumps behind a feature (`minidumper` + `crash-handler`: an out-of-process
    monitor) for crashes that aren't Rust panics (a driver, `abort`).
  - ~~The input-replay tail in crash reports once #67 records input~~: **done** (#67:
    `crash-*.trec` beside the report, the last 3 600 frames).
  - A first real Steam submission: the manual checklist (app 480: unlock, stats, Cloud
    round trip on two machines, rich presence, the Deck) on a machine with a client.
  - The `.cia` on a real 3DS (FBI); a `[3ds]` exheader option for apps that need more
    services or memory.
  - Epic/GOG backends behind `StoreApi`; itch.io/Newgrounds adapters for the Web.
  - A Flatpak beside the AppImage; a Windows installer (MSI/Inno) if a store asks.

- **Web target follow-ups (#47, ADR 0019)** (S–M each).
  - ~~Opus/Vorbis sounds in the packs (#53)~~: **done** (ADR 0021): Vorbis `TSN2` in
    pack v2; Solid Eleven's pack 3.07 → 2.18 MB (gzip 1.09 → 0.50 MB).
  - Web audio in an AudioWorklet (#53 follow-up): streams schedule chunks 1 s ahead on
    the main thread, so a hidden tab runs dry after 1 s. A worklet needs a second wasm
    instance and a `SharedArrayBuffer` ring (COOP/COEP).
  - ~~Lazy asset bundles (#56)~~: **done** (ADR 0022): a group's bundle downloads the
    first time the game loads it; the pack holds `boot` only.
  - `wasm-opt` on the release wasm (~4.5 MB before compression), and wasm threads
    (they need COOP/COEP from the host).
  - A real-device pass on Safari (macOS/iOS) and a phone GPU: CI runs Playwright's
    WebKit on WebGL2 only.
  - Pixel probes in the browser's `engine_checks`: no synchronous read-back, so they
    are `skipped` there (the goldens cover the pixels).
- **Quality presets follow-ups (#55, ADR 0023)** (S–M each).
  - A temporal upscaler (FSR 2-style) once the renderer has motion vectors and jitter.
  - A bench scene from the game (a project-chosen scene) for games much heavier than
    the engine's.
  - ~~The post level takes effect with #64~~: **done** (#64, ADR 0033: bloom levels and
    resolution per preset; Off keeps the tonemap and grading).
  - A run on a real Steam Deck and a phone GPU (measured so far: llvmpipe, SwiftShader,
    an AMD Radeon iGPU and an RX 7800 XT on Windows).
  - Dynamic resolution's full-size clear and MSAA resolve (1–3 ms on llvmpipe with 4×
    MSAA at half scale): a partial resolve if a preset with MSAA ever turns it on.
- **Accessibility follow-ups (#60, ADR 0027)** (S–M each).
  - ~~The PC/Web correction filter (daltonization) for content without semantic
    palettes~~: **done** (#64, ADR 0033 §6: `AccessSettings::cvd_filter`).
  - ~~Text scale for text a game draws itself (`draw_text` HUDs: castle64's counters,
    Solid Eleven's hand-drawn menus and match HUD)~~: **done** (#95, #86 item 8): all 18
    Solid Eleven menus and the 3DS touch screen are now UI-system screens (`examples/solid-eleven/ui/*.ui.ron`),
    and both Solid Eleven's match HUD and castle64's HUD counters scale up to 200 % text.
  - ~~The Inspector's palette slots by semantic name~~: **done** (#96: scene v8 `palette`,
    Inspector › Model › Color slots, `draw_nodes_with`; ADR 0027 §10).
  - The sprite-icon hint (`icon_hint`, a mean opaque color within ΔE 12 of a `distinct`
    color) is a warning, and `access check` fails on warnings. A project whose art merely
    resembles a team color must add an icon or rename the group; an allow-list per sprite
    would be the escape hatch if one asks.
  - Plan & Party's status colors and Solid Eleven's menus on semantic palettes; speaker
    names and colors for dialogue captions; caption fonts per language with #59.
  - A ready-made Accessibility page in the core (like `GraphicsOptions`) for games that
    don't use the starter screen.
- **UI system follow-ups (#58, ADR 0024)** (S–M each).
  - ~~The rest of Solid Eleven's menus as screens~~: **done** (#95, #86 item 8). Plan &
    Party's menus remain in its own repository.
  - Text entry (a name, a save slot): an on-screen keyboard screen for the consoles.
  - Transitions and animated focus (a slide, a fade) — today a screen changes in one frame.
  - ~~Localization beyond plain strings (#59)~~: **done** (ADR 0026). ~~Text scale with
    high-contrast themes (#60)~~: **done** (ADR 0027).
  - The interface scale on the Graphics page (`DisplaySettings::ui_scale` is stored and
    applied, but only a game's own options page sets it).
  - ~~A scissor for partly visible children in a `Scroll`~~: **done** on the PC and the
    Web (ADR 0062). The consoles still draw a child whole or not at all.
- **Story scene follow-ups (#380, ADR 0136)** (S–M each).
  - The first 3D frame of the old street (#361) is still 37–46 ms on the PC (about 20–27
    after it): 13 MB of static shadow casters are sent then, and the level's first submit is
    14–18 ms of CPU. Send the casters during the load, then split what is left
    (`scene_player.rs::the_recap_covers_the_old_street_load`).
  - The Web without block compression uploads one of the street's textures in a 53 ms
    pump; the consoles' recap is measured with a stand-in level group only.
  - Text-only panels on the N64 with more than two layers (merged at bake time).
- **2D text, scissor and triangles on the consoles (#196, ADR 0062)** (M). The hardware
  has a scissor, rotated sprites and triangles; nothing wires them up yet, because the
  N64 code is at the 4 MB limit (#210).
- **Localization follow-ups (#59, ADR 0026)** (S–M each).
  - Plan & Party (another repository) on the engine's tables: its `pnp8` glyph set
    becomes `chars = "auto"` + `extra_chars`, its `i18n.rs` a `Localizer`.
  - Gender and grammatical case (Fluent-style selectors) as a `Select` entry: a new
    `TSTR` record flag.
  - Right-to-left scripts and shaping: the text layout is left to right.
  - Keep a table's comments when the editor or `i18n import` rewrites it (both rewrite
    the whole file today).
  - A language menu page in `trino_core::options` (the tables' `name`s), next to the
    Graphics page.
  - Solid Eleven picks its first language from `Platform::system_language()` (it starts
    in English and saves the player's choice).
- **PC GPU T&L for the draws it still rejects (#51 follow-up, ADR 0016 §11)** (M).
  Translucent draws (the painter order per triangle), water and per-pixel lit draws
  stay on the CPU path. A per-pixel lit GPU path would compute the lit pipeline's
  surface varyings in the vertex stage; translucency needs a sorted GPU path. The Web
  target (#47) reuses the GPU path as it is.

3. ~~**Console packaging for standalone projects**~~: **done** (2026-10-14, ADR 0008, the
   "Done — external console projects" table below).
4. **Publish the engine crates** (S–M). Publish `trino-core`, `trino-game-api` and
   `trino-runner-pc` to crates.io, with a semver policy tied to `GAME_API_VERSION`
   and the format versions. Standalone projects then default to registry deps; they
   use path or git deps today.
5. **N64 depth precision** (S–M).
   - The 16-bit z with `NEAR = 0.05` z-fights coplanar decals; the showcase pond
     needed 10 cm.
   - Workaround that works today: draw the world at a smaller scale (1/128 gives about 1 cm per depth step at 40–60 m). A per-camera depth near would
     make it unnecessary.
   - ~~A material `decal` flag~~: **done** (issue #186, ADR 0066) on every target, by moving
     the mark a few depth steps and its slope on the CPU T&L.
   - Open: a nearer precision for the rest of the scene (a near plane per scene), and
     `Z_MODE_DECAL` on the RSP path, for marks with many triangles.
6. **RDP antialiasing + the VI AA/divot stage** (M).
   - With rdpq AA enabled, partial coverage reaches the VI. The `AA_DEDITHER` filter
     already set in the shim would then antialias edges and run the divot filter.
   - The PC look would need coverage, for example from MSAA resolve.
   - Then extend the ares golden and the `n64_parity` bound to cover it.
7. **3DS performance numbers** (M). The 3DS renderer's stages are traced since #62
   (`test 3ds --trace`), but Azahar is not cycle-accurate. The work counters are identical to the N64 anyway
   (`tests/perf/castle64_work.toml`). Add a profile only once there is a timing
   source worth trusting (hardware, or Azahar's CPU clock scaled).
8. **Run the new CI jobs on GitHub** (S). The emulator jobs were verified in local
   containers that replicate each job, not on Actions. Watch the first runs:
   - ares image build time and cache;
   - lavapipe speed under the 300 s harness timeout;
   - Azahar under Xvfb (the 3DS golden matched exactly with llvmpipe in the local
     replica);
   - the N64 perf ceilings with CI's nightly (layout shifts should fit the headroom).
9. **A second N64 emulator cross-check** (M). mupen64plus with angrylion-plus, as an
   independent check of the ares golden. Skipped in this pass: ares's parallel-RDP is
   bit-exact and already the reference.

8. **RSP streaming per draw** (S). The "streaming hang" was a lost RSP wake-up
   (the RSP halted with SIG_MORE set; see AGENTS.md › Pitfalls), fixed by
   `docker/n64/rsp-lost-wakeup.patch`. Chunks of 8 stay until single-draw streaming
   is re-measured with the patch.
9. ~~**3DS bottom screen**~~ Done (2026-10-14): `Renderer::set_screen`, touch in the
   bottom screen's own pixels (`pointer_screen`), simulated on PC. The typed API and
   3D on the bottom screen followed (2026-10-15, see Done below).
10. **N64 Mouse** (S). Fill `InputState::pointer` from the N64 mouse peripheral
    (libdragon's joypad styles).
11. **Gamepads on Linux without libudev at build time** (S). An evdev backend, or a
    dlopen'd udev, so `gamepad` can be on by default.
12. ~~**Palette draws on the N64 RSP**~~ Done (2026-10-29, GitHub #122, ADR 0018 §9):
    `TrinoCmd_DrawPal` on the colored and textured overlays, the slot in the RSP copy;
    the `micro-palette` crowd 51.2 → 7.2 ms in ares (see Done below). Left: memoizing
    palette draws, palettes on the water overlay.
13. **Hardware deploys, first run on real devices** (S). `run n64 --device sc64|everdrive`
    and `run 3ds --device network` (`docs/HARDWARE.md`) are tested with stub loaders
    only. Run each on a physical SummerCart64, EverDrive 64 X7 and 3DS. Confirm three
    things: the USB/3dslink log reaches the terminal; Luma3DS break-on-start (port
    4003) catches a Homebrew-Launcher `.3dsx`; the USB log doesn't skew the
    self-test's frame times. Then take P0 1(a) (RDP time on real hardware) from those
    runs. A gdb path for the N64 (UNFLoader `-g` with libdragon's GDB support) is not
    wired yet.

13. **Point lights on the N64 RSP** (M). A draw a local light reaches runs the CPU T&L
    (ADR 0010 §4): the throne room's star went from 0.14 ms to 1.3 ms. Add one or two
    point lights to `rsp_trino.S` (per-vertex distance, `vrsq`, falloff), behind the
    oracle and a CPU-vs-RSP pixel check, then drop `RspReject::LocalLight` for them.
14. **Lights in scenes: what is left** (S). Done in ADR 0088: the `light` component, the choice,
    the editor and the budget. Left: `unity import` mapping the export's lights, and the
    showcase's lamp posts carrying one.
15. **Grow the 3DS GPU path** (M, ADR 0012). Textured meshes (alpha-tested first, then
    the blended ones in painter order), fog in `tnl3d.v.pica`, rigid skeletons (joint
    matrices as uniforms), local lights per vertex in the shader. Then measure on a
    real 3DS: Azahar doesn't time the GPU.
16. **PICA200 fragment lighting on the 3DS** (M). The 3DS evaluates local lights per
    vertex today; its GPU could do it per fragment with normals passed through the
    citro3d shim (the PC's lit pipeline needs the same data).

- **Building helpers follow-ups (#371, ADR 0127)** (S each). `model inspect` lists the
  masks once #367 adds TMDL `SURF`; the engine has no underground flag, so a density tool there (#363) needs
  one or takes faces below `y = 0`; `bake_maps` is Python, too slow for 1024 px maps.

### P2 — when a game asks for it

- **Foliage: what is left** (M, GitHub #374, ADR 0130). Left: the overdraw view (#362),
  flutter masks painted on the engine's own plants, paint on a prefab part's lawn, console
  plants with models of their own, measured budgets (the triangle ceilings are estimates), and
  a cheaper far field: merge far patches or draw a clump per cell (impostors would save under a
  millisecond, ADR 0130 §13).
- **Surface maps: what is left** (S each, ADR 0121, GitHub #365):
  - The `GraphicsOptions` page has no row for the `surface` level: a game sets it in
    `QualitySettings`, and the presets hold it.
  - An entity (`EntityStore::spawn_surfaced`) has one set for its whole model, not one per submesh.
  - The N64 profile draws the master of a `bake_light` sprite whose N64 override has another size.
  - Toon, water and liquid draws take no maps.
  - Parallax (#366) has its fields in the set and no shader yet.
- **`scene shot` for art work** (S, found writing the `environment-art` skill, #364). Four gaps that
  cost whoever builds a place: it ignores `materials: [..]` per part (`xtask/src/post.rs` and
  `xtask/src/access.rs` call `draw_model_matrix` where the scene player and the editor call
  `item.draw_with`); it bakes every asset at each call (`bake_all_with`, not `bake_if_stale`); `cargo xtask scene`'s
  - Parallax (#366) and palettes (#367) have their fields in the set and no shader yet.
  - Palettes (#367) have their field in the set and no shader yet.
- **Parallax: what is left** (ADR 0122, GitHub #366):
  - Relaxed cone maps (§10), if a picture with thin features shows what the linear search skips.
  - Silhouettes stay flat: displacement is #368's comparison.
  - The base tier's sun map follows the flat face without `write_depth`.
  - The march reads heights at an isotropic level (ADR 0122 §3): anisotropic reads cost 0.4 to
    1 ms more at High, if a grazing surface ever shows the blur. WebGL2's cost is not measured.
  - The reference street takes none of it yet.
- **The old street on the N64, the last 3 ms** (M, #361). The walk takes 53.0 ms a frame in ares (66.6
  at p95, mean over 4 code layouts) against 50, from 280. What is left, by measured cost (`docs/OLD_STREET.md`):
  - Geometry crossing the near plane or the clip band stays on the CPU: 12 draws and 18 ms a frame
    (house A's walls, the stretches under the camera). RSP clipping, P0 #1 (b).
  - A turned camera rebuilds every RSP draw (493 of the walk's 835 measured frames): the memo's
    generation changes with the view's rotation. A textured draw that only moved is moved from the
    memo since 2027-01-02 (ADR 0018 §7). Patching a turned one needs its matrix made again and the
    short-edge test run again; the ceiling is the ~4.4 ms a frame of textured rebuilds left, less
    the patch's own cost, not measured.
  - The simulation: 4.5 ms mean (the whole update 5.6, p95 11.8). In a sampled build, two thirds of
    the update are the controller's queries on the ground's collision mesh
    (`MeshInstance::support`/`blocks`), and 28% of the whole update only decodes the `TCOL` blob
    (`rd_u32` byte by byte, `MeshCollider::node`, `vertex`), with `memcpy` another 8%. Engine work
    (`trino_core::physics::mesh`): read a word from a 4-byte slice (`lwl`/`lwr` on MIPS) and keep
    it inlined in the `optimize(size)` readers, or keep the triangles near the body decoded.
  - The walk works out its camera twice a frame (streaming, then drawing): 0.35 ms.
  - Tried without gain: the camera snapped to a grid; tiles of the meshes (slower).
- **Textured meshes on the 3DS's GPU T&L** (M, #361). The old street's 47 draws all go through the CPU
  (`GpuReject::TexturedMesh`): 17.8 ms of CPU mean, 22.8 p95 in Azahar since the N64 work's content
  changes (27.2 ms presented, 33.5 p95, 16 of 835 frames past two screen refreshes).
- **The old street's draw calls on the Web** (S–M, #361). 322 WebGL2 draw calls a frame with every pass,
  356 at p95, against 300, and 17.3 ms at p95 against 16.6 at Medium. Merging static pieces (#378) is
  the lever.
- **Overdraw at the old street's doorway** (S–M, #361). The `overdraw` view's mean at
  `threshold` is 3.0 (1.5 to 1.7 at the other cameras), and the near-first order of ADR 0090 does
  not lower it there: a depth prepass or a finer order within a depth octave would pay.
- **`scene shot` for art work** (S, found writing the `environment-art` skill, #364). Three gaps that
  cost whoever builds a place: it bakes every asset at each call (`bake_all_with`, not `bake_if_stale`); `cargo xtask scene`'s
  usage line for it leaves out `--camera` and `--time`; and `scene check` asks for a model on every console even when `trino.toml` `[project] platforms`
  leaves it out. The skill and AGENTS.md's pitfalls warn about them: whoever fixes one takes its
  warning out.
- **Dynamic meshes on the consoles** (M, ADR 0042 §4). `Renderer::draw_mesh` draws on the PC
  and the Web; the N64 and the 3DS take the trait's default (nothing) and
  `Caps::max_dynamic_vertices` is 0 there. The way in: the console renderers' CPU T&L over a
  blob that lives until the batch is drawn (the RSP and the 3DS GPU path read meshes after
  the call), a vertex cap per tier, the `dynamic mesh` self-test step probing on ares and
  Azahar, and the N64's I-cache, code-size and heap checks.
- **The rest of code-made poses** (M, #179, ADR 0078). `Renderer::push_joint_pose` gives a
  whole pose on the PC and the Web. Left: per-joint overrides after a clip or a graph (#179
  item 1), two-bone IK to a world target (item 3), and the rigid path on the consoles.
- **Render targets on the consoles** (M, ADR 0046 §5). `Renderer::begin_target` draws on
  the PC and the Web; the N64 and the 3DS take the trait's default (refused) and
  `Caps::max_target_texels` is 0 there. The N64: `rdpq_attach` to an RDRAM surface that
  fits TMEM (32×32 RGBA16, 64×32 CI8), the RSP's projection retargeted to it, the frame's
  draws after it; the 3DS: a citro3d target over a texture
  (`C3D_RenderTargetCreateFromTex`). The `render target` step would probe both, and the
  N64's heap and I-cache checks apply.
- **Render targets with the screen's passes** (S–M, ADR 0046 §3). A target is one plain
  pass: no MSAA, post stack, AO or shadows. A big monitor close to the camera may want
  MSAA (a resolve per target) or the shadow map (a map per target view).
- **Dynamic meshes, cheaper GPU stream** (S, ADR 0042). The GPU path's stream is three
  vertices per triangle (flat shading reads a face normal per vertex); a 64 × 64 sheet
  uploads 1.4 MB a frame. An indexed stream for Gouraud draws would cut it further (it is
  written straight into the queue's upload memory since ADR 0042 §5).

10. **Editor UI test coverage** (incremental). The kittest harness exists
    (`crates/editor/src/ui_tests.rs`). Grow it alongside panel changes:
    - inspector edits;
    - drag-and-drop;
    - the Level tab;
    - Play here.
11. **Scene streaming** (M). Load and unload TSCN chunks by portal cell or distance, for
    levels larger than RDRAM. The base is in (#56, ADR 0022 §5): cells name asset groups
    (scene v6) and `trino_core::CellGroups` streams them by visibility, verified on the
    PC's real groups, and since #115 each cell's physics streams with it (`CellWorld`,
    TSCN v9's physics section). Left: TSCN chunks per cell (the scene's nodes still load
    whole), a distance trigger for exteriors, castle64's interior split into grouped rooms
    on the consoles.
    From #377 (ADR 0133): a level holds 64 cells (a `u64` mask), one per house; a street
    of many houses wants a 128-bit mask on the PC, or one cell per house placed often.
12. **Audio**: Doppler and occlusion through portals, only if a game needs them. From
    #53 (ADR 0021 follow-ups): tracker music (XM/MOD; libdragon's `xm64`) on every target;
    Opus on the PC and the Web; ~~stereo masters~~ **done** for music on the PC and the Web (#197, ADR 0074);
    ~~captions (#60)~~ **done** per sound (ADR 0027); the 3DS audio thread's share of the second core in #56's CPU budget;
    a real-hardware listen on the N64 and the 3DS (ares and Azahar only so far); `auto`
    picking PCM16 on the PC/Web when Vorbis is bigger (Ogg's ~4 KB of headers make a
    0.05 s click 2× its PCM16 size — Solid Eleven's `se_click`).
13. **Palette in authored content** (S). Scene entities, prefabs, TSCN v8, codegen and
    the Inspector have it since #96 (semantic or literal slot colors). Left: materials
    (`*.material.ron`).
14. **A redesigned 2D sprite and tile system** (L), for a future release. The 2D-only
    examples from the first phases (`examples/hello-sprite`, `examples/platformer`)
    are legacy: the engine's model is low-poly 3D with 2D drawn in the same pipeline
    (sprites, text, `fill_rect`, billboards, impostors). The new system is designed on
    top of that pipeline, under the same per-platform budgets. The legacy examples stay
    until it replaces them: the hot-reload test builds `hello-sprite`, and a PC golden
    and the editor's Level tab use `platformer`.
15. **Scene-level ambient occlusion bake** (M). Today's baked AO is per model: each
    model occludes only itself, plus an optional ground plane. For consoles to get
    contact shadows between models, bake per static instance: a vertex-color copy per
    instance, under a RAM budget. Also put the scene's `ao` block in TSCN (a version
    bump) for PC games that load levels as data. (ADR 0014, Consequences.)
16. **Solid Eleven follow-ups** (S–M each, from issue #39).
    - ~~Local two-player matches~~: **done** (#67): Quick match › Team › "P1 V P2",
      player 2 on the second seat (a pad, the N64's port 2, an online friend).
    - The N64 frame is 27.4 ms locally (eight code layouts) against its 33.3 ms gate,
      but CI's layout ran the same code ~3.6 ms slower: the sim update (7.2 ms) is the
      next thing to cut.
    - Engine: an RSP draw that misses the N64 memo spends ~110 µs before its T&L stage
      (key, mesh lookups, `rsp_check_mv`). A cheaper miss path would help every game
      with moving models.
    - ~~The PC's SSAO over the multisampled depth costs 4.5 ms against 2.7 single-sampled~~:
      **done** (#310, ADR 0137: one copy of the depth for the occlusion's passes). The
      match's frame was not measured again.
    - Engine: under MSAA the atmosphere and the sun shafts still read the multisampled depth.
      Reading the occlusion's copy saved 0.3 to 0.6 ms at a middle GPU clock (ADR 0137 §6); it
      needs a third variant of the atmosphere's pass.
    - The console heads show the hair on the top and the back only (one 14-triangle
      wedge); the PC's styles have no console counterpart beyond dark, light and shaved.
    - A check that no pitch line runs through a player's screen box in the menus' 3D
      backdrops (that artifact came back twice).
    - Nothing has run on real hardware yet.

17. ~~**Water on the RSP: the rest**~~: **done** (#69's second part, ADR 0018 §7): the
    ripples and their rings on the overlay. `micro-river` 1.78 ms (the river's draws
    0.94 ms), `showcase-river` 26.2 ms in ares. Left: the number on a real N64 (P0 #1a).
18. **3DS water: fragment lighting and long surfaces** (S–M). A `C3D_LightEnv` with a
    Fresnel LUT for a per-pixel glint. Split long water surfaces into pieces so the
    GPU takes the ones wholly ahead of the camera; the ripple rings then need
    deduplicating (ADR 0015 §5).
19. **Shadows follow-ups** (S–M each, from #57, ADR 0025 §10 and Consequences).
    - Baked static shadows into static receivers' vertex colors (with item 15's
      per-instance bake): free at run time on the consoles.
    - Cascades (done, #379, ADR 0135). Left from it: no row in the in-game `GraphicsOptions` page
      (the preset chooses); the linear tier has no contact hardening (as with one map);
      underground foundation faces are left out once #370 marks them in the bake.
    - Cascades' cost (ADR 0135, Measured): with the still layers, walking, a character and
      12 walkers meet #379's 1.5; a moving sun 1.9, swaying bushes 2.0 to 2.4 and a big mover
      or crowd 1.5 to 2.0 do not.
    - A layer's copy or its still casters drawn: choose by their measured costs (a truck's
      cascade 0: 1.56 ms copying most of a tile, 1.24 drawing its casters).
    - With one map, light leaks along creases (an eave against a wall): the offset and
      bias are a texel wide (ADR 0135, Consequences). The base composite also leaves the
      picture's top row and left column unshadowed.
    - Receivers other than horizontal box tops in the editor (slopes, ramps); the API
      already takes any plane.
    - An RSP shadow command if an N64 game ever needs more than two projected shapes (a
      blob would save at most ~20 µs there).
    - Nothing has run on real hardware yet: blob cost on an N64, the stencil path on a
      3DS.

20. **Netplay follow-ups** (S–M each, from #67, ADR 0036; #117 did `local_seats`, the
    3DS's `uds` lockstep, spectators, NAT traversal, keys/pointer online and snapshot
    recordings: ADR 0041).
    - Run on hardware what #117 ran in emulators: two physical 3DS units over `uds`,
      and `replay run --device` on a flashcart and a 3DS (#123).
    - A real two-machine session over the Internet through `docker/lobby`, spectators
      that join a running match (a snapshot sent over the network), and a portable
      snapshot for Solid Eleven (its UI and kick tables hold static borrows, so its
      crash tails stay input-only) (#143).
    - Netplay in the standalone template's Web host (`run_game` replays and records;
      `?net` is `apps/web`'s), and PC↔Web crossplay (a WebRTC peer for the PC runner).
    - A `Join` screen in Solid Eleven's menus (the core helper exists; the quick
      match's "P1 V P2" seats the second pad by order).
    - The editor's Play here is the showcase runtime: only player 1 walks; a
      `player2` tag for seat-driven heroes.
    - Real-hardware numbers for the rollback cost (Azahar doesn't time the 3DS's
      clocks).

## Left by projected decals (GitHub #373, ADR 0129)

- The Inspector's component reset puts a starter mark's decal back to 1 × 1 m with no `rect`:
  only a drop and Add component take the strip.
- The N64's marks are 32 × 64 in all, with one-bit alpha: hard dithered edges.
- The editor cuts a dragged decal with the whole product job, so the picture is a job
  behind the box (about 21 ms of job on 10,000 entities).
- Overlapping decals of different `order` can swap on the painter-sorted targets.
- A `Burn` colors the receiver's full mesh only, not its lighter levels (`scene check` warns).
- A decal does not follow its receiver's LODs, carry its receiver's surface maps, or march its
  parallax (nothing warns of the last).
- A project's own game on a scene the manifest does not list shows no decals or plants (M):
  the runner bakes its entities alone (`runner-pc/src/play.rs`), so it would have to make the
  products, upload their meshes and hand over their blobs.
21. **Modular kits follow-ups** (S–M each, from #370, ADR 0126).
    - The old street (#361) built with `kits/old_town.kit.ron`.
    - Parts inside a prefab instance offer no sockets in the editor's Kit tab.
    - Runs that follow a mesh terrain (today: box and ramp colliders tagged or layered
      `ground`), with the ground service of #375.
    - A corner part placed by itself where a run bends past `max_turn` (today it is
      reported).
    - `palette` checked by `kit check` (#367).

## Engineering hygiene (ongoing)

- Keep `docs/adr/` current: every format change gets a version bump, a migration and
  an ADR line.
- Console performance changes cite the `cargo xtask test n64` scene table (emulated N64
  time) and bless `tests/perf/` on purpose. Host benches stay as regression guards only.
- **`ui export`'s link trap (S, #361):** Solid Eleven's exported UI screens are compiled into
  `xtask`, which depends on the game for headless replays. A field added to a UI struct keeps
  xtask from building, and `ui export` is what writes them again. Do what the walk did for
  `scene export`: the screens behind a feature xtask leaves off, and `xtask/tests/dep_graph.rs`
  holding it.

---

## Done — static merging and proxies (2027-01-01, branch `env/merge`, GitHub #378, part of #381, ADR 0134)

`static` pieces are baked into clusters where the decision by platform says so, and `proxy` replaces a
building from its distance with one mesh of what can be seen of it.

Follow-ups: the street (#361) marked `static` and `proxy`, with its times in Azahar; N64 cells that
split a cluster near the camera (the bake cannot know the near plane); textured meshes on the 3DS's
GPU path (every draw of the street is textured, so it all runs on the CPU);
the merge's call count knows neither the camera nor the foliage generated after it; mirrored meshes drawn inside out by the consoles' T&L (merging keeps it);
a proxy's colors are per vertex, so a wall's windows blur into its mean; what `merge: Never` or the
budget keeps apart overlaps its proxy for its distance from the proxy's origin.

## Done — painted masks per placed instance (2027-01-01, epic #381, GitHub #372, ADR 0128)

The mask file, automatic masks at the bake, the PC/Web mask per instance, the consoles'
painted model copies, TSCN v25, `cargo xtask paint` and the editor's brush. Left:

- The masks as a second vertex stream on the GPU (needs the palette's shader, #367): until
  then a painted instance is a draw of its own on the CPU T&L.
- A palette entry painted on a vertex changes no color without a palette.
- The PC and Web draws of a painted instance under a material that weighs surface layers by
  vertex color show no paint: a second stream would let both.
- A stroke over hundreds of instances at once builds each reached mask on the UI thread
  each frame; split it over workers if a scene needs it.
## Done — trim sheets (2027-01-01, GitHub #369, ADR 0125)

The layout format, `trim check|template`, `model inspect`'s strip checks, `trim_tools.py`,
sheet swapping and a doorway with two sheets (`xtask/tests/trim_*.rs`). Left: the shipped
materials do not draw the normal map (the color has the relief); the doorway is not in the
old street scene (#361).
## Done — debug views and a material's preview at its real size (2027-01-01, GitHub #362, ADR 0119)

| What | Where it is checked |
|---|---|
| `DebugView`, `PcRenderer::set_debug_view`, `TRINO_VIEW`, `?view=`: eleven views on both T&L paths, four of them in a console's look | `crates/platform-pc/tests/debug_view.rs`: each against a ray cast of the scene, goldens `view_*.png`, and none on is the frame of before; a wall with maps in `surface_maps.rs`, a liquid in `liquid.rs` |
| `scene shot --view --range --probe --json` | `xtask/tests/view_cli.rs` |
| The editor's Surface view in both views, the value under the pointer, the material preview | `crates/editor/src/ui_tests_surface.rs` |

`density` came with #363's views and `steps` with #366's parallax. Left for the issue that
brings them: the dirt and index channels of `masks` (#367).
## Done — levels of detail made by the bake (2027-01-01, branch `env/lods`, GitHub #376, part of #381, ADR 0132)

`lods` on a model bakes lighter meshes within an error in metres, by our own simplifier
(`asset-pipeline/src/simplify.rs`); `lod: Auto` draws each from where its error is one pixel; a level
once drawn starts 10 % nearer; the PC and the Web take a quarter of a second between two, the shadow
maps too; impostors are drawn with their model's texture. What was left out is in the ADR.

Follow-ups: a per-sample coverage mask for the change of level under MSAA (each pixel belongs to one
level now, so an edge inside the change has one sample's worth of it); a material's own texture on an
impostor; an impostor of a prefab; the editor's Model page and LOD section start a console's levels by
the PC's mesh even where the console has a master of its own (`model inspect` and `scene budget` don't);
`simplify` has no cancel, which a bake of large merged meshes will want (#378); a small open part may
go whole even where its borders are locked.
## Running — environment art: the ground (2027-01-01, #375, ADR 0131)

| What | Where it is checked |
|---|---|
| `conform` and `road` over a ground mesh in Blender (`tools/blender/ground_tools.py`), and `cargo xtask scene path` for the engine's paths | `tools/blender/smoke_ground.py`, `xtask/tests/scene_path.rs` |

The owner's to decide: whether the terrain stays "not planned" (ADR 0131 proposes it does). Left: the
height field, brushes, tiles with levels of detail and holes of #375 are not built; the helpers have no
editor button; the consoles' ground is a second mesh they are not run on; scene and material files cannot
name the layers the weights are for (#188).

## Running — environment art (epic GitHub #381), step 1: the old street (2027-01-01, #361, ADR 0118)

| What | Where it is checked |
|---|---|
| The reference place with the engine as it was: one kit, seven houses, a room, six cameras, on the PC and the consoles' looks | `xtask/tests/old_street_shots.rs`, `docs/OLD_STREET.md` |

Left: no PC view meets 16.6 ms at 1080p High on the reference integrated GPU (63 ms in the street, 30 to 40
elsewhere), and the time by pass is not measured yet; on the consoles and in the browser the walk
(`examples/old-street`) is timed since 2027-01-02 (`docs/OLD_STREET.md` › The walk, timed on each target: the N64
misses 50 ms by far, the 3DS and WebGL2 miss at p95); a person has not compared the targets' pictures. Left by the walk (#361): it walks on its own ground cut from the drawn
cobbles and walls written beside it, not the scene's colliders, because the street's walls have none; the sun's
single shadow map leaks at a shut door past 12 m until cascades (#379, the `#[ignore]` test in
`crates/platform-pc/tests/door_light.rs`); the engine never swings a leaf, each game does; the scene has no
collider on the house's steps. Found on the way: the PC's bake encodes the 3DS preview of a texture from the PC's
master even where `assets/3ds/` has its own (the N64's format already follows the N64's).

## Done — character art by process (2026-12-31, epic GitHub #405, #387–#404, ADRs 0114–0117)

| What | Where it is checked |
|---|---|
| Checks: `model inspect --topology` (#392), `model bend` (#393), `model intake` and `assets credits` (#403) | `crates/asset-pipeline/tests/`, `xtask/tests/model_bend.rs` |
| Blender libraries: the body, the rig, hair, clothes, faces, normals, paint, wrapping (`tools/blender/*_tools.py`) and the `character-art` skill | `xtask/tests/art_tools.rs`, `blender_paint.rs`, `model_retopo.rs` (need Blender) |
| Engine: the standard humanoid (#395), helper joints (#396) and springs (#399), faces by joints or cells (#397), the toon look with an outline (#400), cutout by alpha (#398) | `crates/core/tests/helpers.rs`, the self-test's steps, `xtask/tests/lamplighter_toon.rs` |
| The reference character on every target, against the baseline | `docs/art/lamplighter/README.md`, `xtask/tests/lamplighter_goldens.rs` |

Not done, each with its reason in its issue: the art bench has run no model, so nothing says yet
that a skill or a tool helps (#404, #391); a person's judgement of the parts and the pictures
(#387, #394, #397, #401); the coat still goes 1.2 mm into a leg on the PC, and cutout hair has no
WebGL2 cost (#398); the outline widens far away (#400); findings left in the body's topology
(#394); two of the four ways to retopologize were not run (#402).

## Done — poses the game gives as joint matrices (2026-12-25, branch `feat/draw-model-joints`, GitHub #179 item 2, ADR 0078)

| What | Where it is checked |
|---|---|
| `Renderer::push_joint_pose(model, &[Mat34], bounds) -> Option<AnimRef>` on the PC and the Web: up to 128 joints and four weights, by submesh, instanced, with the sun's shadow, linear light, layers and markers; `None` on the consoles | `crates/platform-pc/tests/joint_poses.rs`: the clip's picture byte for byte on both T&L paths; a made-up pose against the same skin moved on the CPU, shadow included; ten joints against ten loose parts; refusals |
| The cull follows the pose (`Mesh::joint_reach`, `posed_sphere`, or the caller's box) | `crates/core/tests/wide_skeleton.rs`, `the_cull_follows_the_pose` |
| 20 characters of 3 000 vertices: CPU skin + `draw_mesh` against the joints | ADR 0078 › Cost (`skinned_crowd_cost`) |

## Done — dynamic meshes the game keeps (2026-12-26, branch `perf/kept-dynamic-meshes`, ADR 0095)

| What | Where it is checked |
|---|---|
| `DynamicMesh::kept(id, version)`: sent once, drawn from the GPU until its version changes; both T&L paths, every shadow, after a refused allocation or in another renderer | `crates/platform-pc/tests/kept_mesh.rs`; the self-test's `kept meshes` step (the browsers too) |
| The measure: `cargo test --release -p trino-platform-pc --test dynamic_mesh_bench still_mesh -- --ignored --nocapture` | ADR 0095 › Consequences |

## Done — textures that blend on the GPU path, where no order shows (2026-12-26, branch `perf/alpha-on-the-gpu`, ADR 0016 §15)

| What | Where it is checked |
|---|---|
| Flat meshes, one-sided convex ones and additive draws with a half transparent texture leave the CPU T&L when nothing else translucent stands among their triangles | `crates/platform-pc/tests/see_through.rs`, the unit tests of `renderer/see_through.rs` |

## Done — dynamic meshes written straight to the GPU's upload memory (2026-12-25, branch `perf/direct-dynamic-mesh`, ADR 0042 §5)

| What | Where it is checked |
|---|---|
| On the GPU path `draw_mesh` decides the draw from a layout without vertices (`MeshLayout::without_vertices`) and writes the stream from the game's vertices (`GpuTnl::write_dynamic`); the TMDL blob is made only for a CPU T&L job or a planar shadow | `crates/core/tests/dynamic_mesh.rs::a_layout_without_vertices_decides_like_the_blob`; `crates/platform-pc/tests/dynamic_mesh.rs`: the baked model's frame byte for byte on both paths, its shadow on the map and the planar tiers, a slot that changes paths between frames |
| The measure: `cargo test --release -p trino-platform-pc --test dynamic_mesh_bench -- --ignored --nocapture` | ADR 0042 › Consequences |

## Done — blending in linear light on the PC and the Web (2026-12-24, branch `feat/linear-blending`, GitHub #238, ADR 0068)

| Item | Evidence |
|---|---|
| `Renderer::set_linear_blend` (`LinearBlend`: 3D, 2D, text), `lit::{over, add, over_premultiplied, straight}` | `core/tests/linear_blend.rs`: sums worked out by hand |
| Post stack: the float scene holds linear light under `scene`, no copies; shadow map, occlusion, atmosphere, fog, bloom and the rest keep their picture | same file: `linear_blend_copies` is 0, each effect within 1/255, multisampled edges by hand |
| sRGB view or copy; render scale, MSAA, render targets, both T&L paths | `platform-pc/tests/linear_blend.rs`: the same numbers within 1/255 in every combination; without the call, the old frame and nothing built |
| Cost on an integrated GPU (1080p, 4× MSAA, post): −0.03 ms with one panel, −0.02 with eight; +1.1 ms with a shadow map, occlusion and an atmosphere (the first version's copies: +25.5 / +55.9 ms) | ADR 0068 › Measured, `linear_blend_cost_at_1080p` |
| Browsers | `apps/web`: the `linear blend` frame read back and probed on WebGL2 and WebGPU |
| Scenes `linear_blend`, codegen, scene settings › Linear Light | `scene/tests/linear_light.rs`, `editor/src/ui_tests.rs` |

Not done: linear texture filtering, resolves in linear light without the post stack, the frame
cost on a phone.

---

## Done — the memory a page holds (2026-12-26, branch `feat/web-memory`, GitHub #287, ADR 0091)

| Item | Evidence |
|---|---|
| A refused allocation: smaller targets, or a message with a cause; a lost context comes back | `tools/web-test/memory.mjs` in Chromium (WebGL2, WebGPU) and Firefox, which refuses past a limit |
| A loss no frame saw, in a hidden tab or during the restore; the new renderer takes the old one's settings over | `platform-web/src/memory.rs`, `platform-pc/tests/take_over.rs`, the browser check |
| A mesh goes up with its first draw; a preload and a budget per frame | `platform-pc/tests/memory_policy.rs`, the same pictures as before |
| The CPU's copy of a mesh the GPU holds can go (`WebConfig::release_meshes`) | the same file, and the browser check |
| A bundle goes once its group is up; unused targets are not made, or go | `platform-web/src/bundles.rs`, `memory_policy.rs` |
| The peak in `TRINO_VRAM`, with a ceiling | `run.mjs`' `GPU_CEILING` |

Not done: 16-bit indices and a smaller vertex for static meshes (168 bytes a triangle), the memory check
in WebKit, a signal to a game that drew a render target once that its picture went with a lost context.

---

## Done — a schema for props, and more instance overrides (2026-12-26, branch `feat/props-inspector`, GitHub #175, ADR 0092)

| Item | Evidence |
|---|---|
| `assets/props.schema.ron`; `scene check`, the bake and the export hold every `props` to it | `scene/tests/props_schema.rs`, `xtask/tests/scene_cli.rs` |
| Inspector › Props, the gizmos, undo; a refused value shown and left alone; the layout at 960x600 | `editor/src/ui_tests.rs` |
| A save changes the lines that changed, comments kept | `scene/tests/props_schema.rs`, `editor/src/ui_tests.rs` |
| An instance's own place, shadow and collider for a part; a stale one reported; older files bake the same bytes | `scene/tests/instance_overrides.rs` |

Not done: `unity import` still unpacks an instance that moves a part; gizmos are drawn, not dragged (dragged since #331, ADR 0102).

---

## Done — lights in scenes (2026-12-26, branch `feat/scene-lights`, GitHub #176, ADR 0088)

| Item | Evidence |
|---|---|
| `light` on an entity (scene v10, prefab v8), TSCN v16 only for a scene with one, `LIGHTS` in exported code | `scene/tests/scene_lights.rs`; `no_props_golden.rs` and `tscn_ladder.rs`: every other scene keeps its bytes |
| `LightPicker`: 8, 4 or 2 of twenty, no flicker along a camera's path, faded handovers, a despawned lamp dark at once | `core/tests/scene_lights.rs` |
| Pictures on the PC, the Web and both console profiles; the spot's shadow; the exported code draws the file's picture | `xtask/tests/scene_lights.rs`, goldens `scene_lights_*`, the browsers' `scene_lights` |
| Budget per platform | the same file |
| Menu, Inspector, gizmo, undo | `editor/src/ui_tests.rs` |

Not done: Unity's lights in `unity import`, a layer mask (the engine has no light layers), a spot's
shadow measured on an integrated GPU.

---

## Done — typed tuning tables (2026-12-25, branch `feat/tuning-tables`, GitHub #184, ADR 0087)

| Item | Evidence |
|---|---|
| A renamed field stops the compiler with the RON file and its line | `xtask/tests/tuning_cli.rs` runs `cargo check` on it |
| `tuning diff` prints two revisions as a Markdown table | the same file, over a repository of its own |
| A saved table changes the running PC game, nothing compiled | `xtask/tests/tuning_live.rs`: the platformer's hero walks at the new speed |
| An edit bakes the table alone; the consoles and the Web bake none | `asset-pipeline/tests/record.rs` |

Not done: ranges, enums, lists of any length, asset handles as a type, live reload in the browser, an
editor panel.

## Done — textures a game writes while it runs (2026-12-25, branch `feat/runtime-textures`, GitHub #222 item 1, ADR 0086)

| Item | Evidence |
|---|---|
| `Renderer::write_texture` in 2D, models and dynamic meshes, the frame that writes it | `platform-pc/tests/runtime_texture.rs`, both paths, texel by texel |
| An unchanged version uploads 0 bytes (`FrameStats::texture_upload_bytes`) | the same file and the `runtime textures` step |
| Resizing, destroying in a frame that draws it, the ceilings, a lost device | the same file |
| WebGL2 and WebGPU | the `runtime textures` step on three read backs in the browser self-test |

Not done: mipmaps for them, writing a part of a texture, the N64 and the 3DS, making a new renderer
after a lost device (no host does).

---

## Done — a cutoff per draw, back faces alone, a multiply blend (2026-12-25, branch `feat/cutoff-backfaces-multiply`, GitHub #222 items 4 and 5, ADR 0085)

| Item | Evidence |
|---|---|
| `Renderer::set_alpha_cutoff`, in the picture and in the shadow map | `platform-pc/tests/draw_modes.rs`: every step around the cutoff, three ways of drawing, three kinds of light, both paths |
| `Renderer::set_back_faces`, with mirrored matrices | the same file: against the mesh wound backwards |
| `Blend::Multiply`, encoded and linear, its fog and its order | the same file: products worked out by hand; `core/tests/linear_blend.rs` |
| Goldens | `tests/golden/pc/draw_modes_{cutoff,back_faces,multiply}.png` |
| WebGL2 and WebGPU | the `draw modes` step on a read back in the browser self-test |

Not done: keys for them in material files and scenes, holes in blob and planar shadows, the N64 and
the 3DS.

---

## Done — blending and its order (2026-12-25, branch `feat/blend-and-order`, GitHub #266 and #222 items 6 and 7, ADR 0082)

| Item | Evidence |
|---|---|
| `DrawFlags::BLEND`, `ModelParams::with_order`, `Caps::draw_order` | `platform-pc/tests/draw_order.rs`: sums worked out by hand, five draws from four cameras through every way of drawing |
| `Renderer::set_dynamic_mesh_limit`, `dropped_meshes` | the same file |
| WebGL2 and WebGPU | the `draw order` step on a read back in the browser self-test |

Not done: keys for them in material files and scenes, the N64 and the 3DS, the rest of #222.

---

## Done — any scale and any mirror (2026-12-25, branch `fix/scale-and-mirror`, GitHub #222 items 2 and 3, ADR 0081)

| Item | Evidence |
|---|---|
| Normals along the inverse transpose, mirrored draws rewound; both T&L paths, models, instances, dynamic meshes, skins, planar shadows | `platform-pc/tests/any_scale.rs`: ten matrices against the same mesh baked under each |
| A plain rotation, however deep the hierarchy, keeps its bytes | `core/tests/math_helpers.rs`; every earlier golden unchanged |
| WebGL2 and WebGPU | the `any scale` step on a read back in the browser self-test |
| Bodies stretched or mirrored whole by the game's own joints (ADR 0078), with order, outline and shadow | the same file, against the mesh baked in that pose |

After the independent review: each pair of axes measured by its own lengths (a slab was 49 degrees
off), a leaning model's sphere by `Mat34::max_stretch`, cofactors once per joint, and tests for the
detail layer, a model far from the origin, mirrored water and one mirrored joint.

Not done: the N64 and the 3DS (`Caps::any_scale`), a rig with one mirrored limb (`double_sided`).

---

## Done — a texture filter per sprite (2026-12-24, branch `feat/sprite-filter`, GitHub #249, ADR 0070)

| Item | Evidence |
|---|---|
| `SpriteParams::filter`, `Caps::sprite_filter`; bilinear held inside the region | `platform-pc/tests/sprite_filter.rs`: against a reference worked out per pixel, and no green of the neighbors |
| `Default` is the old draw; the console profiles ignore the filter | the same file, and every earlier golden unchanged |
| WebGL2 and WebGPU | the `draw 2d` step on a read back in the browser self-test |

Not done: a filter in UI screens and scene sprites, the N64 and the 3DS.

---

## Done — shadows of the lamps a game marks (2026-12-25, branch `feat/lamp-shadows`, GitHub #265 and #176 item 4, ADR 0084)

| Item | Evidence |
|---|---|
| `Renderer::set_light_shadows` (`LightShadow`: strength, bias, softness, near), `Caps::max_shadowed_lights`; `LocalLight` as it was | `core/tests/lamp_shadow.rs`: the map's geometry, flat surfaces never shadow themselves |
| Point and spot, two at once, both T&L paths | `platform-pc/tests/lamp_shadows.rs`: within 2/255 of a ray caster on the core's lookup, golden `lamp_shadow_point` |
| Holes of casters drawn under `set_alpha_cutoff`, drawn again when the texture's pixels, its sampling, the cutoff, the scroll or a dynamic mesh's coordinates change | `platform-pc/tests/draw_modes.rs`: `the_shadow_has_the_holes_of_the_texture`, `a_kept_lamp_map_knows_the_holes_of_its_casters` |
| Maps kept while nothing they show changes, whatever the draws' order | the same file: faces drawn, and each frame against a renderer that never kept one |
| `PrecompileRequest::with_linear`: no pipeline built by the first marked frame | the same file, `a_warmed_first_marked_frame_builds_nothing` |
| No mark: the old frame byte for byte, nothing drawn | the same file |
| Browsers | the `lamp shadow` frames of `apps/web`, read back and held to the core |

Not done here: scenes and the Inspector (since done, ADR 0088); more than two lamps,
render targets.

## Done — a measured rim, and a metal's own highlights (2026-12-25, branch `feat/linear-grazing`, GitHub #247, ADR 0083)

| Item | Evidence |
|---|---|
| `Reflection::grazing`: the share of the light mirrored edge-on, by the law of #247 | `core/tests/reflection.rs`: the law by hand, and the spheres (4.5 → 1.1 of 255 at gloss 0.5) |
| `LinearLight::metal_shine`: a metal's highlights by the glTF model's GGX lobe | the same file: 50 balls against that model, none worse (mean 11.1 → 2.2 of 255) |
| Both T&L paths, post stack, linear blending; 0 is the old frame byte for byte | `platform-pc/tests/{linear_light,linear_blend}.rs` |
| Scenes `grazing` and `metal_shine`, codegen, scene settings › Linear Light | `scene/tests/linear_light.rs`, `editor/src/ui_tests.rs` |

Not done: a fourth sky color, GGX highlights for what is no metal.

---

## Done — the linear-light tier mirrors its surroundings (2026-12-24, branch `feat/linear-environment-reflection`, GitHub #237, ADR 0069)

| Item | Evidence |
|---|---|
| `LinearLight::reflection`, `trino_core::reflection` (three colors by height, a fit to the GGX lobe) | `core/tests/reflection.rs`: by hand, and against the integral |
| Both T&L paths; strength 0 is the old frame byte for byte | `platform-pc/tests/linear_light.rs` |
| Scenes `reflection` and `surroundings`, codegen, scene settings › Linear Light | `scene/tests/linear_light.rs`, `editor/src/ui_tests.rs` |

Not done: cube maps and reflection probes, occlusion of the reflection, the source's sky colors
in the Unity export.

---

## Done — a linear-light tier on the PC and the Web (2026-12-24, branch `feat/linear-light-tier`, GitHub #185 and the rest of #187, ADR 0067)

| Item | Evidence |
|---|---|
| `Renderer::set_linear_light`, `trino_core::lit` (three ambients, two falloffs, `shade_linear`) | `core/tests/linear_light.rs`: sums worked out by hand |
| Both T&L paths per pixel; the shadow map takes the sun's part only; `DrawFlags::NO_SHADOW_RECEIVE` | `platform-pc/tests/linear_light.rs`: within 1/255 of the core; without the call, byte for byte the old frame |
| `Tonemap::Neutral` (Khronos PBR Neutral) | `core/src/post.rs`'s table; `platform-pc/tests/post.rs` holds the shader to the core |
| Scenes `linear_light` and `unshadowed`, codegen, scene settings › Linear Light | `scene/tests/linear_light.rs`, `editor/src/ui_tests.rs` |

Not done: more than eight lamps (designed in ADR 0067), PBR specular, reflection probes,
a bake of the difference for the consoles, the frame cost on an integrated GPU and on a phone.

---

## Done — surface layers weighed by the mesh's vertex colors (2026-12-23, branch `feat/layers-vertex-weights`, GitHub #188 item 1, ADR 0047 §7)

| Item | Evidence |
|---|---|
| `SurfaceLayers::vertex_weighted()` (vertex R, G, B times the control's) and `SurfaceLayers::painted()` (no control); `layers::shade_weighted`, the CPU reference; `ModelParams` still 140 bytes | `core/src/layers.rs` |
| The PC and the Web on both T&L paths, every kind of draw | `platform-pc/tests/surface_layers.rs`: the reference within 2/255, the paths against each other, the golden `surface_layers_vertex.png` |

Not done: the other items of #188. The consoles draw no layers, so a mesh painted with weights
needs a platform variant with its own colors there.

---

## Done — additive draws on the PC's GPU T&L (2026-12-23, branch `feat/pc-gpu-additive`, GitHub #226, ADR 0016 §14)

| Item | Evidence |
|---|---|
| `PcGpuReject::Additive` removed: the PC and the Web draw `Blend::Add` models on the GPU T&L (`MeshPass::Add`, one pass a copy); consoles unchanged | `core/tests/blend.rs`, `platform-pc/tests/additive.rs` (the CPU/GPU oracle) |
| An additive copy sorts by depth with translucent copies and blended CPU triangles | `a_spark_keeps_its_place_among_translucent_draws` |
| The CPU cost no longer grows with the mesh | `an_additive_draws_cpu_work_does_not_grow_with_its_vertices`; `pc_tnl_bench::additive_passes`, numbers in the ADR |

Additive draws whose texture has blending texels moved to the GPU path later (ADR 0016 §15).

---

## Done — ribbons: lines, trails and ropes over dynamic meshes (2026-12-21, branch `feat/ribbon`, GitHub #192, ADR 0058)

| Item | Evidence |
|---|---|
| `trino_core::ribbon`: `RibbonWriter` over the game's slices, `RibbonStyle` (width `Curve`, color `Gradient`, `Alignment::{View, ViewDirection, Local}`, mitered or round corners, flat or round ends, `UvMode`), the `Strand` trait | `core/tests/ribbon.rs`: hand-computed quads, miters, arcs and caps, the worst-case size check and its refusal that leaves the writer unchanged, 400 wild strands that always pass `DynamicMesh::check` |
| `Trail<N>` (lifetime, minimum vertex distance, `emitting`, `clear`, `Along::{Length, Age}`) and `Rope<N>` (Verlet, pinned ends, a free end) | `core/tests/ribbon.rs` (expiry, ring overflow, wild `dt`, sag and segment length, taut line, a hanging end, bit-equal reruns) |
| A golden of each, drawn with back faces culled, and the CPU/GPU oracle | `platform-pc/tests/ribbon.rs`: `tests/golden/pc/ribbon_{trail,rope,line}.png`, pixel probes derived from the geometry, no new GPU buffer once a trail is full; flipping the index order fails four of the six tests |
| Vertex count inside `Caps::max_dynamic_vertices` on every target | `the_vertex_count_stays_inside_what_each_target_takes`: the consoles' 0 refuses every strand, the PC and the Web take exactly what the worst case allows |
| The `ribbon` self-test step: `RIBBON_HASH` recorded on the PC, the writer's cap per target | `castle64::selftest::ribbon`, `engine_checks` on the native, N64 and 3DS profiles; Azahar (the old and the New 3DS) and the browsers reproduced the hash in CI (`cargo xtask test 3ds\|web`); ares runs the N64 ROM with the step left out |
| Cookbook recipe (look, trail, rope) copied from the step's own code by `doc_snippets`; `MIGRATING.md` row for `LineRenderer` and `TrailRenderer` | `doc_snippets`, `feature_matrix` |

Not done (ADR 0058 › Out of scope): a closed loop, Unity's per-segment UV modes, bevel joins past
the miter limit, shadows. A trail does not break by itself when `emitting` comes back on or the
object teleports (call `clear`). The consoles draw no dynamic meshes, so ribbons draw there when
the console path of ADR 0042 §4 does; the `ribbon` step is left out of the N64 ROM (heap).

---
## Done — `cargo xtask unity import`: a Unity export into Trino's files (2026-12-21, branch `feat/unity-import`, GitHub #173, ADR 0056)

- **Writes:** scenes, prefabs (an instance stays one when its overrides fit `Override`, else it is
  unpacked with the reason), `.glb` model masters in engine coordinates split per submesh, materials
  (URP Lit, Simple Lit and Unlit; a placeholder for another shader), textures (JPEG and TGA to PNG),
  colliders (a Yaw box stays a box, a tilted one is a 12-triangle mesh, convex is `auto-hull`), the
  environment, `props` by a rules file, a marked block of `[models.*]`/`[sprites.*]`/`[scenes.*]` in the
  manifest, and a deterministic report with the budget per scene and a merge proposal. Re-runs write
  only what changed and remove what is stale.
- **Audit:** every scene is resolved by the engine's own code and each entity compared with Unity's
  world position, 1 mm; `--plant` proves it catches an error. The engine's polynomial `sin`/`cos`
  is why plain entities get a compensated local position and failing prefab instances are unpacked.
- **Follow-up candidates (second part of #173):** skinned meshes, skeletons, clips and controllers
  (`assets/anim/*.anim.ron`), audio sources and files, sprite sheets, volume profiles to
  `environment.post`, EXR textures, nested prefab instances inside a prefab (flattened today),
  ScriptableObjects; point and spot lights (#176) and the equator ambient color (#187) wait in side files.

---

## Done — the skeleton tier: 128 joints and four weights per vertex on the PC and the Web (2026-12-21, branch `feat/skeleton-tier`, GitHub #178, ADR 0055)

| Item | Evidence |
|---|---|
| `Caps::max_joints` (32 consoles, 128 PC/Web) and `max_skin_weights` (2 / 4), `POSE_JOINTS` and `JointBits` sizing every pose array by the build, TMDL `SKW4`, `Mesh::influences`, CPU T&L over four weights | `core/tests/wide_skeleton.rs` (10 tests: 65 joints pose, `SKW4` read and validated, four weights against the old paths, wide masks, the `Caps` tiers) |
| `skinning = "smooth4"`, `SkinBudget` from the platform's `Caps`: PC and Web bake it, a console bakes the two strongest of a model of at most 32 joints and **refuses** a bigger one naming the model, the limit and the variant key | `asset-pipeline/tests/wide_skeleton_bake.rs` (10 tests: glTF of 65 joints and four weights bakes and plays, the four platforms, the console message, `platforms` as the way out, an unknown value) |
| GPU: four-weight vertex stage, 128-joint uniform window packed per draw | `platform-pc/tests/gpu_tnl.rs::a_wide_skeleton_with_four_weights_draws_the_same_on_the_gpu_and_the_cpu` (mean 0.000/255, max 1, five GPU draws); every golden unchanged |
| Animation graphs: 128-bit layer masks, `TANG` v4 wide table (only for graphs over a model of more than 32 joints), binds, tables, editor picker, `anim check` | `scene/tests/anim_wide.rs` (5 tests) |
| Cost | ADR 0055 §7: pose x2 for 65 joints against 32, draw +19% for four weights against two (`asset-pipeline/tests/skeleton_tier_bench.rs`) |

Not done: more than 32 joints or more than two weights on a console; more than 128 joints; glTF's
second weight set (`JOINTS_1`).

## Done — submeshes: several materials per model (2026-12-21, branch `feat/tmdl-submeshes`, GitHub #177, ADR 0059)

- **Format:** TMDL `SUBM` (up to 8 index ranges of one mesh: texture, glTF material, opacity,
  bounding sphere), written only for a model with two or more materials and only when the
  manifest says `submeshes = true`; every other model bakes byte for byte as before. No TMDL
  version (unknown tags are skipped).
- **Draw:** `ModelParams::submesh` (0 = every range, `n` = range `n - 1`) and
  `Renderer::draw_model_submeshes` (a `SubmeshSurface` per range). PC and Web: one GPU stream
  or one instanced call per range; 3DS and N64: one resident copy and one draw per range;
  the shadow is cast once. The GPU path matches the CPU path under the oracle.
- **Scenes:** `ModelComponent.materials` (scene RON v9 and prefab RON v7 unchanged),
  `DrawItem::surfaces`, `SceneNode::surfaces`, TSCN v12 (only for a scene that uses them; the
  others stay the v9 to v11 blob), `scene budget` counts a draw per range, `model inspect`
  lists the ranges.
- **Cost:** `ModelParams` 136 to 140 bytes, `SceneNode` 384 to 400 bytes on a 64-bit host.
- **Not done:** the importer (#173) fills the manifest and `materials` from Unity's slots;
  per-range shadows and per-range LOD; submeshes on the N64's rigid-skin path. (The editor's fields
  and drops for `materials`: #336, ADR 0106.)

## Done — scene props: typed game data on entities, with references (2026-12-21, branch `feat/scene-props`, GitHub #174, ADR 0053)

- **Authoring:** `props: Some((kind, fields))` on scene entities and prefab parts; nine types and
  their lists; references as name paths resolved to node indices at the bake (`./x` inside a
  prefab); per-instance overrides of values. Scene RON v9, prefab RON v7.
- **Baked:** TSCN v11, written only for a scene that has props (the writer picks the lowest
  version that holds the scene: no turned box and no props stays the v9 blob byte for byte, turned
  boxes alone are physics 2.2's v10); `SceneNode` and `Entity` keep their sizes. `scene export` writes the same bytes as
  `PROPS_BYTES` / `PROPS`. `BakedScene::props(node)` reads with no allocation; every count and
  offset is checked (truncation and out-of-range tests, the TSCN fuzz target walks the section,
  with a v11 seed).
- **Showcase:** an invisible warp pad reads `to` (a reference), `lift` and `keep_speed`.
- **Follow-up candidates:**
  - ~~the Inspector and gizmos for props, and the project-level schema they need~~ (done, #175);
  - ~~the Unity importer writing them from a scene (#173)~~ (done, below);
  - the N64 and 3DS builds were type-checked, not run in ares or Azahar.

---

## Done — a fixed-step accumulator and a seeded generator for ported simulations (2026-12-21, branch `feat/core-fixed-step-rng`, GitHub #182, ADR 0051)

| Item | Evidence |
|---|---|
| `trino_core::FixedStep` / `Steps`: `hz`, the cap on catch-up steps (`DEFAULT_MAX_STEPS` 5), `advance(dt)` → `count`, `alpha`, `dropped`; time in integer microseconds | `core/src/fixed_step.rs` unit tests (by-hand counts at 62.5 and 200 fps, the cap, a stalled frame, bad `dt`, 3600 frames without drift), `core/tests/sim_helpers.rs` (a game recorded and replayed through `Session`, equal `dt` series equal counts) |
| `trino_core::Rng` (SplitMix64, `Copy`, `hash_into` for `StateHasher`), and the rule: the simulation's generator lives in the state, cosmetic randomness uses another | `core/src/rng.rs` unit tests (the published reference outputs of two seeds, ranges, bias-free `below`) |
| The `sim helpers` self-test step: `RNG_HASH` and `FIXED_STEP_HASH`, worked out by an independent implementation | `castle64::selftest::sim_helpers`, run by `engine_checks`; ares, Azahar and the browsers by `cargo xtask test n64\|3ds\|web` |
| Cookbook: a fixed-step simulation with interpolated drawing, timers and sequences as data, a checkpoint as a copy of plain state | the code is copied from `core/tests/sim_helpers.rs` by `doc_snippets`, and runs there |

Not done: a `Game`-level hook (`Game::fixed_update`): the loop stays the game's, as the recipe
shows. The accumulator is not hashed or saved by itself (a checkpoint calls `reset`).

---

## Done — the world's handedness pinned, and `mirror_x` for glTF models (2026-12-21, branch `fix/world-handedness`, GitHub #171, ADR 0003 › December 2026)

- **The convention:** world space is Y-up and left-handed (+X right, +Y up, +Z forward).
  `Camera3`'s comment said right-handed; it, `Mat34::look_at`, `docs/ARCHITECTURE.md`,
  `docs/ASSETS.md`, `docs/unity/MIGRATING.md` and the `blender-asset` skill now say what
  the code does.
- **Pinned** in `crates/core/tests/tessellate.rs`
  (`world_handedness_is_left_handed_x_right_y_up_z_forward`,
  `every_cpu_projection_puts_plus_x_on_the_right_and_plus_y_on_top`). Checked by mutation:
  flipping the right vector or the forward vector of `look_at`, or X or Y in each of the
  core's five projections (base T&L, lit copy, water, ripple rings, billboards), fails
  them: 10 mutations, 10 failures.
- **`[models.*] mirror_x = true`** (default `false`: every existing bake and golden is
  byte-identical) reflects a glTF across X in the bake: positions, normals, winding,
  inverse binds (`S·M·S`), rest and clip transforms (`(x, −y, −z, w)`), root motion; the
  collision mesh, bounds, AO and impostor follow. `cargo xtask model inspect --mirror-x`
  for a file outside the manifest.
- **Verified by** `crates/asset-pipeline/tests/mirror_x.rs` (an asymmetric glTF with and
  without the key; a skinned and a node-animated model against the master's pose mirrored,
  at the bind pose and three times, rigid, smooth and compressed; fake objects; a `model
  pose` export) and `crates/platform-pc/tests/mirror_x.rs` (the picture on the PC's GPU and
  CPU T&L and in the N64 and 3DS profiles).
- **Deviations:** no step in the console self-test (the key only changes baked bytes, TMDL
  and the runtime are unchanged, and the base N64's self-test heap has no room to spare),
  and no emulator run. Bongo Kart's `tools/glb_mirror_x.py` lives in its own repository:
  replacing it with the key is that project's change.
- **Follow-ups:** a `mirror_x` toggle in the editor's model inspector; the engine's own
  models still bake without the key (turning it on moves their goldens).

## Done — 128 asset groups a build (2026-12-15, branch `feat/more-asset-groups`, Bongo-Kart #13)

- `trino_core::group::MAX_GROUPS` 32 → 128 (the table is 16 bytes a slot: 2 KiB on every
  platform). Bongo Kart's long tracks stream in sub-groups (four per track) and 31 groups were
  already taken by 21 tracks, their mirrors and two long tracks.
- A manifest that declares more groups than the table holds is a load error
  (`check_groups`, `bad_groups_are_load_errors`); before, the extra group was dropped
  silently and read `Failed` for good, and on the PC *which* one depended on the order
  `read_dir` listed the bundles. The PC host also warns if it is handed more.

## Done — core math: quaternions, scalar helpers, curves and gradients (2026-12-21, branch `feat/core-math-curves`, GitHub #183, ADR 0052)

| Item | Evidence |
|---|---|
| `Quat::{angle_axis, from_euler, to_euler, look_rotation, from_to, rotate, inverse, angle, slerp, slerp_unclamped}`, `EulerOrder` (six orders, Unity's is `Zxy`); `Vec3::{project_on_plane, signed_angle, clamp_magnitude}` | `core/tests/math_helpers.rs` (14 tests, expected values worked out by hand in each; every order round-trips, gimbal lock, near-lock accuracy) |
| `scalar`: `sign`, `floor`, `repeat`, `clamp01`, `lerp`, `lerp_unclamped`, `inverse_lerp`, `move_towards`, `delta_angle`, `move_towards_angle`, `smooth_damp` (exact critically damped spring, speed cap, never overshoots) | `core/src/scalar.rs` unit tests (by-hand values; the spring against its closed form) |
| A private `trig` (accurate `sin_cos`, `atan2`, `sqrt`, f32's last bits) so the rotation helpers are exact; the core's own `sin`/`atan2`/`sqrt` and `Vec3::normalized` are untouched (recorded hashes and goldens depend on them) | `core/src/trig.rs` unit tests against `std` |
| `Curve` / `CurveKey` / `Wrap` (cubic Hermite, in and out tangents, step, `Clamp`/`Loop`/`PingPong` before and after, `validate`, `auto_tangents`); `Gradient` / `ColorKey` / `AlphaKey` / `GradientMode` | `core/tests/curves.rs` (16 tests, by-hand values) |
| `ParticleLook` + `ParticleSystem::draw_with`: a size curve and a color gradient over a particle's life; `draw` is `draw_with(&ParticleLook::LINEAR)`, unchanged | `core/tests/curves.rs::a_particle_look_replaces_the_linear_size_and_tint` |
| `*.curve.ron` (`trino_scene::curve::CurveDef`, tangents `Auto`/`Flat`/`Linear`/`Slope`/`Step`), `cargo xtask curve check\|export` writing `const` Rust; cookbook recipe | `scene/src/curve.rs` unit tests, `xtask/tests/curve_cli.rs` (the generated file and the cookbook match the source) |
| The `math helpers` self-test step (`MATH_HASH`, `CURVE_HASH`, `GRADIENT_HASH`) | `castle64::selftest::math_helpers`, run by `engine_checks`; Azahar and the browsers by `cargo xtask test 3ds\|web`, the N64 only for the trig primitives (`TRIG_HASH`; the rest is compiled out for the base console's heap, ADR 0052) by `cargo xtask test n64` (not run on the machine that wrote this; the same function ran once over wasm32 in Node and gave the same hashes) |

Not done: weighted keys, 2D/3D curves, a curve editor panel, a TPFX field for a curve (the
look is code: `ParticleLook` is passed to `draw_with`). `MATH_HASH` was recorded on the PC;
`CURVE_HASH` and `GRADIENT_HASH` were derived by a separate f32 emulation of the definitions.

---

## Done — the entity and gameplay-state model, measured; documentation guides (2026-12-08, branch `docs/entity-model-and-guides`, ADR 0049)

- **Decision:** no dynamic ECS. A game's state is plain data it owns (`docs/ENTITIES.md`,
  skill `gameplay-state`).
- **Measured:** castle64's `entity layout` step on the PC, the Web (Chromium, Firefox)
  and the N64 (ares, 4 code layouts). The 3DS was not measured: no devkitPro on the
  measuring machine.
- **Static SoA tables (`table!`) not built:** columns missed the pre-set criterion (§3)
  by a wide margin. Revisit for ≥ 512 homogeneous actors on the N64.
- **Guides:** `docs/FEATURES.md` (feature tour per platform), `docs/LEARNING_PATH.md`
  (levels 0–8), `docs/COOKBOOK.md` (what to use, recipes from real code),
  ARCHITECTURE.md's frame and platform sections and diagrams.
- **Snippet guard:** `xtask/tests/doc_snippets.rs` holds every quoted snippet to its
  source.
- **Follow-up candidates:**
  - a cheaper `StateHasher` on the N64 (~17–19 µs a live entity);
  - the step on a real 3DS.

## Done — atmosphere: height fog lit by the sun, and sun shafts (2026-12-05, branch `feat/atmosphere`, Bongo-Kart #84, #91, ADR 0048)

| Item | Evidence |
|---|---|
| `trino_core::atmosphere` (`Atmosphere` with `DEFAULT`, `DUSK`, `VALLEY_MIST`, `with_frame` for a turned world, `sky_opacity` for a painted sky, `with_sun`/`to_sun` for a painted sun disc, `clamped`, `is_on`; the CPU reference `optical_depth`, `opacity`, `fog_rgb`, `apply`; `sun_on_screen`), `Renderer::set_atmosphere` (a default, cleared at `begin_frame`: no `GAME_API_VERSION` bump), `Caps::atmosphere` (PC and Web; consoles and console profiles false) | `atmosphere.rs` unit tests (11); `renderer_defaults.rs` |
| The PC renderer and the Web: a full-screen pass at the AO's split (after the last 3D draw, the shadow map and the AO; before post, the upscale and the 2D), reading the depth (the multisampled one's first sample under MSAA; WebGL2 through the nearest sampler), premultiplied over the 8-bit or HDR scene; the shafts' mask and two radial blurs at half resolution (a quarter above 540 lines); pipelines lazy or precompiled (`JobKind::Atmosphere`); `PcFrameTimes::atmospheres`/`sun_shafts`; GPU zones `sun shafts`, `atmosphere` | `crates/platform-pc/tests/atmosphere.rs` (12): off and the console profiles byte for byte, both paths match `apply`, far × near, valley × peak, sun × away and the halo, the HUD, MSAA/post/render scale, the shafts' fade without a jump, quarter × half resolution, render targets; `precompile.rs`; `the_uniform_matches_the_shader_layout`; `webgl2_shaders_translate_to_glsl_es_300` |
| The cost, measured on the Radeon | `crates/platform-pc/tests/atmosphere.rs::atmosphere_cost_at_1080p` (ignored), ADR 0048 §5 |

Not done (ADR 0048): the consoles (their air is `Fog`), volumetric fog and off-screen
shafts, a sky model, folding the composite into the post stack's, per-draw fog for
translucent surfaces, scene files and the editor; the browsers and the emulators were not
run.

## Done — surface layers: up to three textures blended over a draw by height (2026-12-05, branch `feat/surface-layers`, Bongo-Kart #82, ADR 0047)

| Item | Evidence |
|---|---|
| `trino_core::layers` (`SurfaceLayers`, `SurfaceLayer`, `LayerBlend::{Height, Overlay, Multiply}`, `MAX_LAYERS`, the CPU reference `shade`, `const` builders), `ModelParams::layers` (a `LayersId` in its padding: no draw grows), `Renderer::surface_layers` (interns by value; `NONE` by default), `Caps::surface_layers` (PC and Web; consoles and console profiles false) | `layers.rs` unit tests (8, `the_layers_cost_a_draw_two_bytes`: the core's `TexBind` unchanged); the N64 (with and without the Expansion Pak) and 3DS self-tests |
| The PC renderer and the Web: its own `TexKey` (the core's `TexBind` and the slot of the draw's set in an interned table); group 1 gains three slots, a control, a sampler and a 112-byte uniform per cached bind group; `layered()` in the CPU and GPU T&L shaders; relief by Mikkelsen's surface gradient on the per-pixel tier; bind groups dropped when any of their sprites is re-uploaded | `crates/platform-pc/tests/surface_layers.rs` (7, `the_renderer_interns_layers_by_value`): both paths match `shade`, zero weights draw the base, untiling, console profiles byte for byte, relief by the sun's side; `the_uniform_matches_the_shader_layout`; `webgl2_shaders_translate_to_glsl_es_300` |

Not done (ADR 0047): scene files and the editor, a fixed two-layer blend on the consoles,
triplanar (parallax over layers came with ADR 0122).

## Done — render targets: a small scene drawn into a texture (2026-11-24, branch `feat/render-targets`, Bongo-Kart #184, ADR 0046)

| Item | Evidence |
|---|---|
| `trino_core::target::RenderTarget` (`new`, `texels`, `fits`, `sized`), `Renderer::begin_target` (default: refused) / `end_target`, `Caps::{max_target_texels, max_targets}`, `FrameStats::{targets, targets_rejected}` | `target.rs` unit test, `renderer_defaults.rs` |
| `PcRenderer::begin_target` / `end_target` / `read_target` (PC and Web): the second screen's pass at the target's size into an `Rgba8Unorm` texture under the target's sprite handle; targets before the screen's first draw (strict mode says so) | `crates/platform-pc/tests/render_target.rs` (5): byte for byte a screen of its size on both T&L paths, sampled as a sprite and on a textured mesh, kept, resized, refusals counted, console profiles refuse |
| castle64's `render target` self-test step | `engine_checks`: probed on the native profile on both paths, refused on the console profiles; the browsers run it, ares and Azahar are refused |
| The cost, measured on the Radeon | `xtask/tests/target_bench.rs` (ignored), ADR 0046 §4 |

Not done (ADR 0046 §5): targets on the consoles, and the screen's MSAA, post stack, AO and
shadows inside a target (P2 above).

## Done — wall clock, rumble, remapping, images (2026-11-24, branch `feat/platform-clock-rumble-rebind`, Bongo-Kart #180, #182, #183, ADR 0045)

| Item | Evidence |
|---|---|
| `Platform::unix_seconds` and `trino_core::clock` (`Civil`, `unix_from_civil`, `civil_from_unix`, `day_index`, `PinnedClock`): PC `SystemTime` + `TRINO_UNIX_TIME`, Web `Date.now()` + `?unix=`, 3DS `osGetTime`, N64 Joybus RTC (`[n64] rtc`) | `clock.rs` unit tests (300 years of days), `platform-pc/tests/clock_rumble_keys.rs`, the `clock rumble input` step's `clock=` on every target |
| `Platform::rumble` / `rumble_state` / `rumble_support`, `HostedRumble`, `AccessSettings::rumble` (0..=100 %, packed in spare bits, old saves 100 %): PC gilrs force feedback, Web `vibrationActuator`, N64 Rumble Pak duty cycle (`[n64] pak`), 3DS `Unsupported` | `rumble.rs` unit tests, `rumble_is_scaled_by_the_setting_and_reaches_the_pads`, the access pack tests, the step (50 % read back, nothing where unsupported) |
| `Platform::rebind_key` (PC, Web), the Web's rebinding by press with `localStorage` `trino-input:<save>`, `trino_core::ActionMap<N>` (swaps, `pressed_key`/`pressed_button`, `2 + 4N`-byte save block), `Key::label` | `core/tests/actions.rs` (4 tests), `rebind_key_binds_at_once_and_refuses_fixed_keys`, the Web's `keys_rebind_by_press_or_at_once_and_round_trip_as_text`, the step's save-block bytes on every target |
| Key taps shorter than a frame read down once (PC, Web) | `a_tap_shorter_than_a_frame_still_reads_down_once`, `a_tap_between_two_frames_reads_down_once` |
| `Platform::save_image` (`RgbaImage`, `image_name_ok`): PC PNG in `<save folder>/images/`, Web download, consoles `Unsupported` | `save_image_writes_a_png_beside_the_save`, the step's `image=` |

Not done: rumble on the 3DS (no motor) and per-pad force feedback curves (envelopes,
periodic effects); the N64 clock only where the cartridge provides one; images on the
consoles (nowhere a player could take a file from).

## Done — positional voices with a budget (2026-11-24, branch `feat/audio-pitch-voices-music`, Bongo-Kart #179 voice half, ADR 0044 §2)

| Item | Evidence |
|---|---|
| `trino_core::VoicePool<N>`, `SoundEmitter`, `PoolVoice`, `PoolStats`, `Doppler` (physical, scaled, off): priority then loudness, the backend's voice limit, virtual loops, range, doppler pitch, generations; no allocation, no backend code | `core/tests/voices.rs` (5 tests over a mixer with a fixed voice count) |
| The pool over every backend's real voices | the `audio control` self-test step: `engine_checks`, ares (both tiers), Azahar, browsers; the WAV `doppler_pass_by.wav` (`platform-pc/tests/audio_evidence.rs`) |

Not done: on the N64 a sound plays on one channel at a time, so pooled emitters of the
same sound restart each other there (give each its own asset); occlusion (a wall between
emitter and listener) is the game's, through `SoundEmitter::volume` or a bus filter.

## Done — pitch, music control and bus filters (2026-11-24, branch `feat/audio-pitch-voices-music`, Bongo-Kart #175 and #177, ADR 0044 §1, §3, §4)

| Item | Evidence |
|---|---|
| `SoundParams::pitch` (0.5..=2, `rate()`, `clamp_pitch`), `Audio::set_voice_pitch`, `Audio::audio_features` (`AudioFeatures`) | `core/tests/audio.rs` (defaults, clamps), `platform-pc/tests/audio_music.rs` (pitch per voice, bent), PC mixer unit tests (fractional cursor, the old integer path at pitch 1) |
| Pitch on every target: PC fractional cursor, Web `playbackRate`, N64 `trino_ch_freq` (≤ 44.1 kHz), 3DS `trino_ch_rate` | the `audio control` step: 2×, 1×, 0.5× last in order on PC, ares, Azahar, browsers |
| `pause_music`, `resume_music`, `music_paused`, `music_position`, `crossfade_music(.., sync)`, `play_music_layers`, `set_music_layer`, `music_layer` on the PC and the Web; pause on the 3DS; cut and first layer elsewhere | `platform-pc/tests/audio_music.rs` (8 tests), the `audio control` step; WAVs `pause_resume`, `crossfade`, `layers` |
| Stream seeks for a synced start (lewton page seek + decode-and-drop) on the PC and the Web | `a_vorbis_job_started_mid_way_plays_the_whole_decodes_samples_from_there`, `a_stream_seeks_to_the_exact_sample` (error < 1e-5 at the start, mid-way, in the last page), `a_synced_crossfade_seeks_a_stream` |
| `set_bus_filter` / `bus_filter` (`BusFilter::LowPass`): PC biquad per bus, Web `BiquadFilterNode` | `a_bus_low_pass_cuts_high_tones_and_only_on_its_bus`, `a_bus_filter_is_set_read_and_taken_off`, the step's read-back; WAV `bus_low_pass` |

Not done: music position, crossfades and layers on the consoles (the N64 has no pause
either); more filter kinds; pitch on streamed sounds.

## Done — audio follow-ups (2026-12-22, branch `feat/audio-bus-followups`, GitHub #198, ADR 0061)

| Item | Evidence |
|---|---|
| `BusFilter::{HighPass, BandPass}` with 12 dB/octave edges; the PC's two-stage chain cross-fades a change of shape and glides a moving cutoff; the Web's high-pass and low-pass nodes glide open | `platform-pc/src/audio.rs::{a_high_pass_and_a_band_pass_cut_their_sides, retuning_a_filter_never_clicks}`, `audio_followups.rs::high_pass_and_band_pass_filters_through_the_trait`, the `audio control` step |
| `pause_bus` / `resume_bus` / `bus_paused` on the PC, the Web and the 3DS | `audio_followups.rs` (voices, loops, streams, the master, a held bus ducks nothing), the step |
| `set_music_pan` / `music_pan` on all four | `audio_followups.rs::music_pan_places_the_music_and_new_tracks_start_there`, the step |
| `AudioFeatures::{pitch_min, pitch_max}` (0.25..=4 on the PC and the Web), `SoundParams::rate_in`, the pool follows the backend | `audio_followups.rs::a_voice_at_0_3_and_at_3_lasts_the_expected_time`, `core/tests/voices.rs::the_pool_keeps_the_pitch_to_the_backends_range`, the step (3x and 0.3x) |
| `.ogg` masters ship their bytes on the PC and the Web (`auto`, the master's rate) | `asset-pipeline/tests/audio_ogg_masters.rs` |
| The cost of a console filter, measured once in ares (one Q12 section 0.92 ms a frame, a band-pass 1.89 ms; `f32` 1.62 and 3.23 ms) | ADR 0061 §4 |

Not done: bus filters and `pause_bus` on the N64, bus filters on the 3DS (ADR 0061 §2, §4); a
master-only filter on the N64's output.

## Done — two-color ambient, rim light and a mix of two LUTs (2026-11-23, branch `feat/render-mips-additive-ambient`, Bongo-Kart #181, ADR 0043 §3)

| Item | Evidence |
|---|---|
| `Light::ground: Option<Color>` and `Light::rim: Rim { color, strength }` (defaults off: every golden unchanged), `Light::has_terms`, `Light::DEFAULT` | `core/tests/light_terms.rs` (4 tests) |
| CPU T&L: the lit copy's `Terms::light` (sky to ground by `n.y`, `(1 − n·v)²` rim; `tessellate_joints` untouched); PC/Web GPU T&L: `MeshCtx::{ground, rim, eye}` in `mesh_vertex`; the RSP and the PICA200 leave lit draws under them to the CPU (`RspReject::LightTerms`, `GpuReject::LightTerms`) | `platform-pc/tests/light_terms.rs` (3 tests: the oracle at mean 0.000/255, the old light from a ground of the sky's color, top > middle > bottom and a rim on the silhouette on the native profile's two paths and the console profiles), evidence `target/evidence/light-terms/` |
| Scenes' `ground_color` (bare), `rim`, `rim_color`; codegen; the editor's Light › Ground and Rim | `the_lights_ground_and_rim_round_trip_and_map_onto_the_core`, `scene_codegen` (`showcase_gen` regenerated) |
| `PostSettings::{grading_to, grading_mix}`, the composite's second LUT (binding 6, uniform 104 bytes), `post::grade_mix`; scenes' `post`, codegen, the editor's "Mix to"/"Mix" | `two_luts_mix_by_the_weight`, `two_luts_mix_like_the_cpu_reference` (4 weights × 8 swatches against `grade_mix`; weight 0 and a missing LUT byte for byte), `codegen_and_tscn_carry_post_and_glows`, the editor's post UI test |
| castle64's `light terms` and `lut mix` self-test steps | `engine_checks` (3 profiles; `light terms` on both T&L paths); ares (both tiers), Azahar, browsers |

Not done: the terms on the RSP overlays and the PICA200's shader (lit draws under them run
the CPU T&L on the consoles); neither is in TSCN. On the N64 a light change per group of
draws (a rim for the characters only) defeats the draw memo.

## Done — additive blending (2026-11-23, branch `feat/render-mips-additive-ambient`, Bongo-Kart #179 blend half, ADR 0043 §2)

| Item | Evidence |
|---|---|
| `ModelParams::blend: Blend::{Alpha, Add}` (default `Alpha`), materials' `blend: Add` (`BlendDef`, the editor's material inspector), TSCN's reserved surface byte, scene codegen | `core/tests/blend.rs`, `baked_scene_reads_every_field`, `an_additive_material_bakes_its_blend`, `blend_round_trips_and_defaults_to_alpha`, the material widget test; `showcase_gen` regenerated (`blend: Blend::Alpha` everywhere) |
| Hardware T&L paths reject it (`RspReject::Translucent`, `GpuReject::Translucent`, new `PcGpuReject::Additive`), the N64 memo skips it | `core/tests/blend.rs` |
| PC/Web: additive triangles sort among the blended ones, three new scene pipelines (`SrcAlpha, One`; `fs_tri_add` keeps the full alpha in the N64 look); N64: a bucket with `RDPQ_BLENDER_ADDITIVE` (`trino_3d_additive`); 3DS: a bucket with `GPU_BLEND_ADD` (material bit 14) | `platform-pc/tests/additive.rs` (5 tests: adds vs covers, any depth order, no depth write, GPU path = CPU path, console profiles), evidence `target/evidence/additive/sparks_{alpha,add,add_n64,add_3ds}.png` |
| castle64's `additive` self-test step | `engine_checks` (3 profiles × both T&L paths); ares, Azahar, browsers |

Not done: additive billboards and particles (`draw_billboard`, `Emitter`); the N64 sum
wraps past white (the RDP doesn't saturate), documented on `Blend::Add`.

## Done — mipmap chains on the PC and the Web (2026-11-23, branch `feat/render-mips-additive-ambient`, Bongo-Kart #178, ADR 0043 §1)

| Item | Evidence |
|---|---|
| `trino_core::mip` (linear-light, alpha-weighted 2×2 chain down to 4 texels), `Caps::mipmaps` (PC, Web on; consoles off) | 4 unit tests (a checker averages to sRGB 188, transparent texels don't tint, flat colors stay, chain sizes) |
| `mipmaps = true` on a sprite: `TSPM` master, BC chain in `<id>.bc`, KTX2 levels (Basis user mipmaps, `basis_to_ktx2` per level), the loader's `LoadedSprite::{mipmaps, compressed_levels}`; power-of-two sizes only | `asset-pipeline/tests/mipmaps.rs` (3 tests), the KTX2 chain test; the consoles' bakes unchanged |
| `PcRenderer::{upload_sprite_mipmapped, upload_sprite_compressed_levels, set_mipmaps, samples_mipmaps, sprite_levels}`, trilinear samplers, level-0 views for 2D and console profiles; the PC runner, the editor and the Web (pack, groups, `glue.js` per-level transcode) upload chains; `TRINO_MIPS=0` | `platform-pc/tests/mipmaps.rs` (5 tests): far-floor moiré 51.1 → 0.5 and its light 127 → 187; per preset Low 22.6 → 0.0, Medium 23.5 → 11.4, High 18.3 → 13.8, Ultra 12.9 → 12.8; console profiles and 2D byte for byte; BC chain within 2/255 |
| castle64's `mipmaps` self-test step | `engine_checks` (both T&L paths; fails with the chain off; console profiles report level 0) |

Not done: chains on the consoles (no TMEM for them on the N64; the 3DS could take them in
`tex3ds` later); auto-mipmaps for every 3D texture (opt-in keeps memory and goldens).

## Done — radial speed blur in the post stack (2026-11-21, branch `feat/post-speed-blur`, ADR 0033 §7)

| Item | Evidence |
|---|---|
| `trino_core::post::SpeedBlur` (center, strength, inner radius, feather; `clamped`, `weight`, `along`, the reference `gather`/`mix`), `Renderer::set_speed_blur` (a default: no `GAME_API_VERSION` bump) | 5 unit tests in `post.rs` (off by default and every field clamped, NaN included; the inner radius spared; the two passes tile the streak like one long gather at 0.1–1.0; the reference averages light); `renderer_defaults.rs` |
| PC/Web: a half-size gather (12 jittered taps, full-strength sub-streak) + 8 taps in the composite, no full-size target; the `off` level, the bloom view and the Baked tier drop it; `PcFrameTimes::speed_blurs` | `crates/platform-pc/tests/post.rs` (5 tests): strength 0 = the frame byte for byte; inner radius and HUD exact; the whole frame within mean 0.46/0.77 levels and 0.44/0.56% of pixels past 24 of `SpeedBlur::gather` at 0.3/0.8 (RADV and lavapipe), a mirrored center misses; alone, MSAA + half scale, CPU T&L, presets; console profiles unchanged. The uniform layout checked with naga; WebGL2 translation |
| The `post` self-test step, part 3 (the card streaked toward the screen's edge on Full, identical on Baked) | `engine_checks.rs` mutation: the `off` post level fails the step with `post: no speed blur beside the card` |
| Cost (`post_bench.rs::speed_blur_cost_and_shots`, GPU timestamps) | Renoir iGPU, castle64 hub, 4× MSAA: +1.5–2.3 ms at 1080p, +8–11 ms at 4K (ADR 0033 › Measurements); shots at 0, 0.15, 0.3, 0.8 and a 120-frame clip (`speed_blur_clip_frames`) |

Not done: a per-object velocity buffer (this is a screen-space zoom blur only); the consoles
(a full-screen gather does not fit their fill rate; a game can fake it with sprites).

## Done — dynamic meshes: geometry the game rewrites every frame, drawn as a model (2026-11-21, branch `feat/dynamic-mesh`, ADR 0042)

| Item | Evidence |
|---|---|
| `trino_core::dynamic_mesh` (`DynVertex`, `DynamicMesh`, `check`, `write_tmdl`, `smooth_normals`), `Renderer::draw_mesh` (default: nothing), `Caps::max_dynamic_vertices`, `FrameStats::{dynamic_meshes, dynamic_rejected}` | `crates/core/tests/dynamic_mesh.rs`: the blob reads back as the mesh and tessellates as the baked blob with the same vertices; every broken mesh refused before a byte is written; 2 000 garbage meshes refused or written valid; `renderer_defaults` |
| `PcRenderer::draw_mesh` (PC and Web): a slot per draw of the frame, its GPU stream or its blob rewritten in place (`GpuTnl::write_dynamic`, ADR 0042 §5) | `crates/platform-pc/tests/dynamic_mesh.rs`: byte for byte the baked model's frame on the GPU and the CPU path (lit, flat, translucent, textured, water); the GPU × CPU oracle; a rewritten slot shows only this frame's vertices (a mutation that skips the GPU rewrite fails it); 120 rippling frames create no buffer; broken meshes and the console profiles draw nothing, counted; `dynamic_mesh_cost` |
| castle64's `dynamic mesh` self-test step | `engine_checks`: probed on the native profile on both paths, none on the console profiles; the browsers run it (counters), ares and Azahar read the caps |

Not done (ADR 0042 §4): the consoles draw no dynamic meshes yet (P2 above).

## Done — netplay follow-ups: local seats, spectators, NAT traversal, console lockstep over local wireless, snapshot recordings (2026-11-03, branch `feat/117-netplay-followups`, GitHub #117, ADR 0041)

| Item | Evidence |
|---|---|
| `Platform::local_seats` (`publish_net`, `first_seat`); Solid Eleven's HUD guides follow it | every soak, the NAT matrix and two real windows (`net local --lobby --watch`): each machine sees only its own seat, hashes equal; screenshots: P1's window rings the red player, P2's the blue one |
| Spectators (`with_spectators`, `spectate`, lobby `WATCH`), 3 and 4 peers | soak: 2 players + 3 spectators, 4 players (50 ms, 3 % loss) on the one-machine hashes; real binary: host, guest and a spectator end on `0xaeadc42f3bbe07f9` |
| NAT traversal (`udp::meet`, `0xA9` hole punching, `0xAA` relay), the settings fingerprint, `docker/lobby` | `natsim`: all 15 NAT pairs go direct exactly where RFC 4787 says, the rest relay, same game; one NAT without hairpin meets on LAN addresses; 4 players + a spectator across mixed NATs; a mismatched `[net]` refused at the door; the real lobby relay (`--route relay`) |
| Keys, pointer and wheel online (`NetInput`, `pointer_space`) | unit tests (a 1920×1080 and a 640×360 sender meet at the same point); the `netpad` fuzz target, which found the −128 axis |
| `trino_core::lockstep`; 3DS `uds` (`trino_uds_*`, `run_uds`, `/uds`), `cargo xtask net 3ds`, the `lockstep` self-test step | 2–4 peers to 30 % loss on the one-machine state; Solid Eleven in lockstep = ggrs's hash at 760; two Azahar instances in one room: castle64 frame 600 `0x94fa2260aa5f5154` on both, = the PC's lockstep; the step `0x031055f051d3adfe` on PC, Azahar (New and old) |
| `TREC` v2 snapshots, `Game::portable_state` (castle64 opts in), replayable crash tails, `TRINO_RECORD_FROM`, `replay cut` | core and host tests; castle64 cut at 400 = the full run's final hash; a live windowed recording from frame 300 replays 400/400 in a new process (window and headless) |
| `replay run --device` (pty capture) | stub-loader test: verdict read, loader stopped, divergence fails |

Not done (ADR 0041 › Limits): two physical 3DS units, a real Internet session, a physical
flashcart; late spectators; a portable Solid Eleven snapshot.

## Done — physics 2.2: turned boxes exact in every query, penetration, TSCN v10 (2026-12-21, branch `feat/physics-obb`, GitHub #181, ADR 0035 §16–§24)

| Item | Evidence |
|---|---|
| `Yaw`, `box_turn`, `Solid::yaw` (44 bytes), `Solid::yawed`/`with_yaw`; `Solid::aabb` stays the bounds | `physics_yaw.rs` (17); the five older hashes did not move (`0xba581be1`, `0xffa322c7`, `0x49c8ac0d`, `0x5d3c8f29`, `0x9974afd8`) |
| Rays, overlaps, triggers, shape casts exact against a turned box; grid = scan on turned venues | `physics_yaw.rs`, `physics_world.rs`, `physics_casts.rs`, `physics_cells.rs` (both venues) |
| `penetration` on solids (sphere, Y-capsule, box; ramps; one-way never) and meshes (a front triangle first, else the nearest way out of a closed mesh); `deepest`; the cookbook's resolve loop, which says when a body is pinched | `physics_penetration.rs` (20: thin closed slabs and planks from both sides, a one-sided floor, a concave corner, pinched bodies; tolerances `depth + 2e-6` / `depth - 1e-4`) |
| TSCN v10: the section stores the turns; v9 and v8 load (a real v9 blob too); a damaged table is `BadYaw`, a non-unit, non-folded or negative-half turn or a turned ramp has its own error | `physics_cells.rs` (5 new), `scene_physics.rs` (3 new: the v9 bytes pinned, v9 blob, showcase baked = gathered), `scene_nodes.rs` (the damaged fuzz seeds, the real v9 blob), the fuzz target and seeds |
| `Collider::path`; `physics check` paths and exact turned overlaps; `physics query --penetration`; the editor's turned prisms and Inspector line (the angle as authored, and the folded one when a box is turned past 45°) | `physics_cli.rs` (4 new), `turned_colliders_draw_turned`, `the_inspector_shows_the_authored_angle_of_a_box_turned_past_45_degrees` |
| Self-test: the turned venue (`PHYSICS_YAW_HASH` `0x3c33356c`, `TRINO_PHYSICS_YAW_COST:`) and turned casts and penetrations (`PHYSICS_YAW_CAST_HASH` `0xb0da1865`) | `engine_checks.rs::physics_steps_pin_the_turned_venue_and_casts_on_pc`; PC only |

Deviations from the issue and the plan:

- "in `f32` and `Fx`": the queries are `f32` only, before and after; the controller (the only `Fx` consumer) keeps the bounds. Nothing is in `Fx` (ADR §18, §24).
- "yawed (or fully oriented)": yawed. Tilted boxes are reported by `physics check` (a warning).
- "the hash is pinned on every target": pinned from the PC run only; not yet reproduced in ares or Azahar. `PHYSICS_YAW_CAST_HASH` runs where the other casts run (not on the N64).
- "pushed out along the shortest axis": per solid, exactly; overlapping solids are resolved by the game's loop (deepest first).
- Plan corrections found while implementing: the box-cast axis order is X, Y, Z (the plan's text said Y, X, Z); the core's `sin`/`cos` are ~1e-3 off, so analytic tests use 2e-3 and 5e-3; a "tie on Y" at 45° cannot be exact, so the test uses a strictly shallowest Y plus the symmetric ±w tie; a move by exactly `depth` only touches (tests move by `depth + 2e-6`, measured: the window is 1.8e-7 above and 1.3e-5 below); the plan's 2 000 random draws gave too few hits (4 000); `with_yaw` ignores ramps; the editor test is a plain unit test of the gizmo's pure parts, not a GPU harness.

Review rework (the independent review of the first version): mesh penetration no longer picks the far face of a thin closed mesh (ADR §19); a cast that starts in exact contact hits only when it moves into the face, one rule for the aligned and the turned path (§18); the v10 reader refuses turns the writer never writes (§20); a ramp-kind trigger zone is its box again (§18); the tools show the authored angle (§22); the approximations of `sin`/`cos`/`sqrt` are stated with their measured worst cases (§17); on the N64 the cast hashes are assigned, not computed, and the stack budget is worked out (§21, §23). `PHYSICS_YAW_CAST_HASH` moved from `0x55304d43` to `0x09a01739` with the mesh rule to `0x7e971d56` with its face-before-edge refinement and to `0xb0da1865` with the nearest-face normal of a box that starts inside; it was new in this change.

The 4 MB N64 pass (#209 review): the branch's image grew ~22.8 KB (CI: heap total 2,118,096 against 2,140,960 on main; the runtime heap use is +184 B), and the pass ran out at the palette meshes. A host proxy (the real MIPS codegen, linked with `--gc-sections`, AGENTS.md › Pitfalls) put it at +22.0 KB: ~9 KB the turned boxes' code and self-test steps (`physics_venue`, `physics_yaw`, `physics_hub`, `ray_box`, `box_turn`, `BakedPhysics::parse`), ~13 KB Thin-LTO reshuffling of the UI solver. The solver was linked twice (`Solver<dyn Renderer>`, `Solver<CellMeasure>`, ~30 KB each); it is one `dyn TextMeasure` solver now: the branch is −25.5 KB against main in the proxy, so no step is skipped on the 4 MB pass. Not measured on the console (ares): the next CI run reports `TRINO_HEAP`.

Not done: the console runs (the N64 gate, the heap gate, the 8-layout sweep, Azahar's cast and penetration times: no console toolchain on the authoring machine; ADR §23's cells say so); follow-ups of ADR §24 (the controller against turned boxes, queries in `Fx`, fully oriented boxes, a merged multi-contact resolver).

## Done — physics 2.1: physics per cell, exact casts against meshes and ramps, fixed-point meshes, a baked grid, castle64 on the controller's options (2026-11-02, branch `feat/115-physics21`, GitHub #115, ADR 0035 §10–§15)

| Item | Evidence |
|---|---|
| Shape casts and overlaps exact against triangle meshes (sphere, Y-capsule, box; BVH = brute force), ramps (their wedge) and one-way boxes (from above) | `physics_casts.rs` (7), the grid == scan contract with ramps and one-ways; the `physics casts` step's hash `0x49c8ac0d` on the PC, Azahar (New and old) and the browsers |
| Capsules: the body stays a box on every tier, declared in `Caps::capsule_bodies` | ADR 0035 §11; `bodies_are_boxes_on_every_tier_and_capsules_are_exact_in_queries` |
| `FxMesh`: a mesh collider in Q16.16, `CharacterController<Fx>` over it | `physics_fx_mesh.rs` (3); `PHYSICS_FX_MESH_HASH` `0x5d3c8f29` on the PC, ares (both tiers), Azahar (both) and the browsers |
| Physics per cell: `CellWorld`, fixed global indices, held triggers, pinned cells | `physics_cells.rs` (4); the `physics cells` step (the interior's rooms streamed with `selftest_level`, `0x9974afd8`) on the PC, ares (both tiers), Azahar (both) and the browsers |
| TSCN v9 physics section + the v8 migration, load measured | `scene_physics.rs` (2), `baked_scene_rejects_bad_blobs`; the 200-solid venue: 545 µs baked vs 2 318 µs gathered (New 3DS), 3.4 vs 7.0 ms (N64 + Pak, re-gridding only) |
| castle64 on step height and snap (0.3 m), a stone landing on the hub's route | `bot_plays_the_whole_game` (3 ledges climbed, 4 snaps), goldens and recordings re-blessed |
| CLI and editor parity | `physics_cli.rs::cells_stream_their_physics`; `physics_cells_mask_labels_and_hud` (Play ▸ Physics cells, cell labels, the HUD's cells and baked bytes) |
| The base N64's heap with the new code | `malloc_trim` in `trim_buffers`, `perf::sort_models`, ramp overlaps by plane; base peak 2 038 296 / 2 190 192 (ADR 0035 §15) |

Not done: real-hardware numbers (no cart or 3DS here); slopes in castle64 (its levels are boxes); mesh casts in the N64 self-test (the base heap).

## Done — animation graphs for crowds: decoded tables, sized instances, synced layers, one graph per rig family (2026-11-02, branch `feat/138-graph-runtime`, GitHub #138, ADR 0040)

| Item | Evidence |
|---|---|
| A graph decoded once into native tables (`GraphTables::decode_in` into an `Arena` of `bytes_for`; conditions flattened, `And`/`Or` short-circuited without changing the triggers consumed) | `anim_tables.rs::short_circuited_conditions_consume_the_same_triggers`, `tables_take_what_bytes_for_says_and_hold_the_graph`; `anim_graph_bake.rs::every_graph_plays_the_same_from_its_tables` (every repo graph, every platform, 4 × 2 000 random updates); the fuzz target `tang` (differential) |
| One playback over a blob or its tables (`impl Into<GraphRef>`, one copy of code on the N64) | the `graph crowd` step's three variants hash `0x50a5e8bb` (= `main`'s) on the PC, ares (both tiers), Azahar (New and old), Chromium and Firefox |
| Sized instances `GraphInstance<L, I, E>` (`AnimGraphInstance` = `<4, 4, 1>`): a crowd member 220 B on the N64 (was 800) | `anim_tables.rs::a_crowd_instance_is_small_and_crossfades_without_inertia_slots`; `target/evidence/graph138/crowd.png`, `no_inertia.png` |
| A `micro-graph` N64 measurement and `N64_COST` entries | `TRINO_GRAPH_COST: scene=micro-graph`, gated in `test n64`; per crowd member 388.5 → 131.2 µs (update + pose, 8 layouts); `perf.rs::a_crowd_of_graphs_costs_what_the_step_measured` |
| P&P: a layer in step with the base (`sync: true`, `seek_layer`) | `anim_tables.rs::a_synced_layer_lands_on_the_bases_cycle` |
| P&P: one graph for rigs that differ by prop joints (`models`, masks by joint name per model, `for_model`; TANG v3 only when used) | `anim_tables.rs::one_graph_serves_rigs_that_differ_by_a_prop_joint` |
| P&P: no parser in a console build without the blob (`anim export --rust`; Solid Eleven's `PLAYER_GRAPH`) | `solid_eleven_layers.rs::the_players_graph_is_its_bake_and_the_rig_joints_match`; the football template's N64/3DS self-tests |

Not done: Solid Eleven keeps reading its kick layers as data (its own picking is the base); real-hardware timing (#123).

## Done — animation layers follow-ups: stored inertial offsets, mask subtrees, the 3D mask picker, games on layers (2026-11-02, branch `feat/136-anim-followups`, GitHub #136, ADR 0039 › Follow-ups)

| Item | Evidence |
|---|---|
| Inertial offsets stored once and additive first frames kept (`render3d::PoseCache`, content-keyed, every backend's draw entry, `Mesh::with_pose_cache`), bit for bit the uncached pose | `render3d.rs::the_pose_cache_stores_offsets_once_and_poses_bit_for_bit` (incl. a poisoned cache proving the mesh reads it); the fuzz target; `ANIM_LAYERS_HASH`/`ANIM_LAYERS_JOINTS` unchanged on the PC (every profile and tier), ares (both tiers), Azahar (New and old), Chromium and Firefox |
| Cheaper layered sampling: a clip's ANMC track offsets decoded once per pose; the cache's lookups before any locate | `TRINO_LAYER_COST:` N64 Expansion Pak 1 536 µs mean over 8 paddings (1 377–1 769) vs main 1 568 (1 419–1 695); New 3DS 254 → 233 µs, old 3DS 158 → 131 µs |
| Mask subtrees (`"torso/*"`), resolved against joints and parents; `strider_layers` uses it and bakes the same bytes | `anim_layers.rs::a_subtree_mask_is_a_joint_and_everything_under_it`, `the_picker_toggles_joints_and_subtrees_keeping_what_was_written`; `anim_graph_bake.rs::mask_joints_follow_the_baked_skeleton` |
| The mask picker in the 3D preview (click, Shift+click a subtree; `TRINO_EDITOR_ANIM_SELECT=…,mask3d`) | kittest `animation_layers_edit_preview_and_write` (clicks the joints' dots; layout audit at both sizes); `target/evidence/anim136/editor_mask3d.png` |
| Games on layers, read as data: Solid Eleven's kicks (`assets/anim/player.anim.ron`, `KickLayers`, `anim export`), Plan & Party's carrying (its own branch); `AnimGraph::layer_named`, `state_clip` | `render/mod.rs::a_shot_at_a_sprint_keeps_the_runs_arm_swing`, the fit check over every kick on every gait, the match scenarios; the football template: N64 match 29.6 ms (main 30.4), stack 60 952 B (main 60 536, gate 61 440), N64 golden unchanged, 3DS goldens within tolerance |

Not done: the cost on real hardware (#123). Found: `pose_world`'s `Option<ClipSample>` float payload hoisted by LLVM trapped the VR4300 once the inlining moved (fixed with `ClipSample::NONE`); an `AnimGraphInstance` per footballer costs ~400 µs an update on the N64 (the follow-up: a runtime decoding the graph once into tables).

## Done — animation layers: joint masks, additive layers, 2D blend spaces, inertialized transitions, tiered per platform (2026-10-30, branch `feat/112-anim-layers`, GitHub #112, ADR 0039)

| Item | Evidence |
|---|---|
| Pose transport: `AnimPose` through the renderer's pose table (`Renderer::push_pose`, `AnimRef::pose`, `Mesh::with_poses`, the layered `pose_world`), on the PC, the Web, the N64 (CPU and RSP skeleton path) and the 3DS; `Renderer::pose_joints` | `render3d.rs::layered_poses_mask_add_and_inertialize`; `gpu_tnl.rs::layered_poses_draw_the_same_on_the_gpu_and_the_cpu` (PC GPU T&L within the oracle; the table's pose, not its fold); ares: the RSP and the CPU draw the layered strider with 0 of 96 probes apart; `ModelParams` 132 → 136 B |
| Per-tier folding (`Caps::anim_layers`, `AnimPose::fold`; `anim check --platform` fold notes) | `pose.rs` tests; `anim_layers.rs::every_tier_folds_the_same_pose_and_says_how`; the `anim layers` step's fold hashes equal on every target; the joints each tier poses pinned per tier (1/3, 2/6, all) and equal on the PC, ares (base, Expansion Pak), Azahar (old, New) |
| Graphs: `TANG` v2 (layers with masks and weights, `Blend2D`, `mode: Inertial`), RON, `check_with` (masks, 2D points, overlapping overrides, inertia blends), `to_tang_with`, per-layer `simulate`, v1 unchanged | `anim_layers.rs` (10: weights sum to 1 and continuous across edges, layers on their masks, inertia decays, Delaunay, every byte flipped, the v1 fixture); `anim_graph_bake.rs::v1_graphs_bake_the_bytes_they_always_did`; `ANIM_GRAPH_HASH` unchanged everywhere |
| Foot slopes (`FootSlope`, `FootIk::slope`, `align_feet`, ≤ 30°) | `ik.rs::a_sloped_foot_turns_onto_its_ground_within_the_limit`; `target/evidence/anim112/slope.png` |
| Reference: the strider's upper-body clips, `assets/anim/strider_layers.anim.ron`, the `anim layers` self-test step | ares (both tiers), Azahar (New and old), the PC's every profile and tier (`asset_groups.rs`), the browsers; `TRINO_LAYER_COST:` N64 Expansion Pak 1 370–1 607 µs, New 3DS 254, old 3DS 158, PC 3–12 µs a draw → `N64_COST.us_per_layer_sample = 45` |
| Editor: layers (list, mode, weight, the mask on the skeleton or by joint), the 2D blend space editor, the transition mode, the layered preview folded by the look with its notes; `model inspect` joint names | kittest `animation_layers_edit_preview_and_write` (layout audit at both sizes); `target/evidence/anim112/editor_layers_{pc,n64}.png` |
| Graphs ride their model's groups on the consoles (`UiBlob::follows`): the strider's two graphs left boot RAM | `every_graph_bakes_on_every_platform_and_rides_the_ui_bake`; the N64 and 3DS images |

Measured on the base N64 (no Expansion Pak): the heap's peak with the strider's group leaves
174 648 B free (main 143 336; the gate 131 072); text 1 862 836 → 1 824 588 B; stack 53 128 →
52 848 B. Every `test n64` work stage within noise of main, every gate holds.

Deviations (ADR 0039): folding at run time by tier (reported by `anim check`), not at bake;
inertialization samples the frozen source and destination instead of storing per-joint offsets;
the mask picker clicks a 2D skeleton (and per-joint boxes), not the 3D preview; the reference is
the strider, not Solid Eleven.

Found on the way: one copy of the UI code per `Ui<N>` size (60 KB for `Ui<128>`, 110 KB for
`Ui<16>` with its headless layout) in every console build: `Ui<N>` now derefs to a single
`UiCore<[SlotData]>` (every UI golden, the access goldens and Solid Eleven's 1 716-state menu
crawl unchanged).

Follow-ups: inertial offsets stored once (renderer-side state across frames); Solid Eleven's
shooting and Plan & Party's carrying moved to layers; a subtree syntax for masks; measure the
layered pose on a real N64.

## Done — accessibility authored in the editor: captions, color-vision icons, semantic slot colors, outlines (2026-10-30, branch `feat/96-editor-access`, GitHub #96, ADR 0027 §10)

| Item | Evidence |
|---|---|
| Assets › Audio › Caption: key (tables or a new one in every language), texts per language, important, priority, direction, seconds, Preview in the Game view, `check_captions` lines | `audio_inspector_authors_a_sounds_caption`, the manifest edit tests |
| Color-vision icons on UI nodes and sprites, `icon_hint` in the panels and in `access check` | `icons_for_color_vision_on_nodes_and_sprites`, `access_cli` (the broken fixture's flag) |
| Scene v8 / prefab v6 / TSCN v8: semantic or literal slot colors, an outline component; resolve, codegen, the scene player, `draw_nodes_with`; the budget's outline and water-palette lines | `access_slots.rs`, `draw_nodes_with_swaps_semantic_slots_and_rings_outlined_nodes`, `outlines_and_water_palettes_reach_the_budget`, `palette_slots_and_outlines_in_the_inspector` |
| Consoles | `test n64 --expansion-pak both` and `test 3ds --new3ds both` pass; the base N64 needed the node block behind a reference (AGENTS pitfall) |

## Done — performance instrumentation: N64 counters and hot-path zones, the RSP cost per command, a CPU sampler, A/B over layouts (2026-10-30, branch `feat/79-perf-instrumentation`, GitHub #79 and #105, ADR 0038)

| Item | Evidence |
|---|---|
| Zones in the N64 renderer's hot paths and backend counters (`--trace` = `--prof scopes`): memo, water memo, RSP rejects, rspq words, commands, overlay switches, flushes, uploads, CPU triangles, on `TRINO_PERF_SCENE` and `TRINO_FRAME` | `test n64 --trace` in ares; a plain ROM links none of it (`check_hot_symbols`, `shim.o`'s functions identical) |
| `--prof rsp` (per-command RSP µs, a fit per overlay) and `--prof sample` (PC samples, symbolized, the sampler's cost printed) | ares runs: colored 27.2 + 1.28·v + 2.51·t µs; sampler 5.6 µs a sample (5.5 %) |
| `target/perf/*.json`, `perf report`, `perf ab` (worktrees, paddings, control, `same_work`), `rsp count` pinned by `test n64` | `perf_cli`, `perf_cmd`, `rsp_count` tests; the first `perf ab --control` run (8 paddings × 3 arms) |
| The Profiler's Reports (live PC frame, Run on N64/3DS) and A/B views; Play attaches a trace | `profiler_reports_ab_and_play_attach`, the layout audit |
| #105: the N64 play loop's flush spread over 60 frames; hot-reloaded game zones (`Platform::trace_hooks`, `watch pc --trace`) | `TRINO_TRACE_FLUSH` lines (~310 µs a line); the ring's forwarder test. Not run on a console or under a real `watch pc` session |

Deviation: `perf ab` showed this branch's plain ROM 3–5 % faster on the gated scenes (up to 8 % slower on some micro scenes) than `main` with identical work. The hot functions' code, order and sizes are the same; how far apart they land in the 16 KB I-cache moved (the renderer 58.6 KB, the T&L −2.3 KB). It is reported as layout, not as a speed-up.

## Done — palette draws on the N64 RSP, and the local WebGL2 crash (2026-10-29, branch `feat/107-122-palette-rsp`, GitHub #122 and #107, ADR 0018 §9)

| Item | Evidence |
|---|---|
| The color slot in the RSP copy (normal row's fourth half, `slot * 8`); `TrinoCmd_DrawPal` on `rsp_trino_color`/`rsp_trino_tex` (a 40-byte table after the draw's words, `vmudl` + rounding); white and water overlays byte-identical | ROM oracles (white, warm + glow, flat, textured: color 1/255), CPU-vs-RSP pixel checks (static, flat, rigid, textured) that also prove the RSP took the draw, on both N64 tiers; N64 goldens unchanged |
| `rsp_check` / `rsp_rigid_draws` accept palettes (water keeps `RspReject::Palette`); `render3d::rsp_palette`; never memoized | `color_slots::palette_draws_take_the_rsp_and_stay_out_of_the_memo`, `render3d::tests::rigid_meshes_go_to_the_rsp_a_part_per_joint` |
| `micro-palette` (16 recolored figures, CPU vs RSP in the same ROM; `xtask` checks both passes' work) | frame 51.19 → **7.18 ms**, T&L 27.20 → 1.45 ms (8 paddings); castle64 and `showcase-river` within their spread (`showcase-river` 26.02 → 25.34) |
| #107: the WebGL2 self-test's "Target crashed" was Chromium's shared memory in a nearly full tmpfs `/tmp` (Playwright's `--disable-dev-shm-usage`); every harness now gets `TMPDIR=target/web-tmp` (`web::harness_command`) | reproduced at 78 % full (int3 in the `Compositor` thread), passes at 65 % and with `/dev/shm` filled instead; passes at 78 % with the fix; `web::tests::the_harness_keeps_the_browsers_temp_files_in_the_build_tree` |

## Done — robustness: fuzzing every parser, save slots and recovery, sanitizers in CI (2026-10-26, branch `feat/68-robustness`, GitHub #68, ADR 0037)

| Item | Evidence |
|---|---|
| Phase 1 — 37 fuzz targets (`crates/fuzz`, `fuzz/`), seeds from the real bakes (`fuzz corpus`), reproducers replayed in `cargo test`, a target for every format (guard) | `crates/fuzz/tests/targets.rs` (3); libFuzzer 60 s per target, then the stable smoke at 200 000 mutations per target with overflow checks: 0 crashes after the fixes; 40 reproducers in `fuzz/regressions/` (3 from the PR's first CI fuzz run) (TMDL ×9 incl. a hang, TANG hang, tilemap ×8, TPAK ×2, TUIL, T3AU ×7, saves ×9) |
| Found and fixed | TMDL indices past the vertex count and 32-bit size wraps (`MeshError::BadIndex`), the T&L's endless bisection (`SPLIT_BUDGET`, `tessellate_joints` 16 216 → 16 252 B), `c += 1.0` loops in clip events / root motion, the tilemap's stride, TPAK `with_capacity(count)` (100 GB), sprite size products, TBND `raw` allocations (4 GB), T3AU samples past the data (pipeline + 3DS shim), TUIL padding sums and (CI run) a slider narrower than its knob (`f32::clamp` panics: `math::clamp_or` at every data-bounded clamp), a save sequence bump half the circle away (CI run), ggrs messages without a limit; the N64 EEPROM hang on a 1-byte read inside a block (libdragon) |
| Phase 2 — A/B slot files on the PC, the Web and the 3DS; the EEPROM's header checksum; `Platform::save_status`/`save_fault`; `save::write_versioned`/`load_versioned`/`load_game`, `Game::migrate_save`; the `save recovery` self-test step | `crates/core/tests/save_recovery.rs` (10: a power cut at every byte, a bit flip at every bit, two machines' slots, the save from before slots, versions), `save_file.rs::slots_alternate_recover_and_read_the_old_file`, `saves.rs` (Web), `engine_checks.rs::save_recovery_passes_on_an_eeprom_like_medium`; the step passes on the PC, in ares (Pak and base), Azahar (New and old), Chromium WebGL2/WebGPU and Firefox |
| Phase 3 — `.github/workflows/robustness.yml`: Miri, ASan, six fuzz shards, corpus cached | Miri locally: 285 trino-core tests, no undefined behavior (fixed: a test assuming a 2-aligned `[u8; 32]`; `log2` vs std skipped under Miri) |
| Phase 4 — `cargo xtask fuzz …`, `save inspect|corrupt`; `load_dir_report` + the editor's Console Re-bake and Saves tab; the PC runner's `TRINO_ASSET_ERROR`; docs, the `robustness` skill, the `engine-feature` checklist item | `xtask/tests/save_cli.rs` (4), `asset_kinds.rs::the_report_loads_around_a_damaged_asset`, `ui_tests.rs::damaged_assets_rebake_from_the_console_and_saves_decode_in_their_tab`, the layout audit's Saves tab |

Deviations (ADR 0037): recovery is `SaveStatus::RecoveredFromBackup` from
`Platform::save_status()`, not a `SaveError` (an `Err` would drop the bytes to load); the
consoles' fault injection is the defaulted `Platform::save_fault`, not a power cut (the
host tests cut writes at every byte, the step cuts a `save_begin` short); the 3DS shim's
C T3AU loader got `T3au::parse`'s checks by hand, it isn't fuzzed; an older build reads a
save with the new header checksum as damaged.

Follow-ups: castle64 and Solid Eleven on `write_versioned` (Solid Eleven has its own v3
career format); a real power cut on hardware (SummerCart64 EEPROM, a 3DS SD pulled); the
Saves tab for an N64 EEPROM image from ares; fuzzing the C shims' readers.

## Done — local players, input recordings and replays, rollback netplay (2026-10-25, branch `feat/67-netplay`, GitHub #67, ADR 0036)

| Item | Evidence |
|---|---|
| Phase 1 — `PlayersInput`, `Seats`, `HostedPlayers`, `Join`; N64 four ports (`trino_joypad_poll`), 3DS one, PC and Web keyboard + pads by seat; `rebind_player` / `binding_label_for`, `<save>.input` v2 | `crates/core/tests/players.rs` (4), `players.rs` unit tests (8), `crates/platform-pc/tests/players.rs` (3: one player merges as before), `pad::four_ports_are_four_players_…`; the `players` step: `connected=1111` in ares, `0001` in Azahar, the browsers |
| Phase 2 — `TREC`, `Session`, `ChannelSession`, `Neutral`, `StateHasher`, `Game::state_hash`; `TRINO_RECORD`/`TRINO_REPLAY`, `?record`/`?replay=`, console replay/record through the DFS/RomFS and the debug channel; `cargo xtask replay dump|run|check`; crash-report tail; the cross-platform gate | castle64's PC recording (731 frames, `TRINO_BOT=green`) replays 731/731 hashes on PC, ares (Pak and base), Azahar (New and old) and every browser, and each target re-records it byte for byte (`test n64|3ds|web`); Solid Eleven's two-player recording (640 frames) in the template's console self-tests and the Web self-test; `crates/core/tests/replay.rs` (4), `replay_cli.rs` (4), `replay_gate.rs` (a tampered frame 100 diverges at 101) |
| Phase 3 — editor: Play here Rec/Replay, scrubber with snapshots, split input (2–4 seats), the Net tab | `records_replays_and_scrubs_a_scene`, `play_here_records_replays_and_the_net_tab_writes_trino_toml`, the layout audit (Net tab, recording, replay at 960×600 and 1600×940) |
| Phase 4 — `trino-net` (ggrs 0.13): `NetSession`, `SimNet`, UDP, `Conditioned`, lobby; `TRINO_NET=host:/join:/lobby:` in `trino-runner-pc`; `[players]`/`[net]` (`net/config`, `net config`); Solid Eleven 2P, `save_state`/`load_state` | soak: 10 000 frames × latency 0/50/100/200 ms × loss 0/5/10 %, no desync, the final state = a one-machine run; ggrs sync test on Solid Eleven (7-frame rollbacks every frame; a mutation fails it); UDP loopback; `cargo xtask net local --script …`: two Solid Eleven windows end on the same hash at frame 760 |
| Phase 5 — WebRTC (`rtc.rs`) through the lobby's WebSocket, `?net=`; the 3DS evaluation (`rollback_cost`, `TRINO_ROLLBACK`); `strict-determinism`; docs, ADR 0036 | `cargo xtask net web`: two Chromium pages over WebRTC, hash `0xaeadc42f3bbe07f9` on frame 760, the PC's; rollback cost N64 64.6 ms / 3DS 12.1 ms per 8 frames (PLATFORMS.md) |

Deviations (ADR 0036): ares v148 always plugs four pads, so "port absent" is covered by host
tests; the 3DS `uds` transport is evaluated (measured) but not written; netplay sends the
console buttons and sticks (no keyboard, pointer or wheel); the online camera and HUD
follow player 1 on every machine; ggrs's retries run on the wall clock, so the soak lets
real time pass while every peer waits.

## Done — physics 2.0: a broadphase, shape casts and triggers, the character controller, ramps and mesh colliders, a fixed-point mode (2026-10-25, branch `feat/66-physics`, GitHub #66, ADR 0035)

| Item | Evidence |
|---|---|
| Phase 1 — `StaticWorld` grid, `World`, layer masks, `CastShape` casts, `TriggerTracker` | `physics_world.rs` (10: grid = scan on 500 solids for overlaps, rays and casts, short buffers keep the lowest indices; sphere casts against face, edge and corner contacts; capsule and box casts; triggers in order); N64 (ares, both tiers): 64 rays over the 500-solid venue 116 021 → 6 024 µs, 3DS (New and old) 20 375 → 1 089 µs |
| Phase 2 — `CharacterController<S>`: steps, snap-down, slopes, one-way, moving platforms, coyote time, jump buffering; castle64 on it | `with_options_off_the_controller_is_move_aabb_bit_for_bit` (39 worlds × 900 frames), the slope/step/platform/one-way/coyote tests; castle64's goldens, bot and `perf_budget` unchanged; 16 controller steps on the venue 11 984 → 2 445 µs in ares |
| Phase 3 — `Ramp` and mesh colliders: `TCOL` + BVH, `MeshInstance`, manifest `collision` (file, `visual`, `auto-hull`), TSCN v7 | `walks_a_mesh_slope_and_stops_at_a_mesh_wall` (a rotated instance), `tcol_blobs_are_validated` (BVH ray = every-triangle ray), the hull and weld tests; the `physics` step stands a body on the baked `collision/rock` in ares and Azahar (feet 1 320 mm, as the PC) |
| Phase 4 — `Scalar`, `Fx` | `fixed_point_follows_f32_within_tolerance` (≤ 0.1 m within a frame of slack), `fixed_point_is_bit_exact_and_pinned`; the step's hashes `0xba581be1` (f32) and `0xffa322c7` (Fx) in ares (Pak), Azahar (New and old), ares without the Pak and the PC; Solid Eleven's `Fx` matches the engine's bit for bit |
| Phase 5 — editor gizmos, Project › Physics matrix, Inspector, Simulate controller overlay, the HUD's collision line; `physics check|query|layers`; docs | `physics_layers_inspector_and_play_here_controller`, the layout audit (Project › Physics), `physics_cli.rs` (4); `scenes/physics_playground.scene.ron`; ADR 0035 |

Deviations (ADR 0035): the body collides as a box on every target (capsule → its box); shape casts test
ramps and one-way boxes as their box and skip meshes; mesh colliders are `f32` only; castle64 keeps its
own mover carry and every controller option off (steps and slopes are shown in the playground).

Found on the way: the base N64 self-test's heap had ~29 KB of slack over its 128 KB gate, and
the ~100 KB of new code (`.text` lives in RDRAM) tipped it into GitHub #110's failure: no 45 KB block
for the micro scenes' flat copy. What fixed it:
- console `optimize(size)` on the physics code;
- one compiled `step` per scalar, where a generic had compiled an 8 KB copy per crate and mesh type;
- an insertion sort instead of `sort_unstable`;
- `ShowcaseGame::write_blank` and `EntityStore::write_new`, which replace a 44 KB `static` blank
  the N64 kept all run;
- and, for #110 itself:
  - `N64Renderer::trim_buffers` gives the batch buffers back before the micro scenes;
  - `micro::prewarm` caches their flat copy at the start;
  - one perf game is boxed first and reused.
The base self-test now ends with 166 KB free, against main's 157 KB.

Follow-ups: shape casts against meshes; capsule bodies on the PC tier if a game asks; per-cell
physics for scene streaming (P2 #11); grid buffers in TSCN; real-hardware timings.

## Done — animation 2.0: graphs, clip events, root motion, compressed clips, foot IK (2026-10-24, branch `feat/65-anim-graph`, GitHub #65, ADR 0034)

| Item | Evidence |
|---|---|
| Clip events and root motion (manifest `events.<clip>`, `root_motion`; TMDL `AEVT`, `ROOT`; `anim::EventTrack`/`RootTrack`/`ClipMeta`; metrics carried by the track) | `clip.rs` unit tests (fire once per crossing, every wrap, hitches; deltas across wraps and turns); `animation_metrics.rs::root_motion_removes_the_foot_slide_of_a_surging_walk` (3 cm → 0 at a constant speed vs carried, the constant-speed control slides at neither); the strider's walk 2.9 → 0.0 cm, run 4.3 → 0.0 (`model inspect --anim`) |
| Graph runtime (`TANG` v1, `AnimGraph`, `AnimGraphInstance`, `GraphBlob`, `AnimRef::over`), authoring (`trino_scene::anim`: RON, `check`, `to_tang`, `simulate`), bake riding `ui::bake` | `anim_graph.rs` (9: triggers once, weights sum to 1 through the pose, events from the heavier clip, root motion, a clip state = the game's clock, digests, every byte flipped refused or played), `anim_graph_bake.rs`, `anim_cli.rs` (4); the `anim graph` step's pose hash `0x5dd683cb` on the PC, ares (both tiers), Azahar (New and old) and Chromium WebGPU |
| Reference migration: the showcase robots through `assets/anim/robot.anim.ron` | `anim_showcase.rs` (600 frames, every pose equal to the old path's, a 0.1 % faster graph caught); the N64 `showcase.png` golden pixel-exact |
| Editor: Graph mode, the clip events lane, root motion, foot IK preview, Inspector › Animation graph; scene `anim_graph` (scene player, editor views, `scene check`) | kittests `animation_graph_mode_drives_writes_and_reloads` (layout audit at both sizes), `animation_clip_events_and_root_motion_write_the_manifest`; `a_graph_entity_plays_and_walks_with_no_game_code`; `scenes/striders.scene.ron` |
| `ANMC` keyframe compression (opt-in `anim_compression`; the strider, the robot and the windmill) | `anim_compression.rs` (4: every frame within 0.5° / 2 mm, vertices within 1 cm, corrupt sections refused, `ANIM` still loads); clips: strider 42 304 → 5 672 B, robot 20 928 → 1 930, windmill 3 696 → 184; base N64 boot assets 570 784 → 548 280 B; the N64 `showcase_river.png` golden re-blessed (4 edge pixels of a robot) |
| Foot IK (`IKCH`, `IkPose`, `FootIk`, `Caps::anim_ik`, the graph's feet tracks) | `ik.rs` unit tests, `foot_ik.rs` (3: feet within 4 mm of their ground, the pelvis drop, `NONE` bit-identical); the `foot ik` step (tier off on the N64 and forced on, on in Azahar and the browser); `TRINO_IK_COST:` in ares |

Deviations (ADR 0034): the reference migration is the showcase's robots, not castle64's
code-posed player; poses mix at most three clips (no layers, no 2D blend spaces); `anim_graph`
is not in TSCN or the exported code; IK keeps the foot's clip orientation.

Found on the way: the showcase's N64 build linked both exported scene tables (`NODES` for the
PC too, ~40 KB of the base N64's RAM) through a runtime branch; an asset group load and unload
in the middle of the self-test fragmented the base N64's heap past the perf scenes' 45 KB
copies; a batch of 16 striders grew the N64 renderer's batch buffers by 24 KB for good.

Follow-ups: `anim_graph` in TSCN at its next bump; layers, per-joint masks, 2D blend spaces (#112);
Solid Eleven's clip tables to a graph; foot slope alignment; measure IK and `ANMC` decode on a
real N64.

## Done — post-processing per tier and the daltonization filter (2026-10-24, branch `feat/64-post-stack`, GitHub #64, ADR 0033)

| Item | Evidence |
|---|---|
| `trino_core::post` (`no_std`): `PostSettings`, `Tonemap` (None, Reinhard, ACES, AgX), `Bloom`, `LutId`/`Lut` (`TLUT`), `Glow`/`draw_glow`, `Caps::post_tier`, `Renderer::set_post` (a default: no `GAME_API_VERSION` bump) | 9 unit tests in `post.rs` (tonemap references, the neutral LUT within one step, the default stack within half a step), `post_tiers_follow_the_hardware`, `crates/core/tests/post.rs` |
| PC/Web: `Rgba16Float` scene + HDR twins, dual-filter bloom, composite (exposure, tonemap, LUT, vignette, grain, the upscale), presets' `post` level, `PostView`/`TRINO_POST`, precompile jobs, `TRINO_FRAME post_frames=` | `crates/platform-pc/tests/post.rs` (11 tests: off = the old frame byte for byte, the shader within 2/255 of the CPU per tonemap on both T&L paths, HDR highlights kept, MSAA + render scale + AO + shadow map, golden `post_native`); every existing golden unchanged; `a_full_warm_up_leaves_nothing_to_compile_in_frames` with post; Chromium WebGL2 and WebGPU self-tests |
| Consoles: `[luts.*]`, `grading` on models/sprites in the N64/3DS bakes, the PC bake's graded twin for the console profiles, `bake_grading` scenes, `Glow` (TSCN v6, codegen, `draw_nodes`, entities) | the `post` self-test step in ares (with and without the Pak) and Azahar (New and old 3DS); `the_post_step_grades_and_glows_on_every_profile_and_catches_its_breakages` (3 mutations); `the_reference_scene_grades_alike_on_the_pc_and_the_consoles` (unlit within 14/255); N64 hot symbol 16 216 bytes and perf gates unchanged |
| Daltonization (`access::color::correction`, `AccessSettings::cvd_filter`, `PcRenderer::apply_access`) | `daltonization_keeps_grays_and_pulls_confused_pairs_apart`, `the_correction_filter_matches_its_cpu_reference_per_mode` (goldens `cvd_filter_*`) |
| Authoring and tools: `environment.post`, `glow`, `lut neutral\|inspect`, `post check`, `scene shot --post`, `scene export --bake-grading`; editor Inspector, Glow, View › Post-processing view, Daltonize preview, `TRINO_EDITOR_POST` | `post_cli.rs` (4), `codegen_and_tscn_carry_post_and_glows`, `post_and_glow_are_optional_defaulted_and_round_trip`, `post_section_view_modes_glow_and_the_correction_preview` |
| Cost per preset (castle64 hub, 4× MSAA + SSAO, AMD Renoir iGPU, paired blocks) | 1080p: +1.7 ms (Off level: tonemap + LUT only), +2.3–2.5 Low, +3.0 Medium, +2.9–4.0 High; 4K: +9–14 ms (`post_bench`) |

Deviations (ADR 0033): scenes stay v7 (optional fields); no 3DS TexEnv tint (the bake grades fog
and light colors); LUT size is the asset's, presets change bloom only; the PC's console profiles
don't show graded sprite previews; no chromatic aberration.

Follow-ups: measure on a discrete GPU and a phone; a half-float MSAA target is most of the cost on
an iGPU (an option to resolve MSAA to 8-bit and tonemap a separate HDR highlight buffer); graded
`.3ds.sprite` previews; TSCN could carry `post` at its next bump.

## Done — stereoscopic 3D on the 3DS top screen: per-eye replay, floating HUD and UI, the Auto policy, previews on the PC and in the editor (2026-10-24, branch `feat/63-stereo`, GitHub #63, ADR 0032)

| Item | Evidence |
|---|---|
| `trino_core::stereo` (`no_std`): `StereoSettings`/`StereoPolicy`, `Eye`, `LayerDepth`, `StereoFrame::resolve`, `StereoGovernor`, `StereoStats`, `StereoCmd` + `replay`; `TnlContext::with_eye` (off-axis: zero parallax at the convergence, no vertical parallax, a zero shift is the mono context); `Renderer::set_stereo`/`stereo_eye`/`set_layer_depth`/`read_eye_pixel` and `Caps::stereo` as defaults (no `GAME_API_VERSION` bump) | 11 unit tests in `stereo.rs`, `crates/core/tests/stereo.rs` (4), `provided_renderer_methods_are_harmless_defaults` |
| 3DS: record the top screen, replay per eye; right-eye target, `gfxSet3D`, the slider, screen 2 read-back; the 2DS family has no stereo (`TRINO_HW … stereo=`) | the `stereo` self-test step in Azahar as a New 3DS and an old one (both eyes read back; its squares on the PICA200's per-eye path: `gpu_draws=4`); `a_2ds_has_no_stereo_screen`; every 3DS golden unchanged |
| The Auto policy and per-eye cost | `the_governor_drops_after_three_slow_frames_and_retries`; Azahar with "Simulate 3DS GPU timings", every castle64 level at 60 fps in stereo, CPU per frame mono → stereo: hub 3.10 → 5.70 ms, green-hills 2.61 → 4.71, lava-land 2.77 → 5.01, sky-tower 2.55 → 4.58, throne 3.67 → 6.68 (`TRINO_FRAME:<level>-stereo`, New 3DS; Azahar times the old 3DS's CPU the same) |
| PC 3DS profile: the same replay, eye textures, `StereoView` previews (anaglyph, side by side, left, right, flip), `TRINO_STEREO`, warmed composites | `crates/platform-pc/tests/stereo.rs` (4 tests; goldens `stereo_left`, `stereo_right`, `stereo_anaglyph`; the slider down is the mono frame byte for byte), `the_stereo_step_reads_both_eyes_on_the_3ds_profile` (4 mutations fail it) |
| Scenes `environment.stereo` (codegen `STEREO`, no TSCN), UI `depth` (TUIL v3), `scene budget --stereo`, `ui shot --stereo`, `TRINO_FRAME stereo=` | `stereo_is_optional_defaulted_and_round_trips`, `codegen_exports_the_scene_stereo`, `node_depths_round_trip_through_ron_tuil_and_rust`, `tuil_v3_carries_depths_and_v2_still_loads`, `the_stereo_budget_is_two_eyes_of_the_3ds_frame`, `ui_shot_previews_node_depths_in_stereo`, `the_3ds_profile_reports_its_stereo_frames` |
| castle64 and Solid Eleven opt in (convergence on the player / the ball, HUD 6 px out) | their goldens unchanged; the football template's 3DS self-test times `match-stereo` |
| Editor: Game view stereo preview + 3D slider (3DS) with a stereo HUD line, Inspector › Stereo 3D, the Scene view's convergence plane, `TRINO_EDITOR_STEREO`, `TRINO_EDITOR_SCENE_EYE` | `stereo_section_game_view_preview_and_convergence_plane`, the layout audit at 960×600 and 1600×940 |

Deviations: scenes stay v7 (an optional field, not the issue's "v4"); `LayerDepth` is a
renderer state (`set_layer_depth`), not a parameter of every 2D call; the Auto policy
drops to mono but doesn't reduce the separation (a smaller separation costs the same).

Follow-ups: measure a stereo frame on a real New 3DS and an old 3DS (Azahar doesn't
time the clock); TSCN could carry `stereo` at its next version bump.

## Done — shader precompilation and the CPU thread budget (2026-10-24, branch `feat/101-shader-precompile`, GitHub #101, ADR 0031)

| Item | Evidence |
|---|---|
| PC/Web warm-up of every lazily built pass (`Renderer::precompile`, background workers or one pass a frame on the Web; frames wait only for a pass in flight) | `crates/platform-pc/tests/precompile.rs`: 0 pipelines in frames after `EVERYTHING` while MSAA, SSAO, the shadow map, CVD views and the render scale toggle; same pixels |
| Persistent Vulkan pipeline cache in the player's save folder | `the_pipeline_cache_round_trips_through_its_file`; heavy-shader bench: 1 110 → 14 ms on the next launch |
| Thread budget `auto` = all CPUs − 1 (≥ 1): `--threads`, `TRINO_THREADS`, `trino.toml [threads]`, the package marker | `trino_core::threads`, `xtask::threads`, `project.rs` tests |
| Parallel bakes, bundle decoding, RSP overlay and picasso assembly | `parallel_bake.rs` (byte-identical on 1/2/8 threads) |
| Consoles: nothing compiles at run time (documented, `shader precompile` self-test step answers 0 passes) | ares / Azahar self-test |

Follow-ups: `VK_EXT_graphics_pipeline_library` once wgpu exposes it; a measured
`precompile` on DX12/Metal (their own driver caches); a `TRINO_FRAME` gate on `pipes=0`
for the shipped games' smoke runs.

## Done — a unified profiler: one trace format from PC, ares, Azahar and the Web, Perfetto JSON, Tracy on the PC, the editor's Profiler (2026-10-24, branch `feat/62-unified-profiler`, GitHub #62, ADR 0030)

| Item | Evidence |
|---|---|
| `trino_core::trace` (`no_std`): `zone!`, `counter`, `frame_mark`, tracks, the ring (wraparound counted), `TTRC` packets, `TRINO_TRACE:` lines with sequence and check; compiled out without `trino-core/trace` (zero-sized `Zone`, no `Drop`); `Platform::trace_platform` (a default) | 13 unit tests in `trace.rs` (both feature states; CI lint runs the global ring's), `platform_defaults_report_no_services`, `the_trace_names_the_pc_whatever_profile_it_simulates` |
| Zones at every renderer's stage sites (N64, 3DS, wgpu) and the hosts' loops; counters per frame; the PC's GPU passes from timestamp queries | `a_traced_pc_frame_records_cpu_and_gpu_zones` (CPU + GPU on RADV), `passes_nest_in_their_frame_and_queued_frames_never_overlap`; real runs: ares (11 sessions, 1 707 events), Azahar (6 sessions, 20 185 events), the PC (240 frames, 10 560 events, cpu + gpu tracks), the N64 play loop (60 s, 1 740 frames) |
| The `trace` self-test step (nested zones around real work, a counter, frame marks, every line read back, a ring overflowing) | `the_trace_step_lines_collect_on_the_host` (a depth mutation in the encoder fails it); `TRINO_STEP:trace` + the `selftest` session decoded by `test n64`, `test 3ds` and `test web` (Chromium WebGL2/WebGPU, Firefox) |
| `trino-trace` and `cargo xtask trace collect\|report\|diff [--json]`; `test n64\|3ds\|web` write `target/traces/`; `--trace` on `run pc`, `build\|run\|test n64\|3ds\|web` | `trace_cli.rs` (5 tests, the golden Perfetto JSON of an ares log), `end_to_end.rs`, `trino-trace`'s unit tests |
| Tracy (`tracy` feature: spans, plots, frames, a GPU context) | `cargo clippy -p trino-app-pc --features tracy` in CI; captured with `tracy-capture` 0.14.1 from a 600-frame run (zones `game`, `render`, `end`, `present`, `encode`, `draw`, …, see the PR) |
| Web: the lines on the console, `performance.measure` per zone | wasm32 clippy with `trino-core/trace`; the browsers' `selftest` sessions |
| N64 hot-symbol guard (`tessellate_joints::<false, false>` ≤ 16 KB, no recorder without `--trace`) | `hot_symbols_fit_the_icache_and_zones_compile_out`; every `build n64` |
| Editor: the Profiler tab (timeline, frame flame, zones, diff, live reload), the measured N64 line in the Inspector | `profiler_tab_reads_compares_and_follows_traces`, the layout audit at 960×600 and 1600×940, 7 unit tests in `crates/editor/src/profiler.rs` |

Release builds unchanged: the 143 functions of the N64 renderer and `render3d` have the same
sizes as on `main`, `tessellate_joints::<false, false>` is 16 216 B on both, and the scene
table over the same 8 `TRINO_N64_TEXT_PAD` layouts (frame_us, mean (min–max), main → branch):
hub 12 201 (11 948–12 502) → 12 275 (11 950–12 998); green-hills 7 337 → 7 410;
lava-land 7 880 → 8 023; sky-tower 7 103 → 7 133; throne 18 244 → 18 070; micro-river
1 788 → 1 790; showcase-river 25 242 (24 866–25 854) → 25 878 (25 075–26 389): every range
overlaps (layout, the self-test's new step); no ceiling or golden moved.

Deviations (ADR 0030): the self-test ROM is not instrumented by default (the issue asked
for it): its perf scenes are the gate, so the zones go in a separate `--trace` ROM, and
every default boot checks the format through the `trace` step instead. Hardware traces are
`trace collect` on a saved terminal log, not verified on a console yet. The "estimated vs
measured" link is in the Inspector's platform budget, not the painted Game view HUD.
Zones are main-thread only (another thread's event is dropped and counted). Game zones
record nothing under hot reload (the dylib's own core).

## Done — shipping games: achievements, stats, presence and cloud on every target; PC packages, Steam, crash reports, the 3DS `.cia` (2026-10-23, branch `feat/61-shipping-pc`, GitHub #61, ADR 0029)

| Item | Evidence |
|---|---|
| `trino_core::services` (`no_std`): `AchievementId`/`StatId`, the `TACH` table (`services/achievements` from `assets/achievements.ron`, baked on every target), `AchievementState` (+ `pack`: 3 + ⌈n/8⌉ + 4 × stats bytes), `HostedServices`; `Platform::unlock`, `set_stat`, `achievements`, `restore_achievements`, `set_presence`, `cloud_sync_hint`, … as defaults (no `GAME_API_VERSION` bump) | `round_trip`, `refuses_broken_blobs`, `pack_round_trips_within_the_eeprom_budget`, `unlock_stats_thresholds_and_toasts`, `restore_merges_and_shows_no_popup`, `presence_keeps_arguments_as_text` |
| Every backend: PC `<save>.achievements` (by API name), Web `localStorage`, N64 and 3DS for the session (the game's save holds the packed state) | `services_text_round_trip_and_platform_defaults`; the `services` self-test step on PC, ares, Azahar, Chromium (WebGL2, WebGPU) and Firefox: the packed state through the real EEPROM / SD save |
| The overlay: `AchievementToast`, `AchievementList` (2D calls only); castle64 unlocks on coins, stars and stomps, Y opens the list | `toast_queues_slides_and_expires`, `list_rows_fit_and_focus_moves`, `a_coin_unlocks_an_achievement_and_y_opens_the_list`, goldens `services_{list,toast}_{n64,3ds,pc}.png`; the step's pixel probes (a mutation that drops the rows fails it) |
| `cargo xtask services check\|lock\|list\|export steam` (`--json`): ids, stats, icons, strings in every language, the shipped bit order; Steam's CSV, localization VDF, rich presence, Steam Input manifest, 64 px icons | `services_cli.rs` (4 tests, a fixture with one problem of each kind), `check_reports_each_problem`, `exports_every_language_steam_knows` |
| Steam backend (`trino-runner-pc` feature `steam`): `StoreSync` over `StoreApi` (merge both ways, forward, `StoreStats` pacing, overlay flag, Steam Input, labels); `steamworks` glue | `start_merges_both_ways_without_popups`, `pump_forwards_unlocks_stats_presence_reset_and_overlay`, `a_store_pad_folds_into_the_frame` (mock); compiled in CI (`--features steam`); a package with `--steam` starts without a client in CI |
| `cargo xtask package pc` (fat LTO, the version stamped, assets baked in, packaged mode in the runner: the user data folder): AppImage + zip (Linux), zip with the `.exe`'s icon and version info (Windows), `.app` + `.dmg` (macOS); SteamPipe and butler layouts; signing hooks | `package_cli.rs` (the E2E runs in CI's `package` job on all three OSes: smoke run outside the repo, its frame, a deliberate crash's report; Windows reads the version back), `res_holds_icons_group_and_version`, `round_trips_names_modes_and_bytes`, `icns_lists_png_entries_with_big_endian_lengths`, `marker_round_trips_and_defaults`, `user_data_dirs_per_os` |
| `trino_core::build_info!()`; the starter's About screen | `stamps_the_calling_crate`, `ui_about_*` goldens |
| Crash reports: panic hook (identity, OS, GPU, backtrace, the last 200 log lines), consent, upload | `a_panic_writes_a_report_with_the_log` (a child process), `uploads_to_a_local_collector`, `consent_round_trips_and_gates_the_upload`; the starter's crash question (`ui_crash_*` goldens, `the_crash_question_comes_first_and_answers`) |
| `cargo xtask deck check` (controller, glyphs, Steam Input, text ≥ 9 px at 1280 × 800, profile, defaults, launcher, suspend) | `deck_check_passes_on_castle64` |
| `cargo xtask package 3ds --cia` (+ the `.cxi`): bannertool, makerom, ctrtool pinned | the CI `n3ds` job builds it; `n3ds-emulator` boots the `.cxi` through `test 3ds` (`TRINO_3DS_APP`): the whole self-test and the 3DS goldens pass on the installable title (checked locally too) |
| `trino.toml` `[pc]` packaging keys, `[steam]`, `[itch]`, `[3ds]` cia keys; `cargo xtask package config [set]` | `shipping_keys_parse_with_defaults_and_checks`, `set_keeps_comments_and_reads_back`, `set_refuses_what_package_would` |
| Editor: the Project tab (Achievements: the table, fields, stats, presence, checks, lock, Steam export, the overlay preview with a test unlock; Packaging: `trino.toml` keys, Package and Deck check) | `project_tab_edits_achievements_and_packaging_as_text`, `edits_respect_the_lock_and_round_trip`, the layout audit at 960×600 and 1600×940 |

Deviations (ADR 0029): the issue's `[pc.package]` table would collide with `[pc]
package` (the crate's name), so the packaging keys are in `[pc]`; consoles keep
achievements in the game's save (a reserved EEPROM region would move the save layout);
the editor's two pages are one **Project** tab (the dock's bars have no room for two
more); the "test-unlock in Play mode" is a test unlock in the tab's overlay preview (Play
runs the game in its own process); Steam is verified against a mock in CI, and by hand
against app 480 only where a Steam client runs (not on the machine that built this);
macOS and Windows packages are built and run by CI only; no minidumps (follow-up), no
input-replay tail (#67 doesn't exist yet), no Flatpak.

## Done — accessibility on every target: color vision through palettes, captions, text scale and high contrast, motion and flash guards (2026-10-19, branch `feat/60-accessibility`, GitHub #60, ADR 0027)

| Item | Evidence |
|---|---|
| `trino_core::access` (`no_std`, zero deps): `AccessSettings` (+ `pack`/`unpack`, text), `HostedAccess`, `Platform::access`/`set_access` (defaults, no `GAME_API_VERSION` bump); PC `<save>.access` + `TRINO_ACCESS`, Web `localStorage` + `?access`, consoles for the session | `pack_round_trips_every_mode_and_refuses_blank_bytes`, `accessibility_settings_through_the_platform_and_the_file`, `access_settings_load_and_persist`, `platform_defaults_report_no_services`; the `accessibility` step's round trip on ares, Azahar and the browsers |
| Color-vision math (Machado 2009, sRGB tables, WCAG contrast, CIE76 ΔE) | `simulation_matches_the_reference_values` (an independent float64 implementation, ±1) and three more |
| Semantic palettes (`assets/palettes.ron`), icons (`cvd_icon` on sprites and UI nodes, TUIL v2), the high-contrast theme file, all in the `access/data` (`TACC`) blob on every target | `tacc_round_trips_and_answers_per_mode`, `damaged_tacc_blobs_are_refused`, `palettes_and_the_theme_bake_on_every_target_and_read_back`, `tuil_v2_carries_cvd_icons_and_v1_still_loads`, `cvd_icons_reach_the_bake_and_the_export` |
| The palette swap: the same draw with the mode's palette, every target | `palette_swap_and_simulation_match_their_goldens` (`access_palettes.png`, `access_cvd_deuteranopia.png`); the step's palette probe on ares and Azahar |
| Captions: manifest fields, the queue, `Captions::wrap` forwarding every `Audio` call, the box (3DS touch screen optional) | `the_caption_wrapper_forwards_every_call_and_captions_what_plays`, `captions_follow_the_mode_priority_and_time`, `captions_draw_a_readable_box_where_the_style_puts_it`; the step's caption box read back (on the touch screen on Azahar) |
| UI text scale (whole glyph pixels), high contrast, icons; every existing golden unchanged | `the_ui_scales_text_in_whole_pixels_and_keeps_the_default_draws`, `high_contrast_and_color_vision_icons_change_only_the_look`, the UI goldens |
| Motion, flashes, held input: `CameraFx`, `ScreenFlash`, `FlashMonitor` (strict-mode warning), `HoldToggle` | `the_flash_guard_holds_a_synthetic_strobe_to_three_a_second`, `strict_mode_finds_a_raw_strobe`, `camera_effects_damp_under_reduced_motion_and_fade_out`, `hold_to_toggle_latches_a_held_action` |
| High-contrast outlines on 3D objects: `Outline`, `draw_outlined` (a second, unlit draw just behind; no backend code); castle64's player and boars, Solid Eleven's ball | `an_outline_is_a_larger_unlit_copy_behind_the_object`, `the_copy_lies_behind_what_it_copies_and_rings_it_by_the_pixels`; the `accessibility` step's outline probe on the PC profiles, ares, Azahar and the browsers |
| Solid Eleven's texts checked against their boxes: the menu crawler finds each text's box (the innermost panel, button or row drawn before it) and fails on ink outside it, in every language, at four sizes and at 100 % and 200 % text, for every club; the overflows it found fixed (the Portuguese club buttons, the longest club names on the title and quick match cards, the Controls chips at 1080p); the pause menu takes the player's text scale | `every_menu_state_draws_cleanly_in_every_language_and_size` (three mutations fail it: a narrower button, a pause menu without the settings, two lines of a name on each other); `solid_eleven_menus_fit_their_boxes` (evidence) |
| `cargo xtask access check\|shot` (`--json`); every screen at 200 % (overflow, safe area, budgets) | `access_cli.rs` (4 tests, a fixture with one problem of each kind) |
| The PC simulation view (`set_cvd_view`, `TRINO_CVD`), both screens, WebGL2 | `the_simulation_view_matches_the_cpu_simulation`, `webgl2_shaders_translate_to_glsl_es_300` |
| Editor: the Accessibility tab (simulation in every view, palettes, checklist), View › Accessibility simulation, `TRINO_EDITOR_ACCESS`, the UI tab's preview at the simulated settings | `accessibility_tab_palettes_simulation_and_checklist`, the layout audit at 960×600 and 1600×940 |
| Adopters: castle64's doors and captions, Solid Eleven's kits for every color vision and its captions, the starter Accessibility screen; the starter screens and Solid Eleven's pause menu grow with their text | `kits_stay_apart_for_every_color_vision`, `the_accessibility_screen_sets_the_platforms_settings`, `access_check_passes_on_the_projects_the_repo_ships` |

Deviations (ADR 0027): the correction filter on the PC/Web stays with #64 (the view is a
simulation for review); text scale for a game's own `draw_text` is a follow-up (Solid
Eleven's hand-drawn menus are checked against their boxes at 100 % and 200 % but don't
grow: 57 % of their texts have no room for 125 %); the semantic colors are edited in the Accessibility tab,
not the Inspector; text scale is whole glyph pixels where the UI scales by whole pixels
(100 % or 200 % on the consoles).

## Done — localization: string tables, per-language glyph subsets, plurals and locale formats (2026-10-19, branch `feat/59-localization`, GitHub #59, ADR 0026)

| Item | Evidence |
|---|---|
| `trino_core::i18n` (`no_std`, no allocation): `Localizer` (fallback chain, `tr`, `tr_fmt`, `plural`, `pick`, `best_match`, `font`, `group`), `StrKey`/`LangId`/`LangTag`, CLDR plural rules, `Locale` defaults by tag, integer-only formatting (numbers, money, dates); `Platform::system_language` and `UiStrings::font` as defaults (no `GAME_API_VERSION` bump) | `crates/core/tests/i18n.rs` (11 tests, pt-BR/en-US/es-ES fixtures), `a_languages_font_remap_reaches_layout_and_draw` |
| `TSTR` v2 (locale, plural records, font remaps, group); v1 still parses | `tstr_v2_round_trips_its_locale_fonts_and_group`, `tstr_v1_still_parses` |
| `assets/i18n/<lang>.ron` with `Plural`/`Format` entries, `plural`, `locale` (bare optional fields), `[i18n]` in the manifest, `i18n/languages`, pseudo-locales on PC/Web only | `crates/scene/src/i18n.rs` (7 tests), `crates/asset-pipeline/tests/i18n_bake.rs` (4 tests) |
| Glyph subsetting: `chars = "auto"`, `per_language` atlases (in `i18n-<lang>` groups with `groups = true`), overrides per platform, the TMEM report | `auto_fonts_bake_exactly_the_glyphs_the_languages_use`, `each_languages_table_names_its_atlas_and_group`, `the_font_report_sees_every_atlas_and_its_tmem`, `a_languages_atlas_loads_and_unloads_with_its_group` (the PC loader; the consoles' group loading is #56's `asset groups` step); the engine's `fonts/i18n`: three 2 KB N64 I4 atlases (41–49 glyphs), half of TMEM each |
| `cargo xtask i18n check\|pseudo\|export\|import\|stats\|fonts\|list --json` (missing/extra/unused keys, placeholders, plural forms, missing glyphs per target, UI overflow per language and target, TMEM) | `xtask/tests/i18n_cli.rs` (5 tests, one fixture with every kind of problem) |
| System language: PC (`sys-locale`, `TRINO_LANG`), Web (`navigator.language`, `?lang=`), 3DS (`CFGU_GetSystemLanguage` through the shim, `TRINO_LANG` boot line); none on the N64 | `the_override_wins_then_the_os_locale`, `the_query_wins_then_the_browser`, `every_cfg_language_maps_to_its_tag`; the `i18n` step's `pick` on every target |
| Self-test step `i18n` on PC, ares, Azahar and the browsers: every language loaded, keys, fallback, plurals, prices (`$1,200.00`, `R$ 1.200,00`, `1200,00 €`), the per-language atlas, pixels where the price ends; fails when the fallback or the drawn text is broken (checked by mutation) | `engine_checks_pass_on_pc`, `engine_checks_pass_on_the_pc_3ds_profile`, `engine_checks_pass_on_the_simulated_expanded_tiers`; `TRINO_STEP:i18n` in ares and Azahar |
| Editor: Localization tab (keys × languages, fallback and missing cells, add key/language, pseudo-locale, CSV, issues, glyph coverage and N64 TMEM per font), preview language shared with the UI tab and Play | `localization_tab_edits_the_tables_and_follows_their_files`, the layout audit at 960×600 and 1600×940 |
| Solid Eleven: 187 strings (the ad hoc `P1: CASA`, `PORTUGUÊS` and `N MIN` among them) in `assets/i18n/{en-US,pt-BR}.ron`, read as static code (`strings_gen.rs`); fonts `chars = "auto"` | `every_string_fits_the_font`, `the_tables_say_what_the_code_said`, the fresh-export test; 78/78 menu, match and pause screenshots (N64, 3DS and PC looks, English and Portuguese) byte-identical to `main` |

Deviations (ADR 0026): locale rules live in each language's file (with defaults by tag),
not in the manifest; `Format("…")` is a marker (any string formats); Plan & Party is
not in this repository; the editor and `i18n import` drop a table's comments; the
editor's preview language reaches the UI tab and Play (`TRINO_LANG`), not Play here or
the Scene and Game views (they draw scenes, which have no text); per-language groups are
loaded at run time by the PC test, and on the consoles through #56's generic group
loader (the engine's own `fonts/i18n` stays in boot).

## Done — shadows per tier: blobs on the N64, planar on the 3DS, a shadow map on the PC and the Web (2026-10-18, branch `feat/57-shadows`, GitHub #57, ADR 0025)

| Item | Evidence |
|---|---|
| `trino_core::shadow` (`no_std`, zero deps): `ShadowTier`, `ShadowCast` on `ModelParams` (`None`/`Blob`/`Mesh`/`Auto`), `ShadowSettings`, `ShadowPlane` receivers, the planar matrix, blob building and cutting, the map fit; `Caps::shadow_tier`, `max_planar_shadows`, `depth_step`; two `Renderer` defaults, no `GAME_API_VERSION` bump | the core unit tests in `shadow.rs` and `caps.rs`, `provided_renderer_methods_are_harmless_defaults` |
| Depth-safe placement: 4 steps of the target's own depth buffer (the RDP's 18-bit compressed z on the N64), no hand-tuned lifts | `the_blob_offset_beats_every_targets_depth_precision`, `rdp_steps_follow_the_compressed_format`, `blobs_show_at_every_distance_on_a_large_floor`; ares's `shadows golden frame` (`shadows_far.png`, 4–120 m on one floor) |
| N64: blobs after the opaque batch (`trino_3d_shadow` + `trino_tri_tex`), two projected `Mesh` casters a frame; 111 µs a blob (`N64_COST::us_per_blob`) | the `shadows` and `shadow cost` steps on ares at both RAM tiers (103–113 µs; 22 blobs ≈ 14.7 ms, the step fails past 33.3 ms) |
| 3DS: the mesh flattened by the GPU T&L, drawn once per pixel through the stencil (`trino_3d_material` bits 9–13, `trino_shadow_blob`) | the `shadows` step on Azahar (old and New 3DS), `planar_shadows_draw_once_per_pixel_on_the_3ds_and_twice_on_the_n64` |
| PC and Web: a `Depth32Float` map over the first `distance` meters, a fullscreen composite with normal offset, bias and PCF; size and taps from the quality preset, `Off` keeps planar; MSAA, render scale and WebGL2's depth sampler | `each_tier_matches_its_golden` (`shadows_native/n3ds/n64.png`), `the_map_shadows_with_msaa_and_a_render_scale`, `the_quality_preset_caps_the_native_tier`, the browsers' castle64 golden (`tests/golden/web/castle64_hub.png`, re-blessed: the map's shadow) in Chromium (WebGPU, WebGL2), Firefox and WebKit |
| `ShadowView` game/off/debug, `TRINO_SHADOWS` | `shadows_are_cleared_at_begin_frame_and_follow_the_view`, `views_parse_and_resolve` |
| Scenes v7 (`environment.shadows`, the entity `shadow` component), prefabs v5, TSCN v5, codegen `SHADOWS`/`RECEIVERS`; migrations from v6 / v4 | `shadows_are_optional_defaulted_and_round_trip`, `v6_scenes_load_as_v7_without_shadows`, `shadows_reach_the_tscn_and_the_generated_code`, `baked_scene_blob_reads_every_field` |
| Budget per tier (`FrameBudget::shadows`, the blobs' N64 time), `scene budget` text and `--json` | `shadow_casters_are_counted_per_tier_like_the_renderer` (against the PC renderer's counters on the N64 profile) |
| Editor: Inspector › Shadows, the Shadow component, each platform's tier in the Game view, the Scene view's as tier / off / debug (receivers and casters outlined), `TRINO_EDITOR_SHADOWS`, `TRINO_EDITOR_INSPECT=shadows` | `shadows_panel_components_tiers_and_view_modes`, `platform_lines_list_each_tiers_shadows`, the layout audit at 960×600 and 1600×940 |
| castle64 and Solid Eleven on engine shadows; the `c64_shadow` disc, `player_shadow.glb` and `blob.glb` gone | `the_match_matches_its_goldens_on_every_look`, `the_match_frame_cost_is_pinned`, `castle64_tnl_work_matches_the_baseline`; ares `castle64_hub.png`, the football template's `match.png` |

Deviations (ADR 0025): receivers are horizontal box tops in the editor; no cascades (since
done, ADR 0135);
the N64 projects at most two shapes a frame (the rest cast nothing); Phases 4 (an RSP
shadow command) and 5 (baked static shadows) were evaluated and left as follow-ups.

## Done — a declarative UI system for every target (2026-10-18, branch `feat/58-ui-system`, GitHub #58, ADR 0024)

| Item | Evidence |
|---|---|
| `trino_core::ui` (`no_std`, no allocation): containers and leaves, virtual units, whole-pixel scaling, the interface scale, safe areas and `bleed`, the 3DS bottom screen, `visible_on`/`visible_if`, lazy layout; two `Renderer` defaults (`safe_area`, `ui_stats`), no `GAME_API_VERSION` bump | `crates/core/tests/ui.rs` (35 tests), `provided_renderer_methods_are_harmless_defaults` |
| Focus by the D-pad, the sticks and the C buttons with overrides and wrap; A/B, Enter/Escape; mouse hover and click; touch taps; toggles, sliders, lists, scroll; `Ui::unreachable` | the same file's input tests; the `ui layout` self-test step (pad, A, a tap on the touch screen) |
| `ui/*.ui.ron` (unknown fields are errors) → `TUIL` blobs `ui/<name>` and `assets/i18n/*.ron` → `TSTR` blobs on every target; `ScreenBlob`/`StringsBlob` follow live edits; static Rust export | `crates/scene/tests/ui.rs` (12 tests), `crates/asset-pipeline/tests/ui_bake.rs` (2 tests), `baked_blobs_are_parsed_once_and_again_when_the_platform_swaps_them` |
| `cargo xtask ui check\|shot\|export\|list --json`, one fixture per problem | `xtask/tests/ui_cli.rs` (6 tests), `xtask/tests/ui_fixtures/` |
| `Caps::max_ui_nodes`/`max_ui_draws` (N64 128/384 since #95, 3DS 128/2048, PC and Web 512/16384), strict mode | `crates/platform-pc/tests/ui.rs` (3 tests), the audit's budget errors |
| Web safe areas (CSS `env(safe-area-inset-*)` past the letterbox); the PC's `DisplaySettings::ui_scale` as the interface scale | `window_insets_become_picture_insets_past_the_letterbox`, `the_display_ui_scale_is_the_interface_scale` |
| Starter `title`, `pause`, `options` and `controls` screens in every new project, the template game's menus (music and effects volumes, the Graphics page, key rebinding) | `ui_goldens` (N64, 3DS and PC goldens; 1080p, 4K, 21:9), `standalone_project_builds_tests_and_runs`, `scaffolds_blank_and_demo_projects` |
| Editor: the UI tab (targets, hierarchy, inspector, focus order, languages, overflow, two-way file sync) | see TESTING.md › Editor |
| Solid Eleven's pause menu as a screen: three rows drawn (two before, the second asking for a substitution) | `the_pause_menu_draws_and_walks_its_three_rows`, the menu crawler |
| Self-test step `ui layout` on the PC profiles, ares, Azahar and the browsers | `the_ui_layout_step_passes_at_pc_resolutions`, `engine_checks_pass_on_pc`, `engine_checks_pass_on_the_pc_3ds_profile` |

Deviations (ADR 0024): no text entry, transitions or partial clipping yet; the templates
ship English only (their font is ASCII).

## Done — quality presets for the PC and the Web: auto-detect, dynamic resolution, frame pacing, a Graphics page (2026-10-18, branch `feat/55-quality-presets`, GitHub #55, ADR 0023)

| Item | Evidence |
|---|---|
| `QualitySettings`, Low/Medium/High/Ultra/Custom, `PresetTable`, `classify`, the console presets; five `Platform` defaults and `Renderer::lod_bias` (no `GAME_API_VERSION` bump) | `crates/core/src/quality.rs` (7 tests), `platform_defaults_report_no_services` |
| Render scale with bilinear upscale + CAS, the HUD at output resolution; High = the PC's old frame; Low and High goldens | `platform-pc/tests/quality.rs` (7 tests), `tests/golden/pc/quality_{low,high}.png` |
| Dynamic resolution (PI on log area; GPU timestamps or frame intervals; one allocation for its range, drawn in its corner) | `converges_on_the_target_and_never_oscillates_beyond_5_percent` (16.6 ms ±1 ms, scale ±5%), `dynamic_resolution_follows_the_frame_time_within_its_range`, `dynamic_resolution_steps_reuse_one_allocation_and_draw_what_a_fixed_scale_draws`; measured on an AMD Radeon iGPU at 1440p: GPU median 16.71 ms, frame median 17.28 ms at 0.59× (`quality_shots`) |
| Frame pacing and 1% lows (`TRINO_FRAME low1_us/low1_fps quality=…`) | `caps_hold_within_two_percent` (30/60/120 fps), `the_wait_learns_how_long_the_oss_sleeps_run` (a fake clock whose sleeps run up to 5× what they ask, as CI's macOS VM's do), `one_percent_lows_and_the_quality_note` |
| Auto-detect bench (≤ 12 frames per preset, 2 s budget) on the PC and, one rAF at a time, in the browser | `the_bench_picks_a_preset_within_three_seconds_and_restores_the_renderer`, `a_budget_spent_in_the_warm_up_still_times_low`; ~0.5 s on llvmpipe (Low), 648 ms on an AMD Radeon iGPU (Medium), 581 ms on an RX 7800 XT (Ultra); the browser's `quality bench` step (~0.5 s) |
| Start order (forced, saved `<save>.quality` / `localStorage`, Steam Deck → Medium @ 60, phones → Low, project default) | `the_start_follows_forced_saved_the_machine_then_the_project`, `the_steam_deck_is_recognized_by_steam_or_its_board`, `phones_and_tablets_are_mobile_and_desktops_are_not` |
| LOD bias and particle scale in the engine; the AO cap | `crates/core/tests/quality.rs` (3 tests), `the_preset_ao_caps_the_games` |
| `assets/quality.ron` + `[pc.quality]` → the `quality/presets` blob | `crates/asset-pipeline/src/quality.rs` (4 tests), `the_pc_section_takes_a_quality_table` |
| `cargo xtask quality show\|set\|reset\|check\|bench`, `run pc --quality` | `xtask/tests/quality_cli.rs` (3 tests), `bench_lines_parse`; CI smoke runs at every preset + `auto` + `quality bench --json` |
| Editor: Quality tab, the Game view's preset dropdown and dynres toggle, the budget HUD's quality line | `ui_tests::quality_tab_writes_the_presets_and_the_game_view_previews_them`, the layout audit |
| `trino_core::GraphicsOptions` (the options page), castle64 on Select | `crates/core/tests/options.rs` (4 tests), `select_opens_the_graphics_page_where_the_host_offers_presets` |
| Consoles stay fixed (Low; Medium on the New 3DS) | the `quality` self-test step on ares (both tiers) and Azahar (both models), `the_quality_step_reports_each_consoles_fixed_preset` |

Deviations (ADR 0023): `post` is a stored level only until #64 (`shadows` is read since #57); the
bench draws the engine's scene, not the game's; WebGL2 never gets MSAA; WebGPU hides the
adapter's name, so the Web reports `gpu=unknown` there.

## Done — asset groups, bundles, compression and a memory budget (2026-10-18, branch `feat/56-memory-loading`, GitHub #56, ADR 0022)

| Item | Evidence |
|---|---|
| Groups in the manifest (`groups = [...]`, `[groups.<name>]`, `boot` = every earlier build), `TBND` bundles per group and platform, deduplicated | `membership_and_defaults`, `bundles_round_trip_and_dedup`, `bundle.rs` round trip and corrupt-bundle tests |
| Compression: N64 `mkasset` levels 1–3 (+ `mksprite --compress`), LZ4 on the 3DS/PC/Web; `[groups.boot]` on the consoles (the 3DS packs `boot.tbnd`) | `a_compressed_boot_is_packed_on_the_3ds_and_compressed_in_place_on_the_n64`, `lz4.rs` tests; ares and Azahar boot castle64 and Solid Eleven compressed |
| `Platform::load_group`/`unload_group`/`group_state`/`group_blob`/`memory`, time-sliced (`Caps::load_budget_us`) on every backend; 3DS decoding on the worker core | `group.rs` (9 tests), `asset_groups_load_draw_and_unload_on_pc`; the `asset groups` self-test step in ares (both paks), Azahar (both models), three browsers |
| RAM plans per console tier (`[memory]`), strict mode, `TRINO_MEM`/`TRINO_HEAP` lines and the N64 heap watermark, `heap=` in `TRINO_FRAME` | `memory.rs` (4 tests), `strict_mode_stops_a_group_past_the_consoles_ram` |
| Arenas (`FrameArena`, `Arena`, `LevelArena`), the N64 loader's locators off the heap; load/unload soaks | `mem.rs` (4 tests); soaks of 1 000 (N64), 600 (3DS), 10 000 (PC) frames, heap back within 8 KB on the consoles |
| Scene v6: `requires`, cell groups, `CellGroups` streaming (BACKLOG P2 #11's base) | `crates/scene/tests/asset_groups.rs` (4 tests), `cell_groups_follow_the_view_and_linger`, `cells_stream_their_groups_on_pc` |
| `cargo xtask assets report\|check\|group` (`--json`) | `xtask/tests/assets_cli.rs` (3 tests) |
| Editor: group chips and drops in Assets, scene `Requires` with problems and budget, a cell's `Groups`, the Memory tab | `ui_tests::asset_groups_chips_requires_cells_and_memory`, the layout audit |

Sizes with boot compressed (N64 level 1, 3DS LZ4):

| | Before | After | |
|---|---|---|---|
| castle64 N64 ROM / DFS | 1 589 248 / 474 365 B | 1 441 792 / 326 296 B | −9.3% / −31.2% |
| castle64 3DS `.3dsx` / RomFS | 1 299 988 / 494 863 B | 1 141 400 / 342 837 B | −12.2% / −30.7% |
| Solid Eleven N64 ROM / DFS | 1 638 400 / 522 988 B | 1 523 712 / 411 759 B | −7.0% / −21.3% |
| Solid Eleven 3DS `.3dsx` / RomFS | 1 474 356 / 531 202 B | 1 343 416 / 411 921 B | −8.9% / −22.5% |

Boot RAM and the heap's peak are unchanged (castle64: 534 112 B of boot assets, peak
2 144 584 B with the Expansion Pak).

Deviations (ADR 0022): no zstd (LZ4 only off the N64); the PC and the Web keep `boot`
uncompressed; PC/Web decoding stays on the main thread; live reload of a grouped asset
waits for its group's next load; the Game view's budget overlay has no RAM line yet (the
Memory tab has the numbers).

## Done — audio pipeline: a codec per platform, streaming, buses and ducking (2026-10-18, branch `feat/53-audio-pipeline`, GitHub #53, ADR 0021)

| Item | Evidence |
|---|---|
| Codecs per platform from one master, `auto` + manifest overrides (`codec`, `quality`, `stream`, `sample_rate`, `bus`): N64 VADPCM (Trino's encoder) / Opus, 3DS DSP-ADPCM, PC/Web Vorbis, PCM16 everywhere | `audio_codecs` (SNR floors on four fixtures), `vadpcm_decodes_like_libdragon`, `lewton_matches_libvorbis`, `n64::audio_bakes_to_wav64_per_codec_with_whole_block_loops`, `n3ds::sounds_bake_to_t3au_with_the_manifests_codec` |
| Formats: `TSN2` (PC/Web, `TSND` migrates), `T3AU` (3DS), `wav64` written by the engine (N64), `TMIX` (the mix), Web `TPAK` v2 | `sound_blobs_round_trip_and_reject_damage`, `mixer_config_round_trips_and_rejects_damage`, `version_1_sounds_migrate_to_tsn2`, `written_wav64s_round_trip` |
| Streaming on every target, sample-exact loops; the 3DS refill thread on #54's second core (core 2 New, core 1 old) above the worker's jobs | `a_ten_minute_stream_plays_with_bounded_ram` (317 KB heap growth vs 115 MB), `streamed_vorbis_loops_without_a_gap`, Web `vorbis_decodes_like_the_pc_whole_and_in_stream_chunks`; Azahar `stream_core=` equal to `worker::core()` on both models; ares/Azahar/browsers: `TRINO_AUDIO: … underruns=0` |
| Buses, mutes, duck rules in the core (`BusMixer`), mixed by every backend; the project mix (`assets/audio.toml`); the player's volumes persisted (PC file, Web `localStorage`, 4-byte `BusSettings` for console saves) | `audio_buses.rs` (4 tests), `bus_volumes_persist_per_game`, `settings_pack_into_four_bytes`; the `audio codecs` self-test step on PC, ares, Azahar (New and Old 3DS) and four browser runs |
| Measured N64 cost: `N64_COST.audio_us` (504 µs/frame idle, +260 µs per 44.1 kHz VADPCM voice, ~4.6 ms Opus; 8 layouts) | `audio_estimates_match_the_measured_cases`; ares `TRINO_AUDIO_COST:` lines |
| `cargo xtask audio inspect\|report\|preview\|mix` (`--json`) | `xtask/tests/audio_cli.rs` (5 tests) |
| Editor: Assets › Audio inspector (per-platform codec/rate, SNR, memory, waveform + noise, preview player), Mixer tab, audio budget lines + HUD | `ui_tests::audio_inspector_and_mixer_write_the_text_files`, the layout audit, `editor/src/audio.rs` tests |

Sizes (castle64's 9 original sounds; Solid Eleven's 10):

| | Before (main) | After | |
|---|---|---|---|
| PC, castle64 | 1 355 740 B (f32) | 153 893 B (Vorbis) | −88.6% |
| PC, Solid Eleven | 2 288 904 B | 252 619 B | −89.0% |
| Web pack audio, castle64 / Solid Eleven | 677 924 / 1 144 512 B | 153 893 / 252 619 B | −77% / −78% |
| 3DS RomFS, castle64 / Solid Eleven | 677 924 / 1 144 512 B | 194 316 / 327 856 B | −71% each |
| 3DS linear memory at boot, castle64 / Solid Eleven | 677 816 / 1 144 392 B | ~96 478 / 62 588 B (+24 576 per playing stream) | −86% / −95% |
| N64 ROM audio, castle64 | 192 708 B (VADPCM, 7.6 dB on the theme) | 192 708 B (VADPCM, 30.8 dB) | same bytes, +23 dB |

Found and fixed on the way: 3DS audio never played in Azahar (ndsp had no DSP firmware;
the old `audio_checks` only checked a buffer was queued), and the N64 ignored `looped`.

Deviations (ADR 0021): Vorbis q6 measures 27–41 dB of waveform SNR on the fixtures (the
test floor is 26 dB at q6, 29.5 at q8); the Web plays Vorbis, not Opus; N64 Opus is
opt-in and only decodes on the console; mono only; `BusSettings` is 4 bytes, not 2; the
N64 castle64 ROM grows 1 376 256 → 1 507 328 B (libopus for the self-test's Opus track
and three self-test sounds).

## Done — console hardware tiers: the Expansion Pak and the New 3DS (2026-10-18, branch `feat/54-hw-tiers`, GitHub #54, ADR 0020)

| Item | Evidence |
|---|---|
| `HwTier { Base, Expanded }`; `Caps::N64_EXPANDED` (8 MB) and `Caps::N3DS_NEW` (2 cores, 804 MHz, crowds and particles ×2); `Caps` gains `ram_bytes`, `cpu_cores`, `cpu_mhz`, `hw_tier`, the two scales, `with_tier`/`base`; `Platform::hw_tier` (default `Base`, no API bump) | core unit tests (the tables, `with_tier` both ways, the scales); `platform_save` (the default is `Base`) |
| Detection at boot, logged first: N64 `get_memory_size()` (the Pak at 8 MB); 3DS `APT_CheckNew3DS` + `osSetSpeedupEnable`, opted out by `[3ds] speedup = false` / `--speedup off` (a RomFS `no_speedup`) | host tests of both `hw.rs` decoders; every ares and Azahar boot checks `TRINO_HW` against the switch (`hwtier::the_n64_line_must_match_the_expansion_pak`, `the_3ds_line_must_match_the_console_and_the_speedup`) |
| `trino_platform_3ds::worker`: one worker thread on core 2 (New 3DS) or core 1 at 30% (old 3DS), a 32-slot job ring, jobs inline when there is no worker | `worker` host tests; the app's `worker` step (8 jobs checked against the main thread): core 2 in 6.0 ms, core 1 in 19.9 ms (Azahar) |
| Content keys `n64_expanded` / `n3ds_new` in scenes (v5), prefabs (v4), particles (v3), LOD starts and manifest `platforms`, falling back to their console; tier twins in the console index (`<id>.x.blob`, a 4th `base`/`expanded` column), loaded by `asset::loads_on` | `platform_variants::tier_variants_round_trip_migrate_and_fall_back_to_their_console`, `lod_chain::a_tier_starts_a_level_at_its_own_distance_or_its_consoles`, `asset-pipeline/tests/tiers.rs`, `tier` and `asset` unit tests; every existing ROM and app bakes byte-identical blobs |
| Self-test `hw tier` step: the probe scene's card, the tier sparks' cap and a tier-only model must all be the booted tier's | ares with and without the Pak, Azahar as a New and an old 3DS (CI boots all four); the PC suite on `n64x` / `3dsnew` (`engine_checks_pass_on_the_simulated_expanded_tiers`) |
| PC `TRINO_SIM=n64x` / `3dsnew`: the console's look with the tier's `Caps` and `hw_tier` | `sim::tier_values_give_their_consoles_look_and_their_own_caps`, `hw_tier_follows_the_simulated_caps`, the runner's `tier_from_env` |
| xtask: `test n64 --expansion-pak` and `test 3ds --new3ds` (`on`, `off`, `both`), `--speedup on` / `off`; `scene budget` and `export --platform n64_expanded` / `n3ds_new` (RAM, cores, scales); `particles check` and `inspect` per tier | `cli::hardware_tier_flags_go_with_their_console`, `scene_budget_cli_estimates_the_hardware_tiers`, `scene_export_applies_the_tier_variants_over_the_consoles`, `particles_cli` |
| Editor: **+Pak** and **New** in the Game view (`TRINO_EDITOR_GAME=n64x` / `3dsnew`), a base-vs-expanded HUD with the RAM and hardware lines, the shown console's platform line on its tier; tier columns in Inspector › Platforms, LOD and particle caps (shown under a Tiers switch, starting from their console) | `ui_tests::new_3ds_tier_variant_reaches_the_game_view_the_file_and_the_budget`, the layout audit at 960×600 and 1600×940 with the tier columns and views, 4 widget tests, `budget::tier_tables_put_a_consoles_two_tiers_side_by_side`, `budget::platform_lines_follow_the_game_views_tier` |
| PC strict mode: the loaded models against the tier's `ram_bytes` | `render_e2e::n64_look_and_strict_mode_budgets` (5 MB of models panic on the N64, pass with the Pak) |

Measured (ADR 0020 §7):
- N64, castle64 in ares, one ROM, emulated µs per frame with → without the Pak: hub
  12 332 → 12 211, green-hills 7 449 → 7 690, lava-land 8 076 → 8 262, sky-tower
  7 366 → 7 379, throne 18 573 → 18 438, showcase-river 25 000 → 25 470. Layout noise:
  the Pak adds RAM, not speed.
- 3DS, Azahar as a New 3DS, `--accurate-timing`, CPU µs per frame with the speedup on →
  off: castle64 hub 1 703 → 1 703, throne 2 262 → 2 262; Solid Eleven's match
  5 424 → 5 356 (same hash `d51e91bf`). Azahar ignores the speedup's clock.

Left: the speedup and the Pak on real hardware (`--device`, P0 #1a's session).

## Done — the Web target: WebGPU with a WebGL2 fallback, KTX2 textures, browser CI (2026-10-18, branch `feat/47-web-target`, GitHub #47 and #52 phase 5, ADR 0019)

| Item | Evidence |
|---|---|
| `trino-render-wgpu`: the PC renderer (GPU T&L of #51 included) shared by the PC and the browser; `platform-pc` re-exports it | `dep_graph`, every PC golden unchanged, `web_parity` (PC frame vs browser golden: mean 0.15 / 0.06 / 0.14) |
| `trino-platform-web` + `apps/web`: canvas, input (keyboard, pointer lock, gamepad), Web Audio, `localStorage` saves, packs (`TPAK`), fullscreen; castle64, showcase and Solid Eleven by `?game=` | the browser self-test (`?selftest`): engine checks, audio, castle64 bot star, `TRINO_SE_HASH` equal to the native one |
| WebGL2: no MSAA, depth through `depth_as_float` + a nearest sampler, `depth_blit` (GL can't copy depth) | `webgl2_shaders_translate_to_glsl_es_300`, `depth_reads_go_through_the_nearest_sampler`, the WebGL2 goldens |
| KTX2 (ETC1S/UASTC) baked with Basis Universal, `auto` by download size, transcoded in the browser to BC/ETC2/ASTC/RGBA8 (#52 phase 5) | `ktx2` unit tests, `cli::assets_web_bakes_ktx2_textures`, the self-test's `ktx2 transcode` (bit-exact against the native transcoder) |
| `cargo xtask build/run/test/assets web`, Playwright harness: Chromium WebGL2 + WebGPU, Firefox, WebKit; goldens `tests/golden/web/` | the CI `web` job; locally all four runs pass, goldens within 0.12/255 |
| Data: `Target::Web` (scene v4, prefab v3, particles v2) falling back to the PC; `Caps::WEB`; the Web budget (calls, pipelines, switches) in `scene budget` and the editor | `platform_variants::the_web_resolves_like_the_pc_unless_it_has_its_own_variant`, `scene_budget::the_web_warns_past_a_phones_budget` |
| Editor: Web profile and canvas presets in the Game view, Web column in Platforms/LOD/texture inspector, Run in Browser / Export Web Package | `ui_tests::platform_variants_reach_the_game_view_and_the_file`, `texture_inspector_formats_quality_and_errors` |
| `trino.toml` `targets = [..., "web"]` and `[web]`; the standalone template's `web/` host | `project::the_web_section_names_the_host_canvas_and_title`; a standalone castle64 project passes `test web` (CI) |

Packs: castle64 + showcase 944 KB (33 KTX2 textures), Solid Eleven 3.07 MB. Release wasm
5.2 MB with the self-test (4.5 MB standalone), before compression. 600 frames headless,
960×540: Chromium WebGPU (real GPU) 57 fps on all three games (rAF-paced); Firefox 41 fps
(its headless rAF pacing); WebKit 65 fps; Chromium WebGL2 on SwiftShader (a CPU
rasterizer) 59 fps showcase, 22 castle64, 18 Solid Eleven.

## Done — N64 water at budget: ripples and rings on the RSP, the river at 1.2 ms, the showcase at 30 fps (2026-10-18, GitHub #69 second part, ADR 0018 §7)

| Item | Evidence |
|---|---|
| The ripple sum per vertex and the ripple rings on `rsp_trino_water`; two vertices per pass; the block split into a static part (per memoized draw) and a frame part (per material) | the water oracles (`micro::water_checks`: swell, ripple), `showcase_river` N64 golden re-blessed, `perf_budget` counters (ROM = PC: `micro-river` 0 CPU triangles, 92 on the RSP) |
| Streaming starts the RSP (`trino_rsp_flush`); the water texture stays in TMEM; arena lines claimed without a fill; the water memo evicts stale entries | `micro-river` 10.48 → **1.78 ms** (T&L 6.39 → **0.94**, 0.88–0.98), `showcase-river` 75.17 → **26.21 ms** (8 paddings, ares) |
| Gates at the issue's budgets: `perf::BUDGETS` caps `micro-river` `tnl_us` at 1 200 and `showcase-river` `frame_us` at 33 300 | `tests/perf/castle64_n64.toml`, `perf::tests::budgets_cap_the_ceilings` |
| Phase 4: `N64_COST` prices water on the RSP (`us_per_rsp_water_tri`, `us_per_rsp_water_draw`, `RspWork`); `scene budget` counts the RSP draws' CPU side | showcase estimate 25.8 ms vs ares 26.2 (was 25.4 vs 75); `scene_budget` tests |
| Left | a measurement on a real N64 (ares doesn't time the RDP; P0 #1a) |

## Done — N64 RSP coverage: fog, colored light, textures, rigid skeletons and water (2026-10-18, branch `perf/69-n64-water`, GitHub #69 phases 0–3, ADR 0018)

- **Phase 0:** the `micro-river` perf scene (the river alone), gated on the PC (work)
  and in ares (time).
- **Phase 2:** `rsp_trino_color` (colored light, emissive, double-sided, per-vertex fog),
  flat copies for Flat shading, rigid skeletons as a command per joint, and
  `rsp_trino_tex` (textured triangles). `rsp_plan` is the one rule every predictor uses.
- **Phase 1:** the showcase terrain in 52 camera-following tiles, the river in pieces,
  one ring per ripple, lighter props.
- **Phase 3:** `rsp_trino_water` (swell, displacement, normal, Fresnel, glint, light,
  fog per vertex), with an oracle and a CPU-vs-RSP pixel check.
- **Results (ares, 8 paddings):** `micro-river` 19.6 → 10.5 ms, `showcase-river`
  286.6 → 75.2 ms (0/46 → 85/113 draws on the RSP, 738 → 0 splits); castle64
  unchanged. The 3DS showcase also moved 11 → 51 draws to the PICA200 (the tiles).
- **Not met:** #69's 1.2 ms river and 33.3 ms showcase. Left: ripples and rings on the
  overlay (P2 #17), RSP triangle throughput, per-draw CPU, the RSP cost term and real
  hardware (P0 #1a, #1d).

## Done — texture formats, phases 2–4: `auto`, PC BCn, the editor's texture inspector (2026-10-18, branch `feat/52-texture-formats-phases-2-5`, GitHub #52, ADR 0017)

| Item | Evidence |
|---|---|
| `auto` per platform (default on PC and 3DS), `quality` (30/35/40 dB) and `min_psnr`; an explicit format below `min_psnr` fails the bake with what passes; one `texture::choose` for the PC bake, the 3DS and N64 stagers, the CLI and the editor | `texture/auto.rs` unit tests, `texture_formats::auto_decides_the_same_on_every_bake_and_in_inspect`, `min_psnr_fails_the_bake_with_what_would_pass` |
| `cargo xtask texture report [--platform] [--json]` | `texture_cli::report_lists_every_texture_biggest_first_with_totals` |
| PC BC1/BC3/BC7 (texpresso, an own BC7 mode-6 encoder, bcdec_rs), `<hash>.bc`, uploaded as blocks where the GPU has BC, decoded otherwise (`TRINO_BC=0`), `TRINO_TEXTURES:` | `bc_textures::bc_uploads_draw_like_their_decoded_fallback` (GPU vs fallback ≤ 4 levels); castle64 VRAM 147 712 → 19 904 B |
| N64 I4/I8 masks staged by coverage (`texture::n64::stage`): Solid Eleven's glow was a solid white disc on the N64 | `n64::masks_are_staged_with_their_coverage_as_intensity`; `se_glow` 2.3 → 19.7 dB; the football template's N64 golden unchanged |
| The editor's texture inspector and texture memory in the Platform budget | `ui_tests::texture_inspector_formats_quality_and_errors`, the layout audit |

3DS linear memory (engine assets) 113 920 → 58 336 B (game textures 60 928 → 13 504 B);
Solid Eleven 169 216 → 42 304 B. Every N64 golden byte-identical; the five 3DS goldens
within tolerance without re-blessing (castle64 hub mean 0.52). Phase 5 (Web KTX2) moved
to #47.

## Done — texture formats, phase 1: 3DS hardware formats and `texture inspect` (2026-10-17, branch `feat/52-texture-formats-3ds`, GitHub #52, ADR 0017 draft)

| Item | Evidence |
|---|---|
| 3DS formats `ETC1`, `ETC1A4`, `RGBA4`, `RGBA5551`, `LA8`, `L8`, `A8` (besides `RGBA8`/`RGB565`), mapped to `tex3ds -f` by `N3dsFormat`; an unknown one fails the bake with the list (the PC bake checks it too) | `crates/asset-pipeline/tests/texture_formats.rs` (PSNR per format on a gradient/disc/alpha-ramp master, each 0.5–1 dB under the measured value; `a_bad_3ds_format_fails_the_pc_bake_with_the_list`) |
| PC preview of the decoded 3DS result (`N3dsFormat::preview`, an ETC1 encoder, `<id>.3ds.sprite` / `preview_3ds`, `LoadedSprite::pixels_for`), drawn by `trino-runner-pc`, the editor's 3DS Game view and the 3DS-profile tests | `preview_matches_tex3ds` with devkitPro's `tex3ds` v2.3.0: every uncompressed format texel for texel (luminance ±1), ETC1 28.75 dB vs `tex3ds` 28.77, ETC1A4 identical alpha; `pc_bake_writes_and_loads_the_3ds_preview` |
| The shim's A8 as a white mask (TexEnv `1 − color` operand on base/detail/water, `C2D_TintSolid` blits; `C3D_Tex::fmt` read as 4 unsigned bits) | the `texture formats` step in Azahar: `probed 9 formats`, `TEST PASS`; fails with the 3D operand removed (`A8 3D q0 got 0,0,0`) and, on the PC, with A8 decoded black or ETC1A4's alpha dropped |
| `cargo xtask texture inspect <sprites/x> [--platform] [--json]` | `xtask/tests/texture_cli.rs`; `inspect_reports_each_platform` |
| The `texture formats` self-test step (9 cards as sprites and 3D cards) and the 3DS golden `texture_formats.png` | `engine_checks` on the N64 and 3DS profiles; `n3ds_parity::pc_3ds_texture_formats_track_the_azahar_frame` (mean 0.19, 0 % far); ares `TEST PASS` |

The four older 3DS goldens pass unchanged (not re-blessed). ares: `texture formats probed 9 formats`,
`TEST PASS`, `showcase.png`, `castle64_hub.png` and `showcase_river.png` match byte for byte,
every ceiling held without re-blessing (hub 11.5 ms, throne 17.1 ms, showcase-river
272.7 ms), stack 25 408 bytes.
No game texture changed format in this phase, so RomFS and linear memory are unchanged
(the self-test adds 12 small sprites).

Deviations: ETC1 is encoded by the pipeline for the PC preview and by `tex3ds` for the
console, so the blocks are alike, not byte-identical (the parity test bounds it). A8 is
defined as white + alpha on every target, while the PICA200 samples it black; the shim
enforces the engine's meaning.

## Done — PC hardware T&L, phases 2–6: the GPU path, skeletons, instancing, the parallel CPU fallback, tooling, measurements (2026-10-18, branch `feat/51-pc-gpu-tnl-phases-2-6`, GitHub #51, ADR 0016 accepted)

| Item | Evidence |
|---|---|
| WGSL vertex stage + resident meshes (`gpu_tnl.rs`, `shaders_tnl.wgsl`): Gouraud/Flat/Unlit, fog per vertex, tint, emissive, palette, detail layer; the CPU path's depth and near plane | `crates/platform-pc/tests/gpu_tnl.rs::static_draws_match_the_cpu_path` (oracle 0.474/255, 0% far); `gpu_tnl::tests::layouts_match_the_shader` |
| The oracle on every native PC golden (`tnl_oracle::compare`, ≤ 1/255 mean, ≤ 0.5% over 8/255) | `ao_native` 0.003, `ao_mask` 0.006, `lights_native*` 0.000, `texture_filter_native` 0.000, `water_native` 0.000, `showcase_river` 0.252 (0.002% far), `solid_eleven_match_native` 0.000, `solid_eleven_teams_native` 0.070 (0.174% far); every golden unchanged |
| Rigid and `SKW2` skeletons on the GPU (`FlatSkinned` the only skeleton reason) | `gpu_tnl.rs::animated_and_smooth_skinned_meshes_draw_on_the_gpu` (walk, crossfade, the SKW2 strip: 0.000/255, no re-upload) |
| Automatic instancing (draws sharing mesh, texture, context, pose merged at each flush) | `gpu_tnl.rs::instanced_copies_are_a_few_draw_calls_and_the_same_pixels` (400 copies in ≤ 4 calls, one call = separate draws pixel for pixel) |
| Rejects with reasons, `TextureAlpha` at upload | `gpu_tnl.rs::rejected_draws_stay_on_the_cpu_with_their_reason`, `gpu_tnl::tests::compressed_alpha_is_found` |
| Parallel CPU fallback (`cpu_tnl.rs`, `TRINO_PC_TNL_THREADS`) | `cpu_tnl::tests::parallel_runs_emit_the_serial_stream` (2/3/8/64 workers = serial), `gpu_tnl.rs::the_parallel_cpu_fallback_draws_the_same_frame_on_any_worker_count` |
| `TRINO_PC_TNL=cpu`, `set_hw_tnl`, `TRINO_POWER` | `gpu_tnl.rs::turning_the_gpu_path_off_restores_the_cpu_path`; the whole `trino-platform-pc` suite with `TRINO_PC_TNL=cpu` (a CI step) |
| `FrameBudget::paths`, `scene budget` entity lists and `--json` paths, the editor's Render path row, clickable reasons, the HUD opening the budget | `xtask/tests/scene_budget.rs`; the kittest `platform_budget_shows_rsp_reasons_and_unseen_draws` with the layout audit at 960×600 and 1600×1000 |
| Frame times, CPU vs GPU path | `xtask/tests/pc_tnl_bench.rs`, ADR 0016 §10: 2000 instanced robots 28.1 → 0.46 ms (RX 7800 XT, 1080p) and 40.5 → 6.0 ms (Radeon iGPU); Solid Eleven match 1.78 → 0.76 ms (RX 7800 XT) |

Consoles: the core changed only in `render3d/pc.rs` (reasons the consoles never call) and
docs; the console goldens and N64 perf gates run in CI's `n64` and `n3ds-emulator` jobs.

## Done — PC hardware T&L, phase 1: instancing API, `pc_gpu_check` and reporting (2026-10-17, branch `feat/51-pc-gpu-tnl`, GitHub #51, ADR 0016 draft)

| Item | Evidence |
|---|---|
| `Instance`, `Renderer::draw_model_instances` / `draw_model_instances_with` (default: a loop over `draw_model_matrix`; the PC counts `TnlStats::instanced`) | `crates/core/tests/instancing.rs` (the default loop = separate draws: screen triangles bit for bit, `FrameStats`; tint and palette rules); the `instancing` self-test step on PC (`engine_checks`, the N64, 3DS and native profiles), in Azahar (`instancing probed`, `TEST PASS`) and in ares (`instancing probed`, `TEST PASS`); three mutations of the PC override (a copy dropped, the tint ignored, the palette table ignored) each fail the step |
| `render3d::pc_gpu_check` / `pc_gpu_mesh_check` / `PcGpuReject`, `TnlStats::pc_gpu_draws` / `pc_gpu_tris`, `PcRenderer::pc_gpu_rejects` (native profile only; the CPU path still draws) | `crates/core/tests/instancing.rs::pc_gpu_rules_reject_only_what_the_gpu_path_does_not_port` (`Offscreen` = the CPU path's cull); `xtask/tests/engine_checks.rs::instancing_matches_separate_draws_and_counts_the_pc_gpu_split`; every PC golden and `castle64_work*.toml` unchanged |
| `TRINO_FRAME` on the PC (`FrameMeter`, `apps/pc`, `trino-runner-pc`): `pc_gpu_draws= pc_gpu_tris= instanced= off_pc_gpu=` | `frame_report::tests::the_line_averages_per_frame_and_sorts_the_reasons`; castle64 native 26/26 draws, showcase native 42/46 (`skinned:3,water:1`), the N64 profile zeros |
| `scene budget` PC line and `--json` fields, the editor's Game-view HUD and Inspector `PC GPU` line | `xtask/tests/scene_budget.rs::pc_budget_reports_the_gpu_split` (estimate = the renderer's counters and reasons, CLI JSON); `budget::tests`; the editor kittest `platform_budget_shows_rsp_reasons_and_unseen_draws` with the layout audit at 960×600 and 1600×1000 |

N64: the three ares goldens byte-identical and every ceiling unchanged (not re-blessed);
`tessellate_joints` sizes identical to `main` and no `pc_gpu_*` symbol in the ROM. Frame,
emulated ms, mean (min–max) over 8 `TRINO_N64_TEXT_PAD` layouts (0/352/1024/2048/3072/
4096/6144/8192), `main` → this branch: hub 11.60 (11.26–12.01) → 11.51 (11.19–11.79),
green-hills 6.73 → 6.80, lava-land 7.46 → 7.39, sky-tower 6.87 → 6.79, throne 17.22 →
17.06, showcase-river 283.3 (275.5–293.1) → 274.1 (258.9–292.4): every change inside the
layout spread.

Deviations from the issue's Phase 1 wording: `palette_index` needed a table to index,
so `draw_model_instances_with` takes `&[Palette]` (`draw_model_instances` passes none);
an instance's tint multiplies the call's rather than replacing it. `PcGpuReject` also
names `PerPixelLit` (reported by the renderer; the budget predicts it for glossy draws).

## Done — water surfaces per tier and the showcase river (2026-10-17, branch `feat/water-surfaces`, GitHub #49, ADR 0015)

| Item | Evidence |
|---|---|
| `trino_core::water` (`Water`, `Ripple`, `RippleBuffer`, `WaterState`, `WaveSet`, `sin_turns`, Fresnel, `WaterTier`), `ModelParams::water`, `Renderer::set_water` (default no-op, cleared at `begin_frame`), `Caps::{water_tier, max_ripples}` | core unit tests (sine, gradients by finite differences, ripple rings and decay, the buffer, Fresnel and glint, scroll); `renderer_defaults` |
| Water T&L in the core (a `WATER` copy of `lit.rs`'s loop): displacement, normals, UV flow, per-vertex light + Fresnel + glint + fog, ripple rings (`tessellate_ripples`); `RspReject::Water`, `GpuReject::Water`, no memo; symmetric clipping; fog-band depth splits | `crates/core/tests/water.rs` (6 tests: unchanged without water, swell, flow, rings drawn last, surface normals, off the RSP/GPU/memo); every castle64 work counter and every PC golden unchanged |
| PC tiers: `fs_water` (per-pixel normals, Fresnel, glint, ripple crests, depth foam from a depth copy), `fs_water_vertex` (the consoles' 50/50 layer blend), `TriKind::Water` drawn last without depth writes, water sets, strict ripple cap | `crates/platform-pc/tests/water.rs` (7 tests: goldens `water_native`/`water_n64`/`water_n3ds`, the floor through the water, rings and swell per tier, foam per pixel only, state cleared per frame, drawn after the batch under the 2D, strict mode); `xtask/tests/showcase_river.rs` (golden `showcase_river.png`) |
| N64: a water bucket after the RSP commands; `trino_3d_water` (2-cycle `(TEX1 − TEX0) · ENV_A + TEX0` then × SHADE, TILE1 translated by the layer's flow, `RDPQ_BLENDER_MULTIPLY`, z compare without update) | the `water` self-test step in ares (2026-10-17: probed, `TRINO_TEST_PASS`); `n64_parity` (PC N64 look vs ares, mean 2.79); goldens `showcase.png` (re-blessed) and `showcase_river.png` (new), `castle64_hub.png` unchanged |
| 3DS: `water.v.pica` (the PICA200 displaces, lights, Fresnel, glint, fog, four ripples in uniform lanes) + TexEnv blend, `gpu_water` constants, CPU fallback with the same TexEnv, `detailoff` on texcoord1 | `crates/core/tests/gpu_water.rs` (the shader's math in f32 = the CPU path within 2/255); Azahar: the `water` step probed, `gpu tnl water` 0 of 960 samples differ (mean 0.08), goldens `showcase_river.png` (new) and `showcase_bottom.png` (re-blessed metrics), castle64's unchanged |
| Materials (`WaterDef`, ranges in `scene check`), TSCN v4, codegen | `material.rs` unit test, `crates/scene/tests/export.rs` (a pond through TSCN and codegen), `scene_nodes.rs` (v3 refused) |
| Showcase river: `showcase::river` (course, floor), generated terrain/ribbon/bridge/layers/sounds (`river_assets.rs`), wading, ripples, splashes, a patrolling robot, a shoved crate, `showcase-river` perf scene | showcase tests (wading, patrol, crate, the scripted run splashes), `river_assets` tests (the terrain matches the floor the game walks), `perf_budget` (new `showcase-river` baselines), the console self-tests check the demo splashed |
| Editor: material › Water (toggle and 7 sliders), Drop a ripple, the views' water clock, budget lines (triangles, combiner cycles, TMEM), `TRINO_EDITOR_RIPPLE`; `scene budget` prints the same | `widget_tests::water_editor_turns_a_surface_on_and_edits_it`, `ui_tests::water_budget_ripples_and_material_edits`, `budget::tmem_counts_padded_rows_and_refuses_palettes` |

N64: the self-test's stack peak fell from 58 672 to 25 072 B. The showcase games used
to be built on the stack; now one is copied from a static into a box and reset in place.

Deviations from #49:
- No WGSL vertex shader: the core displaces on every target (ADR 0015 §3). The PC
  adds its detail per pixel.
- **The river's N64 budget (≤ 1.2 ms) is not met.** It costs 12.5 ms of CPU T&L in
  ares. An RSP water command is follow-up P2 #17.
- **The showcase is not 30 fps on the N64.** It wasn't before either: about 150 ms
  estimated, with every draw on the CPU because of its colored light and fog. The
  `showcase-river` scene measures 284 ms per frame and is now gated.
- The 3DS's Fresnel and glint are per vertex in `water.v.pica`, not a
  `C3D_LightEnvLut` (follow-up P2 #18).
- Ripples on the per-vertex tiers are drawn as rings over the displaced surface: a
  16 × 4 ribbon can't show a 0.55 m ripple in its vertices.
- One river ribbon of 128 triangles. Under the showcase's own camera it stays on the
  3DS's CPU water path: part of it is behind the camera.

---

## Done — Solid Eleven, a football demo and the `football` template (2026-10-16, branch `feat/solid-eleven`, GitHub #39)

| Item | Evidence |
|---|---|
| `examples/solid-eleven`: a fixed-point (Q16.16, 60 Hz) match sim with the referee (restarts by last touch, offside, fouls, cards, penalties, substitutions), ball physics with curl, posts and net, a tactical AI, ten clubs balanced by point budgets, a career with transfers and a 1.8 KB save; menus after the issue's concept art in EN/PT-BR; HUD with the active player, the switch target and pass lanes; a 3DS touch screen (radar, formation, substitution and stamina tiles); PC-only detail (11-part players, rain, wet look, glows) | 67 crate tests (rules matrix, ball, league, e2e through the buttons with a bot, a career that survives the save on a 2 KB cart); `xtask/tests/solid_eleven_{budget,layers,render}.rs` (every draw on the RSP, pinned frame cost, layer rules, PC goldens); `docs/TESTING.md` › Solid Eleven |
| Models and clips from `tools/blender/solid_eleven_{models,anim}.py` (`cargo xtask blender solid-eleven`); its own `assets/` | `solid_eleven_layers::the_pose_tables_match_the_clip_source` |
| The `football` template (`--template football`, the editor's launcher): the game, its assets and an overlay with console hosts that self-test a scripted match | ares: 30.9 ms avg over four code layouts (30.5–31.3, gate 33.3 ms), all 83 draws on the RSP, hash `d51e91bf` = PC; Azahar: 16.8 ms, all 99 draws on the PICA200, same hash; goldens in `templates/football/tests/golden/`; CI `n64` and `n3ds-emulator` jobs run it |
| Engine: TTF atlases with black transparent texels, N64 I4/I8 font atlases with intensity = coverage | `font.rs::ttf_font_bakes_ascii`, `n64.rs::intensity_atlases_carry_coverage_in_their_gray_level` |

Not done: the items under P2 #16.

---

## Done — ambient occlusion per tier (2026-10-16, branch `feat/ambient-occlusion`, GitHub #42, ADR 0014)

| Item | Evidence |
|---|---|
| `trino_core::ao` (`AmbientOcclusion`, `AoQuality` 8/16/32 samples, `AoTier`), `Caps::ao_tier` (PC `ScreenSpace`, consoles `Baked`), `Renderer::set_ambient_occlusion` (default no-op, cleared at `begin_frame`) | core unit tests; `renderer_defaults`; `console_profiles_never_run_it` (the N64/3DS sim profiles ignore it, even forced on) |
| PC SSAO (`renderer/ao.rs`, `ao.wgsl`): depth read-back, normals from the nearer neighbor, a Bayer-rotated cosine kernel, a 5-tap bilateral blur, a multiply composite after the frame's last 3D draw and before the 2D; a fog fade; half resolution above 540 lines with a depth-aware upsample; `AoView` (game/off/on/mask), `TRINO_AO` | `crates/platform-pc/tests/ambient_occlusion.rs`: contacts and creases ≥ 18/25 luma darker, open floor and box tops within 3, background exact, a HUD patch over a contact untouched, no AO = identical frames (and cleared next frame), quality and intensity, fog, half resolution; goldens `ao_native.png`, `ao_mask.png`; every other PC golden unchanged |
| Baked vertex AO (`ao = { strength, distance, rays, ground }` on `[models.*]`, `asset-pipeline/src/ao.rs`: BVH ray casts, deterministic), `manifest::edit::set_model_ao` | `crates/asset-pipeline/tests/vertex_ao.rs`, unit tests (corner, ground, BVH = brute force, manifest forms, edit helper); the `ambient occlusion` self-test step (`models/selftest_ao` vs `selftest_ao_raw`) on PC, in ares and in Azahar (2026-10-16: probed, `TRINO_TEST_PASS`); disabling the bake makes the step fail |
| Scenes: `Environment::ao` (`AmbientOcclusionDef`, all fields defaulted, `enabled` keeps the tuning), codegen `AO`, `showcase` and `apps/pc`'s scene player apply it | `crates/scene` unit tests, `export.rs::codegen_exports_the_scene_ambient_occlusion` (TSCN bytes unchanged); `showcase_gen.rs` regenerated (`AO = None`), `scene_codegen` and `showcase_render` pass |
| Editor: Inspector › Ambient Occlusion (checkbox, radius, intensity, bias, quality; undoable, saved), the Scene view's AO menu (toolbar and View: as the scene, always on, off, mask), model › Ambient occlusion (baked) with Bake / Re-bake / Remove, Play here; hooks `TRINO_EDITOR_AO`, `TRINO_EDITOR_INSPECT=ao` | `ui_tests::ambient_occlusion_panel_view_modes_and_baking` (3/3 runs), the layout audit |
| castle64 sets SSAO on the PC (radius 0.6, Medium) | evidence `cargo test -p xtask --test ao_shots -- --ignored` (every example and scene, off / on / mask; the baked panel on the native, N64 and 3DS profiles); PC cost (Renoir iGPU, whole hub frame) 360p +1.2 ms, 720p +1.3, 1080p +3.0, 4K +9.4 |

Consoles: no N64 or 3DS backend code changed. Both N64 goldens are identical, and so are
the three 3DS goldens (means 0.58, 0.02 and 0.00, as before). Every N64 perf scene is
under its ceiling, and the stack watermark is 58 672 B (gate 61 440).

Deviations from #42:
- Consoles get AO from vertex colors baked per model: self-occlusion plus an optional
  ground contact. Occlusion *between* models is PC-only (SSAO).
- TSCN carries no AO: PC games that load baked scenes set it in code.
- The bake trigger is in the model inspector, as the issue asked. It writes the
  manifest, and the watcher rebakes. No vertex colors are edited by hand.

Follow-ups: scene-level AO baking per instance, so static models occlude each other on
consoles; AO in TSCN.

## Done — the showcase uses both 3DS screens (2026-10-16, branch `examples/showcase-two-screens`, GitHub #20)

| Item | Evidence |
|---|---|
| `examples/showcase` keeps the scene on the top screen and draws a touch panel on the bottom (`showcase::panel`): live metrics (frame time from `dt`, `Renderer::stats`: triangles, models, sprites, the `tnl` culled/verts/clipped and the hardware T&L draws and triangles, RSP or PICA200 (`HW DRAWS`, since 2026-10-16; `rsp_draws`/`rsp_tris` before), zero-padded so the panel's own glyph count is stable) and five look toggles that exist in the engine (camera preset follow/high/scene, scene vs dusk light, fog on/off, `set_texture_filter` default/point/bilinear, the animation clock). Every toggle is also on a pad button (X, Y, B, Select, Start), so it works on PC native and the N64, where the panel is skipped (`on_screen(Screen::Bottom)` says no) and the top draws the same calls as before | showcase unit tests (hit-testing inside and just outside every button, toggles cycling, taps on press only, top-screen clicks ignored, pad buttons, the panel only with a second screen and the same top draws, the default look = the scene's light and the target's filter); `xtask/tests/showcase_panel.rs` on the PC's 3DS profile (`check_panel`: button fills 2 px inside every corner, the background 2 px outside every edge, no panel on the top, a FOG tap through `update`), with three mutations that must fail (a stale panel, a layout shifted by 3 px each way, the panel drawn without `on_screen`), and the N64 profile collapsing; the `showcase panel` step and the golden `showcase_bottom.png` in Azahar (written by `--bless`, viewed before commit; mean 0.00 on the next run, castle64's two goldens byte-identical); the N64 golden `showcase.png` pixel-identical; the N64 stack watermark after the showcase steps 57 224 → 58 040 bytes (gate 61 440; the showcase frames grew ≤ 90 bytes, `panel::draw` is out of line and never runs there) |

Not done: an `n3ds_parity` check for this panel. The PC's 3DS profile draws scale-2 text bilinear-filtered and dimmer than Azahar's crisp glyphs (mean max-channel diff 13.9, 11.8% far pixels on this text-heavy panel, against 2.5 / 2.5% allowed); castle64's bottom screen passes only because it has little text. Fixing the PC text sampling is a backend change with its own goldens.

## Done — 3DS GPU vertex T&L, N64 text in runs, layout-robust N64 timing, hang diagnostics (2026-10-16, branch `perf/hardware-tnl`, part of GitHub #31, ADR 0012)

| Item | Evidence |
|---|---|
| `render3d::gpu_check`/`gpu_mesh_check`/`gpu_screen_matrix`/`GpuReject`, `TnlStats::gpu_draws/gpu_tris`; 3DS static meshes in linear memory and `tnl3d.v.pica` (`trino_gpu_mesh`/`trino_gpu_draw`), `N3dsRenderer::set_gpu_tnl` | `crates/core/tests/gpu_tnl.rs` (shader arithmetic = `tessellate` per vertex; refusals); `gpu tnl` self-test step in Azahar (castle64 hub: 26/26 draws, 603 triangles on the GPU, 6/960 samples differ, mean 0.56); an external project's 3DS scenes, ARM11 time per frame 19.6 → 5.3 ms and 30 → 60 fps (its largest scene 20 → 60 fps), same build with the path off/on; `occlusion` step; `perf_budget::castle64_3ds_gpu_split_matches_the_baseline` (`tests/perf/castle64_work_3ds.toml`); 3DS golden within tolerance (mean 0.58) |
| `text::GlyphIndex` (O(1) lookup below 256, all backends), no line measuring for left-aligned text; N64 `trino_text_run` (32 glyphs per call, raw rectangles at integer scales) | `text::tests::the_index_finds_the_same_glyphs_as_the_search`; N64 goldens identical; an external project over 4 paddings: UI scenes −1.7 ms, its 30 fps scenes −0.6…−1.7 ms, spread 2.6 → 0.5 ms |
| `TRINO_N64_TEXT_PAD` (layout sweep), `draws2d=` in `TRINO_FRAME` | `n64::tests::the_text_pad_is_whole_instructions_before_the_rust_code`; the sweep in ADR 0012 §3 |
| Emulator idle limit (`TRINO_EMU_IDLE`, `emulators::Watchdog`) and the N64 stall watchdog (`TRINO_STALL`) | `emulators::tests::*` (hang vs slow run vs idle off) |

Deviations from #31: the PC native profile keeps CPU T&L this round (no `draw_mesh` /
instancing API yet), and the 3DS GPU path covers static untextured meshes only
(textures, fog, rigid skeletons and local lights stay on the CPU; ADR 0012 Consequences).

## Done — comprehensive input mapping (2026-10-16, branch `input/full-coverage`, GitHub #32, ADR 0005 §8)

| Item | Evidence |
|---|---|
| `InputState::keys` is a 128-bit `KeySet` and `Key` covers the whole keyboard (79 keys; the first 30 keep their bits); `Button::L2/R2/L3/R3`; `InputState::right_stick` and `triggers`; PC: every winit key, gilrs right stick, analog triggers, LT/RT → L2/R2, stick clicks → L3/R3; N64: the C buttons also drive `right_stick` (X/Y and Z unchanged); New 3DS: ZL/ZR → L2/R2, C-stick → `right_stick`; `.input` files gain four lines and old ones still parse; `GAME_API_VERSION` 4 | core tests (every key its own bit, the old bit positions, `u32`-era expressions, new buttons); PC tests (every key code, a device-free `PadReading` through the default bindings, trigger values, keys bound to L2/R2, old 12-line `.input` files); host tests of the N64 and 3DS shim decoders; the `input` self-test step (idle shims) on PC, in Azahar and in ares (2026-10-16: the step passes, both N64 goldens and the perf ceilings hold); `--features gamepad` clippy + tests with a scratch `libudev.pc` |

Deviations: L, R and Select keep their trigger and stick-click pad bindings, so by
default LT presses L and L2. Keys bound to L2/R2 read as fully pulled triggers.
Numpad 0 and 4–9 do not alias the digits, because they are bindable. Only 1–3 alias
them, as before. Super cannot be bound, because the OS takes it.

## Done — a typed two-screen API, 3D on the 3DS bottom screen, touch routing (2026-10-15, branch `n3ds/screen-api`, GitHub #17, ADR 0005 §6)

| Item | Evidence |
|---|---|
| `trino_core::Screen` (`Top`/`Bottom`); `Renderer::on_screen` (bool: `false` = skip, on single-screen targets or back to the top after the bottom), `screen`, `screen_size`, `read_screen_pixel`; `InputState::pointer_on`; 3D on the bottom screen (per-screen T&L size on PC and 3DS, per-screen citro3d projection in the shim); the 3DS backend now refuses going back to the top like the PC; PC strict budgets and `FrameStats::tris` count both screens; castle64's bottom-screen panel (map, counters with a 3D star, touch buttons) | core tests (single-screen collapse, top-then-bottom order, `pointer_on`); the PC N3ds test (typed API, read-back of both screens, the N64 profile collapses); the `dual screen` self-test step on PC (N3ds and N64 profiles), in ares (collapses) and in Azahar (both screens probed, the bottom card through the 320×240 projection — a leaked 400-wide projection fails it, checked by mutation on PC); the new Azahar golden `castle64_hub_bottom.png` and `n3ds_parity` for the bottom screen; castle64 tests (touch buttons, top clicks ignored, the panel only with a second screen); the N64 golden pixel-identical |

Deviations: `set_screen(u8)` stays as the low-level form (not deprecated: a
deprecation would fail `-D warnings` builds of existing users). Draws after a refused
`on_screen` are not discarded by the backends: they go to the current screen, and the
result tells the caller to skip them. That keeps the N64 renderer untouched.
`GAME_API_VERSION` is not bumped for the new `Renderer` methods, like the earlier
trait additions: the host and the game dylib build against the same `trino-core`, and
a core change already needs a restart.

## Done — texture filtering per draw and a detail layer (2026-10-15, branch `textures/filter-detail`, ADR 0011)

- `ModelParams::filter` + `set_texture_filter`, `ModelParams::detail` (`DetailTexture`),
  materials, the editor's material inspector, TSCN v3 (the surface: gloss, filter,
  detail).
- N64: `trino_3d_texture_ex` (`FILTER_POINT`/`FILTER_BILINEAR`, `TILE1` detail with a
  2-cycle combiner, dropped when the pair doesn't fit TMEM). 3DS: `C3D_TexSetFilter`,
  texture unit 1 + TexEnv stage 1 (`texcoord1` from the vertex shader). PC: per-draw
  samplers, a detail binding, the N64 look's point fetch.
- Verified: `crates/platform-pc/tests/texture_filter.rs` (goldens per profile), the
  `texture filter and detail` self-test step in ares and Azahar, the showcase's pillars.
- Deviation: the PC native profile has no separate "high-resolution detail map pass"; it
  uses the same multiply as the consoles, at its own resolution.

## Done — local lights with a quality tier per platform (2026-10-15, branch `lights/local-lights`, ADR 0010)

- `LocalLight` (point, spot), `Renderer::set_local_lights` / `set_wetness`,
  `ModelParams::gloss` + material `gloss`, `Caps::light_tier` / `max_local_lights`,
  `ground_pool`. PC native per pixel (specular, wetness), 3DS and N64 per vertex
  (`render3d/lit.rs`), N64 lit draws off the RSP (`RspReject::LocalLight`).
- Verified: `crates/core/tests/local_lights.rs`, `crates/platform-pc/tests/local_lights.rs`
  (goldens per tier), the `local lights` self-test step in ares and Azahar, castle64's
  throne torches (`xtask/tests/lights_shots.rs` evidence).
- No lights: every golden and the T&L work counters are unchanged; the static T&L body
  is the size it was (0x3d04) and the micro scenes match main.
- Deviations from the issue: the N64 does not bake lights into vertex colors at stage
  prep (a mesh copy per instance would not fit RAM); it lights per vertex on the CPU or
  draws `ground_pool` decals. The 3DS uses the core's per-vertex lights, not PICA
  fragment lighting (P1 #15). Wet surfaces are specular only (no reflections of the
  scene).

## Done — each platform's frame budget in the editor and the CLI (2026-10-15, branch `editor/platform-budget`, ADR 0009 §5)

| Item | Evidence |
|---|---|
| `rsp_check`/`RspReject` (the rule a draw fails; `rsp_eligible` defined by it); `trino_scene::budget` (per-platform draws, T&L work, N64 CPU vs RSP with `N64_COST.us_per_rsp_tri`, reasons, impostors, LOD, unseen draws); `cargo xtask scene budget`; editor Game-view HUD lines, "N64 3D time" with the RSP split, Inspector scene-settings section with every reason and clickable unseen draws | the estimate's T&L work equals `PcRenderer`'s N64-profile counters on the showcase and interior scenes; a mesh behind the camera is reported on every platform; each RSP rule (translucent, fog) and PC/3DS without an RSP; variants, LOD and impostors per platform; the CLI's JSON equals the library; `rsp_check` per rule; HUD lines and the N64 row; kittest: reasons, a new rock behind the camera, its line selects it, layout at 960x600 and 1600x1000 |

## Done — particle effects as assets with caps per platform (2026-10-15, branch `editor/particles`, ADR 0009 §4)

| Item | Evidence |
|---|---|
| `*.particles.ron` + `[particles.*]` → `TPFX` per platform (`trino_core::Effect`, `ParticleSystem::from_effect`, `limit`); bakes on PC, N64 and 3DS; `cargo xtask particles new/check/inspect`; editor Assets › Particles with an inspector (fields, caps per platform, cost, live preview with Burst on each platform's cap); castle64 `particles` self-test step | RON both ways and every validation error, caps per platform through the real bake and an override file, deterministic simulation (same seed same hash, another seed another, peaks at the cap), core cap/off/determinism tests, CLI tests, the editor widget and kittest flows (file both ways), the self-test on PC, ares and Azahar (`TRINO_STEP:particles cap 24/8/16`) |

## Done — the Animation tab, clip measurements and console poses (2026-10-15, branch `editor/animation-panel`, ADR 0009 §3)

| Item | Evidence |
|---|---|
| Editor Animation tab (own preview, clips, transport, speed, crossfade + weight, measurements with warnings, grid, onion skin, palette, PC/N64/3DS looks, Use on the entity, Console pose); `Mesh::posed_position/posed_normal/joint_of_vertex`; `trino_asset_pipeline::anim` (clip metrics, pose mesh, glTF writer, `export_pose`); `model inspect --anim`, `model pose` | clips built in the tests with known answers (`animation_metrics.rs`: stride 0.4 m/s and 0.4 m per cycle, a 10 cm skate, a 3 cm dip, crossfade at 0.5 = the mean pose, pose → glTF → static TMDL with the same triangles and colors), `posed_vertices_follow_their_joint`, panel unit tests, kittest `animation_tab_previews_measures_and_exports` (GUI pose == CLI pose byte for byte, clip written into the entity, layout at both sizes), xtask CLI tests. Found: the sample robot's walk skates 15 cm and dips 3.6 cm |

## Done — LOD chains with impostors, baked by the engine (2026-10-15, branch `editor/lod-impostors`, ADR 0009 §2)

| Item | Evidence |
|---|---|
| `trino_core::Impostor` (`TIMP` blob, `view_for` by yaw, `draw` = one billboard), `LodLevel::impostor`, `LodPick`, `SceneNode::lod_from`; `draw_nodes` and `EntityStore::draw_in` draw impostor levels; TSCN v2 (32-byte LOD records); scene `LodDef::impostor` + per-platform `LodAt`; `N64_COST.us_per_billboard` | `crates/core/tests/impostors.rs` (view per 45°, half-way switches, rotated objects; exactly 2 triangles; deterministic chain switches; packed records; TIMP round trip), `crates/scene/tests/lod_chain.rs`, castle64 `impostor` self-test step (table parses on the target, side view picked, 1 billboard of 2 triangles, pixel probe) |
| Impostor bake in the engine (`asset-pipeline::impostor`: own T&L + CPU raster, 4x4 supersampling, clear margins, color bleed, CI4 median cut for the N64 within TMEM, manifest entries, model hash) behind `cargo xtask impostor new/bake/check/list` and the editor's Model › Impostor | `crates/asset-pipeline/tests/impostors.rs` (K frames, margins, light-side orientation, CI4 PNG, determinism, staleness), `xtask/tests/impostor_cli.rs`, kittest `impostors_bake_from_the_inspector_and_drive_a_lod_level` (editor bake == CLI bake byte for byte) |
| Editor LOD panel (chain, per-platform starts, cost per level, preview slider), budget HUD LOD counts and impostor cost, N64 atlas in the N64 Game view | widget tests, the kittest flow, the layout audit at 960x600 and 1600x940 with both panels open |

Deviation: the bake renders vertex colors only (textured models lose their texture in the
atlas) and a model, not a prefab. Follow-ups: prefab impostors (textured ones came with #376); an N64
impostor as an RDP rectangle with depth (cheaper than CPU-submitted triangles).

## Done — platform variants in scenes and a layout-safe editor (2026-10-15, branch `editor/platform-variants`, ADR 0009)

| Item | Evidence |
|---|---|
| Scene v3 / prefab v2: `Entity::platforms` (`pc`, `n64`, `n3ds`: model, material, scale, visible, disabled); v2 scenes and v1 prefabs migrate; `resolve_for`; `bake_scene_for` per platform in the PC, N64 and 3DS bakes; `scene export --platform`; `scene check` flags models a platform does not bake; Inspector › Platforms (grid of three columns with the N64 cost per draw, stacked when narrow); the Game view, Play here and `TRINO_SIM` scene player show their platform's variant | `crates/scene/tests/platform_variants.rs` (RON both ways, migrations, resolve per platform, prefab parts, TSCN + codegen per platform), `asset-pipeline` per-platform scene bake, `scene_cli` export test, editor widget tests and the kittest flow `platform_variants_reach_the_game_view_and_the_file` (pick a variant in the Inspector → the N64 Game view draws the other model; save → the file has it; an external edit → the editor reloads it). Colliders stay the PC ones by design (deterministic games) |
| Editor layout audit (`layout_audit.rs`) and the fixes it found at 960x600: Inspector rows truncate and size their sliders from the space left, the Assets tabs wrap, long scene paths elide at the start (toolbar) or truncate (status bar), the dock keeps the Hierarchy ≥ 200 px and the Inspector ≥ 300 px; hooks `TRINO_EDITOR_SIZE` and `TRINO_EDITOR_INSPECT` | `ui_tests::editor_layout_is_clean_at_minimum_and_default_sizes` (whole window, 960x600 and 1600x940, scene settings / entity / Game view), screenshots at both sizes |

## Done — color slots and a per-draw palette (2026-10-15, branch `vertex-color-slots`)

| Item | Evidence |
|---|---|
| glTF `_SLOT` → TMDL `SLOT` (one `u8` per vertex, 0..=4, only when used); `Mesh::slot`/`has_slots`; `ModelParams::palette` (`Palette = [Color; 4]`) multiplies slotted vertex colors before tint and lighting on every T&L path; palette draws on slotted meshes stay off the N64 RSP and out of the draw memo; `model inspect` counts vertices per slot; Blender `paint_slots` + `export_attributes` | an oracle test (palette draw == the same mesh with pre-multiplied colors) under Gouraud, Unlit and Flat, static, rigid and smooth; no-palette draws bit-identical; every PC asset bakes byte-identical; castle64 `palette` self-test step probes three slots on PC (run in ares and Azahar on 2026-10-15: the step passes, both console goldens and the N64 perf ceilings hold); `cargo xtask blender smoke` exports `_SLOT` from Blender 5.2.2. Deviation: palette draws skip the N64 RSP (follow-up P1 #12); no material/scene support yet (P2 #13) |

## Done — external console projects (2026-10-14, branch `engine/standalone-consoles`, ADR 0008)

| Item | Evidence |
|---|---|
| `trino.toml` + `--project` for `build/run/test/watch n64|3ds`, `n64_main!`/`n3ds_main!`, `N64Host`/`N3dsHost`, project goldens + `n64_max_frame_us` | a fresh standalone scaffold passes in ares and Azahar; an external project ships through it |
| Pointer input (PC mouse + wheel, 3DS touch), PC gamepads (gilrs, feature `gamepad`) | `PcInput` tests, the window → game mapping test; gamepads type-checked for Windows/macOS |
| `Renderer::fill_rect` (all backends), N64 resident text atlas, 2D blit cache, I4/I8 sprites, font `chars`/`advance`, black transparent texels | castle64 `fill rect` self-test step on PC, ares and Azahar; goldens unchanged |
| `RSP_BAND` 4×; opt-in `set_rsp_stream` (chunks of 8); `FrameReport` with stages, top models, vblank fps | castle64 hub 13.4 → 10.6 ms; a large isometric scene 107 → 24 ms emulated (30 fps locked) |

## Done — N64 RSP T&L (2026-10-13, branch `n64-rsp-tnl`, ADR 0007)

| Item | Evidence |
|---|---|
| Milestone 1: an rspq overlay built by xtask (n64.mk's RSP recipe), drawing a triangle through `RDPQ_Triangle_Send_Async` | the self-test reads the triangle back |
| Milestone 2: `TrinoCmd_Draw` (fixed-point transform, light, projection), `rsp_eligible`/`rsp_mesh_supported`, an oracle, and the micro scenes twice in one ROM | oracle xy 0/4 px, z 2, color 1; pixels identical; micro-gouraud 23.7 → 2.7 ms |
| Milestone 3: on by default; z from 1/depth with CPU rounding; RSP draws after the batch's CPU triangles; `rsp_split` in the core; a work split in the gates; the `castle64_hub` N64 golden; hub CPU-vs-RSP parity | hub 38.0 → 13.1 ms in the same ROM; 0 of 1200 samples differ; golden 0.05/255 from the CPU path; Docker ares identical |

## Done — N64 throughput plan (2026-10-13, branch `plan/n64-throughput`)

Plan: `docs/plans/n64-throughput.md` (its checklist has each item's numbers). One
commit per item, each A/B'd on the `test n64` scene table against its parent.
Emulated N64 frame, ms, before → after: hub 76.1 → 39.4, green-hills 37.3 → 19.8,
lava-land 49.1 → 21.7, sky-tower 31.2 → 18.9, throne 43.4 → 16.0 (−39…−63%).

| Item | Evidence (frame, A/B on the parent commit) |
|---|---|
| Phase 0: `micro-*` perf scenes measure fixed costs (ungated; their work counters checked) | visible-draw setup 280 µs vs a 33 µs culled draw: per-draw cost first |
| 1a `TnlContext`: camera/light constants once per `set_camera`/`set_light` | culled draw 33 → 16 µs; frame neutral (layout) |
| 1b `TnlScratch`: T&L scratch owned by the backend, not cleared per draw | **−12…−15%** in every scene |
| 1c `MeshLayout`: meshes parsed once at register | `game` −13…−20%; frame neutral |
| 1d vertex fetch through `as_chunks` records (one bounds check per attribute) | **−5…−14%** |
| 1e tint quotients per draw, not per vertex (15 → 3 `div.s` per vertex) | **−8…−14%** |
| 1f batched submit + `/255` table | +3…+6% submit: **reverted**. Submit is 26 uncached rspq words per triangle |
| 1h no sin/cos for zero angles in `Transform3::matrix` | `game` −15…−18% |
| `N64_COST` recalibrated (twice) | scene totals within −4…+9% |
| 2a coins as billboards (output-moving: 3DS golden, work baseline) | coin T&L gone; throne −8.9%, two stages −4.9% |
| 1i `tessellate_with` was 60 KB: per-path functions + a `#[cold]` clip | **−4.5…−7.9%** |
| 2b block merge priced and deferred, 2c player merge skipped | ~0.1–0.5 ms per stage |
| 3a `split_policy`: depth splits only for fog, textures, translucency (output-moving) | **hub −17%, lava-land −30%, throne −45%** |
| 3b one reciprocal per projected vertex | −2.5…−3.5%; goldens byte-identical |
| 3c model-space lighting for rotation + scale draws (boxes under any per-axis scale) | T&L −11…−14% in four scenes; goldens byte-identical |
| 3d `Caps::max_3d_us_per_frame` (N64 50 ms) in strict mode; time instead of a triangle share in `model inspect` and the editor | tools; golden test for the strict panic |
| Phase 4 spike (desk): pin capabilities, preview divergence, ADR 0007 proposed | no microcode yet |

Every output-identical item kept the PC, N64 (pixel-exact) and 3DS goldens
byte-identical, with work counters equal. The two output-moving items (2a, 3a)
re-blessed the work baseline and the 3DS castle64 golden. Both were reviewed, and the
N64 hub, lava-land and throne frames were checked in one-off framebuffer dumps.

## Done — performance & stability pass (2026-10-13, branch `backlog/full-pass`)

It was triggered by "N64 runs at a deplorable fps, maybe the enemy" and "on 3DS the
models' vertices overlap the floor".

| Item | Evidence |
|---|---|
| Per-stage / per-model N64 profiling (`trino_core::perf`, `TRINO_PERF_SCENE/MODEL`, 5 deterministic `castle64::perf` scenes, VI-count clock check, exact µs conversion) | ares report every `test n64` |
| T&L scratch buffers initialized per draw, not per triangle | hub render 640 → 259 ms; goldens byte-identical |
| Batch sort by 8-byte keys with an explicit tie-break (all backends) | 259 → 190 ms; same order everywhere |
| newlib `mem*` instead of Rust's weak generic ones (link order, `check_mem_symbols`) | update −10%, T&L −1% (A/B on identical code) |
| **3DS depth bug**: all 3D through citro3d with per-vertex depth (`trino_3d_draw`, vertex buffer) instead of citro2d's one depth per triangle | new `occlusion` step **failed** in Azahar before, passes after (and on PC, ares) |
| castle64 declares its light every frame (it inherited the showcase's fogged light on consoles) | 3DS parity mean diff 24.5 → 0.6; hub 190 → 175 ms |
| Work gate: `perf_budget` pins every scene's T&L counters; `test n64` requires the ROM's counters to equal them | all 5 scenes equal on ares |
| Time gate: `tests/perf/castle64_n64.toml` ceilings (+20% frame, +35% stages — code layout moves a stage ~20%) | passes un-blessed |
| Calibrated `N64_COST` in `model inspect`, the editor budget HUD and the `test n64` table | ±11% per model, ±2% on 4 of 5 scenes |
| 3DS golden frame (castle64 hub, tolerance) + `n3ds_parity` (PC N3ds look vs Azahar) | local + CI replica (llvmpipe): mean diff 0.00 |
| castle64 characters and doors rebuilt in Blender (`tools/blender/castle64_models.py`, only visible faces; KayKit doorway 1068 → 75 tris) + bake fixes (COLOR_0 linear, vertex-cache order) | hub frame 174 → 88.5 ms, stages −3…−14% (same ROM code); goldens re-blessed and reviewed |
| Back faces rejected before clipping/splitting in `tessellate` | frames another −8…−17% (hub 76.2 ms, sky-tower 31.2 ms ≈ 32 fps); `emitted` and every golden identical |
| **N64 stack overflow** (present since the baked-scene step): the self-test stacked two ~22 KB `ShowcaseGame` frames past libdragon's 64 KB stack and hung at random. Each showcase step now runs out of line; `check_stack` fails the self-test above 60 KB | peak >64 KB → 47.6 KB; same ROM passed 4/4 runs (it had hung 4 times in a row before) |

Tried and reverted, because it was neutral or worse on the scenes: a per-vertex
projection cache with a no-copy fast path (±2%), compacting the hot loop with
`#[inline(never)]` (+3…+17%), and `opt-level = "s"` (worse). The enemy was not the
cause: a boar costs ~8 ms, and all game logic 0.3 ms.

## Done — October 2026 pass (branch `backlog/full-pass`, one commit per item)

| # | Item | Commit | Verified |
|---|---|---|---|
| 1 | Collision from scenes (`collider` component, `core::physics`) | 2cf6f36 | PC, ares, Azahar (showcase demo plays through) |
| 2 | Runtime entities (`EntityStore<N>`) | 2cf6f36 | PC, ares, Azahar |
| 3 | Bitmap text (`TFNT`, `draw_text`, sprite regions) | 84e1e75 | PC, ares, Azahar (`selftest::text`) |
| 4 | Blender toolkit validated (Blender 4.5 LTS, `cargo xtask blender smoke`) | 711e2bb | local Blender (not in CI) |
| 5 | Clip crossfade (`AnimRef::blend_to`) | 2124ba3 | PC unit tests, consoles type-check |
| 6 | Baked scenes (`TSCN`) + blob API + save data | a218bf7, 84e1e75 | PC, ares, Azahar (`check_baked`, `blob`, `save`) |
| 7 | Textured 3D (TXUV/TXID, all backends) | 94b2c66 | PC, ares, Azahar (quadrant pixel probes) |
| 8 | Budget HUD in the Game view | 314015c | PC unit tests + editor screenshot |
| 9 | Distance LOD (fake objects as far levels) | 31507ba | PC, consoles (TSCN round trip) |
| 10 | Billboards + particles | 9de9845 | PC, ares, Azahar (`selftest::billboards`) |
| 11 | Editor productivity (multi-select, arrange, palette, import, tabs, prefab editing) | bb4e5a7 | PC unit tests + kittest flow |
| 12 | Play here (scene runs inside the Game view) | 92d92a5 | PC + CI smoke (`TRINO_EDITOR_PLAY=here`) |
| 13 | Emulators in CI, VI dedither, emulator goldens | 32c8a3b, 063e0f2 | ares (native + Docker/lavapipe, golden pixel-exact), Azahar (native + container); GitHub run pending |
| 14 | Save data (`Platform::save_*`, framed) | 84e1e75 | PC, ares (EEPROM), Azahar (SD) |
| 15 | Positional audio, voices, stingers | 3bdb4cb | PC, ares, Azahar (`selftest::audio_checks`) |
| 16 | Smooth skinning (`SKW2`, opt-in) | 4530b41 | PC, ares, Azahar (`selftest::smooth_skin`); +3% host CPU worst case |
| 17 | Portals / cells (`core::vis`, `vis` component) | c386eb3, 3b2dd6d | PC, ares, Azahar (`selftest::portals`) |
| 18 | Standalone projects (`xtask new --standalone`, `trino-runner-pc`) | 2dd29fe, 3b2dd6d | temp-dir build/test/run (path + git source); console packaging → P1 #3 |
| — | Hygiene: N64 frame timing (`TRINO_PERF`) | 429c246 | ares |
| — | Hygiene: editor UI harness (egui_kittest 0.35) | 429c246 | PC (GPU) |
| — | Hygiene: `rust-version` workspace warning | 2dd29fe | gone |

Deviations from the original wording, on purpose:
- **Item 13.** The emulator golden uses **ares** framebuffer dumps, not mupen64plus.
  ares is the reference emulator, and its parallel-RDP is bit-exact.
- **VI stage.** Only dedither changes pixels, because coverage is always full without
  RDP AA (see P1 #6).
- **Item 18.** crates.io publishing was not done (P1 #4).
