# ADR 0073: real save capacity and damaged saves kept aside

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
`host_slot_files_fault`, `HostSlotStore`, `HostSlotError`). The console functions
(`plan_write`, `read_newest_status`, `read_slot_files`, `write_slot_files`, `parse_slot`,
`encode_slot`) are untouched, so console binaries link none of the new code.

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
  unknown version byte is refused as `UnsupportedVersion` and never loaded as valid.
- **Tools & fuzzing:** `trino-asset-pipeline::saves` (`cargo xtask save inspect|corrupt`
  and the editor's Saves tab) decodes `"T3"`, reports unknown versions as `"unsupported"`,
  and lists `<save>.corrupted` as `"corrupted-backup"`. `crates/fuzz`'s `save_frame` target
  fuzzes `parse_host_slot` and `read/write_host_slot_files` with a `"T3"` seed.

### 3. Damaged saves kept aside (one copy)

When `write_host_slot_files` sees `r.slot.is_none() && r.status == SaveStatus::Corrupted`,
before writing the new save into slots A and B it picks one damaged slot (newest claimed
`seq`, else claimed header, else larger non-empty file, else slot A) and calls
`HostSlotStore::keep_corrupted(&bytes)`:

- **PC (`SaveFiles`):** writes `<save>.corrupted` atomically (`<save>.corrupted.tmp` →
  `write_all` → `sync_all` → `rename`, removing `.tmp` on failure).
- **Web (`Slots`):** writes `<key>.corrupted` in `localStorage` as base64 (one `setItem`).
  A 1 MiB slot is ~1.33 MiB in base64; two slots plus one `.corrupted` copy (~4.0 MiB)
  fit within the standard 5 MiB per-origin `localStorage` quota.
- **One copy, not a history:** a new corruption replaces `.corrupted`; normal writes while
  slots are intact leave `.corrupted` untouched.
- **Visibility to the game:** `Platform::save_corrupted_backup(&self) -> bool` (default
  `false`; `true` on PC/Web when `.corrupted` exists). A game can start fresh after
  `SaveStatus::Corrupted` and tell the player the damaged copy was preserved. Because the
  method has a default, `GAME_API_VERSION` does not bump and console backends add no code.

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
