# Coming from Unity

Trino's editor keeps Unity's Scene view navigation, tools, windows and menu layout, so
your hands already know it. What differs is underneath: every scene, prefab, material
and screen is a text file, games are Rust, and one project runs on the PC, the Web, the
Nintendo 64 and the Nintendo 3DS.

This page is the migration path, in the order you will need it. The same tables are in
the editor: **Help › Coming from Unity**. To build a whole level, step by step, read
[EDITING_LEVELS.md](../EDITING_LEVELS.md). To make the
houses and streets in it, with no ProBuilder, Terrain or lightmaps to lean on, read
[ENVIRONMENT_ART.md](../ENVIRONMENT_ART.md).

Bringing over a game that already exists in Unity (its scenes, models, shaders, code and
tests) is a project of its own: [MIGRATING.md](MIGRATING.md) is the step by step, and
says which steps the engine cannot do yet. Its first tool exists: a Unity package
([tools/unity](../../tools/unity/README.md)) writes the whole project (scenes, prefabs
with their overrides, meshes, sampled clips, every Inspector field) as text and binaries
that repeat byte for byte ([EXPORT_FORMAT.md](EXPORT_FORMAT.md)), `cargo xtask unity
check-export` validates it, and `cargo xtask unity import` writes Trino's scenes,
prefabs, models and materials from it, auditing every position to 1 mm
([IMPORT.md](IMPORT.md)).

![The Trino editor: Hierarchy on the left, Scene view in the middle, Inspector on the right, Assets and Console below](media/editor-overview.png)

## 1. Install and open a project (the Hub)

```
git clone https://github.com/vitorjordao/Trino && cd Trino
cargo xtask install        # builds the editor, adds it to your applications menu
```

Start **Trino Editor** from the applications menu (or `cargo xtask editor` from a
checkout). With no project it opens the launcher, Trino's Unity Hub: recent projects,
**Open existing**, and **Create new project** from a template.

![The launcher: recent projects, open a folder, create a project from a template](media/launcher.png)

| In Unity | In Trino |
|---|---|
| Unity Hub | The launcher (also File › Open Project) |
| Install an editor version | `cargo xtask install` (one editor, it follows `main`) |
| Update the editor | Help › Check for Updates, or `cargo xtask update` |
| New project from a template | Launcher › Create new project (blank, or based on a demo) |

A project is a folder with `trino.toml`, `game/` (your Rust crate), `assets/`,
`scenes/`, `prefabs/` and `ui/`. There is no `Library/` to rebuild and there are no
`.meta` files: commit the folder as it is.

## 2. Windows

| In Unity | In Trino |
|---|---|
| Hierarchy | Hierarchy |
| Inspector | Inspector |
| Project window | Assets tab |
| Console | Console tab |
| Game view | Game tab (pick the console it simulates) |
| Animator / Animation | Animation tab (Clips and Graph modes) |
| Audio Mixer | Mixer tab |
| Profiler | Profiler tab |
| UI Toolkit / uGUI | UI tab (`ui/*.ui.ron` screens) |
| Lighting / Environment | Edit › Scene Settings |
| Point Light / Spot Light | GameObject › Light, or the Light component |
| Project Settings / Build | Project tab, File › Build |
| Unity Hub | The launcher (File › Open Project) |

Every window is under **Window**. Tabs dock by drag, and **Window › Layouts › Default**
puts them back.

## 3. Move in the Scene view

The keys and buttons are Unity's.

![Orbit, pan, zoom, flythrough and Frame Selected in the Scene view](media/navigation.gif)

([video](media/navigation.mp4))

| Input (same as Unity) | What it does |
|---|---|
| Alt + left drag | Orbit around the pivot |
| Middle drag | Pan (also Ctrl+Alt + left drag, or the View tool) |
| Alt + right drag / wheel | Zoom |
| Hold right button + WASD QE | Flythrough; Shift moves faster, the wheel sets the speed |
| Arrow keys | Walk forward / back / sideways |
| F | Frame the selection (it becomes the orbit pivot) |
| Q W E R | View, Move, Rotate, Scale tools |
| T | Shape tool, in the place of the Rect tool: dots on the collider (Edit Collider), the light and the props with a gizmo; on the sun with nothing selected. Shift moves both sides of a box |
| Ctrl + click a vertex | The same, on a point of a path, with the Shape tool (Delete over it too). Shift + click or drag its line adds one; Unity's Edit Collider takes a plain click there, which selects here |
| X | World / local axes (Global / Local) |
| Z | Active entity / selection's center (Pivot / Center) |
| Hold Ctrl while dragging | Snap (the magnet button keeps it on; the steps and the grid are beside it) |
| Hold V | Vertex snap |
| Hold Ctrl + Shift | Surface snap, from the Move tool's middle |
| Scene gizmo (top right) | The axis widget: click an axis to look along it, the centre for orthographic |

## 4. Select and edit objects

![Click to select, the Move, Rotate and Scale tools, Duplicate, box select](media/tools.gif)

([video](media/tools.mp4))

- Click selects what is drawn under the pointer (a pin or an icon wins inside its own circle), and a
  click again at the same place takes the next thing behind. Ctrl or Shift + click adds. A left drag on
  empty space box-selects: what has its origin inside the box, seen or not.
- Unity's Scene lighting toggle is **Level lights** (L) on the view's bar: off, a plain light follows
  the camera. **Pins** (I) hides the icons of empty entities but the selected ones.
- Esc or Shift+D deselects, and the Inspector shows the scene's settings.
- **GameObject** has Unity's entries: Create Empty (Ctrl+Shift+N), Create Empty Child
  (Alt+Shift+N), Move To View (Ctrl+Alt+F), Align With View (Ctrl+Shift+F), Align View
  to Selected.
- Ctrl+K searches every command by name.

| In Unity | In Trino |
|---|---|
| GameObject | Entity (a row of the Hierarchy) |
| Component | Component (Inspector › Add component) |
| Prefab / variant | `prefabs/<name>.prefab.ron`; Create variant… on an instance or a prefab |
| Overrides (Apply, Revert) | Inspector › Overrides of an instance: one at a time or all |
| Main Camera | The scene's camera in Scene Settings (GameObject › Game Camera › Align With View) |
| Other cameras, Camera Preview | The Camera component: its picture shows in the Scene view while it is selected, and **Look through** shows the scene from it |
| Particle System | An effect (Assets › Particles) and the Particle effect component that plays it |
| Tags | Tags on the entity (Inspector) |
| Static / LOD Group | The LOD component: a chain of lighter meshes per platform, made by the bake (the model's Inspector › Levels of detail) or by hand |

## 5. Scenes

![Open Scene with its filter, scenes in tabs, Save As, Scene Settings](media/scenes.gif)

([video](media/scenes.mp4))

| In Unity | In Trino |
|---|---|
| Scene (.unity) | `scenes/<name>.scene.ron` (text; File › Open Scene lists every scene in the project) |
| File › New Scene / Open Scene | The same entries (Ctrl+N, Ctrl+O); each open scene is a tab |
| File › Save As | The same entry (Ctrl+Shift+S) |
| Lighting window, skybox, fog | Edit › Scene Settings: camera, light, fog, shadows, post-processing |
| Build Settings › Scenes in Build | Your game's code loads the scenes it wants |

A scene is a text file. Edit it in the editor, in a text editor or with an AI agent: the
editor follows the file while it is open, and never overwrites your unsaved edits (it
tells you, and **File › Revert** loads the file's version).

## 6. Materials and shaders

There is no shader code and no Shader Graph. A material is a small text file whose
fields the engine evaluates the same way on every target:

![The Inspector editing a material: tint, shading model, texture, emissive, water](media/material.png)

| In Unity | In Trino |
|---|---|
| Material + shader | `assets/materials/<name>.material.ron`; fixed shading models, no shader code |
| Standard / URP Lit | `Gouraud` (smooth) or `Flat` shading, lit per vertex |
| Unlit | `Unlit` |
| Albedo color and map | `tint` and `texture` |
| Emission | `emissive`, times `emissive_strength` for HDR (PC and Web) |
| Two Sided | `double_sided` |
| Transparent / Additive | Tint alpha below 255, or `blend: Add` |
| Smoothness | `gloss` (highlights from local lights) |
| Metallic | `metal` (PC and Web) |
| Normal map | `maps: (normal: ..)`, a sprite with `kind = "normal"` (PC and Web) |
| Metallic map with smoothness, occlusion map | One picture, `maps: (orm: ..)`, `kind = "orm"` (PC and Web) |
| Detail map | `detail` |
| Offset animated by a script | `uv_scroll` |
| Wrap Mode: Clamp | `wrap: Clamp` |
| Decal | `decal: true` on a quad in the surface's plane |
| Water shader | `water:` (flow, swell, ripples; a tier per platform) |
| Scene view draw modes | View › Surface view: base color, normals, depth, LOD, overdraw, wireframe |
| Material preview | The material's page: four shapes at real size, in each console's look |

Select an entity, open **Material** in the Inspector and edit it in place, or press the
**+** beside it to create one. Vertex colors carry most of the look: paint them in
Blender.

## 7. Animation

![The Animation tab in Graph mode: states, a blend space and transitions](media/animation.png)

| In Unity | In Trino |
|---|---|
| Animation clips (FBX) | Clips in the model's `.glb`, listed in the Animation tab |
| Animator Controller | Animation graph: `assets/anim/<name>.anim.ron` |
| States, transitions, parameters | The same, in the Animation tab's Graph mode |
| Blend Tree (1D, 2D) | `Blend1D` and `Blend2D` states |
| Avatar Mask + layers | Layers with a joint mask (Override or Additive) |
| Animation Events | Clip events in the manifest (the events lane in the tab) |
| Root Motion | `root_motion` on the model |
| Humanoid retargeting | None: clips belong to their model's skeleton (32 joints at most) |

## 8. Scripts: MonoBehaviour becomes a Rust game

| In Unity | In Trino |
|---|---|
| MonoBehaviour script | Rust game code (a crate on `trino-core`); scenes are data it loads |
| `Update()` | `Game::update(input, audio, dt)` |
| `OnGUI` / rendering callbacks | `Game::render(renderer)` |
| `Input.GetButtonDown` | `input.just_pressed(&prev, Button::A)` |
| `GameObject.Find`, `FindWithTag` | `EntityStore::find`, `with_tag` |
| `Instantiate(prefab)` | `EntityStore::spawn_nodes` (a baked scene or prefab) |
| ScriptableObject | A RON or blob asset the game reads |
| Play mode | Play (Ctrl+P: your game, or the open scene, in its own window) or Play here (Ctrl+Shift+P) |

Components carry data, not behaviour. Your game is one struct with an update and a
render function:

```rust
use trino_core::{Audio, Button, Color, Game, InputState, Renderer, SoundId, SpriteId, SpriteParams, Vec2};

const HERO: SpriteId = SpriteId::from_path("sprites/hero");
const JUMP: SoundId = SoundId::from_path("sounds/jump");

pub struct MyGame {
    pos: Vec2,
    prev: InputState,
}

impl Game for MyGame {
    fn update(&mut self, input: &InputState, audio: &mut dyn Audio, dt: f32) {
        self.pos.x += input.stick.x * 120.0 * dt;
        if input.just_pressed(&self.prev, Button::A) {
            audio.play_sound(JUMP);
        }
        self.prev = *input;
    }

    fn render(&mut self, renderer: &mut dyn Renderer) {
        renderer.begin_frame(Color::rgb(24, 26, 40));
        renderer.draw_sprite(HERO, self.pos, &SpriteParams::default());
        renderer.end_frame();
    }
}
```

Save a source file while `cargo xtask watch pc` runs and the code swaps under the
running game. Start with [LEARNING_PATH.md](../LEARNING_PATH.md) and the recipes in
[COOKBOOK.md](../COOKBOOK.md).

## 9. Assets, play and builds

| In Unity | In Trino |
|---|---|
| Import by dropping a file | The same: drop a `.glb`, `.gltf` or `.png` on the editor |
| Import settings | The asset's entry in `assets/manifest.toml` (Assets tab inspectors write it) |
| .meta files / GUIDs | None: assets are named by their path |
| Asset Store / packages | Files in `assets/` declared in `assets/manifest.toml` |
| ProBuilder placeholders | Fake objects: GameObject › Create › Fake object (Shift+A) |
| Build targets | PC, Web, Nintendo 64, Nintendo 3DS from one project |
| Quality settings | Quality tab (PC and Web presets) |
| Addressables | Asset groups (`groups = [..]` in the manifest, the Memory tab) |

The **Game** tab draws the scene as each console will: pick PC, N64, 3DS or Web and
watch the budget HUD. The N64 is the design ceiling, so what you author runs everywhere.

## 10. Menus and shortcuts

| Shortcut (same as Unity) | Command |
|---|---|
| Ctrl+N / Ctrl+O | New Scene / Open Scene |
| Ctrl+S / Ctrl+Shift+S | Save / Save As |
| Ctrl+Z / Ctrl+Y | Undo / Redo |
| Ctrl+D / Delete / F2 | Duplicate / Delete / Rename |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / Cut / Paste the selected entities (as RON text) |
| Shift+click / Ctrl+click in the Hierarchy | Select a range / add one or take it away |
| Shift+C | Select Children |
| Double-click a prefab | Opens it (Prefab Mode); the breadcrumb goes back to the scene |
| Assets › Reimport All | The same (a project opens without rebaking unchanged assets) |
| Ctrl+Shift+N | GameObject › Create Empty |
| Ctrl+Alt+F | GameObject › Move To View |
| Ctrl+Shift+F | GameObject › Align With View |
| Ctrl+P | Play / Stop |
| Ctrl+K | Search every command (the command palette) |

F1 lists every shortcut.

## 11. What Trino does not have

- **Shader code, Shader Graph, VFX Graph.** Materials are data; particles are
  `*.particles.ron` effects.
- **C# and per-object scripts.** One Rust game crate drives everything.
- **A rigid-body solver.** Physics is a character controller, casts, overlaps and
  triggers over boxes, ramps and mesh colliders.
- **Humanoid retargeting, Timeline, NavMesh, Terrain tools.**
- **An asset store or a package manager.**
- **An orthographic game camera.** The Scene view's orthographic mode is an editor view.

## 12. Working with AI agents

Everything the editor writes is text, so an agent edits the same files you do, and the
open editor follows them live. Copy an entity (Ctrl+C) and paste it into a chat: it is
RON, and RON an agent wrote pastes back into the scene (Ctrl+V). Agents validate with `cargo xtask scene check` and `cargo xtask ui check`, and look
at the result through the editor's screenshot hook. The reference for agents is
[AGENTS.md](../../AGENTS.md).
