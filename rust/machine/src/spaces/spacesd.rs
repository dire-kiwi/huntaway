//! What the host's server says to a Space's spacesd (apps/server/src/spaces/spacesd.ts, HE-35), plainly: one gRPC-Web
//! call, `SystemService.CreateViewerTicket` (Cua's `libs/cua/proto/cua/env/v1/system.proto`), whose request and answer
//! are written and read here by hand rather than with a protobuf library for one small message each way. Plus what the
//! relay changes in spacesd's answers so its viewer works inside the board. No I/O here.

use std::collections::HashMap;

/// The gRPC-Web path of the call.
pub const CREATE_VIEWER_TICKET: &str = "/cua.env.v1.SystemService/CreateViewerTicket";

/// `SessionPolicy`: a viewer that only watches, or one whose input may activate windows.
pub const POLICY_VIEW_ONLY: u64 = 1;
pub const POLICY_ALLOW_ACTIVATION: u64 = 3;

fn varint(n: u64, out: &mut Vec<u8>) {
    let mut v = n;
    while v >= 0x80 {
        out.push((v % 0x80) as u8 | 0x80);
        v /= 0x80;
    }
    out.push(v as u8);
}

fn field(no: u64, wire: u64, out: &mut Vec<u8>) {
    varint(no * 8 + wire, out);
}

fn bytes_field(no: u64, value: &[u8], out: &mut Vec<u8>) {
    field(no, 2, out);
    varint(value.len() as u64, out);
    out.extend_from_slice(value);
}

/// What a viewer ticket is asked for.
pub struct TicketRequest<'a> {
    pub ttl_seconds: u64,
    pub policy: u64,
    pub clipboard: bool,
    pub files_root: &'a str,
}

/// `CreateViewerTicketRequest { ttl = 1 (Duration: seconds = 1), policy = 2, clipboard = 3, files_root = 4 }` in a
/// gRPC-Web frame (a zero flag byte and the message's length, big-endian).
pub fn viewer_ticket_request(o: &TicketRequest<'_>) -> Vec<u8> {
    let mut ttl = Vec::new();
    field(1, 0, &mut ttl);
    varint(o.ttl_seconds, &mut ttl);
    let mut message = Vec::new();
    bytes_field(1, &ttl, &mut message);
    field(2, 0, &mut message);
    varint(o.policy, &mut message);
    if o.clipboard {
        field(3, 0, &mut message);
        message.push(1);
    }
    if !o.files_root.is_empty() {
        bytes_field(4, o.files_root.as_bytes(), &mut message);
    }
    let n = message.len() as u32;
    let mut out = vec![0];
    out.extend_from_slice(&n.to_be_bytes());
    out.extend(message);
    out
}

/// What is read of `CreateViewerTicketResponse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerTicket {
    pub ticket: String,
    /// Seconds since the epoch; 0 when it wasn't said.
    pub expires_at: u64,
}

/// A message's fields: varints by number and length-delimited ones' bytes by number. None if it doesn't parse.
struct Fields<'a> {
    ints: HashMap<u64, u64>,
    bytes: HashMap<u64, &'a [u8]>,
}

fn read_fields(b: &[u8]) -> Option<Fields<'_>> {
    let mut ints = HashMap::new();
    let mut bytes = HashMap::new();
    let mut i = 0usize;
    let read_varint = |i: &mut usize| -> Option<u64> {
        let mut v: u64 = 0;
        let mut mul: u64 = 1;
        loop {
            let x = *b.get(*i)?;
            *i += 1;
            v = v.wrapping_add(u64::from(x & 0x7f).wrapping_mul(mul));
            if x < 0x80 {
                return Some(v);
            }
            mul = mul.wrapping_mul(0x80);
        }
    };
    while i < b.len() {
        let key = read_varint(&mut i)?;
        let no = key / 8;
        match key % 8 {
            0 => {
                let v = read_varint(&mut i)?;
                ints.insert(no, v);
            }
            2 => {
                let len = usize::try_from(read_varint(&mut i)?).ok()?;
                if i.checked_add(len)? > b.len() {
                    return None;
                }
                bytes.insert(no, &b[i..i + len]);
                i += len;
            }
            1 => i += 8,
            5 => i += 4,
            _ => return None,
        }
    }
    Some(Fields { ints, bytes })
}

/// `decodeURIComponent`, or the text as it came when it isn't valid ("100% denied").
pub fn percent_decoded(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok());
            match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 3;
                }
                None => return text.to_owned(),
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The first match of `<name>:\s*(<rest of the line>)` in gRPC trailers.
fn trailer<'a>(trailers: &'a str, name: &str) -> Option<&'a str> {
    let at = trailers.find(&format!("{name}:"))?;
    let rest = &trailers[at + name.len() + 1..];
    let rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
    Some(rest.split(['\r', '\n']).next().unwrap_or(""))
}

/// The ticket in a gRPC-Web answer to `CreateViewerTicket` (its first data frame), or why there is none.
pub fn parse_viewer_ticket(body: &[u8]) -> Result<ViewerTicket, String> {
    // Frames: a flag byte (0x80 for the trailers), four bytes of length, the payload.
    let mut at = 0usize;
    let mut message: Option<&[u8]> = None;
    let mut trailers = String::new();
    while at + 5 <= body.len() {
        let flag = body[at];
        let len =
            u32::from_be_bytes([body[at + 1], body[at + 2], body[at + 3], body[at + 4]]) as usize;
        if at + 5 + len > body.len() {
            return Err("spacesd's answer didn't parse".into());
        }
        let payload = &body[at + 5..at + 5 + len];
        if flag & 0x80 == 0 {
            message.get_or_insert(payload);
        } else {
            trailers = String::from_utf8_lossy(payload).into_owned();
        }
        at += 5 + len;
    }
    let status = trailer(&trailers, "grpc-status").map(|s| {
        s.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
    });
    if let Some(status) = status.filter(|s| !s.is_empty() && s != "0") {
        let said = trailer(&trailers, "grpc-message").map(str::trim);
        return Err(format!(
            "spacesd refused a viewer ticket ({status}{})",
            match said {
                None | Some("") => String::new(),
                Some(s) => format!(": {}", percent_decoded(s)),
            }
        ));
    }
    let Some(message) = message else {
        return Err("spacesd answered without a viewer ticket".into());
    };
    let fields = read_fields(message);
    let ticket = fields.as_ref().and_then(|f| f.bytes.get(&1).copied());
    let (Some(fields), Some(ticket)) = (fields.as_ref(), ticket.filter(|t| !t.is_empty())) else {
        return Err("spacesd's viewer ticket didn't parse".into());
    };
    let expires_at = fields
        .bytes
        .get(&2)
        .and_then(|e| read_fields(e))
        .and_then(|f| f.ints.get(&1).copied())
        .unwrap_or(0);
    Ok(ViewerTicket {
        ticket: String::from_utf8_lossy(ticket).into_owned(),
        expires_at,
    })
}

/// A gRPC-Web answer's status when it came in the headers (a call refused before any frame).
pub fn header_status(status: Option<&str>, message: Option<&str>) -> Option<String> {
    let status = status.filter(|s| *s != "0")?;
    Some(format!(
        "spacesd refused a viewer ticket ({status}{})",
        message.map_or(String::new(), |m| format!(": {}", percent_decoded(m)))
    ))
}

/// Headers that are about one connection, not the message, and are never passed on by the relay.
const HOP_BY_HOP: [&str; 11] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    // The relay's HTTP client decodes the body, so it isn't encoded any more.
    "content-encoding",
];

/// Puts `(key, value)` in `out` as `Object.fromEntries` would: a key already there keeps its place and takes the value.
fn set(out: &mut Vec<(String, String)>, key: String, value: String) {
    match out.iter_mut().find(|(k, _)| *k == key) {
        Some(there) => there.1 = value,
        None => out.push((key, value)),
    }
}

/// The headers of a request the relay passes on to spacesd: without the hop-by-hop ones and the board's cookies.
pub fn request_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (k, v) in headers {
        let key = k.to_ascii_lowercase();
        if HOP_BY_HOP.contains(&key.as_str())
            || key == "cookie"
            || key == "origin"
            || key == "referer"
        {
            continue;
        }
        set(&mut out, key, v.clone());
    }
    out
}

/// The sandbox every relayed answer is put in, whichever way it is opened (the board's frame, a window of its own): an
/// opaque origin, without `allow-same-origin`. What answers on a Space's port is whatever runs in the Space (its user
/// has sudo), so it must never run as the board's origin, where it could read the board's token.
pub const SANDBOX: &str =
    "sandbox allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock";

/// Headers an answer from a Space may not set on the board's origin.
const DROPPED: [&str; 4] = [
    "set-cookie",
    "set-cookie2",
    "service-worker-allowed",
    "clear-site-data",
];

/// Whether a directive is `sandbox` or `frame-ancestors` (`/^(sandbox|frame-ancestors)(\s|$)/i`).
fn stripped(directive: &str) -> bool {
    let lower = directive.to_ascii_lowercase();
    ["sandbox", "frame-ancestors"].iter().any(|name| {
        lower
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace()))
    })
}

/// The Space's CSP (or none) with no `sandbox` or `frame-ancestors` left in it, and the relay's own as a policy of its
/// own after it. A header holds several policies separated by commas (and repeated headers are joined with them), each
/// enforced on its own, and a policy's second `sandbox` is ignored: so the Space's are split into policies and each is
/// stripped, and no `sandbox` but the relay's is left anywhere.
pub fn sandboxed_csp(csp: Option<&str>) -> String {
    let mut policies: Vec<String> = csp
        .unwrap_or("")
        .split(',')
        .filter_map(|policy| {
            let kept: Vec<&str> = policy
                .split(';')
                .map(|d| d.trim_matches(|c: char| c.is_whitespace()))
                .filter(|d| !d.is_empty() && !stripped(d))
                .collect();
            (!kept.is_empty()).then(|| kept.join("; "))
        })
        .collect();
    policies.push(format!("frame-ancestors 'self'; {SANDBOX}"));
    policies.join(", ")
}

/// The headers of spacesd's answer as the relay gives them: without the hop-by-hop ones or any that would change the
/// board's origin (cookies, service workers, clearing its storage), a redirect kept under the relay's path (`prefix`),
/// and always sandboxed ([`sandboxed_csp`]).
pub fn response_headers(headers: &[(String, String)], prefix: &str) -> Vec<(String, String)> {
    let csps: Vec<&str> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_, v)| v.as_str())
        .collect();
    let csp = (!csps.is_empty()).then(|| csps.join(", "));
    let mut out = Vec::new();
    for (k, v) in headers {
        let key = k.to_ascii_lowercase();
        if HOP_BY_HOP.contains(&key.as_str())
            || DROPPED.contains(&key.as_str())
            || key == "content-security-policy"
        {
            continue;
        }
        if key == "location" && v.starts_with('/') && !v.starts_with("//") {
            set(&mut out, key, format!("{prefix}{v}"));
        } else {
            set(&mut out, key, v.clone());
        }
    }
    set(
        &mut out,
        "content-security-policy".into(),
        sandboxed_csp(csp.as_deref()),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(flag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![flag];
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn str_field(no: u8, s: &str) -> Vec<u8> {
        let mut out = vec![no * 8 + 2, s.len() as u8];
        out.extend_from_slice(s.as_bytes());
        out
    }

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    // plain.test.ts, "spacesd's viewer ticket".
    #[test]
    fn writes_create_viewer_tickets_request_in_a_grpc_web_frame() {
        let req = viewer_ticket_request(&TicketRequest {
            ttl_seconds: 3600,
            policy: POLICY_ALLOW_ACTIVATION,
            clipboard: true,
            files_root: "~",
        });
        assert_eq!(
            req,
            [
                0, 0, 0, 0, 12, 0x0a, 3, 0x08, 0x90, 0x1c, 0x10, 3, 0x18, 1, 0x22, 1, 0x7e
            ]
        );
    }

    #[test]
    fn gives_up_on_a_frame_longer_than_the_answer() {
        assert_eq!(
            parse_viewer_ticket(&[0, 0xff, 0xff, 0xff, 0xfb]),
            Err("spacesd's answer didn't parse".into())
        );
        assert_eq!(
            parse_viewer_ticket(&[0, 0, 0, 0, 9, 1, 2]),
            Err("spacesd's answer didn't parse".into())
        );
    }

    #[test]
    fn keeps_a_refusals_text_that_isnt_percent_encoded_as_it_came() {
        assert_eq!(
            header_status(Some("7"), Some("100% denied")).as_deref(),
            Some("spacesd refused a viewer ticket (7: 100% denied)")
        );
        assert_eq!(
            header_status(Some("7"), Some("no%20way")).as_deref(),
            Some("spacesd refused a viewer ticket (7: no way)")
        );
        assert_eq!(header_status(Some("0"), None), None);
    }

    #[test]
    fn reads_the_ticket_and_its_expiry_and_a_refusal_from_the_trailers() {
        let mut message = str_field(1, "v1.abc");
        message.extend([0x12, 3, 0x08, 0x90, 0x1c]);
        message.extend(str_field(3, "/viewer/#ticket=v1.abc"));
        let mut body = frame(0, &message);
        body.extend(frame(0x80, b"grpc-status:0\r\n"));
        assert_eq!(
            parse_viewer_ticket(&body),
            Ok(ViewerTicket {
                ticket: "v1.abc".into(),
                expires_at: 3600
            })
        );
        let refused = frame(0x80, b"grpc-status:16\r\ngrpc-message:bad%20token\r\n");
        assert_eq!(
            parse_viewer_ticket(&refused),
            Err("spacesd refused a viewer ticket (16: bad token)".into())
        );
        assert_eq!(
            parse_viewer_ticket(&[]),
            Err("spacesd answered without a viewer ticket".into())
        );
    }

    // plain.test.ts, "the relay's headers".
    #[test]
    fn lets_the_board_frame_the_viewer_sandboxed_and_keeps_redirects_under_the_relay() {
        let out = response_headers(
            &h(&[
                (
                    "content-security-policy",
                    "default-src 'self'; frame-ancestors 'none'; base-uri 'none'",
                ),
                ("location", "/viewer/"),
                ("content-length", "12"),
                ("content-encoding", "gzip"),
                ("x-content-type-options", "nosniff"),
            ]),
            "/api/spaces/v/t",
        );
        let csp = format!("default-src 'self'; base-uri 'none', frame-ancestors 'self'; {SANDBOX}");
        assert_eq!(
            out,
            h(&[
                ("location", "/api/spaces/v/t/viewer/"),
                ("x-content-type-options", "nosniff"),
                ("content-security-policy", &csp),
            ])
        );
    }

    #[test]
    fn sandboxes_every_answer_and_lets_none_of_them_touch_the_boards_origin() {
        let out = response_headers(
            &h(&[
                ("Content-Type", "text/html"),
                ("Set-Cookie", "ia.token=x; Path=/"),
                ("service-worker-allowed", "/"),
                ("clear-site-data", "\"storage\""),
            ]),
            "/api/spaces/v/t",
        );
        let csp = format!("frame-ancestors 'self'; {SANDBOX}");
        assert_eq!(
            out,
            h(&[
                ("content-type", "text/html"),
                ("content-security-policy", &csp)
            ])
        );
        let own = response_headers(
            &h(&[(
                "Content-Security-Policy",
                "sandbox allow-scripts allow-same-origin; script-src *",
            )]),
            "/p",
        );
        assert_eq!(
            own[0].1,
            format!("script-src *, frame-ancestors 'self'; {SANDBOX}")
        );
        assert!(!SANDBOX.contains("allow-same-origin"));
    }

    #[test]
    fn strips_a_sandbox_from_every_policy_of_the_spaces() {
        assert_eq!(
            sandboxed_csp(Some(
                "script-src * 'unsafe-inline', sandbox allow-scripts allow-same-origin"
            )),
            format!("script-src * 'unsafe-inline', frame-ancestors 'self'; {SANDBOX}")
        );
        let joined = response_headers(
            &h(&[
                ("content-security-policy", "img-src *"),
                (
                    "Content-Security-Policy",
                    "sandbox allow-same-origin allow-scripts; frame-ancestors *",
                ),
            ]),
            "/p",
        );
        assert_eq!(
            joined[0].1,
            format!("img-src *, frame-ancestors 'self'; {SANDBOX}")
        );
        assert_eq!(
            sandboxed_csp(Some(" , ;SANDBOX allow-same-origin, ")),
            format!("frame-ancestors 'self'; {SANDBOX}")
        );
    }

    #[test]
    fn passes_on_the_viewers_own_headers_not_the_boards_cookies() {
        let out = request_headers(&h(&[
            ("x-cua-env-authorization", "Bearer v1.x"),
            ("cookie", "a=b"),
            ("host", "board"),
            ("connection", "keep-alive"),
            ("content-type", "application/grpc-web+proto"),
        ]));
        assert_eq!(
            out,
            h(&[
                ("x-cua-env-authorization", "Bearer v1.x"),
                ("content-type", "application/grpc-web+proto"),
            ])
        );
    }
}
