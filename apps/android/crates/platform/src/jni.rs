//! The JNI side of the bridge: the natives `start` and `event` of `nz.huntaway.rune.Bridge`, and calls to its `command`.
//!
//! Rune owns `JNI_OnLoad`, so the two natives are bound by their exported names, and `start` hands over the class.

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;

use jni_sys::{JNI_OK, JNI_VERSION_1_6, JNIEnv, JavaVM, jclass, jlong, jmethodID, jobject, jstring, jvalue};

use crate::{Event, arrived};

struct Bridge {
    vm: *mut JavaVM,
    /// A global reference, kept for the life of the process.
    class: jclass,
    command: jmethodID,
}

// SAFETY: a JavaVM pointer, a global reference and a method id are good on every thread for as long as the class is
// loaded, which the global reference sees to.
unsafe impl Send for Bridge {}
// SAFETY: as above; nothing in it changes.
unsafe impl Sync for Bridge {}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Clears a pending exception, which must not be there at the next JNI call. True when there was one.
///
/// # Safety
/// `env` is this thread's.
unsafe fn threw(env: *mut JNIEnv) -> bool {
    // SAFETY: the caller's `env` is valid, and both functions may be called with an exception pending.
    unsafe {
        let threw = (**env).ExceptionCheck.is_some_and(|check| check(env) != 0);
        if let Some(clear) = (**env).ExceptionClear.filter(|_| threw) {
            clear(env);
        }
        threw
    }
}

/// A local reference, let go when dropped: a frame's callback may not return to Java for a while.
struct Local(*mut JNIEnv, jobject);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: made on this thread by `env`, which the raw pointers in here keep it on, and let go only once.
        unsafe {
            if let Some(delete) = (**self.0).DeleteLocalRef {
                delete(self.0, self.1);
            }
        }
    }
}

/// # Safety
/// `env` is this thread's, with no exception pending.
unsafe fn java_string(env: *mut JNIEnv, s: &str) -> Option<Local> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let len = i32::try_from(units.len()).ok()?;
    // SAFETY: `units` outlives the call, which copies `len` of it; the reference made is checked before it is kept.
    unsafe {
        let made = (**env).NewString?(env, units.as_ptr(), len);
        (!threw(env) && !made.is_null()).then(|| Local(env, made))
    }
}

/// # Safety
/// `env` is this thread's and `s` a live `java.lang.String` or null.
unsafe fn rust_string(env: *mut JNIEnv, s: jstring) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: the characters are read before they are released, and their count is the string's own.
    unsafe {
        let len = usize::try_from((**env).GetStringLength?(env, s)).ok()?;
        let release = (**env).ReleaseStringChars?;
        let chars = (**env).GetStringChars?(env, s, ptr::null_mut());
        if chars.is_null() {
            threw(env);
            return None;
        }
        let read = String::from_utf16_lossy(std::slice::from_raw_parts(chars, len));
        release(env, s, chars);
        Some(read)
    }
}

/// Calls `Bridge.command`. Only from a thread of the JVM's, which the UI thread is.
pub fn send(what: &str, id: i64, text: &str) -> bool {
    let Some(bridge) = BRIDGE.get() else { return false };
    let mut env: *mut c_void = ptr::null_mut();
    // SAFETY: `vm` is the process's; `env` is only used when `GetEnv` says this thread has one, and only here. The
    // arguments are what `command(String, long, String)` takes, and live until it returns.
    unsafe {
        let Some(get_env) = (**bridge.vm).GetEnv else { return false };
        if get_env(bridge.vm, &raw mut env, JNI_VERSION_1_6) != JNI_OK {
            return false;
        }
        let env = env.cast::<JNIEnv>();
        let Some(call) = (**env).CallStaticVoidMethodA else { return false };
        let (Some(what), Some(text)) = (java_string(env, what), java_string(env, text)) else { return false };
        let args = [jvalue { l: what.1 }, jvalue { j: id }, jvalue { l: text.1 }];
        call(env, bridge.class, bridge.command, args.as_ptr());
        !threw(env)
    }
}

/// `Bridge.start()`: keeps the class to send commands to.
///
/// # Safety
/// For the JVM alone to call, as the native its name says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_nz_huntaway_rune_Bridge_start(env: *mut JNIEnv, class: jclass) {
    if BRIDGE.get().is_some() {
        return;
    }
    // SAFETY: the JVM calls with this thread's `env` and Bridge's own class; every result is checked before its use.
    let bridge = unsafe {
        let functions = &**env;
        let (Some(get_vm), Some(global), Some(method)) = (functions.GetJavaVM, functions.NewGlobalRef, functions.GetStaticMethodID) else {
            return;
        };
        let mut vm: *mut JavaVM = ptr::null_mut();
        let command = method(env, class, c"command".as_ptr(), c"(Ljava/lang/String;JLjava/lang/String;)V".as_ptr());
        if threw(env) || command.is_null() || get_vm(env, &raw mut vm) != JNI_OK || vm.is_null() {
            return;
        }
        let class = global(env, class);
        if class.is_null() {
            return;
        }
        Bridge { vm, class, command }
    };
    let _first = BRIDGE.set(bridge);
}

/// `Bridge.event(what, id, text)`, from any thread.
///
/// # Safety
/// For the JVM alone to call, as the native its name says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_nz_huntaway_rune_Bridge_event(env: *mut JNIEnv, _class: jclass, what: jstring, id: jlong, text: jstring) {
    // SAFETY: the JVM calls with this thread's `env` and two strings that live until this returns.
    let read = unsafe { (rust_string(env, what), rust_string(env, text)) };
    if let (Some(what), Some(text)) = read {
        arrived(Event { what, id, text });
    }
}
