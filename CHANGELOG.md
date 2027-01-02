# Changelog

What a game has to change when it moves to a newer engine, what behaves differently without a change
on the project's side (and how to keep the old one), and what it gains. Newest first. The decisions
behind each entry are in [docs/adr](docs/adr/), the notes of each release in `docs/releases/`.

## Unreleased

### Has to change

- **Scenes exported to Rust are written again** (PC and Web, ADR 0128, GitHub #372):
  `SceneNode` and `Entity` have one more field, `mask`. Run `cargo xtask scene export` again;
  code that builds either by hand on the PC or the Web adds `mask: None`. The consoles' structs
  are as before.

- **A loop that waits for the warm-up hangs a browser** (Web,
  [ADR 0113](docs/adr/0113-pipelines-at-first-use.md), GitHub #417). `precompile_status()` now
  moves only between the browser's tasks. A game that waits for it inside one frame, drawing or
  not, never gets out:

  ```rust
  // Never ends on the Web:
  while !r.precompile_status().is_done() { r.begin_frame(Color::BLACK); r.end_frame(); }
  ```

  Look at it once a frame instead, or ask with `request.blocking()` where the wait is wanted.
  The PC and the consoles are as before.
- **Mirrored models: triangles inside out, winding, negative scale** (PC and Web,
  [ADR 0081](docs/adr/0081-any-scale-and-mirror.md)). A draw whose matrix has a negative
  determinant (a scale negative on one axis, or on all three) is now rewound by the engine where
  `Caps::any_scale` is true: the PC's native profile and the Web. A game that reversed the
  triangles itself is wound twice there, and shows its inside. On the N64, the 3DS and the PC's
  console profiles nothing changed: there the game **still** has to do it.

  Look in the game's code for:
  - two indices swapped (`swap(1, 2)`, `[a, c, b]`) when a determinant or a scale is negative;
  - a second, reversed copy of a mesh picked for the mirrored side;
  - `double_sided: true` set only to hide the fault.

  One condition keeps one code for every target:

  ```rust
  // `m` mirrors, and this target draws it as it is wound.
  let by_hand = m.mirrors() && !r.caps().any_scale;
  let model = if by_hand { DOOR_REVERSED } else { DOOR };
  r.draw_model_matrix(model, &m, Material::VertexLit, &params);
  ```

  Vertices the game mirrors itself and draws with a plain matrix are not affected: keep reversing
  those everywhere.
- **Export scenes to code again** (`cargo xtask scene export`): `SceneNode` has a new field, `light`,
  that code exported before doesn't write, and every module now has `LIGHTS`. `Entity` has the field
  too: build one with `..Entity::EMPTY`. Scene files (now v11) and prefabs (v9) from before load as
  they did, and baked scenes without a light are the same bytes.
- **`trino_render_wgpu`'s `MAX_DYNAMIC_DRAWS` is gone.** The limit is a setting now:
  `Renderer::set_dynamic_mesh_limit`, 256 unless asked
  (`trino_core::dynamic_mesh::DEFAULT_MESHES_PER_FRAME`).
- **`LinearLight` has two more fields, `cone` and `sky_table`, and `LinearPasses` one, `sky_table`**
  (ADR 0089). A literal that names every field ends in `..LinearLight::DEFAULT` now
  (`..LinearPasses::default()`). A scene exported as Rust with a `linear_light` is written again with
  `cargo xtask scene export`. The picture doesn't change. `LocalFalloff::cone` is gone:
  `ConeFade::Falloff.at(t, falloff)`, `t` from the outer angle's cosine (0) to the inner one's (1).
- **`ShadowSettings` has one more field, `normal_bias`, and `PrecompileRequest` one, `linear_blend`.** A
  literal that names every field ends in `..ShadowSettings::DEFAULT` or `..PrecompileRequest::EVERYTHING`
  now. A scene exported as Rust with `shadows` is written again with `cargo xtask scene export`. The picture
  doesn't change.

- **`trino_scene::Transform` and `TransformOverride` have one more field, `quat`** (ADR 0096). Only a
  tool of the project that builds scenes in Rust sees it: end a literal in `..Default::default()`, and
  turn an entity with `Transform::set_rot`.
- **`trino_scene::PropsComponent` and `NodeProps` have one more field, `enabled`; `Entity` and `Override`
  one, `blocks`; `DrawItem` one, `more_props`** (ADR 0097). Only a tool of the project that builds scenes in
  Rust sees it: use `PropsComponent::new(kind)`, `Entity::new(name)` and `..Override::default()`, and read
  `Entity::blocks()` and `DrawItem::blocks()` where one read `props`.
- **`PropValue`, `PropKind` and `trino_scene::PropValue` have more variants, and `FieldSchema` three more
  fields** (ADR 0098). Only code that matches on every type of props, or builds a schema in Rust, sees it.
- **`trino_scene::Override` has four more fields, `Prefab` one, `base`, and `ColliderOverride` is an alias of
  `Swap<ColliderComponent>`** (ADR 0103). Only a tool of the project that builds scenes in Rust sees it: build
  a prefab with `Prefab::new`, and put it in a library with `Library::insert_prefab`, which works out its
  variants. `Library::apply_overrides_to_prefab` returns a `Given`, whose `unfit` and `stale` name what is in no
  file, `kept` what stays on the instance and `breaks` what leads nowhere from now on, and refuses a change that
  names something outside the instance.
- **`trino_scene::Entity` and `DrawItem` have two more fields, `particles` and `camera`** (ADR 0107). Only
  a tool that names every field of one of them has to change: end the literal in `..`.
- **`SceneError` has one more variant, `BadTables`** (ADR 0107): what `BakedScene::validate_tables` says of a
  damaged table of effects or cameras. Only code that matches on every error of a scene sees it.
- **`DynamicMesh` has one more field, `keep`** (ADR 0095). A literal that names every field ends in
  `..DynamicMesh::new(vertices, indices)` now. The picture doesn't change.
- **Export scenes whose models have a material per submesh again** (`cargo xtask scene export`):
  `SubmeshSurface` has one more field, `layers` ([ADR 0121](docs/adr/0121-surface-maps.md)). The
  compiler names the file. Written by hand, start from `SubmeshSurface::of(&params)`. Baked
  scenes are the same bytes.
- **`Caps`, `QualitySettings` and `PrecompileRequest` have one more field each** (`surface_maps`, `surface`,
  `surfaces`; ADR 0121). A literal that names every field ends in `..` a default now. The picture doesn't
  change.
- **A model's collision mesh follows its model's asset groups** (consoles,
  [ADR 0035](docs/adr/0035-physics-2.md)). On the N64 and the 3DS a grouped model's
  `collision/<name>` is read with `Platform::group_blob` once the group is loaded, and
  `Platform::blob` finds only a boot model's. It is baked on every platform as before,
  whatever the model's `platforms` say.
- **`ShadowSettings` has two more fields, `cascades` and `cascade_split`, `QualitySettings` one,
  `shadow_cascades`, and `PrecompileRequest` one, `cascades`** (ADR 0135). A literal that names every field
  ends in `..` a default now. A scene exported as Rust with `shadows` is written again with
  `cargo xtask scene export`. The picture doesn't change.

### Changed

- **A decal stays on a marched wall's stones** (PC and Web, ADR 0129 §8, issues #373 and #366): a
  decal cut from a wall whose material marches a height map marches it too, at the same depth,
  instead of lying flat over the relief. Nothing to change: the next bake does it. Over layered or
  palette relief or a see-through wall, and with an unlit or layered decal material, it still lies
  flat, and `scene check` now says so.

- **A scaled, sharpened picture costs less** (PC and Web, ADR 0023, GitHub #381): with post-processing on and
  the 3D drawn below the window's size, the tone map runs once a texel and not five times a pixel. Medium
  under dynamic resolution saves about 1.1 to 1.4 ms at 1080p on an integrated GPU, and the picture moves by about 1 of 255.
- **A mesh floor is no higher than the mesh** (GitHub #361, #375). `MeshInstance::support` (and
  `FxMesh`'s) took a sloped triangle's plane at the uphill corner of the body's footprint, even
  past the triangle's edge: on cobbles the body floated up to 4 cm over what is drawn. The height
  is now no more than the highest point of the triangle under the footprint (a difference under
  1 mm is left). A body on a sloped mesh stands a little lower near edges; a recorded run over mesh colliders ends on another hash (record it again).
  Boxes and ramps are as before.
- **A `run` follows a mesh ground** (GitHub #370): its pieces stand on a `collider: Mesh` below the
  path, not only on boxes and ramps. A scene with a run over one places those pieces on it now.
- **The PC reads an asset group on a thread of its own** (GitHub #380). A load took frames of 80 ms on a level's
  first step; a frame now uploads what is ready, one asset at a time, and stops at the budget.
- **A surface without a parallax costs what it did before parallax** (PC and Web,
  [ADR 0122](docs/adr/0122-parallax-occlusion.md), GitHub #381): the march is in the shaders of
  surfaces that have one alone, and its pipelines are built only once one is seen. A parallax
  surface first drawn after a background warm-up draws flat for the frames until they are in.
  After a blocking one its first frame compiles them (`PrecompileAtBoot::Blocking` too): call
  `Renderer::surface` with a level's parallax surfaces at load, then warm up blocking.
- **A level that loads under a loading screen or a story's panel is warmed for its own light** (PC
  and Web, [ADR 0123](docs/adr/0123-surface-palettes.md), GitHub #380). The pipelines of its palettes and
  grounds followed what frames drew with, and a frame of 2D alone drew with no light: the level's first
  frame compiled them. Now its request counts (`with_linear`, `with_cascades`); the scene player names
  its scene's cascades and surfaces, and so does the old street's game.
- **The base N64 self-test has more heap to spare** (GitHub #381): 52 KB at its tightest
  with everything of this release, against a floor of 32 KB. Its steps are built by size and the
  probes no N64 reaches are left out of the ROM; no golden or ceiling moved.
- **An editor window nobody touches shows a file changed on disk at once** (GitHub #381). It
  drew the change at its next input. The file watchers ask for the frame; an idle editor still
  draws none.
- **The scene player (`TRINO_SCENE`) loads the scene's asset groups** (GitHub #381): what it
  `requires`, and its cells' as they come into view. A grouped model drew nothing there.
- **`cargo xtask scene budget` counts the blob and planar shadows the frame draws** (GitHub
  #381). A caster with no receiver under it (a slope) or whose shadow is out of sight was
  counted, and on the N64 charged, though the consoles draw nothing for it. `--json` has
  `shadows.undrawn`.
- **A variant's `visible: Some(false)` takes an entity's look, not its collider** (GitHub #381,
  [ADR 0009](docs/adr/0009-platform-aware-authoring.md) §1: only `disabled` removes gameplay).
  Until now the platform lost the collider and the character too, and a floor hidden on the N64
  let the player fall. A hidden entity with one now stays there as a node without a model, which
  references still name; its cells, portals, props, lights and sounds leave as before. To take
  the collider away too, use `disabled: true`. An entity's own `visible: false` is unchanged: it
  is out everywhere.
- **`cargo xtask scene check` checks the platforms the project builds** (GitHub #381):
  `trino.toml [project] platforms`, pc, n64 and 3ds without that field. A project for the PC and
  the N64 is no longer asked for 3DS variants, and a model for `platforms = ["pc"]` needs no
  `disabled` on the others. The editor's Problems tab follows. A folder without a `trino.toml`
  (the engine's own) is checked for all.
- **`cargo xtask scene shot` bakes only what changed** (GitHub #381). It baked every asset, and
  measured every `auto` texture, at each call. It now skips an unchanged bake as the editor does;
  `--json` says `"bake": "up to date"` or `"baked"`, and `TRINO_BAKE=full` bakes it all.
- **A portal finds its cells in its own instance first** (every target, GitHub #360). A prefab
  with rooms and a doorway, placed twice, joined the second doorway to the first house's rooms;
  each now joins its own. A name that only fits outside the instance resolves as before, and a
  name that fits two cells is a problem said with the portal's name.
- **An entity's level of detail holds on for 10 % of its distance** (every target,
  [ADR 0132](docs/adr/0132-levels-of-detail-made-by-the-bake.md)) where the game keeps what was drawn:
  `EntityStore::draw_in_opts` and `draw_nodes_opts` with `LodStates`. The level drawn starts 10 % nearer
  until the object leaves it, so a camera that breathes at a start no longer flips the mesh. `draw`,
  `draw_in`, `draw_nodes` and `SceneNode::lod_from` ask nothing of the past and pick as before.
- **Ambient occlusion under MSAA costs about 1 ms more than without, not about 5** (PC,
  [ADR 0137](docs/adr/0137-ambient-occlusion-under-msaa.md), GitHub #310). Its passes read
  one single-sampled copy of the depth instead of the multisampled one. Above 540 lines some open
  pixels are up to 3/255 brighter (the old upsample rounded them down); below, the picture is the
  same. `SceneMemory` has a new field,
  `ao_depth`. Switching MSAA off and on no longer leaves the post stack's occlusion and shadow
  composite on the old depth.
- **A pipeline is built at its first use, not with its whole family** (PC and Web,
  [ADR 0113](docs/adr/0113-pipelines-at-first-use.md), GitHub #417). The picture doesn't change. A
  renderer is made with two pipelines instead of some twenty, and a frame builds what it draws. A
  PC host with `TRINO_PRECOMPILE=off` builds each variant in the first frame that draws it.
  `set_msaa` no longer builds the multisampled twins as it switches: each comes with its first
  draw, or with the warm-up.
- **A warm-up follows what the frames use** (PC and Web, same ADR). What a request couldn't name
  (the post stack turned on later, linear light, linear blending, a 32-bit scene) compiles the
  pipelines the first frame binds, and the rest of those families in the background.
  `precompile_status()` can show new work after it was done. A game that wants none of it in a
  frame still asks ahead (`with_linear`, `with_linear_blend`, `with_precision`).
- **The Web's warm-up waits for the browser** (same ADR). After a frame it hands over one pipeline,
  or one pass that is no family, and the next once that one is compiled, so a frame no longer waits
  behind the whole queue. `precompile_status().done` counts what was compiled (see Has to change).
  However fast the browser compiles, that is one a frame at most: `EVERYTHING`, 239 pipelines in
  castle64, takes about 4 s at 60 Hz. Ask for `CURRENT` there.
- **`WebConfig::precompile` is `CURRENT` now, not `EVERYTHING`**, and it is asked for when the
  first game frame is due, after the quality calibration (a host of its own that never calls
  `WebHost::frame_due` gets no boot warm-up). What the game asked for before `run` stands. A
  preset changed in a menu is followed (above); a loading screen for it calls
  `Renderer::precompile`. For the old request: `config.precompile = Some(PrecompileRequest::EVERYTHING)`.
- **A scene with a material on each submesh bakes** (GitHub #427): the scene bakers now know the
  submeshes of each model (`model::bake_scene_with_bounds` takes the counts). A `materials` list shorter
  than them, which baked before, is now refused as `scene check` already reported it.
- **Play in the editor asks the project's game to open the open scene**
  ([ADR 0100](docs/adr/0100-play-the-game-on-the-open-scene.md), GitHub #328). A game that does not read
  the request starts as it did. To take part, see `Platform::play_link` under New. The arrow beside Play has the game from
  its own beginning, as before, and the button repeats the last choice in that project.
- **A running game reloads what the editor has already baked.** Both bake into `target/assets/pc`; the one
  that came second found nothing to write and did not reload. Two programs that bake into one folder now
  also take turns, and a baked file is replaced whole.
- **A program that prints without end no longer fills the editor's memory** (Play, Run in Browser): the
  Console counts the lines it does not show. Output that is not UTF-8 is read on: it closed the pipe, and
  the game died of its next line.
- **The editor saves over nothing it has not shown you**, in every scene and prefab (GitHub #333 and #337,
  [ADR 0105](docs/adr/0105-levels-in-several-files.md)). When a file changed on disk and the editor had not said so,
  Save, Save All or the one offered when a tab or the window closes stops and says why; asked again, it writes yours
  over it. The same holds for a text refused over unsaved edits once they are undone: the document counts as
  unsaved, the editor says that the file has changes it does not show, and written again it is loaded (it passed for
  one already loaded). Play, and going back from a prefab, never write over such a text. A file that cannot be read
  (conflict marks, for example) is not written over by a save: mend it or delete it; with no edit of yours in it, it
  holds back no other file. The exceptions are Recover, whose question says that it replaces the file, and a file
  that the editor's own save left half written. A prefab with such a file is not opened, and nothing that changes a
  prefab from the scene (Make Prefab, Apply overrides, Edit parts) writes over one. A file deleted or changed outside
  and not loaded makes the document unsaved, and closing asks where there is something a save could write.
- **A draw whose texture blends goes to the GPU T&L where no order shows** (PC and Web,
  [ADR 0016 §15](docs/adr/0016-pc-hardware-tnl.md)): a flat mesh, or a convex one drawn from one side,
  that nothing else translucent stands among. The order is the one it was; a channel may differ by the
  GPU path's rounding. What stays on the CPU path is still counted as `TextureAlpha`.
- **The editor's save keeps a file's comments and layout** (ADR 0092 §5): it changes only
  what was edited, and an entity that moves in the list takes its comments along. A file of an older
  version changes its number in place. Comments a save can't keep are listed in the Console.
- **The editor works on projects of thousands of assets** (ADR 0111): with 5,000 models and the Assets
  tab open a frame used to lay out every card, and opening the project drew a picture of every model
  for minutes. Now the tab lays out the cards in view, their pictures are made when they are shown, and
  a mesh goes to the graphics card when a view draws it. The tab does what it did.
- **The Scene view can be read on any level** (#415): a switch on its bar (L) draws it under a plain
  light at the camera in place of the level's lights, shadows, fog and post-processing, and another (I)
  hides the pins of empty entities, the selected ones aside. Both are kept per project, in no scene
  file.
- **A click in the Scene view takes what is drawn under the pointer** (#414), not the nearest box: a
  long model across the view, or a room around the camera, used to take the click meant for something
  inside its box. A click again at the same place takes the next thing behind (an instance, then its
  part, then what is behind it). A pin or an icon still wins inside its own circle, and box select is
  as it was. The thing under a pointer at rest is found once, not every frame, and none is looked for
  while the view moves or the game runs in it.
- **A project of many asset groups shows its Assets grid**: a few dozen group chips wrapped into rows
  that pushed every card off the tab. They scroll now, and leave a row of cards.
- **An asset in a folder is found in the manifest**: its table is `[models."set/rock"]`, quoted, and
  an edit of it (a drop on a group chip, a setting in an inspector) used to answer `model `set/rock`
  not found in the manifest`. A table of `[models.set/rock]` never was TOML.
- **An edit never leaves a manifest that would not load** (the editor, dropping a file to import it and
  new placeholders included, `cargo xtask assets group` and `unity import`): the result is read before it
  is written, and refused with what is wrong when it would not load or would change another entry; a
  refused import leaves no copied file, and no import writes over a file already there: the same bytes
  are declared as they are, others are refused. A manifest that is not TOML is refused at once with the line; one
  that already did not load can be mended an edit at a time. A header with a comment after it and a value
  written over several lines are read as such, and a manifest that is a symbolic link stays one.
- **The editor works on scenes of ten thousand entities** (ADR 0099): one used to take over a minute to
  open, three and a half to save and a fifth of a second for each frame of a drag; now it opens in a
  tenth of a second, saves in a third, and a frame of a drag of one entity takes 4 ms (20 to 38 ms when
  the drag moves the whole level). Files, undo and what is on screen are the same. In a scene
  of more than 200 entities the platform budgets follow an edit a moment after it, and the pin of
  what is selected is drawn over the others.
- **Play, and going back from a prefab, never replace another program's changes** (editor, GitHub #333).
  Both save on their way. When that save is refused or fails, it is said on the screen and nothing else
  happens: Play used to say it in the Console alone and start the game with the file as it was. Nor does
  Play start with nothing to save while a file of the scene, a part's too, has a text that is not on the screen.
- **Save All goes on when one document cannot be saved** (editor): the others are, and the comments they
  lost are listed.
- **Array in the editor refuses a prefab's root**: a prefab has one, and the copies were not saved.
- **An undo in the editor selects the entity that was active before the edit** (GitHub #333). It kept the
  place the edit left selected, where another entity may be. The rest of the selection is dropped, as before.
- **Taking an entity out keeps the comments over it that are about none** (an empty line after them) also
  when the next one is on its line: the save wrote the whole file again, without its comments.
- **A number box that is clicked and left changes nothing** in the editor: it used to store the value
  again, inside its range and rounded to the decimals shown.
- **`cargo xtask scene export` fails when a prefab, a material or the props schema doesn't load**, as
  `scene check` and the bake do.
- **`cargo xtask scene check` with no file named reads the scenes in subfolders of `scenes/` too**: a
  mistake there passed unseen (GitHub #335).
- **A stereo `[music.*]` master now bakes in two channels on the PC and the Web** (ADR 0074, GitHub
  #197). Before, it was averaged to mono without a word. The track sounds as its file does, and its
  baked bytes are about double, as are the samples it holds in memory (an `.ogg` that ships as it is
  keeps its file's size). To keep a track as it was,
  mono and at its old size, add `mono = true` to its entry in `assets/manifest.toml`. Sound effects,
  the N64 and the 3DS bake the same bytes as before.
- **On the PC, a sound that loads whole is kept in 16 bits** (ADR 0077, GitHub #269): half the
  memory. Its samples move by at most half a 16-bit step per voice, under hearing; the bytes are not
  the old ones, so a test that compares the mix bit for bit needs a new reference. Streams, the Web
  and the consoles don't change. Samples handed over with `upload_sound` or `upload_music` stay as
  they were given.
- **On the PC, a one-shot asked for while there is no output device is not born** (ADR 0075, GitHub
  #269): `play_sound`, `play_sound_with`, and `play_voice` without a loop, which answers a voice that
  has already ended. Before, they waited and came out all at once, or never. Loops and music still
  start and wait. A test that counts voices on a machine without a sound card (a CI runner) uses
  `PcAudio::new_offline`.
- **On the PC, a lost output device is opened again** (ADR 0075), and the sound goes on from where it
  was. Before, the game stayed silent until it was started again. This needs cpal 0.18.2.
- **With captions on, the music controls reach the backend** (ADR 0075 §4): a crossfade fades and
  `pause_music` pauses. Before, `Captions::wrap` cut the first and ignored the second. The N64 keeps
  the old way.
- **A library of the bake replaced through `paths` is always seen** (ADR 0064, GitHub #250) when the
  key is in a cargo configuration file: also one below a published library, and with the engine as a
  git dependency. Before, an edit to such a library kept the old assets until `--full`. A project
  without the key bakes as before.
- **A PC without a Vulkan driver starts** (Linux, wgpu's OpenGL backend): a native-profile game panicked
  at its first pipeline that reads the scene's depth (`textureLoad` from depth textures is not
  supported in GLSL). It now goes the way WebGL2 goes: the same picture, without MSAA.
- **A mouse click shorter than a frame reaches the game** (PC and Web, ADR 0045 §4, GitHub #291):
  its button is down for one frame, where it was pressed, and up in the next, where it was let go.
  Before, it was lost. Several between two frames are one, and a lost focus cancels one the game
  hasn't seen. A pad button tapped between two frames of the PC reads down once too (the browsers
  give a pad's state only, so there it is still lost). Longer clicks read as before.
- **A shadow caster with vertices and no triangle no longer panics** under a lamp marked with
  `set_light_shadows` (PC and Web): it casts nothing.
- **On the Web a model's vertices go to the GPU with its first draw**, not as it loads
  ([ADR 0091](docs/adr/0091-web-memory.md), GitHub #287): what a level loads and does not show takes no
  video memory. Pictures don't change; a frame that shows many new models takes longer. A game with a
  loading screen can call `trino_core::preload_model(r, model)` behind it.
- **On the Web a group's bundle leaves memory once the group is up**, and a lost WebGL2 context comes
  back: both read the file again through the browser's cache when they need it. A group loaded again
  therefore takes some frames, and a page that drives several frames inside one browser task never
  sees it ready; `WebConfig::keep_bundles = true` keeps the old way. What the game and the player had
  set on the renderer comes back with it; the picture of a render target does not, until it is drawn
  again (the ADR's §2).
- **A marked lamp's shadow costs an integrated GPU much less** (PC and Web, ADR 0084, GitHub #265): the
  same picture, with half the shader's registers.
- **A package holds each texture once** ([ADR 0093](docs/adr/0093-package-sizes.md), GitHub #309). A
  group's bundle on the Web has the KTX2 file and no longer the raw pixels beside it; a PC package has
  the BC blocks and no longer the RGBA8 master (`[pc] profile = "3ds"` has the master and no blocks).
  Nothing to do, and the pictures don't change: a browser or an adapter without compressed textures
  decodes what is there, as before. A tool of the project that reads a PC package's
  sprites finds `LoadedSprite::rgba` empty for blocks alone (`pc_pixels()` decodes them), and a
  `LoadedSprite` written field by field has a new one, `alpha`. `BakeOptions` has a new one, `blocks`.
  On the Web, publish `trino.wasm` and the group files (`.tbnd`) together: a page left open from before
  has to be reloaded, or it misses textures of the groups it loads from then on.
- **The occlusion over a linear scene moves by up to 4/255** (PC and Web, `LinearBlend::scene`
  with a post stack, [ADR 0090](docs/adr/0090-cost-of-a-linear-frame.md) §5): most on dark colors under
  a strong occlusion. It darkens the light where it lies. Every other frame keeps its bytes.
- **The opaque draws of a batch go from near to far** (PC and Web, ADR 0090 §6): the picture is the
  same and less of it is shaded twice. A frame may take a few more draw calls. Of two opaque
  surfaces at exactly the same depth, which one shows may now change as the camera walks (a flicker):
  give the one that should show `DrawFlags::DECAL` or `with_order(1)`.
  `with_order` now counts among opaque draws too: a sky or a sea at a high order is drawn last.
- **The trace's GPU zones `ao`, `post` and `shadow map` are now their parts** (ADR 0090 §8): `ao raw`,
  `ao blur`, `ao apply`; `bloom`, `speed blur`, `composite`; `sun map`, `lamp maps`, `shadow apply`. A
  script that reads the old names has to change.
- **A `Renderer::precompile` made while another runs waits behind it** (PC and Web, ADR 0031, ADR 0090
  §4, GitHub #307) instead of finishing it in that frame, and one for the other precision takes the
  queued passes of the first off. `PrecompileMode::Blocking` still returns with everything built.
  `precompile_status` covers every request, and its `total` may grow when a waiting one is planned.
- **A caster that stays still costs the sun's shadow map no vertex work and no upload** (PC and Web,
  [ADR 0025](docs/adr/0025-shadows-per-tier.md) §14, GitHub #308), with or without a `normal_bias`. The picture
  doesn't change. The video memory for it is in `VideoMemory::buffers` and bounded by a new field,
  `MemoryPolicy::shadow_casters` (64 MB; 16 MB on the Web): a policy that names every field ends in
  `..MemoryPolicy::KEEP` now. `PcFrameTimes` has `caster_bytes` and `caster_draws`.

- **Saving a scene that has `post` and no tonemap keeps its comments** (editor, GitHub #345). It was
  written whole, like any scene with a `r#None` in it. So does a file that starts with `#![enable(..)]`.

- **The editor's views draw a model's `materials`, one for each submesh, and its liquid** (GitHub #336).
  They drew the first material on all of it. An asset dragged over the Scene view shows where it will land,
  and one dropped on a row of the Hierarchy is no longer lost.

- **`scene shot` and `access shot` draw a model's `materials`, one for each submesh**, and its liquid, as the
  scene player does. They drew the first material on all of it. `access shot` also gives a scene the
  semantic colors of `--cvd` and the outlines of `--contrast`.

### New

- **`scene budget --camera <entity>`** (GitHub #364): the frame from a camera entity of the
  scene, or from `x,y,z:x,y,z` (eye, target), also in `--json`. `old_street_shots` draws and
  times any camera named in `TRINO_STREET`. The `environment-art` skill gained `review.py`: a
  `.glb` in, its black shape, its face sides and the model over its drawings out.

- **A material says when its draws are drawn** (PC and Web, ADR 0090 §6, GitHub #381):
  `order: -8..7` in `*.material.ron` (0 unless set) is `ModelParams::with_order` for the models
  that wear it. Give `order: 1` to what surrounds the camera and is mostly hidden (a sky, a far
  ring, the ground): the same picture, shaded only where nothing covers it. The consoles ignore
  it. No format change: exported and baked scenes already carried a draw's order.

- **Surface palettes: one material for a district** ([ADR 0123](docs/adr/0123-surface-palettes.md), GitHub
  #367). `assets/surfaces/<name>.palette.ron` names up to 16 surfaces; each vertex picks one (`_ENTRY`, `_SURF`
  or the second color set), with dirt and occlusion beside it, and the PC and the Web blend them by height,
  tinted per instance (`palette_tint`) in one draw. The consoles draw each surface's mean color.
  A palette material takes `parallax`, which marches the palette's own heights. `cargo xtask palette
  list|inspect|check`. A model without a palette bakes byte for byte as before. A palette that only
  models left out of the PC and the Web by `platforms` name is not baked for them. `access check` asks no
  color-vision icon of a `palette_only` sprite, which is never drawn as one.
  `kit check` holds a kit's `palette` to its parts' palette models, and `model inspect` lists the surface
  masks of a glTF that names no palette.
  The editor edits the file too (Assets › Materials): surfaces added, removed and retextured by picker or
  drag, their numbers and tint groups, with undo and redo. It writes over the file's own text, comments
  kept, and not while the file's validation refuses the change.
- **Ground layers** (the same ADR, GitHub #188): a fourth slot, world and triplanar projection and a waterline
  in a material's `layers`. They are in the shaders of the materials that use them alone: other
  surfaces compile to what they did.
- **Static merging and proxies** ([ADR 0134](docs/adr/0134-static-merging-and-proxies.md), GitHub #378):
  `static: true` on an entity (inherited) lets the bake join pieces of one material into one mesh per cell or
  square of the ground: on the N64 and the 3DS while the memory budget lasts, on the PC and the Web only where
  the scene's draw calls drop (many different small pieces). `scene budget` prints every decision. `proxy: Auto`
  draws the static pieces of a building as one light mesh from afar. `merge: Never | Always` overrides,
  `[products] merge_kb` caps the generated meshes of a scene. A scene without `static` bakes the same bytes as
  before. A static piece with
  nothing else on it leaves the export: a game that finds it by name keeps it not `static`, or tags it.
- **Painted masks per placed instance** ([ADR 0128](docs/adr/0128-painted-masks-per-instance.md),
  GitHub #372). Dirt, occlusion, wet and a surface entry painted on one placed copy of a model: the
  editor's brush (B in the Scene view), `cargo xtask paint fill|info|transfer`, or `auto_masks` on an
  entity (from the ground under it and its neighbours). The PC and the Web draw one mesh with a mask per
  copy, each painted copy a draw of its own (on the CPU T&L where the model has no surface palette); the
  N64 and the 3DS get a copy of the model with vertex colors, counted by `assets report`. Over a palette
  model the paint changes the surfaces the palette draws; a burned palette model with no paint draws its
  palette on the PC now. `Renderer::set_draw_mask` is a default method. A scene
  with nothing painted bakes the same TSCN bytes (exported Rust code gains the `mask` line).
- **Relief edges: a model's outline broken by its stones** ([ADR 0124](docs/adr/0124-relief-that-breaks-the-outline.md),
  GitHub #368). `relief_edges = { material = "materials/stone", width = 0.25, divisions = 6, angle = 40 }`
  on a `[models.*]` entry has the bake cut a strip along the model's sharp edges and push it in by
  the material's height (`maps.height`, `relief_mm`): mesh data, so shadows, ambient occlusion and
  picking see it. The middle of a face stays flat (that is parallax's), kit borders and `snap.*`
  sockets stay put, levels of detail are cut without it, and a console has no strip unless
  `divisions` names it (`n64`, `3ds`); the PC's console profiles draw the console's. `model inspect`
  and the editor (Model › Relief edges) count the triangles, and `model inspect` says when a closed
  piece with no `snap.*` socket would leave a groove. A project without the key bakes the same
  bytes. Its material may have a `parallax` for the
  middle: on the PC and the Web the bake leaves the march only what the strip did not move
  (TMDL's new `RLFW` section; not on skinned models — `scene check` and `model inspect` warn
  when one is drawn under `parallax`; merged clusters and burned decals keep it),
  and `SurfaceVert` gained a `march` field.
  Tools that build `ModelDecl` or `ModelOptions` field by field
  have new fields (`relief_edges`, `relief_source`, `relief`).
- **Parallax occlusion mapping** (PC and Web, [ADR 0122](docs/adr/0122-parallax-occlusion.md),
  GitHub #366): `parallax: (depth_mm: 40)` in a material gives a wall its depth from the height map or
  the layers: joints hide behind stones, and at the Ultra preset the stones shade them. It fades with the
  distance, can write its depth (`write_depth: true`) so that what stands on the ground sits in it, and
  `TRINO_VIEW=steps` shows its cost per pixel. A surface without `parallax` draws what it drew. Medium
  preset: one shift; High: the march; consoles draw the surface flat.
- **Projected decals** ([ADR 0129](docs/adr/0129-projected-decals.md), GitHub #373).
  `decal: Some((material: "materials/x", size: (w, h, d)))` on an entity cuts the material onto the
  `static` models inside that box when the scene is resolved: one mesh for each order, material and
  cell, on every target, with no projection at run time. A `decal: true` material dropped on a wall
  in the editor makes the entity. Decals born while the game runs and decals on moving things are
  not there, and a door's leaf (`leaf:<portal>`) receives none. A scene without `decal` bakes the
  same bytes, but for an entity with `shadow: (unshadowed: true)`, whose mark the bake now keeps.
  Six marks come with it (leak, damp foot, soot, crack, moss, paint wear; `materials/decal-*`,
  group `decal_marks`): 1024 px wide with soft alpha and normal maps on the PC and the Web, small
  copies on the consoles. The Inspector's platform budgets count the decals.
  `assets check` and `scene check` say when a decal's texture is in a group the scene does
  not load (it would draw white); dropping a decal material adds the group to `requires`.
- **Illustrated story scenes** ([ADR 0136](docs/adr/0136-story-scenes.md), GitHub #380):
  `stories/<name>.story.ron` with panels of layers, a camera, a caption, a voice and music, played by
  `trino_core::story::StoryPlayer` on every target, also over the load of a level. `cargo xtask story
  check|shot|play` and the editor's Story tab. A game that plays none pays no story code on the console.
  `StoryPlayer::set_hold` keeps a story up while the game prepares more, like a level's pipelines.
- **`Platform::load_group_for` / `unload_group_for`** with a `GroupHolder`: a group is held by each who asked
  for it (the game, `CellGroups`, a story) and freed when the last lets go. A story's groups are read ahead of
  the others; a loader sets what it was reading aside and takes it up afterwards. A platform of your own keeps
  working (the defaults load in order and unload at once). So a group you asked for with `load_group` stays
  until your own `unload_group`, even after `CellGroups` that streamed it lets go.
- **The old street after the environment art** (GitHub #361): surface maps, levels of detail, trims,
  kit runs, projected marks and house A's broken corners, cascades, AO Low and a warmer ground.
  [docs/OLD_STREET.md](docs/OLD_STREET.md) has the baseline beside it, what each feature costs and
  what is still over 16.6 ms at 1080p High.
- **Walking into a house** (GitHub #361): `examples/old-street` is a game that walks from the old
  street into house A and back, on the character controller, with the door waiting for its room and a
  versioned recording that ends on one hash. `TRINO_GAME=old-street cargo run -p trino-app-pc`;
  [docs/OLD_STREET.md](docs/OLD_STREET.md), "Walk it".
- **Sun shadow cascades** (PC and Web, [ADR 0135](docs/adr/0135-sun-shadow-cascades.md), GitHub #379):
  `ShadowSettings::cascades` (2 to 4, or 0 for the quality preset's) splits the sun's map by view depth, so a
  shadow is sharp next to the camera and the far buildings still cast. The maps are kept while they hold,
  and above Low a moving caster is drawn over the kept depth of the still ones.
  In a scene, `environment.shadows.cascades`, which a baked scene carries too (TSCN v28, written only for a
  scene that sets it: an older engine refuses that blob). The default of 1 draws as before; a preset caps the count
  (Low 1). Consoles keep their blobs and planar shadows.
- **An impostor takes a material** (GitHub #376, ADR 0132 §7): `material` and `materials` in an
  `*.impostor.ron`, `--material` on `cargo xtask impostor new`. A material edited, moved to another submesh
  or naming a texture no `[sprites.*]` declares is told.
- **A `Surface maps` row on the graphics page** (GitHub #365): `GraphicsOptions` has one more row on the PC
  and the Web, so its panel is a line taller there. The consoles' page is as it was.
- **Modular kits** ([ADR 0126](docs/adr/0126-modular-kits.md), GitHub #370): `kits/<name>.kit.ron` over
  ordinary prefabs, with sockets as glTF empties named `snap.<type>`. `cargo xtask kit check|stress|list`
  says which part has its origin off, a border that doesn't meet its neighbor or a foundation too short, and
  holds the kit's `texel_density` (by the PC's pictures: a run without `pc` says it was not) and `trims`; the
  editor's Kit tab snaps parts by socket. In a scene, `run` lays a wall along a path and `loosen` takes parts
  off the ruler by a seed. `kits/old_town.kit.ron` is an original kit of 18 parts (CC0).
- **Trim sheets** ([ADR 0125](docs/adr/0125-trim-sheets.md), GitHub #369): `assets/trims/<layout>.trim.ron`
  says where a sheet's strips are. `cargo xtask trim check` checks the sheets and the models on them,
  `tools/blender/trim_tools.py` maps faces to a strip, and the Inspector swaps a sheet for another of its
  layout, maps included.
- **Texel density and a texture budget** ([ADR 0120](docs/adr/0120-texel-density.md), GitHub #363): `[art]` in
  the manifest (`texel_density`, `max_texture`, `texture_budget_mb`), checked by `model inspect`, `scene check`,
  `scene budget` and `texture report`. Without `[art]` no tool says anything new, but `texture report` counts a
  texture with its mip levels. The layers a material file names are measured too, and `[art] groups` holds the
  target to those asset groups' models (the engine's own holds the old street alone). Surface palettes count:
  `texture report` and the budget have a line for each on the PC and the Web, and a palette model's surfaces are
  measured one by one on those platforms.
- **The `density` view** (GitHub #363, ADR 0119 §3): texels per meter against the project's `[art]` target,
  grey on it, blue under it, red over it. `TRINO_VIEW=density`, `cargo xtask scene shot --view density
  [--density px[,tolerance]] --probe x,y --json`, and the editor's Surface view. PC and Web.
- **Building helpers in Blender** ([ADR 0127](docs/adr/0127-building-helpers.md), GitHub #371, and
  [ADR 0131](docs/adr/0131-ground-in-blender.md), GitHub #375): `arch_tools.py` (foundations, crooked beams, worn
  and soft edges, roof edges, masks) and `ground_tools.py` (`conform` levels the ground under a building, `road`
  lays one on a scene's path, which `cargo xtask scene path` prints). `blender arch-smoke` holds two
  aged pieces to `kit check`, and the engine's tests read its exports (own normals, baked normal maps).
- **Debug views: what a surface is made of** (GitHub #362, [ADR 0119](docs/adr/0119-debug-views.md)).
  `TRINO_VIEW=normals` in a game's window on the PC, `cargo xtask scene shot --view <view> --probe x,y --json`
  with no display, and View › Surface view in the editor with the value under the pointer. A game that
  picks LOD levels by itself says each draw's with `Renderer::set_draw_lod` to have them in the `lod` view;
  scenes, `EntityStore` and impostors do. A surface with maps shows what its maps say (the bent normal, the
  gloss, the metal, the occlusion). Nothing changes while none is on.
- **A material at its real size in the editor** (ADR 0119 §6): on a plane, a cylinder, a sphere and an
  outside corner, beside a figure of 1.8 m and a rule, in the scene's light and in the consoles' looks.
- **`scene shot` draws impostors** at the distances where a scene shows them; it left them out before.
- **`cargo xtask scene check` says when a camera sees nothing of what it is under or in**
  (GitHub #381): a warning names the entity whose surface the camera is below (a terrain from
  underneath, the inside of a model) or whose solid collider it is inside. A camera over a
  floor is taken to be in a room. `scene check --json` prints the scenes, errors and warnings
  as JSON; the editor's Problems tab lists the warnings too.
- **`cargo xtask physics check|query --platform pc|n64|3ds|web|n64_expanded|n3ds_new`** (GitHub
  #381): the collision as that platform resolves and bakes it. `check` also names an entity whose
  collider is on the PC and not on a console the project builds.
- **Houses with interiors** ([ADR 0133](docs/adr/0133-house-interiors.md), GitHub #377). The
  street is a cell (`Cell(exterior: true)`) seen from a room only through an open door or window.
  A portal takes `open`, `preload`, `limit` and `stand_in`; `Door` opens it without showing an
  empty room (a room loads before its door opens, or the door opens covered). Cells and portals
  turn about Y with their entity. A cell takes an `environment` (ambient light, fog, exposure on
  the PC and the Web), blended across a doorway. The scene player opens doors by nearness and by
  A, once their rooms' asset groups are loaded, the editor previews them open and wraps a selection in a cell, `scene check` refuses rooms
  that leave a gap at their doorway, and `assets check` budgets a street one house at a time.
- **Wind and foliage rules** (issue #374, [ADR 0130](docs/adr/0130-foliage.md)).
  `Renderer::set_wind` and `set_sway` make plants lean and shake on the PC and the Web;
  elsewhere they do nothing. `Caps` has a new field, `wind_sway`: code that builds a `Caps`
  from scratch has to set it. An entity's `foliage` field scatters the plants of a rules
  file over a box, a mesh or a density map: the PC and the Web draw them instanced and
  thin them with distance (the quality presets have a new `foliage_density`), the consoles
  get merged patches. `Caps` also has `max_foliage_tris`. The PC and the Web keep the plants on
  the GPU (`Renderer::draw_plant_runs`, with a default that keeps nothing).
- **Painted plants, wind in the scene, a game's plants** (issue #374, ADR 0130). A lawn's
  `paint` names a `.plants.ron` of painted density and single plants taken out, painted with
  the editor's brush or `cargo xtask foliage paint|take`; it survives a new scatter.
  `environment.wind` moves the plants (TSCN v29, written only when set). A game draws a
  baked scene's plants with `BakedScene::draw_plants`, and an exported scene's (`scene
  export` writes `PLANTS`) with `trino_core::foliage::draw_plants`. `FoliageDef` has a new field,
  `paint`, and `Environment` a new field, `wind`: Rust code that builds either in full sets
  them. A model's `_FLUTTER` vertex attribute says which of its leaves shake (TMDL `FLUT`,
  PC and Web). A `paint:` line, a lawn's or a mask's, with `..` or a backslash is refused as the
  scene is read.
- **Levels of detail made by the bake** ([ADR 0132](docs/adr/0132-levels-of-detail-made-by-the-bake.md),
  GitHub #376). `lods = { levels = 3, error = [0.004, 0.012, 0.04] }` on a `[models.*]` entry bakes
  `models/x.lod1..3` beside it, each within its error in metres of the full mesh. `lod: Auto` in a
  scene draws each from where its error is one pixel, for the object's scale, the picture's lines and
  the camera's angle. On the PC and the Web the change takes a quarter of a second, in the shadow
  maps too: `Renderer::set_lod_fade`, then `draw_nodes_opts` with a `LodState` a node, or
  `EntityStore::draw_in_opts` with a `LodStates`, one set for each view. `EntityStore::draw` and `draw_in`
  remember nothing: they pick by the distance alone, as before. A project without `lods` bakes the
  same bytes. For a tool that builds consoles' images: `console_models::bake` gives the models and the
  facts `console_scene` now takes, and `bake_console_scene` takes a `ModelFacts` too.
  `manifest_model_facts` gives a `ModelFacts` (`.fill(&mut library)`) where it gave a pair, and
  `bake_scene_with_bounds` is `bake_scene_with_facts`.
- **Impostors are drawn with their model's texture** (same ADR), the one baked into the model
  (`texture` in the manifest), its holes cut out. `cargo xtask impostor check` calls one of a textured
  model stale once: bake it again.
- **Surface maps** (PC and Web, [ADR 0121](docs/adr/0121-surface-maps.md), GitHub #365): a normal map, an
  occlusion / roughness / metalness map and a height over a draw's texture, in both lighting tiers.
  - In a material file: `maps: (normal: "sprites/wall_n", orm: "sprites/wall_orm")`, and `layers: (..)`, which
    were code only. In code: `r.surface(&Surface::of(SurfaceMaps::new(normal, orm)))` into
    `ModelParams::layers`, or a submesh's own.
  - In the manifest, `kind = "normal" | "orm" | "height" | "mask"` on a sprite that holds numbers: its
    mipmaps, its compression (BC4, BC5, BC7 on the PC, linear KTX2 on the Web) and what `auto` measures
    follow it. A sprite without a `kind` bakes the bytes it did.
  - `bake_light` on a color sprite bakes the maps' shade into the N64's and the 3DS's picture, which draw no
    map.
  - `cargo xtask texture normal-from-height` and `pack-orm` make maps; `texture inspect` says when a normal
    map has its green flipped. `unity import` brings a URP material's normal, metallic and occlusion maps.
  - A game that draws a baked or exported scene itself calls `BakedScene::draw`, `scene::draw_nodes_surfaced`
    with the scene's `surface_sets()`, or `EntityStore::spawn_surfaced`; `draw_nodes` and `spawn_nodes` draw the
    textures alone and a warning says so once.
  - A custom quality file from before this has no `surface=`: it takes the one of the preset it is like.
  - The quality setting `surface`: off in Low.

- **A rename or a move in the editor takes the references with it** (GitHub #357,
  [ADR 0112](docs/adr/0112-references-follow-renames-and-moves.md)): every type of reference and the
  cells of portals, in one undo step, with the count in the log. An edit that would change what a
  reference means, on any platform, is refused; the other files that still have the old path are named. In code:
  `trino_scene::follow`.
- **`trino-scene` resolves an edit without resolving the scene** (ADR 0099), for a tool that shows one
  while it changes: `resolve_part` puts one entity's items in the place of the old ones, or says that the
  change reaches further; `resolve_environment` takes in the scene's settings; `resolve_into` is
  `resolve_for` in the memory of the last one. `Resolved::under` and `under_from` are the items of an
  entity, `but_items` and `take_settings` the rest of it. `Resolved`, `DrawItem` and `SpriteDraw` can be
  compared (`PartialEq`), and `tally` counts the entities that walks over scenes go through and those
  that are compared, in a build with debug assertions.
- **Shape tool in the editor's Scene view** (T; GitHub #331, [ADR 0102](docs/adr/0102-shape-tool.md)): dots that
  change the size, the radius and the offset of a collider, the reach and the cones of a light, the props with a
  gizmo, and the way the scene's sun shines (with nothing selected). They take the magnet's steps and land on
  vertices and surfaces; Shift moves both sides of a box.
- **Options of a `gizmo` in `assets/props.schema.ron`** (ADR 0102): `Box(offset: "center", scaled: true, color:
  (255, 120, 60), arrow: true, label: "Pushes")`. A schema without them reads, and is written, as before; an
  engine from before them refuses one that has them. For tools in Rust: `trino_scene::schema::PropGizmo` was an
  enum of the four shapes and is a struct with the options; the shapes are `GizmoShape`, in its field `shape`
  (`GizmoShape::Box.into()` is a gizmo without options).
- **A game can be played from the editor on the open scene** ([PLAY_FROM_EDITOR.md](docs/PLAY_FROM_EDITOR.md),
  [ADR 0100](docs/adr/0100-play-the-game-on-the-open-scene.md), GitHub #328). `Platform::play_link` gives it
  the scene and the point to start at (the scene's own, the Scene view's focus, the selected entity), each
  file saved while it runs, and a clock for the editor's Pause (F9) and Step (F10). It is plain data, so a
  game with levels of its own uses it too; `RunConfig::watch` names their folders. The `showcase` template
  takes part. `None` on the consoles, the Web and in a package.
- **`[editor] after_save` in `trino.toml`**: a command of the project's that the editor runs after a scene or
  prefab is saved, with its output and its failure in the Console. The first time it asks: nothing runs until
  Allow is pressed there. Play waits for it, and does not start when it fails.
- **Pause and Step in Play here**, with the same keys.
- **The parts of a prefab instance, its overrides and prefab variants in the editor** (GitHub #334,
  [ADR 0103](docs/adr/0103-prefab-changes-and-variants.md)):
  - a part selected in the Hierarchy, or by a second click in the Scene view, is edited with the ordinary
    controls and tools, and what changes is that instance. It was only in a fold of the instance's Inspector;
  - Delete takes a part out of the instance, and so does dragging it out of it; what is created, dropped or
    pasted under one is the instance's own. The Hierarchy shows both, and puts a part back;
  - Inspector › Overrides lists what the instance changes, part by part, to apply to the prefab or revert one
    at a time or all together. An undo of an apply takes the prefab's file back too, unless it was edited since;
  - Create variant…, on an instance or a prefab. A variant opens like any prefab, and what is changed there
    is what it changes in its base;
  - Replace With Prefab… (GameObject menu, Hierarchy, Ctrl+K) puts instances in the place of the selected
    entities, and says before it does what each would keep as an override and what it would lose;
  - a prefab dropped or pasted into one it is made of is refused with the name of the prefab in between;
  - a prefab's file that does not open is not written over by an apply or a save. The prefab an apply, Create
    Prefab or Create variant writes, materials and the text files of the panels (mixer, accessibility, packaging,
    quality, UI, translations) now go through a copy that is renamed, so a write that fails leaves the old file.
    In a folder that takes no new file they are written where they are. A save of a scene or of a prefab opened
    as a document, particle effects, animation graphs, placeholder models and the asset manifest are still
    written in place.
- **Order, ranges, search and several copies in the editor's Hierarchy** (GitHub #333,
  [ADR 0110](docs/adr/0110-hierarchy-clipboard-and-search.md)):
  - rows dropped between two others go there, at the level the line shows, and a row of the selection takes
    all of it along, in its order;
  - Shift + click selects a range (it did what Ctrl + click does), Shift + C the children;
  - the search takes `tag:hazard`, `kind:patrol`, `has:light` and `field:speed>3` beside words of the name, and
    Enter or Select All Matching selects what it finds;
  - several entities are copied, cut and pasted at once with what is under them. References among the copies
    are to the copies, also with Duplicate and Array, and a portal joins the cells copied with it, in
    instances too; those to other entities stay as they were;
  - a text with what no entity has (a whole scene, a component of a newer version) is refused, not pasted
    without it;
  - Duplicate in Place (Ctrl + Shift + D) leaves the copy where the original is.

  For tools in Rust: `trino_scene::{clip, search}` and `Scene::{take, move_to, duplicate}`.
- **Transform tools in the editor's Scene view** (GitHub #332, [ADR 0101](docs/adr/0101-transform-tools.md)):
  - world or local axes (X), and the active entity's origin or the selection's center as the pivot (Z);
    Rotate and Scale take the whole selection, under rotated, scaled and mirrored parents;
  - the magnet's settings: the steps of a move, a turn and a scale, for this session or saved for the
    project (`assets/editor.ron`, which nothing bakes), and an absolute grid;
  - vertex snap (hold V): one of the selection's vertices onto one of another model; surface snap (hold
    Ctrl + Shift): the Move tool's middle slides the selection over floors, walls and ceilings, turned to
    face out of them if asked;
  - view modes: wireframe, colliders only.

  What works in another way than before:
  - the rings of the Rotate tool follow the mouse: they turned the entity against it;
  - the handles of the Scale tool are drawn along the entity's own axes, the ones they change, with world
    axes too; they stretch the whole selection about the pivot;
  - a drag from the middle of the Move tool moves the selection over the view's plane: it began a box
    select. On that handle Ctrl + Shift is surface snap; on the others Ctrl inverts the snapping with
    Shift held too, as it did;
  - Esc during a drag puts everything back, with no undo step: it cleared the selection and the drag went
    on. Ctrl+Z during a drag undoes it, and a drag ends when its entities are deleted, reordered or
    reloaded: it went on with the entity that took their place;
  - in a view along an axis of the world that drag leaves the position along the axis as it is: it wrote some
    tenths of a millimetre there. Another tool's key during a drag is for the next one;
  - a drag ends when another tab hides the view, and anything held in the editor is let go when its window
    loses the focus: a value dragged is written as it is then, an asset on its way to a view is not added.
- **A tag list, a Problems tab and unsaved edits that survive a crash** (GitHub #335,
  [ADR 0104](docs/adr/0104-tags-problems-autosave.md)): with `assets/tags.ron` a misspelt tag fails
  `scene check` and the Inspector offers the names; what the check finds is a list in the editor, run
  at each save, and a click selects the entity and frames it; an editor that died offers its unsaved
  scenes on the next start. For tools in Rust: `trino_scene::Library` has a new public field, `tags`,
  and `Resolved` a private one, so it comes from `resolve` and no longer from a literal.
- **An exact rotation in scenes and prefabs** (GitHub #327, [ADR 0096](docs/adr/0096-exact-rotation.md)):
  `quat: (x, y, z, w)` beside a transform's `rot`. When it is there it is the rotation, and comes back
  from a save bit for bit; the angles stay for people, and turning the entity in the editor rewrites
  both. `trino_scene::authored` gives a project's own bake every entity as written, hidden ones
  included. A file without `quat` is written as before, with the version it had (v11, prefabs v9);
  one with it is v12 (v10).
- **A material goes on the surface it is dropped on** (editor, GitHub #336,
  [ADR 0106](docs/adr/0106-materials-and-folders.md)): dragged from Assets onto a model in the Scene view
  it is that submesh's (Alt: the whole model's), and on a prefab's part this instance's. Where it would not
  show, a platform's variant or the prefab having its own there, nothing is written and the editor says
  what decides. The Inspector has a slot for each submesh and takes drops too. Assets shows the folders of
  the logical paths, and a new material may be named with one (`props/bark`).
- **The Inspector edits every entity selected** (editor, GitHub #330,
  [ADR 0109](docs/adr/0109-several-entities-at-once.md)): what they differ in shows a dash, and what an edit
  changes (an axis, an element of a list, a tag) is written to all, with nothing beside it, as one step to undo.
  A position, an angle or a scale dragged, or stepped with the arrow keys, moves each entity's own; typed, it is
  the same in all. A reset puts each back to its own defaults. References to entities, blocks and assets are searched by
  typing, take what is dragged from the Hierarchy or from Assets, and have a button that goes to what they name.
  The elements of a list are dragged into order and copied. What is not at its default is marked, and goes back
  by field, by block or by component. The values of a block or of a component are copied and pasted between
  entities.
- **A page on building a level in the editor**: [docs/EDITING_LEVELS.md](docs/EDITING_LEVELS.md), from an empty
  scene to playing it. A test makes, edits, saves, checks and plays a level of ten thousand
  entities like the one there, by clicking.
- **Play here says what it leaves out**: it plays the first 130 entities of a scene, and said nothing about
  the rest. It now tells how many they are; Play this scene, in its own window, has them all.
- **Large scenes open and save in a fraction of the time**: reading one took a time that grew with the
  square of its size (10,000 entities: minutes, now under a tenth of a second).
- **A path through points, straight or smooth** (every target, GitHub #338,
  [ADR 0108](docs/adr/0108-paths.md)): `trino_core::path::Path` over a `const` or over the points of an
  entity's data in a baked scene. It says where it is by segment and by the distance along it, where it
  is heading, and how long it is, with the same bits on every target.
- **Closed and smooth paths in the editor** (GitHub #338, ADR 0108): `gizmo: Path(closed: "loop", smooth: true)`
  in `assets/props.schema.ron`, each `true`, `false` or the key of a `Bool` field. The Scene view draws the
  curve a game walks, and the Inspector shows its length and each segment's. A schema without them reads, and
  is written, as before; an engine from before them refuses one that has them.
- **A path's points in the Scene view** (editor, GitHub #338, ADR 0108): with the Shape tool (T) drag a point;
  Shift + click or drag the path's line to add one there; Ctrl + click a point, or press Delete with the
  mouse on it, to delete it. Each is one undo step, and the magnet's steps, the grid and the vertex and
  surface snap apply.
- **A dynamic mesh that did not change is sent once** (PC and Web,
  [ADR 0095](docs/adr/0095-kept-dynamic-meshes.md)): `mesh.kept(id, version)` on the `DynamicMesh` of a
  `draw_mesh` call. Make the call every frame, with the data, and change the version with the content:
  under the same version the mesh is not compared nor sent again, and the data must stay valid and the
  same, for it may have to be read again. Don't start versions over with a level (strict mode warns). An
  empty mesh under the id lets go of it; `MemoryPolicy::kept_meshes` is the most that is held.
  The consoles and their profiles ignore it.
- **`package web` and `package pc` say what each kind of asset weighs in the zip** (GitHub #309):
  textures by format, music, sounds, models, each kind of blob and the program; `kinds` in `--json`.
- **A page on a GPU without room draws smaller, or says so** (GitHub #287): `trino-loading` `failed` has
  a `cause` (`"memory"`, `"context-lost"`) for the page to translate; the starter page does, and a
  project's own page made before can copy it. `WebConfig::{mesh_upload_budget, release_meshes, keep_bundles,
  idle_targets}`, `PcRenderer::{video_memory, video_memory_peak}` and `__trino.info.vram`.
- **The linear blend's pipelines at the load** (PC and Web, ADR 0031, GitHub #307):
  `PrecompileRequest::with_linear_blend(blend)`, for a game that calls `set_linear_blend`. Without it its
  first frame, the first one after a change of antialiasing and the first one with a marked lamp build
  them.
- **`ShadowSettings::normal_bias`** (PC and Web, the sun's map, ADR 0025 §13, GitHub #308): casters
  pulled in along their normals where the sun grazes them, in texels, for art made under such shadows.
  0, the default, changes nothing. A sloping floor doesn't shadow itself under a soft edge either. Also in
  scenes and the Inspector.
- **Typed tuning tables** ([ADR 0087](docs/adr/0087-tuning-tables.md), GitHub #184): `[tuning.<name>]`
  in the manifest names a RON file that declares its types and its tables. `cargo xtask tuning export`
  writes it as `const` Rust (`build`, `run` and `watch` do it first), and a file edited without it
  stops the compiler at its line. `tuning check` names wrong types, unknown and missing fields;
  `tuning diff <rev>` prints the change as a Markdown table. With `live = true` a running PC game
  takes a saved file through `trino_core::tuning::Live`; the N64, the 3DS and the Web use the
  constants.
- **A stereo stinger without the engine's duck, and the music's width** (PC and Web, ADR 0074 §8,
  GitHub #297). `Audio::play_music_voice(music, &params, looped)` plays a `[music.*]` asset as a voice:
  a volume, the bus, the hold and the rest of the voice calls, and no duck. `play_stinger` is
  unchanged. `Audio::set_music_width(0..=1)` narrows a stereo track, its layers and a crossfade
  toward their average (0). `AudioFeatures::{music_voice, music_width}` say where; on the consoles the
  first returns `None` and the second does nothing.
- **Several blocks of props on an entity** (GitHub #325, [ADR 0097](docs/adr/0097-several-blocks.md)):
  `blocks: [..]` in order, a kind more than once, each `enabled` or not; `BakedScene::blocks(node)`,
  `block(node, kind, nth)` and `Props::enabled()` read them, the Inspector adds, moves, switches off and
  removes them (its long lists of kinds, entities and assets have a search box), and an instance changes
  one by kind and occurrence. A scene with one block per entity keeps its text and its bytes. In a project
  without a props schema the Inspector now shows the blocks too, with their values read-only. `scene check`
  also reads what hidden instances change, and warns about an override's `props` on a part with several
  blocks. The Unity importer keeps every class of an object that becomes props, and
  a component that is off is a block with `enabled: false`.
- **Choices, flags, structures, block references and curves in props** (GitHub #326,
  [ADR 0098](docs/adr/0098-more-types-of-props.md)): `Enum`, `Flags`, `Struct`, `Block`, `Curve` and lists of
  the first, the third and the fourth. The schema says the options, the fields and the kind; `scene check`
  names a wrong one down to `stops[1].wait`, hidden or not, the Inspector edits each, and `get_enum`, `get_flags`,
  `get_struct`, `get_block` and `get_curve` read them with no allocation. `assets/props.schema.ron` can be
  written by a project's own tool: its format is stable. A scene that uses none keeps its bytes. A
  `.curve.ron` whose `Auto` or `Linear` tangent is not a finite number is refused. Every RON text
  the engine writes ends its lines with `\n` on Windows too (it was `\r\n` there); saving over a scene or a
  prefab whose lines end with `\r\n` in place still keeps them, and an animation graph is written whole, its
  opening comments too. A tool that writes RON of its own starts from
  `trino_scene::pretty_config()`.
- **A schema for `props`, and more that a prefab instance can change** (GitHub #175,
  [ADR 0092](docs/adr/0092-props-schema-and-instance-overrides.md)). `assets/props.schema.ron` gives each
  field of a kind a type, a default, a range, a unit and a gizmo: the editor's Inspector shows them,
  the Scene view draws them, and `scene check`, the bake and the export refuse what doesn't fit. Without
  the file nothing changes. An instance can move a part (`transform`), and give it its own `shadow` and
  `collider` (or none). Scenes are v11 and prefabs v9; the baked formats are the same.
- **A sky of any shape for surfaces to mirror** (PC and Web, under `set_linear_light`, GitHub #299,
  [ADR 0089](docs/adr/0089-reflected-sky-table.md)): `SkyTable::bake(&|height| color)` once,
  only where `caps().linear_light` (it is slow, and the consoles read no table), and
  `light.sky_table = r.push_sky(&table)` each frame. Where the sky has a thin bright horizon, a
  polished metal goes from 29/255 off to 0.2. The three colors stay the short form, unchanged. Ask
  for the shaders at the load with `LinearPasses::with_sky_table`; they draw the frames without a table
  too.
- **`LinearLight::cone`** (also `cone:` in a scene's `linear_light`): how a spot fades toward its
  outer angle, `Smooth` (an S) or `Squared` (the ramp squared), whatever the lamps' falloff. The
  default is what each falloff did.
- **`Renderer::set_translucent_shadows`**: the translucent draws after it take the sun's and the
  marked lamps' shadows under the linear light. Off by default; they still cast none by it.
- **A post stack in half the memory, by choice** (PC and Web, GitHub #300,
  [ADR 0090](docs/adr/0090-cost-of-a-linear-frame.md)): `PostSettings { precision:
  ScenePrecision::Bits32, .. }`, or `post: (precision: Bits32)` in a scene, for games whose scene is in
  linear light, on GPUs short of memory bandwidth. The picture has coarser steps and is about 1/255 darker.
  A game that warms its pipelines asks with `PrecompileRequest::with_precision`; on the Web it also says
  so in the new `WebConfig::precompile`, which the page builds from its first frame. 64 bits stay the
  default, byte for byte. The editor's views draw it too.
- **`draw_mesh` uploads each vertex once** (PC and Web), with nothing to change; flat shading and
  decals still take three a triangle.
- **A level in several files** (GitHub #337, [ADR 0105](docs/adr/0105-levels-in-several-files.md)):
  `parts: ["valley/north", "valley/river"]` in a scene lists other scene files whose entities are in it.
  It bakes, exports, plays and is checked as if it were one file, with the same bytes; references cross
  the files. A game that is running gets the level again when any of its files is saved. Scenes are v17,
  written only for a level with parts. A project's own tool that reads scenes reads
  a level with `Scene::load`; `Scene::from_ron` is one file's text. `Entity` and `Scene` have a field more
  (`part`, `parts`). The editor opens the files as one level, with a row for each in the Hierarchy, and a save
  writes only the ones that changed (File › Add File to Level). The eye of a file's row **puts it away**: hidden, to
  work on the rest (the search does not find what is there, and says how much that is), and still in memory, saved,
  played and exported with the others. It is not an unload. Play here says which files that did not open it goes
  without.
  - `cargo xtask scene check` says a problem at the place of the entity that has it, also when another one has
    its name, and counts the files it read (`N scene file(s)` in its last line, which said `scene(s)`).
  - `cargo xtask assets check` and `assets report` also go through the scenes the manifest declares outside
    `scenes/`'s first level. Declare the parts, and not the level, to have a console load it in pieces: each is
    held to the RAM budget, and the level is not. A part left out of the manifest then is held to none, and a
    note names it.
  - A scene that cannot be read or baked no longer ends those two commands: it is one of the problems (`errors` in
    the JSON of `assets report`), and the other scenes are checked. `cargo xtask physics check` prints why a scene
    does not load; it only failed.
  - For tools: `scene_check::Problem` has two fields more (`levels`, `shared`), and `anim::scene_problems` and
    `groups::props_asset_problems` give the entity with each message. `memory::plan_of_the_rest` is the memory
    plan without the scenes that do not bake, with why.
- **More that a prefab instance can change, and prefab variants** (GitHub #334,
  [ADR 0103](docs/adr/0103-prefab-changes-and-variants.md)): another model or light in a part, parts
  removed and added. A prefab file with a `base` in the place of its `root` is that prefab with its own
  changes, and follows it. For tools, `trino_scene` lists an instance's changes one at a time, gives one to
  the prefab and leaves the others, and puts instances in the place of entities, saying what is different.
  Unpacking an instance keeps the references between its parts: they led nowhere.
  Apply overrides leaves them on the instance when the prefab's file can not be written: they were gone. It
  also says what it breaks elsewhere: another part that names one hidden or taken out.
  Baked scenes are what they were, and what baked still bakes. `scene check` finds more: it warns of a material
  or a tint given to a part without a model, and refuses what a hidden instance removes that is not there.
  For code that uses `trino_scene`: prefabs go in a `Library` with `insert_prefab`; `Library::variants` says
  which are variants and what is wrong with them; `Override::stale_blocks` and `Override::collider_problem`
  are gone, `Override::problems` and `part_problems` say what they did.
- **Particle effects and cameras in scenes** (GitHub #339,
  [ADR 0107](docs/adr/0107-effects-and-cameras-on-entities.md)): `particles: Some((effect:
  "particles/embers"))` and `camera: Some((fov: 45.0, far: Some(20.0)))` on an entity or a prefab's part.
  Exported code has them as `EFFECTS` and `CAMERAS`, a baked scene as `effects()` and `cameras()`;
  `EffectPlayer` plays the effects from a game's loop, on every target: offered nearest first, the first ones
  have its places. The scene player plays them and goes through the cameras with Select; `cargo xtask scene
  shot --camera <entity>` draws one's view.
  A scene without them has the bytes it had. In the editor the effects play in the views and in Play here,
  the Scene view looks through a camera and goes with it through renames, moves and undo, and the selected
  one has a small picture of what it sees.
- **Lights in scenes** (GitHub #176, [ADR 0088](docs/adr/0088-scene-lights.md)). An entity's
  `light` is a point or a spot light that follows it, with the shadow of ADR 0084 if it asks for one:
  GameObject › Light in the editor, `light: Some((kind: Spot(inner: 20.0, outer: 30.0), radius: 8.0))`
  in the file. A target evaluates 8 of them (the PC and the Web), 4 (the 3DS) or 2 (the N64), so a game
  keeps a `trino_core::LightPicker` and each frame calls
  `picker.pick(&LightView::new(&camera, screen), r.caps(), dt, world.light_sources(LIGHTS, u64::MAX))`
  and `picker.apply(r)`: the same lights from frame to frame, faded when one takes another's place.
  `apply` replaces the lights the game set itself (the module docs of `trino_core::scene_light` add
  both), and a cut of the camera calls `picker.clear()`. A game that sets its lights itself and calls no
  picker changes nothing. `cargo xtask scene budget` names the ones each
  platform draws.
- **Golden frames in a game's own tests** (GitHub #202,
  [the recipe](docs/COOKBOOK.md#compare-a-frame-with-a-committed-picture)):
  `trino_runner_pc::golden`, behind the feature `golden` for `[dev-dependencies]`, compares a
  frame of a `Headless` run with `tests/golden/pc/<name>.png` within a tolerance;
  `TRINO_BLESS=1` writes the PNG again. `trino.toml` takes `[test] pc_goldens`, and `cargo
  trino test pc` fails when no test compares a listed one. New blank projects start with such
  a test. `trino_runner_pc::headless` now also exports `SimProfile`, `PlayersInput`,
  `InputState`, `Button` and `HwTier`.
- Draws under a matrix that stretches unevenly or shears are lit as the mesh baked that way, on the
  PC and the Web ([ADR 0081](docs/adr/0081-any-scale-and-mirror.md)).
- `DrawFlags::BLEND`, `ModelParams::with_order`, `Renderer::set_dynamic_mesh_limit` and
  `dropped_meshes` ([ADR 0082](docs/adr/0082-blend-and-order.md)). An order holds inside one batch;
  the ADR lists what ends one.
- `Renderer::set_alpha_cutoff`, `Renderer::set_back_faces` and `Blend::Multiply`, on the PC and the
  Web ([ADR 0085](docs/adr/0085-cutoff-back-faces-multiply.md)): a cutoff per draw that the shadow
  maps follow (the sun's and the marked lamps'), the back faces alone for an outline, a product with
  what is behind. The consoles ignore the first two and draw the third as `Blend::Alpha`: ask
  `Caps::draw_modes`. A `match` on `Blend` with no `_` arm needs one for `Multiply`.
- `Renderer::write_texture`, `destroy_texture` and `texture_version`, on the PC and the Web
  ([ADR 0086](docs/adr/0086-runtime-textures.md)): a texture the game writes while it runs, used
  wherever a `SpriteId` goes, uploaded only when its version changes. The consoles refuse
  (`Caps::max_runtime_textures` 0). A `Caps` or a `FrameStats` written field by field has two more.
- Poses given as joint matrices, `Renderer::push_joint_pose`
  ([ADR 0078](docs/adr/0078-joint-poses.md)).
- Shadows of the lamps a game marks, `Renderer::set_light_shadows`, on the PC and the Web under
  `set_linear_light` ([ADR 0084](docs/adr/0084-shadows-of-marked-lamps.md)).
- `PrecompileRequest::with_linear(LinearPasses)`: the linear light's pipelines, and the marked
  lamps', built at the load instead of in the first frame that needs them. Ask for it where the game
  loads if it marks a lamp in mid-play. A `PrecompileRequest` written field by field needs
  `linear: None`.
