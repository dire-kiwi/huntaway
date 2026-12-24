//! Learning on a board: a subject with its thread, its guide and its quiz, as the user and its agent use them.

use std::path::Path;

use serde_json::{Value, json};

use super::files;
use super::*;
use crate::contract::types::{GuideAnchor, GuideFileRef, GuideRoot, NewGuideQuestion, NewProfile, NewProject, Question};
use crate::mcp::Told;
use crate::mcp::calls::{self, Call};
use crate::permissions::questions as cards;
use crate::runs::{launch, run};
use crate::settings::host as settings;
use crate::testing::{Board, board};
use crate::threads::{readers, store};

fn tag<T: std::fmt::Debug>(done: Res<T>) -> String {
    match done.unwrap_err() {
        Error::NotFound { what, .. } => format!("no {what}"),
        Error::Invalid { field, .. } => format!("bad {field}"),
        Error::Conflict { .. } => "conflict".into(),
        Error::Unavailable { what, .. } => format!("un{what}"),
        other => panic!("{other:?}"),
    }
}
fn write(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn patch(patch: Value) -> SubjectPatch {
    serde_json::from_value(patch).unwrap()
}

const RUN: &str = "export const run = () => {\n  return 1\n}\n";
const INDEX: &str = "# The language\n\nA chart starts in its first state.\n\n```editor repo:src/run.ts lines=1-3\n```\n\n```answer\nThe first.\n```\n";

/// A board with the experiment on and a project "Roadbook".
struct Roadbook {
    board: Board,
    project: String,
    repo: String,
}
impl std::ops::Deref for Roadbook {
    type Target = Board;
    fn deref(&self) -> &Board {
        &self.board
    }
}
async fn roadbook() -> Roadbook {
    let board = board().await;
    settings::update(&board, &serde_json::from_value(json!({"experiments": ["learning"]})).unwrap()).unwrap();
    let repo = format!("{}/roadbook", board.config.home);
    write(&format!("{repo}/src/run.ts"), RUN);
    let project = project(&board, "p", "Roadbook", &repo).await;
    Roadbook { board, project, repo }
}
async fn project(b: &Board, profile: &str, name: &str, repo: &str) -> String {
    let new = NewProject { profile_id: profile.into(), name: Some(name.into()), repo_path: repo.into(), ..NewProject::default() };
    projects::create(b, &new).await.unwrap().id
}
impl Roadbook {
    async fn made(&self, new: Value) -> Res<LearningSubject> {
        create(self, &serde_json::from_value(new).unwrap()).await
    }
    async fn subject(&self, name: &str) -> LearningSubject {
        self.made(json!({"project_id": self.project, "name": name})).await.unwrap()
    }
    fn thread(&self, s: &LearningSubject) -> Task {
        self.read(|t| repo::need(t, s.task_id.as_ref().unwrap())).unwrap()
    }
    fn ids(&self, of: &Of<'_>) -> Vec<String> {
        list(self, of).unwrap().into_iter().map(|s| s.id).collect()
    }
    fn said(&self, thread: &str) -> Option<String> {
        self.read(|t| readers::last_user_message(t, thread)).unwrap().map(|m| m.text)
    }
}

/// The agent of a subject's thread at work.
struct Teacher {
    on: Roadbook,
    subject: LearningSubject,
    thread: String,
    folder: String,
}
impl std::ops::Deref for Teacher {
    type Target = Roadbook;
    fn deref(&self) -> &Roadbook {
        &self.on
    }
}
async fn teacher() -> Teacher {
    let on = roadbook().await;
    let subject = on.subject("The language").await;
    let thread = subject.task_id.clone().unwrap();
    on.end_run(&thread);
    on.tx(|t| {
        t.run("UPDATE tasks SET running = 1, status = 'in_progress' WHERE id = ?", [&thread])?;
        run::insert(t, "r", &thread, run::Kind::Prompt, 0, &time::now())
    })
    .unwrap();
    let folder = folder(&on, &subject);
    Teacher { on, subject, thread, folder }
}
/// The folder of a learning thread's own files.
fn folder(app: &App, s: &LearningSubject) -> String {
    app.dir.documents(s.task_id.as_ref().unwrap()).display().to_string()
}
impl Teacher {
    async fn call(&self, tool: &str, args: Value) -> Told<Value> {
        let call = Call { id: uuid(), run: "r".into(), server: "huntaway".into(), tool: tool.into(), args, answer: None, from: None };
        calls::call(self, call).await
    }
    async fn done(&self, tool: &str, args: Value) -> Value {
        self.call(tool, args).await.unwrap()
    }
    async fn refused(&self, tool: &str, args: Value) -> String {
        self.call(tool, args).await.unwrap_err().message
    }
    fn page(&self, path: &str, text: &str) {
        write(&format!("{}/{path}", self.folder), text);
    }
    fn judged(&self) -> LearningSubjectDetail {
        get(self, &self.subject.id).unwrap()
    }
    /// The cards in the thread, and whether each is open.
    fn cards(&self) -> Vec<(Value, bool)> {
        self.read(|t| store::requests(t, &self.thread)).unwrap().into_iter().map(|r| (r.clone(), store::is_open(&r))).collect()
    }
    fn waits_for(&self) -> Option<String> {
        self.read(|t| run::get(t, "r")).unwrap().unwrap().attention
    }
    /// The last thing said to the agent, which its run takes in.
    fn told(&self) -> String {
        let steers = self.read(|t| repo::steers(t, &self.thread, None)).unwrap();
        steers.last().map(|s| s.text.clone()).unwrap_or_default()
    }
    /// Asks a question of O1's, or of every core objective for the final task, and marks it.
    async fn quizzed(&self, kind: &str, objectives: &[&str], mark: &str, is_final: bool) -> Value {
        let asked = json!({"objectives": objectives, "kind": kind, "prompt": format!("A {kind} question"), "expected": "So", "final": is_final});
        self.done("quiz_ask", asked).await;
        self.done("quiz_mark", json!({"mark": mark, "answer": "mine"})).await
    }
}

#[tokio::test]
async fn learning_is_an_experiment() {
    let b = board().await;
    let off = "unlearning";
    assert_eq!([tag(list(&b, &Of::Profile("p"))), tag(get(&b, "s")), tag(guide::get(&b, "s"))], [off; 3]);
    let new = NewSubject { profile_id: Some("p".into()), name: "Rockets".into(), ..NewSubject::default() };
    assert_eq!([tag(create(&b, &new).await), tag(remove(&b, "s", Actor::User).await), tag(guide::reply(&b, "c", "x").await)], [off; 3]);
}

#[tokio::test]
async fn a_subject_has_a_thread_off_the_board() {
    let b = roadbook().await;
    let s = b.made(json!({"project_id": b.project, "name": "  The language ", "scope": "Read charts", "guide": " ", "model": " sonnet "})).await.unwrap();
    assert_eq!((&*s.name, &*s.scope, &s.guide, s.status, &s.last_asked_at), ("The language", "Read charts", &None, SubjectStatus::Learning, &None));
    let t = b.thread(&s);
    assert_eq!((&*t.key, &*t.title, &*t.description, t.use_worktree, t.model.as_deref()), ("ROA-1", "The language", "Read charts", false, Some("sonnet")));
    assert_eq!((t.task_type, &t.learning_subject_id), (Some(TaskType::Learning), &Some(s.id.clone())));
    let first = "Start the subject \"The language\".\n\nWhat it should cover, and what for: Read charts\n\nIt has no guide yet: propose";
    assert!(b.said(&t.id).unwrap().starts_with(first));
    assert_eq!((b.ids(&Of::Project(&b.project)), b.ids(&Of::Profile("p"))), (vec![s.id.clone()], vec![s.id.clone()]));

    // One of no project's, by the same name.
    let rockets = b.made(json!({"profile_id": "p", "name": "The language", "guide": "cycles"})).await.unwrap();
    let t = b.thread(&rockets);
    assert_eq!((&*t.key, &t.project_id), ("S-1", &None));
    let first = b.said(&t.id).unwrap();
    assert!(first.contains("It isn't a part of a project") && first.ends_with("`cycles` is about it: read it first, and work from it where it's still true."));

    let bad = [
        (json!({"project_id": b.project, "name": "the LANGUAGE"}), "conflict"),
        (json!({"project_id": b.project, "name": "  "}), "bad name"),
        (json!({"project_id": "gone", "name": "X"}), "no project"),
        (json!({"name": "X"}), "bad profile_id"),
        (json!({"profile_id": "gone", "name": "X"}), "no profile"),
        (json!({"project_id": b.project, "profile_id": "other", "name": "X"}), "bad profile_id"),
    ];
    for (new, why) in bad {
        assert_eq!(tag(b.made(new).await), why);
    }
}

#[tokio::test]
async fn a_subject_is_renamed_and_removed_with_its_thread() {
    let b = roadbook().await;
    let (a, other) = (b.subject("The language").await, b.subject("How a chart runs").await);
    let mut events = b.events.watch(None).live;
    let up = update(&b, &a.id, &patch(json!({"name": "The words", "commit": " abc1234 ", "build_model": " opus "}))).await.unwrap();
    assert_eq!((&*up.name, up.commit.as_deref(), up.build_model.as_deref(), &*b.thread(&a).title), ("The words", Some("abc1234"), Some("opus"), "The words"));
    assert_eq!(tag(update(&b, &a.id, &patch(json!({"name": "how a CHART runs"}))).await), "conflict");
    assert_eq!(tag(update(&b, &a.id, &patch(json!({"status": "known"}))).await), "bad status");
    assert_eq!(update(&b, &a.id, &patch(json!({"build_model": " ", "status": "paused"}))).await.unwrap().build_model, None);
    remove(&b, &a.id, Actor::User).await.unwrap();
    assert!(b.read(|t| repo::get(t, a.task_id.as_ref().unwrap())).unwrap().is_none());
    assert_eq!((tag(get(&b, &a.id)), b.ids(&Of::Profile("p"))), ("no subject".into(), vec![other.id.clone()]));
    let mut seen = vec![];
    while let Ok(event) = events.try_recv() {
        seen.extend((event["type"] == "learning").then(|| (event["subject_id"] == a.id, event["removed"] == true)));
    }
    assert_eq!(seen, [(true, false), (true, false), (true, true)]);
}

#[tokio::test]
async fn a_subject_reads_other_projects_and_has_a_builder() {
    let b = roadbook().await;
    let home = b.config.home.clone();
    let shop = project(&b, "p", "Shop", &format!("{home}/shop")).await;
    let old = project(&b, "p", "Old", &format!("{home}/old")).await;
    let you = profiles::create(&b, &NewProfile { name: "you".into(), ..NewProfile::default() }).unwrap().id;
    let theirs = project(&b, &you, "Theirs", &format!("{home}/theirs")).await;
    let new = json!({"project_id": b.project, "name": "Effect", "effort": "high", "projects": [old, b.project, shop, old], "build_model": " opus "});
    let s = b.made(new).await.unwrap();
    assert_eq!(s.projects, Some(vec![old.clone(), shop.clone()]));
    b.tx(|t| t.run("UPDATE projects SET archived_at = '2026' WHERE id = ?", [&old])).unwrap();
    let run = b.read(|t| run::latest(t, s.task_id.as_ref().unwrap())).unwrap().unwrap();
    let args = launch::prepare(&b, &run, "go").await.unwrap().spec.args;
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    assert_eq!(after("--effort").as_deref(), Some("high"));
    assert!(args.contains(&format!("{home}/shop")) && !args.contains(&format!("{home}/old")));
    let builder: Value = serde_json::from_str(&after("--agents").unwrap()).unwrap();
    let builder = &builder["learning-builder"];
    assert_eq!(
        (&builder["model"], &builder["skills"], &builder["disallowedTools"][0]),
        (&json!("opus"), &json!(["learning-guide", "learning-quiz"]), &json!("mcp__huntaway__quiz_ask"))
    );
    let bad = [(json!([theirs]), "bad projects"), (json!([old]), "bad projects"), (json!(["gone"]), "no project")];
    for (projects, why) in bad {
        assert_eq!(tag(b.made(json!({"profile_id": "p", "name": "X", "projects": projects})).await), why);
    }
}

#[tokio::test]
async fn a_guide_is_published_once_it_checks_out() {
    let a = teacher().await;
    assert!(a.refused("guide_publish", json!({})).await.starts_with("There are no pages to publish"));
    a.page("guide/index.md", INDEX);
    a.page(
        "guide/how-it-runs.md",
        "# How it runs\n\n```editor repo:src/gone.ts\n```\n\n```editor repo:src/run.ts lines=2-40\n```\n\n```editor work:exercises/one.ts\n```\n",
    );
    a.page("guide/a page.md", "# Not a page\n");
    let why = a.refused("guide_publish", json!({})).await;
    for part in [
        "Not published. Fix these",
        "how-it-runs.md:3: repo:src/gone.ts isn't there",
        "how-it-runs.md:6: repo:src/run.ts has 4 lines, so lines=2-40 isn't in it",
        "how-it-runs.md:9: work:exercises/one.ts isn't there",
    ] {
        assert!(why.contains(part), "{why}");
    }
    assert!(guide::get(&a, &a.subject.id).unwrap().pages.is_empty());
    assert!(a.refused("guide_publish", json!({"pages": ["index", "missing"]})).await.contains("guide/missing.md isn't there"));

    a.page("exercises/one.ts", "export const one = 0\n");
    a.page("guide/how-it-runs.md", "# How it runs\n\n```editor repo:src/run.ts lines=2-3\n```\n\n```editor work:exercises/one.ts\n```\n");
    let done = a.done("guide_publish", json!({})).await;
    let pages = json!([{"page": "index", "title": "The language", "words": 15, "editors": 1}, {"page": "how-it-runs", "title": "How it runs", "words": 8, "editors": 2}]);
    assert_eq!((&done["published"], &done["pages"]), (&json!(2), &pages));
    assert!(done["warnings"][0].as_str().unwrap().starts_with("guide/a page.md isn't published") && done["warnings"][1].is_null());
    let brief = a.done("learning_get", json!({})).await;
    assert_eq!((&brief["guide"]["pages"][1]["title"], &brief["guide_questions"]), (&json!("How it runs"), &json!([])));
    let first = guide::get(&a, &a.subject.id).unwrap();
    assert!(first.published_at.is_some());

    // A page that is the same keeps its time.
    a.page("guide/index.md", &format!("{INDEX}\nMore.\n"));
    a.done("guide_publish", json!({"pages": ["how-it-runs", "index"]})).await;
    let second = guide::get(&a, &a.subject.id).unwrap().pages;
    assert_eq!((&*second[0].path, &second[0].updated_at, &*second[1].path), ("how-it-runs", &first.pages[1].updated_at, "index"));
    let done = a.done("guide_publish", json!({"pages": ["index"]})).await;
    assert_eq!(done["not_published"], json!(["guide/how-it-runs.md (not in pages)"]));
}

#[tokio::test]
async fn an_editor_keeps_what_the_user_types_apart() {
    let a = teacher().await;
    let id = &a.subject.id;
    let on = |root, path: &str| GuideFileRef { root, path: path.into() };
    let file = on(GuideRoot::Repo, "src/run.ts");
    let own = guide::file(&a, id, &file).unwrap();
    assert_eq!((&*own.content, own.edited, own.language.as_deref(), own.uri), (RUN, false, Some("typescript"), format!("file://{}/src/run.ts", a.repo)));
    let (mine, copy) = (RUN.replace('1', "2"), format!("{}/edits/repo/src/run.ts", a.folder));
    assert!(guide::save_file(&a, id, &file, &mine).unwrap().edited);
    assert_eq!((std::fs::read_to_string(&copy).unwrap(), std::fs::read_to_string(format!("{}/src/run.ts", a.repo)).unwrap()), (mine.clone(), RUN.into()));
    assert_eq!(guide::file(&a, id, &file).unwrap().content, mine);
    assert!(!guide::save_file(&a, id, &file, RUN).unwrap().edited && !Path::new(&copy).exists());
    guide::save_file(&a, id, &file, &mine).unwrap();
    assert_eq!(guide::reset_file(&a, id, &file).unwrap().content, RUN);

    write(&format!("{}/outside.txt", a.config.home), "secret");
    std::os::unix::fs::symlink(format!("{}/outside.txt", a.config.home), format!("{}/src/link.txt", a.repo)).unwrap();
    write(&format!("{}/blob.bin", a.repo), "a\0b");
    let bad =
        ["../outside.txt", "src/../../outside.txt", "/etc/passwd", ".git/config", "sub/.GIT/config", "src/link.txt", "src//run.ts", "./src/run.ts", "blob.bin"];
    for path in bad {
        assert_eq!(tag(guide::file(&a, id, &on(GuideRoot::Repo, path))), "bad file", "{path}");
    }
    let none = on(GuideRoot::Repo, "src/none.ts");
    assert_eq!([tag(guide::file(&a, id, &none)), tag(guide::save_file(&a, id, &none, "x"))], ["no file"; 2]);

    let rockets = a.made(json!({"profile_id": "p", "name": "Rockets"})).await.unwrap();
    write(&format!("{}/examples/pump.py", folder(&a, &rockets)), "print(42)\n");
    assert_eq!(guide::file(&a, &rockets.id, &on(GuideRoot::Work, "examples/pump.py")).unwrap().language.as_deref(), Some("python"));
    assert!(guide::file(&a, &rockets.id, &file).unwrap_err().text().contains("there is no repository for repo:src/run.ts"));
    let roots = files::Roots { repo: None, work: None };
    assert!(!files::is_edited(&roots, &file));
}

#[tokio::test]
async fn a_passage_is_asked_about_and_answered() {
    let a = teacher().await;
    let id = &a.subject.id;
    a.page("guide/index.md", INDEX);
    a.done("guide_publish", json!({})).await;
    let q = |page: &str, quote: &str, anchor: Value, text: &str| -> NewGuideQuestion {
        serde_json::from_value(json!({"page": page, "quote": quote, "anchor": anchor, "text": text})).unwrap()
    };
    assert_eq!(tag(guide::ask(&a, id, &q("none", "", json!({}), "Why?")).await), "bad page");
    assert_eq!(tag(guide::ask(&a, id, &q("index", "", json!({}), "  ")).await), "bad text");
    let before = "x".repeat(100);
    let asked = guide::ask(&a, id, &q("index", "its first state", json!({"before": before}), "Why the first?")).await.unwrap();
    assert_eq!((asked.number, &asked.anchor.before, asked.messages.len()), (1, &Some("x".repeat(80)), 1));
    let told = "A question on the guide, C1, on the page `index`, about:\n\n> its first state\n\nWhy the first?\n\nAnswer with `guide_answer` (comment C1): \
                your answer shows under that passage of the guide.";
    assert_eq!(a.told(), told);
    let brief = a.done("learning_get", json!({})).await;
    let waiting = json!([{"id": "C1", "page": "index", "quote": "its first state", "said": [{"by": "user", "text": "Why the first?"}]}]);
    assert_eq!(brief["guide_questions"], waiting);
    let answer = async |comment: &str, answer: &str| a.call("guide_answer", json!({"comment": comment, "answer": answer})).await;
    assert_eq!(answer("C9", "x").await.unwrap_err().message, "The guide has no question C9 (waiting for an answer: C1)");
    let done = answer("c1", "Because it does.").await.unwrap();
    assert_eq!((&done["comment"], &done["waiting"], &done["quiz"]), (&json!("C1"), &json!([]), &Value::Null));

    let file = GuideFileRef { root: GuideRoot::Repo, path: "src/run.ts".into() };
    guide::save_file(&a, id, &file, "export const run = () => 2\n").unwrap();
    let anchor = GuideAnchor { file: Some(file), start: Some(2), end: Some(2), ..GuideAnchor::default() };
    let on_file = guide::ask(&a, id, &q("index", "return 1", json!(anchor), "Check my work")).await.unwrap();
    assert!(a.told().starts_with("A question on the guide, C2, in the editor on `repo:src/run.ts`, line 2, on the page `index`, about:"));
    assert!(a.told().contains("Their own copy of the file, as they edited it, is `edits/repo/src/run.ts` in your folder."));
    assert!(guide::resolve(&a, &asked.id, true).unwrap().resolved);
    let more = guide::reply(&a, &asked.id, "And the last?").await.unwrap();
    assert_eq!((more.resolved, more.messages.len()), (false, 3));
    assert!(a.told().starts_with("More on the guide, C1, on the page `index`, about:"));
    guide::remove_comment(&a, &on_file.id).unwrap();
    assert_eq!(tag(guide::reply(&a, &on_file.id, "x").await), "no question");
    // A number isn't used again.
    assert_eq!(guide::ask(&a, id, &q("index", "", json!({}), "And this page?")).await.unwrap().number, 3);

    // The questions of a page that goes.
    let runs = "# How it runs\n\nEvents move a chart from **state** to `state`.\n";
    a.page("guide/runs.md", runs);
    a.done("guide_publish", json!({})).await;
    guide::ask(&a, id, &q("runs", "from state to state", json!({}), "Which?")).await.unwrap();
    std::fs::remove_file(format!("{}/guide/runs.md", a.folder)).unwrap();
    a.page("guide/running.md", runs);
    let done = a.done("guide_publish", json!({})).await;
    assert_eq!(done["questions_moved"], json!([{"comment": "C4", "from": "runs", "to": "running"}]));
}

#[tokio::test]
async fn a_question_is_asked_answered_and_marked() {
    let a = teacher().await;
    let objectives =
        json!([{"id": "O2", "text": "Say where it starts", "kinds": ["read", "predict"], "refs": ["a.ts", " "]}, {"text": "Draw one", "core": false}]);
    let set = a.done("learning_set", json!({"commit": "abc", "objectives": objectives})).await;
    assert_eq!((&set["added"], &set["objectives"][0]["refs"], &set["commit"]), (&json!(["O2", "O3"]), &json!(["a.ts"]), &json!("abc")));
    let set = a.done("learning_set", json!({"subject": "the LANGUAGE", "objectives": [{"id": "o3", "retired": true, "check": "x"}]})).await;
    assert_eq!((&set["updated"], &set["objectives"][1]["retired"], &set["objectives"][1]["text"]), (&json!(["O3"]), &json!(true), &json!("Draw one")));
    assert_eq!(a.refused("learning_set", json!({"objectives": [{"text": "Another"}, {"id": "O9"}]})).await, "O9, a new objective, needs its text");
    assert_eq!(a.judged().objectives.len(), 2);

    let ask = |more: Value| {
        let mut q = json!({"objectives": ["O2"], "kind": "pick", "prompt": "\nWhich is\nfirst?", "expected": "A", "options": ["A", "B"]});
        more.as_object().unwrap().iter().for_each(|(k, v)| q[k] = v.clone());
        q
    };
    let bad = [
        (json!({"objectives": []}), "quiz_ask needs the objectives the question tests"),
        (json!({"objectives": ["O3"]}), "O3 is retired"),
        (json!({"objectives": ["O7"]}), "The subject has no objective O7 (it has O2, O3)"),
        (json!({"prompt": " "}), "quiz_ask needs the question's prompt"),
        (json!({"options": ["A", "A"]}), "A Pick question's options must all be different"),
        (json!({"options": ["A", "Hint"]}), "\"Hint\" and \"I don't know\" are the card's own"),
        (json!({"kind": "read"}), "Only a Pick question has options (this one is read)"),
        (json!({"prepared": "P1"}), "The subject has no prepared question P1: one is prepared with quiz_prepare"),
    ];
    for (more, why) in bad {
        let said = a.refused("quiz_ask", ask(more)).await;
        assert!(said.starts_with(why), "{said}");
    }

    assert_eq!(a.done("quiz_ask", ask(json!({}))).await["question"], "Q1");
    assert_eq!(a.waits_for().as_deref(), Some("Q1 · pick: Which is"));
    assert!(a.refused("quiz_ask", ask(json!({}))).await.starts_with("Q1 is still open"));
    assert_eq!((a.judged().questions[0].expected.as_deref(), a.judged().questions[0].kind), (None, crate::contract::types::QuestionKind::Pick));
    let (card, open) = a.cards().pop().unwrap();
    let labels: Vec<String> = serde_json::from_value::<Question>(card["questions"][0].clone()).unwrap().options.unwrap().into_iter().map(|o| o.label).collect();
    assert_eq!((labels.join("|"), open), ("A|B|Hint|I don't know".into(), true));

    // A hint, and then the answer.
    let on_card = async |choice: &str| cards::answer(&a, &a.thread, a.cards().pop().unwrap().0["id"].as_str().unwrap(), &[choice.into()], None).await.unwrap();
    on_card("Hint").await;
    assert_eq!((a.told(), a.judged().questions[0].hinted), ("Q1: a hint, please.".into(), true));
    a.done("quiz_hint", json!({"hint": "Look up"})).await;
    let shown: Vec<bool> = a.cards().iter().map(|(_, open)| *open).collect();
    assert_eq!(shown, [false, true]);
    assert_eq!(a.cards()[1].0["questions"][0]["question"], "\nWhich is\nfirst?".trim().to_owned() + "\n\n**Hint:** Look up");
    on_card("A").await;
    assert_eq!((a.told(), a.judged().questions[0].answer.as_deref()), ("Q1, my answer: A".into(), Some("A")));
    assert!(a.refused("quiz_hint", json!({"hint": "More"})).await.starts_with("Q1 is answered already"));
    let marked = a.done("quiz_mark", json!({"mark": "correct", "feedback": "Yes"})).await;
    assert_eq!((&marked["moved"], &marked["applied"]), (&json!([{"id": "O2", "was": "new", "is": "shaky"}]), &json!(false)));
    assert_eq!(a.judged().questions[0].expected.as_deref(), Some("A"));
    assert!(a.refused("quiz_mark", json!({"mark": "wrong"})).await.starts_with("No question is open"));
    assert!(a.refused("quiz_mark", json!({"mark": "wrong", "question": "Q1"})).await.starts_with("Q1 isn't open: it's marked correct already"));
    a.done("quiz_mark", json!({"mark": "partly", "question": "Q1", "contested": true, "expected": "A, as it is first"})).await;
    let q = &a.judged().questions[0];
    assert_eq!((q.mark, q.expected.as_deref(), q.feedback.as_deref()), (Some(Mark::Partly), Some("A, as it is first"), Some("Yes")));

    // One prepared by the builder is asked as it is.
    let kept = json!({"objectives": ["O2"], "kind": "fix", "prompt": "Fix it", "expected": "secret", "starter": "let a", "language": "rust"});
    assert_eq!(a.done("quiz_prepare", kept).await["prepared"], "P1");
    let brief = a.done("learning_get", json!({})).await;
    assert_eq!(brief["prepared"], json!([{"id": "P1", "objectives": ["O2"], "kind": "fix", "final": false, "prompt": "Fix it"}]));
    assert_eq!((&brief["rule"]["resting"], &brief["asked"], &brief["open"]), (&json!(["O2"]), &json!(1), &Value::Null));
    assert!(a.refused("quiz_ask", json!({"prepared": "P1", "prompt": "Another"})).await.starts_with("With prepared, quiz_ask takes nothing else"));
    a.done("quiz_ask", json!({"prepared": "P1"})).await;
    let q = &a.judged().questions[1];
    assert_eq!((&*q.prompt, q.starter.as_deref(), q.language.as_deref(), q.commit.as_deref()), ("Fix it", Some("let a"), Some("rust"), Some("abc")));
    a.done("quiz_mark", json!({"mark": "unanswered"})).await;
    assert!(a.refused("quiz_ask", json!({"prepared": "P1"})).await.starts_with("P1 was asked already, as Q2"));
}

#[tokio::test]
async fn a_subject_is_finished_by_the_rule() {
    let a = teacher().await;
    a.done("learning_set", json!({"objectives": [{"text": "Say it", "kinds": ["read", "predict"]}, {"text": "Do it", "kinds": ["read", "predict"]}]})).await;
    assert!(a.refused("learning_finish", json!({"summary": "All"})).await.starts_with("The subject isn't known yet. Core objectives not solid yet: O1, O2."));
    for kind in ["read", "predict"] {
        a.quizzed(kind, &["O1"], "correct", false).await;
        a.quizzed(kind, &["O2"], "correct", false).await;
    }
    let last = a.quizzed("write", &[], "correct", true).await;
    assert_eq!((&last["known"], &last["levels"]["solid"], &last["applied"]), (&json!(true), &json!(2), &json!(true)));
    assert!(a.refused("learning_finish", json!({})).await.starts_with("learning_finish needs the summary"));
    let done = a.done("learning_finish", json!({"summary": "Knows it"})).await;
    let s = a.judged();
    assert_eq!(
        (&done["status"], s.subject.status, s.subject.known_at.is_some(), s.r#final),
        (&json!("known"), SubjectStatus::Known, true, Some(s.questions[4].id.clone()))
    );

    // The sitting ends with a question open, and the next question starts another.
    a.done("quiz_ask", json!({"objectives": ["O1"], "kind": "read", "prompt": "Again?", "expected": "Yes"})).await;
    let done = a.done("learning_finish", json!({"paused": true})).await;
    let s = a.judged();
    assert_eq!((&done["status"], s.questions[5].mark, a.cards().iter().any(|(_, open)| *open)), (&json!("paused"), Some(Mark::Unanswered), false));
    a.done("quiz_ask", json!({"objectives": ["O1"], "kind": "read", "prompt": "Again?", "expected": "Yes"})).await;
    assert_eq!(a.judged().subject.status, SubjectStatus::Learning);

    // Its card is opened again once the conversation moved on past it.
    a.page("guide/index.md", INDEX);
    a.done("guide_publish", json!({})).await;
    guide::ask(&a, &a.subject.id, &NewGuideQuestion { page: "index".into(), text: "What?".into(), ..NewGuideQuestion::default() }).await.unwrap();
    a.tx(|t| threads_said(t, &a.thread)).unwrap();
    let count = a.cards().len();
    let done = a.done("guide_answer", json!({"comment": "C1", "answer": "That."})).await;
    assert!(done["quiz"].as_str().unwrap().starts_with("Q7 was waiting for the user's answer: its card is open again"));
    assert_eq!((a.waits_for().as_deref(), a.cards().len()), (Some("Q7 · read: Again?"), count + 1));
}
fn threads_said(t: &Tx<'_>, thread: &str) -> Res<i64> {
    crate::threads::user_message(t, thread, "A question on the guide", store::Meta::default(), true)
}

#[tokio::test]
async fn another_task_registers_objectives_by_name() {
    let a = teacher().await;
    let task = json!({"project_id": a.project, "title": "Build it"});
    let task = tasks::create(&a, &serde_json::from_value(task).unwrap(), &Actor::User).await.unwrap();
    a.tx(|t| run::insert(t, "other", &task.id, run::Kind::Prompt, 0, &time::now())).unwrap();
    let call = async |tool: &str, args: Value| {
        let call = Call { id: uuid(), run: "other".into(), server: "huntaway".into(), tool: tool.into(), args, answer: None, from: None };
        calls::call(&a, call).await
    };
    let set = call("learning_set", json!({"subject": "The language", "objectives": [{"text": "Say it"}]})).await.unwrap();
    assert_eq!(set["added"], json!(["O1"]));
    let why = call("learning_set", json!({"subject": "Another"})).await.unwrap_err().message;
    assert!(why.starts_with("The project has no subject named \"Another\" (it has \"The language\"). Subjects are made from the project's Learn page"));
    assert!(call("learning_set", json!({})).await.unwrap_err().message.starts_with("learning_set needs the subject"));
    assert!(call("quiz_ask", json!({})).await.is_err());
}
