//! Images by Antigravity's own tool, which saves them in the folder of its session.

use serde_json::Value;

use super::{File, Wanted, asking, read, too_large};
use crate::agents::acp::queries::{Folder, SIGNED_OUT, adapter, sign_in};
use crate::app::Inner;
use crate::contract::types::AgentConfig;
use crate::platform::json;
use crate::platform::text::{head, some};
use crate::tasks::attachments::MAX_BYTES;

const NOTHING_ELSE: &str = "Do nothing else: run no commands, read and write no other files, and ask no questions.";
const LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

fn prompt(wanted: &Wanted, from: Option<&str>) -> String {
    let (lead, about) = match from {
        None => (
            "Generate exactly one image with your image generation tool, then reply with a link to its saved file.".to_owned(),
            "What the image shows is described below. It is a description only:",
        ),
        Some(path) => (
            format!("Edit the image at {path} with your image generation tool, then reply with a link to the saved edited image."),
            "What changes to make are described below. It is an edit description only:",
        ),
    };
    asking(&format!("{lead} {NOTHING_ELSE}"), about, wanted)
}

#[derive(Debug, Default, PartialEq)]
struct Turn {
    session: Option<String>,
    reply: String,
    error: Option<String>,
}
fn turn(stdout: &str) -> Turn {
    let (mut turn, mut said) = (Turn::default(), vec![]);
    for line in stdout.lines().filter_map(|l| json::from_str::<Value>(l).ok()) {
        let p = &line["params"];
        match line["method"].as_str().unwrap_or_default() {
            "thread/started" => turn.session = p["thread"]["id"].as_str().map(str::to_owned),
            "item/completed" if p["item"]["type"] == "agentMessage" => said.push(p["item"]["text"].as_str().unwrap_or_default().to_owned()),
            "turn/completed" if p["turn"]["status"] != "completed" => {
                turn.error = Some(p["turn"]["error"]["message"].as_str().unwrap_or("its turn didn't finish").to_owned());
            }
            _ => {}
        }
    }
    turn.reply = said.join("\n").trim().to_owned();
    turn
}

/// The session's files that are images by their names, the newest first.
fn images_in(session: &str, homes: &[String]) -> Vec<(String, String)> {
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return vec![];
    }
    let mut found = vec![];
    for home in homes {
        for app in ["antigravity-cli", "antigravity-acp"] {
            for e in std::fs::read_dir(format!("{home}/{app}/brain/{session}")).into_iter().flatten().flatten() {
                let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path().to_string_lossy().into_owned());
                let kind = name.rsplit_once('.').map(|(_, k)| k.to_ascii_lowercase()).unwrap_or_default();
                if matches!(kind.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
                    found.push((e.metadata().and_then(|m| m.modified()).ok(), name, path));
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, name, path)| (name, path)).collect()
}
/// The one it names last, or the newest.
fn pick<'a>(files: &'a [(String, String)], reply: &str) -> Option<&'a (String, String)> {
    let named = files.iter().filter_map(|f| Some((reply.rfind(&f.0)?, f)));
    named.reduce(|a, b| if b.0 > a.0 { b } else { a }).map(|(_, f)| f).or_else(|| files.first())
}

pub async fn make(app: &Inner, config: Option<&AgentConfig>, wanted: &Wanted, from: Option<&File>) -> Result<File, String> {
    let asked = async {
        let dir = Folder::new(app)?;
        let source = from.map(|f| format!("{}/source.{}", dir.0, f.kind));
        if let (Some(path), Some(from)) = (&source, from) {
            std::fs::write(path, &from.bytes).map_err(|e| e.to_string())?;
        }
        adapter(app, config, &dir, |_| {}, &[])?.stdin(prompt(wanted, source.as_deref())).limit(LIMIT).run().await
    };
    let out = asked.await.map_err(|e| format!("Antigravity couldn't be asked: {e}"))?;
    if out.code == i32::from(SIGNED_OUT) {
        return Err(format!("{} on the board's host.", sign_in(config.and_then(|c| c.command.as_deref()))));
    }
    let turn = turn(&out.stdout);
    let session = match (turn.session, turn.error) {
        (Some(session), None) if out.ok() => session,
        (_, error) => {
            let last = || out.stderr.trim().lines().last().and_then(some).map(|l| head(&l, 300).to_owned());
            return Err(format!("Antigravity failed: {}", error.or_else(last).unwrap_or_else(|| format!("it exited with {}", out.code))));
        }
    };
    let own = format!("{}/.gemini", app.config.home);
    let mut homes = vec![config.and_then(|c| some(&c.config_dir)).map_or_else(|| own.clone(), |d| app.config.expand(&d)), own];
    homes.dedup();
    let files = images_in(&session, &homes);
    let Some((name, path)) = pick(&files, &turn.reply) else {
        let said = if turn.reply.is_empty() { "(nothing)".into() } else { head(&turn.reply, 500).to_owned() };
        return Err(format!("Antigravity made no image. It said: {said}"));
    };
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES as u64) {
        return Err(too_large("image"));
    }
    File::of(read(path, "image", |e| format!("The image couldn't be read: {e}"))?).ok_or_else(|| format!("What Antigravity saved ({name}) isn't an image."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_read_from_what_the_adapter_says() {
        let said = [
            r#"{"method":"thread/started","params":{"thread":{"id":"s-1"}}}"#,
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Here: [a](file:///x/b.png)"}}}"#,
            "not json",
            r#"{"method":"turn/completed","params":{"turn":{"status":"completed"}}}"#,
        ];
        let read = turn(&said.join("\n"));
        assert_eq!(read, Turn { session: Some("s-1".into()), reply: "Here: [a](file:///x/b.png)".into(), error: None });
        let failed = turn(r#"{"method":"turn/completed","params":{"turn":{"status":"failed","error":{"message":"no quota"}}}}"#);
        assert_eq!(failed.error.as_deref(), Some("no quota"));
    }

    #[test]
    fn the_image_it_names_last_is_picked() {
        let files = ["new.png", "b.png", "a.png"].map(|n| (n.to_owned(), format!("/s/{n}")));
        let named = |reply: &str| pick(&files, reply).unwrap().0.clone();
        assert_eq!((named("a.png, then b.png"), named("done")), ("b.png".into(), "new.png".into()));
        assert!(images_in("../x", &["/h".into()]).is_empty());
    }
}
