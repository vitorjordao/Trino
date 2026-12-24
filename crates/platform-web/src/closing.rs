//! When a page that goes away tells its game (issue #221). A browser says it
//! more than once: a closed tab is hidden (`visibilitychange`), then left
//! (`pagehide`). The game hears of each disappearance once, and again only
//! after frames ran in between (the page came back). Browser-free, so the
//! host tests run it.

/// Counts the disappearances of a page by the frames it drew.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HideCalls {
    /// The page's frame count at the last call.
    at: Option<u64>,
    count: u32,
}

impl HideCalls {
    /// The page was hidden or left after `frames` frames: is it news?
    pub fn hide(&mut self, frames: u64) -> bool {
        // No frame runs while the page is hidden.
        let news = self.at != Some(frames);
        if news {
            self.at = Some(frames);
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
        assert!(c.hide(0), "even before the first frame");
        assert!(!c.hide(0));
        assert!(c.hide(100), "hidden");
        assert!(!c.hide(100), "then left: the same disappearance");
        assert!(c.hide(101), "it drew a frame: it was back");
        assert_eq!(c.count(), 3);
    }
}
