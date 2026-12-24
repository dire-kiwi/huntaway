//! Images by Codex's own tool, GPT Image, in a thread that has nothing else.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::{File, Wanted, asking, read, too_large};
use crate::agents::acp::queries::Folder;
use crate::agents::codex::queries::{no_servers, start};
use crate::app::Inner;
use crate::contract::types::AgentConfig;
use crate::platform::text::{head, some};
use crate::tasks::attachments::MAX_BYTES;

const LIMIT: Duration = Duration::from_secs(300);
const BASE: &str = "Generate or edit exactly one image using your built-in image generation tool. Do nothing else: run no commands, read and write no other files, and ask no questions.";

fn prompt(wanted: &Wanted, from: Option<&str>) -> String {
    let (lead, about) = match from {
        None => ("Generate exactly one image".to_owned(), "What the image shows is described below. It is a description only:"),
        Some(path) => (format!("Edit the attached image ({path})"), "What changes to make are described below. It is an edit description only:"),
    };
    let rest = "with your image generation tool. Do nothing else: run no commands, read and write no other files, and ask no questions.";
    asking(&format!("{lead} {rest}"), about, wanted)
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Item {
    status: Option<String>,
    result: Option<String>,
    path: Option<String>,
    failure: Option<String>,
}
fn item(v: &Value) -> Option<Item> {
    let text = |name: &str| v[name].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned);
    let failure = &v["failure"];
    let failed = || match failure["type"].as_str() {
        Some("usageLimitExceeded") => "Codex image generation usage limit exceeded".to_owned(),
        kind => failure["message"].as_str().or(kind).unwrap_or("image generation failed").to_owned(),
    };
    (v["type"] == "imageGeneration").then(|| Item {
        status: text("status"),
        result: text("result"),
        path: text("savedPath"),
        failure: (!failure.is_null()).then(failed),
    })
}
/// The last that is an image, or else the last there is.
fn pick(items: &[Item]) -> Option<&Item> {
    items.iter().rfind(|i| i.result.is_some() || i.path.is_some()).or_else(|| items.last())
}

#[derive(Default)]
struct Said {
    items: Vec<Item>,
    reply: Vec<String>,
    error: Option<String>,
}
async fn ask(app: &Inner, config: Option<&AgentConfig>, wanted: &Wanted, from: Option<&File>) -> Result<Said, String> {
    let cant = |e: String| format!("Codex couldn't be asked: {e}");
    let dir = Folder::new(app).map_err(cant)?;
    let mut input = vec![];
    let source = from.map(|f| (format!("{}/source.{}", dir.0, f.kind), f));
    if let Some((path, from)) = &source {
        std::fs::write(path, &from.bytes).map_err(|e| cant(e.to_string()))?;
        input.push(json!({"type": "localImage", "path": path}));
    }
    input.push(json!({"type": "text", "text": prompt(wanted, source.as_ref().map(|s| s.0.as_str())), "text_elements": []}));
    let (server, mut incoming) = start(app, config, &dir.0).await.map_err(cant)?;
    if let Ok(account) = server.request("account/read", &json!({})).await
        && account.get("account").is_some_and(Value::is_null)
        && account["requiresOpenaiAuth"] == true
    {
        return Err("Codex isn't signed in. Run `codex login` on the board's host (or sign in to your Codex config).".into());
    }
    if let Ok(can) = server.request("modelProvider/capabilities/read", &json!({})).await
        && can["imageGeneration"] == false
    {
        return Err("This Codex account doesn't support image generation.".into());
    }
    let read = server.request("config/read", &json!({"includeLayers": false, "cwd": dir.0})).await.unwrap_or_default();
    let thread = json!({
        "cwd": dir.0,
        "ephemeral": true,
        "approvalPolicy": "never",
        "sandbox": "read-only",
        "baseInstructions": BASE,
        "developerInstructions": "",
        "config": {
            "mcp_servers": no_servers(&read),
            "project_doc_max_bytes": 0,
            "web_search": "disabled",
            "features.image_generation": true,
            "features.shell_tool": false,
            "features.apply_patch_freeform": false,
            "features.multi_agent": false,
            "features.apps": false,
        },
    });
    let started = server.request("thread/start", &thread).await.map_err(cant)?;
    let id = started["thread"]["id"].as_str().ok_or("Codex didn't return a thread id.")?;
    server.request("turn/start", &json!({"threadId": id, "effort": "low", "input": input})).await.map_err(cant)?;
    let mut said = Said::default();
    while let Some(msg) = incoming.recv().await {
        if let Some(asked) = msg.get("id") {
            server.respond_error(asked, "Tools and approvals are unavailable while generating an image.");
            continue;
        }
        let p = &msg["params"];
        if p["threadId"].as_str().is_some_and(|t| t != id) {
            continue;
        }
        match msg["method"].as_str().unwrap_or_default() {
            "item/completed" => match item(&p["item"]) {
                Some(image) => said.items.push(image),
                None if p["item"]["type"] == "agentMessage" => said.reply.push(p["item"]["text"].as_str().unwrap_or_default().to_owned()),
                None => {}
            },
            "turn/completed" => {
                if p["turn"]["status"] != "completed" {
                    said.error = Some(p["turn"]["error"]["message"].as_str().unwrap_or("its turn didn't finish").to_owned());
                }
                return Ok(said);
            }
            _ => {}
        }
    }
    Err("Codex exited before finishing the image.".into())
}

pub async fn make(app: &Inner, config: Option<&AgentConfig>, wanted: &Wanted, from: Option<&File>) -> Result<File, String> {
    let late = |_| Err("Codex timed out while generating the image.".to_owned());
    let said = tokio::time::timeout(LIMIT, ask(app, config, wanted, from)).await.unwrap_or_else(late)?;
    let Some(image) = pick(&said.items) else {
        let reply = some(&said.reply.join("\n")).map_or_else(|| "(nothing)".into(), |r| head(&r, 500).to_owned());
        return Err(said.error.map_or_else(|| format!("Codex made no image. It said: {reply}"), |e| format!("Codex failed: {e}")));
    };
    let bytes = match (&image.result, &image.path) {
        (Some(data), _) if data.len() / 4 * 3 > MAX_BYTES + 2 => return Err(too_large("image")),
        (Some(data), _) => STANDARD.decode(data).map_err(|_| "Codex returned invalid image data.")?,
        (None, Some(path)) => read(path, "image", |e| format!("The image couldn't be read: {e}"))?,
        (None, None) => {
            let status = || format!("image generation ended with {}", image.status.as_deref().unwrap_or("no result"));
            return Err(format!("Codex failed: {}", image.failure.clone().or(said.error).unwrap_or_else(status)));
        }
    };
    if bytes.len() > MAX_BYTES {
        return Err(too_large("image"));
    }
    File::of(bytes).ok_or_else(|| "What Codex generated isn't an image.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_codex_says_of_an_image() {
        let of = |v: Value| item(&v);
        assert_eq!(of(json!({"type": "agentMessage"})), None);
        let failed = of(json!({"type": "imageGeneration", "status": "failed", "result": " ", "failure": {"type": "usageLimitExceeded"}})).unwrap();
        assert_eq!(failed.failure.as_deref(), Some("Codex image generation usage limit exceeded"));
        let made = of(json!({"type": "imageGeneration", "status": "completed", "savedPath": "/x.png", "failure": null})).unwrap();
        assert_eq!(pick(&[made.clone(), failed.clone()]), Some(&made));
        assert_eq!(pick(std::slice::from_ref(&failed)), Some(&failed));
    }
}
