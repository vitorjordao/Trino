//! Save recovery (issue #68) through the public API: the slot files of the
//! PC, the Web and the 3DS, the EEPROM's recovery status, fault injection,
//! and versioned saves with migration. Power cuts at every byte, a bit flip
//! at every bit, two machines' slots after a cloud sync: a read returns the
//! newest intact save or nothing, never a mix, and says which.

mod common;

use trino_core::save::{
    self, Lz, Medium, SLOT_HEADER, SlotStore, encode_slot, parse_slot, read_slot_files,
    slot_file_len, slot_files_fault, write_slot_files,
};
use trino_core::{SaveError, SaveFault, SaveStatus};

/// Two slot files and a legacy file in RAM. `cut`: bytes a slot write
/// still lands before the power fails (a store that writes in place, the
/// worst case; the real stores rename a flushed temp file).
#[derive(Default, Clone)]
struct Files {
    slots: [Option<Vec<u8>>; 2],
    legacy: Option<Vec<u8>>,
    cut: Option<usize>,
}

impl SlotStore for Files {
    fn read_slot(&mut self, slot: u8, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        Ok(self.slots[slot as usize].as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
    fn write_slot(&mut self, slot: u8, bytes: &[u8]) -> Result<(), SaveError> {
        let keep = self.cut.map_or(bytes.len(), |c| c.min(bytes.len()));
        let old = self.slots[slot as usize].take().unwrap_or_default();
        // In place: the new bytes over the old ones, up to the cut.
        let mut f = old;
        f.resize(f.len().max(keep), 0);
        f[..keep].copy_from_slice(&bytes[..keep]);
        if keep == bytes.len() {
            f.truncate(bytes.len());
        }
        self.slots[slot as usize] = Some(f);
        if let Some(c) = &mut self.cut {
            *c -= keep;
        }
        Ok(())
    }
    fn read_legacy(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        Ok(self.legacy.as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
}

const CAP: usize = 256;

/// Every byte and every bit natively; under Miri (the nightly job, issue
/// #121) a stride through the same loops, which keeps their logic and every
/// slot layout but not the hours an exhaustive run would take there.
const STRIDE: usize = if cfg!(miri) { 7 } else { 1 };

fn read(f: &mut Files) -> (Vec<u8>, SaveStatus) {
    let mut out = [0u8; CAP];
    let mut scratch = [0u8; CAP + SLOT_HEADER];
    let r = read_slot_files(f, &mut out, &mut scratch).unwrap();
    (out[..r.len.min(CAP)].to_vec(), r.status)
}

fn write(f: &mut Files, data: &[u8]) {
    let mut scratch = [0u8; CAP + SLOT_HEADER];
    let mut file = vec![0u8; slot_file_len(data.len())];
    write_slot_files(f, data, &mut scratch, &mut file).unwrap();
}

fn fault(f: &mut Files, fault: SaveFault) -> bool {
    let mut scratch = [0u8; CAP + SLOT_HEADER];
    slot_files_fault(f, fault, &mut scratch).unwrap()
}

#[test]
fn slot_files_alternate_and_each_read_reports_what_it_found() {
    let mut f = Files::default();
    assert_eq!(read(&mut f), (vec![], SaveStatus::Empty));
    write(&mut f, b"day=1");
    write(&mut f, b"day=2");
    assert!(
        f.slots.iter().all(Option::is_some),
        "two saves fill both slots"
    );
    assert_eq!(read(&mut f), (b"day=2".to_vec(), SaveStatus::Ok));
    write(&mut f, b"day=3");
    assert_eq!(read(&mut f), (b"day=3".to_vec(), SaveStatus::Ok));
    // Bit rot in the newest: the previous save, reported.
    assert!(fault(&mut f, SaveFault::FlipNewest));
    assert_eq!(
        read(&mut f),
        (b"day=2".to_vec(), SaveStatus::RecoveredFromBackup)
    );
    // The next save replaces the damaged slot, and the medium is whole.
    write(&mut f, b"day=4");
    assert_eq!(read(&mut f), (b"day=4".to_vec(), SaveStatus::Ok));
    assert!(fault(&mut f, SaveFault::TearNewest));
    assert_eq!(
        read(&mut f),
        (b"day=2".to_vec(), SaveStatus::RecoveredFromBackup)
    );
    // Damage everywhere: nothing, then a write repairs both slots.
    assert!(fault(&mut f, SaveFault::FlipAll));
    assert_eq!(read(&mut f), (vec![], SaveStatus::Corrupted));
    write(&mut f, b"day=5");
    assert_eq!(read(&mut f), (b"day=5".to_vec(), SaveStatus::Ok));
    assert!(
        f.slots
            .iter()
            .all(|s| s.as_deref().is_some_and(|b| parse_slot(b).is_ok()))
    );
}

#[test]
fn a_power_cut_at_every_byte_of_a_slot_write_keeps_a_whole_save() {
    let old = b"stars=12;coins=340;stage=4".to_vec();
    let new = b"stars=13;coins=355;stage=5;lives=2".to_vec();
    // From one save and from two (the cut write lands over the older one).
    for prior in [1usize, 2] {
        let mut base = Files::default();
        for k in 0..prior {
            write(&mut base, if k + 1 == prior { &old } else { b"stars=11" });
        }
        let total = slot_file_len(new.len());
        for cut in (0..=total).filter(|c| c.is_multiple_of(STRIDE) || *c == total) {
            let mut f = base.clone();
            f.cut = Some(cut);
            write(&mut f, &new);
            f.cut = None;
            let (data, status) = read(&mut f);
            if cut == total {
                assert_eq!((data, status), (new.clone(), SaveStatus::Ok));
            } else {
                assert_eq!(data, old, "prior {prior}, cut at byte {cut} of {total}");
                assert_ne!(status, SaveStatus::Corrupted);
            }
            // And the next save always lands.
            write(&mut f, b"after");
            assert_eq!(
                read(&mut f),
                (b"after".to_vec(), SaveStatus::Ok),
                "cut {cut}"
            );
        }
    }
}

#[test]
fn a_bit_flip_anywhere_reads_the_newest_the_previous_or_nothing() {
    let mut base = Files::default();
    write(&mut base, b"older save");
    write(&mut base, b"newest save");
    for slot in 0..2 {
        let len = base.slots[slot].as_ref().unwrap().len();
        for bit in (0..len * 8).step_by(STRIDE) {
            let mut f = base.clone();
            f.slots[slot].as_mut().unwrap()[bit / 8] ^= 1 << (bit % 8);
            let (data, status) = read(&mut f);
            let newest_slot = 1; // the second write went to B
            let in_body = bit >= SLOT_HEADER * 8;
            match (slot == newest_slot, data.as_slice()) {
                // Damage in the newest: the previous save. Its body's damage
                // is reported; a header's may claim an older sequence number
                // (or none, a flipped magic), which can't be told apart.
                (true, b"older save") => {
                    assert!(
                        !in_body || status == SaveStatus::RecoveredFromBackup,
                        "bit {bit}"
                    );
                    assert_ne!(status, SaveStatus::Corrupted);
                }
                // Damage in the older: the newest still reads. A flipped
                // sequence number may claim a newer save was lost.
                (false, b"newest save") => {
                    assert!(
                        !in_body || status == SaveStatus::Ok,
                        "bit {bit}: {status:?}"
                    );
                }
                (_, other) => panic!("slot {slot} bit {bit}: read {other:?} ({status:?})"),
            }
        }
    }
}

#[test]
fn two_machines_slots_after_a_cloud_sync_resolve_the_same_way_everywhere() {
    // Each machine saved once from the same start: both files carry
    // sequence number 1, with different data.
    let mut a = vec![0u8; 64];
    let mut b = vec![0u8; 64];
    let na = encode_slot(1, b"desk", &mut a).unwrap();
    let nb = encode_slot(1, b"laptop", &mut b).unwrap();
    let mut f = Files {
        slots: [Some(a[..na].to_vec()), Some(b[..nb].to_vec())],
        ..Files::default()
    };
    assert_eq!(
        read(&mut f),
        (b"desk".to_vec(), SaveStatus::Ok),
        "a tie goes to slot A"
    );
    // A later save outranks the tie, on either machine's numbering.
    write(&mut f, b"merged");
    assert_eq!(read(&mut f), (b"merged".to_vec(), SaveStatus::Ok));
    // Wrapping sequence numbers: 0 is newer than 0xFFFF.
    let n0 = encode_slot(0xFFFF, b"old", &mut a).unwrap();
    let n1 = encode_slot(0, b"new", &mut b).unwrap();
    let mut f = Files {
        slots: [Some(a[..n0].to_vec()), Some(b[..n1].to_vec())],
        ..Files::default()
    };
    assert_eq!(read(&mut f).0, b"new".to_vec());
}

#[test]
fn a_save_from_before_slot_files_reads_until_the_first_slot_write() {
    let mut f = Files {
        legacy: Some(b"legacy bytes".to_vec()),
        ..Files::default()
    };
    assert_eq!(read(&mut f), (b"legacy bytes".to_vec(), SaveStatus::Ok));
    write(&mut f, b"slots now");
    assert_eq!(read(&mut f), (b"slots now".to_vec(), SaveStatus::Ok));
    assert_eq!(
        f.legacy.as_deref(),
        Some(&b"legacy bytes"[..]),
        "the old file is left alone"
    );
    // Both slots damaged: the legacy save is what is left, reported.
    assert!(fault(&mut f, SaveFault::FlipAll));
    assert_eq!(
        read(&mut f),
        (b"legacy bytes".to_vec(), SaveStatus::RecoveredFromBackup)
    );
    // A slot file longer than any save of this game is not one of its own.
    let mut f = Files {
        slots: [Some(vec![b'T'; CAP * 4]), None],
        ..Files::default()
    };
    assert_eq!(read(&mut f), (vec![], SaveStatus::Corrupted));
}

#[test]
fn slot_files_refuse_every_inconsistency() {
    let mut buf = [0u8; 64];
    let n = encode_slot(7, b"abc", &mut buf).unwrap();
    let good = &buf[..n];
    assert_eq!(parse_slot(good).unwrap().data, b"abc");
    assert_eq!(
        parse_slot(&good[..n - 1]),
        Err(save::SlotError::Damaged(7)),
        "truncated"
    );
    let mut longer = good.to_vec();
    longer.push(0);
    assert_eq!(
        parse_slot(&longer),
        Err(save::SlotError::Damaged(7)),
        "trailing bytes"
    );
    assert_eq!(parse_slot(b"T2"), Err(save::SlotError::Foreign));
    assert_eq!(parse_slot(&[0xFF; 32]), Err(save::SlotError::Foreign));
    for at in 4..SLOT_HEADER {
        let mut bad = good.to_vec();
        bad[at] ^= 0x01;
        assert!(parse_slot(&bad).is_err(), "header byte {at}");
    }
    assert!(
        encode_slot(1, &[0; 70_000], &mut vec![0; 80_000]).is_none(),
        "u16 length"
    );
    assert!(
        encode_slot(1, b"abc", &mut [0u8; 10]).is_none(),
        "short output"
    );
}

// ------------------------------------------------------------ raw medium

struct Ram(Vec<u8>);

impl Medium for Ram {
    fn size(&self) -> usize {
        self.0.len()
    }
    fn read(&mut self, at: usize, buf: &mut [u8]) {
        buf.copy_from_slice(&self.0[at..at + buf.len()]);
    }
    fn write(&mut self, at: usize, data: &[u8]) {
        self.0[at..at + data.len()].copy_from_slice(data);
    }
}

fn eeprom_read(m: &mut Ram) -> (Vec<u8>, SaveStatus) {
    let mut out = vec![0u8; m.0.len()];
    let mut scratch = vec![0u8; m.0.len()];
    let (n, st) = save::read_newest_status(m, &mut out, &mut scratch);
    (out[..n].to_vec(), st)
}

fn eeprom_write(m: &mut Ram, data: &[u8]) {
    let mut body = vec![0u8; m.0.len()];
    let mut scratch = vec![0u8; m.0.len()];
    save::write_now(m, data, &mut body, &mut scratch, &mut Lz::default()).unwrap();
}

#[test]
fn the_eeprom_reports_recovery_and_its_faults_are_the_files() {
    for size in [512usize, 2048] {
        let mut m = Ram(vec![0xFF; size]);
        assert_eq!(eeprom_read(&mut m), (vec![], SaveStatus::Empty));
        eeprom_write(&mut m, b"stage=1;stars=3");
        eeprom_write(&mut m, b"stage=2;stars=7");
        assert_eq!(
            eeprom_read(&mut m),
            (b"stage=2;stars=7".to_vec(), SaveStatus::Ok)
        );
        let mut scratch = vec![0u8; size];
        assert!(save::medium_fault(
            &mut m,
            SaveFault::FlipNewest,
            &mut scratch
        ));
        assert_eq!(
            eeprom_read(&mut m),
            (b"stage=1;stars=3".to_vec(), SaveStatus::RecoveredFromBackup)
        );
        eeprom_write(&mut m, b"stage=3;stars=9");
        assert_eq!(
            eeprom_read(&mut m),
            (b"stage=3;stars=9".to_vec(), SaveStatus::Ok)
        );
        assert!(save::medium_fault(
            &mut m,
            SaveFault::TearNewest,
            &mut scratch
        ));
        assert_eq!(
            eeprom_read(&mut m),
            (b"stage=1;stars=3".to_vec(), SaveStatus::RecoveredFromBackup)
        );
        assert!(save::medium_fault(&mut m, SaveFault::FlipAll, &mut scratch));
        assert_eq!(eeprom_read(&mut m), (vec![], SaveStatus::Corrupted));
        // The next write is numbered past the damage: read back intact.
        eeprom_write(&mut m, b"stage=4");
        assert_eq!(eeprom_read(&mut m), (b"stage=4".to_vec(), SaveStatus::Ok));
        // Nothing to damage on a blank medium.
        let mut blank = Ram(vec![0xFF; size]);
        assert!(!save::medium_fault(
            &mut blank,
            SaveFault::FlipNewest,
            &mut scratch
        ));
    }
}

#[test]
fn a_torn_eeprom_write_over_the_older_slot_is_not_a_lost_save() {
    // The power fails while the body of the next save lands over the older
    // slot: its old header now fails its check, but what the read finds
    // is still the last save that finished.
    let mut m = Ram(vec![0xFF; 512]);
    eeprom_write(&mut m, b"first");
    eeprom_write(&mut m, b"second");
    let mut body = vec![0u8; 512];
    let mut scratch = vec![0u8; 512];
    let plan = save::plan_write(
        &mut m,
        b"third, never finished",
        &mut body,
        &mut scratch,
        &mut Lz::default(),
    )
    .unwrap();
    m.write(plan.offset + SLOT_HEADER, &body[..plan.body_len]);
    assert_eq!(eeprom_read(&mut m), (b"second".to_vec(), SaveStatus::Ok));
}

// --------------------------------------------------------- versioned saves

#[test]
fn versioned_saves_migrate_from_older_versions_and_refuse_newer_ones() {
    let mut p = common::MemoryPlatform::new(512);
    let mut buf = [0u8; 64];
    let mut v = [0u8; 64];
    // Version 1: coins only. Version 2 appends lives.
    let n = save::write_versioned(1, b"coins=7", &mut v).unwrap();
    assert_eq!(&v[..4], b"SV\x01\x00");
    trino_core::Platform::save_write(&mut p, &v[..n]).unwrap();
    let mut calls = 0;
    let mut migrate = |from: u16, d: &mut [u8], len: usize| {
        calls += 1;
        assert_eq!(from, 1);
        d[len..len + 8].copy_from_slice(b";lives=3");
        Some(len + 8)
    };
    let l = save::load_versioned(&mut p, &mut buf, 2, &mut migrate).unwrap();
    assert_eq!((l.len, l.from, l.migrated), (15, 1, true));
    assert_eq!(&buf[..l.len], b"coins=7;lives=3");
    assert_eq!(calls, 1);
    // The current version loads as is.
    let n = save::write_versioned(2, b"coins=1;lives=1", &mut v).unwrap();
    trino_core::Platform::save_write(&mut p, &v[..n]).unwrap();
    let l =
        save::load_versioned(&mut p, &mut buf, 2, &mut |_, _, _| panic!("no migration")).unwrap();
    assert_eq!(
        (&buf[..l.len], l.migrated),
        (&b"coins=1;lives=1"[..], false)
    );
    // A newer game's save: nothing loads (the game must not overwrite it
    // without asking), and `from` says why.
    let n = save::write_versioned(9, b"future", &mut v).unwrap();
    trino_core::Platform::save_write(&mut p, &v[..n]).unwrap();
    let l =
        save::load_versioned(&mut p, &mut buf, 2, &mut |_, _, _| panic!("no migration")).unwrap();
    assert_eq!((l.len, l.from), (0, 9));
    // A save from before the game tagged versions is version 0.
    trino_core::Platform::save_write(&mut p, b"raw").unwrap();
    let l = save::load_versioned(&mut p, &mut buf, 1, &mut |from, _, len| {
        assert_eq!(from, 0);
        Some(len)
    })
    .unwrap();
    assert_eq!((&buf[..l.len], l.from, l.migrated), (&b"raw"[..], 0, true));
    // A migration that gives up: defaults.
    trino_core::Platform::save_write(&mut p, b"raw").unwrap();
    let l = save::load_versioned(&mut p, &mut buf, 1, &mut |_, _, _| None).unwrap();
    assert_eq!(l.len, 0);
    assert_eq!(
        save::split_version(b"SV"),
        (0, &b"SV"[..]),
        "a short tag is data"
    );
}

struct Versioned {
    seen: Option<u16>,
}

impl trino_core::Game for Versioned {
    fn update(&mut self, _: &trino_core::InputState, _: &mut dyn trino_core::Audio, _: f32) {}
    fn render(&mut self, _: &mut dyn trino_core::Renderer) {}
    fn migrate_save(&mut self, from: u16, data: &mut [u8], len: usize) -> Option<usize> {
        self.seen = Some(from);
        data[len] = b'!';
        Some(len + 1)
    }
}

#[test]
fn games_migrate_through_their_own_hook() {
    let mut p = common::MemoryPlatform::new(512);
    let mut v = [0u8; 32];
    let n = save::write_versioned(3, b"old", &mut v).unwrap();
    trino_core::Platform::save_write(&mut p, &v[..n]).unwrap();
    let mut g = Versioned { seen: None };
    let mut buf = [0u8; 32];
    let l = save::load_game(&mut g, &mut p, &mut buf, 4).unwrap();
    assert_eq!((g.seen, &buf[..l.len]), (Some(3), &b"old!"[..]));
    // The trait's default gives up: defaults.
    struct Plain;
    impl trino_core::Game for Plain {
        fn update(&mut self, _: &trino_core::InputState, _: &mut dyn trino_core::Audio, _: f32) {}
        fn render(&mut self, _: &mut dyn trino_core::Renderer) {}
    }
    let l = save::load_game(&mut Plain, &mut p, &mut buf, 4).unwrap();
    assert_eq!(l.len, 0);
    assert_eq!(trino_core::Platform::save_status(&p), SaveStatus::Unknown);
    assert_eq!(
        trino_core::Platform::save_fault(&mut p, SaveFault::FlipNewest),
        Err(SaveError::Unsupported),
        "the default has no medium to damage"
    );
    assert!(!trino_core::Platform::save_corrupted_backup(&p));
}

// -------------------------------------------------- host slot files (T3)

/// Two host slot files, a legacy file, and a single corrupted-backup slot,
/// with optional I/O failure injection (simulated full disk / quota error).
#[derive(Default, Clone)]
struct HostFiles {
    slots: [Option<Vec<u8>>; 2],
    legacy: Option<Vec<u8>>,
    corrupted_backup: Option<Vec<u8>>,
    backup_writes: usize,
    fail_next_slot_write: bool,
    fail_next_backup_write: bool,
}

impl SlotStore for HostFiles {
    fn read_slot(&mut self, slot: u8, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        Ok(self.slots[slot as usize].as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
    fn write_slot(&mut self, slot: u8, bytes: &[u8]) -> Result<(), SaveError> {
        if self.fail_next_slot_write {
            self.fail_next_slot_write = false;
            return Err(SaveError::Io);
        }
        self.slots[slot as usize] = Some(bytes.to_vec());
        Ok(())
    }
    fn read_legacy(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        Ok(self.legacy.as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
}

impl save::HostSlotStore for HostFiles {
    fn keep_corrupted(&mut self, bytes: &[u8]) -> Result<(), SaveError> {
        if self.fail_next_backup_write {
            self.fail_next_backup_write = false;
            return Err(SaveError::Io);
        }
        self.backup_writes += 1;
        self.corrupted_backup = Some(bytes.to_vec());
        Ok(())
    }
}

#[test]
fn host_slots_accept_full_one_mib_and_keep_old_t2_readable() {
    let cap = trino_core::Caps::PC.save_bytes as usize;
    assert_eq!(cap, 1024 * 1024);
    let mut store = HostFiles::default();
    let mut scratch = vec![0u8; save::slot_file_len(cap)];
    let mut out = vec![0u8; cap];

    // An old "T2" save written by an earlier build still reads back intact.
    let mut old_file = vec![0u8; save::slot_file_len(64)];
    let n = save::encode_slot(4, b"legacy-t2-save", &mut old_file).unwrap();
    store.slots[0] = Some(old_file[..n].to_vec());
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r.len], r.status),
        (&b"legacy-t2-save"[..], SaveStatus::Ok)
    );

    // Exactly u16::MAX stays "T2"; u16::MAX + 1 switches to "T3".
    let boundary = vec![0xABu8; u16::MAX as usize];
    let mut file = vec![0u8; save::slot_file_len(boundary.len())];
    save::write_host_slot_files(&mut store, &boundary, &mut scratch, &mut file).unwrap();
    assert_eq!(&store.slots[1].as_ref().unwrap()[..2], b"T2");
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (boundary.len(), SaveStatus::Ok));
    assert_eq!(&out[..r.len], &boundary[..]);

    let over_u16: Vec<u8> = (0..(u16::MAX as usize + 1))
        .map(|i| (i * 13 + 3) as u8)
        .collect();
    let mut file = vec![0u8; save::slot_file_len(over_u16.len())];
    save::write_host_slot_files(&mut store, &over_u16, &mut scratch, &mut file).unwrap();
    assert_eq!(&store.slots[0].as_ref().unwrap()[..2], b"T3");
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (over_u16.len(), SaveStatus::Ok));
    assert_eq!(&out[..r.len], &over_u16[..]);

    // Exactly 1 MiB (Caps::PC / Caps::WEB save_bytes) round-trips byte for byte.
    let full: Vec<u8> = (0..cap)
        .map(|i| (i.wrapping_mul(37) ^ (i >> 8)) as u8)
        .collect();
    let mut file = vec![0u8; save::slot_file_len(cap)];
    save::write_host_slot_files(&mut store, &full, &mut scratch, &mut file).unwrap();
    assert_eq!(&store.slots[1].as_ref().unwrap()[..2], b"T3");
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (cap, SaveStatus::Ok));
    assert_eq!(&out[..r.len], &full[..]);

    // Faulting a 1 MiB "T3" slot falls back cleanly to the previous slot.
    assert!(save::host_slot_files_fault(&mut store, SaveFault::TearNewest, &mut scratch).unwrap());
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (r.len, r.status),
        (over_u16.len(), SaveStatus::RecoveredFromBackup)
    );
    assert_eq!(&out[..r.len], &over_u16[..]);
}

#[test]
fn t3_refuses_truncation_bit_flips_and_unknown_versions() {
    let payload = vec![0x5Au8; 70_000];
    let mut buf = vec![0u8; save::slot_file_len(payload.len())];
    let n = save::encode_slot_v3(12, &payload, &mut buf).unwrap();
    let good = &buf[..n];
    assert_eq!(save::parse_host_slot(good).unwrap().data, &payload[..]);

    // Cut in half (planted defect: truncated file).
    let half = &good[..n / 2];
    assert_eq!(
        save::parse_host_slot(half),
        Err(save::HostSlotError::Damaged(12))
    );

    // Mismatched header length even if the checksum matches the present bytes
    // (catches a missing `len != data.len()` check independently of FNV-1a).
    let mut forged = vec![0u8; save::SLOT_HEADER + 4];
    forged[0..2].copy_from_slice(b"T3");
    forged[2..4].copy_from_slice(&12u16.to_le_bytes());
    forged[4..8].copy_from_slice(&100u32.to_le_bytes()); // claims 100 bytes, only 4 present
    forged[12] = 4; // FLAG_SUM_HEADER
    forged[13] = save::SLOT_V3_VERSION;
    forged[16..20].copy_from_slice(b"abcd");
    let mut sum_input = Vec::new();
    sum_input.extend_from_slice(&forged[2..8]);
    sum_input.extend_from_slice(&forged[12..16]);
    sum_input.extend_from_slice(&forged[16..20]);
    forged[8..12].copy_from_slice(&save::checksum(&sum_input).to_le_bytes());
    assert_eq!(
        save::parse_host_slot(&forged),
        Err(save::HostSlotError::Damaged(12))
    );

    // Trailing byte.
    let mut extra = good.to_vec();
    extra.push(0);
    assert_eq!(
        save::parse_host_slot(&extra),
        Err(save::HostSlotError::Damaged(12))
    );

    // Unknown version byte (planted defect: future format version).
    for ver in [0u8, 2, 99] {
        let mut future = good.to_vec();
        future[13] = ver;
        assert_eq!(
            save::parse_host_slot(&future),
            Err(save::HostSlotError::UnsupportedVersion {
                seq: 12,
                version: ver
            })
        );
    }

    // Header and body bit flips.
    for at in [2usize, 4, 7, 8, 12, 14, 15, SLOT_HEADER + 1000] {
        let mut bad = good.to_vec();
        bad[at] ^= 0x01;
        assert!(save::parse_host_slot(&bad).is_err(), "byte {at}");
    }
}

#[test]
fn corrupted_host_save_is_kept_aside_once_and_disk_full_preserves_previous() {
    let mut store = HostFiles::default();
    let mut scratch = vec![0u8; save::slot_file_len(256)];
    let mut out = [0u8; 256];
    let mut file = vec![0u8; save::slot_file_len(256)];

    save::write_host_slot_files(&mut store, b"save-1", &mut scratch, &mut file).unwrap();
    save::write_host_slot_files(&mut store, b"save-2", &mut scratch, &mut file).unwrap();
    assert!(store.corrupted_backup.is_none());

    // Simulated full disk during a normal write: error returned, previous save intact.
    store.fail_next_slot_write = true;
    assert_eq!(
        save::write_host_slot_files(&mut store, b"save-3", &mut scratch, &mut file),
        Err(SaveError::Io)
    );
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((&out[..r.len], r.status), (&b"save-2"[..], SaveStatus::Ok));

    // Single-slot damage (RecoveredFromBackup): do not create a corrupted backup.
    assert!(save::host_slot_files_fault(&mut store, SaveFault::FlipNewest, &mut scratch).unwrap());
    save::write_host_slot_files(&mut store, b"save-3", &mut scratch, &mut file).unwrap();
    assert_eq!(store.backup_writes, 0);

    // Damage both slots: status is Corrupted; first write keeps one copy of
    // the newest damaged slot before overwriting.
    assert!(save::host_slot_files_fault(&mut store, SaveFault::FlipAll, &mut scratch).unwrap());
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (0, SaveStatus::Corrupted));

    // If keeping the corrupted copy fails (full disk / blocked path), the save
    // STILL succeeds (best-effort backup) and flags `backup_failed`.
    store.fail_next_backup_write = true;
    let w = save::write_host_slot_files(&mut store, b"fresh-0", &mut scratch, &mut file).unwrap();
    assert!(w.backup_failed, "backup failure is reported to the host");
    assert_eq!(store.backup_writes, 0);
    // Both slots must be repaired after a Corrupted state.
    assert!(
        store.slots.iter().all(|s| s
            .as_deref()
            .is_some_and(|b| save::parse_host_slot(b).is_ok())),
        "both slots repaired even when backup failed"
    );
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((&out[..r.len], r.status), (&b"fresh-0"[..], SaveStatus::Ok));

    // Damage both slots again and succeed: one copy kept aside, both slots repaired.
    assert!(save::host_slot_files_fault(&mut store, SaveFault::FlipAll, &mut scratch).unwrap());
    let expected_evidence = store.slots[0].clone().unwrap(); // tie broken toward A
    let w = save::write_host_slot_files(&mut store, b"fresh-1", &mut scratch, &mut file).unwrap();
    assert!(!w.backup_failed);
    assert_eq!(store.backup_writes, 1);
    assert_eq!(
        store.corrupted_backup.as_deref(),
        Some(expected_evidence.as_slice())
    );
    assert!(
        store.slots.iter().all(|s| s
            .as_deref()
            .is_some_and(|b| save::parse_host_slot(b).is_ok())),
        "both slots repaired after Corrupted"
    );
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((&out[..r.len], r.status), (&b"fresh-1"[..], SaveStatus::Ok));

    // Later normal writes leave the corrupted backup untouched.
    save::write_host_slot_files(&mut store, b"fresh-2", &mut scratch, &mut file).unwrap();
    assert_eq!(store.backup_writes, 1);
    assert_eq!(
        store.corrupted_backup.as_deref(),
        Some(expected_evidence.as_slice())
    );

    // Unknown future T3 version: reported as UnsupportedVersion (never Ok) and
    // copied aside before being overwritten.
    let mut future = vec![0u8; save::slot_file_len(12)];
    let n = save::encode_slot_v3(50, b"future-stuff", &mut future).unwrap();
    future.truncate(n);
    future[13] = 7; // unknown version
    store.slots = [Some(future.clone()), None];
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (0, SaveStatus::UnsupportedVersion));
    assert_eq!(r.next_seq, 51, "next_seq advances past future slot");
    let w = save::write_host_slot_files(&mut store, b"fresh-3", &mut scratch, &mut file).unwrap();
    assert!(!w.backup_failed);
    assert_eq!(store.backup_writes, 2, "replaces the single backup slot");
    assert_eq!(store.corrupted_backup.as_deref(), Some(future.as_slice()));
}

#[test]
fn legacy_save_with_two_damaged_slots_still_backs_up_and_repairs_both() {
    let mut store = HostFiles {
        legacy: Some(b"pre-slot-save".to_vec()),
        ..HostFiles::default()
    };
    let mut scratch = vec![0u8; save::slot_file_len(256)];
    let mut out = [0u8; 256];
    let mut file = vec![0u8; save::slot_file_len(256)];

    // Both slots exist and are damaged while the pre-slot legacy file is still on disk.
    let mut a = vec![0u8; save::slot_file_len(16)];
    let na = save::encode_slot(10, b"slot-a-old", &mut a).unwrap();
    a.truncate(na);
    a[SLOT_HEADER] ^= 0xFF;
    let mut b = vec![0u8; save::slot_file_len(16)];
    let nb = save::encode_slot(42, b"slot-b-new", &mut b).unwrap();
    b.truncate(nb);
    b[SLOT_HEADER] ^= 0xFF;
    store.slots = [Some(a), Some(b.clone())];

    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r.len], r.status),
        (&b"pre-slot-save"[..], SaveStatus::RecoveredFromBackup)
    );
    assert_eq!(
        r.next_seq, 43,
        "next_seq must advance past the newest damaged slot (42)"
    );

    // Writing now must STILL copy the newest damaged slot aside AND repair both slots.
    let w =
        save::write_host_slot_files(&mut store, b"after-legacy", &mut scratch, &mut file).unwrap();
    assert!(!w.backup_failed);
    assert_eq!(store.backup_writes, 1);
    assert_eq!(store.corrupted_backup.as_deref(), Some(b.as_slice()));
    assert!(
        store.slots.iter().all(|s| s
            .as_deref()
            .is_some_and(|bytes| save::parse_host_slot(bytes).is_ok())),
        "both damaged slots must be repaired"
    );
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r.len], r.status),
        (&b"after-legacy"[..], SaveStatus::Ok)
    );
}

#[test]
fn future_version_beside_intact_t2_is_reported_and_kept_aside_before_overwrite() {
    let mut store = HostFiles::default();
    let mut scratch = vec![0u8; save::slot_file_len(256)];
    let mut out = [0u8; 256];
    let mut file = vec![0u8; save::slot_file_len(256)];

    let mut good_a = vec![0u8; save::slot_file_len(16)];
    let na = save::encode_slot(1, b"older-t2", &mut good_a).unwrap();
    good_a.truncate(na);

    let mut future_b = vec![0u8; save::slot_file_len(16)];
    let nb = save::encode_slot_v3(2, b"newer-t3-v2", &mut future_b).unwrap();
    future_b.truncate(nb);
    future_b[13] = 2; // future T3 version

    store.slots = [Some(good_a), Some(future_b.clone())];

    // Reading tells the game UnsupportedVersion (never Ok).
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r.len], r.status),
        (&b"older-t2"[..], SaveStatus::UnsupportedVersion)
    );
    assert_eq!(r.next_slot, 1, "would overwrite slot B");
    assert_eq!(r.next_seq, 3, "next_seq advances past future slot's seq 2");

    // Writing overwrites slot B, so it must preserve future_b in `.corrupted` first.
    let w = save::write_host_slot_files(&mut store, b"overwrite", &mut scratch, &mut file).unwrap();
    assert!(!w.backup_failed);
    assert_eq!(store.backup_writes, 1);
    assert_eq!(store.corrupted_backup.as_deref(), Some(future_b.as_slice()));
    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r.len], r.status),
        (&b"overwrite"[..], SaveStatus::Ok)
    );
}

#[test]
fn next_seq_advances_past_damaged_slots_so_partial_repair_reads_ok() {
    let mut store = HostFiles::default();
    let mut scratch = vec![0u8; save::slot_file_len(256)];
    let mut out = [0u8; 256];
    let mut file = vec![0u8; save::slot_file_len(256)];

    let mut bad_a = vec![0u8; save::slot_file_len(16)];
    let na = save::encode_slot(42, b"damaged-42", &mut bad_a).unwrap();
    bad_a.truncate(na);
    bad_a[SLOT_HEADER] ^= 0xFF;
    store.slots = [Some(bad_a.clone()), Some(bad_a)];

    let r = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(r.status, SaveStatus::Corrupted);
    assert_eq!(r.next_seq, 43);

    // Simulate a cut between repairing slot A and slot B: slot A has seq 43,
    // slot B still has damaged seq 42. Reading must report Ok (43 > 42), not
    // RecoveredFromBackup (which would happen if next_seq ignored damaged slots).
    let n = save::encode_host_slot(r.next_seq, b"new-43", &mut file).unwrap();
    store.slots[0] = Some(file[..n].to_vec());
    let r2 = save::read_host_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        (&out[..r2.len], r2.status),
        (&b"new-43"[..], SaveStatus::Ok)
    );
}

#[test]
fn console_eeprom_and_3ds_capacities_accept_exact_limit_and_reject_plus_one() {
    // N64 EEPROMs (4 Kbit = 512 B, 16 Kbit = 2048 B): exact save::capacity() fits, +1 fails.
    for size in [512usize, 2048] {
        let cap = save::capacity(size);
        let mut m = Ram(vec![0xFF; size]);
        let exact: Vec<u8> = (0..cap).map(|i| (i * 29 + 5) as u8).collect();
        let mut body = vec![0u8; size];
        let mut scratch = vec![0u8; size];
        save::write_now(&mut m, &exact, &mut body, &mut scratch, &mut Lz::default()).unwrap();
        let (back, st) = eeprom_read(&mut m);
        assert_eq!((back, st), (exact, SaveStatus::Ok));
        let over = vec![1u8; cap + 1];
        assert_eq!(
            save::plan_write(&mut m, &over, &mut body, &mut scratch, &mut Lz::default()),
            Err(SaveError::TooLarge {
                len: cap + 1,
                capacity: cap
            })
        );
    }

    // 3DS slot files: Caps::N3DS.save_bytes - SLOT_HEADER = 65_520 fits "T2", +1 fails.
    let cap_3ds = trino_core::Caps::N3DS.save_bytes as usize - SLOT_HEADER;
    assert_eq!(cap_3ds, 65_520);
    let mut store = Files::default();
    let exact: Vec<u8> = (0..cap_3ds).map(|i| (i * 17 + 1) as u8).collect();
    let mut scratch = vec![0u8; trino_core::Caps::N3DS.save_bytes as usize];
    let mut file = vec![0u8; save::slot_file_len(cap_3ds)];
    write_slot_files(&mut store, &exact, &mut scratch, &mut file).unwrap();
    assert_eq!(&store.slots[0].as_ref().unwrap()[..2], b"T2");
    let mut out = vec![0u8; cap_3ds];
    let r = read_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!((r.len, r.status), (cap_3ds, SaveStatus::Ok));
    assert_eq!(out, exact);
    let over = vec![0u8; cap_3ds + 1];
    let mut over_file = vec![0u8; trino_core::Caps::N3DS.save_bytes as usize];
    assert_eq!(
        write_slot_files(&mut store, &over, &mut scratch, &mut over_file),
        Err(SaveError::TooLarge {
            len: cap_3ds + 1,
            capacity: cap_3ds
        })
    );
}

#[test]
fn failed_retry_after_dropping_corrupted_restores_backup_bytes() {
    struct AlwaysFailWriteStore {
        corrupted: Option<Vec<u8>>,
        drops: usize,
        writes: usize,
    }
    impl SlotStore for AlwaysFailWriteStore {
        fn read_slot(&mut self, _: u8, _: &mut [u8]) -> Result<Option<usize>, SaveError> {
            Ok(None)
        }
        fn write_slot(&mut self, _: u8, _: &[u8]) -> Result<(), SaveError> {
            self.writes += 1;
            Err(SaveError::Io)
        }
        fn read_legacy(&mut self, _: &mut [u8]) -> Result<Option<usize>, SaveError> {
            Ok(None)
        }
    }
    impl save::HostSlotStore for AlwaysFailWriteStore {
        fn keep_corrupted(&mut self, bytes: &[u8]) -> Result<(), SaveError> {
            self.corrupted = Some(bytes.to_vec());
            Ok(())
        }
        fn read_corrupted(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
            Ok(self.corrupted.as_ref().map(|b| {
                let n = b.len().min(buf.len());
                buf[..n].copy_from_slice(&b[..n]);
                b.len()
            }))
        }
        fn drop_corrupted(&mut self) -> bool {
            if self.corrupted.take().is_some() {
                self.drops += 1;
                true
            } else {
                false
            }
        }
    }

    let original = b"preserved-damaged-slot-bytes".to_vec();
    let mut store = AlwaysFailWriteStore {
        corrupted: Some(original.clone()),
        drops: 0,
        writes: 0,
    };
    let mut scratch = vec![0u8; save::slot_file_len(128)];
    let mut file = vec![0u8; save::slot_file_len(128)];
    let res = save::write_host_slot_files(&mut store, b"new-save", &mut scratch, &mut file);
    assert_eq!(res, Err(SaveError::Io));
    assert_eq!(store.writes, 2, "must try once, drop backup, then retry");
    assert_eq!(store.drops, 1);
    assert_eq!(
        store.corrupted.as_deref(),
        Some(original.as_slice()),
        "failed retry must restore the dropped `.corrupted` bytes from memory"
    );
}

#[test]
fn load_versioned_blocks_saving_on_unsupported_slot_version() {
    struct FutureStatusPlatform {
        data: Vec<u8>,
    }
    impl trino_core::Platform for FutureStatusPlatform {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn save_capacity(&self) -> usize {
            256
        }
        fn save_read(&mut self, buf: &mut [u8]) -> Result<usize, SaveError> {
            let n = self.data.len().min(buf.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            Ok(n)
        }
        fn save_status(&self) -> SaveStatus {
            SaveStatus::UnsupportedVersion
        }
    }

    // Both when no readable slot exists (0 bytes) and when an older intact T2
    // slot sits beside a future T3 slot, load_versioned reports len == 0 and
    // from > current so callers checking `l.from > SAVE_VERSION` turn on
    // `save_blocked` without overwriting the future save.
    let mut v1 = [0u8; 32];
    let n1 = save::write_versioned(1, b"older-t2-payload", &mut v1).unwrap();
    for data in [Vec::new(), v1[..n1].to_vec()] {
        let mut p = FutureStatusPlatform { data };
        let mut buf = [0u8; 64];
        let l = save::load_versioned(&mut p, &mut buf, 1, &mut |_, _, _| {
            panic!("unsupported container version must not run migration")
        })
        .unwrap();
        assert_eq!(l.len, 0);
        assert!(l.from > 1, "from ({}) must exceed current version", l.from);
        assert_eq!(l.status, SaveStatus::UnsupportedVersion);
    }
}
