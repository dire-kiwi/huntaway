//! Folders on this host, for picking a project's repository from another machine (apps/server/src/settings/Folders.ts):
//! `host.listDirs`, and the `~` expansion and parent the rest of the server uses.

use std::path::Path;

use huntaway_protocol::domain::{DirEntry, DirListing};
use huntaway_protocol::errors::RpcError;

use crate::board::Fail;

/// `~` and `~/…` in `home` (`expandTilde`); anything else as given, trimmed.
pub fn expand_tilde(path: &str, home: &str) -> String {
    let p = path.trim();
    if p == "~" {
        return home.to_owned();
    }
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => p.to_owned(),
    }
}

/// A path's parent as Rust's `Path::parent` gives it (`parentOf`): None for `/` or an empty path, "" for a bare name.
pub fn parent_of(path: &str) -> Option<String> {
    let trimmed = if path.len() > 1 {
        path.trim_end_matches('/')
    } else {
        path
    };
    if trimmed == "/" || trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        None => Some(String::new()),
        Some(0) => Some("/".into()),
        Some(at) => {
            let p = trimmed[..at].trim_end_matches('/');
            Some(if p.is_empty() { "/".into() } else { p.into() })
        }
    }
}

/// How the TS server's file system names an error (`PlatformError`'s tags, from the errno).
fn error_tag(e: &std::io::Error) -> &'static str {
    match e.raw_os_error() {
        Some(libc_errno) => match libc_errno {
            2 => "NotFound",
            1 | 13 => "PermissionDenied",
            17 => "AlreadyExists",
            20 | 21 | 40 => "BadResource",
            16 => "Busy",
            _ => "Unknown",
        },
        None => "Unknown",
    }
}

fn exists(p: &Path) -> bool {
    p.exists()
}

/// `host.listDirs` (`Folders.list`): a folder's subfolders, hidden ones flagged, sorted by name whatever its case.
/// Absent or blank is the home folder. A missing absolute folder is listed as empty; one that can't be read is
/// `Invalid("path")`.
pub fn list(given: Option<&str>, home: &str) -> Result<DirListing, Fail> {
    let path = match given {
        Some(g) if !g.trim().is_empty() => expand_tilde(g, home),
        _ => home.to_owned(),
    };
    let dir = Path::new(&path);
    if path.starts_with('/') && !exists(dir) {
        return Ok(DirListing {
            parent: parent_of(&path),
            path,
            exists: false,
            is_git: false,
            entries: vec![],
        });
    }
    let read = std::fs::read_dir(dir).map_err(|e| {
        Fail::Error(RpcError::invalid(
            "path",
            format!(
                "{path}: {}: FileSystem.readDirectory ({path})",
                error_tag(&e)
            ),
        ))
    })?;
    let mut entries = vec![];
    for entry in read.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let p = format!("{}/{name}", path.trim_end_matches('/'));
        let p = if path == "/" { format!("/{name}") } else { p };
        if !Path::new(&p).is_dir() {
            continue;
        }
        entries.push(DirEntry {
            is_git: exists(&Path::new(&p).join(".git")),
            hidden: name.starts_with('.'),
            path: p,
            name,
        });
    }
    // By name in lower case, as JavaScript compares strings: UTF-16 code units.
    entries.sort_by(|a, b| {
        let key = |e: &DirEntry| e.name.to_lowercase().encode_utf16().collect::<Vec<u16>>();
        key(a).cmp(&key(b))
    });
    Ok(DirListing {
        parent: parent_of(&path),
        exists: true,
        is_git: exists(&dir.join(".git")),
        path,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Folders.test.ts.
    #[test]
    fn lists_subfolders_sorted_whatever_their_case_hidden_ones_and_repositories_flagged() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_owned();
        for sub in ["b", "A", ".hidden", "repo/.git"] {
            std::fs::create_dir_all(format!("{dir}/{sub}")).unwrap();
        }
        std::fs::write(format!("{dir}/file.txt"), "x").unwrap();
        let listing = list(Some(&dir), "/home/me").unwrap();
        let got: Vec<(&str, bool, bool)> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_git, e.hidden))
            .collect();
        assert_eq!(
            got,
            [
                (".hidden", false, true),
                ("A", false, false),
                ("b", false, false),
                ("repo", true, false)
            ]
        );
        assert_eq!(
            (
                listing.path.as_str(),
                listing.exists,
                listing.is_git,
                listing.parent
            ),
            (dir.as_str(), true, false, parent_of(&dir))
        );
        assert_eq!(listing.entries[3].path, format!("{dir}/repo"));
    }

    #[test]
    fn lists_a_missing_absolute_folder_as_empty_home_for_none_and_refuses_a_missing_relative_one() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().to_str().unwrap();
        let missing = list(Some("/nowhere/at/all"), home).unwrap();
        assert_eq!(
            missing,
            DirListing {
                path: "/nowhere/at/all".into(),
                parent: Some("/nowhere/at".into()),
                exists: false,
                is_git: false,
                entries: vec![]
            }
        );
        assert_eq!(list(None, home).unwrap().path, home);
        assert_eq!(list(Some("  "), home).unwrap().path, home);
        assert_eq!(list(Some("~"), home).unwrap().path, home);
        match list(Some("no/such/folder"), home) {
            Err(Fail::Error(RpcError::Invalid { field, reason })) => {
                assert_eq!(field, "path");
                assert_eq!(
                    reason,
                    "no/such/folder: NotFound: FileSystem.readDirectory (no/such/folder)"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn expands_tilde_and_finds_parents_as_rusts_path_parent() {
        assert_eq!(expand_tilde(" ~/src ", "/home/me"), "/home/me/src");
        assert_eq!(expand_tilde("~work", "/home/me"), "~work");
        let parents: Vec<Option<String>> = ["/", "", "/a", "/a/b/", "a"]
            .iter()
            .map(|p| parent_of(p))
            .collect();
        assert_eq!(
            parents,
            [
                None,
                None,
                Some("/".into()),
                Some("/a".into()),
                Some(String::new())
            ]
        );
    }
}
