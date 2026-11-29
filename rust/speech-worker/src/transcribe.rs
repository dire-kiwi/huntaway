//! transcribe.cpp (https://github.com/handy-computer/transcribe.cpp) through its C API, loaded at run time: the same
//! prebuilt library the TS worker loads through `transcribe-cpp` (koffi), from the same npm package
//! (`@transcribe-cpp/<platform>`), so the two workers run the same engine on the same GGUF models. Only what the
//! worker uses is bound: loading a model (on the backend transcribe.cpp picks, or the CPU), its capabilities, and one
//! offline run per piece of audio.
//!
//! The library is found as the `transcribe-cpp` binding finds it (its `loader.js`): `TRANSCRIBE_LIBRARY`, else the
//! platform package, here looked for in a `node_modules` above this binary or the working folder (a checkout's, after
//! `pnpm install`). The package's `contract.json` must name the header this binding was written against, and the
//! library's version and struct layouts must agree with it (`abi.js`), else it isn't used.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

use libloading::Library;

/// The binding's version (transcribe-cpp's `package.json`): the library's base version must be this one.
pub const VERSION: &str = "0.4.2";
/// The public header's digest this binding was written against (`PUBLIC_HEADER_HASH`).
pub const HEADER_HASH: &str = "f99ad4169374b8f3";

const OK: c_int = 0;
const ERR_BACKEND: c_int = 8;
const ERR_ABORTED: c_int = 13;
const ERR_OUTPUT_TRUNCATED: c_int = 18;
const ERR_OUTPUT_REPETITION: c_int = 19;

const ABI_MODEL_LOAD_PARAMS: c_int = 0;
const ABI_SESSION_PARAMS: c_int = 1;
const ABI_RUN_PARAMS: c_int = 2;
const ABI_CAPABILITIES: c_int = 4;

/// `transcribe_backend`: what transcribe.cpp picks, and the CPU.
pub const BACKEND_AUTO: c_int = 0;
pub const BACKEND_CPU: c_int = 1;

const TASK_TRANSCRIBE: c_int = 0;
const TIMESTAMPS_AUTO: c_int = 1;
const FEATURE_LONG_FORM: c_int = 2;

#[cfg(target_os = "macos")]
const LIB_NAME: &str = "libtranscribe.dylib";
#[cfg(target_os = "windows")]
const LIB_NAME: &str = "transcribe.dll";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const LIB_NAME: &str = "libtranscribe.so";

// The structs, as `_generated.js`'s STRUCT_LAYOUT gives them (checked in the tests, and against the library on load).

#[repr(C)]
pub struct ModelLoadParams {
    struct_size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
}

#[repr(C)]
pub struct SessionParams {
    struct_size: u64,
    n_threads: c_int,
    kv_type: c_int,
    n_ctx: i32,
}

#[repr(C)]
pub struct RunParams {
    struct_size: u64,
    task: c_int,
    timestamps: c_int,
    pnc: c_int,
    itn: c_int,
    diarize: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *mut c_void,
    spec_k_drafts: i32,
    vocabulary: *mut c_void,
    n_vocabulary: i32,
    prompt: *const c_char,
    prefix: *const c_char,
}

#[repr(C)]
pub struct Capabilities {
    struct_size: u64,
    native_sample_rate: i32,
    n_languages: c_int,
    languages: *mut c_void,
    max_timestamp_kind: c_int,
    supports_language_detect: bool,
    supports_translate: bool,
    supports_streaming: bool,
    supports_spec_decode: bool,
    max_audio_ms: i64,
    n_translate_target_languages: c_int,
    translate_target_languages: *mut c_void,
}

type LogCb = extern "C" fn(c_int, *const c_char, *mut c_void);

/// The functions the worker calls, taken from the library once.
struct Api {
    version: unsafe extern "C" fn() -> *const c_char,
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
    abi_struct_size: unsafe extern "C" fn(c_int) -> u64,
    abi_struct_align: unsafe extern "C" fn(c_int) -> u64,
    init_backends: unsafe extern "C" fn(*const c_char) -> c_int,
    init_backends_default: unsafe extern "C" fn() -> c_int,
    device_count: unsafe extern "C" fn() -> c_int,
    log_set: unsafe extern "C" fn(Option<LogCb>, *mut c_void),
    model_load_params_init: unsafe extern "C" fn(*mut ModelLoadParams),
    model_load_file:
        unsafe extern "C" fn(*const c_char, *const ModelLoadParams, *mut *mut c_void) -> c_int,
    model_free: unsafe extern "C" fn(*mut c_void),
    model_supports: unsafe extern "C" fn(*mut c_void, c_int) -> bool,
    capabilities_init: unsafe extern "C" fn(*mut Capabilities),
    model_get_capabilities: unsafe extern "C" fn(*mut c_void, *mut Capabilities) -> c_int,
    session_params_init: unsafe extern "C" fn(*mut SessionParams),
    session_init:
        unsafe extern "C" fn(*mut c_void, *const SessionParams, *mut *mut c_void) -> c_int,
    session_free: unsafe extern "C" fn(*mut c_void),
    run_params_init: unsafe extern "C" fn(*mut RunParams),
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int,
    full_text: unsafe extern "C" fn(*mut c_void) -> *const c_char,
}

/// The loaded library, its backends initialized.
pub struct Engine {
    api: Api,
    _library: Library,
}

/// Where the library is, and the folder of its sibling libraries and backend modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub library: PathBuf,
    pub artifact_dir: PathBuf,
}

/// The platform package's name for this host (`loader.js`'s `platformTuple`), or None.
pub fn platform_tuple() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64-metal"),
        ("macos", "x86_64") => Some("darwin-x64-cpu"),
        ("linux", "x86_64") => Some("linux-x64-cpu-vulkan"),
        ("linux", "aarch64") => Some("linux-arm64-cpu-vulkan"),
        ("windows", "x86_64") => Some("win32-x64-cpu-vulkan"),
        _ => None,
    }
}

/// "0.0.1.post3" is "0.0.1" (`baseVersion`).
fn base_version(v: &str) -> &str {
    let v = v.trim();
    let mut end = 0;
    let mut digits = false;
    for (i, c) in v.char_indices() {
        if c.is_ascii_digit() {
            digits = true;
            end = i + 1;
        } else if c == '.' && digits {
            digits = false;
        } else {
            break;
        }
    }
    if end == 0 { v } else { &v[..end] }
}

/// The platform package's folders a `node_modules` under `base` may hold: npm's layout, and pnpm's store.
fn package_dirs(base: &Path, tuple: &str) -> [PathBuf; 2] {
    let nm = base.join("node_modules");
    [
        nm.join("@transcribe-cpp").join(tuple),
        nm.join(".pnpm")
            .join(format!("@transcribe-cpp+{tuple}@{VERSION}"))
            .join("node_modules/@transcribe-cpp")
            .join(tuple),
    ]
}

/// The platform package in `dir`, checked as `loader.js` checks it.
fn from_package(dir: &Path, tuple: &str) -> Result<Resolved, String> {
    let provider = format!("@transcribe-cpp/{tuple}");
    let file = dir.join("contract.json");
    let contract: serde_json::Value = std::fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .map_err(|e| {
            format!(
                "provider {provider} is missing a readable contract.json at {}: {e}",
                file.display()
            )
        })?;
    let hash = contract["header_hash"].as_str().unwrap_or("");
    if hash != HEADER_HASH {
        return Err(format!(
            "provider {provider} was built against header hash {hash} but this binding expects {HEADER_HASH}. Reinstall matching packages."
        ));
    }
    if let Some(v) = contract["version"].as_str()
        && !v.is_empty()
        && base_version(v) != VERSION
    {
        return Err(format!(
            "provider {provider} is version {v} but this binding is {VERSION}. Pre-1.0 requires an exact base-version match."
        ));
    }
    let library = dir.join(LIB_NAME);
    if !library.exists() {
        return Err(format!(
            "provider {provider} at {} is missing {LIB_NAME} — the package is partially installed. Delete node_modules and reinstall.",
            dir.display()
        ));
    }
    Ok(Resolved {
        library,
        artifact_dir: dir.to_path_buf(),
    })
}

/// The library to load: `override_path` (`TRANSCRIBE_LIBRARY`), else the platform package in a `node_modules` above one
/// of `roots`.
pub fn resolve(override_path: Option<&Path>, roots: &[PathBuf]) -> Result<Resolved, String> {
    if let Some(path) = override_path {
        if !path.exists() {
            return Err(format!(
                "TRANSCRIBE_LIBRARY points at a missing file: {}",
                path.display()
            ));
        }
        return Ok(Resolved {
            library: path.to_path_buf(),
            artifact_dir: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
        });
    }
    let Some(tuple) = platform_tuple() else {
        return Err(format!(
            "No transcribe.cpp native library found: no prebuilt @transcribe-cpp provider exists for {}-{}.",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    };
    for root in roots {
        for base in root.ancestors() {
            for dir in package_dirs(base, tuple) {
                if dir.is_dir() {
                    return from_package(&dir, tuple);
                }
            }
        }
    }
    Err(format!(
        "No transcribe.cpp native library found: @transcribe-cpp/{tuple}@{VERSION} is not installed in a node_modules above {}. Set TRANSCRIBE_LIBRARY to its {LIB_NAME}, or install the server's packages (pnpm install).",
        roots
            .iter()
            .map(|r| r.display().to_string())
            .collect::<Vec<_>>()
            .join(" or ")
    ))
}

extern "C" fn quiet(_level: c_int, _message: *const c_char, _user: *mut c_void) {}

fn text_of(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: the library gives NUL-terminated strings that live at least until the next call on their owner.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// A path or text as C takes it.
fn c_text(s: &str, what: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| format!("{what} contains a NUL character"))
}

macro_rules! symbol {
    ($lib:expr, $name:literal) => {
        // SAFETY: the symbol's type is the C header's (checked by the header hash and the struct layouts).
        *unsafe { $lib.get(concat!($name, "\0").as_bytes()) }
            .map_err(|e| format!("transcribe.cpp has no {}: {e}", $name))?
    };
}

impl Engine {
    /// Loads the library, checks it is the one this binding was written for, and initializes its backends
    /// (`native.js`: `loadLibrary` then `initialize`).
    pub fn load(resolved: &Resolved) -> Result<Engine, String> {
        // SAFETY: loading a library runs its initializers; this is the library the package ships for this platform.
        let library = unsafe { Library::new(&resolved.library) }
            .map_err(|e| format!("loading {}: {e}", resolved.library.display()))?;
        let api = Api {
            version: symbol!(library, "transcribe_version"),
            status_string: symbol!(library, "transcribe_status_string"),
            abi_struct_size: symbol!(library, "transcribe_abi_struct_size"),
            abi_struct_align: symbol!(library, "transcribe_abi_struct_align"),
            init_backends: symbol!(library, "transcribe_init_backends"),
            init_backends_default: symbol!(library, "transcribe_init_backends_default"),
            device_count: symbol!(library, "transcribe_device_count"),
            log_set: symbol!(library, "transcribe_log_set"),
            model_load_params_init: symbol!(library, "transcribe_model_load_params_init"),
            model_load_file: symbol!(library, "transcribe_model_load_file"),
            model_free: symbol!(library, "transcribe_model_free"),
            model_supports: symbol!(library, "transcribe_model_supports"),
            capabilities_init: symbol!(library, "transcribe_capabilities_init"),
            model_get_capabilities: symbol!(library, "transcribe_model_get_capabilities"),
            session_params_init: symbol!(library, "transcribe_session_params_init"),
            session_init: symbol!(library, "transcribe_session_init"),
            session_free: symbol!(library, "transcribe_session_free"),
            run_params_init: symbol!(library, "transcribe_run_params_init"),
            run: symbol!(library, "transcribe_run"),
            full_text: symbol!(library, "transcribe_full_text"),
        };
        let engine = Engine {
            api,
            _library: library,
        };
        engine.verify()?;
        // SAFETY: the C API's calls, with the arguments the header asks for. The log callback is installed once, before
        // the backends start threads, as `native.js` does; like the TS worker's (no handler), it drops what it is told.
        unsafe {
            (engine.api.log_set)(Some(quiet), ptr::null_mut());
            let dir = c_text(
                &resolved.artifact_dir.to_string_lossy(),
                "the library's folder",
            )?;
            let mut status = (engine.api.init_backends)(dir.as_ptr());
            if status != OK {
                status = (engine.api.init_backends_default)();
            }
            if status == OK && (engine.api.device_count)() <= 0 {
                status = ERR_BACKEND;
            }
            if status != OK {
                return Err(format!(
                    "transcribe_init_backends found no usable compute device in {}: {} (status {status})",
                    resolved.artifact_dir.display(),
                    engine.status(status)
                ));
            }
        }
        Ok(engine)
    }

    /// The library's version and its structs' layouts agree with this binding (`abi.js`, `native.js`).
    fn verify(&self) -> Result<(), String> {
        // SAFETY: plain queries with no arguments to check.
        let version = text_of(unsafe { (self.api.version)() });
        if base_version(&version) != VERSION {
            return Err(format!(
                "native library is version {version} but this binding is {VERSION} (pre-1.0 requires an exact base-version match)"
            ));
        }
        let ours = [
            (
                "transcribe_model_load_params",
                ABI_MODEL_LOAD_PARAMS,
                size_of::<ModelLoadParams>(),
                align_of::<ModelLoadParams>(),
            ),
            (
                "transcribe_session_params",
                ABI_SESSION_PARAMS,
                size_of::<SessionParams>(),
                align_of::<SessionParams>(),
            ),
            (
                "transcribe_run_params",
                ABI_RUN_PARAMS,
                size_of::<RunParams>(),
                align_of::<RunParams>(),
            ),
            (
                "transcribe_capabilities",
                ABI_CAPABILITIES,
                size_of::<Capabilities>(),
                align_of::<Capabilities>(),
            ),
        ];
        let mut mismatches = Vec::new();
        for (name, id, size, align) in ours {
            // SAFETY: as above.
            let (native_size, native_align) = unsafe {
                (
                    (self.api.abi_struct_size)(id),
                    (self.api.abi_struct_align)(id),
                )
            };
            if native_size != size as u64 {
                mismatches.push(format!("{name}: size {size} != native {native_size}"));
            }
            if native_align != align as u64 {
                mismatches.push(format!("{name}: align {align} != native {native_align}"));
            }
        }
        if mismatches.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "transcribe_cpp ABI layout check failed — this is a version/build skew between the binding and the native library:\n  {}",
                mismatches.join("\n  ")
            ))
        }
    }

    fn status(&self, status: c_int) -> String {
        // SAFETY: any status has a string.
        text_of(unsafe { (self.api.status_string)(status) })
    }

    fn check(&self, status: c_int, context: &str) -> Result<(), String> {
        if status == OK {
            Ok(())
        } else {
            Err(format!(
                "{context}: {} (status {status})",
                self.status(status)
            ))
        }
    }

    /// The model in the file `path`, on `backend` (`TranscribeModel.load`).
    pub fn load_model(&self, path: &str, backend: c_int) -> Result<Model<'_>, String> {
        let file = c_text(path, "the model's path")?;
        let mut handle = ptr::null_mut();
        // SAFETY: params are filled by their init (which sets `struct_size`), then the one field changed; `handle` is
        // an out pointer.
        let status = unsafe {
            let mut params = std::mem::zeroed::<ModelLoadParams>();
            (self.api.model_load_params_init)(&mut params);
            params.backend = backend;
            (self.api.model_load_file)(file.as_ptr(), &params, &mut handle)
        };
        self.check(status, &format!("loading model {path}"))?;
        if handle.is_null() {
            return Err(format!("model load returned a null handle for {path}"));
        }
        Ok(Model {
            engine: self,
            handle,
        })
    }
}

/// A loaded model, freed when dropped.
pub struct Model<'e> {
    engine: &'e Engine,
    handle: *mut c_void,
}

impl Model<'_> {
    /// The longest audio it takes at once, in milliseconds; 0 for no limit (`capabilities.maxAudioMs`).
    pub fn max_audio_ms(&self) -> Result<i64, String> {
        let api = &self.engine.api;
        // SAFETY: an accessor reads `struct_size` (set by the init) and fills the rest.
        let (status, caps) = unsafe {
            let mut caps = std::mem::zeroed::<Capabilities>();
            (api.capabilities_init)(&mut caps);
            ((api.model_get_capabilities)(self.handle, &mut caps), caps)
        };
        self.engine.check(status, "reading capabilities")?;
        Ok(caps.max_audio_ms)
    }

    /// Whether it transcribes long audio in one run (`supports("long_form")`).
    pub fn long_form(&self) -> bool {
        // SAFETY: a query on a live model.
        unsafe { (self.engine.api.model_supports)(self.handle, FEATURE_LONG_FORM) }
    }

    /// What it hears in `pcm` (16 kHz mono samples): one session, one run, freed after (`model.transcribe`).
    pub fn transcribe(&self, pcm: &[f32]) -> Result<String, String> {
        if pcm.is_empty() {
            return Err("PCM is empty".into());
        }
        let n = c_int::try_from(pcm.len()).map_err(|_| "the audio is too long".to_string())?;
        let api = &self.engine.api;
        let mut session = ptr::null_mut();
        // SAFETY: as in `load_model`; the session is freed below whatever the run gives.
        let status = unsafe {
            let mut params = std::mem::zeroed::<SessionParams>();
            (api.session_params_init)(&mut params);
            (api.session_init)(self.handle, &params, &mut session)
        };
        self.engine.check(status, "opening session")?;
        if session.is_null() {
            return Err("session init returned a null handle".into());
        }
        // SAFETY: the run reads `pcm` and the params, both alive across the call; the text is copied before the free.
        unsafe {
            let mut params = std::mem::zeroed::<RunParams>();
            (api.run_params_init)(&mut params);
            params.task = TASK_TRANSCRIBE;
            params.timestamps = TIMESTAMPS_AUTO;
            let status = (api.run)(session, pcm.as_ptr(), n, &params);
            let result = match status {
                ERR_ABORTED => Err("run aborted".to_string()),
                ERR_OUTPUT_REPETITION => Err("run stopped: output began repeating".to_string()),
                ERR_OUTPUT_TRUNCATED => Err("run output truncated".to_string()),
                _ => self
                    .engine
                    .check(status, "transcribe_run")
                    .map(|()| text_of((api.full_text)(session))),
            };
            (api.session_free)(session);
            result
        }
    }
}

impl Drop for Model<'_> {
    fn drop(&mut self) {
        // SAFETY: its sessions are all freed (each run frees its own).
        unsafe { (self.engine.api.model_free)(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn structs_are_laid_out_as_the_header_says() {
        // _generated.js's STRUCT_LAYOUT.
        assert_eq!(
            (size_of::<ModelLoadParams>(), align_of::<ModelLoadParams>()),
            (32, 8)
        );
        assert_eq!(offset_of!(ModelLoadParams, backend), 8);
        assert_eq!(offset_of!(ModelLoadParams, device), 16);
        assert_eq!(offset_of!(ModelLoadParams, no_mmap), 24);
        assert_eq!(
            (size_of::<SessionParams>(), align_of::<SessionParams>()),
            (24, 8)
        );
        assert_eq!(offset_of!(SessionParams, kv_type), 12);
        assert_eq!(offset_of!(SessionParams, n_ctx), 16);
        assert_eq!((size_of::<RunParams>(), align_of::<RunParams>()), (104, 8));
        assert_eq!(offset_of!(RunParams, diarize), 24);
        assert_eq!(offset_of!(RunParams, language), 32);
        assert_eq!(offset_of!(RunParams, keep_special_tags), 48);
        assert_eq!(offset_of!(RunParams, family), 56);
        assert_eq!(offset_of!(RunParams, spec_k_drafts), 64);
        assert_eq!(offset_of!(RunParams, n_vocabulary), 80);
        assert_eq!(offset_of!(RunParams, prefix), 96);
        assert_eq!(
            (size_of::<Capabilities>(), align_of::<Capabilities>()),
            (56, 8)
        );
        assert_eq!(offset_of!(Capabilities, max_timestamp_kind), 24);
        assert_eq!(offset_of!(Capabilities, supports_spec_decode), 31);
        assert_eq!(offset_of!(Capabilities, max_audio_ms), 32);
        assert_eq!(offset_of!(Capabilities, translate_target_languages), 48);
    }

    #[test]
    fn base_versions_drop_their_suffix() {
        assert_eq!(base_version("0.0.1.post3"), "0.0.1");
        assert_eq!(base_version(" 0.4.2-rc1 "), "0.4.2");
        assert_eq!(base_version("0.4.2"), "0.4.2");
        assert_eq!(base_version("dev"), "dev");
    }

    #[test]
    fn a_missing_override_or_package_says_so() {
        let e = resolve(Some(Path::new("/nonexistent/libtranscribe.so")), &[]).unwrap_err();
        assert_eq!(
            e,
            "TRANSCRIBE_LIBRARY points at a missing file: /nonexistent/libtranscribe.so"
        );
        let dir = tempfile::tempdir().unwrap();
        let e = resolve(None, &[dir.path().to_path_buf()]).unwrap_err();
        assert!(
            e.starts_with("No transcribe.cpp native library found"),
            "{e}"
        );
    }
}
