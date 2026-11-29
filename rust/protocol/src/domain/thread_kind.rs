//! What kind of thread a task row is (packages/contracts/src/threadKind.ts; docs/plan/03-domain.md, What kind of
//! thread a task row is): one function, [`thread_kind_of`], and the questions asked of a kind as tables over its tag.

use crate::contracts::{DocumentLabel, Status, Task, TaskKind, TaskType};

/// What kind of thread a task row is. TypeScript's `ThreadKind` is a plain tagged type, not a schema, so it is written
/// here rather than generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadKind {
    /// An ordinary task in a project.
    Code { project_id: String, worktree: bool },
    /// A task that makes only documents, in its own folder (the old plan, artifact and diagram tasks).
    Document {
        project_id: Option<String>,
        labels: Vec<DocumentLabel>,
    },
    /// Works in its own folder; in a project, it reads the project's repository.
    Scratch { project_id: Option<String> },
    /// In no project: plans the work of a group's projects.
    Group { group: String },
    /// The profile's one assistant.
    Assistant,
    /// A routine's run of the assistant.
    Routine { assistant: String },
    /// The profile's one thread that arranges its pens.
    PensRoot,
    /// A pen's own thread. `pen` is the thread's `pen_id`: `None` on a row the old board wrote, which linked them the
    /// other way.
    Pen { pen: Option<String> },
    /// HE-105: a stack's own thread, in its project, under the stack's bottom task (`of`), which looks after the stack.
    Stack { of: String },
    /// HE-127: a learning subject's own thread, where the user is taught and quizzed on the subject. It works in its own
    /// folder. In the subject's project, it reads the project's repository without changing it; a subject of no
    /// project (HE-135) has its thread in none.
    Learning {
        project_id: Option<String>,
        subject: String,
    },
    /// A reviewer's thread under a task (kind `review`).
    Review { of: String },
    /// A summarizer's thread under a task (kind `review`).
    Summary { of: String },
    /// A workflow's agent step under a task (kind `review`).
    WorkflowStep { of: String },
}

/// The fields [`thread_kind_of`] reads (TypeScript's `ThreadKindFields`, a `Pick<Task, …>`), so the server can ask of
/// a row before it is a whole [`Task`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadKindFields<'a> {
    pub id: &'a str,
    pub kind: TaskKind,
    pub task_type: Option<TaskType>,
    pub project_id: Option<&'a str>,
    pub parent_id: Option<&'a str>,
    pub group_name: Option<&'a str>,
    pub pen_id: Option<&'a str>,
    pub labels: &'a [DocumentLabel],
    pub work_dir: Option<&'a str>,
    pub use_worktree: bool,
    /// Absent and `null` alike: a task of no learning subject.
    pub learning_subject_id: Option<&'a str>,
}

impl<'a> From<&'a Task> for ThreadKindFields<'a> {
    fn from(t: &'a Task) -> Self {
        ThreadKindFields {
            id: &t.id,
            kind: t.kind,
            task_type: t.task_type,
            project_id: t.project_id.as_deref(),
            parent_id: t.parent_id.as_deref(),
            group_name: t.group_name.as_deref(),
            pen_id: t.pen_id.as_deref(),
            labels: &t.labels,
            work_dir: t.work_dir.as_deref(),
            use_worktree: t.use_worktree,
            learning_subject_id: t.learning_subject_id.as_ref().and_then(|s| s.as_deref()),
        }
    }
}

/// What kind of thread `task` is, in the old code's order of precedence: a thread under a task by its `task_type`;
/// then a task's own `task_type`; then one with a `work_dir` of its own (documents only); then a group task (in no
/// project); then a code task. A task in no project with none of these (none is made so) is taken as a scratch task, as
/// it has no repository to work in.
pub fn thread_kind_of(task: &ThreadKindFields<'_>) -> ThreadKind {
    // A thread under a task always has one (the column cascades from it); the task's own id is only a fallback.
    let parent = task.parent_id.unwrap_or(task.id).to_owned();
    let project_id = task.project_id.map(str::to_owned);
    if task.kind == TaskKind::Review {
        return match task.task_type {
            Some(TaskType::Summary) => ThreadKind::Summary { of: parent },
            Some(TaskType::Workflow) => ThreadKind::WorkflowStep { of: parent },
            _ => ThreadKind::Review { of: parent },
        };
    }
    match task.task_type {
        Some(TaskType::Assistant) => return ThreadKind::Assistant,
        Some(TaskType::Routine) => return ThreadKind::Routine { assistant: parent },
        Some(TaskType::Pens) => return ThreadKind::PensRoot,
        Some(TaskType::Pen) => {
            return ThreadKind::Pen {
                pen: task.pen_id.map(str::to_owned),
            };
        }
        Some(TaskType::Stack) => return ThreadKind::Stack { of: parent },
        // Always made for a subject, in its project if it has one; a row without one (its subject removed some other
        // way) works as a scratch task would.
        Some(TaskType::Learning) => {
            return match task.learning_subject_id {
                Some(subject) => ThreadKind::Learning {
                    project_id,
                    subject: subject.to_owned(),
                },
                None => ThreadKind::Scratch { project_id },
            };
        }
        Some(TaskType::Scratch) => return ThreadKind::Scratch { project_id },
        Some(TaskType::Summary | TaskType::Workflow) | None => {}
    }
    if task.work_dir.is_some() {
        return ThreadKind::Document {
            project_id,
            labels: task.labels.to_vec(),
        };
    }
    match project_id {
        None => match task.group_name {
            None => ThreadKind::Scratch { project_id: None },
            Some(group) => ThreadKind::Group {
                group: group.to_owned(),
            },
        },
        Some(project_id) => ThreadKind::Code {
            project_id,
            worktree: task.use_worktree,
        },
    }
}

/// Every status.
const ANY_STATUS: &[Status] = &Status::ALL;
/// Lasting threads (the assistant, the pens thread, a pen's thread, a stack's thread, a learning subject's thread) are
/// never reviewed, merged, done or parked.
const LASTING_STATUSES: &[Status] = &[Status::Todo, Status::InProgress, Status::NeedsAttention];
const NO_STATUS: &[Status] = &[];

/// The questions asked of a kind, one row per tag (TypeScript's `facts`).
struct KindFacts {
    /// Shown on a board, in its project's columns or the profile's projectless ones. The rest are reached from their
    /// owner.
    on_board: bool,
    /// The statuses it may be moved to. A thread under a task has a status column, but the board never sets it.
    statuses: &'static [Status],
    /// The letter before its number in a task in no project.
    letter: &'static str,
}

fn facts(kind: &ThreadKind) -> KindFacts {
    let (on_board, statuses, letter) = match kind {
        ThreadKind::Code { .. } => (true, ANY_STATUS, "T"),
        ThreadKind::Document { .. } => (true, ANY_STATUS, "T"),
        ThreadKind::Scratch { .. } => (true, ANY_STATUS, "S"),
        ThreadKind::Group { .. } => (true, ANY_STATUS, "G"),
        ThreadKind::Assistant => (false, LASTING_STATUSES, "A"),
        ThreadKind::Routine { .. } => (false, ANY_STATUS, "A"),
        ThreadKind::PensRoot => (false, LASTING_STATUSES, "S"),
        ThreadKind::Pen { .. } => (false, LASTING_STATUSES, "S"),
        ThreadKind::Stack { .. } => (false, LASTING_STATUSES, "T"),
        // HE-135: one in no project is numbered with its profile's scratch tasks.
        ThreadKind::Learning { .. } => (false, LASTING_STATUSES, "S"),
        ThreadKind::Review { .. } => (false, NO_STATUS, "T"),
        ThreadKind::Summary { .. } => (false, NO_STATUS, "T"),
        ThreadKind::WorkflowStep { .. } => (false, NO_STATUS, "T"),
    };
    KindFacts {
        on_board,
        statuses,
        letter,
    }
}

/// Shown on a board, in its project's columns or the profile's projectless ones. The rest are reached from their
/// owner.
pub fn is_on_board(kind: &ThreadKind) -> bool {
    facts(kind).on_board
}

/// Moves between columns at all.
pub fn takes_status(kind: &ThreadKind) -> bool {
    !facts(kind).statuses.is_empty()
}

/// Whether a thread of this kind may be moved to `status`.
pub fn can_move_to(kind: &ThreadKind, status: Status) -> bool {
    facts(kind).statuses.contains(&status)
}

/// What goes before a task's number in its key: its project's key (`project_key`, `None` for a task in no project),
/// else `G` for a group task, `S` for a scratch task, the pens threads and a learning thread, `A` for the assistant and
/// its routines, `T` for anything else. `G`, `S` and `A` are reserved, so no project has them.
pub fn key_letter<'a>(kind: &ThreadKind, project_key: Option<&'a str>) -> &'a str {
    project_key.unwrap_or(facts(kind).letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK: &str = "t-1";
    const PARENT: &str = "t-parent";
    const PROJECT: &str = "p-1";
    const PEN: &str = "pen-1";
    const SUBJECT: &str = "subject-1";

    /// An ordinary code task in a project with a worktree; each case changes what makes it something else.
    fn row() -> ThreadKindFields<'static> {
        ThreadKindFields {
            id: TASK,
            kind: TaskKind::Task,
            task_type: None,
            project_id: Some(PROJECT),
            parent_id: None,
            group_name: None,
            pen_id: None,
            labels: &[],
            work_dir: None,
            use_worktree: true,
            learning_subject_id: None,
        }
    }

    struct Case {
        name: &'static str,
        fields: ThreadKindFields<'static>,
        kind: ThreadKind,
        on_board: bool,
        status: bool,
        /// Its key's letter, given its project's key ("HE") when it has a project.
        key: &'static str,
    }

    fn code(worktree: bool) -> ThreadKind {
        ThreadKind::Code {
            project_id: PROJECT.into(),
            worktree,
        }
    }

    fn cases() -> Vec<Case> {
        let r = row();
        vec![
            Case {
                name: "a code task",
                fields: r,
                kind: code(true),
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a code task without a worktree, with labels (it writes a plan besides its code)",
                fields: ThreadKindFields {
                    use_worktree: false,
                    labels: &[DocumentLabel::Plan],
                    ..r
                },
                kind: code(false),
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a task that makes only documents (the old plan, artifact and diagram tasks)",
                fields: ThreadKindFields {
                    labels: &[DocumentLabel::Artifact],
                    work_dir: Some("documents/t-1"),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Document {
                    project_id: Some(PROJECT.into()),
                    labels: vec![DocumentLabel::Artifact],
                },
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a documents task in no project",
                fields: ThreadKindFields {
                    project_id: None,
                    labels: &[DocumentLabel::Diagram],
                    work_dir: Some("documents/t-1"),
                    ..r
                },
                kind: ThreadKind::Document {
                    project_id: None,
                    labels: vec![DocumentLabel::Diagram],
                },
                on_board: true,
                status: true,
                key: "T",
            },
            Case {
                name: "a scratch task",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Scratch),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Scratch { project_id: None },
                on_board: true,
                status: true,
                key: "S",
            },
            Case {
                name: "a scratch task in a project, made from a scratch chat (its work_dir is the chat's folder)",
                fields: ThreadKindFields {
                    task_type: Some(TaskType::Scratch),
                    work_dir: Some("/home/me/chat"),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Scratch {
                    project_id: Some(PROJECT.into()),
                },
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a group task",
                fields: ThreadKindFields {
                    project_id: None,
                    group_name: Some("Web"),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Group {
                    group: "Web".into(),
                },
                on_board: true,
                status: true,
                key: "G",
            },
            Case {
                name: "a task in a project keeps its project over a group name",
                fields: ThreadKindFields {
                    group_name: Some("Web"),
                    ..r
                },
                kind: code(true),
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a task in no project with nothing else (none is made so) is a scratch task",
                fields: ThreadKindFields {
                    project_id: None,
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Scratch { project_id: None },
                on_board: true,
                status: true,
                key: "S",
            },
            Case {
                name: "the assistant",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Assistant),
                    work_dir: Some("assistant/t-1"),
                    ..r
                },
                kind: ThreadKind::Assistant,
                on_board: false,
                status: true,
                key: "A",
            },
            Case {
                name: "a routine's run of the assistant",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Routine),
                    parent_id: Some(PARENT),
                    work_dir: Some("assistant/t-parent"),
                    ..r
                },
                kind: ThreadKind::Routine {
                    assistant: PARENT.into(),
                },
                on_board: false,
                status: true,
                key: "A",
            },
            Case {
                name: "the pens thread",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Pens),
                    ..r
                },
                kind: ThreadKind::PensRoot,
                on_board: false,
                status: true,
                key: "S",
            },
            Case {
                name: "a pen's thread",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Pen),
                    pen_id: Some(PEN),
                    work_dir: Some("pens/pen-1"),
                    ..r
                },
                kind: ThreadKind::Pen {
                    pen: Some(PEN.into()),
                },
                on_board: false,
                status: true,
                key: "S",
            },
            Case {
                name: "a pen's thread the old board wrote, which does not name its pen",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Pen),
                    ..r
                },
                kind: ThreadKind::Pen { pen: None },
                on_board: false,
                status: true,
                key: "S",
            },
            Case {
                name: "a stack's own thread, in its project under its bottom task (HE-105)",
                fields: ThreadKindFields {
                    task_type: Some(TaskType::Stack),
                    parent_id: Some(PARENT),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Stack { of: PARENT.into() },
                on_board: false,
                status: true,
                key: "HE",
            },
            Case {
                name: "a learning subject's thread, in its project (HE-127)",
                fields: ThreadKindFields {
                    task_type: Some(TaskType::Learning),
                    learning_subject_id: Some(SUBJECT),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Learning {
                    project_id: Some(PROJECT.into()),
                    subject: SUBJECT.into(),
                },
                on_board: false,
                status: true,
                key: "HE",
            },
            Case {
                name: "the thread of a learning subject of no project, in none, keyed with the scratch tasks (HE-135)",
                fields: ThreadKindFields {
                    project_id: None,
                    task_type: Some(TaskType::Learning),
                    learning_subject_id: Some(SUBJECT),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Learning {
                    project_id: None,
                    subject: SUBJECT.into(),
                },
                on_board: false,
                status: true,
                key: "S",
            },
            Case {
                name: "a learning thread without its subject (none is made so) works as a scratch task",
                fields: ThreadKindFields {
                    task_type: Some(TaskType::Learning),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Scratch {
                    project_id: Some(PROJECT.into()),
                },
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a task in a pen is still a code task",
                fields: ThreadKindFields {
                    pen_id: Some(PEN),
                    ..r
                },
                kind: code(true),
                on_board: true,
                status: true,
                key: "HE",
            },
            Case {
                name: "a review thread",
                fields: ThreadKindFields {
                    kind: TaskKind::Review,
                    parent_id: Some(PARENT),
                    use_worktree: false,
                    ..r
                },
                kind: ThreadKind::Review { of: PARENT.into() },
                on_board: false,
                status: false,
                key: "HE",
            },
            Case {
                name: "a summary thread",
                fields: ThreadKindFields {
                    kind: TaskKind::Review,
                    task_type: Some(TaskType::Summary),
                    parent_id: Some(PARENT),
                    ..r
                },
                kind: ThreadKind::Summary { of: PARENT.into() },
                on_board: false,
                status: false,
                key: "HE",
            },
            Case {
                name: "a workflow's agent step",
                fields: ThreadKindFields {
                    kind: TaskKind::Review,
                    task_type: Some(TaskType::Workflow),
                    parent_id: Some(PARENT),
                    ..r
                },
                kind: ThreadKind::WorkflowStep { of: PARENT.into() },
                on_board: false,
                status: false,
                key: "HE",
            },
            Case {
                name: "a review thread's task_type of a task's sort is ignored",
                fields: ThreadKindFields {
                    kind: TaskKind::Review,
                    task_type: Some(TaskType::Scratch),
                    parent_id: Some(PARENT),
                    ..r
                },
                kind: ThreadKind::Review { of: PARENT.into() },
                on_board: false,
                status: false,
                key: "HE",
            },
            Case {
                name: "a task's task_type of a review thread's sort is ignored",
                fields: ThreadKindFields {
                    task_type: Some(TaskType::Summary),
                    ..r
                },
                kind: code(true),
                on_board: true,
                status: true,
                key: "HE",
            },
        ]
    }

    #[test]
    fn thread_kind_of_each_row() {
        for c in cases() {
            let kind = thread_kind_of(&c.fields);
            assert_eq!(kind, c.kind, "{}", c.name);
            assert_eq!(is_on_board(&kind), c.on_board, "{}", c.name);
            assert_eq!(takes_status(&kind), c.status, "{}", c.name);
            let project_key = c.fields.project_id.map(|_| "HE");
            assert_eq!(key_letter(&kind, project_key), c.key, "{}", c.name);
        }
    }

    #[test]
    fn lasting_threads_are_never_reviewed_merged_done_or_parked() {
        let blocked = [
            Status::InReview,
            Status::ReadyForMerge,
            Status::Done,
            Status::Backlog,
        ];
        for task_type in [TaskType::Assistant, TaskType::Pens, TaskType::Pen] {
            let kind = thread_kind_of(&ThreadKindFields {
                project_id: None,
                task_type: Some(task_type),
                ..row()
            });
            for status in blocked {
                assert!(!can_move_to(&kind, status), "{task_type} to {status}");
            }
            assert!(can_move_to(&kind, Status::NeedsAttention));
        }
        // HE-127: a learning subject's thread, in a project, too.
        let learning = thread_kind_of(&ThreadKindFields {
            task_type: Some(TaskType::Learning),
            learning_subject_id: Some(SUBJECT),
            use_worktree: false,
            ..row()
        });
        for status in blocked {
            assert!(!can_move_to(&learning, status));
        }
        assert!(can_move_to(&learning, Status::InProgress));
        // HE-135: and one in no project.
        let alone = thread_kind_of(&ThreadKindFields {
            project_id: None,
            task_type: Some(TaskType::Learning),
            learning_subject_id: Some(SUBJECT),
            use_worktree: false,
            ..row()
        });
        for status in blocked {
            assert!(!can_move_to(&alone, status));
        }
        assert!(can_move_to(&alone, Status::NeedsAttention));
        assert!(can_move_to(&thread_kind_of(&row()), Status::ReadyForMerge));
        let review = thread_kind_of(&ThreadKindFields {
            kind: TaskKind::Review,
            parent_id: Some(PARENT),
            ..row()
        });
        assert!(!can_move_to(&review, Status::Todo));
    }

    /// `domain::task::key_letter`, which the server keys tasks with, gives what `keyLetter(threadKindOf(task), null)`
    /// does, for every row it can be asked of.
    #[test]
    fn agrees_with_the_servers_key_letter() {
        let types = std::iter::once(None).chain(TaskType::ALL.into_iter().map(Some));
        for kind in TaskKind::ALL {
            for task_type in types.clone() {
                for work_dir in [None, Some("d")] {
                    for project_id in [None, Some(PROJECT)] {
                        for group_name in [None, Some("Web")] {
                            for subject in [None, Some(SUBJECT)] {
                                let fields = ThreadKindFields {
                                    kind,
                                    task_type,
                                    work_dir,
                                    project_id,
                                    group_name,
                                    learning_subject_id: subject,
                                    ..row()
                                };
                                assert_eq!(
                                    key_letter(&thread_kind_of(&fields), None),
                                    crate::domain::task::key_letter(
                                        kind, task_type, work_dir, project_id, group_name
                                    ),
                                    "{fields:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
