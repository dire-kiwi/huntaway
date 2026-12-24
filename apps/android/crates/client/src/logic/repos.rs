//! Where a new project comes from: a folder of a host, or a repository on GitHub
//! (apps/web/src/components/settings/{repoSource.ts,NewProjectModal.tsx}).

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Repo {
    pub full_name: String,
    pub name: String,
    pub description: Option<String>,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
    pub pushed_at: Option<String>,
}

/// The answer of `profiles.githubRepos`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Repos {
    pub account: Option<String>,
    pub repos: Vec<Repo>,
    pub error: Option<String>,
}

/// The answer of `host.listDirs`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub exists: bool,
    pub is_git: bool,
    pub entries: Vec<Dir>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Dir {
    pub name: String,
    pub path: String,
    pub is_git: bool,
    pub hidden: bool,
}

pub fn clone_path(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim().trim_end_matches('/'))
}

pub fn last_part(path: &str) -> Option<&str> {
    path.split('/').rfind(|p| !p.is_empty())
}

pub fn with_slash(path: &str) -> String {
    if path.ends_with('/') { path.to_owned() } else { format!("{path}/") }
}

/// The longest start that all of `names` have.
pub fn common_start<'a>(names: &[&'a str]) -> &'a str {
    let Some((first, rest)) = names.split_first() else { return "" };
    let same = |end: usize, name: &&str| {
        first.char_indices().zip(name.chars()).take_while(|&((i, a), b)| i < end && a == b).map(|((i, a), _)| i + a.len_utf8()).last().unwrap_or(0)
    };
    &first[..rest.iter().fold(first.len(), same)]
}

/// The repository that is named, as `OWNER/REPO` or by its address on GitHub.
pub fn named(text: &str) -> Option<String> {
    static URL: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^(?i-u:https?://(?:www\.)?github\.com/|(?:ssh://)?git@(?:ssh\.)?github\.com(?::[0-9]+)?[:/])(.*)$").ok());
    static NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^([A-Za-z0-9][A-Za-z0-9_.-]{0,99})/([A-Za-z0-9_.-]{1,100})$").ok());
    let text = text.trim();
    let of = URL.as_ref()?.captures(text).and_then(|c| c.get(1)).map(|rest| {
        let path = rest.as_str().split(['?', '#']).next().unwrap_or_default();
        path.split('/').take(2).collect::<Vec<_>>().join("/")
    });
    let of = of.as_deref().unwrap_or(text);
    let found = NAME.as_ref()?.captures(of)?;
    let (owner, name) = (&found[1], &found[2]);
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!matches!(name, "" | "." | "..")).then(|| format!("{owner}/{name}"))
}

/// What is offered for `q`: a repository it names, the listed ones that it finds, and what the host found.
pub fn offered(q: &str, listed: &[Repo], found: &[Repo]) -> Vec<Repo> {
    let q = q.trim().to_lowercase();
    let words: Vec<&str> = q.split(|c: char| c.is_whitespace() || c == '/').filter(|w| !w.is_empty()).collect();
    let mut all: Vec<Repo> = listed.iter().filter(|r| words.iter().all(|w| r.full_name.to_lowercase().contains(w))).cloned().collect();
    let has = |all: &[Repo], name: &str| all.iter().any(|r| r.full_name.eq_ignore_ascii_case(name));
    if !q.is_empty() {
        for r in found {
            if !has(&all, &r.full_name) {
                all.push(r.clone());
            }
        }
    }
    all
}

/// The repository that `q` names, unless it is one of `offered`.
pub fn written(q: &str, offered: &[Repo]) -> Option<Repo> {
    let full_name = named(q).filter(|n| !offered.iter().any(|r| r.full_name.eq_ignore_ascii_case(n)))?;
    let name = full_name.split('/').nth(1)?.to_owned();
    Some(Repo { full_name, name, ..Repo::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(full_name: &str) -> Repo {
        Repo { full_name: full_name.into(), name: full_name.split('/').nth(1).unwrap().into(), ..Repo::default() }
    }

    #[test]
    fn a_repository_is_named_or_pasted() {
        for said in [
            "a/b",
            " a/b.git ",
            "https://github.com/a/b",
            "https://www.github.com/a/b/tree/main?x#y",
            "git@github.com:a/b.git",
            "ssh://git@ssh.github.com:443/a/b",
        ] {
            assert_eq!(named(said).as_deref(), Some("a/b"), "{said}");
        }
        for said in ["a", "a/..", "a/b/c", "https://example.com/a/b", "-a/b"] {
            assert_eq!(named(said), None, "{said}");
        }
    }

    #[test]
    fn a_search_finds_among_the_listed_and_adds_what_the_host_found() {
        let listed = [repo("Sam/notes"), repo("sam/site")];
        let names = |q: &str| offered(q, &listed, &[repo("sam/NOTES"), repo("org/notes")]).into_iter().map(|r| r.full_name).collect::<Vec<_>>();
        assert_eq!(names("sam not"), ["Sam/notes", "org/notes"]);
        assert_eq!(names(""), ["Sam/notes", "sam/site"]);
        assert_eq!(written("sam/notes", &listed), None);
        assert_eq!(written("sam/new", &listed).unwrap().name, "new");
    }

    #[test]
    fn folders_have_a_start_in_common() {
        assert_eq!(common_start(&["notes", "nothing"]), "not");
        assert_eq!(common_start(&["äb", "äc"]), "ä");
        assert_eq!(common_start(&["a", "b"]), "");
        assert_eq!(common_start(&["only"]), "only");
        assert_eq!(clone_path("~/code//", "x"), "~/code/x");
        assert_eq!(last_part("/a/b/"), Some("b"));
    }
}
