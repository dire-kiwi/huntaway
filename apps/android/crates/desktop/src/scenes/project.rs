//! What a project is set to.

use std::sync::Arc;

use huntaway_client::logic::workflow::presets::{PRESETS, Source};
use serde_json::{Value, json};

use super::{LAPTOP, STUDIO, TASK, ago, profiles, routines};
use crate::form::Named;
use crate::project::{self, Tab};
use crate::state::State;

pub const ID: &str = "p-he";

/// One of the board's projects with something of everything, on a tab of its settings.
fn on(s: &mut State, tab: Tab) {
    profiles::list(s);
    let more = json!({
        "host_id": STUDIO, "id": ID, "profile_id": "work", "name": "Huntaway", "key": "HE", "former_keys": ["HUN", "HWY"], "group_name": null, "is_git": true,
        "repo_path": "/home/me/code/huntaway", "scratch_path": "/home/me/.local/share/huntaway/projects/p-he/scratch", "base_branch": "main", "use_worktrees": true,
        "worktrees_root": "/home/me/.local/share/huntaway/projects/p-he/worktrees", "copy_files": ".env\n/config/*.local.json", "link_folders": "models/cache",
        "setup_script": "pnpm install\npnpm build", "teardown_script": "", "status_script": "", "status_scripts": { "in_review": "notify-send \"$IA_TASK_KEY\"" },
        "permission_mode": "acceptEdits", "auto_review": true, "review_rounds": 3, "auto_summary": true, "pull_requests": true, "watch_pull_requests": "failures",
        "pr_preview_url": "https://pr{pr}.example.com/", "require_pr_approval": true, "merge_approval": null, "review_prompt": "Look at what a person would see first.",
    });
    let own = Arc::make_mut(&mut s.board);
    if let Some(p) = own.projects.iter_mut().find(|p| p.host_id == STUDIO && p.id == ID) {
        *p = serde_json::from_value(more).unwrap_or_default();
    }
    s.set_up_project(STUDIO, ID);
    s.visit(crate::page::Page::Project { host: STUDIO.into(), id: ID.into(), tab });
    let prompts = json!({
        "start_prompt": "Work on the task until it's done, then say what you did.", "review_prompt": "Look for bugs that would reach a person, and for what the tests don't cover.",
        "merge_prompt": "Merge the task's branch once its checks pass.",
    });
    s.reads.put(STUDIO, "host.defaultPrompts", Value::Null, prompts);
    let of = json!({ "project_id": ID });
    s.reads.put(STUDIO, "agentTools.project", of.clone(), tools());
    s.reads.put(STUDIO, "workflows.list", of.clone(), flows());
    s.reads.put(STUDIO, "automations.list", of, automations());
    let options = json!({ "type": "task", "labels": [], "worktree": true });
    let said = "You are the agent of a task on the Huntaway board.\n\nYour task is HE-240, \"The task's title\". You work in a git worktree of your own.\n\nWhen you finish, end with a short summary of what you did.";
    s.reads.put(
        STUDIO,
        "projects.systemPrompt",
        json!({ "id": ID, "options": options }),
        json!({ "text": said, "runtime": "claude", "permission_mode": "acceptEdits" }),
    );
}

/// Two of the board's own workflows, one of them off.
fn flows() -> Value {
    let one = |id: &str, name: &str, on: bool, of: usize| json!({ "id": id, "name": name, "enabled": on, "graph": (PRESETS[of].graph)(&Source::default()) });
    json!([one("w-1", "Work, pull request and review", true, 1), one("w-2", "Summarise, then a skill", false, 3)])
}

/// Its workflows.
pub fn workflows(s: &mut State) {
    on(s, Tab::Workflows);
}

/// One of them on its canvas, with a step that reviews picked.
pub fn workflow(s: &mut State) {
    workflows(s);
    project::workflows::begin(s, STUDIO, ID, &PRESETS[1]);
    project::workflows::pick(s, "reviewer");
}

/// Its first column, which says what the agent is sent.
pub fn workflow_column(s: &mut State) {
    workflows(s);
    project::workflows::begin(s, STUDIO, ID, &PRESETS[0]);
}

/// Values wired into one another and into a step, a name being written in one.
pub fn workflow_values(s: &mut State) {
    workflows(s);
    project::workflows::begin(s, STUDIO, ID, &PRESETS[6]);
    let steps = json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "manual", "x": 20, "y": 20 },
            { "id": "task1", "kind": "task", "x": 20, "y": 120 },
            { "id": "notes", "kind": "text", "label": "House rules", "text": "Say what a person would see first.", "x": 20, "y": 330 },
            { "id": "compose1", "kind": "compose", "template": "{{what}}\n\n{{rules}}", "x": 270, "y": 200 },
            { "id": "ab1", "kind": "split", "weights": [70, 30], "x": 270, "y": 20 },
            { "id": "writer", "kind": "agent", "name": "Writer", "prompt": "", "output": "text", "skills": ["tldr"], "tab": "Notes", "x": 520, "y": 60 },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "ab1" }, { "from": "ab1", "port": "a", "to": "writer" },
            { "from": "task1", "port": "description", "to": "compose1", "input": "what" }, { "from": "notes", "port": "text", "to": "compose1", "input": "rules" },
            { "from": "compose1", "port": "text", "to": "writer", "input": "prompt" },
        ],
    });
    project::workflows::put(s, steps);
    project::workflows::pick(s, "compose1");
    project::workflows::write_in(s, "template", "{{what}}\n\n{{rules}}\n\nFor {{ta");
}

/// The paths of an A/B test.
pub fn workflow_split(s: &mut State) {
    workflow_values(s);
    project::workflows::pick(s, "ab1");
}

fn tools() -> Value {
    let skill = |id: &str, name: &str, about: &str, enabled: bool, source: Option<&str>| json!({ "id": id, "name": name, "description": about, "content": format!("---\nname: {name}\ndescription: {about}\n---\n\n# {name}\n"), "enabled": enabled, "source_id": source, "builtin": false });
    let from = |name: &str, source: &str| json!({ "name": name, "source": source });
    json!({
        "skills": [skill("o-1", "tldr", "This project's own way to say what changed.", true, None), skill("o-2", "release", "Cut a release.", false, None)],
        "mcp_servers": [{ "id": "o-3", "name": "database", "config": { "type": "stdio", "command": "db-mcp", "args": ["--read-only"] }, "enabled": true, "auto_allow": false }],
        "disabled_skills": ["pdf"], "disabled_mcp_servers": [],
        "seen": { "claude": { "at": ago(40), "skills": [from("pdf", "plugin"), from("code-review", "bundled")], "mcp_servers": [{ "name": "claude.ai Gmail", "status": "needs-auth" }] } },
        "global_skills": [skill("k-1", "release-notes", "Write the notes of a release.", true, None), skill("k-2", "tldr", "Say what a change does in three lines.", true, Some("src-1"))],
        "global_mcp_servers": [{ "id": "m-1", "name": "github", "config": { "type": "stdio", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"] }, "enabled": true, "auto_allow": true }],
        "skill_sources": [{ "id": "src-1", "url": "https://github.com/example/skills", "name": "example/skills" }],
        "profile_switches": { "k-1": true, "k-2": true }, "project_switches": { "m-1": true },
    })
}

/// Those of a project, as `automations.list` answers.
fn automations() -> Value {
    let mut all = routines::routines();
    let make = |i: usize, name: &str, action: Value, more: Value| {
        let mut one = all["automations"][i].clone();
        (one["project_id"], one["name"], one["action"]) = (ID.into(), name.into(), action);
        for (key, value) in more.as_object().into_iter().flatten() {
            one[key] = value.clone();
        }
        one
    };
    let creates = |title: &str, start: bool| json!({ "kind": "create_task", "title": title, "description": "", "labels": [], "model": "sonnet", "effort": "high", "status": "todo", "start": start });
    let made = json!({ "id": "r5", "source": "schedule", "status": "ok", "detail": "HE-168", "task_id": "t-168", "created_at": ago(465), "count": 1 });
    let own = json!([
        make(0, "Dependencies", creates("Update dependencies", true), json!({ "last_run": made })),
        make(1, "Nudge", json!({ "kind": "send_to_task", "task_id": TASK, "message": "How is it going?" }), json!({ "last_run": null })),
        make(2, "Issue triage", creates("Triage {{body.issue.title}}", false), json!({ "enabled": true })),
    ]);
    all["automations"] = own;
    all
}

pub(super) fn general(s: &mut State) {
    on(s, Tab::General);
}

/// The same, with a folder and a group that aren't saved.
pub(super) fn changed(s: &mut State) {
    general(s);
    crate::project::write(s, "repo_path", "/home/me/work/huntaway");
    crate::project::write(s, "key", "HWA");
    crate::project::write(s, "setup_script", "pnpm install");
    crate::project::regroup(s, Named::of("Services"));
}

pub(super) fn agents(s: &mut State) {
    on(s, Tab::Agents);
}

pub(super) fn all_tools(s: &mut State) {
    on(s, Tab::Tools);
}

pub(super) fn worktrees(s: &mut State) {
    on(s, Tab::Worktrees);
}

pub(super) fn prompts(s: &mut State) {
    on(s, Tab::Prompts);
}

pub(super) fn review(s: &mut State) {
    on(s, Tab::Review);
}

pub(super) fn pull_requests(s: &mut State) {
    on(s, Tab::PullRequests);
}

pub(super) fn does(s: &mut State) {
    on(s, Tab::Automations);
}

pub(super) fn scripts(s: &mut State) {
    on(s, Tab::Scripts);
}

/// A delivery to its webhook, that was answered.
pub(super) fn delivery(s: &mut State) {
    does(s);
    let had = json!({ "latest_delivery": { "event": "issues", "body": { "action": "opened", "issue": { "number": 12, "title": "It's slow" } } }, "runs": [] });
    s.reads.put(STUDIO, "automations.runs", json!({ "id": routines::HOOK }), had);
    if let Ok(a) = serde_json::from_value(automations()["automations"][2].clone()) {
        crate::automations::test::begin(s, STUDIO, &a);
    }
}

/// Adding one, from a folder of the host.
pub(super) fn add(s: &mut State) {
    profiles::list(s);
    s.visit(crate::page::Page::Board);
    let dir = |name: &str, is_git: bool| json!({ "name": name, "path": format!("/home/me/{name}"), "is_git": is_git, "hidden": name.starts_with('.') });
    let entries = json!([dir(".config", false), dir("code", false), dir("codex-tools", true), dir("notes", true), dir("work", false)]);
    let home = json!({ "path": "/home/me", "parent": "/home", "exists": true, "is_git": false, "entries": entries });
    s.reads.put(STUDIO, "host.listDirs", json!({}), home.clone());
    s.reads.put(STUDIO, "host.listDirs", json!({ "path": "/home/me/" }), home);
    let repo = |name: &str, more: Value| {
        let mut one = json!({ "full_name": format!("sam-studio/{name}"), "name": name, "private": false, "fork": false, "archived": false, "description": null, "pushed_at": ago(90) });
        for (key, value) in more.as_object().into_iter().flatten() {
            one[key] = value.clone();
        }
        one
    };
    let repos = json!([
        repo("huntaway", json!({ "private": true, "description": "A board for agents" })),
        repo("rune-notes", json!({ "fork": true })),
        repo("old-site", json!({ "archived": true, "description": "The site as it was" })),
    ]);
    s.reads.put(STUDIO, "profiles.githubRepos", json!({ "account": "sam-studio" }), json!({ "account": "sam-studio", "repos": repos, "error": null }));
    crate::add_project::begin(s);
    crate::add_project::look_in(s, "/home/me/");
}

/// The same, from GitHub.
pub(super) fn clone(s: &mut State) {
    s.prefs.add_from = crate::add_project::Source::Github;
    add(s);
}

/// On a host that doesn't have the profile, with a repository made for it.
pub(super) fn add_new(s: &mut State) {
    add(s);
    crate::add_project::elsewhere(s, LAPTOP);
    let home = json!({ "path": "/Users/me", "parent": "/Users", "exists": true, "is_git": false, "entries": [] });
    s.reads.put(LAPTOP, "host.listDirs", json!({}), home.clone());
    s.reads.put(LAPTOP, "host.listDirs", json!({ "path": "/Users/me/" }), home);
    crate::add_project::look_in(s, "/Users/me/rune-notes");
}
