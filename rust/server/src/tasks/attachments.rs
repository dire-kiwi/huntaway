//! Files given with messages and descriptions, and the gallery's images: each in a folder of its own that the text
//! which refers to it names, kept for as long as one does.

use std::collections::BTreeSet;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;

use crate::app::{App, Inner};
use crate::contract::types::{Attachment, AttachmentData};
use crate::error::{Res, invalid, not_found};
use crate::platform::row::Rows;
use crate::platform::text::uuid;
use crate::{info, warn};

pub const MAX_BYTES: usize = 10 << 20;
const UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const ID: usize = 32;

/// A file's name as it can be kept: without its folder, or anything a shell or a URL would read.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let mut out = plain.trim_start_matches('.').to_owned();
    if out.len() > 100 {
        let end = out.rfind('.').filter(|i| out.len() - i <= 10).map(|i| out[i..].to_owned()).unwrap_or_default();
        out.truncate(100 - end.len());
        out += &end;
    }
    if out.is_empty() { "file".into() } else { out }
}

pub fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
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
    s.len() == ID && s.bytes().all(|b| b.is_ascii_hexdigit())
}
/// The attachments a text refers to, by their paths.
pub fn ids_in(text: &str) -> BTreeSet<String> {
    let of = |(at, word): (usize, &str)| {
        let rest = text[at + word.len()..].trim_start_matches(['/', '\\']);
        let id = rest.get(..ID).filter(|id| is_id(id))?;
        rest[ID..].starts_with(['/', '\\']).then(|| id.to_owned())
    };
    text.match_indices("attachments").filter_map(of).collect()
}

fn ids_of(c: &Connection, sql: &str, params: impl rusqlite::Params) -> Res<BTreeSet<String>> {
    let texts: Vec<Option<String>> = c.list(sql, params)?;
    Ok(texts.iter().flatten().flat_map(|t| ids_in(t)).collect())
}
const WHERE_THEY_ARE: [(&str, &str); 5] =
    [("description", "tasks"), ("text", "task_queue"), ("text", "task_steers"), ("data", "thread_items"), ("data", "thread_requests")];

fn of_task(c: &Connection, task: &str) -> Res<BTreeSet<String>> {
    let mut all = BTreeSet::new();
    for (column, table) in WHERE_THEY_ARE {
        let id = if table == "tasks" { "id" } else { "task_id" };
        all.extend(ids_of(c, &format!("SELECT {column} FROM {table} WHERE {id} = ? AND instr({column}, 'attachments') > 0"), [task])?);
    }
    Ok(all)
}
fn referenced(c: &Connection) -> Res<BTreeSet<String>> {
    let mut all = ids_of(c, "SELECT 'attachments/' || id || '/' || name FROM project_images", [])?;
    for (column, table) in WHERE_THEY_ARE {
        all.extend(ids_of(c, &format!("SELECT {column} FROM {table} WHERE instr({column}, 'attachments') > 0"), [])?);
    }
    Ok(all)
}
/// The folders of what a thread refers to.
pub fn dirs_of(app: &Inner, task: &str) -> Res<Vec<String>> {
    let ids = app.read(|t| of_task(t, task))?;
    Ok(ids.iter().map(|id| app.dir.attachment(id)).filter(|d| d.is_dir()).map(|d| d.to_string_lossy().into_owned()).collect())
}

fn too_large(name: &str) -> crate::error::Error {
    invalid("data", format!("{name} is larger than {} MB", MAX_BYTES >> 20))
}
pub fn save(app: &Inner, given: &str, bytes: &[u8]) -> Res<Attachment> {
    if bytes.len() > MAX_BYTES {
        return Err(too_large(given));
    }
    let (id, name) = (uuid().replace('-', ""), clean_name(given));
    let folder = app.dir.attachment(&id);
    let path = folder.join(&name);
    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, bytes)).map_err(|e| invalid("data", format!("saving {name}: {e}")))?;
    let mime = mime(&name).to_owned();
    Ok(Attachment { id, name, path: path.to_string_lossy().into_owned(), size: i64::try_from(bytes.len()).unwrap_or_default(), mime })
}
pub fn upload(app: &Inner, name: &str, data: &str) -> Res<Attachment> {
    let data = data.trim();
    if data.len() / 4 * 3 > MAX_BYTES + 2 {
        return Err(too_large(name));
    }
    save(app, name, &STANDARD.decode(data).map_err(|_| invalid("data", "data must be base64"))?)
}
pub fn read(app: &Inner, id: &str, name: &str) -> Res<Vec<u8>> {
    let gone = || not_found("attachment", &format!("{id}/{name}"));
    if !is_id(id) || name != clean_name(name) {
        return Err(gone());
    }
    std::fs::read(app.dir.attachment(id).join(name)).map_err(|_| gone())
}
pub fn get(app: &Inner, id: &str, name: &str) -> Res<AttachmentData> {
    let bytes = read(app, id, name)?;
    Ok(AttachmentData { name: name.into(), size: i64::try_from(bytes.len()).unwrap_or_default(), mime: mime(name).into(), data: STANDARD.encode(bytes) })
}

/// Removes what nothing has referred to for a week.
fn prune(app: &Inner) -> Res<usize> {
    let is_old = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|t| t > UNUSED_FOR));
    let all = std::fs::read_dir(app.dir.attachments()).into_iter().flatten().flatten();
    let old: Vec<_> = all.filter(is_old).collect();
    if old.is_empty() {
        return Ok(0);
    }
    let keep = app.read(|t| referenced(t))?;
    let mut removed = 0;
    for e in old.iter().filter(|e| !keep.contains(e.file_name().to_string_lossy().as_ref())) {
        match std::fs::remove_dir_all(e.path()) {
            Ok(()) => removed += 1,
            Err(why) => warn!("attachments", "removing {}: {why}", e.path().display()),
        }
    }
    if removed > 0 {
        info!("attachments", "removed {removed} no longer referred to");
    }
    Ok(removed)
}
pub async fn pruning(app: App) -> Res<()> {
    let mut every = tokio::time::interval(EVERY);
    loop {
        every.tick().await;
        prune(&app)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::board;

    #[test]
    fn a_name_is_one_a_shell_can_read() {
        assert_eq!(clean_name("../a b/é.png"), "_.png");
        assert_eq!(clean_name("..\\.env"), "env");
        assert_eq!(clean_name("..."), "file");
        let long = clean_name(&format!("{}.jpeg", "x".repeat(200)));
        assert!(long.len() == 100 && long.ends_with("x.jpeg"));
    }

    #[test]
    fn a_text_refers_to_attachments_by_their_paths() {
        let id = "0123456789abcdef0123456789ABCDEF";
        let text = format!("see /d/attachments/{id}/a.png and attachments//{id}\\b; attachments/{id} attachments/é");
        assert_eq!(ids_in(&text), BTreeSet::from([id.to_owned()]));
        assert!(ids_in(&format!("attachments/{id}")).is_empty());
    }

    #[tokio::test]
    async fn a_file_is_kept_while_something_refers_to_it() {
        let b = board().await;
        let kept = upload(&b, "Notes.txt", "aGk=").unwrap();
        assert_eq!((kept.name.as_str(), kept.size, kept.mime.as_str()), ("Notes.txt", 2, "text/plain"));
        assert_eq!(get(&b, &kept.id, "Notes.txt").unwrap().data, "aGk=");
        assert_eq!(get(&b, &kept.id, "../x").unwrap_err().text(), format!("attachment {}/../x not found", kept.id));
        assert_eq!(upload(&b, "a", "no!").unwrap_err().text(), "data must be base64");
        assert_eq!(save(&b, "big", &vec![0; MAX_BYTES + 1]).unwrap_err().text(), "big is larger than 10 MB");
        let other = save(&b, "b.txt", b"b").unwrap();
        b.thread("t");
        b.tx(|t| t.run("UPDATE tasks SET description = ? WHERE id = 't'", [&kept.path])).unwrap();
        assert_eq!(dirs_of(&b, "t").unwrap(), [b.dir.attachment(&kept.id).to_string_lossy()]);
        assert_eq!(prune(&b).unwrap(), 0);
        for id in [&kept.id, &other.id] {
            let was = std::time::SystemTime::now() - UNUSED_FOR - Duration::from_secs(60);
            std::fs::File::open(b.dir.attachment(id)).unwrap().set_modified(was).unwrap();
        }
        assert_eq!(prune(&b).unwrap(), 1);
        assert!(b.dir.attachment(&kept.id).exists() && !b.dir.attachment(&other.id).exists());
    }
}
