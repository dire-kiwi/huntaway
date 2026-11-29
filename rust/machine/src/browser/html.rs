//! HE-78: `html_render` and `html_preview` on the board's own server (apps/server/src/browser/HtmlRender.ts,
//! renderTools.ts; docs/plan/07-agents.md, HTML pages in the thread). A page is made ready the same way for both: one
//! with a viewport height unit is refused, and the local images it names by absolute path are put in as data: URIs
//! (only files whose bytes are an image). `html_render` keeps it as an attachment, which its answer names: the thread
//! shows the page from there, and keeps it while the thread refers to it. `html_preview` loads it in a page of its own
//! in the headless Chrome ([`Browsers::scratch`]), under the policy and theme the board shows it with.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use huntaway_mcp::jsonrpc::board_content;
use huntaway_mcp::servers::{McpServers, RegisteredTool, ToolDef};
use huntaway_mcp::tool::{BOARD_SERVER, Caller, own_thread};
use huntaway_shared::frame_csp::FRAME_CSP;
use huntaway_shared::html_render::{
    HTML_PREVIEW_TOOL, HTML_RENDER_COLUMN_WIDTH, HTML_RENDER_TOOL, html_render_file_name,
    html_render_page, image_type, inline_images, is_image_bytes, local_images,
    viewport_height_unit,
};
use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::attachments::{self, MAX_BYTES};
use serde_json::{Value, json};

use super::BrowserError;
use super::cdp::{CdpPage, num_of, record, str_of};
use super::page::navigate;
use super::service::Browsers;

/// The largest local image put in a page.
pub const MAX_IMAGE_BYTES: u64 = 5 << 20;

/// What `html_render` tells the agent once the page is up.
pub const SHOWN: &str = "The user sees the page in your thread, in place of this call. Don't mention, point to or describe it in your reply: add only what it doesn't already say.";

/// The page ready to keep or load, and the images it names that couldn't be put in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub html: String,
    pub missing: Vec<String>,
}

fn mib(n: u64) -> String {
    format!("{:.1} MiB", n as f64 / f64::from(1 << 20))
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The local image at `path`, as a data: URI (None: not a file, or not an image), or why it can't be.
fn read_image(path: &str) -> Result<Option<String>, String> {
    let Ok(info) = std::fs::metadata(path) else {
        return Ok(None);
    };
    if !info.is_file() {
        return Ok(None);
    }
    if info.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "{path} is {}; each image may be at most {}.",
            mib(info.len()),
            mib(MAX_IMAGE_BYTES)
        ));
    }
    // A file can grow after its stat: no more than one byte past the limit is read.
    let mut bytes = Vec::new();
    let Ok(f) = std::fs::File::open(path) else {
        return Ok(None);
    };
    if f.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes).is_err() || !is_image_bytes(&bytes) {
        return Ok(None);
    }
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(format!("{path} is larger than {}.", mib(MAX_IMAGE_BYTES)));
    }
    Ok(Some(format!(
        "data:{};base64,{}",
        image_type(path),
        b64(&bytes)
    )))
}

/// `html` ready to keep or show: refused if it sizes itself to the viewport, its local images put in.
pub fn prepare_page(html: &str) -> Result<Prepared, String> {
    if let Some(unit) = viewport_height_unit(html) {
        return Err(format!(
            "The page uses a viewport height unit ({unit}). Its frame grows to fit the page, so a size that follows the viewport grows it again and again: let the content set the height, or use fixed pixel heights."
        ));
    }
    let images = local_images(html);
    let mut paths: Vec<String> = Vec::new();
    for i in &images {
        if !paths.contains(&i.path) {
            paths.push(i.path.clone());
        }
    }
    let mut uris = HashMap::new();
    for p in &paths {
        if let Some(uri) = read_image(p)? {
            uris.insert(p.clone(), uri);
        }
    }
    let page = inline_images(html, &images, &uris);
    if page.len() > MAX_BYTES {
        return Err(format!(
            "With its images put in, the page is {}; the most is {}. Use smaller images.",
            mib(page.len() as u64),
            mib(MAX_BYTES as u64)
        ));
    }
    Ok(Prepared {
        html: page,
        missing: paths
            .into_iter()
            .filter(|p| !uris.contains_key(p))
            .collect(),
    })
}

// ---- the preview ----------------------------------------------------------------------------------------------------

const MIN_WIDTH: i64 = 240;
const MAX_WIDTH: i64 = 1600;
/// The tallest screenshot: the rest of a longer page is cut off (its height says how much).
const MAX_SHOT_HEIGHT: i64 = 4000;
const MAX_MESSAGES: usize = 60;
const MAX_MESSAGE: usize = 600;

/// Reports the page's height to the wrapper, as the board's `fitFrame` does. Runs in the page's frame, as source.
const FIT: &str = r#"(() => {
  let last = -1
  const post = () => {
    const b = document.body
    if (!b) return
    const h = Math.max(b.scrollHeight, Math.ceil(b.getBoundingClientRect().height))
    if (h === last) return
    last = h
    parent.postMessage({ iaHtmlHeight: h }, "*")
  }
  const sizes = new ResizeObserver(post)
  addEventListener("DOMContentLoaded", () => {
    sizes.observe(document.body)
    for (const e of document.body.querySelectorAll("*")) sizes.observe(e)
    new MutationObserver(post).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true })
    post()
  })
  for (const t of ["load", "transitionend", "animationend"]) addEventListener(t, post)
})()"#;

/// Tells the wrapper what the page says on its console (iaConsole), before anything of the page's runs. Runs in the
/// page's frame.
const CONSOLE: &str = r#"(() => {
  const send = (level, text) => parent.postMessage({ iaConsole: [level, String(text)] }, "*")
  const show = (v) => {
    if (typeof v === "string") return v
    if (v instanceof Error) return String(v)
    try { const j = JSON.stringify(v); return j === undefined ? String(v) : j } catch { return String(v) }
  }
  for (const [name, level] of [["log", "log"], ["debug", "log"], ["info", "info"], ["warn", "warning"], ["error", "error"]]) {
    const own = console[name]
    console[name] = (...args) => (send(level, args.map(show).join(" ")), own.apply(console, args))
  }
  addEventListener("error", (e) => send("exception", (e.error ? String(e.error) : e.message) + " (line " + e.lineno + ")"))
  addEventListener("unhandledrejection", (e) => send("exception", "Uncaught (in promise) " + show(e.reason)))
  addEventListener("securitypolicyviolation", (e) => send("error", "The page's policy refused " + (e.blockedURI || "an inline " + e.effectiveDirective) + " (" + e.effectiveDirective + ")"))
  for (const d of ["alert", "confirm", "prompt"])
    window[d] = (m) => (send("warning", "The page opened a dialog (" + d + ": " + (m ?? "") + "), which the thread's frame ignores."), d === "confirm" ? false : null)
})()"#;

/// The wrapper's policy: only that (a srcdoc frame inherits its parent's policy).
const WRAPPER_CSP: &str = "frame-src 'none'";

/// Where the preview loads the wrapper from: an address nothing else answers (`.invalid`), which the preview does.
const PREVIEW_URL: &str = "https://preview.huntaway.invalid/";

/// `value` as a double-quoted attribute's value.
fn attribute(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;")
}

/// The preview's document, which holds the page as the board's thread does: the page in a sandboxed frame (srcdoc,
/// `allow-scripts allow-forms`), under the documents' policy, with the theme first; the wrapper's own policy holds the
/// frame's navigations. It takes the height the page reports (`iaHeight`) and keeps what it says on its console.
pub fn preview_document(html: &str) -> String {
    let csp = FRAME_CSP
        .split("; ")
        .filter(|d| !d.starts_with("require-trusted-types-for"))
        .collect::<Vec<_>>()
        .join("; ");
    let page = format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><script>{CONSOLE}</script>{}\n<script>{FIT}</script>",
        html_render_page(html, None)
    );
    let take = format!(
        "window.iaConsole = []; addEventListener('message', (e) => {{ const f = document.querySelector('iframe'); if (!f || e.source !== f.contentWindow) return; \
if (typeof e.data?.iaHtmlHeight === 'number') {{ window.iaHeight = e.data.iaHtmlHeight; f.style.height = e.data.iaHtmlHeight + 'px' }} \
else if (Array.isArray(e.data?.iaConsole) && window.iaConsole.length < {MAX_MESSAGES}) window.iaConsole.push(e.data.iaConsole) }})"
    );
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{WRAPPER_CSP}\">\
<style>html,body{{margin:0;background:transparent}}iframe{{display:block;border:0;width:100%;height:40px}}</style>\
<script>{take}</script>\
<iframe sandbox=\"allow-scripts allow-forms\" referrerpolicy=\"no-referrer\" srcdoc=\"{}\"></iframe>",
        attribute(&page)
    )
}

/// Waits for the wrapper's load, the page's height and two frames after, then a beat, within 10 seconds.
const SETTLE: &str = r#"new Promise((done) => {
  const late = setTimeout(() => done(false), 10000)
  const settle = () => {
    const tries = Date.now() + 2000
    const wait = () => (window.iaHeight !== undefined || Date.now() > tries ? requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(() => (clearTimeout(late), done(true)), 200))) : setTimeout(wait, 50))
    wait()
  }
  if (document.readyState === "complete") settle()
  else addEventListener("load", settle, { once: true })
})"#;

/// A console line from what the page told the wrapper (`[level, text]`).
pub fn console_line(entry: &Value) -> Option<String> {
    let a = entry.as_array()?;
    let (level, said) = (a.first()?.as_str()?, a.get(1)?.as_str()?);
    let line = format!("[{level}] {said}");
    Some(if line.chars().count() > MAX_MESSAGE {
        format!(
            "{}…",
            line.chars().take(MAX_MESSAGE - 1).collect::<String>()
        )
    } else {
        line
    })
}

/// What a preview found.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub height: i64,
    pub shot: i64,
    pub png: String,
    pub console: Vec<String>,
    pub late: bool,
}

/// Loads `html` in `page` at `width`: its height, its console and a screenshot (base64 PNG).
async fn preview_on(page: CdpPage, html: String, width: i64) -> Result<Preview, BrowserError> {
    let mut sub = page.subscribe();
    let dialogs: Arc<Mutex<Vec<String>>> = Arc::default();
    let body = b64(preview_document(&html).as_bytes());
    // The page's dialogs are its frame's, which ignores them; one on the wrapper is dismissed rather than left holding
    // the page.
    let answering = {
        let (page, dialogs) = (page.clone(), dialogs.clone());
        tokio::spawn(async move {
            while let Some(e) = sub.recv().await {
                if e.session_id != page.session {
                    continue;
                }
                if e.method == "Fetch.requestPaused" {
                    let request_id = str_of(&e.params, "requestId").to_owned();
                    let url = record(&e.params, "request").map_or("", |r| str_of(r, "url"));
                    // The wrapper; anything else at its address (a favicon) isn't there.
                    let _ = if url == PREVIEW_URL {
                        page.send(
                            "Fetch.fulfillRequest",
                            json!({
                                "requestId": request_id,
                                "responseCode": 200,
                                "responseHeaders": [
                                    {"name": "Content-Type", "value": "text/html; charset=utf-8"},
                                    {"name": "Content-Security-Policy", "value": WRAPPER_CSP},
                                ],
                                "body": body,
                            }),
                        )
                        .await
                    } else {
                        page.send(
                            "Fetch.failRequest",
                            json!({"requestId": request_id, "errorReason": "BlockedByClient"}),
                        )
                        .await
                    };
                    continue;
                }
                if e.method != "Page.javascriptDialogOpening" {
                    continue;
                }
                dialogs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(format!(
                        "[warning] A dialog was dismissed ({}: {}).",
                        str_of(&e.params, "type"),
                        str_of(&e.params, "message")
                    ));
                let _ = page
                    .send("Page.handleJavaScriptDialog", json!({"accept": false}))
                    .await;
            }
        })
    };
    let shown = async {
        page.send(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": 720, "deviceScaleFactor": 1, "mobile": false}),
        )
        .await?;
        page.send(
            "Emulation.setDefaultBackgroundColorOverride",
            json!({"color": {"r": 11, "g": 11, "b": 14, "a": 1}}),
        )
        .await?;
        // The wrapper is loaded from an address of its own (PREVIEW_URL), answered here, rather than written into the
        // page's about:blank: that document has no site, and Chrome can't place the sandboxed frame's process beside it.
        page.send(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": format!("{PREVIEW_URL}*"), "requestStage": "Request"}]}),
        )
        .await?;
        navigate(&page, PREVIEW_URL).await?;
        let settled = page
            .send_within(
                "Runtime.evaluate",
                json!({"expression": SETTLE, "awaitPromise": true, "returnByValue": true}),
                Duration::from_secs(15),
            )
            .await?;
        let measured = page
            .send(
                "Runtime.evaluate",
                json!({"expression": "window.iaHeight ?? 0", "returnByValue": true}),
            )
            .await?;
        let height = record(&measured, "result")
            .map_or(0, |r| num_of(Some(r), "value", 0.0).ceil().max(0.0) as i64);
        let logged = page
            .send(
                "Runtime.evaluate",
                json!({"expression": "window.iaConsole ?? []", "returnByValue": true}),
            )
            .await?;
        let entries = record(&logged, "result")
            .and_then(|r| r.get("value"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let shot = height.clamp(1, MAX_SHOT_HEIGHT).max(1);
        let png = page
            .send_within(
                "Page.captureScreenshot",
                json!({"format": "png", "captureBeyondViewport": true, "clip": {"x": 0, "y": 0, "width": width, "height": shot, "scale": 1}}),
                Duration::from_secs(20),
            )
            .await?;
        let mut said: Vec<String> = entries.iter().filter_map(console_line).collect();
        said.extend(dialogs.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned());
        said.truncate(MAX_MESSAGES);
        let late = record(&settled, "result").and_then(|r| r.get("value")) == Some(&Value::Bool(false));
        Ok(Preview {
            height,
            shot,
            png: str_of(&png, "data").to_owned(),
            console: said,
            late,
        })
    }
    .await;
    answering.abort();
    shown
}

/// What the preview tells the agent besides its screenshot.
pub fn preview_says(width: i64, p: &Preview, missing: &[String]) -> String {
    let mut lines = vec![format!(
        "Width {width}px; the page is {}px tall at this width (the frame's height).{}",
        p.height,
        if p.height > p.shot {
            format!(" The screenshot shows its first {}px.", p.shot)
        } else {
            String::new()
        }
    )];
    if p.late {
        lines.push(
            "The page hadn't finished loading after 10 seconds: the screenshot is of it then."
                .into(),
        );
    }
    if !missing.is_empty() {
        lines.push(format!(
            "These images couldn't be read as images, so they aren't in the page: {}",
            missing.join(", ")
        ));
    }
    lines.push(if p.console.is_empty() {
        "Nothing in the console.".into()
    } else {
        format!("Console:\n{}", p.console.join("\n"))
    });
    lines.join("\n")
}

fn text_content(t: &str, is_error: bool) -> Value {
    board_content(vec![json!({"type": "text", "text": t})], is_error)
}

async fn render(data: &DataDir, args: &serde_json::Map<String, Value>) -> Value {
    let title = args.get("title").and_then(Value::as_str).unwrap_or("");
    let html = args.get("html").and_then(Value::as_str).unwrap_or("");
    let page = match prepare_page(html) {
        Ok(p) => p,
        Err(reason) => return text_content(&reason, true),
    };
    if !page.missing.is_empty() {
        return text_content(
            &format!(
                "These local images couldn't be read as images: {}. Give absolute paths to image files, or leave them out.",
                page.missing.join(", ")
            ),
            true,
        );
    }
    let name = html_render_file_name(title);
    match attachments::save(data, &name, page.html.as_bytes()) {
        // The path is how the thread finds the page (`htmlRenderAttachment`), and what keeps it.
        Ok(Some(kept)) => text_content(
            &format!("{SHOWN}\n(Kept as {}.)", kept.path.display()),
            false,
        ),
        Ok(None) => text_content(&format!("{name} is larger than 10 MiB."), true),
        Err(e) => text_content(&format!("saving {name}: {e}"), true),
    }
}

async fn preview(browsers: &Browsers, args: &serde_json::Map<String, Value>) -> Value {
    let width = args
        .get("width")
        .and_then(Value::as_i64)
        .unwrap_or(i64::from(HTML_RENDER_COLUMN_WIDTH))
        .clamp(MIN_WIDTH, MAX_WIDTH);
    let html = args.get("html").and_then(Value::as_str).unwrap_or("");
    let page = match prepare_page(html) {
        Ok(p) => p,
        Err(reason) => return text_content(&reason, true),
    };
    let ready = page.html.clone();
    let shown = browsers.scratch(move |p| preview_on(p, ready, width)).await;
    match shown {
        Ok(p) => board_content(
            vec![
                json!({"type": "image", "data": p.png, "mimeType": "image/png"}),
                json!({"type": "text", "text": preview_says(width, &p, &page.missing)}),
            ],
            false,
        ),
        Err(e) => text_content(&format!("The preview failed: {}", e.reason()), true),
    }
}

/// The two tools, on the board's own server, in their stubs' places: `html_render` keeps pages in `data_dir`'s
/// attachments, `html_preview` loads them in `browsers`' Chrome.
pub fn register(servers: &McpServers, browsers: Arc<Browsers>, data_dir: PathBuf) {
    let data = Arc::new(DataDir::at(&data_dir));
    let mut tools = Vec::new();
    if let Some(def) = ToolDef::built_in(BOARD_SERVER, HTML_PREVIEW_TOOL) {
        tools.push(RegisteredTool::new(def, move |args, caller: Caller| {
            let browsers = browsers.clone();
            async move {
                own_thread(&caller, HTML_PREVIEW_TOOL)?;
                Ok(preview(&browsers, &args).await)
            }
        }));
    }
    if let Some(def) = ToolDef::built_in(BOARD_SERVER, HTML_RENDER_TOOL) {
        tools.push(RegisteredTool::new(def, move |args, caller: Caller| {
            let data = data.clone();
            async move {
                own_thread(&caller, HTML_RENDER_TOOL)?;
                Ok(render(&data, &args).await)
            }
        }));
    }
    servers.add(BOARD_SERVER, tools);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_lines_and_what_the_preview_says() {
        assert_eq!(
            console_line(&json!(["log", "hi"])).as_deref(),
            Some("[log] hi")
        );
        assert_eq!(console_line(&json!(["log", 5])), None);
        let long = console_line(&json!(["log", "x".repeat(700)])).unwrap();
        assert_eq!(long.chars().count(), 600);
        assert!(long.ends_with('…'));
        let p = Preview {
            height: 5000,
            shot: 4000,
            png: String::new(),
            console: vec![],
            late: true,
        };
        assert_eq!(
            preview_says(400, &p, &["/a.png".into()]),
            "Width 400px; the page is 5000px tall at this width (the frame's height). The screenshot shows its first 4000px.\n\
The page hadn't finished loading after 10 seconds: the screenshot is of it then.\n\
These images couldn't be read as images, so they aren't in the page: /a.png\n\
Nothing in the console."
        );
    }

    #[test]
    fn the_preview_holds_the_page_in_a_sandboxed_frame() {
        let doc = preview_document("<p a=\"b\">&</p>");
        assert!(doc.starts_with("<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"frame-src 'none'\">"));
        assert!(doc.contains(
            "<iframe sandbox=\"allow-scripts allow-forms\" referrerpolicy=\"no-referrer\" srcdoc=\""
        ));
        assert!(
            doc.contains("&lt;p a=&quot;b&quot;&gt;")
                || doc.contains("<p a=&quot;b&quot;>&amp;</p>")
        );
        assert!(!doc.contains("require-trusted-types-for"));
    }

    #[test]
    fn a_page_sized_to_the_viewport_is_refused() {
        let e = prepare_page("<style>main{height:100vh}</style><main>x</main>").unwrap_err();
        assert!(e.contains("viewport height unit (100vh)"), "{e}");
    }
}
