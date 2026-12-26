//! PC saves through the public `Platform` API: round trip, the size limit,
//! the non-blocking `save_begin`/`save_step` pair (immediate on PC), and a
//! crash between the flushed temp file and the rename.

use trino_core::{Caps, Platform, SaveError};
use trino_platform_pc::PcPlatform;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("trino-save-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn write_read_and_limits() {
    let d = dir("rw");
    let mut p = PcPlatform::new(&Caps::N64).with_save_file(d.join("game.sav"));
    let cap = p.save_capacity();
    assert!(cap > 0);
    let mut buf = vec![0u8; cap];
    assert_eq!(p.save_read(&mut buf), Ok(0), "no save yet");
    p.save_write(b"day=3").unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(&buf[..5], b"day=3");
    assert!(matches!(
        p.save_write(&vec![0u8; cap + 1]),
        Err(SaveError::TooLarge { .. })
    ));
    assert_eq!(
        p.save_read(&mut buf),
        Ok(5),
        "a refused save keeps the old one"
    );
    // Non-blocking API: done after begin on PC, and step reports done.
    p.save_begin(b"day=4").unwrap();
    assert_eq!(p.save_step(1000), Ok(true));
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(&buf[..5], b"day=4");
    assert!(!d.join("game.tmp").exists(), "temp file renamed away");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_crash_before_the_rename_keeps_the_new_save() {
    let d = dir("crash");
    std::fs::create_dir_all(&d).unwrap();
    // What a crash between remove/rename leaves: only the temp file.
    std::fs::write(d.join("game.tmp"), b"day=9").unwrap();
    let mut p = PcPlatform::new(&Caps::N64).with_save_file(d.join("game.sav"));
    let mut buf = [0u8; 16];
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(&buf[..5], b"day=9");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_save_file_configured_is_unsupported() {
    let mut p = PcPlatform::new(&Caps::N64);
    let mut buf = [0u8; 4];
    assert_eq!(p.save_read(&mut buf), Err(SaveError::Unsupported));
    assert_eq!(p.save_write(b"x"), Err(SaveError::Unsupported));
}

/// Issue #68: saves alternate between `<save>.a` and `<save>.b`, a damaged
/// newest falls back to the previous one (and says so), the save path from
/// before slot files still reads, and a crash between a slot's flushed
/// temp file and its rename keeps the new slot.
#[test]
fn slots_alternate_recover_and_read_the_old_file() {
    use trino_core::{SaveFault, SaveStatus};
    let d = dir("slots");
    std::fs::create_dir_all(&d).unwrap();
    // A save the PC wrote before slot files: raw bytes at the save path.
    std::fs::write(d.join("game.sav"), b"old=1").unwrap();
    let mut p = PcPlatform::new(&Caps::N64).with_save_file(d.join("game.sav"));
    let mut buf = [0u8; 32];
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(
        (&buf[..5], p.save_status()),
        (&b"old=1"[..], SaveStatus::Ok)
    );
    p.save_write(b"day=1").unwrap();
    p.save_write(b"day=2").unwrap();
    assert!(d.join("game.sav.a").exists() && d.join("game.sav.b").exists());
    assert_eq!(
        std::fs::read(d.join("game.sav")).unwrap(),
        b"old=1",
        "left alone"
    );
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(
        (&buf[..5], p.save_status()),
        (&b"day=2"[..], SaveStatus::Ok)
    );
    p.save_fault(SaveFault::FlipNewest).unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(
        (&buf[..5], p.save_status()),
        (&b"day=1"[..], SaveStatus::RecoveredFromBackup)
    );
    p.save_write(b"day=3").unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(
        (&buf[..5], p.save_status()),
        (&b"day=3"[..], SaveStatus::Ok)
    );
    // A crash after the temp file was flushed, before the rename.
    let newest = if std::fs::read(d.join("game.sav.a"))
        .unwrap()
        .ends_with(b"day=3")
    {
        "a"
    } else {
        "b"
    };
    let other = if newest == "a" { "b" } else { "a" };
    let slot = d.join(format!("game.sav.{other}"));
    let mut next = vec![0u8; 64];
    let n = trino_core::save::encode_slot(99, b"day=4", &mut next).unwrap();
    std::fs::remove_file(&slot).unwrap();
    std::fs::write(d.join(format!("game.sav.{other}.tmp")), &next[..n]).unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(&buf[..5], b"day=4");
    // Everything damaged: the old file is what is left.
    // (The fault rewrites each slot through its temp file and rename.)
    p.save_fault(SaveFault::FlipAll).unwrap();
    assert!(!d.join(format!("game.sav.{other}.tmp")).exists());
    assert_eq!(p.save_read(&mut buf), Ok(5));
    assert_eq!(
        (&buf[..5], p.save_status()),
        (&b"old=1"[..], SaveStatus::RecoveredFromBackup)
    );
    // No save file configured: no fault to inject.
    let mut none = PcPlatform::new(&Caps::N64);
    assert_eq!(
        none.save_fault(SaveFault::FlipNewest),
        Err(SaveError::Unsupported)
    );
    assert!(!none.save_corrupted_backup());
    let _ = std::fs::remove_dir_all(&d);
}

/// Issue #221, item 2: every PC profile accepts exactly `save_capacity()` bytes
/// (including 64 KB on the 3DS profile and 1 MiB on the PC profile) and refuses
/// `save_capacity() + 1` with `TooLarge`, while old `"T2"` saves still read.
#[test]
fn every_pc_profile_writes_its_exact_save_capacity() {
    use trino_core::SaveStatus;
    for (name, caps) in [("n64", Caps::N64), ("3ds", Caps::N3DS), ("pc", Caps::PC)] {
        let d = dir(&format!("cap-{name}"));
        let path = d.join("game.sav");
        let mut p = PcPlatform::new(&caps).with_save_file(&path);
        let cap = p.save_capacity();
        assert_eq!(cap, caps.save_bytes as usize);
        let exact: Vec<u8> = (0..cap)
            .map(|i| (i.wrapping_mul(31).wrapping_add(9) & 0xFF) as u8)
            .collect();
        p.save_write(&exact).unwrap();
        let mut back = vec![0u8; cap];
        assert_eq!(p.save_read(&mut back), Ok(cap));
        assert_eq!(p.save_status(), SaveStatus::Ok);
        assert_eq!(back, exact);
        // One byte past the limit fails and keeps the previous save intact.
        let over = vec![0xEEu8; cap + 1];
        assert_eq!(
            p.save_write(&over),
            Err(SaveError::TooLarge {
                len: cap + 1,
                capacity: cap
            })
        );
        assert_eq!(p.save_read(&mut back), Ok(cap));
        assert_eq!(back, exact);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Issue #221, item 3: when both slots are unreadable (corrupted, truncated or
/// unknown version), the next write keeps one copy at `<save>.corrupted` before
/// replacing the slots, tells the game via `save_corrupted_backup()`, and never
/// grows a history. A failed atomic write (simulated full disk / blocked temp)
/// leaves the previous save intact with no `.tmp` left behind.
#[test]
fn damaged_save_is_kept_aside_once_and_failed_writes_stay_atomic() {
    use trino_core::{SaveFault, SaveStatus};
    let d = dir("corrupted-backup");
    let path = d.join("game.sav");
    let mut p = PcPlatform::new(&Caps::PC).with_save_file(&path);
    assert!(!p.save_corrupted_backup());

    // Old T2 saves on disk, then both damaged.
    p.save_write(b"progress=1").unwrap();
    p.save_write(b"progress=2").unwrap();
    p.save_fault(SaveFault::FlipAll).unwrap();
    let newest_damaged = std::fs::read(d.join("game.sav.b")).unwrap();

    let mut buf = [0u8; 64];
    assert_eq!(p.save_read(&mut buf), Ok(0));
    assert_eq!(p.save_status(), SaveStatus::Corrupted);
    assert!(!p.save_corrupted_backup());

    // First write after corruption keeps the damaged evidence aside.
    p.save_write(b"fresh=1").unwrap();
    assert!(p.save_corrupted_backup());
    assert_eq!(
        std::fs::read(d.join("game.sav.corrupted")).unwrap(),
        newest_damaged
    );
    assert!(!d.join("game.sav.corrupted.tmp").exists());
    assert_eq!(p.save_read(&mut buf), Ok(7));
    assert_eq!(
        (&buf[..7], p.save_status()),
        (&b"fresh=1"[..], SaveStatus::Ok)
    );

    // Later normal writes leave the single backup untouched and create no extra files.
    p.save_write(b"fresh=2").unwrap();
    p.save_write(b"fresh=3").unwrap();
    assert_eq!(
        std::fs::read(d.join("game.sav.corrupted")).unwrap(),
        newest_damaged
    );
    let corrupted_files: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("corrupted"))
        .collect();
    assert_eq!(corrupted_files.len(), 1, "one copy, not a history");

    // A second corruption replaces the single `.corrupted` copy (truncated T3 v1 file).
    let mut t3_buf = vec![0u8; trino_core::save::slot_file_len(32)];
    let t3_len = trino_core::save::encode_slot_v3(5, &[0xABu8; 32], &mut t3_buf).unwrap();
    let truncated = t3_buf[..t3_len / 2].to_vec();
    std::fs::write(d.join("game.sav.a"), &truncated).unwrap();
    std::fs::remove_file(d.join("game.sav.b")).unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(0));
    assert_eq!(p.save_status(), SaveStatus::Corrupted);
    p.save_write(b"fresh=4").unwrap();
    assert_eq!(
        std::fs::read(d.join("game.sav.corrupted")).unwrap(),
        truncated
    );

    // Failed write (temp path blocked by a directory, like a write failure / full disk):
    // previous save stays readable and intact.
    // Slot 0 holds fresh=4 (repaired both slots; slot A wins ties, so next_slot is B).
    let blocked_tmp = d.join("game.sav.b.tmp");
    std::fs::create_dir(&blocked_tmp).unwrap();
    assert_eq!(p.save_write(b"must-fail"), Err(SaveError::Io));
    let _ = std::fs::remove_dir(&blocked_tmp);
    assert_eq!(p.save_read(&mut buf), Ok(7));
    assert_eq!(
        (&buf[..7], p.save_status()),
        (&b"fresh=4"[..], SaveStatus::Ok)
    );

    // Failed rename (destination slot B is a directory, so `.tmp` writes and
    // syncs fine via `SaveFiles::write_slot`, then `rename` fails with EISDIR):
    // `.tmp` MUST be removed on failure and slot A stays intact.
    std::fs::remove_file(d.join("game.sav.b")).unwrap();
    std::fs::create_dir(d.join("game.sav.b")).unwrap();
    assert_eq!(
        trino_core::save::SlotStore::write_slot(
            &mut trino_platform_pc::system::SaveFiles(&path),
            1,
            b"rename-fails"
        ),
        Err(SaveError::Io)
    );
    assert!(
        !d.join("game.sav.b.tmp").exists(),
        ".tmp must be deleted when rename fails"
    );
    std::fs::remove_dir(d.join("game.sav.b")).unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(7));
    assert_eq!(
        (&buf[..7], p.save_status()),
        (&b"fresh=4"[..], SaveStatus::Ok)
    );

    // Best-effort backup: if `.corrupted` cannot be written (blocked by a
    // directory), the game STILL saves after Corrupted instead of getting stuck.
    std::fs::remove_file(d.join("game.sav.corrupted")).unwrap();
    std::fs::create_dir(d.join("game.sav.corrupted")).unwrap();
    p.save_fault(SaveFault::FlipAll).unwrap();
    assert_eq!(p.save_read(&mut buf), Ok(0));
    assert_eq!(p.save_status(), SaveStatus::Corrupted);
    p.save_write(b"unblocked-save")
        .expect("backup failure must not block saving");
    assert_eq!(p.save_read(&mut buf), Ok(14));
    assert_eq!(
        (&buf[..14], p.save_status()),
        (&b"unblocked-save"[..], SaveStatus::Ok)
    );
    std::fs::remove_dir(d.join("game.sav.corrupted")).unwrap();

    // Whole-file backup across profiles (A5): a 200 KB PC save opened under
    // the 64 KB 3DS profile is copied whole (all 200 016 bytes), not truncated.
    let big_payload = vec![0x3Cu8; 200_000];
    p.save_write(&big_payload).unwrap();
    let expected_big_slot = std::fs::read(d.join("game.sav.a"))
        .ok()
        .filter(|b| b.len() == trino_core::save::slot_file_len(200_000))
        .unwrap_or_else(|| std::fs::read(d.join("game.sav.b")).unwrap());
    assert_eq!(expected_big_slot.len(), 200_016);
    // Remove the smaller slot so the 3DS profile sees only the oversized file.
    let other_slot = if std::fs::read(d.join("game.sav.a")).unwrap().len() == 200_016 {
        d.join("game.sav.b")
    } else {
        d.join("game.sav.a")
    };
    let _ = std::fs::remove_file(other_slot);
    let mut p3ds = PcPlatform::new(&Caps::N3DS).with_save_file(&path);
    assert_eq!(p3ds.save_read(&mut buf), Ok(0));
    assert_eq!(p3ds.save_status(), SaveStatus::Corrupted);
    p3ds.save_write(b"3ds-save").unwrap();
    assert_eq!(
        std::fs::read(d.join("game.sav.corrupted")).unwrap().len(),
        200_016,
        "corrupted copy must not be truncated to the smaller profile's scratch"
    );

    let _ = std::fs::remove_dir_all(&d);
}
