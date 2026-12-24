//! The events that Claude Code and Codex send of themselves, as OpenTelemetry's logs: to this server, which keeps what is
//! known of each.

use std::io::Read;
use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::app::App;
use crate::platform::json;
use crate::platform::time;

pub const MOST: usize = 4 * 1024 * 1024;

fn endpoint(port: u16, run: &str) -> String {
    format!("http://127.0.0.1:{port}/api/otlp/{run}/v1/logs")
}
pub fn claude_env(port: u16, run: &str, secret: &str) -> Vec<(String, Option<String>)> {
    let env = [
        ("CLAUDE_CODE_ENABLE_TELEMETRY", "1".to_owned()),
        ("OTEL_LOGS_EXPORTER", "otlp".into()),
        ("OTEL_METRICS_EXPORTER", "none".into()),
        ("OTEL_TRACES_EXPORTER", "none".into()),
        ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "http/json".into()),
        ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", endpoint(port, run)),
        ("OTEL_EXPORTER_OTLP_LOGS_HEADERS", format!("Authorization=Bearer%20{secret}")),
        ("CLAUDE_CODE_OTEL_SHUTDOWN_TIMEOUT_MS", "5000".into()),
    ];
    env.into_iter().map(|(k, v)| (k.to_owned(), Some(v))).collect()
}
pub fn codex_overrides(port: u16, run: &str, secret: &str) -> Vec<String> {
    let (url, bearer) = (json!(endpoint(port, run)), json!(format!("Bearer {secret}")));
    vec![
        format!("otel.exporter={{otlp-http={{endpoint={url},protocol=\"json\",headers={{Authorization={bearer}}}}}}}"),
        "otel.environment=\"huntaway\"".into(),
        "otel.log_user_prompt=false".into(),
    ]
}

/// Whether a login has its events sent somewhere already.
pub fn codex_sends_own(toml: &str) -> bool {
    static OTEL: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^\s*(\[otel[\].]|otel\s*[.=])").ok());
    OTEL.as_ref().is_some_and(|r| r.is_match(toml))
}
pub fn claude_sends_own(settings: &str) -> bool {
    let settings: Value = json::from_str(settings).unwrap_or_default();
    settings["env"].as_object().into_iter().flatten().any(|(k, _)| k == "CLAUDE_CODE_ENABLE_TELEMETRY" || k.starts_with("OTEL_"))
}

/// Unpacked, unless it is too much.
pub fn gunzip(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let most = u64::try_from(MOST).ok()? + 1;
    flate2::read::GzDecoder::new(bytes).take(most).read_to_end(&mut out).ok()?;
    (out.len() <= MOST).then_some(out)
}

fn value(v: &Value) -> Value {
    let Some((kind, v)) = v.as_object().and_then(|o| o.iter().next()) else { return Value::Null };
    match kind.as_str() {
        "stringValue" | "boolValue" => v.clone(),
        "intValue" | "doubleValue" => number(v).map_or(Value::Null, |n| json!(n)),
        "arrayValue" => v["values"].as_array().into_iter().flatten().map(value).collect(),
        "kvlistValue" => Value::Object(attributes(&v["values"])),
        _ => Value::Null,
    }
}
fn attributes(list: &Value) -> Map<String, Value> {
    let one = |kv: &Value| Some((kv["key"].as_str()?.to_owned(), value(&kv["value"])));
    list.as_array().into_iter().flatten().filter_map(one).collect()
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n| n.is_finite())
}
pub fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        // A number that came as text may be whole.
        Some(Value::Number(n)) => n.as_f64().filter(|n| n.fract() == 0.0).map_or_else(|| n.to_string(), |n| format!("{n:.0}")),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

const KEPT: [&str; 22] = [
    "request_id",
    "attempt",
    "event.sequence",
    "event.kind",
    "prompt_length",
    "decision_type",
    "error_type",
    "tool_result_size_bytes",
    "tool_input_size_bytes",
    "mcp_server_scope",
    "ttft_ms",
    "tool_token_count",
    "speed",
    "query_source",
    "subagent_type",
    "pre_tokens",
    "post_tokens",
    "trigger",
    "slug",
    "auth_mode",
    "terminal.type",
    "otel.environment",
];

/// The rows of `agent_events` in what was sent: what they say, and never what was typed.
pub fn rows(sent: &Value, now: &str) -> Vec<Value> {
    let each = |v: &Value, key: &str| v[key].as_array().cloned().unwrap_or_default();
    let mut rows = vec![];
    for logs in each(sent, "resourceLogs") {
        let of = attributes(&logs["resource"]["attributes"]);
        let service = text(of.get("service.name"));
        let runtime = ["codex", "claude"].into_iter().find(|r| service.starts_with(r)).unwrap_or(&service).to_owned();
        let version = text(of.get("service.version"));
        let records = each(&logs, "scopeLogs").into_iter().flat_map(|s| each(&s, "logRecords"));
        rows.extend(records.filter_map(|r| row(&r, &runtime, &version, now)));
    }
    rows
}

fn row(record: &Value, runtime: &str, version: &str, now: &str) -> Option<Value> {
    let a = attributes(&record["attributes"]);
    let first = |keys: &[&str]| keys.iter().find_map(|k| a.get(*k).filter(|v| !v.is_null()));
    let word = |keys: &[&str]| text(first(keys));
    #[expect(clippy::cast_possible_truncation, reason = "a count, which is far smaller")]
    let count = |keys: &[&str]| first(keys).and_then(number).filter(|n| *n > 0.0).map_or(0, |n| n.round() as i64);
    let name = first(&["event.name"]).or_else(|| record.get("eventName")).or_else(|| record["body"].get("stringValue"));
    let name = text(name);
    let event = ["claude_code.", "codex."].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(&name);
    if event.is_empty() || event.len() > 64 || !event.chars().all(|c| c.is_ascii_alphanumeric() || "_.".contains(c)) {
        return None;
    }
    let nanos = ["timeUnixNano", "observedTimeUnixNano"].iter().find_map(|k| number(&record[*k]));
    #[expect(clippy::cast_possible_truncation, reason = "a time in milliseconds")]
    let at = nanos.filter(|n| *n > 0.0).map(|n| time::iso((n / 1e6) as i64));
    let stamped = a.get("event.timestamp").map(|v| text(Some(v)));
    let failed = ["api_error", "api_request", "sse_event"].contains(&event);
    let attrs: Map<String, Value> = a.iter().filter(|(k, _)| KEPT.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    Some(json!({
        "ts": stamped.or(at).unwrap_or_else(|| now.to_owned()),
        "runtime": runtime,
        "agent_version": if version.is_empty() { word(&["app.version"]) } else { version.to_owned() },
        "event": event,
        "session_id": word(&["session.id", "conversation.id"]),
        "prompt_id": word(&["prompt.id"]),
        "model": word(&["model"]),
        "tool": word(&["tool_name"]),
        "decision": word(&["decision"]),
        "decision_source": word(&["source", "decision_source"]),
        "success": a.get("success").map_or(-1, |v| i64::from(*v == json!(true) || *v == json!("true"))),
        "duration_ms": count(&["duration_ms"]),
        "status_code": count(&["status_code", "http.response.status_code"]),
        "input_tokens": count(&["input_tokens", "input_token_count"]),
        "output_tokens": count(&["output_tokens", "output_token_count"]),
        "cache_read_tokens": count(&["cache_read_tokens", "cached_token_count"]),
        "cache_write_tokens": count(&["cache_creation_tokens"]),
        "reasoning_tokens": count(&["reasoning_token_count", "reasoning_tokens"]),
        "cost_usd": first(&["cost_usd"]).and_then(number).unwrap_or_default(),
        "error": if failed { word(&["error", "error.message"]) } else { String::new() },
        "attrs": attrs,
    }))
}

/// `POST /api/otlp/{run}/v1/{signal}`: what a run's agent tells of itself. Its logs are kept; the rest is thanked for.
pub async fn take(State(app): State<App>, Path((run, signal)): Path<(String, String)>, headers: HeaderMap, body: Body) -> Response {
    let no = |status: StatusCode, why: &str| crate::http::json(status, &json!({"error": why}));
    let done = || crate::http::json(StatusCode::OK, &json!({}));
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !["logs", "metrics", "traces"].contains(&signal.as_str()) {
        return no(StatusCode::NOT_FOUND, "not found");
    }
    if !text(header::AUTHORIZATION).strip_prefix("Bearer ").is_some_and(|secret| app.identity.is_run_secret(&run, secret)) {
        return no(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if !text(header::CONTENT_TYPE).contains("json") {
        return no(StatusCode::UNSUPPORTED_MEDIA_TYPE, "only OTLP/JSON is taken");
    }
    let Ok(body) = axum::body::to_bytes(body, MOST).await else { return no(StatusCode::PAYLOAD_TOO_LARGE, "over 4 MB") };
    if signal != "logs" {
        return done();
    }
    let unpacked = if text(header::CONTENT_ENCODING).contains("gzip") { gunzip(&body) } else { Some(body.to_vec()) };
    let Some(unpacked) = unpacked else { return no(StatusCode::PAYLOAD_TOO_LARGE, "over 4 MB") };
    let Ok(sent) = json::from_slice::<Value>(&unpacked) else { return no(StatusCode::BAD_REQUEST, "not JSON") };
    if let Err(e) = super::agent_events(&app, &run, rows(&sent, &time::now())) {
        crate::warn!("telemetry", "keeping run {run}'s events: {e}");
    }
    done()
}
