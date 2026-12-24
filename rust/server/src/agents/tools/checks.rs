//! What a skill, an MCP server and a skill source must be.

use serde_json::{Value, json};

use crate::contract::types::McpServerConfig;
use crate::error::{Error, Res, invalid};
use crate::platform::text::head;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
    pub user_invocable: bool,
}

/// Whether a frontmatter's value says yes, with or without quotes and a comment after it.
fn says_yes(raw: &str) -> bool {
    let quoted = ['"', '\''].iter().find_map(|q| raw.strip_prefix(*q)?.split_once(*q));
    let (value, rest) = quoted.unwrap_or_else(|| raw.split_once(char::is_whitespace).unwrap_or((raw, "")));
    let rest = rest.trim_start();
    (rest.is_empty() || rest.starts_with('#')) && ["true", "yes", "on", "1"].contains(&value.to_lowercase().as_str())
}

/// What a `SKILL.md` or an output style says of itself at its top.
pub fn frontmatter(text: &str) -> Option<Frontmatter> {
    let rest = text.trim_start_matches('\u{feff}').strip_prefix("---")?.trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n'))?;
    let all: Vec<&str> = rest.lines().collect();
    let lines = &all[..all.iter().position(|l| l.trim_end() == "---")?];
    let at = |key: &str| lines.iter().enumerate().find_map(|(i, l)| Some((i, l.strip_prefix(key)?.strip_prefix(':')?.trim())));
    let field = |key: &str| {
        let (i, value) = at(key)?;
        if value.starts_with(['>', '|']) {
            let block = lines[i + 1..].iter().take_while(|l| l.trim().is_empty() || l.starts_with([' ', '\t'])).map(|l| l.trim());
            return Some(block.collect::<Vec<_>>().join(if value.starts_with('>') { " " } else { "\n" }).trim().to_owned());
        }
        let unquoted = ['"', '\''].iter().find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q));
        Some(unquoted.unwrap_or(value).to_owned())
    };
    Some(Frontmatter {
        name: field("name").unwrap_or_default(),
        description: field("description").unwrap_or_default(),
        user_invocable: at("user-invocable").is_none_or(|(_, v)| says_yes(v)),
    })
}

const MAX_DESCRIPTION: usize = 1024;

fn made_of(name: &str, others: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || others.contains(c))
}

pub fn skill(content: &str) -> Res<Frontmatter> {
    let no = |why: &str| Err(invalid("content", why));
    let Some(f) = frontmatter(content) else { return no("SKILL.md must start with a frontmatter block (--- name: …, description: … ---)") };
    let named = made_of(&f.name, "-") && !f.name.chars().any(|c| c.is_ascii_uppercase()) && f.name.len() <= 64 && !f.name.starts_with('-');
    if !named {
        return no("the skill's name must be lowercase letters, numbers and hyphens (at most 64)");
    }
    if f.description.is_empty() {
        return no("the skill needs a description: Claude uses it to decide when to use the skill");
    }
    if f.description.chars().count() > MAX_DESCRIPTION {
        return no(&format!("the skill's description is too long (at most {MAX_DESCRIPTION} characters)"));
    }
    Ok(f)
}

/// Whether a name is one of the board's own server's.
pub fn is_board(name: &str) -> bool {
    crate::agents::BOARD_SERVERS[..2].contains(&name)
}
pub fn server_name(name: &str) -> Res<()> {
    if !made_of(name, "_-") || name.len() > 64 {
        return Err(invalid("name", "the server's name must be letters, numbers, - and _ (at most 64)"));
    }
    if is_board(name) { Err(invalid("name", format!("{name} is the board's own server"))) } else { Ok(()) }
}
pub fn server_config(config: Option<&Value>) -> Res<McpServerConfig> {
    let not_one = || invalid("config", "the server's config must be a JSON object");
    let no = |why: String| Err(invalid("config", why));
    let Some(Value::Object(given)) = config else { return Err(not_one()) };
    let has = |key: &str| given.get(key).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty());
    let kind = given.get("type").and_then(Value::as_str).unwrap_or(if has("url") { "http" } else { "stdio" });
    match kind {
        "stdio" if !has("command") => return no("a stdio server needs a command".into()),
        "http" | "sse" if !has("url") => return no(format!("an {kind} server needs a url")),
        "stdio" | "http" | "sse" => {}
        _ => return no("type must be stdio, http or sse".into()),
    }
    for (key, what) in [("args", "a list of strings"), ("env", "an object of strings"), ("headers", "an object of strings")] {
        let fits = match given.get(key) {
            None => true,
            Some(Value::Array(all)) => key == "args" && all.iter().all(Value::is_string),
            Some(Value::Object(all)) => key != "args" && all.values().all(Value::is_string),
            Some(_) => false,
        };
        if !fits {
            return no(format!("{key} must be {what}"));
        }
    }
    let mut whole = given.clone();
    whole.insert("type".into(), json!(kind));
    serde_json::from_value(Value::Object(whole)).map_err(|_| not_one())
}

/// Whether a name can be that of a skill that isn't the board's.
pub fn is_other_skill(name: &str) -> bool {
    name.len() <= 200 && made_of(name, "_:.-")
}
pub fn disabled_skills(saved: &[String], given: &[String]) -> Res<()> {
    match given.iter().find(|n| !is_other_skill(n) && !saved.contains(n)) {
        Some(bad) => Err(invalid("disabled_skills", format!("\"{bad}\" isn't a skill name: skill names are letters, numbers, -, _, : and ."))),
        None => Ok(()),
    }
}

pub fn url(given: &str) -> Res<String> {
    let no = |why: &str| Err(invalid("url", why));
    let url = given.trim();
    if url.is_empty() {
        return no("the repository is needed: a git URL, or owner/repo for GitHub");
    }
    if url.starts_with('-') || url.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return no("that isn't a git repository URL");
    }
    if let Some((scheme, _)) = url.split_once("://") {
        let scheme = scheme.to_lowercase();
        return if ["https", "http", "ssh", "git", "file"].contains(&scheme.as_str()) {
            Ok(url.to_owned())
        } else {
            no(&format!("{scheme}:// repositories aren't supported: use https, ssh or git"))
        };
    }
    let is_ssh = !url.contains("::") && url.split_once(':').is_some_and(|(host, path)| host.contains('@') && !host.contains('/') && !path.is_empty());
    if url.starts_with('/') || is_ssh {
        return Ok(url.to_owned());
    }
    let word = |s: &str| made_of(s, "_.-") && s != "." && s != "..";
    match url.split_once('/').filter(|(owner, repo)| word(owner) && word(repo)) {
        Some((owner, repo)) => Ok(format!("https://github.com/{owner}/{}", repo.trim_end_matches(".git"))),
        None => no("that isn't a git repository: use a URL, git@host:owner/repo, a path or owner/repo"),
    }
}
pub fn git_ref(given: Option<&str>) -> Res<Option<String>> {
    let name = given.unwrap_or_default().trim();
    if name.is_empty() {
        return Ok(None);
    }
    let fine = !name.starts_with(['-', '/']) && !name.contains("..") && name.len() <= 200 && made_of(name, "._-/+@");
    if fine { Ok(Some(name.to_owned())) } else { Err(invalid("ref", "the branch or tag has characters a git ref can't have")) }
}
pub fn subdir(given: Option<&str>) -> Res<Option<String>> {
    let parts: Vec<&str> = given.unwrap_or_default().trim().split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let path = parts.join("/");
    let fine = path.len() <= 300 && parts.iter().all(|p| *p != ".." && *p != ".git" && !p.contains(|c: char| c.is_control() || c == '\\'));
    if !fine {
        return Err(invalid("subdir", "the subfolder must be a folder in the repository, such as skills/en"));
    }
    Ok(crate::platform::text::some(&path))
}
pub fn source_name(url: &str) -> String {
    let last = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or(url);
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty() { "skills".into() } else { head(name, 80).to_owned() }
}

pub fn built_in() -> Error {
    invalid("id", "this skill is built into the board, so it can't be changed or deleted: add a skill of the same name to use your own instead")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skills_frontmatter() {
        let f = frontmatter("---\nname: \"fix\"\ndescription: >\n  One\n  two\nuser-invocable: 'yes' # it is\n---\nBody").unwrap();
        assert_eq!(f, Frontmatter { name: "fix".into(), description: "One two".into(), user_invocable: true });
        assert!(!frontmatter("---\r\nname: a\r\nuser-invocable: no\r\n---").unwrap().user_invocable);
        assert_eq!(frontmatter("--- name: a"), None);
        assert_eq!(frontmatter("---\nname: a"), None);
        assert_eq!(
            skill("---\nname: Fix\ndescription: x\n---").unwrap_err().text(),
            "the skill's name must be lowercase letters, numbers and hyphens (at most 64)"
        );
        assert!(skill("---\nname: fix\n---").unwrap_err().text().starts_with("the skill needs a description"));
    }

    #[test]
    fn servers() {
        let config = |v: Value| server_config(Some(&v));
        assert_eq!(config(json!({"url": "http://x"})).unwrap().r#type.unwrap().as_str(), "http");
        assert_eq!(config(json!({"command": " "})).unwrap_err().text(), "a stdio server needs a command");
        assert_eq!(config(json!({"type": "sse"})).unwrap_err().text(), "an sse server needs a url");
        assert_eq!(config(json!({"command": "x", "args": [1]})).unwrap_err().text(), "args must be a list of strings");
        assert_eq!(server_config(None).unwrap_err().text(), "the server's config must be a JSON object");
        assert_eq!(server_name("huntaway").unwrap_err().text(), "huntaway is the board's own server");
        assert!(server_name("my_own-1").is_ok() && server_name("a b").is_err());
    }

    #[test]
    fn sources() {
        assert_eq!(url("anthropics/skills.git").unwrap(), "https://github.com/anthropics/skills");
        assert_eq!(url(" git@host:me/x ").unwrap(), "git@host:me/x");
        for bad in ["", "-x", "a b", "ext::sh", "ftp://x/y", "a/b/c", "../x"] {
            assert!(url(bad).is_err(), "{bad}");
        }
        assert_eq!(subdir(Some("/skills//./en/")).unwrap().as_deref(), Some("skills/en"));
        assert!(subdir(Some("a/../b")).is_err() && git_ref(Some("a..b")).is_err());
        assert_eq!(source_name("git@host:me/skills.git"), "skills");
    }
}
