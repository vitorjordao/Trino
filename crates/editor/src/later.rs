//! What a large scene has worked out on a thread of its own (issue #329):
//! the platform budgets (a resolve and a T&L pass per platform) and the asset
//! groups' problems are too much for the frame of a drag. They start once the
//! scene stops changing; until they come the ones before stay. A small
//! scene's are made in the frame.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;

use crate::kept::Content;

/// Up to this many entities or items in the scene, the frame makes them.
pub const IN_FRAME: usize = 200;

/// Something made from a document's content.
pub struct Later<T> {
    running: Option<(Content, Receiver<T>)>,
    /// The content of the frame before.
    last: Option<Content>,
    /// The document ([`Doc::id`](crate::doc::Doc::id)).
    doc: u64,
    /// How often it was asked for: what runs is only taken by who asks.
    #[cfg(test)]
    pub asked: u64,
}

impl<T> Default for Later<T> {
    fn default() -> Self {
        Later {
            running: None,
            last: None,
            doc: 0,
            #[cfg(test)]
            asked: 0,
        }
    }
}

impl<T: Send + 'static> Later<T> {
    /// It is made from `doc` now. True when it was from another one: what it
    /// gave says nothing of this one, nor will what is still running.
    pub fn turn_to(&mut self, doc: u64) -> bool {
        if self.doc == doc {
            return false;
        }
        *self = Later {
            doc,
            #[cfg(test)]
            asked: self.asked,
            ..Default::default()
        };
        true
    }

    /// What is on its way was made from something that changed since, outside
    /// the content: it is not taken.
    pub fn drop_running(&mut self) {
        self.running = None;
    }

    /// Nothing is on its way.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.running.is_none()
    }

    /// What just came, with the content it is of. With none running, and
    /// with `content` neither what `have` is of nor new in this frame, one
    /// starts: `prepare` copies what it needs, what it gives runs on the
    /// thread. `ctx` draws a frame when it is done.
    pub fn frame<F: FnOnce() -> T + Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        content: Content,
        have: Option<Content>,
        prepare: impl FnOnce() -> F,
    ) -> Option<(Content, T)> {
        self.start(ctx, content, have, false, prepare)
    }

    /// [`Later::frame`]; with `eager` it starts while the content still
    /// changes, so that what is shown follows a drag at the job's own rate.
    pub fn start<F: FnOnce() -> T + Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        content: Content,
        have: Option<Content>,
        eager: bool,
        prepare: impl FnOnce() -> F,
    ) -> Option<(Content, T)> {
        #[cfg(test)]
        {
            self.asked += 1;
        }
        let settled = self.last.replace(content) == Some(content);
        if let Some((of, rx)) = &self.running {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => return None,
                got => {
                    let of = *of;
                    self.running = None;
                    if let Ok(made) = got {
                        return Some((of, made));
                    }
                }
            }
        }
        if have == Some(content) {
            return None;
        }
        if !settled && !eager {
            // Nothing else may ask for the frame that finds it settled.
            ctx.request_repaint();
            return None;
        }
        let make = prepare();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // (The project may have closed meanwhile.)
            let _ = tx.send(make());
            ctx.request_repaint();
        });
        self.running = Some((content, rx));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_made_once_the_content_stays_and_is_of_what_it_says() {
        let ctx = egui::Context::default();
        let mut later = Later::<u64>::default();
        assert!(later.turn_to(7) && !later.turn_to(7));
        let mut started = 0;
        let mut frame = |later: &mut Later<u64>, rev: u64, have: Option<Content>| {
            later.frame(&ctx, (rev, 0, 0), have, || {
                started += 1;
                move || rev * 10
            })
        };
        // It changes: nothing starts.
        for rev in 1..5 {
            assert_eq!(frame(&mut later, rev, None), None);
        }
        assert_eq!(frame(&mut later, 4, None), None);
        // It changes again while it runs, and what comes is of what it was.
        let come = |later: &mut Later<u64>, frame: &mut dyn FnMut(&mut Later<u64>) -> _| {
            for _ in 0..1_000 {
                if let Some(made) = frame(later) {
                    return made;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("it never came");
        };
        let made = come(&mut later, &mut |l| frame(l, 5, None));
        assert_eq!(made, ((4, 0, 0), 40));
        let made = come(&mut later, &mut |l| frame(l, 5, Some((4, 0, 0))));
        assert_eq!(made, ((5, 0, 0), 50));
        for _ in 0..3 {
            assert_eq!(frame(&mut later, 5, Some((5, 0, 0))), None);
        }
        // Another document: what runs for this one never comes.
        frame(&mut later, 6, None);
        frame(&mut later, 6, None);
        assert!(later.turn_to(8));
        let made = come(&mut later, &mut |l| frame(l, 9, None));
        assert_eq!(made, ((9, 0, 0), 90));
        assert_eq!(started, 4);
    }
}
