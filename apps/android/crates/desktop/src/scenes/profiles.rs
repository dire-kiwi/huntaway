//! Settings' profiles, agent configs, skills and sign-ins, and their dialogs.

use std::sync::Arc;

use serde_json::{Value, json};

use super::settings::shown;
use super::{LAPTOP, STUDIO, ago};
use crate::page::Page;
use crate::settings::{Dialog, Tab};
use crate::state::{Over, State};

/// The board with profiles and logins that have something of everything.
fn set_up(s: &mut State, tab: Tab) {
    shown(s, tab);
    add(s);
}

/// Adds them to a board that there is.
fn add(s: &mut State) {
    let own = Arc::make_mut(&mut s.board);
    let config = |v: Value| serde_json::from_value(v).unwrap_or_default();
    own.configs = vec![
        config(
            json!({ "host_id": STUDIO, "id": "c-claude", "name": "Main", "agent": "claude", "config_dir": "~/.claude", "show_usage": true, "restart_window": true }),
        ),
        config(json!({ "host_id": STUDIO, "id": "c-codex", "name": "Codex", "agent": "codex", "config_dir": "~/.codex", "show_usage": true })),
        config(
            json!({ "host_id": STUDIO, "id": "c-pool", "name": "Pool", "agent": "claude", "config_dir": "~/.claude-pool", "api_url": "http://192.168.1.10:8317", "has_api_key": true }),
        ),
        config(json!({ "host_id": STUDIO, "id": "c-acp", "name": "Gemini", "agent": "acp", "config_dir": "" })),
        config(json!({ "host_id": LAPTOP, "id": "l-claude", "name": "Main", "agent": "claude", "config_dir": "~/.claude" })),
    ];
    let work = own.profiles.iter_mut().find(|p| p.host_id == STUDIO && p.id == "work");
    if let Some(p) = work {
        let more = json!({
            "host_id": STUDIO, "id": "work", "name": "Work", "claude_config_ids": ["c-claude", "c-codex"], "default_model": "opus", "agent_access": ["Personal"], "github_account": "sam-studio",
            "clone_dir": "~/code", "asana_user": "Sam", "asana_enabled": true, "limit_wait": true, "assistant_model": "opus", "telemetry": true, "telemetry_titles": true, "tint": "#34d399",
            "reviewers": [{ "claude_config_id": "c-codex", "model": "gpt-6.2-sol", "effort": "high", "skills": ["security-review"] }, { "claude_config_id": null, "model": null, "effort": null }],
            "summarizers": [{ "claude_config_id": null, "model": "haiku", "effort": null, "name": "Short", "skills": ["tldr"], "prompt": "Three bullets at most." }],
        });
        *p = serde_json::from_value(more).unwrap_or_default();
    }
    let put = |method, value| s.reads.put(STUDIO, method, Value::Null, value);
    put(
        "profiles.githubAccounts",
        json!({ "error": null, "accounts": [{ "account": "sam-studio", "host": "github.com", "active": true, "ok": true }, { "account": "studio-bot", "host": "github.com", "active": false, "ok": false }] }),
    );
    put("host.defaultPrompts", json!({ "review_prompt": "Look for bugs that would reach a person, and for what the tests don't cover." }));
    put("agentTools.get", tools());
    s.reads.put(
        STUDIO,
        "configs.models",
        json!({ "id": "c-codex" }),
        json!([{ "id": "gpt-6.2-sol", "name": "GPT-6.2 Sol", "is_default": true, "efforts": ["low", "high"] }]),
    );
    s.reads.put(
        STUDIO,
        "signIns.list",
        json!({ "profile_id": "work" }),
        json!([
            { "id": "si-1", "profile_id": "work", "origin": "https://github.com", "login_url": "https://github.com/login", "username": "sam@example.com", "label": "Bot", "last_used_at": ago(300) },
            { "id": "si-2", "profile_id": "work", "origin": "https://app.example.com", "login_url": "https://app.example.com/sign-in", "username": "tester", "label": null, "last_used_at": null },
        ]),
    );
}

fn tools() -> Value {
    let skill = |id: &str, name: &str, about: &str, source: Option<&str>, builtin: bool| json!({ "id": id, "name": name, "description": about, "content": format!("---\nname: {name}\ndescription: {about}\n---\n\n# {name}\n"), "enabled": true, "source_id": source, "builtin": builtin });
    json!({
        "skills": [
            skill("k-1", "release-notes", "Write the notes of a release from its merged pull requests. Use it when a version is tagged.", None, false),
            skill("k-2", "tldr", "Say what a change does in three lines.", Some("src-1"), false),
            skill("k-3", "security-review", "Look a change over for what someone could misuse.", Some("src-1"), false),
            skill("k-4", "learning-guide", "Teach a subject one step at a time.", None, true),
        ],
        "mcp_servers": [
            { "id": "m-1", "name": "github", "config": { "type": "stdio", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"], "env": { "GITHUB_TOKEN": "x" } }, "enabled": true, "auto_allow": true },
            { "id": "m-2", "name": "metrics", "config": { "type": "http", "url": "https://mcp.example.com/mcp" }, "enabled": true, "auto_allow": false },
        ],
        "skill_sources": [{ "id": "src-1", "url": "https://github.com/example/skills", "ref": "main", "subdir": "skills/en", "name": "example/skills", "commit": "1a2b3c4d5e", "synced_at": ago(2000), "error": null, "notes": ["skills/old: no SKILL.md"] }],
        "profile_switches": { "work": { "k-1": true, "k-2": true, "m-1": true }, "home": { "k-4": true } },
    })
}

pub(super) fn list(s: &mut State) {
    set_up(s, Tab::Profiles);
}

/// The form of a profile that has something of everything.
pub(super) fn form(s: &mut State) {
    list(s);
    let had = s.board.profiles.iter().find(|p| p.host_id == STUDIO && p.id == "work").cloned();
    crate::settings::profiles::fill(s, STUDIO, had.as_ref(), None);
}

/// The same, of a profile that isn't there yet.
pub(super) fn new(s: &mut State) {
    list(s);
    crate::settings::profiles::fill(s, LAPTOP, None, Some("Personal"));
}

pub(super) fn sign_ins(s: &mut State) {
    list(s);
    s.over = Some(Over::Settings(Dialog::SignIns { host: STUDIO.into(), profile: "work".into() }));
}

pub(super) fn sign_in(s: &mut State) {
    sign_ins(s);
    crate::settings::open(s, Dialog::SignIn);
}

/// What a Space can sign in to.
pub(super) fn space(s: &mut State) {
    host(s);
    s.reads.put(
        STUDIO,
        "signIns.list",
        json!({}),
        json!([{ "id": "si-1", "profile_id": "work", "origin": "https://github.com", "login_url": "https://github.com/login", "username": "sam@example.com", "label": "Bot" }]),
    );
    s.over = Some(Over::Settings(Dialog::SignInTo { host: STUDIO.into(), space: "sp-1".into() }));
}

pub(super) fn configs(s: &mut State) {
    set_up(s, Tab::Configs);
}

pub(super) fn config(s: &mut State) {
    configs(s);
    let had = s.board.configs.iter().find(|c| c.id == "c-pool").cloned();
    crate::settings::configs::fill(s, STUDIO, had.as_ref(), None, None);
}

pub(super) fn copy(s: &mut State) {
    configs(s);
    let from = s.board.configs[1].clone();
    crate::settings::configs::begin_copy(s, &from);
}

pub(super) fn all_tools(s: &mut State) {
    set_up(s, Tab::Tools);
}

pub(super) fn skill(s: &mut State) {
    all_tools(s);
    s.settings.tools.fill_skill(&crate::settings::tools::Owner { host: STUDIO.into(), project: None }, None);
    s.over = Some(Over::Settings(Dialog::Skill));
}

pub(super) fn server(s: &mut State) {
    all_tools(s);
    let had = serde_json::from_value(tools()["mcp_servers"][0].clone()).ok();
    s.settings.tools.fill_server(&crate::settings::tools::Owner { host: STUDIO.into(), project: None }, had.as_ref());
    s.over = Some(Over::Settings(Dialog::Server));
}

pub(super) fn source(s: &mut State) {
    all_tools(s);
    s.over = Some(Over::Settings(Dialog::Source));
}

/// The page of a host with logins and profiles.
pub(super) fn host(s: &mut State) {
    super::hosts::host(s);
    add(s);
}

/// The board in a profile's colour.
pub(super) fn tinted(s: &mut State) {
    set_up(s, Tab::Profiles);
    s.visit(Page::Board);
}
