//! What happens to a message for a thread (apps/server/src/runs/queue.ts; huntaway's runner/send.ts and
//! runner/queue.ts; inventory 01, sections 2 and 9): plain functions over what `Runs::send` gathers under the task's
//! lock.

use huntaway_prompts::build::start::plan_rest;
use huntaway_prompts::js;
use huntaway_protocol::contracts::{TaskKind, TaskMergeApproval, TaskType};
use huntaway_store::rows::task::{MessageSource, Queued, from_agent};

use crate::{RunKind, RunPhase};

/// A message for a thread (docs/plan/07-agents.md, The run).
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    pub text: String,
    /// Who sent it: the user, another agent (`send_to_task`), a routine, a project automation, or the board.
    pub source: MessageSource,
    /// The board sent it itself (`send_as(auto)`): never steered or queued, and it starts no run while one is going.
    pub auto: bool,
    /// It sends round `n` of a review's issues back to fix (`send_fixes`).
    pub review_round: Option<f64>,
    /// The automation run whose message it is, charged with the run that takes it in.
    pub automation_run_id: Option<String>,
    /// A review thread's round (`send_review`): the run is a `review` run.
    pub review: bool,
    /// How many agent-to-agent messages led to it (docs/plan/07-agents.md, Hops between agents).
    pub hops: i64,
    /// HE-113: it waits for the agent's turn to end rather than steering it.
    pub queue: bool,
}

impl Outgoing {
    /// `text` from `source`, nothing else said of it.
    pub fn new(text: impl Into<String>, source: MessageSource) -> Outgoing {
        Outgoing {
            text: text.into(),
            source,
            auto: false,
            review_round: None,
            automation_run_id: None,
            review: false,
            hops: 0,
            queue: false,
        }
    }

    /// The user's `text`.
    pub fn user(text: impl Into<String>) -> Outgoing {
        Outgoing::new(text, MessageSource::User)
    }

    /// The board's own `text` (`source: "board", auto: true`).
    pub fn board(text: impl Into<String>) -> Outgoing {
        Outgoing {
            auto: true,
            ..Outgoing::new(text, MessageSource::Board)
        }
    }
}

/// Whether `rest` (what follows a command's name) leaves the name whole: nothing, or whitespace first.
fn ends_name(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(js::is_space)
}

/// `/compact [instructions]`: Claude Code summarises the conversation so far.
pub fn is_compact(text: &str) -> bool {
    js::trim(text)
        .strip_prefix("/compact")
        .is_some_and(ends_name)
}

/// `/new [message]`: what follows it (perhaps ""), or None for any other message.
pub fn new_command(text: &str) -> Option<String> {
    let rest = js::trim(text).strip_prefix("/new")?;
    ends_name(rest).then(|| js::trim(rest).to_owned())
}

/// HE-102: `/output-style [name]`: the name on its line (perhaps "") and what follows that line, or None.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputStyleCommand {
    pub name: String,
    pub rest: String,
}

pub fn output_style_command(text: &str) -> Option<OutputStyleCommand> {
    let t = js::trim(text);
    let (line, after_line) = match t.find('\n') {
        Some(end) => (&t[..end], Some(&t[end + 1..])),
        None => (t, None),
    };
    let after = line.strip_prefix("/output-style")?;
    if !ends_name(after) {
        return None;
    }
    Some(OutputStyleCommand {
        name: js::trim(after).to_owned(),
        rest: after_line
            .map(|r| js::trim(r).to_owned())
            .unwrap_or_default(),
    })
}

/// Whether the user's `text` reaches the agent as a message (so it answers its questions and skips its permission
/// prompts): anything but blank text or an `/output-style` with nothing after it, which the board takes.
pub fn reaches_agent(text: &str) -> bool {
    match output_style_command(text) {
        None => !js::trim(text).is_empty(),
        Some(s) => !s.rest.is_empty(),
    }
}

/// What a run starts with: the messages it takes from the queue and its own, as one (the old `Queued`).
#[derive(Debug, Clone, PartialEq)]
pub struct Combined {
    pub text: String,
    /// Every part came from other agents (`from_agent` on its user message).
    pub from_agent: bool,
    /// The user's own parts, when other agents' are with them.
    pub user_text: Option<String>,
    /// A routine's message: nobody is there to answer its prompts.
    pub routine: bool,
    /// The automation runs whose messages it carries.
    pub automation_runs: Vec<String>,
    /// The fewest hops of its parts: with the user's message among them, 0.
    pub hops: i64,
}

fn join(a: &str, b: &str) -> String {
    if js::trim(a).is_empty() {
        b.to_owned()
    } else if js::trim(b).is_empty() {
        a.to_owned()
    } else {
        format!("{a}\n\n{b}")
    }
}

/// A message as a queue row.
pub fn row_of(message: &Outgoing) -> Queued {
    Queued {
        text: js::trim(&message.text).to_owned(),
        source: message.source,
        automation_run_id: message.automation_run_id.clone(),
        hops: message.hops,
    }
}

/// `parts` in order as one message (the old `Queued::then`): an empty part says nothing about who is there.
pub fn combine(parts: &[Queued]) -> Combined {
    let mut text = String::new();
    let mut user_text: Option<String> = None;
    let mut all = true;
    let mut routine: Option<bool> = None;
    for part in parts {
        let by_agent = from_agent(part.source, &part.text);
        all = all && by_agent;
        if !by_agent {
            user_text = Some(match user_text {
                None => part.text.clone(),
                Some(u) => join(&u, &part.text),
            });
        }
        if !js::trim(&part.text).is_empty() {
            routine = Some(routine.unwrap_or(true) && part.source == MessageSource::Routine);
        }
        text = join(&text, &part.text);
    }
    Combined {
        text,
        from_agent: !parts.is_empty() && all,
        user_text,
        routine: routine.unwrap_or(false),
        automation_runs: parts
            .iter()
            .filter_map(|p| p.automation_run_id.clone())
            .collect(),
        hops: parts.iter().map(|p| p.hops).min().unwrap_or(0),
    }
}

/// `/compact` or `/plan` (HE-113): a queued one goes on its own, in a run of its own.
pub fn goes_alone(text: &str) -> bool {
    is_compact(text) || plan_rest(text).is_some()
}

/// How many of the queued messages, from the front, are plain messages: those ahead of the first `/compact` or `/plan`.
pub fn plain_ahead<S: AsRef<str>>(queued: &[S]) -> usize {
    queued
        .iter()
        .position(|q| goes_alone(q.as_ref()))
        .unwrap_or(queued.len())
}

/// What a run's start does with the thread's queue: `Ahead` takes it ahead of the message; `Only` is for what is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    No,
    Ahead,
    Only,
}

/// How many of the queued messages, from the front, a run's start takes (`take` not `No`): the plain messages ahead of
/// the first `/compact` or `/plan`; with none that says anything, a run for what is queued (`Only`) takes that command
/// too, and a run for a message of its own (`Ahead`) only the blank ones.
pub fn taken_at_start<S: AsRef<str>>(queued: &[S], take: Take) -> usize {
    let plain = plain_ahead(queued);
    let says = queued[..plain]
        .iter()
        .any(|q| !js::trim(q.as_ref()).is_empty());
    if says || take != Take::Only {
        plain
    } else {
        (plain + 1).min(queued.len())
    }
}

/// Why a message is refused.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// Its project is archived: its agents would work out of sight.
    Archived { project: String },
    /// It is queued to merge after another task: it can't run alongside the merge going on.
    MergeQueued { after: String },
    /// This server runs no agents (`--no-agents`).
    NoAgents,
    /// A run is going and this message can't join it (the board's own).
    AlreadyRunning,
    /// `/compact` with no conversation.
    NoConversation,
}

/// What `Runs::send` does with a message.
#[derive(Debug, Clone, PartialEq)]
pub enum SendDecision {
    Refuse(Refusal),
    /// Nothing to send to the run going (an empty message).
    Nothing,
    /// Written to the live run's input now (or once it starts).
    Steer,
    /// Queued for when the live run ends.
    Queue,
    /// HE-118: queued, the task left in To do, until its set's lead's run that has its worktree ends.
    HoldForLead {
        lead: String,
    },
    /// Queued, the task waiting in In progress for its dependencies to be merged.
    WaitForDependencies {
        unmet: Vec<String>,
    },
    Start {
        kind: RunKind,
        take: Take,
    },
}

/// The run going on the thread, as a message for it needs to know it.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRun {
    pub kind: RunKind,
    pub phase: RunPhase,
    /// Its agent still reads input (`RunFolder::accepts_input`).
    pub accepts_input: bool,
    /// Its turn is over and it waits for input: a queued message goes in at once.
    pub between_turns: bool,
    /// It may write the task's documents folder, so a `/plan` can be steered into it.
    pub writes_documents: bool,
}

/// The task as `decide_send` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct SendTask {
    pub kind: TaskKind,
    pub task_type: Option<TaskType>,
    pub merging: bool,
    pub merge_approval: Option<TaskMergeApproval>,
    pub session_id: Option<String>,
    pub queued_message: Option<String>,
}

impl From<&huntaway_protocol::contracts::Task> for SendTask {
    fn from(t: &huntaway_protocol::contracts::Task) -> Self {
        SendTask {
            kind: t.kind,
            task_type: t.task_type,
            merging: t.merging,
            merge_approval: t.merge_approval,
            session_id: t.session_id.clone(),
            queued_message: t.queued_message.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SendFacts {
    pub task: SendTask,
    /// The message; None to send what is queued (the old `send_queued`).
    pub message: Option<Outgoing>,
    /// It is `/plan …` for a task.
    pub plan: bool,
    /// The project's name and whether it is archived.
    pub project: Option<(String, bool)>,
    /// The title of the task its merge lane is merging now, if another (`activeMerge`, 4.7).
    pub active_merge: Option<String>,
    pub live: Option<LiveRun>,
    /// This server runs agents.
    pub agents: bool,
    /// The keys of what it depends on that isn't merged.
    pub unmet: Vec<String>,
    /// HE-118: the key of its set's lead whose live run was given its worktree; None for none.
    pub held_by: Option<String>,
}

/// The lasting threads whose first prompt is the user's message.
fn is_conversation(t: Option<TaskType>) -> bool {
    matches!(
        t,
        Some(
            TaskType::Assistant
                | TaskType::Pens
                | TaskType::Pen
                | TaskType::Stack
                | TaskType::Learning
        )
    )
}

/// The old `send_message`'s cases, in its order.
pub fn decide_send(f: &SendFacts) -> SendDecision {
    let auto = f.message.as_ref().is_some_and(|m| m.auto);
    let text = f
        .message
        .as_ref()
        .map(|m| js::trim(&m.text).to_owned())
        .unwrap_or_default();
    let kind = if f.message.as_ref().is_some_and(|m| m.review) {
        RunKind::Review
    } else {
        RunKind::Prompt
    };
    // Sending what's queued: it may be a `/compact`, which is queued for after the run it came in.
    let queued = if !auto && text.is_empty() {
        f.task.queued_message.as_deref()
    } else {
        None
    };
    let compact = is_compact(&text) || queued.is_some_and(is_compact);
    if let Some((name, true)) = &f.project {
        return SendDecision::Refuse(Refusal::Archived {
            project: name.clone(),
        });
    }
    if f.task.merging
        && !auto
        && f.task.merge_approval != Some(TaskMergeApproval::Pending)
        && let Some(after) = &f.active_merge
    {
        return SendDecision::Refuse(Refusal::MergeQueued {
            after: after.clone(),
        });
    }
    // HE-105: a conversation has nothing to start on but a message.
    let conversation = f.task.kind == TaskKind::Task && is_conversation(f.task.task_type);
    if conversation
        && f.live.is_none()
        && f.task.session_id.is_none()
        && text.is_empty()
        && js::trim(f.task.queued_message.as_deref().unwrap_or("")).is_empty()
    {
        return SendDecision::Nothing;
    }
    if let Some(lead) = &f.held_by
        && f.live.is_none()
    {
        return SendDecision::HoldForLead { lead: lead.clone() };
    }
    if !auto && let Some(run) = &f.live {
        if text.is_empty() {
            return SendDecision::Nothing;
        }
        // A run being prepared takes input once it starts; a `/plan` only goes to one that can write the plan.
        let steerable = !is_compact(&text)
            && !(f.plan && !run.writes_documents)
            && run.kind != RunKind::Compact
            && (run.phase == RunPhase::Preparing || run.accepts_input);
        let queue = f.message.as_ref().is_some_and(|m| m.queue);
        let steer = steerable && (!queue || (run.phase == RunPhase::Running && run.between_turns));
        return if steer {
            SendDecision::Steer
        } else {
            SendDecision::Queue
        };
    }
    if !auto
        && !compact
        && kind == RunKind::Prompt
        && f.task.kind == TaskKind::Task
        && !f.task.merging
        && f.agents
        && !f.unmet.is_empty()
    {
        return SendDecision::WaitForDependencies {
            unmet: f.unmet.clone(),
        };
    }
    if !f.agents {
        return SendDecision::Refuse(Refusal::NoAgents);
    }
    if compact && f.task.session_id.is_none() {
        return SendDecision::Refuse(Refusal::NoConversation);
    }
    if f.live.is_some() {
        return SendDecision::Refuse(Refusal::AlreadyRunning);
    }
    // A message left queued on a thread that isn't running goes with this one, unless this one compacts first.
    let take = if f.message.is_none() {
        Take::Only
    } else if !auto && (!is_compact(&text) || queued.is_some()) {
        Take::Ahead
    } else {
        Take::No
    };
    SendDecision::Start {
        kind: if compact { RunKind::Compact } else { kind },
        take,
    }
}
