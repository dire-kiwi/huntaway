//! What the host's server says to a Space's spacesd to teleport sign-ins into it (teleport/wire.ts):
//! `cua.env.v1.TeleportService` (Cua's `teleport.proto`) over gRPC-Web, its few messages written and read by hand.
//! No I/O here.

use std::collections::HashMap;

pub const GET_MANIFEST: &str = "/cua.env.v1.TeleportService/GetManifest";
pub const IMPORT_SESSION: &str = "/cua.env.v1.TeleportService/ImportSession";
pub const WIPE_IMPORT: &str = "/cua.env.v1.TeleportService/WipeImport";

/// spacesd takes chunks of at most 4 MiB (`MAX_CHUNK_BYTES`); 1 MiB is what it prefers.
pub const CHUNK_BYTES: usize = 1024 * 1024;

/// The bundle format spacesd's teleport takes (`BUNDLE_VERSION`).
pub const BUNDLE_VERSION: u64 = 1;

/// `TeleportScope.TELEPORT_SCOPE_SESSION`: cookies and storage.
const SCOPE_SESSION: u64 = 1;

/// gRPC's NOT_FOUND, which `WipeImport` answers for an import the Space doesn't have (wiped already, or expired).
pub const NOT_FOUND: &str = "5";

// ---- writing ----

pub(crate) fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while v >= 0x80 {
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
    out
}

fn key(no: u64, wire: u64) -> Vec<u8> {
    varint(no * 8 + wire)
}

fn uint(no: u64, n: u64) -> Vec<u8> {
    if n == 0 {
        return Vec::new();
    }
    [key(no, 0), varint(n)].concat()
}

fn boolean(no: u64, b: bool) -> Vec<u8> {
    if b {
        [key(no, 0), vec![1]].concat()
    } else {
        Vec::new()
    }
}

fn bytes(no: u64, value: &[u8]) -> Vec<u8> {
    if value.is_empty() {
        return Vec::new();
    }
    [key(no, 2), varint(value.len() as u64), value.to_vec()].concat()
}

fn text(no: u64, s: &str) -> Vec<u8> {
    bytes(no, s.as_bytes())
}

/// A message in a gRPC-Web frame: a zero flag byte, its length big-endian, the message.
pub fn frame(head: &[u8], tail: &[u8]) -> Vec<u8> {
    let n = (head.len() + tail.len()) as u32;
    let mut out = Vec::with_capacity(5 + n as usize);
    out.push(0);
    out.extend(n.to_be_bytes());
    out.extend_from_slice(head);
    out.extend_from_slice(tail);
    out
}

/// `GetManifestRequest { app = 1, scope = 2 }`.
pub fn manifest_request(app: &str) -> Vec<u8> {
    frame(&[text(1, app), uint(2, SCOPE_SESSION)].concat(), &[])
}

/// The last chunk's commit: the whole bundle's lowercase hex SHA-256 and when the Space wipes it (0: never).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha256: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportChunk<'a> {
    pub import_id: &'a str,
    pub app: &'a str,
    pub offset: u64,
    pub data: &'a [u8],
    pub commit: Option<Commit>,
}

/// `ImportSessionRequest { import_id = 1, app = 2, scope = 3, offset = 4, data = 5, commit = 6, sha256 = 7, options =
/// 8 }`, with `ImportOptions { expires_at_ms = 4 }` on the last chunk; `data` last on the wire.
pub fn import_request(c: &ImportChunk) -> Vec<u8> {
    let mut head = [
        text(1, c.import_id),
        text(2, c.app),
        uint(3, SCOPE_SESSION),
        uint(4, c.offset),
    ]
    .concat();
    if let Some(commit) = &c.commit {
        head.extend(boolean(6, true));
        head.extend(text(7, &commit.sha256));
        head.extend(bytes(8, &uint(4, commit.expires_at_ms)));
    }
    if !c.data.is_empty() {
        head.extend(key(5, 2));
        head.extend(varint(c.data.len() as u64));
    }
    frame(&head, c.data)
}

/// `WipeImportRequest { import_id = 1 }`.
pub fn wipe_request(import_id: &str) -> Vec<u8> {
    frame(&text(1, import_id), &[])
}

// ---- reading ----

/// A field's value: a varint, or length-delimited bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

/// A message's fields by number, in order. None if it doesn't parse.
pub type Fields<'a> = HashMap<u64, Vec<Field<'a>>>;

pub fn read_fields(b: &[u8]) -> Option<Fields<'_>> {
    let mut out: Fields = HashMap::new();
    let mut i = 0usize;
    let read_varint = |i: &mut usize| -> Option<u64> {
        let mut v = 0u64;
        let mut shift = 0u32;
        loop {
            let x = *b.get(*i)?;
            *i += 1;
            v = v.wrapping_add(((x & 0x7f) as u64).wrapping_shl(shift));
            if x < 0x80 {
                return Some(v);
            }
            shift += 7;
        }
    };
    while i < b.len() {
        let k = read_varint(&mut i)?;
        let no = k / 8;
        match k % 8 {
            0 => {
                let v = read_varint(&mut i)?;
                out.entry(no).or_default().push(Field::Int(v));
            }
            2 => {
                let len = read_varint(&mut i)? as usize;
                let end = i.checked_add(len).filter(|&e| e <= b.len())?;
                out.entry(no).or_default().push(Field::Bytes(&b[i..end]));
                i = end;
            }
            1 => i += 8,
            5 => i += 4,
            _ => return None,
        }
    }
    Some(out)
}

fn int_of(f: &Fields, no: u64) -> u64 {
    match f.get(&no).and_then(|v| v.last()) {
        Some(Field::Int(n)) => *n,
        _ => 0,
    }
}

fn texts_of(f: &Fields, no: u64) -> Vec<String> {
    f.get(&no)
        .map(|v| {
            v.iter()
                .filter_map(|x| match x {
                    Field::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
                    Field::Int(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn message_of<'a>(f: &Fields<'a>, no: u64) -> Option<Fields<'a>> {
    match f.get(&no)?.last()? {
        Field::Bytes(b) => read_fields(b),
        Field::Int(_) => None,
    }
}

/// `grpc-message`'s text, percent-decoded as gRPC sends it (`decodeURIComponent`), or as it came when it isn't valid.
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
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
                    continue;
                }
                None => return s.to_owned(),
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// A gRPC-Web answer's status when it came in the headers (a call refused before any frame); None when it is OK.
pub fn header_refusal(status: Option<&str>, message: Option<&str>) -> Option<String> {
    let status = status?;
    if status == "0" {
        return None;
    }
    Some(match message {
        Some(m) if !m.is_empty() => format!("{status}: {}", percent_decoded(m)),
        _ => status.to_owned(),
    })
}

/// A gRPC-Web answer: its message (its first data frame), or why there is none (`<status>: <message>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unframed {
    Message(Vec<u8>),
    Refused(String),
}

pub fn unframe(body: &[u8]) -> Unframed {
    let mut at = 0usize;
    let mut message: Option<&[u8]> = None;
    let mut trailers = String::new();
    while at + 5 <= body.len() {
        let flag = body[at];
        let len =
            u32::from_be_bytes([body[at + 1], body[at + 2], body[at + 3], body[at + 4]]) as usize;
        let Some(end) = (at + 5).checked_add(len).filter(|&e| e <= body.len()) else {
            return Unframed::Refused("the answer didn't parse".into());
        };
        let payload = &body[at + 5..end];
        if flag & 0x80 == 0 {
            message.get_or_insert(payload);
        } else {
            trailers = String::from_utf8_lossy(payload).into_owned();
        }
        at = end;
    }
    let status = trailer(&trailers, "grpc-status").and_then(|s| {
        let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then_some(digits)
    });
    if let Some(status) = status
        && status != "0"
    {
        let said = trailer(&trailers, "grpc-message")
            .map(str::trim)
            .unwrap_or("");
        return Unframed::Refused(if said.is_empty() {
            status
        } else {
            format!("{status}: {}", percent_decoded(said))
        });
    }
    // A message with no fields is sent as an empty frame, or (some servers) as none.
    Unframed::Message(message.unwrap_or(&[]).to_vec())
}

/// The text after `<name>:` and its spaces in a trailer block, to the end of its line (`/<name>:\s*(.*)/`).
fn trailer<'a>(trailers: &'a str, name: &str) -> Option<&'a str> {
    let at = trailers.find(&format!("{name}:"))?;
    let rest = trailers[at + name.len() + 1..].trim_start();
    Some(rest.split(['\n', '\r']).next().unwrap_or(""))
}

/// What is read of `GetManifestResponse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub supported: bool,
    pub limitation: String,
    pub bundle_version: u64,
    pub supported_apps: Vec<String>,
}

pub fn parse_manifest(m: &[u8]) -> Option<Manifest> {
    let f = read_fields(m)?;
    Some(Manifest {
        supported: int_of(&f, 1) != 0,
        limitation: texts_of(&f, 2).into_iter().next().unwrap_or_default(),
        bundle_version: int_of(&f, 5),
        supported_apps: texts_of(&f, 7),
    })
}

/// What `ImportResult` says on the last chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult {
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
}

/// What is read of `ImportSessionResponse`: the bytes received, and on the last chunk `ImportResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportAnswer {
    pub received_bytes: u64,
    pub result: Option<ImportResult>,
}

pub fn parse_import(m: &[u8]) -> Option<ImportAnswer> {
    let f = read_fields(m)?;
    Some(ImportAnswer {
        received_bytes: int_of(&f, 1),
        result: message_of(&f, 3).map(|r| ImportResult {
            imported: texts_of(&r, 1),
            skipped: texts_of(&r, 2),
        }),
    })
}

/// What is read of `WipeImportResponse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WipeAnswer {
    pub wiped: Vec<String>,
    pub removed_paths: usize,
    pub cookie_rows_removed: u64,
}

pub fn parse_wipe(m: &[u8]) -> Option<WipeAnswer> {
    let f = read_fields(m)?;
    Some(WipeAnswer {
        wiped: texts_of(&f, 1),
        removed_paths: f.get(&2).map_or(0, Vec::len),
        cookie_rows_removed: int_of(&f, 4),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes_at<'a>(f: &Fields<'a>, no: u64) -> &'a [u8] {
        match f.get(&no).and_then(|v| v.first()) {
            Some(Field::Bytes(b)) => b,
            _ => &[],
        }
    }

    fn int_at(f: &Fields, no: u64) -> i64 {
        match f.get(&no).and_then(|v| v.first()) {
            Some(Field::Int(n)) => *n as i64,
            _ => -1,
        }
    }

    #[test]
    fn writes_a_get_manifest_request_with_the_app_and_session_scope() {
        let body = manifest_request("chrome");
        let f = read_fields(&body[5..]).unwrap();
        assert_eq!(bytes_at(&f, 1), b"chrome");
        assert_eq!(int_at(&f, 2), 1);
    }

    #[test]
    fn writes_an_import_chunk_data_last_commit_only_on_the_last() {
        let data = [1u8, 2, 3, 4];
        let mid = import_request(&ImportChunk {
            import_id: "imp",
            app: "chrome",
            offset: 0,
            data: &data,
            commit: None,
        });
        let f = read_fields(&mid[5..]).unwrap();
        assert_eq!(bytes_at(&f, 1), b"imp");
        assert_eq!(bytes_at(&f, 5), &data);
        assert!(!f.contains_key(&6));
        let last = import_request(&ImportChunk {
            import_id: "imp",
            app: "chrome",
            offset: 4,
            data: &data,
            commit: Some(Commit {
                sha256: "ab".into(),
                expires_at_ms: 0,
            }),
        });
        let f = read_fields(&last[5..]).unwrap();
        assert_eq!(int_at(&f, 6), 1);
        assert_eq!(bytes_at(&f, 7), b"ab");
    }

    #[test]
    fn writes_a_wipe_request_with_the_import_id() {
        let body = wipe_request("imp-1");
        assert_eq!(bytes_at(&read_fields(&body[5..]).unwrap(), 1), b"imp-1");
    }

    #[test]
    fn reads_a_get_manifest_response() {
        let msg = [
            8u8, 1, 40, 1, 58, 6, 99, 104, 114, 111, 109, 101, 58, 7, 102, 105, 114, 101, 102, 111,
            120,
        ];
        let m = parse_manifest(&msg).unwrap();
        assert!(m.supported);
        assert_eq!(m.bundle_version, 1);
        assert_eq!(m.supported_apps, ["chrome", "firefox"]);
    }

    #[test]
    fn reads_an_import_response_with_its_result() {
        let result = [10u8, 7, 99, 111, 111, 107, 105, 101, 115];
        let mut msg = vec![8u8, 10, 26, result.len() as u8];
        msg.extend(result);
        let a = parse_import(&msg).unwrap();
        assert_eq!(a.received_bytes, 10);
        assert_eq!(a.result.unwrap().imported, ["cookies"]);
    }

    #[test]
    fn unframes_a_data_frame_and_reports_a_trailer_refusal() {
        assert_eq!(unframe(&frame(&[8, 1], &[])), Unframed::Message(vec![8, 1]));
        let trailer = b"grpc-status: 5\r\ngrpc-message: not%20found\r\n";
        let mut body = vec![0x80u8, 0, 0, 0, trailer.len() as u8];
        body.extend(trailer);
        assert_eq!(unframe(&body), Unframed::Refused("5: not found".into()));
        assert_eq!(
            unframe(&[0, 0xff, 0xff, 0xff, 0xff]),
            Unframed::Refused("the answer didn't parse".into())
        );
    }

    #[test]
    fn reads_a_header_refusal() {
        assert_eq!(header_refusal(Some("0"), None), None);
        assert_eq!(header_refusal(None, None), None);
        assert_eq!(
            header_refusal(Some("7"), Some("denied")),
            Some("7: denied".into())
        );
        assert_eq!(
            header_refusal(Some("7"), Some("bad%zz")),
            Some("7: bad%zz".into())
        );
    }

    #[test]
    fn reads_a_wipe_response() {
        let w = parse_wipe(&[10, 3, 105, 109, 112, 32, 3]).unwrap();
        assert_eq!(w.wiped, ["imp"]);
        assert_eq!(w.cookie_rows_removed, 3);
    }
}
