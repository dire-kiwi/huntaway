//! What the `browser` server's tools do, in the caller's task's browser.

use serde_json::{Value, json};

use super::cdp::{Done, Page};
use super::page::{self, web_address};
use super::{close, open, shown, take_dialog};
use crate::app::App;
use crate::mcp::{Caller, Told, text_content};

fn labelled((url, title): &(String, String)) -> String {
    if title.is_empty() { url.clone() } else { format!("{title} ({url})") }
}

/// What a tool did: something said before where the page is then, or all of its answer.
enum Did {
    Said(String),
    Whole(Value),
}
async fn act(page: &Page, tool: &str, args: &Value, url: Option<String>) -> Done<Did> {
    let word = |name: &str| args[name].as_str().unwrap_or_default();
    let named = args["ref"].as_str();
    let said = match tool {
        "navigate" => {
            match url {
                Some(url) => page::navigate(page, &url).await?,
                None => page::go(page, word("go")).await?,
            }
            String::new()
        }
        "snapshot" => {
            let about = labelled(&page::about(page).await?);
            let outline = page::snapshot(page).await?;
            let outline = if outline.is_empty() { "(The page shows nothing an outline can say: take a screenshot.)" } else { &outline };
            return Ok(Did::Whole(text_content(format!("{about}\n\n{outline}"), false)));
        }
        "click" => {
            let count = if args["double"] == true { 2 } else { 1 };
            if let Some(named) = named {
                page::click(page, named, count).await?;
                format!("Clicked {named}.")
            } else {
                let at = (args["x"].as_f64().unwrap_or_default(), args["y"].as_f64().unwrap_or_default());
                page::click_at(page, at, count).await?;
                format!("Clicked at {}, {}.", at.0, at.1)
            }
        }
        "type" => {
            let text = word("text");
            page::write(page, named, text, args["clear"] == true, args["submit"] == true).await?;
            format!("Typed {} characters{}.", text.encode_utf16().count(), named.map(|n| format!(" into {n}")).unwrap_or_default())
        }
        "press" => {
            page::press(page, word("key")).await?;
            format!("Pressed {}.", word("key"))
        }
        "hover" => {
            page::hover(page, word("ref")).await?;
            format!("The mouse is over {}.", word("ref"))
        }
        "scroll" => {
            let down = args["dy"].as_f64().unwrap_or(if named.is_none() { 600.0 } else { 0.0 });
            page::scroll(page, named, args["dx"].as_f64().unwrap_or_default(), down).await?;
            "Scrolled.".into()
        }
        "evaluate" => {
            let came_to = page::evaluate(page, word("expression")).await?;
            return Ok(Did::Whole(came_to.map_or_else(|e| text_content(format!("It threw: {e}"), true), |v| text_content(v, false))));
        }
        "screenshot" => {
            let about = labelled(&page::about(page).await?);
            let picture = page::screenshot(page).await?;
            let content = json!([{"type": "image", "data": picture, "mimeType": "image/png"}, {"type": "text", "text": about}]);
            return Ok(Did::Whole(json!({"content": content})));
        }
        _ => return Err(format!("There's no {tool} here.")),
    };
    Ok(Did::Said(said))
}

pub async fn run(app: &App, tool: &str, args: &Value, caller: &Caller) -> Told<Value> {
    let (_, task) = caller.local(tool)?;
    let task = task.id.as_str();
    let refused = |why: &str| Ok(text_content(why, true));
    if tool == "close" {
        let was = shown(app, task);
        if was.as_ref().is_some_and(|s| s.in_desktop) {
            return refused("The task's browser is the user's desktop app pane: it's theirs to close.");
        }
        close(app, task);
        return Ok(text_content(if was.is_some() { "Closed the task's browser." } else { "The task's browser wasn't open." }, false));
    }
    let mut url = None;
    if tool == "navigate" && args["go"].is_null() {
        let given = args["url"].as_str();
        url = given.and_then(web_address);
        if url.is_none() {
            let given = given.unwrap_or("(nothing)");
            return refused(&format!("{given} isn't a web address: give a URL, a host, or a port on this machine."));
        }
    }
    if tool == "click" && args["ref"].is_null() && (args["x"].is_null() || args["y"].is_null()) {
        return refused("Give a ref from the snapshot, or both x and y.");
    }
    let done = async {
        let open = open(app, task, None).await?;
        let page = open.page();
        Ok(match act(page, tool, args, url).await? {
            Did::Whole(answer) => answer,
            Did::Said(said) => {
                let at = labelled(&page::about(page).await.unwrap_or_default());
                let whose = if shown(app, task).is_some_and(|s| s.in_desktop) { " (in the user's desktop app, beside the thread)" } else { "" };
                let mut now = format!("The page is now {at}{whose}.");
                if let Some(dialog) = take_dialog(app, task) {
                    now.push_str(&format!("\nThe page showed a dialog, which was accepted: {dialog}"));
                }
                text_content(if said.is_empty() { now } else { format!("{said}\n{now}") }, false)
            }
        })
    };
    let done: Done = done.await;
    Ok(done.unwrap_or_else(|why| text_content(why, true)))
}
