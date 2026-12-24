//! What a thread is, from its fields (`packages/contracts/src/threadKind.ts`).

use crate::contract::types::{Status, Task, TaskKind, TaskType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thread {
    Code,
    Document,
    Scratch,
    Group,
    Assistant,
    Routine,
    PensRoot,
    Pen,
    Stack,
    Learning,
    Review,
    Summary,
    WorkflowStep,
}

pub fn of(t: &Task) -> Thread {
    if t.kind == TaskKind::Review {
        return match t.task_type {
            Some(TaskType::Summary) => Thread::Summary,
            Some(TaskType::Workflow) => Thread::WorkflowStep,
            _ => Thread::Review,
        };
    }
    match t.task_type {
        Some(TaskType::Assistant) => return Thread::Assistant,
        Some(TaskType::Routine) => return Thread::Routine,
        Some(TaskType::Pens) => return Thread::PensRoot,
        Some(TaskType::Pen) => return Thread::Pen,
        Some(TaskType::Stack) => return Thread::Stack,
        Some(TaskType::Learning) if t.learning_subject_id.is_some() => return Thread::Learning,
        Some(TaskType::Learning | TaskType::Scratch) => return Thread::Scratch,
        Some(TaskType::Summary | TaskType::Workflow) | None => {}
    }
    match (&t.work_dir, &t.project_id, &t.group_name) {
        (Some(_), ..) => Thread::Document,
        (None, Some(_), _) => Thread::Code,
        (None, None, Some(_)) => Thread::Group,
        (None, None, None) => Thread::Scratch,
    }
}

impl Thread {
    pub fn on_board(self) -> bool {
        matches!(self, Self::Code | Self::Document | Self::Scratch | Self::Group)
    }
    /// Whether it lasts as long as what it is for, so that it is never done.
    pub fn lasts(self) -> bool {
        matches!(self, Self::Assistant | Self::PensRoot | Self::Pen | Self::Stack | Self::Learning)
    }
    pub fn takes_status(self) -> bool {
        !matches!(self, Self::Review | Self::Summary | Self::WorkflowStep)
    }
    pub fn can_move_to(self, status: Status) -> bool {
        self.takes_status() && (!self.lasts() || matches!(status, Status::Todo | Status::InProgress | Status::NeedsAttention))
    }
    /// Whether it works in a folder of its own rather than in a repository.
    pub fn own_folder(self) -> bool {
        self.lasts() || matches!(self, Self::Scratch | Self::Routine | Self::Document)
    }
    pub fn can_be_in_pen(self) -> bool {
        self.on_board()
    }
}

pub fn is_scratch(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Scratch)
}
pub fn is_assistants(t: &Task) -> bool {
    t.kind == TaskKind::Task && matches!(t.task_type, Some(TaskType::Assistant | TaskType::Routine))
}
pub fn documents_only(t: &Task) -> bool {
    t.kind == TaskKind::Task && !is_scratch(t) && !is_assistants(t) && t.work_dir.is_some()
}
pub fn has_own_branch(t: &Task) -> bool {
    !is_scratch(t) && !documents_only(t) && (t.use_worktree || t.branch.is_some())
}
