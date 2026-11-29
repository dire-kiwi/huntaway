//! The merge gate (apps/server/src/merge/MergeGate.ts; inventory 04, 2.15): merges that wait for the user's approval,
//! for profiles and projects that ask for it (`merge_approval`). A task moved to Ready for merge first has its agent
//! summarise what it would merge, without merging, outside the merge queue (`Merges`). When that run ends, the board
//! asks the user to approve or deny the merge with a card in the thread: a question request with `merge_approval` in its
//! metadata, answered through `threads.answerQuestion` (`Questions` hands its answer here, as a `MergeDecider`).
//! Approved, the task rejoins the merge queue and its agent is asked to merge when its turn comes; denied, it goes back
//! to In review. Until then the gh tools' merges are refused (`huntaway_git::github::merge_gate::blocked`).

use std::sync::Arc;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::{Areas, Fail};
use huntaway_git::TaskBase;
use huntaway_platform::changes::Actor;
use huntaway_prompts::texts::merge::{merge_summary_request, merge_what};
use huntaway_protocol::contracts::{ConflictReason, Status, Task, TaskMergeApproval};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::{
    NoticeLevel, Question, QuestionOption, QuestionRequest, RequestResolution,
    RequestResolutionOutcome, ThreadMetadata, ThreadRequest,
};
use huntaway_runs::output::BoxFuture;
use huntaway_runs::permissions::questions::{APPROVE, DENY, MergeDecider, QUESTION_ID, Settled};
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::{profile, project, task as task_rows};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::json;

use crate::writes::{FlowError, R};

/// The card's question.
pub const APPROVAL_QUESTION: &str =
    "Merge this task? Its agent summarized what will be merged above.";

/// The card's `call_id`: one card per run end that asks, settled `replaced` by the next.
const CARD_CALL: &str = "merge-approval";

pub struct MergeGate {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub base: Arc<TaskBase>,
    pub threads: Arc<Threads>,
    pub readers: Arc<ThreadReaders>,
}

impl MergeGate {
    /// Whether `task`'s merges wait for the user's approval: its project's setting, or else its profile's.
    pub fn required(&self, task: &Task) -> R<bool> {
        if let Some(p) = &task.project_id
            && let Some(own) = self
                .areas
                .db
                .read(|c| project::get(c, p))?
                .and_then(|p| p.merge_approval)
        {
            return Ok(own);
        }
        Ok(self
            .areas
            .db
            .read(|c| profile::get(c, &task.profile_id))?
            .is_some_and(|p| p.merge_approval))
    }

    /// Ask `task`'s agent to summarise what its merge would bring in, without merging.
    pub async fn request_summary(&self, task: &Task) -> R<Task> {
        let (row, project) = self.areas.db.read(|c| -> huntaway_store::Result<_> {
            let row = task_rows::get(c, &task.id)?;
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?,
                None => None,
            };
            Ok((row, project))
        })?;
        let into = row
            .as_ref()
            .and_then(|r| self.base.task_base(r, project.as_ref()));
        let text = merge_summary_request(&merge_what(task.branch.as_deref(), into.as_deref()));
        Ok(self.runs.send(&task.id, Outgoing::board(text)).await?)
    }

    /// Settle `task`'s approval cards still open, as `how`: the merge they asked about was left, or a new card replaces
    /// them.
    pub fn settle(&self, task: &str, how: Settled) {
        let Ok(open) = self.readers.open_questions(task) else {
            return;
        };
        for q in open {
            let is_card = q
                .request
                .metadata
                .as_ref()
                .and_then(|m| m.get("merge_approval"))
                == Some(&json!(true));
            if !is_card {
                continue;
            }
            // Unless it's been answered since.
            let _ = self.threads.resolve_request(
                task,
                &q.request.id,
                RequestResolution {
                    outcome: RequestResolutionOutcome::Cancel,
                    always: None,
                    message: Some(how.message().to_owned()),
                    permission_mode: None,
                    answers: None,
                },
            );
        }
    }

    /// The summary run ended: ask the user to approve the merge, with a card in the thread (replacing any still open).
    pub fn ask(&self, task: &str) {
        self.settle(task, Settled::Replaced);
        let options = vec![
            QuestionOption {
                label: APPROVE.into(),
                description: Some(
                    "Its agent merges it, once no other task in the project is merging".into(),
                ),
            },
            QuestionOption {
                label: DENY.into(),
                description: Some("It isn't merged, and goes back to In review".into()),
            },
        ];
        let mut metadata = ThreadMetadata::new();
        metadata.insert("question".into(), json!(APPROVAL_QUESTION));
        metadata.insert("options".into(), json!(options));
        metadata.insert("multi_select".into(), json!(false));
        metadata.insert("allow_other".into(), json!(false));
        metadata.insert("merge_approval".into(), json!(true));
        metadata.insert("call_id".into(), json!(CARD_CALL));
        let request = ThreadRequest::Question(QuestionRequest {
            id: String::new(),
            tool_call_id: None,
            parent_id: None,
            resolution: None,
            created_at: None,
            metadata: Some(metadata),
            r#type: Default::default(),
            questions: vec![Question {
                id: QUESTION_ID.into(),
                question: APPROVAL_QUESTION.into(),
                header: None,
                options: Some(options),
                multi_select: Some(false),
                allow_other: Some(false),
                secret: None,
            }],
        });
        // A task gone meanwhile is left be.
        let _ = self.threads.open_request(task, request);
    }

    /// The user's answer: approved, the task rejoins the merge queue (`merge_approval` approved, Ready for merge);
    /// denied, it goes back to In review out of the merge. Refused unless it's still pending and merging, and its agent
    /// isn't running.
    pub async fn decide(&self, id: &str, approve: bool) -> Result<Task, Fail> {
        let mut refused: Option<RpcError> = None;
        let after = self
            .areas
            .tasks_change(
                id,
                |t| {
                    if t.merge_approval != Some(TaskMergeApproval::Pending) || !t.merging {
                        refused = Some(RpcError::Conflict {
                            reason: ConflictReason::NotPending,
                            detail: "the task isn't waiting for its merge to be approved any more"
                                .into(),
                        });
                        return None;
                    }
                    if t.running {
                        refused = Some(RpcError::Conflict {
                            reason: ConflictReason::AgentRunning,
                            detail: "its agent is still running; approve the merge once it's done"
                                .into(),
                        });
                        return None;
                    }
                    Some(if approve {
                        TaskColumns {
                            merge_approval: Some(Some(TaskMergeApproval::Approved)),
                            status: Some(Status::ReadyForMerge),
                            attention_reason: Some(None),
                            ..Default::default()
                        }
                    } else {
                        TaskColumns {
                            merging: Some(false),
                            status: Some(Status::InReview),
                            attention_reason: Some(None),
                            ..Default::default()
                        }
                    })
                },
                &Actor::User,
            )
            .await?;
        if let Some(e) = refused {
            return Err(Fail::Error(e));
        }
        let text = if approve {
            "Merge approved: it merges once no other task in the project is merging"
        } else {
            "Merge denied: back in review"
        };
        let _ = self.threads.notice(id, NoticeLevel::Info, text, None);
        Ok(after)
    }
}

/// The gate decides merges from their approval cards (`MergeGate.registered`: `Questions.onMergeApproval`).
pub struct GateDecider(pub Arc<MergeGate>);

impl MergeDecider for GateDecider {
    fn decide<'a>(&'a self, task: &'a str, approve: bool) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(self.0.decide(task, approve))
    }
}

impl From<FlowError> for Fail {
    fn from(e: FlowError) -> Fail {
        match e {
            FlowError::Board(f) => f,
            other => match other.to_rpc() {
                Ok(rpc) => Fail::Error(rpc),
                Err(d) => Fail::Defect(d),
            },
        }
    }
}
