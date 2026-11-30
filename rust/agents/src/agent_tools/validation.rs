//! Checking what the settings give (`agentTools/validation.ts`): a skill's `SKILL.md`, a server's name and config, a
//! skill named to turn off, what to clone. Plain functions: a failure is a [`ToolInvalid`] with the TypeScript's
//! message.

use huntaway_protocol::contracts::McpServerConfig;
use serde_json::{Map, Value};

use crate::claude::access::{BOARD_SERVER, LEGACY_BOARD_SERVER};
use crate::json::{is_js_space, js_trim, js_trim_end, js_trim_start};

/// What the settings gave is wrong: `reason` is shown beside `field`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInvalid {
    pub field: String,
    pub reason: String,
}

impl std::fmt::Display for ToolInvalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

pub fn invalid<A>(field: &str, reason: impl Into<String>) -> Result<A, ToolInvalid> {
    Err(ToolInvalid {
        field: field.to_owned(),
        reason: reason.into(),
    })
}

/// A `SKILL.md`'s frontmatter, as far as the board reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
    /// `user-invocable: false` hides a skill from Claude Code's `/` commands.
    pub user_invocable: bool,
}

/// `s.length`: UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// JavaScript's `<` on strings: by UTF-16 code units.
pub fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Split on `\n`, dropping a `\r` before it, and no empty last line after a final `\n`.
fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return vec![];
    }
    let mut out: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if s.ends_with('\n') {
        out.pop();
    }
    out
}

/// Whether a frontmatter value is true as Claude Code reads it: true, yes, on or 1, in any case, maybe quoted or with
/// a comment after it.
pub fn yaml_true(raw: &str) -> bool {
    let mut value: Option<&str> = None;
    let mut rest = "";
    let mut quoted = false;
    for q in ['"', '\''] {
        if !raw.starts_with(q) {
            continue;
        }
        let Some(end) = raw[1..].find(q).map(|i| i + 1) else {
            continue;
        };
        value = Some(&raw[1..end]);
        rest = js_trim_start(&raw[end + 1..]);
        quoted = true;
        break;
    }
    if !quoted {
        let first;
        match raw.char_indices().find(|(_, c)| is_js_space(*c)) {
            Some((i, c)) => {
                first = &raw[..i];
                rest = js_trim_start(&raw[i + c.len_utf8()..]);
            }
            None => {
                first = raw;
                rest = "";
            }
        }
        value = if !first.is_empty() && !first.starts_with('#') {
            Some(first)
        } else {
            None
        };
    }
    let rest_is_comment = rest.is_empty() || rest.starts_with('#');
    match value {
        Some(v) => {
            rest_is_comment && ["true", "yes", "on", "1"].contains(&v.to_ascii_lowercase().as_str())
        }
        None => false,
    }
}

/// `name` and `description` from a `SKILL.md`'s YAML frontmatter: plain, quoted and block (`>`, `|`) scalars.
pub fn frontmatter(text: &str) -> Option<Frontmatter> {
    let content = text.trim_start_matches('\u{feff}');
    let rest = content.strip_prefix("---")?;
    let rest = rest.trim_start_matches([' ', '\t']);
    let rest = if let Some(r) = rest.strip_prefix("\r\n") {
        r
    } else {
        rest.strip_prefix('\n')?
    };
    let all = lines(rest);
    let end = all.iter().position(|l| js_trim_end(l) == "---")?;
    let ls = &all[..end];
    let prefix = |key: &str| format!("{key}:");
    let raw = |key: &str| -> Option<&str> {
        let p = prefix(key);
        ls.iter()
            .find(|l| l.starts_with(&p))
            .map(|l| js_trim(&l[p.len()..]))
    };
    let field = |key: &str| -> Option<String> {
        let p = prefix(key);
        let i = ls.iter().position(|l| l.starts_with(&p))?;
        let value = js_trim(&ls[i][p.len()..]);
        if value.starts_with('>') || value.starts_with('|') {
            let mut block: Vec<&str> = vec![];
            for l in &ls[i + 1..] {
                if !(js_trim(l).is_empty() || l.starts_with(' ') || l.starts_with('\t')) {
                    break;
                }
                block.push(js_trim(l));
            }
            let joined = block.join(if value.starts_with('>') { " " } else { "\n" });
            return Some(js_trim(&joined).to_owned());
        }
        let n = utf16_len(value);
        if n >= 2 && value.starts_with('"') && value.ends_with('"') {
            return Some(value[1..value.len() - 1].to_owned());
        }
        if n >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            return Some(value[1..value.len() - 1].to_owned());
        }
        Some(value.to_owned())
    };
    let inv = raw("user-invocable");
    Some(Frontmatter {
        name: field("name").unwrap_or_default(),
        description: field("description").unwrap_or_default(),
        user_invocable: inv.is_none_or(yaml_true),
    })
}

/// Claude Code's limit for a skill's description.
pub const MAX_DESCRIPTION: usize = 1024;

fn skill_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

/// A skill's `SKILL.md`, checked: its frontmatter.
pub fn check_skill(content: &str) -> Result<Frontmatter, ToolInvalid> {
    let Some(f) = frontmatter(content) else {
        return invalid(
            "content",
            "SKILL.md must start with a frontmatter block (--- name: …, description: … ---)",
        );
    };
    if !skill_name_ok(&f.name) {
        return invalid(
            "content",
            "the skill's name must be lowercase letters, numbers and hyphens (at most 64)",
        );
    }
    if f.description.is_empty() {
        return invalid(
            "content",
            "the skill needs a description: Claude uses it to decide when to use the skill",
        );
    }
    if f.description.chars().count() > MAX_DESCRIPTION {
        return invalid(
            "content",
            format!("the skill's description is too long (at most {MAX_DESCRIPTION} characters)"),
        );
    }
    Ok(f)
}

/// The board's own MCP server, under its name or its old one.
pub fn is_board_server(name: &str) -> bool {
    name == BOARD_SERVER || name == LEGACY_BOARD_SERVER
}

pub fn check_server_name(name: &str) -> Result<String, ToolInvalid> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !ok {
        return invalid(
            "name",
            "the server's name must be letters, numbers, - and _ (at most 64)",
        );
    }
    if is_board_server(name) {
        return invalid("name", format!("{name} is the board's own server"));
    }
    Ok(name.to_owned())
}

/// A server's `mcpServers` entry, with `type` filled in.
pub fn check_server_config(config: &Value) -> Result<McpServerConfig, ToolInvalid> {
    let Value::Object(config) = config else {
        return invalid("config", "the server's config must be a JSON object");
    };
    let has = |k: &str| matches!(config.get(k), Some(Value::String(s)) if !js_trim(s).is_empty());
    let kind = match config.get("type") {
        Some(Value::String(t)) => t.clone(),
        _ if has("url") => "http".into(),
        _ => "stdio".into(),
    };
    if kind == "stdio" && !has("command") {
        return invalid("config", "a stdio server needs a command");
    }
    if (kind == "http" || kind == "sse") && !has("url") {
        return invalid("config", format!("an {kind} server needs a url"));
    }
    if !["stdio", "http", "sse"].contains(&kind.as_str()) {
        return invalid("config", "type must be stdio, http or sse");
    }
    for (key, what) in [
        ("args", "a list of strings"),
        ("env", "an object of strings"),
        ("headers", "an object of strings"),
    ] {
        let Some(v) = config.get(key) else { continue };
        let ok = match v {
            Value::Array(a) => key == "args" && a.iter().all(Value::is_string),
            Value::Object(o) => key != "args" && o.values().all(Value::is_string),
            _ => false,
        };
        if !ok {
            return invalid("config", format!("{key} must be {what}"));
        }
    }
    let mut typed: Map<String, Value> = config.clone();
    typed.insert("type".into(), Value::String(kind));
    // Effect's `optionalKey` takes no null for the keys it names, where serde's Option would.
    let named_null = ["command", "url"]
        .iter()
        .any(|k| matches!(typed.get(*k), Some(Value::Null)));
    match serde_json::from_value::<McpServerConfig>(Value::Object(typed)) {
        Ok(c) if !named_null => Ok(c),
        _ => invalid("config", "the server's config must be a JSON object"),
    }
}

/// A skill from outside the board, as typed to turn it off. Plugin skills are `<plugin>:<skill>`.
pub fn valid_other_skill(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_:.-".contains(c))
}

/// The skills to turn off from a `disabled_skills` patch: only new bad names are refused.
pub fn check_disabled_skills(saved: &[String], v: Vec<String>) -> Result<Vec<String>, ToolInvalid> {
    if let Some(bad) = v
        .iter()
        .find(|n| !valid_other_skill(n) && !saved.contains(n))
    {
        return invalid(
            "disabled_skills",
            format!(
                "\"{bad}\" isn't a skill name: skill names are letters, numbers, -, _, : and ."
            ),
        );
    }
    Ok(v)
}

// ---- what to clone (sources) ----

fn word(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Whether `c` is JavaScript's `\p{Cc}`.
fn control(c: char) -> bool {
    c.is_control()
}

/// The repository to clone from what was typed: a URL (https, http, ssh, git or file), `git@host:owner/repo`, a local
/// path, or `owner/repo` for GitHub.
pub fn normalize_url(input: &str) -> Result<String, ToolInvalid> {
    let url = js_trim(input);
    if url.is_empty() {
        return invalid(
            "url",
            "the repository is needed: a git URL, or owner/repo for GitHub",
        );
    }
    if url.starts_with('-') || url.chars().any(|c| is_js_space(c) || control(c)) {
        return invalid("url", "that isn't a git repository URL");
    }
    if let Some(sep) = url.find("://") {
        let scheme = url[..sep].to_lowercase();
        if ["https", "http", "ssh", "git", "file"].contains(&scheme.as_str()) {
            return Ok(url.to_owned());
        }
        return invalid(
            "url",
            format!("{scheme}:// repositories aren't supported: use https, ssh or git"),
        );
    }
    if url.starts_with('/') {
        return Ok(url.to_owned());
    }
    if !url.contains("::")
        && let Some(colon) = url.find(':')
    {
        let host = &url[..colon];
        let path = &url[colon + 1..];
        if host.contains('@') && !host.contains('/') && !path.is_empty() {
            return Ok(url.to_owned());
        }
    }
    let parts: Vec<&str> = url.split('/').collect();
    if parts.len() == 2 && word(parts[0]) && word(parts[1]) {
        let mut r = parts[1];
        while let Some(s) = r.strip_suffix(".git") {
            r = s;
        }
        return Ok(format!("https://github.com/{}/{r}", parts[0]));
    }
    invalid(
        "url",
        "that isn't a git repository: use a URL, git@host:owner/repo, a path or owner/repo",
    )
}

/// A branch or tag to clone, if one is given.
pub fn check_ref(r: Option<&str>) -> Result<Option<String>, ToolInvalid> {
    let t = js_trim(r.unwrap_or(""));
    if t.is_empty() {
        return Ok(None);
    }
    let ok = !t.starts_with('-')
        && !t.starts_with('/')
        && !t.contains("..")
        && t.len() <= 200
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/+@".contains(c));
    if ok {
        Ok(Some(t.to_owned()))
    } else {
        invalid(
            "ref",
            "the branch or tag has characters a git ref can't have",
        )
    }
}

/// A folder in the repository to take the skills from, if one is given: a relative path, with `/`s.
pub fn check_subdir(d: Option<&str>) -> Result<Option<String>, ToolInvalid> {
    let parts: Vec<&str> = js_trim(d.unwrap_or(""))
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let joined = parts.join("/");
    let ok = parts
        .iter()
        .all(|p| *p != ".." && *p != ".git" && !p.chars().any(|c| control(c) || c == '\\'))
        && utf16_len(&joined) <= 300;
    if ok {
        Ok(Some(joined))
    } else {
        invalid(
            "subdir",
            "the subfolder must be a folder in the repository, such as skills/en",
        )
    }
}

/// The repository's name for lists: the last part of its path, less `.git`.
pub fn source_name(url: &str) -> String {
    let path = url.trim_end_matches('/');
    let last = path.rsplit(['/', ':']).next().unwrap_or(path);
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty() {
        "skills".into()
    } else {
        name.chars().take(80).collect()
    }
}

#[cfg(test)]
mod tests;
