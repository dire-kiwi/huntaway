//! Chrome's localStorage, read from its `Local Storage/leveldb` folder (teleport/chromiumStorage.ts). The database
//! ([`super::leveldb`]) keys each value `"_" + origin + "\0" + key`, with `META:` rows for each origin and a `VERSION`
//! row left aside. The key after the NUL and the value each start with a format byte: 0 means UTF-16LE, 1 means Latin-1
//! (one byte a character). Only the origins asked for are kept. No I/O here: it takes each file's bytes.

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};

use super::bundle::StorageItem;
use super::leveldb::{latest, read_log, read_table};

/// A file of the leveldb folder, named so logs and tables are told apart.
#[derive(Debug, Clone)]
pub struct StorageFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Bytes as Latin-1 text (one byte a character).
pub(crate) fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// UTF-16LE text as `TextDecoder("utf-16le")` decodes it: bad units and an odd last byte as U+FFFD.
fn utf16le(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    let mut s = String::from_utf16_lossy(&units);
    if b.len() % 2 == 1 {
        s.push('\u{FFFD}');
    }
    s
}

/// A stored string: format byte then UTF-16LE or Latin-1. None when empty.
fn decode_string(b: &[u8]) -> Option<String> {
    let (&format, body) = b.split_first()?;
    Some(if format == 0 {
        utf16le(body)
    } else {
        latin1(body)
    })
}

fn read_folder(files: &[StorageFile]) -> IndexMap<Vec<u8>, Vec<u8>> {
    let read: Vec<_> = files
        .iter()
        .map(|f| {
            if f.name.ends_with(".log") {
                read_log(&f.bytes)
            } else if f.name.ends_with(".ldb") || f.name.ends_with(".sst") {
                read_table(&f.bytes)
            } else {
                Vec::new()
            }
        })
        .collect();
    latest(&read)
}

/// The origin of a value row's key (`_<origin>\0…`) and the rest after the NUL, if it is one.
fn split_row(key: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = key.strip_prefix(b"_")?;
    let nul = rest.iter().position(|&c| c == 0)?;
    Some((&rest[..nul], &rest[nul + 1..]))
}

/// The origins a leveldb folder holds localStorage for (its `META:` rows and its value rows' origins), each once.
pub fn storage_origins(files: &[StorageFile]) -> Vec<String> {
    let mut origins = IndexSet::new();
    for key in read_folder(files).keys() {
        if let Some(origin) = key.strip_prefix(b"META:") {
            origins.insert(latin1(origin));
        } else if let Some((origin, _)) = split_row(key)
            && !origin.is_empty()
        {
            origins.insert(latin1(origin));
        }
    }
    origins.into_iter().collect()
}

/// The localStorage items of the given origins.
pub fn storage_items(files: &[StorageFile], origins: &HashSet<String>) -> Vec<StorageItem> {
    let mut out = Vec::new();
    for (key, value) in read_folder(files) {
        let Some((origin, script_key)) = split_row(&key) else {
            continue;
        };
        let origin = latin1(origin);
        if !origins.contains(&origin) {
            continue;
        }
        if let (Some(key), Some(value)) = (decode_string(script_key), decode_string(&value)) {
            out.push(StorageItem { origin, key, value });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::leveldb::tests::{log_file, put_record};
    use super::*;

    #[test]
    fn lists_origins_and_reads_items_of_the_chosen_origins() {
        let files = vec![StorageFile {
            name: "000003.log".into(),
            bytes: log_file(&[
                put_record("META:https://github.com", "\u{0}meta"),
                put_record("_https://github.com\u{0}\u{1}theme", "\u{1}dark"),
                put_record("_https://other.com\u{0}\u{1}x", "\u{1}y"),
            ]),
        }];
        let origins = storage_origins(&files);
        assert!(origins.contains(&"https://github.com".to_owned()));
        assert!(origins.contains(&"https://other.com".to_owned()));
        let items = storage_items(&files, &HashSet::from(["https://github.com".to_owned()]));
        assert_eq!(
            items,
            vec![StorageItem {
                origin: "https://github.com".into(),
                key: "theme".into(),
                value: "dark".into()
            }]
        );
    }
}
