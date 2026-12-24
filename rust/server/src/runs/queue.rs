//! What becomes of a message sent to a thread: a run starts on it, a run at work takes it in, or it waits.

use crate::contract::types::{AssistantTaskMergeApproval as MergeApproval, Task, TaskKind, TaskType};
use crate::runs::run::{Kind, Phase};
use crate::tasks::repo::{Queued, from_agent};

/// A message to send. Its source is `user`, `agent`, `board`, `automation` or `routine`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outgoing {
    pub text: String,
    pub source: &'static str,
    /// The board's own message, which doesn't take what is queued with it.
    pub auto: bool,
    pub review_round: Option<i64>,
    pub automation_run_id: Option<String>,
    pub review: bool,
    pub hops: i64,
    /// Waits until the turn ends.
    pub queue: bool,
}
impl Outgoing {
    pub fn user(text: impl Into<String>) -> Self {
        Self { text: text.into(), source: "user", ..Self::default() }
    }
    pub fn board(text: impl Into<String>) -> Self {
        Self { text: text.into(), source: "board", auto: true, ..Self::default() }
    }
    pub fn row(&self) -> Queued {
        Queued { text: self.text.trim().to_owned(), source: self.source.to_owned(), automation_run_id: self.automation_run_id.clone(), hops: self.hops }
    }
}

/// What follows a command at the start of a message, or none when it isn't there.
fn after<'a>(text: &'a str, command: &str) -> Option<&'a str> {
    text.trim().strip_prefix(command).filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}
pub fn is_compact(text: &str) -> bool {
    after(text, "/compact").is_some()
}
pub fn new_command(text: &str) -> Option<&str> {
    after(text, "/new").map(str::trim)
}
/// What a `/plan` asks to plan.
pub fn plan_command(text: &str) -> Option<&str> {
    after(text, "/plan").map(str::trim)
}
/// An `/output-style`'s name, and the message on the lines after it.
pub fn output_style_command(text: &str) -> Option<(&str, &str)> {
    let (line, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    after(line, "/output-style").map(|name| (name.trim(), rest.trim()))
}
/// Whether a message has anything for the agent, rather than for the board only.
pub fn reaches_agent(text: &str) -> bool {
    !output_style_command(text).map_or(text.trim(), |(_, rest)| rest).is_empty()
}

/// Messages sent as one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Combined {
    pub text: String,
    pub from_agent: bool,
    /// What of it the user wrote.
    pub user_text: Option<String>,
    pub routine: bool,
    pub automation_runs: Vec<String>,
    pub hops: i64,
}

fn join(a: &str, b: &str) -> String {
    match (a.trim(), b.trim()) {
        ("", _) => b.to_owned(),
        (_, "") => a.to_owned(),
        _ => format!("{a}\n\n{b}"),
    }
}

pub fn combine(parts: &[Queued]) -> Combined {
    let mut out = Combined { from_agent: !parts.is_empty(), hops: parts.iter().map(|p| p.hops).min().unwrap_or(0), ..Combined::default() };
    let mut routine = None;
    for part in parts {
        if !from_agent(&part.source, &part.text) {
            out.from_agent = false;
            out.user_text = Some(out.user_text.as_deref().map_or_else(|| part.text.clone(), |t| join(t, &part.text)));
        }
        if !part.text.trim().is_empty() {
            routine = Some(routine.unwrap_or(true) && part.source == "routine");
        }
        out.text = join(&out.text, &part.text);
        out.automation_runs.extend(part.automation_run_id.clone());
    }
    out.routine = routine.unwrap_or(false);
    out
}

fn goes_alone(text: &str) -> bool {
    is_compact(text) || plan_command(text).is_some()
}
/// How many of the queue go together before one that goes alone.
pub fn plain_ahead(queued: &[Queued]) -> usize {
    queued.iter().position(|q| goes_alone(&q.text)).unwrap_or(queued.len())
}
/// How many of the queue a run that starts takes.
pub fn taken_at_start(queued: &[Queued], take: Take) -> usize {
    let plain = plain_ahead(queued);
    let says = queued[..plain].iter().any(|q| !q.text.trim().is_empty());
    if says || take != Take::Only { plain } else { (plain + 1).min(queued.len()) }
}

/// What a run that starts takes of the queue: nothing, what is ahead of its message, or only that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    No,
    Ahead,
    Only,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Archived(String),
    MergeQueued(String),
    NoAgents,
    AlreadyRunning,
    NoConversation,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Send {
    Refuse(Refusal),
    Nothing,
    Steer,
    Queue,
    HoldForLead(String),
    WaitForDependencies(Vec<String>),
    Start(Kind, Take),
}

#[derive(Clone, Copy, Debug)]
pub struct LiveRun {
    pub kind: Kind,
    pub phase: Phase,
    pub accepts_input: bool,
    pub between_turns: bool,
    pub writes_documents: bool,
}

pub struct Facts<'a> {
    pub task: &'a Task,
    pub message: Option<&'a Outgoing>,
    pub plan: bool,
    /// The project's name, and whether it is archived.
    pub project: Option<(String, bool)>,
    /// The title of the task that merges now.
    pub active_merge: Option<String>,
    pub live: Option<LiveRun>,
    pub agents: bool,
    pub unmet: Vec<String>,
    pub held_by: Option<String>,
}

pub fn decide(f: Facts<'_>) -> Send {
    let blank = |text: &Option<String>| text.as_deref().unwrap_or_default().trim().is_empty();
    let task = f.task;
    let auto = f.message.is_some_and(|m| m.auto);
    let text = f.message.map_or("", |m| m.text.trim());
    let kind = if f.message.is_some_and(|m| m.review) { Kind::Review } else { Kind::Prompt };
    let queued = if !auto && text.is_empty() { task.queued_message.as_deref() } else { None };
    let compact = is_compact(text) || queued.is_some_and(is_compact);
    if let Some((name, true)) = f.project {
        return Send::Refuse(Refusal::Archived(name));
    }
    if let Some(title) = f.active_merge
        && task.merging
        && !auto
        && task.merge_approval != Some(MergeApproval::Pending)
    {
        return Send::Refuse(Refusal::MergeQueued(title));
    }
    let conversation = task.kind == TaskKind::Task
        && matches!(task.task_type, Some(TaskType::Assistant | TaskType::Pens | TaskType::Pen | TaskType::Stack | TaskType::Learning));
    if conversation && f.live.is_none() && task.session_id.is_none() && text.is_empty() && blank(&task.queued_message) {
        return Send::Nothing;
    }
    if let (Some(lead), None) = (f.held_by, &f.live) {
        return Send::HoldForLead(lead);
    }
    if let (Some(run), false) = (&f.live, auto) {
        if text.is_empty() {
            return Send::Nothing;
        }
        let steerable =
            !is_compact(text) && (!f.plan || run.writes_documents) && run.kind != Kind::Compact && (run.phase == Phase::Preparing || run.accepts_input);
        let now = !f.message.is_some_and(|m| m.queue) || (run.phase == Phase::Running && run.between_turns);
        return if steerable && now { Send::Steer } else { Send::Queue };
    }
    if !auto && !compact && kind == Kind::Prompt && task.kind == TaskKind::Task && !task.merging && f.agents && !f.unmet.is_empty() {
        return Send::WaitForDependencies(f.unmet);
    }
    if !f.agents {
        return Send::Refuse(Refusal::NoAgents);
    }
    if compact && task.session_id.is_none() {
        return Send::Refuse(Refusal::NoConversation);
    }
    if f.live.is_some() {
        return Send::Refuse(Refusal::AlreadyRunning);
    }
    let take = match f.message {
        None => Take::Only,
        Some(_) if !auto && (!is_compact(text) || queued.is_some()) => Take::Ahead,
        Some(_) => Take::No,
    };
    Send::Start(if compact { Kind::Compact } else { kind }, take)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str) -> Outgoing {
        Outgoing::user(text)
    }
    fn task() -> Task {
        Task { session_id: Some("s1".into()), ..Task::default() }
    }
    fn facts<'a>(task: &'a Task, message: Option<&'a Outgoing>) -> Facts<'a> {
        Facts { task, message, plan: false, project: None, active_merge: None, live: None, agents: true, unmet: vec![], held_by: None }
    }
    const LIVE: LiveRun = LiveRun { kind: Kind::Prompt, phase: Phase::Running, accepts_input: true, between_turns: false, writes_documents: false };

    #[test]
    fn a_conversation_without_a_message_does_not_start() {
        for kind in [TaskType::Stack, TaskType::Pen, TaskType::Pens, TaskType::Assistant] {
            let t = Task { task_type: Some(kind), ..Task::default() };
            assert_eq!(decide(facts(&t, Some(&message(" ")))), Send::Nothing);
            assert_eq!(decide(facts(&t, Some(&message("go")))), Send::Start(Kind::Prompt, Take::Ahead));
        }
        assert_eq!(decide(facts(&Task::default(), Some(&message("")))), Send::Start(Kind::Prompt, Take::Ahead));
    }

    #[test]
    fn starts_with_what_is_queued_ahead() {
        let queued = Task { queued_message: Some("later".into()), ..task() };
        assert_eq!(decide(facts(&task(), Some(&message("go")))), Send::Start(Kind::Prompt, Take::Ahead));
        assert_eq!(decide(facts(&queued, None)), Send::Start(Kind::Prompt, Take::Only));
        assert_eq!(decide(facts(&task(), Some(&Outgoing::board("go")))), Send::Start(Kind::Prompt, Take::No));
        assert_eq!(decide(facts(&task(), Some(&Outgoing { review: true, ..Outgoing::board("review") }))), Send::Start(Kind::Review, Take::No));
    }

    #[test]
    fn steers_a_live_run_that_takes_input_and_queues_for_others() {
        let t = task();
        let with = |live: LiveRun, text: &str, plan: bool, queue: bool| {
            let m = Outgoing { queue, ..message(text) };
            decide(Facts { live: Some(live), plan, ..facts(&t, Some(&m)) })
        };
        let preparing = LiveRun { phase: Phase::Preparing, accepts_input: false, ..LIVE };
        assert_eq!(with(LIVE, "go", false, false), Send::Steer);
        assert_eq!(with(preparing, "go", false, false), Send::Steer);
        assert_eq!(with(LiveRun { accepts_input: false, ..LIVE }, "go", false, false), Send::Queue);
        assert_eq!(with(LiveRun { kind: Kind::Compact, ..LIVE }, "go", false, false), Send::Queue);
        assert_eq!(with(LIVE, "/compact", false, false), Send::Queue);
        assert_eq!(with(LIVE, "/plan it", true, false), Send::Queue);
        assert_eq!(with(LiveRun { writes_documents: true, ..LIVE }, "/plan it", true, false), Send::Steer);
        assert_eq!(with(LIVE, "  ", false, false), Send::Nothing);
        assert_eq!(with(LIVE, "then", false, true), Send::Queue);
        assert_eq!(with(preparing, "then", false, true), Send::Queue);
        assert_eq!(with(LiveRun { between_turns: true, ..LIVE }, "then", false, true), Send::Steer);
        let board = Outgoing::board("go");
        assert_eq!(decide(Facts { live: Some(LIVE), ..facts(&t, Some(&board)) }), Send::Refuse(Refusal::AlreadyRunning));
    }

    #[test]
    fn waits_for_dependencies_or_its_lead() {
        let (t, merging) = (task(), Task { merging: true, ..task() });
        let unmet = || vec!["WEB-1".to_owned()];
        let (go, compact, board) = (message("go"), message("/compact"), Outgoing::board("go"));
        assert_eq!(decide(Facts { unmet: unmet(), ..facts(&t, Some(&go)) }), Send::WaitForDependencies(unmet()));
        assert_eq!(decide(Facts { unmet: unmet(), ..facts(&t, Some(&compact)) }), Send::Start(Kind::Compact, Take::No));
        assert_eq!(decide(Facts { unmet: unmet(), ..facts(&merging, Some(&go)) }), Send::Start(Kind::Prompt, Take::Ahead));
        assert_eq!(decide(Facts { unmet: unmet(), ..facts(&t, Some(&board)) }), Send::Start(Kind::Prompt, Take::No));
        assert_eq!(decide(Facts { unmet: unmet(), agents: false, ..facts(&t, Some(&go)) }), Send::Refuse(Refusal::NoAgents));
        for m in [&go, &compact, &board] {
            assert_eq!(decide(Facts { held_by: Some("API-1".into()), ..facts(&t, Some(m)) }), Send::HoldForLead("API-1".into()));
        }
    }

    #[test]
    fn refuses_an_archived_project_a_queued_merge_and_an_empty_compaction() {
        let (t, merging, fresh) = (task(), Task { merging: true, ..task() }, Task::default());
        let pending = Task { merge_approval: Some(MergeApproval::Pending), ..merging.clone() };
        let (go, compact) = (message("go"), message("/compact"));
        assert_eq!(
            decide(Facts { project: Some(("Old".into(), true)), live: Some(LIVE), ..facts(&t, Some(&go)) }),
            Send::Refuse(Refusal::Archived("Old".into()))
        );
        let other = || Some("Other".to_owned());
        assert_eq!(decide(Facts { active_merge: other(), ..facts(&merging, Some(&go)) }), Send::Refuse(Refusal::MergeQueued("Other".into())));
        assert_eq!(decide(Facts { active_merge: other(), ..facts(&pending, Some(&go)) }), Send::Start(Kind::Prompt, Take::Ahead));
        assert_eq!(decide(facts(&fresh, Some(&compact))), Send::Refuse(Refusal::NoConversation));
        let queued = Task { queued_message: Some("/compact".into()), ..task() };
        assert_eq!(decide(facts(&queued, None)), Send::Start(Kind::Compact, Take::Only));
    }

    fn row(text: &str, source: &str, hops: i64) -> Queued {
        Queued { text: text.into(), source: source.into(), automation_run_id: None, hops }
    }

    #[test]
    fn splits_the_queue_at_what_goes_alone() {
        let cases: [(&[&str], Take, usize); 8] = [
            (&["a", "/compact", "b"], Take::Only, 1),
            (&["/compact", "b"], Take::Only, 1),
            (&["/compact", "b"], Take::Ahead, 0),
            (&["a", "b"], Take::Ahead, 2),
            (&[], Take::Only, 0),
            (&["", "/plan it"], Take::Only, 2),
            (&["", "/compact", "b"], Take::Only, 2),
            (&["", "/plan it"], Take::Ahead, 1),
        ];
        for (texts, take, expected) in cases {
            let rows: Vec<_> = texts.iter().map(|t| row(t, "user", 0)).collect();
            assert_eq!(taken_at_start(&rows, take), expected, "{texts:?} {take:?}");
        }
    }

    #[test]
    fn joins_what_is_queued() {
        let all = combine(&[row("first", "user", 0), row("second", "agent", 2), row("third", "user", 0)]);
        assert_eq!((all.text.as_str(), all.from_agent, all.user_text.as_deref()), ("first\n\nsecond\n\nthird", false, Some("first\n\nthird")));
        let automation = Queued { automation_run_id: Some("ar1".into()), ..row("", "automation", 0) };
        let routine = Queued { automation_run_id: Some("ar2".into()), ..row("b", "routine", 0) };
        let mixed = combine(&[row("a", "agent", 0), automation, routine.clone()]);
        assert_eq!((mixed.text.as_str(), mixed.user_text.as_deref(), mixed.routine), ("a\n\nb", Some(""), false));
        assert_eq!(mixed.automation_runs, ["ar1", "ar2"]);
        let daily = combine(&[routine]);
        assert_eq!((daily.from_agent, daily.user_text, daily.routine), (true, None, true));
        assert_eq!(combine(&[row("a", "agent", 2), row("b", "agent", 1)]).hops, 1);
        assert_eq!(combine(&[]), Combined::default());
    }

    #[test]
    fn knows_the_boards_commands() {
        assert_eq!(["/compact", " /compact keep notes", "/compactly"].map(is_compact), [true, true, false]);
        assert_eq!(["/new", "/new  fix it ", "/newer"].map(new_command), [Some(""), Some("fix it"), None]);
        assert_eq!(output_style_command(" /output-style  Explanatory "), Some(("Explanatory", "")));
        assert_eq!(output_style_command("/output-styles"), None);
        assert_eq!(output_style_command("/output-style\nfix this"), Some(("", "fix this")));
        assert_eq!(["hi", "  ", "/output-style X", "/output-style X\n\nfix this", "/new"].map(reaches_agent), [true, false, false, true, true]);
    }
}
