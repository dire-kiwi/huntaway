//! The images agents generate or edit (apps/server/src/images/Images.ts; HE-148, HE-153, docs/plan/07-agents.md,
//! Generated images): each kept as an attachment, in its project's gallery (`project_images`), and attached to the task
//! that made it unless the agent says not to.
//!
//! - [`Images`]: the gallery, over the board's attachments, and what an edit starts from.
//! - [`model`]: an image from an Antigravity account, and [`antigravity`]: what that is made of.
//! - [`tools`]: the `images` MCP server.

pub mod antigravity;
pub mod model;
pub mod tools;

use std::path::Path;
use std::sync::Arc;

use huntaway_agents::json::js_trim;
use huntaway_board::attachments::decode_strict_base64;
use huntaway_board::{Areas, Fail, now};
use huntaway_platform::files::{error_message, resolve};
use huntaway_protocol::contracts::{AspectRatio, ProjectImage};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::task_tmp::TaskTmp;
use huntaway_store::datadir::attachments::MAX_BYTES;
use huntaway_store::rows::image::{self, ImageRow};
use huntaway_store::rows::json::TaskKind;
use huntaway_store::rows::project;
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};

use antigravity::image_extension;
use model::{ImageBytes, ImageModel};

/// Why an image wasn't made.
#[derive(Debug, Clone, PartialEq)]
pub enum ImageFailed {
    /// What the agent is told (`ImageFailed.reason`).
    Reason(String),
    /// The board failed.
    Board(Fail),
}

impl From<Fail> for ImageFailed {
    fn from(e: Fail) -> Self {
        ImageFailed::Board(e)
    }
}

fn failed<A>(reason: impl Into<String>) -> Result<A, ImageFailed> {
    Err(ImageFailed::Reason(reason.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRequest {
    pub title: String,
    pub prompt: String,
    pub aspect_ratio: Option<AspectRatio>,
    pub attached: bool,
}

/// What [`Images::edit`] starts from: an image in the project's gallery, by its id, or a local file the task may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    Gallery(String),
    File(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredImage {
    pub image: ProjectImage,
    pub path: String,
    pub bytes: Vec<u8>,
}

/// The images' area.
pub struct Images {
    board: Arc<Areas>,
    pub model: ImageModel,
    tmp: TaskTmp,
}

fn wire(r: ImageRow) -> Result<ProjectImage, Fail> {
    let aspect_ratio = match &r.aspect_ratio {
        None => None,
        Some(a) => Some(
            AspectRatio::ALL
                .into_iter()
                .find(|x| x.as_str() == a)
                .ok_or_else(|| Fail::Defect(format!("database: no aspect ratio {a}")))?,
        ),
    };
    Ok(ProjectImage {
        id: r.id,
        project_id: r.project_id,
        task_id: r.task_id,
        attached: r.attached,
        title: r.title,
        prompt: r.prompt,
        aspect_ratio,
        name: r.name,
        size: r.size,
        created_at: r.created_at,
    })
}

/// The file an image titled `title` is kept in, but for its extension.
fn file_name(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name
        .strip_suffix('-')
        .unwrap_or(&name)
        .chars()
        .take(60)
        .collect();
    if name.is_empty() {
        "image".into()
    } else {
        name
    }
}

/// Whether `target` is `root` or in it, both real paths.
fn inside(root: &Path, target: &Path) -> bool {
    target
        .strip_prefix(root)
        .is_ok_and(|rel| !rel.to_string_lossy().starts_with(".."))
}

fn changed(project: &str) -> [(String, Value); 1] {
    [("project_id".to_owned(), json!(project))]
}

const NO_PROJECT: &str =
    "Images are kept in a project's gallery, and this thread is in no project.";

impl Images {
    pub fn new(board: Arc<Areas>, model: ImageModel, tmp: TaskTmp) -> Images {
        Images { board, model, tmp }
    }

    /// A project's gallery, the newest first.
    pub fn list(&self, project: &str) -> Result<Vec<ProjectImage>, Fail> {
        let rows = self.board.db.read(|c| image::list(c, project))?;
        rows.into_iter().map(wire).collect()
    }

    /// The images attached to a task, the newest first.
    pub fn of_task(&self, task: &str) -> Result<Vec<ProjectImage>, Fail> {
        let rows = self.board.db.read(|c| image::of_task(c, task))?;
        rows.into_iter().map(wire).collect()
    }

    /// An image, if it's there.
    pub fn get(&self, id: &str) -> Result<Option<ProjectImage>, Fail> {
        self.board
            .db
            .read(|c| image::get(c, id))?
            .map(wire)
            .transpose()
    }

    /// Keeps an image that was made: its file, its row in the gallery.
    fn keep(
        &self,
        task: &TaskRow,
        project: &str,
        request: &ImageRequest,
        made: ImageBytes,
    ) -> Result<StoredImage, ImageFailed> {
        let name = format!("{}.{}", file_name(&request.title), made.extension);
        let kept = match self.board.attachments_save(&name, &made.bytes) {
            Ok(a) => a,
            Err(Fail::Error(RpcError::Invalid { reason, .. })) => return failed(reason),
            Err(e) => return Err(e.into()),
        };
        let image = ProjectImage {
            id: kept.id,
            project_id: project.to_owned(),
            task_id: Some(task.id.clone()),
            attached: request.attached,
            title: js_trim(&request.title).to_owned(),
            prompt: request.prompt.clone(),
            aspect_ratio: request.aspect_ratio,
            name: kept.name,
            size: kept.size,
            created_at: now(),
        };
        self.board.db.tx(|tx| {
            image::insert(
                tx,
                &ImageRow {
                    id: image.id.clone(),
                    project_id: image.project_id.clone(),
                    task_id: image.task_id.clone(),
                    attached: image.attached,
                    title: image.title.clone(),
                    prompt: image.prompt.clone(),
                    aspect_ratio: image.aspect_ratio.map(|a| a.as_str().to_owned()),
                    name: image.name.clone(),
                    size: image.size,
                    created_at: image.created_at.clone(),
                },
            )?;
            tx.emit("images", changed(project));
            Ok::<_, Fail>(())
        })?;
        Ok(StoredImage {
            image,
            path: kept.path,
            bytes: made.bytes,
        })
    }

    /// An image's file, or None when it's gone.
    fn file(&self, image: &ProjectImage) -> Result<Option<Vec<u8>>, Fail> {
        match self.board.attachments_get(&image.id, &image.name) {
            Ok(file) => Ok(Some(decode_strict_base64(&file.data)?)),
            Err(Fail::Error(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The task whose temp folder `task`'s agent uses.
    fn tmp_owner(task: &TaskRow) -> &str {
        let review_of = (task.kind == TaskKind::Review)
            .then_some(task.parent_id.as_deref())
            .flatten();
        huntaway_runs::task_tmp::owner(&task.id, review_of)
    }

    /// Reads and validates the source image for [`Images::edit`], keeping `File` paths within the task's own folders.
    fn read_source(
        &self,
        task: &TaskRow,
        project: &str,
        source: &ImageSource,
    ) -> Result<ImageBytes, ImageFailed> {
        let given = match source {
            ImageSource::File(path) => path,
            ImageSource::Gallery(id) => {
                let Some(existing) = self.get(id)?.filter(|i| i.project_id == project) else {
                    return failed(format!(
                        "There's no image {id} in your project's gallery (list_images lists them)."
                    ));
                };
                let Some(bytes) = self.file(&existing)? else {
                    return failed(format!("The file of image {id} is gone."));
                };
                let Some(extension) = image_extension(&bytes) else {
                    return failed(format!(
                        "Image {id} isn't a supported image (PNG, JPEG, WebP or GIF)."
                    ));
                };
                return Ok(ImageBytes { bytes, extension });
            }
        };
        let repo = self
            .board
            .db
            .read(|c| project::get(c, project))
            .map_err(Fail::from)?
            .map(|p| p.repo_path);
        let workspace = task.worktree_path.clone().or(repo);
        let candidate = if given.starts_with('/') {
            given.clone()
        } else {
            match &workspace {
                None => return failed("Relative image paths need a task workspace."),
                Some(w) => resolve(&format!("{w}/{given}")),
            }
        };
        let cant_read = |method: &str, path: &str, e: &std::io::Error| {
            ImageFailed::Reason(format!(
                "Can't read image at {given}: {}",
                error_message(method, path, e)
            ))
        };
        let target = std::fs::canonicalize(resolve(&candidate))
            .map_err(|e| cant_read("realPath", &candidate, &e))?;
        let at = target.to_string_lossy();
        let mut allowed: Vec<_> = workspace.iter().map(Into::into).collect();
        allowed.push(self.tmp.dir(Self::tmp_owner(task)).into());
        allowed.push(self.board.data.documents(&task.id));
        allowed.extend(self.board.attachments_dirs_for(&task.id, "")?);
        if !allowed
            .iter()
            .filter_map(|dir| std::fs::canonicalize(dir).ok())
            .any(|root| inside(&root, &target))
        {
            return failed(
                "Image path must be inside your workspace, temp folder, or task attachments (or pass a gallery image id).",
            );
        }
        let info = std::fs::metadata(&target).map_err(|e| cant_read("stat", &at, &e))?;
        if !info.is_file() {
            return failed(format!("{given} isn't a file."));
        }
        if info.len() > MAX_BYTES as u64 {
            return failed(format!(
                "The source image is larger than {} MB.",
                MAX_BYTES / 1024 / 1024
            ));
        }
        let bytes = std::fs::read(&target).map_err(|e| cant_read("readFile", &at, &e))?;
        let Some(extension) = image_extension(&bytes) else {
            return failed(format!(
                "{given} isn't a supported image (PNG, JPEG, WebP or GIF)."
            ));
        };
        Ok(ImageBytes { bytes, extension })
    }

    /// Generates an image for `task`, in its project's gallery: refused for a task in no project.
    pub async fn generate(
        &self,
        task: &TaskRow,
        request: &ImageRequest,
    ) -> Result<StoredImage, ImageFailed> {
        let Some(project) = &task.project_id else {
            return failed(NO_PROJECT);
        };
        let made = self
            .model
            .make(task, &request.prompt, request.aspect_ratio, None)
            .await?;
        self.keep(task, project, request, made)
    }

    /// Edits an existing image for `task`, saving the edited image as a new entry in its project's gallery (HE-153).
    pub async fn edit(
        &self,
        task: &TaskRow,
        source: &ImageSource,
        request: &ImageRequest,
    ) -> Result<StoredImage, ImageFailed> {
        let Some(project) = &task.project_id else {
            return failed(NO_PROJECT);
        };
        let source = self.read_source(task, project, source)?;
        let made = self
            .model
            .make(task, &request.prompt, request.aspect_ratio, Some(&source))
            .await?;
        self.keep(task, project, request, made)
    }

    /// Attaches an image to the task that generated it, or takes it off.
    pub fn attach(&self, id: &str, attached: bool) -> Result<ProjectImage, Fail> {
        self.board.db.tx(|tx| {
            let found = image::get(tx, id)?.ok_or_else(|| RpcError::not_found("image", id))?;
            let was = wire(found)?;
            if was.attached != attached {
                image::attach(tx, id, attached)?;
                tx.emit("images", changed(&was.project_id));
            }
            Ok(ProjectImage { attached, ..was })
        })
    }

    /// Takes an image out of its gallery. Its file goes once no thread refers to it either
    /// ([`Areas::attachments_prune`]).
    pub fn remove(&self, id: &str) -> Result<(), Fail> {
        self.board.db.tx(|tx| {
            let found = image::get(tx, id)?.ok_or_else(|| RpcError::not_found("image", id))?;
            image::delete(tx, id)?;
            tx.emit("images", changed(&found.project_id));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_after_the_images_title() {
        assert_eq!(file_name("  A red Barn! "), "a-red-barn");
        assert_eq!(file_name("--x__y--"), "x-y");
        assert_eq!(file_name("日本"), "image");
        assert_eq!(file_name(&"ab ".repeat(40)).len(), 60);
    }

    #[test]
    fn a_path_is_in_a_folder_by_its_parts() {
        let is = |root: &str, target: &str| inside(Path::new(root), Path::new(target));
        assert!(is("/a/b", "/a/b"));
        assert!(is("/a/b", "/a/b/c.png"));
        assert!(is("/", "/a"));
        assert!(!is("/a/b", "/a/bc"));
        assert!(!is("/a/b", "/a"));
    }
}
