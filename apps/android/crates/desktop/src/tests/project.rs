//! What a project is set to, and adding one.

use serde_json::json;

use super::profiles::{pick, reach, rewrite, save, tap};
use super::*;
use crate::page::Page;
use crate::project::Tab;
use crate::scenes::project::ID;
use crate::settings::{self, Dialog};

fn to(rt: &mut Runtime<State>, tab: &str) {
    click(rt, &format!("project/tab/{tab}"));
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// The project as its host would answer it once `patch` is in it.
fn with(rt: &Runtime<State>, patch: Value) -> Value {
    let mut all = json!(rt.state.project(STUDIO, ID).cloned().unwrap_or_default());
    for (key, value) in patch.as_object().into_iter().flatten() {
        all[key] = value.clone();
    }
    all
}

fn sent(calls: &Calls) -> Value {
    let mut all = called(calls, "projects.update");
    assert_eq!(all.len(), 1);
    let one = all.remove(0);
    assert_eq!(one["id"], ID);
    one["patch"].clone()
}

#[test]
fn a_project_opens_from_its_board_and_goes_back_to_it() {
    let mut rt = app("board-project");
    click(&mut rt, "project/settings");
    assert_eq!(rt.state.page, Page::Project { host: STUDIO.into(), id: ID.into(), tab: Tab::General });
    assert!(element(&rt, "project/save").disabled && !there(&rt, "project/discard"));
    click(&mut rt, "project/board");
    assert_eq!(rt.state.page, Page::Board);
}

#[test]
fn what_is_changed_in_any_tab_is_saved_together() {
    let mut rt = app("project-general");
    let now = with(&rt, json!({ "name": "Huntaway 2", "key": "HWA", "base_branch": null, "setup_script": "make" }));
    let calls = answering(&mut rt, move |method| Ok(if method == "projects.update" { now.clone() } else { Value::Null }));
    rewrite(&mut rt, "project/name", "Huntaway 2");
    rewrite(&mut rt, "project/key", "hwa");
    assert_eq!(element(&rt, "project/key").text.as_deref(), Some("HWA"));
    to(&mut rt, "worktrees");
    rewrite(&mut rt, "project/base_branch", "");
    rewrite(&mut rt, "project/setup_script", "make");
    assert!(shows(&rt, "Unsaved changes in General, Worktrees"));
    click(&mut rt, "project/save");
    assert_eq!(sent(&calls), json!({ "name": "Huntaway 2", "key": "HWA", "base_branch": null, "setup_script": "make" }));
    assert!(shows(&rt, "Saved"));
}

#[test]
fn what_is_written_back_as_it_was_isnt_a_change() {
    let mut rt = app("project-general");
    rewrite(&mut rt, "project/name", "Other");
    assert!(there(&rt, "project/discard"));
    rewrite(&mut rt, "project/name", "Huntaway");
    assert!(element(&rt, "project/save").disabled && !there(&rt, "project/discard"));
    to(&mut rt, "agents");
    click(&mut rt, "project/unlimited_agent_messages");
    click(&mut rt, "project/unlimited_agent_messages");
    assert!(element(&rt, "project/save").disabled);
}

#[test]
fn discarding_forgets_every_change_and_leaving_does_too() {
    let mut rt = app("project-changed");
    click(&mut rt, "project/discard");
    assert_eq!(element(&rt, "project/repo_path").text.as_deref(), Some("/home/me/code/huntaway"));
    rewrite(&mut rt, "project/name", "Other");
    click(&mut rt, "project/board");
    click(&mut rt, "project/settings");
    assert_eq!(element(&rt, "project/name").text.as_deref(), Some("Huntaway"));
}

#[test]
fn a_folder_that_moves_is_sent_with_its_path() {
    let mut rt = app("project-changed");
    let calls = agreeing(&mut rt);
    click(&mut rt, "project/move");
    assert!(shows(&rt, "The folder moves here from /home/me/code/huntaway."));
    click(&mut rt, "project/save");
    let patch = json!({ "repo_path": "/home/me/work/huntaway", "key": "HWA", "setup_script": "pnpm install", "group_name": "Services", "move_repo": true });
    assert_eq!(sent(&calls), patch);
}

#[test]
fn what_is_written_while_it_is_saved_is_still_to_be_saved() {
    let mut rt = app("project-general");
    let now = with(&rt, json!({ "name": "First" }));
    let (calls, answer) = answering_late(&mut rt, "projects.update");
    rewrite(&mut rt, "project/name", "First");
    click(&mut rt, "project/save");
    rewrite(&mut rt, "project/name", "Second");
    answer.send(Ok(now)).unwrap();
    settle(&mut rt);
    assert_eq!(sent(&calls), json!({ "name": "First" }));
    assert_eq!(element(&rt, "project/name").text.as_deref(), Some("Second"));
    assert!(shows(&rt, "Unsaved changes in General"));
}

#[test]
fn a_refusal_is_said_and_the_changes_stay() {
    let mut rt = app("project-changed");
    answering(&mut rt, |_| Err(refused("There is a project with that key.")));
    click(&mut rt, "project/save");
    assert!(shows(&rt, "There is a project with that key."));
    assert_eq!(element(&rt, "project/key").text.as_deref(), Some("HWA"));
}

#[test]
fn its_agents_have_their_own_logins_mode_and_account() {
    let mut rt = app("project-agents");
    let calls = agreeing(&mut rt);
    pick(&mut rt, "project/configs/whose", "own");
    tap(&mut rt, "project/configs/c-codex");
    rewrite(&mut rt, "project/model", "sonnet");
    pick(&mut rt, "project/output_style", "Explanatory");
    pick(&mut rt, "project/permission_mode", "");
    pick(&mut rt, "project/github_account", "studio-bot");
    click(&mut rt, "project/save");
    let patch = json!({
        "claude_config_ids": ["c-claude"], "model": "sonnet", "output_style": "Explanatory", "permission_mode": null, "github_account": "studio-bot",
    });
    assert_eq!(sent(&calls), patch);
}

#[test]
fn a_prompt_is_the_hosts_until_it_is_written() {
    let mut rt = app("project-prompts");
    let calls = agreeing(&mut rt);
    assert_eq!(element(&rt, "project/review_prompt").text.as_deref(), Some("Look at what a person would see first."));
    assert!(there(&rt, "project/review_prompt/reset") && !there(&rt, "project/start_prompt/reset"));
    click(&mut rt, "project/review_prompt/reset");
    rewrite(&mut rt, "project/merge_prompt", "Squash it.");
    click(&mut rt, "project/save");
    assert_eq!(sent(&calls), json!({ "review_prompt": null, "merge_prompt": "Squash it." }));
}

#[test]
fn the_system_prompt_is_asked_for_as_it_is_picked() {
    let mut rt = app("project-prompts");
    let calls = answering(&mut rt, |method| {
        Ok(if method == "projects.systemPrompt" { json!({ "text": "Another prompt.", "runtime": "codex", "permission_mode": "plan" }) } else { Value::Null })
    });
    pick(&mut rt, "prompt/agent", "codex");
    assert!(shows(&rt, "Another prompt."));
    tap(&mut rt, "prompt/label/plan");
    tap(&mut rt, "prompt/plan");
    pick(&mut rt, "prompt/type", "scratch");
    assert!(!there(&rt, "prompt/worktree"));
    let asked = called(&calls, "projects.systemPrompt");
    let options: Vec<Value> = asked.iter().map(|a| a["options"].clone()).collect();
    assert_eq!(options[0], json!({ "type": "task", "labels": [], "worktree": true, "runtime": "codex" }));
    assert_eq!(options.last(), Some(&json!({ "type": "scratch", "labels": ["plan"], "runtime": "codex", "permission_mode": "default" })));
}

#[test]
fn its_reviews_have_their_own_reviewers_or_the_profiles() {
    let mut rt = app("project-review");
    let calls = agreeing(&mut rt);
    rewrite(&mut rt, "project/review_rounds", "99");
    pick(&mut rt, "project/reviewers/whose", "own");
    tap(&mut rt, "project/reviewers/1/remove");
    tap(&mut rt, "project/auto_summary");
    click(&mut rt, "project/save");
    let patch = sent(&calls);
    assert_eq!((patch["review_rounds"].clone(), patch["auto_summary"].clone()), (json!(20), json!(false)));
    assert_eq!(patch["reviewers"], json!([{ "claude_config_id": "c-codex", "model": "gpt-6.2-sol", "effort": "high", "skills": ["security-review"] }]));
    assert_eq!(patch.get("summarizers"), None);
}

#[test]
fn its_pull_requests_and_scripts_are_set() {
    let mut rt = app("project-pull-requests");
    let calls = agreeing(&mut rt);
    pick(&mut rt, "project/watch_pull_requests", "all");
    pick(&mut rt, "project/require_pr_approval", "");
    pick(&mut rt, "project/merge_approval", "on");
    tap(&mut rt, "project/done_when_merged");
    rewrite(&mut rt, "project/pr_preview_url", "");
    to(&mut rt, "scripts");
    rewrite(&mut rt, "project/status_scripts/in_progress", "true");
    click(&mut rt, "project/save");
    let patch = json!({
        "watch_pull_requests": "all", "require_pr_approval": null, "merge_approval": true, "done_when_merged": true, "pr_preview_url": null,
        "status_scripts": { "in_review": "notify-send \"$IA_TASK_KEY\"", "in_progress": "true" },
    });
    assert_eq!(sent(&calls), patch);
}

#[test]
fn merged_worktrees_are_removed_and_what_became_of_them_is_said() {
    let mut rt = app("project-worktrees");
    let calls = answering(&mut rt, |_| {
        Ok(json!([
            { "task_id": "a", "number": 12, "title": "Gone", "removed": true, "detail": "merged in #4" },
            { "task_id": "b", "number": 13, "title": "Kept", "removed": false, "detail": "it has uncommitted changes" },
        ]))
    });
    tap(&mut rt, "project/clean");
    assert_eq!(called(&calls, "projects.removeMergedWorktrees"), [json!({ "id": ID })]);
    assert!(shows(&rt, "Removed 1, kept 1.") && shows(&rt, "kept: it has uncommitted changes"));
}

#[test]
fn it_is_archived_and_deleted_once_that_is_confirmed() {
    let mut rt = app("project-general");
    let calls = agreeing(&mut rt);
    tap(&mut rt, "project/archive");
    click(&mut rt, "confirm/go");
    assert_eq!(sent(&calls), json!({ "archived": true }));
    let mut rt = app("project-general");
    let calls = agreeing(&mut rt);
    tap(&mut rt, "project/delete");
    assert!(shows(&rt, "Delete Huntaway"));
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "projects.delete"), [json!({ "id": ID })]);
    assert_eq!(rt.state.page, Page::Board);
}

/// Answers with the tools that the scene has.
fn tooled(rt: &mut Runtime<State>) -> Calls {
    let had = rt.state.read(STUDIO, "agentTools.project", json!({ "project_id": ID }), None).value().cloned().unwrap_or_default();
    answering(rt, move |method| Ok(if method == "agentTools.project" { had.clone() } else { Value::Null }))
}

#[test]
fn its_own_and_the_hosts_tools_are_switched() {
    let mut rt = app("project-tools");
    let calls = tooled(&mut rt);
    click(&mut rt, "tool/o-2/on");
    assert_eq!(called(&calls, "agentTools.updateSkill"), [json!({ "project_id": ID, "id": "o-2", "skill": { "enabled": true } })]);
    pick(&mut rt, "shared/k-1/on", "off");
    pick(&mut rt, "shared/m-1/on", "");
    let of = |id: &str, on: Value| json!({ "scope": "project", "scope_id": ID, "item_id": id, "enabled": on });
    assert_eq!(called(&calls, "agentTools.setSwitch"), [of("k-1", json!(false)), of("m-1", Value::Null)]);
    tap(&mut rt, "tools/skill");
    rewrite(&mut rt, "skill/content", "---\nname: mine\ndescription: Mine.\n---\n");
    save(&mut rt);
    assert_eq!(called(&calls, "agentTools.addSkill")[0]["project_id"], ID);
}

#[test]
fn what_its_agents_have_from_elsewhere_is_turned_off_by_name() {
    let mut rt = app("project-tools");
    let calls = tooled(&mut rt);
    tap(&mut rt, "others/skills/fold");
    tap(&mut rt, "others/skills/on/code-review");
    tap(&mut rt, "others/skills/name");
    write(&mut rt, " docs ");
    press(&mut rt, Key::Enter, Mods::NONE);
    let patches: Vec<Value> = called(&calls, "agentTools.updateProject").iter().map(|c| c["patch"]["disabled_skills"].clone()).collect();
    assert_eq!(patches[0], json!(["pdf", "code-review"]));
    assert!(patches[1].as_array().is_some_and(|all| all.contains(&json!("docs"))));
}

#[test]
fn its_automations_are_listed_and_written() {
    let mut rt = app("project-automations");
    assert!(shows(&rt, "Creates \"Update dependencies\" and starts its agent (sonnet, high effort)"));
    assert!(shows(&rt, "Messages HE-177 Port the desktop UI to Rune"));
    click(&mut rt, "automations/new");
    assert!(shows(&rt, "New automation") && !rt.state.top.is_empty());
}

#[test]
fn a_webhook_is_tested_with_a_delivery() {
    let mut rt = app("project-automations");
    let had = rt.state.read(STUDIO, "automations.list", json!({ "project_id": ID }), None).value().cloned().unwrap_or_default();
    let calls = answering(&mut rt, move |method| {
        Ok(match method {
            "automations.list" => had.clone(),
            "automations.runs" => json!({ "latest_delivery": null, "runs": [] }),
            _ => json!({ "id": "r7", "source": "manual", "status": "skipped", "detail": "Its filters didn't match" }),
        })
    });
    click(&mut rt, "automation/triage/run");
    assert_eq!(element(&rt, "test/event").text.as_deref(), Some("issues"));
    rewrite(&mut rt, "test/body", "{");
    save(&mut rt);
    assert!(shows(&rt, "The body isn't valid JSON.") && called(&calls, "automations.run").is_empty());
    rewrite(&mut rt, "test/body", "[1]");
    rewrite(&mut rt, "test/event", "push");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(called(&calls, "automations.run"), [json!({ "id": "triage", "payload": [1], "event": "push" })]);
    assert!(shows(&rt, "Its filters didn't match") && !shows(&rt, "The body isn't valid JSON."));
}

fn adding(rt: &Runtime<State>) -> bool {
    settings::is_open(&rt.state, &Dialog::AddProject)
}

/// A host with a folder for each of `dirs`, by its path.
fn folders(rt: &mut Runtime<State>) -> Calls {
    let listing = |path: &str, names: &[&str]| {
        let entries: Vec<Value> =
            names.iter().map(|n| json!({ "name": n, "path": format!("{path}/{n}"), "is_git": *n == "notes", "hidden": n.starts_with('.') })).collect();
        json!({ "path": path, "parent": "/home", "exists": true, "is_git": false, "entries": entries })
    };
    answering_payload(rt, move |method, payload| {
        Ok(match (method, payload["path"].as_str()) {
            ("host.listDirs", Some("/home/me/code/")) => listing("/home/me/code", &["one", "one-more"]),
            ("host.listDirs", _) => listing("/home/me", &[".config", "code", "notes"]),
            ("projects.create", _) => json!({ "id": "p-new", "name": "one" }),
            _ => Value::Null,
        })
    })
}

#[test]
fn a_project_is_added_from_a_folder_that_is_found_by_keys() {
    let mut rt = app("board");
    let calls = folders(&mut rt);
    click(&mut rt, "projects/new");
    assert_eq!(element(&rt, "add/path").text.as_deref(), Some("/home/me/"));
    assert!(there(&rt, "add/dir/code"));
    assert!(!there(&rt, "add/dir/.config"));
    write(&mut rt, "co");
    press(&mut rt, Key::Tab, Mods::NONE);
    assert!(there(&rt, "add/dir/one-more"));
    assert_eq!(element(&rt, "add/path").text.as_deref(), Some("/home/me/code/"));
    write(&mut rt, "o");
    press(&mut rt, Key::Tab, Mods::NONE);
    assert_eq!(element(&rt, "add/path").text.as_deref(), Some("/home/me/code/one"), "as far as both go");
    assert!(shows(&rt, "Not a git repository."));
    write(&mut rt, "-new");
    assert!(shows(&rt, "New folder."));
    save(&mut rt);
    assert_eq!(called(&calls, "projects.create"), [json!({ "project": { "name": "", "repo_path": "/home/me/code/one-new", "profile_id": "work" } })]);
    assert!(!adding(&rt));
}

#[test]
fn a_repository_that_is_written_is_cloned() {
    let mut rt = app("project-add-github");
    let repos = rt.state.read(STUDIO, "profiles.githubRepos", json!({ "account": "sam-studio" }), None).value().cloned().unwrap_or_default();
    let calls = answering(&mut rt, move |method| {
        Ok(match method {
            "profiles.githubRepos" => repos.clone(),
            "projects.clone" => json!({ "id": "p-new" }),
            _ => Value::Null,
        })
    });
    click(&mut rt, "add/repo/sam-studio/rune-notes");
    assert_eq!(element(&rt, "add/to").text.as_deref(), Some("~/code/rune-notes"));
    click(&mut rt, "add/find");
    write(&mut rt, "https://github.com/dire-kiwi/huntaway/pull/156");
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(element(&rt, "add/to").text.as_deref(), Some("~/code/huntaway"));
    rewrite(&mut rt, "add/to", "~/work/hw");
    tap(&mut rt, "add/key");
    for c in ["h", "w", "toolong"] {
        write(&mut rt, c);
    }
    save(&mut rt);
    let clone = json!({ "name": "", "key": "HWTOOL", "repo_path": "~/work/hw", "repo": "dire-kiwi/huntaway", "profile_id": "work" });
    assert_eq!(called(&calls, "projects.clone"), [json!({ "clone": clone })]);
    assert!(!adding(&rt));
}

#[test]
fn a_host_without_the_profile_gets_it_first() {
    let mut rt = app("project-add-new");
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "profiles.create" => json!({ "id": "p-1" }),
            "projects.createOnGithub" => {
                json!({ "project": { "id": "p-new", "repo_path": "/Users/me/rune-notes" }, "github": { "full_name": "sam/rune-notes", "push_error": "Permission denied" } })
            }
            _ => Value::Null,
        })
    });
    assert!(element(&rt, "add/go").disabled);
    tap(&mut rt, "add/configs/l-claude");
    tap(&mut rt, "add/visibility/public");
    click(&mut rt, "add/go");
    assert_eq!(called(&calls, "profiles.create"), [json!({ "profile": { "name": "Personal", "claude_config_ids": ["l-claude"] } })]);
    let project = json!({ "name": "", "repo_path": "/Users/me/rune-notes", "visibility": "public", "profile_id": "p-1" });
    assert_eq!(called(&calls, "projects.createOnGithub"), [json!({ "project": project })]);
    assert!(shows(&rt, "Project added, but not pushed") && shows(&rt, "Permission denied"));
    click(&mut rt, "add/open");
    assert!(!adding(&rt));
}

#[test]
fn an_add_that_is_refused_stays_to_be_changed() {
    let mut rt = app("project-add");
    answering(&mut rt, |_| Err(refused("The folder can't be made.")));
    click(&mut rt, "add/path");
    write(&mut rt, "new");
    save(&mut rt);
    assert!(adding(&rt) && shows(&rt, "The folder can't be made."));
    reach(&mut rt, "add/name");
}
