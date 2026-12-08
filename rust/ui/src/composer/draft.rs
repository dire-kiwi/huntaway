//! A task's draft (state/drafts.ts's `composerDraftAtom` and @huntaway/client's `sendMessage`): what's written to its
//! agent and not sent, with the files attached, kept in the page's storage under `ia.composer.draft.<host>:<task>` as
//! the React app keeps it. One per task for the page's life, shared by every composer showing the task, so a send or
//! an upload outlives the composer that started it and takes only what it sent off the draft.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{App, AppContext as _, Context, Entity, Image, ImageFormat};
use huntaway_client::Client;
use huntaway_client::storage::{AttachmentRef, ComposerDraft, Store, composer_draft};
use serde_json::{Value, json};

use super::model;
use crate::new_task::PickedFile;
use crate::task::model::error_text;

thread_local! {
    static DRAFTS: RefCell<HashMap<String, Entity<Draft>>> = RefCell::default();
    /// Pictures this page has uploaded or fetched, by host and attachment id (an attachment never changes).
    static IMAGES: RefCell<HashMap<(String, String), Arc<Image>>> = RefCell::default();
}

/// A message to send: what goes to the agent (`body`, the text with its comments and files), the text as typed and the
/// files, which come off the draft once it has gone, and whether it waits for the agent's turn to end (`queue`).
pub struct Outgoing {
    pub body: String,
    pub sent: String,
    pub files: Vec<AttachmentRef>,
    pub queue: bool,
}

/// A file being uploaded: its key and name.
#[derive(Clone, Debug)]
pub struct Pending {
    pub key: u64,
    pub name: String,
}

pub struct Draft {
    host: String,
    task_id: String,
    store: Store,
    pub text: String,
    pub files: Vec<AttachmentRef>,
    pub pending: Vec<Pending>,
    next: u64,
    pub attach_err: Option<String>,
    /// Messages being sent now: the composer shows the send under way while there are any.
    pub sending: usize,
    pub send_err: Option<String>,
    pub unqueue_err: Option<String>,
    /// The page's storage refused the draft (full): it's kept on the page only, and the composer says so.
    pub unsaved: bool,
}

/// The task's draft, read from `store` the first time it's asked for on this page.
pub fn draft_of(host: &str, task_id: &str, store: &Store, cx: &mut App) -> Entity<Draft> {
    let key = composer_draft(host, task_id).key;
    if let Some(d) = DRAFTS.with(|m| m.borrow().get(&key).cloned()) {
        return d;
    }
    let saved = composer_draft(host, task_id).get(store);
    let draft = cx.new(|_| Draft {
        host: host.into(),
        task_id: task_id.into(),
        store: store.clone(),
        text: saved.as_ref().map(|d| d.text.clone()).unwrap_or_default(),
        files: saved.and_then(|d| d.files).unwrap_or_default(),
        pending: vec![],
        next: 0,
        attach_err: None,
        sending: 0,
        send_err: None,
        unqueue_err: None,
        unsaved: false,
    });
    DRAFTS.with(|m| m.borrow_mut().insert(key, draft.clone()));
    draft
}

/// A picture of an attachment on `host`, if this page has it.
pub fn image(host: &str, id: &str) -> Option<Arc<Image>> {
    IMAGES.with(|m| m.borrow().get(&(host.into(), id.into())).cloned())
}

pub fn image_format(name: &str) -> Option<ImageFormat> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        _ => return None,
    })
}

pub fn keep_image(host: &str, id: &str, name: &str, bytes: Vec<u8>) {
    if let Some(format) = image_format(name) {
        let img = Arc::new(Image::from_bytes(format, bytes));
        IMAGES.with(|m| m.borrow_mut().insert((host.into(), id.into()), img));
    }
}

/// Fetches a picture attached on `host` (`attachments.get`) unless this page has it; `done` once it's in.
pub fn fetch_image(
    client: &Client,
    host: &str,
    file: &AttachmentRef,
    cx: &mut App,
    done: impl FnOnce(&mut App) + 'static,
) {
    if image(host, &file.id).is_some() {
        return;
    }
    let call = client.call(
        host,
        "attachments.get",
        json!({ "id": file.id, "name": file.name }),
    );
    let (host, file) = (host.to_string(), file.clone());
    cx.spawn(async move |cx| {
        let Ok(a) = call.await else { return };
        let Some(bytes) = a["data"]
            .as_str()
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
        else {
            return;
        };
        keep_image(&host, &file.id, &file.name, bytes);
        cx.update(done);
    })
    .detach();
}

impl Draft {
    /// Keeps the draft in the page's storage (none when it's empty), noting whether the storage took it.
    fn save(&mut self) {
        let d = model::stored(ComposerDraft {
            text: self.text.clone(),
            // As the React app writes it: the files always, `[]` for none.
            files: Some(self.files.clone()),
        });
        let key = composer_draft(&self.host, &self.task_id);
        self.unsaved = !match d {
            Some(d) => key.try_set(&self.store, &Some(d)),
            None => key.try_clear(&self.store),
        };
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.text != text {
            self.text = text.to_string();
            self.save();
            cx.notify();
        }
    }

    /// `text` and `files` in front of what's in the draft (a message rewound to, Rewind.tsx's `rewound`).
    pub fn put_in_front(&mut self, text: &str, files: Vec<AttachmentRef>, cx: &mut Context<Self>) {
        self.text = if self.text.trim().is_empty() {
            text.to_string()
        } else {
            format!("{text}\n\n{}", self.text)
        };
        self.files = files.into_iter().chain(self.files.drain(..)).collect();
        self.save();
        cx.notify();
    }

    pub fn uploading(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Something to send besides the text: a file attached or uploading.
    pub fn has_files(&self) -> bool {
        !self.files.is_empty() || !self.pending.is_empty()
    }

    /// Attaches `picked`: each uploaded to the host at once (`attachments.upload`), kept in the draft once it's there.
    pub fn add(
        &mut self,
        client: &Client,
        picked: Vec<PickedFile>,
        now_ms: i64,
        cx: &mut Context<Self>,
    ) {
        if picked.is_empty() {
            return;
        }
        self.attach_err = None;
        for file in picked {
            let name = model::file_name(&file.name, now_ms);
            if file.data.len() > model::MAX_ATTACHMENT_BYTES {
                self.attach_err = Some(format!(
                    "{name} is larger than {} MB",
                    model::MAX_ATTACHMENT_BYTES >> 20
                ));
                continue;
            }
            self.next += 1;
            let key = self.next;
            self.pending.push(Pending {
                key,
                name: name.clone(),
            });
            let data = base64::engine::general_purpose::STANDARD.encode(&file.data);
            let (client, host) = (client.clone(), self.host.clone());
            let bytes = file.data;
            cx.spawn(async move |this, cx| {
                let r = client
                    .mutate(
                        &host,
                        "attachments.upload",
                        json!({ "name": name, "data": data }),
                    )
                    .await;
                let _ = this.update(cx, |d, cx| {
                    // Removed while it uploaded: dropped.
                    let Some(at) = d.pending.iter().position(|p| p.key == key) else {
                        return;
                    };
                    d.pending.remove(at);
                    match r.map(serde_json::from_value::<AttachmentRef>) {
                        Ok(Ok(a)) => {
                            keep_image(&d.host, &a.id, &a.name, bytes);
                            d.files.push(a);
                            d.save();
                        }
                        Ok(Err(e)) => d.attach_err = Some(e.to_string()),
                        Err(e) => d.attach_err = error_text(&e),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Takes a file off: an uploaded one by its id, one uploading by its key.
    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.pending.retain(|p| p.key.to_string() != id);
        self.files.retain(|f| f.id != id);
        self.save();
        cx.notify();
    }

    /// Sends `body` to the task's agent (`tasks.send`, `queue` to wait for its turn to end); once it has gone, `sent`
    /// and `files` come off the draft, so what's typed meanwhile stays.
    pub fn send(
        &mut self,
        client: &Client,
        out: Outgoing,
        on_sent: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Outgoing {
            body,
            sent,
            files,
            queue,
        } = out;
        self.sending += 1;
        self.send_err = None;
        let mut payload = json!({ "id": self.task_id, "text": body });
        if queue {
            payload["queue"] = Value::Bool(true);
        }
        let call = client.call(&self.host, "tasks.send", payload);
        cx.spawn(async move |this, cx| {
            let r = call.await;
            let _ = this.update(cx, |d, cx| {
                d.sending = d.sending.saturating_sub(1);
                match r {
                    Ok(_) => {
                        let now = ComposerDraft {
                            text: d.text.clone(),
                            files: Some(d.files.clone()),
                        };
                        let after = model::draft_after_send(&now, &sent, &files);
                        d.text = after.as_ref().map(|a| a.text.clone()).unwrap_or_default();
                        d.files = after.and_then(|a| a.files).unwrap_or_default();
                        d.save();
                        on_sent(cx);
                    }
                    Err(e) => d.send_err = error_text(&e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes back what's queued for the task's next run (`tasks.dropQueued`) and puts it in front of the draft.
    pub fn unqueue(&mut self, client: &Client, cx: &mut Context<Self>) {
        self.unqueue_err = None;
        let call = client.call(
            &self.host,
            "tasks.dropQueued",
            json!({ "id": self.task_id }),
        );
        cx.spawn(async move |this, cx| {
            let r = call.await;
            let _ = this.update(cx, |d, cx| {
                match r {
                    Ok(task) => {
                        let now = ComposerDraft {
                            text: d.text.clone(),
                            files: Some(d.files.clone()),
                        };
                        let queued = task["queued_message"].as_str().unwrap_or("");
                        if let Some(next) = model::draft_with_queued(Some(&now), queued) {
                            d.text = next.text;
                            d.files = next.files.unwrap_or_default();
                            d.save();
                        }
                    }
                    Err(e) => d.unqueue_err = error_text(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
