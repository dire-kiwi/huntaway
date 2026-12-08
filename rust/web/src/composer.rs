//! The browser's side of huntaway-ui's composer (G3.4): what gpui_web doesn't hand GPUI. The page's `localStorage` for
//! the drafts, a hidden `<input type=file>` for the Attach button, files pasted into a composer's field or dropped on
//! one (and the drag over it), whether the screen is a touch screen, and the microphone for dictation: as
//! apps/web/src/speech/recorder.ts records it, a `MediaRecorder` on `getUserMedia`'s stream with an `AnalyserNode` for
//! the level, and when it stops, the recording decoded and resampled to 16 kHz mono by an `OfflineAudioContext`.

use std::cell::RefCell;
use std::rc::Rc;

use futures::FutureExt as _;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use gpui::{App, point, px};
use huntaway_client::storage::Store;
use huntaway_ui::composer;
use huntaway_ui::dictation::{self, Recording};
use huntaway_ui::new_task::PickedFile;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

/// `attach=<name>` with `page=task`, for scripts/ui-compare.mjs: once the page is drawn, a file of that name attached in
/// the composer; the page is marked drawn once it's uploaded. Answers what to call once the page is drawn.
pub fn switches(attach: Option<String>, mark_drawn: fn(), cx: &mut App) -> Box<dyn FnOnce()> {
    let Some(name) = attach else {
        return Box::new(mark_drawn);
    };
    let (tx, rx) = oneshot::channel::<()>();
    cx.spawn(async move |cx| {
        if rx.await.is_err() {
            return;
        }
        cx.update(|cx| {
            let files = vec![PickedFile {
                name,
                data: b"hello\n".to_vec(),
            }];
            let Some(draft) = composer::attach_first(files, cx) else {
                mark_drawn();
                return;
            };
            let mut marked = false;
            cx.observe(&draft, move |d, cx| {
                let d = d.read(cx);
                if !marked && !d.uploading() && !d.files.is_empty() {
                    marked = true;
                    if let Some(w) = cx.windows().first().copied() {
                        let _ = w.update(cx, |_, w, _| {
                            w.on_next_frame(move |w, _| w.on_next_frame(move |_, _| mark_drawn()))
                        });
                    }
                }
            })
            .detach();
        });
    })
    .detach();
    Box::new(move || {
        let _ = tx.send(());
    })
}

/// What the listeners hand the app: files pasted (no point) or dropped at a point, or a drag over the page.
enum Event {
    Files(Vec<PickedFile>, Option<(f32, f32)>),
    Drag(Option<(f32, f32)>),
}

/// Sets the composer up for the browser: `store` keeps the drafts.
pub fn start(store: &Store, cx: &mut App) {
    composer::set_store(store.clone());
    composer::set_touch(
        web_sys::window()
            .and_then(|w| w.match_media("(pointer: coarse)").ok().flatten())
            .is_some_and(|m| m.matches()),
    );
    dictation::set_recorder(cannot_record(), || start_recording().boxed_local());
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    picker(&document);

    let (tx, mut rx) = mpsc::unbounded::<Event>();
    cx.spawn(async move |cx| {
        while let Some(e) = rx.next().await {
            cx.update(|cx| match e {
                Event::Files(files, at) => {
                    composer::take_files(files, at.map(|(x, y)| point(px(x), px(y))), cx);
                }
                Event::Drag(at) => composer::drag_over(at.map(|(x, y)| point(px(x), px(y))), cx),
            });
        }
    })
    .detach();

    // As they go down to the field (capture), as extras.rs listens for the new task dialog's: it stops a pasted picture
    // there, so a listener for its way back up never had one.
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
        // Pasted into the field that has the keyboard (gpui_web's hidden textarea): text copied with a picture of it
        // still pastes as text.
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
                }
                let tx = tx.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = tx.unbounded_send(Event::Files(read(list).await, None));
                });
            }),
        );
    }
    let has_files = |e: &web_sys::DragEvent| {
        e.data_transfer()
            .is_some_and(|d| d.types().includes(&"Files".into(), 0))
    };
    {
        let tx = tx.clone();
        listen(
            "dragover",
            Box::new(move |e| {
                let Some(e) = e.dyn_ref::<web_sys::DragEvent>() else {
                    return;
                };
                if !has_files(e) {
                    return;
                }
                e.prevent_default();
                let at = (e.client_x() as f32, e.client_y() as f32);
                let _ = tx.unbounded_send(Event::Drag(Some(at)));
            }),
        );
    }
    for event in ["dragleave", "dragend"] {
        let tx = tx.clone();
        listen(
            event,
            Box::new(move |e| {
                // Leaving the page, not moving between its elements.
                let out = e
                    .dyn_ref::<web_sys::DragEvent>()
                    .is_none_or(|e| e.related_target().is_none());
                if out {
                    let _ = tx.unbounded_send(Event::Drag(None));
                }
            }),
        );
    }
    listen(
        "drop",
        Box::new(move |e| {
            let Some(e) = e.dyn_ref::<web_sys::DragEvent>() else {
                return;
            };
            let _ = tx.unbounded_send(Event::Drag(None));
            let list = e.data_transfer().and_then(|d| d.files());
            if list.as_ref().is_none_or(|l| l.length() == 0) {
                return;
            }
            e.prevent_default();
            let at = (e.client_x() as f32, e.client_y() as f32);
            let tx = tx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = tx.unbounded_send(Event::Files(read(list).await, Some(at)));
            });
        }),
    );
}

/// The Attach button's picker: a hidden input, clicked; what it picks goes to the composer that asked.
fn picker(document: &web_sys::Document) {
    let Some(input) = document
        .create_element("input")
        .ok()
        .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    input.set_type("file");
    input.set_multiple(true);
    input.set_hidden(true);
    if let Some(body) = document.body() {
        let _ = body.append_child(&input);
    }
    let waiting: Rc<RefCell<Option<composer::Picked>>> = Rc::default();
    {
        let (field, waiting) = (input.clone(), waiting.clone());
        let on_change = Closure::<dyn FnMut()>::new(move || {
            let picked = read(field.files());
            field.set_value("");
            let Some(done) = waiting.borrow_mut().take() else {
                return;
            };
            wasm_bindgen_futures::spawn_local(async move { done(picked.await) });
        });
        let _ =
            input.add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref());
        on_change.forget();
    }
    composer::set_file_picker(move |done| {
        *waiting.borrow_mut() = Some(done);
        input.click();
    });
}

/// The files of a list, read. They're taken out of it at the call: an input's list is emptied with its value, before the
/// reading starts.
pub(crate) fn read(
    list: Option<web_sys::FileList>,
) -> impl Future<Output = Vec<PickedFile>> + 'static {
    let files: Vec<web_sys::File> = list
        .map(|l| (0..l.length()).filter_map(|i| l.get(i)).collect())
        .unwrap_or_default();
    async move {
        let mut out = Vec::new();
        for file in files {
            let Ok(buf) = JsFuture::from(file.array_buffer()).await else {
                continue;
            };
            out.push(PickedFile {
                name: file.name(),
                data: js_sys::Uint8Array::new(&buf).to_vec(),
            });
        }
        out
    }
}

// ---- the microphone (speech/recorder.ts) ----------------------------------------------------------------------------

/// Why this page can't record at all (no microphone API outside a secure context), or None when it can.
fn cannot_record() -> Option<String> {
    let window = web_sys::window()?;
    let has = |o: &JsValue, k: &str| js_sys::Reflect::has(o, &k.into()).unwrap_or(false);
    let devices = js_sys::Reflect::get(&window.navigator(), &"mediaDevices".into())
        .ok()
        .filter(|d| !d.is_undefined() && has(d, "getUserMedia"));
    if has(&window, "MediaRecorder") && devices.is_some() {
        return None;
    }
    Some(if !window.is_secure_context() {
        "The browser only lets a page use the microphone over https or on localhost".into()
    } else {
        "This browser can't record from a microphone".into()
    })
}

fn message(e: &JsValue) -> String {
    e.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"))
}

/// Why the microphone wasn't given, in words.
fn mic_refused(e: &JsValue) -> String {
    match e.dyn_ref::<web_sys::DomException>().map(|d| d.name()) {
        Some(n) if n == "NotAllowedError" => {
            "The browser wasn't allowed to use the microphone".into()
        }
        Some(n) if n == "NotFoundError" => "There's no microphone".into(),
        _ => format!("The microphone couldn't be used: {}", message(e)),
    }
}

/// The microphone as the browser gave it, and what listens to it: let go of when dropped.
struct Mic {
    stream: web_sys::MediaStream,
    context: RefCell<Option<web_sys::AudioContext>>,
}

impl Drop for Mic {
    fn drop(&mut self) {
        for t in self.stream.get_tracks().iter() {
            if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
                t.stop();
            }
        }
        if let Some(context) = self.context.take() {
            let _ = context.close();
        }
    }
}

/// A recording going. Dropped, it stops.
struct WebRecording {
    _mic: Mic,
    context: web_sys::AudioContext,
    analyser: web_sys::AnalyserNode,
    recorder: web_sys::MediaRecorder,
    chunks: Rc<RefCell<Vec<web_sys::Blob>>>,
    samples: RefCell<Vec<f32>>,
    _on_data: Closure<dyn FnMut(web_sys::BlobEvent)>,
}

/// Asks for the microphone and starts recording.
async fn start_recording() -> Result<Box<dyn Recording>, String> {
    if let Some(why) = cannot_record() {
        return Err(why);
    }
    let window = web_sys::window().ok_or("no window")?;
    let devices = window
        .navigator()
        .media_devices()
        .map_err(|e| mic_refused(&e))?;
    let audio = js_sys::Object::new();
    for (k, v) in [
        ("channelCount", JsValue::from(1)),
        ("echoCancellation", JsValue::TRUE),
        ("noiseSuppression", JsValue::TRUE),
    ] {
        let _ = js_sys::Reflect::set(&audio, &k.into(), &v);
    }
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_audio(&audio);
    let promise = devices
        .get_user_media_with_constraints(&constraints)
        .map_err(|e| mic_refused(&e))?;
    let stream: web_sys::MediaStream = JsFuture::from(promise)
        .await
        .map_err(|e| mic_refused(&e))?
        .unchecked_into();
    // From here on the microphone is let go of whatever fails.
    let mic = Mic {
        stream,
        context: RefCell::new(None),
    };
    record(mic)
        .map(|r| Box::new(r) as Box<dyn Recording>)
        .map_err(|e| format!("The microphone couldn't be used: {}", message(&e)))
}

/// Starts recording what `mic` hears.
fn record(mic: Mic) -> Result<WebRecording, JsValue> {
    let context = web_sys::AudioContext::new()?;
    mic.context.replace(Some(context.clone()));
    let analyser = context.create_analyser()?;
    analyser.set_fft_size(1024);
    let source = context.create_media_stream_source(&mic.stream)?;
    source.connect_with_audio_node(&analyser)?;
    let recorder = web_sys::MediaRecorder::new_with_media_stream(&mic.stream)?;
    let chunks: Rc<RefCell<Vec<web_sys::Blob>>> = Rc::default();
    let on_data = {
        let chunks = chunks.clone();
        Closure::<dyn FnMut(web_sys::BlobEvent)>::new(move |e: web_sys::BlobEvent| {
            if let Some(b) = e.data().filter(|b| b.size() > 0.) {
                chunks.borrow_mut().push(b);
            }
        })
    };
    recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));
    let recording = WebRecording {
        _mic: mic,
        context,
        analyser,
        recorder,
        chunks,
        samples: RefCell::new(vec![0.; 1024]),
        _on_data: on_data,
    };
    recording.recorder.start_with_time_slice(250)?;
    Ok(recording)
}

impl Drop for WebRecording {
    /// Stops it, however it ends: its recorder tells nobody of what it recorded, and the microphone is let go of ([`Mic`]).
    fn drop(&mut self) {
        self.recorder.set_ondataavailable(None);
        self.recorder.set_onstop(None);
        if self.recorder.state() != web_sys::RecordingState::Inactive {
            let _ = self.recorder.stop();
        }
    }
}

impl WebRecording {
    /// The recorder stopped, with everything it recorded handed over.
    async fn stopped(&self) {
        if self.recorder.state() == web_sys::RecordingState::Inactive {
            return;
        }
        let (tx, rx) = oneshot::channel::<()>();
        let tx = RefCell::new(Some(tx));
        let on_stop = Closure::<dyn FnMut()>::new(move || {
            if let Some(tx) = tx.borrow_mut().take() {
                let _ = tx.send(());
            }
        });
        self.recorder
            .set_onstop(Some(on_stop.as_ref().unchecked_ref()));
        if self.recorder.stop().is_ok() {
            let _ = rx.await;
        }
        self.recorder.set_onstop(None);
        drop(on_stop);
    }

    /// The recording's audio, decoded and resampled to 16 kHz mono 16-bit PCM.
    async fn pcm(&self) -> Result<Vec<u8>, String> {
        let failed = |what: &str| {
            let what = what.to_string();
            move |e: JsValue| format!("{what}: {}", message(&e))
        };
        let parts = js_sys::Array::new();
        for b in self.chunks.borrow().iter() {
            parts.push(b);
        }
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type(&self.recorder.mime_type());
        let blob = web_sys::Blob::new_with_blob_sequence_and_options(&parts, &bag)
            .map_err(failed("Reading the recording"))?;
        let bytes: js_sys::ArrayBuffer = JsFuture::from(blob.array_buffer())
            .await
            .map_err(failed("Reading the recording"))?
            .unchecked_into();
        let decoded: web_sys::AudioBuffer = JsFuture::from(
            self.context
                .decode_audio_data(&bytes)
                .map_err(failed("Decoding the recording"))?,
        )
        .await
        .map_err(failed("Decoding the recording"))?
        .unchecked_into();
        let rate = huntaway_ui::composer::model::SPEECH_SAMPLE_RATE as f32;
        let length = ((decoded.duration() * f64::from(rate)).ceil() as u32).max(1);
        let offline =
            web_sys::OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
                1, length, rate,
            )
            .map_err(failed("Resampling the recording"))?;
        let source = offline
            .create_buffer_source()
            .map_err(failed("Resampling the recording"))?;
        source.set_buffer(Some(&decoded));
        source
            .connect_with_audio_node(&offline.destination())
            .map_err(failed("Resampling the recording"))?;
        source.start().map_err(failed("Resampling the recording"))?;
        let rendered: web_sys::AudioBuffer = JsFuture::from(
            offline
                .start_rendering()
                .map_err(failed("Resampling the recording"))?,
        )
        .await
        .map_err(failed("Resampling the recording"))?
        .unchecked_into();
        let samples = rendered
            .get_channel_data(0)
            .map_err(failed("Resampling the recording"))?;
        Ok(huntaway_ui::composer::model::float_to_pcm16(&samples))
    }
}

impl Recording for WebRecording {
    fn level(&self) -> f32 {
        let mut samples = self.samples.borrow_mut();
        self.analyser.get_float_time_domain_data(&mut samples);
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        // Speech at a microphone is an RMS of 0.02 to 0.3: its square root spreads that over the meter.
        ((sum / samples.len() as f32).sqrt().sqrt() * 1.6).min(1.)
    }

    fn finish(self: Box<Self>) -> LocalBoxFuture<'static, Result<Vec<u8>, String>> {
        async move {
            self.stopped().await;
            self.pcm().await
        }
        .boxed_local()
    }

    fn cancel(self: Box<Self>) {}
}
