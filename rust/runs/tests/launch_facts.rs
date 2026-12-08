//! What `LaunchFacts` launches a run with, on a database in memory and a temp data folder (the cases of
//! apps/server/src/runs/LaunchFacts.ts that need no worktree to be set up; SetRuns.test.ts's grants): the config
//! folder a thread's first run takes, a stack's own thread's levels' worktrees, a set's lead's grants of its
//! followers' worktrees (Claude's `--add-dir`s, Codex's writable roots), and a launch waiting for its project's folder
//! to move. Setting up the followers' worktrees is tests/parity/runs-flow.sh's (`--sets`), on real repositories.

mod common;

use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use common::{AT, BOOT};
use huntaway_agents::prompts::Prompts;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_runs::dir::RunDir;
use huntaway_runs::hooks::NoBackground;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, NoRules, Prepared};
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::{NewRun, Run, RunKind};
use huntaway_store::rows::run as run_rows;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::Threads;

struct T {
    tmp: tempfile::TempDir,
    db: Arc<Db>,
    repo: RunRepo,
    facts: LaunchFacts,
}

fn t() -> T {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    let dir = Arc::new(RunDir::with_boot(
        tmp.path().join("runs"),
        Some(BOOT.into()),
        "0.1.0",
    ));
    let threads = Arc::new(Threads::new(db.clone(), BOOT, Arc::new(NoTaskEvents)));
    let prompts = Arc::new(Prompts::new(db.clone(), tmp.path(), tmp.path(), None));
    let facts = LaunchFacts::new(
        db.clone(),
        dir.clone(),
        threads,
        prompts,
        Arc::new(AgentRequests::new(dir)),
        Arc::new(NoBackground),
        None,
        None,
        Arc::new(NoRules),
        LaunchConfig {
            claude_bin: "claude".into(),
            codex_bin: "codex".into(),
            exe: Some("/opt/huntaway/bin/huntaway".into()),
            home: tmp.path().to_path_buf(),
            data_root: tmp.path().to_path_buf(),
            tmp_dir: tmp.path().to_path_buf(),
            task_tmp_root: Some(tmp.path().join("task-tmp")),
            port: Arc::new(AtomicU16::new(1)),
            token: "token".into(),
            host_name: "host".into(),
        },
    );
    let repo = RunRepo::new(db.clone());
    let t = T {
        tmp,
        db,
        repo,
        facts,
    };
    t.sql(&format!(
        "INSERT INTO agent_configs (id, name, config_dir, created_at, agent) VALUES
           ('claude', 'Claude', '/conf/claude', '{AT}', 'claude'),
           ('codex', 'Codex', '/conf/codex', '{AT}', 'codex');
         INSERT INTO profiles (id, name, created_at, claude_config_ids) VALUES ('p', 'p', '{AT}', '[\"claude\"]');"
    ));
    t
}

impl T {
    fn sql(&self, statement: &str) {
        self.db
            .tx(|tx| tx.execute_batch(statement))
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }

    /// A folder in the temp folder, made.
    fn folder(&self, name: &str) -> String {
        let d = self.tmp.path().join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }

    /// Project `id` (key `key`) of profile "p", its repository a folder of its own.
    fn project(&self, id: &str, key: &str) {
        let repo = self.folder(&format!("repo-{id}"));
        self.sql(&format!(
            "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
               VALUES ('{id}', 'p', '{id}', '{key}', '{repo}', '{repo}/s', '{repo}/w', '{AT}');"
        ));
    }

    /// Task `id` (number `n`) of profile "p" with these extra columns (`col = value, …`, SQL).
    fn task(&self, id: &str, project: Option<&str>, n: i64, extra: &str) {
        let project = project.map_or("NULL".into(), |p| format!("'{p}'"));
        self.sql(&format!(
            "INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at)
               VALUES ('{id}', 'p', {project}, {n}, 'Task {id}', 'in_progress', '{AT}', '{AT}', '{AT}');"
        ));
        if !extra.is_empty() {
            self.sql(&format!("UPDATE tasks SET {extra} WHERE id = '{id}';"));
        }
    }

    fn run(&self, task: &str, kind: RunKind) -> Run {
        self.repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task.into(),
                kind,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap()
    }

    async fn launch(&self, run: &Run) -> Prepared {
        self.facts.launch(run, "Do it").await.unwrap()
    }

    fn row(&self, run: &Run) -> Run {
        self.repo.get(&run.id).unwrap().unwrap()
    }
}

/// The folders `--add-dir` gives a Claude run.
fn add_dirs(p: &Prepared) -> Vec<String> {
    p.spec
        .args
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1].clone())
        .collect()
}

/// A Codex run's writable roots.
fn roots(p: &Prepared) -> Vec<String> {
    p.spec.codex.as_ref().unwrap()["writable_roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

fn env_of<'a>(p: &'a Prepared, name: &str) -> Option<&'a str> {
    p.spec
        .env
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

// ---- the config folder (`configDirOf`) ----

#[tokio::test]
async fn a_threads_first_run_takes_its_configs_folder_and_its_later_runs_keep_it() {
    let t = t();
    t.task("a", None, 1, "");
    let first = t.run("a", RunKind::Prompt);
    let p = t.launch(&first).await;
    // No conversation yet: its config's folder, not the agent's default.
    assert_eq!(p.spec.config_dir.as_deref(), Some("/conf/claude"));
    assert_eq!(env_of(&p, "CLAUDE_CONFIG_DIR"), Some("/conf/claude"));
    assert_eq!(t.row(&first).config_dir.as_deref(), Some("/conf/claude"));
    // Its conversation started there: the next run goes on in the same folder.
    t.sql(&format!(
        "UPDATE runs SET session_id = 's1' WHERE id = '{}'; UPDATE tasks SET session_id = 's1' WHERE id = 'a';",
        first.id
    ));
    let next = t.run("a", RunKind::Prompt);
    let p = t.launch(&next).await;
    assert_eq!(p.spec.config_dir.as_deref(), Some("/conf/claude"));
    assert_eq!(t.row(&next).config_dir.as_deref(), Some("/conf/claude"));
}

#[tokio::test]
async fn a_codex_threads_first_run_takes_its_configs_folder() {
    let t = t();
    t.sql("UPDATE profiles SET claude_config_ids = '[\"codex\"]' WHERE id = 'p';");
    t.task("a", None, 1, "");
    let run = t.run("a", RunKind::Prompt);
    let p = t.launch(&run).await;
    assert!(p.spec.codex.is_some());
    assert_eq!(p.spec.config_dir.as_deref(), Some("/conf/codex"));
    assert_eq!(t.row(&run).config_dir.as_deref(), Some("/conf/codex"));
}

// ---- a stack's own thread (`stackDirs`, HE-105) ----

/// A stack in project "pr" of three levels (S-1 at the bottom, S-2 on it, S-3 on S-2, done), each with a worktree,
/// and its own thread under S-1: the folders of the levels'.
fn stack(t: &T, thread_extra: &str) -> Vec<String> {
    t.project("pr", "S");
    let dirs: Vec<String> = (1..=3).map(|i| t.folder(&format!("wt-{i}"))).collect();
    for (i, d) in dirs.iter().enumerate() {
        let n = i as i64 + 1;
        let on = if n == 1 {
            String::new()
        } else {
            format!(
                ", start_from = '{{\"type\":\"task\",\"task_id\":\"l{}\"}}'",
                n - 1
            )
        };
        let status = if n == 3 { "done" } else { "in_progress" };
        t.task(
            &format!("l{n}"),
            Some("pr"),
            n,
            &format!("worktree_state = 'ready', worktree_path = '{d}', status = '{status}'{on}"),
        );
    }
    t.task(
        "st",
        Some("pr"),
        9,
        &format!("task_type = 'stack', parent_id = 'l1'{thread_extra}"),
    );
    dirs
}

#[tokio::test]
async fn a_stack_threads_claude_run_reads_and_writes_its_open_levels_worktrees() {
    let t = t();
    let dirs = stack(&t, "");
    let p = t.launch(&t.run("st", RunKind::Prompt)).await;
    let given = add_dirs(&p);
    assert!(
        given.contains(&dirs[0]) && given.contains(&dirs[1]),
        "{given:?}"
    );
    // The done level's isn't the stack's any more.
    assert!(!given.contains(&dirs[2]), "{given:?}");
    // Any other thread of the project has none of them.
    let p = t.launch(&t.run("l2", RunKind::Prompt)).await;
    assert!(!add_dirs(&p).contains(&dirs[0]));
}

#[tokio::test]
async fn a_stack_threads_codex_run_has_its_open_levels_worktrees_as_writable_roots() {
    let t = t();
    t.sql("UPDATE profiles SET claude_config_ids = '[\"codex\"]' WHERE id = 'p';");
    let dirs = stack(&t, "");
    let p = t.launch(&t.run("st", RunKind::Prompt)).await;
    let roots = roots(&p);
    assert!(
        roots.contains(&dirs[0]) && roots.contains(&dirs[1]),
        "{roots:?}"
    );
    assert!(!roots.contains(&dirs[2]), "{roots:?}");
}

// ---- a learning thread's other projects (`learningProjects`, HE-138) ----

#[tokio::test]
async fn a_learning_thread_runs_on_its_effort_and_reads_its_subjects_other_projects() {
    let t = t();
    for (p, k) in [("old", "OL"), ("shop", "SH")] {
        t.project(p, k);
    }
    for (thread, subject, projects) in [("plain", "s1", "[]"), ("eff", "s2", r#"["old","shop"]"#)] {
        t.task(
            thread,
            None,
            1,
            &format!("task_type = 'learning', learning_subject_id = '{subject}'"),
        );
        t.sql(&format!(
            "INSERT INTO learning_subjects (id, profile_id, name, task_id, projects, created_at, updated_at)
               VALUES ('{subject}', 'p', '{subject}', '{thread}', '{projects}', '{AT}', '{AT}');"
        ));
    }
    t.sql("UPDATE tasks SET effort = 'high' WHERE id = 'eff';");
    let repo = |id: &str| t.folder(&format!("repo-{id}"));
    let system = |p: &Prepared| p.spec.system_prompt.clone().unwrap_or_default();
    // Neither given: the host's effort (none set), and no other project.
    let alone = t.launch(&t.run("plain", RunKind::Prompt)).await;
    assert!(!alone.spec.args.contains(&"--effort".to_owned()));
    assert!(!system(&alone).contains("to read as well"));
    // Both, in the order given.
    let both = t.launch(&t.run("eff", RunKind::Prompt)).await;
    assert!(
        both.spec
            .args
            .windows(2)
            .any(|w| w == ["--effort", "high"].map(str::to_owned))
    );
    let given: Vec<String> = add_dirs(&both)
        .into_iter()
        .filter(|d| [repo("old"), repo("shop")].contains(d))
        .collect();
    assert_eq!(given, [repo("old"), repo("shop")]);
    assert!(
        system(&both)
            .contains("The user gave the subject other projects of the board to read as well")
    );
    // One archived since is left out of the launch and of the prompt; so is one deleted.
    t.sql(&format!(
        "UPDATE projects SET archived_at = '{AT}' WHERE id = 'old';
         UPDATE learning_subjects SET projects = '[\"gone\",\"old\",\"shop\"]' WHERE id = 's2';"
    ));
    let launched = t.launch(&t.run("eff", RunKind::Prompt)).await;
    let dirs = add_dirs(&launched);
    assert!(
        dirs.contains(&repo("shop")) && !dirs.contains(&repo("old")),
        "{dirs:?}"
    );
    let told = system(&launched);
    assert!(
        told.contains(&format!(
            "another project of the board to read as well, for where it is used or for examples of it:\n- shop (key SH, id shop, repository {}",
            repo("shop")
        )),
        "{told}"
    );
    assert!(!told.contains(&repo("old")));
}

// ---- a set's lead (`grantSet`, HE-118) ----

/// A set led from project "api" (API-1), with WEB-1 (in To do, its worktree set up), DOC-1 (in review) and OPS-1 (in
/// To do, no worktree): the followers' worktrees.
fn set(t: &T) -> (String, String) {
    for (p, k) in [
        ("api", "API"),
        ("web", "WEB"),
        ("doc", "DOC"),
        ("ops", "OPS"),
    ] {
        t.project(p, k);
    }
    let (web, doc) = (t.folder("wt-web"), t.folder("wt-doc"));
    t.task("lead", Some("api"), 1, "set_branch = 'ia/api-1-set'");
    t.task(
        "web",
        Some("web"),
        1,
        &format!(
            "lead_id = 'lead', status = 'todo', worktree_state = 'ready', worktree_path = '{web}'"
        ),
    );
    t.task(
        "doc",
        Some("doc"),
        1,
        &format!("lead_id = 'lead', status = 'in_review', worktree_state = 'ready', worktree_path = '{doc}'"),
    );
    t.task("ops", Some("ops"), 1, "lead_id = 'lead', status = 'todo'");
    (web, doc)
}

#[tokio::test]
async fn a_leads_claude_run_is_given_the_worktrees_of_those_waiting_in_to_do() {
    let t = t();
    let (web, doc) = set(&t);
    let run = t.run("lead", RunKind::Prompt);
    let p = t.launch(&run).await;
    // Only WEB's: in To do with no run of its own, its worktree set up.
    let granted = t.db.read(|c| run_rows::granted(c, &run.id)).unwrap();
    assert_eq!(granted, vec!["web".to_string()]);
    let given = add_dirs(&p);
    assert!(given.contains(&web), "{given:?}");
    assert!(!given.contains(&doc), "{given:?}");
    let system = p.spec.system_prompt.clone().unwrap_or_default();
    assert!(
        system.contains("This run was given the worktrees of WEB-1 besides your own"),
        "{system}"
    );
    // A compaction does no work: it's given none.
    let compact = t.run("lead", RunKind::Compact);
    let p = t.launch(&compact).await;
    assert!(!add_dirs(&p).contains(&web));
    assert!(
        t.db.read(|c| run_rows::granted(c, &compact.id))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_follower_with_a_run_of_its_own_isnt_given() {
    let t = t();
    let (web, _) = set(&t);
    let own = t.run("web", RunKind::Prompt);
    // WEB's own run is going, and the follower's own launch is given nothing of the set.
    let p = t.launch(&own).await;
    assert!(
        t.db.read(|c| run_rows::granted(c, &own.id))
            .unwrap()
            .is_empty()
    );
    assert!(!add_dirs(&p).contains(&web));
    let run = t.run("lead", RunKind::Prompt);
    let p = t.launch(&run).await;
    assert!(
        t.db.read(|c| run_rows::granted(c, &run.id))
            .unwrap()
            .is_empty()
    );
    assert!(!add_dirs(&p).contains(&web));
}

#[tokio::test]
async fn a_codex_lead_is_given_the_waiting_followers_worktrees_as_writable_roots() {
    let t = t();
    t.sql("UPDATE profiles SET claude_config_ids = '[\"codex\"]' WHERE id = 'p';");
    let (web, doc) = set(&t);
    let run = t.run("lead", RunKind::Prompt);
    let p = t.launch(&run).await;
    assert_eq!(
        t.db.read(|c| run_rows::granted(c, &run.id)).unwrap(),
        vec!["web".to_string()]
    );
    let roots = roots(&p);
    assert!(roots.contains(&web), "{roots:?}");
    assert!(!roots.contains(&doc), "{roots:?}");
    let instructions = p.spec.codex.as_ref().unwrap()["developer_instructions"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        instructions.contains("This run was given the worktrees of WEB-1 besides your own"),
        "{instructions}"
    );
}

// ---- Claude in Chrome (HE-145) ----

#[tokio::test]
async fn a_claude_run_starts_with_claude_in_chrome_while_its_experiment_is_on() {
    let t = t();
    t.task("a", None, 1, "");
    let chrome = async |t: &T| {
        let p = t.launch(&t.run("a", RunKind::Prompt)).await;
        p.spec.args.iter().any(|a| a == "--chrome")
    };
    assert!(!chrome(&t).await);
    let turn_on = |t: &T, experiment: &str| {
        t.sql(&format!(
            "INSERT INTO settings (key, value) VALUES ('experiment_{experiment}', 'true');"
        ))
    };
    turn_on(&t, "code_mode");
    assert!(!chrome(&t).await);
    turn_on(&t, "claude_chrome");
    assert!(chrome(&t).await);
    // A compaction calls no tools.
    let p = t.launch(&t.run("a", RunKind::Compact)).await;
    assert!(!p.spec.args.iter().any(|a| a == "--chrome"));
}

// ---- a project's folder moving (`Relocation.settled`, 6.11) ----

#[tokio::test]
async fn every_agents_launch_waits_for_its_projects_folder_to_move() {
    for agent in ["claude", "codex", "acp"] {
        let t = t();
        t.sql(&format!(
            "INSERT INTO agent_configs (id, name, config_dir, created_at, agent, command)
               VALUES ('acp', 'ACP', '', '{AT}', 'acp', 'fake-acp');
             UPDATE profiles SET claude_config_ids = '[\"{agent}\"]' WHERE id = 'p';"
        ));
        t.project("pr", "S");
        t.task("a", Some("pr"), 1, "");
        // The project's folder moves until `moved` says it's done; the launch says which project it waited on.
        let (moved, done) = tokio::sync::watch::channel(false);
        let (asked, mut waited) = tokio::sync::mpsc::unbounded_channel();
        t.facts
            .set_relocation_wait(Arc::new(move |project: String| {
                let mut done = done.clone();
                let asked = asked.clone();
                Box::pin(async move {
                    let _ = asked.send(project);
                    let _ = done.wait_for(|d| *d).await;
                })
            }));
        let run = t.run("a", RunKind::Prompt);
        let launch = t.facts.launch(&run, "Do it");
        tokio::pin!(launch);
        // It doesn't get on while the folder moves.
        tokio::select! {
            _ = &mut launch => panic!("{agent}: launched while its project's folder moved"),
            project = waited.recv() => assert_eq!(project.as_deref(), Some("pr"), "{agent}"),
        }
        moved.send(true).unwrap();
        let p: Prepared = launch.await.unwrap();
        assert_eq!(p.spec.codex.is_some(), agent == "codex", "{agent}");
        assert_eq!(p.spec.acp.is_some(), agent == "acp", "{agent}");
    }
}
