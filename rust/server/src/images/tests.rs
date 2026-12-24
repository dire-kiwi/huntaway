use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::testing::{Board, board_with, script};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage";

/// A board whose Codex answers with an image, or with what `result` says instead.
async fn with_codex(item: &str) -> (Board, Task) {
    let item = item.to_owned();
    let b = board_with(move |c| {
        c.codex_bin = format!("{}/codex", c.home);
        std::fs::create_dir_all(&c.home).unwrap();
        c.tmp_dir = c.home.clone();
        let asked = format!("{}/asked", c.home);
        script(
            &c.codex_bin,
            &format!(
                r#"#!/bin/sh
while read -r line; do
  printf '%s\n' "$line" >> {asked}
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *thread/start*) echo '{{"id":'$id',"result":{{"thread":{{"id":"t1"}}}}}}';;
    *turn/start*) echo '{{"id":'$id',"result":{{}}}}'
      echo '{{"method":"item/completed","params":{{"threadId":"t1","item":{item}}}}}'
      echo '{{"method":"turn/completed","params":{{"threadId":"t1","turn":{{"status":"completed"}}}}}}';;
    *'"id"'*) echo '{{"id":'$id',"result":{{}}}}';;
  esac
done"#
            ),
        );
        std::fs::set_permissions(&c.codex_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    })
    .await;
    let new = NewProject { profile_id: "p".into(), name: Some("Code".into()), repo_path: format!("{}/code", b.config.home), ..NewProject::default() };
    let project = projects::create(&b, &new).await.unwrap().id;
    let task = serde_json::from_value(json!({"project_id": project, "title": "Draw it"})).unwrap();
    let task = crate::tasks::create(&b, &task, &crate::platform::changes::Actor::User).await.unwrap();
    (b, task)
}
fn wanted(source: Option<Source>) -> Wanted {
    Wanted { title: "A red Fox!".into(), prompt: "a fox".into(), aspect: Some(AspectRatio::N169), attached: true, generator: None, source }
}

#[tokio::test]
async fn an_image_is_made_and_kept_in_the_gallery() {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    let (b, task) = with_codex(&format!(r#"{{"type":"imageGeneration","status":"completed","result":"{data}"}}"#)).await;
    assert!(installed(&b));
    let made = make(&b, &task, wanted(None)).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((made.image.name.as_str(), made.bytes.as_slice()), ("a-red-fox.png", PNG));
    let project = task.project_id.clone().unwrap();
    assert_eq!(b.read(|t| list(t, &project)).unwrap(), std::slice::from_ref(&made.image));
    let asked = std::fs::read_to_string(format!("{}/asked", b.config.home)).unwrap();
    assert!(asked.contains("Aspect ratio: 16:9.") && asked.contains("<image_description>\\na fox\\n</image_description>"));

    // Another from it, and from a file, which has to be the task's.
    let edited = make(&b, &task, wanted(Some(Source::Gallery(made.image.id.clone())))).await.unwrap_or_else(|e| panic!("{e}"));
    assert_ne!(edited.image.id, made.image.id);
    assert!(std::fs::read_to_string(format!("{}/asked", b.config.home)).unwrap().contains("localImage"));
    std::fs::write(format!("{}/mine.png", b.config.home), PNG).unwrap();
    let outside = make(&b, &task, wanted(Some(Source::File("../mine.png".into())))).await.err().unwrap();
    assert!(outside.starts_with("Image path must be inside your workspace"), "{outside}");
    std::fs::write(format!("{}/code/notes.png", b.config.home), "text").unwrap();
    let text = make(&b, &task, wanted(Some(Source::File("notes.png".into())))).await.err().unwrap();
    assert_eq!(text, "notes.png isn't a supported image (PNG, JPEG, WebP or GIF).");

    assert!(!attach(&b, &made.image.id, false).unwrap().attached);
    assert_eq!(b.read(|t| of_task(t, &task.id)).unwrap().len(), 1);
    remove(&b, &made.image.id).unwrap();
    assert_eq!(remove(&b, &made.image.id).unwrap_err().text(), format!("image {} not found", made.image.id));
}

#[tokio::test]
async fn why_there_is_no_image() {
    let (b, task) = with_codex(r#"{"type":"agentMessage","text":"I would rather not"}"#).await;
    assert_eq!(make(&b, &task, wanted(None)).await.err().unwrap(), "Codex made no image. It said: I would rather not");
    let antigravity = Wanted { generator: Some(ImageGenerator::Antigravity), ..wanted(None) };
    assert_eq!(make(&b, &task, antigravity).await.err().unwrap(), "This host has no Antigravity CLI (agy) to generate images with.");
    let lost = Task { project_id: None, ..task };
    assert!(make(&b, &lost, wanted(None)).await.err().unwrap().contains("this thread is in no project"));
}
