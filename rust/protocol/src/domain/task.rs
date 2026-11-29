//! The task (packages/contracts/src/task.ts): the types are generated; what the board works out of them is here.

pub use crate::contracts::task::*;
pub use crate::contracts::{TaskKind, TaskType};

/// The letter before a task's number when it is in no project: `keyLetter(threadKindOf(task), null)` in contracts'
/// threadKind.ts. `G` a group task, `S` a scratch task, the pens threads and a learning thread, `A` the assistant and
/// its routines, `T` anything else.
pub fn key_letter(
    kind: TaskKind,
    task_type: Option<TaskType>,
    work_dir: Option<&str>,
    project_id: Option<&str>,
    group_name: Option<&str>,
) -> &'static str {
    if kind == TaskKind::Review {
        return "T";
    }
    match task_type {
        Some(TaskType::Assistant | TaskType::Routine) => return "A",
        Some(TaskType::Pens | TaskType::Pen | TaskType::Learning | TaskType::Scratch) => return "S",
        Some(TaskType::Stack) => return "T",
        Some(TaskType::Summary | TaskType::Workflow) | None => {}
    }
    if work_dir.is_some() {
        return "T";
    }
    match (project_id, group_name) {
        (None, None) => "S",
        (None, Some(_)) => "G",
        (Some(_), _) => "T",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TasksList;

    #[test]
    fn filter_decodes_as_the_contract_has_it() {
        let f: TasksList =
            serde_json::from_str(r#"{"filter":{"_tag":"ByProject","project_id":"p"}}"#).unwrap();
        assert_eq!(
            f.filter,
            TaskFilter::ByProject {
                project_id: "p".into(),
                kind: None
            }
        );
        assert!(serde_json::from_str::<TasksList>(r#"{"filter":{"project_id":"p"}}"#).is_err());
    }

    #[test]
    fn key_letters() {
        assert_eq!(
            key_letter(TaskKind::Task, Some(TaskType::Scratch), None, None, None),
            "S"
        );
        assert_eq!(key_letter(TaskKind::Task, None, None, None, Some("g")), "G");
        assert_eq!(
            key_letter(TaskKind::Task, Some(TaskType::Routine), None, None, None),
            "A"
        );
        assert_eq!(
            key_letter(TaskKind::Review, Some(TaskType::Scratch), None, None, None),
            "T"
        );
        assert_eq!(key_letter(TaskKind::Task, None, Some("d"), None, None), "T");
    }
}
