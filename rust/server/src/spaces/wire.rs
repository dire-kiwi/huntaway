//! Protocol buffers and gRPC-Web, as much of them as spacesd's calls take.

use axum::http::HeaderMap;

pub fn varint(mut n: u64) -> Vec<u8> {
    let mut out = vec![];
    while n >= 0x80 {
        out.push(n.to_le_bytes()[0] | 0x80);
        n >>= 7;
    }
    out.push(n.to_le_bytes()[0]);
    out
}

/// A message being written. What is empty or zero isn't, as protocol buffers have it.
#[derive(Default)]
pub struct Message(Vec<u8>);
impl Message {
    fn key(&mut self, no: u64, kind: u64) {
        self.0.extend(varint(no * 8 + kind));
    }
    #[must_use]
    pub fn uint(mut self, no: u64, n: u64) -> Self {
        if n != 0 {
            self.key(no, 0);
            self.0.extend(varint(n));
        }
        self
    }
    #[must_use]
    pub fn bytes(mut self, no: u64, value: impl AsRef<[u8]>) -> Self {
        let value = value.as_ref();
        if !value.is_empty() {
            self.key(no, 2);
            self.0.extend(varint(value.len() as u64));
            self.0.extend(value);
        }
        self
    }
    #[must_use]
    pub fn message(self, no: u64, value: &Self) -> Self {
        self.bytes(no, &value.0)
    }
    /// As the body of a call.
    pub fn framed(self) -> Vec<u8> {
        let size = u32::try_from(self.0.len()).unwrap_or(u32::MAX).to_be_bytes();
        [&[0], &size[..], &self.0].concat()
    }
}

/// A message's fields as they were read, in their order.
pub struct Fields<'a>(Vec<(u64, Field<'a>)>);
enum Field<'a> {
    Uint(u64),
    Bytes(&'a [u8]),
}
impl<'a> Fields<'a> {
    pub fn read(mut b: &'a [u8]) -> Option<Self> {
        fn number(b: &mut &[u8]) -> Option<u64> {
            let mut v = 0;
            for shift in (0..64).step_by(7) {
                let (first, rest) = b.split_first()?;
                *b = rest;
                v |= u64::from(first & 0x7f) << shift;
                if *first < 0x80 {
                    return Some(v);
                }
            }
            None
        }
        let mut all = vec![];
        while !b.is_empty() {
            let key = number(&mut b)?;
            let skipped = match key % 8 {
                0 => {
                    all.push((key / 8, Field::Uint(number(&mut b)?)));
                    0
                }
                1 => 8,
                2 => {
                    let size = usize::try_from(number(&mut b)?).ok()?;
                    all.push((key / 8, Field::Bytes(b.get(..size)?)));
                    size
                }
                5 => 4,
                _ => return None,
            };
            b = b.get(skipped..)?;
        }
        Some(Self(all))
    }
    pub fn uint(&self, no: u64) -> u64 {
        self.0.iter().rev().find_map(|(n, v)| if let Field::Uint(v) = v { (*n == no).then_some(*v) } else { None }).unwrap_or(0)
    }
    fn all(&self, no: u64) -> impl DoubleEndedIterator<Item = &'a [u8]> {
        self.0.iter().filter_map(move |(n, v)| if let Field::Bytes(v) = v { (*n == no).then_some(*v) } else { None })
    }
    pub fn bytes(&self, no: u64) -> Option<&'a [u8]> {
        self.all(no).next_back()
    }
    pub fn texts(&self, no: u64) -> Vec<String> {
        self.all(no).map(|b| String::from_utf8_lossy(b).into_owned()).collect()
    }
}

/// Percent-encoded text as it was; as it is where it isn't encoded.
fn decoded(s: &str) -> String {
    let (mut out, mut rest) = (vec![], s.as_bytes());
    while let Some((first, after)) = rest.split_first() {
        let hex = after.get(..2).filter(|h| *first == b'%' && h.iter().all(u8::is_ascii_hexdigit));
        let byte = hex.and_then(|h| u8::from_str_radix(str::from_utf8(h).ok()?, 16).ok());
        out.push(byte.unwrap_or(*first));
        rest = if byte.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// Why a call was refused: its gRPC status, and what was said of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub status: u32,
    said: String,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.status)?;
        if self.said.is_empty() { Ok(()) } else { write!(f, ": {}", self.said) }
    }
}
fn refusal(status: Option<&str>, said: Option<&str>) -> Option<Refused> {
    let status = status?.trim().parse().ok().filter(|s| *s != 0)?;
    Some(Refused { status, said: decoded(said.unwrap_or_default().trim()) })
}
pub fn refused_by(headers: &HeaderMap) -> Option<Refused> {
    let header = |name: &str| headers.get(name)?.to_str().ok();
    refusal(header("grpc-status"), header("grpc-message"))
}

/// What a call was answered with: its message, or why it was refused. None when it doesn't parse.
pub fn unframed(mut body: &[u8]) -> Option<Result<Option<&[u8]>, Refused>> {
    let (mut message, mut trailers) = (None, String::new());
    while let Some((head, rest)) = body.split_first_chunk::<5>() {
        let size = usize::try_from(u32::from_be_bytes([head[1], head[2], head[3], head[4]])).ok()?;
        let payload = rest.get(..size)?;
        if head[0] & 0x80 == 0 {
            message = message.or(Some(payload));
        } else {
            trailers = String::from_utf8_lossy(payload).into_owned();
        }
        body = &rest[size..];
    }
    let trailer = |name: &str| trailers.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v);
    Some(match refusal(trailer("grpc-status"), trailer("grpc-message")) {
        Some(refused) => Err(refused),
        None => Ok(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let m = Message::default().bytes(1, "id").uint(4, 300).uint(9, 0).message(8, &Message::default().uint(4, 1_795_219_200_000)).bytes(2, "");
        let framed = m.framed();
        let read = Fields::read(unframed(&framed).unwrap().unwrap().unwrap()).unwrap();
        assert_eq!((read.texts(1), read.uint(4), read.uint(9), read.bytes(2)), (vec!["id".to_owned()], 300, 0, None));
        assert_eq!(Fields::read(read.bytes(8).unwrap()).unwrap().uint(4), 1_795_219_200_000);
        assert!(Fields::read(&[0x0a, 9, 1]).is_none() && Fields::read(&[0x80]).is_none() && Fields::read(&[0x0b]).is_none());
        assert!(Fields::read(&[0x09, 1, 2, 3, 4, 5, 6, 7, 8, 0x15, 1, 2, 3, 4]).is_some());
    }

    #[test]
    fn a_refusal_is_in_the_headers_or_at_the_end() {
        let headers = |status: &str, said: &str| {
            let all = [("grpc-status", status), ("grpc-message", said)];
            refused_by(&all.iter().map(|(k, v)| (k.parse().unwrap(), v.parse().unwrap())).collect()).map(|r| r.to_string())
        };
        assert_eq!(headers("7", "100% denied").as_deref(), Some("7: 100% denied"));
        assert_eq!((headers("7", "no%20way").as_deref(), headers("0", "")), (Some("7: no way"), None));
        let trailers = b"grpc-status:16\r\ngrpc-message:bad%20token\r\n";
        let framed = [&[0x80, 0, 0, 0, trailers.len().to_le_bytes()[0]], &trailers[..]].concat();
        assert_eq!(unframed(&framed).unwrap().unwrap_err().to_string(), "16: bad token");
        assert_eq!(unframed(&[]), Some(Ok(None)));
        assert_eq!((unframed(&[0, 0xff, 0xff, 0xff, 0xfb]), unframed(&[0, 0, 0, 0, 9, 1, 2])), (None, None));
    }
}
