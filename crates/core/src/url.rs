//! Web addresses a game may ask the host to open
//! ([`Platform::open_url`](crate::Platform::open_url), issue #200): a
//! feedback form, a store page, the studio's site.
//!
//! The PC hands the address to the system's browser launcher and the Web to
//! `window.open`, so it is checked first, the same way on both
//! ([`check`]): only `http` and `https`, plain ASCII with nothing a shell or
//! a browser treats specially, no credentials in the address. The rule is
//! deliberately tighter than RFC 3986: an address with a space, a quote or
//! a non-ASCII character is percent-encoded by the game, which is what a
//! form's query string wants anyway.

/// The longest address a host opens, in bytes.
pub const URL_MAX: usize = 2048;

/// Why [`Platform::open_url`](crate::Platform::open_url) did nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenUrlError {
    /// This platform can't open an address: the consoles, a test fake. The
    /// game hides its link (see
    /// [`can_open_url`](crate::Platform::can_open_url)).
    Unsupported,
    /// The address isn't one [`check`] accepts. A bug in the game, not
    /// something to retry.
    Invalid,
    /// A browser opens a page only for a player's click, key or tap, and the
    /// last one is too old or the browser refused the window. Ask again from
    /// the press that means "open it".
    NeedsGesture,
    /// The host tried and couldn't: no browser installed, the launcher
    /// failed. Show the address as text.
    Failed,
}

impl OpenUrlError {
    pub const fn label(self) -> &'static str {
        match self {
            OpenUrlError::Unsupported => "unsupported",
            OpenUrlError::Invalid => "invalid",
            OpenUrlError::NeedsGesture => "needs-gesture",
            OpenUrlError::Failed => "failed",
        }
    }
}

/// `Ok` when `url` is an address a host opens: 1..=[`URL_MAX`] bytes of
/// printable ASCII (no space), an `http://` or `https://` scheme in any
/// case, a host, no `user:password@`, and none of `" < > \ ^ ` { | }`.
///
/// ```
/// use trino_core::url::{check, OpenUrlError};
/// assert_eq!(check("https://example.com/form?lang=pt&v=2#top"), Ok(()));
/// assert_eq!(check("javascript:alert(1)"), Err(OpenUrlError::Invalid));
/// assert_eq!(check("https://example.com/a b"), Err(OpenUrlError::Invalid));
/// ```
pub fn check(url: &str) -> Result<(), OpenUrlError> {
    let bad = Err(OpenUrlError::Invalid);
    let b = url.as_bytes();
    if b.is_empty() || b.len() > URL_MAX {
        return bad;
    }
    for &c in b {
        let printable = (0x21..=0x7e).contains(&c);
        let special = matches!(
            c,
            b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}'
        );
        if !printable || special {
            return bad;
        }
    }
    let rest = if starts_with_ignore_case(b, b"https://") {
        &b[8..]
    } else if starts_with_ignore_case(b, b"http://") {
        &b[7..]
    } else {
        return bad;
    };
    let end = rest
        .iter()
        .position(|&c| matches!(c, b'/' | b'?' | b'#'))
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains(&b'@') || authority[0] == b':' {
        return bad;
    }
    Ok(())
}

fn starts_with_ignore_case(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_pass() {
        for ok in [
            "https://example.com",
            "http://example.com/",
            "HTTPS://Example.COM/Path",
            "https://example.com:8080/a/b?x=1&y=2;z=%C3%A9#frag",
            "https://127.0.0.1:3000/",
            "https://[::1]/",
            "https://example.com?x=1",
            "https://example.com#top",
            "https://forms.example.com/feedback?entry.1=a%20b&entry.2='c'",
        ] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn other_schemes_and_hostless_addresses_are_refused() {
        for bad in [
            "",
            "example.com",
            "//example.com",
            "ftp://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "mailto:a@b.c",
            "steam://run/1",
            "ms-settings:",
            "https:example.com",
            "https:/example.com",
            "https://",
            "https:///path",
            "https://?q=1",
            "https://#x",
            "https://:80/",
            "httpss://example.com",
            "xhttps://example.com",
        ] {
            assert_eq!(check(bad), Err(OpenUrlError::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn credentials_are_refused_because_they_disguise_the_host() {
        assert_eq!(
            check("https://example.com@evil.test/"),
            Err(OpenUrlError::Invalid)
        );
        assert_eq!(
            check("https://user:pw@example.com/"),
            Err(OpenUrlError::Invalid)
        );
        // An `@` after the host (a path or a query) is data.
        assert_eq!(check("https://example.com/@user"), Ok(()));
        assert_eq!(check("https://example.com/?mail=a@b.c"), Ok(()));
    }

    #[test]
    fn what_a_shell_or_a_launcher_would_read_is_refused() {
        for c in [
            ' ', '\t', '\n', '\r', '\0', '"', '<', '>', '\\', '^', '`', '{', '|', '}', '\u{7f}',
        ] {
            let in_path = format!("https://example.com/a{c}b");
            assert_eq!(check(&in_path), Err(OpenUrlError::Invalid), "{c:?}");
            let in_host = format!("https://exa{c}mple.com/");
            assert_eq!(check(&in_host), Err(OpenUrlError::Invalid), "{c:?}");
        }
        // Non-ASCII must arrive percent-encoded.
        assert_eq!(check("https://example.com/é"), Err(OpenUrlError::Invalid));
        assert_eq!(check("https://exämple.com/"), Err(OpenUrlError::Invalid));
        assert_eq!(check("https://example.com/%C3%A9"), Ok(()));
        // `&`, `;`, `$` and quotes are the launcher's argument, never a
        // shell's: they pass.
        assert_eq!(check("https://example.com/?a=1&b=$x;y"), Ok(()));
    }

    #[test]
    fn the_length_limit_is_in_bytes() {
        let prefix = "https://example.com/";
        let at = format!("{prefix}{}", "a".repeat(URL_MAX - prefix.len()));
        assert_eq!(at.len(), URL_MAX);
        assert_eq!(check(&at), Ok(()));
        assert_eq!(check(&format!("{at}a")), Err(OpenUrlError::Invalid));
    }

    #[test]
    fn every_error_has_its_own_label() {
        let all = [
            OpenUrlError::Unsupported,
            OpenUrlError::Invalid,
            OpenUrlError::NeedsGesture,
            OpenUrlError::Failed,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.label(), b.label());
            }
        }
    }
}
