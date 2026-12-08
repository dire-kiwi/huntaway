//! Files as Effect's `FileSystem` sees them: whether a program is there (apps/server/src/platform/onPath.ts), a file's
//! text, and the message of a `PlatformError`, which the agents and the user are told.

use std::path::Path;

/// Whether a program is there: a path that exists, or a name in one of `path`'s folders (`onPath`).
pub fn on_path(path: &str, program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).exists();
    }
    path.split(':')
        .filter(|d| !d.is_empty())
        .any(|d| Path::new(&format!("{d}/{program}")).exists())
}

/// A file's text as Effect's `readFileString` gives it: bytes that aren't UTF-8 as U+FFFD, and no byte order mark. For a
/// file a person or another program writes: `std::fs::read_to_string` fails on one bad byte in it.
pub fn read_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(huntaway_protocol::json_text::text_of(&bytes).into_owned())
}

/// How Effect names a file system's error (`SystemErrorTag`, from the errno: platform-node's `handleErrnoException`).
pub fn error_tag(e: &std::io::Error) -> &'static str {
    match e.raw_os_error() {
        Some(libc::ENOENT) => "NotFound",
        Some(libc::EPERM | libc::EACCES) => "PermissionDenied",
        Some(libc::EEXIST) => "AlreadyExists",
        Some(libc::ENOTDIR | libc::EISDIR | libc::ELOOP) => "BadResource",
        Some(libc::EBUSY) => "Busy",
        _ => "Unknown",
    }
}

/// A `PlatformError`'s message: `FileSystem.<method>` of `path` failed with `e`.
pub fn error_message(method: &str, path: &str, e: &std::io::Error) -> String {
    format!("{}: FileSystem.{method} ({path})", error_tag(e))
}

/// An absolute path with its `.`, `..`, empty parts and last slash worked out from its text alone (Node's
/// `path.resolve`; `fs.realpath` does it before it looks).
pub fn resolve(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_a_byte_that_isnt_utf8_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, b"\xef\xbb\xbf{\"a\":\"caf\xe9\"}").unwrap();
        assert_eq!(read_text(&file).unwrap(), "{\"a\":\"caf\u{fffd}\"}");
        assert!(read_text(dir.path().join("none")).is_err());
    }

    #[test]
    fn a_program_is_there_by_its_path_or_its_name_in_a_folder_of_path() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().display().to_string();
        std::fs::write(dir.path().join("agy"), "").unwrap();
        assert!(on_path("", &format!("{at}/agy")));
        assert!(!on_path(&at, &format!("{at}/codex")));
        assert!(on_path(&format!("/nowhere::{at}"), "agy"));
        assert!(!on_path(&format!("/nowhere::{at}"), "codex"));
        assert!(!on_path("", "agy"));
    }

    #[test]
    fn an_error_is_worded_as_effects() {
        let e = std::fs::read("/nowhere/x.png").unwrap_err();
        assert_eq!(
            error_message("readFile", "/nowhere/x.png", &e),
            "NotFound: FileSystem.readFile (/nowhere/x.png)"
        );
    }

    #[test]
    fn a_path_is_resolved_from_its_text() {
        assert_eq!(resolve("/a/./b//../c/"), "/a/c");
        assert_eq!(resolve("/../.."), "/");
    }
}
