//! `castle64::entity_layout` on the PC: the `entity layout` self-test
//! step's workload, whose hash every target (ares, Azahar, the browsers)
//! must reproduce in every layout, and (ignored) its cost on this machine:
//!
//! ```text
//! cargo test --release -p xtask --test entity_layout -- --ignored --nocapture
//! ```

use std::mem::MaybeUninit;

use castle64::entity_layout::{self, COUNTS, LAYOUTS, Scratch, ScratchFn};
use trino_platform_pc::{PcPlatform, SimProfile};

/// The PC platform's clock and a `Vec` per cell.
struct Host(PcPlatform);

impl Scratch for Host {
    fn with_scratch(&mut self, bytes: usize, f: &mut ScratchFn<'_>) -> bool {
        let mut v: Vec<MaybeUninit<u8>> = Vec::with_capacity(bytes);
        // SAFETY: `MaybeUninit` needs no initialization.
        unsafe { v.set_len(bytes) };
        f(&mut v, &mut self.0);
        true
    }
}

fn host() -> Host {
    Host(PcPlatform::new(&SimProfile::N64.caps()))
}

#[test]
fn every_layout_runs_the_pinned_workload() {
    let c = entity_layout::measure(&mut host(), 0).unwrap();
    for (row, n) in c.cells.iter().zip(COUNTS) {
        for (name, v) in LAYOUTS.iter().zip(row) {
            assert!(v.ran, "{name} n={n} did not run");
            assert_eq!(v.hash, row[0].hash, "{name} n={n} played another workload");
        }
    }
    let got = c.cells.map(|row| row[0].hash);
    assert_eq!(
        got,
        entity_layout::HASHES,
        "the workload moved: set HASHES to {got:#010x?} if on purpose"
    );
    // The bytes each layout holds per entity.
    let [store, aos, soa] = c.cells[1];
    assert!(store.bytes > aos.bytes && aos.bytes >= 64 * 128, "{c:?}");
    assert!(soa.bytes <= aos.bytes + 64, "{c:?}");
}

/// A host that lends nothing skips the step; one that lends all but the
/// last count passes; one that refuses a required count fails.
#[test]
fn a_host_short_of_memory_skips_only_the_last_count() {
    struct Short(PcPlatform, usize);
    impl Scratch for Short {
        fn with_scratch(&mut self, bytes: usize, f: &mut ScratchFn<'_>) -> bool {
            if bytes > self.1 {
                return false;
            }
            let mut v: Vec<MaybeUninit<u8>> = Vec::with_capacity(bytes);
            // SAFETY: `MaybeUninit` needs no initialization.
            unsafe { v.set_len(bytes) };
            f(&mut v, &mut self.0);
            true
        }
    }
    let p = || PcPlatform::new(&SimProfile::N64.caps());
    let none = entity_layout::measure(&mut Short(p(), 0), 0);
    assert!(none.is_err(), "{none:?}");
    // Every 128 cell fits (the biggest, the store's, needs ~110 KB); the 512
    // store (~390 KB with 312-byte `Entity`s, more on 64-bit hosts) doesn't.
    let biggest_128 = 256 * 1024;
    let c = entity_layout::measure(&mut Short(p(), biggest_128), 0).unwrap();
    assert!(c.cells[1].iter().all(|v| v.ran));
    assert!(c.cells[2].iter().any(|v| !v.ran), "{c:?}");
}

#[test]
#[ignore = "a benchmark: run in release with --nocapture"]
fn entity_layout_bench() {
    println!(
        "size_of: Entity {} Option<Entity> {} Actor {} Motion {}",
        size_of::<trino_core::Entity>(),
        size_of::<Option<trino_core::Entity>>(),
        size_of::<entity_layout::Actor>(),
        size_of::<entity_layout::Motion>(),
    );
    let min_us = std::env::var("TRINO_ENTITY_MIN_US")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200_000);
    let c = entity_layout::measure(&mut host(), min_us).unwrap();
    println!(
        "{:<6} {:>4} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>8}",
        "layout",
        "n",
        "update",
        "upd_cold",
        "query",
        "q_cold",
        "snapshot",
        "hash",
        "bytes",
        "ns/ent"
    );
    let us = |c: u32| c as f64 / 100.0;
    for row in &c.cells {
        for (name, v) in LAYOUTS.iter().zip(row) {
            println!(
                "{name:<6} {:>4} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>8} {:>8.1}",
                v.n,
                us(v.update_cus),
                us(v.update_cold_cus),
                us(v.query_cus),
                us(v.query_cold_cus),
                us(v.snapshot_cus),
                us(v.hash_cus),
                v.bytes,
                us(v.update_cus) * 1000.0 / v.n as f64,
            );
        }
    }
}
