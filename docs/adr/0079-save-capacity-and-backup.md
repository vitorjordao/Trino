# ADR 0079: real save capacity and damaged saves kept aside

Status: accepted (December 2026). Issue #221, items 2 and 3. A new `"T3"` slot-file
header for host saves past `u16::MAX` bytes, one preserved copy of a corrupted save on
the PC and the Web, and one defaulted `Platform` method (`save_corrupted_backup`). Zero
changes to console formats or console code paths.

## Context

1. **Promised vs accepted capacity.** `Caps::PC.save_bytes` and `Caps::WEB.save_bytes`
   both promise 1 MiB (`1_048_576` bytes), and `Platform::save_capacity()` reported that
   figure on the PC and the Web. Yet `trino_core::save::encode_slot` (`"T2"`) stored the
   length in `u16`, so any save over 65 535 bytes failed with `SaveError::TooLarge` whose
   own `capacity` field claimed it should fit.
2. **Evidence lost on recovery.** When both A/B slots were damaged (`SaveStatus::Corrupted`),
   the game started fresh and the next `save_write` replaced both slots. By the time a
   player reported a lost save, the damaged bytes were gone.
3. **Console RAM ceiling.** The base 4 MB N64 has less than 7 KB of heap slack (#210).
   Neither the N64 EEPROM nor the 3DS SD save path may gain code or change on-disk bytes.

## Decision

### 1. Real capacities (conservative `Caps` choice)

Every `Platform` implementation must accept `save_capacity()` bytes verbatim and reject
`save_capacity() + 1` with `SaveError::TooLarge`:

| Target | `Caps::save_bytes` | `Platform::save_capacity()` | Format |
|---|---|---|---|
| N64 (4 Kbit / 16 Kbit EEPROM) | 2048 | `eeprom_bytes - 16` (496 / 2032) | `"T2"` raw medium (unchanged) |
| 3DS (SD card) | 65 536 | `65 536 - 16 = 65 520` | `"T2"` slot files (unchanged) |
| PC (native / 3DS sim / N64 sim) | 1 MiB / 64 KB / 2 KB | `caps.save_bytes` | `"T2"` ≤ 65 535 B, `"T3"` above |
| Web (`localStorage`) | 1 MiB | `1 048 576` (0 in private/blocked storage) | `"T2"` ≤ 65 535 B, `"T3"` above |

**Conservative choice on console `Caps`:** `Caps::N64.save_bytes` (`2048`) and
`Caps::N3DS.save_bytes` (`65_536`) are left unchanged. Both name the physical medium /
slot-file ceiling including the 16-byte header, and console backends already subtract
`SLOT_HEADER` in `save_capacity()` (and `platform-3ds` sizes its scratch buffers from
`Caps::N3DS.save_bytes`, while tests call `save::capacity(Caps::N64.save_bytes)`).

### 2. Versioned `"T3"` host slot files

`trino_core::save` adds host-only slot functions (`encode_slot_v3`, `encode_host_slot`,
`parse_host_slot`, `read_host_slot_files`, `write_host_slot_files`,
`host_slot_files_fault`, `HostSlotStore`, `HostSlotError`, `HostWrite`). The console
functions (`plan_write`, `read_newest_status`, `read_slot_files`, `write_slot_files`,
`parse_slot`, `encode_slot`) are untouched, so console save code and `.text.trino_hot.*`
do not change (the `Platform` trait vtable adds one defaulted method entry for
`save_corrupted_backup`).

The `"T3"` header keeps the same `SLOT_HEADER = 16` bytes:

| Offset | Field | Meaning |
|---|---|---|
| `0..2` | `magic` | `"T3"` |
| `2..4` | `seq` | `u16` little-endian, same wrapping sequence space as `"T2"` |
| `4..8` | `len` | `u32` little-endian, exact payload byte length |
| `8..12` | `fnv1a` | `u32` little-endian over `h[2..8]`, `h[12..16]`, and `data` |
| `12` | `flags` | `FLAG_SUM_HEADER` (`4`) |
| `13` | `version` | `SLOT_V3_VERSION` (`1`); any other value returns `HostSlotError::UnsupportedVersion` |
| `14..16` | `reserved` | `[0, 0]` |

- **Writes:** `encode_host_slot` writes `"T2"` when `data.len() <= u16::MAX` (keeping
  small saves byte-identical to earlier builds) and `"T3"` above `u16::MAX`.
- **Reads:** `parse_host_slot` accepts `"T3"` (version 1) and `"T2"`; `read_host_slot_files`
  also falls back to the pre-slot legacy file when no slot is intact. A `"T3"` file with an
  unknown version byte is refused as `UnsupportedVersion`, surfaces to the game as
  `SaveStatus::UnsupportedVersion` (never `Ok`, even when the other slot holds an older
  intact `"T2"` save), and is copied aside before any write overwrites that slot.
- **Protecting future saves by default (`load_versioned` / `save_blocked`):**
  `trino_core::save::load_versioned` (and `load_game`) returns `len = 0`, `from = u16::MAX`
  and `status = SaveStatus::UnsupportedVersion` whenever `save_status()` is
  `SaveStatus::UnsupportedVersion`. Any game using the standard `l.from > SAVE_VERSION`
  guard (including `templates/new-game`, `examples/castle64`, and `examples/solid-eleven`,
  which also check `SaveStatus::UnsupportedVersion` explicitly and log a notice) therefore
  enables `save_blocked` automatically and never overwrites a future save by accident.
  **How a game saves anyway:** if the game asks the player to confirm starting fresh over a
  newer save, it clears its `save_blocked` flag and calls `Platform::save_write` /
  `Platform::save_begin` as usual — the host then copies the future-version slot aside to
  `.corrupted` (best effort) before replacing the slots.
- **What an older engine build does with a `"T3"` file:** an engine built before this ADR
  calls `read_slot_files` / `parse_slot`, which only recognizes `"T2"` and classifies
  `"T3"` as `SlotError::Foreign` (no sequence number). Consequently:
  - If one slot is `"T2"` and the other is a newer `"T3"`, the older engine reads the
    older `"T2"` with status `SaveStatus::Ok` (silently rolling back in time) and its next
    `save_write` overwrites the `"T3"` slot without keeping a copy.
  - If both slots are `"T3"`, the older engine reports `SaveStatus::Corrupted` (0 bytes)
    and its next `save_write` overwrites both slots without keeping a copy.
  This is inherent to downgrading to a build that predates `"T3"` and cannot be fixed
  retroactively in older binaries.
- **Tools & fuzzing:** `trino-asset-pipeline::saves` (`cargo xtask save inspect|corrupt`
  and the editor's Saves tab) decodes `"T3"`, reports unknown versions as `"unsupported"`
  (`SaveStatus::UnsupportedVersion`), and lists `<save>.corrupted` as `"corrupted-backup"`.
  `crates/fuzz`'s `save_frame` target fuzzes `parse_host_slot` and
  `read/write_host_slot_files` with a `"T3"` seed.

### 3. Damaged saves kept aside (one copy, best effort)

`write_host_slot_files` preserves one unreadable slot aside through
`HostSlotStore::copy_corrupted_slot` before overwriting it whenever:
- no slot is intact and at least one slot holds unreadable bytes (whether status is
  `Corrupted`, `UnsupportedVersion`, or `RecoveredFromBackup` because a pre-slot legacy
  file is still present on disk), or
- the slot about to be overwritten holds an unsupported future `"T3"` version.

Selection prefers an unsupported future version (newest `seq`), then a damaged slot with
a claimed `seq` (newest), then the larger non-empty file (slot A on a tie):

- **PC (`SaveFiles`):** copies the entire file from disk regardless of the active profile's
  scratch size (so opening a 200 KB PC save under a 64 KB console profile preserves all
  bytes) and writes `<save>.corrupted` atomically (`<save>.corrupted.tmp` → `write_all` →
  `sync_all` → `rename`, removing `.tmp` on failure).
- **Web (`Slots`):** writes `<key>.corrupted` in `localStorage` as base64 (one `setItem`).
  A 1 MiB slot is ~1.33 MiB in base64; two slots plus one `.corrupted` copy (~4.0 MiB)
  fit within the standard 5 MiB per-origin `localStorage` quota.
- **Best effort, never a blocker:** keeping `.corrupted` never prevents the game from
  saving. If writing `.corrupted` fails (full disk, blocked path, tight quota), the write
  proceeds anyway and logs a warning (`HostWrite::backup_failed`). On tight storage
  quotas (Web `localStorage`), if writing a new slot fails with `SaveError::Io`,
  `write_host_slot_files` reads the existing `.corrupted` bytes into its scratch buffer in
  memory, drops `.corrupted` (`HostSlotStore::drop_corrupted`), and retries the slot
  write; if the retry succeeds, the live save wins over the backup, and if the retry also
  fails, the backup bytes are restored in place so neither the backup nor the old intact
  slots are lost.
- **One copy, not a history:** a new corruption replaces `.corrupted`; normal writes while
  slots are intact leave `.corrupted` untouched.
- **Visibility to the game:** `Platform::save_corrupted_backup(&self) -> bool` (default
  `false`; `true` on PC/Web when `.corrupted` exists). A game can start fresh after
  `SaveStatus::Corrupted` / `UnsupportedVersion` and tell the player the evidence was
  preserved. Because the method has a default, `GAME_API_VERSION` does not bump.

### 4. Atomicity guarantees

- **PC:** `SaveFiles::write_atomic` writes to `<path>.tmp`, flushes with `sync_all`,
  deletes `<path>.tmp` on any write/sync/rename error (so a full disk never leaves a
  half-written `.tmp` behind for `read_slot` to pick up), atomically renames over
  `<path>`, and best-effort syncs the parent directory on Unix.
- **Web:** each `localStorage.setItem` is atomic per the HTML specification: a
  `QuotaExceededError` leaves the existing key value unchanged. Multi-key recovery writes
  run in order `.corrupted` → primary slot → secondary slot; `localStorage` exposes no
  explicit `fsync`, so durability to disk after the tab closes remains the browser's
  responsibility.

## Not done

Cursor control (issue #221, item 4) is tracked in a separate PR and ADR.
