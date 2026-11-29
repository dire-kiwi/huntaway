//! agents/tokens/count.test.ts and calls.test.ts, case for case: what they feed and what they expect.

use huntaway_agents::tokens::calls::{
    spent_from_claude, spent_from_claude_stream, spent_from_codex,
};
use huntaway_agents::tokens::count::{Before, Counted, count_acp, count_claude, count_codex};
use huntaway_agents::tokens::counts::{ByModel, Counts, write_split};
use serde_json::{Value, json};

fn j(v: Value) -> String {
    v.to_string()
}

fn result(session: &str, models: Value) -> String {
    j(json!({"type": "result", "subtype": "success", "session_id": session, "modelUsage": models}))
}

fn opus(input: f64, output: f64, read: f64, cost: f64) -> Value {
    json!({"inputTokens": input as i64, "outputTokens": output as i64, "cacheReadInputTokens": read as i64,
           "cacheCreationInputTokens": 10, "costUSD": cost, "thinkingTokens": 1})
}

fn token_usage(t: [i64; 3]) -> Value {
    json!({"inputTokens": t[0], "cachedInputTokens": t[1], "outputTokens": t[2], "totalTokens": t[0] + t[2]})
}

fn usage(thread: &str, total: [i64; 3], last: [i64; 3]) -> String {
    j(json!({"method": "thread/tokenUsage/updated",
             "params": {"threadId": thread, "tokenUsage": {"total": token_usage(total), "last": token_usage(last)}}}))
}

fn old_snapshot(_: &str) -> Option<Before> {
    Some(Before {
        totals: ByModel::from([(
            "claude-opus-5-5".into(),
            Counts {
                input: 1.0,
                output: 10.0,
                cache_read: 100.0,
                cache_write: 320.0,
                reasoning: 1.0,
                cost: 0.1,
                ..Counts::default()
            },
        )]),
        tail: ByModel::new(),
    })
}

fn msg(id: &str, w1h: i64, w5m: i64) -> String {
    j(
        json!({"type": "assistant", "message": {"id": id, "model": "claude-opus-5-5", "usage": {
        "input_tokens": 1, "output_tokens": 5, "cache_read_input_tokens": 10, "cache_creation_input_tokens": w1h + w5m,
        "cache_creation": {"ephemeral_1h_input_tokens": w1h, "ephemeral_5m_input_tokens": w5m}}}}),
    )
}

fn none(_: &str) -> Option<Before> {
    None
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn model(m: &ByModel, name: &str) -> Counts {
    *m.get(name).unwrap_or_else(|| panic!("no {name} in {m:?}"))
}

fn reply(id: &str, name: &str, input: i64, output: i64, parent: Option<&str>) -> String {
    j(
        json!({"type": "assistant", "parent_tool_use_id": parent, "message": {"id": id, "model": name,
        "content": [{"type": "text", "text": "…"}],
        "usage": {"input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 0}}}),
    )
}

fn init() -> String {
    j(json!({"type": "system", "subtype": "init", "session_id": "s1"}))
}

fn counts(f: impl FnOnce(&mut Counts)) -> Counts {
    let mut c = Counts::default();
    f(&mut c);
    c
}

fn claude(lines: &[String], earlier: &dyn Fn(&str) -> Option<Before>) -> Counted {
    count_claude(lines.iter().map(String::as_str), earlier)
}

fn codex(lines: &[String], m: &str, earlier: &dyn Fn(&str) -> Option<Before>) -> Counted {
    count_codex(lines.iter().map(String::as_str), m, earlier)
}

/// Counts runs of one session in turn, each going on from the one before.
fn in_turn(runs: &[Vec<String>]) -> Vec<Counted> {
    let mut before: Option<Before> = None;
    runs.iter()
        .map(|lines| {
            let prev = before.clone();
            let c = claude(lines, &move |_| prev.clone());
            // A run that saved no totals leaves its earlier run's.
            if !c.snapshot.is_empty() {
                before = Some(Before {
                    totals: c.snapshot.clone(),
                    tail: c.tail.clone(),
                });
            }
            c
        })
        .collect()
}

fn outputs(counted: &[Counted]) -> Vec<f64> {
    counted
        .iter()
        .map(|c| model(&c.models, "claude-opus-5-5").output)
        .collect()
}

fn opus_split(output: f64, w1h: i64, w5m: i64) -> Value {
    let mut v = opus(1.0, output, 100.0, 0.1);
    let o = v.as_object_mut().unwrap();
    o.insert("cacheCreationInputTokens".into(), json!(w1h + w5m));
    o.insert("cacheCreationEphemeral1hInputTokens".into(), json!(w1h));
    o.insert("cacheCreationEphemeral5mInputTokens".into(), json!(w5m));
    v
}

fn acp_run(input: i64, cached: i64, output: i64) -> Vec<String> {
    vec![
        j(json!({"method": "thread/started", "params": {"thread": {"id": "S"}}})),
        j(json!({"method": "huntaway/model", "params": {"threadId": "S", "model": "gemini"}})),
        usage("S", [input, cached, output], [input, cached, output]),
    ]
}

#[test]
fn a_claude_run_uses_what_its_sessions_totals_went_up_by() {
    let lines = vec![
        j(json!({"type": "system", "subtype": "init", "session_id": "s1"})),
        r#"{"type":"assistant","message":{"usage":{"output_tokens":3}}}"#.to_owned(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(5.0, 100.0, 1000.0, 1.0)}),
        ),
        j(
            json!({"type": "result", "subtype": "error_during_execution", "session_id": "s1", "modelUsage": {}}),
        ),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(7.0, 150.0, 3000.0, 1.5), "claude-haiku-5-5": opus(1.0, 2.0, 0.0, 0.01)}),
        ),
    ];
    let c = claude(&lines, &none);
    assert_eq!(
        model(&c.models, "claude-opus-5-5"),
        counts(|c| {
            c.input = 7.0;
            c.output = 150.0;
            c.cache_read = 3000.0;
            c.cache_write = 10.0;
            c.reasoning = 1.0;
            c.cost = 1.5;
        })
    );
    assert_eq!(model(&c.models, "claude-haiku-5-5").output, 2.0);
    assert_eq!(c.session.as_deref(), Some("s1"));
    assert_eq!(model(&c.snapshot, "claude-opus-5-5").output, 150.0);

    let snapshot = c.snapshot.clone();
    let earlier = move |s: &str| {
        (s == "s1").then(|| Before {
            totals: snapshot.clone(),
            tail: ByModel::new(),
        })
    };
    let next = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 200.0, 4000.0, 2.0), "claude-haiku-5-5": opus(1.0, 2.0, 0.0, 0.01)}),
        )],
        &earlier,
    );
    assert_eq!(model(&next.models, "claude-opus-5-5").output, 50.0);
    assert_eq!(model(&next.models, "claude-opus-5-5").cache_read, 1000.0);
    assert!(near(model(&next.models, "claude-opus-5-5").cost, 0.5));
    assert!(!next.models.contains_key("claude-haiku-5-5"));

    let fresh = claude(
        &[result(
            "s2",
            json!({"claude-opus-5-5": opus(1.0, 10.0, 100.0, 0.1)}),
        )],
        &earlier,
    );
    assert_eq!(model(&fresh.models, "claude-opus-5-5").output, 10.0);

    let again = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus(1.0, 20.0, 100.0, 0.2)}),
        )],
        &earlier,
    );
    assert_eq!(model(&again.models, "claude-opus-5-5").output, 20.0);
}

#[test]
fn a_codex_run_counts_each_threads_increase() {
    let lines = vec![
        j(json!({"method": "thread/started", "params": {"thread": {"id": "main"}}})),
        j(
            json!({"method": "huntaway/model", "params": {"threadId": "main", "model": "gpt-6.1-sol"}}),
        ),
        usage("main", [100, 40, 10], [100, 40, 10]),
        usage("main", [300, 200, 30], [200, 160, 20]),
        usage("child", [50, 0, 5], [50, 0, 5]),
    ];
    let c = codex(&lines, "codex", &none);
    let m = model(&c.models, "gpt-6.1-sol");
    assert_eq!([m.input, m.cache_read, m.output], [150.0, 200.0, 35.0]);
    assert_eq!(model(&c.snapshot, "main").output, 30.0);

    let snapshot = c.snapshot.clone();
    let earlier = move |t: &str| {
        snapshot.contains_key(t).then(|| Before {
            totals: snapshot.clone(),
            tail: ByModel::new(),
        })
    };
    let next = codex(
        &[
            usage("main", [300, 200, 30], [200, 160, 20]),
            usage("main", [400, 250, 40], [100, 50, 10]),
        ],
        "gpt-6.1-sol",
        &earlier,
    );
    assert_eq!(model(&next.models, "gpt-6.1-sol").output, 10.0);

    let rolled = [usage("main", [120, 0, 12], [20, 0, 2])];
    assert_eq!(
        model(&codex(&rolled, "m", &earlier).models, "m").output,
        2.0
    );
    assert_eq!(model(&codex(&rolled, "m", &none).models, "m").output, 2.0);
}

#[test]
fn an_acp_run_counts_its_own_tokens() {
    let first = acp_run(5000, 0, 1000);
    let first = count_acp(first.iter().map(String::as_str), "acp");
    assert_eq!(first.runtime, "acp");
    let second = acp_run(8000, 2000, 2000);
    let second = count_acp(second.iter().map(String::as_str), "acp");
    let m = model(&second.models, "gemini");
    assert_eq!([m.input, m.cache_read, m.output], [6000.0, 2000.0, 2000.0]);
}

#[test]
fn a_codex_subagents_tokens_go_to_its_own_model() {
    let lines = vec![
        j(
            json!({"method": "huntaway/model", "params": {"threadId": "main", "model": "gpt-6.1-sol"}}),
        ),
        j(
            json!({"method": "item/started", "params": {"threadId": "main", "item": {"type": "collabAgentToolCall",
            "tool": "spawnAgent", "receiverThreadIds": ["child"], "model": "gpt-6-luna"}}}),
        ),
        j(
            json!({"method": "item/started", "params": {"threadId": "main", "item": {"type": "subAgentActivity",
            "kind": "started", "agentThreadId": "hosted", "model": "gpt-6-astra"}}}),
        ),
        usage("main", [100, 0, 10], [100, 0, 10]),
        usage("child", [1000, 0, 200], [1000, 0, 200]),
        usage("hosted", [50, 0, 7], [50, 0, 7]),
        usage("other", [20, 0, 3], [20, 0, 3]),
    ];
    let c = codex(&lines, "codex", &none);
    let got: Vec<(String, f64)> = c
        .models
        .iter()
        .map(|(m, n)| (m.clone(), n.output))
        .collect();
    assert_eq!(
        got,
        vec![
            ("gpt-6-astra".into(), 7.0),
            ("gpt-6-luna".into(), 200.0),
            ("gpt-6.1-sol".into(), 13.0)
        ]
    );
}

#[test]
fn a_claude_run_that_ends_without_a_result_counts_its_requests() {
    let lines = vec![
        init(),
        reply("m1", "claude-opus-5-5", 1200, 10, None),
        reply("m1", "claude-opus-5-5", 1200, 300, None),
        reply("m2", "claude-haiku-5-5", 50, 5, Some("toolu_1")),
        reply("m3", "<synthetic>", 0, 0, None),
    ];
    let c = claude(&lines, &none);
    let got: Vec<(String, f64, f64)> = c
        .models
        .iter()
        .map(|(m, n)| (m.clone(), n.input, n.output))
        .collect();
    assert_eq!(
        got,
        vec![
            ("claude-haiku-5-5".into(), 50.0, 5.0),
            ("claude-opus-5-5".into(), 1200.0, 300.0)
        ]
    );
    assert!(c.estimated);
    assert_eq!(c.session.as_deref(), Some("s1"));
    assert_eq!(model(&c.tail, "claude-opus-5-5").output, 300.0);
}

#[test]
fn a_claude_runs_requests_after_its_last_result_count_once() {
    let lines = vec![
        init(),
        reply("m1", "claude-opus-5-5", 5, 100, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(5.0, 100.0, 1000.0, 1.0)}),
        ),
        reply("m2", "claude-opus-5-5", 2, 40, None),
    ];
    let c = claude(&lines, &none);
    assert_eq!(model(&c.models, "claude-opus-5-5").output, 140.0);
    assert_eq!(model(&c.snapshot, "claude-opus-5-5").output, 140.0);
    assert_eq!(model(&c.tail, "claude-opus-5-5").output, 40.0);
    let before = Before {
        totals: c.snapshot.clone(),
        tail: c.tail.clone(),
    };
    let earlier = move |_: &str| Some(before.clone());
    let kept = claude(
        &[
            reply("m3", "claude-opus-5-5", 802, 30, None),
            result(
                "s1",
                json!({"claude-opus-5-5": opus(9.0, 170.0, 2000.0, 1.5)}),
            ),
        ],
        &earlier,
    );
    assert_eq!(model(&kept.models, "claude-opus-5-5").output, 30.0);
    assert!(!kept.estimated);
    let lost = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 130.0, 2000.0, 1.5)}),
        )],
        &earlier,
    );
    assert_eq!(model(&lost.models, "claude-opus-5-5").output, 30.0);
    assert!(!lost.estimated);
}

#[test]
fn a_resumed_claude_run_with_no_result_goes_on_from_the_sessions_totals() {
    let a = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(5.0, 100.0, 1000.0, 1.0)}),
        ),
    ];
    let b = vec![init(), reply("m1", "claude-opus-5-5", 2, 40, None)];
    let c = vec![
        init(),
        reply("m3", "claude-opus-5-5", 802, 30, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 170.0, 2000.0, 1.5)}),
        ),
    ];
    assert_eq!(
        outputs(&in_turn(&[a.clone(), b.clone(), c])),
        [100.0, 40.0, 30.0]
    );
    let c = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 130.0, 2000.0, 1.5)}),
        ),
    ];
    let counted = in_turn(&[a.clone(), b.clone(), c]);
    assert_eq!(outputs(&counted), [100.0, 40.0, 30.0]);
    assert!(near(model(&counted[2].models, "claude-opus-5-5").cost, 0.5));

    let b2 = vec![init(), reply("m2", "claude-opus-5-5", 1, 20, None)];
    let kept = vec![
        init(),
        reply("m3", "claude-opus-5-5", 701, 30, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 190.0, 2000.0, 1.5)}),
        ),
    ];
    let lost = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 130.0, 2000.0, 1.5)}),
        ),
    ];
    for (last, want) in [(kept, 30.0), (lost, 30.0)] {
        let all = in_turn(&[a.clone(), b.clone(), b2.clone(), last]);
        assert_eq!(outputs(&all), [100.0, 40.0, 20.0, want]);
        assert_eq!(model(&all[2].tail, "claude-opus-5-5").output, 60.0);
    }
}

#[test]
fn a_resumed_claude_run_goes_on_without_an_unkept_tail_on_a_model_the_session_hadnt_used() {
    let a = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(5.0, 100.0, 1000.0, 1.0)}),
        ),
    ];
    let b = vec![init(), reply("m1", "claude-haiku-5-5", 2, 40, None)];
    let c = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(9.0, 130.0, 2000.0, 1.5)}),
        ),
    ];
    let counted = in_turn(&[a, b, c]);
    assert_eq!(model(&counted[1].models, "claude-haiku-5-5").output, 40.0);
    let got: Vec<(String, f64)> = counted[2]
        .models
        .iter()
        .map(|(m, n)| (m.clone(), n.output))
        .collect();
    assert_eq!(got, vec![("claude-opus-5-5".into(), 30.0)]);
    assert!(near(model(&counted[2].models, "claude-opus-5-5").cost, 0.5));
}

#[test]
fn a_resumed_claude_runs_own_requests_say_whether_an_unkept_tail_is_in_its_totals() {
    let a = vec![
        init(),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(5.0, 100.0, 1000.0, 1.0)}),
        ),
    ];
    let b = vec![init(), reply("m1", "claude-opus-5-5", 2, 40, None)];
    let lost = vec![
        init(),
        reply("m2", "claude-opus-5-5", 900, 100, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(905.0, 200.0, 1100.0, 1.5)}),
        ),
    ];
    let kept = vec![
        init(),
        reply("m2", "claude-opus-5-5", 900, 100, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(907.0, 240.0, 1200.0, 1.5)}),
        ),
    ];
    for c in [lost, kept] {
        let counted = in_turn(&[a.clone(), b.clone(), c]);
        assert_eq!(outputs(&counted), [100.0, 40.0, 100.0]);
        assert!(!counted[2].estimated);
        assert!(near(model(&counted[2].models, "claude-opus-5-5").cost, 0.5));
    }
    let unsure = vec![
        init(),
        reply("m2", "claude-opus-5-5", 600, 100, None),
        result(
            "s1",
            json!({"claude-opus-5-5": opus(905.0, 200.0, 1100.0, 1.5)}),
        ),
    ];
    let counted = in_turn(&[a, b, unsure]);
    assert_eq!(model(&counted[2].models, "claude-opus-5-5").output, 60.0);
    assert!(counted[2].estimated);
}

#[test]
fn a_claude_run_counts_its_1h_and_5m_cache_writes() {
    let c = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus_split(10.0, 300, 20)}),
        )],
        &none,
    );
    assert_eq!(
        write_split(&model(&c.models, "claude-opus-5-5")),
        Some((300.0, 20.0))
    );
    let snapshot = c.snapshot.clone();
    let earlier = move |s: &str| {
        (s == "s1").then(|| Before {
            totals: snapshot.clone(),
            tail: ByModel::new(),
        })
    };
    let next = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus_split(20.0, 350, 70)}),
        )],
        &earlier,
    );
    assert_eq!(
        write_split(&model(&next.models, "claude-opus-5-5")),
        Some((50.0, 50.0))
    );
    let old = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus(1.0, 10.0, 100.0, 0.1)}),
        )],
        &none,
    );
    assert_eq!(write_split(&model(&old.models, "claude-opus-5-5")), None);
    let from_old = claude(
        &[result(
            "s1",
            json!({"claude-opus-5-5": opus_split(20.0, 350, 70)}),
        )],
        &old_snapshot,
    );
    assert_eq!(
        write_split(&model(&from_old.models, "claude-opus-5-5")),
        None
    );
    let tail = claude(
        &[
            result("s1", json!({"claude-opus-5-5": opus_split(10.0, 300, 20)})),
            msg("m1", 40, 0),
            msg("m1", 40, 0),
            msg("m2", 0, 7),
        ],
        &none,
    );
    assert_eq!(
        write_split(&model(&tail.models, "claude-opus-5-5")),
        Some((340.0, 27.0))
    );
}

#[test]
fn reads_what_a_call_used() {
    let r = json!({"type": "result", "subtype": "success", "is_error": false, "result": "Fix login button",
        "total_cost_usd": 0.0001565, "modelUsage": {"claude-haiku-5-5": {"inputTokens": 2, "outputTokens": 67,
        "cacheReadInputTokens": 0, "cacheCreationInputTokens": 614, "cacheCreationEphemeral1hInputTokens": 600,
        "cacheCreationEphemeral5mInputTokens": 14, "costUSD": 0.0001565, "thinkingTokens": 56, "contextWindow": 1000000}}});
    let c = counts(|c| {
        c.input = 2.0;
        c.output = 67.0;
        c.cache_write = 614.0;
        c.cache_write_1h = 600.0;
        c.cache_write_5m = 14.0;
        c.reasoning = 56.0;
        c.cost = 0.0001565;
    });
    let spent = spent_from_claude(&r);
    assert_eq!(spent.runtime, "claude");
    assert_eq!(
        spent.models,
        ByModel::from([("claude-haiku-5-5".into(), c)])
    );
    let stream = format!(
        "{}\n{}\n{}\n",
        j(json!({"type": "rate_limit_event"})),
        j(json!({"type": "assistant", "message": {"content": "result"}})),
        j(r.clone())
    );
    assert_eq!(
        spent_from_claude_stream(&stream),
        Some(spent_from_claude(&r))
    );
    assert_eq!(
        spent_from_claude_stream("{\"type\":\"rate_limit_event\"}\n"),
        None
    );
    let u = json!({"total": {"inputTokens": 900, "cachedInputTokens": 800, "outputTokens": 20, "reasoningOutputTokens": 12}, "last": {}});
    let cx = counts(|c| {
        c.input = 100.0;
        c.output = 20.0;
        c.cache_read = 800.0;
        c.reasoning = 12.0;
    });
    let s = spent_from_codex("gpt-6.1-mini", &u);
    assert_eq!(s.runtime, "codex");
    assert_eq!(s.models, ByModel::from([("gpt-6.1-mini".into(), cx)]));
}
