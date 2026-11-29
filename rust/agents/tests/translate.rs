//! The translator against the TypeScript's for translate.test.ts's histories (tests/fixtures/translate.json): every
//! write's events, metas, effects and warnings, and the thread each leaves, as JSON text; each history (but those
//! holding what a rebuild loses) also rebuilt from the store before every write, going on as the live state does. And
//! its tables of what a result line tells the run.

mod common;

use common::{Folded, events_of, fixture, meta_pairs, same, turn_of};
use huntaway_agents::claude::lines::{ClaudeLine, decode_line};
use huntaway_agents::claude::requests::{Prompt, request_for_prompt};
use huntaway_agents::claude::translate::{
    LineContext, RunFacts, TranslatorState, is_foreign_result, observe, result_error,
    state_from_items, translate, turn_cost,
};
use huntaway_protocol::thread::RequestResolution;
use huntaway_threads::NewEvent;
use huntaway_threads::model::ItemMetas;
use serde_json::{Value, json};

fn at_of(id: i64) -> String {
    format!("2026-11-01T00:00:{:02}.000Z", id % 60)
}

struct Run {
    folded: Folded,
    metas: ItemMetas,
    state: TranslatorState,
}

/// translate.test.ts's `run`: each write as the board takes it, checking what it made against the TypeScript's when
/// `check`; with `rebuild_at`, the state rebuilt from the store before that write.
fn run(writes: &[Value], rebuild_at: Option<usize>, check: Option<&[Value]>, name: &str) -> Run {
    let mut state = TranslatorState::default();
    let mut folded = Folded::new(&at_of(0));
    let mut metas = ItemMetas::new();
    for (i, made) in writes.iter().enumerate() {
        let w = &made["write"];
        if Some(i) == rebuild_at {
            let m = metas.clone();
            state = state_from_items(folded.items(), folded.requests(), |id| m.get(id).cloned());
        }
        let what = format!("{name}: write {i}");
        let want = check.map(|c| &c[i]);
        match w["_tag"].as_str().unwrap() {
            "Board" => {
                let events = events_of(&w["events"]);
                folded.append(&events);
                state = observe(&state, &events, &ItemMetas::new());
            }
            "Prompt" => {
                let prompt: Prompt = serde_json::from_value(w["prompt"].clone()).unwrap();
                let r = request_for_prompt(&state, &prompt);
                state = r.state;
                let mut events = vec![];
                if let Some(request) = r.request {
                    let id = request.id().to_owned();
                    events.push(NewEvent::opened(request));
                    if let Some(res) = w.get("resolution") {
                        let resolution: RequestResolution =
                            serde_json::from_value(res.clone()).unwrap();
                        events.push(NewEvent::RequestResolved {
                            request_id: id,
                            resolution,
                        });
                    }
                }
                folded.append(&events);
                state = observe(&state, &events, &ItemMetas::new());
                if let Some(want) = want {
                    same(&events, &want["events"], &format!("{what}: events"));
                    same(&r.warnings, &want["warnings"], &format!("{what}: warnings"));
                }
            }
            _ => {
                let raw = w["raw"].as_str().unwrap();
                let Ok(line) = decode_line(raw) else {
                    if let Some(want) = want {
                        same(&Vec::<Value>::new(), &want["events"], &what);
                    }
                    continue;
                };
                let id = w["id"].as_i64().unwrap();
                let ctx = LineContext {
                    write_no: id,
                    at: at_of(id),
                    turn: turn_of(w.get("turn")),
                };
                let t = translate(&state, &line, &ctx);
                state = t.state;
                folded.append(&t.events);
                for (k, v) in &t.metas {
                    metas.insert(k.clone(), v.clone());
                }
                if let Some(want) = want {
                    same(&t.events, &want["events"], &format!("{what}: events"));
                    same(
                        &meta_pairs(&t.metas),
                        &want["metas"],
                        &format!("{what}: metas"),
                    );
                    same(&t.effects, &want["effects"], &format!("{what}: effects"));
                    same(&t.warnings, &want["warnings"], &format!("{what}: warnings"));
                }
            }
        }
    }
    Run {
        folded,
        metas,
        state,
    }
}

#[test]
fn every_history_translates_as_the_typescripts() {
    let f = fixture("translate.json");
    let histories = f["histories"].as_array().unwrap();
    assert_eq!(histories.len(), 36);
    for h in histories {
        let name = h["name"].as_str().unwrap();
        let made = h["made"].as_array().unwrap();
        let live = run(made, None, Some(made), name);
        same(&live.folded.items(), &h["items"], &format!("{name}: items"));
        same(
            &live.folded.requests(),
            &h["requests"],
            &format!("{name}: requests"),
        );
        same(
            &meta_pairs(&live.metas),
            &h["metas"],
            &format!("{name}: metas"),
        );
        same(
            &live.state.session,
            &h["session"],
            &format!("{name}: session"),
        );
        if h["rebuilds"] == json!(true) {
            for i in 0..=made.len() {
                let r = run(made, Some(i), None, name);
                assert_eq!(
                    r.folded.items(),
                    live.folded.items(),
                    "{name}: rebuilt before write {i}: items"
                );
                assert_eq!(
                    r.folded.requests(),
                    live.folded.requests(),
                    "{name}: rebuilt before write {i}: requests"
                );
                assert_eq!(
                    meta_pairs(&r.metas),
                    meta_pairs(&live.metas),
                    "{name}: rebuilt before write {i}: metas"
                );
            }
        }
    }
}

#[test]
fn what_waits_for_its_call_is_lost_by_a_rebuild_in_between() {
    let f = fixture("translate.json");
    let h = f["histories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "what waits for its call")
        .unwrap();
    let made = h["made"].as_array().unwrap();
    let result = |r: &Run| {
        r.folded.items().iter().find_map(|i| match i {
            huntaway_protocol::thread::Item::ToolCall(t) if t.id == "early" => {
                Some(t.result.clone())
            }
            _ => None,
        })
    };
    assert_eq!(
        result(&run(made, None, None, "live"))
            .flatten()
            .map(|r| r.content),
        Some("first".into())
    );
    assert_eq!(result(&run(made, Some(1), None, "rebuilt")), Some(None));
}

#[test]
fn what_a_result_tells_the_run() {
    let f = fixture("translate.json");
    for case in f["results"].as_array().unwrap() {
        let raw = case["raw"].as_str().unwrap();
        let Ok(ClaudeLine::Result(line)) = decode_line(raw) else {
            panic!("{raw} is a result");
        };
        same(&result_error(&line), &case["resultError"], raw);
        let cost = turn_cost(&line)
            .map(|c| json!({"total": c.total, "session": c.session, "counted": c.counted}));
        assert_eq!(
            cost.as_ref().map(|c| c["total"].as_f64()),
            case["turnCost"].as_object().map(|c| c["total"].as_f64()),
            "{raw}"
        );
        if let Some(c) = cost {
            assert_eq!(c["session"], case["turnCost"]["session"], "{raw}");
            assert_eq!(c["counted"], case["turnCost"]["counted"], "{raw}");
        }
        for f in case["foreign"].as_array().unwrap() {
            let (saw_result, awaiting) = (f[0].as_bool().unwrap(), f[1].as_bool().unwrap());
            assert_eq!(
                is_foreign_result(
                    &line,
                    RunFacts {
                        saw_result,
                        awaiting
                    }
                ),
                f[2].as_bool().unwrap(),
                "{raw}: saw_result {saw_result}, awaiting {awaiting}"
            );
        }
    }
}
