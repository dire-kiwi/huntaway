//! A LevelDB database read whole (teleport/leveldb.ts), for Chrome's `Local Storage/leveldb`: its write-ahead logs
//! (`*.log`) and its tables (`*.ldb`/`*.sst`), newest value per key by sequence number, deletions applied. Reading only,
//! of a copy of the folder (the source browser may be running), so no manifest is needed: every entry carries its own
//! sequence number. <https://github.com/google/leveldb/blob/main/doc/>. No I/O here.

use indexmap::IndexMap;

use super::snappy::unsnappy;

/// One decoded entry: the user key, its value (None is a deletion) and its sequence number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
    pub seq: u64,
}

fn byte(b: &[u8], at: usize) -> u64 {
    b.get(at).copied().unwrap_or(0) as u64
}

fn u32le(b: &[u8], at: usize) -> u64 {
    byte(b, at) | (byte(b, at + 1) << 8) | (byte(b, at + 2) << 16) | (byte(b, at + 3) << 24)
}

/// A varint at `at`: its value and the position after it, or None when it runs off the end.
fn varint(b: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut v = 0u64;
    let mut shift = 0u32;
    for (i, &x) in b.iter().enumerate().skip(at).take(10) {
        v = v.wrapping_add(((x & 0x7f) as u64).wrapping_shl(shift));
        if x < 0x80 {
            return Some((v, i + 1));
        }
        shift += 7;
    }
    None
}

/// `b[from..from+len]`, cut at the end as `subarray` cuts.
fn slice(b: &[u8], from: usize, len: u64) -> &[u8] {
    let start = from.min(b.len());
    let end = (from as u64).saturating_add(len).min(b.len() as u64) as usize;
    &b[start..end.max(start)]
}

// ---- write-ahead log (*.log): 32 KiB blocks of records, a batch's entries spread across fragments ----

const LOG_BLOCK: usize = 32768;
const LOG_HEADER: usize = 7;

/// Reassembles a `*.log` file's record payloads (each a write batch).
fn log_records(b: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut partial: Vec<u8> = Vec::new();
    while at + LOG_HEADER <= b.len() {
        let in_block = LOG_BLOCK - (at % LOG_BLOCK);
        if in_block < LOG_HEADER {
            at += in_block;
            continue;
        }
        let len = (byte(b, at + 4) | (byte(b, at + 5) << 8)) as usize;
        let kind = b[at + 6];
        let start = at + LOG_HEADER;
        if start + len > b.len() {
            break;
        }
        let payload = &b[start..start + len];
        at = start + len;
        match kind {
            1 => out.push(payload.to_vec()),
            2 => partial = payload.to_vec(),
            3 => partial.extend_from_slice(payload),
            4 => {
                partial.extend_from_slice(payload);
                out.push(std::mem::take(&mut partial));
            }
            _ => {}
        }
    }
    out
}

/// The entries of one write batch (`seq(8) count(4)` then `type key [value]` records).
fn batch_entries(b: &[u8]) -> Vec<KeyValue> {
    let mut out = Vec::new();
    let seq0 = u32le(b, 0) + u32le(b, 4) * 0x1_0000_0000;
    let count = u32le(b, 8);
    let mut at = 12usize;
    let mut n = 0u64;
    while n < count && at < b.len() {
        let kind = b[at];
        at += 1;
        let Some((klen, kat)) = varint(b, at) else {
            break;
        };
        let key = slice(b, kat, klen).to_vec();
        at = kat.saturating_add(klen as usize);
        if kind == 1 {
            let Some((vlen, vat)) = varint(b, at) else {
                break;
            };
            out.push(KeyValue {
                key,
                value: Some(slice(b, vat, vlen).to_vec()),
                seq: seq0 + n,
            });
            at = vat.saturating_add(vlen as usize);
        } else {
            out.push(KeyValue {
                key,
                value: None,
                seq: seq0 + n,
            });
        }
        n += 1;
    }
    out
}

/// A `*.log` file's entries.
pub fn read_log(b: &[u8]) -> Vec<KeyValue> {
    log_records(b)
        .iter()
        .flat_map(|r| batch_entries(r))
        .collect()
}

// ---- table (*.ldb / *.sst) ----

const FOOTER: usize = 48;
const MAGIC_LO: u64 = 0x8b80fb57;
const MAGIC_HI: u64 = 0xdb477524;

/// A block handle (two varints: offset and size) at `at`, and the position after it.
fn handle(b: &[u8], at: usize) -> Option<(u64, u64, usize)> {
    let (off, next) = varint(b, at)?;
    let (size, end) = varint(b, next)?;
    Some((off, size, end))
}

/// A block's entries as stored (prefix-compressed keys and their values), nothing interpreted.
fn raw_entries(block: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    if block.len() < 4 {
        return out;
    }
    let restarts = u32le(block, block.len() - 4);
    let end = (block.len() as i64 - 4 - (restarts as i64) * 4).max(0) as usize;
    let mut at = 0usize;
    let mut last: Vec<u8> = Vec::new();
    while at < end {
        let Some((shared, a)) = varint(block, at) else {
            break;
        };
        let Some((non_shared, a)) = varint(block, a) else {
            break;
        };
        let Some((value_len, mut p)) = varint(block, a) else {
            break;
        };
        // A key longer than the block and the key before could hold is garbage (and would be a huge allocation).
        if shared > last.len() as u64 || non_shared > block.len() as u64 {
            break;
        }
        let mut key = slice(&last, 0, shared).to_vec();
        key.resize(shared as usize, 0);
        key.extend_from_slice(slice(block, p, non_shared));
        key.resize((shared + non_shared) as usize, 0);
        p = p.saturating_add(non_shared as usize);
        let value = slice(block, p, value_len).to_vec();
        p = p.saturating_add(value_len as usize);
        out.push((key.clone(), value));
        last = key;
        at = p;
    }
    out
}

/// A data block's entries: each key an internal key (the user key then `type(1) seq(7)`); type 0 is a deletion.
fn block_entries(block: &[u8]) -> Vec<KeyValue> {
    raw_entries(block)
        .into_iter()
        .filter_map(|(key, value)| {
            let trailer = key.len().checked_sub(8)?;
            let tag = key[trailer];
            let seq = (0..5).fold(0u64, |s, i| s | ((key[trailer + 1 + i] as u64) << (8 * i)));
            Some(KeyValue {
                key: key[..trailer].to_vec(),
                value: (tag != 0).then_some(value),
                seq,
            })
        })
        .collect()
}

/// A block at `off`, its trailer's compression byte applied (0 none, 1 Snappy).
fn read_block(b: &[u8], off: u64, size: u64) -> Option<Vec<u8>> {
    let end = off.checked_add(size)?;
    if end > b.len() as u64 {
        return None;
    }
    let raw = &b[off as usize..end as usize];
    if byte(b, end as usize) == 1 {
        unsnappy(raw)
    } else {
        Some(raw.to_vec())
    }
}

/// A `*.ldb`/`*.sst` table's entries (its index points at every data block).
pub fn read_table(b: &[u8]) -> Vec<KeyValue> {
    if b.len() < FOOTER {
        return Vec::new();
    }
    let footer = &b[b.len() - FOOTER..];
    if u32le(footer, FOOTER - 8) != MAGIC_LO || u32le(footer, FOOTER - 4) != MAGIC_HI {
        return Vec::new();
    }
    let Some((_, _, after_meta)) = handle(footer, 0) else {
        return Vec::new();
    };
    let Some((index_at, index_size, _)) = handle(footer, after_meta) else {
        return Vec::new();
    };
    let Some(index) = read_block(b, index_at, index_size) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // Every index entry points at a data block, whatever its separator key's type (the last key of a block, kept as it
    // is when it can't be shortened, may be a deletion).
    for (_, value) in raw_entries(&index) {
        let Some((off, size, _)) = handle(&value, 0) else {
            continue;
        };
        if let Some(data) = read_block(b, off, size) {
            out.extend(block_entries(&data));
        }
    }
    out
}

/// The newest value per key across a set of files' entries, deletions left out, in the order keys were first seen.
pub fn latest(files: &[Vec<KeyValue>]) -> IndexMap<Vec<u8>, Vec<u8>> {
    let mut best: IndexMap<&[u8], (Option<&Vec<u8>>, u64)> = IndexMap::new();
    for file in files {
        for e in file {
            match best.get_mut(e.key.as_slice()) {
                Some(had) if e.seq < had.1 => {}
                Some(had) => *had = (e.value.as_ref(), e.seq),
                None => {
                    best.insert(e.key.as_slice(), (e.value.as_ref(), e.seq));
                }
            }
        }
    }
    best.into_iter()
        .filter_map(|(k, (v, _))| Some((k.to_vec(), v?.clone())))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A write batch with one or more `type=1 key value` records, as a `.log` file.
    pub(crate) fn log_file(records: &[Vec<u8>]) -> Vec<u8> {
        let mut batch = vec![0u8, 0, 0, 0, 0, 0, 0, 0, records.len() as u8, 0, 0, 0];
        for r in records {
            batch.extend_from_slice(r);
        }
        let mut out = vec![
            0,
            0,
            0,
            0,
            (batch.len() & 0xff) as u8,
            ((batch.len() >> 8) & 0xff) as u8,
            1,
        ];
        out.extend(batch);
        out
    }

    /// A put record (`type=1 keylen key vallen value`).
    pub(crate) fn put_record(key: &str, value: &str) -> Vec<u8> {
        let mut out = vec![1, key.len() as u8];
        out.extend_from_slice(key.as_bytes());
        out.push(value.len() as u8);
        out.extend_from_slice(value.as_bytes());
        out
    }

    #[test]
    fn a_logs_puts_keep_the_newest_value_by_sequence() {
        let map = latest(&[read_log(&log_file(&[
            put_record("a", "one"),
            put_record("a", "two"),
        ]))]);
        assert_eq!(
            map.get(&b"a"[..].to_vec()).map(Vec::as_slice),
            Some(&b"two"[..])
        );
    }

    /// A LevelDB block: entries (no prefix sharing), one restart at 0, the restart count.
    fn block(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (k, v) in entries {
            out.extend([0, k.len() as u8, v.len() as u8]);
            out.extend_from_slice(k);
            out.extend_from_slice(v);
        }
        out.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        out
    }

    /// An internal key: the user key, then `type` and sequence number 7.
    fn internal(user: &str, kind: u8) -> Vec<u8> {
        let mut k = user.as_bytes().to_vec();
        k.extend([kind, 7, 0, 0, 0, 0, 0, 0]);
        k
    }

    /// A table with one data block holding `user`=`value`, whose index separator is that key with type `index_type`.
    fn table(user: &str, value: &str, index_type: u8) -> Vec<u8> {
        let data = block(&[(internal(user, 1), value.as_bytes().to_vec())]);
        let index = block(&[(internal(user, index_type), vec![0, data.len() as u8])]);
        let meta = block(&[]);
        let trailer = [0u8; 5];
        let index_at = data.len() + trailer.len();
        let meta_at = index_at + index.len() + trailer.len();
        let handles = [
            meta_at as u8,
            meta.len() as u8,
            index_at as u8,
            index.len() as u8,
        ];
        let mut footer = handles.to_vec();
        footer.resize(40, 0);
        footer.extend(0x8b80fb57u32.to_le_bytes());
        footer.extend(0xdb477524u32.to_le_bytes());
        [
            data,
            trailer.to_vec(),
            index,
            trailer.to_vec(),
            meta,
            trailer.to_vec(),
            footer,
        ]
        .concat()
    }

    #[test]
    fn a_tables_data_block_is_read_whatever_its_index_separators_type() {
        for kind in [1, 0] {
            let map = latest(&[read_table(&table("k", "v", kind))]);
            assert_eq!(
                map.get(&b"k"[..].to_vec()).map(Vec::as_slice),
                Some(&b"v"[..]),
                "index key type {kind}"
            );
        }
    }
}
