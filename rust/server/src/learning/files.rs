//! The files that a guide's editors show: the project's repository's, or the thread's own. What the user types into one
//! is kept as their own copy, in the thread's folder; the file itself isn't changed.

use std::path::{Component, Path};

use rusqlite::Connection;

use super::pages::{file_ref, language};
use crate::app::Inner;
use crate::contract::types::{GuideFile, GuideFileRef, GuideRoot, LearningSubject};
use crate::error::{Error, Res, invalid, not_found};
use crate::platform::row::Rows;

const MAX: usize = 1_000_000;

/// Where a subject's files are: its project's repository, and its thread's folder.
#[derive(Clone, Debug)]
pub struct Roots {
    pub repo: Option<String>,
    pub work: Option<String>,
}
pub fn roots(app: &Inner, c: &Connection, s: &LearningSubject) -> Res<Roots> {
    let work = s.task_id.as_ref().map(|t| app.dir.documents(t).display().to_string());
    let Some(project) = &s.project_id else { return Ok(Roots { repo: None, work }) };
    let repo = c.one::<String>("SELECT repo_path FROM projects WHERE id = ?", [project])?.ok_or_else(|| not_found("project", project))?;
    Ok(Roots { repo: Some(app.config.expand(&repo)), work })
}

fn wrong(why: impl Into<String>) -> Error {
    invalid("file", why)
}
fn is_clean(file: &GuideFileRef) -> bool {
    let is_plain = |part: &str| {
        let hidden = file.root == GuideRoot::Repo && part.eq_ignore_ascii_case(".git");
        !hidden && !part.contains(['\0', '\\']) && Path::new(part).components().eq([Component::Normal(part.as_ref())])
    };
    file.path.split('/').all(is_plain)
}
fn root_name(root: GuideRoot) -> &'static str {
    if root == GuideRoot::Repo { "the repository" } else { "the thread's folder" }
}
/// Where the user's own copy of a file is, in the thread's folder.
pub fn copy_path(file: &GuideFileRef) -> String {
    format!("edits/{}/{}", file.root, file.path)
}

struct Found {
    at: String,
    /// The file as it is.
    own: String,
    copy: Option<String>,
}
fn find(roots: &Roots, file: &GuideFileRef) -> Res<Found> {
    let named = file_ref(file);
    let gone = || not_found("file", &named);
    if !is_clean(file) {
        return Err(wrong(format!("\"{}\" isn't a path inside {}", file.path, root_name(file.root))));
    }
    let root = match file.root {
        GuideRoot::Repo => roots.repo.as_ref().ok_or_else(|| {
            wrong(format!("the subject isn't a part of a project, so there is no repository for {named}: an editor's file is one in your folder (work:<path>)"))
        })?,
        GuideRoot::Work => roots.work.as_ref().ok_or_else(gone)?,
    };
    let at = format!("{root}/{}", file.path);
    let real = |path: &str| std::fs::canonicalize(path).map_err(|_| gone());
    let inside = real(&at)?;
    if !inside.starts_with(real(root)?) {
        return Err(wrong(format!("{named} leads outside {}", root_name(file.root))));
    }
    let info = std::fs::metadata(&inside).map_err(|_| gone())?;
    if !info.is_file() {
        return Err(wrong(format!("{named} isn't a file")));
    }
    if info.len() > MAX as u64 {
        return Err(wrong(format!("{named} is too long for an editor ({} bytes)", info.len())));
    }
    let own = String::from_utf8_lossy(&std::fs::read(&inside).map_err(|_| gone())?).into_owned();
    if own.contains('\0') {
        return Err(wrong(format!("{named} isn't a text file")));
    }
    Ok(Found { at, own, copy: roots.work.as_ref().map(|w| format!("{w}/{}", copy_path(file))) })
}
fn view(file: &GuideFileRef, at: &str, content: String, edited: bool) -> GuideFile {
    GuideFile { root: file.root, path: file.path.clone(), content, edited, language: language(&file.path).map(str::to_owned), uri: uri(at) }
}
pub fn uri(path: &str) -> String {
    reqwest::Url::from_file_path(path).map_or_else(|()| format!("file://{path}"), Into::into)
}

/// The file as it is, whatever the user made of it.
pub fn original(roots: &Roots, file: &GuideFileRef) -> Res<String> {
    Ok(find(roots, file)?.own)
}
pub fn is_edited(roots: &Roots, file: &GuideFileRef) -> bool {
    is_clean(file) && roots.work.as_ref().is_some_and(|w| Path::new(&format!("{w}/{}", copy_path(file))).exists())
}
pub fn read(roots: &Roots, file: &GuideFileRef) -> Res<GuideFile> {
    let found = find(roots, file)?;
    let mine = found.copy.and_then(|c| std::fs::read_to_string(c).ok());
    let edited = mine.is_some();
    Ok(view(file, &found.at, mine.unwrap_or(found.own), edited))
}
fn drop_copy(copy: &str) -> std::io::Result<()> {
    std::fs::remove_file(copy).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}
pub fn save(roots: &Roots, file: &GuideFileRef, content: &str) -> Res<GuideFile> {
    let found = find(roots, file)?;
    let copy = found.copy.ok_or_else(|| wrong("the subject's thread is gone, so there is nowhere to keep your copy"))?;
    if content.len() > MAX {
        return Err(wrong(format!("that's too long to keep ({} characters)", content.chars().count())));
    }
    let failed = |e: std::io::Error| wrong(format!("your copy couldn't be kept: {e}"));
    if content == found.own {
        drop_copy(&copy).map_err(failed)?;
        return Ok(view(file, &found.at, found.own, false));
    }
    if let Some(dir) = Path::new(&copy).parent() {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    std::fs::write(&copy, content).map_err(failed)?;
    Ok(view(file, &found.at, content.to_owned(), true))
}
pub fn reset(roots: &Roots, file: &GuideFileRef) -> Res<GuideFile> {
    let found = find(roots, file)?;
    if let Some(copy) = &found.copy {
        drop_copy(copy).map_err(|e| wrong(format!("your copy couldn't be dropped: {e}")))?;
    }
    Ok(view(file, &found.at, found.own, false))
}
