//! The address bar of a task's browser (HE-62).

use crate::js;

/// Whether `s` starts with `prefix`, ASCII letters in either case (a JavaScript `/i` pattern without `u`).
fn starts_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// The length of a scheme at the start of `s` (`[a-z][a-z0-9+.-]*`, either case), if it starts with one.
fn scheme_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if !b.first()?.is_ascii_alphabetic() {
        return None;
    }
    Some(
        b.iter()
            .take_while(|c| c.is_ascii_alphanumeric() || b"+.-".contains(c))
            .count(),
    )
}

/// Whether `s` names this machine or one on the LAN: `localhost`, `127.`, `0.0.0.0`, `[::1]`, `10.`, `192.168.`,
/// `172.16.` to `172.31.`, or a host ending `.local`.
fn local(s: &str) -> bool {
    if ["localhost", "127.", "0.0.0.0", "[::1]", "10.", "192.168."]
        .iter()
        .any(|p| starts_ci(s, p))
    {
        return true;
    }
    if let Some(rest) = s.strip_prefix("172.")
        && matches!(
            rest.as_bytes(),
            [b'1', b'6'..=b'9', b'.', ..]
                | [b'2', b'0'..=b'9', b'.', ..]
                | [b'3', b'0' | b'1', b'.', ..]
        )
    {
        return true;
    }
    // `[^/:]+\.local(:|\/|$)`: the host (up to the first `/` or `:`) ends in `.local`, after something.
    let host = s.split(['/', ':']).next().unwrap_or("");
    host.len() > 6 && host.as_bytes()[host.len() - 6..].eq_ignore_ascii_case(b".local")
}

/// The page an address typed into a task's browser goes to (HE-62, after the old pane's HA-275), or none for one it
/// can't open: web pages only. A bare port is on localhost, and a host without a scheme gets http: when it's this
/// machine (or another on the LAN, by its IP) and https: otherwise, as a browser's address bar does. The board's pane
/// and the agent's `navigate` read addresses the same way. Parsed by the `url` crate's WHATWG parser, the TypeScript's
/// `URL`.
pub fn browser_url(input: &str) -> Option<String> {
    let s = js::trim(input);
    if s.is_empty() || s.chars().any(js::is_ws) {
        return None;
    }
    let digits_from = usize::from(s.starts_with(':'));
    let digits = s[digits_from..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let after = s.as_bytes().get(digits_from + digits);
    let full = if (1..=5).contains(&digits) && matches!(after, None | Some(b'/')) {
        // A port, and maybe a path: "5173", ":3000", "8080/api/health".
        format!(
            "http://localhost:{}{}",
            &s[digits_from..],
            if s.contains('/') { "" } else { "/" }
        )
    } else {
        let scheme = scheme_len(s);
        let rest = scheme.map(|n| &s[n..]);
        if rest.is_some_and(|r| r.starts_with("://")) {
            s.to_owned()
        } else {
            // Not a scheme: "localhost:5173" and "example.com:8080/x" are a host and port.
            if let Some(r) = rest
                && let Some(after_colon) = r.strip_prefix(':')
                && !after_colon.starts_with(|c: char| c.is_ascii_digit())
            {
                return None;
            }
            format!("{}://{s}", if local(s) { "http" } else { "https" })
        }
    };
    let url = url::Url::parse(&full).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_port_as_localhosts_and_a_host_without_a_scheme_as_a_browsers_address_bar_does() {
        for (input, url) in [
            ("5173", "http://localhost:5173/"),
            (":3000", "http://localhost:3000/"),
            ("8080/api/health", "http://localhost:8080/api/health"),
            ("localhost:8080/x", "http://localhost:8080/x"),
            ("192.168.1.4:9000", "http://192.168.1.4:9000/"),
            ("example.com", "https://example.com/"),
            ("http://example.com/a?b=1", "http://example.com/a?b=1"),
            // Not in the TypeScript's tests: the rest of the LAN.
            ("172.20.0.1", "http://172.20.0.1/"),
            ("172.40.0.1", "https://172.40.0.1/"),
            ("printer.LOCAL:631/x", "http://printer.local:631/x"),
            // A number is an IPv4 address to WHATWG's parser.
            ("123456", "https://0.1.226.64/"),
        ] {
            assert_eq!(browser_url(input).as_deref(), Some(url), "{input}");
        }
    }

    #[test]
    fn opens_web_pages_only() {
        for input in [
            "",
            "two words",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:a@b.c",
        ] {
            assert_eq!(browser_url(input), None, "{input}");
        }
    }
}
