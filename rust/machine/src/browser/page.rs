//! What the agent does with a page (apps/server/src/browser/page.ts), over CDP alone, so a headless Chrome's page and
//! the desktop app's <webview> are driven the same way: load an address, read the page as an outline with refs, click,
//! type, press keys, scroll, run a script, take a picture. An action that starts a navigation waits for the new page
//! to load (at most [`LOAD_TIMEOUT`]); one that doesn't returns at once.

use std::future::Future;
use std::time::Duration;

use huntaway_mcp::js;
use serde_json::{Value, json};

use super::BrowserError;
use super::cdp::{CdpEvent, CdpPage, num_of, record, str_of};
use super::keys::parse_keys;
use super::snapshot::{SNAPSHOT_MAX_LINES, format_snapshot, parse_ref};

pub const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// How long an action waits to see whether it started a navigation.
const NAVIGATION_START: Duration = Duration::from_millis(400);

/// The page's address and title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageInfo {
    pub url: String,
    pub title: String,
}

fn is_load(e: &CdpEvent) -> bool {
    e.method == "Page.loadEventFired"
}

/// A navigation is over: its page loaded, or it came back from the back/forward cache, which fires no load.
fn is_settled(e: &CdpEvent) -> bool {
    is_load(e)
        || e.method == "Page.frameStoppedLoading"
        || e.method == "Page.navigatedWithinDocument"
}

fn is_main_start(e: &CdpEvent) -> bool {
    e.method == "Page.frameStartedLoading"
        || (e.method == "Page.frameRequestedNavigation"
            && str_of(&e.params, "disposition") == "currentTab")
}

/// The main frame's new document has committed.
pub fn is_main_commit(e: &CdpEvent) -> bool {
    e.method == "Page.frameNavigated"
        && record(&e.params, "frame").is_some_and(|f| !f.contains_key("parentId"))
}

/// Stop the page's loading (best effort).
async fn stop(page: &CdpPage) {
    let _ = page
        .send_within("Page.stopLoading", json!({}), Duration::from_secs(5))
        .await;
}

/// What a page needs on before it's driven (each call is safe to repeat).
pub async fn prepare_page(page: &CdpPage) -> Result<(), BrowserError> {
    for m in [
        "Page.enable",
        "Runtime.enable",
        "DOM.enable",
        "Accessibility.enable",
    ] {
        page.send(m, json!({})).await?;
    }
    Ok(())
}

/// `String(v ?? "")`.
fn string_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => js::number(n),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => js::stringify(other),
    }
}

/// The page's address and title.
pub async fn page_info(page: &CdpPage) -> Result<PageInfo, BrowserError> {
    let r = page
        .send(
            "Runtime.evaluate",
            json!({"expression": "[location.href, document.title]", "returnByValue": true}),
        )
        .await?;
    let v = record(&r, "result").and_then(|r| r.get("value"));
    Ok(match v {
        Some(Value::Array(a)) => PageInfo {
            url: string_of(a.first()),
            title: string_of(a.get(1)),
        },
        _ => PageInfo::default(),
    })
}

/// Run `action`; if it starts a navigation of the page, wait for that page to load.
async fn settling<T>(
    page: &CdpPage,
    action: impl Future<Output = Result<T, BrowserError>>,
) -> Result<T, BrowserError> {
    let mut sub = page.subscribe();
    let out = action.await?;
    let started = page
        .next_event(
            &mut sub,
            |e| is_main_start(e) || is_load(e),
            NAVIGATION_START,
        )
        .await;
    let Some(started) = started else {
        return Ok(out);
    };
    if is_load(&started) {
        return Ok(out);
    }
    // Until a navigation commits, Chrome holds every later command of the page's: one to a host that never answers is
    // stopped, so the page doesn't stay stuck.
    match page
        .next_event(
            &mut sub,
            |e| is_settled(e) || is_main_commit(e),
            LOAD_TIMEOUT,
        )
        .await
    {
        None => stop(page).await,
        Some(e) if !is_settled(&e) => {
            page.next_event(&mut sub, is_settled, LOAD_TIMEOUT).await;
        }
        Some(_) => {}
    }
    Ok(out)
}

/// Load `url` in the page; fails with the browser's reason when it can't (no such host, refused…).
pub async fn navigate(page: &CdpPage, url: &str) -> Result<(), BrowserError> {
    let mut sub = page.subscribe();
    // Chrome answers once the navigation commits, and holds the page's other commands until then: one that doesn't in
    // time (a host that never answers) is stopped, so the page doesn't stay stuck.
    let r = match page
        .send_within("Page.navigate", json!({"url": url}), LOAD_TIMEOUT)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            stop(page).await;
            return Err(BrowserError::Refused(format!(
                "{url} didn't load: {}, so it was stopped.",
                e.reason()
            )));
        }
    };
    let failed = str_of(&r, "errorText");
    if !failed.is_empty() {
        // Chrome commits its error page for it next (naming the address in `unreachableUrl`): waited for, so the tab's
        // address is settled when the agent is told.
        page.next_event(&mut sub, is_main_commit, Duration::from_secs(2))
            .await;
        return Err(BrowserError::Refused(format!(
            "{url} didn't load: {failed}"
        )));
    }
    // A same-document navigation (only the #fragment changed) has no loader and fires no load event.
    if !str_of(&r, "loaderId").is_empty() {
        page.next_event(&mut sub, is_load, LOAD_TIMEOUT).await;
    }
    Ok(())
}

/// Where `history` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Go {
    Back,
    Forward,
    Reload,
}

impl Go {
    pub fn parse(s: &str) -> Option<Go> {
        Some(match s {
            "back" => Go::Back,
            "forward" => Go::Forward,
            "reload" => Go::Reload,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Go::Back => "back",
            Go::Forward => "forward",
            Go::Reload => "reload",
        }
    }
}

/// Back, forward or reload.
pub async fn history(page: &CdpPage, go: Go) -> Result<(), BrowserError> {
    if go == Go::Reload {
        return settling(page, page.send("Page.reload", json!({})))
            .await
            .map(|_| ());
    }
    let h = page.send("Page.getNavigationHistory", json!({})).await?;
    let entries = h.get("entries").and_then(Value::as_array);
    let at = num_of(Some(&h), "currentIndex", 0.0) + if go == Go::Back { -1.0 } else { 1.0 };
    let entry = (at >= 0.0)
        .then(|| entries.and_then(|e| e.get(at as usize)))
        .flatten()
        .and_then(Value::as_object);
    let Some(entry) = entry else {
        return Err(BrowserError::Refused(format!(
            "There's no page to go {} to.",
            go.word()
        )));
    };
    let id = num_of(Some(entry), "id", 0.0);
    settling(
        page,
        page.send("Page.navigateToHistoryEntry", json!({"entryId": id as i64})),
    )
    .await
    .map(|_| ())
}

/// The page as an outline with refs.
pub async fn snapshot(page: &CdpPage) -> Result<String, BrowserError> {
    let r = page.send("Accessibility.getFullAXTree", json!({})).await?;
    let nodes = r.get("nodes").and_then(Value::as_array);
    Ok(format_snapshot(
        nodes.map_or(&[][..], Vec::as_slice),
        SNAPSHOT_MAX_LINES,
    ))
}

/// The node a ref names, or why not.
fn node_of(r: &str) -> Result<i64, BrowserError> {
    parse_ref(r).ok_or_else(|| {
        BrowserError::Refused(format!(
            "{r} isn't a ref: give one from the latest snapshot, like e12."
        ))
    })
}

/// A ref that no longer names anything on the page.
fn stale(r: &str) -> impl Fn(BrowserError) -> BrowserError + '_ {
    move |e| {
        BrowserError::Refused(format!(
            "{r} isn't on the page any more ({}): take a new snapshot.",
            e.reason()
        ))
    }
}

/// A point on the page, in its CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// The middle of what `r` names, scrolled into view, in the page's CSS pixels.
async fn centre_of(page: &CdpPage, r: &str) -> Result<Point, BrowserError> {
    let backend = node_of(r)?;
    page.send(
        "DOM.scrollIntoViewIfNeeded",
        json!({"backendNodeId": backend}),
    )
    .await
    .map_err(stale(r))?;
    let q = page
        .send("DOM.getContentQuads", json!({"backendNodeId": backend}))
        .await
        .map_err(stale(r))?;
    let quad = q
        .get("quads")
        .and_then(Value::as_array)
        .and_then(|q| q.first())
        .and_then(Value::as_array)
        .filter(|q| q.len() >= 8);
    let Some(quad) = quad else {
        return Err(BrowserError::Refused(format!(
            "{r} has no size on the page (hidden?), so it can't be clicked."
        )));
    };
    let n = |i: usize| quad[i].as_f64().unwrap_or(f64::NAN);
    Ok(Point {
        x: (n(0) + n(2) + n(4) + n(6)) / 4.0,
        y: (n(1) + n(3) + n(5) + n(7)) / 4.0,
    })
}

/// A click at `at` (CSS pixels) with the left button, `count` times quickly (2 for a double click).
pub async fn click_at(page: &CdpPage, at: Point, count: i64) -> Result<(), BrowserError> {
    settling(page, async {
        page.send(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseMoved", "x": at.x, "y": at.y, "modifiers": 0}),
        )
        .await?;
        for n in 1..=count {
            page.send(
                "Input.dispatchMouseEvent",
                json!({"type": "mousePressed", "x": at.x, "y": at.y, "button": "left", "buttons": 1, "clickCount": n, "modifiers": 0}),
            )
            .await?;
            page.send(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseReleased", "x": at.x, "y": at.y, "button": "left", "buttons": 0, "clickCount": n, "modifiers": 0}),
            )
            .await?;
        }
        Ok(())
    })
    .await
}

/// Click what `r` names.
pub async fn click(page: &CdpPage, r: &str, count: i64) -> Result<(), BrowserError> {
    let at = centre_of(page, r).await?;
    click_at(page, at, count).await
}

/// Move the mouse over what `r` names.
pub async fn hover(page: &CdpPage, r: &str) -> Result<(), BrowserError> {
    let at = centre_of(page, r).await?;
    page.send(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseMoved", "x": at.x, "y": at.y}),
    )
    .await
    .map(|_| ())
}

const CLEAR: &str = r#"function () {
  if (this.isContentEditable) this.textContent = "";
  else if ("value" in this) { this.value = ""; }
  this.dispatchEvent(new Event("input", { bubbles: true }));
}"#;

/// Press `spec` ("Enter", "Control+a").
pub async fn press(page: &CdpPage, spec: &str) -> Result<(), BrowserError> {
    let Some(k) = parse_keys(spec) else {
        return Err(BrowserError::Refused(format!(
            "{spec} isn't a key: use names like Enter, Tab, Escape, ArrowDown, a, Control+a, Shift+Tab."
        )));
    };
    let down = match &k.text {
        None => {
            json!({"type": "rawKeyDown", "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.windows_virtual_key_code, "modifiers": k.modifiers})
        }
        Some(t) => {
            json!({"type": "keyDown", "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.windows_virtual_key_code, "modifiers": k.modifiers, "text": t, "unmodifiedText": t})
        }
    };
    let up = json!({"type": "keyUp", "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.windows_virtual_key_code, "modifiers": k.modifiers});
    settling(page, async {
        page.send("Input.dispatchKeyEvent", down).await?;
        page.send("Input.dispatchKeyEvent", up).await
    })
    .await
    .map(|_| ())
}

/// Type `text` into what `r` names (focused first, emptied when `clear`), or wherever the focus is; Enter after when
/// `submit`.
pub async fn type_text(
    page: &CdpPage,
    r: Option<&str>,
    text: &str,
    clear: bool,
    submit: bool,
) -> Result<(), BrowserError> {
    if let Some(r) = r {
        let backend = node_of(r)?;
        page.send(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": backend}),
        )
        .await
        .map_err(stale(r))?;
        page.send("DOM.focus", json!({"backendNodeId": backend}))
            .await
            .map_err(stale(r))?;
        if clear {
            let o = page
                .send("DOM.resolveNode", json!({"backendNodeId": backend}))
                .await
                .map_err(stale(r))?;
            let object_id = record(&o, "object").map_or("", |o| str_of(o, "objectId"));
            if !object_id.is_empty() {
                page.send(
                    "Runtime.callFunctionOn",
                    json!({"objectId": object_id, "functionDeclaration": CLEAR}),
                )
                .await?;
            }
        }
    }
    if !text.is_empty() {
        page.send("Input.insertText", json!({"text": text})).await?;
    }
    if submit {
        press(page, "Enter").await?;
    }
    Ok(())
}

const AFTER_FRAMES: &str =
    "new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))";

/// Scroll what `r` names into view, or the page by `dx`, `dy` CSS pixels.
pub async fn scroll(page: &CdpPage, r: Option<&str>, dx: f64, dy: f64) -> Result<(), BrowserError> {
    if let Some(r) = r {
        let backend = node_of(r)?;
        page.send(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": backend}),
        )
        .await
        .map_err(stale(r))?;
        return Ok(());
    }
    let m = page.send("Page.getLayoutMetrics", json!({})).await?;
    let v = record(&m, "cssVisualViewport");
    let x = num_of(v, "clientWidth", 800.0) / 2.0;
    let y = num_of(v, "clientHeight", 600.0) / 2.0;
    page.send(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy}),
    )
    .await?;
    // The page scrolls on its next frames: the action is done once they're drawn (a hidden page draws none).
    let _ = page
        .send_within(
            "Runtime.evaluate",
            json!({"expression": AFTER_FRAMES, "awaitPromise": true}),
            Duration::from_secs(1),
        )
        .await;
    Ok(())
}

/// The most of an evaluation's result given back.
const EVALUATE_MAX: usize = 30_000;

/// What an evaluation came to, or what it threw (`ok` false).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluated {
    pub ok: bool,
    pub text: String,
}

/// Run `expression` in the page (awaiting a promise it gives) and say what it came to, or what it threw.
pub async fn evaluate(page: &CdpPage, expression: &str) -> Result<Evaluated, BrowserError> {
    let r = page
        .send_within(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true}),
            LOAD_TIMEOUT,
        )
        .await?;
    if let Some(thrown) = record(&r, "exceptionDetails") {
        let ex = record(thrown, "exception");
        let description = ex.map_or("", |e| str_of(e, "description"));
        let text = [description, str_of(thrown, "text")]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or("it threw");
        return Ok(Evaluated {
            ok: false,
            text: text.to_owned(),
        });
    }
    let result = record(&r, "result");
    let value = match result {
        Some(r) if r.contains_key("value") => r.get("value"),
        Some(r) => r.get("description"),
        None => None,
    };
    let shown = match value {
        None => "undefined".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => js::pretty(v),
    };
    let n = shown.chars().count();
    let text = if n > EVALUATE_MAX {
        format!(
            "{}\n[… {} more characters]",
            shown.chars().take(EVALUATE_MAX).collect::<String>(),
            n - EVALUATE_MAX
        )
    } else {
        shown
    };
    Ok(Evaluated { ok: true, text })
}

/// A PNG of what the page shows now, base64.
pub async fn screenshot(page: &CdpPage) -> Result<String, BrowserError> {
    let r = page
        .send_within(
            "Page.captureScreenshot",
            json!({"format": "png"}),
            Duration::from_secs(20),
        )
        .await?;
    Ok(str_of(&r, "data").to_owned())
}
