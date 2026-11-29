//! The checks of a project's fields that need nothing but the value (apps/server/src/projects/checks.ts), and those of
//! apps/server/src/profiles/checks.ts the projects area uses (`blank`, reviewers, the GitHub account, config ids,
//! `refuseWhileRunning`, `pathStartsWith`). **The profile checks move to `huntaway-board::profiles`** when that area is
//! ported (another agent writes it); they are here, `pub(crate)`, so projects can be written first.

use std::collections::HashSet;

use huntaway_protocol::contracts::{ConflictReason, Reviewer, Status};
use huntaway_protocol::errors::RpcError;
use serde_json::{Map, Value};

fn invalid(field: &str, reason: impl Into<String>) -> RpcError {
    RpcError::invalid(field, reason)
}

/// JavaScript's whitespace, as `String.prototype.trim` takes it.
pub(crate) fn is_js_ws(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// `s.trim()`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_js_ws)
}

/// Trimmed, or None when blank (profiles/checks.ts `blank`).
pub(crate) fn blank(v: Option<&str>) -> Option<String> {
    let t = trim(v.unwrap_or(""));
    (!t.is_empty()).then(|| t.to_owned())
}

/// The entries of a `copy_files` or `link_folders` text: trimmed lines, without blanks and `#` comments.
pub fn entries(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// Why a `copy_files` pattern cannot be used: it must not climb out with `..`.
fn pattern_error(p: &str) -> Option<String> {
    let q = p.strip_prefix('!').unwrap_or(p);
    q.split('/')
        .any(|c| c == "..")
        .then(|| format!("{q}: patterns are relative to the repository, without .."))
}

/// Why a `link_folders` entry is not a folder inside the repository.
fn link_error(p: &str) -> Option<String> {
    let path = p.trim_end_matches('/');
    if path.starts_with('/') || p.starts_with('~') {
        return Some(format!("{p}: folders are relative to the repository"));
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if parts.iter().any(|c| *c == ".." || *c == ".git") {
        return Some(format!(
            "{p}: folders are relative to the repository, inside it, without .. or .git"
        ));
    }
    if parts.is_empty() {
        return Some(format!("{p}: name a folder inside the repository"));
    }
    None
}

/// A `copy_files` or `link_folders` value as stored: trimmed, at most 200 entries, each usable. None is none.
pub fn check_file_list(field: &str, v: Option<&str>) -> Result<String, RpcError> {
    let text = trim(v.unwrap_or(""));
    let lines = entries(text);
    if lines.len() > 200 {
        return Err(invalid(
            field,
            format!("{field} can have at most 200 entries"),
        ));
    }
    for l in lines {
        let e = if field == "link_folders" {
            link_error(l)
        } else {
            pattern_error(l)
        };
        if let Some(e) = e {
            return Err(invalid(field, format!("{field}: {e}")));
        }
    }
    Ok(text.to_owned())
}

/// A pull request preview template: None (or blank) for none, else an http(s) URL with `{pr}` in it.
pub fn check_preview_url(v: Option<&str>) -> Result<Option<String>, RpcError> {
    let url = trim(v.unwrap_or(""));
    if url.is_empty() {
        return Ok(None);
    }
    if !((url.starts_with("http://") || url.starts_with("https://")) && url.contains("{pr}")) {
        return Err(invalid(
            "pr_preview_url",
            "pr_preview_url must be null or an http(s) URL with {pr} for the pull request's number",
        ));
    }
    Ok(Some(url.to_owned()))
}

/// A project's name: trimmed, required, at most 100 characters.
pub fn check_name(v: &str) -> Result<String, RpcError> {
    let name = trim(v);
    if name.is_empty() {
        return Err(invalid("name", "name can't be blank"));
    }
    if name.chars().count() > 100 {
        return Err(invalid("name", "name can be at most 100 characters"));
    }
    Ok(name.to_owned())
}

/// A sidebar group: trimmed, at most 100 characters; None or blank takes the project out of its group.
pub fn check_group_name(v: Option<&str>) -> Result<Option<String>, RpcError> {
    let name = trim(v.unwrap_or(""));
    if name.chars().count() > 100 {
        return Err(invalid(
            "group_name",
            "group_name can be at most 100 characters",
        ));
    }
    Ok((!name.is_empty()).then(|| name.to_owned()))
}

/// Review rounds: a whole number from 0 to 20.
pub fn check_review_rounds(v: i64) -> Result<i64, RpcError> {
    if (0..=20).contains(&v) {
        Ok(v)
    } else {
        Err(invalid(
            "review_rounds",
            "review_rounds must be a whole number from 0 to 20",
        ))
    }
}

/// Scripts per status as stored: blank scripts dropped, statuses in sorted order. None is none.
pub fn tidy_status_scripts(v: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut statuses: Vec<&str> = Status::ALL.iter().map(|s| s.as_str()).collect();
    statuses.sort_unstable();
    let mut out = Map::new();
    for status in statuses {
        if let Some(Value::String(script)) = v.and_then(|m| m.get(status))
            && !trim(script).is_empty()
        {
            out.insert(status.to_owned(), Value::String(script.clone()));
        }
    }
    out
}

// ---- from profiles/checks.ts (to move to huntaway-board::profiles) ----

/// The most reviewers (or summarizers) a project or profile can have.
pub(crate) const MAX_REVIEWERS: usize = 6;
pub(crate) const MAX_SKILLS: usize = 20;
pub(crate) const MAX_PROMPT: usize = 20_000;

/// What `checkReviewers` is told besides the list.
pub(crate) struct ReviewerChecks<'a> {
    pub saved: &'a [Reviewer],
    pub configs: &'a HashSet<String>,
    pub summarizers: bool,
    pub defaults_too: bool,
}

fn is_default(r: &Reviewer) -> bool {
    r.claude_config_id.is_none()
        && r.model.is_none()
        && r.effort.is_none()
        && r.name.is_none()
        && r.skills.as_ref().is_none_or(Vec::is_empty)
        && r.prompt.is_none()
}

/// Reviewers (or summarizers), tidied: blank fields as None, skills trimmed of a leading `/` or `$` and without
/// repeats, each config checked to exist, except one already `saved`.
pub(crate) fn check_reviewers(
    list: &[Reviewer],
    o: &ReviewerChecks<'_>,
) -> Result<Vec<Reviewer>, RpcError> {
    let what = if o.summarizers {
        "summarizers"
    } else {
        "reviewers"
    };
    if list.len() > MAX_REVIEWERS {
        return Err(invalid(
            what,
            format!("there can be at most {MAX_REVIEWERS} {what}"),
        ));
    }
    let mut out = vec![];
    for r in list {
        let prompt = blank(r.prompt.as_deref());
        if prompt
            .as_ref()
            .is_some_and(|p| p.chars().count() > MAX_PROMPT)
        {
            return Err(invalid(
                what,
                format!("a prompt can be at most {MAX_PROMPT} characters"),
            ));
        }
        let mut skills: Vec<String> = vec![];
        for given in r.skills.iter().flatten() {
            let skill = trim(trim(given).trim_start_matches(['/', '$'])).to_owned();
            if skill.is_empty() || skills.contains(&skill) {
                continue;
            }
            if skill.chars().any(is_js_ws) {
                return Err(invalid(
                    what,
                    format!("\"{skill}\" isn't a skill's name: skills are named without spaces"),
                ));
            }
            skills.push(skill);
        }
        if skills.len() > MAX_SKILLS {
            return Err(invalid(
                what,
                format!(
                    "a {} can use at most {MAX_SKILLS} skills",
                    if o.summarizers {
                        "summarizer"
                    } else {
                        "reviewer"
                    }
                ),
            ));
        }
        let id = blank(r.claude_config_id.as_deref());
        let name = if o.summarizers {
            blank(r.name.as_deref())
        } else {
            None
        };
        if let Some(id) = &id
            && !o
                .saved
                .iter()
                .any(|s| s.claude_config_id.as_deref() == Some(id))
            && !o.configs.contains(id)
        {
            return Err(invalid(what, format!("no agent config {id}")));
        }
        out.push(Reviewer {
            claude_config_id: id,
            model: blank(r.model.as_deref()),
            effort: blank(r.effort.as_deref()),
            name,
            skills: (!skills.is_empty()).then_some(skills),
            prompt,
        });
    }
    Ok(out)
}

/// Reviewers (or summarizers) as stored: checked, and None when empty; with `defaults_too`, one reviewer with every
/// field default is None too.
pub(crate) fn reviewers_value(
    given: Option<&[Reviewer]>,
    o: &ReviewerChecks<'_>,
) -> Result<Option<Vec<Reviewer>>, RpcError> {
    let Some(given) = given else {
        return Ok(None);
    };
    let list = check_reviewers(given, o)?;
    if list.is_empty() || (o.defaults_too && list.len() == 1 && is_default(&list[0])) {
        return Ok(None);
    }
    Ok(Some(list))
}

/// A GitHub account as `LOGIN` or `HOST/LOGIN`, or None when it is not one.
pub(crate) fn parse_github_account(s: &str) -> Option<String> {
    let t = trim(s);
    let (host, login) = match t.find('/') {
        Some(at) => (&t[..at], &t[at + 1..]),
        None => ("github.com", t),
    };
    let login_ok = !login.is_empty()
        && login.len() <= 100
        && !login.starts_with('-')
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let host_ok = !host.is_empty()
        && !host.starts_with('-')
        && !host.starts_with('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == ':' || c == '-');
    if !login_ok || !host_ok {
        return None;
    }
    let lower = host.to_ascii_lowercase();
    Some(if lower == "github.com" {
        login.to_owned()
    } else {
        format!("{lower}/{login}")
    })
}

/// A GitHub account as stored: None (or blank) for gh's active account.
pub(crate) fn check_github_account(v: Option<&str>) -> Result<Option<String>, RpcError> {
    let Some(account) = blank(v) else {
        return Ok(None);
    };
    if parse_github_account(&account).is_none() {
        return Err(invalid(
            "github_account",
            "github_account must be a GitHub login, or HOST/LOGIN for another GitHub host",
        ));
    }
    Ok(Some(account))
}

/// Config ids that exist, without repeats, in the order given.
pub(crate) fn check_config_ids(
    ids: &[String],
    configs: &HashSet<String>,
) -> Result<Vec<String>, RpcError> {
    let mut out: Vec<String> = vec![];
    for id in ids {
        if !configs.contains(id) {
            return Err(invalid(
                "claude_config_ids",
                format!("no agent config {id}"),
            ));
        }
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    Ok(out)
}

/// `Conflict("agent_running", detail(n))` while `running` agents run.
pub(crate) fn refuse_while_running(
    running: i64,
    detail: impl Fn(i64) -> String,
) -> Result<(), RpcError> {
    if running > 0 {
        Err(RpcError::Conflict {
            reason: ConflictReason::AgentRunning,
            detail: detail(running),
        })
    } else {
        Ok(())
    }
}

fn parts(p: &str) -> Vec<&str> {
    p.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect()
}

/// Whether `path` is `root` or inside it, component by component.
pub(crate) fn path_starts_with(path: &str, root: &str) -> bool {
    let a = parts(path);
    let b = parts(root);
    path.starts_with('/') == root.starts_with('/')
        && b.len() <= a.len()
        && b.iter().zip(&a).all(|(x, y)| x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_lists() {
        assert_eq!(
            check_file_list("copy_files", Some(" .env\n# note\n!secret \n")).unwrap(),
            ".env\n# note\n!secret"
        );
        for (field, bad) in [
            ("copy_files", "../up"),
            ("link_folders", "/abs"),
            ("link_folders", "~/x"),
            ("link_folders", "a/.git"),
            ("link_folders", "./"),
        ] {
            assert!(check_file_list(field, Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(check_file_list("link_folders", None).unwrap(), "");
    }

    #[test]
    fn previews_names_groups_rounds() {
        assert!(check_preview_url(Some("https://x.example")).is_err());
        assert_eq!(
            check_preview_url(Some(" https://pr-{pr}.example ")).unwrap(),
            Some("https://pr-{pr}.example".into())
        );
        assert_eq!(check_preview_url(Some("")).unwrap(), None);
        assert_eq!(
            check_name("  "),
            Err(invalid("name", "name can't be blank"))
        );
        assert_eq!(
            check_group_name(Some("  Work  ")).unwrap(),
            Some("Work".into())
        );
        assert_eq!(check_group_name(Some(" ")).unwrap(), None);
        assert!(check_group_name(Some(&"x".repeat(101))).is_err());
        assert!(check_review_rounds(21).is_err());
        assert_eq!(check_review_rounds(0).unwrap(), 0);
    }

    #[test]
    fn status_scripts_are_tidied() {
        let given: Map<String, Value> =
            serde_json::from_str(r#"{"todo":"  ","done":"make clean","in_review":"x"}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&tidy_status_scripts(Some(&given))).unwrap(),
            r#"{"done":"make clean","in_review":"x"}"#
        );
        assert!(tidy_status_scripts(None).is_empty());
    }

    #[test]
    fn github_accounts() {
        assert_eq!(parse_github_account("me"), Some("me".into()));
        assert_eq!(
            parse_github_account("GHE.example/me"),
            Some("ghe.example/me".into())
        );
        assert_eq!(parse_github_account("-me"), None);
        assert!(check_github_account(Some("two words")).is_err());
        assert_eq!(check_github_account(Some(" ")).unwrap(), None);
    }

    #[test]
    fn paths_start_with() {
        assert!(path_starts_with("/a/b/c", "/a/b"));
        assert!(path_starts_with("/a/b", "/a/b/"));
        assert!(!path_starts_with("/a/bc", "/a/b"));
        assert!(!path_starts_with("a/b", "/a"));
    }
}
