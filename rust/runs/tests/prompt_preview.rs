//! `Prompts::preview`, `projects.systemPrompt`'s: the cases of apps/server/src/rpc/projects.test.ts ("projects.systemPrompt
//! previews a new thread with the options given") and of Prompts.preview's (its permission mode follows the project's,
//! then the host's, HA-50). The bytes against the TypeScript host are tests/parity/wire-cases.json's.

mod common;

use common::board::Board;
use huntaway_agents::prompts::Prompts;
use huntaway_protocol::contracts::{Agent, PermissionMode, SystemPromptOptions};
use serde_json::json;

fn options(v: serde_json::Value) -> SystemPromptOptions {
    serde_json::from_value(v).expect("options")
}

#[tokio::test]
async fn a_new_thread_is_previewed_with_the_options_given_and_the_mode_it_inherits() {
    let b = Board::new(true);
    let id = b.project(false);
    let prompts = Prompts::new(b.db.clone(), b.tmp.path(), b.tmp.path(), None);
    let project = b.areas.projects_get(&id).expect("the project");

    let preview = prompts
        .preview(&project, &options(json!({})), None)
        .await
        .expect("a preview");
    assert_eq!(
        (preview.runtime, preview.permission_mode),
        (Agent::Claude, PermissionMode::Default)
    );
    assert!(
        preview
            .text
            .starts_with("You are an agent working on task OLD-1 (\"Task title\")"),
        "{}",
        preview.text
    );

    let codex = prompts
        .preview(
            &project,
            &options(json!({"runtime": "codex", "permission_mode": "plan", "worktree": false})),
            None,
        )
        .await
        .expect("a preview");
    assert_eq!(
        (codex.runtime, codex.permission_mode),
        (Agent::Codex, PermissionMode::Plan)
    );
    assert!(
        codex.text.contains("You are in plan mode") && !codex.text.contains("worktree at"),
        "{}",
        codex.text
    );

    // Left to the project, a thread takes the host's default mode (HA-50).
    b.sql(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('default_permission_mode', 'plan')",
    );
    let inherited = prompts
        .preview(&project, &options(json!({})), None)
        .await
        .expect("a preview");
    assert_eq!(inherited.permission_mode, PermissionMode::Plan);
}
