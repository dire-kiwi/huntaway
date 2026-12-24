//! `--demo`: a board to try things on, for one with no profiles yet.

use serde_json::{Value, json};

use crate::app::App;
use crate::contract::types::{DocumentLabel, Task, Todo};
use crate::docs::task_documents;
use crate::error::{Error, Res, defect};
use crate::platform::changes::Actor;
use crate::platform::time;
use crate::tasks::repo::{Edit, put};
use crate::{info, profiles, projects, tasks};

const README: &str = "# Demo\n\nA scratch folder for the demo project that this preview creates on its first start.\n";
const TASKS: [(&str, &str, &str); 7] = [
    ("Try dragging this card to another column", "Cards can be dragged between columns and reordered within one.", "todo"),
    ("Edit this task's title and description", "Open the card and change it. Everything here is scratch data.", "todo"),
    ("Something being worked on", "A task with an agent at work sits here.", "in_progress"),
    ("A task waiting on an answer", "The agent asked a question and the task needs attention.", "needs_attention"),
    ("Finished work to look over", "The agent is done and the change is ready for review.", "in_review"),
    ("Merged and closed", "", "done"),
    ("An idea for later", "Backlog items come first on the board, in a column that starts collapsed.", "backlog"),
];
const TODOS: [(&str, &str); 7] = [
    ("Read how the board stores tasks", "completed"),
    ("Add the new column and its migration", "completed"),
    ("Show it on the task's card", "in_progress"),
    ("Push it to clients as it changes", "pending"),
    ("Add it to the demo board", "pending"),
    ("Write the tests", "pending"),
    ("Open a pull request", "pending"),
];
/// Each task's label, title, description, and the document it has.
const DOCUMENTS: [(DocumentLabel, &str, &str, &str); 3] = [
    (
        DocumentLabel::Diagram,
        "How a task moves across the board",
        "Draw the columns a task goes through and what moves it between them.",
        include_str!("diagram.mmd"),
    ),
    (
        DocumentLabel::Plan,
        "Plan a dark mode for the demo site",
        "Plan how to add a dark mode that follows the system setting, with a toggle to override it.",
        include_str!("plan.html"),
    ),
    (DocumentLabel::Artifact, "A release notes card", "Make a small card announcing this release's three main changes.", include_str!("artifact.html")),
];

async fn add(app: &App, task: Value) -> Res<Task> {
    tasks::create(app, &serde_json::from_value(task)?, &Actor::Board).await
}
async fn change(app: &App, task: &Task, set: impl FnOnce(&mut Edit)) -> Res<()> {
    let edited = |t: &Task| {
        let mut edit = Edit::of(t);
        set(&mut edit);
        Some(edit)
    };
    tasks::change(app, &task.id, Actor::Board, edited).await.map(drop)
}

pub async fn seed(app: &App) -> Res<()> {
    let failed = |e: std::io::Error| -> Error { defect(format!("the demo's files: {e}")) };
    if !app.read(|t| profiles::all(t))?.is_empty() {
        return Ok(());
    }
    let Some(profile) = profiles::ensure(app, "Default", "~/.claude")? else { return Ok(()) };
    let repo = app.dir.file("demo");
    std::fs::create_dir_all(&repo).map_err(failed)?;
    std::fs::write(repo.join("README.md"), README).map_err(failed)?;
    let new = json!({"profile_id": profile.id, "name": "Demo", "repo_path": repo, "key": "DEMO", "base_branch": null, "use_worktrees": false});
    let project = projects::create(app, &serde_json::from_value(new)?).await?.id;
    for (title, description, status) in TASKS {
        let task = add(app, json!({"project_id": project, "title": title, "description": description, "status": status})).await?;
        if status == "in_progress" {
            let todos: Vec<Todo> = serde_json::from_value(TODOS.iter().map(|(text, status)| json!({"text": text, "status": status})).collect())?;
            change(app, &task, |edit| put!(edit.todos = todos)).await?;
        }
    }
    let old = "Tasks done for two days are archived: they leave the board for the list view's Archived section.";
    let old = add(app, json!({"project_id": project, "title": "Shipped last week", "description": old, "status": "done"})).await?;
    let week_ago = time::iso(time::now_ms() - 7 * 24 * 3_600_000);
    change(app, &old, |edit| put!(edit.done_at = Some(week_ago))).await?;
    for (label, title, description, document) in DOCUMENTS {
        let new = json!({"project_id": project, "title": title, "description": description, "status": "in_review", "labels": [label]});
        let task = add(app, new).await?;
        let folder = app.dir.documents(&task.id);
        std::fs::create_dir_all(&folder).map_err(failed)?;
        std::fs::write(folder.join(task_documents::file_name(label)), document).map_err(failed)?;
        task_documents::turn_ended(app, &task.id)?;
    }
    let scratch =
        "A scratch task isn't in a project: its agent works in its own folder, with no repository. Ask it anything, or have it look across the board.";
    add(app, json!({"profile_id": profile.id, "title": "Try a scratch task", "description": scratch})).await?;
    info!("demo", "seeded the demo project in {}", repo.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::row::Rows;
    use crate::testing::board;

    #[tokio::test]
    async fn an_empty_board_is_seeded_once() {
        let b = board().await;
        seed(&b).await.unwrap();
        let count = || b.read(|t| Ok((t.count("SELECT COUNT(*) FROM tasks", [])?, t.count("SELECT COUNT(*) FROM profiles", [])?))).unwrap();
        assert_eq!(count(), (0, 1), "it had a profile");
        b.tx(|t| t.run("DELETE FROM profiles", [])).unwrap();
        for _ in 0..2 {
            seed(&b).await.unwrap();
            assert_eq!(count(), (12, 1));
        }
        let all = b.read(|t| tasks::repo::all(t)).unwrap();
        let mut said: Vec<String> = all.iter().map(|t| format!("{}:{}", t.key, t.status)).collect();
        said.sort();
        let want = "DEMO-10:in_review DEMO-11:in_review DEMO-1:todo DEMO-2:todo DEMO-3:in_progress DEMO-4:needs_attention DEMO-5:in_review DEMO-6:done DEMO-7:backlog DEMO-8:done DEMO-9:in_review S-1:todo";
        assert_eq!(said.join(" "), want);
        assert!(all.iter().any(|t| t.todos.len() == 7));
        let plan = all.iter().find(|t| t.title.starts_with("Plan a dark")).unwrap();
        let document = task_documents::get(&b, &plan.id, None, None).unwrap();
        assert!(plan.document_at.is_some() && document.version == Some(1) && document.content.unwrap().contains("<ia-question"));
    }
}
