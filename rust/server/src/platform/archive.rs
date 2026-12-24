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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    TarGz,
    Zip,
}
/// A version of something that is fetched, checked, and kept in a folder of its own.
pub struct Wanted<'a> {
    pub version: &'a str,
    pub url: &'a str,
    pub bytes: u64,
    pub sha256: &'a str,
    pub kind: Kind,
    /// A file it must have.
    pub program: &'a str,
    pub too_big: String,
}

/// Installs it as `root/<version>`, in place of the versions there were. Tells `on` what it does and what has come.
pub async fn install(http: &reqwest::Client, root: &Path, w: &Wanted<'_>, on: &mut (dyn FnMut(&'static str, u64) + Send)) -> Result<(), String> {
    let work = root.join(format!(".install-{}-{}", w.version, super::text::uuid()));
    std::fs::create_dir_all(&work).map_err(|e| format!("making the install's folder: {e}"))?;
    let done = unpacked(http, root, &work, w, on).await;
    let _ = std::fs::remove_dir_all(&work);
    done?;
    let others = std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name != w.version && !name.starts_with('.')
    });
    others.for_each(|e| drop(std::fs::remove_dir_all(e.path())));
    Ok(())
}
async fn unpacked(http: &reqwest::Client, root: &Path, work: &Path, w: &Wanted<'_>, on: &mut (dyn FnMut(&'static str, u64) + Send)) -> Result<(), String> {
    let (archive, files) = (work.join("archive"), work.join("files"));
    on("downloading", 0);
    let f = Fetch {
        url: w.url,
        to: &archive,
        headers: HeaderMap::new(),
        stall: Duration::from_secs(60),
        most: Some((w.bytes, w.too_big.clone())),
        size: Some(w.bytes),
    };
    let fetched = fetch(http, f, &mut |received, _| on("downloading", received)).await;
    let (received, sum) = fetched.map_err(|e| format!("downloading {}: {e}", w.url))?;
    on("verifying", received);
    if received != w.bytes {
        return Err(format!("downloaded {received} bytes, not {}", w.bytes));
    }
    if sum != w.sha256 {
        return Err(format!("the download's SHA-256 is {sum}, not {}", w.sha256));
    }
    on("unpacking", received);
    std::fs::create_dir_all(&files).map_err(|e| format!("unpacking the archive: {e}"))?;
    match w.kind {
        Kind::Zip => unzip(&archive, &files).await?,
        Kind::TarGz => {
            if let Some(name) = unsafe_name(&tar_list(&archive).await?.0) {
                return Err(format!("the archive has an unsafe path: {name}"));
            }
            untar(&archive, &files, 0).await?;
        }
    }
    if !files.join(w.program).is_file() {
        return Err(format!("the archive has no {}", w.program));
    }
    let to = root.join(w.version);
    if to.exists() {
        std::fs::remove_dir_all(&to).map_err(|e| format!("removing the old copy: {e}"))?;
    }
    std::fs::rename(&files, &to).map_err(|e| format!("putting the install in place: {e}"))
}
