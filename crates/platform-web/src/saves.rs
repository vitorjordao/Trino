//! The Web's save slots (issue #68): `localStorage` keys `<key>.a` and
//! `<key>.b`, each a base64 slot file ([`trino_core::save`]'s slot files,
//! as on the PC and the 3DS). One `setItem` replaces a slot atomically (a
//! quota error leaves the old one), and the slot that holds the newest
//! intact save is never the one written. The bare `<key>` is the save from
//! before slot files (base64 of the raw bytes), read only when no slot is
//! intact. Browser-free, so host tests cover it with a map.

use trino_core::SaveError;
use trino_core::save::{HostSlotStore, SlotStore};

/// A string store: `localStorage` in the browser, a map in tests.
pub trait KeyValue {
    fn get(&self, key: &str) -> Result<Option<String>, SaveError>;
    fn set(&mut self, key: &str, value: &str) -> Result<(), SaveError>;
    fn remove(&mut self, key: &str) -> Result<(), SaveError>;
}

/// The save slots under `key` in `kv`.
pub struct Slots<'a, K: KeyValue> {
    pub kv: &'a mut K,
    pub key: &'a str,
}

impl<K: KeyValue> Slots<'_, K> {
    pub fn slot_key(&self, slot: u8) -> String {
        format!("{}.{}", self.key, if slot == 0 { "a" } else { "b" })
    }

    /// Single key kept aside when both slots are damaged before a write
    /// replaces them (issue #221).
    pub fn corrupted_key(&self) -> String {
        format!("{}.corrupted", self.key)
    }

    /// Whether a damaged-save copy is stored under [`corrupted_key`](Self::corrupted_key).
    pub fn has_corrupted_backup(&self) -> bool {
        matches!(self.kv.get(&self.corrupted_key()), Ok(Some(v)) if !v.is_empty())
    }

    fn read(&self, key: &str, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        let Some(text) = self.kv.get(key)? else {
            return Ok(None);
        };
        // Text that isn't base64 is a damaged value: a file of no bytes
        // that are a save (the slot check refuses it).
        let bytes = crate::b64::decode(&text).unwrap_or_else(|| text.into_bytes());
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        Ok(Some(bytes.len()))
    }
}

impl<K: KeyValue> SlotStore for Slots<'_, K> {
    fn read_slot(&mut self, slot: u8, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        self.read(&self.slot_key(slot), buf)
    }

    fn write_slot(&mut self, slot: u8, bytes: &[u8]) -> Result<(), SaveError> {
        let key = self.slot_key(slot);
        self.kv.set(&key, &crate::b64::encode(bytes))
    }

    fn read_legacy(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        let Some(text) = self.kv.get(self.key)? else {
            return Ok(None);
        };
        // A damaged legacy value reads as no save, as it always did.
        let Some(bytes) = crate::b64::decode(&text) else {
            return Ok(None);
        };
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        Ok(Some(bytes.len()))
    }
}

impl<K: KeyValue> HostSlotStore for Slots<'_, K> {
    fn keep_corrupted(&mut self, bytes: &[u8]) -> Result<(), SaveError> {
        let key = self.corrupted_key();
        self.kv.set(&key, &crate::b64::encode(bytes))
    }

    fn read_corrupted(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        self.read(&self.corrupted_key(), buf)
    }

    fn drop_corrupted(&mut self) -> bool {
        if self.has_corrupted_backup() {
            self.kv.remove(&self.corrupted_key()).is_ok()
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use trino_core::save::{self, slot_file_len};
    use trino_core::{SaveFault, SaveStatus};

    #[derive(Default)]
    struct Map(HashMap<String, String>);

    impl KeyValue for Map {
        fn get(&self, key: &str) -> Result<Option<String>, SaveError> {
            Ok(self.0.get(key).cloned())
        }
        fn set(&mut self, key: &str, value: &str) -> Result<(), SaveError> {
            self.0.insert(key.into(), value.into());
            Ok(())
        }
        fn remove(&mut self, key: &str) -> Result<(), SaveError> {
            self.0.remove(key);
            Ok(())
        }
    }

    fn read(m: &mut Map) -> (Vec<u8>, SaveStatus) {
        let mut out = [0u8; 64];
        let mut scratch = [0u8; 80];
        let r = save::read_slot_files(
            &mut Slots {
                kv: m,
                key: "trino-save:t",
            },
            &mut out,
            &mut scratch,
        )
        .unwrap();
        (out[..r.len].to_vec(), r.status)
    }

    fn write(m: &mut Map, data: &[u8]) {
        let mut scratch = [0u8; 80];
        let mut file = vec![0u8; slot_file_len(data.len())];
        save::write_slot_files(
            &mut Slots {
                kv: m,
                key: "trino-save:t",
            },
            data,
            &mut scratch,
            &mut file,
        )
        .unwrap();
    }

    #[test]
    fn slots_alternate_recover_and_read_the_old_key() {
        let mut m = Map::default();
        assert_eq!(read(&mut m), (vec![], SaveStatus::Empty));
        // A save from before slot files.
        m.0.insert("trino-save:t".into(), crate::b64::encode(b"old"));
        assert_eq!(read(&mut m), (b"old".to_vec(), SaveStatus::Ok));
        write(&mut m, b"one");
        write(&mut m, b"two");
        assert!(m.0.contains_key("trino-save:t.a") && m.0.contains_key("trino-save:t.b"));
        assert_eq!(read(&mut m), (b"two".to_vec(), SaveStatus::Ok));
        let mut scratch = [0u8; 80];
        save::slot_files_fault(
            &mut Slots {
                kv: &mut m,
                key: "trino-save:t",
            },
            SaveFault::FlipNewest,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(
            read(&mut m),
            (b"one".to_vec(), SaveStatus::RecoveredFromBackup)
        );
        // Not base64 at all: damaged too. With both slots damaged the old
        // key's save is what is left.
        m.0.insert("trino-save:t.a".into(), "%%%".into());
        assert_eq!(
            read(&mut m),
            (b"old".to_vec(), SaveStatus::RecoveredFromBackup)
        );
        m.0.remove("trino-save:t");
        assert_eq!(read(&mut m), (vec![], SaveStatus::Corrupted));
        // The next write repairs both slots.
        write(&mut m, b"three");
        assert_eq!(read(&mut m), (b"three".to_vec(), SaveStatus::Ok));
    }

    #[test]
    fn web_slots_handle_one_mib_corrupted_backup_and_quota_errors() {
        #[derive(Default)]
        struct QuotaMap {
            inner: HashMap<String, String>,
            fail_next: bool,
        }
        impl KeyValue for QuotaMap {
            fn get(&self, key: &str) -> Result<Option<String>, SaveError> {
                Ok(self.inner.get(key).cloned())
            }
            fn set(&mut self, key: &str, value: &str) -> Result<(), SaveError> {
                if self.fail_next {
                    self.fail_next = false;
                    return Err(SaveError::Io);
                }
                self.inner.insert(key.into(), value.into());
                Ok(())
            }
            fn remove(&mut self, key: &str) -> Result<(), SaveError> {
                self.inner.remove(key);
                Ok(())
            }
        }

        let cap = trino_core::Caps::WEB.save_bytes as usize;
        let mut kv = QuotaMap::default();
        let mut scratch = vec![0u8; slot_file_len(cap)];
        let mut out = vec![0u8; cap];

        // Write and read back exactly Caps::WEB.save_bytes (1 MiB, T3).
        let exact: Vec<u8> = (0..cap).map(|i| (i.wrapping_mul(23) + 5) as u8).collect();
        let mut file = vec![0u8; slot_file_len(cap)];
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            &exact,
            &mut scratch,
            &mut file,
        )
        .unwrap();
        let r = save::read_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            &mut out,
            &mut scratch,
        )
        .unwrap();
        assert_eq!((r.len, r.status), (cap, SaveStatus::Ok));
        assert_eq!(out, exact);

        // Quota error on next write keeps the previous 1 MiB save intact.
        kv.fail_next = true;
        assert_eq!(
            save::write_host_slot_files(
                &mut Slots {
                    kv: &mut kv,
                    key: "trino-save:w",
                },
                b"smaller",
                &mut scratch,
                &mut file,
            ),
            Err(SaveError::Io)
        );
        let r = save::read_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            &mut out,
            &mut scratch,
        )
        .unwrap();
        assert_eq!((r.len, r.status), (cap, SaveStatus::Ok));
        assert_eq!(out, exact);

        // Shrink and corrupt both slots: next write stores one copy under `.corrupted`.
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            b"small-a",
            &mut scratch,
            &mut file,
        )
        .unwrap();
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            b"small-b",
            &mut scratch,
            &mut file,
        )
        .unwrap();
        save::host_slot_files_fault(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            SaveFault::FlipAll,
            &mut scratch,
        )
        .unwrap();
        let expected_corrupted = kv.inner.get("trino-save:w.a").cloned().unwrap();
        assert!(
            !Slots {
                kv: &mut kv,
                key: "trino-save:w",
            }
            .has_corrupted_backup()
        );
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            b"fresh",
            &mut scratch,
            &mut file,
        )
        .unwrap();
        assert!(
            Slots {
                kv: &mut kv,
                key: "trino-save:w",
            }
            .has_corrupted_backup()
        );
        assert_eq!(
            kv.inner.get("trino-save:w.corrupted").map(String::as_str),
            Some(expected_corrupted.as_str())
        );
        // Only one corrupted key exists, even after another normal write.
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:w",
            },
            b"fresh-2",
            &mut scratch,
            &mut file,
        )
        .unwrap();
        let corrupted_keys: Vec<_> = kv
            .inner
            .keys()
            .filter(|k| k.contains("corrupted"))
            .collect();
        assert_eq!(corrupted_keys, ["trino-save:w.corrupted"]);
    }

    #[test]
    fn web_tight_quota_yields_corrupted_backup_so_both_slots_still_save() {
        /// A map with a hard character quota, like browser `localStorage`.
        struct CappedMap {
            inner: HashMap<String, String>,
            max_chars: usize,
        }
        impl CappedMap {
            fn used(&self) -> usize {
                self.inner.values().map(String::len).sum()
            }
        }
        impl KeyValue for CappedMap {
            fn get(&self, key: &str) -> Result<Option<String>, SaveError> {
                Ok(self.inner.get(key).cloned())
            }
            fn set(&mut self, key: &str, value: &str) -> Result<(), SaveError> {
                let prev = self.inner.get(key).map_or(0, String::len);
                if self.used() - prev + value.len() > self.max_chars {
                    return Err(SaveError::Io);
                }
                self.inner.insert(key.into(), value.into());
                Ok(())
            }
            fn remove(&mut self, key: &str) -> Result<(), SaveError> {
                self.inner.remove(key);
                Ok(())
            }
        }

        // Quota fits two 100-byte saves (base64 of 116 B = 156 chars each -> 312 chars),
        // NOT three copies (468 chars): the `.corrupted` copy must yield so saving works.
        let mut kv = CappedMap {
            inner: HashMap::new(),
            max_chars: 350,
        };
        let mut scratch = vec![0u8; slot_file_len(256)];
        let mut file = vec![0u8; slot_file_len(256)];
        let mut out = vec![0u8; 256];

        let data1 = [0x11u8; 100];
        let data2 = [0x22u8; 100];
        let data3 = [0x33u8; 100];
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:q",
            },
            &data1,
            &mut scratch,
            &mut file,
        )
        .unwrap();
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:q",
            },
            &data2,
            &mut scratch,
            &mut file,
        )
        .unwrap();
        save::host_slot_files_fault(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:q",
            },
            SaveFault::FlipAll,
            &mut scratch,
        )
        .unwrap();

        let w = save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:q",
            },
            &data3,
            &mut scratch,
            &mut file,
        )
        .expect("saving must succeed even when quota cannot fit a 3rd backup key");
        assert!(w.backup_failed, "backup yielded to quota");
        assert!(
            !Slots {
                kv: &mut kv,
                key: "trino-save:q",
            }
            .has_corrupted_backup()
        );
        let r = save::read_host_slot_files(
            &mut Slots {
                kv: &mut kv,
                key: "trino-save:q",
            },
            &mut out,
            &mut scratch,
        )
        .unwrap();
        assert_eq!((&out[..r.len], r.status), (&data3[..], SaveStatus::Ok));

        // Second case: an existing `.corrupted` copy DID fit when the slots were
        // small, and a later larger save only fits if `.corrupted` yields space.
        let mut kv2 = CappedMap {
            inner: HashMap::new(),
            max_chars: 330,
        };
        let small = [0x44u8; 20]; // slot file 36 B -> 48 base64 chars
        save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv2,
                key: "trino-save:q2",
            },
            &small,
            &mut scratch,
            &mut file,
        )
        .unwrap();
        save::host_slot_files_fault(
            &mut Slots {
                kv: &mut kv2,
                key: "trino-save:q2",
            },
            SaveFault::FlipAll,
            &mut scratch,
        )
        .unwrap();
        // Backup of small (48 chars) fits, plus two 100 B slots (312 chars) = 360 > 330:
        // writing the second 100 B slot must drop `.corrupted` so both slots fit (312 <= 330).
        let w2 = save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv2,
                key: "trino-save:q2",
            },
            &data3,
            &mut scratch,
            &mut file,
        )
        .expect("dropping `.corrupted` must free quota for the larger save");
        assert!(w2.backup_failed);
        assert!(
            !Slots {
                kv: &mut kv2,
                key: "trino-save:q2",
            }
            .has_corrupted_backup()
        );
        let r2 = save::read_host_slot_files(
            &mut Slots {
                kv: &mut kv2,
                key: "trino-save:q2",
            },
            &mut out,
            &mut scratch,
        )
        .unwrap();
        assert_eq!((&out[..r2.len], r2.status), (&data3[..], SaveStatus::Ok));

        // Third case (N2): quota is too small for the new save EVEN after
        // dropping `.corrupted`: the write fails, AND `.corrupted` is restored
        // unchanged from memory instead of being lost alongside the failed save.
        let mut kv3 = CappedMap {
            inner: HashMap::new(),
            max_chars: 260,
        };
        let keep_bytes = b"damaged-evidence-must-survive";
        Slots {
            kv: &mut kv3,
            key: "trino-save:q3",
        }
        .keep_corrupted(keep_bytes)
        .unwrap();
        let expected_b64 = kv3.inner.get("trino-save:q3.corrupted").cloned().unwrap();
        // A 220 B save encodes to 316 base64 chars (> 260 max_chars even alone).
        let too_big = [0x99u8; 220];
        let mut big_file = vec![0u8; slot_file_len(too_big.len())];
        let res = save::write_host_slot_files(
            &mut Slots {
                kv: &mut kv3,
                key: "trino-save:q3",
            },
            &too_big,
            &mut scratch,
            &mut big_file,
        );
        assert_eq!(res, Err(SaveError::Io));
        assert_eq!(
            kv3.inner.get("trino-save:q3.corrupted"),
            Some(&expected_b64),
            "corrupted backup must be restored when the retried save also fails"
        );
    }
}
