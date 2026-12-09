//! `AgentTools.test.ts`' cases, on a board in memory (tasks inserted as rows; a deletion is the folder's removal,
//! which the server does when a task goes).

use std::cell::Cell;
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    AgentToolSwitch, McpServerInput, ProjectAgentToolsPatch, SkillInput, SwitchScope, Task,
    TaskKind, TaskType,
};
use huntaway_store::rows::{profile, project, task};
use serde_json::json;

use super::*;
use crate::agent_tools::builtin::{BuiltinSkills, builtin_id};
use crate::claude::access::tool_prefix;

pub fn md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n")
}

pub struct Board {
    pub db: Arc<Db>,
    pub tools: AgentTools,
    pub dir: tempfile::TempDir,
    n: Cell<i64>,
}

impl Board {
    pub fn new(builtins: bool) -> Board {
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let dir = tempfile::tempdir().unwrap();
        let skills = if builtins {
            BuiltinSkills::read(None, false)
        } else {
            BuiltinSkills::default()
        };
        let tools = AgentTools::new(
            db.clone(),
            dir.path().join("data"),
            dir.path().join("home"),
            Git::default(),
            skills,
        );
        Board {
            db,
            tools,
            dir,
            n: Cell::new(0),
        }
    }

    /// A task's `/` menu (none of these tasks is a Codex's, whose skills are asked for).
    fn menu_of(&self, id: &str) -> R<TaskSkills> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(self.tools.task_skills(id))
    }

    pub fn root(&self) -> String {
        self.dir.path().display().to_string()
    }

    pub fn profile(&self, name: &str) -> String {
        let id = format!("profile-{name}");
        let n = self.next();
        self.db
            .tx(|tx| -> huntaway_store::Result<()> {
                profile::insert(
                    tx,
                    &profile::ProfileRow::new(&id, name, format!("2026-01-01T00:00:{n:02}.000Z")),
                )
            })
            .unwrap();
        id
    }

    pub fn project(&self, profile_id: &str, name: &str) -> String {
        let id = format!("project-{name}");
        let repo = format!("{}/{name}", self.root());
        let key = name.to_uppercase().chars().take(3).collect::<String>();
        self.db
            .tx(|tx| -> huntaway_store::Result<()> {
                project::insert(
                    tx,
                    &project::ProjectRow::new(
                        &id,
                        profile_id,
                        name,
                        key,
                        &repo,
                        format!("{repo}/scratch"),
                        format!("{repo}/worktrees"),
                        "2026-01-01T00:00:00.000Z",
                    ),
                )
            })
            .unwrap();
        id
    }

    fn next(&self) -> i64 {
        self.n.set(self.n.get() + 1);
        self.n.get()
    }

    /// A task row, changed by `f` before it's inserted.
    pub fn task(&self, profile_id: &str, title: &str, f: impl FnOnce(&mut task::TaskRow)) -> Task {
        let n = self.next();
        let id = format!("t-{title}-{n}");
        let mut row = task::TaskRow::new(&id, profile_id, title, "2026-01-01T00:00:00.000Z");
        row.number = n + 100;
        f(&mut row);
        self.db
            .tx(|tx| -> huntaway_store::Result<()> { task::insert(tx, &row) })
            .unwrap();
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, &id))
            .unwrap()
            .unwrap()
    }

    pub fn in_project(&self, profile_id: &str, project_id: &str, title: &str) -> Task {
        self.task(profile_id, title, |t| {
            t.project_id = Some(project_id.into())
        })
    }

    pub fn exec(&self, sql: &str) {
        self.db
            .tx(|tx| -> rusqlite::Result<()> { tx.execute_batch(sql) })
            .unwrap();
    }
}

fn written(dir: Option<&str>) -> Vec<String> {
    let Some(dir) = dir else { return vec![] };
    let mut names = super::super::files::list(&format!("{dir}/.claude/skills"));
    names.sort();
    names
}

fn content(text: &str) -> SkillInput {
    SkillInput {
        content: Some(text.into()),
        enabled: None,
    }
}

fn enabled(on: bool) -> SkillInput {
    SkillInput {
        content: None,
        enabled: Some(on),
    }
}

fn switch(scope: SwitchScope, id: &str, item: Option<&str>, on: Option<bool>) -> AgentToolSwitch {
    AgentToolSwitch {
        scope,
        scope_id: id.into(),
        item_id: item.map(|i| Some(i.to_owned())),
        source_id: None,
        enabled: on,
    }
}

fn server(name: &str, config: serde_json::Value, auto: bool) -> McpServerInput {
    McpServerInput {
        name: Some(name.into()),
        config: Some(config),
        enabled: None,
        auto_allow: Some(auto),
    }
}

fn keys(run: &RunTools) -> Vec<&str> {
    run.mcp_servers.keys().map(String::as_str).collect()
}

fn is_not_found<A: std::fmt::Debug>(r: R<A>) -> bool {
    matches!(r, Err(ToolError::NotFound { .. }))
}

fn is_invalid<A: std::fmt::Debug>(r: R<A>) -> bool {
    matches!(r, Err(ToolError::Invalid(_)))
}

fn is_conflict<A: std::fmt::Debug>(r: R<A>) -> bool {
    matches!(r, Err(ToolError::Conflict(_)))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn global_ones_follow_the_profile_unless_the_project_overrides() {
    let b = Board::new(false);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    let other = b.project(&profile, "b");
    let on = t.add_skill(None, &content(&md("on", "d"))).unwrap();
    let off = t.add_skill(None, &content(&md("off", "d"))).unwrap();
    t.add_skill(Some(&project), &content(&md("own", "d")))
        .unwrap();
    t.set_switch(&switch(
        SwitchScope::Profile,
        &profile,
        Some(&on.id),
        Some(true),
    ))
    .unwrap();
    t.set_switch(&switch(
        SwitchScope::Project,
        &other,
        Some(&on.id),
        Some(false),
    ))
    .unwrap();
    t.set_switch(&switch(
        SwitchScope::Project,
        &other,
        Some(&off.id),
        Some(true),
    ))
    .unwrap();
    let a = b.in_project(&profile, &project, "A");
    let bt = b.in_project(&profile, &other, "B");
    let run_a = t.for_run(&a);
    assert_eq!(written(run_a.skills_dir.as_deref()), ["on", "own"]);
    assert_eq!(written(t.for_run(&bt).skills_dir.as_deref()), ["off"]);
    let mine = t
        .add_skill(Some(&project), &content(&md("on", "mine")))
        .unwrap();
    t.for_run(&a);
    let dir = run_a.skills_dir.clone().unwrap();
    assert_eq!(
        read(&format!("{dir}/.claude/skills/on/SKILL.md")),
        md("on", "mine")
    );
    t.update_skill(Some(&project), &mine.id, &enabled(false))
        .unwrap();
    t.for_run(&a);
    assert_eq!(
        read(&format!("{dir}/.claude/skills/on/SKILL.md")),
        md("on", "d")
    );
    t.set_switch(&switch(SwitchScope::Project, &other, Some(&on.id), None))
        .unwrap();
    assert_eq!(written(t.for_run(&bt).skills_dir.as_deref()), ["off", "on"]);
    t.remove_skill(None, &off.id).unwrap();
    let left = b.db.read(|c| rows::switches(c, "project", &other)).unwrap();
    assert!(!left.iter().any(|(i, _)| *i == off.id));
    let view = t.project(&other).unwrap();
    assert_eq!(
        view.profile_switches.into_iter().collect::<Vec<_>>(),
        [(on.id.clone(), true)]
    );
    assert_eq!(
        view.global_skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["on"]
    );
    assert_eq!(
        t.global().unwrap().profile_switches[&profile]
            .clone()
            .into_iter()
            .collect::<Vec<_>>(),
        [(on.id.clone(), true)]
    );
    assert!(is_not_found(t.set_switch(&switch(
        SwitchScope::Profile,
        &profile,
        Some("missing"),
        Some(true)
    ))));
    assert!(is_not_found(t.set_switch(&switch(
        SwitchScope::Profile,
        "nobody",
        Some(&on.id),
        Some(true)
    ))));
    assert!(is_invalid(t.set_switch(&switch(
        SwitchScope::Profile,
        &profile,
        None,
        Some(true)
    ))));
}

#[test]
fn checks_names_and_configs() {
    let b = Board::new(false);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    let p = Some(project.as_str());
    t.add_skill(p, &content(&md("x", "d"))).unwrap();
    assert!(is_conflict(t.add_skill(p, &content(&md("x", "d")))));
    t.add_skill(None, &content(&md("x", "d"))).unwrap();
    assert!(is_invalid(t.add_skill(None, &content("# no"))));
    let s = t
        .add_server(p, &server(" search ", json!({"url": "https://s"}), true))
        .unwrap();
    assert_eq!(s.name, "search");
    assert_eq!(
        s.config.r#type,
        Some(huntaway_protocol::contracts::McpServerConfigType::Http)
    );
    assert!(is_conflict(t.add_server(
        p,
        &server("search", json!({"url": "https://s"}), false)
    )));
    assert!(is_invalid(t.add_server(
        p,
        &server("huntaway", json!({"url": "https://s"}), false)
    )));
    assert!(is_invalid(
        t.add_server(p, &server("y", json!({"type": "stdio"}), false))
    ));
    let off = McpServerInput {
        name: None,
        config: None,
        enabled: Some(false),
        auto_allow: None,
    };
    let updated = t.update_server(p, &s.id, &off).unwrap();
    assert!(!updated.enabled);
    assert!(updated.auto_allow);
    assert!(is_not_found(t.update_server(None, &s.id, &off)));
    let view = t
        .update_project(
            &project,
            &ProjectAgentToolsPatch {
                disabled_skills: Some(vec![" pdf ".into(), "pdf".into(), "plug:x".into()]),
                disabled_mcp_servers: Some(vec!["claude.ai Gmail".into()]),
            },
        )
        .unwrap();
    assert_eq!(view.disabled_skills, ["pdf", "plug:x"]);
    assert!(is_invalid(t.update_project(
        &project,
        &ProjectAgentToolsPatch {
            disabled_skills: Some(vec!["two words".into()]),
            disabled_mcp_servers: None
        }
    )));
    assert!(is_invalid(t.update_project(
        &project,
        &ProjectAgentToolsPatch {
            disabled_skills: None,
            disabled_mcp_servers: Some(vec!["huntaway".into()])
        }
    )));
    assert!(is_not_found(t.project("missing")));
    t.remove_server(p, &s.id).unwrap();
    assert!(is_not_found(t.remove_server(p, &s.id)));
}

#[test]
fn gives_a_run_its_servers_and_what_the_project_turns_off() {
    let b = Board::new(false);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    let p = Some(project.as_str());
    t.add_server(p, &server("docs", json!({"url": "https://d"}), false))
        .unwrap();
    t.add_server(p, &server("search", json!({"command": "s"}), true))
        .unwrap();
    let google = t
        .add_server(None, &server("google", json!({"command": "uvx"}), false))
        .unwrap();
    t.set_switch(&switch(
        SwitchScope::Profile,
        &profile,
        Some(&google.id),
        Some(true),
    ))
    .unwrap();
    t.update_project(
        &project,
        &ProjectAgentToolsPatch {
            disabled_skills: Some(vec!["pdf".into()]),
            disabled_mcp_servers: Some(vec!["claude.ai Gmail".into()]),
        },
    )
    .unwrap();
    b.exec(&format!(
        r#"UPDATE project_agent_tools SET disabled_skills = '["pdf","two words"]' WHERE project_id = '{project}'"#
    ));
    let task = b.in_project(&profile, &project, "A");
    let run = t.for_run(&task);
    assert_eq!(keys(&run), ["docs", "search"]);
    assert_eq!(run.allowed, [tool_prefix("search")]);
    assert_eq!(run.disallowed, ["Skill(pdf)", "mcp__claude_ai_Gmail"]);
    assert_eq!(run.skills_dir, None);
    let step = b.task(&profile, "step", |r| {
        r.project_id = Some(project.clone());
        r.kind = huntaway_store::rows::json::TaskKind::Review;
        r.task_type = Some(huntaway_store::rows::json::TaskType::Workflow);
        r.parent_id = Some(task.id.clone());
    });
    b.exec(&format!(
        r#"INSERT INTO thread_tools (task_id, disabled_mcp_servers) VALUES ('{}', '["docs"]')"#,
        step.id
    ));
    let step_run = t.for_run(&step);
    assert_eq!(keys(&step_run), ["search"]);
    assert!(step_run.disallowed.contains(&"mcp__docs".to_owned()));
    assert_eq!(keys(&t.for_run(&task)), ["docs", "search"]);
}

#[test]
fn a_profiles_assistant_gets_the_global_tools_its_profile_switches_on() {
    let b = Board::new(false);
    let t = &b.tools;
    let me = b.profile("me");
    let other = b.profile("other");
    let skill = |name: &str| {
        t.add_skill(None, &content(&md(name, &format!("d {name}"))))
            .unwrap()
    };
    let srv = |name: &str, auto: bool| {
        t.add_server(
            None,
            &server(
                name,
                json!({"type": "http", "url": format!("https://{name}.example")}),
                auto,
            ),
        )
        .unwrap()
    };
    let on = skill("on");
    let off = skill("off");
    skill("unset");
    let probe = srv("probe", true);
    let quiet = srv("quiet", false);
    let set = |scope: &str, item: &str, v: bool| {
        t.set_switch(&switch(SwitchScope::Profile, scope, Some(item), Some(v)))
            .unwrap()
    };
    set(&me, &on.id, true);
    set(&me, &off.id, false);
    set(&me, &probe.id, true);
    set(&me, &quiet.id, false);
    set(&other, &off.id, true);
    set(&other, &quiet.id, true);
    let assistant = |p: &str, title: &str| {
        b.task(p, title, |r| {
            r.task_type = Some(huntaway_store::rows::json::TaskType::Assistant)
        })
    };
    let mine = assistant(&me, "assistant");
    let mut run = t.for_run(&mine);
    assert_eq!(keys(&run), ["probe"]);
    assert_eq!(run.allowed, [tool_prefix("probe")]);
    assert!(run.disallowed.is_empty());
    let own_dir = format!("{}/data/profiles/{me}/agent", b.root());
    assert_eq!(run.skills_dir.as_deref(), Some(own_dir.as_str()));
    assert_eq!(written(run.skills_dir.as_deref()), ["on"]);
    let routine = b.task(&me, "routine", |r| {
        r.task_type = Some(huntaway_store::rows::json::TaskType::Routine);
        r.parent_id = Some(mine.id.clone());
    });
    let theirs = t.for_run(&routine);
    assert_eq!(keys(&theirs), ["probe"]);
    assert_eq!(theirs.skills_dir, run.skills_dir);
    let dir = run.skills_dir.clone();
    set(&me, &on.id, false);
    run = t.for_run(&mine);
    assert_eq!(run.skills_dir, None);
    assert!(written(dir.as_deref()).is_empty());
    set(&me, &on.id, true);
    t.update_skill(None, &on.id, &enabled(false)).unwrap();
    assert_eq!(t.for_run(&mine).skills_dir, None);
    t.update_skill(None, &on.id, &enabled(true)).unwrap();
    let their_assistant = assistant(&other, "theirs");
    run = t.for_run(&their_assistant);
    assert_eq!(keys(&run), ["quiet"]);
    assert_eq!(written(run.skills_dir.as_deref()), ["off"]);
    let scratch = b.task(&me, "Ask", |_| {});
    run = t.for_run(&scratch);
    assert!(run.mcp_servers.is_empty() && run.skills_dir.is_none());
    let menu: Vec<String> = b
        .menu_of(&mine.id)
        .unwrap()
        .skills
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(menu.contains(&"on".to_owned()), "{menu:?}");
    assert!(!menu.contains(&"off".to_owned()) && !menu.contains(&"unset".to_owned()));
}

fn init(skills: &[&str], servers: Option<serde_json::Value>) -> InitTools {
    InitTools {
        skills: Some(json!(skills)),
        mcp_servers: servers,
    }
}

fn record(b: &Board, task: &str, i: &InitTools) {
    b.db.tx(|tx| b.tools.record_seen(tx, task, i)).unwrap();
}

fn seen_skills(b: &Board, project: &str) -> Vec<String> {
    b.db.read(|c| AgentTools::overrides(c, project))
        .unwrap()
        .seen[""]
        .skills
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

#[test]
fn leaves_board_skills_turned_off_renamed_or_deleted_since_out_of_the_menu() {
    let b = Board::new(false);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    let other = b.project(&profile, "b");
    let p = Some(project.as_str());
    let own = t.add_skill(p, &content(&md("own", "d"))).unwrap();
    let renamed = t.add_skill(p, &content(&md("renamed", "d"))).unwrap();
    let disabled = t.add_skill(p, &content(&md("disabled", "d"))).unwrap();
    let global = t.add_skill(None, &content(&md("global", "d"))).unwrap();
    t.add_skill(None, &content(&md("never-on", "d"))).unwrap();
    t.add_skill(Some(&other), &content(&md("global", "d")))
        .unwrap();
    for pr in [&project, &other] {
        t.set_switch(&switch(
            SwitchScope::Project,
            pr,
            Some(&global.id),
            Some(true),
        ))
        .unwrap();
    }
    let task_a = b.in_project(&profile, &project, "A");
    let task_b = b.in_project(&profile, &other, "B");
    let reported = ["own", "renamed", "disabled", "global", "external"];
    record(
        &b,
        &task_a.id,
        &init(
            &reported,
            Some(
                json!([{"name": "huntaway"}, {"name": "claude.ai Gmail", "status": "needs-auth"}]),
            ),
        ),
    );
    record(&b, &task_b.id, &init(&reported, None));
    let menu = |id: &str| -> Vec<String> {
        b.menu_of(id)
            .unwrap()
            .skills
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    assert_eq!(
        menu(&task_a.id),
        ["disabled", "external", "global", "own", "renamed"]
    );
    let seen =
        b.db.read(|c| AgentTools::overrides(c, &project))
            .unwrap()
            .seen[""]
            .clone();
    assert_eq!(
        seen.mcp_servers
            .iter()
            .map(|s| s.name.clone().unwrap())
            .collect::<Vec<_>>(),
        ["claude.ai Gmail"]
    );
    assert_eq!(
        seen.board_skills.unwrap(),
        ["disabled", "own", "renamed", "global"]
    );
    t.update_skill(p, &disabled.id, &enabled(false)).unwrap();
    t.update_skill(p, &renamed.id, &content(&md("new-name", "d")))
        .unwrap();
    assert_eq!(menu(&task_a.id), ["external", "global", "new-name", "own"]);
    t.remove_skill(p, &own.id).unwrap();
    t.remove_skill(p, &disabled.id).unwrap();
    t.remove_skill(None, &global.id).unwrap();
    assert_eq!(menu(&task_a.id), ["external", "new-name"]);
    assert_eq!(seen_skills(&b, &project), ["external"]);
    assert_eq!(
        menu(&task_b.id),
        ["disabled", "external", "global", "own", "renamed"]
    );
}

#[test]
fn gives_a_review_thread_its_own_skills_in_a_folder_of_its_own() {
    let b = Board::new(false);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    t.add_skill(Some(&project), &content(&md("own", "d")))
        .unwrap();
    t.add_skill(None, &content(&md("audit", "d"))).unwrap();
    let task = b.in_project(&profile, &project, "A");
    let review = b.task(&profile, "review", |r| {
        r.project_id = Some(project.clone());
        r.kind = huntaway_store::rows::json::TaskKind::Review;
        r.parent_id = Some(task.id.clone());
    });
    b.exec(&format!(
        r#"INSERT INTO thread_tools (task_id, skills) VALUES ('{}', '["audit"]')"#,
        review.id
    ));
    let run = t.for_run(&review);
    let dir = run.skills_dir.clone().unwrap();
    assert!(
        dir.ends_with(&format!("/agent-threads/{}", review.id)),
        "{dir}"
    );
    assert_eq!(written(Some(&dir)), ["audit", "own"]);
    assert_eq!(written(t.for_run(&task).skills_dir.as_deref()), ["own"]);
    record(&b, &review.id, &init(&["audit", "own"], None));
    assert_eq!(seen_skills(&b, &project), ["own"]);
    t.remove_thread_skills(&ThreadSkillsOwner::Project(project.clone()), &review.id);
    assert!(!std::path::Path::new(&dir).exists());
}

fn learning(b: &Board, profile: &str, project: Option<&str>) -> Task {
    b.task(profile, "learn", |r| {
        r.project_id = project.map(str::to_owned);
        r.task_type = Some(huntaway_store::rows::json::TaskType::Learning);
        r.learning_subject_id = Some("s1".into());
    })
}

#[test]
fn gives_every_learning_thread_the_built_in_skills() {
    let b = Board::new(true);
    let t = &b.tools;
    let profile = b.profile("p");
    let project = b.project(&profile, "p-a");
    let guide = builtin_id("learning-guide");
    let quiz = builtin_id("learning-quiz");
    let listed = t.global().unwrap().skills;
    assert_eq!(
        listed
            .iter()
            .map(|s| (s.id.clone(), s.name.as_str(), s.builtin))
            .collect::<Vec<_>>(),
        [
            (guide.clone(), "learning-guide", Some(true)),
            (quiz.clone(), "learning-quiz", Some(true))
        ]
    );
    assert_eq!(
        t.project(&project)
            .unwrap()
            .global_skills
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>(),
        [guide.clone(), quiz.clone()]
    );
    assert!(is_invalid(t.update_skill(
        None,
        &quiz,
        &content(&md("learning-quiz", "d"))
    )));
    assert!(is_invalid(t.remove_skill(None, &quiz)));
    let task = b.in_project(&profile, &project, "A");
    let learn = learning(&b, &profile, Some(&project));
    assert_eq!(learn.task_type, Some(TaskType::Learning));
    let run = t.for_run(&learn);
    let dir = run.skills_dir.clone().unwrap();
    assert!(
        dir.ends_with(&format!("/agent-threads/{}", learn.id)),
        "{dir}"
    );
    assert_eq!(written(Some(&dir)), ["learning-guide", "learning-quiz"]);
    assert!(
        std::path::Path::new(&format!("{dir}/.claude/skills/learning-guide/checklist.md")).exists()
    );
    assert_eq!(t.for_run(&task).skills_dir, None);
    let names = |id: &str| -> Vec<String> {
        b.menu_of(id)
            .unwrap()
            .skills
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    assert_eq!(names(&learn.id), ["learning-guide", "learning-quiz"]);
    assert!(names(&task.id).is_empty());
    record(
        &b,
        &learn.id,
        &init(&["learning-guide", "learning-quiz", "elsewhere"], None),
    );
    assert_eq!(seen_skills(&b, &project), ["elsewhere"]);
    t.set_switch(&switch(
        SwitchScope::Profile,
        &profile,
        Some(&quiz),
        Some(true),
    ))
    .unwrap();
    assert_eq!(
        written(t.for_run(&task).skills_dir.as_deref()),
        ["learning-quiz"]
    );
    t.set_switch(&switch(
        SwitchScope::Project,
        &project,
        Some(&quiz),
        Some(false),
    ))
    .unwrap();
    assert_eq!(t.for_run(&task).skills_dir, None);
    assert_eq!(
        written(t.for_run(&learn).skills_dir.as_deref()),
        ["learning-guide", "learning-quiz"]
    );
    t.add_skill(None, &content(&md("learning-quiz", "mine")))
        .unwrap();
    assert_eq!(
        t.global()
            .unwrap()
            .skills
            .iter()
            .map(|s| (s.name.as_str(), s.builtin == Some(true)))
            .collect::<Vec<_>>(),
        [("learning-quiz", false), ("learning-guide", true)]
    );
    t.add_skill(
        Some(&project),
        &content(&md("learning-guide", "the project's")),
    )
    .unwrap();
    let again = t.for_run(&learn).skills_dir.unwrap();
    assert!(
        read(&format!("{again}/.claude/skills/learning-quiz/SKILL.md"))
            .contains("description: mine")
    );
    assert!(
        read(&format!("{again}/.claude/skills/learning-guide/SKILL.md"))
            .contains("description: the project's")
    );
    assert!(
        !std::path::Path::new(&format!(
            "{again}/.claude/skills/learning-guide/checklist.md"
        ))
        .exists()
    );
    t.remove_thread_skills(&ThreadSkillsOwner::Project(project.clone()), &learn.id);
    assert!(!std::path::Path::new(&dir).exists());
}

#[test]
fn gives_a_learning_thread_in_no_project_the_built_in_skills_and_its_profiles() {
    let b = Board::new(true);
    let t = &b.tools;
    let profile = b.profile("p");
    let learn = learning(&b, &profile, None);
    let scratch = b.task(&profile, "ask", |r| {
        r.task_type = Some(huntaway_store::rows::json::TaskType::Scratch)
    });
    let docs = t
        .add_server(None, &server("docs", json!({"url": "https://d"}), true))
        .unwrap();
    let google = t
        .add_server(None, &server("google", json!({"command": "uvx"}), false))
        .unwrap();
    let mine = t.add_skill(None, &content(&md("pdf", "d"))).unwrap();
    let run = t.for_run(&learn);
    let dir = run.skills_dir.clone().unwrap();
    assert_eq!(
        dir,
        format!(
            "{}/data/profiles/{profile}/agent-threads/{}",
            b.root(),
            learn.id
        )
    );
    assert_eq!(written(Some(&dir)), ["learning-guide", "learning-quiz"]);
    assert!(run.mcp_servers.is_empty());
    assert_eq!(
        b.menu_of(&learn.id)
            .unwrap()
            .skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["learning-guide", "learning-quiz"]
    );
    for item in [&docs.id, &google.id, &mine.id] {
        t.set_switch(&switch(
            SwitchScope::Profile,
            &profile,
            Some(item),
            Some(true),
        ))
        .unwrap();
    }
    let on = t.for_run(&learn);
    assert_eq!(keys(&on), ["docs"]);
    assert_eq!(on.allowed, [tool_prefix("docs")]);
    assert_eq!(
        written(on.skills_dir.as_deref()),
        ["learning-guide", "learning-quiz", "pdf"]
    );
    assert_eq!(t.for_run(&scratch), RunTools::default());
    assert_eq!(scratch.kind, TaskKind::Task);
    t.remove_thread_skills(&ThreadSkillsOwner::Profile(profile.clone()), &learn.id);
    assert!(!std::path::Path::new(&dir).exists());
}

mod sources;
