//! The permission modes between tasks and the thread protocol (packages/contracts/src/thread/Thread.ts's
//! `toThreadPermissionMode` and `fromThreadPermissionMode`), and a Claude model's name as people say it
//! (packages/contracts/src/task.ts's `modelName`). Its tests also hold the cases of packages/contracts/test/task.test.ts
//! and outputStyle.test.ts, which decode the generated types.

use crate::contracts::{PermissionMode, ThreadPermissionMode};

/// A task's permission mode (Claude Code's `acceptEdits`) as the thread protocol names it (`accept_edits`).
pub fn to_thread_permission_mode(mode: PermissionMode) -> ThreadPermissionMode {
    match mode {
        PermissionMode::Default => ThreadPermissionMode::Default,
        PermissionMode::AcceptEdits => ThreadPermissionMode::AcceptEdits,
        PermissionMode::Auto => ThreadPermissionMode::Auto,
        PermissionMode::Plan => ThreadPermissionMode::Plan,
        PermissionMode::DontAsk => ThreadPermissionMode::DontAsk,
        PermissionMode::BypassPermissions => ThreadPermissionMode::Bypass,
    }
}

/// A thread protocol's permission mode (`accept_edits`) as tasks and Claude Code name it (`acceptEdits`).
pub fn from_thread_permission_mode(mode: ThreadPermissionMode) -> PermissionMode {
    match mode {
        ThreadPermissionMode::Default => PermissionMode::Default,
        ThreadPermissionMode::AcceptEdits => PermissionMode::AcceptEdits,
        ThreadPermissionMode::Auto => PermissionMode::Auto,
        ThreadPermissionMode::Plan => PermissionMode::Plan,
        ThreadPermissionMode::DontAsk => PermissionMode::DontAsk,
        ThreadPermissionMode::Bypass => PermissionMode::BypassPermissions,
    }
}

/// A Claude model's name as people say it: `claude-opus-4-8` is `Opus 4.8`, `claude-sonnet-4-5-20250929` `Sonnet 4.5`;
/// any other as it is. (JavaScript's `/^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/`.)
pub fn model_name(id: &str) -> String {
    parse_model(id).map_or_else(
        || id.to_owned(),
        |(family, major, minor)| {
            let mut out = family[..1].to_ascii_uppercase();
            out.push_str(&family[1..]);
            out.push(' ');
            out.push_str(major);
            if let Some(minor) = minor {
                out.push('.');
                out.push_str(minor);
            }
            out
        },
    )
}

/// `claude-<family>-<major>[-<minor>][-<date>]`'s family, major and minor.
fn parse_model(id: &str) -> Option<(&str, &str, Option<&str>)> {
    let digits = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    };
    let (family, rest) = id.strip_prefix("claude-")?.split_once('-')?;
    if family.is_empty() || !family.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let parts: Vec<&str> = rest.split('-').collect();
    let (major, minor) = match parts[..] {
        [major] => (major, None),
        [major, minor] if digits(minor, 1, 2) => (major, Some(minor)),
        [major, date] if digits(date, 8, 8) => (major, None),
        [major, minor, date] if digits(minor, 1, 2) && digits(date, 8, 8) => (major, Some(minor)),
        _ => return None,
    };
    digits(major, 1, usize::MAX).then_some((family, major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_modes_both_ways() {
        let pairs = [
            (PermissionMode::Default, "default"),
            (PermissionMode::AcceptEdits, "accept_edits"),
            (PermissionMode::Auto, "auto"),
            (PermissionMode::Plan, "plan"),
            (PermissionMode::DontAsk, "dont_ask"),
            (PermissionMode::BypassPermissions, "bypass"),
        ];
        for (mode, thread) in pairs {
            assert_eq!(to_thread_permission_mode(mode).as_str(), thread);
            assert_eq!(
                from_thread_permission_mode(to_thread_permission_mode(mode)),
                mode
            );
        }
        for mode in ThreadPermissionMode::ALL {
            assert_eq!(
                to_thread_permission_mode(from_thread_permission_mode(mode)),
                mode
            );
        }
    }

    #[test]
    fn model_names() {
        for (id, name) in [
            ("claude-opus-4-8", "Opus 4.8"),
            ("claude-sonnet-4-5-20250929", "Sonnet 4.5"),
            ("claude-opus-4-20250514", "Opus 4"),
            ("claude-haiku-4-5", "Haiku 4.5"),
            ("claude-opus-5", "Opus 5"),
            ("claude-opus-10-12", "Opus 10.12"),
            ("claude-opus-04-1", "Opus 04.1"),
            ("claude-opus-4-1-20250805", "Opus 4.1"),
        ] {
            assert_eq!(model_name(id), name, "{id}");
        }
        for id in [
            "opus",
            "claude-opus",
            "claude-opus-",
            "claude-opus-4-",
            "claude-opus-4-123",
            "claude-opus-4-1-2025",
            "claude-opus-4-1-20250805-x",
            "claude-Opus-4",
            "claude-opus-4[1m]",
            "claude-3-5-sonnet-20241022",
            "claude--4",
            "claude-opus-x",
            "gpt-5",
            "",
        ] {
            assert_eq!(model_name(id), id, "{id}");
        }
    }
}

/// packages/contracts/test/task.test.ts and outputStyle.test.ts: the wire's tasks, requests, profiles and projects decode
/// into the generated types as the schemas decode them.
#[cfg(test)]
mod decoding {
    use crate::contracts::{
        NewTask, NewTaskStart, Profile, Project, StartFrom, StartFromInput, Task, TaskFilter,
        TaskPatch,
    };
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn refused<T: DeserializeOwned>(input: Value) -> bool {
        serde_json::from_value::<T>(input).is_err()
    }

    fn with(base: &Value, extra: Value) -> Value {
        let mut out = base.clone();
        if let (Value::Object(o), Value::Object(extra)) = (&mut out, extra) {
            o.extend(extra);
        }
        out
    }

    fn without(base: &Value, key: &str) -> Value {
        let mut out = base.clone();
        out.as_object_mut().unwrap().shift_remove(key);
        out
    }

    /// A task as the old board sent it, less what the port drops, plus `key`.
    fn wire() -> Value {
        serde_json::from_str(
            r#"{
          "id": "8f0c7a52-1d5e-4a8e-9a43-0c1f5d2b7e01",
          "profile_id": "c3d6b0f2-5e1a-4c47-8d2e-7f1a9b3c4d5e",
          "project_id": "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d",
          "kind": "task",
          "parent_id": null,
          "task_type": null,
          "labels": [
            "plan"
          ],
          "group_name": null,
          "number": 2,
          "key": "HE-2",
          "pen_id": null,
          "fanout_id": null,
          "created_by": null,
          "position": 3.5,
          "work_dir": null,
          "title": "Port the board",
          "title_pinned": true,
          "description": "",
          "status": "in_review",
          "resolution": null,
          "done_at": null,
          "attention_reason": null,
          "starred": false,
          "remind_at": null,
          "reminder": null,
          "preview_url": null,
          "pr_url": "https://github.com/dire-kiwi/huntaway/pull/3",
          "pr_checks": {
            "url": "https://github.com/dire-kiwi/huntaway/pull/3",
            "head": "abc123",
            "outcome": "failed",
            "failed": [
              {
                "name": "CI / check",
                "conclusion": "failure",
                "url": null
              }
            ],
            "more_failed": 0,
            "pending": 1,
            "passed": 4,
            "since": "2026-11-11T06:16:59.131Z"
          },
          "external_links": [],
          "todos": [
            {
              "text": "Write the schemas",
              "status": "completed"
            }
          ],
          "tracked": [],
          "context": {
            "tokens": 51234,
            "max_tokens": 200000,
            "compact_at": null,
            "model": "opus",
            "updated_at": "2026-11-11T06:16:59.131Z",
            "detail_at": null
          },
          "document_at": null,
          "cost_usd": 1.25,
          "last_activity_at": "2026-11-11T06:16:59.131Z",
          "created_at": "2026-11-10T21:00:00.000Z",
          "updated_at": "2026-11-11T06:16:59.131Z",
          "use_worktree": true,
          "worktree_path": "/home/me/.local/share/huntaway/projects/p/worktrees/HE-2",
          "worktree_state": "ready",
          "worktree_error": null,
          "branch": "ia/he-2-port-the-board",
          "base_branch": "main",
          "start_from": {
            "type": "pull_request",
            "number": 12
          },
          "merges_into": null,
          "carries": null,
          "restack": null,
          "github_stack": null,
          "stack_title": null,
          "stack_description": null,
          "stack_pinned": false,
          "stack_run": null,
          "merging": false,
          "remerge": false,
          "merge_approval": null,
          "depends_on": [],
          "waiting": false,
          "session_id": "sess-1",
          "running": true,
          "run_started_at": "2026-11-11T06:00:00.000Z",
          "steerable": true,
          "limit_reset_at": null,
          "agent_wait": {
            "reason": "CI",
            "since": "2026-11-11T06:10:00.000Z",
            "until": "2026-11-11T07:10:00.000Z",
            "tasks": [
              {
                "id": "8f0c7a52-1d5e-4a8e-9a43-0c1f5d2b7e02",
                "key": "HE-3",
                "status": "in_progress"
              }
            ],
            "call_id": "toolu_1",
            "run_id": "run-1",
            "pull_request": {
              "url": "https://github.com/o/r/pull/3",
              "repo": "o/r",
              "number": 3,
              "events": [
                "checks_failed"
              ]
            }
          },
          "background_work": null,
          "servers": [
            {
              "port": 5173,
              "address": "127.0.0.1",
              "pid": 100,
              "pgid": 100,
              "command": "vite",
              "since": "2026-11-11T06:01:00.000Z",
              "detached": false
            }
          ],
          "queued_message": null,
          "steering": [
            {
              "id": "s-1",
              "text": "also the tests",
              "from_agent": false,
              "run_id": "run-1",
              "written": true
            }
          ],
          "model": "opus",
          "effort": "xhigh",
          "permission_mode": "acceptEdits",
          "claude_config_id": null,
          "auto_allow": [
            "Bash(pnpm check)"
          ],
          "review": {
            "thread_id": "8f0c7a52-1d5e-4a8e-9a43-0c1f5d2b7e09",
            "state": "running",
            "head": "abc123",
            "summary": null,
            "issues": [],
            "fixes": 0,
            "extra_rounds": 0,
            "updated_at": "2026-11-11T06:16:59.131Z",
            "reviewers": [
              {
                "thread_id": "8f0c7a52-1d5e-4a8e-9a43-0c1f5d2b7e09",
                "label": "Claude · opus",
                "state": "running",
                "summary": null,
                "issues": [],
                "after_run": ""
              }
            ]
          },
          "summaries": [],
          "rewind": null
        }"#,
        )
        .expect("the wire's JSON")
    }

    #[test]
    fn a_task_decodes_from_the_wire_and_encodes_back_unchanged() {
        let task: Task = serde_json::from_value(wire()).expect("the wire's task");
        assert_eq!(task.key, "HE-2");
        // The same bytes, so the same keys in the same order.
        assert_eq!(
            serde_json::to_string(&task).unwrap(),
            serde_json::to_string(&wire()).unwrap()
        );
    }

    #[test]
    fn a_task_without_a_field_that_is_always_sent_is_refused() {
        // The TypeScript test takes `rewind` away, but a generated `Option` field that the schema has as a required
        // `NullOr` is read as `None` when it is missing; these are fields serde requires.
        for key in ["key", "title", "labels", "summaries", "use_worktree"] {
            assert!(refused::<Task>(without(&wire(), key)), "without {key}");
        }
    }

    #[test]
    fn a_status_effort_start_from_or_number_the_board_does_not_have_is_refused() {
        for bad in [
            json!({ "status": "archived" }),
            json!({ "effort": "huge" }),
            json!({ "start_from": { "type": "tag", "tag": "v1" } }),
            json!({ "number": 1.5 }),
        ] {
            assert!(refused::<Task>(with(&wire(), bad.clone())), "{bad}");
        }
    }

    #[test]
    fn a_patch_takes_start_from_as_text_or_as_a_value_and_the_old_request_only_fields() {
        let patch: TaskPatch = serde_json::from_value(json!({
            "start_from": "pr:12",
            "pen": "Launch",
            "todos_override": true,
            "remerge": true,
            "status": "in_progress",
        }))
        .unwrap();
        assert_eq!(
            patch.start_from,
            Some(Some(StartFromInput::String("pr:12".into())))
        );
        assert_eq!(patch.pen, Some(Some("Launch".into())));
        assert_eq!(
            (patch.todos_override, patch.remerge),
            (Some(true), Some(true))
        );
        let again: TaskPatch = serde_json::from_value(
            json!({ "start_from": { "type": "branch", "branch": "main" }, "merges_into": "HE-1" }),
        )
        .unwrap();
        assert_eq!(
            again.start_from,
            Some(Some(StartFromInput::StartFrom(StartFrom::Branch {
                branch: "main".into()
            })))
        );
        assert_eq!(again.merges_into, Some(Some("HE-1".into())));
    }

    #[test]
    fn a_new_task_starts_its_agent_with_true_or_a_prompt_and_is_never_one_of_the_boards_own_threads()
     {
        let scratch: NewTask = serde_json::from_value(
            json!({ "profile_id": "pr-1", "description": "look into it", "start": true }),
        )
        .unwrap();
        assert_eq!(scratch.start, Some(NewTaskStart::Bool(true)));
        let group: NewTask = serde_json::from_value(
            json!({ "profile_id": "pr-1", "group": "Web", "title": "Plan", "start": "go" }),
        )
        .unwrap();
        assert_eq!(group.start, Some(NewTaskStart::String("go".into())));
        assert!(refused::<NewTask>(
            json!({ "project_id": "p-1", "task_type": "assistant" })
        ));
    }

    #[test]
    fn a_filter_is_one_of_three_by_its_tag() {
        let filter: TaskFilter = serde_json::from_value(
            json!({ "_tag": "Projectless", "profile_id": "pr-1", "include_pens": true }),
        )
        .unwrap();
        assert!(matches!(
            filter,
            TaskFilter::Projectless {
                include_pens: Some(true),
                ..
            }
        ));
        assert!(refused::<TaskFilter>(
            json!({ "_tag": "ByGroup", "profile_id": "pr-1" })
        ));
    }

    const AT: &str = "2026-11-26T00:00:00.000Z";

    fn profile() -> Value {
        json!({
            "id": "p",
            "name": "work",
            "claude_config_ids": [],
            "default_model": null,
            "agent_access": [],
            "github_account": null,
            "clone_dir": null,
            "asana_user": null,
            "asana_enabled": true,
            "limit_wait": false,
            "limit_switch": false,
            "reviewers": [],
            "summarizers": [],
            "merge_approval": false,
            "require_pr_approval": false,
            "assistant_host": null,
            "assistant_config_id": null,
            "threads_config_id": null,
            "telemetry": false,
            "telemetry_titles": true,
            "tint": null,
            "created_at": AT,
        })
    }

    fn project() -> Value {
        json!({
            "id": "pr",
            "profile_id": "p",
            "name": "Web",
            "key": "WEB",
            "former_keys": [],
            "repo_path": "/r",
            "scratch_path": "/r/s",
            "worktrees_root": "/r/w",
            "base_branch": null,
            "setup_script": "",
            "teardown_script": "",
            "copy_files": "",
            "link_folders": "",
            "status_script": "",
            "status_scripts": {},
            "use_worktrees": true,
            "is_git": true,
            "has_commits": true,
            "setup_task_id": null,
            "permission_mode": null,
            "model": null,
            "claude_config_ids": null,
            "auto_review": false,
            "done_when_merged": false,
            "use_workflows": false,
            "pull_requests": true,
            "review_rounds": 3,
            "reviewers": [],
            "auto_summary": false,
            "summarizers": [],
            "merge_approval": null,
            "require_pr_approval": null,
            "start_prompt": null,
            "review_prompt": null,
            "merge_prompt": null,
            "group_name": null,
            "archived_at": null,
            "github_account": null,
            "watch_pull_requests": "off",
            "pr_preview_url": null,
            "created_at": AT,
        })
    }

    // HE-111: a host from before projects and profiles had output styles sends neither key; its board still decodes
    // (docs/plan/05-protocol.md, Schemas change by adding).
    #[test]
    fn output_styles_from_an_older_host_decode_without_them_and_with_them() {
        let p: Profile = serde_json::from_value(profile()).expect("an older host's profile");
        assert_eq!(p.default_output_style, None);
        let pr: Project = serde_json::from_value(project()).expect("an older host's project");
        assert_eq!(pr.output_style, None);
        let p: Profile = serde_json::from_value(with(
            &profile(),
            json!({ "default_output_style": "Concise" }),
        ))
        .unwrap();
        assert_eq!(p.default_output_style, Some(Some("Concise".into())));
        let pr: Project =
            serde_json::from_value(with(&project(), json!({ "output_style": null }))).unwrap();
        assert_eq!(pr.output_style, Some(None));
    }
}
