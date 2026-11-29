//! The checks of a profile's (and a project's) fields (apps/server/src/profiles/checks.ts), as plain functions: what is
//! stored for what was given, or why it is refused. A blank text is the default (None) throughout. Projects use them
//! too (`check_github_account`, `reviewers_value`, `default_clone_dir`, `path_starts_with`).

use huntaway_protocol::domain::{ConflictReason, Reviewer};
use huntaway_protocol::errors::RpcError;

use crate::board::Fail;
use crate::settings::folders::expand_tilde;

pub fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

pub fn conflict(reason: ConflictReason, detail: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason,
        detail: detail.into(),
    })
}

/// Trimmed, or None when blank.
pub fn blank(v: Option<&str>) -> Option<String> {
    let t = v.map(str::trim).unwrap_or("");
    (!t.is_empty()).then(|| t.to_owned())
}

/// An optional nullable patch field (`Option<Option<String>>`) as text: None when absent or null.
pub fn given(v: &Option<Option<String>>) -> Option<&str> {
    v.as_ref().and_then(|v| v.as_deref())
}

/// The most reviewers (or summarizers) a project or profile can have (the old `review.MAX_REVIEWERS`).
pub const MAX_REVIEWERS: usize = 6;
/// The most skills one can be asked to use, and the longest prompt it can have.
pub const MAX_SKILLS: usize = 20;
pub const MAX_PROMPT: usize = 20_000;

fn is_default(r: &Reviewer) -> bool {
    r.claude_config_id.is_none()
        && r.model.is_none()
        && r.effort.is_none()
        && r.name.is_none()
        && r.skills.as_ref().is_none_or(|s| s.is_empty())
        && r.prompt.is_none()
}

/// What reviewers are checked against.
pub struct ReviewerCheck<'a> {
    /// Those already saved: a config deleted since may still be named (its reviews fall back to the task's config).
    pub saved: &'a [Reviewer],
    /// The configs that exist.
    pub configs: &'a [String],
    pub summarizers: bool,
}

/// Whether a character is one JavaScript's `\s` (with `u`) matches.
fn js_space(c: char) -> bool {
    crate::settings::js_space(c)
}

/// Reviewers (or summarizers, which keep their name), tidied (`checkReviewers`): blank fields as None, skills trimmed
/// of a leading `/` or `$` and without repeats, each config checked to exist unless already saved.
pub fn check_reviewers(list: &[Reviewer], o: &ReviewerCheck<'_>) -> Result<Vec<Reviewer>, Fail> {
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
            let skill = given
                .trim()
                .trim_start_matches(['/', '$'])
                .trim()
                .to_owned();
            if skill.is_empty() || skills.contains(&skill) {
                continue;
            }
            if skill.chars().any(js_space) {
                return Err(invalid(
                    what,
                    format!("\"{skill}\" isn't a skill's name: skills are named without spaces"),
                ));
            }
            skills.push(skill);
        }
        if skills.len() > MAX_SKILLS {
            let one = if o.summarizers {
                "summarizer"
            } else {
                "reviewer"
            };
            return Err(invalid(
                what,
                format!("a {one} can use at most {MAX_SKILLS} skills"),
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

/// A project's or profile's reviewers (or summarizers) as stored (`reviewersValue`): checked, and None when empty.
/// With `defaults_too` (a profile's), one reviewer with every field default is None too, which means the same.
pub fn reviewers_value(
    given: Option<&[Reviewer]>,
    o: &ReviewerCheck<'_>,
    defaults_too: bool,
) -> Result<Option<Vec<Reviewer>>, Fail> {
    let Some(given) = given else {
        return Ok(None);
    };
    let list = check_reviewers(given, o)?;
    if list.is_empty() || (defaults_too && list.len() == 1 && is_default(&list[0])) {
        return Ok(None);
    }
    Ok(Some(list))
}

fn login_ok(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && !login.starts_with('-')
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn host_ok(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && !host.starts_with('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b':' || b == b'-')
}

/// A GitHub account as `LOGIN` or `HOST/LOGIN` (the old `Account.parse`), or None when it is not one.
pub fn parse_github_account(s: &str) -> Option<String> {
    let t = s.trim();
    let (host, login) = match t.find('/') {
        Some(at) => (&t[..at], &t[at + 1..]),
        None => ("github.com", t),
    };
    if !login_ok(login) || !host_ok(host) {
        return None;
    }
    let lower = host.to_ascii_lowercase();
    Some(if lower == "github.com" {
        login.to_owned()
    } else {
        format!("{lower}/{login}")
    })
}

/// A profile's or project's GitHub account as stored: None (or blank) for gh's active account.
pub fn check_github_account(v: Option<&str>) -> Result<Option<String>, Fail> {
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

/// A profile's clone folder as stored: None (or blank) for `~/<name>`, else absolute or under `~/`.
pub fn check_clone_dir(v: Option<&str>, home: &str) -> Result<Option<String>, Fail> {
    let Some(dir) = blank(v) else {
        return Ok(None);
    };
    if !expand_tilde(&dir, home).starts_with('/') {
        return Err(invalid(
            "clone_dir",
            "clone_dir must be an absolute path, or start with ~/",
        ));
    }
    Ok(Some(dir))
}

/// A profile's tint: None (or blank) for the stock theme, else `#rrggbb`, kept in lower case.
pub fn check_tint(v: Option<&str>) -> Result<Option<String>, Fail> {
    let Some(tint) = blank(v) else {
        return Ok(None);
    };
    let ok = tint.len() == 7
        && tint.starts_with('#')
        && tint[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(invalid(
            "tint",
            "tint must be null or a colour like #7c7cf8",
        ));
    }
    Ok(Some(tint.to_lowercase()))
}

/// JavaScript's `<` on strings: by UTF-16 code units.
pub fn js_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Profile names whose agents may use a profile's board, tidied (`checkAgentAccess`): trimmed, without its own,
/// sorted, `*` alone.
pub fn check_agent_access(own_name: &str, given: &[String]) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for n in given {
        let n = n.trim();
        if !n.is_empty() && n != own_name && !names.iter().any(|x| x == n) {
            names.push(n.to_owned());
        }
    }
    names.sort_by(|a, b| js_order(a, b));
    if names.iter().any(|n| n == "*") {
        vec!["*".to_owned()]
    } else {
        names
    }
}

/// A profile's name, trimmed (`checkProfileName`): required, and not another profile's in any case, as other profiles
/// grant access by name. `own` is the profile it is for, if it exists; `profiles` are (id, name).
pub fn check_profile_name(
    given: &str,
    own: Option<&str>,
    profiles: &[(String, String)],
) -> Result<String, Fail> {
    let name = given.trim();
    if name.is_empty() {
        return Err(invalid("name", "name is required"));
    }
    if let Some((_, other)) = profiles.iter().find(|(id, n)| {
        Some(id.as_str()) != own && n.to_ascii_lowercase() == name.to_ascii_lowercase()
    }) {
        return Err(conflict(
            ConflictReason::DuplicateName,
            format!("there's a profile named {other} already"),
        ));
    }
    Ok(name.to_owned())
}

/// Config ids that exist, without repeats, in the order given.
pub fn check_config_ids(ids: &[String], configs: &[String]) -> Result<Vec<String>, Fail> {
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

/// The config a profile picks for its assistant (or its pens' threads): None (or blank) for its default, else one of
/// `ids`.
pub fn check_thread_config(
    field: &str,
    v: Option<&str>,
    ids: &[String],
) -> Result<Option<String>, Fail> {
    let Some(id) = blank(v) else {
        return Ok(None);
    };
    if !ids.contains(&id) {
        return Err(invalid(
            field,
            format!("{field} must be one of the profile's agent configs, or null for its default"),
        ));
    }
    Ok(Some(id))
}

/// Refuses with `Conflict("agent_running")` and `detail` while `running` agents run.
pub fn refuse_while_running(running: i64, detail: impl FnOnce(i64) -> String) -> Result<(), Fail> {
    if running > 0 {
        return Err(conflict(ConflictReason::AgentRunning, detail(running)));
    }
    Ok(())
}

/// The clone folder of a profile that has not picked one: `~/<name>` (the UI has the same).
pub fn default_clone_dir(name: &str) -> String {
    let n = name.trim().replace('/', "-");
    if n.is_empty() || n == "." || n == ".." {
        "~".into()
    } else {
        format!("~/{n}")
    }
}

fn parts(p: &str) -> Vec<&str> {
    p.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect()
}

/// Whether `path` is `root` or inside it, component by component.
pub fn path_starts_with(path: &str, root: &str) -> bool {
    let a = parts(path);
    let b = parts(root);
    path.starts_with('/') == root.starts_with('/')
        && b.len() <= a.len()
        && b.iter().zip(&a).all(|(x, y)| x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Profiles.test.ts: profiles clone into a folder named after them by default.
    #[test]
    fn profiles_clone_into_a_folder_named_after_them_by_default() {
        assert_eq!(default_clone_dir("personal"), "~/personal");
        assert_eq!(default_clone_dir(" a/b "), "~/a-b");
        for name in ["", " ", ".", ".."] {
            assert_eq!(default_clone_dir(name), "~");
        }
    }

    // Profiles.test.ts: checks GitHub accounts and tidies agent access.
    #[test]
    fn checks_github_accounts_and_tidies_agent_access() {
        assert_eq!(
            parse_github_account(" octocat ").as_deref(),
            Some("octocat")
        );
        assert_eq!(
            parse_github_account("ghe.example.com/me").as_deref(),
            Some("ghe.example.com/me")
        );
        assert_eq!(parse_github_account("GitHub.com/me").as_deref(), Some("me"));
        assert_eq!(parse_github_account("--user=x"), None);
        let given = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            check_agent_access(
                "work",
                &given(&[" personal ", "work", "", "lab", "personal"])
            ),
            ["lab", "personal"]
        );
        assert_eq!(check_agent_access("work", &given(&["lab", "*"])), ["*"]);
    }

    #[test]
    fn paths_start_with_a_root_component_by_component() {
        assert!(path_starts_with("/a/b/c", "/a/b"));
        assert!(path_starts_with("/a/./b/", "/a/b"));
        assert!(!path_starts_with("/a/bc", "/a/b"));
        assert!(!path_starts_with("a/b", "/a"));
    }
}
