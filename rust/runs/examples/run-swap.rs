//! A run across the switch between the two servers, by hand (docs/plan/rust/03-testing.md, Folder, step 4, until the
//! Rust host runs agents itself): on a stopped test server's data folder (never the live board's),
//!
//! - `run-swap reattach <data dir>` re-attaches the runs a TypeScript server left going (`Recovery`), follows them
//!   from the offsets it saved, printing each line, then interrupts each and closes its input, and waits for its
//!   exit. The rows stay `running`, with the offsets this saved, for the TypeScript server to end when it starts again.
//! - `run-swap start <data dir> <task id> <text>` starts a run of the task under ia-shim with this crate's fake-claude,
//!   launched as the task's latest run was (its `spec.json`, `system-prompt.md`, `mcp.json`, `mcp-run.json`), with
//!   `<text>` as the user's message, and leaves it going (`running`) for the TypeScript server to adopt.
//!
//! `cargo run -p huntaway-runs --example run-swap -- reattach $HUNTAWAY_TEST_DATA_DIR`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use huntaway_platform::changes::{Change, Changes};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_runs::dir::RunDir;
use huntaway_runs::follower::RunFollower;
use huntaway_runs::output::{BoxFuture, HandleError, RunOutput};
use huntaway_runs::recovery::{Adopted, Recovery};
use huntaway_runs::repo::RunRepo;
use huntaway_runs::shim::{ProcessSpec, Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::run::Launch;
use serde_json::json;

struct Print {
    repo: Arc<RunRepo>,
    seen: tokio::sync::mpsc::UnboundedSender<()>,
}

impl RunOutput for Print {
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>> {
        Box::pin(async move {
            let shown: String = line.chars().take(160).collect();
            println!("run={} end={end} {shown}", run.id);
            self.repo.save_offset(&run.id, end, None)?;
            let _ = self.seen.send(());
            Ok(())
        })
    }
}

fn target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = DataDir::open(&PathBuf::from(&args[1])).unwrap();
    let (db, _) = Db::open(&data, Arc::new(Events::new()), true, &mut |_| {}).unwrap();
    let db = Arc::new(db);
    let dir = Arc::new(RunDir::new(&data, "0.1.0"));
    let repo = Arc::new(RunRepo::new(db.clone()));
    let shim = Arc::new(Shim::new(
        dir.clone(),
        ShimConfig {
            shim_bin: Some(target().join("ia-shim")),
            exe: None,
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            agent_env: vec![],
            target_dir: None,
        },
    ));
    match args[0].as_str() {
        "reattach" => reattach(dir, repo, shim).await,
        "start" => start(&db, &dir, &repo, &shim, &args[2], &args[3]).await,
        other => panic!("unknown command {other}"),
    }
}

async fn reattach(dir: Arc<RunDir>, repo: Arc<RunRepo>, shim: Arc<Shim>) {
    let changes = Arc::new(Changes::<Change>::new());
    let (seen, mut lines) = tokio::sync::mpsc::unbounded_channel();
    let output = Arc::new(Print {
        repo: repo.clone(),
        seen,
    });
    let follower = Arc::new(RunFollower::new(
        dir.clone(),
        repo.clone(),
        shim.clone(),
        changes.clone(),
        output,
    ));
    let recovery = Recovery::new(
        dir.clone(),
        repo.clone(),
        shim,
        follower.clone(),
        changes.clone(),
    );
    let adopted = recovery.reattach();
    let mut live = vec![];
    for a in &adopted {
        match a {
            Adopted::Resumed(run) => {
                println!("adopted run={} at offset {}", run.id, run.out_offset);
                live.push(run.id.clone());
            }
            Adopted::GivenUp { run, error } => println!("gave up run={}: {error}", run.id),
        }
    }
    // Once nothing more has come for a second, each is interrupted and its input closed, as a stop does.
    while tokio::time::timeout(Duration::from_secs(1), lines.recv())
        .await
        .is_ok()
    {}
    for id in &live {
        let folder = dir.folder(id);
        let interrupt = json!({"type": "control_request", "request_id": "stop-run-swap", "request": {"subtype": "interrupt"}});
        println!(
            "run={id} interrupted: {}",
            folder.append_input(&interrupt.to_string()).unwrap()
        );
        folder.close_input().unwrap();
    }
    for _ in &live {
        if let Change::RunExited { run, exit, .. } = changes.take().await {
            let row = repo.get(&run).unwrap().unwrap();
            println!(
                "exited run={run} {exit:?}; its row {} at offset {}",
                row.phase, row.out_offset
            );
        }
    }
}

async fn start(db: &Db, dir: &RunDir, repo: &RunRepo, shim: &Shim, task: &str, text: &str) {
    let before = repo
        .latest(task, None)
        .unwrap()
        .expect("the task has run before");
    let old = dir.folder(&before.id);
    let spec = old.spec().expect("its spec.json");
    let run = repo
        .insert(&NewRun {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: task.into(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: huntaway_store::columns::now_timestamp(),
        })
        .unwrap();
    db.tx(|tx| {
        tx.execute(
            "UPDATE tasks SET running = 1, status = 'in_progress', attention_reason = NULL WHERE id = ?1",
            [task],
        )
    })
    .unwrap();
    let args: Vec<String> = spec
        .args
        .iter()
        .map(|a| a.replace(&before.id, &run.id))
        .collect();
    // The first line of its prompt (the `initialize`), for this run, then the user's message.
    let old_prompt = std::fs::read_to_string(old.file("prompt")).unwrap();
    let initialize = old_prompt
        .lines()
        .next()
        .unwrap()
        .replace(&before.id, &run.id);
    let uuid = uuid::Uuid::new_v4().to_string();
    let message = json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]},
                         "parent_tool_use_id": null, "session_id": "", "uuid": uuid});
    let launch = Launch {
        prompt: format!("{initialize}\n{message}\n"),
        input: true,
        prompt_id: Some(uuid),
        mcp_run: old.mcp_run(),
        mcp_servers: None,
        system_prompt: std::fs::read_to_string(old.file("system-prompt.md")).ok(),
        args: args.clone(),
        config_dir: spec.config_dir.clone(),
        cwd: spec.cwd.clone(),
        ..Launch::default()
    };
    dir.prepare(&run.id, &launch).unwrap();
    let mcp = std::fs::read_to_string(old.file("mcp.json"))
        .unwrap()
        .replace(&before.id, &run.id);
    std::fs::write(dir.folder(&run.id).file("mcp.json"), mcp).unwrap();
    let mut env = vec![("HUNTAWAY_TASK_ID".to_owned(), task.to_owned())];
    if let Some(c) = &spec.config_dir {
        env.push(("CLAUDE_CONFIG_DIR".into(), c.clone()));
    }
    let process = ProcessSpec {
        program: target().join("fake-claude").to_string_lossy().into_owned(),
        args,
        env,
        cwd: spec.cwd.clone(),
    };
    shim.spawn(&run.id, &process).await.unwrap();
    repo.set_phase(&run.id, RunPhase::Running).unwrap();
    println!(
        "started run={} for task={task}, pids {:?}",
        run.id,
        dir.folder(&run.id).pids()
    );
}
