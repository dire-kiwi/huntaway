//! The ACP driver against what the TypeScript's makes for the same input (tests/fixtures/acp/, recorded by
//! rust/agents/scripts/record-acp.mjs from apps/server/src/agents/acp): map.test.ts's runs and more, step by step (every
//! line as `JSON.stringify` writes it, what the agent is answered, whether a message decoded); session.ts over a set
//! of sessions; the pure helpers' tables; and acpLaunch's launches (the arguments, environment, prompt, mcp.json,
//! mcp-run.json and acp.json, key order included).

mod common;

use common::{fixture, same};
use huntaway_agents::acp::diff::unified_diff;
use huntaway_agents::acp::js::stringify;
use huntaway_agents::acp::launch::{AcpLaunchInput, acp_launch, acp_servers};
use huntaway_agents::acp::map::{
    AcpState, Answer, Decision, Pending, TurnEnd, answer_permission, ask_permission, end_turn,
    initial_state, model_line, outcome_for, rejected, resolved_line, settle, start_turn,
    thread_started, turn_tokens, update, warning,
};
use huntaway_agents::acp::protocol::{
    PromptUsage, decode, decode_initialize, decode_permission, decode_session, session_update,
};
use huntaway_agents::acp::queries::{models_from_listing, sign_in_reason};
use huntaway_agents::acp::run::input_of;
use huntaway_agents::acp::session::{
    asks_nothing, current_mode, current_model, effort_choice, full_access, mode_candidates,
    mode_choice, model_choice, model_list, reports_modes, with_config_options, with_model,
    with_value,
};
use huntaway_agents::acp::setup::{Redactor, agent_servers};
use huntaway_agents::acp::spec::{
    command_line, command_words, is_approved_mcp, server_from_json, spec_from_json,
};
use huntaway_agents::acp::usage::antigravity_limits;
use huntaway_agents::claude::launch::mcp_run_json;
use serde_json::{Value, json};

#[track_caller]
fn lines_are(ours: &[Value], theirs: &Value, what: &str) {
    let ours: Vec<String> = ours.iter().map(stringify).collect();
    let theirs: Vec<String> = theirs
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .map(|l| l.as_str().unwrap().to_owned())
        .collect();
    assert!(
        ours == theirs,
        "{what}\n ours: {}\ntheirs: {}",
        ours.join("\n       "),
        theirs.join("\n       ")
    );
}

#[track_caller]
fn json_is(ours: &Value, theirs: &Value, what: &str) {
    let (a, b) = (stringify(ours), stringify(theirs));
    assert!(a == b, "{what}\n ours: {a}\ntheirs: {b}");
}

fn turn_end(v: &Value) -> TurnEnd {
    match v["_tag"].as_str() {
        Some("Failed") => TurnEnd::Failed {
            message: v["message"].as_str().unwrap().into(),
        },
        _ => TurnEnd::Stopped {
            stop_reason: v["stopReason"].as_str().unwrap().into(),
            usage: decode::<Option<PromptUsage>>(&v["usage"]).unwrap(),
        },
    }
}

fn decision(s: &str) -> Decision {
    match s {
        "allow" => Decision::Allow,
        "allowAlways" => Decision::AllowAlways,
        _ => Decision::Reject,
    }
}

fn names(v: &Value) -> Vec<String> {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn every_run_of_the_mapping_is_the_typescripts() {
    let runs = fixture("acp/map.json");
    let runs = runs.as_array().unwrap();
    assert_eq!(runs.len(), 24);
    let mut steps = 0;
    for run in runs {
        let name = run["name"].as_str().unwrap();
        let mut state: AcpState = initial_state(
            run["seed"].as_str().unwrap(),
            run["thread"].as_str().unwrap(),
            names(&run["servers"]),
        );
        let mut pendings: Vec<Pending> = vec![];
        for (n, step) in run["steps"].as_array().unwrap().iter().enumerate() {
            steps += 1;
            let what = format!("{name}, step {n} ({})", step["op"]);
            match step["op"].as_str().unwrap() {
                "started" => lines_are(
                    &[
                        thread_started(&state),
                        model_line(&state, step["model"].as_str().unwrap_or("fake-pro")),
                    ],
                    &step["lines"],
                    &what,
                ),
                "warning" => lines_are(
                    &[warning(step["message"].as_str().unwrap())],
                    &step["lines"],
                    &what,
                ),
                "turn" => lines_are(&start_turn(&mut state), &step["lines"], &what),
                "settle" => lines_are(&settle(&mut state), &step["lines"], &what),
                "update" => {
                    let u = session_update(&step["update"]);
                    assert_eq!(
                        u.is_some(),
                        step["decoded"] == json!(true),
                        "{what}: decoded"
                    );
                    let lines = u.map(|u| update(&mut state, &u)).unwrap_or_default();
                    lines_are(&lines, &step["lines"], &what);
                }
                "ask" => {
                    let req = decode_permission(&step["params"]);
                    assert_eq!(
                        req.is_some(),
                        step["decoded"] == json!(true),
                        "{what}: decoded"
                    );
                    let Some(req) = req else {
                        continue;
                    };
                    let (lines, p) = ask_permission(&mut state, step["acpId"].clone(), &req);
                    lines_are(&lines, &step["lines"], &what);
                    let want = &step["pending"];
                    assert_eq!(json!(p.id), want["id"], "{what}: pending id");
                    assert_eq!(p.acp_id, want["acpId"], "{what}: acp id");
                    assert_eq!(json!(p.tool_call_id), want["toolCallId"], "{what}");
                    assert_eq!(json!(p.question), want["question"], "{what}");
                    pendings.push(p);
                }
                "answer" => {
                    let a = &step["answer"];
                    let answer = Answer {
                        result: a.get("result").cloned(),
                        error: a.get("error").cloned(),
                    };
                    let p = pendings[step["pending"].as_u64().unwrap() as usize].clone();
                    let outcome = answer_permission(&mut state, &p, &answer);
                    json_is(&outcome, &step["outcome"], &what);
                }
                "outcomeFor" => {
                    let p = &pendings[step["pending"].as_u64().unwrap() as usize];
                    let outcome = outcome_for(p, decision(step["decision"].as_str().unwrap()));
                    json_is(&outcome, &step["outcome"], &what);
                }
                "rejected" => rejected(&mut state, step["toolCallId"].as_str().unwrap()),
                "resolved" => {
                    let p = &pendings[step["pending"].as_u64().unwrap() as usize];
                    lines_are(&[resolved_line(&state, p)], &step["lines"], &what);
                }
                "end" => lines_are(
                    &end_turn(&mut state, &turn_end(&step["end"])),
                    &step["lines"],
                    &what,
                ),
                op => panic!("{what}: unknown op {op}"),
            }
        }
    }
    assert_eq!(steps, 285);
}

fn facts(s: &huntaway_agents::acp::protocol::SessionResponse) -> Value {
    json!({
        "currentModel": current_model(s),
        "currentMode": current_mode(s),
        "reportsModes": reports_modes(s),
        "asksNothing": asks_nothing(current_mode(s).as_deref()),
        "modelList": model_list(s),
    })
}

#[test]
fn every_session_setting_is_the_typescripts() {
    let all = fixture("acp/session.json");
    let cases = all["sessions"].as_array().unwrap();
    assert_eq!(cases.len(), 19);
    for (n, case) in cases.iter().enumerate() {
        let what = format!("session {n}: {}", case["raw"]);
        let decoded = decode_session(&case["raw"]);
        assert_eq!(
            decoded.is_some(),
            case["decoded"] == json!(true),
            "{what}: decoded"
        );
        let s = decoded.unwrap_or_default();
        for pair in case["models"].as_array().unwrap() {
            let choice = model_choice(&s, pair[0].as_str());
            same(&choice, &pair[1], &format!("{what}: model {}", pair[0]));
        }
        for pair in case["efforts"].as_array().unwrap() {
            let choice = effort_choice(&s, pair[0].as_str());
            same(&choice, &pair[1], &format!("{what}: effort {}", pair[0]));
        }
        for pair in case["modes"].as_array().unwrap() {
            let choice = mode_choice(&s, pair[0].as_str().unwrap());
            same(&choice, &pair[1], &format!("{what}: mode {}", pair[0]));
        }
        let want = json!({
            "currentModel": case["currentModel"],
            "currentMode": case["currentMode"],
            "reportsModes": case["reportsModes"],
            "asksNothing": case["asksNothing"],
            "modelList": case["modelList"],
        });
        json_is(&facts(&s), &want, &what);
        let after = &case["after"];
        for pair in after["withConfigOptions"].as_array().unwrap() {
            json_is(
                &facts(&with_config_options(&s, &pair[0])),
                &pair[1],
                &format!("{what}: with config options {}", pair[0]),
            );
        }
        for t in after["withValue"].as_array().unwrap() {
            let (id, v) = (t[0].as_str().unwrap(), t[1].as_str().unwrap());
            json_is(
                &facts(&with_value(&s, id, v)),
                &t[2],
                &format!("{what}: with {id} {v}"),
            );
        }
        json_is(&facts(&with_model(&s, "b")), &after["withModel"], &what);
    }
    for c in all["candidates"].as_array().unwrap() {
        let m = c[0].as_str().unwrap();
        same(&mode_candidates(m), &c[1], m);
        same(&full_access(m), &c[2], m);
    }
    for c in all["asksNothing"].as_array().unwrap() {
        same(&asks_nothing(c[0].as_str()), &c[1], &c[0].to_string());
    }
}

#[test]
fn every_helper_is_the_typescripts() {
    let t = fixture("acp/tables.json");
    for c in t["commands"].as_array().unwrap() {
        let line = c[0].as_str();
        if let Some(l) = line {
            same(&command_words(l), &c[1], l);
        }
        let (program, args) = command_line(line);
        same(
            &json!({"program": program, "args": args}),
            &c[2],
            &c[0].to_string(),
        );
    }
    for c in t["diffs"].as_array().unwrap() {
        let diff = unified_diff(c[0].as_str(), c[1].as_str().unwrap());
        same(&diff, &c[2], &format!("{} → {}", c[0], c[1]));
    }
    for c in t["tokens"].as_array().unwrap() {
        let u: PromptUsage = decode(&c[0]).unwrap();
        json_is(&turn_tokens(&u).to_value(), &c[1], &c[0].to_string());
    }
    for set in t["redaction"].as_array().unwrap() {
        let servers: Vec<_> = set["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| server_from_json(s).unwrap())
            .collect();
        let r = Redactor::new(&servers);
        for c in set["texts"].as_array().unwrap() {
            same(&r.redact(c[0].as_str().unwrap()), &c[1], &c[0].to_string());
        }
        for c in set["values"].as_array().unwrap() {
            same(&stringify(&r.strings(&c[0])), &c[1], &c[0].to_string());
        }
    }
    let cases = t["agentServers"].as_array().unwrap();
    assert_eq!(cases.len(), 16);
    for c in cases {
        let servers: Vec<_> = c["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| server_from_json(s).unwrap())
            .collect();
        let (out, warnings) = agent_servers(&servers, c["http"] == json!(true), c["exe"].as_str());
        let what = c.to_string();
        same(&stringify(&Value::Array(out)), &c["out"], &what);
        same(&warnings, &c["warnings"], &what);
    }
    for c in t["inputs"].as_array().unwrap() {
        same(&input_of(c[0].as_str().unwrap()), &c[1], &c[0].to_string());
    }
    for c in t["specs"].as_array().unwrap() {
        let spec = spec_from_json(&c[0]).map(|s| s.to_value());
        same(&spec, &c[1], &c[0].to_string());
    }
    for c in t["inits"].as_array().unwrap() {
        let what = c["raw"].to_string();
        let decoded = decode_initialize(&c["raw"]);
        assert_eq!(decoded.is_some(), c["decoded"] == json!(true), "{what}");
        let init = decoded.unwrap_or_default();
        let caps = init.agent_capabilities.as_ref();
        let resume = caps
            .and_then(|c| c.session_capabilities.as_ref())
            .and_then(|s| s.resume.as_ref())
            .is_some();
        let load = caps.and_then(|c| c.load_session) == Some(true);
        let http = caps
            .and_then(|c| c.mcp_capabilities.as_ref())
            .and_then(|m| m.http)
            == Some(true);
        same(
            &json!([resume, load, http]),
            &json!([c["resume"], c["load"], c["http"]]),
            &what,
        );
    }
    for c in t["listings"].as_array().unwrap() {
        same(
            &models_from_listing(c[0].as_str().unwrap()),
            &c[1],
            &c[0].to_string(),
        );
    }
    for c in t["signIns"].as_array().unwrap() {
        same(&sign_in_reason(c[0].as_str()), &c[1], &c[0].to_string());
    }
    for c in t["mcpJsons"].as_array().unwrap() {
        let servers = acp_servers(c[0].as_object().unwrap());
        same(
            &stringify(&serde_json::to_value(&servers).unwrap()),
            &c[1],
            &c[0].to_string(),
        );
    }
}

/// HE-147: what a call by each name is asked about as, by the session's MCP servers: the split decides what runs unasked.
#[test]
fn every_mcp_name_splits_as_the_typescripts() {
    let t = fixture("acp/tables.json");
    let mut seen = 0;
    for set in t["mcpNames"].as_array().unwrap() {
        for c in set["cases"].as_array().unwrap() {
            seen += 1;
            let mut state = initial_state("s", "t", names(&set["servers"]));
            let req = decode_permission(&json!({"toolCall": c[0], "options": []})).unwrap();
            let (lines, _) = ask_permission(&mut state, json!(1), &req);
            let line = lines.last().unwrap();
            let p = &line["params"];
            let ours = json!([
                line["method"],
                line["item"]["type"],
                p["tool"],
                p["server"],
                p["server_tool"],
                p["server_named"]
            ]);
            assert_eq!(ours, c[1], "{} with {}", c[0], set["servers"]);
        }
    }
    assert_eq!(seen, 888);
}

/// HE-156: what Antigravity 1.5.26's `call_mcp_tool` is asked about as and shown as, and what only looks like one.
#[test]
fn every_called_mcp_tool_is_the_typescripts() {
    let t = fixture("acp/tables.json");
    let mut seen = 0;
    for set in t["calledTools"].as_array().unwrap() {
        for c in set["cases"].as_array().unwrap() {
            seen += 1;
            let state = || {
                let mut s = initial_state("s", "t", names(&set["servers"]));
                start_turn(&mut s);
                s
            };
            let req = decode_permission(&json!({"toolCall": c[0], "options": []})).unwrap();
            let (lines, _) = ask_permission(&mut state(), json!(1), &req);
            let line = lines.last().unwrap();
            let p = &line["params"];
            let asked = json!([
                line["method"],
                line["item"]["type"],
                p["tool"],
                p["server"],
                p["server_tool"],
                p["server_named"],
                p.get("input").map(stringify),
            ]);
            assert_eq!(asked, c[1], "{} with {}", c[0], set["servers"]);
            let mut u = c[0].clone();
            u["sessionUpdate"] = json!("tool_call");
            u["status"] = json!("pending");
            let shown: Vec<Value> = update(&mut state(), &session_update(&u).unwrap())
                .iter()
                .map(|l| &l["params"]["item"])
                .map(|i| json!([i["type"], i["server"], i["tool"]]))
                .collect();
            assert_eq!(json!(shown), c[2], "{} with {}", c[0], set["servers"]);
        }
    }
    assert_eq!(seen, 688);
}

/// HE-147: which MCP tools `acp.json`'s `approved_mcp` pre-approves.
#[test]
fn every_approval_is_the_typescripts() {
    let t = fixture("acp/tables.json");
    let cases = t["approvals"].as_array().unwrap();
    assert_eq!(cases.len(), 324);
    let spec = |approved: &Value| {
        let mut v = t["specs"][0][0].clone();
        if !approved.is_null() {
            v["approved_mcp"] = approved.clone();
        }
        spec_from_json(&v).unwrap().approved_mcp
    };
    for c in cases {
        let ours = is_approved_mcp(spec(&c[0]).as_ref(), c[1].as_str(), c[2].as_str());
        assert_eq!(json!(ours), c[3], "{c}");
    }
}

/// HE-150: `agy usage --json`'s output read as limits.
#[test]
fn every_antigravity_limit_is_the_typescripts() {
    let t = fixture("acp/tables.json");
    for c in t["usageOutputs"].as_array().unwrap() {
        same(
            &antigravity_limits(c[0].as_str().unwrap()),
            &c[1],
            &c[0].to_string(),
        );
    }
}

#[test]
fn every_launch_is_the_typescripts() {
    let cases = fixture("acp/launch.json");
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 19);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let input: AcpLaunchInput = serde_json::from_value(case["input"].clone())
            .unwrap_or_else(|e| panic!("{name}: the input reads: {e}"));
        let spec = acp_launch(&input);
        if let Some(reason) = case.get("refused") {
            same(&spec.map(|_| ()).unwrap_err().0, reason, name);
            continue;
        }
        let spec = spec.unwrap_or_else(|e| panic!("{name}: refused: {e}"));
        let want = &case["expected"];
        same(&spec.program, &want["program"], name);
        same(&spec.args, &want["args"], &format!("{name}: args"));
        same(&spec.env, &want["env"], &format!("{name}: env"));
        same(&spec.cwd, &want["cwd"], name);
        same(&spec.config_dir, &want["configDir"], name);
        same(&spec.prompt, &want["prompt"], &format!("{name}: prompt"));
        same(&spec.input, &want["input"], name);
        same(&spec.prompt_id, &want["promptId"], name);
        same(&spec.system_prompt, &want["systemPrompt"], name);
        same(
            &spec.mcp_servers,
            &want["mcpServers"],
            &format!("{name}: mcp.json"),
        );
        let run = spec
            .mcp_run
            .as_ref()
            .map(mcp_run_json)
            .unwrap_or(Value::Null);
        same(&run, &want["mcpRun"], &format!("{name}: mcp-run.json"));
        same(&spec.acp, &want["acp"], &format!("{name}: acp.json"));
        assert!(spec.codex.is_none());
        // acp.json read back is the same spec.
        let back = spec_from_json(spec.acp.as_ref().unwrap()).unwrap();
        same(
            &back.to_value(),
            &want["acp"],
            &format!("{name}: acp.json read back"),
        );
    }
}
