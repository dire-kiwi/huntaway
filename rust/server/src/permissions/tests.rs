use super::*;
use crate::platform::row::Rows;
use crate::runs::run::Kind;
use crate::testing::{Board, board};

async fn asking() -> (Board, Asker) {
    let b = board().await;
    b.thread("t");
    let run = b
        .tx(|t| {
            t.run("UPDATE tasks SET running = 1, status = 'in_progress' WHERE id = 't'", [])?;
            run::insert(t, "r", "t", Kind::Prompt, 0, &time::now())
        })
        .unwrap();
    (b, Asker { run, call: "stdio:r:1".into(), control: Some("1".into()) })
}
fn bash() -> Use {
    Use { tool: "Bash".into(), input: json!({"command": "ls"}), ..Use::default() }
}
/// Asks in the background, and answers the request once it is there.
async fn ask_then(b: &Board, asker: &Asker, u: Use, then: impl FnOnce(&App, &PendingPermission)) -> Value {
    let (app, asker) = ((**b).clone(), asker.clone());
    let asked = tokio::spawn(async move { ask(&app, &asker, &u).await });
    let open = loop {
        tokio::task::yield_now().await;
        if let Some(p) = pending(b, Some("t"), None).unwrap().pop() {
            break p;
        }
    };
    then(b, &open);
    asked.await.unwrap().unwrap()
}
fn yes() -> PermissionAnswer {
    PermissionAnswer { decision: PermissionAnswerDecision::Allow, ..PermissionAnswer::default() }
}
fn status(b: &Board) -> (Status, Option<String>) {
    let t = b.read(|t| tasks::need(t, "t")).unwrap();
    (t.status, t.attention_reason)
}

#[tokio::test]
async fn the_user_is_asked_and_the_task_goes_on() {
    let (b, asker) = asking().await;
    let decision = ask_then(&b, &asker, bash(), |app, open| {
        assert_eq!(status(&b), (Status::NeedsAttention, Some("Approve Bash?".into())));
        let edited = PermissionAnswer { input: Some([("command".to_owned(), json!("ls -a"))].into()), ..yes() };
        settle_answer(app, &open.id, &edited, AnsweredBy::User).unwrap();
        assert_eq!(settle_answer(app, &open.id, &yes(), AnsweredBy::User).err(), Some(not_pending()));
    })
    .await;
    assert_eq!(decision, json!({"behavior": "allow", "updatedInput": {"command": "ls -a"}}));
    assert_eq!(status(&b), (Status::InProgress, None));
    let request = b.read(|t| store::requests(t, "t")).unwrap().pop().unwrap();
    assert_eq!((&request["resolution"], &request["metadata"]["edited"]), (&json!({"outcome": "allow"}), &json!(true)));
    assert_eq!(request["input"], json!({"command": "ls -a"}));
}

#[tokio::test]
async fn always_is_for_the_thread() {
    let (b, asker) = asking().await;
    let always = PermissionAnswer { decision: PermissionAnswerDecision::AllowAlways, ..yes() };
    ask_then(&b, &asker, bash(), |app, open| drop(settle_answer(app, &open.id, &always, AnsweredBy::User).unwrap())).await;
    let again = Asker { call: "stdio:r:2".into(), ..asker };
    assert_eq!(ask(&b, &again, &bash()).await.unwrap()["behavior"], "allow");
}

#[tokio::test]
async fn a_message_or_the_runs_end_lets_go() {
    let (b, asker) = asking().await;
    let skipped = ask_then(&b, &asker, bash(), |app, _| assert_eq!(skip(app, "t").unwrap(), 1)).await;
    assert_eq!(skipped, deny(SKIPPED));
    let again = Asker { call: "stdio:r:2".into(), ..asker };
    let gone = ask_then(&b, &again, bash(), |app, _| requests::ended(app, &again.run, true).unwrap()).await;
    assert_eq!(gone, deny(EXPIRED));
}

#[tokio::test]
async fn a_mode_answers_what_waits() {
    let (b, asker) = asking().await;
    let set = |mode: &str| {
        b.tx(|t| t.run("UPDATE tasks SET permission_mode = ? WHERE id = 't'", [mode])).unwrap();
    };
    let question = Use { tool: "AskUserQuestion".into(), input: json!({"questions": [{"question": "Which?"}]}), ..Use::default() };
    let answered = ask_then(&b, &asker, question.clone(), |app, open| {
        set("bypassPermissions");
        // A question is still the user's.
        apply_mode(app, "t").unwrap();
        let a = PermissionAnswer { answers: Some(vec![vec!["This".into()]]), ..yes() };
        settle_answer(app, &open.id, &a, AnsweredBy::User).unwrap();
    })
    .await;
    assert_eq!(answered["updatedInput"]["answers"], json!({"Which?": "This"}));
    assert_eq!(ask(&b, &asker, &bash()).await.unwrap()["behavior"], "allow");
    set("dontAsk");
    assert_eq!(ask(&b, &Asker { call: "stdio:r:3".into(), ..asker }, &question).await.unwrap(), deny(DONT_ASK));
}

#[tokio::test]
async fn an_approved_plan_leaves_plan_mode() {
    let (b, asker) = asking().await;
    b.tx(|t| t.run("UPDATE tasks SET permission_mode = 'plan' WHERE id = 't'", [])).unwrap();
    let plan = Use { tool: EXIT_PLAN.into(), input: json!({"plan": "# Move it"}), ..Use::default() };
    let decision = ask_then(&b, &asker, plan, |app, open| {
        assert_eq!(status(&b).1.as_deref(), Some("Plan ready for approval: Move it"));
        let picked = PermissionAnswer { mode: Some(PermissionMode::AcceptEdits), ..yes() };
        settle_answer(app, &open.id, &picked, AnsweredBy::User).unwrap();
    })
    .await;
    assert_eq!(decision["updatedPermissions"], json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]));
}

#[tokio::test]
async fn a_thread_writes_its_own_folder() {
    let (b, asker) = asking().await;
    let own = b.dir.documents("t");
    std::fs::create_dir_all(&own).unwrap();
    let write = |file: String| Use { tool: "Write".into(), input: json!({"file_path": file}), ..Use::default() };
    let own = own.display();
    assert_eq!(ask(&b, &asker, &write(format!("{own}/new/plan.html"))).await.unwrap()["behavior"], "allow");
    std::os::unix::fs::symlink("/etc", format!("{own}/out")).unwrap();
    let task = b.read(|t| tasks::need(t, "t")).unwrap();
    for file in ["/etc/passwd".to_owned(), format!("{own}/../x"), format!("{own}/out/passwd"), format!("{own}2/x"), "plan.html".into()] {
        assert!(!writes_own_folder(&b, &task, "Write", &json!({"file_path": file})), "{file}");
    }
}
