//! Every case of `tests/fixtures/prompts.json` (written by `scripts/fixtures.mjs` from the TypeScript server's prompts)
//! gives the same text here, byte for byte.

use std::collections::HashMap;

use huntaway_prompts::build::context::{PromptContext, ThreadKind, key_prefix};
use huntaway_prompts::build::mentions::{MentionBoard, MentionFor, mention_keys, mentions_note};
use huntaway_prompts::build::project::{
    project_merge, project_review, project_start, reviewer_instructions,
};
use huntaway_prompts::build::start::{
    FirstPromptFacts, LOST_NOTE_ITEMS, is_slash_command, mentions_scanned, plan_rest, run_prompt,
    start_instructions, task_start_prompt, with_lost_note, with_preface,
};
use huntaway_prompts::build::system::{base_prompt, system_prompt};
use huntaway_prompts::texts::code_task::*;
use huntaway_prompts::texts::common::*;
use huntaway_prompts::texts::documents::*;
use huntaway_prompts::texts::learning::*;
use huntaway_prompts::texts::memory::*;
use huntaway_prompts::texts::merge::*;
use huntaway_prompts::texts::misc::*;
use huntaway_prompts::texts::notes::*;
use huntaway_prompts::texts::pull_requests::*;
use huntaway_prompts::texts::review::*;
use huntaway_prompts::texts::server_info::*;
use huntaway_prompts::texts::servers::*;
use huntaway_prompts::texts::side_calls::*;
use huntaway_prompts::texts::stack::*;
use huntaway_prompts::texts::threads::*;
use huntaway_prompts::texts::workflow::*;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Case {
    #[serde(rename = "fn")]
    func: String,
    args: Vec<Value>,
    out: Value,
}

struct Args<'a>(&'a [Value]);

impl Args<'_> {
    fn get<T: DeserializeOwned>(&self, i: usize) -> T {
        serde_json::from_value(self.0[i].clone())
            .unwrap_or_else(|e| panic!("argument {i} ({}): {e}", self.0[i]))
    }
    fn s(&self, i: usize) -> String {
        self.get(i)
    }
    fn os(&self, i: usize) -> Option<String> {
        self.get(i)
    }
    fn b(&self, i: usize) -> bool {
        self.get(i)
    }
    fn n(&self, i: usize) -> i64 {
        self.get(i)
    }
    fn v(&self, i: usize) -> Vec<String> {
        self.get(i)
    }
}

fn constant(name: &str) -> Value {
    let s = |v: &str| Value::String(v.to_string());
    match name {
        "BOARD_SERVER" => s(BOARD_SERVER),
        "GH_SERVER" => s(GH_SERVER),
        "DOCS_SERVER" => s(DOCS_SERVER),
        "DESKTOP_SERVER" => s(DESKTOP_SERVER),
        "SPACES_SERVER" => s(SPACES_SERVER),
        "BROWSER_SERVER" => s(BROWSER_SERVER),
        "ARTIFACT" => s(ARTIFACT),
        "DIAGRAM" => s(DIAGRAM),
        "PLAN_FEEDBACK" => s(PLAN_FEEDBACK),
        "BOARD_TOOLS" => s(BOARD_TOOLS),
        "COORDINATE" => s(COORDINATE),
        "CODEX_PLAN_MODE" => s(CODEX_PLAN_MODE),
        "USAGE_LIMIT_RESET" => s(USAGE_LIMIT_RESET),
        "DEPENDENCIES_MERGED" => s(DEPENDENCIES_MERGED),
        "PLAN_APPROVED_LATE" => s(PLAN_APPROVED_LATE),
        "DEFAULT_START" => s(DEFAULT_START),
        "DEFAULT_REVIEW" => s(DEFAULT_REVIEW),
        "DEFAULT_MERGE" => s(DEFAULT_MERGE),
        "PROJECT_PROMPT_DEFAULTS" => Value::Object(
            PROJECT_PROMPT_DEFAULTS
                .iter()
                .map(|(k, v)| (k.to_string(), s(v)))
                .collect(),
        ),
        "SUMMARY_WRITING" => s(SUMMARY_WRITING),
        "LEARNING_BUILDER" => s(LEARNING_BUILDER),
        "BUILDER_KEPT_FROM" => json!(BUILDER_KEPT_FROM),
        "STEP_OUT" => s(STEP_OUT),
        "MERGE_DONE" => s(MERGE_DONE),
        "MERGE_MERGED_INTO" => s(MERGE_MERGED_INTO),
        "MERGE_AWAITS_APPROVAL" => s(MERGE_AWAITS_APPROVAL),
        "MERGE_NEEDS_APPROVAL" => s(MERGE_NEEDS_APPROVAL),
        "TITLE_FROM_DESCRIPTION" => s(TITLE_FROM_DESCRIPTION),
        "TITLE_REFRESH" => s(TITLE_REFRESH),
        "STACK_TITLE" => s(STACK_TITLE),
        "TODO_NUDGE" => s(TODO_NUDGE),
        "UNTRUSTED_TAG" => s(UNTRUSTED_TAG),
        "USER_FILE" => s(USER_FILE),
        "MEMORY_FILE" => s(MEMORY_FILE),
        "LOG_DIR" => s(LOG_DIR),
        "MEMORY_CAP" => json!(MEMORY_CAP),
        "MEMORY_CAP_BYTES" => json!(MEMORY_CAP_BYTES),
        "UPDATE_TAG" => s(UPDATE_TAG),
        "NOTES_TAG" => s(NOTES_TAG),
        "NOTE_TYPES" => json!(NOTE_TYPES),
        "LOST_NOTE_ITEMS" => json!(LOST_NOTE_ITEMS),
        "INSTRUCTIONS" => s(INSTRUCTIONS),
        "GH_INSTRUCTIONS" => s(GH_INSTRUCTIONS),
        "DESKTOP_INSTRUCTIONS" => s(DESKTOP_INSTRUCTIONS),
        "SPACES_INSTRUCTIONS" => s(SPACES_INSTRUCTIONS),
        "BROWSER_INSTRUCTIONS" => s(BROWSER_INSTRUCTIONS),
        "IMAGES_INSTRUCTIONS" => s(IMAGES_INSTRUCTIONS),
        "WINDOW_SYSTEM_PROMPT" => s(WINDOW_SYSTEM_PROMPT),
        "WINDOW_PROMPT" => s(WINDOW_PROMPT),
        other => panic!("no constant {other}"),
    }
}

/// What the Rust gives for a case, as the JSON the TypeScript's answer is.
fn run(func: &str, a: &Args) -> Value {
    let s = |text: String| Value::String(text);
    match func {
        "const" => constant(&a.s(0)),
        // notes
        "a2ui_note" => s(a2ui_note(a.b(0))),
        "browser_note" => s(browser_note(a.b(0))),
        "desktop_note" => s(desktop_note(a.b(0), &a.s(1))),
        "docs_note" => s(docs_note(a.b(0))),
        "spaces_note" => s(spaces_note(a.b(0), &a.s(1))),
        "github_note" => s(github_note(a.os(0).as_deref())),
        "codex_github_note" => s(codex_github_note(a.os(0).as_deref(), a.b(1))),
        "temp_folder" => s(temp_folder(&a.s(0), a.b(1))),
        "profiles_note" => s(profiles_note(&a.s(0), &a.v(1), &a.v(2))),
        // documents
        "documents_named" => s(documents_named(&a.get::<Vec<DocumentFile>>(0))),
        "publish_guide" => s(publish_guide(&a.get::<Vec<DocumentFile>>(0))),
        "labels" => s(labels(&a.get::<Vec<DocumentFile>>(0))),
        "document_guide" => s(document_guide(a.get(0), a.b(1))),
        "plan_command" => s(plan_command(&a.s(0), &a.s(1), a.b(2))),
        "documents_only" => s(documents_only(&a.get(0))),
        // common
        "ask_and_finish" => s(ask_and_finish(&a.s(0))),
        "delegation" => s(delegation(&a.s(0), a.b(1), a.b(2))),
        "lost_background" => s(lost_background(&a.get::<Vec<LostWork>>(0))),
        "mentioned_project" => s(mentioned_project(&a.s(0), &a.s(1), &a.s(2), a.os(3).as_deref())),
        "mentioned_task" => {
            s(mentioned_task(&a.s(0), &a.s(1), &a.s(2), a.os(3).as_deref(), a.os(4).as_deref()))
        }
        "mentions_lines" => s(huntaway_prompts::texts::common::mentions_note(&a.v(0))),
        "keep_planning_note" => s(keep_planning_note(a.os(0).as_deref())),
        "keep_planning_late" => s(keep_planning_late(a.os(0).as_deref())),
        "late_answers" => s(late_answers(&a.get::<Vec<Answered>>(0))),
        "start_prompt" => s(start_prompt(&a.get(0))),
        // threads
        "assistant" => s(assistant(&a.get(0))),
        "group" => s(group(&a.get(0))),
        "pen" => s(pen(&a.get(0))),
        "pens" => s(pens(&a.get(0))),
        "pen_brief" => s(pen_brief(a.get::<Option<PenBrief>>(0).as_ref())),
        "routine" => s(routine(&a.get(0))),
        "scratch" => s(scratch(&a.get(0))),
        "review_thread" => s(review_thread(&a.get(0))),
        // code tasks, sets, stacks
        "code_task" => s(code_task(&a.get(0))),
        "stack_note" => s(stack_note(&a.get(0))),
        "set_note" => s(set_note(&a.get(0))),
        "stack_brief" => s(stack_brief(a.get::<Option<StackBrief>>(0).as_ref())),
        "held_brief" => s(held_brief(&a.s(0), &a.s(1), &a.s(2))),
        "stack_thread" => s(stack_thread(&a.get(0))),
        // learning
        "learning_thread" => s(learning_thread(&a.get(0))),
        "learning_builder" => {
            let b = learning_builder(&a.s(0), a.b(1));
            json!({ "description": b.description, "prompt": b.prompt, "model": b.model })
        }
        // memory
        "format_number" => s(format_number(a.n(0))),
        "memory" => s(memory(&a.get(0))),
        "notes_index" => s(notes_index(&a.get::<Vec<Note>>(0))),
        "notes_before" => s(notes_before(&a.get::<Vec<NoteLoaded>>(0), &a.get::<Vec<Note>>(1))),
        "memory_update" => {
            let changes: Option<HashMap<String, MemoryChange>> = a.get(1);
            s(memory_update(&a.get(0), changes.as_ref(), a.b(2)))
        }
        "memory_not_loaded" => s(memory_not_loaded(&a.s(0))),
        // merging
        "merge_what_into" => s(merge_what_into(a.os(0).as_deref(), a.os(1).as_deref())),
        "merge_what" => s(merge_what(a.os(0).as_deref(), a.os(1).as_deref())),
        "merge_request" => s(merge_request(&a.get(0))),
        "merge_stack_run" => s(merge_stack_run(a.n(0))),
        "merge_listed" => s(merge_listed(&a.s(0), &a.s(1), &a.s(2))),
        "merge_incoming" => s(merge_incoming(&a.v(0))),
        "merge_carries" => s(merge_carries(&a.get(0))),
        "merge_into_merged" => s(merge_into_merged(&a.s(0), a.os(1).as_deref())),
        "stacked_on_merged" => s(stacked_on_merged(&a.s(0), a.os(1).as_deref(), &a.s(2))),
        "merge_into_open" => s(merge_into_open(&a.s(0), &a.s(1), &a.s(2), &a.s(3))),
        "stacked_restacked" => s(stacked_restacked(&a.s(0), &a.s(1), a.b(2))),
        "stacked_on_pull_request" => s(stacked_on_pull_request(a.n(0), &a.s(1))),
        "merge_summary_request" => s(merge_summary_request(&a.s(0))),
        "restack" => s(restack(&a.get(0))),
        // side calls and small messages
        "title_input" => s(title_input(&a.s(0))),
        "todo_list" => s(todo_list(&a.get::<Vec<TodoItem>>(0))),
        "todo_nudge" => s(todo_nudge(&a.get::<Vec<TodoItem>>(0))),
        "question_reply" => s(question_reply(&a.s(0), &a.v(1), a.os(2).as_deref())),
        "setup_thread" => s(setup_thread(&a.get(0))),
        // pull requests
        "defang" => s(defang(&a.s(0))),
        "pr_what" => json!(pr_what(&a.get(0), &a.v(1))),
        "pr_note" => s(pr_note(&a.get(0))),
        "wake_message" => s(wake_message(&a.get(0), &a.get::<Vec<Option<LogResult>>>(1))),
        "failed_text" => s(failed_text(&a.get::<Vec<NewsFailed>>(0), &a.get::<Vec<Option<LogResult>>>(1))),
        "fix_checks_message" => s(fix_checks_message(
            a.n(0),
            &a.s(1),
            &a.s(2),
            &a.get::<Vec<NewsFailed>>(3),
            &a.get::<Vec<Option<LogResult>>>(4),
        )),
        "comments_paused" => s(comments_paused(a.n(0))),
        // reviews and summaries
        "quote" => s(quote(&a.s(0))),
        "cut_chars" => s(cut_chars(&a.s(0), a.get(1))),
        "clip" => s(clip(&a.s(0), a.get(1), a.b(2))),
        "user_said" => s(user_said(&a.get::<Vec<(Option<String>, String)>>(0), a.b(1))),
        "review" => s(review(&a.get(0))),
        "review_skills" => s(review_skills(&a.v(0), a.b(1))),
        "summary" => s(summary(&a.get(0))),
        "review_found" => s(review_found(a.get(0), a.n(1))),
        "review_issues" => s(review_issues(&a.v(0))),
        "review_fixes" => s(review_fixes(&a.v(0), a.n(1))),
        // workflows
        "workflow_quote" => s(workflow_quote(&a.s(0))),
        "workflow_step" => s(workflow_step(&a.get(0))),
        "workflow_done" => s(workflow_done(&a.v(0), a.b(1))),
        "workflow_merge_finish" => s(workflow_merge_finish(&a.v(0))),
        "numbered" => s(numbered(&a.v(0))),
        "workflow_fixes" => s(workflow_fixes(&a.s(0), &a.v(1))),
        // the builders
        "system_prompt" => s(system_prompt(a.get(0), &a.get::<PromptContext>(1))),
        "base_prompt" => s(base_prompt(a.get(0), &a.get::<PromptContext>(1))),
        "task_start_prompt" => s(task_start_prompt(a.get(0), &a.get::<PromptContext>(1), &a.s(2))),
        "start_instructions" => {
            let project: Option<huntaway_prompts::build::context::PromptProject> = a.get(1);
            s(start_instructions(a.get(0), project.as_ref(), a.os(2).as_deref()))
        }
        "is_slash_command" => json!(is_slash_command(&a.s(0))),
        "plan_rest" => json!(plan_rest(&a.s(0))),
        "with_lost_note" => s(with_lost_note(&a.get::<Vec<LostWork>>(0), a.b(1), &a.s(2))),
        "with_preface" => s(with_preface(&a.s(0), &a.s(1))),
        "mentions_scanned" => s(mentions_scanned(&a.get::<PromptContext>(0), &a.s(1))),
        "run_prompt" => {
            #[derive(Deserialize)]
            struct Facts {
                text: String,
                lost: Vec<LostWork>,
                mentions: String,
                #[serde(rename = "for")]
                for_: MentionFor,
                board: MentionBoard,
            }
            let f: Facts = a.get(2);
            let how = f.mentions.clone();
            let facts = FirstPromptFacts {
                text: f.text,
                lost: f.lost,
                mentions: Box::new(move |scanned: &str| match how.as_str() {
                    "none" => String::new(),
                    "echo" => format!("\n\n[{scanned}]"),
                    _ => mentions_note(&f.for_, scanned, &f.board),
                }),
            };
            s(run_prompt(a.get(0), &a.get::<PromptContext>(1), &facts))
        }
        "mention_keys" => json!(
            mention_keys(&a.s(0))
                .into_iter()
                .map(|m| json!({ "word": m.word, "qualifier": m.qualifier, "key": m.key, "number": m.number }))
                .collect::<Vec<_>>()
        ),
        "mentions_note" => s(mentions_note(&a.get(0), &a.s(1), &a.get(2))),
        "project_start" => s(project_start(a.os(0).as_deref())),
        "project_review" => s(project_review(a.os(0).as_deref())),
        "project_merge" => s(project_merge(a.os(0).as_deref())),
        "reviewer_instructions" => s(reviewer_instructions(a.os(0).as_deref(), a.os(1).as_deref())),
        "key_prefix" => {
            let project: Option<huntaway_prompts::build::context::PromptProject> = a.get(2);
            let kind: ThreadKind = a.get(0);
            s(key_prefix(kind, a.os(1).as_deref(), project.as_ref()))
        }
        "gh_instructions" => s(gh_instructions(a.os(0).as_deref())),
        "server_info" => json!(server_info(&a.s(0))),
        "refresh_input" => s(refresh_input(
            &a.get(0),
            &a.get::<Vec<(Option<String>, String)>>(1),
            a.os(2).as_deref(),
            a.n(3),
        )),
        "stack_input" => s(stack_input(&a.get::<Vec<StackInputLevel>>(0))),
        other => panic!("no function {other} in the Rust"),
    }
}

/// JSON values equal, numbers by value (JavaScript has one kind of number).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[test]
fn every_prompt_is_the_typescripts() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/prompts.json")).expect("the fixtures");
    let mut failed = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let got = run(&case.func, &Args(&case.args));
        if !same(&got, &case.out) {
            failed.push(format!(
                "case {i}: {}({})\n--- TypeScript\n{}\n--- Rust\n{}\n",
                case.func,
                serde_json::to_string(&case.args).unwrap_or_default(),
                case.out
                    .as_str()
                    .map_or_else(|| case.out.to_string(), str::to_string),
                got.as_str().map_or_else(|| got.to_string(), str::to_string),
            ));
        }
    }
    assert!(cases.len() > 600, "{} cases", cases.len());
    assert!(
        failed.is_empty(),
        "{} of {} cases differ:\n{}",
        failed.len(),
        cases.len(),
        failed.join("\n")
    );
}

/// system.test.ts `assertParagraphs`: a system prompt is in paragraphs, with a blank line between them; none is empty,
/// and no line starts or ends with a space (as a sentence joined on to the one before would).
fn in_paragraphs(text: &str) -> bool {
    text.contains("\n\n")
        && !text.contains("\n\n\n")
        && text.split('\n').all(|l| l.trim() == l)
        && text.split("\n\n").all(|p| !p.trim().is_empty())
}

#[test]
fn every_thread_is_told_in_paragraphs() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/prompts.json")).expect("the fixtures");
    let mut told = 0;
    for case in cases
        .iter()
        .filter(|c| c.func == "base_prompt" || c.func == "system_prompt")
    {
        let text = run(&case.func, &Args(&case.args));
        let text = text.as_str().expect("a prompt");
        assert!(
            in_paragraphs(text),
            "{} {}:\n{text}",
            case.func,
            case.args[2]
        );
        told += 1;
    }
    assert!(told > 100, "{told}");
}
