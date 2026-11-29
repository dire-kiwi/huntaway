//! The files a guide's editors show (apps/server/src/learning/GuideFiles.ts; HE-137, "Editors and files"): one of the
//! project's repository (`repo`, read as it is now) or of the subject's thread's own folder (`work`). Neither is ever
//! written here: what the user types is kept as their own copy in the thread's folder, under `edits/<root>/<path>`,
//! which reads in place of the file until they reset it. A path is taken only inside its root, symbolic links followed
//! first.

use std::path::{Path, PathBuf};

use huntaway_board::Fail;
use huntaway_protocol::contracts::{GUIDE_FILE_MAX, GuideFile, GuideFileRef, GuideRoot};
use huntaway_protocol::domain::learning_guide::language_of;
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::learning::SubjectRow;

use super::Learning;
use super::text::edit_path;
use crate::js;
use crate::lsp::file_uri;

/// The folders a subject's guide reads: its project's repository (None for a subject of no project), and its thread's
/// own folder (None once that is gone).
#[derive(Debug, Clone, PartialEq)]
pub struct GuideRoots {
    pub repo: Option<String>,
    pub work: Option<String>,
}

fn invalid(reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid("file", reason))
}

fn name(r: &GuideFileRef) -> String {
    format!("{}:{}", r.root.as_str(), r.path)
}

fn gone(r: &GuideFileRef) -> Fail {
    Fail::Error(RpcError::not_found("file", name(r)))
}

/// A file's path as it's taken: parts between `/`, none empty, `.` or `..`, and nothing of a `.git` (in any case).
pub fn clean_path(r: &GuideFileRef) -> Option<String> {
    if r.path.contains('\0') || r.path.contains('\\') {
        return None;
    }
    let parts: Vec<&str> = r.path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    if r.root == GuideRoot::Repo && parts.iter().any(|p| p.to_lowercase() == ".git") {
        return None;
    }
    Some(parts.join("/"))
}

fn root_name(root: GuideRoot) -> &'static str {
    match root {
        GuideRoot::Repo => "the repository",
        GuideRoot::Work => "the thread's folder",
    }
}

/// A file's text, when it's text and not too long.
fn text_of(at: &Path, r: &GuideFileRef) -> Result<String, Fail> {
    let info = std::fs::metadata(at).map_err(|_| gone(r))?;
    if !info.is_file() {
        return Err(invalid(format!("{} isn't a file", name(r))));
    }
    if info.len() > GUIDE_FILE_MAX as u64 {
        return Err(invalid(format!(
            "{} is too long for an editor ({} bytes)",
            name(r),
            info.len()
        )));
    }
    let bytes = std::fs::read(at).map_err(|_| gone(r))?;
    let content = String::from_utf8_lossy(&bytes).into_owned();
    if content.contains('\0') {
        return Err(invalid(format!("{} isn't a text file", name(r))));
    }
    Ok(content)
}

/// Where a file is, once it's known to be inside its root (symbolic links followed).
fn locate(given: &GuideRoots, r: &GuideFileRef) -> Result<(PathBuf, String), Fail> {
    let Some(clean) = clean_path(r) else {
        return Err(invalid(format!(
            "\"{}\" isn't a path inside {}",
            r.path,
            root_name(r.root)
        )));
    };
    let root = match r.root {
        GuideRoot::Repo => given.repo.as_deref(),
        GuideRoot::Work => given.work.as_deref(),
    };
    let Some(root) = root else {
        if r.root == GuideRoot::Repo {
            return Err(invalid(format!(
                "the subject isn't a part of a project, so there is no repository for {}: an editor's file is one in your folder (work:<path>)",
                name(r)
            )));
        }
        return Err(gone(r));
    };
    let at = Path::new(root).join(&clean);
    let real_root = std::fs::canonicalize(root).map_err(|_| gone(r))?;
    let real = std::fs::canonicalize(&at).map_err(|_| gone(r))?;
    if !real.starts_with(&real_root) {
        return Err(invalid(format!(
            "{} leads outside {}",
            name(r),
            root_name(r.root)
        )));
    }
    Ok((at, clean))
}

/// Where the user's copy of a file is kept; None when the thread's folder is gone.
fn copy_of(given: &GuideRoots, root: GuideRoot, clean: &str) -> Option<PathBuf> {
    given
        .work
        .as_ref()
        .map(|w| Path::new(w).join(edit_path(root.as_str(), clean)))
}

/// The file as an editor is given it, with `content` (the user's copy, or the file's own).
fn view(r: &GuideFileRef, clean: &str, at: &Path, content: String, edited: bool) -> GuideFile {
    GuideFile {
        root: r.root,
        path: clean.to_owned(),
        content,
        edited,
        language: language_of(clean).map(str::to_owned),
        uri: file_uri(&at.display().to_string()),
    }
}

impl Learning {
    /// The folders a subject's guide reads. `NotFound` for a subject whose project is gone.
    pub fn roots(&self, subject: &SubjectRow) -> Result<GuideRoots, Fail> {
        let work = subject
            .task_id
            .as_ref()
            .map(|t| self.data.documents(t).display().to_string());
        // A subject of no project has no repository: its guide's files are its thread's own.
        let Some(project) = &subject.project_id else {
            return Ok(GuideRoots { repo: None, work });
        };
        let found = self
            .db
            .read(|c| huntaway_store::rows::project::get(c, project).map_err(Fail::from))?;
        let Some(p) = found else {
            return Err(Fail::Error(RpcError::not_found("project", project)));
        };
        Ok(GuideRoots {
            repo: Some(p.repo_path),
            work,
        })
    }

    /// A file as it is on disk, the user's copy left aside: its text. What `guide_publish` checks.
    pub fn original(&self, given: &GuideRoots, r: &GuideFileRef) -> Result<String, Fail> {
        let (at, _) = locate(given, r)?;
        text_of(&at, r)
    }

    /// Whether the user has their own copy of a file.
    pub fn edited(&self, given: &GuideRoots, r: &GuideFileRef) -> bool {
        clean_path(r)
            .and_then(|c| copy_of(given, r.root, &c))
            .is_some_and(|p| p.exists())
    }

    /// A file for an editor: the user's copy if there is one.
    pub fn read_file(&self, subject: &SubjectRow, r: &GuideFileRef) -> Result<GuideFile, Fail> {
        let given = self.roots(subject)?;
        let (at, clean) = locate(&given, r)?;
        let own = text_of(&at, r)?;
        let mine = copy_of(&given, r.root, &clean)
            .and_then(|c| std::fs::read(c).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        let edited = mine.is_some();
        Ok(view(r, &clean, &at, mine.unwrap_or(own), edited))
    }

    /// Keeps `content` as the user's copy of a file (none, when it's the file as it is).
    pub fn save_file_copy(
        &self,
        subject: &SubjectRow,
        r: &GuideFileRef,
        content: &str,
    ) -> Result<GuideFile, Fail> {
        let given = self.roots(subject)?;
        let (at, clean) = locate(&given, r)?;
        let own = text_of(&at, r)?;
        let Some(copy) = copy_of(&given, r.root, &clean) else {
            return Err(invalid(
                "the subject's thread is gone, so there is nowhere to keep your copy",
            ));
        };
        let length = js::len(content);
        if length > GUIDE_FILE_MAX as usize {
            return Err(invalid(format!(
                "that's too long to keep ({length} characters)"
            )));
        }
        let failed = |e: std::io::Error| invalid(format!("your copy couldn't be kept: {e}"));
        // The file as it is needs no copy.
        if content == own {
            match std::fs::remove_file(&copy) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(failed(e)),
            }
            return Ok(view(r, &clean, &at, own, false));
        }
        if let Some(dir) = copy.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        std::fs::write(&copy, content).map_err(failed)?;
        Ok(view(r, &clean, &at, content.to_owned(), true))
    }

    /// Drops the user's copy of a file.
    pub fn reset_file_copy(
        &self,
        subject: &SubjectRow,
        r: &GuideFileRef,
    ) -> Result<GuideFile, Fail> {
        let given = self.roots(subject)?;
        let (at, clean) = locate(&given, r)?;
        if let Some(copy) = copy_of(&given, r.root, &clean) {
            match std::fs::remove_file(&copy) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(invalid(format!("your copy couldn't be dropped: {e}"))),
            }
        }
        let own = text_of(&at, r)?;
        Ok(view(r, &clean, &at, own, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(root: GuideRoot, path: &str) -> GuideFileRef {
        GuideFileRef {
            root,
            path: path.into(),
        }
    }

    #[test]
    fn a_path_only_inside_its_root() {
        assert_eq!(
            clean_path(&r(GuideRoot::Repo, "src/a.ts")).as_deref(),
            Some("src/a.ts")
        );
        for bad in [
            "../x",
            "a//b",
            "./a",
            "a\\b",
            "/etc/passwd",
            ".git/config",
            "sub/.GIT/x",
        ] {
            assert_eq!(clean_path(&r(GuideRoot::Repo, bad)), None, "{bad}");
        }
        // Only the repository's `.git` is kept out.
        assert!(clean_path(&r(GuideRoot::Work, ".git/x")).is_some());
    }

    #[test]
    fn nothing_outside_a_root_by_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(dir.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), repo.join("link")).unwrap();
        std::fs::write(repo.join("a.ts"), "a\n").unwrap();
        let roots = GuideRoots {
            repo: Some(repo.display().to_string()),
            work: None,
        };
        assert!(locate(&roots, &r(GuideRoot::Repo, "a.ts")).is_ok());
        match locate(&roots, &r(GuideRoot::Repo, "link")) {
            Err(Fail::Error(RpcError::Invalid { reason, .. })) => {
                assert_eq!(reason, "repo:link leads outside the repository")
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            locate(&roots, &r(GuideRoot::Repo, "nope")),
            Err(Fail::Error(RpcError::NotFound { .. }))
        ));
        std::fs::write(repo.join("bin"), b"a\0b").unwrap();
        match text_of(&repo.join("bin"), &r(GuideRoot::Repo, "bin")) {
            Err(Fail::Error(RpcError::Invalid { reason, .. })) => {
                assert_eq!(reason, "repo:bin isn't a text file")
            }
            other => panic!("{other:?}"),
        }
    }
}
