use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State as Shared;
use axum::extract::ws::{Message as Frame, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::{Map, json};
use tokio::net::TcpListener;

use super::wire::{Fields, Message};
use super::*;
use crate::contract::types::{AnsweredBy, BringSignIns, NewAgentConfig, NewSignIn, PermissionAnswer, PermissionAnswerDecision, SignInChange, SignedIn};
use crate::mcp::Caller;
use crate::platform::row::Rows;
use crate::runs::run::{self, Kind};
use crate::tasks::repo as tasks;
use crate::testing::{Board, board_with, script};

/// A Docker CLI: what it was asked is in `calls`, and its containers are folders. DIR is where.
const DOCKER: &str = r#"#!/bin/sh
printf '%s\037' "$@" >> DIR/calls
printf '\036' >> DIR/calls
fail() { echo "$1" >&2; exit 1; }
[ -e "DIR/fail-$1" ] && fail "$(cat "DIR/fail-$1")"
[ -e DIR/down ] && fail "Cannot connect to the Docker daemon. Is the docker daemon running?"
for last; do :; done
there() { [ -d "DIR/c/$1" ] || fail "Error response from daemon: No such container: $1"; }
what=$1; shift
case $what in
version) echo 29.0.0 ;;
ps) for c in DIR/c/*; do
      [ -d "$c" ] || continue
      case $(cat "$c/status") in running) up='Up 1 second' ;; *) up='Exited (0) 1 second ago' ;; esac
      printf '%s\t%s\n' "${c##*/}" "$up"
    done ;;
inspect) printf '['; comma=''
    for name; do
      [ -d "DIR/c/$name" ] || continue
      printf '%s{"Name":"/%s","State":{"Status":"%s"},%s}' "$comma" "$name" "$(cat "DIR/c/$name/status")" "$(cat "DIR/c/$name/rest")"; comma=,
    done; echo ']' ;;
image) grep -qxF "$last" DIR/images || fail "Error: No such image: $last"; echo sha256:fake ;;
pull) echo "$last" >> DIR/images ;;
build) cat > DIR/dockerfile; echo "$3" >> DIR/images ;;
run) name=''; env=''; labels=''
    while [ $# -gt 1 ]; do
      case $1 in
      --name) name=$2; shift ;;
      --env) env="$env${env:+,}\"$2\""; shift ;;
      --label) labels="$labels${labels:+,}\"${2%%=*}\":\"${2#*=}\""; shift ;;
      esac; shift
    done
    mkdir -p "DIR/c/$name"; echo running > "DIR/c/$name/status"
    printf '"Config":{"Image":"%s","Env":[%s],"Labels":{%s}},"NetworkSettings":{"Ports":{"3211/tcp":[{"HostIp":"127.0.0.1","HostPort":"%s"}]}}' "$last" "$env" "$labels" "$(cat DIR/port)" > "DIR/c/$name/rest" ;;
start) there "$last"; echo running > "DIR/c/$last/status" ;;
stop) there "$last"; echo exited > "DIR/c/$last/status" ;;
rm) there "$last"; rm -r "DIR/c/$last" ;;
exec) [ "$1" = --interactive ] && shift
    name=$3; there "$name"; shift 3
    if [ "$1" = timeout ]; then
      echo "Linux space $last"
      case $last in *'exit 3') [ "${last%false; exit 3}" = "$last" ] || exit 3 ;; esac
    else mkdir -p "DIR/c/$name/files"; cat > "DIR/c/$name/files/$(basename "$last")"; fi ;;
*) fail "$what isn't faked" ;;
esac
"#;

/// A Space's spacesd, with a browser that has one page to sign in on.
#[derive(Default)]
struct Spacesd {
    sessions: Vec<String>,
    /// The tools that were called, with their arguments, their session and the token.
    calls: Vec<(String, Value, String, String)>,
    url: String,
    bundle: Vec<u8>,
    /// The sign-ins that were brought, and when they are to go.
    brought: Vec<(String, Vec<u8>, u64)>,
    wiped: Vec<String>,
}
type Fake = Arc<Mutex<Spacesd>>;

fn login_page() -> Value {
    let part = |at: &str, node: &str, label: Value| json!({"frame": "main", "ref": at, "node": node, "label": label});
    json!([
        part("p1:0", "label", Value::Null),
        part("p1:1", "input", "name=email id=email type=email".into()),
        part("p1:3", "input", "name=pw id=pw type=password".into()),
        part("p1:4", "button", "type=button".into()),
        part("p1:5", "button", "type=submit".into()),
    ])
}
impl Spacesd {
    fn use_tool(&mut self, tool: &str, args: &Value) -> Value {
        let ok = |more: Value| {
            let mut structure = json!({"status": "ok"});
            for (k, v) in more.as_object().unwrap() {
                structure[k] = v.clone();
            }
            json!({"content": [{"type": "text", "text": "ok"}], "structuredContent": structure})
        };
        let on_login = self.url.ends_with("/login");
        match tool {
            "browser_prepare" => ok(json!({"prepared_pid": 349})),
            "list_windows" => ok(json!({"windows": [{"pid": 226, "window_id": 7}, {"pid": 349, "window_id": 9}]})),
            "get_browser_state" if args["pid"].is_null() => ok(json!({"url": self.url, "refs": if on_login { login_page() } else { json!([]) }})),
            "get_browser_state" => ok(json!({"target_id": "bt-1", "tabs": [{"tab_id": "tab-1", "active": true}]})),
            "browser_navigate" => {
                self.url = args["url"].as_str().unwrap().to_owned();
                ok(json!({}))
            }
            "browser_type" if self.url.contains("refuses") => {
                let said = format!("could not type {}", args["text"].as_str().unwrap());
                json!({"content": [{"type": "text", "text": said}], "structuredContent": {"status": "refused"}, "isError": true})
            }
            "browser_click" if on_login => {
                let typed = self.calls.iter().rev().find(|c| c.0 == "browser_type").unwrap().1["text"].as_str().unwrap().to_owned();
                let url = reqwest::Url::parse(&self.url).unwrap();
                self.url = reqwest::Url::parse_with_params(&format!("{}/done", url.origin().ascii_serialization()), [("pw", typed)]).unwrap().into();
                ok(json!({}))
            }
            "get_desktop_state" => json!({
                "content": [{"type": "image", "data": "iVBOR", "mimeType": "image/png"}, {"type": "text", "text": "Desktop screenshot 1280x800"}],
                "structuredContent": {"screen_width": 1280},
            }),
            "click" | "browser_type" => json!({"content": [{"type": "text", "text": "clicked"}]}),
            _ => json!({"content": [{"type": "text", "text": format!("no tool {tool}")}], "isError": true}),
        }
    }
    fn teleport(&mut self, call: &str, body: &[u8]) -> Result<Message, (u32, String)> {
        let f = Fields::read(&body[5..]).unwrap();
        let text = |no| f.texts(no).pop().unwrap_or_default();
        match call {
            "GetManifest" => Ok(Message::default().uint(1, 1).uint(5, 1).bytes(7, "chrome")),
            "ImportSession" => {
                assert_eq!(f.uint(4), self.bundle.len() as u64);
                self.bundle.extend(f.bytes(5).unwrap_or_default());
                if f.uint(6) != 1 {
                    return Ok(Message::default().uint(1, self.bundle.len() as u64));
                }
                let bundle = std::mem::take(&mut self.bundle);
                assert_eq!(text(7), crate::platform::text::hash(&bundle));
                let until = f.bytes(8).map_or(0, |o| Fields::read(o).unwrap().uint(4));
                self.brought.push((text(1), bundle, until));
                Ok(Message::default().uint(1, 1).message(3, &Message::default().bytes(1, "cookies.json").bytes(2, "one it knew")))
            }
            _ => {
                let id = text(1);
                if self.wiped.contains(&id) || !self.brought.iter().any(|b| b.0 == id) {
                    return Err((5, format!("no import {id}")));
                }
                self.wiped.push(id);
                Ok(Message::default())
            }
        }
    }
}
async fn spacesd(Shared(fake): Shared<Fake>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let mut s = fake.lock().unwrap();
    let header = |name: &str| headers.get(name).map(|v| v.to_str().unwrap().to_owned());
    let token = header("authorization").and_then(|a| Some(a.strip_prefix("Bearer ")?.to_owned())).unwrap_or_default();
    match uri.path() {
        "/health" => StatusCode::NO_CONTENT.into_response(),
        "/cua.env.v1.SystemService/CreateViewerTicket" => Message::default().bytes(1, "v1/tick").framed().into_response(),
        "/mcp" => {
            let session = header("mcp-session-id");
            if session.as_ref().is_some_and(|s2| !s.sessions.contains(s2)) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let asked: Value = serde_json::from_slice(&body).unwrap();
            let answer = |result: Value| json!({"jsonrpc": "2.0", "id": asked["id"], "result": result}).to_string();
            match asked["method"].as_str().unwrap() {
                "initialize" => {
                    let new = format!("mcp-{}", s.calls.len() + s.sessions.len());
                    s.sessions.push(new.clone());
                    ([("mcp-session-id", new)], answer(json!({}))).into_response()
                }
                "tools/list" => {
                    let takes = json!({"properties": {"y": {}, "x": {}, "pid": {}}, "required": ["pid"]});
                    let tools = json!([
                        {"name": "get_desktop_state", "description": "A screenshot of the whole desktop. And its windows.", "annotations": {"readOnlyHint": true}},
                        {"name": "click", "description": "Click an element or a point.", "inputSchema": takes},
                        {"name": "create_space"},
                    ]);
                    answer(json!({"tools": tools})).into_response()
                }
                "tools/call" => {
                    let (tool, args) = (asked["params"]["name"].as_str().unwrap().to_owned(), asked["params"]["arguments"].clone());
                    s.calls.push((tool.clone(), args.clone(), session.unwrap(), token));
                    let done = s.use_tool(&tool, &args);
                    ([("content-type", "text/event-stream")], format!("event: message\ndata: {}\n\n", answer(done))).into_response()
                }
                _ => StatusCode::ACCEPTED.into_response(),
            }
        }
        path => {
            let Some(call) = path.strip_prefix("/cua.env.v1.TeleportService/") else {
                let own = [("content-security-policy", "sandbox allow-same-origin; script-src *"), ("set-cookie", "a=b")];
                let said = format!("{uri} {} {}", header("cookie").unwrap_or_default(), String::from_utf8_lossy(&body));
                return (own, said).into_response();
            };
            match s.teleport(call, &body) {
                Ok(m) => m.framed().into_response(),
                Err((status, why)) => ([("grpc-status", status.to_string()), ("grpc-message", why)], "").into_response(),
            }
        }
    }
}
async fn echo(upgrade: WebSocketUpgrade) -> Response {
    upgrade.protocols(["two"]).on_upgrade(async |mut socket| {
        while let Some(Ok(m)) = socket.recv().await {
            if let Frame::Text(t) = m {
                let _ = socket.send(Frame::Text(format!("heard {}", t.as_str()).into())).await;
            }
        }
    })
}

async fn listening(router: Router) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await });
    port
}

struct Host {
    board: Board,
    dir: String,
    spacesd: Fake,
    calls: std::sync::atomic::AtomicU32,
}
impl Host {
    async fn new() -> Self {
        let board = board_with(|c| {
            c.docker_bin = format!("{}/docker/docker", c.home);
            c.config_home = format!("{}/.config", c.home);
        })
        .await;
        let dir = format!("{}/docker", board.config.home);
        std::fs::create_dir_all(format!("{dir}/c")).unwrap();
        std::fs::write(format!("{dir}/images"), "").unwrap();
        script(&format!("{dir}/docker"), &DOCKER.replace("DIR", &dir));
        let spacesd = Fake::default();
        spacesd.lock().unwrap().url = "about:blank".into();
        let port = listening(Router::new().route("/viewer/ws", get(echo)).fallback(any(self::spacesd)).with_state(spacesd.clone())).await;
        std::fs::write(format!("{dir}/port"), port.to_string()).unwrap();
        for id in ["t", "u"] {
            board.thread(id);
            board.tx(|t| run::insert(t, &format!("r-{id}"), id, Kind::Prompt, 0, &time::now())).unwrap();
        }
        board.tx(|t| store::set(t, TOOLS_SETTING, Some("true"))).unwrap();
        Self { board, dir, spacesd, calls: Default::default() }
    }
    fn set(&self, file: &str, text: Option<&str>) {
        let path = format!("{}/{file}", self.dir);
        text.map_or_else(|| std::fs::remove_file(&path), |t| std::fs::write(&path, t)).unwrap();
    }
    /// What Docker was asked, of a kind.
    fn docker(&self, what: &str) -> Vec<Vec<String>> {
        let all = std::fs::read_to_string(format!("{}/calls", self.dir)).unwrap_or_default();
        let calls = all.split_terminator('\u{1e}').map(|c| c.split_terminator('\u{1f}').map(str::to_owned).collect::<Vec<_>>());
        calls.filter(|c| c[0] == what).collect()
    }
    fn file(&self, id: &str, name: &str) -> Option<String> {
        std::fs::read_to_string(format!("{}/c/{}/files/{name}", self.dir, container_of(id))).ok()
    }
    async fn made(&self, name: &str) -> Space {
        let made = create(&self.board, NewSpace { name: name.into(), ..NewSpace::default() }).await.unwrap();
        settled(&self.board, &made.id).await.unwrap()
    }
    fn caller(&self, thread: &str, call: &str) -> Caller {
        let (run, task) = self.board.read(|t| Ok((run::latest(t, thread)?, tasks::need(t, thread)?))).unwrap();
        let mode = task.permission_mode.unwrap_or_default();
        Caller { call: call.into(), own: Some((run.unwrap(), task)), mode, ..Caller::default() }
    }
    /// A tool's answer, and whether it is an error.
    async fn call(&self, thread: &str, tool: &str, args: Value) -> (String, bool) {
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let said = tools::run(&self.board, tool, &args, &self.caller(thread, &format!("call-{n}"))).await.unwrap();
        (crate::desktop::cua::texts(&said), said["isError"] == true)
    }
    async fn ok(&self, tool: &str, args: Value) -> String {
        let (said, failed) = self.call("t", tool, args).await;
        assert!(!failed, "{tool}: {said}");
        said
    }
    async fn refused(&self, thread: &str, tool: &str, args: Value, why: &str) {
        let (said, failed) = self.call(thread, tool, args).await;
        assert!(failed && said.contains(why), "{tool}: {said}");
    }
    /// The same of one that asks the user, with what they answer; and what they were asked.
    async fn asked(&self, tool: &str, args: Value, answer: impl FnOnce(&Value) -> PermissionAnswer) -> (String, bool, Value) {
        let mut said = std::pin::pin!(self.call("t", tool, args));
        let open = loop {
            tokio::select! {
                biased;
                done = &mut said => panic!("it didn't ask: {done:?}"),
                () = tokio::task::yield_now() => {}
            }
            if let Some(open) = crate::permissions::pending(&self.board, Some("t"), None).unwrap().pop() {
                break open;
            }
        };
        let input = serde_json::to_value(&open).unwrap()["input"].take();
        crate::permissions::answer(&self.board, &open.id, &answer(&input), AnsweredBy::User).await.unwrap();
        let (said, failed) = said.await;
        (said, failed, input)
    }
}
fn yes(_: &Value) -> PermissionAnswer {
    PermissionAnswer { decision: PermissionAnswerDecision::Allow, ..PermissionAnswer::default() }
}
fn no(_: &Value) -> PermissionAnswer {
    PermissionAnswer { decision: PermissionAnswerDecision::Deny, ..PermissionAnswer::default() }
}
fn id_in(said: &str) -> String {
    said.split_once('(').and_then(|(_, rest)| Some(rest.split_once(')')?.0.to_owned())).unwrap()
}

#[tokio::test]
async fn a_space_is_made_looked_at_and_deleted() {
    let h = Host::new().await;
    let b = &h.board;
    let config = format!("{}/work", b.config.home);
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(format!("{config}/.credentials.json"), r#"{"claudeAiOauth":{"accessToken":"at","refreshToken":"rt"}}"#).unwrap();
    let work = NewAgentConfig { name: "work".into(), config_dir: Some(config), ..NewAgentConfig::default() };
    let work = configs::create(b, &work).unwrap().id;

    let asked = NewSpace { name: " Tests ".into(), claude_config_id: Some(Some(work.clone())), ..NewSpace::default() };
    let made = create(b, asked.clone()).await.unwrap();
    assert_eq!((made.state, made.name.as_str()), (SpaceState::Preparing, "Tests"));
    assert_eq!(settled(b, &made.id).await.unwrap().state, SpaceState::Running);
    assert_eq!((h.docker("pull").len(), h.docker("build")[0][3].as_str()), (1, made.image.as_str()));
    let shown = status(b).await.unwrap();
    assert_eq!((shown.docker.version.as_deref(), shown.spaces[0].detail.as_deref()), (Some("29.0.0"), Some("Up 1 second")));
    assert_eq!(shown.spaces[0].claude_config_id, Some(work.clone()));
    let login = h.file(&made.id, ".credentials.json").unwrap();
    assert!(login.contains("\"accessToken\": \"at\"") && !login.contains("rt\""));
    assert!(h.file(&made.id, ".claude.json").unwrap().contains("hasCompletedOnboarding"));

    let two = h.made("Two").await;
    assert_eq!((h.docker("pull").len(), h.docker("build").len()), (1, 1));
    let seen = view(b, &two.id, true).await.unwrap();
    assert_eq!((seen.fragment.as_str(), seen.direct_port), ("#ticket=v1%2Ftick", None));
    let ticket = seen.relay_path.split('/').nth(4).unwrap();
    assert!(b.spaces.relayed(ticket).is_some() && b.spaces.relayed("nope").is_none());
    remove(b, &two.id).await.unwrap();
    assert!(b.spaces.relayed(ticket).is_none());
    assert_eq!(view(b, &two.id, true).await, Err(not_found("space", &two.id)));

    let named = |name: &str| NewSpace { name: name.into(), ..NewSpace::default() };
    assert_eq!(create(b, named(" ")).await, Err(invalid("name", "a Space needs a name")));
    let wrong = NewSpace { codex_config_id: Some(Some(work)), ..named("x") };
    assert_eq!(create(b, wrong).await, Err(invalid("codex_config_id", "work is a Claude Code config")));
    let gone = NewSpace { claude_config_id: Some(Some("gone".into())), ..named("x") };
    assert_eq!(create(b, gone).await, Err(not_found("agent config", "gone")));

    h.set("fail-run", Some("no space left on device"));
    let doomed = h.made("Doomed").await;
    assert_eq!((doomed.state, doomed.detail.as_deref()), (SpaceState::Failed, Some("docker run: no space left on device")));
    remove(b, &doomed.id).await.unwrap();
    assert!(status(b).await.unwrap().spaces.iter().all(|s| s.id == made.id));
}

#[tokio::test]
async fn a_viewer_goes_through_the_board() {
    let h = Host::new().await;
    let space = h.made("Seen").await;
    let port = listening(crate::http::router(App::clone(&h.board))).await;
    let path = view(&h.board, &space.id, false).await.unwrap().relay_path;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let page = http.post(format!("http://127.0.0.1:{port}{path}a%20b?c=1")).header("cookie", "ia.token=x").body("hello").send().await.unwrap();
    assert!(!page.headers().contains_key("set-cookie"));
    let policy = page.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(policy.starts_with("script-src *, frame-ancestors 'self'; sandbox ") && !policy.contains("allow-same-origin"), "{policy}");
    assert_eq!(page.text().await.unwrap(), "/viewer/a%20b?c=1  hello");
    let gone = http.get(format!("http://127.0.0.1:{port}/api/spaces/v/nope/viewer/")).send().await.unwrap();
    assert_eq!(gone.status().as_u16(), 403);

    let offered = ["one".to_owned(), "two".to_owned()];
    let (mut socket, chosen) = crate::platform::ws::dial(&format!("ws://127.0.0.1:{port}{path}ws"), &offered, &[], secs(10)).await.unwrap();
    assert_eq!(chosen.as_deref(), Some("two"));
    socket.send("hi".into()).await.unwrap();
    assert_eq!(socket.next().await.unwrap().unwrap().to_text().unwrap(), "heard hi");
}

#[tokio::test]
async fn agents_use_a_space() {
    let h = Host::new().await;
    h.set("fail-pull", Some("Error response from daemon: TLS handshake timeout"));
    let (said, failed) = h.call("t", "create_space", json!({"name": "Lab"})).await;
    assert!(failed && said.contains("is failed: docker pull: Error response from daemon"), "{said}");
    h.set("fail-pull", None);
    let said = h.ok("create_space", json!({"name": "Lab"})).await;
    assert!(said.starts_with("Made the Space Lab"), "{said}");
    let id = id_in(&said);
    let listed: Vec<Space> = list(&h.board).await;
    assert_eq!(listed.iter().map(|s| &s.id).collect::<Vec<_>>(), [&id]);
    assert!(h.ok("create_space", json!({"name": "Lab"})).await.contains(&format!("Using the Space Lab ({id})")));

    let ran = h.ok("space_bash", json!({"space": "lab", "command": "uname -a", "timeout": 30})).await;
    assert_eq!(ran, "exit code 0\n\nstdout:\nLinux space uname -a\n");
    let ran = h.docker("exec").into_iter().find(|c| c.contains(&"timeout".to_owned())).unwrap();
    assert_eq!(ran[..7], ["exec", "--user", "cua", &container_of(&id), "timeout", "--kill-after=5", "30"]);
    h.refused("t", "space_bash", json!({"space": id, "command": "false; exit 3"}), "exit code 3").await;

    let all = h.ok("space_list_tools", json!({"space": id})).await;
    assert!(all.contains("- get_desktop_state (read-only)(): A screenshot of the whole desktop.\n- click(pid, x, y): Click an element or a point."), "{all}");
    assert!(!all.contains("create_space") && h.ok("space_list_tools", json!({"space": id, "tool": "click"})).await.contains("\"required\": ["));
    assert!(h.ok("space_call_tool", json!({"space": id, "tool": "get_desktop_state"})).await.contains("\"screen_width\":1280"));
    let click = json!({"space": id, "tool": "click", "args": {"pid": 226, "x": 10, "y": 20}});
    assert_eq!(h.ok("space_call_tool", click.clone()).await, "clicked");
    let token = h.docker("run").pop().unwrap().iter().find_map(|a| Some(a.strip_prefix("CUA_ENV_TOKEN=")?.to_owned())).unwrap();
    let calls = h.spacesd.lock().unwrap().calls.clone();
    assert_eq!((&calls[1].1, &calls[1].3, &calls[1].2), (&click["args"], &token, &calls[0].2));
    h.call("u", "space_call_tool", click.clone()).await;
    assert_ne!(h.spacesd.lock().unwrap().calls[2].2, calls[0].2);
    // One that restarted knows none of its sessions.
    h.spacesd.lock().unwrap().sessions.clear();
    h.ok("space_call_tool", click).await;
    h.refused("t", "space_call_tool", json!({"space": id, "tool": "create_space"}), "use the spaces server's own").await;

    let link = h.ok("space_view", json!({"space": id})).await;
    assert!(link.starts_with("http://127.0.0.1:") && link.contains("/viewer/#ticket="), "{link}");
    assert!(h.ok("stop_space", json!({"space": id})).await.contains("is stopped"));
    h.refused("t", "space_bash", json!({"space": id, "command": "true"}), "isn't running").await;
    assert!(h.ok("start_space", json!({"space": id})).await.contains("Started the Space Lab"));
    h.refused("t", "space_bash", json!({"space": "nope", "command": "true"}), "There's no Space nope").await;
    let second = id_in(&h.ok("create_space", json!({"name": "Lab", "reuse": false})).await);
    let made = h.docker("run").len();
    h.refused("t", "create_space", json!({"name": "Lab"}), "2 Spaces are named Lab").await;
    assert!(h.docker("run").len() == made && second != id);

    assert!(are_available(&h.board).await);
    h.set("down", Some(""));
    assert!(!are_available(&h.board).await);
    set_agent_tools(&h.board, false).await.unwrap();
    h.refused("t", "list_spaces", json!({}), "turned off").await;
}

#[tokio::test]
async fn who_may_do_what_to_a_space() {
    let h = Host::new().await;
    let set = |sql: &str| h.board.tx(|t| t.run(sql, [])).unwrap();
    set("UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = 't'");
    let id = id_in(&h.ok("create_space", json!({"name": "Shared"})).await);
    for (as_who, why) in [("kind = 'review'", "reviewers"), ("kind = 'task', permission_mode = 'plan'", "plan mode")] {
        set(&format!("UPDATE tasks SET {as_who} WHERE id = 'u'"));
        assert!(!h.call("u", "list_spaces", json!({})).await.1);
        assert!(!h.call("u", "space_call_tool", json!({"space": id, "tool": "get_desktop_state"})).await.1);
        h.refused("u", "space_bash", json!({"space": id, "command": "true"}), why).await;
        h.refused("u", "space_call_tool", json!({"space": id, "tool": "click", "args": {"pid": 1}}), why).await;
        h.refused("u", "create_space", json!({"name": "Mine"}), why).await;
        h.refused("u", "space_sign_in", json!({"space": id, "url": "http://a.test"}), why).await;
    }
    assert!(h.spacesd.lock().unwrap().calls.iter().all(|c| c.0 != "click"));

    let (said, failed, _) = h.asked("delete_space", json!({"space": "Shared"}), no).await;
    assert!(failed && said.contains("wasn't deleted") && h.docker("rm").is_empty(), "{said}");
    let (said, failed, asked) = h.asked("delete_space", json!({"space": "Shared"}), yes).await;
    assert!(!failed && said == format!("Deleted the Space Shared ({id})."), "{said}");
    assert_eq!(asked, json!({"space": id, "name": "Shared"}));
    assert_eq!(h.docker("rm"), [["rm", "--force", "--volumes", &container_of(&id)]]);
}

const SECRET: &str = "s3cret Pa55&!'(~)";
fn saved(h: &Host, url: &str) -> crate::contract::types::SignIn {
    let new =
        NewSignIn { profile_id: "p".into(), url: url.into(), username: " ada@example.test ".into(), password: SECRET.into(), label: Some(Some("Ada".into())) };
    sign_ins::create(&h.board, &new).unwrap()
}

#[tokio::test]
async fn a_saved_sign_in_is_typed_without_the_agent_seeing_it() {
    let h = Host::new().await;
    let id = h.made("Web").await.id;
    let url = "http://site.test:8000/login";
    let args = json!({"space": "Web", "url": url});
    h.refused("t", "space_sign_in", args.clone(), "no sign-in saved for http://site.test:8000").await;
    let one = saved(&h, url);
    assert_eq!((one.origin.as_str(), one.username.as_str()), ("http://site.test:8000", "ada@example.test"));

    let (said, failed, _) = h.asked("space_sign_in", args.clone(), no).await;
    assert!(failed && said.contains("Not signed in") && h.spacesd.lock().unwrap().calls.is_empty(), "{said}");
    let (said, failed, asked) = h.asked("space_sign_in", args, yes).await;
    assert!(!failed, "{said}");
    assert_eq!(asked, json!({"space": "Web", "site": "http://site.test:8000", "username": "a***@example.test", "sign_in": "Ada"}));
    for part in
        ["Signed in to http://site.test:8000 as a***@example.test in Web", "\"page_url\": \"http://site.test:8000/done\"", "\"password_in_address\": true"]
    {
        assert!(said.contains(part), "{said}");
    }
    assert!(!said.contains("s3cret") && !said.contains("pw="));
    let calls = h.spacesd.lock().unwrap().calls.clone();
    let typed: Vec<_> = calls.iter().filter(|c| c.0 == "browser_type").map(|c| (c.1["ref"].clone(), c.1["text"].clone(), c.1["replace"].clone())).collect();
    assert_eq!(typed, [(json!("p1:1"), json!("ada@example.test"), json!(false)), (json!("p1:3"), json!(SECRET), json!(true))]);
    assert_eq!((&calls[0].1["profile"], &calls.last().unwrap().1["url"]), (&json!({"mode": "isolated_new"}), &json!("http://site.test:8000/done")));
    let asked: Vec<String> = h.board.read(|t| t.list("SELECT input FROM permission_requests", [])).unwrap();
    assert!(asked.len() == 2 && asked.iter().all(|a| !a.contains("s3cret")));

    // From the board, at the page it was saved for.
    let done: SignedIn = sign_ins::sign_in(&h.board, &id, "board", &one.id, None, fill::Tab::default()).await.unwrap();
    assert!(done.submitted && h.board.read(|t| sign_ins::list(t, Some("p"))).unwrap()[0].last_used_at.is_some());
    let elsewhere = sign_ins::sign_in(&h.board, &id, "board", &one.id, Some("http://evil.test/login"), fill::Tab::default()).await;
    assert!(matches!(elsewhere, Err(Error::Invalid { field, .. }) if field == "url"));

    // Only half a tab, one on another site (which is waited for), and a driver that says what it was to type.
    let tab = |target: &str, tab: Option<&str>| fill::Tab { session: Some("mine".into()), target: Some(target.into()), tab: tab.map(str::to_owned) };
    let half = sign_ins::sign_in(&h.board, &id, "k", &one.id, None, tab("bt-9", None)).await;
    assert!(matches!(half, Err(Error::Invalid { field, .. }) if field == "tab_id"));
    h.spacesd.lock().unwrap().url = "http://site.test:8000.evil.test/login".into();
    let before = h.spacesd.lock().unwrap().calls.len();
    let strange = sign_ins::sign_in(&h.board, &id, "k", &one.id, None, tab("bt-9", Some("tab-9"))).await;
    assert!(matches!(strange, Err(Error::Invalid { field, .. }) if field == "page"));
    assert!(h.spacesd.lock().unwrap().calls[before..].iter().all(|c| c.0 == "get_browser_state"));
    let refuses = saved(&h, "http://refuses.test/login");
    let refused = sign_ins::sign_in(&h.board, &id, "k", &refuses.id, None, fill::Tab::default()).await.unwrap_err().text();
    assert!(refused.contains("could not type") && !refused.contains("s3cret"), "{refused}");
}

#[tokio::test]
async fn sign_ins_are_kept() {
    let h = Host::new().await;
    let one = saved(&h, "HTTP://Site.test/login?a=1");
    assert_eq!((one.origin.as_str(), one.login_url.as_str(), one.label.as_deref()), ("http://site.test", "http://site.test/login?a=1", Some("Ada")));
    let change = SignInChange { id: one.id.clone(), url: Some("https://b.test/in".into()), label: Some(None), ..SignInChange::default() };
    let changed = sign_ins::update(&h.board, &change).unwrap();
    assert_eq!((changed.origin.as_str(), changed.username.as_str(), changed.label), ("https://b.test", "ada@example.test", None));
    let secret: Option<String> = h.board.read(|t| t.one("SELECT password FROM sign_ins", [])).unwrap();
    assert_eq!(secret.as_deref(), Some(SECRET));
    let blank = SignInChange { id: one.id.clone(), username: Some(" ".into()), ..SignInChange::default() };
    assert_eq!(sign_ins::update(&h.board, &blank), Err(invalid("username", "Give the username.")));
    let nobody = NewSignIn { profile_id: "gone".into(), url: "https://a.test".into(), username: "a".into(), password: "b".into(), label: None };
    assert_eq!(sign_ins::create(&h.board, &nobody), Err(not_found("profile", "gone")));
    sign_ins::remove(&h.board, &one.id).unwrap();
    assert_eq!(sign_ins::remove(&h.board, &one.id), Err(not_found("sign-in", &one.id)));
}

// Teleport.

fn cookies_in(h: &Host) -> Vec<Value> {
    let brought = &h.spacesd.lock().unwrap().brought;
    let bundle = &brought.last().unwrap().1;
    serde_json::from_slice(&teleport::bundle::tests::file(bundle, "cookies.json").unwrap()).unwrap()
}
fn value_of(cookies: &[Value], name: &str) -> String {
    let value = cookies.iter().find(|c| c["name"] == name).unwrap()["value"].as_str().unwrap();
    String::from_utf8(STANDARD.decode(value).unwrap()).unwrap()
}

#[tokio::test]
async fn firefoxs_cookies_are_brought() {
    let h = Host::new().await;
    let root = format!("{}/mozilla/firefox", h.board.config.config_home);
    std::fs::create_dir_all(format!("{root}/abcd.default")).unwrap();
    std::fs::write(format!("{root}/profiles.ini"), "[Profile0]\nName=default-release\nPath=abcd.default\n").unwrap();
    let db = Connection::open(format!("{root}/abcd.default/cookies.sqlite")).unwrap();
    db.execute_batch(
        "PRAGMA user_version = 17;
         CREATE TABLE moz_cookies (originAttributes TEXT, name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER);
         INSERT INTO moz_cookies VALUES
           ('', 'sid', 'ex-secret', '.example.com', '/', 1795219200000, 1, 1, 256),
           ('', 'session', 'dev-secret', 'localhost', '/', 0, 0, 1, 1),
           ('^partitionKey=%28https%2Cother.example%29', 'sid', 'third-party', '.example.com', '/', 1795219200000, 1, 1, 0),
           ('^userContextId=2', 'sid', 'work-account', '.example.com', '/', 1795219200000, 1, 1, 0),
           ('', 'aws-sid', 'aws-secret', 'sts.amazonaws.com', '/', 1795219200000, 1, 1, 0),
           ('', 'bucket', 'bucket-secret', 'mybucket.s3.amazonaws.com', '/', 1795219200000, 1, 1, 0);",
    )
    .unwrap();
    let sources = teleport::sources(&h.board).await.unwrap();
    assert_eq!(
        json!(sources),
        json!([{"key": "firefox", "kind": "firefox", "label": "Firefox", "profiles": [{"id": "abcd.default", "label": "default-release"}]}])
    );
    let listed = teleport::sites(&h.board, "firefox", "abcd.default").await.unwrap().sites;
    let listed: BTreeMap<_, _> = listed.into_iter().map(|s| (s.site, (s.cookie_count, s.signed_in))).collect();
    let expected = [("amazonaws.com", (1, true)), ("example.com", (1, true)), ("localhost", (1, true)), ("mybucket.s3.amazonaws.com", (1, false))];
    assert_eq!(listed, expected.map(|(s, n)| (s.to_owned(), n)).into());
    assert_eq!(teleport::sites(&h.board, "firefox", "../x").await, Err(not_found("browser profile", "firefox/../x")));

    let id = h.made("Fox").await.id;
    let bring = |sites: &[&str]| BringSignIns {
        id: id.clone(),
        browser: "firefox".into(),
        profile: "abcd.default".into(),
        sites: sites.iter().map(|s| (*s).to_owned()).collect(),
        wipe_after: Some(crate::contract::types::WipeAfter::Hour),
    };
    let wide = teleport::bring(&h.board, bring(&["com"])).await;
    assert_eq!(wide, Err(invalid("sites", "not sites of this profile: com")));
    let r = teleport::bring(&h.board, bring(&["example.com", ".LOCALHOST", "amazonaws.com"])).await.unwrap();
    assert_eq!(
        (r.import.app.as_str(), r.import.label.as_str(), r.skipped),
        ("firefox", "example.com, localhost, amazonaws.com", vec!["one it knew".to_owned()])
    );
    let until = h.spacesd.lock().unwrap().brought[0].2;
    assert_eq!(r.import.expires_at, Some(time::iso(i64::try_from(until).unwrap())));
    let cookies = cookies_in(&h);
    let field = |name: &str, field: &str| cookies.iter().find(|c| c["name"] == name).unwrap()[field].clone();
    assert_eq!((field("sid", "expires_utc"), field("session", "expires_utc")), (json!((1_795_219_200_i64 + 11_644_473_600) * 1_000_000), json!(0)));
    assert_eq!((field("sid", "samesite"), field("session", "samesite")), (json!(-1), json!(1)));
    assert_eq!((cookies.len(), value_of(&cookies, "sid").as_str()), (3, "ex-secret"));
}

#[tokio::test]
async fn an_agent_asks_for_sign_ins() {
    let h = Host::new().await;
    let root = format!("{}/google-chrome", h.board.config.config_home);
    std::fs::create_dir_all(format!("{root}/Default")).unwrap();
    std::fs::write(format!("{root}/Local State"), r#"{"profile":{"info_cache":{"Default":{"name":"Me"}}}}"#).unwrap();
    let db = Connection::open(format!("{root}/Default/Cookies")).unwrap();
    db.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT); INSERT INTO meta VALUES ('version', '24');
         CREATE TABLE cookies (host_key TEXT, top_frame_site_key TEXT, name TEXT, value TEXT, encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER, samesite INTEGER);",
    )
    .unwrap();
    let all = [
        (".github.com", "", "user_session", "gh-secret"),
        (".github.com", "https://other.example", "user_session", "gh-partitioned"),
        ("accounts.google.com", "", "SID", "g-secret"),
        (".other.com", "", "pref", "o-value"),
    ];
    for (host, within, name, value) in all {
        let sealed = teleport::cookies::sealed(Some(host), value);
        db.execute("INSERT INTO cookies VALUES (?, ?, ?, '', ?, '/', 13453171036399180, 1, 1, 1)", rusqlite::params![host, within, name, sealed]).unwrap();
    }
    db.execute("INSERT INTO cookies VALUES ('github.com', '', 'bound', '', x'76323000', '/', 0, 1, 1, 1)", []).unwrap();
    h.board.tx(|t| t.run("UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = 't'", [])).unwrap();
    let id = h.made("Signed").await.id;

    h.refused("t", "space_request_sign_ins", json!({"space": id, "sites": ["com", "api.github.com"]}), "(not: com, api.github.com)").await;
    let args = json!({"space": "Signed", "sites": ["github.com", "google.com", "com", "nothere.com"]});
    let (said, failed, asked) = h
        .asked("space_request_sign_ins", args.clone(), |_| {
            // A mode that allows everything doesn't answer this.
            crate::permissions::apply_mode(&h.board, "t").unwrap();
            no(&Value::Null)
        })
        .await;
    assert!(failed && said.contains("No sign-ins were brought") && h.spacesd.lock().unwrap().brought.is_empty(), "{said}");
    assert_eq!((&asked["sites"], &asked["not_found"], &asked["profile_label"]), (&json!(["github.com"]), &json!(["nothere.com"]), &json!("Me")));
    let offered: Vec<_> = asked["offered"].as_array().unwrap().iter().map(|o| (o["site"].as_str().unwrap(), o["identity_provider"] == true)).collect();
    assert_eq!(offered, [("github.com", false), ("google.com", true)]);

    let (said, failed, _) = h
        .asked("space_request_sign_ins", args, |asked| {
            let mut input: Map<String, Value> = serde_json::from_value(asked.clone()).unwrap();
            input.insert("sites".into(), json!(["github.com", "google.com", "other.com"]));
            PermissionAnswer { input: Some(input), ..yes(asked) }
        })
        .await;
    assert!(!failed && said.contains("Brought sign-ins for github.com, google.com into Signed from Google Chrome (Me)."), "{said}");
    assert!(said.contains("Not brought: nothere.com.") && said.contains("Skipped: 1 cookie app-bound (v20)"), "{said}");
    let cookies = cookies_in(&h);
    assert_eq!((cookies.len(), value_of(&cookies, "user_session"), value_of(&cookies, "SID")), (2, "gh-secret".into(), "g-secret".into()));
    assert!(h.docker("exec").iter().any(|c| c.last().unwrap().contains("pkill -TERM -x")));

    let imports = || h.board.read(|t| teleport::imports(t, &id)).unwrap();
    let made = imports().pop().unwrap().import_id;
    teleport::remove(&h.board, &made).await.unwrap();
    assert_eq!((&h.spacesd.lock().unwrap().wiped, imports().len()), (&vec![made], 0));
}
