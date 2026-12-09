//! The `images` server (apps/server/src/images/ImageTools.ts; HE-148, HE-153), defined as a plugin's is
//! ([`McpServers::define`]), so every agent's launch (Claude Code, Codex, an ACP agent) gives it to its runs without
//! knowing of it, and a project turns it off by its name. Offered to the threads that are in a project, but reviews, when
//! there's an Antigravity account to use. Its tools' definitions are huntaway-prompts' `tools.json`.

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use huntaway_agents::json::is_js_space;
use huntaway_board::Fail;
use huntaway_board::attachments::encode_base64;
use huntaway_board::tasks::repo as task_repo;
use huntaway_git::changes::{utf16_len, utf16_slice};
use huntaway_platform::files::error_message;
use huntaway_prompts::texts::server_info::IMAGES_INSTRUCTIONS;
use huntaway_protocol::contracts::{AspectRatio, ProjectImage};
use huntaway_shared::images::IMAGES_SERVER;
use huntaway_store::datadir::attachments::mime;
use huntaway_store::rows::json::TaskKind;
use huntaway_store::rows::task::TaskRow;
use huntaway_store::rows::{run, task};
use serde_json::{Map, Value, json};

use super::{ImageFailed, ImageRequest, ImageSource, Images, StoredImage};
use crate::board::common::{bool_arg, str_arg, told};
use crate::servers::{DefinedServer, McpServers, RegisteredTool, ToolDef};
use crate::tool::{Caller, ToolError, own_thread};

/// The images server's tools, in `tools/list`'s order.
pub const IMAGE_TOOLS: [&str; 5] = [
    "generate_image",
    "edit_image",
    "list_images",
    "get_image",
    "attach_image",
];

/// The most images `list_images` lists.
const LISTED: usize = 50;
/// The largest image an answer shows its agent, in base64: models refuse a larger one, and its whole thread with it.
const MAX_SHOWN: usize = 5 * 1024 * 1024;

fn refuse<A>(message: impl Into<String>) -> Result<A, ToolError> {
    Err(ToolError::other(message))
}

fn text(said: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": said.into() }] })
}

/// A run of white space as one space (`replace(/\s+/g, " ")`).
fn one_line(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if !is_js_space(c) {
            out.push(c);
        } else if !space {
            out.push(' ');
        }
        space = is_js_space(c);
    }
    out
}

/// An image as `list_images` says it: by the caller's own task, or the one whose key is `key`.
fn line(image: &ProjectImage, key: Option<&str>, own: bool) -> String {
    let by = match (&image.task_id, own) {
        (None, _) => "a deleted task",
        (_, true) if image.attached => "your task, attached",
        (_, true) => "your task, not attached",
        _ => key.unwrap_or("another task"),
    };
    let prompt = one_line(&image.prompt);
    let prompt = if utf16_len(&prompt) > 200 {
        format!("{}…", utf16_slice(&prompt, 0, 199))
    } else {
        prompt
    };
    format!(
        "{}  {} ({}, by {by}, {})\n  {prompt}",
        image.id,
        image.title,
        image.name,
        utf16_slice(&image.created_at, 0, 10)
    )
}

/// The caller's project: a run can call a tool it wasn't offered by its name.
fn project_of(task: &TaskRow) -> Result<&str, ToolError> {
    match &task.project_id {
        Some(project) if task.kind != TaskKind::Review => Ok(project),
        _ => refuse(
            "The images tools are for a project's tasks, not a review or a thread in no project.",
        ),
    }
}

/// An image as a tool's answer: the agent sees it (unless it's too large to), with what's said of it.
fn shown(image: &ProjectImage, data: String, said: &[Option<String>]) -> Value {
    let said: Vec<&str> = said.iter().flatten().map(String::as_str).collect();
    let mut content = vec![];
    if data.len() <= MAX_SHOWN {
        content.push(json!({ "type": "image", "data": data, "mimeType": mime(&image.name) }));
    }
    content.push(json!({ "type": "text", "text": said.join("\n") }));
    json!({ "content": content })
}

fn copy_at(path: Option<String>) -> Option<String> {
    path.map(|p| format!("A copy you can use: {p}"))
}

fn image_failed(e: ImageFailed) -> ToolError {
    match e {
        ImageFailed::Reason(reason) => ToolError::other(reason),
        ImageFailed::Board(e) => told(e),
    }
}

/// What a call asks for: its arguments, which passed the tool's schema.
fn request(args: &Map<String, Value>) -> ImageRequest {
    let given = |key| str_arg(args, key).unwrap_or_default().to_owned();
    ImageRequest {
        title: given("title"),
        prompt: given("prompt"),
        aspect_ratio: str_arg(args, "aspect_ratio")
            .and_then(|a| AspectRatio::ALL.into_iter().find(|x| x.as_str() == a)),
        attached: bool_arg(args, "attach") != Some(false),
    }
}

impl Images {
    fn offered(&self, task: &TaskRow) -> Result<bool, Fail> {
        Ok(project_of(task).is_ok() && self.model.available(task)?)
    }

    /// Whether run `id` is offered the server's tools.
    fn offered_run(&self, id: &str) -> Result<bool, Fail> {
        let task = self.board.db.read(|c| match run::get(c, id)? {
            Some(r) => task::get(c, &r.task_id),
            None => Ok(None),
        })?;
        match task {
            Some(task) => self.offered(&task),
            None => Ok(false),
        }
    }

    /// The image, if it's in the caller's project.
    fn own(&self, task: &TaskRow, id: &str) -> Result<ProjectImage, ToolError> {
        let project = project_of(task)?;
        match self.get(id).map_err(told)? {
            Some(image) if image.project_id == project => Ok(image),
            _ => refuse(format!(
                "There's no image {id} in your project's gallery (list_images lists them)."
            )),
        }
    }

    /// A copy of the file in the task's temp folder, which its agent reads and copies from without asking. Its path, or
    /// None.
    fn copied(&self, task: &TaskRow, image: &ProjectImage, bytes: &[u8]) -> Option<String> {
        let dir = format!("{}/images", self.tmp.ensure(Self::tmp_owner(task))?);
        let path = format!("{dir}/{}-{}", utf16_slice(&image.id, 0, 8), image.name);
        let copied = std::fs::create_dir_all(&dir)
            .map_err(|e| error_message("makeDirectory", &dir, &e))
            .and_then(|()| {
                std::fs::write(&path, bytes).map_err(|e| error_message("writeFile", &path, &e))
            });
        match copied {
            Ok(()) => Some(path),
            Err(why) => {
                tracing::warn!(
                    module = "images",
                    "image {}: copying it for task {}: {why}",
                    image.id,
                    task.id
                );
                None
            }
        }
    }

    fn present(&self, task: &TaskRow, made: &StoredImage) -> Value {
        let image = &made.image;
        let attached = if image.attached {
            " and attached to your task"
        } else {
            ""
        };
        shown(
            image,
            encode_base64(&made.bytes),
            &[
                Some(format!(
                    "Image {} is in the project's gallery{attached}. The user sees it in your thread, in place of this call.",
                    image.id
                )),
                copy_at(self.copied(task, image, &made.bytes)),
                // How the thread finds the image (`generatedImage`), and what keeps its file for the thread.
                Some(format!("(Kept as {}.)", made.path)),
            ],
        )
    }

    fn listed(&self, task: &TaskRow) -> Result<Value, ToolError> {
        let all = self.list(project_of(task)?).map_err(told)?;
        if all.is_empty() {
            return Ok(text("The project's gallery has no images yet."));
        }
        let listed = &all[..all.len().min(LISTED)];
        let ids: Vec<String> = listed.iter().filter_map(|i| i.task_id.clone()).collect();
        let keys: HashMap<String, String> = self
            .board
            .db
            .read(|c| task_repo::get_many(c, &ids))
            .map_err(told)?
            .into_iter()
            .map(|t| (t.id, t.key))
            .collect();
        let mut lines: Vec<String> = listed
            .iter()
            .map(|i| {
                let by = i.task_id.as_ref();
                let key = by.and_then(|id| keys.get(id));
                line(i, key.map(String::as_str), by == Some(&task.id))
            })
            .collect();
        if all.len() > LISTED {
            lines.push(format!("(The newest {LISTED} of {}.)", all.len()));
        }
        Ok(text(lines.join("\n")))
    }

    /// A call to `tool`, its arguments checked.
    pub async fn call(
        &self,
        tool: &str,
        args: &Map<String, Value>,
        caller: &Caller,
    ) -> Result<Value, ToolError> {
        let (_, task) = own_thread(caller, tool)?;
        let id = str_arg(args, "id");
        match tool {
            "generate_image" => {
                project_of(task)?;
                let made = self
                    .generate(task, &request(args))
                    .await
                    .map_err(image_failed)?;
                Ok(self.present(task, &made))
            }
            "edit_image" => {
                project_of(task)?;
                let source = match (id, str_arg(args, "path")) {
                    (Some(_), Some(_)) => {
                        return refuse(
                            "Give either id (an image in the project's gallery) or path (a local image file), not both.",
                        );
                    }
                    (Some(id), None) => ImageSource::Gallery(id.to_owned()),
                    (None, Some(path)) => ImageSource::File(path.to_owned()),
                    (None, None) => {
                        return refuse(
                            "Give either id (an image in the project's gallery) or path (a local image file).",
                        );
                    }
                };
                let made = self
                    .edit(task, &source, &request(args))
                    .await
                    .map_err(image_failed)?;
                Ok(self.present(task, &made))
            }
            "list_images" => self.listed(task),
            "get_image" => {
                let id = id.unwrap_or_default();
                let image = self.own(task, id)?;
                let Some(bytes) = self.file(&image).map_err(told)? else {
                    return refuse(format!("The file of image {id} is gone."));
                };
                let copy = self.copied(task, &image, &bytes);
                Ok(shown(
                    &image,
                    encode_base64(&bytes),
                    &[
                        Some(format!("{}: {}", image.title, image.prompt)),
                        copy_at(copy),
                    ],
                ))
            }
            "attach_image" => {
                let id = id.unwrap_or_default();
                let image = self.own(task, id)?;
                if image.task_id.as_ref() != Some(&task.id) {
                    return refuse(
                        "An image is attached only to the task that generated it, and that isn't yours.",
                    );
                }
                let attached = bool_arg(args, "attached") != Some(false);
                match self.attach(id, attached) {
                    Ok(_) => Ok(text(if attached {
                        "It's attached to your task."
                    } else {
                        "It's off your task, and still in the gallery."
                    })),
                    Err(Fail::Error(_)) => refuse(format!("Image {id} is gone.")),
                    Err(e) => Err(told(e)),
                }
            }
            _ => Err(ToolError::defect(format!("no images tool {tool}"))),
        }
    }
}

/// The server as it's defined: what it says of itself, and whom it's offered to.
struct Defined(Arc<Images>);

/// What the board couldn't find out is logged, and counts as no.
fn or_no(asked: Result<bool, Fail>) -> bool {
    asked.unwrap_or_else(|e| {
        tracing::warn!(module = "images", "images: {e:?}");
        false
    })
}

impl DefinedServer for Defined {
    fn title(&self) -> &str {
        "huntaway-images"
    }

    fn instructions(&self, run: &str) -> BoxFuture<'static, Option<String>> {
        let yes = or_no(self.0.offered_run(run));
        Box::pin(async move { yes.then(|| IMAGES_INSTRUCTIONS.to_owned()) })
    }

    fn offers(&self, run: &str, _tool: &str) -> BoxFuture<'static, bool> {
        let yes = or_no(self.0.offered_run(run));
        Box::pin(async move { yes })
    }

    // Its tools write only the gallery and the task's temp folder.
    fn pre_approved(&self) -> bool {
        true
    }

    fn max_request_bytes(&self) -> usize {
        1024 * 1024
    }
}

/// Defines the `images` server, with its tools, on `servers`: after the plugins', as launches list them in that order.
pub fn register(servers: &McpServers, images: &Arc<Images>) {
    let asked = images.clone();
    servers.serve_when(
        IMAGES_SERVER,
        Arc::new(move || {
            let installed = or_no(asked.model.installed());
            Box::pin(async move { installed })
        }),
    );
    servers.define(IMAGES_SERVER, Arc::new(Defined(images.clone())));
    let tools = IMAGE_TOOLS
        .iter()
        .filter_map(|name| {
            let def = ToolDef::built_in(IMAGES_SERVER, name)?;
            let images = images.clone();
            Some(RegisteredTool::new(def, move |args, caller| {
                let images = images.clone();
                async move { images.call(name, &args, &caller).await }
            }))
        })
        .collect();
    servers.add(IMAGES_SERVER, tools);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_an_image_on_two_lines_with_whose_it_is() {
        let image = ProjectImage {
            id: "ab".repeat(16),
            project_id: "p".into(),
            task_id: Some("t".into()),
            attached: true,
            title: "Barn".into(),
            prompt: format!("a\n\n red  {}", "x".repeat(300)),
            aspect_ratio: None,
            name: "barn.jpg".into(),
            size: 3,
            created_at: "2026-09-01T00:00:00.000Z".into(),
        };
        let said = line(&image, None, true);
        let (first, second) = said.split_once('\n').unwrap();
        assert_eq!(
            first,
            format!(
                "{}  Barn (barn.jpg, by your task, attached, 2026-09-01)",
                image.id
            )
        );
        assert_eq!(second, format!("  a red {}…", "x".repeat(193)));
        assert!(line(&image, None, false).contains("by another task,"));
        assert!(line(&image, Some("HE-1"), false).contains("by HE-1,"));
        let gone = ProjectImage {
            task_id: None,
            ..image
        };
        assert!(line(&gone, None, false).contains("by a deleted task,"));
    }

    #[test]
    fn an_image_too_large_for_a_model_is_only_told_of() {
        let image = ProjectImage {
            id: "a".into(),
            project_id: "p".into(),
            task_id: None,
            attached: false,
            title: "T".into(),
            prompt: "P".into(),
            aspect_ratio: None,
            name: "t.png".into(),
            size: 1,
            created_at: String::new(),
        };
        let said = [Some("said".to_owned()), None];
        let small = shown(&image, "x".repeat(MAX_SHOWN), &said);
        assert_eq!(small["content"][0]["mimeType"], "image/png");
        assert_eq!(
            shown(&image, "x".repeat(MAX_SHOWN + 1), &said),
            text("said")
        );
    }
}
