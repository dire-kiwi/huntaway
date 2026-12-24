//! What sites keep in a Chromium's local storage: a LevelDB, read here without being opened, as the browser has it open.

use std::collections::BTreeMap;

use serde::Serialize;

/// A file of the database's, by its name.
pub struct File {
    pub name: String,
    pub bytes: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    pub origin: String,
    pub key: String,
    pub value: String,
}

/// A write to it: the one with the highest number is what a key has now, which is nothing when it was deleted.
struct Entry {
    key: Vec<u8>,
    value: Option<Vec<u8>>,
    seq: u64,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|c| u32::from_le_bytes(*c))
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (first, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(first)
}
fn varint(b: &mut &[u8]) -> Option<usize> {
    let mut v = 0_u64;
    for shift in (0..64).step_by(7) {
        let byte = take(b, 1)?[0];
        v |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return usize::try_from(v).ok();
        }
    }
    None
}

/// The records of a log, whose parts are put together. A last one that isn't whole was being written.
fn records(b: &[u8]) -> Vec<Vec<u8>> {
    const HEADER: usize = 7;
    let (mut out, mut whole) = (vec![], vec![]);
    for block in b.chunks(32_768) {
        let mut rest = block;
        while let Some(head) = take(&mut rest, HEADER) {
            let Some(part) = take(&mut rest, usize::from(u16::from_le_bytes([head[4], head[5]]))) else { break };
            match head[6] {
                1 => out.push(part.to_vec()),
                2 => whole = part.to_vec(),
                3 => whole.extend(part),
                4 => {
                    whole.extend(part);
                    out.push(std::mem::take(&mut whole));
                }
                _ => {}
            }
        }
    }
    out
}
fn log(b: &[u8]) -> Vec<Entry> {
    let mut out = vec![];
    for record in records(b) {
        let mut rest = record.as_slice();
        let Some(head) = take(&mut rest, 12) else { continue };
        let first = u64::from_le_bytes(*head.first_chunk().unwrap_or(&[0; 8]));
        for n in 0..u32_at(head, 8).unwrap_or(0) {
            let mut one = || {
                let is_put = take(&mut rest, 1)?[0] == 1;
                let mut text = || {
                    let size = varint(&mut rest)?;
                    Some(take(&mut rest, size)?.to_vec())
                };
                let key = text()?;
                Some(Entry { key, value: if is_put { Some(text()?) } else { None }, seq: first + u64::from(n) })
            };
            let Some(entry) = one() else { break };
            out.push(entry);
        }
    }
    out
}

/// What Snappy compressed.
fn unsnappy(mut b: &[u8]) -> Option<Vec<u8>> {
    let size = varint(&mut b)?;
    let mut out = Vec::new();
    while let Some(tag) = take(&mut b, 1) {
        let tag = usize::from(tag[0]);
        let number = |b: &mut &[u8], bytes: usize| Some(take(b, bytes)?.iter().rev().fold(0, |n, x| n << 8 | usize::from(*x)));
        let (len, offset) = match tag & 3 {
            0 => {
                let len = if tag >> 2 < 60 { tag >> 2 } else { number(&mut b, (tag >> 2) - 59)? };
                out.extend(take(&mut b, len + 1)?);
                continue;
            }
            1 => ((tag >> 2 & 7) + 4, (tag >> 5) << 8 | number(&mut b, 1)?),
            2 => ((tag >> 2) + 1, number(&mut b, 2)?),
            _ => ((tag >> 2) + 1, number(&mut b, 4)?),
        };
        let from = out.len().checked_sub(offset).filter(|_| offset > 0 && out.len() + len <= size)?;
        // One at a time, as it may repeat what it writes.
        for at in from..from + len {
            out.push(out[at]);
        }
    }
    (out.len() == size).then_some(out)
}

/// The entries of a table's block, whose keys leave out what they start alike with.
fn block(b: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let restarts = usize::try_from(u32_at(b, b.len().checked_sub(4)?)?).ok()?;
    let mut rest = b.get(..b.len().checked_sub(4 + restarts.checked_mul(4)?)?)?;
    let (mut out, mut last): (_, Vec<u8>) = (vec![], vec![]);
    while !rest.is_empty() {
        let mut one = || {
            let (same, new, value) = (varint(&mut rest)?, varint(&mut rest)?, varint(&mut rest)?);
            let key = [last.get(..same)?, take(&mut rest, new)?].concat();
            Some((key, take(&mut rest, value)?.to_vec()))
        };
        let Some((key, value)) = one() else { break };
        last.clone_from(&key);
        out.push((key, value));
    }
    Some(out)
}
fn table(b: &[u8]) -> Option<Vec<Entry>> {
    let footer = b.last_chunk::<48>()?;
    if footer[40..] != 0xdb47_7524_8b80_fb57_u64.to_le_bytes() {
        return None;
    }
    let read = |mut handle: &[u8]| {
        let (at, size) = (varint(&mut handle)?, varint(&mut handle)?);
        let end = at.checked_add(size)?;
        let raw = b.get(at..end)?;
        block(&if *b.get(end)? == 1 { unsnappy(raw)? } else { raw.to_vec() })
    };
    let mut index = &footer[..];
    varint(&mut index)?;
    varint(&mut index)?;
    let blocks = read(index)?.into_iter().filter_map(|(_, handle)| read(&handle));
    let entry = |(mut key, value): (Vec<u8>, Vec<u8>)| {
        let tail = key.split_off(key.len().checked_sub(8)?);
        let tail = u64::from_le_bytes(tail.try_into().ok()?);
        Some(Entry { key, value: (tail & 0xff != 0).then_some(value), seq: tail >> 8 })
    };
    Some(blocks.flatten().filter_map(entry).collect())
}

/// What the database has now.
fn latest(files: &[File]) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut all: BTreeMap<Vec<u8>, (u64, Option<Vec<u8>>)> = BTreeMap::new();
    for f in files {
        let entries = if f.name.ends_with(".log") { log(&f.bytes) } else { table(&f.bytes).unwrap_or_default() };
        for e in entries {
            let slot = all.entry(e.key).or_insert((0, None));
            if e.seq >= slot.0 {
                *slot = (e.seq, e.value);
            }
        }
    }
    all.into_iter().filter_map(|(k, (_, v))| Some((k, v?))).collect()
}

/// Text as Chromium writes it there: a byte saying which way, then it.
fn text(b: &[u8]) -> Option<String> {
    let (way, b) = b.split_first()?;
    if *way == 0 {
        let units: Vec<u16> = b.as_chunks().0.iter().map(|p| u16::from_le_bytes(*p)).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    Some(b.iter().map(|b| char::from(*b)).collect())
}
/// A key's origin, and its own name there.
fn split(key: &[u8]) -> Option<(String, &[u8])> {
    let key = key.strip_prefix(b"_")?;
    let at = key.iter().position(|b| *b == 0).filter(|at| *at > 0)?;
    Some((String::from_utf8_lossy(&key[..at]).into_owned(), &key[at + 1..]))
}

/// What there is, by the origins it is kept for.
pub struct Storage(BTreeMap<Vec<u8>, Vec<u8>>);
impl Storage {
    pub fn read(files: &[File]) -> Self {
        Self(latest(files))
    }
    pub fn origins(&self) -> Vec<String> {
        let origin = |k: &Vec<u8>| k.strip_prefix(b"META:").map(|o| String::from_utf8_lossy(o).into_owned()).or_else(|| Some(split(k)?.0));
        let mut all: Vec<String> = self.0.keys().filter_map(origin).collect();
        all.sort();
        all.dedup();
        all
    }
    pub fn items(&self, wanted: impl Fn(&str) -> bool) -> Vec<Item> {
        let item = |(k, v): (&Vec<u8>, &Vec<u8>)| {
            let (origin, key) = split(k).filter(|(o, _)| wanted(o))?;
            Some(Item { origin, key: text(key)?, value: text(v)? })
        };
        self.0.iter().filter_map(item).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key's write in a log or a table: when, and to what.
    type Put<'a> = (&'a [u8], u64, Option<&'a [u8]>);

    fn sized(b: &[u8]) -> Vec<u8> {
        [&[u8::try_from(b.len()).unwrap()], b].concat()
    }
    fn record(kind: u8, b: &[u8]) -> Vec<u8> {
        let size = u16::try_from(b.len()).unwrap().to_le_bytes();
        [&[0; 4], &size[..], &[kind], b].concat()
    }
    fn batch(seq: u64, all: &[(&[u8], Option<&[u8]>)]) -> Vec<u8> {
        let mut b = [&seq.to_le_bytes()[..], &u32::try_from(all.len()).unwrap().to_le_bytes()].concat();
        for (key, value) in all {
            b.push(u8::from(value.is_some()));
            b.extend(sized(key));
            b.extend(value.iter().flat_map(|v| sized(v)));
        }
        b
    }
    fn packed(all: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let mut b = vec![];
        for (k, v) in all {
            b.push(0);
            b.extend([u8::try_from(k.len()).unwrap(), u8::try_from(v.len()).unwrap()]);
            b.extend([k.as_slice(), v].concat());
        }
        [&b[..], &0_u32.to_le_bytes(), &1_u32.to_le_bytes()].concat()
    }
    /// A table of one block, compressed as a run of plain bytes.
    fn a_table(all: &[Put<'_>]) -> Vec<u8> {
        let entry = |(k, seq, v): &Put<'_>| {
            let tail = seq << 8 | u64::from(v.is_some());
            ([*k, &tail.to_le_bytes()].concat(), v.unwrap_or_default().to_vec())
        };
        let data = packed(&all.iter().map(entry).collect::<Vec<_>>());
        let size = u8::try_from(data.len()).unwrap();
        let data = [&[size, 60 << 2, size - 1], &data[..]].concat();
        let handle = |at: usize, size: usize| vec![u8::try_from(at).unwrap(), u8::try_from(size).unwrap()];
        let index = packed(&[(vec![0xff], handle(0, data.len()))]);
        let at = data.len() + 5;
        let mut footer = [handle(0, 0), handle(at, index.len())].concat();
        footer.resize(40, 0);
        [&data[..], &[1, 0, 0, 0, 0], &index, &[0; 5], &footer, &0xdb47_7524_8b80_fb57_u64.to_le_bytes()].concat()
    }

    #[test]
    fn the_last_write_of_a_key_is_what_it_has() {
        let first = batch(5, &[(b"_https://a.test\0\x01k", Some(b"\x01new")), (b"_https://a.test\0\x01gone", None)]);
        let parts = [record(2, &first[..9]), record(3, &first[9..20]), record(4, &first[20..])].concat();
        let log = File {
            name: "000004.log".into(),
            bytes: [parts, record(1, &batch(9, &[(b"META:https://b.test", Some(b"x"))])), vec![0, 0, 0, 0, 9, 9, 1]].concat(),
        };
        let old: [Put<'_>; 3] = [
            (b"_https://a.test\0\x01gone", 2, Some(b"\x01v")),
            (b"_https://a.test\0\x01k", 1, Some(b"\x01old")),
            (b"_https://c.test\0\0k\0", 3, Some(b"\0\xe9\0")),
        ];
        let table = File { name: "000003.ldb".into(), bytes: a_table(&old) };
        let all = Storage::read(&[log, table]);
        assert_eq!(all.origins(), ["https://a.test", "https://b.test", "https://c.test"]);
        let item = |origin: &str, value: &str| Item { origin: origin.into(), key: "k".into(), value: value.into() };
        assert_eq!(all.items(|_| true), [item("https://a.test", "new"), item("https://c.test", "é")]);
        assert_eq!(all.items(|o| o == "https://b.test"), []);
    }

    #[test]
    fn snappy_copies_what_it_wrote() {
        assert_eq!(unsnappy(&[7, 0, b'a', 5 << 2 | 2, 1, 0]).as_deref(), Some(&b"aaaaaaa"[..]));
        assert_eq!(unsnappy(&[8, 3 << 2, b'a', b'b', b'c', b'd', 1, 4]).as_deref(), Some(&b"abcdabcd"[..]));
        assert_eq!((unsnappy(&[7, 0, b'a', 5 << 2 | 2, 2, 0]), unsnappy(&[9, 0, b'a']), unsnappy(&[])), (None, None, None));
    }

    #[test]
    fn a_broken_file_has_nothing() {
        let whole = a_table(&[(b"_https://a.test\0\x01k", 1, Some(b"\x01v"))]);
        for at in 0..whole.len() {
            let mut broken = whole.clone();
            broken[at] ^= 0xff;
            let _ = Storage::read(&[File { name: "1.ldb".into(), bytes: broken }, File { name: "1.log".into(), bytes: whole[..at].to_vec() }]);
        }
        assert!(table(&whole[1..]).is_none_or(|t| t.is_empty() || t.len() == 1) && table(b"short").is_none());
    }
}
