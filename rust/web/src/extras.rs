//! The browser's side of huntaway-ui's extras (G2.3, G2.4): the files the new task dialog attaches (a hidden
//! `<input type=file>` for its Attach button, and files pasted or dropped on the page, which gpui_web doesn't hand to
//! GPUI: a browser gives a page `File`s, not paths), and the page switches that open a screen for
//! scripts/ui-compare.mjs:
//!
//! - `view=graph`: the graph view.
//! - `pen=<name>`: the pen's tab (or `pen=%20active`, `%20inactive`: those views).
//! - `new=<status>`: the new task dialog, for a task in that column (`todo`…); with `text=<description>` typed in it
//!   (the caret at its end, so a token being typed lists its values) and `attach=<name>` a file of that name attached.
//!
//! With a switch, the page is marked drawn once the switches are applied and the files uploaded, not before.

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, AppContext as _, Entity};
use huntaway_client::Client;
use huntaway_ui::Shell;
use huntaway_ui::extras::{Extras, View};
use huntaway_ui::new_task::PickedFile;
use huntaway_widgets::Status;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

/// The switches the page's query string asks for.
#[derive(Default)]
pub struct Switches {
    view: Option<String>,
    pen: Option<String>,
    new: Option<String>,
    text: Option<String>,
    attach: Option<String>,
}

impl Switches {
    pub fn from(params: &[(String, String)]) -> Self {
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        Self {
            view: get("view"),
            pen: get("pen"),
            new: get("new"),
            text: get("text"),
            attach: get("attach"),
        }
    }

    fn any(&self) -> bool {
        self.view.is_some() || self.pen.is_some() || self.new.is_some()
    }
}

fn status(id: &str) -> Status {
    Status::COLUMNS
        .into_iter()
        .chain([Status::ReadyForMerge])
        .find(|s| s.id() == id)
        .unwrap_or(Status::Todo)
}

/// Gives `view` its extras, following `client`'s board (or, without one, the demo board `snapshot`), and applies the
/// switches once the board is in; `mark_drawn` marks the page.
pub fn start(
    view: &Entity<Shell>,
    client: Option<Client>,
    snapshot: Option<serde_json::Value>,
    now_ms: Option<i64>,
    switches: Switches,
    mark_drawn: fn(),
    cx: &mut App,
) {
    // The text inputs' keys (Backspace, the arrows, a completion list's Enter and Tab…).
    huntaway_editor::bind_keys(cx);
    huntaway_editor::code::bind_code_keys(cx);
    let app = view.read(cx).app.clone();
    let store = app.read(cx).store.clone();
    let extras = cx.new(|_| {
        let mut e = Extras::new(client.clone(), now_ms);
        e.keep_in(store);
        e.app = Some(app.downgrade());
        e
    });
    app.update(cx, |a, cx| {
        a.extras = Some(extras.clone());
        // Each change of the extras draws the views again.
        cx.observe(&extras, |_, _, cx| cx.notify()).detach();
        cx.notify();
    });
    if switches.any() {
        // Marked once the switches are applied.
        view.update(cx, |v, _| v.on_drawn(|| {}));
    }
    files(&extras, cx);
    match (&client, snapshot) {
        (Some(c), _) => Extras::follow(&extras, c.clone(), cx),
        (None, Some(s)) => {
            extras.update(cx, |e, cx| e.set_board(Extras::board_of_snapshot(&s), cx))
        }
        (None, None) => {}
    }
    if !switches.any() {
        return;
    }
    let board = client.map(|c| c.board().clone());
    cx.spawn(async move |cx| {
        if let Some(board) = board {
            board.wait_until(|b| b.loaded.then_some(())).await;
        }
        cx.update(|cx| apply(&extras, switches, mark_drawn, cx));
    })
    .detach();
}

fn apply(extras: &Entity<Extras>, s: Switches, mark_drawn: fn(), cx: &mut App) {
    let Some(window) = cx.windows().first().copied() else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| {
        extras.update(cx, |e, cx| {
            if s.view.as_deref() == Some("graph") {
                e.set_view(View::Graph, cx);
            }
            if let Some(pen) = &s.pen {
                let key = if huntaway_ui::pens::is_pen_view(pen) {
                    pen.clone()
                } else {
                    huntaway_ui::pens::pen_key(pen)
                };
                e.pick_tab(key, cx);
            }
        });
        let mut waits = false;
        if let Some(st) = &s.new {
            huntaway_ui::extras::open_new_task(extras, status(st), Default::default(), window, cx);
            if let Some(dialog) = extras.read(cx).new_task.clone() {
                if let Some(text) = &s.text {
                    dialog.update(cx, |d, cx| d.set_text(text, cx));
                }
                if let Some(name) = &s.attach {
                    waits = true;
                    dialog.update(cx, |d, cx| {
                        d.attach(
                            vec![PickedFile {
                                name: name.clone(),
                                data: b"hello\n".to_vec(),
                            }],
                            cx,
                        )
                    });
                    // Marked once it's uploaded.
                    let mut marked = false;
                    let handle = window.window_handle();
                    cx.observe(&dialog, move |d, cx| {
                        let (files, uploading) = d.read(cx).files();
                        if !marked && uploading == 0 && !files.is_empty() {
                            marked = true;
                            let _ = handle
                                .update(cx, |_, w, _| w.on_next_frame(move |_, _| mark_drawn()));
                        }
                    })
                    .detach();
                }
            }
        }
        if !waits {
            window.on_next_frame(move |w, _| w.on_next_frame(move |_, _| mark_drawn()));
        }
    });
}

/// Files picked with the dialog's Attach button, and pasted or dropped on the page, go to the dialog open.
fn files(extras: &Entity<Extras>, cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded::<Vec<PickedFile>>();
    let extras = extras.clone();
    cx.spawn(async move |cx| {
        while let Some(files) = rx.next().await {
            cx.update(|cx| huntaway_ui::new_task::attach_to_open(&extras, files, cx));
        }
    })
    .detach();
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };

    // The picker: a hidden input, clicked by the Attach button; what it picks goes to the callback the dialog gave.
    let input: Option<web_sys::HtmlInputElement> = document
        .create_element("input")
        .ok()
        .and_then(|e| e.dyn_into().ok());
    if let Some(input) = input {
        input.set_type("file");
        input.set_multiple(true);
        input.set_hidden(true);
        if let Some(body) = document.body() {
            let _ = body.append_child(&input);
        }
        type Done = Box<dyn FnOnce(Vec<PickedFile>)>;
        let waiting: Rc<RefCell<Option<Done>>> = Rc::default();
        {
            let (field, waiting) = (input.clone(), waiting.clone());
            let on_change = Closure::<dyn FnMut()>::new(move || {
                let list = field.files();
                field.set_value("");
                let Some(done) = waiting.borrow_mut().take() else {
                    return;
                };
                wasm_bindgen_futures::spawn_local(async move {
                    done(read(list).await);
                });
            });
            let _ = input
                .add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref());
            on_change.forget();
        }
        huntaway_ui::new_task::set_file_picker(move |done| {
            *waiting.borrow_mut() = Some(done);
            input.click();
        });
    }

    // Pasted files (text copied with a picture of it still pastes as text) and dropped ones.
    let listen = |event: &str, f: Box<dyn FnMut(web_sys::Event)>| {
        let f = Closure::<dyn FnMut(web_sys::Event)>::new(f);
        let _ = document.add_event_listener_with_callback_and_bool(
            event,
            f.as_ref().unchecked_ref(),
            true,
        );
        f.forget();
    };
    {
        let tx = tx.clone();
        listen(
            "paste",
            Box::new(move |e| {
                let Some(data) = e
                    .dyn_ref::<web_sys::ClipboardEvent>()
                    .and_then(|e| e.clipboard_data())
                else {
                    return;
                };
                let list = data.files();
                if list.as_ref().is_none_or(|l| l.length() == 0) {
                    return;
                }
                if !data.types().includes(&"text/plain".into(), 0) {
                    e.prevent_default();
                    e.stop_propagation();
                }
                let tx = tx.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = tx.unbounded_send(read(list).await);
                });
            }),
        );
    }
    listen(
        "drop",
        Box::new(move |e| {
            let Some(data) = e
                .dyn_ref::<web_sys::DragEvent>()
                .and_then(|e| e.data_transfer())
            else {
                return;
            };
            let list = data.files();
            if list.as_ref().is_none_or(|l| l.length() == 0) {
                return;
            }
            e.prevent_default();
            let tx = tx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = tx.unbounded_send(read(list).await);
            });
        }),
    );
}

/// The files of a list, read.
async fn read(list: Option<web_sys::FileList>) -> Vec<PickedFile> {
    let mut out = Vec::new();
    let Some(list) = list else { return out };
    for i in 0..list.length() {
        let Some(file) = list.get(i) else { continue };
        let Ok(buf) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await else {
            continue;
        };
        out.push(PickedFile {
            name: file.name(),
            data: js_sys::Uint8Array::new(&buf).to_vec(),
        });
    }
    out
}
