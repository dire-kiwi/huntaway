//! The host's folders, for choosing one (`host.listDirs`).

use std::path::Path;

use crate::contract::types::{DirEntry, DirListing};
use crate::error::{Res, invalid};
use crate::platform::config::expand;
use crate::platform::text::some;

pub fn parent_of(path: &str) -> Option<String> {
    let trimmed = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    if trimmed.is_empty() || trimmed == "/" {
        return None;
    }
    Some(match trimmed.rfind('/') {
        None => String::new(),
        Some(at) => some(trimmed[..at].trim_end_matches('/')).unwrap_or_else(|| "/".into()),
    })
}

pub fn list(home: &str, given: Option<&str>) -> Res<DirListing> {
    let path = given.and_then(some).map_or_else(|| home.to_owned(), |p| expand(&p, home));
    let parent = parent_of(&path);
    let here = Path::new(&path);
    if here.is_absolute() && !here.exists() {
        return Ok(DirListing { path, parent, exists: false, is_git: false, entries: vec![] });
    }
    let names = std::fs::read_dir(here).map_err(|e| invalid("path", format!("{path}: {e}")))?;
    let mut entries: Vec<DirEntry> = names
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            DirEntry { path: e.path().to_string_lossy().into_owned(), is_git: e.path().join(".git").exists(), hidden: name.starts_with('.'), name }
        })
        .collect();
    entries.sort_by_key(|e| e.name.to_lowercase());
    Ok(DirListing { parent, exists: true, is_git: here.join(".git").exists(), entries, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_what_is_above_them() {
        assert_eq!(parent_of("/a/b/"), Some("/a".into()));
        assert_eq!(parent_of("/a"), Some("/".into()));
        assert_eq!(parent_of("/"), None);
        let dir = std::env::temp_dir().join(crate::platform::text::uuid());
        for name in ["b", "A/.git", ".c"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("file"), "").unwrap();
        let found = list("/", dir.to_str()).unwrap();
        assert_eq!(
            found.entries.iter().map(|e| (e.name.as_str(), e.is_git, e.hidden)).collect::<Vec<_>>(),
            [(".c", false, true), ("A", true, false), ("b", false, false)]
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!list("/", dir.to_str()).unwrap().exists);
    }
}
