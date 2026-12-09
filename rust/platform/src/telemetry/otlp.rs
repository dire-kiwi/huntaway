//! The agents' own OpenTelemetry (apps/server/src/platform/telemetry/otlp.ts): the variables a run gets to send its
//! agent's log events here (`/api/otlp/<run>/v1/logs` with the run's own secret), and each record mapped onto
//! `agent_events`' columns, keeping only a fixed list of attributes (`KEEP`): the agents' identity attributes and
//! Codex's tool arguments and output never leave the machine.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::js_num;

/// Where the receiver is, under the server's internal URL.
pub const OTLP_PREFIX: &str = "/api/otlp/";

/// The most a request may be, gzipped or not.
pub const OTLP_MAX_BODY: usize = 4 * 1024 * 1024;

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    const KEEP: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    percent_encoding::utf8_percent_encode(s, KEEP).to_string()
}

/// Where run `run` sends its log events.
pub fn logs_url(internal_url: &str, run: &str) -> String {
    format!(
        "{internal_url}{OTLP_PREFIX}{}/v1/logs",
        encode_uri_component(run)
    )
}

/// The environment a Claude Code run gets to send its events here.
pub fn claude_env(url: &str, secret: &str) -> Vec<(String, String)> {
    [
        ("CLAUDE_CODE_ENABLE_TELEMETRY", "1".to_string()),
        ("OTEL_LOGS_EXPORTER", "otlp".into()),
        ("OTEL_METRICS_EXPORTER", "none".into()),
        ("OTEL_TRACES_EXPORTER", "none".into()),
        ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "http/json".into()),
        ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", url.into()),
        (
            "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
            format!("Authorization=Bearer%20{secret}"),
        ),
        // Its default is 2 s, which the docs say to raise if events are lost when it exits.
        ("CLAUDE_CODE_OTEL_SHUTDOWN_TIMEOUT_MS", "5000".into()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `-c` overrides a Codex run's app-server gets to send its events here.
pub fn codex_overrides(url: &str, secret: &str) -> Vec<String> {
    vec![
        format!(
            "otel.exporter={{otlp-http={{endpoint={},protocol=\"json\",headers={{Authorization={}}}}}}}",
            toml_string(url),
            toml_string(&format!("Bearer {secret}"))
        ),
        "otel.environment=\"huntaway\"".into(),
        "otel.log_user_prompt=false".into(),
    ]
}

/// Whether a variable is one that makes Claude Code export its own telemetry.
pub fn own_telemetry_var(name: &str) -> bool {
    name == "CLAUDE_CODE_ENABLE_TELEMETRY" || name.starts_with("OTEL_")
}

/// Whether a Codex `config.toml` sets up OpenTelemetry of its own.
pub fn codex_toml_sends_own(toml: &str) -> bool {
    static OWN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^\s*(\[otel[\].]|otel\s*[.=])").unwrap());
    OWN.is_match(toml)
}

/// Whether a Claude Code `settings.json` (or managed settings) gives its agents telemetry variables of their own.
pub fn claude_settings_send_own(text: &str) -> bool {
    match huntaway_protocol::json_text::from_str::<Value>(text) {
        Ok(Value::Object(o)) => match o.get("env") {
            Some(Value::Object(env)) => env.keys().any(|k| own_telemetry_var(k)),
            _ => false,
        },
        _ => false,
    }
}

// ---------- mapping ----------

fn number_of(v: &Value) -> Value {
    match v {
        Value::String(s) => s.trim().parse::<f64>().map(js_num).unwrap_or(Value::Null),
        Value::Number(_) => v.clone(),
        _ => Value::Null,
    }
}

/// An OTLP AnyValue as a plain value.
fn any_value(v: &Value) -> Value {
    let Some(o) = v.as_object() else {
        return Value::Null;
    };
    if let Some(s) = o.get("stringValue") {
        return s.clone();
    }
    if let Some(i) = o.get("intValue") {
        return number_of(i);
    }
    if let Some(d) = o.get("doubleValue") {
        return number_of(d);
    }
    if let Some(b) = o.get("boolValue") {
        return Value::Bool(b == &Value::Bool(true));
    }
    if let Some(a) = o.get("arrayValue") {
        return match a.get("values") {
            Some(Value::Array(values)) => Value::Array(values.iter().map(any_value).collect()),
            _ => Value::Array(vec![]),
        };
    }
    if let Some(kv) = o.get("kvlistValue") {
        return Value::Object(attrs_of(kv.get("values").unwrap_or(&Value::Null)));
    }
    Value::Null
}

fn attrs_of(list: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(list) = list.as_array() else {
        return out;
    };
    for kv in list {
        if let Some(key) = kv.get("key").and_then(Value::as_str) {
            out.insert(
                key.into(),
                any_value(kv.get("value").unwrap_or(&Value::Null)),
            );
        }
    }
    out
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Attributes kept in `attrs` besides those mapped onto columns. Everything else is dropped.
const KEEP: [&str; 22] = [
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

/// Events whose `error` (or `error.message`) is the API's, and so is kept.
const ERROR_EVENTS: [&str; 3] = ["api_error", "api_request", "sse_event"];

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.trim().is_empty() => {
            s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
        }
        _ => None,
    }
}

fn str_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) => super::js_string(f),
            None => n.to_string(),
        },
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn uint(v: Option<&Value>) -> Value {
    match num(v) {
        Some(n) if n > 0.0 => json!(n.round() as u64),
        _ => json!(0),
    }
}

/// `a[x] ?? a[y]`: the first that's there and not null.
fn either<'a>(a: &'a Map<String, Value>, x: &str, y: &str) -> Option<&'a Value> {
    a.get(x).filter(|v| !v.is_null()).or_else(|| a.get(y))
}

/// The `agent_events` rows of an ExportLogsServiceRequest. `now` is the time for a record that has none.
pub fn map_request(v: &Value, now: &str) -> Vec<Map<String, Value>> {
    let mut rows = vec![];
    for rl in list(v, "resourceLogs") {
        let res = attrs_of(
            rl.get("resource")
                .and_then(|r| r.get("attributes"))
                .unwrap_or(&Value::Null),
        );
        let service = str_of(res.get("service.name"));
        let runtime = if service.starts_with("codex") {
            "codex".to_string()
        } else if service.starts_with("claude") {
            "claude".to_string()
        } else {
            service
        };
        let version = str_of(res.get("service.version"));
        for sl in list(rl, "scopeLogs") {
            for rec in list(sl, "logRecords") {
                if let Some(row) = map_record(rec, &runtime, &version, now) {
                    rows.push(row);
                }
            }
        }
    }
    rows
}

/// One log record's row, or None for one that isn't an event.
pub fn map_record(
    rec: &Value,
    runtime: &str,
    version: &str,
    now: &str,
) -> Option<Map<String, Value>> {
    static EVENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.]+$").unwrap());
    let a = attrs_of(rec.get("attributes").unwrap_or(&Value::Null));
    let body = rec
        .get("body")
        .and_then(|b| b.get("stringValue"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let named = a
        .get("event.name")
        .filter(|v| !v.is_null())
        .or_else(|| rec.get("eventName").filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or(Value::String(body));
    let named = str_of(Some(&named));
    let event = named
        .strip_prefix("claude_code.")
        .or_else(|| named.strip_prefix("codex."))
        .unwrap_or(&named)
        .to_string();
    if event.is_empty() || !EVENT.is_match(&event) || event.chars().count() > 64 {
        return None;
    }
    let nanos = num(rec.get("timeUnixNano")).or_else(|| num(rec.get("observedTimeUnixNano")));
    let ts = match a.get("event.timestamp") {
        Some(t) => str_of(Some(t)),
        None => match nanos {
            Some(n) if n > 0.0 => iso_of_millis(n / 1e6),
            _ => now.to_string(),
        },
    };
    let success = match a.get("success") {
        None => -1,
        Some(Value::Bool(true)) => 1,
        Some(Value::String(s)) if s == "true" => 1,
        Some(_) => 0,
    };
    let mut attrs = Map::new();
    for (k, x) in &a {
        if KEEP.contains(&k.as_str()) {
            attrs.insert(k.clone(), x.clone());
        }
    }
    let s = |k: &str| str_of(a.get(k));
    let agent_version = if version.is_empty() {
        s("app.version")
    } else {
        version.to_string()
    };
    let mut row = Map::new();
    row.insert("ts".into(), json!(ts));
    row.insert("runtime".into(), json!(runtime));
    row.insert("agent_version".into(), json!(agent_version));
    row.insert("event".into(), json!(event));
    row.insert(
        "session_id".into(),
        json!(str_of(either(&a, "session.id", "conversation.id"))),
    );
    row.insert("prompt_id".into(), json!(s("prompt.id")));
    row.insert("model".into(), json!(s("model")));
    row.insert("tool".into(), json!(s("tool_name")));
    row.insert("decision".into(), json!(s("decision")));
    row.insert(
        "decision_source".into(),
        json!(str_of(either(&a, "source", "decision_source"))),
    );
    row.insert("success".into(), json!(success));
    row.insert("duration_ms".into(), uint(a.get("duration_ms")));
    row.insert(
        "status_code".into(),
        uint(either(&a, "status_code", "http.response.status_code")),
    );
    row.insert(
        "input_tokens".into(),
        uint(either(&a, "input_tokens", "input_token_count")),
    );
    row.insert(
        "output_tokens".into(),
        uint(either(&a, "output_tokens", "output_token_count")),
    );
    row.insert(
        "cache_read_tokens".into(),
        uint(either(&a, "cache_read_tokens", "cached_token_count")),
    );
    row.insert(
        "cache_write_tokens".into(),
        uint(a.get("cache_creation_tokens")),
    );
    row.insert(
        "reasoning_tokens".into(),
        uint(either(&a, "reasoning_token_count", "reasoning_tokens")),
    );
    row.insert(
        "cost_usd".into(),
        num(a.get("cost_usd")).map(js_num).unwrap_or(json!(0)),
    );
    row.insert(
        "error".into(),
        json!(if ERROR_EVENTS.contains(&event.as_str()) {
            str_of(either(&a, "error", "error.message"))
        } else {
            String::new()
        }),
    );
    row.insert("attrs".into(), Value::Object(attrs));
    Some(row)
}

/// Milliseconds since the epoch as an ISO time (a record's own time, not the clock).
fn iso_of_millis(ms: f64) -> String {
    chrono::DateTime::from_timestamp_millis(ms.floor() as i64)
        .map(huntaway_store::columns::timestamp)
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(o: Value) -> Value {
        Value::Array(
            o.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| {
                    let value = match v {
                        Value::Number(n) if n.is_i64() => json!({"intValue": n.to_string()}),
                        Value::Number(n) => json!({"doubleValue": n}),
                        Value::Bool(b) => json!({"boolValue": b}),
                        other => json!({"stringValue": other}),
                    };
                    json!({"key": k, "value": value})
                })
                .collect(),
        )
    }

    pub fn claude_request() -> Value {
        json!({"resourceLogs": [{
            "resource": {"attributes": kv(json!({"service.name": "claude-code", "service.version": "2.1.300", "host.name": "laptop"}))},
            "scopeLogs": [{"logRecords": [
                {"timeUnixNano": "1762596000000000000", "body": {"stringValue": "claude_code.api_request"},
                 "attributes": kv(json!({"event.name": "api_request", "event.timestamp": "2026-11-08T10:00:00.000Z",
                    "session.id": "sess-1", "prompt.id": "prompt-1", "user.email": "me@example.com",
                    "user.account_uuid": "acct", "organization.id": "org", "model": "claude-opus-5-5", "cost_usd": 0.25,
                    "duration_ms": 1200, "input_tokens": 10, "output_tokens": 20, "cache_read_tokens": 300,
                    "cache_creation_tokens": 40, "request_id": "req_1"}))},
                {"body": {"stringValue": "claude_code.tool_result"},
                 "attributes": kv(json!({"event.name": "tool_result", "tool_name": "Bash", "success": "false", "duration_ms": 50,
                    "error": "rm: /home/me/secret: denied"}))},
                {"body": {"stringValue": "claude_code.user_prompt"},
                 "attributes": kv(json!({"event.name": "user_prompt", "prompt_length": 12, "prompt": "my secret"}))}
            ]}]
        }]})
    }

    fn codex_request() -> Value {
        json!({"resourceLogs": [{
            "resource": {"attributes": kv(json!({"service.name": "codex_app_server", "service.version": "0.200.0"}))},
            "scopeLogs": [{"logRecords": [
                {"attributes": kv(json!({"event.name": "codex.tool_result", "conversation.id": "conv-1",
                    "user.email": "me@example.com", "user.account_id": "acct", "tool_name": "shell",
                    "arguments": "cat ~/.ssh/id_rsa", "output": "-----BEGIN", "success": "true", "duration_ms": 7}))},
                {"attributes": kv(json!({"event.name": "codex.sse_event", "conversation.id": "conv-1",
                    "event.kind": "response.completed", "model": "gpt-5.5", "input_token_count": 100,
                    "output_token_count": 5, "cached_token_count": 80, "reasoning_token_count": 2}))}
            ]}]
        }]})
    }

    const NOW: &str = "2026-11-08T10:00:00.000Z";

    #[test]
    fn their_events_map_onto_columns_without_who_they_are_or_what_their_tools_saw() {
        let rows = map_request(&claude_request(), NOW);
        assert_eq!(rows.len(), 3);
        let (api, tool, prompt) = (&rows[0], &rows[1], &rows[2]);
        assert_eq!(api["event"], "api_request");
        assert_eq!(api["runtime"], "claude");
        assert_eq!(api["agent_version"], "2.1.300");
        assert_eq!(api["session_id"], "sess-1");
        assert_eq!(api["prompt_id"], "prompt-1");
        assert_eq!(api["model"], "claude-opus-5-5");
        assert_eq!(api["cost_usd"], 0.25);
        assert_eq!(api["cache_write_tokens"], 40);
        assert_eq!(api["attrs"], json!({"request_id": "req_1"}));
        assert_eq!(tool["tool"], "Bash");
        assert_eq!(tool["success"], 0);
        assert_eq!(tool["error"], "", "a tool's error can say what it ran");
        assert_eq!(prompt["attrs"], json!({"prompt_length": 12}));
        let all = serde_json::to_string(&rows).unwrap();
        for secret in [
            "me@example.com",
            "acct",
            "org",
            "laptop",
            "my secret",
            "/home/me/secret",
        ] {
            assert!(!all.contains(secret), "{secret}");
        }
        let codex = map_request(&codex_request(), NOW);
        assert_eq!(codex.len(), 2);
        assert_eq!(codex[0]["event"], "tool_result");
        assert_eq!(codex[0]["runtime"], "codex");
        assert_eq!(codex[0]["session_id"], "conv-1");
        assert_eq!(codex[0]["success"], 1);
        assert_eq!(codex[0]["ts"], NOW, "no time of its own: now");
        assert_eq!(codex[1]["input_tokens"], 100);
        assert_eq!(codex[1]["cache_read_tokens"], 80);
        assert_eq!(codex[1]["reasoning_tokens"], 2);
        assert_eq!(
            codex[1]["attrs"],
            json!({"event.kind": "response.completed"})
        );
        let c_all = serde_json::to_string(&codex).unwrap();
        for secret in ["me@example.com", "acct", "id_rsa", "BEGIN"] {
            assert!(!c_all.contains(secret), "{secret}");
        }
        assert!(map_request(&json!({"nonsense": true}), NOW).is_empty());
    }

    #[test]
    fn logins_that_send_their_own_are_found() {
        assert!(codex_toml_sends_own(
            "model = \"x\"\n\n[otel]\nenvironment = \"corp\"\n"
        ));
        assert!(codex_toml_sends_own("otel.environment = \"x\""));
        assert!(!codex_toml_sends_own("model = \"otel\""));
        assert!(claude_settings_send_own(
            r#"{"env":{"OTEL_EXPORTER_OTLP_ENDPOINT":"https://corp"}}"#
        ));
        assert!(!claude_settings_send_own("{}"));
        assert!(!claude_settings_send_own(r#"{"env":"x"}"#));
        assert_eq!(
            logs_url("http://127.0.0.1:1", "a b"),
            "http://127.0.0.1:1/api/otlp/a%20b/v1/logs"
        );
    }
}
