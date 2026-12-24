//! What is done on a page: loading, clicking, typing, and reading it.

use std::time::Duration;

use serde_json::{Value, json};

use super::cdp::{Done, Event, Page, text};
use super::snapshot::{outline, reference};
use crate::platform::text::secs;

pub const LOAD: Duration = secs(15);
const SHOWN: usize = 30_000;

/// The address someone means: a full one, a host, or a port on this computer. None for what isn't of the web.
pub fn web_address(given: &str) -> Option<String> {
    let s = given.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    let port = s.strip_prefix(':').unwrap_or(s);
    let digits = port.bytes().take_while(u8::is_ascii_digit).count();
    let is_port = (1..=5).contains(&digits) && (port.len() == digits || port[digits..].starts_with('/'));
    let scheme = s
        .split_once(':')
        .filter(|(name, _)| name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
    let full = match scheme {
        _ if is_port => format!("http://localhost:{port}{}", if s.contains('/') { "" } else { "/" }),
        Some((_, rest)) if rest.starts_with("//") => s.to_owned(),
        Some((_, rest)) if !rest.starts_with(|c: char| c.is_ascii_digit()) => return None,
        _ => format!("{}://{s}", if is_near(s) { "http" } else { "https" }),
    };
    let url = reqwest::Url::parse(&full).ok()?;
    ["http", "https"].contains(&url.scheme()).then(|| url.into())
}
/// Whether an address without a scheme is of this computer or its network.
fn is_near(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    let starts = ["localhost", "127.", "0.0.0.0", "[::1]", "10.", "192.168."].iter().any(|p| s.starts_with(p));
    let private = s.strip_prefix("172.").and_then(|r| r.split_once('.')).is_some_and(|(n, _)| n.len() == 2 && n.parse().is_ok_and(|n| (16..=31).contains(&n)));
    let host = s.split(['/', ':']).next().unwrap_or_default();
    starts || private || (host.len() > ".local".len() && host.ends_with(".local"))
}

struct Key {
    key: String,
    code: String,
    number: i64,
    modifiers: i64,
    text: Option<String>,
}
const SHIFT: i64 = 8;
const NAMED: [(&str, i64); 15] = [
    ("Tab", 9),
    ("Escape", 27),
    ("Backspace", 8),
    ("Delete", 46),
    ("ArrowUp", 38),
    ("ArrowDown", 40),
    ("ArrowLeft", 37),
    ("ArrowRight", 39),
    ("Home", 36),
    ("End", 35),
    ("PageUp", 33),
    ("PageDown", 34),
    ("Insert", 45),
    ("Enter", 13),
    ("Space", 32),
];
fn key(spec: &str) -> Option<Key> {
    let mut parts: Vec<&str> = if spec == "+" { vec!["+"] } else { spec.split('+').filter(|p| !p.is_empty()).collect() };
    let last = parts.pop()?;
    let modifiers = parts.iter().try_fold(0, |all, m| {
        let bit = match *m {
            "Alt" => 1,
            "Control" | "Ctrl" => 2,
            "Meta" | "Command" | "Cmd" => 4,
            "Shift" => SHIFT,
            _ => return None,
        };
        Some(all | bit)
    })?;
    let name = match last {
        "Esc" => "Escape",
        "Return" => "Enter",
        "Up" => "ArrowUp",
        "Down" => "ArrowDown",
        "Left" => "ArrowLeft",
        "Right" => "ArrowRight",
        " " => "Space",
        name => name,
    };
    let function = || name.strip_prefix('F').and_then(|n| n.parse().ok()).filter(|n| (1..=12).contains(n)).map(|n: i64| (name, 111 + n));
    let (key, code, number, text) = if let Some((name, number)) = NAMED.into_iter().find(|(n, _)| *n == name).or_else(function) {
        match name {
            "Enter" => ("Enter", name.to_owned(), number, Some("\r")),
            "Space" => (" ", name.to_owned(), number, Some(" ")),
            name => (name, name.to_owned(), number, None),
        }
    } else {
        let one = last.chars().next().filter(|_| last.chars().count() == 1)?;
        let upper = one.to_ascii_uppercase();
        match one {
            'a'..='z' | 'A'..='Z' => (last, format!("Key{upper}"), i64::from(u32::from(upper)), Some(last)),
            '0'..='9' => (last, format!("Digit{one}"), i64::from(u32::from(one)), Some(last)),
            _ => (last, String::new(), 0, Some(last)),
        }
    };
    let text = text.filter(|_| modifiers & !SHIFT == 0).map(str::to_owned);
    Some(Key { key: key.into(), code, number, modifiers, text })
}

fn is_load(e: &Event) -> bool {
    e.method == "Page.loadEventFired"
}
fn is_settled(e: &Event) -> bool {
    is_load(e) || e.method == "Page.frameStoppedLoading" || e.method == "Page.navigatedWithinDocument"
}
fn is_start(e: &Event) -> bool {
    e.method == "Page.frameStartedLoading" || (e.method == "Page.frameRequestedNavigation" && e.params["disposition"] == "currentTab")
}
/// The page itself has gone somewhere, not a frame in it.
fn is_commit(e: &Event) -> bool {
    e.method == "Page.frameNavigated" && e.params["frame"].is_object() && e.params["frame"]["parentId"].is_null()
}
async fn stop(page: &Page) {
    let _ = page.send_within("Page.stopLoading", json!({}), secs(5)).await;
}

pub async fn prepare(page: &Page) -> Done<()> {
    for domain in ["Page", "Runtime", "DOM", "Accessibility"] {
        page.send(&format!("{domain}.enable"), json!({})).await?;
    }
    Ok(())
}
/// Its address and its title.
pub async fn about(page: &Page) -> Done<(String, String)> {
    let r = page.send("Runtime.evaluate", json!({"expression": "[location.href, document.title]", "returnByValue": true})).await?;
    let said = |n: usize| r["result"]["value"][n].as_str().unwrap_or_default().to_owned();
    Ok((said(0), said(1)))
}

/// Does something, and waits for the page it may start to load.
async fn settling<T>(page: &Page, action: impl Future<Output = Done<T>>) -> Done<T> {
    let mut events = page.events();
    let out = action.await?;
    let started = events.find(|e| is_start(e) || is_load(e), Duration::from_millis(400)).await;
    if started.is_none_or(|e| is_load(&e)) {
        return Ok(out);
    }
    match events.find(|e| is_settled(e) || is_commit(e), LOAD).await {
        None => stop(page).await,
        Some(e) if !is_settled(&e) => drop(events.find(is_settled, LOAD).await),
        Some(_) => {}
    }
    Ok(out)
}

pub async fn navigate(page: &Page, url: &str) -> Done<()> {
    let mut events = page.events();
    let r = match page.send_within("Page.navigate", json!({"url": url}), LOAD).await {
        Ok(r) => r,
        Err(why) => {
            stop(page).await;
            return Err(format!("{url} didn't load: {why}, so it was stopped."));
        }
    };
    let failed = text(&r, "errorText");
    if !failed.is_empty() {
        events.find(is_commit, secs(2)).await;
        return Err(format!("{url} didn't load: {failed}"));
    }
    if !text(&r, "loaderId").is_empty() {
        events.find(is_load, LOAD).await;
    }
    Ok(())
}
/// Goes `back`, `forward`, or loads it again.
pub async fn go(page: &Page, way: &str) -> Done<()> {
    if way == "reload" {
        return settling(page, page.send("Page.reload", json!({}))).await.map(drop);
    }
    let h = page.send("Page.getNavigationHistory", json!({})).await?;
    let to = h["currentIndex"].as_i64().unwrap_or_default() + if way == "back" { -1 } else { 1 };
    let entry = usize::try_from(to).ok().and_then(|n| h["entries"].get(n)).ok_or_else(|| format!("There's no page to go {way} to."))?;
    settling(page, page.send("Page.navigateToHistoryEntry", json!({"entryId": entry["id"]}))).await.map(drop)
}

pub async fn snapshot(page: &Page) -> Done<String> {
    let r = page.send("Accessibility.getFullAXTree", json!({})).await?;
    Ok(outline(r["nodes"].as_array().map(Vec::as_slice).unwrap_or_default()))
}

/// Something on the page, by its ref.
struct Thing<'a> {
    page: &'a Page,
    named: &'a str,
    id: i64,
}
fn thing<'a>(page: &'a Page, named: &'a str) -> Done<Thing<'a>> {
    let id = reference(named).ok_or_else(|| format!("{named} isn't a ref: give one from the latest snapshot, like e12."))?;
    Ok(Thing { page, named, id })
}
impl Thing<'_> {
    async fn call(&self, method: &str) -> Done {
        let done = self.page.send(method, json!({"backendNodeId": self.id})).await;
        done.map_err(|why| format!("{} isn't on the page any more ({why}): take a new snapshot.", self.named))
    }
    /// The middle of it, once it is in view.
    async fn middle(&self) -> Done<(f64, f64)> {
        self.call("DOM.scrollIntoViewIfNeeded").await?;
        let q = self.call("DOM.getContentQuads").await?;
        let quad: Vec<f64> = q["quads"][0].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        if quad.len() < 8 {
            return Err(format!("{} has no size on the page (hidden?), so it can't be clicked.", self.named));
        }
        let mean = |of: usize| quad.iter().skip(of).step_by(2).take(4).sum::<f64>() / 4.0;
        Ok((mean(0), mean(1)))
    }
}
async fn mouse(page: &Page, kind: &str, (x, y): (f64, f64), more: Value) -> Done {
    let mut params = json!({"type": kind, "x": x, "y": y});
    if let (Some(params), Value::Object(more)) = (params.as_object_mut(), more) {
        params.extend(more);
    }
    page.send("Input.dispatchMouseEvent", params).await
}
pub async fn click_at(page: &Page, at: (f64, f64), count: i64) -> Done<()> {
    let clicking = async {
        mouse(page, "mouseMoved", at, json!({})).await?;
        for n in 1..=count {
            mouse(page, "mousePressed", at, json!({"button": "left", "buttons": 1, "clickCount": n})).await?;
            mouse(page, "mouseReleased", at, json!({"button": "left", "buttons": 0, "clickCount": n})).await?;
        }
        Ok(())
    };
    settling(page, clicking).await
}
pub async fn click(page: &Page, named: &str, count: i64) -> Done<()> {
    let at = thing(page, named)?.middle().await?;
    click_at(page, at, count).await
}
pub async fn hover(page: &Page, named: &str) -> Done<()> {
    let at = thing(page, named)?.middle().await?;
    mouse(page, "mouseMoved", at, json!({})).await.map(drop)
}

pub async fn press(page: &Page, spec: &str) -> Done<()> {
    let k = key(spec).ok_or_else(|| format!("{spec} isn't a key: use names like Enter, Tab, Escape, ArrowDown, a, Control+a, Shift+Tab."))?;
    let event = |kind: &str| json!({"type": kind, "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.number, "modifiers": k.modifiers});
    let pressing = async {
        let mut down = event(if k.text.is_some() { "keyDown" } else { "rawKeyDown" });
        if let Some(text) = &k.text {
            (down["text"], down["unmodifiedText"]) = (json!(text), json!(text));
        }
        page.send("Input.dispatchKeyEvent", down).await?;
        page.send("Input.dispatchKeyEvent", event("keyUp")).await
    };
    settling(page, pressing).await.map(drop)
}
const CLEAR: &str =
    r#"function(){if(this.isContentEditable)this.textContent="";else if("value"in this)this.value="";this.dispatchEvent(new Event("input",{bubbles:true}))}"#;
pub async fn write(page: &Page, named: Option<&str>, text: &str, clear: bool, submit: bool) -> Done<()> {
    if let Some(named) = named {
        let field = thing(page, named)?;
        field.call("DOM.scrollIntoViewIfNeeded").await?;
        field.call("DOM.focus").await?;
        if clear {
            let r = field.call("DOM.resolveNode").await?;
            if let Some(object) = r["object"]["objectId"].as_str() {
                page.send("Runtime.callFunctionOn", json!({"objectId": object, "functionDeclaration": CLEAR})).await?;
            }
        }
    }
    if !text.is_empty() {
        page.send("Input.insertText", json!({"text": text})).await?;
    }
    if submit { press(page, "Enter").await } else { Ok(()) }
}

pub async fn scroll(page: &Page, named: Option<&str>, dx: f64, dy: f64) -> Done<()> {
    if let Some(named) = named {
        return thing(page, named)?.call("DOM.scrollIntoViewIfNeeded").await.map(drop);
    }
    let m = page.send("Page.getLayoutMetrics", json!({})).await?;
    let half = |key: &str, or: f64| m["cssVisualViewport"][key].as_f64().unwrap_or(or) / 2.0;
    mouse(page, "mouseWheel", (half("clientWidth", 800.0), half("clientHeight", 600.0)), json!({"deltaX": dx, "deltaY": dy})).await?;
    let drawn = "new Promise((d)=>requestAnimationFrame(()=>requestAnimationFrame(()=>d(true))))";
    let _ = page.send_within("Runtime.evaluate", json!({"expression": drawn, "awaitPromise": true}), secs(1)).await;
    Ok(())
}

/// What an expression comes to, or what it threw.
pub async fn evaluate(page: &Page, expression: &str) -> Done<Result<String, String>> {
    let asked = json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true});
    let r = page.send_within("Runtime.evaluate", asked, LOAD).await?;
    let thrown = &r["exceptionDetails"];
    if thrown.is_object() {
        let said = [text(&thrown["exception"], "description"), text(thrown, "text"), "it threw"].into_iter().find(|s| !s.is_empty());
        return Ok(Err(said.unwrap_or_default().to_owned()));
    }
    let result = &r["result"];
    let shown = match result.get("value").or_else(|| result.get("description")) {
        None => "undefined".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
    };
    let more = shown.chars().count().saturating_sub(SHOWN);
    if more == 0 {
        return Ok(Ok(shown));
    }
    Ok(Ok(format!("{}\n[… {more} more characters]", shown.chars().take(SHOWN).collect::<String>())))
}

/// A picture of what it shows: a PNG in base64.
pub async fn screenshot(page: &Page) -> Done<String> {
    let r = page.send_within("Page.captureScreenshot", json!({"format": "png"}), secs(20)).await?;
    Ok(text(&r, "data").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (given, wanted) in [
            ("5173", Some("http://localhost:5173/")),
            (":5173/a", Some("http://localhost:5173/a")),
            ("example.com", Some("https://example.com/")),
            ("localhost:3000", Some("http://localhost:3000/")),
            ("172.20.1.2/x", Some("http://172.20.1.2/x")),
            ("172.40.1.2", Some("https://172.40.1.2/")),
            ("printer.local:80", Some("http://printer.local/")),
            ("HTTPS://Example.com/A", Some("https://example.com/A")),
            ("file:///etc/passwd", None),
            ("javascript:alert(1)", None),
            ("mailto:a@b", None),
            ("two words", None),
            ("", None),
        ] {
            assert_eq!(web_address(given).as_deref(), wanted, "{given}");
        }
    }

    #[test]
    fn keys() {
        let k = |spec| key(spec).map(|k| (k.key, k.code, k.number, k.modifiers, k.text));
        let own = |s: &str| s.to_owned();
        assert_eq!(k("Control+a"), Some((own("a"), own("KeyA"), 65, 2, None)));
        assert_eq!(k("Shift+Tab"), Some((own("Tab"), own("Tab"), 9, 8, None)));
        assert_eq!(k("F5"), Some((own("F5"), own("F5"), 116, 0, None)));
        assert_eq!(k("Return"), Some((own("Enter"), own("Enter"), 13, 0, Some(own("\r")))));
        assert_eq!(k("+"), Some((own("+"), own(""), 0, 0, Some(own("+")))));
        assert_eq!((k("Hyper+q"), k("NotAKey"), k("")), (None, None, None));
    }
}
