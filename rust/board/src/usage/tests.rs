//! Usage.test.ts' cases. Anthropic's endpoint and a CLIProxyAPI's management API are an [`Http`] that answers as they
//! do; the clock is the test's.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::usage::{UsageAccount, UsageLimit};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use serde_json::{Value, json};

use super::http::{Http, Request, Response, Sending};
use super::limits::*;
use super::*;

/// 2026-11-12T00:00:00Z.
const NOW: i64 = 1_794_441_600_000;
const NOW_SECS: i64 = NOW / 1000;

type Answer = dyn Fn(&Request) -> (u16, Value) + Send + Sync;

/// An [`Http`] that answers with `answer(request)` and keeps what it was asked.
struct Fake {
    answer: Box<Answer>,
    seen: Mutex<Vec<Request>>,
}

impl Http for Fake {
    fn send(&self, r: Request) -> Sending {
        let (status, body) = (self.answer)(&r);
        self.seen.lock().unwrap().push(r);
        Box::pin(async move {
            Ok(Response {
                status,
                body: body.to_string(),
            })
        })
    }
}

struct T {
    usage: Usages,
    db: Arc<Db>,
    fake: Arc<Fake>,
    now: Arc<AtomicI64>,
    _tmp: tempfile::TempDir,
    tmp: String,
}

impl T {
    fn seen(&self) -> Vec<Request> {
        self.fake.seen.lock().unwrap().clone()
    }
    fn adjust(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
    fn seq(&self) -> i64 {
        self.db.events().seq()
    }
    fn got(&self, id: &str) -> Usage {
        self.usage.get(id).expect("usage kept")
    }
}

/// A fresh board whose HTTP is `answer`, at `NOW`, its home a temp folder.
fn test(answer: impl Fn(&Request) -> (u16, Value) + Send + Sync + 'static) -> T {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().to_string_lossy().into_owned();
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    let fake = Arc::new(Fake {
        answer: Box::new(answer),
        seen: Mutex::new(Vec::new()),
    });
    let now = Arc::new(AtomicI64::new(NOW));
    let clock = now.clone();
    let usage = Usages::with(
        db.clone(),
        PathBuf::from(format!("{path}/home")),
        fake.clone(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    T {
        usage,
        db,
        fake,
        now,
        _tmp: tmp,
        tmp: path,
    }
}

/// No network: every request fails as an unreachable host would.
fn no_network(_: &Request) -> (u16, Value) {
    (599, json!({ "error": "no network in tests" }))
}

/// A CLIProxyAPI's management API with two Claude accounts (one whose usage fails), a Codex one and a disabled one,
/// answering only `key`, at `http://proxy.test`.
fn proxy_answers(key: &'static str) -> impl Fn(&Request) -> (u16, Value) + Send + Sync {
    move |r| {
        let auth = r
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.as_str());
        if auth != Some(&format!("Bearer {key}")) {
            return (401, json!({ "error": "invalid management key" }));
        }
        if r.json.is_none() && r.url == "http://proxy.test/v8/management/credentials" {
            return (
                200,
                json!({ "files": [
                    { "auth_index": "a1", "provider": "claude", "email": "one@example.com", "name": "claude-one.json", "disabled": false },
                    { "auth_index": 2, "provider": "claude", "name": "claude-two.json", "unavailable": true, "status_message": "cooling down" },
                    { "auth_index": "c1", "provider": "codex", "email": "codex@example.com" },
                    { "auth_index": "d1", "provider": "claude", "email": "off@example.com", "disabled": true },
                ]}),
            );
        }
        if let Some(body) = &r.json
            && r.url == "http://proxy.test/v8/management/requests/api-call"
        {
            let usage = json!({ "five_hour": { "utilization": 40.0, "resets_at": "2026-11-04T10:00:00Z" }, "seven_day": { "utilization": 10.0, "resets_at": null } });
            if body.get("auth_index") == Some(&json!("a1")) {
                return (
                    200,
                    json!({ "status_code": 200, "header": {}, "body": usage.to_string() }),
                );
            }
            return (
                200,
                json!({ "status_code": 401, "header": {}, "body": json!({ "error": { "message": "token expired" } }).to_string() }),
            );
        }
        (404, json!({}))
    }
}

static MADE: AtomicI64 = AtomicI64::new(0);

/// A config row.
fn config(t: &T, f: impl FnOnce(&mut AgentConfigRow)) -> String {
    let id = format!("cfg-{}", MADE.fetch_add(1, Ordering::SeqCst) + 1);
    let mut row = AgentConfigRow::new(&id, &id, "", "2026-01-01T00:00:00.000Z");
    f(&mut row);
    t.db.tx(|tx| agent_config::insert(tx, &row)).unwrap();
    id
}

fn set_key(t: &T, id: &str, key: &str) {
    t.db.tx(|tx| {
        tx.execute(
            "UPDATE agent_configs SET management_key = ?1 WHERE id = ?2",
            [key, id],
        )
    })
    .unwrap();
}

fn lim(id: &str, percent: f64, resets: Option<&str>) -> UsageLimit {
    UsageLimit {
        group: None,
        id: id.into(),
        label: id.into(),
        percent,
        resets_at: resets.map(str::to_owned),
    }
}

fn acct(limits: Vec<UsageLimit>) -> UsageAccount {
    UsageAccount {
        name: "a".into(),
        limits,
        error: None,
    }
}

/// Whether a reset noted as `limit_reset_at` has come at `now` (ms): a minute late (`isResetDue`).
fn is_reset_due(at: &str, now: i64) -> bool {
    parse_time(at).is_none_or(|t| t + 60_000 <= now)
}

#[test]
fn parses_the_limits_list() {
    let v = json!({
        "five_hour": { "utilization": 14.0, "resets_at": "2026-10-23T12:39:59Z" },
        "limits": [
            { "kind": "session", "group": "session", "percent": 14, "resets_at": "2026-10-23T12:39:59Z", "scope": null },
            { "kind": "weekly_all", "group": "weekly", "percent": 67, "resets_at": "2026-10-24T02:59:59Z", "scope": null },
            { "kind": "weekly_scoped", "group": "weekly", "percent": 0, "resets_at": null, "scope": { "model": { "display_name": "Fable" } } },
        ],
    });
    let l = parse_limits(&v);
    let ids: Vec<&str> = l.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["session", "weekly", "weekly:fable"]);
    assert_eq!(l[1].percent, 67.0);
    assert_eq!(l[2].label, "Weekly · Fable");
}

#[test]
fn parses_the_window_fields() {
    let l = parse_limits(
        &json!({ "five_hour": { "utilization": 14.0, "resets_at": "x" }, "seven_day": { "utilization": 67.0 }, "seven_day_opus": null }),
    );
    assert_eq!(l.len(), 2);
    assert_eq!(l[0].id, "session");
    assert_eq!(l[1].resets_at, None);
}

#[test]
fn a_pools_limits_are_those_of_the_account_that_resets_first_unless_it_has_used_none() {
    let accounts = [
        acct(vec![
            lim("session", 100.0, Some("2026-11-04T10:00:00Z")),
            lim("weekly", 40.0, Some("2026-11-09T00:00:00Z")),
            lim("weekly:sonnet", 0., None),
        ]),
        acct(vec![
            lim("session", 30.0, Some("2026-11-04T08:30:00+00:00")),
            lim("weekly", 20.0, None),
            lim("weekly:opus", 5.0, None),
        ]),
        // Its session resets first, but it has used none of it; its weekly limit resets first and is used.
        acct(vec![
            lim("session", 0., Some("2026-11-04T07:00:00Z")),
            lim("weekly", 60.0, Some("2026-11-06T00:00:00Z")),
            lim("weekly:sonnet", 0., Some("2026-11-08T00:00:00Z")),
        ]),
        // Its usage couldn't be read: it counts for nothing.
        UsageAccount {
            name: "b".into(),
            limits: vec![],
            error: Some("no".into()),
        },
    ];
    assert_eq!(
        pool_limits(&accounts),
        [
            lim("session", 30.0, Some("2026-11-04T08:30:00+00:00")),
            lim("weekly", 60.0, Some("2026-11-06T00:00:00Z")),
            // Every account is at 0%: the first to reset.
            lim("weekly:sonnet", 0., Some("2026-11-08T00:00:00Z")),
            lim("weekly:opus", 5.0, None),
        ]
    );
    assert_eq!(pool_limits(&[]), []);
}

#[test]
fn a_reset_is_due_a_minute_after() {
    assert!(!is_reset_due(&rfc3339(NOW_SECS + 60), NOW));
    assert!(!is_reset_due(&rfc3339(NOW_SECS - 30), NOW));
    assert!(is_reset_due(&rfc3339(NOW_SECS - 61), NOW));
    assert_eq!(rfc3339(NOW_SECS), "2026-11-12T00:00:00+00:00");
    assert_eq!(timestamp(NOW_SECS), "2026-11-12T00:00:00Z");
}

#[test]
fn merge_keeps_unmentioned_limits() {
    let merged = merge_limits(
        &[lim("weekly:fable", 3.0, None), lim("session", 10.0, None)],
        &[lim("weekly", 50.0, None), lim("session", 12.0, None)],
    );
    assert_eq!(
        merged,
        [
            lim("session", 12.0, None),
            lim("weekly", 50.0, None),
            lim("weekly:fable", 3.0, None)
        ]
    );
}

/// HE-150.
#[tokio::test]
async fn asks_the_agents_areas_reader_for_an_antigravity_configs_limits_and_keeps_its_order() {
    let t = test(no_network);
    let agy = config(&t, |r| {
        r.show_usage = true;
        r.agent = Agent::Acp;
    });
    let listed = t.usage.list(false).await;
    assert_eq!(
        listed[0].error.as_deref(),
        Some("Antigravity's usage can't be read here")
    );
    let limits = vec![
        lim("gemini-5h", 5.6, None),
        lim("gemini-weekly", 1.4, None),
        lim("3p-5h", 0.0, None),
    ];
    let read = limits.clone();
    t.usage.provide_limits(
        Agent::Acp,
        Arc::new(move |_| {
            let read = read.clone();
            Box::pin(async move { Ok((None, read)) })
        }),
    );
    assert!(t.usage.refresh(&agy).await);
    let first = t.got(&agy);
    assert_eq!((&first.limits, &first.error), (&limits, &None));
    // A read that fails keeps the last numbers, with why.
    t.usage.provide_limits(
        Agent::Acp,
        Arc::new(|_| Box::pin(async { Err("signed out".to_owned()) })),
    );
    assert!(!t.usage.refresh(&agy).await);
    let after = t.got(&agy);
    assert_eq!(
        (&after.limits, after.error.as_deref()),
        (&limits, Some("signed out"))
    );
    assert!(t.seen().is_empty());
}

#[tokio::test]
async fn lists_only_configs_that_show_their_usage() {
    let t = test(no_network);
    // Neither has a login, so the one that's fetched fails without going to the network.
    let dir = format!("{}/claude", t.tmp);
    let off = config(&t, |r| r.config_dir = dir.clone());
    let on = config(&t, |r| {
        r.config_dir = dir.clone();
        r.show_usage = true;
    });
    // HE-69: an ACP agent's limits aren't known (but for Antigravity's): it isn't listed, nor fetched.
    let acp = config(&t, |r| {
        r.config_dir = dir.clone();
        r.show_usage = true;
        r.agent = Agent::Acp;
        r.command = Some("my-agent --acp".into());
    });
    let seq = t.seq();
    let listed = t.usage.list(false).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].config_id, on);
    assert_eq!(
        listed[0].error.as_deref(),
        Some(format!("No Claude login in {dir}").as_str())
    );
    assert_eq!(t.usage.get(&off), None);
    assert_eq!(t.usage.get(&acp), None);
    assert!(!t.usage.refresh(&acp).await);
    assert!(t.seen().is_empty());
    // The board is told of the error once, not again for the same one.
    let told = t.seq();
    assert_eq!(told, seq + 1);
    t.adjust(30_000);
    t.usage.list(true).await;
    assert_eq!(t.seq(), told);
    // The snapshot has it, without fetching.
    let configs = t.db.read(agent_config::list).unwrap();
    let ids: Vec<String> = t
        .usage
        .snapshot(&configs)
        .into_iter()
        .map(|u| u.config_id)
        .collect();
    assert_eq!(ids, [on]);
}

#[tokio::test]
async fn reads_a_logins_usage_from_anthropics_endpoint_a_few_minutes_apart_and_never_refreshes_the_login()
 {
    let t = test(|r| {
        let auth = r
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.as_str());
        if r.url == USAGE_URL && auth == Some("Bearer tok") {
            (
                200,
                json!({ "limits": [
                    { "kind": "session", "group": "session", "percent": 14, "resets_at": "2026-11-12T03:00:00Z", "scope": null },
                    { "kind": "weekly_all", "group": "weekly", "percent": 67, "resets_at": null, "scope": null },
                ]}),
            )
        } else {
            (401, json!({ "error": { "message": "bad token" } }))
        }
    });
    let dir = t.tmp.clone();
    let login = |expires: i64| {
        let text = json!({ "claudeAiOauth": { "accessToken": "tok", "refreshToken": "r", "expiresAt": expires, "subscriptionType": "max" } });
        std::fs::write(format!("{dir}/.credentials.json"), text.to_string()).unwrap();
    };
    login(NOW + 3_600_000);
    let id = config(&t, |r| {
        r.config_dir = dir.clone();
        r.show_usage = true;
    });
    let seq = t.seq();
    let first = t.usage.list(false).await.remove(0);
    assert_eq!(first.plan.as_deref(), Some("max"));
    assert_eq!(first.error, None);
    let limits: Vec<(&str, f64)> = first
        .limits
        .iter()
        .map(|l| (l.id.as_str(), l.percent))
        .collect();
    assert_eq!(limits, [("session", 14.), ("weekly", 67.)]);
    let asked = t.seen();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].url.as_str(), asked[0].json.is_none()),
        (USAGE_URL, true)
    );
    assert!(
        asked[0]
            .headers
            .contains(&("authorization".into(), "Bearer tok".into()))
    );
    assert!(
        asked[0]
            .headers
            .contains(&("anthropic-beta".into(), "oauth-2025-04-20".into()))
    );
    // The board is told what was fetched.
    assert!(t.seq() > seq);
    // Fresh for four minutes, or 30 seconds when a refresh is asked for.
    t.usage.list(true).await;
    assert_eq!(t.seen().len(), 1);
    t.adjust(30_000);
    t.usage.list(false).await;
    assert_eq!(t.seen().len(), 1);
    t.usage.list(true).await;
    assert_eq!(t.seen().len(), 2);
    t.adjust(4 * 60_000);
    t.usage.list(false).await;
    assert_eq!(t.seen().len(), 3);
    // An expired login isn't used (nor refreshed): its next run refreshes it. The numbers stay, with the error.
    login(t.now.load(Ordering::SeqCst) - 270_000);
    assert!(!t.usage.refresh(&id).await);
    let u = t.got(&id);
    assert_eq!(
        u.error.as_deref(),
        Some("Login expired; it refreshes on this config's next agent run")
    );
    assert_eq!(u.limits.len(), 2);
    assert_eq!(t.seen().len(), 3);
}

#[tokio::test]
async fn a_refused_run_marks_its_config_out_until_the_reset() {
    let t = test(no_network);
    let c = config(&t, |_| {});
    let d = config(&t, |_| {});
    let soon = NOW_SECS + 600;
    let event = |status: &str| json!({ "type": "rate_limit_event", "rate_limit_info": { "status": status, "resetsAt": soon, "unifiedWindows": { "five_hour": { "utilization": 1, "resetsAt": soon } } } });
    t.usage.on_rate_limit(&c, &event("allowed_warning"));
    assert_eq!(
        t.usage.out_until(&c),
        None,
        "at 100% on extra usage, it isn't out"
    );
    let seq = t.seq();
    t.usage.on_rate_limit(&c, &event("rejected"));
    assert_eq!(t.usage.out_until(&c), Some(timestamp(soon)));
    assert_eq!(t.got(&c).limits[0].percent, 100.0);
    // A run's news is told to the board.
    assert!(t.seq() > seq);
    // Allowed again (extra usage bought, say).
    t.usage.on_rate_limit(&c, &event("allowed"));
    assert_eq!(t.usage.out_until(&c), None);
    // Rejected, but carrying on with extra usage (as a plan with it enabled reports every turn).
    t.usage.on_rate_limit(&c, &event("rejected"));
    let overage = json!({ "rate_limit_info": { "status": "rejected", "resetsAt": soon, "overageStatus": "allowed", "isUsingOverage": true } });
    t.usage.on_rate_limit(&c, &overage);
    assert_eq!(t.usage.out_until(&c), None, "extra usage clears it");
    t.usage.on_rate_limit(&d, &overage);
    assert_eq!(t.usage.out_until(&d), None);
    t.usage.on_rate_limit(&d, &json!({ "rate_limit_info": { "status": "rejected", "resetsAt": soon, "overageStatus": "allowed_warning" } }));
    assert_eq!(t.usage.out_until(&d), None);
    // A reset that's past isn't out.
    t.usage.on_rate_limit(
        &c,
        &json!({ "rate_limit_info": { "status": "rejected", "resetsAt": soon - 1200 } }),
    );
    assert_eq!(t.usage.out_until(&c), None);
    // Nor is one that has come since.
    t.usage.on_rate_limit(&c, &event("rejected"));
    t.adjust(10 * 60_000);
    assert_eq!(t.usage.out_until(&c), None);

    // Codex doesn't say which limit: the latest reset of those used up.
    let later = NOW_SECS + 1200;
    let (r0, r1, r2) = (rfc3339(later), rfc3339(later + 60), rfc3339(later + 999));
    t.usage.set_limits(
        "x",
        &[
            lim("session", 100.0, Some(&r0)),
            lim("weekly", 100.0, Some(&r1)),
            lim("weekly:x", 50.0, Some(&r2)),
        ],
        None,
    );
    t.usage.codex_refused("x");
    assert_eq!(t.usage.out_until("x"), Some(timestamp(later + 60)));
    t.usage
        .set_limits("y", &[lim("session", 50.0, Some(&r0))], None);
    t.usage.codex_refused("y");
    assert_eq!(t.usage.out_until("y"), None, "no reset known");
    assert_eq!(t.usage.session_reset("y"), SessionReset::At((later) * 1000));
    assert_eq!(t.usage.session_reset("nothing"), SessionReset::None);
}

#[tokio::test]
async fn a_proxied_runs_rate_limits_only_mark_it_out() {
    let t = test(no_network);
    let p = config(&t, |r| {
        r.api_url = Some("http://proxy.test".into());
        r.api_key = Some("k".into());
    });
    let soon = NOW_SECS + 600;
    t.usage.set_limits(
        &p,
        &[UsageLimit {
            group: None,
            id: "session".into(),
            label: "Session".into(),
            percent: 20.0,
            resets_at: None,
        }],
        None,
    );
    let event = |status: &str| json!({ "rate_limit_info": { "status": status, "resetsAt": soon, "unifiedWindows": { "five_hour": { "utilization": 0.9, "resetsAt": soon } } } });
    // One account's numbers aren't the pool's.
    t.usage.on_rate_limit(&p, &event("allowed"));
    assert_eq!(t.got(&p).limits[0].percent, 20.0);
    // A refusal the proxy passed on: every account it could try refused.
    t.usage.on_rate_limit(&p, &event("rejected"));
    assert_eq!(t.usage.out_until(&p), Some(timestamp(soon)));
    assert_eq!(t.got(&p).limits[0].percent, 20.0);
    t.usage.on_rate_limit(&p, &event("allowed"));
    assert_eq!(t.usage.out_until(&p), None);
    assert_eq!(t.usage.proxy(&p).as_deref(), Some("http://proxy.test"));
}

#[tokio::test]
async fn a_proxy_configs_usage_is_its_claude_accounts() {
    let t = test(proxy_answers("mk"));
    let id = config(&t, |r| {
        r.name = "pool".into();
        r.show_usage = true;
        r.api_url = Some("http://proxy.test/".into());
        r.api_key = Some("k".into());
    });
    // Without the management key, it says what's missing (and doesn't read ~/.claude's login).
    assert!(!t.usage.refresh(&id).await);
    assert!(
        t.got(&id)
            .error
            .unwrap_or_default()
            .contains("management key")
    );
    set_key(&t, &id, "nope");
    assert!(!t.usage.refresh(&id).await);
    assert_eq!(
        t.got(&id).error.as_deref(),
        Some("Proxy request failed (401): invalid management key")
    );

    set_key(&t, &id, "mk");
    t.fake.seen.lock().unwrap().clear();
    assert!(t.usage.refresh(&id).await);
    let u = t.got(&id);
    assert_eq!(
        (u.error.as_deref(), u.plan.as_deref()),
        (None, Some("2 accounts"))
    );
    let accounts = u.accounts.clone().unwrap_or_default();
    let names: Vec<&str> = accounts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["one@example.com", "claude-two.json"]);
    let first: Vec<(&str, f64)> = accounts[0]
        .limits
        .iter()
        .map(|l| (l.id.as_str(), l.percent))
        .collect();
    assert_eq!(first, [("session", 40.), ("weekly", 10.)]);
    assert_eq!(accounts[1].limits, []);
    assert_eq!(
        accounts[1].error.as_deref(),
        Some("Usage request failed (401): token expired")
    );
    // The pool is the accounts that have numbers.
    let pool: Vec<(&str, f64)> = u
        .limits
        .iter()
        .map(|l| (l.id.as_str(), l.percent))
        .collect();
    assert_eq!(pool, [("session", 40.), ("weekly", 10.)]);
    // Each account's usage was asked for with its own token, by the proxy.
    let calls: Vec<Value> = t.seen().into_iter().filter_map(|r| r.json).collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["url"], json!(USAGE_URL));
    assert_eq!(calls[0]["header"]["Authorization"], json!("Bearer $TOKEN$"));
    let mut indexes: Vec<String> = calls
        .iter()
        .map(|b| b["auth_index"].as_str().unwrap().to_owned())
        .collect();
    indexes.sort();
    assert_eq!(indexes, ["2", "a1"]);
}

#[tokio::test]
async fn a_config_whose_settings_json_uses_a_proxy_gets_its_usage_from_it() {
    let t = test(proxy_answers("mk"));
    // A folder with no login of its own, whose settings.json sends Claude Code to the proxy.
    let dir = t.tmp.clone();
    std::fs::write(
        format!("{dir}/settings.json"),
        json!({ "env": { "ANTHROPIC_BASE_URL": "http://proxy.test", "ANTHROPIC_AUTH_TOKEN": "k" } }).to_string(),
    )
    .unwrap();
    let id = config(&t, |r| {
        r.name = "personal".into();
        r.config_dir = dir.clone();
        r.show_usage = true;
    });
    // Without the management key, that's what it asks for, rather than a login in the folder.
    assert!(!t.usage.refresh(&id).await);
    assert!(
        t.got(&id)
            .error
            .unwrap_or_default()
            .contains("management key")
    );
    // A management key without an api_url of its own.
    set_key(&t, &id, "mk");
    assert!(t.usage.refresh(&id).await);
    let u = t.got(&id);
    assert_eq!(u.plan.as_deref(), Some("2 accounts"));
    let pool: Vec<(&str, f64)> = u
        .limits
        .iter()
        .map(|l| (l.id.as_str(), l.percent))
        .collect();
    assert_eq!(pool, [("session", 40.), ("weekly", 10.)]);
    assert_eq!(t.seen().into_iter().filter(|r| r.json.is_some()).count(), 2);
}

#[test]
fn reads_a_settings_files_base_url() {
    assert_eq!(
        settings_base_url(r#"{"env":{"ANTHROPIC_BASE_URL":" http://p.test/// "}}"#).as_deref(),
        Some("http://p.test")
    );
    assert_eq!(
        settings_base_url(r#"{"env":{"ANTHROPIC_BASE_URL":"ftp://p"}}"#),
        None
    );
    assert_eq!(settings_base_url(r#"{"env":{}}"#), None);
    assert_eq!(settings_base_url("not json"), None);
}

#[test]
fn reads_a_rate_limit_events_windows() {
    let (out, limits) = read_rate_limit(
        &json!({ "rate_limit_info": { "status": "allowed", "unifiedWindows": { "five_hour": { "utilization": 0.1234, "resetsAt": 1_794_441_600 }, "seven_day": { "utilization": 0.5 } } } }),
    );
    assert_eq!(out, OutNews::Allowed);
    assert_eq!(
        limits,
        [
            lim_l(
                "session",
                "Session",
                12.3,
                Some("2026-11-12T00:00:00+00:00")
            ),
            lim_l("weekly", "Weekly", 50., None)
        ]
    );
    assert_eq!(read_rate_limit(&json!({})).0, OutNews::Unsaid);
}

fn lim_l(id: &str, label: &str, percent: f64, resets: Option<&str>) -> UsageLimit {
    UsageLimit {
        label: label.into(),
        ..lim(id, percent, resets)
    }
}
