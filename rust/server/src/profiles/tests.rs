//! Profiles.test.ts and AgentConfigs.test.ts, ported (but Asana's and `ensure`'s, which `seed` has).

use std::path::PathBuf;
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::domain::{
    Agent, AgentConfigPatch, NewAgentConfig, NewProfile, ProfilePatch,
};
use huntaway_protocol::errors::RpcError;
use serde_json::{Value, json};

use super::*;

/// A board in memory, with a home and a data folder of its own.
struct Board {
    db: Db,
    home: PathBuf,
    data: tempfile::TempDir,
    _home: tempfile::TempDir,
}

impl Board {
    fn new() -> Board {
        let home = tempfile::tempdir().unwrap();
        Board {
            db: Db::memory(Arc::new(Events::new())),
            home: home.path().to_path_buf(),
            data: tempfile::tempdir().unwrap(),
            _home: home,
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles {
            db: &self.db,
            home: &self.home,
            data: DataDir::at(self.data.path()),
            host_id: "this-host",
        }
    }

    fn create(&self, input: Value) -> Result<Profile, Fail> {
        self.profiles()
            .create(&serde_json::from_value::<NewProfile>(input).unwrap())
    }

    fn update(&self, id: &str, patch: Value) -> Result<Profile, Fail> {
        self.profiles()
            .update(id, &serde_json::from_value::<ProfilePatch>(patch).unwrap())
    }

    fn config(&self, input: Value) -> Result<huntaway_protocol::domain::AgentConfig, Fail> {
        self.profiles()
            .create_config(&serde_json::from_value::<NewAgentConfig>(input).unwrap())
    }

    fn update_config(
        &self,
        id: &str,
        patch: Value,
    ) -> Result<huntaway_protocol::domain::AgentConfig, Fail> {
        self.profiles().update_config(
            id,
            &serde_json::from_value::<AgentConfigPatch>(patch).unwrap(),
        )
    }

    fn sql(&self, sql: &str) {
        self.db.tx(|tx| tx.execute_batch(sql)).unwrap();
    }

    fn get(&self, id: &str) -> Profile {
        self.db.read(|c| wire(c, id)).unwrap()
    }
}

/// The error's tag.
fn tag<A: std::fmt::Debug>(result: Result<A, Fail>) -> String {
    match result {
        Err(Fail::Error(e)) => serde_json::to_value(e).unwrap()["_tag"]
            .as_str()
            .unwrap()
            .to_owned(),
        other => panic!("expected an error, got {other:?}"),
    }
}

/// The error's reason (a `Conflict`'s is its reason's name), else its tag.
fn reason<A: std::fmt::Debug>(result: Result<A, Fail>) -> String {
    match result {
        Err(Fail::Error(RpcError::Invalid { reason, .. })) => reason,
        Err(Fail::Error(RpcError::Conflict { reason, .. })) => reason.as_str().to_owned(),
        other => tag(other),
    }
}

/// A reviewer with every field default but those given.
fn reviewer(fields: Value) -> Value {
    let mut r = json!({ "claude_config_id": null, "model": null, "effort": null });
    for (k, v) in fields.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

fn reviewers(p: &Profile) -> Value {
    serde_json::to_value(&p.reviewers).unwrap()
}

fn summarizers(p: &Profile) -> Value {
    serde_json::to_value(&p.summarizers).unwrap()
}

#[test]
fn keeps_their_github_account() {
    let b = Board::new();
    let p = b
        .create(json!({ "name": "work", "github_account": " work-me " }))
        .unwrap();
    assert_eq!(p.github_account.as_deref(), Some("work-me"));
    assert_eq!(
        b.create(json!({ "name": "personal" }))
            .unwrap()
            .github_account,
        None
    );
    assert_eq!(
        tag(b.create(json!({ "name": "bad", "github_account": "--user=x" }))),
        "Invalid"
    );
    let p2 = b
        .update(&p.id, json!({ "github_account": "ghe.example.com/me" }))
        .unwrap();
    assert_eq!(p2.github_account.as_deref(), Some("ghe.example.com/me"));
    assert_eq!(
        b.update(&p.id, json!({ "github_account": "" }))
            .unwrap()
            .github_account,
        None
    );
}

#[test]
fn choose_reviewers_and_summarizers_tidied_and_checked() {
    let b = Board::new();
    let codex = b
        .config(json!({ "name": "Codex", "agent": "codex" }))
        .unwrap();
    let p = b
        .create(json!({
            "name": "work",
            "reviewers": [reviewer(json!({ "claude_config_id": codex.id, "model": " " }))],
            "summarizers": [reviewer(json!({ "model": "haiku" }))],
        }))
        .unwrap();
    assert_eq!(
        reviewers(&p),
        json!([{ "claude_config_id": codex.id, "model": null, "effort": null }])
    );
    assert_eq!(
        summarizers(&p),
        json!([{ "claude_config_id": null, "model": "haiku", "effort": null }])
    );
    assert_eq!(
        reviewers(&b.create(json!({ "name": "home" })).unwrap()),
        json!([])
    );
    let unknown = reviewer(json!({ "claude_config_id": "nope" }));
    assert_eq!(
        tag(b.create(json!({ "name": "bad", "reviewers": [unknown] }))),
        "Invalid"
    );
    // A profile's with just the defaults is none, which is the same.
    let p2 = b
        .update(&p.id, json!({ "reviewers": [reviewer(json!({ "model": "" }))], "summarizers": [reviewer(json!({}))] }))
        .unwrap();
    assert_eq!((reviewers(&p2), summarizers(&p2)), (json!([]), json!([])));
    let p3 = b
        .update(
            &p.id,
            json!({ "summarizers": [reviewer(json!({ "effort": "low" }))] }),
        )
        .unwrap();
    assert_eq!(reviewers(&p3), json!([]), "kept when other fields change");
    let seven: Vec<Value> = (0..7).map(|_| reviewer(json!({}))).collect();
    assert_eq!(
        tag(b.update(&p.id, json!({ "reviewers": seven }))),
        "Invalid"
    );
}

#[test]
fn can_have_several_summarizers_with_skills_and_a_prompt_reviewers_lose_the_name() {
    let b = Board::new();
    let p = b
        .create(json!({
            "name": "work",
            "summarizers": [
                reviewer(json!({ "name": " Baseline ", "model": "haiku" })),
                reviewer(json!({ "name": "Skilled", "skills": [" /tldr ", "changelog", "tldr", ""], "prompt": "  Be brief.  " })),
            ],
        }))
        .unwrap();
    assert_eq!(
        summarizers(&p),
        json!([
            { "claude_config_id": null, "model": "haiku", "effort": null, "name": "Baseline" },
            { "claude_config_id": null, "model": null, "effort": null, "name": "Skilled", "skills": ["tldr", "changelog"], "prompt": "Be brief." },
        ])
    );
    let p2 = b
        .update(
            &p.id,
            json!({ "reviewers": [reviewer(json!({ "name": "x", "skills": [" /audit ", "audit", "b", ""], "prompt": "  Only security.\n" }))] }),
        )
        .unwrap();
    assert_eq!(
        reviewers(&p2),
        json!([reviewer(
            json!({ "skills": ["audit", "b"], "prompt": "Only security." })
        )])
    );
    let many: Vec<String> = (0..21).map(|i| format!("s{i}")).collect();
    for bad in [
        json!([reviewer(json!({ "skills": ["two words"] }))]),
        json!([reviewer(json!({ "prompt": "x".repeat(20_001) }))]),
        json!([reviewer(json!({ "skills": many }))]),
    ] {
        assert_eq!(tag(b.update(&p.id, json!({ "reviewers": bad }))), "Invalid");
    }
    assert_eq!(
        summarizers(&b.update(&p.id, json!({ "summarizers": null })).unwrap()),
        json!([])
    );
}

#[test]
fn a_deleted_reviewer_config_doesnt_stop_saving_other_settings() {
    let b = Board::new();
    let gone = b.config(json!({ "name": "Gone" })).unwrap();
    let spec = json!({ "claude_config_id": gone.id, "model": "haiku", "effort": null });
    let p = b
        .create(json!({ "name": "work", "reviewers": [spec], "summarizers": [spec] }))
        .unwrap();
    b.profiles().delete_config(&gone.id).unwrap();
    // The forms send them unchanged with every save, as they were saved.
    let p2 = b
        .update(
            &p.id,
            json!({ "name": "job", "reviewers": [spec], "summarizers": [spec] }),
        )
        .unwrap();
    assert_eq!(
        (p2.name.as_str(), reviewers(&p2), summarizers(&p2)),
        ("job", json!([spec]), json!([spec]))
    );
    // A config that was never saved there still has to exist.
    let unknown = reviewer(json!({ "claude_config_id": "nope" }));
    assert_eq!(
        tag(b.update(&p.id, json!({ "summarizers": [unknown] }))),
        "Invalid"
    );
    assert_eq!(
        tag(b.update(&p.id, json!({ "reviewers": [unknown] }))),
        "Invalid"
    );
}

#[test]
fn keep_their_clone_folder_and_asana_is_on_by_default() {
    let b = Board::new();
    assert_eq!(
        b.create(json!({ "name": "work", "clone_dir": " ~/src/work " }))
            .unwrap()
            .clone_dir
            .as_deref(),
        Some("~/src/work")
    );
    let p = b.create(json!({ "name": "personal" })).unwrap();
    assert_eq!((p.clone_dir.as_deref(), p.asana_enabled), (None, true));
    assert!(
        !b.create(json!({ "name": "home", "asana_enabled": false }))
            .unwrap()
            .asana_enabled
    );
    for bad in ["src", "~work"] {
        assert_eq!(
            tag(b.create(json!({ "name": "bad", "clone_dir": bad }))),
            "Invalid",
            "{bad}"
        );
    }
    assert_eq!(
        b.update(&p.id, json!({ "clone_dir": "/srv/repos" }))
            .unwrap()
            .clone_dir
            .as_deref(),
        Some("/srv/repos")
    );
    assert_eq!(
        tag(b.update(&p.id, json!({ "clone_dir": "repos" }))),
        "Invalid"
    );
    assert_eq!(
        b.update(&p.id, json!({ "name": "job" }))
            .unwrap()
            .clone_dir
            .as_deref(),
        Some("/srv/repos"),
        "kept when other fields change"
    );
    assert_eq!(
        b.update(&p.id, json!({ "clone_dir": " " }))
            .unwrap()
            .clone_dir,
        None
    );
}

#[test]
fn keep_their_tint() {
    let b = Board::new();
    let p = b
        .create(json!({ "name": "work", "tint": " #22C55E " }))
        .unwrap();
    assert_eq!(p.tint.as_deref(), Some("#22c55e"));
    assert_eq!(b.create(json!({ "name": "personal" })).unwrap().tint, None);
    for tint in ["red", "#fff"] {
        assert_eq!(
            tag(b.create(json!({ "name": "bad", "tint": tint }))),
            "Invalid",
            "{tint}"
        );
    }
    assert_eq!(
        b.update(&p.id, json!({ "tint": "#0ea5e9" }))
            .unwrap()
            .tint
            .as_deref(),
        Some("#0ea5e9")
    );
    assert_eq!(
        b.update(&p.id, json!({ "name": "work" }))
            .unwrap()
            .tint
            .as_deref(),
        Some("#0ea5e9")
    );
    assert_eq!(b.update(&p.id, json!({ "tint": null })).unwrap().tint, None);
    b.update(&p.id, json!({ "tint": "#0ea5e9" })).unwrap();
    assert_eq!(b.update(&p.id, json!({ "tint": "" })).unwrap().tint, None);
}

#[test]
fn names_are_required_and_unique_whatever_their_case() {
    let b = Board::new();
    let personal = b.create(json!({ "name": " personal " })).unwrap();
    assert_eq!(personal.name, "personal");
    let work = b.create(json!({ "name": "work" })).unwrap();
    assert_eq!(tag(b.create(json!({ "name": "Personal" }))), "Conflict");
    assert_eq!(tag(b.create(json!({ "name": " " }))), "Invalid");
    for (bad, want) in [("", "Invalid"), (" ", "Invalid"), (" PERSONAL", "Conflict")] {
        assert_eq!(
            tag(b.update(&work.id, json!({ "name": bad }))),
            want,
            "{bad:?}"
        );
    }
    assert_eq!(b.get(&work.id).name, "work");
    // Its own name in another case is fine.
    assert_eq!(
        b.update(&personal.id, json!({ "name": "Personal" }))
            .unwrap()
            .name,
        "Personal"
    );
    assert_eq!(
        b.update(&work.id, json!({ "name": " office " }))
            .unwrap()
            .name,
        "office"
    );
    // A rename is kept for settings sync; taking a name back drops it.
    let former: Vec<(String, String)> =
        b.db.read(|c| {
            let mut s =
                c.prepare("SELECT name, profile_id FROM profile_former_names ORDER BY name")?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok::<_, Fail>(rows)
        })
        .unwrap();
    assert_eq!(
        former,
        [
            ("personal".to_owned(), personal.id.clone()),
            ("work".to_owned(), work.id.clone())
        ]
    );
}

#[test]
fn profiles_sharing_a_name_in_another_case_can_still_be_saved() {
    let b = Board::new();
    b.sql(
        "INSERT INTO profiles (id, name, created_at) VALUES ('upper', 'Work', '2026-01-01T00:00:00.000Z');
         INSERT INTO profiles (id, name, created_at) VALUES ('lower', 'work', '2026-01-01T00:00:00.000Z');",
    );
    for (id, name) in [("upper", "Work"), ("lower", "work")] {
        let saved = b
            .update(id, json!({ "name": format!(" {name} "), "default_model": " haiku ", "default_output_style": " Concise " }))
            .unwrap();
        assert_eq!(
            (
                saved.name.as_str(),
                saved.default_model.as_deref(),
                saved.default_output_style
            ),
            (name, Some("haiku"), Some(Some("Concise".to_owned())))
        );
    }
    assert_eq!(
        tag(b.update("lower", json!({ "name": "WORK" }))),
        "Conflict"
    );
    assert_eq!(
        b.update("lower", json!({ "name": "office" })).unwrap().name,
        "office"
    );
}

#[test]
fn its_assistants_and_threads_configs_are_among_its_own_and_go_back_to_the_default_when_it_drops_them()
 {
    let b = Board::new();
    let a = b.config(json!({ "name": "a" })).unwrap();
    let c = b.config(json!({ "name": "b" })).unwrap();
    assert_eq!(
        tag(b.create(
            json!({ "name": "x", "claude_config_ids": [a.id], "assistant_config_id": c.id })
        )),
        "Invalid"
    );
    assert_eq!(
        tag(b.create(json!({ "name": "x", "claude_config_ids": ["nope"] }))),
        "Invalid"
    );
    let p = b
        .create(json!({ "name": "work", "claude_config_ids": [a.id, c.id, a.id], "assistant_config_id": c.id, "threads_config_id": null }))
        .unwrap();
    assert_eq!(
        (p.claude_config_ids.clone(), p.assistant_config_id.clone()),
        (vec![a.id.clone(), c.id.clone()], Some(c.id.clone()))
    );
    let p2 = b
        .update(&p.id, json!({ "claude_config_ids": [a.id] }))
        .unwrap();
    assert_eq!(
        (p2.claude_config_ids, p2.assistant_config_id),
        (vec![a.id.clone()], None)
    );
    assert_eq!(
        tag(b.update(&p.id, json!({ "threads_config_id": c.id }))),
        "Invalid"
    );
    assert_eq!(
        b.update(&p.id, json!({ "threads_config_id": a.id }))
            .unwrap()
            .threads_config_id,
        Some(a.id.clone())
    );
}

#[test]
fn takes_no_assistant_host_but_this_one_as_no_host_is_linked_yet() {
    let b = Board::new();
    let p = b.create(json!({ "name": "work" })).unwrap();
    assert_eq!(
        tag(b.update(&p.id, json!({ "assistant_host": "elsewhere" }))),
        "Invalid"
    );
    assert_eq!(
        b.update(&p.id, json!({ "assistant_host": "this-host" }))
            .unwrap()
            .assistant_host,
        None
    );
    assert_eq!(
        b.update(&p.id, json!({ "assistant_host": null }))
            .unwrap()
            .assistant_host,
        None
    );
}

#[test]
fn a_blank_asana_token_disconnects() {
    let b = Board::new();
    let p = b.create(json!({ "name": "work" })).unwrap();
    b.sql(&format!(
        "UPDATE profiles SET asana_token = 'tok', asana_user = 'Me' WHERE id = '{}'",
        p.id
    ));
    // Only `update_checked` reaches Asana.
    assert_eq!(
        tag(b.update(&p.id, json!({ "asana_token": "x" }))),
        "Unavailable"
    );
    let after = b.update(&p.id, json!({ "asana_token": " " })).unwrap();
    assert_eq!(after.asana_user, None);
    assert_eq!(b.asana_token(&p.id), None);
}

impl Board {
    fn asana_token(&self, id: &str) -> Option<String> {
        self.db
            .read(|c| {
                Ok::<_, Fail>(c.query_row(
                    "SELECT asana_token FROM profiles WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }
}

// Asana.test.ts' profiles_connect_to_asana_and_search_it, on the fake Asana.
#[tokio::test]
async fn a_profile_connects_to_asana_and_searches_it() {
    use huntaway_board::asana::fake::{ASANA_TOKEN, FakeAsana};
    let b = Board::new();
    let base = "http://fake.asana";
    let asana = Asana::with(base, Arc::new(FakeAsana { base: base.into() }));
    let update = |id: &str, patch: Value| {
        let patch = serde_json::from_value::<ProfilePatch>(patch).unwrap();
        let profiles = b.profiles();
        let asana = &asana;
        let id = id.to_owned();
        async move { profiles.update_checked(asana, &id, &patch).await }
    };
    let p = b.create(json!({ "name": "work" })).unwrap();
    let search = |q: &'static str| {
        let profiles = b.profiles();
        let asana = &asana;
        let id = p.id.clone();
        async move { profiles.asana_tasks(asana, &id, q).await }
    };
    let why = |r: Result<Vec<AsanaTask>, Fail>| match r {
        Err(Fail::Error(RpcError::Unavailable { reason, .. })) => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        why(search("fix").await),
        "the work profile isn't connected to Asana"
    );

    // A token Asana turns down isn't kept.
    match update(&p.id, json!({ "asana_token": "nope" })).await {
        Err(Fail::Error(RpcError::Invalid { field, reason })) => {
            assert_eq!(field, "asana_token");
            assert!(reason.contains("didn't accept the token"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(b.asana_token(&p.id), None);

    // One it takes is, with who it's for; the board sees only that.
    let v = update(&p.id, json!({ "asana_token": format!(" {ASANA_TOKEN} ") }))
        .await
        .unwrap();
    assert_eq!(v.asana_user.as_deref(), Some("Ivy (ivy@example.com)"));
    assert!(!serde_json::to_string(&v).unwrap().contains("asana_token"));
    assert_eq!(b.asana_token(&p.id).as_deref(), Some(ASANA_TOKEN));
    let list = b.db.read(crate::board::profiles).unwrap();
    assert!(!serde_json::to_string(&list).unwrap().contains(ASANA_TOKEN));
    assert_eq!(
        update(&p.id, json!({ "name": "job" }))
            .await
            .unwrap()
            .asana_user
            .as_deref(),
        Some("Ivy (ivy@example.com)"),
        "kept when other fields change"
    );

    let found = search("fix").await.unwrap();
    let names: Vec<&str> = found.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Fix signup", "Fix login"]);
    assert_eq!(found[0].url, "https://app.asana.com/0/1/1002");
    // A URL for a task the token can't see finds nothing.
    assert_eq!(
        search("https://app.asana.com/0/1/7777").await.unwrap(),
        vec![]
    );

    // Turned off, it keeps its token but finds nothing, until it's turned on again.
    let off = update(&p.id, json!({ "asana_enabled": false }))
        .await
        .unwrap();
    assert!(!off.asana_enabled);
    assert_eq!(off.asana_user.as_deref(), Some("Ivy (ivy@example.com)"));
    assert_eq!(
        why(search("fix").await),
        "Asana is turned off for the job profile (Settings → Profiles)"
    );
    assert!(
        !update(&p.id, json!({ "name": "work" }))
            .await
            .unwrap()
            .asana_enabled,
        "kept when other fields change"
    );
    assert!(
        update(&p.id, json!({ "asana_enabled": true }))
            .await
            .unwrap()
            .asana_enabled
    );
    assert_eq!(search("fix").await.unwrap().len(), 2);

    let cleared = update(&p.id, json!({ "asana_token": null })).await.unwrap();
    assert_eq!(cleared.asana_user, None);
    assert_eq!(b.asana_token(&p.id), None);
    assert_eq!(tag(search("fix").await), "Unavailable");
}

fn insert_task(b: &Board, id: &str, profile: &str, project: Option<&str>, kind: &str) {
    let project = project
        .map(|p| format!("'{p}'"))
        .unwrap_or_else(|| "NULL".into());
    b.sql(&format!(
        "INSERT INTO tasks (id, profile_id, project_id, kind, title, last_activity_at, created_at, updated_at)
         VALUES ('{id}', '{profile}', {project}, '{kind}', '{id}', '', '', '')"
    ));
}

fn insert_project(
    b: &Board,
    id: &str,
    profile: &str,
    scratch: &str,
    worktrees: &str,
    ids: Option<&str>,
) {
    let ids = ids
        .map(|i| format!("'{i}'"))
        .unwrap_or_else(|| "NULL".into());
    b.sql(&format!(
        "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, claude_config_ids)
         VALUES ('{id}', '{profile}', '{id}', '{}', '/x', '{scratch}', '{worktrees}', '', {ids})",
        id.to_uppercase()
    ));
}

#[tokio::test]
async fn deleting_a_profile_deletes_its_projects_its_tasks_and_its_folders() {
    let b = Board::new();
    let data = DataDir::at(b.data.path());
    let p = b.create(json!({ "name": "work" })).unwrap();
    let other = b.create(json!({ "name": "other" })).unwrap();
    let dir = data.project_dir("pr");
    insert_project(
        &b,
        "pr",
        &p.id,
        &format!("{}/scratch", dir.display()),
        &format!("{}/worktrees", dir.display()),
        None,
    );
    std::fs::create_dir_all(dir.join("scratch")).unwrap();
    insert_task(&b, "in-project", &p.id, Some("pr"), "task");
    insert_task(&b, "scratch", &p.id, None, "task");
    insert_task(&b, "review", &p.id, None, "review");
    insert_task(&b, "others", &other.id, None, "task");
    // Not while one of its agents runs.
    b.sql("UPDATE tasks SET running = 1 WHERE id = 'scratch'");
    assert_eq!(tag(b.profiles().delete(&p.id)), "Conflict");
    b.sql("UPDATE tasks SET running = 0");

    let mut watch = b.db.events().watch(None);
    b.profiles().delete(&p.id).unwrap();
    let mut kinds = vec![];
    for _ in 0..3 {
        kinds.push(watch.live.recv().await.unwrap().kind().to_owned());
    }
    assert_eq!(
        kinds,
        ["project_deleted", "task_deleted", "profiles_changed"]
    );
    let left: Vec<String> =
        b.db.read(|c| {
            let mut s = c.prepare("SELECT id FROM tasks")?;
            let rows = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok::<_, Fail>(rows)
        })
        .unwrap();
    assert_eq!(left, ["others"]);
    assert!(!dir.exists());
    assert!(!data.profile_dir(&p.id).exists());
    assert!(data.profile_dir(&other.id).exists());
    assert_eq!(tag(b.profiles().delete(&p.id)), "NotFound");
}

#[test]
fn deleting_a_profile_keeps_its_folder_if_another_profiles_project_uses_it() {
    let b = Board::new();
    let data = DataDir::at(b.data.path());
    let gone = b.create(json!({ "name": "gone" })).unwrap();
    let kept = b.create(json!({ "name": "kept" })).unwrap();
    let folder = data.profile_dir(&gone.id);
    insert_project(
        &b,
        "pr",
        &kept.id,
        "/s",
        &format!("{}/worktrees", folder.display()),
        None,
    );
    b.profiles().delete(&gone.id).unwrap();
    assert!(folder.join("scratch").exists());
}

#[test]
fn deleting_a_profile_whose_tasks_have_worktrees_deletes_it() {
    // Its tasks' worktrees are the server's to remove first (`Worktrees::clear_profile`, tests/deletion.rs): the
    // profile's own deletion no longer refuses them.
    let b = Board::new();
    let p = b.create(json!({ "name": "work" })).unwrap();
    insert_project(&b, "pr", &p.id, "/s", "/w", None);
    insert_task(&b, "t", &p.id, Some("pr"), "task");
    b.sql("UPDATE tasks SET worktree_path = '/w/t' WHERE id = 't'");
    b.profiles().delete(&p.id).unwrap();
    assert!(b.db.read(|c| profile::get(c, &p.id)).unwrap().is_none());
}

// ---- AgentConfigs.test.ts ----

fn keys(b: &Board, id: &str) -> (Option<String>, Option<String>) {
    b.db.read(|c| {
        Ok::<_, Fail>(c.query_row(
            "SELECT api_key, management_key FROM agent_configs WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    })
    .unwrap()
}

#[test]
fn keeps_a_configs_proxy_keys_write_only() {
    let b = Board::new();
    let cfg = b
        .config(json!({ "name": "pool", "api_url": " http://10.0.0.7:8317/ ", "api_key": "sk-1" }))
        .unwrap();
    assert_eq!(
        (
            cfg.api_url.as_deref(),
            cfg.has_api_key,
            cfg.has_management_key
        ),
        (Some("http://10.0.0.7:8317"), true, false)
    );
    let text = serde_json::to_string(&cfg).unwrap();
    assert!(
        !text.contains("\"api_key\"") && !text.contains("\"management_key\""),
        "{text}"
    );
    // Leaving a key out keeps it; setting another doesn't show it either.
    let cfg2 = b
        .update_config(
            &cfg.id,
            json!({ "management_key": "mk", "show_usage": true }),
        )
        .unwrap();
    assert_eq!(
        (cfg2.has_api_key, cfg2.has_management_key, cfg2.show_usage),
        (true, true, true)
    );
    let listed = serde_json::to_string(
        &b.db
            .read(|c| board::wire_configs(&agent_config::list(c)?, None))
            .unwrap(),
    )
    .unwrap();
    assert!(
        !listed.contains("sk-1") && !listed.contains("\"mk\""),
        "{listed}"
    );
    assert_eq!(keys(&b, &cfg.id), (Some("sk-1".into()), Some("mk".into())));
    for (patch, want) in [
        (
            json!({ "api_url": "ftp://x" }),
            "api_url must be an http:// or https:// URL",
        ),
        (json!({ "api_url": "nope" }), "api_url isn't a URL"),
        (
            json!({ "agent": "codex" }),
            "a proxy is for Claude Code configs; clear api_url first",
        ),
    ] {
        assert_eq!(reason(b.update_config(&cfg.id, patch)), want);
    }
    // Blank clears it.
    let cfg3 = b
        .update_config(
            &cfg.id,
            json!({ "api_url": "", "api_key": null, "management_key": " " }),
        )
        .unwrap();
    assert_eq!(
        (cfg3.api_url, cfg3.has_api_key, cfg3.has_management_key),
        (None, false, false)
    );
    assert_eq!(
        b.update_config(&cfg.id, json!({ "agent": "codex" }))
            .unwrap()
            .agent,
        Agent::Codex
    );
    assert_eq!(
        reason(b.update_config(&cfg.id, json!({ "api_url": "http://x:1" }))),
        "a proxy is for Claude Code configs; clear api_url first"
    );
    assert_eq!(
        reason(b.config(json!({ "name": "cx", "agent": "codex", "api_url": "http://x:1" }))),
        "a proxy is for Claude Code configs"
    );
}

#[test]
fn refuses_fields_of_the_wrong_type_and_a_blank_name_and_takes_an_empty_folder() {
    for bad in [
        json!({ "config_dir": 3 }),
        // (`{ "config_dir": null }` reads as absent here, as an optional key set to undefined does: 01-crates.md.)
        json!({ "name": false }),
        json!({ "agent": 1 }),
        json!({ "agent": "gemini" }),
    ] {
        assert!(
            serde_json::from_value::<AgentConfigPatch>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let b = Board::new();
    let cfg = b
        .config(json!({ "name": "c", "config_dir": " /claude/c " }))
        .unwrap();
    assert_eq!(cfg.config_dir, "/claude/c");
    assert_eq!(
        reason(b.update_config(&cfg.id, json!({ "name": " " }))),
        "name is required"
    );
    assert_eq!(reason(b.config(json!({ "name": " " }))), "name is required");
    assert_eq!(
        b.update_config(&cfg.id, json!({ "config_dir": "" }))
            .unwrap()
            .config_dir,
        ""
    );
    assert_eq!(tag(b.update_config("gone", json!({}))), "NotFound");
}

#[test]
fn shows_the_proxy_its_folders_settings_json_sends_claude_code_to() {
    let b = Board::new();
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let cfg = b
        .config(json!({ "name": "personal", "config_dir": dir.path() }))
        .unwrap();
    let url = || {
        b.db.read(|c| board::wire_configs(&agent_config::list(c)?, Some(&b.home)))
            .unwrap()
            .into_iter()
            .find(|c| c.id == cfg.id)
            .unwrap()
            .settings_api_url
    };
    assert_eq!(url(), None);
    std::fs::write(&settings, r#"{"env":{"FOO":"1"}}"#).unwrap();
    assert_eq!(url(), None);
    std::fs::write(
        &settings,
        r#"{"env":{"ANTHROPIC_BASE_URL":" http://192.168.50.206:8317/ ","ANTHROPIC_AUTH_TOKEN":"sk-x"}}"#,
    )
    .unwrap();
    assert_eq!(url().as_deref(), Some("http://192.168.50.206:8317"));
    for text in [r#"{"env":{"ANTHROPIC_BASE_URL":"nope"}}"#, "{"] {
        std::fs::write(&settings, text).unwrap();
        assert_eq!(url(), None, "{text}");
    }
    // Codex configs don't have one.
    std::fs::write(
        &settings,
        r#"{"env":{"ANTHROPIC_BASE_URL":"http://10.0.0.6:8317"}}"#,
    )
    .unwrap();
    assert_eq!(
        b.update_config(&cfg.id, json!({ "agent": "codex" }))
            .unwrap()
            .settings_api_url,
        None
    );
}

#[test]
fn is_sent_with_the_fields_its_wire_type_declares_and_never_its_keys() {
    let b = Board::new();
    let cfg = b
        .config(json!({ "name": "c", "api_url": "http://proxy", "api_key": "the-key", "management_key": "the-management-key" }))
        .unwrap();
    let fields: Vec<String> = serde_json::to_value(&cfg)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        fields,
        [
            "id",
            "name",
            "config_dir",
            "agent",
            "command",
            "show_usage",
            "restart_window",
            "api_url",
            "settings_api_url",
            "has_api_key",
            "has_management_key",
            "created_at"
        ]
    );
    let text = serde_json::to_string(&cfg).unwrap();
    assert!(
        text.contains("\"has_api_key\":true") && text.contains("\"has_management_key\":true"),
        "{text}"
    );
    assert!(
        !text.contains("the-key") && !text.contains("\"api_key\""),
        "{text}"
    );
}

#[tokio::test]
async fn deleting_a_config_takes_it_off_every_profile_and_project_and_is_refused_while_agents_run_with_it()
 {
    let b = Board::new();
    let a = b.config(json!({ "name": "a" })).unwrap();
    let c = b.config(json!({ "name": "b" })).unwrap();
    let p = b
        .create(json!({ "name": "work", "claude_config_ids": [a.id, c.id], "assistant_config_id": a.id, "threads_config_id": c.id }))
        .unwrap();
    insert_project(
        &b,
        "pa",
        &p.id,
        "/s",
        "/w",
        Some(&serde_json::to_string(&[&a.id]).unwrap()),
    );
    insert_project(
        &b,
        "pb",
        &p.id,
        "/s",
        "/w",
        Some(&serde_json::to_string(&[&a.id, &c.id]).unwrap()),
    );
    insert_task(&b, "running", &p.id, None, "task");
    b.sql(&format!(
        "UPDATE tasks SET claude_config_id = '{}', running = 1 WHERE id = 'running'",
        a.id
    ));
    assert_eq!(tag(b.profiles().delete_config(&a.id)), "Conflict");
    b.sql("DELETE FROM tasks WHERE id = 'running'");
    let mut watch = b.db.events().watch(None);
    b.profiles().delete_config(&a.id).unwrap();
    let after = b.get(&p.id);
    assert_eq!(
        (
            after.claude_config_ids,
            after.assistant_config_id,
            after.threads_config_id
        ),
        (vec![c.id.clone()], None, Some(c.id.clone()))
    );
    let projects: Vec<(String, Option<String>)> =
        b.db.read(|conn| {
            let mut s = conn.prepare("SELECT id, claude_config_ids FROM projects ORDER BY id")?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok::<_, Fail>(rows)
        })
        .unwrap();
    assert_eq!(
        projects,
        [
            ("pa".to_owned(), None),
            (
                "pb".to_owned(),
                Some(serde_json::to_string(&[&c.id]).unwrap())
            )
        ]
    );
    let event = watch.live.recv().await.unwrap();
    assert_eq!(event.kind(), "profiles_changed");
    let names: Vec<&str> = event.0["configs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["b"]);
    assert_eq!(tag(b.profiles().delete_config(&a.id)), "NotFound");
}

#[test]
fn wont_change_the_agent_of_a_config_that_threads_have_conversations_in() {
    let b = Board::new();
    let cfg = b.config(json!({ "name": "c" })).unwrap();
    let p = b
        .create(json!({ "name": "work", "claude_config_ids": [cfg.id] }))
        .unwrap();
    insert_task(&b, "t", &p.id, None, "task");
    b.sql(&format!(
        "UPDATE tasks SET claude_config_id = '{}', session_id = 's' WHERE id = 't'",
        cfg.id
    ));
    assert_eq!(
        reason(b.update_config(&cfg.id, json!({ "agent": "codex" }))),
        "has_session"
    );
    assert_eq!(
        b.update_config(&cfg.id, json!({ "agent": "claude", "name": "d" }))
            .unwrap()
            .name,
        "d",
        "the same agent is no change"
    );
    assert_eq!(
        reason(b.update_config(&cfg.id, json!({ "agent": "acp" }))),
        "has_session"
    );
}

#[test]
fn keeps_an_acp_configs_command_line_blank_as_the_default_and_refuses_one_for_claude_code_and_codex()
 {
    let b = Board::new();
    let acp = b
        .config(json!({ "name": "gemini", "agent": "acp", "config_dir": " ~/.gemini-work ", "command": "  agy   acp " }))
        .unwrap();
    assert_eq!(
        (
            acp.agent,
            acp.command.clone(),
            acp.config_dir.as_str(),
            acp.api_url.clone(),
            acp.settings_api_url.clone()
        ),
        (
            Agent::Acp,
            Some(Some("agy   acp".to_owned())),
            "~/.gemini-work",
            None,
            None
        )
    );
    assert_eq!(
        b.config(json!({ "name": "d", "agent": "acp", "command": " " }))
            .unwrap()
            .command,
        Some(None)
    );
    assert_eq!(
        b.update_config(&acp.id, json!({ "command": "my-agent --acp" }))
            .unwrap()
            .command,
        Some(Some("my-agent --acp".to_owned()))
    );
    assert_eq!(
        b.update_config(&acp.id, json!({ "name": "g" }))
            .unwrap()
            .command,
        Some(Some("my-agent --acp".to_owned())),
        "left out is left as it is"
    );
    assert_eq!(
        b.update_config(&acp.id, json!({ "command": "" }))
            .unwrap()
            .command,
        Some(None)
    );
    for agent in ["claude", "codex"] {
        assert_eq!(
            reason(b.config(json!({ "name": "x", "agent": agent, "command": "agy acp" }))),
            "a command line is for ACP agent configs"
        );
        assert_eq!(
            b.config(json!({ "name": "x", "agent": agent, "command": " " }))
                .unwrap()
                .command,
            Some(None)
        );
    }
    assert_eq!(
        reason(b.config(json!({ "name": "x", "agent": "acp", "api_url": "http://x:1" }))),
        "a proxy is for Claude Code configs"
    );
    assert_eq!(
        reason(b.update_config(&acp.id, json!({ "api_url": "http://x:1" }))),
        "a proxy is for Claude Code configs; clear api_url first"
    );
    // One that stops being an ACP config loses its command line, and can't be given one.
    b.update_config(&acp.id, json!({ "command": "agy acp" }))
        .unwrap();
    assert_eq!(
        reason(b.update_config(&acp.id, json!({ "agent": "codex", "command": "agy" }))),
        "a command line is for ACP agent configs"
    );
    let codex = b
        .update_config(&acp.id, json!({ "agent": "codex" }))
        .unwrap();
    assert_eq!((codex.agent, codex.command), (Agent::Codex, Some(None)));
    assert_eq!(
        reason(b.update_config(&acp.id, json!({ "command": "agy" }))),
        "a command line is for ACP agent configs"
    );
    let claude = b
        .config(json!({ "name": "c", "api_url": "http://x:1" }))
        .unwrap();
    assert_eq!(
        reason(b.update_config(&claude.id, json!({ "agent": "acp" }))),
        "a proxy is for Claude Code configs; clear api_url first"
    );
}
