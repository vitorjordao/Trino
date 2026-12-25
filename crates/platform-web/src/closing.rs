//! When a page that goes away tells its game (issue #221). A browser says it
//! more than once: a closed tab is hidden (`visibilitychange`), then left
//! (`pagehide`). The game hears of each disappearance once, and again only
//! after it updated in between (the page came back); never before its first
//! update. Browser-free, so the host tests run it.

/// Counts the disappearances of a page by the updates its game got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HideCalls {
    /// The game's update count at the last call.
    at: Option<u64>,
    count: u32,
}

impl HideCalls {
    /// The page was hidden or left after `updates` updates of its game: is
    /// it news to the game? A game reads its save on its first update; before
    /// it (a tab opened in the background and closed unseen) its state is the
    /// empty one, and saving that would replace the player's.
    pub fn hide(&mut self, updates: u64) -> bool {
        // No frame runs while the page is hidden.
        let news = updates > 0 && self.at != Some(updates);
        if news {
            self.at = Some(updates);
            self.count += 1;
        }
        news
    }

    /// How many times it was.
    pub fn count(&self) -> u32 {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_closing_is_told_once_and_one_that_came_back_again() {
        let mut c = HideCalls::default();
        assert!(!c.hide(0), "the game has not read its save yet");
        assert!(!c.hide(0), "however often the browser says it");
        assert_eq!(c.count(), 0);
        assert!(c.hide(1), "one update is enough");
        assert!(c.hide(100), "hidden");
        assert!(!c.hide(100), "then left: the same disappearance");
        assert!(c.hide(101), "it played a frame: it was back");
        assert_eq!(c.count(), 3);
    }
}
