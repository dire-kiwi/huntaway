//! The cases of apps/server/src/learning/Learning.test.ts, Guide.test.ts and mcp/tools/learning.test.ts on the learning
//! area, without the runs (a message to a thread waits, as on a host without agents): the subjects and their threads,
//! the record and the rule through the tools, the card's answers, and the guide with its files and questions.

use std::sync::Arc;

use huntaway_assistant::learning::quiz::{AskInput, FinishInput, MarkInput, SetInput};
use huntaway_assistant::learning::service::Of;
use huntaway_assistant::learning::{Caller, Learning, ToolFail};
use huntaway_assistant::lsp::LanguageServers;
use huntaway_board::{Areas, Fail, now};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{
    Effort, GuideAnchor, GuideFileRef, GuideRoot, Level, NewGuideQuestion, NewSubject, Status,
    SubjectPatch, SubjectStatus, TaskType,
};
use huntaway_protocol::domain::learning::quiz_card_of;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::ThreadRequest;
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::settings;
use huntaway_store::rows::task::{self, TaskRow};
use huntaway_threads::threads::Threads;
use serde_json::{Value, json};

struct Board {
    dir: tempfile::TempDir,
    areas: Arc<Areas>,
    learning: Arc<Learning>,
    threads: Arc<Threads>,
    repo: std::path::PathBuf,
}

/// A profile `me` with project `web` (key `WEB`, its repository a folder of the test's) and a task in it, and a task
/// in no project; the experiment on unless `off`.
fn board(on: bool) -> Board {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("src/run.ts"),
        "export const run = () => {\n  return 1\n}\n",
    )
    .unwrap();
    let areas = Arc::new(Areas::test(dir.path().join("data")));
    areas
        .db
        .tx(|tx| {
            profile::insert(tx, &ProfileRow::new("me", "personal", now()))?;
            project::insert(
                tx,
                &ProjectRow::new(
                    "web",
                    "me",
                    "Web",
                    "WEB",
                    repo.display().to_string(),
                    "/s",
                    "/w",
                    now(),
                ),
            )?;
            let mut t = TaskRow::new("t-web", "me", "Web thing", now());
            t.project_id = Some("web".into());
            t.number = 1;
            task::insert(tx, &t)?;
            let mut s = TaskRow::new("t-notes", "me", "Notes", now());
            s.number = 1;
            s.task_type = Some(huntaway_store::rows::json::TaskType::Scratch);
            task::insert(tx, &s)?;
            if on {
                settings::set(tx, &settings::experiment_key("learning"), Some("true"))?;
            }
            Ok::<_, huntaway_store::Error>(())
        })
        .unwrap();
    let threads = Arc::new(Threads::new(
        areas.db.clone(),
        "boot",
        Arc::new(huntaway_threads::NoTaskEvents),
    ));
    let learning = Arc::new(Learning::new(
        areas.clone(),
        threads.clone(),
        Arc::new(LanguageServers::new(vec![])),
    ));
    Board {
        dir,
        areas,
        learning,
        threads,
        repo,
    }
}

fn subject(project: Option<&str>, name: &str) -> NewSubject {
    NewSubject {
        effort: None,
        projects: None,
        project_id: project.map(|p| Some(p.to_owned())),
        profile_id: project.is_none().then(|| "me".to_owned()),
        name: name.into(),
        scope: Some(" how it runs ".into()),
        guide: None,
        model: None,
        build_model: None,
    }
}

fn tag<A: std::fmt::Debug>(r: Result<A, Fail>) -> &'static str {
    match r.unwrap_err() {
        Fail::Error(e) => e.tag(),
        Fail::Defect(d) => panic!("a defect: {d}"),
    }
}

fn refused<A: std::fmt::Debug>(r: Result<A, ToolFail>) -> String {
    match r.unwrap_err() {
        ToolFail::Refused(m) => m,
        ToolFail::Defect(d) => panic!("a defect: {d}"),
    }
}

fn caller(id: &str, learning: bool, project: Option<&str>) -> Caller {
    Caller {
        id: id.into(),
        learning,
        profile_id: "me".into(),
        project_id: project.map(str::to_owned),
    }
}

fn set(v: Value) -> SetInput {
    serde_json::from_value(v).unwrap()
}

fn ask(v: Value) -> AskInput {
    serde_json::from_value(v).unwrap()
}

fn mark(v: Value) -> MarkInput {
    serde_json::from_value(v).unwrap()
}

/// A subject of `web` with O1 (Pick, Predict) and O2 (Read, Write), and its thread as a caller.
async fn with_objectives(b: &Board) -> (String, Caller) {
    let s = b
        .learning
        .create(&subject(Some("web"), "Charts"))
        .await
        .unwrap();
    let thread = caller(s.task_id.as_deref().unwrap(), true, Some("web"));
    b.learning
        .set(
            &thread,
            &set(json!({ "objectives": [
                { "text": "Read a chart", "kinds": ["pick", "predict"] },
                { "text": "Write a transition", "kinds": ["read", "write"] },
            ] })),
        )
        .unwrap();
    (s.id, thread)
}

/// Asks a question on `on` of `kind` and marks it `how`.
fn asked_and_marked(
    b: &Board,
    thread: &Caller,
    on: &[&str],
    kind: &str,
    how: &str,
    final_task: bool,
) {
    let mut q = json!({ "objectives": on, "kind": kind, "prompt": "What?", "expected": "this", "final": final_task });
    if kind == "pick" {
        q["options"] = json!(["this", "that"]);
    }
    b.learning.ask(thread, "call", &ask(q)).unwrap();
    b.learning
        .mark(thread, &mark(json!({ "mark": how })))
        .unwrap();
}

#[tokio::test]
async fn refuses_everything_while_the_experiment_is_off() {
    let b = board(false);
    assert_eq!(tag(b.learning.subjects(Of::Project("web"))), "Unavailable");
    assert_eq!(tag(b.learning.subject("x")), "Unavailable");
    assert_eq!(
        tag(b.learning.create(&subject(Some("web"), "Charts")).await),
        "Unavailable"
    );
    assert_eq!(
        tag(b
            .learning
            .update(
                "x",
                &SubjectPatch {
                    name: None,
                    scope: None,
                    guide: None,
                    status: None,
                    commit: None,
                    build_model: None
                }
            )
            .await),
        "Unavailable"
    );
    assert_eq!(
        tag(b.learning.remove("x", &Actor::User).await),
        "Unavailable"
    );
    assert_eq!(tag(b.learning.guide("x")), "Unavailable");
    let thread = caller("t-web", true, Some("web"));
    assert_eq!(
        refused(b.learning.brief(&thread)),
        "Learning is an experiment: switch it on in Settings → Experiments"
    );
    assert!(
        refused(b.learning.set(&thread, &SetInput::default()))
            .starts_with("Learning is an experiment")
    );
}

#[tokio::test]
async fn makes_a_subject_with_its_thread_in_the_project_off_the_board() {
    let b = board(true);
    let mut watch = b.areas.db.events().watch(None);
    let s = b
        .learning
        .create(&NewSubject {
            model: Some(Some(" haiku ".into())),
            build_model: Some(Some(" opus ".into())),
            guide: Some(Some(" doc ".into())),
            ..subject(Some("web"), " Charts ")
        })
        .await
        .unwrap();
    assert_eq!(
        (s.name.as_str(), s.scope.as_str(), s.guide.as_deref()),
        ("Charts", "how it runs", Some("doc"))
    );
    assert_eq!(s.build_model, Some(Some("opus".into())));
    assert_eq!(s.status, SubjectStatus::Learning);
    let thread = b
        .areas
        .tasks_get_by_id(s.task_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(thread.task_type, Some(TaskType::Learning));
    assert_eq!(thread.learning_subject_id, Some(Some(s.id.clone())));
    assert_eq!(
        (thread.title.as_str(), thread.title_pinned),
        ("Charts", true)
    );
    assert_eq!(
        (thread.description.as_str(), thread.status),
        ("how it runs", Status::Todo)
    );
    assert!(!thread.use_worktree);
    assert_eq!(thread.model.as_deref(), Some("haiku"));
    // Numbered as the project's tasks are.
    assert_eq!(thread.key, "WEB-1");
    let kinds: Vec<String> = [
        watch.live.recv().await.unwrap(),
        watch.live.recv().await.unwrap(),
    ]
    .iter()
    .map(|e| {
        serde_json::to_value(e).unwrap()["type"]
            .as_str()
            .unwrap()
            .to_owned()
    })
    .collect();
    assert_eq!(kinds, ["task", "learning"]);
    // Its name is the project's: in any case.
    assert_eq!(
        tag(b.learning.create(&subject(Some("web"), "CHARTS")).await),
        "Conflict"
    );
    assert_eq!(b.learning.subjects(Of::Project("web")).unwrap().len(), 1);
    // HE-134: the thread's builder is read at its launch.
    let built = b
        .areas
        .db
        .read(|c| huntaway_store::rows::learning::build_model_of_thread(c, &thread.id))
        .unwrap();
    assert_eq!(built.as_deref(), Some("opus"));
}

#[tokio::test]
async fn makes_a_subject_of_no_project_its_profiles_alone() {
    let b = board(true);
    let s = b.learning.create(&subject(None, "Rockets")).await.unwrap();
    assert_eq!(s.project_id, None);
    let thread = b
        .areas
        .tasks_get_by_id(s.task_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (thread.project_id.as_deref(), thread.key.as_str()),
        (None, "S-2")
    );
    assert!(b.learning.subjects(Of::Project("web")).unwrap().is_empty());
    assert_eq!(b.learning.subjects(Of::Profile("me")).unwrap().len(), 1);
    // Its name is its profile's alone: a project's subject may have it.
    assert_eq!(
        tag(b.learning.create(&subject(None, "rockets")).await),
        "Conflict"
    );
    b.learning
        .create(&subject(Some("web"), "Rockets"))
        .await
        .unwrap();
    assert_eq!(b.learning.subjects(Of::Profile("me")).unwrap().len(), 2);
    // What create refuses.
    let mut neither = subject(None, "X");
    neither.profile_id = None;
    assert_eq!(tag(b.learning.create(&neither).await), "Invalid");
    let mut nobody = subject(None, "X");
    nobody.profile_id = Some("nobody".into());
    assert_eq!(tag(b.learning.create(&nobody).await), "NotFound");
    let mut other = subject(Some("web"), "X");
    other.profile_id = Some("nobody".into());
    assert_eq!(tag(b.learning.create(&other).await), "Invalid");
    assert_eq!(
        tag(b.learning.create(&subject(Some("nope"), "X")).await),
        "NotFound"
    );
    // learning_set by name from a task in no project, and not from a project's.
    let notes = caller("t-notes", false, None);
    b.learning
        .set(
            &notes,
            &set(json!({ "subject": "ROCKETS", "objectives": [{ "text": "Know it" }] })),
        )
        .unwrap();
    let web = caller("t-web", false, Some("web"));
    b.learning
        .set(&web, &set(json!({ "subject": "rockets" })))
        .unwrap();
    let msg = refused(b.learning.set(&notes, &set(json!({ "subject": "Charts" }))));
    assert!(
        msg.starts_with(
            "The profile has no subject of no project named \"Charts\" (it has \"Rockets\")"
        ),
        "{msg}"
    );
    // Its thread's record says it isn't a project's.
    let own = caller(s.task_id.as_deref().unwrap(), true, None);
    assert_eq!(
        b.learning.brief(&own).unwrap()["subject"]["project"],
        json!(false)
    );
}

#[tokio::test]
async fn levels_come_from_the_questions_and_the_answer_key_waits_for_the_mark() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    let asked = b
        .learning
        .ask(&thread, "c1", &ask(json!({ "objectives": ["O1"], "kind": "pick", "prompt": "Which?\nMore", "options": ["a", "b"], "expected": "a", "check": "x" })))
        .unwrap();
    assert_eq!(
        (asked.id.as_str(), asked.attention.as_str()),
        ("Q1", "Q1 · pick: Which?")
    );
    let d = b.learning.subject(&id).unwrap();
    assert_eq!(
        (
            d.questions[0].expected.as_deref(),
            d.questions[0].check.as_deref()
        ),
        (None, None)
    );
    // The card in the thread holds no answer key.
    let request = d.questions[0].request_id.clone().unwrap();
    let card = b
        .areas
        .db
        .read(|c| huntaway_threads::store::request(c, thread.id.as_str(), &request))
        .unwrap()
        .unwrap();
    let ThreadRequest::Question(q) = &card.request else {
        panic!("not a question")
    };
    let quiz = quiz_card_of(q.metadata.as_ref()).unwrap();
    assert_eq!(
        (quiz.number, quiz.objectives.clone()),
        (1, vec!["O1".to_owned()])
    );
    let labels: Vec<&str> = q.questions[0]
        .options
        .iter()
        .flatten()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(labels, ["a", "b", "Hint", "I don't know"]);
    assert!(
        !serde_json::to_string(&card.request)
            .unwrap()
            .contains("\"expected\"")
    );
    b.learning
        .mark(&thread, &mark(json!({ "mark": "correct" })))
        .unwrap();
    let d = b.learning.subject(&id).unwrap();
    assert_eq!(d.questions[0].expected.as_deref(), Some("a"));
    assert_eq!(d.objectives[0].level, Level::Shaky);
    assert_eq!((d.subject.levels.shaky, d.subject.levels.new), (1, 1));
    // Its card was closed with the mark.
    let card = b
        .areas
        .db
        .read(|c| huntaway_threads::store::request(c, thread.id.as_str(), &request))
        .unwrap()
        .unwrap();
    assert!(card.request.resolution().is_some());
}

#[tokio::test]
async fn known_only_once_the_rule_says_so() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    let known = SubjectPatch {
        name: None,
        scope: None,
        guide: None,
        status: Some(SubjectStatus::Known),
        commit: None,
        build_model: None,
    };
    assert_eq!(tag(b.learning.update(&id, &known).await), "Invalid");
    assert!(
        refused(b.learning.finish(&thread, &FinishInput::default()))
            .starts_with("The subject isn't known yet. Core objectives not solid yet: O1, O2")
    );
    asked_and_marked(&b, &thread, &["O1"], "pick", "correct", false);
    asked_and_marked(&b, &thread, &["O2"], "read", "correct", false);
    asked_and_marked(&b, &thread, &["O1"], "predict", "correct", false);
    asked_and_marked(&b, &thread, &["O2"], "write", "correct", false);
    let brief = b.learning.brief(&thread).unwrap();
    assert_eq!(
        brief["wants"],
        json!(
            "Every core objective is solid: ask the final task (quiz_ask with final: true), across the core objectives."
        )
    );
    assert_eq!(brief["rule"]["placement"], json!("done"));
    asked_and_marked(&b, &thread, &[], "write", "correct", true);
    let d = b.learning.subject(&id).unwrap();
    assert!(d.known);
    assert_eq!(d.r#final, Some(d.questions[4].id.clone()));
    assert_eq!(
        refused(b.learning.finish(&thread, &FinishInput::default())),
        "learning_finish needs the summary: what the user knows, what took several tries, what to learn next"
    );
    let done = b
        .learning
        .finish(
            &thread,
            &FinishInput {
                summary: Some("Knows it".into()),
                paused: None,
            },
        )
        .unwrap();
    assert_eq!(
        (done["status"].clone(), done["known"].clone()),
        (json!("known"), json!(true))
    );
    let s = b.learning.subject(&id).unwrap().subject;
    assert_eq!(
        (s.status, s.summary.as_deref()),
        (SubjectStatus::Known, Some("Knows it"))
    );
    assert!(s.known_at.is_some());
}

#[tokio::test]
async fn renames_its_thread_with_it_and_clears_its_builder() {
    let b = board(true);
    let s = b
        .learning
        .create(&NewSubject {
            build_model: Some(Some("opus".into())),
            ..subject(Some("web"), "Charts")
        })
        .await
        .unwrap();
    let after = b
        .learning
        .update(
            &s.id,
            &SubjectPatch {
                name: Some(" Charts 2 ".into()),
                scope: None,
                guide: None,
                status: Some(SubjectStatus::Paused),
                commit: Some(Some(" ".into())),
                build_model: Some(None),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (after.name.as_str(), after.status, after.commit.as_deref()),
        ("Charts 2", SubjectStatus::Paused, None)
    );
    assert_eq!(after.build_model, Some(None));
    let thread = b
        .areas
        .tasks_get_by_id(s.task_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(thread.title, "Charts 2");
}

/// HE-138. What its launch and its prompt have of them: huntaway-runs' tests/launch_facts.rs.
#[tokio::test]
async fn runs_its_thread_on_the_effort_given_and_has_it_read_the_other_projects_given() {
    let b = board(true);
    let add = |id: &str, profile: &str, key: &str| {
        let row = ProjectRow::new(
            id,
            profile,
            id,
            key,
            format!("/src/{id}"),
            "/s",
            "/w",
            now(),
        );
        b.areas.db.tx(|tx| project::insert(tx, &row)).unwrap();
    };
    b.areas
        .db
        .tx(|tx| profile::insert(tx, &ProfileRow::new("you", "you", now())))
        .unwrap();
    add("shop", "me", "SH");
    add("old", "me", "OL");
    add("theirs", "you", "TH");
    let ids = |v: &[&str]| Some(v.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>());
    let effort_of = |s: &huntaway_protocol::contracts::LearningSubject| {
        b.areas
            .tasks_get_by_id(s.task_id.as_deref().unwrap())
            .unwrap()
            .effort
    };
    // Neither given: the thread has the host's effort, and reads no other project.
    let plain = b
        .learning
        .create(&subject(Some("web"), "How a chart runs"))
        .await
        .unwrap();
    assert_eq!(
        (plain.projects.clone(), effort_of(&plain)),
        (ids(&[]), None)
    );
    // Given: its own project and a repeat are dropped from the list, the rest kept in their order.
    let s = b
        .learning
        .create(&NewSubject {
            effort: Some(Some(Effort::High)),
            projects: ids(&["old", "shop", "old"]),
            ..subject(None, "Effect")
        })
        .await
        .unwrap();
    assert_eq!(s.projects, ids(&["old", "shop"]));
    assert_eq!(effort_of(&s), Some(Effort::High));
    let own = b
        .learning
        .create(&NewSubject {
            projects: ids(&["web", "shop"]),
            ..subject(Some("web"), "The language")
        })
        .await
        .unwrap();
    assert_eq!(
        b.learning.subject(&own.id).unwrap().subject.projects,
        ids(&["shop"])
    );
    // Its launch reads them in their order, without one archived since.
    b.areas
        .db
        .tx(|tx| tx.execute_batch("UPDATE projects SET archived_at = created_at WHERE id = 'old'"))
        .unwrap();
    let reads = b
        .areas
        .db
        .read(|c| {
            huntaway_store::rows::learning::projects_of_thread(c, s.task_id.as_deref().unwrap())
        })
        .unwrap();
    assert_eq!(
        reads
            .iter()
            .map(|p| p.repo_path.as_str())
            .collect::<Vec<_>>(),
        ["/src/shop"]
    );
    // Another profile's, an archived one, or one that isn't there, is refused, as are too many.
    let many: Vec<String> = (0..9).map(|i| format!("p{i}")).collect();
    for (projects, why) in [
        (
            ids(&["theirs"]),
            RpcError::invalid("projects", "the project \"theirs\" is another profile's"),
        ),
        (
            ids(&["old"]),
            RpcError::invalid("projects", "the project \"old\" is archived"),
        ),
        (ids(&["gone"]), RpcError::not_found("project", "gone")),
        (
            Some(many),
            RpcError::invalid("projects", "a subject reads 8 other projects at most"),
        ),
    ] {
        let refused = b
            .learning
            .create(&NewSubject {
                projects,
                ..subject(None, "A")
            })
            .await;
        match refused {
            Err(Fail::Error(e)) => assert_eq!(e, why),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(b.learning.subjects(Of::Profile("me")).unwrap().len(), 3);
}

#[tokio::test]
async fn keeps_two_subjects_apart_removing_one_leaves_the_other() {
    let b = board(true);
    let (one, thread) = with_objectives(&b).await;
    let two = b
        .learning
        .create(&subject(Some("web"), "Second"))
        .await
        .unwrap();
    asked_and_marked(&b, &thread, &["O1"], "pick", "wrong", false);
    b.learning.remove(&one, &Actor::User).await.unwrap();
    assert_eq!(tag(b.learning.subject(&one)), "NotFound");
    assert_eq!(tag(b.areas.tasks_get_by_id(&thread.id)), "NotFound");
    let left = b.learning.subjects(Of::Project("web")).unwrap();
    assert_eq!(
        left.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        [two.id.as_str()]
    );
    assert!(
        b.areas
            .tasks_get_by_id(two.task_id.as_deref().unwrap())
            .is_ok()
    );
}

#[tokio::test]
async fn learning_set_numbers_new_ones_after_the_ids_given() {
    let b = board(true);
    let s = b
        .learning
        .create(&subject(Some("web"), "Charts"))
        .await
        .unwrap();
    let thread = caller(s.task_id.as_deref().unwrap(), true, Some("web"));
    let r = b
        .learning
        .set(&thread, &set(json!({ "objectives": [{ "text": "a" }, { "id": "O2", "text": "b" }, { "text": "c" }] })))
        .unwrap();
    // Those without an id come after every id taken.
    assert_eq!(r["added"], json!(["O2", "O3", "O4"]));
    let r = b
        .learning
        .set(&thread, &set(json!({ "objectives": [{ "id": "o2", "retired": true }, { "id": "5", "text": "e" }, { "text": "f" }] })))
        .unwrap();
    assert_eq!(
        (r["added"].clone(), r["updated"].clone()),
        (json!(["O5", "O6"]), json!(["O2"]))
    );
    assert_eq!(
        refused(
            b.learning
                .set(&thread, &set(json!({ "objectives": [{ "id": "X" }] })))
        ),
        "\"X\" isn't an objective's id: they're O1, O2…"
    );
    // A retired objective can't be asked about.
    assert_eq!(
        refused(b.learning.ask(
            &thread,
            "c",
            &ask(json!({ "objectives": ["O2"], "kind": "read", "prompt": "p", "expected": "e" }))
        )),
        "O2 is retired"
    );
    // Outside a learning thread the subject's own tools are refused.
    let other = caller("t-web", false, Some("web"));
    assert!(
        refused(b.learning.brief(&other))
            .starts_with("learning_get is for a learning subject's own thread")
    );
}

#[tokio::test]
async fn quiz_mark_marks_only_an_open_question_unless_contested() {
    let b = board(true);
    let (_, thread) = with_objectives(&b).await;
    assert!(
        refused(
            b.learning
                .mark(&thread, &mark(json!({ "mark": "correct" })))
        )
        .starts_with("No question is open")
    );
    asked_and_marked(&b, &thread, &["O1"], "pick", "correct", false);
    assert!(
        refused(
            b.learning
                .mark(&thread, &mark(json!({ "question": "Q1", "mark": "wrong" })))
        )
        .starts_with("Q1 isn't open: it's marked correct already")
    );
    let r = b
        .learning
        .mark(
            &thread,
            &mark(json!({ "question": "Q1", "mark": "wrong", "contested": true, "expected": "b" })),
        )
        .unwrap();
    assert_eq!(
        r["moved"],
        json!([{ "id": "O1", "was": "shaky", "is": "shaky" }])
    );
}

#[tokio::test]
async fn a_cards_answers_reach_the_agent_and_the_record() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    b.learning
        .ask(
            &thread,
            "c",
            &ask(
                json!({ "objectives": ["O1"], "kind": "read", "prompt": "Why?", "expected": "e" }),
            ),
        )
        .unwrap();
    let d = b.learning.subject(&id).unwrap();
    let request = d.questions[0].request_id.clone().unwrap();
    let stored = b
        .areas
        .db
        .read(|c| huntaway_threads::store::request(c, thread.id.as_str(), &request))
        .unwrap()
        .unwrap();
    let ThreadRequest::Question(q) = stored.request else {
        panic!()
    };
    let (text, record) = b.learning.answered(&q, &["Hint".into()], None);
    assert_eq!(text, "Q1: a hint, please.");
    b.learning.record(&record.unwrap());
    assert!(b.learning.subject(&id).unwrap().questions[0].hinted);
    // The agent gives the hint, which opens its card again.
    let hinted = b.learning.hint(&thread, "c2", "Look at line 3").unwrap();
    assert_eq!(hinted.id, "Q1");
    let (text, record) = b.learning.answered(&q, &[], Some("line one\nline two"));
    assert_eq!(text, "Q1, my answer:\n\nline one\nline two");
    b.learning.record(&record.unwrap());
    let (text, _) = b.learning.answered(&q, &["I don't know".into()], None);
    assert_eq!(text, "Q1: I don't know.");
    let q1 = &b.learning.subject(&id).unwrap().questions[0];
    assert_eq!(q1.answer.as_deref(), Some("line one\nline two"));
    assert!(refused(b.learning.hint(&thread, "c3", "x")).starts_with("Q1 is answered already"));
}

fn write(b: &Board, task: &str, rel: &str, text: &str) {
    let at = b.dir.path().join("data/documents").join(task).join(rel);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

#[tokio::test]
async fn a_guide_is_published_once_every_page_and_editor_checks_out() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    assert!(
        refused(b.learning.publish(&thread, None)).starts_with("There are no pages to publish")
    );
    write(
        &b,
        &thread.id,
        "guide/index.md",
        "# Charts\n\n```editor repo:src/run.ts lines=1-9\n```\n",
    );
    write(
        &b,
        &thread.id,
        "guide/how-it-runs.md",
        "# How it runs\n\n```editor work:exercises/none.ts\n```\n",
    );
    let msg = refused(b.learning.publish(&thread, None));
    assert_eq!(
        msg,
        "Not published. Fix these, then call guide_publish again:\n- index.md:3: repo:src/run.ts has 4 lines, so lines=1-9 isn't in it\n- how-it-runs.md:3: work:exercises/none.ts isn't there"
    );
    write(
        &b,
        &thread.id,
        "guide/index.md",
        "# Charts\n\n```editor repo:src/run.ts lines=1-2\n```\n",
    );
    write(&b, &thread.id, "exercises/none.ts", "x\n");
    let r = b
        .learning
        .publish(&thread, Some(&["how-it-runs".into(), "index".into()]))
        .unwrap();
    assert_eq!(r["published"], json!(2));
    let g = b.learning.guide(&id).unwrap();
    assert_eq!(
        g.pages.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(),
        ["how-it-runs", "index"]
    );
    assert!(g.published_at.is_some());
    // A page that didn't change keeps its time.
    let before = g.pages[1].updated_at.clone();
    write(
        &b,
        &thread.id,
        "guide/how-it-runs.md",
        "# How it runs, again\n",
    );
    b.learning.publish(&thread, None).unwrap();
    let g = b.learning.guide(&id).unwrap();
    assert_eq!(g.pages[0].path, "index");
    assert_eq!(g.pages[0].updated_at, before);
}

#[tokio::test]
async fn editors_read_files_and_keep_the_users_copy_apart() {
    let b = board(true);
    let (id, _) = with_objectives(&b).await;
    let r = GuideFileRef {
        root: GuideRoot::Repo,
        path: "src/run.ts".into(),
    };
    let f = b.learning.file(&id, &r).unwrap();
    assert!(!f.edited);
    assert_eq!(f.language.as_deref(), Some("typescript"));
    assert_eq!(f.uri, format!("file://{}/src/run.ts", b.repo.display()));
    let saved = b.learning.save_file(&id, &r, "mine").unwrap();
    assert!(saved.edited);
    assert_eq!(b.learning.file(&id, &r).unwrap().content, "mine");
    // The repository's file is never written.
    assert!(
        std::fs::read_to_string(b.repo.join("src/run.ts"))
            .unwrap()
            .starts_with("export")
    );
    // Saving the file as it is drops the copy, as reset does.
    let own = std::fs::read_to_string(b.repo.join("src/run.ts")).unwrap();
    assert!(!b.learning.save_file(&id, &r, &own).unwrap().edited);
    b.learning.save_file(&id, &r, "again").unwrap();
    assert!(!b.learning.reset_file(&id, &r).unwrap().edited);
    let outside = GuideFileRef {
        root: GuideRoot::Repo,
        path: "../x".into(),
    };
    assert_eq!(tag(b.learning.file(&id, &outside)), "Invalid");
}

#[tokio::test]
async fn questions_on_the_guide_are_kept_answered_and_numbered_once() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    write(
        &b,
        &thread.id,
        "guide/index.md",
        "# Charts\n\nA chart starts in its first state.\n",
    );
    write(
        &b,
        &thread.id,
        "guide/states.md",
        "# States\n\nEvents move a chart from state to state.\n",
    );
    b.learning.publish(&thread, None).unwrap();
    let question = |page: &str, quote: &str| NewGuideQuestion {
        page: page.into(),
        quote: Some(quote.into()),
        anchor: Some(GuideAnchor {
            before: Some("Events move a chart ".into()),
            file: None,
            start: None,
            end: None,
        }),
        text: " Why? ".into(),
    };
    assert_eq!(
        tag(b.learning.ask_guide(&id, &question("gone", "x")).await),
        "Invalid"
    );
    let c1 = b
        .learning
        .ask_guide(&id, &question("states", "from state to state"))
        .await
        .unwrap();
    assert_eq!((c1.number, c1.messages[0].text.as_str()), (1, "Why?"));
    assert_eq!(
        b.learning.guide_brief(&thread).unwrap()["guide_questions"][0]["id"],
        json!("C1")
    );
    let r = b.learning.answer(&thread, "c1", "Because.").unwrap();
    assert_eq!(
        (r["comment"].clone(), r["waiting"].clone()),
        (json!("C1"), json!([]))
    );
    assert!(
        refused(b.learning.answer(&thread, "C9", "x")).starts_with("The guide has no question C9")
    );
    let c1 = b.learning.reply(&c1.id, "And?").await.unwrap();
    assert_eq!(c1.messages.len(), 3);
    assert!(b.learning.resolve(&c1.id, true).unwrap().resolved);
    b.learning.remove_comment(&c1.id).unwrap();
    // A deleted question's number isn't given again.
    let c2 = b
        .learning
        .ask_guide(&id, &question("states", "from state to state"))
        .await
        .unwrap();
    assert_eq!(c2.number, 2);
    // A page taken out: its question goes where its passage is now.
    std::fs::remove_file(
        b.dir
            .path()
            .join("data/documents")
            .join(&thread.id)
            .join("guide/states.md"),
    )
    .unwrap();
    write(
        &b,
        &thread.id,
        "guide/index.md",
        "# Charts\n\nEvents move a chart from **state** to state.\n",
    );
    let r = b.learning.publish(&thread, None).unwrap();
    assert_eq!(
        r["questions_moved"],
        json!([{ "comment": "C2", "from": "states", "to": "index" }])
    );
}

#[tokio::test]
async fn a_waiting_card_is_opened_again_after_a_question_on_the_guide() {
    let b = board(true);
    let (id, thread) = with_objectives(&b).await;
    b.learning
        .ask(
            &thread,
            "c",
            &ask(
                json!({ "objectives": ["O1"], "kind": "read", "prompt": "Why?", "expected": "e" }),
            ),
        )
        .unwrap();
    let first = b.learning.subject(&id).unwrap().questions[0]
        .request_id
        .clone()
        .unwrap();
    // Answerable as it is: nothing to open again.
    let again = b.learning.reopen(&thread, "c2").unwrap().unwrap();
    assert_eq!(again.id, "Q1");
    assert_eq!(
        b.learning.subject(&id).unwrap().questions[0]
            .request_id
            .as_deref(),
        Some(first.as_str())
    );
    // Settled (a reply in the thread): it's opened again, the old one closed, with its hint.
    b.threads
        .resolve_request(
            &thread.id,
            &first,
            huntaway_protocol::thread::RequestResolution {
                outcome: huntaway_protocol::thread::RequestResolutionOutcome::Cancel,
                always: None,
                message: Some("Answered with a message instead".into()),
                permission_mode: None,
                answers: None,
            },
        )
        .unwrap();
    let again = b.learning.reopen(&thread, "c3").unwrap().unwrap();
    assert_eq!(
        (again.id.as_str(), again.attention.as_str()),
        ("Q1", "Q1 · read: Why?")
    );
    let now_id = b.learning.subject(&id).unwrap().questions[0]
        .request_id
        .clone()
        .unwrap();
    assert_ne!(now_id, first);
    // Once answered, nothing waits.
    b.learning
        .mark(&thread, &mark(json!({ "mark": "wrong" })))
        .unwrap();
    assert!(b.learning.reopen(&thread, "c4").unwrap().is_none());
}
