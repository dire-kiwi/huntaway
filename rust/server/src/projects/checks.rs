//! What a project may be given.

use crate::contract::types::StatusScripts;
use crate::error::{Res, invalid};
use crate::platform::text::some;

/// The entries of a list of files or folders: a line each, without comments.
pub fn entries(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
}

pub fn pattern_error(line: &str) -> Option<String> {
    let pattern = line.strip_prefix('!').unwrap_or(line);
    pattern.split('/').any(|p| p == "..").then(|| format!("{pattern}: patterns are relative to the repository, without .."))
}
pub fn folder_error(line: &str) -> Option<String> {
    if line.starts_with(['/', '~']) {
        return Some(format!("{line}: folders are relative to the repository"));
    }
    let mut parts = line.split('/').filter(|c| !c.is_empty() && *c != ".").peekable();
    if parts.peek().is_none() {
        return Some(format!("{line}: name a folder inside the repository"));
    }
    parts.any(|c| c == ".." || c == ".git").then(|| format!("{line}: folders are relative to the repository, inside it, without .. or .git"))
}

pub fn file_list(field: &str, given: Option<&String>) -> Res<String> {
    let text = given.map(|t| t.trim().to_owned()).unwrap_or_default();
    if entries(&text).count() > 200 {
        return Err(invalid(field, format!("{field} can have at most 200 entries")));
    }
    let wrong = if field == "link_folders" { folder_error } else { pattern_error };
    if let Some(why) = entries(&text).find_map(wrong) {
        return Err(invalid(field, format!("{field}: {why}")));
    }
    Ok(text)
}

pub fn preview_url(given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|u| some(u)) {
        Some(url) if !(url.starts_with("http://") || url.starts_with("https://")) || !url.contains("{pr}") => {
            Err(invalid("pr_preview_url", "pr_preview_url must be null or an http(s) URL with {pr} for the pull request's number"))
        }
        url => Ok(url),
    }
}

pub fn name(given: &str) -> Res<String> {
    match some(given) {
        None => Err(invalid("name", "name can't be blank")),
        Some(name) if name.chars().count() > 100 => Err(invalid("name", "name can be at most 100 characters")),
        Some(name) => Ok(name),
    }
}
pub fn group_name(given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|n| some(n)) {
        Some(name) if name.chars().count() > 100 => Err(invalid("group_name", "group_name can be at most 100 characters")),
        name => Ok(name),
    }
}
pub fn review_rounds(given: i64) -> Res<i64> {
    if (0..=20).contains(&given) { Ok(given) } else { Err(invalid("review_rounds", "review_rounds must be a whole number from 0 to 20")) }
}

pub fn status_scripts(given: Option<&StatusScripts>) -> Res<StatusScripts> {
    let mut all = serde_json::to_value(given.cloned().unwrap_or_default())?;
    if let Some(all) = all.as_object_mut() {
        all.retain(|_, v| v.as_str().is_some_and(|s| !s.trim().is_empty()));
    }
    Ok(serde_json::from_value(all)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_folders_are_in_the_repository() {
        let folders = |t: &str| file_list("link_folders", Some(&t.to_owned())).map_err(|e| e.text());
        assert_eq!(folders(" node_modules\n# not this\n./a/b/ ").unwrap(), "node_modules\n# not this\n./a/b/");
        for bad in ["/a", "~/a", "a/../b", ".git", "./"] {
            assert!(folders(bad).is_err(), "{bad}");
        }
        assert!(file_list("copy_files", Some(&"!../x".to_owned())).is_err());
        assert_eq!(file_list("copy_files", None).unwrap(), "");
    }
}
