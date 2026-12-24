//! Fetching an archive and unpacking it, with what it holds looked at first.

use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::HeaderMap;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::proc::{Proc, proc};

pub struct Fetch<'a> {
    pub url: &'a str,
    pub to: &'a Path,
    pub headers: HeaderMap,
    /// How long it may send nothing.
    pub stall: Duration,
    /// The most it may be, and what is said of more.
    pub most: Option<(u64, String)>,
    /// How big it is, when the answer doesn't say.
    pub size: Option<u64>,
}

/// Fetches it to a file, telling `on` of what has come (and of how much there is) as it does: its size and its SHA-256.
pub async fn fetch(http: &reqwest::Client, f: Fetch<'_>, on: &mut (dyn FnMut(u64, Option<u64>) + Send)) -> Result<(u64, String), String> {
    let saving = |e: std::io::Error| format!("saving the download: {e}");
    let asking = http.get(f.url).headers(f.headers).send();
    let answer = tokio::time::timeout(f.stall, asking).await.map_err(|_| "no answer")?.map_err(|e| crate::error::request(&e))?;
    if !answer.status().is_success() {
        return Err(format!("{} answered {}", f.url, answer.status()));
    }
    let total = answer.content_length().or(f.size);
    on(0, total);
    let mut to = tokio::fs::File::create(f.to).await.map_err(saving)?;
    let (mut received, mut sum, mut body) = (0, Sha256::new(), answer.bytes_stream());
    loop {
        let chunk = match tokio::time::timeout(f.stall, body.next()).await {
            Err(_) => return Err(format!("it stalled at {received} bytes")),
            Ok(Some(Err(_))) => return Err(format!("it was cut off at {received} bytes")),
            Ok(Some(Ok(chunk))) => chunk,
            Ok(None) => break,
        };
        received += chunk.len() as u64;
        if let Some((most, why)) = &f.most
            && received > *most
        {
            return Err(why.clone());
        }
        to.write_all(&chunk).await.map_err(saving)?;
        sum.update(&chunk);
        on(received, total);
    }
    to.sync_all().await.map_err(saving)?;
    if let Some(total) = total.filter(|t| *t != received) {
        return Err(format!("it was cut off at {received} of {total} bytes"));
    }
    Ok((received, hex::encode(sum.finalize())))
}

/// A name in an archive's list that would go outside the folder it is unpacked in.
pub fn unsafe_name(list: &str) -> Option<&str> {
    list.lines().find(|name| name.starts_with('/') || name.split('/').any(|part| part == ".."))
}

async fn out(p: Proc, what: &str) -> Result<String, String> {
    let done = p.limit(Duration::from_secs(300)).run().await.map_err(|e| format!("{what}: {e}"))?;
    if done.ok() { Ok(done.stdout) } else { Err(format!("{what}: {}", done.stderr.trim())) }
}
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// What a `.tar.gz` holds: its names, and each entry's line of `tar -tv`.
pub async fn tar_list(archive: &Path) -> Result<(String, String), String> {
    let list = async |flags: &str| out(proc("tar").args([flags.to_owned(), text(archive)]), "reading the archive").await;
    Ok((list("-tzf").await?, list("-tvzf").await?))
}
pub async fn untar(archive: &Path, to: &Path, strip: usize) -> Result<(), String> {
    let args = ["-xzf".to_owned(), text(archive), "-C".into(), text(to), format!("--strip-components={strip}"), "--no-same-owner".into()];
    out(proc("tar").args(args), "unpacking the archive").await.map(|_| ())
}
pub async fn unzip(archive: &Path, to: &Path) -> Result<(), String> {
    let list = out(proc("unzip").args(["-Z1".to_owned(), text(archive)]), "reading the archive (is unzip installed?)").await?;
    if let Some(name) = unsafe_name(&list) {
        return Err(format!("the archive has an unsafe path: {name}"));
    }
    out(proc("unzip").args(["-q".to_owned(), text(archive), "-d".into(), text(to)]), "unpacking the archive").await.map(|_| ())
}
