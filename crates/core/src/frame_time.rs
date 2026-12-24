//! How long a frame lasts for the game (issue #245): a host measures the time
//! since the last frame and gives the game at most its limit, so a dragged
//! window or a hidden tab doesn't teleport anything.
//!
//! The limit is the host's ([`MAX_DT`] unless `RunConfig::max_dt` on the PC or
//! `WebConfig::max_dt` on the Web says otherwise; the consoles keep it). What
//! the limit cut is [`Platform::frame_seconds`](crate::Platform::frame_seconds).

/// The longest `dt` a game gets unless its host says otherwise, in seconds.
pub const MAX_DT: f32 = 0.1;

/// The `dt` a game gets for a frame that took `elapsed` seconds, under
/// `max_dt`. Never negative and never NaN. A limit that is no limit (NaN, zero
/// or below) is [`MAX_DT`]; infinity is a limit nothing reaches.
pub fn frame_dt(elapsed: f32, max_dt: f32) -> f32 {
    let max = if max_dt > 0.0 { max_dt } else { MAX_DT };
    if elapsed > 0.0 { elapsed.min(max) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_cuts_at_a_tenth_of_a_second() {
        assert_eq!(frame_dt(0.5, MAX_DT), 0.1);
        assert_eq!(frame_dt(1.0 / 60.0, MAX_DT), 1.0 / 60.0);
        assert_eq!(frame_dt(0.1, MAX_DT), 0.1);
    }

    #[test]
    fn a_longer_limit_lets_a_slow_frame_through_and_still_cuts() {
        let third = 1.0 / 3.0;
        assert_eq!(frame_dt(0.2, third), 0.2);
        assert_eq!(frame_dt(1.0, third), third);
        assert_eq!(frame_dt(0.05, 0.02), 0.02, "a shorter one too");
        assert_eq!(frame_dt(7.0, f32::INFINITY), 7.0);
    }

    #[test]
    fn nonsense_never_reaches_the_game() {
        for max in [0.0, -1.0, f32::NAN, f32::NEG_INFINITY] {
            assert_eq!(frame_dt(5.0, max), MAX_DT, "{max}");
        }
        // A clock that went back (the Web's timestamps may).
        assert_eq!(frame_dt(-0.5, MAX_DT), 0.0);
        assert_eq!(frame_dt(f32::NAN, MAX_DT), 0.0);
    }
}
