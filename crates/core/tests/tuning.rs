//! A tuning table in a running game (issue #184, ADR 0087): `Live` starts as
//! the constants, takes a blob written for its fields and refuses any other
//! whole, with one line in the log. The impl is the one `cargo xtask tuning
//! export` writes, by hand.

use std::cell::RefCell;

use trino_core::tuning::{Live, TTUN_FORMAT, TTUN_MAGIC, Tuning, TuningError, TuningReader, parse};
use trino_core::{BlobId, Platform};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shop {
    price: i32,
    name: &'static str,
    odds: [f32; 2],
}

impl Tuning for Shop {
    const NAME: &'static str = "tuning/shop";
    const VERSION: u32 = 3;
    const SCHEMA: u32 = 0xABCD;
    const BAKED: &'static Self = &Shop {
        price: 10,
        name: "sword",
        odds: [0.5, 0.25],
    };
    fn read(r: &mut TuningReader<'static>) -> Option<Self> {
        Some(Shop {
            price: r.i32()?,
            name: r.text()?,
            odds: r.list(|r| r.f32())?,
        })
    }
}

fn blob(schema: u32, version: u32, price: i32, extra: &[u8]) -> &'static [u8] {
    let mut body = price.to_le_bytes().to_vec();
    body.extend(3u32.to_le_bytes());
    body.extend(b"axe");
    body.extend([0.75f32, 1.0].iter().flat_map(|v| v.to_le_bytes()));
    body.extend(extra);
    let mut out = TTUN_MAGIC.to_vec();
    for w in [TTUN_FORMAT, schema, version, body.len() as u32] {
        out.extend(w.to_le_bytes());
    }
    out.extend(body);
    out.leak()
}

#[derive(Default)]
struct Host {
    blob: Option<&'static [u8]>,
    log: RefCell<Vec<String>>,
}

impl Platform for Host {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, line: &str) {
        self.log.borrow_mut().push(line.to_string());
    }
    fn blob(&self, id: BlobId) -> Option<&'static [u8]> {
        self.blob.filter(|_| id == BlobId::from_path("tuning/shop"))
    }
}

#[test]
fn a_table_follows_its_blob_and_refuses_one_that_does_not_fit() {
    let mut host = Host::default();
    let mut shop = Live::<Shop>::new();
    assert_eq!((*shop, shop.version()), (*Shop::BAKED, 3));
    // No blob (`live` off, a packaged game without one): the constants.
    assert!(!shop.refresh(&host));
    assert_eq!(*shop, *Shop::BAKED);

    host.blob = Some(blob(Shop::SCHEMA, 4, 99, &[]));
    assert!(shop.refresh(&host));
    let new = Shop {
        price: 99,
        name: "axe",
        odds: [0.75, 1.0],
    };
    assert_eq!((*shop, shop.version()), (new, 4));
    assert!(!shop.refresh(&host), "the same blob again");

    // Refused whole, said once, and what the game had stays.
    for (bad, why) in [
        (blob(Shop::SCHEMA + 1, 5, 1, &[]), "its fields are not"),
        (blob(Shop::SCHEMA, 5, 1, &[0]), "damaged"),
        (b"TPFX" as &[u8], "not a tuning table"),
        (b"" as &[u8], "not a tuning table"),
    ] {
        host.blob = Some(bad);
        host.log.borrow_mut().clear();
        assert!(!shop.refresh(&host) && !shop.refresh(&host));
        assert_eq!((*shop, shop.version()), (new, 4), "{why}");
        let log = host.log.borrow();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(
            log[0].starts_with("TRINO_TUNING: tuning/shop refused (") && log[0].contains(why),
            "{log:?}"
        );
    }

    host.blob = Some(blob(Shop::SCHEMA, 6, 7, &[]));
    assert!(shop.refresh(&host), "a good one after a bad one");
    assert_eq!((shop.price, shop.version()), (7, 6));
}

#[test]
fn every_cut_of_a_blob_is_refused() {
    let whole = blob(Shop::SCHEMA, 1, 1, &[]);
    assert!(parse::<Shop>(whole).is_ok());
    for n in 0..whole.len() {
        assert!(parse::<Shop>(&whole[..n]).is_err(), "{n}");
        // The length says what is there, and the values don't fit in it.
        if n >= 20 {
            let mut cut = whole[..n].to_vec();
            cut[16..20].copy_from_slice(&((n - 20) as u32).to_le_bytes());
            assert_eq!(parse::<Shop>(cut.leak()), Err(TuningError::Damaged), "{n}");
        }
    }
}
