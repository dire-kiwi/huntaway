//! What a request asks and whether it can still be answered (apps/web/src/components/task/thread: itemModel.ts,
//! approvalDetails.tsx, signIns.ts and the cards).

use serde::Deserialize;
use serde_json::{Map, Value};

use super::modes::mode_label;
use super::steps::Graph;
use super::thread::{is_board_question, is_open, meta_of};
use super::timeline::{message_id, request_status};
use crate::ThreadView;
use crate::model::Request;

/// The number of the last message the person sent.
fn last_sent(view: &ThreadView) -> Option<u64> {
    let sent = view.items.iter().rev().filter(|it| it.kind_of == "user_message" && it.parent_id.is_none());
    sent.filter_map(|it| message_id(&it.id)).max()
}

/// Whether a request can still be answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Stand {
    pub open: bool,
    /// Its agent's run ended before it was answered: an answer goes to it as a message.
    pub late: bool,
}

pub fn stand(view: &ThreadView, r: &Request) -> Stand {
    let at = r.metadata.get("message_id").and_then(Value::as_u64).or_else(|| message_id(&r.id));
    let moved_on = || at.is_some_and(|at| last_sent(view).is_some_and(|sent| sent > at));
    if is_board_question(r) {
        return Stand { open: is_open(r) && !moved_on(), late: false };
    }
    let late = matches!(r.kind_of.as_str(), "question" | "plan") && request_status(r) == "expired" && !moved_on();
    Stand { open: is_open(r) || late, late }
}

/// The id `permissions.answer` knows it by.
pub fn prompt_id(r: &Request) -> &str {
    meta_of(r, "request_id").unwrap_or(&r.id)
}

/// What an option shows once it is picked, which only the agent's own words have.
pub fn preview<'a>(r: &'a Request, question: usize, label: &str) -> Option<&'a str> {
    let options = r.metadata.get("input")?.get("questions")?.get(question)?.get("options")?.as_array()?;
    let option = options.iter().find(|o| o.get("label").and_then(Value::as_str) == Some(label))?;
    option.get("preview")?.as_str().filter(|p| !p.is_empty())
}

fn read<T: for<'de> Deserialize<'de>>(v: &Value) -> Option<T> {
    T::deserialize(v).ok()
}

fn full(v: Option<&Value>) -> Option<String> {
    v?.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

/// Something of the board that an agent asks to change.
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub what: What,
    /// What it asks, whose name it is, and what comes after the name.
    pub title: String,
    pub subject: String,
    pub tail: String,
    /// It would be gone.
    pub deletes: bool,
    /// All of it in a line, for one that is settled.
    pub summary: Option<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Project(Vec<Field>),
    NewProject(NewProject),
    Task(Gone),
    Automation,
    Workflow(Box<WorkflowChange>),
}

/// A setting of a project as it is and as it would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub needs_approval: bool,
    pub from: String,
    pub to: String,
    /// It has lines, not a word or two.
    pub long: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Named {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NewProject {
    pub project: Named,
    pub board: String,
    pub repo_path: String,
    pub exists: bool,
    pub git: bool,
    pub permission_mode: String,
}

/// A task that would be deleted.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Gone {
    pub key: String,
    pub title: String,
    pub status: String,
    pub branch: Option<String>,
    pub running: bool,
    /// Its branch goes too.
    pub delete_branch: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StepConfig {
    pub node: String,
    pub name: String,
    pub agent: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Workflow {
    pub name: String,
    pub enabled: bool,
    pub graph: Graph,
    pub configs: Vec<StepConfig>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WorkflowChange {
    /// `create`, `update` or `delete`.
    pub op: String,
    pub project: Named,
    pub workflow: Workflow,
    pub before: Option<Workflow>,
    pub changes: Option<Vec<String>>,
}

const LABELS: [(&str, &str); 26] = [
    ("name", "Name"),
    ("key", "Key"),
    ("base_branch", "Base branch"),
    ("model", "Model"),
    ("start_prompt", "In progress prompt"),
    ("review_prompt", "In review prompt"),
    ("merge_prompt", "Ready for merge prompt"),
    ("auto_review", "Review each task's changes"),
    ("review_rounds", "Fix rounds"),
    ("reviewers", "Reviewers"),
    ("auto_summary", "Summarise each task's changes"),
    ("summarizers", "Summarizers"),
    ("use_workflows", "Workflows take its tasks across the board"),
    ("group_name", "Group"),
    ("permission_mode", "Permission mode"),
    ("setup_script", "Setup script"),
    ("teardown_script", "Teardown script"),
    ("copy_files", "Files to copy"),
    ("link_folders", "Folders to link"),
    ("status_script", "Status script (any column)"),
    ("status_scripts", "Column scripts"),
    ("repo_path", "Repository path"),
    ("move_repo", "Move the folder there"),
    ("use_worktrees", "New tasks use their own git worktree"),
    ("worktrees_root", "Worktrees folder"),
    ("effort", "Effort"),
];
const LONG: [&str; 11] = [
    "start_prompt",
    "review_prompt",
    "merge_prompt",
    "setup_script",
    "teardown_script",
    "copy_files",
    "link_folders",
    "status_script",
    "status_scripts",
    "reviewers",
    "summarizers",
];

fn value_said(field: &str, v: &Value) -> String {
    match v {
        Value::Null => if field == "group_name" { "(none)" } else { "(default)" }.into(),
        Value::Bool(on) => if *on { "On" } else { "Off" }.into(),
        Value::String(s) if field == "permission_mode" => mode_label(s).into(),
        Value::String(s) => s.clone(),
        Value::Object(all) if field == "status_scripts" => {
            let one = |(status, script): (&String, &Value)| format!("# {status}\n{}", script.as_str().map_or_else(|| script.to_string(), str::to_owned));
            all.iter().map(one).collect::<Vec<_>>().join("\n\n")
        }
        Value::Array(all) => all.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"),
        _ => v.to_string(),
    }
}

/// The change of the board that `r` asks for, when it isn't for a tool.
pub fn approval(r: &Request) -> Option<Approval> {
    let kind = meta_of(r, "kind")?;
    let input = &r.input;
    let tool = meta_of(r, "tool_name").unwrap_or(&r.name);
    let reason = full(input.get("reason"));
    let project = || input.get("project").and_then(read::<Named>).unwrap_or_default();
    let base = |what, title: &str, subject: String| Approval {
        what,
        title: title.into(),
        subject,
        tail: String::new(),
        deletes: false,
        summary: reason.clone(),
        reason: reason.clone(),
    };
    let op = input.get("op").and_then(Value::as_str).unwrap_or("create");
    Some(match kind {
        "project" if tool == "create_project" => {
            let new: NewProject = read(input).unwrap_or_default();
            let summary = Some(new.repo_path.clone());
            Approval { summary, ..base(What::NewProject(new), "Add the project", project().name) }
        }
        "project" => {
            let field = |c: &Value| {
                let field = c.get("field")?.as_str()?;
                let said = |key: &str| value_said(field, c.get(key).unwrap_or(&Value::Null));
                Some(Field {
                    label: LABELS.iter().find(|l| l.0 == field).map_or(field, |l| l.1).into(),
                    needs_approval: c.get("needs_approval") == Some(&Value::Bool(true)),
                    from: said("from"),
                    to: said("to"),
                    long: LONG.contains(&field),
                })
            };
            let changes = input.get("changes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            let names: Vec<&str> = changes.iter().filter_map(|c| c.get("field")?.as_str()).collect();
            let summary = Some(names.join(", "));
            Approval { summary, ..base(What::Project(changes.iter().filter_map(field).collect()), "Change the project", project().name) }
        }
        "delete_task" => {
            let mut gone: Gone = input.get("delete").and_then(read).unwrap_or_default();
            gone.delete_branch = input.get("delete_branch") == Some(&Value::Bool(true));
            let name = format!("{} {}", gone.key, gone.title).trim().to_owned();
            Approval { deletes: true, ..base(What::Task(gone), "Delete the task", name) }
        }
        "automation" | "workflow" if input.get("workflow").is_some_and(|w| !w.is_null()) => {
            let change: WorkflowChange = read(input).unwrap_or_default();
            let title = match op {
                "create" => "Add the workflow",
                "delete" => "Delete the workflow",
                _ => "Change the workflow",
            };
            let tail = format!("{} {}", if op == "create" { "to" } else { "in" }, change.project.name);
            let (name, said) = (change.workflow.name.clone(), change.workflow.graph.said());
            let it = base(What::Workflow(Box::new(change)), title, name);
            Approval { tail, deletes: op == "delete", summary: reason.clone().or(Some(said)), ..it }
        }
        "automation" => base(What::Automation, if op == "delete" { "Delete an automation?" } else { "Approve an automation?" }, String::new()),
        _ => return None,
    })
}

/// A site whose sign-in could be brought along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub name: String,
    pub cookies: u64,
    pub storage: u64,
    /// It signs in to others.
    pub identity: bool,
}

/// Which of the person's sign-ins an agent asks to bring into a browser of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIns {
    pub space: String,
    pub browser: String,
    pub profile: String,
    pub offered: Vec<Site>,
    pub ticked: Vec<String>,
    pub not_found: Vec<String>,
}

pub fn sign_ins(r: &Request) -> Option<SignIns> {
    if meta_of(r, "kind").is_some() || meta_of(r, "tool_name").unwrap_or(&r.name) != "mcp__spaces__space_request_sign_ins" {
        return None;
    }
    let f = &r.input;
    let of = |keys: [&str; 2]| keys.iter().find_map(|k| f.get(k)?.as_str()).unwrap_or_default().to_owned();
    let words = |key: &str| f.get(key).and_then(read::<Vec<String>>).unwrap_or_default();
    let site = |o: &Value| {
        let count = |key: &str| o.get(key).and_then(Value::as_u64).unwrap_or(0);
        let identity = o.get("identity_provider") == Some(&Value::Bool(true));
        Some(Site { name: o.get("site")?.as_str()?.to_owned(), cookies: count("cookie_count"), storage: count("storage_count"), identity })
    };
    let offered: Vec<Site> = f.get("offered").and_then(Value::as_array).into_iter().flatten().filter_map(site).collect();
    Some(SignIns {
        space: of(["space_name", "space"]),
        browser: of(["browser_label", "browser"]),
        profile: of(["profile_label", "profile"]),
        ticked: words("sites").into_iter().filter(|s| offered.iter().any(|o| o.name == *s)).collect(),
        offered,
        not_found: words("not_found"),
    })
}

/// A request's input with some of its fields as the person wants them.
pub fn with_fields(input: &Value, fields: impl IntoIterator<Item = (String, Value)>) -> Value {
    let mut all: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    all.extend(fields);
    Value::Object(all)
}

/// A service that an assistant asks to have connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub reason: String,
    pub problem: Option<String>,
    /// `pending`, `connected`, `skipped` or why it is over.
    pub status: String,
    pub account: Option<String>,
}

pub fn connection(r: &Request) -> Option<Connection> {
    let name = meta_of(r, "connection").filter(|_| is_board_question(r))?;
    let answer = |key: &str| r.resolution.as_ref()?.answers.get(key)?.first().cloned();
    let status = match request_status(r) {
        "answered" | "allowed" => if answer("q").as_deref() == Some("connected") { "connected" } else { "skipped" }.to_owned(),
        other => other.to_owned(),
    };
    Some(Connection {
        name: if name == "google" { "Google".into() } else { name.into() },
        reason: meta_of(r, "reason").unwrap_or_default().into(),
        problem: full(r.metadata.get("problem")),
        status,
        account: answer("account"),
    })
}

/// A question that a learning subject's agent asks, to be marked (`QuizCard` in packages/contracts/src/learning.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Quiz {
    pub subject_id: String,
    pub question_id: String,
    pub number: i64,
    /// `pick`, `find`, `read`, `explain`, `predict`, `fix` or `write`.
    pub kind: String,
    #[serde(default)]
    pub objectives: Vec<String>,
    #[serde(default, rename = "final")]
    pub last: bool,
    pub options: Option<Vec<String>>,
    pub starter: Option<String>,
    pub language: Option<String>,
    pub hint: Option<String>,
    /// The question itself, without the hint that was put after it.
    #[serde(skip)]
    pub prompt: String,
}

pub const HINT: &str = "Hint";
pub const DONT_KNOW: &str = "I don't know";

impl Quiz {
    /// It is answered in code.
    pub fn is_code(&self) -> bool {
        self.starter.is_some() || matches!(self.kind.as_str(), "write" | "fix")
    }

    pub fn kind_said(&self) -> String {
        let mut said = self.kind.clone();
        said.get_mut(..1).map(str::make_ascii_uppercase);
        said
    }

    /// Where it stands, without its mark.
    pub fn status_said(&self, r: &Request, open: bool) -> Option<&'static str> {
        let why = r.resolution.as_ref().and_then(|end| end.message.as_deref()).unwrap_or_default();
        Some(match request_status(r) {
            _ if open => return None,
            "answered" if self.asked_hint(r) => "hint asked for",
            "answered" => "waiting for the mark",
            _ if why.starts_with("A hint was given") => "hint given below",
            "replied" if why != "Not answered" => "answered in the thread",
            _ => "not answered",
        })
    }

    pub fn asked_hint(&self, r: &Request) -> bool {
        super::timeline::answer_of(r, 0).iter().any(|a| a == HINT)
    }
}

pub fn quiz(r: &Request) -> Option<Quiz> {
    let mut card: Quiz = read(r.metadata.get("quiz").filter(|_| is_board_question(r))?)?;
    let said = &r.questions.first()?.question;
    let hint = card.hint.as_ref().map(|h| format!("\n\n**Hint:** {h}"));
    card.prompt = hint.and_then(|h| said.strip_suffix(&h)).unwrap_or(said).to_owned();
    Some(card)
}

/// What an assistant would do with a task.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Suggestion {
    pub task_id: String,
    pub key: String,
    pub title: String,
    pub reason: String,
    pub actions: Vec<String>,
    pub remind_at: Option<String>,
    pub message: Option<String>,
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Outcome {
    pub choice: String,
    pub remind_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Suggestions {
    pub title: String,
    pub suggestions: Vec<Suggestion>,
}

pub fn suggestions(it: &crate::model::Item) -> Option<Suggestions> {
    if it.code.as_deref() != Some("task_suggestions") {
        return None;
    }
    read(&it.metadata).filter(|s: &Suggestions| !s.suggestions.is_empty())
}

impl Suggestion {
    /// What a choice's button says.
    pub fn label(&self, choice: &str) -> String {
        match choice {
            "done" => "Move to Done".into(),
            "wont_fix" => "Close as won't fix".into(),
            "merge" => "Merge".into(),
            "backlog" => "Move to Backlog".into(),
            "start" => "Start".into(),
            "message" => "Send the message".into(),
            "delete" => "Delete".into(),
            "keep" => "Leave it".into(),
            "remind" => {
                let at = self.remind_at.as_deref().unwrap_or("1d").trim();
                let bare = at.strip_prefix("in ").unwrap_or(at);
                let rest = bare.trim_start_matches(|c: char| c.is_ascii_digit());
                let span = rest.len() < bare.len() && rest.trim_start().starts_with(|c: char| c.is_ascii_alphabetic());
                if span { format!("Remind me in {bare}") } else { format!("Remind me on {at}") }
            }
            other => other.into(),
        }
    }

    /// What was done, once it was; a reminder's time is for the caller to say.
    pub fn done(&self) -> Option<&'static str> {
        Some(match self.outcome.as_ref()?.choice.as_str() {
            "done" => "Moved to Done",
            "wont_fix" => "Closed as won't fix",
            "merge" => "Sent to merge",
            "remind" => "Reminder set",
            "backlog" => "Moved to Backlog",
            "start" => "Started",
            "message" => "Message sent",
            "delete" => "Deleted",
            _ => "Left as it is",
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    fn request(v: Value) -> Request {
        serde_json::from_value(v).unwrap()
    }

    fn view(sent: u64) -> ThreadView {
        let it = serde_json::from_value(json!({ "id": format!("legacy:{sent}"), "type": "user_message", "text": "x" })).unwrap();
        ThreadView { items: vec![Arc::new(it)], ..ThreadView::default() }
    }

    #[test]
    fn an_answer_can_come_late_until_something_else_is_said() {
        let late = request(
            json!({ "id": "a", "type": "plan", "metadata": { "status": "expired", "message_id": 9, "request_id": "p-9" }, "resolution": { "outcome": "cancel" } }),
        );
        assert_eq!(stand(&view(3), &late), Stand { open: true, late: true });
        assert_eq!(stand(&view(12), &late), Stand::default());
        assert_eq!(prompt_id(&late), "p-9");
        let asked = request(json!({ "id": "legacy:9", "type": "question", "questions": [{ "id": "q", "question": "?" }] }));
        assert_eq!(stand(&view(3), &asked), Stand { open: true, late: false });
        assert_eq!(stand(&view(12), &asked), Stand::default(), "a message took its place");
        let tool =
            request(json!({ "id": "x", "type": "permission", "metadata": { "status": "expired", "message_id": 9 }, "resolution": { "outcome": "cancel" } }));
        assert_eq!(stand(&view(3), &tool), Stand::default());
    }

    #[test]
    fn a_change_of_the_board_says_what_it_is() {
        let ask = |kind: &str, tool: &str, input: Value| {
            approval(&request(json!({ "id": "r", "type": "permission", "name": tool, "input": input, "metadata": { "kind": kind, "tool_name": tool } })))
                .unwrap()
        };
        let change = ask(
            "project",
            "update_project",
            json!({ "project": { "key": "HE", "name": "Huntaway" }, "reason": "Faster", "changes": [
                { "field": "permission_mode", "from": null, "to": "auto", "needs_approval": true },
                { "field": "status_scripts", "from": {}, "to": { "done": "make" } },
                { "field": "auto_review", "from": false, "to": true },
            ] }),
        );
        let What::Project(fields) = &change.what else { panic!("{change:?}") };
        assert_eq!(
            (fields[0].label.as_str(), fields[0].from.as_str(), fields[0].to.as_str(), fields[0].needs_approval),
            ("Permission mode", "(default)", "Auto", true)
        );
        assert_eq!((fields[1].to.as_str(), fields[1].long), ("# done\nmake", true));
        assert_eq!((fields[2].from.as_str(), fields[2].to.as_str()), ("Off", "On"));
        assert_eq!((change.subject.as_str(), change.summary.as_deref()), ("Huntaway", Some("permission_mode, status_scripts, auto_review")));

        let gone = ask("delete_task", "delete_task", json!({ "delete": { "key": "HE-1", "title": "Old", "status": "todo" }, "delete_branch": true }));
        assert!(gone.deletes && gone.subject == "HE-1 Old" && matches!(&gone.what, What::Task(g) if g.delete_branch));

        let flow = ask(
            "workflow",
            "update_workflow",
            json!({ "op": "update", "project": { "name": "Huntaway" }, "workflow": { "name": "Checks", "graph": { "nodes": [], "edges": [] } } }),
        );
        assert_eq!(
            (flow.title.as_str(), flow.tail.as_str(), flow.summary.as_deref()),
            ("Change the workflow", "in Huntaway", Some("Run by hand · no agent steps"))
        );
        assert_eq!(ask("automation", "create_automation", json!({})).what, What::Automation);
        assert_eq!(approval(&request(json!({ "id": "r", "type": "permission", "name": "Bash" }))), None);
    }

    #[test]
    fn sign_ins_offer_only_what_is_there() {
        let r = request(json!({ "id": "r", "type": "permission", "name": "mcp__spaces__space_request_sign_ins", "input": {
            "space": "s1", "space_name": "Shopping", "browser": "chrome", "profile_label": "Me", "sites": ["a.com", "gone.com"], "not_found": ["b.com"],
            "offered": [{ "site": "a.com", "cookie_count": 3, "identity_provider": true }],
        } }));
        let ask = sign_ins(&r).unwrap();
        assert_eq!((ask.space.as_str(), ask.browser.as_str(), ask.ticked.as_slice()), ("Shopping", "chrome", &["a.com".to_owned()][..]));
        assert!(ask.offered[0].identity && ask.not_found == ["b.com"]);
        assert_eq!(with_fields(&r.input, [("sites".into(), json!([]))])["space"], "s1", "the rest stays");
    }

    #[test]
    fn a_connection_says_how_it_ended() {
        let of = |end: Value| {
            let mut v = json!({ "id": "legacy:4", "type": "question", "questions": [{ "id": "q", "question": "?" }], "metadata": { "connection": "google", "reason": "Mail" } });
            v["resolution"] = end;
            connection(&request(v)).unwrap()
        };
        let done = of(json!({ "outcome": "answer", "answers": { "q": ["connected"], "account": ["me@example.com"] } }));
        assert_eq!((done.name.as_str(), done.status.as_str(), done.account.as_deref()), ("Google", "connected", Some("me@example.com")));
        assert_eq!(of(json!({ "outcome": "answer", "answers": { "q": ["skipped"] } })).status, "skipped");
        assert_eq!(of(Value::Null).status, "pending");
    }

    #[test]
    fn a_quiz_question_is_read_without_its_hint() {
        let card = json!({ "subject_id": "s", "question_id": "x", "number": 3, "kind": "fix", "objectives": ["Borrowing"], "final": false, "options": null, "starter": "fn", "language": "rust", "hint": "Look at `&`" });
        let mut r = request(
            json!({ "id": "legacy:4", "type": "question", "questions": [{ "id": "q", "question": "Fix it\n\n**Hint:** Look at `&`" }], "metadata": { "quiz": card } }),
        );
        let q = quiz(&r).unwrap();
        assert_eq!((q.prompt.as_str(), q.is_code(), q.kind_said().as_str(), q.status_said(&r, true)), ("Fix it", true, "Fix", None));
        r.resolution =
            Some(crate::model::Resolution { outcome: "answer".into(), answers: [("q".into(), vec!["fn main".into()])].into(), ..Default::default() });
        assert_eq!(q.status_said(&r, false), Some("waiting for the mark"));
        r.resolution = Some(crate::model::Resolution { outcome: "cancel".into(), message: Some("A hint was given".into()), ..Default::default() });
        assert_eq!(q.status_said(&r, false), Some("hint given below"));
    }

    #[test]
    fn a_suggestion_says_what_its_buttons_do() {
        let remind = |at: &str| Suggestion { remind_at: Some(at.into()), ..Suggestion::default() }.label("remind");
        assert_eq!(
            (remind("in 3d").as_str(), remind("2h").as_str(), remind("2026-12-24").as_str()),
            ("Remind me in 3d", "Remind me in 2h", "Remind me on 2026-12-24")
        );
        let done = Suggestion { outcome: Some(Outcome { choice: "merge".into(), remind_at: None }), ..Suggestion::default() };
        assert_eq!(done.done(), Some("Sent to merge"));
    }
}
