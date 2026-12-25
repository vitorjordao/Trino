# ADR 0071: A Web build as a product: the project's page, its loading progress, the package

Status: accepted (December 2026, GitHub #201)

## Context

`build web` always wrote the engine's `apps/web/index.html`: a "Loading…" with no
progress, a developer toolbar, no icon. A game could not show a bar, ask a phone to turn
or speak the player's language without editing the build's output after every build.

## Decisions

### 1. The page is a file of the project, filled in by the build

- `[web] template` names it. Without the key nothing changes: `index.html` is the same
  bytes as before, held by a test.
- The engine's markers are required (`{{TITLE}}`, `{{CANVAS_ID}}`); a missing one stops
  the build before anything compiles, with its name and the file's. An unknown
  `{{UPPER_CASE}}` is an error too: a typo would otherwise reach players. Other double
  braces are the page's own.
- Values go in once, in one pass, and are escaped for text and quoted attributes. The
  engine's page keeps its older escaping, so its bytes stay.
- `template` and `files` are paths inside the project, links followed; `files` may not
  replace a file of the build. Everything copied is published, so a name that starts with a
  dot (`.env`, `.git`) stays behind, by its own name or through a link, and the build says
  which.

### 2. The engine tells, the page draws

The runtime sends a `trino-loading` event with `{ phase, loaded, total, error }` and
keeps the last one in `__trino.loading`. No element id, no style, no text comes from the
engine, so any page or framework can use it.

- The pack is read by chunks, not by `arrayBuffer()`, to count them.
- **The total is only what can be trusted.** `Content-Length` of a compressed answer
  counts compressed bytes while the page reads decoded ones; such a total would pass
  100 %, so it is `null`. A total that the bytes pass is dropped. When the stream ends,
  the total is what was read: the last event is always complete.
- `prepare` is its own phase, since uploading blocks the page's thread: one timer lets
  the full bar paint first (a timer, not an animation frame, which a hidden tab never
  gets).
- `ready` is the game's first frame, not the end of the download.
- `trino.wasm` can't report on itself. The page fetches it and counts;
  `{{WASM_BYTES}}` and `{{PACK_BYTES}}` give a true total where the server doesn't.

### 3. What stays the page's

The rotate prompt, fullscreen, the orientation lock, texts per language. Each needs a
tap or a choice only the project can make, and Safari lacks the lock. The starter page in
`templates/standalone/web/` does all of them with no network request but its own build's.

### 4. `package web` zips a clean build and uploads nothing

- The build goes to `target/package/web`, emptied first: `target/web` keeps the bundles
  of groups that no longer exist.
- The zip is read back before it is reported. One without `index.html` at the root
  (a folder around everything, the usual mistake) is an error, not an upload that shows
  a blank frame.
- `wasm-opt` is used where it exists and never required: two machines may give modules
  of different sizes, and the report says which it was. It gets the features rustc's and
  wasm-bindgen's modules already use and no others. It runs before the page is written,
  since the page holds the module's size.
- `butler push` is printed only. An upload is public, and is a person's decision.
- `test web --dir` tests an unpacked zip, so CI proves the files players get.

### 5. A content profile is a list of groups, applied where the manifest is read

- `[package.<name>] groups` cuts the manifest in `Manifest::load`, once per process
  (`trino_asset_pipeline::profile::select`). The PC's bake, the Web's pack and the 3DS's
  RomFS then need no code of their own, and nothing outside `package --profile` selects one.
- The cut also drops the other groups from an asset that several share, or its bundle would
  bring a left-out group back.
- `package/left_out` (a blob in the PC's and the Web's boot assets, only with a profile) names
  what is missing, because a group reaches the engine as a hash. The consoles don't get it:
  their code and data are unchanged.
- What stays and needs something that goes is refused before the build, from the project's
  files: assets, `ui/` screens, languages, scenes, achievements (`Profile::check_needs`; the
  table is in `docs/SHIPPING.md`). Names in the game's code can't be seen, and that page says so.
- The check afterwards reads the packaged bytes, not the manifest, so a mistake in the cut is
  found.

## Alternatives

- **A progress bar in the engine's page, with colors in `trino.toml`:** every project
  would need one more key.
- **A callback in `WebConfig`:** the game's Rust would drive a page that exists before
  it.
- **`fetch` progress through `XMLHttpRequest`:** it has the same unknown total for a
  compressed answer.
