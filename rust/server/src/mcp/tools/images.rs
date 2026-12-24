//! The images server's tools: images made and changed for a task, and its project's gallery.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::given;
use crate::app::App;
use crate::contract::types::{AspectRatio, ImageGenerator, ProjectImage, Task};
use crate::images::{self, Source, Wanted};
use crate::mcp::{Caller, Told, Tool, no, text_content};
use crate::platform::text::clip;
use crate::tasks::{attachments, repo, tmp};
use crate::warn;

const LISTED: usize = 50;
/// More than that isn't put in an answer.
const MAX_SHOWN: usize = 5 << 20;

fn line(image: &ProjectImage, keys: &HashMap<String, String>, task: &str) -> String {
    let by = match image.task_id.as_deref() {
        None => "a deleted task",
        Some(id) if id == task => &format!("your task, {}attached", if image.attached { "" } else { "not " }),
        Some(id) => keys.get(id).map_or("another task", String::as_str),
    };
    let prompt = image.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let day = image.created_at.get(..10).unwrap_or_default();
    format!("{}  {} ({}, by {by}, {day})\n  {}", image.id, image.title, image.name, clip(&prompt, 200))
}
fn list(app: &App, project: &str, task: &str) -> Told<Value> {
    let (all, keys) = app.read(|t| {
        let all = images::list(t, project)?;
        let mut keys = HashMap::new();
        for id in all.iter().take(LISTED).filter_map(|i| i.task_id.clone()) {
            if let Some(task) = repo::get(t, &id)? {
                keys.insert(id, task.key);
            }
        }
        Ok((all, keys))
    })?;
    if all.is_empty() {
        return Ok(text_content("The project's gallery has no images yet.", false));
    }
    let mut lines: Vec<String> = all.iter().take(LISTED).map(|i| line(i, &keys, task)).collect();
    if all.len() > LISTED {
        lines.push(format!("(The newest {LISTED} of {}.)", all.len()));
    }
    Ok(text_content(lines.join("\n"), false))
}

fn shown(app: &App, task: &Task, image: &ProjectImage, bytes: &[u8], first: String, last: Option<String>) -> Value {
    let copy = tmp::ensure(app, task).and_then(|dir| {
        let path = format!("{dir}/images/{}-{}", &image.id[..8], image.name);
        let copied = std::fs::create_dir_all(format!("{dir}/images")).and_then(|()| std::fs::write(&path, bytes));
        copied.map_err(|e| warn!("images", "image {}: copying it for task {}: {e}", image.id, task.id)).ok()?;
        Some(format!("A copy you can use: {path}"))
    });
    let said = [Some(first), copy, last].into_iter().flatten().collect::<Vec<_>>().join("\n");
    let mut content = text_content(said, false);
    let data = STANDARD.encode(bytes);
    if data.len() <= MAX_SHOWN
        && let Some(all) = content["content"].as_array_mut()
    {
        all.insert(0, json!({"type": "image", "data": data, "mimeType": attachments::mime(&image.name)}));
    }
    content
}
async fn make(app: &App, task: &Task, args: &Value, source: Option<Source>) -> Told<Value> {
    let wanted = Wanted {
        title: given(args, "title").unwrap_or_default().to_owned(),
        prompt: given(args, "prompt").unwrap_or_default().to_owned(),
        aspect: given(args, "aspect_ratio").and_then(AspectRatio::read),
        attached: args["attach"] != false,
        generator: given(args, "generator").and_then(ImageGenerator::read),
        source,
    };
    let to = if wanted.attached { " and attached to your task" } else { "" };
    let made = images::make(app, task, wanted).await.map_err(no)?;
    let first = format!("Image {} is in the project's gallery{to}. The user sees it in your thread, in place of this call.", made.image.id);
    Ok(shown(app, task, &made.image, &made.bytes, first, Some(format!("(Kept as {}.)", made.path))))
}

pub async fn run(app: &App, tool: &Tool, args: &Value, caller: &Caller) -> Told<Value> {
    let (_, task) = caller.local(&tool.name)?;
    let Some(project) = task.project_id.as_deref().filter(|_| images::is_for(task)) else {
        return Err(no("The images tools are for a project's tasks, not a review or a thread in no project."));
    };
    let id = args["id"].as_str();
    let own = || {
        let id = id.unwrap_or_default();
        let found = app.read(|t| images::find(t, id))?.filter(|i| i.project_id == project);
        found.ok_or_else(|| no(format!("There's no image {id} in your project's gallery (list_images lists them).")))
    };
    match tool.name.as_str() {
        "generate_image" => make(app, task, args, None).await,
        "edit_image" => {
            let source = match (id, args["path"].as_str()) {
                (Some(_), Some(_)) => return Err(no("Give either id (an image in the project's gallery) or path (a local image file), not both.")),
                (Some(id), None) => Source::Gallery(id.into()),
                (None, Some(path)) => Source::File(path.into()),
                (None, None) => return Err(no("Give either id (an image in the project's gallery) or path (a local image file).")),
            };
            make(app, task, args, Some(source)).await
        }
        "list_images" => list(app, project, &task.id),
        "get_image" => {
            let image = own()?;
            let bytes = attachments::read(app, &image.id, &image.name).map_err(|_| no(format!("The file of image {} is gone.", image.id)))?;
            Ok(shown(app, task, &image, &bytes, format!("{}: {}", image.title, image.prompt), None))
        }
        _ => {
            let image = own()?;
            if image.task_id.as_ref() != Some(&task.id) {
                return Err(no("An image is attached only to the task that generated it, and that isn't yours."));
            }
            let attached = args["attached"] != false;
            images::attach(app, &image.id, attached).map_err(|_| no(format!("Image {} is gone.", image.id)))?;
            Ok(text_content(if attached { "It's attached to your task." } else { "It's off your task, and still in the gallery." }, false))
        }
    }
}
