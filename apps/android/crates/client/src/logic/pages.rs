//! Ported from apps/mobile/src/logic/pages.ts: where a link leads, and a plugin's page in its frame.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Number, Value, json};

/// A plugin's page: `/<plugin>/<path>?<search>` on the board.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PageRef {
    pub plugin: String,
    pub path: String,
    pub search: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocRef {
    pub page: PageRef,
    pub slug: String,
    pub version: Option<u64>,
}

/// What a page's script finds in `huntaway.context`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FrameContext {
    pub host: String,
    pub plugin: String,
    /// Always `page`: a phone gives plugins no other place.
    pub slot: &'static str,
    pub path: String,
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Page(PageRef),
    Task(String),
    /// A path of the board's that only its web app has.
    Web(String),
    External(String),
}

/// What a page asks of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameMessage {
    Call { id: Number, method: String, payload: Value, host: Option<String> },
    Hosts { id: Number },
    Navigate(String),
    OpenTask(String),
    Scroll(f64),
    Open(String),
}

pub const FRAME_ORIGIN: &str = "http://board.invalid";
/// `FRAME_CSP` in packages/shared/src/misc.ts.
const FRAME_CSP: &str = "default-src 'none'; \
script-src 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' data: blob: https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com; \
style-src 'unsafe-inline' data: https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com https://fonts.googleapis.com; \
font-src data: https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com https://fonts.gstatic.com; \
img-src data: blob:; media-src data: blob:; connect-src data: blob:; worker-src data: blob:; frame-src 'none'; form-action 'none'; base-uri 'none'; \
require-trusted-types-for 'script'";
// The same scripts, byte for byte, as apps/mobile's, whose tests run them. Parts of a page and no files of JavaScript.
const GUARD: &str = include_str!("frame/guard.js.txt");
const BRIDGE: &str = include_str!("frame/bridge.js.txt");

const BOARD_PAGES: [&str; 12] = ["profile", "assistant", "settings", "analytics", "guide", "hosts", "t", "g", "p", "api", "plugins", "assets"];
const OWN_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

fn is_plugin_id(s: &str) -> bool {
    s.len() <= 32 && s.starts_with(|c: char| c.is_ascii_lowercase()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// `decodeURIComponent`, giving back what it can't decode as it was.
fn decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'%' {
            out.push(*first);
            continue;
        }
        let byte = tail.get(..2).filter(|h| h.iter().all(u8::is_ascii_hexdigit));
        let Some(byte) = byte.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) else {
            return s.to_owned();
        };
        out.push(byte);
        rest = &tail[2..];
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|s| !s.is_empty())
}

pub fn page_path(path: &str) -> String {
    segments(path).map(decode).collect::<Vec<_>>().join("/")
}

pub fn page_href(p: &PageRef) -> String {
    let query = if p.search.is_empty() { String::new() } else { format!("?{}", p.search) };
    format!("/{}/{}{query}", p.plugin, p.path)
}

pub fn frame_base(p: &PageRef) -> String {
    format!("{FRAME_ORIGIN}{}", page_href(p))
}

fn after_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    url.get(..scheme.len()).filter(|s| s.eq_ignore_ascii_case(scheme)).map(|_| &url[scheme.len()..])
}

pub fn openable(url: &str) -> bool {
    ["http:", "https:", "mailto:"].iter().any(|s| after_scheme(url, s).is_some())
}

fn is_mailto(url: &str) -> bool {
    after_scheme(url, "mailto:").is_some_and(|to| !to.is_empty() && !to.contains(char::is_whitespace))
}

pub fn target_of_path(pathname: &str, search: &str) -> Target {
    let mut parts = segments(pathname);
    let first = parts.next().unwrap_or_default();
    if first == "t"
        && let Some(id) = parts.next()
    {
        return Target::Task(id.to_owned());
    }
    if !BOARD_PAGES.contains(&first) && is_plugin_id(first) {
        let path = pathname.trim_start_matches('/')[first.len()..].trim_start_matches('/');
        return Target::Page(PageRef { plugin: first.to_owned(), path: path.to_owned(), search: search.to_owned() });
    }
    Target::Web(if search.is_empty() { pathname.to_owned() } else { format!("{pathname}?{search}") })
}

/// `path?search#hash` apart, without the hash.
fn split_path(s: &str) -> (&str, &str) {
    let s = s.split('#').next().unwrap_or_default();
    s.split_once('?').unwrap_or((s, ""))
}

struct WebParts {
    origin: String,
    host: String,
    path: String,
    search: String,
}

fn web_parts(url: &str) -> Option<WebParts> {
    let url = url.trim();
    let (scheme, rest) = after_scheme(url, "http://").map(|r| ("http", r)).or_else(|| after_scheme(url, "https://").map(|r| ("https", r)))?;
    if rest.contains(char::is_whitespace) {
        return None;
    }
    let (authority, rest) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let authority = authority.to_lowercase();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host.to_owned(),
        _ => authority.clone(),
    };
    let (path, search) = split_path(rest);
    Some(WebParts { origin: format!("{scheme}://{authority}"), host, path: path.to_owned(), search: search.to_owned() })
}

fn path_parts(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.trim();
    (!path.starts_with("//") && trimmed.starts_with('/') && !trimmed.contains(char::is_whitespace)).then(|| split_path(trimmed))
}

pub fn query_of(search: &str) -> BTreeMap<String, String> {
    let read = |s: &str| decode(&s.replace('+', " "));
    search
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').map_or_else(|| (read(pair), String::new()), |(k, v)| (read(k), read(v))))
        .collect()
}

pub fn target_of_board_path(path: &str) -> Option<Target> {
    path_parts(path).map(|(path, search)| target_of_path(path, search))
}

/// Where a link a page asked for leads, its relative ones already resolved against [`frame_base`].
pub fn frame_link(url: &str) -> Option<Target> {
    let given = url.trim();
    match web_parts(given) {
        Some(u) if u.origin == FRAME_ORIGIN => Some(target_of_path(if u.path.is_empty() { "/" } else { &u.path }, &u.search)),
        Some(_) => Some(Target::External(given.to_owned())),
        None => is_mailto(given).then(|| Target::External(given.to_owned())),
    }
}

fn doc_in(pathname: &str, search: &str) -> Option<DocRef> {
    pathname.match_indices('/').filter(|(i, _)| pathname[*i..].starts_with("/docs/")).find_map(|(i, _)| {
        let path = &pathname[i + 6..];
        let parts: Vec<&str> = segments(path).collect();
        let [_profile, "d", slug, rest @ ..] = parts.as_slice() else { return None };
        let version = match rest {
            ["-", "v", n, ..] if n.len() <= 15 && n.bytes().all(|b| b.is_ascii_digit()) => n.parse().ok(),
            _ => None,
        };
        let page = PageRef { plugin: "docs".into(), path: path.to_owned(), search: search.to_owned() };
        Some(DocRef { page, slug: decode(slug), version })
    })
}

/// The document a `publish_document` call's answer tells of.
pub fn published_doc(content: &str) -> Option<DocRef> {
    let out: Value = serde_json::from_str(content).ok()?;
    let url = out["version_url"].as_str().or_else(|| out["url"].as_str())?;
    let path = web_parts(url).map(|u| u.path).or_else(|| path_parts(url).map(|(path, _)| path.to_owned()))?;
    let doc = doc_in(&path, "")?;
    Some(DocRef { version: doc.version.or_else(|| out["version"].as_u64()), ..doc })
}

/// Where a link in a message leads. The board's own address may be written as the agent sees it, on its own computer.
pub fn message_link(link: &str, board_url: &str) -> Option<Target> {
    let given = link.trim();
    if let Some((path, search)) = path_parts(given) {
        return Some(target_of_path(path, search));
    }
    let Some(u) = web_parts(given) else {
        return is_mailto(given).then(|| Target::External(given.to_owned()));
    };
    let ours = u.origin == board_url.to_lowercase();
    if ours || OWN_HOSTS.contains(&u.host.as_str()) {
        if let Some(doc) = doc_in(&u.path, &u.search) {
            return Some(Target::Page(doc.page));
        }
        if ours {
            return Some(target_of_path(if u.path.is_empty() { "/" } else { &u.path }, &u.search));
        }
    }
    Some(Target::External(given.to_owned()))
}

/// JSON that can stand in a `<script>`.
fn arg(v: &impl Serialize) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into()).replace('<', "\\u003c")
}

pub struct FrameOptions<'a> {
    /// The board's colours and fonts, as CSS custom properties.
    pub vars: &'a str,
    pub context: &'a FrameContext,
    pub base: &'a str,
    /// How far down to open it.
    pub y: f64,
}

/// The whole document a plugin's HTML is shown in: its policy, the bridge, then the page.
pub fn frame_document(html: &str, o: &FrameOptions<'_>) -> String {
    let (context, base, vars) = (arg(o.context), arg(&o.base), o.vars);
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{FRAME_CSP}\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <script>({GUARD})();({BRIDGE})({context},{base},false,{})</script>\
         <style>:root{{{vars}}}html,body{{margin:0}}html{{-webkit-text-size-adjust:100%;background:var(--color-bg)}}</style>\n\
         {html}\n<script>window.__huntawayLinks&&window.__huntawayLinks()</script>",
        o.y.max(0.0).round()
    )
}

/// Reads what a page sent: anything it could not have meant is `None`.
pub fn frame_message(data: &Value) -> Option<FrameMessage> {
    if let Some(url) = data["iaOpen"].as_str() {
        return Some(FrameMessage::Open(url.to_owned()));
    }
    let m = &data["iaPlugin"];
    let id = || if let Value::Number(id) = &m["id"] { Some(id.clone()) } else { None };
    let text = |key: &str| m[key].as_str().map(str::to_owned);
    match m["kind"].as_str()? {
        "call" => Some(FrameMessage::Call { id: id()?, method: text("method")?, payload: m["payload"].clone(), host: text("host") }),
        "hosts" => Some(FrameMessage::Hosts { id: id()? }),
        "navigate" => text("path").filter(|p| p.starts_with('/') && !p.starts_with("//")).map(FrameMessage::Navigate),
        "openTask" => text("id").map(FrameMessage::OpenTask),
        "scroll" => m["y"].as_f64().map(|y| FrameMessage::Scroll(y.max(0.0))),
        _ => None,
    }
}

/// The answer to a page's call.
pub fn frame_reply(id: &Number, answer: Result<Value, String>) -> Value {
    match answer {
        Ok(value) => json!({ "iaPluginReply": { "id": id, "ok": true, "value": value } }),
        Err(error) => json!({ "iaPluginReply": { "id": id, "ok": false, "error": error } }),
    }
}

pub fn frame_event(event: &Value, host: &str) -> Value {
    json!({ "iaPluginEvent": event, "host": host })
}

pub fn frame_hosts(peers: &Value) -> Value {
    json!({ "iaPluginHosts": peers })
}

/// The script that hands `reply` to the page's bridge.
pub fn deliver_script(reply: &Value) -> String {
    format!("window.__huntawayDeliver&&window.__huntawayDeliver({});true;", arg(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> PageRef {
        PageRef { plugin: "docs".into(), path: "p1/d/plan/".into(), search: String::new() }
    }
    fn page(path: &str, search: &str) -> Target {
        Target::Page(PageRef { plugin: "docs".into(), path: path.into(), search: search.into() })
    }
    fn external(url: &str) -> Option<Target> {
        Some(Target::External(url.into()))
    }

    #[test]
    fn routes_paths_board_paths_queries_and_page_helpers() {
        assert_eq!(target_of_path("/docs/p1/d/plan/", ""), page("p1/d/plan/", ""));
        assert_eq!(target_of_path("/docs/p1/d/plan/-/v/2/intro", "details=1"), page("p1/d/plan/-/v/2/intro", "details=1"));
        assert_eq!(target_of_path("/notes", ""), Target::Page(PageRef { plugin: "notes".into(), ..PageRef::default() }));
        assert_eq!(target_of_path("/t/abc", ""), Target::Task("abc".into()));
        assert_eq!(target_of_path("/settings/network", ""), Target::Web("/settings/network".into()));
        assert_eq!(target_of_path("/p/x/settings", "tab=git"), Target::Web("/p/x/settings?tab=git".into()));
        assert_eq!(target_of_path("/", ""), Target::Web("/".into()));
        assert_eq!(target_of_board_path("/docs/p1/d/plan/?details=1#top"), Some(page("p1/d/plan/", "details=1")));
        assert_eq!(target_of_board_path("/t/abc"), Some(Target::Task("abc".into())));
        assert_eq!([target_of_board_path("//example.com/docs/p1"), target_of_board_path("https://example.com/")], [None, None]);
        assert!(query_of("").is_empty());
        let query = query_of("details=1&q=a+b%20c&flag");
        assert_eq!(json!(query), json!({ "details": "1", "q": "a b c", "flag": "" }));
        assert_eq!(page_path("p1/d/my%20plan/"), "p1/d/my plan");
        assert_eq!(page_path("p1/100%/%ff"), "p1/100%/%ff");
        assert_eq!(page_href(&PageRef { search: "details=1".into(), ..doc() }), "/docs/p1/d/plan/?details=1");
        assert_eq!(frame_base(&doc()), "http://board.invalid/docs/p1/d/plan/");
    }

    #[test]
    fn classifies_frame_links() {
        assert_eq!(frame_link("http://board.invalid/docs/p1"), Some(page("p1", "")));
        assert_eq!(frame_link("http://board.invalid/docs/p1/d/plan/-/edit/?x=1"), Some(page("p1/d/plan/-/edit/", "x=1")));
        assert_eq!(frame_link("https://example.com/a?b=c"), external("https://example.com/a?b=c"));
        assert_eq!(frame_link("mailto:a@example.com"), external("mailto:a@example.com"));
        assert_eq!(["file:///etc/passwd", "intent://x", "not a url", "http://é"].map(|u| frame_link(u).is_some()), [false, false, false, true]);
    }

    #[test]
    fn classifies_message_links_and_published_documents() {
        let board = "http://192.168.1.5:7879";
        let at = |link: &str| message_link(link, board);
        assert_eq!(at("http://127.0.0.1:7879/docs/p1/d/plan/"), Some(page("p1/d/plan/", "")));
        assert_eq!(at("http://192.168.1.5:7879/docs/p1/d/plan/?details=1"), Some(page("p1/d/plan/", "details=1")));
        assert_eq!(at("/docs/p1/d/plan/"), Some(page("p1/d/plan/", "")));
        assert_eq!(at("http://192.168.1.5:7879/t/abc"), Some(Target::Task("abc".into())));
        assert_eq!(at("http://localhost:5173/docs/intro"), external("http://localhost:5173/docs/intro"));
        assert_eq!(at("https://docs.example.com/docs/p1/d/plan/"), external("https://docs.example.com/docs/p1/d/plan/"));
        assert_eq!(at("HTTP://192.168.1.5:7879/settings"), Some(Target::Web("/settings".into())));
        assert_eq!(at("mailto:a@example.com"), external("mailto:a@example.com"));
        assert_eq!([at("http://192.168.1.5:7879@example.com/docs/p1/d/plan/"), at("javascript:alert(1)")], [None, None]);

        let published = published_doc(r#"{"slug":"plan","version":3,"url":"http://127.0.0.1:7879/docs/p1/d/plan/"}"#);
        assert_eq!(published, Some(DocRef { page: doc(), slug: "plan".into(), version: Some(3) }));
        let url = "https://example.com/board/docs/p1/d/my%20plan/";
        assert_eq!(
            published_doc(&json!({ "url": url, "version_url": format!("{url}-/v/2/") }).to_string()),
            Some(DocRef { page: PageRef { path: "p1/d/my%20plan/-/v/2/".into(), ..doc() }, slug: "my plan".into(), version: Some(2) })
        );
        assert_eq!([published_doc(r#"{"url":"https://example.com/elsewhere"}"#), published_doc("an error")], [None, None]);
    }

    #[test]
    fn a_page_loads_under_its_policy_after_the_bridge_with_its_arguments_escaped() {
        let context = FrameContext { host: "h".into(), plugin: "docs".into(), slot: "page", path: "p1/d/plan".into(), task_id: None };
        let base = frame_base(&doc());
        let page = frame_document("<h1>Plan</h1><script>ready()</script>", &FrameOptions { vars: "--color-bg:#000", context: &context, base: &base, y: 12.4 });
        let at = |s: &str| page.find(s).unwrap_or_else(|| panic!("no {s}"));
        assert!(at("Content-Security-Policy") < at("<script>"));
        assert!(at("window.huntaway") < at("<h1>Plan</h1>"));
        assert!(at("__huntawayLinks&&") > at("ready()"));
        assert!(page.contains(":root{--color-bg:#000}"));
        assert!(
            page.contains(r#"({"host":"h","plugin":"docs","slot":"page","path":"p1/d/plan","task_id":null},"http://board.invalid/docs/p1/d/plan/",false,12)"#)
        );

        let sly = FrameContext { path: "</script><script>alert(1)</script>".into(), ..context };
        let sly = frame_document("", &FrameOptions { vars: "", context: &sly, base: "", y: 0.0 });
        assert!(!sly.contains("</script><script>alert(1)"));
        assert!(!deliver_script(&frame_event(&json!({ "topic": "</script>" }), "h")).contains("</script>"));
    }

    /// The policy and the bridge must not drift from the ones the other apps' tests check.
    #[test]
    fn the_frame_is_the_other_apps_frame() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../..");
        let pages = std::fs::read_to_string(format!("{root}/apps/mobile/src/logic/pages.ts")).expect("apps/mobile");
        assert!(pages.contains(&format!("`{GUARD}`")) && pages.contains(&format!("`{BRIDGE}`")));
        let misc = std::fs::read_to_string(format!("{root}/packages/shared/src/misc.ts")).expect("packages/shared");
        let csp = misc.split("FRAME_CSP = [").nth(1).and_then(|s| s.split(']').next()).expect("FRAME_CSP");
        let cdns = misc.split("FRAME_CDNS = \"").nth(1).and_then(|s| s.split('"').next()).expect("FRAME_CDNS");
        let rules: Vec<String> = csp.lines().filter_map(|l| l.trim().strip_suffix(',')).map(|l| l[1..l.len() - 1].replace("${FRAME_CDNS}", cdns)).collect();
        assert_eq!(rules.join("; "), FRAME_CSP);
    }

    #[test]
    fn takes_the_bridges_messages_for_what_they_are_and_nothing_else() {
        let read = |v: Value| frame_message(&v);
        assert_eq!(
            read(json!({ "iaPlugin": { "kind": "call", "id": 3, "method": "doc.labels", "payload": { "a": 1 } } })),
            Some(FrameMessage::Call { id: 3.into(), method: "doc.labels".into(), payload: json!({ "a": 1 }), host: None })
        );
        assert_eq!(
            read(json!({ "iaPlugin": { "kind": "call", "id": 4, "method": "doc.list", "payload": null, "host": "laptop" } })),
            Some(FrameMessage::Call { id: 4.into(), method: "doc.list".into(), payload: Value::Null, host: Some("laptop".into()) })
        );
        assert_eq!(read(json!({ "iaPlugin": { "kind": "hosts", "id": 5 } })), Some(FrameMessage::Hosts { id: 5.into() }));
        assert_eq!(read(json!({ "iaPlugin": { "kind": "navigate", "path": "/docs/p1" } })), Some(FrameMessage::Navigate("/docs/p1".into())));
        assert_eq!(read(json!({ "iaPlugin": { "kind": "openTask", "id": "t1" } })), Some(FrameMessage::OpenTask("t1".into())));
        assert_eq!(read(json!({ "iaPlugin": { "kind": "scroll", "y": 240 } })), Some(FrameMessage::Scroll(240.0)));
        assert_eq!(read(json!({ "iaOpen": "https://example.com/" })), Some(FrameMessage::Open("https://example.com/".into())));
        for bad in [
            json!({ "iaPlugin": { "kind": "call", "id": "3", "method": "x" } }),
            json!({ "iaPlugin": { "kind": "hosts" } }),
            json!({ "iaPlugin": { "kind": "navigate", "path": "//example.com/x" } }),
            json!({ "iaPlugin": { "kind": "navigate", "path": "https://example.com" } }),
            json!({ "iaPlugin": { "kind": "scroll", "y": "240" } }),
            json!({ "iaScroll": 12 }),
            json!("text"),
            Value::Null,
        ] {
            assert_eq!(frame_message(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_page_is_kept_in_as_in_the_mobile_app() {
        let mobile = include_str!("../../../../../mobile/src/logic/pages.ts");
        for (what, script) in [("the guard", GUARD), ("the bridge", BRIDGE)] {
            assert!(mobile.contains(&format!("String.raw`{script}`")), "{what} isn't apps/mobile's any more");
        }
    }
}
