//! The `browser` server's tools (apps/server/src/browser/tools.ts, BrowserTools.ts): the task's own web browser, which
//! the user sees beside the thread. Each run's tools act on its task's page ([`Browsers::page`]), which they open
//! headless when the task has none. After an action the agent is told where the page is now; what it shows is
//! `snapshot`'s or `screenshot`'s to say. A failure (Chrome can't start, a ref that's gone, a page that didn't load) is
//! an error result with the reason, never a failed call. The definitions are the TypeScript's (huntaway-prompts'
//! `tools.json`); [`register`] puts these handlers in the stubs' places.

use std::future::Future;
use std::sync::Arc;

use huntaway_mcp::servers::{McpServers, RegisteredTool, ToolDef};
use huntaway_mcp::tool::{Caller, ToolError, own_thread};
use huntaway_shared::browser_url::browser_url;
use serde_json::{Map, Value, json};

use super::BrowserError;
use super::cdp::CdpPage;
use super::page::{self, Go, Point, page_info};
use super::service::{BrowserBackend, BrowserState, Browsers};

pub const BROWSER_SERVER: &str = "browser";

/// `text(t, isError)` (desktop/cua.ts): MCP content of one text.
pub fn text(t: &str, is_error: bool) -> Value {
    if is_error {
        json!({"content": [{"type": "text", "text": t}], "isError": true})
    } else {
        json!({"content": [{"type": "text", "text": t}]})
    }
}

/// Where the page is, as the agent is told after an action.
fn place(s: Option<&BrowserState>, url: &str, title: &str, dialog: Option<&str>) -> String {
    let place = if s.is_some_and(|s| s.backend == BrowserBackend::Desktop) {
        " (in the user's desktop app, beside the thread)"
    } else {
        ""
    };
    let shown = if title.is_empty() {
        url.to_owned()
    } else {
        format!("{title} ({url})")
    };
    let said = dialog.map_or(String::new(), |d| {
        format!("\nThe page showed a dialog, which was accepted: {d}")
    });
    format!("The page is now {shown}{place}.{said}")
}

/// What an action said: the whole answer, a line before where the page is, or nothing but where it is.
enum Said {
    Content(Value),
    Line(String),
    Nothing,
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn num_arg(args: &Map<String, Value>, key: &str) -> Option<f64> {
    args.get(key).and_then(Value::as_f64)
}

fn bool_arg(args: &Map<String, Value>, key: &str) -> bool {
    args.get(key) == Some(&Value::Bool(true))
}

/// A number as JavaScript writes it in a template string.
fn js_num(n: f64) -> String {
    huntaway_protocol::json::js_number::text(n)
}

/// `body` on the caller's task's page, answered with the page's place after (unless `body` gives the answer).
async fn on<F, Fut>(
    browsers: &Browsers,
    task: &str,
    url: Option<&str>,
    body: F,
) -> Result<Value, ToolError>
where
    F: FnOnce(CdpPage) -> Fut,
    Fut: Future<Output = Result<Said, BrowserError>>,
{
    let answer = async {
        let p = browsers.page(task, url).await?;
        let said = body(p.page.clone()).await?;
        let line = match said {
            Said::Content(v) => return Ok(v),
            Said::Line(l) => Some(l),
            Said::Nothing => None,
        };
        let info = page_info(&p.page).await.unwrap_or_default();
        let state = browsers.state(task);
        let dialog = browsers.take_dialog(task);
        let now = place(state.as_ref(), &info.url, &info.title, dialog.as_deref());
        Ok(text(
            &match line {
                Some(l) => format!("{l}\n{now}"),
                None => now,
            },
            false,
        ))
    };
    Ok(answer
        .await
        .unwrap_or_else(|e: BrowserError| text(&e.reason(), true)))
}

fn head(info: &page::PageInfo) -> String {
    if info.title.is_empty() {
        info.url.clone()
    } else {
        format!("{} ({})", info.title, info.url)
    }
}

async fn call(
    browsers: &Browsers,
    tool: &str,
    a: Map<String, Value>,
    task: &str,
) -> Result<Value, ToolError> {
    match tool {
        "navigate" => {
            if let Some(go) = str_arg(&a, "go").and_then(Go::parse) {
                return on(browsers, task, None, |p| async move {
                    page::history(&p, go).await.map(|_| Said::Nothing)
                })
                .await;
            }
            let given = str_arg(&a, "url");
            let Some(url) = browser_url(given.unwrap_or("")) else {
                return Ok(text(
                    &format!(
                        "{} isn't a web address: give a URL, a host, or a port on this machine.",
                        given.unwrap_or("(nothing)")
                    ),
                    true,
                ));
            };
            on(browsers, task, None, |p| async move {
                page::navigate(&p, &url).await.map(|_| Said::Nothing)
            })
            .await
        }
        "snapshot" => {
            on(browsers, task, None, |p| async move {
                let info = page_info(&p).await?;
                let outline = page::snapshot(&p).await?;
                let outline = if outline.is_empty() {
                    "(The page shows nothing an outline can say: take a screenshot.)".to_owned()
                } else {
                    outline
                };
                Ok(Said::Content(text(
                    &format!("{}\n\n{outline}", head(&info)),
                    false,
                )))
            })
            .await
        }
        "click" => {
            let count = if bool_arg(&a, "double") { 2 } else { 1 };
            if let Some(r) = str_arg(&a, "ref").map(str::to_owned) {
                return on(browsers, task, None, |p| async move {
                    page::click(&p, &r, count).await?;
                    Ok(Said::Line(format!("Clicked {r}.")))
                })
                .await;
            }
            let (Some(x), Some(y)) = (num_arg(&a, "x"), num_arg(&a, "y")) else {
                return Ok(text("Give a ref from the snapshot, or both x and y.", true));
            };
            on(browsers, task, None, |p| async move {
                page::click_at(&p, Point { x, y }, count).await?;
                Ok(Said::Line(format!(
                    "Clicked at {}, {}.",
                    js_num(x),
                    js_num(y)
                )))
            })
            .await
        }
        "type" => {
            let t = str_arg(&a, "text").unwrap_or("").to_owned();
            let r = str_arg(&a, "ref").map(str::to_owned);
            let (clear, submit) = (bool_arg(&a, "clear"), bool_arg(&a, "submit"));
            on(browsers, task, None, |p| async move {
                page::type_text(&p, r.as_deref(), &t, clear, submit).await?;
                let into = r.map_or(String::new(), |r| format!(" into {r}"));
                Ok(Said::Line(format!(
                    "Typed {} characters{into}.",
                    t.encode_utf16().count()
                )))
            })
            .await
        }
        "press" => {
            let key = str_arg(&a, "key").unwrap_or("").to_owned();
            on(browsers, task, None, |p| async move {
                page::press(&p, &key).await?;
                Ok(Said::Line(format!("Pressed {key}.")))
            })
            .await
        }
        "hover" => {
            let r = str_arg(&a, "ref").unwrap_or("").to_owned();
            on(browsers, task, None, |p| async move {
                page::hover(&p, &r).await?;
                Ok(Said::Line(format!("The mouse is over {r}.")))
            })
            .await
        }
        "scroll" => {
            let r = str_arg(&a, "ref").map(str::to_owned);
            let dx = num_arg(&a, "dx").unwrap_or(0.0);
            let dy = num_arg(&a, "dy").unwrap_or(if r.is_none() { 600.0 } else { 0.0 });
            on(browsers, task, None, |p| async move {
                page::scroll(&p, r.as_deref(), dx, dy).await?;
                Ok(Said::Line("Scrolled.".into()))
            })
            .await
        }
        "evaluate" => {
            let expression = str_arg(&a, "expression").unwrap_or("").to_owned();
            on(browsers, task, None, |p| async move {
                let r = page::evaluate(&p, &expression).await?;
                Ok(Said::Content(if r.ok {
                    text(&r.text, false)
                } else {
                    text(&format!("It threw: {}", r.text), true)
                }))
            })
            .await
        }
        "screenshot" => {
            on(browsers, task, None, |p| async move {
                let info = page_info(&p).await?;
                let data = page::screenshot(&p).await?;
                Ok(Said::Content(json!({
                    "content": [
                        {"type": "image", "data": data, "mimeType": "image/png"},
                        {"type": "text", "text": head(&info)},
                    ]
                })))
            })
            .await
        }
        "close" => {
            let s = browsers.state(task);
            if s.as_ref()
                .is_some_and(|s| s.backend == BrowserBackend::Desktop)
            {
                return Ok(text(
                    "The task's browser is the user's desktop app pane: it's theirs to close.",
                    true,
                ));
            }
            browsers.close(task).await;
            Ok(text(
                if s.is_none() {
                    "The task's browser wasn't open."
                } else {
                    "Closed the task's browser."
                },
                false,
            ))
        }
        other => Err(ToolError::other(format!("no tool {other}"))),
    }
}

/// The tools, in `tools/list`'s order.
pub const BROWSER_TOOLS: [&str; 10] = [
    "navigate",
    "snapshot",
    "click",
    "type",
    "press",
    "hover",
    "scroll",
    "evaluate",
    "screenshot",
    "close",
];

/// The `browser` server's handlers on `servers`, in its stubs' places, served to runs wherever a headless Chrome can
/// run (one is named, or Chrome for Testing has one for this platform).
pub fn register(servers: &McpServers, browsers: Arc<Browsers>) {
    let tools = BROWSER_TOOLS
        .iter()
        .filter_map(|name| {
            let def = ToolDef::built_in(BROWSER_SERVER, name)?;
            let browsers = browsers.clone();
            let name = (*name).to_owned();
            Some(RegisteredTool::new(def, move |args, caller: Caller| {
                let browsers = browsers.clone();
                let name = name.clone();
                async move {
                    let (_, task) = own_thread(&caller, &name)?;
                    call(&browsers, &name, args, &task.id).await
                }
            }))
        })
        .collect();
    servers.add(BROWSER_SERVER, tools);
    let can = browsers.can_run();
    servers.serve_when(
        BROWSER_SERVER,
        Arc::new(move || Box::pin(async move { can })),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_the_page_is() {
        assert_eq!(
            place(None, "http://a/", "", None),
            "The page is now http://a/."
        );
        assert_eq!(
            place(None, "http://a/", "A", Some("alert: hi")),
            "The page is now A (http://a/).\nThe page showed a dialog, which was accepted: alert: hi"
        );
        assert_eq!(js_num(110.0), "110");
        assert_eq!(js_num(1.5), "1.5");
    }

    #[test]
    fn every_browser_tool_has_its_definition() {
        for name in BROWSER_TOOLS {
            assert!(ToolDef::built_in(BROWSER_SERVER, name).is_some(), "{name}");
        }
    }
}
