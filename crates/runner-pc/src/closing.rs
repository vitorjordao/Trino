//! The game's last call before the process ends (`Game::closing`, issue
//! #221), with a limit: a game that hangs in it must not keep a window that
//! was closed.

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

/// How long a game may take. A save is written in milliseconds, a slow or
/// sleeping disk may need a second or two, and Windows calls a program that
/// answers nothing for five hung and offers to kill it.
pub const LIMIT: Duration = Duration::from_secs(3);

/// The process's exit code when a game went past [`LIMIT`].
pub const EXIT_CODE: i32 = 70;

/// Run `f`, the game's last call. Past [`LIMIT`] the process ends where it
/// is, with [`EXIT_CODE`] and a line on stderr: a save half written is what
/// the A/B slots are for.
pub fn last_call(f: impl FnOnce()) {
    within(LIMIT, f, give_up);
}

/// Run `f` here; when it takes longer than `limit`, `expired` runs on
/// another thread while `f` is still going.
pub fn within(limit: Duration, f: impl FnOnce(), expired: impl FnOnce() + Send + 'static) {
    let (done, wait) = channel::<()>();
    let watch = std::thread::Builder::new()
        .name("trino-closing".into())
        .spawn(move || {
            // Dropping `done` (returned, or panicked) ends the watch.
            if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                expired();
            }
        });
    if let Err(e) = watch {
        eprintln!("[trino] closing without a time limit: {e}");
    }
    f();
    drop(done);
}

fn give_up() {
    eprintln!(
        "TRINO_CLOSING: the game did not return from its last call in {} s; ending without it",
        LIMIT.as_secs()
    );
    // `exit` runs the C library's handlers, which may wait for the thread
    // that hangs: then nothing but `abort` ends the process.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(1));
        std::process::abort();
    });
    std::process::exit(EXIT_CODE);
}
