//! How far the asset pack's download is (issue #201), for the page's own
//! loading bar: the bytes read so far and the total when it is known.
//! Browser-free, so the host tests run it; the runtime feeds it each chunk
//! and publishes it (`trino_loading` in `glue.js`).

/// A download: `loaded` of `total` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub loaded: u64,
    /// What the server said, `None` when it said nothing usable.
    pub total: Option<u64>,
}

impl Progress {
    /// From the answer's `Content-Length` and `Content-Encoding`. A
    /// compressed answer's length counts the compressed bytes while the page
    /// reads the decoded ones, so it is no total.
    pub fn new(content_length: Option<&str>, content_encoding: Option<&str>) -> Progress {
        let encoded = content_encoding
            .map(str::trim)
            .is_some_and(|e| !e.is_empty() && !e.eq_ignore_ascii_case("identity"));
        let total = content_length
            .filter(|_| !encoded)
            .and_then(|l| l.trim().parse().ok())
            .filter(|&t| t > 0);
        Progress { loaded: 0, total }
    }

    /// `bytes` more arrived. A total they pass was wrong, and is dropped.
    pub fn add(&mut self, bytes: u64) {
        self.loaded += bytes;
        if self.total.is_some_and(|t| self.loaded > t) {
            self.total = None;
        }
    }

    /// The download ended: everything there is has arrived, so the total is
    /// what was read, whatever the server said.
    pub fn finish(&mut self) {
        self.total = Some(self.loaded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_is_the_servers_and_the_end_is_all_of_it() {
        let mut p = Progress::new(Some("1000"), None);
        assert_eq!((p.loaded, p.total), (0, Some(1000)));
        p.add(400);
        assert_eq!((p.loaded, p.total), (400, Some(1000)));
        p.add(600);
        p.finish();
        assert_eq!((p.loaded, p.total), (1000, Some(1000)));
    }

    #[test]
    fn a_silent_or_odd_server_gives_no_total_until_the_end() {
        for length in [None, Some(""), Some("0"), Some("many"), Some("-5")] {
            let mut p = Progress::new(length, None);
            p.add(70);
            assert_eq!(p.total, None, "{length:?}");
            p.finish();
            assert_eq!((p.loaded, p.total), (70, Some(70)));
        }
    }

    #[test]
    fn a_compressed_answers_length_is_no_total() {
        assert_eq!(Progress::new(Some("300"), Some("gzip")).total, None);
        assert_eq!(Progress::new(Some("300"), Some(" br ")).total, None);
        assert_eq!(
            Progress::new(Some("300"), Some("identity")).total,
            Some(300)
        );
        assert_eq!(Progress::new(Some("300"), Some("")).total, Some(300));
    }

    #[test]
    fn a_wrong_total_is_dropped_never_passed_and_a_short_one_still_ends_full() {
        let mut p = Progress::new(Some("100"), None);
        p.add(150);
        assert_eq!((p.loaded, p.total), (150, None));
        p.finish();
        assert_eq!(p.total, Some(150));
        let mut p = Progress::new(Some("100"), None);
        p.add(80);
        p.finish();
        assert_eq!((p.loaded, p.total), (80, Some(80)));
    }
}
