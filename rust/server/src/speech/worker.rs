//! `huntaway speech-worker <folder of transcribe.cpp>`: hears dictations in a process of its own, as a model takes much
//! memory and its library may crash. A request is a line of JSON, `{model, audio}`; the answer is one, `{text}` or `{error}`.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::audio;

use crate::platform::json;

/// The versions of transcribe.cpp whose structs these are.
const VERSION: &str = "0.4.";

#[repr(C)]
struct LoadParams {
    size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
}
#[repr(C)]
struct Capabilities {
    size: u64,
    sample_rate: i32,
    n_languages: c_int,
    languages: *const c_void,
    timestamps: c_int,
    supports: [bool; 4],
    max_audio_ms: i64,
    n_targets: c_int,
    targets: *const c_void,
}
const CPU: c_int = 1;
const LONG_FORM: c_int = 2;
/// More than its session's and its run's parameters take, which are left as it sets them.
type Params = [u64; 32];

/// What is used of the library. It is never unloaded, so its functions are good for as long as the process is.
#[derive(Clone, Copy)]
struct Library {
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
    load_params: unsafe extern "C" fn(*mut LoadParams),
    load_file: unsafe extern "C" fn(*const c_char, *const LoadParams, *mut *mut c_void) -> c_int,
    model_free: unsafe extern "C" fn(*mut c_void),
    supports: unsafe extern "C" fn(*mut c_void, c_int) -> bool,
    capabilities_init: unsafe extern "C" fn(*mut Capabilities),
    capabilities: unsafe extern "C" fn(*mut c_void, *mut Capabilities) -> c_int,
    session_params: unsafe extern "C" fn(*mut Params),
    session_init: unsafe extern "C" fn(*mut c_void, *const Params, *mut *mut c_void) -> c_int,
    session_free: unsafe extern "C" fn(*mut c_void),
    run_params: unsafe extern "C" fn(*mut Params),
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const Params) -> c_int,
    full_text: unsafe extern "C" fn(*mut c_void) -> *const c_char,
}

/// A C string of the library's.
fn string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the library's strings end with a nul and last until its next call, and this one is copied at once.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}
fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|e| e.to_string())
}

impl Library {
    fn open(folder: &Path) -> Result<Self, String> {
        let contract = std::fs::read_to_string(folder.join("contract.json")).map_err(|e| format!("transcribe.cpp isn't in {}: {e}", folder.display()))?;
        let version = json::from_str::<Value>(&contract).unwrap_or_default()["version"].as_str().unwrap_or_default().to_owned();
        if !version.starts_with(VERSION) {
            return Err(format!("transcribe.cpp {version} isn't one this board can use, which are {VERSION}x"));
        }
        let name = if cfg!(target_os = "macos") { "libtranscribe.dylib" } else { "libtranscribe.so" };
        let path = c_string(&folder.join(name).to_string_lossy())?;
        // SAFETY: opening a library runs its initializers; this one is the board's own dependency, in a process of its own.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            // SAFETY: `dlerror` gives a C string of the last failure, or null.
            return Err(string(unsafe { libc::dlerror() }));
        }
        macro_rules! find {
            ($name:literal) => {{
                // SAFETY: the handle is a library's, and the name a C string.
                let found = unsafe { libc::dlsym(handle, $name.as_ptr()) };
                if found.is_null() {
                    return Err(format!("transcribe.cpp has no {}", $name.to_string_lossy()));
                }
                #[expect(clippy::missing_transmute_annotations, reason = "the type is what each is given to")]
                // SAFETY: it is this function, whose type in this version is the one it is given to.
                let function = unsafe { std::mem::transmute(found) };
                function
            }};
        }
        let struct_size: unsafe extern "C" fn(c_int) -> u64 = find!(c"transcribe_abi_struct_size");
        // SAFETY: it takes any number.
        let [load, session, run, caps] = [0, 1, 2, 4].map(|id| unsafe { struct_size(id) } as usize);
        if (load, caps) != (size_of::<LoadParams>(), size_of::<Capabilities>()) || session.max(run) > size_of::<Params>() {
            return Err("transcribe.cpp's structs aren't the ones this board knows".into());
        }
        let init: unsafe extern "C" fn(*const c_char) -> c_int = find!(c"transcribe_init_backends");
        let own = Self {
            status_string: find!(c"transcribe_status_string"),
            load_params: find!(c"transcribe_model_load_params_init"),
            load_file: find!(c"transcribe_model_load_file"),
            model_free: find!(c"transcribe_model_free"),
            supports: find!(c"transcribe_model_supports"),
            capabilities_init: find!(c"transcribe_capabilities_init"),
            capabilities: find!(c"transcribe_model_get_capabilities"),
            session_params: find!(c"transcribe_session_params_init"),
            session_init: find!(c"transcribe_session_init"),
            session_free: find!(c"transcribe_session_free"),
            run_params: find!(c"transcribe_run_params_init"),
            run: find!(c"transcribe_run"),
            full_text: find!(c"transcribe_full_text"),
        };
        let folder = c_string(&folder.to_string_lossy())?;
        // SAFETY: the folder is a C string.
        own.check(unsafe { init(folder.as_ptr()) }, "starting it")?;
        Ok(own)
    }
    fn check(self, status: c_int, doing: &str) -> Result<(), String> {
        // SAFETY: it takes any status.
        if status == 0 { Ok(()) } else { Err(format!("{doing}: {}", string(unsafe { (self.status_string)(status) }))) }
    }
    fn load(self, path: &str) -> Result<Model, String> {
        let file = c_string(path)?;
        let on = |backend: Option<c_int>| {
            let mut params = LoadParams { size: 0, backend: 0, device: std::ptr::null_mut(), no_mmap: false };
            let mut handle = std::ptr::null_mut();
            // SAFETY: the parameters are the library's struct, set by it first; the file is a C string; the handle is written on success.
            let status = unsafe {
                (self.load_params)(&raw mut params);
                params.backend = backend.unwrap_or(params.backend);
                (self.load_file)(file.as_ptr(), &raw const params, &raw mut handle)
            };
            self.check(status, "loading the model").map(|()| Model { library: self, handle, path: path.to_owned() })
        };
        // A graphics card that can't take it isn't the end of it.
        on(None).or_else(|_| on(Some(CPU)))
    }
}

struct Model {
    library: Library,
    handle: *mut c_void,
    path: String,
}
impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: the handle is a loaded model's, and nothing uses it after this.
        unsafe { (self.library.model_free)(self.handle) }
    }
}
impl Model {
    fn hear(&self, piece: &[f32]) -> Result<String, String> {
        let l = self.library;
        let samples = c_int::try_from(piece.len()).map_err(|e| e.to_string())?;
        let (mut session, mut params) = (std::ptr::null_mut(), Params::default());
        // SAFETY: the parameters are big enough for the library's structs, which it sets first; the model and the session
        // are live, and the samples outlast the call.
        unsafe {
            (l.session_params)(&raw mut params);
            l.check((l.session_init)(self.handle, &raw const params, &raw mut session), "starting a session")?;
            (l.run_params)(&raw mut params);
            let heard = l.check((l.run)(session, piece.as_ptr(), samples, &raw const params), "hearing it");
            let text = heard.map(|()| string((l.full_text)(session)));
            (l.session_free)(session);
            text
        }
    }
    fn transcribe(&self, sound: &[f32]) -> Result<String, String> {
        let l = self.library;
        // SAFETY: the struct is the library's, set by it first, and the model is live.
        let (most_ms, is_long) = unsafe {
            let mut caps: Capabilities = std::mem::zeroed();
            (l.capabilities_init)(&raw mut caps);
            l.check((l.capabilities)(self.handle, &raw mut caps), "reading what the model can do")?;
            (usize::try_from(caps.max_audio_ms).unwrap_or(0), (l.supports)(self.handle, LONG_FORM))
        };
        let pieces = match most_ms {
            0 if is_long => vec![sound],
            0 => audio::pieces(sound, audio::PIECE),
            ms => audio::pieces(sound, audio::PIECE.min(ms * 8)),
        };
        let texts = pieces.into_iter().map(|p| self.hear(p)).collect::<Result<Vec<_>, _>>()?;
        Ok(audio::joined(&texts))
    }
}

#[derive(Default)]
struct Worker {
    library: Option<Library>,
    model: Option<Model>,
}
impl Worker {
    fn answer(&mut self, folder: &Path, line: &str) -> Result<String, String> {
        let request: Value = json::from_str(line).map_err(|_| "the request isn't one")?;
        let word = |name: &str| request[name].as_str().unwrap_or_default();
        let path = word("model");
        let sound = STANDARD.decode(word("audio")).map_err(|_| "the audio isn't base64")?;
        if self.model.as_ref().is_none_or(|m| m.path != path) {
            self.model = None;
            if !Path::new(path).is_file() {
                return Err(format!("the model {path} was not found"));
            }
            let library = match self.library {
                Some(library) => library,
                None => *self.library.insert(Library::open(folder)?),
            };
            self.model = Some(library.load(path)?);
        }
        self.model.as_ref().ok_or("no model")?.transcribe(&audio::samples(&sound))
    }
}

pub fn run(folder: Option<&String>) -> u8 {
    let Some(folder) = folder else {
        eprintln!("usage: huntaway speech-worker <folder of transcribe.cpp>");
        return 2;
    };
    let mut worker = Worker::default();
    for line in std::io::stdin().lock().lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()) {
        let answer = match worker.answer(Path::new(folder), &line) {
            Ok(text) => json!({"text": text}),
            Err(why) => json!({"error": why}),
        };
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() {
            break;
        }
    }
    0
}
