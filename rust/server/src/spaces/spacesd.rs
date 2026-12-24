//! spacesd, the server in each Space: its viewer's tickets, and the Cua Driver it runs, over MCP.

use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

use super::wire::{Fields, Message, refused_by, unframed};
use crate::platform::json;
use crate::platform::text::cut;

/// Where a Space's spacesd is, and the token it takes.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}
const QUIET: &str = "spacesd isn't answering";

impl Endpoint {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// One of its gRPC calls: the message it is answered with.
    async fn grpc(&self, http: &reqwest::Client, path: &str, message: Message) -> Result<Grpc, String> {
        let kind = "application/grpc-web+proto";
        let asked =
            http.post(self.url(path)).bearer_auth(&self.token).header("x-grpc-web", "1").header(header::ACCEPT, kind).header(header::CONTENT_TYPE, kind);
        let answer = asked.body(message.framed()).send().await.map_err(|_| QUIET)?;
        let (status, headers) = (answer.status(), answer.headers().clone());
        let body = answer.bytes().await.map_err(|_| QUIET)?;
        Ok(Grpc { status, headers, body: body.to_vec() })
    }
    /// The same, when it is only refused or not.
    pub async fn call(&self, http: &reqwest::Client, path: &str, message: Message) -> Result<Vec<u8>, Failed> {
        let quiet = |why: String| Failed { status: 0, why };
        let r = self.grpc(http, path, message).await.map_err(quiet)?;
        if let Some(refused) = refused_by(&r.headers) {
            return Err(Failed { status: refused.status, why: refused.to_string() });
        }
        if r.status != StatusCode::OK {
            return Err(quiet(format!("spacesd answered {}", r.status.as_u16())));
        }
        match unframed(&r.body) {
            None => Err(quiet("the answer didn't parse".into())),
            Some(Err(refused)) => Err(Failed { status: refused.status, why: refused.to_string() }),
            Some(Ok(message)) => Ok(message.unwrap_or_default().to_vec()),
        }
    }

    /// Whether it answers yet.
    pub async fn is_healthy(&self, http: &reqwest::Client) -> Result<(), String> {
        let answer = http.get(self.url("/health")).timeout(Duration::from_secs(10)).send().await.map_err(|_| QUIET)?;
        match answer.status().as_u16() {
            200 | 204 => Ok(()),
            status => Err(format!("spacesd answered its health check with {status}")),
        }
    }

    /// A ticket for its viewer, which may only watch or also use the desktop.
    pub async fn viewer_ticket(&self, http: &reqwest::Client, seconds: u64, interactive: bool) -> Result<String, String> {
        let r = self.grpc(http, "/cua.env.v1.SystemService/CreateViewerTicket", ticket_request(seconds, interactive)).await?;
        if let Some(refused) = refused_by(&r.headers) {
            return Err(format!("spacesd refused a viewer ticket ({refused})"));
        }
        if r.status != StatusCode::OK {
            return Err(format!("spacesd answered {}", r.status.as_u16()));
        }
        ticket_in(&r.body)
    }

    /// Asks its Cua Driver something in a session of it, which is opened when there is none (or it is there no more).
    pub async fn driver(&self, http: &reqwest::Client, session: &mut Option<String>, method: &str, params: &Value) -> Result<Value, String> {
        let known = session.is_some();
        if !known {
            *session = self.open(http).await?;
        }
        let body = request(2, method, params);
        let mut r = self.mcp(http, &body, session.as_deref()).await?;
        if known && (r.status == StatusCode::NOT_FOUND || r.status == StatusCode::BAD_REQUEST) {
            *session = self.open(http).await?;
            r = self.mcp(http, &body, session.as_deref()).await?;
        }
        match r.status {
            StatusCode::OK => answer_in(&r.kind, &r.text, 2),
            StatusCode::UNAUTHORIZED => Err("spacesd refused the Space's token".into()),
            status => Err(format!("spacesd answered {}", status.as_u16())),
        }
    }
    async fn open(&self, http: &reqwest::Client) -> Result<Option<String>, String> {
        let hello = json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "huntaway", "version": "1"}});
        let r = self.mcp(http, &request(1, "initialize", &hello), None).await?;
        match r.status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err("spacesd refused the Space's token".into()),
            status => return Err(format!("spacesd answered {}", status.as_u16())),
        }
        if r.session.is_some() {
            self.mcp(http, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(), r.session.as_deref()).await?;
        }
        Ok(r.session)
    }
    async fn mcp(&self, http: &reqwest::Client, body: &str, session: Option<&str>) -> Result<Said, String> {
        let asked = http
            .post(self.url("/mcp"))
            .bearer_auth(&self.token)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::CONTENT_TYPE, "application/json")
            .header("mcp-protocol-version", PROTOCOL)
            .timeout(Duration::from_secs(180))
            .body(body.to_owned());
        let asked = session.iter().fold(asked, |a, s| a.header("mcp-session-id", *s));
        let r = asked.send().await.map_err(|_| QUIET)?;
        let header = |name: &str| Some(r.headers().get(name)?.to_str().ok()?.to_owned());
        let (session, kind) = (header("mcp-session-id"), header("content-type").unwrap_or_default());
        Ok(Said { status: r.status(), session, kind, text: r.text().await.map_err(|_| QUIET)? })
    }
}

struct Grpc {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}
/// Why a call failed, with its gRPC status when it was refused.
pub struct Failed {
    pub status: u32,
    pub why: String,
}

const VIEW_ONLY: u64 = 1;
const ALLOW_ACTIVATION: u64 = 3;
fn ticket_request(seconds: u64, interactive: bool) -> Message {
    let lasts = Message::default().uint(1, seconds);
    let asked = Message::default().message(1, &lasts).uint(2, if interactive { ALLOW_ACTIVATION } else { VIEW_ONLY });
    if interactive { asked.uint(3, 1).bytes(4, "~") } else { asked }
}
fn ticket_in(body: &[u8]) -> Result<String, String> {
    match unframed(body) {
        None => Err("spacesd's answer didn't parse".into()),
        Some(Err(refused)) => Err(format!("spacesd refused a viewer ticket ({refused})")),
        Some(Ok(None)) => Err("spacesd answered without a viewer ticket".into()),
        Some(Ok(Some(message))) => {
            let ticket = Fields::read(message).and_then(|f| f.bytes(1).map(|t| String::from_utf8_lossy(t).into_owned()));
            ticket.filter(|t| !t.is_empty()).ok_or_else(|| "spacesd's viewer ticket didn't parse".into())
        }
    }
}

// Its viewer, through this server.

/// What a page of a Space's may do: nothing in the board's name, as it is another origin to it.
const SANDBOX: &str = "sandbox allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock";
/// Those of one connection, which another has its own of.
const HOP_BY_HOP: [&str; 10] =
    ["connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade", "host", "content-length"];

/// What a Space is told of a request: not who the browser is to the board.
pub fn request_headers(headers: &HeaderMap) -> HeaderMap {
    let kept = |name: &HeaderName| !HOP_BY_HOP.contains(&name.as_str()) && !["cookie", "origin", "referer"].contains(&name.as_str());
    headers.iter().filter(|(k, _)| kept(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}
fn sandboxed(given: &str) -> String {
    let own = |d: &&str| !["sandbox", "frame-ancestors"].iter().any(|n| d.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(n)));
    let policies = given.split(',').map(|p| p.split(';').map(str::trim).filter(|d| !d.is_empty()).filter(own).collect::<Vec<_>>().join("; "));
    let policies: Vec<String> = policies.filter(|p| !p.is_empty()).chain([format!("frame-ancestors 'self'; {SANDBOX}")]).collect();
    policies.join(", ")
}
/// What the browser is told of a Space's answer: nothing that could change the board's own origin.
pub fn response_headers(headers: &HeaderMap, prefix: &str) -> HeaderMap {
    let mut out = HeaderMap::new();
    let mut policies = vec![];
    for (name, value) in headers {
        let dropped = ["set-cookie", "set-cookie2", "service-worker-allowed", "clear-site-data"].contains(&name.as_str());
        if name == header::CONTENT_SECURITY_POLICY {
            policies.extend(value.to_str().ok());
        } else if name == header::LOCATION {
            let own = value.to_str().ok().filter(|v| v.starts_with('/') && !v.starts_with("//"));
            let value = own.and_then(|v| HeaderValue::from_str(&format!("{prefix}{v}")).ok()).unwrap_or_else(|| value.clone());
            out.append(name, value);
        } else if !dropped && !HOP_BY_HOP.contains(&name.as_str()) {
            out.append(name, value.clone());
        }
    }
    let policy = HeaderValue::from_str(&sandboxed(&policies.join(", "))).unwrap_or_else(|_| HeaderValue::from_static(SANDBOX));
    out.insert(header::CONTENT_SECURITY_POLICY, policy);
    out
}

// Its Cua Driver.

const PROTOCOL: &str = "2025-06-18";
struct Said {
    status: StatusCode,
    session: Option<String>,
    kind: String,
    text: String,
}
/// Its tools about Spaces of its own, which the board's are instead of.
pub const HIDDEN_TOOLS: [&str; 10] = [
    "create_space",
    "fork_space",
    "list_spaces",
    "delete_space",
    "stop_space",
    "start_space",
    "space_bash",
    "share_tcp_port",
    "list_tcp_shares",
    "stop_tcp_share",
];

fn request(id: i64, method: &str, params: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}
fn answer_in(kind: &str, body: &str, id: i64) -> Result<Value, String> {
    let messages: Vec<Value> = if kind.contains("text/event-stream") {
        let body = body.replace("\r\n", "\n");
        let data = |event: &str| event.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim_start).collect::<Vec<_>>().join("\n");
        body.split("\n\n").filter_map(|e| json::from_str(&data(e)).ok()).collect()
    } else {
        json::from_str(body).into_iter().collect()
    };
    let each = messages.into_iter().flat_map(|m| if let Value::Array(all) = m { all } else { vec![m] });
    let Some(mut m) = each.into_iter().find(|m| m["id"] == id) else { return Err("Cua Driver's answer didn't parse".into()) };
    if m["error"].is_object() {
        return Err(format!("Cua Driver: {}", m["error"]["message"].as_str().unwrap_or("error")));
    }
    if m.get("result").is_none() {
        return Err("Cua Driver answered without a result".into());
    }
    Ok(m["result"].take())
}

/// The tools it lists that are for agents.
pub fn tools_in(listed: &Value) -> Vec<Value> {
    let is_ours = |t: &&Value| t["name"].as_str().is_some_and(|n| !HIDDEN_TOOLS.contains(&n));
    listed["tools"].as_array().into_iter().flatten().filter(is_ours).cloned().collect()
}
pub fn only_looks(tool: &Value) -> bool {
    tool["annotations"]["readOnlyHint"] == true
}
fn name_of(tool: &Value) -> String {
    format!("{}{}", tool["name"].as_str().unwrap_or_default(), if only_looks(tool) { " (read-only)" } else { "" })
}
/// A line of each.
pub fn summary(tools: &[Value]) -> String {
    let line = |t: &Value| {
        let known: Vec<&str> = t["inputSchema"]["properties"].as_object().into_iter().flat_map(|p| p.keys().map(String::as_str)).collect();
        let needed = t["inputSchema"]["required"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let mut args: Vec<&str> = needed.filter(|r| known.contains(r)).collect();
        let mut others: Vec<&str> = known.iter().copied().filter(|p| !args.contains(p) && *p != "session").collect();
        others.sort_unstable();
        args.extend(others);
        let about = t["description"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
        let first = about.match_indices(". ").next().map_or(about, |(at, _)| &about[..=at]);
        format!("- {}({}): {}", name_of(t), args.join(", "), cut(first, 160))
    };
    tools.iter().map(line).collect::<Vec<_>>().join("\n")
}
/// One of them in full.
pub fn detail(tool: &Value) -> String {
    let none = json!({});
    let takes = tool.get("inputSchema").unwrap_or(&none);
    let takes = serde_json::to_string_pretty(takes).unwrap_or_default();
    format!("{}\n\n{}\n\nArguments (JSON Schema):\n{}", name_of(tool), tool["description"].as_str().unwrap_or_default(), cut(&takes, 30_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewers_ticket() {
        assert_eq!(ticket_request(3600, true).framed(), [0, 0, 0, 0, 12, 0x0a, 3, 0x08, 0x90, 0x1c, 0x10, 3, 0x18, 1, 0x22, 1, 0x7e]);
        let framed = |m: Message| ticket_in(&m.framed());
        assert_eq!(framed(Message::default().bytes(1, "v1.abc").bytes(3, "/viewer/")).unwrap(), "v1.abc");
        assert_eq!(framed(Message::default().uint(2, 1)).unwrap_err(), "spacesd's viewer ticket didn't parse");
        assert_eq!(ticket_in(&[]).unwrap_err(), "spacesd answered without a viewer ticket");
        assert_eq!(ticket_in(&[0, 0, 0, 0, 9, 1, 2]).unwrap_err(), "spacesd's answer didn't parse");
    }

    fn headers(all: &[(&'static str, &'static str)]) -> HeaderMap {
        all.iter().map(|(k, v)| (HeaderName::from_static(k), HeaderValue::from_static(v))).collect()
    }

    #[test]
    fn a_space_is_another_origin_to_the_board() {
        let own = format!("frame-ancestors 'self'; {SANDBOX}");
        assert!(!SANDBOX.contains("allow-same-origin"));
        let policy = |given: &[(&'static str, &'static str)]| response_headers(&headers(given), "/p")["content-security-policy"].to_str().unwrap().to_owned();
        assert_eq!(policy(&[("content-type", "text/html")]), own);
        assert_eq!(policy(&[("content-security-policy", "sandbox allow-scripts allow-same-origin; script-src *")]), format!("script-src *, {own}"));
        let two = "script-src * 'unsafe-inline', SANDBOX allow-same-origin, , ;frame-ancestors *";
        assert_eq!(policy(&[("content-security-policy", two)]), format!("script-src * 'unsafe-inline', {own}"));
        let given = [("set-cookie", "ia.token=x; Path=/"), ("service-worker-allowed", "/"), ("clear-site-data", "\"storage\""), ("location", "/viewer/")];
        let told = response_headers(&headers(&given), "/api/spaces/v/t");
        assert_eq!((told.len(), &told["location"]), (2, &HeaderValue::from_static("/api/spaces/v/t/viewer/")));
        assert_eq!(response_headers(&headers(&[("location", "//evil.test/")]), "/p")["location"], "//evil.test/");
        let asked =
            [("cookie", "a=b"), ("host", "board"), ("connection", "keep-alive"), ("origin", "http://board"), ("x-cua-env-authorization", "Bearer v1.x")];
        assert_eq!(request_headers(&headers(&asked)), headers(&[("x-cua-env-authorization", "Bearer v1.x")]));
    }

    #[test]
    fn the_drivers_answers_and_tools() {
        let events = "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"x\"}\r\n\r\ndata: {\"id\":2,\"result\":{\"a\":1}}\r\n\r\n";
        assert_eq!(answer_in("text/event-stream", events, 2), Ok(json!({"a": 1})));
        assert_eq!(answer_in("application/json", r#"{"id":2,"error":{"message":"no"}}"#, 2), Err("Cua Driver: no".into()));
        assert_eq!(answer_in("application/json", r#"{"id":1,"result":{}}"#, 2), Err("Cua Driver's answer didn't parse".into()));
        let tools = tools_in(&json!({"tools": [
            {"name": "click", "description": "Click something. Or more.\nThen", "inputSchema": {"properties": {"y": {}, "x": {}, "pid": {}, "session": {}}, "required": ["pid"]}},
            {"name": "list_windows", "annotations": {"readOnlyHint": true}},
            {"name": "create_space"},
        ]}));
        assert_eq!(summary(&tools), "- click(pid, x, y): Click something.\n- list_windows (read-only)(): ");
        assert!(detail(&tools[1]).ends_with("Arguments (JSON Schema):\n{}"));
    }
}
