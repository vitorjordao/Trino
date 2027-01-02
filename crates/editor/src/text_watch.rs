//! The watcher of the editor's text files.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use notify_debouncer_full::notify::{self, EventKind, RecommendedWatcher};

/// A watcher that hands `deliver` the paths that changed, `window` after the
/// first of them, each once, in the order first seen; what changes later comes
/// again. It pairs no events, unlike a debouncer: a file made (an
/// atomic write is a rename into place) and removed within the window is still
/// reported, and who reads it looks at the disk for what became of it.
pub fn watch(
    window: Duration,
    mut deliver: impl FnMut(Vec<PathBuf>) + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    let (tx, rx) = channel::<Vec<PathBuf>>();
    // (It ends with the watcher, which has the only sender.)
    std::thread::spawn(move || {
        while let Ok(mut paths) = rx.recv() {
            let until = Instant::now() + window;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                let Ok(more) = rx.recv_timeout(left) else {
                    break;
                };
                paths.extend(more);
            }
            let mut seen = HashSet::new();
            paths.retain(|p| seen.insert(p.clone()));
            deliver(paths);
        }
    });
    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reading a file emits inotify *access* events; reacting to those
        // would make every reload trigger the next one.
        if let Ok(event) = event
            && !matches!(event.kind, EventKind::Access(_))
            && !event.paths.is_empty()
        {
            let _ = tx.send(event.paths);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify_debouncer_full::notify::{RecursiveMode, Watcher as _};
    use std::io::Write as _;
    use std::path::Path;
    use std::sync::mpsc::Receiver;

    fn watching(dir: &Path) -> (RecommendedWatcher, Receiver<Vec<PathBuf>>) {
        let (tx, rx) = channel();
        let mut watcher = watch(Duration::from_millis(200), move |paths| {
            let _ = tx.send(paths);
        })
        .unwrap();
        watcher.watch(dir, RecursiveMode::Recursive).unwrap();
        (watcher, rx)
    }

    /// Wait for a batch that names `file`; no batch names a path twice. The
    /// name alone is compared: macOS reports the real path of a folder behind
    /// a link, as its temporary one is.
    fn reported(rx: &Receiver<Vec<PathBuf>>, file: &Path) {
        loop {
            let paths = rx.recv_timeout(Duration::from_secs(60));
            let paths = paths.expect("the file was not reported");
            let mut once = HashSet::new();
            assert!(paths.iter().all(|p| once.insert(p)), "twice in {paths:?}");
            if paths.iter().any(|p| p.file_name() == file.file_name()) {
                return;
            }
        }
    }

    /// A file saved and deleted by another program before the window is over:
    /// the editor must still hear of it.
    #[test]
    fn a_file_made_and_removed_at_once_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (_watcher, rx) = watching(dir.path());
        let file = dir.path().join("a.scene.ron");
        let new = file.with_extension("new");
        std::fs::write(&new, "a").unwrap();
        std::fs::rename(&new, &file).unwrap();
        std::fs::remove_file(&file).unwrap();
        reported(&rx, &file);
    }

    /// A slow writer, not an atomic one: what it writes after the file was
    /// reported is reported too.
    #[test]
    fn a_file_still_being_written_is_reported_again() {
        let dir = tempfile::tempdir().unwrap();
        let (_watcher, rx) = watching(dir.path());
        let file = dir.path().join("a.scene.ron");
        let mut open = std::fs::File::create(&file).unwrap();
        open.write_all(b"half").unwrap();
        reported(&rx, &file);
        // (Nothing of the first write is left to come.)
        while rx.recv_timeout(Duration::from_millis(600)).is_ok() {}
        open.write_all(b" and the rest").unwrap();
        // (Windows tells of a write when its cache is flushed or the file is
        // closed, which a writer that ends does.)
        drop(open);
        reported(&rx, &file);
    }
}
