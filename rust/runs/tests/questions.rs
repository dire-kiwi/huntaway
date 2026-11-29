//! Answering a `request_user_input` card (apps/server/src/permissions/Questions.test.ts, ported case for case): the
//! answer is checked against the question, the first one wins, and it is sent to the agent as the user's message
//! through the runs area. The TypeScript asks through the board's tool (R4.3); here the tests ask through
//! `Questions.ask` with the card the tool makes of its arguments.

mod common;

use std::sync::{Arc, Mutex};

use common::{AT, TestRuns};
use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::Task;
use huntaway_protocol::errors::RpcError;
use huntaway_runs::Run;
use huntaway_runs::output::BoxFuture;
use huntaway_runs::permissions::questions::{
    Answer, QuestionArgs, QuestionError, Questions, Settled, card,
};
use huntaway_runs::permissions::rules::ApprovalRules;
use huntaway_runs::permissions::user_messages::UserMessages;
use huntaway_runs::permissions::{Permissions, RunLink};
use huntaway_store::datadir::DataDir;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::Value;

/// The runs area: what was sent, and whether it can send (no agents).
struct FakeRuns {
    sent: Mutex<Vec<(String, String)>>,
    refuse: Mutex<bool>,
    db: Arc<Db>,
}

impl RunLink for FakeRuns {
    fn respond<'a>(&'a self, _run: &'a Run, _response: Value) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn send<'a>(
        &'a self,
        task: &'a str,
        text: &'a str,
        _queue: bool,
    ) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move {
            if *self.refuse.lock().unwrap() {
                return Err(Fail::Error(RpcError::Unavailable {
                    what: "agents".into(),
                    reason: "this server runs no agents".into(),
                }));
            }
            self.sent.lock().unwrap().push((task.into(), text.into()));
            self.db.read(|c| huntaway_board::tasks::repo::load(c, task))
        })
    }
}

struct T {
    runs: TestRuns,
    threads: Arc<Threads>,
    questions: Arc<Questions>,
    link: Arc<FakeRuns>,
    permissions: Arc<Permissions>,
}

impl T {
    fn new() -> T {
        let runs = TestRuns::new();
        let db = runs.db.clone();
        let threads = Arc::new(Threads::new(db.clone(), "boot", Arc::new(NoTaskEvents)));
        let questions = Arc::new(Questions::new(db.clone(), threads.clone()));
        let link = Arc::new(FakeRuns {
            sent: Mutex::default(),
            refuse: Mutex::new(false),
            db: db.clone(),
        });
        questions.register(link.clone());
        let permissions = Arc::new(Permissions::new(
            db.clone(),
            threads.clone(),
            runs.changes.clone(),
            Arc::new(ApprovalRules::new(db.clone())),
            DataDir::at(runs.tmp.path()),
        ));
        T {
            runs,
            threads,
            questions,
            link,
            permissions,
        }
    }

    fn task(&self) -> String {
        self.runs.fake_task()
    }

    /// The agent asks; the card's request id.
    fn ask(&self, task: &str, call: &str, args: QuestionArgs) -> String {
        self.questions
            .ask(task, call, &card(&args).unwrap())
            .unwrap();
        self.requests(task).last().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn requests(&self, task: &str) -> Vec<Value> {
        self.threads
            .stored(task)
            .unwrap()
            .requests
            .iter()
            .map(|r| serde_json::to_value(r).unwrap())
            .collect()
    }

    async fn answer(
        &self,
        task: &str,
        id: &str,
        choices: &[&str],
        text: Option<&str>,
    ) -> Result<Task, QuestionError> {
        let given = Answer {
            choices: choices.iter().map(|c| (*c).to_owned()).collect(),
            text: text.map(str::to_owned),
        };
        self.questions.answer(task, id, &given).await
    }

    fn sent(&self) -> Vec<String> {
        self.link
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, t)| t.clone())
            .collect()
    }
}

fn args(question: &str, options: &[&str]) -> QuestionArgs {
    QuestionArgs {
        question: question.into(),
        options: options.iter().map(|o| ((*o).to_owned(), None)).collect(),
        ..Default::default()
    }
}

fn tag(e: QuestionError) -> &'static str {
    match e {
        QuestionError::TaskNotFound(_) => "TaskNotFound",
        QuestionError::NotFound { .. } => "QuestionNotFound",
        QuestionError::Closed { .. } => "QuestionClosed",
        QuestionError::Invalid(_) => "AnswerInvalid",
        QuestionError::Fail(_) => "SendRefused",
    }
}

#[tokio::test]
async fn a_question_with_options_is_answered_from_its_card_once() {
    let t = T::new();
    let task = t.task();
    let id = t.ask(
        &task,
        "c1",
        QuestionArgs {
            question: "Which colour?".into(),
            options: vec![("Red".into(), Some("Bold".into())), ("Green".into(), None)],
            ..Default::default()
        },
    );
    for (choices, text) in [
        (&["Blue"][..], None),
        (&["Red", "Green"][..], None),
        (&["Red"][..], Some("and blue")),
        (&[][..], Some("  ")),
    ] {
        assert_eq!(
            tag(t.answer(&task, &id, choices, text).await.unwrap_err()),
            "AnswerInvalid"
        );
    }
    // Not another thread's.
    let other = t.task();
    assert_eq!(
        tag(t.answer(&other, &id, &["Red"], None).await.unwrap_err()),
        "QuestionNotFound"
    );
    assert_eq!(
        tag(t
            .answer(&task, "legacy:999999", &["Red"], None)
            .await
            .unwrap_err()),
        "QuestionNotFound"
    );
    t.answer(&task, &id, &["Red"], None).await.unwrap();
    assert_eq!(t.sent(), ["> Which colour?\n\nRed"]);
    assert_eq!(
        t.requests(&task)[0]["resolution"],
        serde_json::json!({ "outcome": "answer", "answers": { "q": ["Red"] } })
    );
    // A second answer (another tab's) isn't sent.
    assert_eq!(
        tag(t.answer(&task, &id, &["Green"], None).await.unwrap_err()),
        "QuestionClosed"
    );
}

#[tokio::test]
async fn several_answers_or_ones_own_and_an_answer_settles_the_others() {
    let t = T::new();
    let task = t.task();
    let id = t.ask(
        &task,
        "c1",
        QuestionArgs {
            multi_select: Some(true),
            ..args("Which?", &["A", "B", "C"])
        },
    );
    t.answer(&task, &id, &["C", "A", "A"], Some("and D,\nwith E"))
        .await
        .unwrap();
    assert_eq!(t.sent(), ["> Which?\n\n- C\n- A\n- and D,\n  with E"]);
    // Only the options, when it doesn't take an answer of the user's own.
    let id = t.ask(
        &task,
        "c2",
        QuestionArgs {
            allow_other: Some(false),
            ..args("Pick one", &["X"])
        },
    );
    assert_eq!(
        tag(t.answer(&task, &id, &[], Some("Y")).await.unwrap_err()),
        "AnswerInvalid"
    );
    // Without options, any answer.
    let id = t.ask(&task, "c3", args("What's the URL?", &[]));
    t.answer(&task, &id, &[], Some("https://example.com"))
        .await
        .unwrap();
    assert_eq!(t.sent()[1], "> What's the URL?\n\nhttps://example.com");
    // That settles the one it was still waiting on as well.
    let settled: Vec<String> = t
        .requests(&task)
        .iter()
        .map(|r| {
            if r["resolution"]["outcome"] == "answer" {
                "answered".into()
            } else {
                r["resolution"]["message"].as_str().unwrap_or("").to_owned()
            }
        })
        .collect();
    assert_eq!(
        settled,
        ["answered", Settled::Replied.message(), "answered"]
    );
}

#[tokio::test]
async fn stays_answerable_until_its_answer_is_sent() {
    let t = T::new();
    let task = t.task();
    let id = t.ask(&task, "c1", args("Which?", &["A", "B"]));
    // No agent can start here: the answer can't be sent, so it can be given again.
    *t.link.refuse.lock().unwrap() = true;
    assert_eq!(
        tag(t.answer(&task, &id, &["A"], None).await.unwrap_err()),
        "SendRefused"
    );
    assert!(t.requests(&task)[0].get("resolution").is_none());
    assert_eq!(
        tag(t.answer(&task, &id, &["B"], None).await.unwrap_err()),
        "SendRefused"
    );
}

#[tokio::test]
async fn a_question_the_conversation_has_moved_past_isnt_answered() {
    let t = T::new();
    let task = t.task();
    let id = t.ask(&task, "c1", args("Which?", &["A", "B"]));
    // A message that doesn't settle it as the user's reply does (the board's own, say).
    t.threads
        .user_message(
            &task,
            "Merge it",
            &UserMessageMeta {
                auto: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        tag(t.answer(&task, &id, &["A"], None).await.unwrap_err()),
        "QuestionClosed"
    );
    assert!(t.requests(&task)[0].get("resolution").is_none());
}

#[tokio::test]
async fn an_output_style_alone_leaves_its_questions_open_one_with_a_message_after_it_settles_them()
{
    let t = T::new();
    let task = t.task();
    t.ask(&task, "c1", args("Which?", &["A", "B"]));
    let messages = UserMessages {
        link: t.link.clone(),
        questions: t.questions.clone(),
        permissions: t.permissions.clone(),
    };
    messages
        .send(&task, "/output-style Explanatory", false)
        .await
        .unwrap();
    assert!(t.requests(&task)[0].get("resolution").is_none());
    messages
        .send(&task, "/output-style Explanatory\n\nuse A", false)
        .await
        .unwrap();
    assert_eq!(
        t.requests(&task)[0]["resolution"]["message"],
        Settled::Replied.message()
    );
}

#[tokio::test]
async fn a_reply_in_the_thread_settles_its_questions_which_cant_be_answered_after() {
    let t = T::new();
    let task = t.task();
    let id = t.ask(&task, "c1", args("Which?", &["A", "B"]));
    // Asked again (a call cut short by a restart runs again): once.
    t.questions
        .ask(&task, "c1", &card(&args("Which?", &["A", "B"])).unwrap())
        .unwrap();
    assert_eq!(t.requests(&task).len(), 1);
    t.questions.settle(&task, Settled::Replied).unwrap();
    assert_eq!(
        t.requests(&task)[0]["resolution"]["message"],
        Settled::Replied.message()
    );
    assert_eq!(
        tag(t.answer(&task, &id, &["A"], None).await.unwrap_err()),
        "QuestionClosed"
    );
    let _ = AT;
}

#[test]
fn a_card_is_made_of_the_tools_arguments() {
    assert!(card(&args(" ", &[])).is_err());
    assert!(card(&args("Q", &["a", "a"])).is_err());
    assert!(card(&args("Q", &["", "b"])).is_err());
    assert!(
        card(&args(
            "Q",
            &["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"]
        ))
        .is_err()
    );
    let c = card(&QuestionArgs {
        question: " Which? ".into(),
        options: vec![
            (" A ".into(), Some("  ".into())),
            ("B".into(), Some(" b ".into())),
        ],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(c.question, "Which?");
    assert_eq!(
        serde_json::to_value(&c.options).unwrap(),
        serde_json::json!([{ "label": "A" }, { "label": "B", "description": "b" }])
    );
    assert!(!c.multi_select && c.allow_other);
}
