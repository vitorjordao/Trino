//! The watcher of the editor's text files.

use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use notify_debouncer_full::notify::{self, EventKind, RecommendedWatcher};

/// A watcher that hands `deliver` the paths that changed, `window` after the
/// first of them. It pairs no events, unlike a debouncer: a file made (an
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

    /// A file saved and deleted by another program before the window is over:
    /// the editor must still hear of it.
    #[test]
    fn a_file_made_and_removed_at_once_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = channel();
        let mut watcher = watch(Duration::from_millis(200), move |paths| {
            let _ = tx.send(paths);
        })
        .unwrap();
        watcher.watch(dir.path(), RecursiveMode::Recursive).unwrap();
        let file = dir.path().join("a.scene.ron");
        let new = file.with_extension("new");
        std::fs::write(&new, "a").unwrap();
        std::fs::rename(&new, &file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let mut seen = Vec::new();
        while !seen.contains(&file) {
            let paths = rx.recv_timeout(Duration::from_secs(60));
            seen.extend(paths.expect("the file was not reported"));
        }
    }
}
