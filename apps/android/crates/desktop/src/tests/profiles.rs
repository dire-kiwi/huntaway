//! Settings' profiles, agent configs, skills and MCP servers, and site sign-ins.

use serde_json::json;

use super::*;
use crate::page::Page;
use crate::settings::Dialog;

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// Scrolls the open dialog until `key` can be clicked, or until it ends.
pub fn reach(rt: &mut Runtime<State>, key: &str) {
    let mut last = f32::NAN;
    loop {
        let (x, y) = middle(rt, key);
        let far = y < 140.0 || y > SIZE.1 - 190.0;
        if !far || y == last {
            return;
        }
        last = y;
        rt.wheel(x, SIZE.1 / 2.0, if y < 140.0 { 120.0 } else { -120.0 });
        settle(rt);
    }
}

pub fn tap(rt: &mut Runtime<State>, key: &str) {
    reach(rt, key);
    click(rt, key);
}

/// Picks a line of a select.
pub fn pick(rt: &mut Runtime<State>, select: &str, id: &str) {
    tap(rt, select);
    click(rt, &format!("pick/{id}"));
}

/// Writes over what a field has.
pub fn rewrite(rt: &mut Runtime<State>, key: &str, text: &str) {
    tap(rt, key);
    press(rt, Key::Text("a".into()), Mods { ctrl: true, cmd: true, ..Mods::NONE });
    if text.is_empty() { press(rt, Key::Backspace, Mods::NONE) } else { write(rt, text) }
}

pub fn save(rt: &mut Runtime<State>) {
    press(rt, Key::Enter, Mods { ctrl: true, cmd: true, ..Mods::NONE });
}

fn is_over(rt: &Runtime<State>) -> bool {
    rt.state.over.is_none() && rt.state.top.is_empty()
}

/// A board that answers `reads` with what the scene has of them, says `id` of what is made and agrees to the rest.
fn keeping(rt: &mut Runtime<State>) -> Calls {
    let had = [("agentTools.get", Value::Null), ("signIns.list", json!({ "profile_id": "work" }))]
        .map(|(method, payload)| (method, rt.state.read(STUDIO, method, payload, None).value().cloned()));
    answering(rt, move |method| {
        let known = had.iter().find(|(m, _)| *m == method).and_then(|(_, v)| v.clone());
        Ok(known.unwrap_or_else(|| if method.ends_with(".create") { json!({ "id": "made" }) } else { Value::Null }))
    })
}

#[test]
fn a_config_is_added_with_a_proxy_whose_key_isnt_kept() {
    let mut rt = app("settings-configs");
    let calls = keeping(&mut rt);
    click(&mut rt, "configs/add");
    write(&mut rt, "Shared");
    assert_eq!(rt.state.board.configs.len(), 5);
    click(&mut rt, "config/agent/codex");
    assert_eq!(element(&rt, "config/dir").text.as_deref(), Some("~/.codex"), "nobody chose a directory yet");
    assert!(!there(&rt, "config/url"), "only Claude goes through a proxy");
    click(&mut rt, "config/agent/claude");
    rewrite(&mut rt, "config/dir", "~/.claude-shared");
    click(&mut rt, "config/agent/codex");
    assert_eq!(element(&rt, "config/dir").text.as_deref(), Some("~/.claude-shared"), "one that was written stays");
    click(&mut rt, "config/agent/claude");
    assert!(!there(&rt, "config/key"));
    click(&mut rt, "config/url");
    write(&mut rt, " http://127.0.0.1:1 ");
    click(&mut rt, "config/key");
    for key in ["s", "k"] {
        typed(&mut rt, key);
    }
    save(&mut rt);
    let sent = json!({ "name": "Shared", "config_dir": "~/.claude-shared", "agent": "claude", "api_url": "http://127.0.0.1:1", "api_key": "sk" });
    assert_eq!(called(&calls, "configs.create"), [json!({ "config": sent })]);
    assert!(is_over(&rt));
    click(&mut rt, "configs/add");
    assert!(!there(&rt, "config/key"), "nothing is left of what was written");
}

#[test]
fn a_config_that_leaves_its_proxy_leaves_its_keys() {
    let mut rt = app("settings-config");
    let calls = agreeing(&mut rt);
    rewrite(&mut rt, "config/url", "");
    save(&mut rt);
    let patch = json!({ "name": "Pool", "config_dir": "~/.claude-pool", "agent": "claude", "api_url": null, "api_key": null, "management_key": null });
    assert_eq!(called(&calls, "configs.update"), [json!({ "id": "c-pool", "patch": patch })]);
}

#[test]
fn a_config_that_is_refused_stays_to_be_changed() {
    let mut rt = app("settings-config");
    answering(&mut rt, |_| Err(refused("There is one of that name.")));
    click(&mut rt, "config/go");
    assert!(shows(&rt, "There is one of that name.") && !is_over(&rt));
    click(&mut rt, "config/cancel");
    assert!(is_over(&rt));
}

#[test]
fn a_config_is_switched_put_on_another_host_and_deleted() {
    let mut rt = app("settings-configs");
    let calls = agreeing(&mut rt);
    click(&mut rt, &format!("config/{STUDIO}/c-claude/show_usage"));
    assert_eq!(called(&calls, "configs.update"), [json!({ "id": "c-claude", "patch": { "show_usage": false } })]);
    assert!(!there(&rt, &format!("config/{STUDIO}/c-pool/restart_window")), "a proxy has no window of its own");
    click(&mut rt, &format!("configs/Codex/on/{LAPTOP}"));
    assert!(element(&rt, "config/name").disabled);
    assert!(shows(&rt, "Add config on Laptop"));
    save(&mut rt);
    let sent = called(&calls, "configs.create").remove(0);
    assert_eq!((sent["config"]["name"].clone(), sent["config"]["agent"].clone()), (json!("Codex"), json!("codex")));
    click(&mut rt, &format!("config/{STUDIO}/c-codex/delete"));
    assert!(shows(&rt, "It's taken off Work;"));
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "configs.delete"), [json!({ "id": "c-codex" })]);
}

#[test]
fn a_login_is_copied_to_a_host_with_or_without_one() {
    let mut rt = app("settings-config-copy");
    let calls = answering(&mut rt, |_| Ok(json!({ "files": ["auth.json", "config.toml"] })));
    assert!(there(&rt, "config/copy/dir"), "Laptop has no config of that name");
    save(&mut rt);
    let sent = json!({ "config": "Codex", "from_host": STUDIO, "to_host": LAPTOP, "overwrite": false, "config_dir": "~/.codex" });
    assert_eq!(called(&calls, "hub.hosts.copyConfig"), [sent]);
    assert!(shows(&rt, "Copied auth.json, config.toml."));
    click(&mut rt, "config/copy/close");
    assert!(is_over(&rt));
    click(&mut rt, &format!("config/{STUDIO}/c-claude/copy"));
    assert!(shows(&rt, "Into its existing \"Main\" config at ~/.claude."));
    click(&mut rt, "config/copy/replace");
    save(&mut rt);
    let sent = json!({ "config": "Main", "from_host": STUDIO, "to_host": LAPTOP, "overwrite": true });
    assert_eq!(called(&calls, "hub.hosts.copyConfig")[1], sent);
}

#[test]
fn a_profile_says_what_it_had_when_nothing_is_changed() {
    let mut rt = app("settings-profile");
    let calls = agreeing(&mut rt);
    save(&mut rt);
    let sent = called(&calls, "profiles.update").remove(0);
    assert_eq!(sent["id"], "work");
    let patch = json!({
        "name": "Work", "default_model": "opus", "default_output_style": null, "claude_config_ids": ["c-claude", "c-codex"], "agent_access": ["Personal"],
        "github_account": "sam-studio", "clone_dir": "~/code", "asana_enabled": true, "limit_wait": true, "limit_switch": false,
        "reviewers": [
            { "claude_config_id": "c-codex", "model": "gpt-6.2-sol", "effort": "high", "skills": ["security-review"] },
            { "claude_config_id": null, "model": null, "effort": null },
        ],
        "summarizers": [{ "claude_config_id": null, "model": "haiku", "effort": null, "name": "Short", "skills": ["tldr"], "prompt": "Three bullets at most." }],
        "merge_approval": false, "require_pr_approval": false, "assistant_host": null, "assistant_config_id": null, "assistant_model": "opus", "assistant_effort": null,
        "threads_config_id": null, "telemetry": true, "telemetry_titles": true,
    });
    assert_eq!(sent["patch"], patch, "and nothing of its colour");
    assert!(is_over(&rt) && rt.state.settings.profile.is_none());
}

#[test]
fn a_profile_is_set_up_with_what_is_picked() {
    let mut rt = app("settings-profile");
    let calls = agreeing(&mut rt);
    tap(&mut rt, "profile/configs/c-codex/first");
    tap(&mut rt, "profile/configs/c-pool");
    pick(&mut rt, "profile/style", "Explanatory");
    pick(&mut rt, "profile/threads", "c-claude");
    tap(&mut rt, "profile/wait");
    tap(&mut rt, "profile/switch");
    pick(&mut rt, "profile/github", "studio-bot");
    rewrite(&mut rt, "profile/clones", "");
    tap(&mut rt, "profile/reviewers/1/remove");
    tap(&mut rt, "profile/reviewers/0/more");
    tap(&mut rt, "profile/reviewers/0/prompt");
    write(&mut rt, "Be strict. ");
    tap(&mut rt, "profile/summarizers/add");
    pick(&mut rt, "profile/summarizers/1/model", "sonnet");
    tap(&mut rt, "profile/merge");
    tap(&mut rt, "profile/access/*");
    assert!(element(&rt, "profile/access/Personal").disabled);
    tap(&mut rt, "profile/titles");
    click(&mut rt, "profile/go");
    let sent = called(&calls, "profiles.update").remove(0)["patch"].clone();
    assert_eq!(sent["claude_config_ids"], json!(["c-codex", "c-claude", "c-pool"]));
    assert_eq!((sent["default_output_style"].clone(), sent["threads_config_id"].clone()), (json!("Explanatory"), json!("c-claude")));
    assert_eq!((sent["limit_wait"].clone(), sent["limit_switch"].clone(), sent["merge_approval"].clone()), (json!(false), json!(true), json!(true)));
    assert_eq!((sent["github_account"].clone(), sent["clone_dir"].clone()), (json!("studio-bot"), Value::Null));
    assert_eq!(sent["reviewers"].as_array().unwrap().len(), 1);
    assert!(sent["reviewers"][0]["prompt"].as_str().unwrap().contains("Be strict."));
    assert_eq!(sent["summarizers"][1]["model"], "sonnet");
    assert_eq!((sent["agent_access"].clone(), sent["telemetry_titles"].clone()), (json!(["*"]), json!(false)));
    assert_eq!(sent["assistant_model"], Value::Null, "Opus isn't a model of the Codex that is its default now");
}

#[test]
fn a_profile_on_a_host_without_logins_makes_one_first() {
    let mut rt = app("settings-profile-new");
    Arc::make_mut(&mut rt.state.board).configs.retain(|c| c.host_id != LAPTOP);
    let calls = keeping(&mut rt);
    settle(&mut rt);
    rewrite(&mut rt, "profile/dir", "~/.claude-home");
    save(&mut rt);
    assert_eq!(called(&calls, "configs.create"), [json!({ "config": { "name": "Personal", "config_dir": "~/.claude-home" } })]);
    let sent = called(&calls, "profiles.create").remove(0)["profile"].clone();
    assert_eq!((sent["name"].clone(), sent["claude_config_ids"].clone()), (json!("Personal"), json!(["made"])));
    assert!(sent.get("telemetry").is_none() && sent.get("tint").is_none(), "{sent}");
    assert!(calls.lock().unwrap().iter().filter(|(_, m, _)| m.ends_with(".create")).all(|(h, _, _)| h == LAPTOP));
    assert!(is_over(&rt));
}

#[test]
fn a_login_that_is_made_late_isnt_another_profiles() {
    let mut rt = app("settings-profile-new");
    Arc::make_mut(&mut rt.state.board).configs.clear();
    let (calls, made) = answering_late(&mut rt, "configs.create");
    settle(&mut rt);
    save(&mut rt);
    click(&mut rt, "profile/cancel");
    crate::settings::profiles::fill(&mut rt.state, LAPTOP, None, None);
    settle(&mut rt);
    rewrite(&mut rt, "profile/name", "Second");
    made.send(Ok(json!({ "id": "login" }))).unwrap();
    settle(&mut rt);
    assert_eq!(called(&calls, "configs.create").len(), 1);
    assert!(called(&calls, "profiles.create").is_empty(), "the first was given up, the second isn't done");
    assert!(there(&rt, "profile/name"), "the second is still being written");
}

#[test]
fn a_config_made_for_a_profile_is_one_of_its_own() {
    let mut rt = app("settings-profile");
    let calls = keeping(&mut rt);
    tap(&mut rt, "profile/configs/new");
    write(&mut rt, "Third");
    save(&mut rt);
    assert_eq!(called(&calls, "configs.create").len(), 1);
    assert!(there(&rt, "profile/name") && !there(&rt, "config/name"), "the profile's form is open still");
    // As news of the board says.
    let mut made = rt.state.board.configs[0].clone();
    (made.id, made.name) = ("made".into(), "Third".into());
    Arc::make_mut(&mut rt.state.board).configs.push(made);
    settle(&mut rt);
    click(&mut rt, "profile/go");
    assert_eq!(called(&calls, "profiles.update")[0]["patch"]["claude_config_ids"], json!(["c-claude", "c-codex", "made"]));
}

#[test]
fn a_colour_is_seen_as_it_is_picked_and_goes_when_it_isnt_saved() {
    let mut rt = app("settings-profile");
    let calls = agreeing(&mut rt);
    let tint = |rt: &Runtime<State>| crate::settings::profiles::tint(&rt.state);
    assert_eq!(tint(&rt), Some(0x34d399));
    click(&mut rt, "profile/tint/Red");
    assert_eq!(tint(&rt), Some(0xf87171));
    assert_eq!(crate::theme::look().tint, Some(0xf87171));
    click(&mut rt, "profile/tint/reset");
    assert_eq!(tint(&rt), None);
    escape(&mut rt);
    assert_eq!(tint(&rt), Some(0x34d399));
    click(&mut rt, &format!("profile/{STUDIO}/work/edit"));
    rewrite(&mut rt, "profile/tint", "red");
    assert!(shows(&rt, "A colour is written as #rrggbb.") && element(&rt, "profile/go").disabled);
    click(&mut rt, "profile/tint/reset");
    click(&mut rt, "profile/go");
    let sent = called(&calls, "profiles.update").remove(0)["patch"].clone();
    assert!(sent.as_object().unwrap().contains_key("tint") && sent["tint"].is_null());
}

#[test]
fn a_profile_is_deleted_once_it_is_said_again_and_leaves_asana() {
    let mut rt = app("settings-profile");
    let calls = agreeing(&mut rt);
    tap(&mut rt, "profile/asana/off");
    assert_eq!(called(&calls, "profiles.update"), [json!({ "id": "work", "patch": { "asana_token": null } })]);
    escape(&mut rt);
    click(&mut rt, &format!("profile/{STUDIO}/home/delete"));
    assert!(shows(&rt, "with all its projects and tasks there?") && called(&calls, "profiles.delete").is_empty());
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "profiles.delete"), [json!({ "id": "home" })]);
}

#[test]
fn a_host_has_its_own_configs_and_profiles() {
    let mut rt = app("settings-host");
    agreeing(&mut rt);
    assert!(matches!(rt.state.page, Page::Host(_)));
    tap(&mut rt, "host/profiles/add");
    assert!(shows(&rt, "Add profile") && matches!(rt.state.over, Some(Over::Settings(Dialog::Profile))));
}

#[test]
fn skills_and_servers_are_switched_for_profiles() {
    let mut rt = app("settings-tools");
    let calls = keeping(&mut rt);
    let sent = |calls: &Calls| called(calls, "agentTools.setSwitch").pop().unwrap();
    click(&mut rt, "tool/k-1/home");
    assert_eq!(sent(&calls), json!({ "scope": "profile", "scope_id": "home", "item_id": "k-1", "enabled": true }));
    click(&mut rt, "tool/k-1/work");
    assert_eq!(sent(&calls)["enabled"], Value::Null, "off is as if it was never switched");
    click(&mut rt, "source/src-1/on/work");
    assert_eq!(sent(&calls), json!({ "scope": "profile", "scope_id": "work", "source_id": "src-1", "enabled": true }), "one of its two was on");
    click(&mut rt, "tool/m-2/allow");
    assert_eq!(called(&calls, "agentTools.updateServer"), [json!({ "project_id": null, "id": "m-2", "server": { "auto_allow": true } })]);
    assert!(called(&calls, "agentTools.get").len() >= 4, "they are read again after each");
    assert!(!there(&rt, "tool/k-4/edit") && !there(&rt, "tool/k-2/edit"), "neither the board's own nor a repository's are changed");
}

#[test]
fn a_repositorys_skills_come_are_updated_and_go() {
    let mut rt = app("settings-tools");
    let calls = keeping(&mut rt);
    click(&mut rt, "tools/git");
    write(&mut rt, "example/more");
    click(&mut rt, "source/subdir");
    write(&mut rt, "en");
    save(&mut rt);
    assert_eq!(called(&calls, "agentTools.addSource"), [json!({ "url": "example/more", "subdir": "en" })]);
    assert!(is_over(&rt));
    click(&mut rt, "source/src-1/notes");
    assert!(shows(&rt, "skills/old: no SKILL.md"));
    click(&mut rt, "source/src-1/fold");
    assert!(!there(&rt, "tool/k-2/work"));
    click(&mut rt, "source/src-1/update");
    assert_eq!(called(&calls, "agentTools.updateSource"), [json!({ "id": "src-1" })]);
    click(&mut rt, "source/src-1/remove");
    assert!(shows(&rt, "and its 2 skills from every profile"));
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "agentTools.removeSource"), [json!({ "id": "src-1" })]);
}

#[test]
fn a_skill_is_written_and_deleted() {
    let mut rt = app("settings-tools");
    let calls = keeping(&mut rt);
    click(&mut rt, "tools/skill");
    save(&mut rt);
    let sent = called(&calls, "agentTools.addSkill").remove(0);
    assert!(sent["project_id"].is_null() && sent["skill"]["content"].as_str().unwrap().starts_with("---\nname: my-skill"));
    click(&mut rt, "tool/k-1/edit");
    assert!(shows(&rt, "Edit release-notes"));
    press(&mut rt, Key::End, Mods { ctrl: true, cmd: true, ..Mods::NONE });
    write(&mut rt, "More.");
    save(&mut rt);
    let sent = called(&calls, "agentTools.updateSkill").remove(0);
    assert!(sent["id"] == "k-1" && sent["skill"]["content"].as_str().unwrap().contains("More."));
    click(&mut rt, "tool/k-1/delete");
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "agentTools.removeSkill"), [json!({ "project_id": null, "id": "k-1" })]);
}

#[test]
fn a_server_is_written_in_fields_or_json() {
    let mut rt = app("settings-tool-server");
    let calls = keeping(&mut rt);
    rewrite(&mut rt, "server/env", "TOKEN");
    click(&mut rt, "server/way");
    assert!(there(&rt, "server/env"), "a line that can't be read stays to be put right");
    save(&mut rt);
    assert!(called(&calls, "agentTools.updateServer").is_empty());
    rewrite(&mut rt, "server/env", "TOKEN=y");
    click(&mut rt, "server/way");
    assert!(shows(&rt, "\"TOKEN\": \"y\""));
    rewrite(&mut rt, "server/json", "{ \"type\": \"http\", \"url\": \"https://x.test\", \"timeout\": 5 }");
    click(&mut rt, "server/way");
    assert_eq!(element(&rt, "server/url").text.as_deref(), Some("https://x.test"));
    save(&mut rt);
    let server = json!({ "name": "github", "config": { "type": "http", "url": "https://x.test", "timeout": 5 } });
    assert_eq!(called(&calls, "agentTools.updateServer"), [json!({ "project_id": null, "id": "m-1", "server": server })]);
    assert!(is_over(&rt));
}

#[test]
fn another_hosts_tools_are_its_own() {
    let mut rt = app("settings-tools");
    let calls = keeping(&mut rt);
    pick(&mut rt, "tools/host", LAPTOP);
    assert!(calls.lock().unwrap().iter().any(|(h, m, _)| h == LAPTOP && m == "agentTools.get"));
    click(&mut rt, "tool/k-1/work");
    assert_eq!(calls.lock().unwrap().iter().find(|(_, m, _)| m == "agentTools.setSwitch").unwrap().0, LAPTOP);
}

#[test]
fn a_sign_in_is_kept_changed_and_deleted() {
    let mut rt = app("settings-sign-ins");
    let calls = keeping(&mut rt);
    click(&mut rt, "sign-ins/add");
    write(&mut rt, "https://x.test/login");
    click(&mut rt, "sign-in/username");
    write(&mut rt, "sam");
    save(&mut rt);
    assert!(called(&calls, "signIns.create").is_empty(), "it has no password");
    click(&mut rt, "sign-in/password");
    typed(&mut rt, "p");
    save(&mut rt);
    let sent = json!({ "profile_id": "work", "url": "https://x.test/login", "username": "sam", "password": "p", "label": "" });
    assert_eq!(called(&calls, "signIns.create"), [sent]);
    assert!(there(&rt, "sign-ins/add"), "the list is open still");
    click(&mut rt, "sign-ins/si-1/edit");
    write(&mut rt, ".nz");
    save(&mut rt);
    assert_eq!(called(&calls, "signIns.update"), [json!({ "id": "si-1", "username": "sam@example.com.nz", "label": "Bot" })]);
    click(&mut rt, "sign-ins/si-2/delete");
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "signIns.delete"), [json!({ "id": "si-2" })]);
    assert!(there(&rt, "sign-ins/add"));
}

#[test]
fn a_space_is_signed_in_to_a_site() {
    let mut rt = app("settings-sign-in-space");
    let calls =
        answering(&mut rt, |_| Ok(json!({ "username_hint": "s…m", "submitted": true, "page_url": "https://github.com", "password_in_address": false })));
    click(&mut rt, "sign-in/go");
    assert_eq!(called(&calls, "spaces.signIn"), [json!({ "id": "sp-1", "sign_in_id": "si-1" })]);
    assert!(shows(&rt, "Signed in as s…m: the tab is at https://github.com."));
    click(&mut rt, "sign-in/close");
    assert!(is_over(&rt));
}
