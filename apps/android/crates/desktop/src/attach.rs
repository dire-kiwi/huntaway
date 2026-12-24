//! Files that go with what is written to an agent (apps/web/src/components/task/Attachments.tsx): picked, pasted or
//! dropped, uploaded to the task's host, and shown where they were sent.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_client::logic::base64;
use huntaway_client::logic::board::iso;
use huntaway_client::logic::message::Attached;
use huntaway_client::{CallError, Pending};
use rune::tok::TextStyle;
use rune::{ClipboardContent, El, FileDialogOptions, Image, ImageCache, SurfaceFit, TextEdit, Tx, col, row, task, text};
use serde_json::{Value, json};

use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::{composer, frame, icons, new_task, ui};

/// The most a file can hold (`MAX_ATTACHMENT_BYTES`).
const MOST: u64 = 10 << 20;
/// How long a picture nothing shows is kept.
const KEEP: i64 = 5 * 60_000;

/// What is being written, that files go with and that can be dictated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The message being written to a task's agent.
    Message(TaskRef),
    /// The new task's description.
    NewTask,
}

impl Place {
    fn files<'a>(&self, s: &'a mut State) -> &'a mut Files {
        match self {
            Self::Message(t) => &mut s.composer.draft(t).files,
            Self::NewTask => &mut s.new_task.files,
        }
    }

    pub fn edit<'a>(&self, s: &'a mut State) -> &'a mut TextEdit {
        match self {
            Self::Message(t) => &mut s.composer.draft(t).edit,
            Self::NewTask => &mut s.new_task.description,
        }
    }

    /// The key of its field.
    pub fn field(&self) -> String {
        match self {
            Self::Message(t) => composer::owner(t),
            Self::NewTask => new_task::DESCRIPTION.into(),
        }
    }

    fn host(&self, s: &State) -> String {
        match self {
            Self::Message(t) => t.host.clone(),
            Self::NewTask => new_task::owner(s).0.clone(),
        }
    }
}

/// The files of something being written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    pub ready: Vec<Attached>,
    /// Those on their way to the host, by a number of their own.
    coming: Vec<(u64, String)>,
    pub error: Option<String>,
    /// Files are held over it.
    pub over: bool,
    count: u64,
}

impl Files {
    /// None of them, for the next that is written in the same place: what is still on its way isn't its.
    pub fn next(&self, ready: Vec<Attached>) -> Self {
        Self { ready, count: self.count, ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.ready.is_empty() && self.coming.is_empty()
    }

    pub fn uploading(&self) -> bool {
        !self.coming.is_empty()
    }

    pub fn paths(&self) -> Vec<String> {
        self.ready.iter().map(|f| f.path.clone()).collect()
    }

    /// Takes away the files a message went with.
    pub fn sent(&mut self, paths: &[String]) {
        self.ready.retain(|f| !paths.contains(&f.path));
    }

    /// Takes one that is on its way off the list. False when it had been taken off before.
    fn came(&mut self, id: u64) -> bool {
        let had = self.coming.len();
        self.coming.retain(|(of, _)| *of != id);
        self.coming.len() < had
    }
}

fn read(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let unread = |why: std::io::Error| format!("Couldn't read {name}: {why}");
    let about = std::fs::metadata(path).map_err(unread)?;
    if about.is_dir() {
        return Err(format!("{name} is a folder"));
    }
    if about.len() > MOST {
        return Err(too_large(name));
    }
    std::fs::read(path).map_err(unread)
}

fn too_large(name: &str) -> String {
    format!("{name} is larger than {} MB", MOST >> 20)
}

/// Sends what `read` gives to the host as `name`, off the UI thread as far as it can.
fn upload(s: &mut State, at: &Place, name: String, read: impl FnOnce(&str) -> Result<Vec<u8>, String> + Send + 'static) {
    let files = at.files(s);
    files.count += 1;
    let id = files.count;
    files.error = None;
    files.coming.push((id, name.clone()));
    let (tx, pending) = Pending::channel();
    let (wake, called) = (s.wake(), name.clone());
    let started = task::spawn("attach", move || {
        let data = read(&called).and_then(|bytes| if bytes.len() as u64 > MOST { Err(too_large(&called)) } else { Ok(base64::encode(&bytes)) });
        let _taken = tx.send(data.map_err(|text| CallError { tag: "Invalid".into(), text }));
        wake();
    });
    let at = at.clone();
    let failed = move |s: &mut State, at: &Place, why: String| {
        let files = at.files(s);
        if files.came(id) {
            files.error = Some(why);
        }
    };
    if let Err(why) = started {
        return failed(s, &at, format!("Couldn't read {name}: {why}"));
    }
    s.when(pending, move |s, data, _| {
        let data = match data {
            Ok(data) => data,
            Err(why) => return failed(s, &at, why.text),
        };
        let Some(client) = s.client.clone() else { return failed(s, &at, "The board went away.".into()) };
        let sent = client.call(&at.host(s), "attachments.upload", json!({ "name": name, "data": data }));
        s.when(sent, move |s, answer, _| match answer {
            Err(why) => failed(s, &at, why.text),
            Ok(it) => {
                let said = |key: &str| it[key].as_str().unwrap_or_default().to_owned();
                let files = at.files(s);
                if files.came(id) {
                    files.ready.push(Attached { id: said("id"), name: said("name"), path: said("path") });
                }
            }
        });
    });
}

pub fn add(s: &mut State, at: &Place, paths: &[PathBuf]) {
    for path in paths {
        let name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        let path = path.clone();
        upload(s, at, name, move |name| read(&path, name));
    }
}

/// Takes the files and the picture on the clipboard. True when there was nothing else on it to paste.
pub fn paste(s: &mut State, at: &Place, had: &ClipboardContent) -> bool {
    let files = had.files().to_vec();
    if !files.is_empty() {
        add(s, at, &files);
        // A file manager gives the files' paths as text too.
        return true;
    }
    let Some(image) = had.image() else { return false };
    let stamp = iso(s.now).chars().take(19).filter(|c| !matches!(c, '-' | ':')).collect::<String>().replace('T', "-");
    let bytes = image.png().to_vec();
    upload(s, at, format!("pasted-{stamp}.png"), move |_| Ok(bytes));
    had.text().is_empty()
}

/// `el`, taking the files that are dropped on it.
pub fn drops(el: El, at: &Place) -> El {
    let (to, over) = (at.clone(), at.clone());
    el.on_drop_files(move |s: &mut State, files, _| add(s, &to, files)).on_drop_hover(move |s: &mut State, on, _| over.files(s).over = on)
}

/// The button that opens the system's file dialog.
pub fn button(key: String, at: &Place) -> El {
    let at = at.clone();
    ui::icon_button(key, "Attach files (or paste or drop them)", &icons::PAPERCLIP, 28.0).on_press(move |_: &mut State, tx: &mut Tx| {
        let at = at.clone();
        let options = FileDialogOptions { title: "Attach files".into(), ..FileDialogOptions::default() };
        tx.open_files(options, move |s: &mut State, picked, _| match picked {
            Ok(files) => add(s, &at, &files.unwrap_or_default()),
            Err(why) => at.files(s).error = Some(format!("Couldn't open the file dialog: {why}")),
        });
    })
}

/// The files of something being written, each with a way to take it off, and why the last one couldn't be attached.
pub fn draft(s: &State, at: &Place, files: &Files) -> Option<El> {
    if files.is_empty() && files.error.is_none() {
        return None;
    }
    let one = |key: String, name: &str, shape: El, off: Box<dyn Fn(&mut State)>| {
        let away = ui::tap(format!("{key}/remove"), format!("Remove {name}"))
            .center()
            .pin(None, Some(-6.0), Some(-6.0), None)
            .size(18.0, 18.0)
            .radius(9.0)
            .fill(theme::panel2())
            .border(1.0, theme::line_strong())
            .hover(theme::hover())
            .help("Remove")
            .child(ui::icon(&icons::X, 10.0, theme::muted()))
            .on_press(off);
        row().key(key).child(shape).child(away)
    };
    let host = at.host(s);
    let ready = files.ready.iter().map(|f| {
        let (from, id) = (at.clone(), f.id.clone());
        let off = move |s: &mut State| from.files(s).ready.retain(|f| f.id != id);
        one(format!("file/{}", f.id), &f.name, thumb(s, &host, f), Box::new(off))
    });
    let coming = files.coming.iter().map(|(id, name)| {
        let (at, id) = (at.clone(), *id);
        let off = move |s: &mut State| {
            at.files(s).came(id);
        };
        one(format!("coming/{id}"), name, chip(name, true), Box::new(off))
    });
    let all = row().key("files").w_full().flex_wrap().gap(8.0).children(ready).children(coming);
    let error = files.error.as_ref().map(|why| ui::error_text(why).key("files/error"));
    Some(col().key("attached").w_full().gap(4.0).children((!files.is_empty()).then_some(all)).children(error))
}

/// Files that went with a message or a description.
pub fn list(s: &State, host: &str, files: &[Attached]) -> Option<El> {
    let one = |(i, f): (usize, &Attached)| row().key(format!("{i}/{}", f.id)).child(thumb(s, host, f));
    (!files.is_empty()).then(|| row().key("files").w_full().flex_wrap().gap(8.0).children(files.iter().enumerate().map(one)))
}

fn chip(name: &str, coming: bool) -> El {
    let mark = if coming { ui::spinner(13.0, theme::faint()) } else { ui::icon(&icons::FILE_TEXT, 13.0, theme::muted()) };
    row()
        .h(32.0)
        .max_w(220.0)
        .items_center()
        .gap(6.0)
        .px(8.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .help(name.to_owned())
        .child(mark)
        .child(text(name.to_owned()).font(TextStyle::new(12.0, 400.0)).color(theme::muted()).shrink().truncate())
}

fn is_picture(name: &str) -> bool {
    let kind = name.rsplit_once('.').map(|(_, kind)| kind.to_ascii_lowercase());
    matches!(kind.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp"))
}

/// A picture an agent made: as large as it is, up to `most` points either way, and its title under it.
pub fn made(s: &State, host: &str, f: &Attached, title: &str, most: (f32, f32)) -> El {
    let (to, of) = (host.to_owned(), f.clone());
    // As high before it is read as after, so that the thread doesn't move under who reads it.
    let frame = ui::tap(format!("picture/{}", f.id), format!("Open {title}"))
        .center()
        .h(most.1)
        .max_w_full()
        .clip_rounded(8.0)
        .fill(theme::panel())
        .help(title.to_owned());
    let frame = frame.border(1.0, theme::line());
    match s.pictures.of(s, host, f) {
        Picture::Is(it) if it.image.size().is_some() => {
            let (w, h) = it.image.size().map_or((1.0, 1.0), |[w, h]| (w as f32, h as f32));
            let by = (most.0 / w).min(most.1 / h);
            let shown = row().role("img").label(title.to_owned()).size(w * by, h * by).pixels(it.image.pixels());
            frame.w(w * by).child(shown).on_press(move |s: &mut State| s.over = Some(Over::Picture(to.clone(), of.clone())))
        }
        Picture::Asking | Picture::Is(_) => frame.w(most.1).busy(true).child(ui::spinner(13.0, theme::faint())),
        Picture::Refused | Picture::Not => frame.w(most.1).child(text(format!("{title} (unavailable)")).font(type_::SMALL).color(theme::faint())),
    }
}

/// A picture as a square of `side` points, filled with it.
pub fn tile(s: &State, host: &str, f: &Attached, title: &str, side: f32) -> El {
    let (to, of) = (host.to_owned(), f.clone());
    let frame = ui::tap(format!("picture/{}", f.id), format!("Open {title}"))
        .center()
        .size(side, side)
        .clip_rounded(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line());
    let frame = frame.help(title.to_owned());
    match s.pictures.of(s, host, f) {
        Picture::Is(it) => frame.child(row().size(side - 2.0, side - 2.0).pixels_fit(it.image.pixels(), SurfaceFit::Fill)).on_press(move |s: &mut State| {
            s.over = Some(Over::Picture(to.clone(), of.clone()));
        }),
        Picture::Asking => frame.busy(true).child(ui::spinner(13.0, theme::faint())),
        Picture::Refused | Picture::Not => frame.help(format!("{title} (unavailable)")).child(ui::icon(&icons::IMAGE_OFF, 16.0, theme::faint())),
    }
}

/// Reads a file, then saves it where the person says.
pub fn save_as(s: &mut State, host: &str, f: &Attached, tx: &mut Tx) {
    download(s, host, f, tx);
}

/// Reads a page that an agent drew, and opens it in the browser.
pub fn open_page(s: &mut State, host: &str, f: &Attached, title: String) {
    let Some(client) = s.client.clone() else { return };
    let id = f.id.clone();
    s.when(client.call(host, "attachments.get", payload(f)), move |s, answer, _| {
        let html = answer.map(|a| data_of(&a).and_then(|bytes| String::from_utf8(bytes).ok()));
        match html {
            Ok(Some(html)) => frame::open(s, &id, &title, &html, frame::Ground::Board),
            Ok(None) => s.say(format!("Couldn't read the page “{title}”: the host sent something else")),
            Err(_) => s.say(format!("The page “{title}” isn't there any more.")),
        }
    });
}

/// A file as it is shown: a picture small, anything else by its name.
fn thumb(s: &State, host: &str, f: &Attached) -> El {
    let (to, of) = (host.to_owned(), f.clone());
    let shown = if is_picture(&f.name) { s.pictures.of(s, host, f) } else { Picture::Not };
    match shown {
        Picture::Asking | Picture::Is(_) => {
            let shape = ui::tap(format!("picture/{}", f.id), f.name.clone())
                .center()
                .size(64.0, 64.0)
                .clip_rounded(6.0)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .help(f.name.clone());
            let Picture::Is(it) = shown else { return shape.busy(true).child(ui::spinner(13.0, theme::faint())) };
            shape.child(row().size(62.0, 62.0).pixels_fit(it.image.pixels(), SurfaceFit::Fill)).on_press(move |s: &mut State| {
                s.over = Some(Over::Picture(to.clone(), of.clone()));
            })
        }
        Picture::Refused => chip(&format!("{} (unavailable)", f.name), false),
        Picture::Not => {
            let label = format!("Download {}", f.name);
            let chip = chip(&f.name, false).key(format!("download/{}", f.id)).role("button").label(label.clone()).focusable(true);
            chip.hover(theme::hover()).help(label).on_press(move |s: &mut State, tx: &mut Tx| download(s, &to, &of, tx))
        }
    }
}

/// Asks where to, then writes the file there.
fn download(s: &mut State, host: &str, f: &Attached, tx: &mut Tx) {
    if let Picture::Is(it) = s.pictures.of(s, host, f) {
        return save(&f.name, it.bytes.clone(), tx);
    }
    let Some(client) = s.client.clone() else { return };
    let name = f.name.clone();
    s.when(client.call(host, "attachments.get", payload(f)), move |s, answer, tx| match answer.map(|a| data_of(&a)) {
        Ok(Some(bytes)) => save(&name, bytes.into(), tx),
        Ok(None) => s.say(format!("Couldn't read {name}: the host sent something else")),
        Err(why) => s.say(format!("Couldn't download {name}: {}", why.text)),
    });
}

pub fn save(name: &str, bytes: Arc<[u8]>, tx: &mut Tx) {
    let options = FileDialogOptions { title: format!("Save {name}"), file_name: Some(name.to_owned()), ..FileDialogOptions::default() };
    let name = name.to_owned();
    tx.save_file(options, move |s: &mut State, picked, _| {
        let written = match picked {
            Ok(None) => return,
            Ok(Some(path)) => std::fs::write(path, &bytes).map_err(|why| why.to_string()),
            Err(why) => Err(why.to_string()),
        };
        if let Err(why) = written {
            s.say(format!("Couldn't save {name}: {why}"));
        }
    });
}

fn payload(f: &Attached) -> Value {
    json!({ "id": f.id, "name": f.name })
}

fn data_of(answer: &Value) -> Option<Vec<u8>> {
    base64::decode(answer["data"].as_str()?)
}

/// A picture over everything, as large as fits.
pub fn lightbox(s: &State, host: &str, f: &Attached, window: (f32, f32)) -> El {
    let Picture::Is(it) = s.pictures.of(s, host, f) else {
        return ui::over("picture/over").center().modal_tx(true, State::close_over).child(ui::spinner(20.0, theme::faint()));
    };
    let (w, h) = it.image.size().map_or((1.0, 1.0), |[w, h]| (w as f32, h as f32));
    let by = (window.0 * 0.9 / w).min((window.1 * 0.9 - 32.0) / h).min(1.0);
    let (to, of) = (host.to_owned(), f.clone());
    let save = ui::tap("picture/download", format!("Download {}", f.name))
        .hover_brightness(1.4)
        .child(text(format!("{} · Download", f.name)).font(type_::SMALL).color(theme::muted()))
        .on_press(move |s: &mut State, tx: &mut Tx| download(s, &to, &of, tx));
    let shown = col().key("picture").role("dialog").label(f.name.clone()).items_center().gap(8.0).modal_tx(true, State::close_over);
    let picture = row().role("img").label(f.name.clone()).size(w * by, h * by).radius(6.0).pixels(it.image.pixels());
    ui::over("picture/over").center().padding(24.0).child(shown.child(picture).child(save))
}

/// A picture that a message has, as far as it has come.
#[derive(Clone)]
pub enum Picture {
    Asking,
    Is(Shown),
    Refused,
    /// The file is no picture.
    Not,
}

#[derive(Clone)]
pub struct Shown {
    image: Image,
    bytes: Arc<[u8]>,
}

/// The pictures that are shown, by the host and the id of their file.
#[derive(Default)]
pub struct Pictures {
    cache: RefCell<Option<ImageCache>>,
    all: RefCell<HashMap<(String, String), (Shown, i64)>>,
}

impl Pictures {
    fn of(&self, s: &State, host: &str, f: &Attached) -> Picture {
        let key = (host.to_owned(), f.id.clone());
        if let Some((it, seen)) = self.all.borrow_mut().get_mut(&key) {
            *seen = s.now;
            return if it.image.error().is_some() { Picture::Refused } else { Picture::Is(it.clone()) };
        }
        let answer = s.read(host, "attachments.get", payload(f), None);
        let crate::reads::Answer::Got(answer) = answer else { return Picture::Asking };
        let Some(bytes) = answer.as_ref().as_ref().ok().and_then(data_of) else { return Picture::Refused };
        let bytes: Arc<[u8]> = bytes.into();
        let image = self.cache.borrow_mut().get_or_insert_with(|| ImageCache::new(s.wake())).load(bytes.clone());
        let it = Shown { image, bytes };
        self.all.borrow_mut().insert(key, (it.clone(), s.now));
        Picture::Is(it)
    }

    /// Lets go of what hasn't been shown for a while.
    pub fn tidy(&self, now: i64) {
        self.all.borrow_mut().retain(|_, (_, seen)| now - *seen < KEEP);
    }
}

/// Changes with what the pictures among `files` have come to, for what is drawn of them once.
pub fn version(s: &State, host: &str, files: &[Attached]) -> u64 {
    let mut h = DefaultHasher::new();
    for f in files.iter().filter(|f| is_picture(&f.name)) {
        match s.pictures.of(s, host, f) {
            Picture::Asking => 0u8,
            // Its size comes once it is decoded.
            Picture::Is(it) => {
                it.image.size().hash(&mut h);
                1
            }
            Picture::Refused => 2,
            Picture::Not => 3,
        }
        .hash(&mut h);
    }
    h.finish()
}
