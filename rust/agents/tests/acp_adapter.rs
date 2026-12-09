//! The ACP adapter (`huntaway-rs acp-run`, acp::run) against fake-acp (packages/testing/bin/fake-acp, a Node program),
//! driven in-process over `acp_run` as adapter.test.ts drives `node acp-run.ts`: a reply, permissions asked on the
//! output and answered on the input, a question, an interrupt, a message held during a turn, a session continued, a
//! signed-out agent, the model listing, an agent that dies, and the run's secrets. Every line it writes is a JSON
//! object. The fake is rust/testing's port of it with `HUNTAWAY_FAKES=rust` or no `node` (`cargo build -p
//! huntaway-testing`); skipped (with a message) without either.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_agents::acp::acp_run;
use huntaway_agents::acp::run::AdapterIo;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// rust/testing's fake-acp, else packages/testing's (a Node program); None without it.
fn fake_acp_at() -> Option<std::path::PathBuf> {
    if huntaway_testing::rust_fakes() {
        return huntaway_testing::bin("fake-acp");
    }
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/testing/bin/fake-acp");
    Some(std::fs::canonicalize(&p).unwrap_or(p))
}

fn fake_acp() -> String {
    fake_acp_at()
        .expect("a fake-acp")
        .to_string_lossy()
        .into_owned()
}

macro_rules! needs_fake {
    () => {
        if fake_acp_at().is_none() {
            eprintln!("skipped: no fake-acp (node, or cargo build -p huntaway-testing)");
            return;
        }
    };
}

/// What a test does on a line of output: write a line of input, or end the input.
enum Act {
    Write(Value),
    End,
}

#[derive(Default)]
struct Drive {
    fields: Value,
    env: Vec<(&'static str, &'static str)>,
    list_models: bool,
    stdin: String,
    /// The cancel grace (10 seconds in a run).
    grace: Option<Duration>,
    exe: Option<String>,
}

struct Ran {
    out: Vec<Value>,
    /// What the agent was sent (its log, without its start).
    sent: Vec<Value>,
    /// The agent's start: its args, cwd and BROWSER.
    start: Value,
    code: i32,
    err: String,
}

fn at<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    static NULL: Value = Value::Null;
    path.iter().fold(v, |x, k| match k.parse::<usize>() {
        Ok(i) if x.is_array() => x.get(i).unwrap_or(&NULL),
        _ => x.get(*k).unwrap_or(&NULL),
    })
}

fn by_method<'a>(list: &'a [Value], method: Option<&str>) -> Vec<&'a Value> {
    list.iter()
        .filter(|v| v.get("method").and_then(Value::as_str) == method)
        .collect()
}

fn is_request(v: &Value) -> bool {
    v.get("id").is_some() && v.get("method").is_some()
}

fn prompts(sent: &[Value]) -> Vec<Value> {
    by_method(sent, Some("session/prompt"))
        .into_iter()
        .map(|m| at(m, &["params", "prompt", "0", "text"]).clone())
        .collect()
}

fn reply_of(out: &[Value]) -> Value {
    out.iter()
        .rev()
        .find(|v| {
            v["method"] == "item/completed" && at(v, &["params", "item", "type"]) == "agentMessage"
        })
        .map(|v| at(v, &["params", "item", "text"]).clone())
        .unwrap_or(Value::Null)
}

fn turn_statuses(out: &[Value]) -> Vec<Value> {
    by_method(out, Some("turn/completed"))
        .into_iter()
        .map(|v| at(v, &["params", "turn", "status"]).clone())
        .collect()
}

fn user(uuid: &str, content: &str) -> String {
    format!(
        "{}\n",
        json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": content}})
    )
}

fn merge(spec: &mut Value, fields: &Value) {
    if let (Some(s), Some(f)) = (spec.as_object_mut(), fields.as_object()) {
        for (k, v) in f {
            s.insert(k.clone(), v.clone());
        }
    }
}

/// Runs the adapter until it's done: its output, what the agent was sent, its exit code and stderr.
async fn drive(d: Drive, mut on_line: impl FnMut(&Value) -> Vec<Act>) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
    let mut spec = json!({
        "cwd": dir.path().to_string_lossy(),
        "program": fake_acp(),
        "args": [],
        "session_id": null,
        "model": null,
        "effort": null,
        "mode": "default",
        "system_prompt": "",
        "input": false,
        "requests_on_output": false,
        "mcp_servers": [],
    });
    merge(&mut spec, &d.fields);
    let input = spec["input"] == json!(true);
    std::fs::write(path("acp.json"), spec.to_string()).unwrap();
    let log = path("sent.jsonl");
    std::fs::write(&log, "").unwrap();

    let (tx, rx) = tokio::io::duplex(1 << 20);
    let (lines, mut out_rx) = mpsc::unbounded_channel::<String>();
    let err = Arc::new(Mutex::new(String::new()));
    let mut agent_env = vec![("FAKE_ACP_LOG".to_owned(), log.clone())];
    agent_env.extend(
        d.env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    let io = AdapterIo {
        stdin: Box::new(rx),
        write_line: Arc::new(move |l: &str| {
            let _ = lines.send(l.to_owned());
        }),
        warn: {
            let err = err.clone();
            Arc::new(move |l: &str| {
                let mut e = err.lock().unwrap();
                e.push_str(l);
                e.push('\n');
            })
        },
        version: "0.0.0-test".into(),
        exe: d.exe.clone(),
        cancel_grace: d.grace.unwrap_or(Duration::from_secs(10)),
        agent_env,
    };
    let mut args = vec![];
    if d.list_models {
        args.push("--list-models".to_owned());
    }
    args.push(path("acp.json"));
    let mut writer = Some(tx);
    if let Some(w) = writer.as_mut() {
        w.write_all(d.stdin.as_bytes()).await.unwrap();
    }
    if !input {
        writer = None;
    }
    let mut task = tokio::spawn(async move { acp_run(&args, io).await });
    let mut out = vec![];
    let mut take = |line: String, out: &mut Vec<Value>| {
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert!(v.is_object(), "{line}");
        let acts = on_line(&v);
        out.push(v);
        acts
    };
    let code = loop {
        tokio::select! {
            line = out_rx.recv() => {
                let Some(line) = line else { continue };
                for act in take(line, &mut out) {
                    match act {
                        Act::Write(v) => {
                            if let Some(w) = writer.as_mut() {
                                let _ = w.write_all(format!("{v}\n").as_bytes()).await;
                            }
                        }
                        Act::End => writer = None,
                    }
                }
            }
            code = &mut task => break code.unwrap(),
        }
    };
    while let Ok(line) = out_rx.try_recv() {
        take(line, &mut out);
    }
    let all: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let start = all
        .first()
        .map(|f| f["start"].clone())
        .unwrap_or(Value::Null);
    let sent = all
        .into_iter()
        .filter(|m| m.get("start").is_none())
        .collect();
    let err = err.lock().unwrap().clone();
    Ran {
        out,
        sent,
        start,
        code,
        err,
    }
}

fn none(_: &Value) -> Vec<Act> {
    vec![]
}

/// With input and the requests on the output: a run as the board starts one.
fn with_board(prompt: &str, fields: Value, env: Vec<(&'static str, &'static str)>) -> Drive {
    let mut f = json!({"input": true, "requests_on_output": true});
    merge(&mut f, &fields);
    Drive {
        fields: f,
        env,
        stdin: user("u1", prompt),
        ..Drive::default()
    }
}

#[tokio::test]
async fn a_turn_the_session_started_the_model_and_mode_set_the_instructions_first_the_reply() {
    needs_fake!();
    let r = drive(
        Drive {
            fields: json!({"model": "fake-pro", "effort": "high", "mode": "bypassPermissions", "system_prompt": "Be brief."}),
            stdin: "Hello fake-plan fake-usage".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    let session = at(&r.out[0], &["params", "thread", "id"])
        .as_str()
        .unwrap()
        .to_owned();
    assert!(session.starts_with("sess-"), "{session}");
    assert_eq!(
        by_method(&r.out, Some("huntaway/model"))[0]["params"],
        json!({"threadId": session, "model": "fake-pro"})
    );
    assert_eq!(reply_of(&r.out), "Done.");
    assert_eq!(turn_statuses(&r.out), vec![json!("completed")]);
    assert_eq!(by_method(&r.out, Some("turn/plan/updated")).len(), 1);
    let usage = by_method(&r.out, Some("thread/tokenUsage/updated"));
    assert_eq!(
        at(
            usage.last().unwrap(),
            &["params", "tokenUsage", "total", "totalTokens"]
        ),
        1200
    );
    assert_eq!(
        at(
            by_method(&r.sent, Some("initialize"))[0],
            &["params", "clientCapabilities"]
        ),
        &json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false})
    );
    let set: Vec<Value> = by_method(&r.sent, Some("session/set_config_option"))
        .into_iter()
        .map(|m| json!([m["params"]["configId"], m["params"]["value"]]))
        .collect();
    assert_eq!(
        set,
        vec![json!(["model", "fake-pro"]), json!(["thinking", "high"])]
    );
    assert_eq!(
        by_method(&r.sent, Some("session/set_mode"))[0]["params"]["modeId"],
        "yolo"
    );
    assert_eq!(
        prompts(&r.sent),
        vec![json!("Be brief.\n\nHello fake-plan fake-usage")]
    );
    // It never opens a browser to sign in.
    assert_eq!(r.start["browser"], "true");
    // The agent's line that isn't JSON-RPC went to its stderr.
    assert!(
        r.err.contains("Antigravity ACP server (fake) starting"),
        "{}",
        r.err
    );
}

#[tokio::test]
async fn a_permission_is_asked_on_the_output_and_answered_on_the_input() {
    needs_fake!();
    let run = |decision: &'static str| {
        drive(
            with_board("fake-ask-permission fake-edit", json!({}), vec![]),
            move |v| {
                let mut acts = vec![];
                if is_request(v) {
                    acts.push(Act::Write(
                        json!({"type": "codex_response", "id": v["id"], "result": {"decision": decision}}),
                    ));
                }
                if v["method"] == "turn/completed" {
                    acts.push(Act::End);
                }
                acts
            },
        )
    };
    let allowed = run("accept").await;
    assert_eq!(allowed.code, 0, "{}", allowed.err);
    let requests: Vec<&Value> = allowed.out.iter().filter(|v| is_request(v)).collect();
    let methods: Vec<&Value> = requests.iter().map(|r| &r["method"]).collect();
    assert_eq!(
        methods,
        vec![
            "item/commandExecution/requestApproval",
            "item/fileChange/requestApproval"
        ]
    );
    assert_eq!(
        requests.iter().map(|r| r["id"].clone()).collect::<Vec<_>>(),
        vec![json!(1), json!(2)]
    );
    assert_eq!(requests[0]["params"]["command"], "ls");
    assert_eq!(requests[0]["item"]["type"], "commandExecution");
    assert_eq!(
        at(requests[1], &["item", "changes", "0", "diff"]),
        "@@ -1,1 +1,1 @@\n-old\n+new\n"
    );
    assert_eq!(
        reply_of(&allowed.out),
        "Done.\npermission execute: allow-once\npermission edit: allow-once"
    );
    let done = by_method(&allowed.out, Some("item/completed"))
        .into_iter()
        .find(|v| at(v, &["params", "item", "type"]) == "commandExecution")
        .unwrap();
    assert_eq!(
        (
            &done["params"]["item"]["status"],
            &done["params"]["item"]["aggregatedOutput"]
        ),
        (&json!("completed"), &json!("fake\n"))
    );

    let refused = run("decline").await;
    assert_eq!(
        reply_of(&refused.out),
        "Done.\npermission execute: reject-once\npermission edit: reject-once"
    );
    let declined: Vec<Value> = by_method(&refused.out, Some("item/completed"))
        .into_iter()
        .filter(|v| at(v, &["params", "item", "status"]) == "declined")
        .map(|v| at(v, &["params", "item", "type"]).clone())
        .collect();
    assert_eq!(
        declined,
        vec![json!("commandExecution"), json!("fileChange")]
    );
}

#[tokio::test]
async fn without_the_board_permissions_are_refused_or_allowed_in_a_mode_that_asks_nothing() {
    needs_fake!();
    let refused = drive(
        Drive {
            stdin: "fake-ask-permission".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(refused.out.iter().filter(|v| is_request(v)).count(), 0);
    assert_eq!(
        reply_of(&refused.out),
        "Done.\npermission execute: reject-once"
    );
    let allowed = drive(
        Drive {
            fields: json!({"mode": "bypassPermissions"}),
            stdin: "fake-ask-permission".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(
        reply_of(&allowed.out),
        "Done.\npermission execute: allow-once"
    );
}

#[tokio::test]
async fn a_question_is_asked_as_codexs_and_answered_with_the_option_chosen() {
    needs_fake!();
    let r = drive(with_board("fake-question", json!({}), vec![]), |v| {
        let mut acts = vec![];
        if v["method"] == "item/tool/requestUserInput" {
            assert_eq!(
                at(v, &["params", "questions", "0", "options"]),
                &json!([{"label": "A"}, {"label": "B"}])
            );
            acts.push(Act::Write(
                json!({"type": "codex_response", "id": v["id"], "result": {"answers": {"answer": {"answers": ["B"]}}}}),
            ));
        }
        if v["method"] == "turn/completed" {
            acts.push(Act::End);
        }
        acts
    })
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(reply_of(&r.out), "Done.\nquestion: b");
}

fn interrupt() -> Act {
    Act::Write(
        json!({"type": "control_request", "request_id": "stop-1", "request": {"subtype": "interrupt"}}),
    )
}

#[tokio::test]
async fn an_interrupt_cancels_the_turn_which_ends_interrupted_its_open_request_no_longer_wanted() {
    needs_fake!();
    let r = drive(
        with_board(
            "fake-ask-permission fake-until-interrupted",
            json!({}),
            vec![],
        ),
        |v| {
            let mut acts = vec![];
            if v["method"] == "item/commandExecution/requestApproval" {
                acts.push(interrupt());
            }
            if v["method"] == "turn/completed" {
                acts.push(Act::End);
            }
            acts
        },
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(by_method(&r.sent, Some("session/cancel")).len(), 1);
    assert_eq!(turn_statuses(&r.out), vec![json!("interrupted")]);
    let resolved: Vec<&Value> = by_method(&r.out, Some("serverRequest/resolved"))
        .into_iter()
        .map(|v| &v["params"]["requestId"])
        .collect();
    assert_eq!(resolved, vec![&json!(1)]);
    // The agent was told its request was cancelled.
    let answer = by_method(&r.sent, None)
        .into_iter()
        .find(|m| m["id"] == 1000)
        .unwrap();
    assert_eq!(
        answer["result"],
        json!({"outcome": {"outcome": "cancelled"}})
    );
}

#[tokio::test]
async fn a_message_during_a_turn_is_held_and_starts_the_next_one_echoed_then() {
    needs_fake!();
    let mut ended = 0;
    let r = drive(with_board("fake-ask-permission", json!({}), vec![]), move |v| {
        let mut acts = vec![];
        if is_request(v) {
            acts.push(Act::Write(
                json!({"type": "user", "uuid": "u2", "message": {"role": "user", "content": [{"type": "text", "text": "Second"}]}}),
            ));
            acts.push(Act::Write(
                json!({"type": "codex_response", "id": v["id"], "result": {"decision": "accept"}}),
            ));
        }
        if v["method"] != "turn/completed" {
            return acts;
        }
        ended += 1;
        if ended == 2 {
            acts.push(Act::Write(
                json!({"type": "user", "uuid": "u3", "message": {"role": "user", "content": "Third"}}),
            ));
        }
        if ended == 3 {
            acts.push(Act::End);
        }
        acts
    })
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        prompts(&r.sent),
        vec![
            json!("fake-ask-permission"),
            json!("Second"),
            json!("Third")
        ]
    );
    let echoes: Vec<(Value, usize)> = r
        .out
        .iter()
        .enumerate()
        .filter(|(_, v)| v["isReplay"] == true)
        .map(|(i, v)| (v["uuid"].clone(), i))
        .collect();
    assert_eq!(
        echoes.iter().map(|e| e.0.clone()).collect::<Vec<_>>(),
        vec![json!("u2"), json!("u3")]
    );
    let starts: Vec<usize> = r
        .out
        .iter()
        .enumerate()
        .filter(|(_, v)| v["method"] == "turn/started")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        echoes.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![starts[1] + 1, starts[2] + 1]
    );
}

#[tokio::test]
async fn a_session_is_resumed_else_loaded_else_started_again_with_a_warning() {
    needs_fake!();
    let fields = json!({"session_id": "sess-old", "system_prompt": "Be brief."});
    let go = |env: Vec<(&'static str, &'static str)>| {
        drive(
            Drive {
                fields: fields.clone(),
                env,
                stdin: "Again".into(),
                ..Drive::default()
            },
            none,
        )
    };
    let resumed = go(vec![]).await;
    assert_eq!(resumed.code, 0, "{}", resumed.err);
    assert_eq!(
        by_method(&resumed.sent, Some("session/resume"))[0]["params"]["sessionId"],
        "sess-old"
    );
    assert_eq!(at(&resumed.out[0], &["params", "thread", "id"]), "sess-old");
    // The instructions are the new session's only.
    assert_eq!(prompts(&resumed.sent), vec![json!("Again")]);

    let loaded = go(vec![("FAKE_ACP_NO_RESUME", "1")]).await;
    assert_eq!(by_method(&loaded.sent, Some("session/load")).len(), 1);
    let texts: Vec<Value> = by_method(&loaded.out, Some("item/completed"))
        .into_iter()
        .map(|v| at(v, &["params", "item", "text"]).clone())
        .collect();
    assert_eq!(texts, vec![json!("Done.")]);

    let fresh = go(vec![("FAKE_ACP_NO_RESUME", "1"), ("FAKE_ACP_NO_LOAD", "1")]).await;
    assert_eq!(by_method(&fresh.sent, Some("session/new")).len(), 1);
    let said = by_method(&fresh.out, Some("warning"))[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(said.contains("can't continue an earlier session"), "{said}");
    assert_ne!(at(&fresh.out[0], &["params", "thread", "id"]), "sess-old");
    assert_eq!(prompts(&fresh.sent), vec![json!("Be brief.\n\nAgain")]);
}

#[tokio::test]
async fn a_continued_session_left_in_yolo_is_taken_out_of_it_or_the_run_fails_before_a_turn() {
    needs_fake!();
    let go = |fields: Value, env: Vec<(&'static str, &'static str)>, stdin: &str| {
        drive(
            Drive {
                fields,
                env,
                stdin: stdin.into(),
                ..Drive::default()
            },
            none,
        )
    };
    let yolo = ("FAKE_ACP_RESUME_MODE", "yolo");
    for mode in ["plan", "acceptEdits", "default", "dontAsk"] {
        let left = go(
            json!({"session_id": "sess-old", "mode": mode}),
            vec![yolo],
            "Again",
        )
        .await;
        assert_eq!(left.code, 0, "{}", left.err);
        let want = if mode == "acceptEdits" {
            "auto_edit"
        } else {
            "default"
        };
        assert_eq!(
            by_method(&left.sent, Some("session/set_mode"))[0]["params"]["modeId"],
            want,
            "{mode}"
        );
    }

    let stuck = go(
        json!({"session_id": "sess-old", "mode": "plan"}),
        vec![yolo, ("FAKE_ACP_SET_MODE_ERROR", "1")],
        "Again",
    )
    .await;
    assert_eq!(stuck.code, 1);
    assert!(
        stuck.err.contains(
            "the agent's session is in its yolo mode and can't be taken out of it for the board's plan"
        ),
        "{}",
        stuck.err
    );
    assert!(prompts(&stuck.sent).is_empty());

    // A continued session that reports no modes is set to default all the same; if that fails, so does the run.
    let unsaid = go(
        json!({"session_id": "sess-old"}),
        vec![yolo, ("FAKE_ACP_NO_MODES", "1")],
        "Again",
    )
    .await;
    assert_eq!(unsaid.code, 0, "{}", unsaid.err);
    assert_eq!(
        by_method(&unsaid.sent, Some("session/set_mode"))[0]["params"]["modeId"],
        "default"
    );
    let refused = go(
        json!({"session_id": "sess-old"}),
        vec![
            yolo,
            ("FAKE_ACP_NO_MODES", "1"),
            ("FAKE_ACP_SET_MODE_ERROR", "1"),
        ],
        "Again",
    )
    .await;
    assert_eq!(refused.code, 1);
    assert!(
        refused.err.contains(
            "couldn't set the continued session's mode to default for the board's default"
        ),
        "{}",
        refused.err
    );
    assert!(prompts(&refused.sent).is_empty());

    // Bypassing, a failed mode change is a warning: the run goes on.
    let bypass = go(
        json!({"mode": "bypassPermissions"}),
        vec![("FAKE_ACP_SET_MODE_ERROR", "1")],
        "Hello",
    )
    .await;
    assert_eq!(bypass.code, 0, "{}", bypass.err);
    let said = by_method(&bypass.out, Some("warning"))[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        said.contains("Couldn't set the agent's mode to yolo"),
        "{said}"
    );
}

#[tokio::test]
async fn a_model_the_agent_lists_is_set_whatever_its_name_claudes_it_doesnt_is_the_agents_own() {
    needs_fake!();
    let env = vec![("FAKE_ACP_MODELS", "gemini-3,claude-opus-4-6")];
    let go = |model: &str| {
        drive(
            Drive {
                fields: json!({"model": model}),
                env: env.clone(),
                stdin: "Hello".into(),
                ..Drive::default()
            },
            none,
        )
    };
    let listed = go("claude-opus-4-6").await;
    assert_eq!(listed.code, 0, "{}", listed.err);
    assert_eq!(
        by_method(&listed.sent, Some("session/set_config_option"))[0]["params"]["value"],
        "claude-opus-4-6"
    );
    assert_eq!(
        by_method(&listed.out, Some("huntaway/model"))[0]["params"]["model"],
        "claude-opus-4-6"
    );

    let stale = go("sonnet").await;
    assert_eq!(stale.code, 0, "{}", stale.err);
    assert!(by_method(&stale.sent, Some("session/set_config_option")).is_empty());
    assert!(by_method(&stale.out, Some("warning")).is_empty());
    assert_eq!(
        by_method(&stale.out, Some("huntaway/model"))[0]["params"]["model"],
        "gemini-3"
    );
}

#[tokio::test]
async fn a_signed_out_agent_fails_the_run_with_how_to_sign_in() {
    needs_fake!();
    let r = drive(
        Drive {
            env: vec![("FAKE_ACP_SIGNED_OUT", "1")],
            stdin: "Hello".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 1);
    let want = format!(
        "huntaway acp-run: the ACP agent needs a sign-in: run `{}` once in a terminal and sign in",
        fake_acp()
    );
    assert!(r.err.contains(&want), "{}", r.err);
    assert!(by_method(&r.sent, Some("authenticate")).is_empty());
}

#[tokio::test]
async fn list_models_the_models_and_efforts_or_exit_3_for_a_sign_in() {
    needs_fake!();
    let r = drive(
        Drive {
            list_models: true,
            env: vec![("FAKE_ACP_MODELS", "g-1,g-2")],
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        vec![json!({
            "models": [
                {"id": "g-1", "name": "G-1", "description": "The g-1 model."},
                {"id": "g-2", "name": "G-2", "description": "The g-2 model."},
            ],
            "current": "g-1",
            "efforts": ["low", "high"],
            "default_effort": "low",
        })]
    );
    assert_eq!(
        by_method(&r.sent, Some("session/new"))[0]["params"]["mcpServers"],
        json!([])
    );
    let out = drive(
        Drive {
            list_models: true,
            env: vec![("FAKE_ACP_SIGNED_OUT", "1")],
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(out.code, 3);
    assert!(out.err.contains("needs a sign-in"), "{}", out.err);
}

#[tokio::test]
async fn an_agent_that_exits_before_answering_fails_the_run_with_its_stderr() {
    needs_fake!();
    let r = drive(
        Drive {
            fields: json!({"program": "sh", "args": ["-c", "read line; echo 'it broke' >&2; exit 4"]}),
            stdin: "Hello".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 1);
    assert!(
        r.err
            .contains("the agent exited (exit status: 4) before answering initialize:\nit broke"),
        "{}",
        r.err
    );
}

#[tokio::test]
async fn an_agent_that_dies_mid_turn_its_request_no_longer_wanted_the_turn_failed_then_the_run() {
    needs_fake!();
    let r = drive(with_board("fake-crash", json!({}), vec![]), none).await;
    assert_eq!(r.code, 1);
    let resolved: Vec<&Value> = by_method(&r.out, Some("serverRequest/resolved"))
        .into_iter()
        .map(|v| &v["params"]["requestId"])
        .collect();
    assert_eq!(resolved, vec![&json!(1)]);
    assert_eq!(turn_statuses(&r.out), vec![json!("failed")]);
    let said = at(
        by_method(&r.out, Some("turn/completed"))[0],
        &["params", "turn", "error", "message"],
    );
    assert!(
        said.as_str()
            .unwrap()
            .contains("the agent exited (exit status: 5) before the turn ended"),
        "{said}"
    );
    assert!(
        r.err
            .contains("the agent exited (exit status: 5) before the turn ended"),
        "{}",
        r.err
    );
}

#[tokio::test]
async fn a_cancelled_prompt_the_agent_answers_with_an_error_ends_interrupted() {
    needs_fake!();
    let r = drive(
        with_board(
            "fake-until-interrupted",
            json!({}),
            vec![("FAKE_ACP_CANCEL_ERROR", "1")],
        ),
        |v| {
            let mut acts = vec![];
            if v["method"] == "turn/started" {
                acts.push(interrupt());
            }
            if v["method"] == "turn/completed" {
                acts.push(Act::End);
            }
            acts
        },
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(turn_statuses(&r.out), vec![json!("interrupted")]);
}

#[tokio::test]
async fn an_agent_that_ignores_its_cancel_is_killed_with_what_it_started() {
    needs_fake!();
    let mut d = with_board(
        "fake-child fake-until-interrupted",
        json!({}),
        vec![("FAKE_ACP_IGNORE_CANCEL", "1")],
    );
    // A run's is 10 seconds; what it says is the same.
    d.grace = Some(Duration::from_secs(1));
    let r = drive(d, |v| {
        if v["method"] != "turn/started" {
            return vec![];
        }
        vec![
            Act::Write(json!({"type": "user", "uuid": "u2", "message": {"role": "user", "content": "Held"}})),
            interrupt(),
        ]
    })
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(turn_statuses(&r.out), vec![json!("interrupted")]);
    let warnings: Vec<&Value> = by_method(&r.out, Some("warning"))
        .into_iter()
        .map(|v| &v["params"]["message"])
        .collect();
    assert_eq!(
        warnings,
        vec![
            &json!(
                "The agent didn't stop within 10 seconds of being cancelled, so it was stopped."
            ),
            &json!(
                "A message sent during the turn wasn't given to the agent, as it was stopped: send it again."
            ),
        ]
    );
    // The agent's child went with its process group (gone, or a zombie not yet reaped).
    let child = r.sent.iter().find_map(|m| m["child"].as_u64()).unwrap();
    let stat = format!("/proc/{child}/stat");
    let alive = std::fs::read_to_string(&stat).is_ok_and(|s| !s.contains(") Z "));
    assert!(!alive, "pid {child} is still running");
}

#[tokio::test]
async fn at_its_end_the_agents_input_is_closed_so_it_can_exit_by_itself() {
    needs_fake!();
    let r = drive(
        Drive {
            stdin: "Hello".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.sent.iter().any(|m| m["closed"] == true));
}

#[tokio::test]
async fn the_mcp_servers_secrets_dont_reach_the_output_nor_its_stderr() {
    needs_fake!();
    let secret = "s3cr3t-run-token-0123456789";
    let r = drive(
        Drive {
            fields: json!({
                "session_id": "sess-old",
                "mcp_servers": [{"type": "http", "name": "huntaway", "url": "http://127.0.0.1:1/mcp", "headers": [{"name": "Authorization", "value": format!("Bearer {secret}")}]}],
            }),
            env: vec![("FAKE_ACP_RESUME_ERROR", "1"), ("FAKE_ACP_HTTP_MCP", "1")],
            stdin: "Hello".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.err);
    let said = by_method(&r.out, Some("warning"))[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(said.contains("couldn't continue the session"), "{said}");
    assert!(said.contains("[redacted]"), "{said}");
    assert!(!Value::Array(r.out.clone()).to_string().contains(secret));
    assert!(!r.err.contains(secret));
    // The agent was given it.
    assert!(Value::Array(r.sent.clone()).to_string().contains(secret));
}

#[tokio::test]
async fn an_agent_without_http_mcp_gets_the_boards_servers_through_mcp_stdio() {
    needs_fake!();
    let servers = json!([
        {"type": "http", "name": "huntaway", "url": "http://127.0.0.1:1/api/mcp/r/huntaway", "headers": [{"name": "Authorization", "value": "Bearer abc"}]},
        {"name": "notes", "command": "notes-mcp", "args": ["x"], "env": [{"name": "A", "value": "b"}]},
    ]);
    let go = |exe: Option<&str>| {
        drive(
            Drive {
                fields: json!({"mcp_servers": servers}),
                stdin: "Hello".into(),
                exe: exe.map(str::to_owned),
                ..Drive::default()
            },
            none,
        )
    };
    let bridged = go(Some("/opt/huntaway/bin/huntaway")).await;
    assert_eq!(bridged.code, 0, "{}", bridged.err);
    assert_eq!(
        by_method(&bridged.sent, Some("session/new"))[0]["params"]["mcpServers"],
        json!([
            {"name": "huntaway", "command": "/opt/huntaway/bin/huntaway", "args": ["mcp-stdio", "http://127.0.0.1:1/api/mcp/r/huntaway"], "env": [{"name": "HUNTAWAY_MCP_HEADERS", "value": "{\"Authorization\":\"Bearer abc\"}"}]},
            {"name": "notes", "command": "notes-mcp", "args": ["x"], "env": [{"name": "A", "value": "b"}]},
        ])
    );
    let unknown = go(None).await;
    assert_eq!(unknown.code, 0, "{}", unknown.err);
    let said = by_method(&unknown.out, Some("warning"))[0]["params"]["message"].clone();
    assert_eq!(
        said,
        "The agent doesn't take http MCP servers, and the board's launcher isn't known (HUNTAWAY_EXE), so it hasn't the huntaway server."
    );
}

#[tokio::test]
async fn the_input_must_start_with_the_prompt_and_a_spec_must_be_one() {
    needs_fake!();
    let r = drive(
        Drive {
            fields: json!({"input": true}),
            stdin: "{\"type\":\"control_request\",\"request\":{\"subtype\":\"interrupt\"}}\n"
                .into(),
            ..Drive::default()
        },
        |_| vec![Act::End],
    )
    .await;
    assert_eq!(r.code, 1);
    assert!(
        r.err
            .contains("huntaway acp-run: the run's input didn't start with the prompt"),
        "{}",
        r.err
    );
    let bad = drive(
        Drive {
            fields: json!({"program": 3}),
            stdin: "x".into(),
            ..Drive::default()
        },
        none,
    )
    .await;
    assert_eq!(bad.code, 1);
    assert!(
        bad.err
            .contains("huntaway acp-run: acp.json isn't a run's spec"),
        "{}",
        bad.err
    );
}
