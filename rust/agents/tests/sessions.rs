//! The 22 recorded Claude sessions (packages/testing/fixtures/threads/claude), replayed as fixtures.test.ts replays
//! them, against what the TypeScript made of each step (tests/fixtures/sessions/<name>.json, recorded by
//! rust/agents/scripts/record.mjs): every line Claude Code wrote goes through `decode_line` and `translate`; what the
//! board writes itself (a user message, "steered" while a turn is going, no message for `/compact`; a request for each
//! prompt the policy asks about, resolved when the answer goes in) is fed to the translator with `observe`. An
//! interrupt marks the run as stopping until its next result. Each step's events, metas, effects and warnings are the
//! TypeScript's as JSON text, and so is the thread each session leaves; a state rebuilt from the store before any step
//! goes on as the live one does.

mod common;

use common::{Folded, fixture, meta_pairs, same};
use huntaway_agents::claude::lines::{ClaudeLine, ControlRequest, decode_line};
use huntaway_agents::claude::requests::{ASK_USER, EXIT_PLAN, Prompt, request_for_prompt};
use huntaway_agents::claude::translate::{
    LineContext, LineEffect, TranslatorState, TurnFacts, observe, state_from_items, translate,
};
use huntaway_protocol::contracts::PermissionMode;
use huntaway_protocol::domain::thread_permission::to_thread_permission_mode;
use huntaway_protocol::thread::{
    Item, RequestResolution, RequestResolutionOutcome, ThreadRequest, UserMessage,
};
use huntaway_threads::NewEvent;
use huntaway_threads::model::ItemMetas;
use indexmap::IndexMap;
use serde_json::Value;

const AT: &str = "2026-11-01T00:00:00.000Z";

const NAMES: [&str; 22] = [
    "adopt",
    "app-tool",
    "ask-user-question",
    "background-subagent",
    "compact",
    "compaction",
    "error",
    "interrupt",
    "mcp-tool",
    "new-session",
    "pass-through",
    "permission-allow",
    "permission-deny",
    "plain-reply",
    "plan",
    "resume",
    "rewind",
    "set-options",
    "skill-fork",
    "steer",
    "subagent",
    "tool-calls",
];

fn session(name: &str) -> Value {
    fixture(&format!("sessions/{name}.json"))
}

/// An AskUserQuestion's answers as Claude Code takes them (by question text), by the request's question ids.
fn answers_of(request: &ThreadRequest, given: Option<&Value>) -> IndexMap<String, Vec<String>> {
    let mut out = IndexMap::new();
    let (ThreadRequest::Question(q), Some(Value::Object(given))) = (request, given) else {
        return out;
    };
    for question in &q.questions {
        match given
            .get(&question.question)
            .or_else(|| given.get(&question.id))
        {
            Some(Value::String(s)) => {
                out.insert(question.id.clone(), vec![s.clone()]);
            }
            Some(Value::Array(a)) => {
                out.insert(
                    question.id.clone(),
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect(),
                );
            }
            _ => {}
        }
    }
    out
}

/// The resolution the user's answer makes, as the permissions area will write it.
fn resolution_of(request: &ThreadRequest, answer: &Value) -> RequestResolution {
    let allow = answer["behavior"] == "allow";
    let message = answer
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut r = RequestResolution {
        outcome: RequestResolutionOutcome::Allow,
        always: None,
        message: None,
        permission_mode: None,
        answers: None,
    };
    if let ThreadRequest::Question(_) = request {
        if !allow {
            r.outcome = RequestResolutionOutcome::Cancel;
            r.message = message;
            return r;
        }
        r.outcome = RequestResolutionOutcome::Answer;
        let input = answer
            .get("updatedInput")
            .and_then(|i| i.as_object())
            .and_then(|o| o.get("answers"));
        r.answers = Some(answers_of(request, input));
        return r;
    }
    if !allow {
        r.outcome = RequestResolutionOutcome::Deny;
        r.message = message;
        return r;
    }
    let mode = answer
        .get("updatedPermissions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|u| {
            (u["type"] == "setMode")
                .then(|| serde_json::from_value::<PermissionMode>(u["mode"].clone()).ok())
                .flatten()
        });
    if let (ThreadRequest::Plan(_), Some(mode)) = (request, mode) {
        r.permission_mode = Some(to_thread_permission_mode(mode));
    }
    r
}

struct Replayed {
    folded: Folded,
    metas: ItemMetas,
    effects: Vec<LineEffect>,
}

/// A session's recorded steps as the board takes them; with `rebuild_at`, the translator's state rebuilt from the
/// store before that step. With `check`, each step's output against the TypeScript's.
fn replay(data: &Value, rebuild_at: Option<usize>, check: bool) -> Replayed {
    let name = data["name"].as_str().unwrap();
    let ask_all = data["permissions"] == "ask";
    let asks = |tool: &str| ask_all || tool == ASK_USER || tool == EXIT_PLAN;
    let mut state = TranslatorState::default();
    let mut folded = Folded::new(AT);
    let mut metas = ItemMetas::new();
    let mut effects = vec![];
    let mut requests: IndexMap<String, ThreadRequest> = IndexMap::new();
    let mut write_no = 0;
    let mut turn = false;
    let mut stopping = false;
    let no_metas = ItemMetas::new();
    for (i, recorded) in data["steps"].as_array().unwrap().iter().enumerate() {
        if Some(i) == rebuild_at {
            let m = metas.clone();
            state = state_from_items(folded.items(), folded.requests(), |id| m.get(id).cloned());
        }
        let what = format!("{name}: step {i}");
        let step = &recorded["step"];
        let board = |events: Vec<NewEvent>, state: &mut TranslatorState, folded: &mut Folded| {
            folded.append(&events);
            *state = observe(state, &events, &no_metas);
            if check {
                same(&events, &recorded["events"], &format!("{what}: events"));
            }
        };
        match step["_tag"].as_str().unwrap() {
            "Spawn" => {
                if step["run"].as_i64().unwrap() > 1 {
                    stopping = false;
                }
            }
            "User" => {
                let text = step["text"].as_str().unwrap();
                let mut events = vec![];
                if text != "/compact" {
                    write_no += 1;
                    events.push(NewEvent::added(Item::UserMessage(UserMessage {
                        id: format!("legacy:{write_no}"),
                        parent_id: None,
                        created_at: Some(AT.into()),
                        metadata: None,
                        r#type: Default::default(),
                        text: text.into(),
                        steered: turn.then_some(true),
                    })));
                }
                board(events, &mut state, &mut folded);
                turn = true;
            }
            "Interrupt" => stopping = true,
            "Answer" => {
                let id = step["requestId"].as_str().unwrap();
                let mut events = vec![];
                if let Some(request) = requests.get(id) {
                    events.push(NewEvent::RequestResolved {
                        request_id: request.id().to_owned(),
                        resolution: resolution_of(request, step),
                    });
                }
                board(events, &mut state, &mut folded);
            }
            _ => {
                let raw = step["raw"].as_str().unwrap();
                let line = decode_line(raw).unwrap_or_else(|p| panic!("{what}: {p:?}"));
                if let ClaudeLine::ControlRequest(c) = &line
                    && let ControlRequest::CanUseTool(p) = &c.request
                {
                    if check {
                        assert_eq!(
                            recorded["prompt"],
                            Value::Bool(asks(&p.tool_name)),
                            "{what}"
                        );
                    }
                    if !asks(&p.tool_name) {
                        continue;
                    }
                    write_no += 1;
                    let made = request_for_prompt(
                        &state,
                        &Prompt {
                            id: c.request_id.clone(),
                            tool_name: p.tool_name.clone(),
                            input: p.input.clone(),
                            tool_use_id: p.tool_use_id.clone().flatten(),
                            created_at: Some(AT.into()),
                            ..Prompt::default()
                        },
                    );
                    state = made.state;
                    if check {
                        same(
                            &made.warnings,
                            &recorded["warnings"],
                            &format!("{what}: warnings"),
                        );
                    }
                    let mut events = vec![];
                    if let Some(request) = made.request {
                        requests.insert(request.id().to_owned(), request.clone());
                        events.push(NewEvent::opened(request));
                    }
                    board(events, &mut state, &mut folded);
                    continue;
                }
                let ending = matches!(line, ClaudeLine::Result(_));
                write_no += 1;
                let ctx = LineContext {
                    write_no,
                    at: AT.into(),
                    turn: ending.then_some(TurnFacts {
                        cost: 0.0,
                        stopping,
                        compact: false,
                    }),
                };
                let t = translate(&state, &line, &ctx);
                state = t.state;
                folded.append(&t.events);
                for (k, v) in &t.metas {
                    metas.insert(k.clone(), v.clone());
                }
                if check {
                    assert_eq!(recorded["writeNo"].as_i64(), Some(write_no), "{what}");
                    same(&t.events, &recorded["events"], &format!("{what}: events"));
                    same(
                        &meta_pairs(&t.metas),
                        &recorded["metas"],
                        &format!("{what}: metas"),
                    );
                    same(
                        &t.effects,
                        &recorded["effects"],
                        &format!("{what}: effects"),
                    );
                    same(
                        &t.warnings,
                        &recorded["warnings"],
                        &format!("{what}: warnings"),
                    );
                }
                effects.extend(t.effects);
                if ending {
                    turn = false;
                    stopping = false;
                }
            }
        }
    }
    Replayed {
        folded,
        metas,
        effects,
    }
}

#[test]
fn there_are_22() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sessions");
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .trim_end_matches(".json")
                .to_owned()
        })
        .collect();
    found.sort();
    assert_eq!(found, NAMES);
}

#[test]
fn each_step_makes_what_the_typescript_made_and_leaves_its_thread() {
    for name in NAMES {
        let data = session(name);
        let ours = replay(&data, None, true);
        same(
            &ours.folded.items(),
            &data["items"],
            &format!("{name}: items"),
        );
        same(
            &ours.folded.requests(),
            &data["requests"],
            &format!("{name}: requests"),
        );
        same(
            &meta_pairs(&ours.metas),
            &data["metas"],
            &format!("{name}: metas"),
        );
    }
}

#[test]
fn no_session_warns() {
    for name in NAMES {
        let data = session(name);
        for step in data["steps"].as_array().unwrap() {
            if let Some(w) = step.get("warnings") {
                assert_eq!(w, &Value::Array(vec![]), "{name}");
            }
        }
    }
}

#[test]
fn the_reply_being_written_streams_as_the_text_it_is_saved_as() {
    let data = session("plain-reply");
    let r = replay(&data, None, false);
    let reply = r
        .folded
        .items()
        .iter()
        .find_map(|i| match i {
            Item::AssistantMessage(m) => Some(m.text.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let streamed: String = r
        .effects
        .iter()
        .filter_map(|e| match e {
            LineEffect::PreviewText { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, reply);
    let runs: Vec<&LineEffect> = r
        .effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                LineEffect::SessionStarted { .. } | LineEffect::TurnEnded { .. }
            )
        })
        .collect();
    assert_eq!(
        runs,
        [
            &LineEffect::SessionStarted {
                session_id: "f3ea1afc-611c-40e9-92cd-b9af43f70400".into(),
                code_mode: false
            },
            &LineEffect::TurnEnded {
                error: None,
                interrupted: false,
                usage_limit: false
            },
        ]
    );
}

#[test]
fn a_state_rebuilt_from_the_store_before_any_step_goes_on_as_the_live_one_does() {
    for name in NAMES {
        let data = session(name);
        let live = replay(&data, None, false);
        let steps = data["steps"].as_array().unwrap().len();
        for i in 0..=steps {
            let rebuilt = replay(&data, Some(i), false);
            assert_eq!(
                rebuilt.folded.items(),
                live.folded.items(),
                "{name}: items, rebuilt before step {i}"
            );
            assert_eq!(
                rebuilt.folded.requests(),
                live.folded.requests(),
                "{name}: requests, rebuilt before step {i}"
            );
            assert_eq!(
                meta_pairs(&rebuilt.metas),
                meta_pairs(&live.metas),
                "{name}: metas, rebuilt before step {i}"
            );
        }
    }
}
