//! Which MCP server's tool an ACP agent's call is of, and whether the agent said so (`mcpOf` in
//! apps/server/src/agents/acp/map.ts; HE-147, HE-156): what the board's approvals of a server's tools go by.

use std::sync::LazyLock;

use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use huntaway_shared::board_tools::BOARD_TOOLS;
use regex::Regex;
use serde_json::{Map, Value, json};

use super::map::{first_str, is_record, re};
use super::protocol::ToolCallFields;
use crate::json::js_trim;

static VERB: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:Running|Run|Calling|Call)\s+"));
static PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| re(r"^mcp__([A-Za-z0-9_-]+?)__([A-Za-z0-9_-]+)$"));
static SINGLE: LazyLock<Regex> = LazyLock::new(|| re(r"^mcp_[A-Za-z0-9_-]+$"));
static SINGLE_SPLIT: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z0-9-]+)_([A-Za-z0-9_-]+)$"));
static SPLIT: LazyLock<Regex> =
    LazyLock::new(|| re(r"^([A-Za-z0-9_-]+)\s*[./:]\s*([A-Za-z0-9_-]+)$"));
static BARE: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)^([A-Za-z0-9_]+)(?::\s*\{.*)?$"));

/// The board's own MCP server, which a call of one of its tools is on when the agent doesn't say.
const BOARD: &str = BOARD_SERVER_NAMES[0];

/// An MCP server's tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct Mcp {
    pub server: String,
    pub tool: String,
    pub args: Value,
    /// The agent named its server (`rawInput`, `_meta` or the title). A call of one of the board's tools on a server
    /// it doesn't name is shown as the board's, but isn't allowed as the board's own without asking.
    pub named: bool,
}

/// A server's name as Antigravity writes it in a tool's: what isn't a letter, a digit or `_` is `_`.
fn sanitize_server(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Splits Antigravity's single-underscore `mcp_<server>_<tool>` name against the session's known MCP servers (HE-147).
/// Validates `candidate` as a bare identifier first, so free-text titles never match. Exact and sanitized server
/// prefixes are ranked together, the longest first; if more than one server matches the winning prefix (exact vs
/// sanitized ties too), `named` is false. When `from_name` is true (the call's explicit `name` field, not a title) and no
/// known server matches (a user's global MCP server), it falls back to the first `_` with `named` false.
fn single_underscore_mcp(
    candidate: &str,
    servers: &[String],
    raw: Option<&Value>,
    from_name: bool,
) -> Option<Mcp> {
    if !SINGLE.is_match(candidate) || candidate.starts_with("mcp__") {
        return None;
    }
    let rest = &candidate["mcp_".len()..];
    let args = || raw.cloned().unwrap_or_else(|| json!({}));
    // What follows `<prefix>_`, if there is anything.
    let tool_after = |prefix: &str| {
        rest.strip_prefix(prefix)
            .and_then(|t| t.strip_prefix('_'))
            .filter(|t| !t.is_empty())
    };
    let mut best: Option<(&str, &str)> = None;
    let mut tied = false;
    for server in servers.iter().filter(|s| !s.is_empty()) {
        let sanitized = sanitize_server(server);
        for prefix in [server.as_str(), &sanitized] {
            let Some(tool) = tool_after(prefix) else {
                continue;
            };
            // The longer the prefix, the shorter the tool.
            match best {
                Some((_, t)) if t.len() < tool.len() => {}
                Some((s, t)) if t.len() == tool.len() => tied |= s != server,
                _ => (best, tied) = (Some((server.as_str(), tool)), false),
            }
        }
    }
    if let Some((server, tool)) = best {
        return Some(Mcp {
            server: server.to_owned(),
            tool: tool.to_owned(),
            args: args(),
            named: !tied,
        });
    }
    if !from_name {
        return None;
    }
    let split = SINGLE_SPLIT.captures(rest)?;
    Some(Mcp {
        server: split[1].to_owned(),
        tool: split[2].to_owned(),
        args: args(),
        named: false,
    })
}

/// Whether a call is `call_mcp_tool`'s, by the agent's own name for it: Antigravity's tool for calling an MCP tool it
/// loads on demand, as it does all of a session's from 1.5.26 (HE-156). The call's kind is `execute` and its title `MCP
/// Tool <tool>`; the server, tool and arguments are in `rawInput`.
pub(super) fn calls_mcp_tool(f: &ToolCallFields) -> bool {
    js_trim(f.name.as_deref().unwrap_or_default()) == "call_mcp_tool"
}

/// What a `call_mcp_tool` calls, once it says; `named` only for one of the session's servers, not a user's global one.
pub(super) fn called_mcp_tool(f: &ToolCallFields, servers: &[String]) -> Option<Mcp> {
    let raw = f.raw_input.as_ref();
    let server = first_str(raw, &["ServerName"])?;
    let tool = first_str(raw, &["ToolName"])?;
    let args = match raw.and_then(|r| r.get("Arguments")) {
        None | Some(Value::Null) => json!({}),
        Some(given) if is_record(given) => given.clone(),
        Some(given) => json!({ "input": given }),
    };
    Some(Mcp {
        server: server.to_owned(),
        tool: tool.to_owned(),
        args,
        named: servers.iter().any(|s| s == server),
    })
}

/// An MCP server's tool call: its server, tool and arguments, if it is one. Antigravity calls them with `call_mcp_tool`
/// (1.5.26, [`called_mcp_tool`]); one it was given up front, and every one in 1.5.25, it names `mcp_<server>_<tool>` (with the title `Run mcp_<server>_<tool>` and the call's arguments directly in `rawInput`);
/// earlier and other agents mark them `_meta.is_mcp_tool_call` with `rawInput: {server, tool, arguments}`, or title them
/// `mcp__<server>__<tool>`. A call of one of the board's tools on a server it doesn't name is the board's.
pub fn mcp_of(f: &ToolCallFields, servers: &[String]) -> Option<Mcp> {
    if calls_mcp_tool(f) {
        return called_mcp_tool(f, servers);
    }
    let raw = f.raw_input.as_ref().filter(|r| is_record(r));
    let name = js_trim(f.name.as_deref().unwrap_or_default());
    let title = js_trim(f.title.as_deref().unwrap_or_default());
    let title = VERB.replace(title, "");
    let title = title.strip_suffix('?').unwrap_or(&title);
    let title = js_trim(title);
    // Only a bare `mcp__<server>__<tool>` names an MCP call: a title can be a command's text. It names the server only
    // when it splits one way (one `__` after `mcp__`).
    if let Some(c) = [name, title].iter().find_map(|t| PREFIXED.captures(t)) {
        let tool = c[2].to_owned();
        return Some(Mcp {
            server: c[1].to_owned(),
            named: !tool.contains("__"),
            tool,
            args: raw.cloned().unwrap_or_else(|| json!({})),
        });
    }
    // Antigravity's `mcp_<server>_<tool>`: the call's name first, else its title against the known servers.
    if let Some(mcp) = single_underscore_mcp(name, servers, raw, true)
        .or_else(|| single_underscore_mcp(title, servers, raw, false))
    {
        return Some(mcp);
    }
    let m = f.meta.as_ref().filter(|m| is_record(m))?;
    if m.get("is_mcp_tool_call") != Some(&Value::Bool(true)) {
        return None;
    }
    let raw_server = first_str(raw, &["server", "server_name", "serverName"]);
    let raw_tool = first_str(raw, &["tool", "tool_name", "toolName"]);
    // Antigravity's wrapper: the call's own arguments are inside it.
    let wrapped = (raw_server.is_some() || raw_tool.is_some()) && raw.is_some();
    let args = if wrapped {
        match raw.and_then(|r| r.get("arguments")) {
            Some(inner) if is_record(inner) => inner.clone(),
            _ => json!({}),
        }
    } else {
        raw.cloned().unwrap_or_else(|| json!({}))
    };
    let split = SPLIT.captures(title);
    let bare = BARE.captures(title).map(|c| c[1].to_owned());
    let tool: String = raw_tool
        .or_else(|| first_str(Some(m), &["tool_name", "toolName", "tool"]))
        .map(str::to_owned)
        .or_else(|| split.as_ref().map(|s| s[2].to_owned()))
        .or(bare)
        .unwrap_or_else(|| {
            if title.is_empty() {
                "tool".into()
            } else {
                title.to_owned()
            }
        });
    let named: Option<String> = raw_server
        .or_else(|| {
            first_str(
                Some(m),
                &["server_name", "serverName", "mcp_server", "server"],
            )
        })
        .map(str::to_owned)
        .or_else(|| split.as_ref().map(|s| s[1].to_owned()));
    let server = named.clone().unwrap_or_else(|| {
        if BOARD_TOOLS.contains(&tool.as_str()) {
            BOARD.into()
        } else {
            "mcp".into()
        }
    });
    Some(Mcp {
        server: js_trim(&server).to_owned(),
        tool: js_trim(&tool).to_owned(),
        args,
        named: named.is_some(),
    })
}

/// `acp/requestPermission`'s fields for an MCP call: its `server` and `server_tool`, and `server_named`.
pub(super) fn mcp_fields(mcp: Option<&Mcp>, o: &mut Map<String, Value>) {
    match mcp {
        None => {
            o.insert("server_named".into(), false.into());
        }
        Some(m) => {
            o.insert("server".into(), m.server.clone().into());
            o.insert("server_tool".into(), m.tool.clone().into());
            o.insert("server_named".into(), m.named.into());
        }
    }
}
