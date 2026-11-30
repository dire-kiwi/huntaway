//! ThreadReaders.test.ts's cases, on the items a translator makes of a history: each step writes the items the
//! translator makes of it (`legacy:<n>:<block>` for a message's blocks, `legacy:<n>` for a turn's result, the metas it
//! keeps), a second apart on the test's clock.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use huntaway_platform::db::Db;
use huntaway_threads::model::{AgentWrite, ItemMeta, ItemMetas, WriteNo};
use huntaway_threads::readers::{ThreadReaders, TurnEnd, UserReplies};
use huntaway_threads::threads::{Threads, UserMessageMeta};
use huntaway_threads::{NewEvent, NoTaskEvents};
use serde_json::{Value, json};

enum Block {
    Text(&'static str),
    Thinking(&'static str),
    Call(&'static str, &'static str, Value),
}

enum Step {
    User(String, UserMessageMeta),
    Assistant {
        blocks: Vec<Block>,
        parent: Option<&'static str>,
        api_error: Option<&'static str>,
    },
    Results(Vec<(&'static str, &'static str, bool)>),
    Done {
        text: Option<&'static str>,
        subtype: Option<&'static str>,
        is_error: bool,
        interrupted: bool,
        compact: bool,
    },
    Started(&'static str, &'static str),
    Question(&'static str, Option<Value>),
    Answer(&'static str, &'static str),
    Nothing,
}

use Block::*;

fn user(text: &str) -> Step {
    Step::User(text.into(), UserMessageMeta::default())
}

fn user_with(text: &str, meta: UserMessageMeta) -> Step {
    Step::User(text.into(), meta)
}

fn assistant(blocks: Vec<Block>) -> Step {
    Step::Assistant {
        blocks,
        parent: None,
        api_error: None,
    }
}

fn done(text: Option<&'static str>) -> Step {
    Step::Done {
        text,
        subtype: None,
        is_error: false,
        interrupted: false,
        compact: false,
    }
}

fn auto() -> UserMessageMeta {
    UserMessageMeta {
        auto: true,
        ..Default::default()
    }
}

/// A tool's fields as the translator gives them, as far as these cases need.
fn tool_fields(name: &str) -> Value {
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
    {
        return if server == "app" {
            json!({"name": tool, "kind": "app"})
        } else {
            json!({"name": tool, "kind": "mcp", "server": server})
        };
    }
    let kind = match name {
        "Bash" => "shell",
        "Read" => "read",
        "Edit" | "Write" => "edit",
        "Agent" | "Task" => "subagent",
        _ => "other",
    };
    json!({"name": name, "kind": kind})
}

/// The time of a history's `i`th step: a second apart from the epoch.
fn at(i: usize) -> String {
    chrono::DateTime::from_timestamp(i as i64, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

struct Board {
    db: Arc<Db>,
    threads: Threads,
    readers: ThreadReaders,
    clock: Arc<Mutex<String>>,
}

fn board() -> Board {
    let db = db();
    let clock = Arc::new(Mutex::new(at(0)));
    let now = clock.clone();
    let threads = Threads::new(db.clone(), "boot", Arc::new(NoTaskEvents))
        .with_clock(Arc::new(move || now.lock().unwrap().clone()));
    Board {
        readers: ThreadReaders::new(db.clone()),
        db,
        threads,
        clock,
    }
}

fn with_parent(mut item: Value, parent: Option<&str>) -> Value {
    if let Some(p) = parent {
        item["parent_id"] = json!(p);
    }
    item
}

impl Board {
    /// A task with the history `steps`, each written a second after the one before. Returns the task and each step's
    /// write number (for a step that takes one).
    fn history(&self, steps: &[Step]) -> (String, Vec<Option<WriteNo>>) {
        let task = new_task(&self.db);
        // What the turn said so far, which a result that says the same does not repeat.
        let mut said: Option<String> = None;
        let mut questions = std::collections::HashMap::new();
        let mut numbers = vec![];
        for (i, step) in steps.iter().enumerate() {
            *self.clock.lock().unwrap() = at(i);
            numbers.push(self.write(&task, step, &mut said, &mut questions));
        }
        (task, numbers)
    }

    fn write(
        &self,
        task: &str,
        step: &Step,
        said: &mut Option<String>,
        questions: &mut std::collections::HashMap<&'static str, String>,
    ) -> Option<WriteNo> {
        let t = &self.threads;
        match step {
            Step::User(text, meta) => {
                *said = None;
                Some(t.user_message(task, text, meta).unwrap())
            }
            Step::Assistant {
                blocks,
                parent,
                api_error,
            } => {
                let (n, _) = t
                    .write_from_agent(task, |n| {
                        let mut events = vec![];
                        let mut metas = ItemMetas::new();
                        if let Some(code) = api_error {
                            let all: Vec<&str> = blocks
                                .iter()
                                .filter_map(|b| match b {
                                    Text(t) => Some(*t),
                                    _ => None,
                                })
                                .collect();
                            events.push(added(with_parent(
                                json!({"id": format!("legacy:{n}"), "type": "notice", "level": "error", "text": all.join("\n"), "code": code}),
                                *parent,
                            )));
                            return AgentWrite { events, metas };
                        }
                        for (i, b) in blocks.iter().enumerate() {
                            let item = match b {
                                Text(text) if !text.trim().is_empty() => Some(
                                    json!({"id": format!("legacy:{n}:{i}"), "type": "assistant_message", "text": text}),
                                ),
                                Thinking(text) if !text.trim().is_empty() => Some(
                                    json!({"id": format!("legacy:{n}:{i}"), "type": "reasoning", "text": text}),
                                ),
                                Call(id, name, input) => {
                                    let mut v = tool_fields(name);
                                    v["id"] = json!(id);
                                    v["type"] = json!("tool_call");
                                    v["input"] = input.clone();
                                    v["status"] = json!("running");
                                    metas.insert(
                                        (*id).to_owned(),
                                        ItemMeta {
                                            session: Some("s1".into()),
                                            ..Default::default()
                                        },
                                    );
                                    Some(v)
                                }
                                _ => None,
                            };
                            if let Some(item) = item {
                                events.push(added(with_parent(item, *parent)));
                            }
                        }
                        AgentWrite { events, metas }
                    })
                    .unwrap();
                let texts: Vec<&str> = blocks
                    .iter()
                    .filter_map(|b| match b {
                        Text(t) if !t.trim().is_empty() => Some(*t),
                        _ => None,
                    })
                    .collect();
                if parent.is_none() && !texts.is_empty() {
                    *said = Some(texts.join("\n"));
                }
                Some(n)
            }
            Step::Results(list) => {
                let events = list
                    .iter()
                    .map(|(id, content, is_error)| {
                        event(json!({"type": "item.updated", "item_id": id,
                            "patch": {"status": if *is_error { "failed" } else { "completed" }, "result": {"content": content}}}))
                    })
                    .collect();
                t.append_from_agent(task, events, ItemMetas::new()).unwrap();
                None
            }
            Step::Started(call, job) => {
                t.append_from_agent(
                    task,
                    vec![event(
                        json!({"type": "item.updated", "item_id": call, "patch": {"kind": "subagent", "subagent": {"status": "running"}}}),
                    )],
                    ItemMetas::from([(
                        (*call).to_owned(),
                        ItemMeta {
                            session: Some("s1".into()),
                            subagent_task: Some((*job).into()),
                            ..Default::default()
                        },
                    )]),
                )
                .unwrap();
                None
            }
            Step::Done {
                text,
                subtype,
                is_error,
                interrupted,
                compact,
            } => {
                let before = said.take();
                let (n, _) = t
                    .write_from_agent(task, |n| {
                        let ok = subtype.unwrap_or("success") == "success" && !is_error;
                        let mut events: Vec<NewEvent> = vec![];
                        let mut metas = ItemMetas::new();
                        if let Some(result) = text
                            && ok
                            && !result.trim().is_empty()
                            && before.as_deref().map(str::trim) != Some(result.trim())
                        {
                            events.push(added(
                                json!({"id": format!("legacy:{n}:result"), "type": "assistant_message", "text": result, "metadata": {"from_result": true}}),
                            ));
                            metas.insert(
                                format!("legacy:{n}:result"),
                                ItemMeta {
                                    from_result: Some(true),
                                    ..Default::default()
                                },
                            );
                        }
                        let mut item = json!({"id": format!("legacy:{n}"), "type": "turn_result", "ok": ok});
                        if *interrupted {
                            item["interrupted"] = json!(true);
                        }
                        if !ok && (text.is_some() || !interrupted) {
                            item["error"] = json!(text.or(*subtype).unwrap_or("error"));
                        }
                        events.push(added(item));
                        metas.insert(
                            format!("legacy:{n}"),
                            ItemMeta {
                                result_text: text.map(str::to_owned),
                                compact: Some(*compact),
                                ..Default::default()
                            },
                        );
                        AgentWrite { events, metas }
                    })
                    .unwrap();
                Some(n)
            }
            Step::Question(question, metadata) => {
                let mut r = json!({"id": "", "type": "question", "questions": [{"id": "q", "question": question, "options": [{"label": "A"}]}]});
                if let Some(m) = metadata {
                    r["metadata"] = m.clone();
                }
                let n = t.open_request(task, request(r)).unwrap();
                questions.insert(question, format!("legacy:{n}"));
                Some(n)
            }
            Step::Answer(question, outcome) => {
                t.resolve_request(
                    task,
                    &questions[question],
                    serde_json::from_value(json!({"outcome": outcome})).unwrap(),
                )
                .unwrap();
                None
            }
            Step::Nothing => None,
        }
    }
}

fn replies(list: &[(Option<&str>, &str)], since: Option<&str>, earlier: usize) -> UserReplies {
    UserReplies {
        replies: list
            .iter()
            .map(|(a, u)| (a.map(str::to_owned), (*u).to_owned()))
            .collect(),
        since: since.map(str::to_owned),
        earlier,
    }
}

fn s(text: &str) -> Option<String> {
    Some(text.to_owned())
}

#[test]
fn what_the_agent_said_its_messages_text_results_and_api_errors() {
    let b = board();
    let r = &b.readers;
    let (id, _) = b.history(&[
        user_with(
            "start",
            UserMessageMeta {
                auto: true,
                start: true,
                ..Default::default()
            },
        ),
        assistant(vec![
            Text("Looking."),
            Call("t1", "Bash", json!({"command": "ls"})),
            Text("Found it."),
        ]),
        Step::Results(vec![("t1", "a\nb", false)]),
        // A thinking block and a whitespace text block say nothing.
        assistant(vec![Thinking("hmm"), Text("  "), Text("Done: two files.")]),
        done(Some("Done: two files.")),
        user("And now?"),
        assistant(vec![Text("Working on it.")]),
        // A result that says what no message did.
        done(Some("All finished.")),
    ]);
    assert_eq!(r.last_assistant_text(&id).unwrap(), s("All finished."));
    assert_eq!(r.said_since_asked(&id).unwrap(), s("All finished."));
    assert_eq!(
        r.user_replies(&id, None).unwrap(),
        replies(
            &[(Some("Done: two files."), "And now?")],
            Some("Working on it."),
            0
        )
    );
    // A message's text blocks, joined.
    let (joined, _) = b.history(&[
        user("go"),
        assistant(vec![
            Text("one"),
            Call("t1", "Read", json!({"file_path": "/x"})),
            Text("two"),
        ]),
    ]);
    assert_eq!(r.last_assistant_text(&joined).unwrap(), s("one\ntwo"));
    // An API error in the agent's place.
    let (limited, _) = b.history(&[
        user("go"),
        assistant(vec![Text("Before.")]),
        Step::Assistant {
            blocks: vec![Text("You've hit your limit.")],
            parent: None,
            api_error: Some("rate_limit"),
        },
    ]);
    assert_eq!(
        r.last_assistant_text(&limited).unwrap(),
        s("You've hit your limit.")
    );
    assert_eq!(
        r.user_replies(&limited, None).unwrap(),
        replies(&[(None, "go")], Some("You've hit your limit."), 0)
    );
    // Nothing since it was asked.
    let (asked, _) = b.history(&[
        assistant(vec![Text("Earlier.")]),
        user_with("Summarize?", auto()),
    ]);
    assert_eq!(r.said_since_asked(&asked).unwrap(), None);
    assert_eq!(r.last_assistant_text(&asked).unwrap(), s("Earlier."));
    // An empty thread, and an error result with no text.
    assert_eq!(r.last_assistant_text(&b.history(&[]).0).unwrap(), None);
    let (failed, _) = b.history(&[
        user("go"),
        assistant(vec![Text("Trying.")]),
        Step::Done {
            text: None,
            subtype: Some("error_during_execution"),
            is_error: true,
            interrupted: false,
            compact: false,
        },
    ]);
    assert_eq!(r.said_since_asked(&failed).unwrap(), s("Trying."));
    // HA-218: a routine's report (an error notice for a failed run) is the board's, not the agent's.
    let (reported, _) = b.history(&[user("go"), assistant(vec![Text("Mine.")])]);
    b.threads
        .append_from_agent(
            &reported,
            vec![added(
                json!({"id": "legacy:99", "type": "notice", "level": "error", "code": "routine_report", "text": "It broke", "metadata": {"outcome": "failed"}}),
            )],
            ItemMetas::new(),
        )
        .unwrap();
    assert_eq!(r.last_assistant_text(&reported).unwrap(), s("Mine."));
}

fn telegram_steps() -> Vec<Step> {
    vec![
        user("go"),
        assistant(vec![
            Text("Looking."),
            Call("t1", "Bash", json!({"command": "ls"})),
            Text("Found it."),
        ]),
        Step::Results(vec![("t1", "a", false)]),
        // A result with no text: the turn's last message is its reply.
        done(None),
        // A turn that said nothing doesn't say the one before's again.
        Step::Nothing,
        done(Some("")),
        user("And?"),
        assistant(vec![Text("Thinking.")]),
        // A result that says what no message did.
        done(Some("All finished.")),
        user_with("Compact", auto()),
        Step::Done {
            text: Some(""),
            subtype: None,
            is_error: false,
            interrupted: false,
            compact: true,
        },
        user("Again"),
        assistant(vec![Text("Partly.")]),
        Step::Done {
            text: None,
            subtype: Some("error_during_execution"),
            is_error: true,
            interrupted: false,
            compact: false,
        },
        user("Stop?"),
        Step::Done {
            text: None,
            subtype: None,
            is_error: false,
            interrupted: true,
            compact: false,
        },
        user("Late"),
        assistant(vec![Text("After the turn.")]),
    ]
}

#[test]
fn telegrams_what_the_agent_said_in_a_turn_and_how_the_latest_turn_ended() {
    let b = board();
    let r = &b.readers;
    let steps = telegram_steps();
    let (id, numbers) = b.history(&steps);
    let ends: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| matches!(s, Step::Done { .. }).then_some(i))
        .collect();
    let end_numbers: Vec<WriteNo> = ends.iter().map(|i| numbers[*i].unwrap()).collect();
    let said: Vec<Option<String>> = end_numbers
        .iter()
        .map(|n| r.said_in_turn(&id, *n).unwrap())
        .collect();
    assert_eq!(
        said,
        [
            s("Looking.\nFound it."),
            None,
            s("All finished."),
            None,
            s("Partly."),
            None
        ]
    );
    // No such turn's end, and a write that is not one.
    assert_eq!(r.said_in_turn(&id, 99999).unwrap(), None);
    assert_eq!(r.said_in_turn(&id, numbers[0].unwrap()).unwrap(), None);
    // The latest: an interrupted turn, then each before it as the latest.
    assert_eq!(
        r.last_turn_end(&id).unwrap(),
        Some((end_numbers[5], TurnEnd::Failed))
    );
    for (n, end) in [
        (4, TurnEnd::Failed),
        (3, TurnEnd::Compact),
        (2, TurnEnd::Reply),
        (0, TurnEnd::Reply),
    ] {
        let all = telegram_steps();
        let cut: Vec<Step> = all.into_iter().take(ends[n] + 1).collect();
        let (task, _) = b.history(&cut);
        assert_eq!(
            r.last_turn_end(&task).unwrap().map(|e| e.1),
            Some(end),
            "end {n}"
        );
    }
    assert_eq!(r.last_turn_end(&b.history(&[user("go")]).0).unwrap(), None);
}

#[test]
fn the_users_replies_their_own_words_with_what_the_agent_said_before_each_and_limits() {
    let b = board();
    let r = &b.readers;
    let (id, _) = b.history(&[
        user_with(
            "Start working on this task.",
            UserMessageMeta {
                auto: true,
                start: true,
                ..Default::default()
            },
        ),
        assistant(vec![Text("Which colour?")]),
        user("Blue."),
        assistant(vec![Text("And the size?")]),
        // Other agents' messages, and the board's, aren't the user's.
        user_with(
            "From another agent",
            UserMessageMeta {
                from_agent: true,
                ..Default::default()
            },
        ),
        user_with("Review found issues", auto()),
        assistant(vec![Text("Fixed.")]),
        user_with(
            "[agent] note\n\nLarge.",
            UserMessageMeta {
                user_text: Some("  Large.  ".into()),
                ..Default::default()
            },
        ),
        user("Also round corners."),
        assistant(vec![Text("Will do.")]),
    ]);
    assert_eq!(
        r.user_replies(&id, None).unwrap(),
        replies(
            &[
                (Some("Which colour?"), "Blue."),
                (Some("Fixed."), "Large."),
                (None, "Also round corners.")
            ],
            Some("Will do."),
            0
        )
    );
    assert_eq!(
        r.user_replies(&id, Some(1)).unwrap(),
        replies(&[(None, "Also round corners.")], Some("Will do."), 2)
    );
    assert_eq!(
        r.user_replies(&id, Some(2)).unwrap(),
        replies(
            &[(Some("Fixed."), "Large."), (None, "Also round corners.")],
            Some("Will do."),
            1
        )
    );
}

#[test]
fn reads_a_long_thread_back_as_far_as_it_needs() {
    let b = board();
    let r = &b.readers;
    // More than the first read: the agent's message is far behind the user's replies.
    let mut steps = vec![user("first"), assistant(vec![Text("Long ago.")])];
    for i in 0..150 {
        steps.push(user_with(
            &format!("From an agent {i}"),
            UserMessageMeta {
                from_agent: true,
                ..Default::default()
            },
        ));
    }
    steps.push(user("Mine."));
    let (id, _) = b.history(&steps);
    assert_eq!(
        r.user_replies(&id, None).unwrap(),
        replies(&[(None, "first"), (Some("Long ago."), "Mine.")], None, 0)
    );
    assert_eq!(
        r.user_replies(&id, Some(1)).unwrap(),
        replies(&[(Some("Long ago."), "Mine.")], None, 1)
    );
    assert_eq!(r.last_assistant_text(&id).unwrap(), s("Long ago."));
}

#[test]
fn tool_calls_subagents_who_wrote_questions_and_reports() {
    let b = board();
    let r = &b.readers;
    let (id, numbers) = b.history(&[
        user("go"),
        assistant(vec![
            Call("t1", "Bash", json!({"command": "ls"})),
            Call("a1", "Agent", json!({"description": "look"})),
            Call("m1", "mcp__gh__pr_view", json!({"n": 1})),
        ]),
        Step::Results(vec![("t1", "out", false), ("m1", "nope", true)]),
        Step::Started("a1", "job-1"),
        Step::Question("Which?", Some(json!({"call_id": "call-7"}))),
        user_with("auto", auto()),
        Step::Question("Other?", None),
        Step::Answer("Other?", "answer"),
    ]);
    let calls = r.tool_calls_since(&id, None).unwrap();
    assert_eq!(
        calls.iter().map(|c| c.call.clone()).collect::<Vec<_>>(),
        vec![
            json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}),
            json!({"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "look"}}),
            json!({"type": "tool_use", "id": "m1", "name": "mcp__gh__pr_view", "input": {"n": 1}}),
        ]
    );
    assert_eq!(
        calls[2].result,
        Some(
            json!({"type": "tool_result", "tool_use_id": "m1", "content": "nope", "is_error": true})
        )
    );
    assert!(r.tool_calls_since(&id, Some(&at(5))).unwrap().is_empty());
    assert_eq!(
        r.tool_use(&id, "m1").unwrap(),
        Some(("mcp__gh__pr_view".into(), json!({"n": 1})))
    );
    assert_eq!(r.subagent_call(&id, None, Some("job-1")).unwrap(), s("a1"));
    assert_eq!(r.subagent_call(&id, Some("a1"), None).unwrap(), s("a1"));
    assert_eq!(r.subagent_call(&id, Some("t1"), None).unwrap(), None);
    assert_eq!(r.subagent_call(&id, None, Some("nope")).unwrap(), None);
    // Who wrote: the board's message isn't the user's.
    assert!(!r.user_wrote_since(&id, &at(1)).unwrap());
    assert!(
        r.user_wrote_since(&id, &at(0)).unwrap() || r.user_last_wrote(&id).unwrap() == Some(at(0))
    );
    assert_eq!(r.user_last_wrote(&id).unwrap(), Some(at(0)));
    assert!(r.user_messaged_since(&id, &at(5)).unwrap());
    assert!(!r.user_messaged_since(&id, &at(6)).unwrap());
    // The conversation moved on after the first question, not after the second.
    let first_q = numbers[4].unwrap();
    assert!(r.moved_on(&id, first_q).unwrap());
    assert!(!r.moved_on(&id, numbers[6].unwrap()).unwrap());
    assert_eq!(r.first_user_message(&id).unwrap(), numbers[0]);
    assert_eq!(
        r.user_message(&id, numbers[5].unwrap())
            .unwrap()
            .unwrap()
            .auto,
        Some(true)
    );
    assert_eq!(r.last_user_message(&id).unwrap().unwrap().text, "auto");
    // The open questions, and whether a call asked one.
    let open = r.open_questions(&id).unwrap();
    assert_eq!(
        open.iter().map(|q| q.write_no).collect::<Vec<_>>(),
        [first_q]
    );
    assert!(r.asked(&id, "call-7").unwrap());
    assert!(!r.asked(&id, "call-8").unwrap());
    // The routines' reports not read yet.
    let reports = b.history(&[]).0;
    b.threads
        .append_from_agent(
            &reports,
            [(1, false), (2, true), (3, false)]
                .map(|(n, read)| {
                    added(json!({"id": format!("legacy:{n}"), "type": "notice", "level": "info", "code": "routine_report",
                        "text": format!("report {n}"), "metadata": {"outcome": "reported", "read": read}}))
                })
                .to_vec(),
            ItemMetas::new(),
        )
        .unwrap();
    let unread: Vec<String> = r
        .unread_reports(&reports)
        .unwrap()
        .into_iter()
        .map(|n| n.text)
        .collect();
    assert_eq!(unread, ["report 1", "report 3"]);
    // Prompt analytics: the profile's user messages in a time range.
    let between = r.user_messages_between("p", &at(0), &at(6)).unwrap();
    let mine: Vec<&str> = between
        .iter()
        .filter(|(_, task, _)| *task == id)
        .map(|(_, _, m)| m.text.as_str())
        .collect();
    assert_eq!(mine, ["go", "auto"]);
}
