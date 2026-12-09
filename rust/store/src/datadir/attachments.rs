//! Uploaded files (apps/server/src/tasks/Attachments.ts): `attachments/<id>/<name>`, one file a folder, where `<id>` is
//! a UUID v4 without its dashes (32 lowercase hex) and `<name>` the cleaned file name. Nothing else is kept: the type is
//! the extension's, and which tasks refer to a file is found by looking for `attachments/<id>/` in their texts.

use std::path::PathBuf;

use super::DataDir;
use crate::Result;

/// The largest file taken: its base64 has to fit in one hub tunnel frame.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

/// A saved file, as `Attachment` on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    /// Its absolute path, as agents are given it.
    pub path: PathBuf,
    pub size: usize,
    pub mime: &'static str,
}

/// A name that is safe as a path segment (`cleanName`): the last segment, letters, digits, `.`, `-`, `_` (others `_`),
/// no leading dots, at most 100 characters (keeping an extension of up to 10), `file` if nothing is left.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let replaced: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut out = replaced.trim_start_matches('.').to_owned();
    // Every character is ASCII now, so lengths are the TypeScript's (UTF-16 units).
    if out.len() > 100 {
        let ext = match out.rfind('.') {
            Some(i) if out.len() - i <= 10 => out[i..].to_owned(),
            _ => String::new(),
        };
        out = format!("{}{ext}", &out[..100 - ext.len()]);
    }
    if out.is_empty() { "file".into() } else { out }
}

/// A file's type by its extension (`mime`).
pub fn mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "md" | "log" | "csv" | "diff" | "patch" => "text/plain",
        "wav" => "audio/wav",
        "m4a" | "mp4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "caf" => "audio/x-caf",
        _ => "application/octet-stream",
    }
}

fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The ids of the attachments `text` refers to (`…attachments/<32 hex>/…`, separators `/` or `\`, any number of them
/// after `attachments`), in order (`idsIn`).
pub fn ids_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let word = "attachments";
    let mut from = 0;
    while let Some(found) = text[from..].find(word) {
        let i = from + found;
        let rest = text[i + word.len()..].trim_start_matches(['/', '\\']);
        if let (Some(id), Some(after)) = (rest.get(..32), rest.get(32..))
            && is_id(id)
            && after.starts_with(['/', '\\'])
        {
            out.push(id.to_owned());
        }
        from = i + word.len();
    }
    out
}

/// A new attachment id: a UUID v4's 32 hex digits.
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the OS's random source");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Saves `bytes` under a new id and `name` cleaned (`Attachments.save`); None if it's larger than [`MAX_BYTES`].
pub fn save(data: &DataDir, name: &str, bytes: &[u8]) -> Result<Option<Attachment>> {
    if bytes.len() > MAX_BYTES {
        return Ok(None);
    }
    let id = new_id();
    let name = clean_name(name);
    let folder = data.attachment(&id);
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(&name);
    std::fs::write(&path, bytes)?;
    Ok(Some(Attachment {
        id,
        mime: mime(&name),
        name,
        path,
        size: bytes.len(),
    }))
}

/// A saved file's bytes; None unless `id` is one (32 hex), `name` a cleaned one, and the file there.
pub fn read(data: &DataDir, id: &str, name: &str) -> Option<Vec<u8>> {
    if !is_id(id) || name != clean_name(name) {
        return None;
    }
    std::fs::read(data.attachment(id).join(name)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_as_the_typescript_cleans_them() {
        assert_eq!(clean_name("a/b\\..my file (1).png"), "my_file__1_.png");
        assert_eq!(clean_name("..."), "file");
        assert_eq!(clean_name("é.txt"), "_.txt");
        let long = format!("{}.tar.gz", "x".repeat(120));
        let cleaned = clean_name(&long);
        assert_eq!(cleaned.len(), 100);
        assert!(cleaned.ends_with("xxx.gz"));
        assert_eq!(mime("A.PNG"), "image/png");
        assert_eq!(mime("noext"), "application/octet-stream");
    }

    #[test]
    fn ids_are_found_in_paths() {
        let id = "0123456789abcdef0123456789ABCDEF";
        let text = format!(
            "see /d/attachments/{id}/a.png and C:\\\\d\\\\attachments\\\\{id}\\\\b and attachments/short/"
        );
        assert_eq!(ids_in(&text), [id, id]);
    }

    #[test]
    fn saves_and_reads_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        let a = save(&data, "shot 1.png", b"png").unwrap().unwrap();
        assert_eq!(a.name, "shot_1.png");
        assert_eq!(
            a.path,
            dir.path()
                .join("attachments")
                .join(&a.id)
                .join("shot_1.png")
        );
        assert_eq!(
            ids_in(&a.path.to_string_lossy()),
            std::slice::from_ref(&a.id)
        );
        assert_eq!(read(&data, &a.id, &a.name).unwrap(), b"png");
        assert!(read(&data, &a.id, "../x").is_none());
    }
}
