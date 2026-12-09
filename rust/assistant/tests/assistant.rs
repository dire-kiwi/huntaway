//! The assistant area's cases (apps/server/src/assistant/{Memory,Assistant,Brief,CheckIn,Google,Connections}.test.ts)
//! on a board in memory with its data folder in a temp folder, git the system's, the day fixed (2026-11-04 in UTC),
//! the runs a fake that records the messages sent, and Google's token endpoint a fake (nothing reaches Google).

use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::{Arc, Mutex};

use huntaway_assistant::assistant::brief::{Brief, ITEMS_LABEL, LABEL};
use huntaway_assistant::assistant::connections::{Connections, connection_of};
use huntaway_assistant::assistant::google::{Google, TokenClient};
use huntaway_assistant::assistant::hooks::{Access, Launcher, Turns};
use huntaway_assistant::assistant::memory::text::{MAX_IMPORT, MAX_LISTED};
use huntaway_assistant::assistant::memory::workspace::{self, git_dir};
use huntaway_assistant::assistant::memory::{Memory, memory_changes};
use huntaway_assistant::assistant::{Assistant, BoxFuture, Sender};
use huntaway_assistant::docs::TaskDocuments;
use huntaway_board::{Areas, Fail};
use huntaway_flow::automations::host::AssistantAccess;
use huntaway_flow::automations::{Automations, Parts};
use huntaway_prompts::texts::memory::{MemoryChange, MemoryFacts, MemoryFile, MemoryLog};
use huntaway_protocol::contracts::{BriefRating, Task};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_runs::hooks::TurnHook;
use huntaway_runs::launch::AssistantLauncher;
use huntaway_runs::permissions::questions::Questions;
use huntaway_threads::threads::Threads;

const NOW: &str = "2026-11-04T10:00:00Z";

/// The messages sent to agents: task, text, and whose.
#[derive(Default)]
struct Sent(Mutex<Vec<(String, String, &'static str)>>);

struct FakeSender {
    sent: Arc<Sent>,
    db: Arc<huntaway_platform::db::Db>,
}

impl FakeSender {
    fn record(&self, task: &str, text: &str, who: &'static str) -> Result<Task, Fail> {
        self.sent
            .0
            .lock()
            .unwrap()
            .push((task.to_owned(), text.to_owned(), who));
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, task))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", task)))
    }
}

impl Sender for FakeSender {
    fn user<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move { self.record(task, text, "user") })
    }
    fn board<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move { self.record(task, text, "board") })
    }
}

/// A token endpoint of the test's own: it takes refresh token "good" only.
#[derive(Default)]
struct FakeToken(Mutex<Vec<String>>);

impl TokenClient for FakeToken {
    fn post<'a>(
        &'a self,
        _uri: &'a str,
        form: Vec<(String, String)>,
    ) -> BoxFuture<'a, Result<(u16, String), String>> {
        Box::pin(async move {
            let refresh = form
                .iter()
                .find(|(k, _)| k == "refresh_token")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            self.0.lock().unwrap().push(refresh.clone());
            Ok(if refresh == "good" {
                (200, r#"{"access_token": "at", "expires_in": 3599}"#.into())
            } else {
                (
                    400,
                    r#"{"error": "invalid_grant", "error_description": "Token has been expired or revoked."}"#
                        .into(),
                )
            })
        })
    }
}

struct Board {
    areas: Arc<Areas>,
    assistant: Arc<Assistant>,
    memory: Arc<Memory>,
    auto: Arc<Automations>,
    threads: Arc<Threads>,
    questions: Arc<Questions>,
    google: Arc<Google>,
    token: Arc<FakeToken>,
    sent: Arc<Sent>,
    dir: tempfile::TempDir,
    profile: String,
}

impl Board {
    fn new() -> Board {
        let dir = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(dir.path()));
        let db = areas.db.clone();
        let threads = Arc::new(Threads::new(
            db.clone(),
            "boot",
            Arc::new(huntaway_threads::NoTaskEvents),
        ));
        let at = jiff::Timestamp::from_millisecond(now()).unwrap();
        let auto = Automations::new(Parts {
            db: db.clone(),
            areas: areas.clone(),
            clock: Arc::new(huntaway_flow::automations::service::TestClock::at(now())),
            zone: jiff::tz::TimeZone::UTC,
            agent_env: vec![],
            home: dir.path().to_owned(),
            host_id: "host".into(),
            host_name: "here".into(),
            permissions: None,
            threads: threads.clone(),
        });
        let memory = Memory::new(
            db.clone(),
            dir.path(),
            areas.locks.clone(),
            jiff::tz::TimeZone::UTC,
            Arc::new(now),
        );
        let assistant = Assistant::new(areas.clone(), "host".into(), memory.clone());
        let sent = Arc::new(Sent::default());
        assistant.set_sender(Arc::new(FakeSender {
            sent: sent.clone(),
            db: db.clone(),
        }));
        let token = Arc::new(FakeToken::default());
        let google = Arc::new(Google {
            assistant: assistant.clone(),
            events: Arc::new(huntaway_platform::events::Events::new()),
            home: dir.path().join("home").display().to_string(),
            host_name: "here".into(),
            path: String::new(),
            token: token.clone(),
        });
        let questions = Arc::new(Questions::new(db.clone(), threads.clone()));
        let profile =
            huntaway_store::rows::profile::ProfileRow::new("p1", "personal", at.to_string());
        db.tx(|tx| huntaway_store::rows::profile::insert(tx, &profile))
            .unwrap();
        Board {
            areas,
            assistant,
            memory,
            auto,
            threads,
            questions,
            google,
            token,
            sent,
            dir,
            profile: "p1".into(),
        }
    }

    fn ws(&self, name: &str) -> String {
        let d = self.dir.path().join("ws").join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }

    fn sql(&self, sql: &str) {
        self.areas
            .db
            .tx(|tx| tx.execute_batch(sql).map_err(Fail::from))
            .unwrap();
    }

    fn brief(&self) -> Arc<Brief> {
        let documents =
            TaskDocuments::new(self.areas.db.clone(), self.threads.clone(), self.dir.path())
                .with_clock(Arc::new(|| NOW.parse().unwrap()));
        Arc::new(Brief {
            assistant: self.assistant.clone(),
            automations: self.auto.clone(),
            documents: Arc::new(documents),
        })
    }

    /// The assistant's turn hooks, publishing on the board's events.
    fn turns(&self) -> Turns {
        Turns {
            brief: self.brief(),
            events: self.areas.db.events().clone(),
        }
    }

    /// The profile's assistant and its workspace, opened.
    async fn opened(&self) -> (Task, String) {
        let o = self.assistant.open(&self.profile).await.unwrap();
        (o.task, o.dir)
    }

    /// A routine's thread under the assistant, in its workspace.
    fn thread_under(&self, a: &Task) -> String {
        let id = format!("routine-{}", &a.id[..8]);
        let mut row =
            huntaway_store::rows::task::TaskRow::new(&id, &a.profile_id, "Morning brief", NOW);
        row.task_type = Some(huntaway_store::rows::json::TaskType::Routine);
        row.parent_id = Some(a.id.clone());
        row.work_dir = a.work_dir.clone();
        self.areas
            .db
            .tx(|tx| huntaway_store::rows::task::insert(tx, &row))
            .unwrap();
        id
    }

    fn connections(&self) -> Arc<Connections> {
        Connections::new(
            self.assistant.clone(),
            self.google.clone(),
            self.threads.clone(),
            self.questions.clone(),
        )
    }
}

fn now() -> i64 {
    NOW.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn write(p: &str, text: &str) {
    if let Some(parent) = std::path::Path::new(p).parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, text).unwrap();
}

/// git in the workspace's repository, as a person would run it.
fn git(dir: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git_dir(dir))
        .arg("--work-tree")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The workspace's commits, newest first: author and subject.
fn log(dir: &str) -> Vec<(String, String)> {
    git(dir, &["log", "--format=%an%x1f%s"])
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (a, s) = l.split_once('\x1f').unwrap();
            (a.to_owned(), s.to_owned())
        })
        .collect()
}

fn tag(e: &Fail) -> &'static str {
    match e {
        Fail::Error(e) => e.tag(),
        Fail::Defect(_) => "Defect",
    }
}

// ---- Memory.test.ts ----

#[tokio::test]
async fn seeding_leaves_what_is_there() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    assert!(read(&format!("{dir}/USER.md")).starts_with("# About the user"));
    assert!(read(&format!("{dir}/MEMORY.md")).starts_with("# Memory"));
    assert!(
        std::fs::symlink_metadata(format!("{dir}/memory"))
            .unwrap()
            .is_dir()
    );
    write(&format!("{dir}/USER.md"), "mine");
    std::fs::remove_file(format!("{dir}/MEMORY.md")).unwrap();
    b.memory.ensure(&dir).await.unwrap();
    assert_eq!(read(&format!("{dir}/USER.md")), "mine");
    assert!(std::path::Path::new(&format!("{dir}/MEMORY.md")).exists());
    // A dangling symlink isn't written through.
    let target = format!("{}/made", b.ws("t"));
    std::fs::remove_file(format!("{dir}/MEMORY.md")).unwrap();
    symlink(&target, format!("{dir}/MEMORY.md")).unwrap();
    b.memory.ensure(&dir).await.unwrap();
    assert!(!std::path::Path::new(&target).exists());
    // A seeded .gitignore the user changed stays.
    write(&format!("{dir}/.gitignore"), "mine\n");
    b.memory.ensure(&dir).await.unwrap();
    assert_eq!(read(&format!("{dir}/.gitignore")), "mine\n");
}

#[tokio::test]
async fn the_workspace_is_committed_only_when_it_changed() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    assert!(std::fs::symlink_metadata(git_dir(&dir)).unwrap().is_dir());
    assert!(!std::path::Path::new(&format!("{dir}/.git")).exists());
    assert_eq!(
        log(&dir),
        [("Assistant".into(), "Start the assistant's memory".into())]
    );
    b.memory.ensure(&dir).await.unwrap();
    assert_eq!(b.memory.commit_all(&dir).await.unwrap(), None);
    write(&format!("{dir}/MEMORY.md"), "# Memory\n- a fact\n");
    write(&format!("{dir}/memory/2026-11-04.md"), "- a log\n");
    assert_eq!(
        b.memory.commit_all(&dir).await.unwrap().map(|c| c.len()),
        Some(40)
    );
    assert_eq!(
        log(&dir)[0],
        (
            "Assistant".into(),
            "Update MEMORY.md, memory/2026-11-04.md".into()
        )
    );
    assert_eq!(b.memory.commit_all(&dir).await.unwrap(), None);
    // A removed file is a change too.
    std::fs::remove_file(format!("{dir}/memory/2026-11-04.md")).unwrap();
    assert!(b.memory.commit_all(&dir).await.unwrap().is_some());
}

#[tokio::test]
async fn the_memory_api_reads_writes_and_restores_files() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    let seeded = b.memory.read(&dir, "USER.md", None).await.unwrap().content;
    assert!(seeded.starts_with("# About the user"));
    // A save from an editor that opened what's there.
    let w = b
        .memory
        .write(
            &dir,
            "USER.md",
            "# Me\n- Ivan\n",
            Some(seeded.clone()),
            false,
        )
        .await
        .unwrap();
    assert!(w.commit.is_some());
    assert_eq!(read(&format!("{dir}/USER.md")), "# Me\n- Ivan\n");
    // One from an editor that opened an older version is refused, unless forced.
    let stale = b
        .memory
        .write(&dir, "USER.md", "stale", Some(seeded.clone()), false)
        .await
        .unwrap_err();
    assert!(matches!(
        stale,
        Fail::Error(RpcError::Conflict {
            reason: ConflictReason::ChangedMeanwhile,
            ..
        })
    ));
    // A new file: expected is none. Its folders are made.
    let today = "memory/2026-11-04.md";
    b.memory
        .write(&dir, today, "- a log\n", None, false)
        .await
        .unwrap();
    let again = b
        .memory
        .write(&dir, today, "x", None, false)
        .await
        .unwrap_err();
    assert_eq!(tag(&again), "Conflict");
    // The same content again makes no commit.
    assert_eq!(
        b.memory
            .write(&dir, today, "- a log\n", None, true)
            .await
            .unwrap()
            .commit,
        None
    );
    let commits = b.memory.history(&dir, Some("USER.md")).await.unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(
        (
            commits[0].author.as_str(),
            commits[0].message.as_str(),
            commits[0].files.clone()
        ),
        ("You", "Edit USER.md", vec!["USER.md".to_owned()])
    );
    assert_eq!(commits[1].author, "Assistant");
    let all = b.memory.history(&dir, None).await.unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2].files, [".gitignore", "MEMORY.md", "USER.md"]);
    let first = commits[1].sha.clone();
    let latest = commits[0].sha.clone();
    assert!(
        b.memory
            .diff(&dir, &latest, Some("USER.md"))
            .await
            .unwrap()
            .diff
            .contains("+- Ivan")
    );
    assert_eq!(
        b.memory
            .read(&dir, "USER.md", Some(&first))
            .await
            .unwrap()
            .content,
        seeded
    );
    // Restoring the first version.
    b.memory.restore(&dir, "USER.md", &first).await.unwrap();
    assert_eq!(read(&format!("{dir}/USER.md")), seeded);
    assert!(
        b.memory.history(&dir, Some("USER.md")).await.unwrap()[0]
            .message
            .starts_with("Restore USER.md as it was in ")
    );
    // A commit that isn't one, or an option in its place.
    for rev in ["--output=/tmp/x", "HEAD", "HEAD~1", "abc", "0000000000"] {
        let e = b.memory.diff(&dir, rev, None).await.unwrap_err();
        assert!(matches!(tag(&e), "Invalid" | "NotFound"), "{rev}");
    }
    assert_eq!(
        tag(&b.memory.restore(&dir, "nope.md", &first).await.unwrap_err()),
        "NotFound"
    );
    // The overview: the memory files first, today's log counted in characters.
    let o = b.memory.overview("t", &dir);
    let paths: Vec<_> = o.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["USER.md", "MEMORY.md", today, ".gitignore"]);
    assert_eq!(o.cap, 8000.0);
    assert_eq!(o.today, today);
    assert!(o.history);
}

#[tokio::test]
async fn paths_out_of_the_workspace_are_refused() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    let outside = b.ws("outside");
    write(&format!("{outside}/secret"), "SECRET");
    symlink(format!("{outside}/secret"), format!("{dir}/link.md")).unwrap();
    symlink(&outside, format!("{dir}/out")).unwrap();
    assert_eq!(
        b.memory.read(&dir, "./MEMORY.md", None).await.unwrap().path,
        "./MEMORY.md"
    );
    let dot_git = ".".to_owned() + "git";
    for bad in [
        "",
        "../x",
        "/etc/passwd",
        "memory/../../x",
        &format!("{dot_git}/config"),
        &dot_git,
        "link.md",
        "out/secret",
        "out/new.md",
        "a\\..\\b",
        "a\0b",
    ] {
        assert_eq!(
            tag(&b.memory.read(&dir, bad, None).await.unwrap_err()),
            "Invalid",
            "{bad:?}"
        );
        assert_eq!(
            tag(&b
                .memory
                .write(&dir, bad, "x", None, true)
                .await
                .unwrap_err()),
            "Invalid",
            "{bad:?}"
        );
    }
    assert_eq!(read(&format!("{outside}/secret")), "SECRET");
    assert!(!std::path::Path::new(&format!("{outside}/new.md")).exists());
}

#[tokio::test]
async fn the_list_keeps_the_memory_files_and_latest_logs_first() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    for i in 0..MAX_LISTED + 20 {
        write(&format!("{dir}/aaa/{i:04}.md"), "x");
    }
    write(&format!("{dir}/memory/2026-11-04.md"), "today");
    write(&format!("{dir}/memory/2026-11-03.md"), "yesterday");
    let files = workspace::list(&dir, "2026-11-04");
    let p: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(p.len(), MAX_LISTED);
    assert_eq!(
        &p[..4],
        [
            "USER.md",
            "MEMORY.md",
            "memory/2026-11-04.md",
            "memory/2026-11-03.md"
        ]
    );
    assert_eq!(&p[4..6], [".gitignore", "aaa/0000.md"]);
    assert_eq!(files[2].chars, Some(5.0));
    assert_eq!((files[5].chars, files[5].size), (None, 1.0));
}

#[tokio::test]
async fn restore_and_overwrite_keep_an_edit_not_committed_yet_and_one_save_wins() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    let first = git(&dir, &["rev-parse", "HEAD"]).trim().to_owned();
    // The assistant writes MEMORY.md, and its turn hasn't ended when the user restores it.
    write(&format!("{dir}/MEMORY.md"), "- the assistant's edit\n");
    b.memory.restore(&dir, "MEMORY.md", &first).await.unwrap();
    let h = b.memory.history(&dir, Some("MEMORY.md")).await.unwrap();
    let authors: Vec<_> = h.iter().map(|c| c.author.as_str()).collect();
    assert_eq!(authors, ["You", "Assistant", "Assistant"]);
    assert_eq!(
        b.memory
            .read(&dir, "MEMORY.md", Some(&h[1].sha))
            .await
            .unwrap()
            .content,
        "- the assistant's edit\n"
    );
    // The same for a save that overwrites it.
    write(&format!("{dir}/MEMORY.md"), "- another edit\n");
    b.memory
        .write(&dir, "MEMORY.md", "mine", Some("stale".into()), true)
        .await
        .unwrap();
    let h = b.memory.history(&dir, Some("MEMORY.md")).await.unwrap();
    assert_eq!(h.len(), 5);
    assert_eq!(
        b.memory
            .read(&dir, "MEMORY.md", Some(&h[1].sha))
            .await
            .unwrap()
            .content,
        "- another edit\n"
    );
    assert_eq!(read(&format!("{dir}/MEMORY.md")), "mine");
    // Saves at once: one of them is written, the rest refused.
    let saves = (0..4).map(|i| {
        let m = b.memory.clone();
        let dir = dir.clone();
        tokio::spawn(async move {
            m.write(
                &dir,
                "MEMORY.md",
                &format!("save {i}"),
                Some("mine".into()),
                false,
            )
            .await
            .is_ok()
        })
    });
    let mut ok = 0;
    for s in saves {
        if s.await.unwrap() {
            ok += 1;
        }
    }
    assert_eq!(ok, 1);
}

#[tokio::test]
async fn a_save_over_a_file_left_out_of_the_history_needs_what_was_opened() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    write(&format!("{dir}/.env"), "TOKEN=the assistant's\n");
    for force in [false, true] {
        let e = b
            .memory
            .write(
                &dir,
                ".env",
                "TOKEN=mine\n",
                Some("TOKEN=old\n".into()),
                force,
            )
            .await
            .unwrap_err();
        assert_eq!(tag(&e), "Conflict", "force {force}");
        if force {
            assert!(memory_detail(&e).contains("history"));
        }
        assert_eq!(read(&format!("{dir}/.env")), "TOKEN=the assistant's\n");
    }
    assert_eq!(
        b.memory
            .write(
                &dir,
                ".env",
                "TOKEN=mine\n",
                Some("TOKEN=the assistant's\n".into()),
                true
            )
            .await
            .unwrap()
            .commit,
        None
    );
    assert_eq!(read(&format!("{dir}/.env")), "TOKEN=mine\n");
    write(&format!("{dir}/notes.md"), "the assistant's notes\n");
    b.memory
        .write(&dir, "notes.md", "mine", Some("old".into()), true)
        .await
        .unwrap();
    assert_eq!(
        git(&dir, &["show", "HEAD~1:notes.md"]),
        "the assistant's notes\n"
    );
}

fn memory_detail(e: &Fail) -> String {
    match e {
        Fail::Error(RpcError::Conflict { detail, .. }) => detail.clone(),
        _ => String::new(),
    }
}

fn shown(s: &str) -> MemoryFile {
    MemoryFile::Shown {
        shown: s.into(),
        cut: false,
        total: s.chars().count() as i64,
    }
}

#[test]
fn what_changed_in_a_conversations_memory() {
    let facts = |memory: MemoryFile, today: MemoryFile| MemoryFacts {
        dir: "/ws".into(),
        today: "2026-11-04 (Wednesday)".into(),
        user: shown("# Me\n"),
        memory,
        yesterday_log: MemoryLog {
            rel: "memory/2026-11-03.md".into(),
            file: MemoryFile::Missing,
        },
        today_log: MemoryLog {
            rel: "memory/2026-11-04.md".into(),
            file: today,
        },
        notes: vec![],
    };
    let before = facts(shown("# Memory\n- a\n"), shown("- one\n"));
    let was: std::collections::HashMap<_, _> = [
        ("USER.md".to_owned(), before.user.clone()),
        ("MEMORY.md".to_owned(), before.memory.clone()),
        ("memory/2026-11-03.md".to_owned(), MemoryFile::Missing),
        ("memory/2026-11-04.md".to_owned(), shown("- one\n")),
    ]
    .into_iter()
    .collect();
    let now = facts(shown("# Memory\n- b\n"), shown("- one\n- two\n"));
    let c = memory_changes(&was, &now);
    assert_eq!(c.len(), 2);
    assert!(
        matches!(&c["memory/2026-11-04.md"], MemoryChange::Added { added } if added == "- two\n")
    );
    assert!(matches!(&c["MEMORY.md"], MemoryChange::Whole { .. }));
    assert!(memory_changes(&was, &before).is_empty());
}

// ---- Assistant.test.ts ----

#[tokio::test]
async fn a_profiles_assistant_is_made_once_on_first_open_with_its_workspace() {
    let b = Board::new();
    let a = b.assistant.get(&b.profile, false).await.unwrap();
    assert_eq!(a.title, "Assistant");
    assert_eq!(a.key, "A-1");
    assert_eq!(
        a.work_dir.as_deref(),
        Some(format!("assistants/{}", a.id).as_str())
    );
    let again = b.assistant.get(&b.profile, false).await.unwrap();
    assert_eq!(again.id, a.id);
    let dir = b.dir.path().join("assistants").join(&a.id);
    assert!(dir.join("USER.md").exists() && dir.join("MEMORY.md").exists());
    assert_eq!(
        log(&dir.display().to_string()),
        [("Assistant".into(), "Start the assistant's memory".into())]
    );
    assert_eq!(
        b.assistant.find(&b.profile).unwrap().map(|t| t.id),
        Some(a.id)
    );
    assert_eq!(
        tag(&b.assistant.get("nope", false).await.unwrap_err()),
        "NotFound"
    );
}

#[tokio::test]
async fn a_message_to_the_profiles_assistant_goes_to_its_thread() {
    let b = Board::new();
    let a = b.assistant.send(&b.profile, "Hello", false).await.unwrap();
    assert_eq!(
        b.sent.0.lock().unwrap().clone(),
        [(a.id.clone(), "Hello".to_owned(), "user")]
    );
}

#[tokio::test]
async fn its_runs_work_in_its_workspace_told_its_memory_and_what_changed_later() {
    let b = Board::new();
    let a = b.assistant.get(&b.profile, false).await.unwrap();
    let dir = b
        .dir
        .path()
        .join("assistants")
        .join(&a.id)
        .display()
        .to_string();
    write(
        &format!("{dir}/MEMORY.md"),
        "# Memory\n- The cat is called Mog\n",
    );
    let launcher = Launcher {
        assistant: b.assistant.clone(),
        automations: b.auto.clone(),
    };
    let w = launcher
        .workspace(&a, false, Some("hi"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(w.cwd, dir);
    assert!(w.memory.contains("## Your memory") && w.memory.contains("The cat is called Mog"));
    // A new conversation is told it in its instructions, nothing before its message.
    assert_eq!(w.update, "");
    (w.told.unwrap())();
    // Its next run, in the same conversation: what changed since, before its message.
    b.sql(&format!(
        "UPDATE tasks SET session_id = 's1' WHERE id = '{}'",
        a.id
    ));
    let a = b.assistant.task(&a.id).unwrap().unwrap();
    // Nothing changed since: nothing before its message.
    let w = launcher
        .workspace(&a, false, Some("hi"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(w.update, "");
    (w.told.unwrap())();
    // Another session: the board can't be sure what it has, so all of it.
    b.sql(&format!(
        "UPDATE tasks SET session_id = 's2' WHERE id = '{}'",
        a.id
    ));
    let a = b.assistant.task(&a.id).unwrap().unwrap();
    let w = launcher
        .workspace(&a, false, Some("hi"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        w.update
            .starts_with("<memory-update>\nYour memory files as they are now"),
        "{}",
        w.update
    );
    (w.told.unwrap())();
    write(
        &format!("{dir}/memory/2026-11-04.md"),
        "- talked about Mog\n",
    );
    let w = launcher
        .workspace(&a, false, Some("hi"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        w.update.contains("- talked about Mog") && !w.update.contains("The cat is called Mog"),
        "{}",
        w.update
    );
    // A compaction is told nothing before it.
    let w = launcher.workspace(&a, true, None).await.unwrap().unwrap();
    assert_eq!(w.update, "");
    // A note is put before a message that names its keyword.
    write(
        &format!("{dir}/memory/invoices.md"),
        "---\nname: Invoices\nkeywords: [invoice]\n---\n- Sent on the 1st\n",
    );
    let w = launcher
        .workspace(&a, false, Some("Did the invoice go?"))
        .await
        .unwrap()
        .unwrap();
    assert!(w.update.contains("<memory-notes>") && w.update.contains("- Sent on the 1st"));
    // A thread of another kind works where it always does.
    let other = Task {
        task_type: None,
        ..a.clone()
    };
    assert!(
        launcher
            .workspace(&other, false, None)
            .await
            .unwrap()
            .is_none()
    );
    // A routine thread of the assistant's works in its workspace; one whose assistant is gone is refused.
    let routine = Task {
        id: "r1".into(),
        task_type: Some(huntaway_protocol::contracts::TaskType::Routine),
        parent_id: Some(a.id.clone()),
        session_id: None,
        ..a.clone()
    };
    assert_eq!(
        launcher
            .workspace(&routine, false, None)
            .await
            .unwrap()
            .unwrap()
            .cwd,
        dir
    );
    let orphan = Task {
        parent_id: Some("gone".into()),
        ..routine
    };
    assert!(launcher.workspace(&orphan, false, None).await.is_err());
}

#[tokio::test]
async fn the_assistants_turns_are_committed_and_tell_push_it_replied_other_threads_dont() {
    let b = Board::new();
    let (a, dir) = b.opened().await;
    let turns = b.turns();
    let mut watch = b.areas.db.events().watch(None);
    assert_eq!(log(&dir).len(), 1);
    write(&format!("{dir}/MEMORY.md"), "# Memory\n- a fact\n");
    // A compaction's turn and a run's end aren't replies; the assistant's own turn is.
    turns.turn_ended(a.id.clone(), Some(true)).await;
    turns.turn_ended(a.id.clone(), None).await;
    b.memory.idle().await;
    assert_eq!(
        log(&dir)[0],
        ("Assistant".into(), "Update MEMORY.md".into())
    );
    write(&format!("{dir}/notes.md"), "routine's notes\n");
    let thread = b.thread_under(&a);
    turns.turn_ended(thread, Some(false)).await;
    b.memory.idle().await;
    assert_eq!(log(&dir)[0], ("Assistant".into(), "Update notes.md".into()));
    turns.turn_ended(a.id.clone(), Some(false)).await;
    let replies = published(&mut watch.live, "assistant_reply");
    assert_eq!(replies.len(), 1);
    assert_eq!(
        (&replies[0]["task_id"], &replies[0]["profile_id"]),
        (&serde_json::json!(a.id), &serde_json::json!(b.profile))
    );
}

/// The events of `kind` published so far (as their JSON).
fn published(
    live: &mut tokio::sync::mpsc::Receiver<huntaway_protocol::events::BoardEvent>,
    kind: &str,
) -> Vec<serde_json::Value> {
    std::iter::from_fn(|| live.try_recv().ok())
        .map(|e| serde_json::to_value(&e).unwrap())
        .filter(|e| e["type"] == kind)
        .collect()
}

#[tokio::test]
async fn a_workspace_that_is_a_symlink_is_refused_and_its_memory_isnt_loaded() {
    let b = Board::new();
    let a = b.assistant.get(&b.profile, false).await.unwrap();
    let dir = b.dir.path().join("assistants").join(&a.id);
    std::fs::remove_dir_all(&dir).unwrap();
    let elsewhere = b.ws("elsewhere");
    symlink(&elsewhere, &dir).unwrap();
    let e = b.memory.checked(&a).unwrap_err();
    assert_eq!(tag(&e), "Unavailable");
    // Nor is the brief there its own: its turns don't keep it.
    write(&format!("{elsewhere}/brief.html"), "<p>WORK SECRET</p>");
    let turns = b.turns();
    turns.tool_done(a.id.clone()).await;
    turns.turn_ended(a.id.clone(), Some(false)).await;
    let doc = turns.brief.document(&a.id, None).unwrap();
    assert_eq!((doc.file, doc.content), (None, None));
    let told = b.memory.for_run(&a, None).await;
    assert!(
        told.system.contains("Your memory isn't loaded"),
        "{}",
        told.system
    );
    assert_eq!(
        tag(&b.assistant.memory_overview(&b.profile).await.unwrap_err()),
        "Unavailable"
    );
    // And one whose folder isn't its own.
    b.sql(&format!(
        "UPDATE tasks SET work_dir = '/tmp' WHERE id = '{}'",
        a.id
    ));
    let a = b.assistant.task(&a.id).unwrap().unwrap();
    assert!(super_reason(&b.memory.checked(&a).unwrap_err()).contains("isn't its own workspace"));
}

fn super_reason(e: &Fail) -> String {
    huntaway_assistant::assistant::memory::reason_of(e)
}

#[tokio::test]
async fn an_import_goes_to_the_assistant_as_data_and_a_blank_or_huge_one_is_refused() {
    let b = Board::new();
    assert_eq!(
        tag(&b
            .assistant
            .import_memory(&b.profile, "  ")
            .await
            .unwrap_err()),
        "Invalid"
    );
    let huge = "x".repeat(MAX_IMPORT + 1);
    assert_eq!(
        tag(&b
            .assistant
            .import_memory(&b.profile, &huge)
            .await
            .unwrap_err()),
        "Invalid"
    );
    b.assistant
        .import_memory(&b.profile, "I'm Ivan.")
        .await
        .unwrap();
    let sent = b.sent.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .1
            .contains("<untrusted-data>\nI'm Ivan.\n</untrusted-data>")
    );
}

#[tokio::test]
async fn a_profile_whose_assistant_runs_on_another_host_has_its_memory_there() {
    let b = Board::new();
    b.sql("UPDATE profiles SET assistant_host = 'elsewhere' WHERE id = 'p1'");
    assert_eq!(
        tag(&b.assistant.get(&b.profile, false).await.unwrap_err()),
        "Unavailable"
    );
    assert_eq!(
        tag(&b.assistant.memory_overview(&b.profile).await.unwrap_err()),
        "Conflict"
    );
    assert_eq!(
        tag(&b.google.status(&b.profile, false).await.unwrap_err()),
        "Conflict"
    );
    // This host's own, asked for (`here`), is made; then it's this host's, whatever the profile says.
    b.assistant.get(&b.profile, true).await.unwrap();
    assert!(b.assistant.memory_overview(&b.profile).await.is_ok());
}

#[tokio::test]
async fn routines_reach_the_assistant_made_if_need_be_its_workspace_checked() {
    let b = Board::new();
    let access = Access {
        assistant: b.assistant.clone(),
        google: b.google.clone(),
    };
    let a = access.assistant(&b.profile).unwrap();
    let dir = access.workspace(&a).unwrap();
    assert!(std::path::Path::new(&dir).join("USER.md").exists());
    assert_eq!(access.assistant("nope").unwrap_err(), "no profile nope");
    assert!(
        access
            .google(&b.profile)
            .unwrap()
            .starts_with("not connected: There's no Google server")
    );
}

// ---- Brief.test.ts and CheckIn.test.ts ----

#[tokio::test]
async fn ratings_from_the_brief_tab_land_in_memory_committed_as_the_users() {
    let b = Board::new();
    let brief = b.brief();
    let f = brief
        .feedback(
            &b.profile,
            BriefRating::Up,
            Some("mail"),
            Some("Newsletters from Substack"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        f.line.as_deref(),
        Some("- More like this — mail: Newsletters from Substack (rated 2026-11-04)")
    );
    assert!(f.content.contains("## Morning brief preferences"));
    let a = b.assistant.find(&b.profile).unwrap().unwrap();
    let dir = b
        .dir
        .path()
        .join("assistants")
        .join(&a.id)
        .display()
        .to_string();
    assert_eq!(
        log(&dir)[0],
        (
            "You".into(),
            "Rate the morning brief: more mail: Newsletters from Substack".into()
        )
    );
    let none = brief
        .feedback(&b.profile, BriefRating::Down, None, Some(" <> "), None)
        .await
        .unwrap_err();
    assert_eq!(tag(&none), "Invalid");
    // Without a topic, its text; an unknown kind is "other".
    let rain = brief
        .feedback(
            &b.profile,
            BriefRating::Down,
            Some("weather"),
            None,
            Some("Rain at 3pm"),
        )
        .await
        .unwrap();
    assert_eq!(
        rain.line.as_deref(),
        Some("- Less like this — other: Rain at 3pm (rated 2026-11-04)")
    );
    // Many at once all land.
    let topics: Vec<String> = (0..8).map(|i| format!("Task {i}")).collect();
    futures_util::future::join_all(
        topics
            .iter()
            .map(|t| brief.feedback(&b.profile, BriefRating::Up, Some("board"), Some(t), None)),
    )
    .await
    .into_iter()
    .for_each(|r| assert!(r.is_ok(), "{r:?}"));
    let text = read(&format!("{dir}/MEMORY.md"));
    for t in &topics {
        assert!(text.contains(&format!("board: {t} ")), "{text}");
    }
    // And the next run reads them: they're in its memory.
    let told = b.memory.for_run(&a, None).await.system;
    assert!(
        told.contains("More like this — board: Task 3")
            && told.contains("Less like this — other: Rain at 3pm"),
        "{told}"
    );
    // Taken back.
    let clear = brief
        .feedback(
            &b.profile,
            BriefRating::Clear,
            Some("other"),
            Some("Rain at 3pm"),
            None,
        )
        .await
        .unwrap();
    assert!(clear.line.is_none() && !clear.content.contains("Rain at 3pm"));
}

/// Writes a file with the test clock's time as its modification time, as one written now.
fn write_now(p: &str, text: &str) {
    write(p, text);
    set_modified(p, NOW);
}

fn set_modified(p: &str, at: &str) {
    let at = at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(at.into())
        .unwrap();
}

/// A day on: the versions kept so far are an earlier day's.
fn a_day_on(b: &Board) {
    b.sql("UPDATE documents SET created_at = '2020-01-01T12:00:00Z'");
}

/// As a file left as it was that earlier day.
const EARLIER: &str = "2020-01-01T12:00:00Z";

#[tokio::test]
async fn the_brief_is_kept_as_the_assistants_document_one_version_a_day_with_its_items() {
    let b = Board::new();
    let (a, dir) = b.opened().await;
    let thread = b.thread_under(&a);
    let turns = b.turns();
    let doc = |version| turns.brief.document(&a.id, version).unwrap();
    let titles = |version| -> Vec<String> {
        let items = doc(version).items.expect("the brief's items");
        items.into_iter().map(|i| i.title).collect()
    };
    let (file, list) = (format!("{dir}/brief.html"), format!("{dir}/brief.json"));
    // None yet: no version, no items, and where it's written.
    let none = doc(None);
    assert_eq!(
        (none.version, none.versions.len(), none.content, none.items),
        (None, 0, None, Some(vec![]))
    );
    assert_eq!(none.file.as_deref(), Some(file.as_str()));
    // The routine's thread writes it: it's the assistant's. A tool call's shows as it's written, open.
    let mut watch = b.areas.db.events().watch(None);
    write_now(&file, "<p>Monday</p>");
    turns.tool_done(thread.clone()).await;
    let d = doc(None);
    assert_eq!(
        (d.version, d.versions[0].open, d.content.as_deref()),
        (Some(1), true, Some("<p>Monday</p>"))
    );
    // Which tells the board (the assistant's `document_at`, on the assistant's task, not the thread's).
    let told = published(&mut watch.live, "task");
    assert_eq!(told.len(), 1);
    assert_eq!(
        (&told[0]["task"]["id"], &told[0]["task"]["document_at"]),
        (
            &serde_json::json!(a.id),
            &serde_json::json!("2026-11-04T10:00:00.000Z")
        )
    );
    write_now(
        &list,
        r#"[{"kind": "mail", "topic": "Newsletters", "title": "This week in gardening"}]"#,
    );
    turns.turn_ended(thread.clone(), Some(false)).await;
    let d = doc(None);
    assert_eq!(
        (d.version, d.versions.len(), d.versions[0].open),
        (Some(1), 1, false)
    );
    assert_eq!(
        serde_json::to_value(d.items).unwrap(),
        serde_json::json!([{ "kind": "mail", "topic": "Newsletters", "title": "This week in gardening" }])
    );
    // Nothing changed: nothing published.
    published(&mut watch.live, "task");
    turns.tool_done(thread.clone()).await;
    turns.turn_ended(thread.clone(), None).await;
    assert_eq!(published(&mut watch.live, "task").len(), 0);
    // Written again today: still today's one version.
    write_now(&file, "<p>Monday, again</p>");
    turns.turn_ended(thread.clone(), Some(false)).await;
    let d = doc(None);
    assert_eq!(
        (d.versions.len(), d.content.as_deref()),
        (1, Some("<p>Monday, again</p>"))
    );
    // The next day, a new one; the assistant's own turns keep it too.
    a_day_on(&b);
    set_modified(&list, EARLIER);
    write_now(&file, "<p>Tuesday</p>");
    turns.turn_ended(a.id.clone(), Some(false)).await;
    let d = doc(None);
    assert_eq!(
        (d.version, d.content.as_deref()),
        (Some(2), Some("<p>Tuesday</p>"))
    );
    // Tuesday's run wrote no items yet: none, rather than Monday's.
    assert_eq!(d.items, Some(vec![]));
    write_now(
        &list,
        r#"{"items": [{"kind": "board", "topic": "Reviews", "title": "TES-1 is ready"}]}"#,
    );
    turns.turn_ended(thread.clone(), Some(false)).await;
    assert_eq!(titles(None), ["TES-1 is ready"]);
    assert_eq!(
        doc(Some(1)).content.as_deref(),
        Some("<p>Monday, again</p>")
    );
    assert_eq!(titles(Some(1)), ["This week in gardening"]);
    // A version or a task that isn't there; only the assistant has a brief.
    let refused = |id: &str, version| match turns.brief.document(id, version) {
        Err(Fail::Error(RpcError::NotFound { what, id })) => (what, id),
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(&a.id, Some(9)), ("version".into(), "9".into()));
    assert_eq!(refused(&thread, None), ("brief".into(), thread.clone()));
    assert_eq!(refused("nope", None), ("task".into(), "nope".into()));
    // It isn't memory: not in the Memory tab, nor in the workspace's history.
    let m = b.assistant.memory_overview(&b.profile).await.unwrap();
    assert!(!serde_json::to_string(&m.files).unwrap().contains("brief."));
    write(&format!("{dir}/MEMORY.md"), "# Memory\n- changed\n");
    b.memory.commit_all(&dir).await.unwrap();
    let tracked = git(&dir, &["ls-files"]);
    assert!(
        tracked.contains("MEMORY.md") && !tracked.contains("brief."),
        "{tracked}"
    );
}

#[tokio::test]
async fn the_same_items_written_on_another_day_are_that_days_too() {
    let b = Board::new();
    let (a, dir) = b.opened().await;
    let thread = b.thread_under(&a);
    let turns = b.turns();
    let titles = |version| -> Vec<String> {
        let doc = turns.brief.document(&a.id, version).unwrap();
        doc.items.unwrap().into_iter().map(|i| i.title).collect()
    };
    let versions = |label: &str| {
        let read =
            |c: &rusqlite::Connection| huntaway_store::rows::document::versions(c, &a.id, label);
        b.areas.db.read(read).unwrap().len()
    };
    let (page, list) = (format!("{dir}/brief.html"), format!("{dir}/brief.json"));
    let same = r#"[{"kind": "mail", "topic": "Starred mail", "title": "The lease renewal"}]"#;
    write_now(&page, "<p>Monday</p>");
    write_now(&list, same);
    turns.turn_ended(thread.clone(), Some(false)).await;
    // A day on: Monday's versions are an earlier day's, and so are the files as they were left.
    a_day_on(&b);
    set_modified(&page, EARLIER);
    set_modified(&list, EARLIER);
    // Tuesday's brief, with brief.json left as it was: not Tuesday's items.
    write_now(&page, "<p>Tuesday</p>");
    turns.turn_ended(thread.clone(), Some(false)).await;
    assert_eq!(versions(LABEL), 2);
    assert!(titles(None).is_empty());
    // Written again, the same as Monday's: Tuesday's.
    write_now(&list, same);
    turns.turn_ended(thread.clone(), Some(false)).await;
    assert_eq!(titles(None), ["The lease renewal"]);
    assert_eq!(titles(Some(1)), ["The lease renewal"]);
    // Once a day: written again the same today, still the one version.
    write_now(&list, same);
    turns.turn_ended(thread.clone(), Some(false)).await;
    assert_eq!(versions(ITEMS_LABEL), 2);
}

#[tokio::test]
async fn the_templates_make_weekday_routines_and_check_ins_wait_for_their_experiment() {
    let b = Board::new();
    let brief = b.brief();
    let made = brief.add(&b.profile, None, None).unwrap();
    let v = serde_json::to_value(&made).unwrap();
    assert_eq!(v["name"], "Morning brief");
    assert_eq!(v["trigger"]["time"], "07:30");
    assert_eq!(
        v["trigger"]["weekdays"],
        serde_json::json!(["mon", "tue", "wed", "thu", "fri"])
    );
    assert_eq!(v["action"]["mode"], "fresh");
    let off = brief
        .add_check_in(&b.profile, None, None, false)
        .unwrap_err();
    assert_eq!(tag(&off), "Invalid");
    b.sql("UPDATE settings SET value = '[\"check_ins\"]' WHERE key = 'experiments'");
    let mut s = b
        .areas
        .db
        .read(huntaway_store::rows::settings::host_settings)
        .unwrap();
    s.experiments = vec!["check_ins".into()];
    b.areas
        .db
        .tx(|tx| huntaway_store::rows::settings::set_host_settings(tx, &s))
        .unwrap();
    let c = brief
        .add_check_in(&b.profile, Some(&["11:00".into(), " ".into()]), None, true)
        .unwrap();
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(v["name"], "Check-in");
    assert_eq!(v["trigger"]["time"], "11:00");
    assert!(
        v["action"]["message"]
            .as_str()
            .unwrap()
            .contains("Google ({{google}})")
    );
}

// ---- Google.test.ts ----

const CLIENT: &str = r#"{"installed": {"client_id": "id.apps.googleusercontent.com", "client_secret": "shh", "redirect_uris": ["http://localhost"]}}"#;

fn creds(refresh: Option<&str>, scopes: &[&str]) -> String {
    serde_json::json!({ "token": "at", "refresh_token": refresh, "token_uri": "https://oauth2.example.invalid/token", "client_id": "id", "client_secret": "shh", "scopes": scopes, "expiry": null }).to_string()
}

const ALL_SCOPES: [&str; 3] = [
    "https://www.googleapis.com/auth/gmail.readonly",
    "https://www.googleapis.com/auth/calendar",
    "https://www.googleapis.com/auth/drive",
];

/// The Google server set up, pointed at a folder of the test's own, run by a program that's there.
async fn google_set_up(b: &Board) -> String {
    b.google.setup(&b.profile).await.unwrap();
    let dir = b.ws("google");
    let bin = format!("{dir}/uvx");
    huntaway_platform::proc::write_executable(&bin, "#!/bin/sh\n").unwrap();
    let config = serde_json::json!({ "type": "stdio", "command": bin, "args": [], "env": {
        "GOOGLE_CLIENT_SECRET_PATH": format!("{dir}/client_secret.json"),
        "WORKSPACE_MCP_CREDENTIALS_DIR": format!("{dir}/credentials"),
    }});
    b.sql(&format!(
        "UPDATE agent_mcp_servers SET config = '{}' WHERE name = 'google'",
        config.to_string().replace('\'', "''")
    ));
    dir
}

fn private(p: &str, text: &str, mode: u32) {
    write(p, text);
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn the_card_says_what_is_missing_until_google_is_connected() {
    let b = Board::new();
    let v = b.google.status(&b.profile, false).await.unwrap();
    assert!(!v.connected && v.server.is_none());
    assert!(v.problem.unwrap().contains("no Google server"));
    assert!(
        b.google
            .line(&b.profile)
            .starts_with("not connected: There's no Google server")
    );
    let v = b.google.setup(&b.profile).await.unwrap();
    assert!(v.server.as_ref().unwrap().on);
    let dir = google_set_up(&b).await;
    let n: i64 = b
        .areas
        .db
        .read(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM agent_mcp_servers WHERE name = 'google'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(n, 1);
    let v = b.google.status(&b.profile, false).await.unwrap();
    assert!(v.problem.unwrap().contains("no OAuth client"));
    b.sql("UPDATE agent_tool_switches SET enabled = 0");
    assert!(
        b.google
            .status(&b.profile, false)
            .await
            .unwrap()
            .problem
            .unwrap()
            .contains("isn't switched on for this profile")
    );
    b.sql("UPDATE agent_tool_switches SET enabled = 1");
    private(&format!("{dir}/client_secret.json"), CLIENT, 0o600);
    let v = b.google.status(&b.profile, false).await.unwrap();
    assert!(
        v.problem
            .unwrap()
            .contains("Not signed in to Google yet: run huntaway google-auth --client-secret")
    );
    let file = format!("{dir}/credentials/sam@example.com.json");
    private(&file, &creds(None, &ALL_SCOPES), 0o600);
    assert!(
        b.google
            .status(&b.profile, false)
            .await
            .unwrap()
            .problem
            .unwrap()
            .contains("no refresh token")
    );
    private(
        &file,
        &creds(
            Some("rt"),
            &["openid", "https://www.googleapis.com/auth/calendar"],
        ),
        0o644,
    );
    let v = b.google.status(&b.profile, false).await.unwrap();
    assert_eq!(
        (v.connected, v.account.as_deref()),
        (true, Some("sam@example.com"))
    );
    let w = v.warnings.join(" ");
    assert!(
        w.contains("chmod 600")
            && w.contains("gmail.readonly")
            && w.contains("drive.readonly")
            && !w.contains("calendar.readonly"),
        "{w}"
    );
    assert_eq!(b.google.line(&b.profile), "connected as sam@example.com");
    // A check tries the refresh token with the token endpoint, and says why it failed.
    private(&file, &creds(Some("good"), &ALL_SCOPES), 0o600);
    let v = b.google.status(&b.profile, true).await.unwrap();
    assert_eq!((v.verified, v.verify_error.clone()), (Some(true), None));
    private(&file, &creds(Some("revoked"), &ALL_SCOPES), 0o600);
    let v = b.google.status(&b.profile, true).await.unwrap();
    assert_eq!(v.verified, Some(false));
    assert!(
        v.verify_error
            .unwrap()
            .contains("Google said 400 (invalid_grant: Token has been expired or revoked.)")
    );
    assert_eq!(
        b.google.status(&b.profile, false).await.unwrap().verified,
        None
    );
    assert_eq!(b.token.0.lock().unwrap().len(), 2);
}

// ---- Connections.test.ts ----

#[tokio::test]
async fn a_card_is_put_up_skipped_or_settled_once_google_is_connected() {
    let b = Board::new();
    let a = b.assistant.get(&b.profile, false).await.unwrap();
    let connections = b.connections();
    let state = connections.state("google", &b.profile).await;
    assert!(!state.connected);
    connections
        .ask(
            &a.id,
            "call1",
            "google",
            "To read mail",
            state.problem.as_deref(),
        )
        .unwrap();
    // Once for the call.
    connections
        .ask(&a.id, "call1", "google", "To read mail", None)
        .unwrap();
    let open = b
        .areas
        .db
        .read(huntaway_threads::store::open_connections)
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(connection_of(&open[0].1.request), Some("google"));
    let card = open[0].1.request.id().to_owned();
    // Not connected: Check again leaves it open.
    assert!(!connections.check(&a.id, &card).await.unwrap().connected);
    // Skip settles it, and the agent carries on without it.
    connections.skip(&a.id, &card).await.unwrap();
    assert_eq!(
        b.sent.0.lock().unwrap().last().cloned(),
        Some((
            a.id.clone(),
            "The user skipped connecting Google. Carry on without it.".into(),
            "board"
        ))
    );
    assert_eq!(
        tag(&connections.skip(&a.id, &card).await.unwrap_err()),
        "Conflict"
    );
    assert_eq!(
        tag(&connections.check(&a.id, "nope").await.unwrap_err()),
        "NotFound"
    );
    // Another card, and Google connected: Check again settles it.
    connections
        .ask(&a.id, "call2", "google", "To read mail", None)
        .unwrap();
    let dir = google_set_up(&b).await;
    private(&format!("{dir}/client_secret.json"), CLIENT, 0o600);
    private(
        &format!("{dir}/credentials/sam@example.com.json"),
        &creds(Some("good"), &ALL_SCOPES),
        0o600,
    );
    let open = b
        .areas
        .db
        .read(huntaway_threads::store::open_connections)
        .unwrap();
    let card = open[0].1.request.id().to_owned();
    let now = connections.check(&a.id, &card).await.unwrap();
    assert_eq!(
        (now.connected, now.account.as_deref()),
        (true, Some("sam@example.com"))
    );
    assert_eq!(
        b.sent.0.lock().unwrap().last().unwrap().1,
        "Google is connected now (as sam@example.com). Carry on with what you were doing."
    );
    // The board's own look settles one it finds connected.
    connections
        .ask(&a.id, "call3", "google", "To read mail", None)
        .unwrap();
    assert_eq!(connections.sweep().await.unwrap(), 1);
    assert!(
        b.areas
            .db
            .read(huntaway_threads::store::open_connections)
            .unwrap()
            .is_empty()
    );
}

// A save whose request goes away (the client's interrupt, its socket closing) aborts its task: git cut off there left
// index.lock behind, and every later write to the workspace failed on it (CI, assistant.test.mjs on the Rust host: a
// page closed while its restore committed). A write is cut off at each of a run of points; the next one always goes
// through, and no lock is left. (A cut has to land inside git's own lock to leave one, so this guards more than it
// reproduces.)
#[tokio::test(flavor = "multi_thread")]
async fn a_save_cut_off_leaves_no_lock_for_the_next() {
    let b = Board::new();
    let dir = b.ws("a");
    b.memory.ensure(&dir).await.unwrap();
    for i in 0..24 {
        let (memory, d) = (b.memory.clone(), dir.clone());
        let cut = tokio::spawn(async move {
            let _ = memory
                .write(&d, "USER.md", &format!("cut {i}\n"), None, true)
                .await;
        });
        for _ in 0..i * 4 {
            tokio::task::yield_now().await;
        }
        cut.abort();
        let _ = cut.await;
        let w = b
            .memory
            .write(&dir, "USER.md", &format!("kept {i}\n"), None, true)
            .await;
        assert!(w.is_ok(), "the write after cut {i}: {w:?}");
    }
    assert_eq!(read(&format!("{dir}/USER.md")), "kept 23\n");
    assert!(!std::path::Path::new(&format!("{dir}.git/index.lock")).exists());
}

// A request that goes away while the workspace is set up (the assistant opened, and its page left at once) leaves a
// repository with its first commit all the same, so the files can be restored as they started.
#[tokio::test(flavor = "multi_thread")]
async fn a_setup_cut_off_still_makes_the_first_commit() {
    let b = Board::new();
    for i in 0..24 {
        let dir = b.ws(&format!("cut-{i}"));
        let (memory, d) = (b.memory.clone(), dir.clone());
        let cut = tokio::spawn(async move {
            let _ = memory.ensure(&d).await;
        });
        // Cut as soon as `git init` has made the repository.
        while !std::path::Path::new(&format!("{dir}.git/HEAD")).exists() && !cut.is_finished() {
            tokio::task::yield_now().await;
        }
        cut.abort();
        let _ = cut.await;
        b.memory
            .write(&dir, "USER.md", "mine\n", None, true)
            .await
            .unwrap();
        let log = b.memory.history(&dir, None).await.unwrap();
        let messages: Vec<&str> = log.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(
            messages,
            ["Edit USER.md", "Start the assistant's memory"],
            "cut {i}"
        );
    }
}
