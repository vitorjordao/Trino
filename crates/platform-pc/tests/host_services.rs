//! The PC's answers to issue #200 through the public API: the window's
//! display density, asking the host to quit, and opening an address in the
//! default browser (a fake opener stands in for the browser: no test opens a
//! real tab).

use std::cell::RefCell;
use std::rc::Rc;

use trino_core::density::{self, picture_px};
use trino_core::{Caps, OpenUrlError, Platform};
use trino_platform_pc::PcPlatform;
use trino_platform_pc::url::{NullOpener, UrlOpener};

/// What a fake browser was asked, and what it answers.
#[derive(Clone, Default)]
struct Fake {
    seen: Rc<RefCell<Vec<String>>>,
    answer: Option<OpenUrlError>,
}

impl UrlOpener for Fake {
    fn open(&mut self, url: &str) -> Result<(), OpenUrlError> {
        self.seen.borrow_mut().push(url.to_string());
        self.answer.map_or(Ok(()), Err)
    }
}

#[test]
fn density_is_one_until_the_window_says_and_is_always_usable() {
    let mut p = PcPlatform::new(&Caps::PC);
    assert_eq!(p.display_density(), 1.0, "documented default");
    p.set_display_density(1.25);
    assert_eq!(p.display_density(), 1.25);
    p.set_display_density(2.0);
    assert_eq!(p.display_density(), 2.0);
    // Whatever a window system reports, a game can divide by it.
    for (raw, want) in [
        (0.0, density::DEFAULT),
        (-2.0, density::DEFAULT),
        (f32::NAN, density::DEFAULT),
        (f32::INFINITY, density::MAX),
        (1000.0, density::MAX),
        (0.01, density::MIN),
    ] {
        p.set_display_density(raw);
        assert_eq!(p.display_density(), want, "{raw}");
    }
    // A touch target in logical pixels follows the window.
    p.set_display_density(1.5);
    assert_eq!(picture_px(44.0, p.display_density(), 1), 66.0);
    assert_eq!(picture_px(44.0, p.display_density(), 3), 22.0);
}

#[test]
fn a_quit_request_is_taken_once_by_the_host() {
    let mut p = PcPlatform::new(&Caps::PC);
    assert!(p.can_quit());
    assert!(!p.take_quit_request(), "nobody asked");
    p.request_quit();
    p.request_quit();
    assert!(p.take_quit_request());
    assert!(!p.take_quit_request(), "taken once");
}

#[test]
fn an_address_reaches_the_browser_once_and_is_logged() {
    let fake = Fake::default();
    let seen = fake.seen.clone();
    let mut p = PcPlatform::new(&Caps::PC);
    p.set_url_opener(Some(Box::new(fake)));
    assert!(p.can_open_url());
    let url = "https://forms.example.com/feedback?lang=pt&v=2";
    assert_eq!(p.open_url(url), Ok(()));
    assert_eq!(*seen.borrow(), [url]);
    assert_eq!(p.opened_urls(), [url]);
}

#[test]
fn a_bad_address_never_reaches_the_browser() {
    let fake = Fake::default();
    let seen = fake.seen.clone();
    let mut p = PcPlatform::new(&Caps::PC);
    p.set_url_opener(Some(Box::new(fake)));
    for bad in [
        "",
        "ftp://example.com",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://example.com/a b",
        "https://example.com/\"; rm -rf ~; \"",
        "https://user:pw@example.com/",
        "https://",
        "steam://run/1",
    ] {
        assert_eq!(p.open_url(bad), Err(OpenUrlError::Invalid), "{bad:?}");
    }
    assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
    assert!(p.opened_urls().is_empty());
}

#[test]
fn a_launcher_that_fails_is_failed_and_not_logged() {
    let fake = Fake {
        answer: Some(OpenUrlError::Failed),
        ..Fake::default()
    };
    let mut p = PcPlatform::new(&Caps::PC);
    p.set_url_opener(Some(Box::new(fake)));
    assert_eq!(
        p.open_url("https://example.com/"),
        Err(OpenUrlError::Failed)
    );
    assert!(p.opened_urls().is_empty(), "it never opened");
}

#[test]
fn a_host_without_a_browser_says_unsupported() {
    let mut p = PcPlatform::new(&Caps::PC);
    p.set_url_opener(None);
    assert!(!p.can_open_url());
    assert_eq!(
        p.open_url("https://example.com/"),
        Err(OpenUrlError::Unsupported)
    );
    // A bad address is still bad, but with no browser the answer is the
    // host's: nothing to open it with.
    assert_eq!(p.open_url(""), Err(OpenUrlError::Invalid));
}

#[test]
fn the_log_keeps_the_last_sixteen_and_a_null_opener_accepts() {
    let mut p = PcPlatform::new(&Caps::PC);
    p.set_url_opener(Some(Box::new(NullOpener)));
    for i in 0..20 {
        assert_eq!(p.open_url(&format!("https://example.com/{i}")), Ok(()));
    }
    let log = p.opened_urls();
    assert_eq!(log.len(), 16);
    assert_eq!(log[0], "https://example.com/4");
    assert_eq!(log[15], "https://example.com/19");
}

#[test]
fn the_default_pc_opens_addresses_through_the_system() {
    // The default opener is the system's launcher: `can_open_url` is true
    // before any host says anything. Nothing is opened here.
    let p = PcPlatform::new(&Caps::PC);
    assert!(p.can_open_url());
    assert!(p.opened_urls().is_empty());
}

#[test]
fn the_uncut_frame_time_is_the_hosts_or_the_updates_dt() {
    let mut p = PcPlatform::new(&Caps::PC);
    assert_eq!(p.frame_seconds(0.1), 0.1, "no host said");
    p.set_frame_seconds(Some(0.5));
    assert_eq!(p.frame_seconds(0.1), 0.5);
    p.set_frame_seconds(None);
    assert_eq!(p.frame_seconds(0.02), 0.02, "a replay, a fixed step");
}
