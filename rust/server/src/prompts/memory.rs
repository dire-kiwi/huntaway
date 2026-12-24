//! What an assistant is told of its memory: the files loaded at the start of a run, and what changed since.

use std::collections::HashMap;
use std::fmt::Write as _;

pub const USER_FILE: &str = "USER.md";
pub const MEMORY_FILE: &str = "MEMORY.md";
pub const LOG_DIR: &str = "memory";
/// How much of a file is loaded, in characters and in bytes.
pub const MEMORY_CAP: usize = 8000;
pub const MEMORY_CAP_BYTES: usize = 16 * 1024;
const UPDATE_TAG: &str = "memory-update";
const NOTES_TAG: &str = "memory-notes";
pub const NOTE_TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];

/// A file of notes on a topic, by its frontmatter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub rel: String,
    pub name: String,
    pub description: String,
    pub kind: Option<String>,
    pub keywords: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryFile {
    Missing,
    Empty,
    /// What is loaded of it, and how many characters it has.
    Shown {
        shown: String,
        cut: bool,
        total: usize,
    },
}

#[derive(Clone, Debug)]
pub struct MemoryFacts {
    pub dir: String,
    pub today: String,
    /// The user's file, the memory's, yesterday's log and today's, by their paths.
    pub files: [(String, MemoryFile); 4],
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryChange {
    Whole(MemoryFile),
    /// Lines added at its end.
    Added(String),
}

pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// A file with how it is named, whether its end is what counts, and what is said when it isn't there.
type Labelled<'a> = (&'a str, String, bool, String, &'a MemoryFile);
fn labelled(t: &MemoryFacts) -> [Labelled<'_>; 4] {
    let [user, memory, yesterday, today] = &t.files;
    let missing = |rel: &str, when: &str| format!("`{rel}` isn't there: make it when {when}.");
    [
        (&user.0, user.0.clone(), false, missing(&user.0, "you learn something about the user"), &user.1),
        (&memory.0, memory.0.clone(), false, missing(&memory.0, "there's something to keep"), &memory.1),
        (&yesterday.0, format!("Yesterday's log ({})", yesterday.0), true, "There's no log for yesterday.".into(), &yesterday.1),
        (&today.0, format!("Today's log ({})", today.0), true, "There's no log for today yet.".into(), &today.1),
    ]
}

fn framed(rel: &str, part: &str, text: &str) -> String {
    format!("<memory-file path=\"{rel}\"{part}>\n{}\n</memory-file>", text.trim_end())
}

fn section(rel: &str, label: &str, tail: bool, missing: &str, file: &MemoryFile) -> String {
    let mut s = format!("\n\n### {label}\n\n");
    match file {
        MemoryFile::Missing => s.push_str(missing),
        MemoryFile::Empty => _ = write!(s, "`{rel}` is empty."),
        MemoryFile::Shown { shown, cut, total } => {
            if *cut {
                let over =
                    format!("(`{rel}` is {} characters, over the {} (or {} KB) that are loaded", number(*total), number(MEMORY_CAP), MEMORY_CAP_BYTES / 1024);
                let how = if tail {
                    "this is its end, and the start is left out.)"
                } else {
                    "the rest is cut off below. Make it shorter, moving details to other files.)"
                };
                _ = write!(s, "{over}: {how}\n\n");
            }
            s.push_str(&framed(rel, "", shown));
        }
    }
    s
}

pub fn memory(t: &MemoryFacts) -> String {
    let (cap, dir, today) = (number(MEMORY_CAP), &t.dir, &t.today);
    let types = NOTE_TYPES.map(|n| format!("`{n}`")).join(", ");
    let mut s = format!(
        "\n\n## Your memory\n\nYou remember things between conversations by keeping them in files in your workspace ({dir}), which the board reads \
         at the start of every run and puts below. When they change during a conversation (your own edits, the user's in \
         the Memory tab, a routine's), a later message starts with a `<{UPDATE_TAG}>` saying what they say now, which \
         replaces what's below of them:\n\
         - `{USER_FILE}`: who the user is and their preferences.\n\
         - `{MEMORY_FILE}`: lasting facts, decisions and things to keep in mind.\n\
         - `{LOG_DIR}/YYYY-MM-DD.md`: a log for each day (today is {today}, in the host's time zone). Today's and yesterday's are \
         below; read older ones when you need them.\n\
         - `{LOG_DIR}/<topic>.md`: notes by topic, for what's too long or too seldom needed to keep in `{MEMORY_FILE}`. \
         Only their paths, names and descriptions are below, not what they say. When the user's message names one of a \
         note's keywords, the board puts the note before the message, in a `<{NOTES_TAG}>`. When its topic comes up any \
         other way (in your own work, a routine, or in words that aren't its keywords), read the note at its path before you \
         answer or act on it: don't go on its line below alone.\n\n\
         When the user tells you something worth remembering, or asks you to remember something, write it to `{USER_FILE}` \
         (about them) or `{MEMORY_FILE}` (anything else) straight away, as a short line under a fitting heading: change a line \
         that it updates rather than adding one that contradicts it. When they ask you to forget something, remove it from \
         these files and the daily logs, and say what you removed. Before you end a turn in which something worth keeping \
         happened, add a line or two to today's log (making it if it isn't there): what was asked, what you did, and \
         what's still pending. Keep `{USER_FILE}` and `{MEMORY_FILE}` under {cap} characters each, since only that much of \
         them is loaded: keep details in other files in the workspace and a line here that points to them. Don't keep \
         passwords, tokens or other secrets in your memory. To keep a topic as a note, start its file in \
         `{LOG_DIR}/` with frontmatter between `---` lines: `name`, a one-line `description` of what it's about, \
         `keywords` (a list of words the user would use for it: whole words in any case, and `invoic*` for any word that \
         starts so) and a `type` ({types}) under `metadata`; a file there with no \
         keywords isn't a note. The user can read and edit these files in the board's Memory tab. \
         After each of your turns the board keeps a history of the workspace, in a git repository of its own outside it: \
         the files that `.gitignore` lists and files over 1 MB are left out of it, so keep downloads and the like in a \
         folder it lists."
    );
    for (rel, label, tail, missing, file) in labelled(t) {
        s.push_str(&section(rel, &label, tail, &missing, file));
    }
    s + &notes_index(&t.notes)
}

pub fn notes_index(notes: &[Note]) -> String {
    if notes.is_empty() {
        return format!("\n\n### Notes by topic\n\nThere are no notes by topic in `{LOG_DIR}/` yet.");
    }
    let mut s = format!("\n\n### Notes by topic\n\nRead a note at its path when its topic comes up, unless it's in a `<{NOTES_TAG}>` already:");
    for n in notes {
        let kind = n.kind.as_ref().map(|k| format!(" ({k})")).unwrap_or_default();
        let about = if n.description.is_empty() { String::new() } else { format!(" — {}", n.description) };
        _ = write!(s, "\n- `{}`{kind}: {}{about}", n.rel, n.name);
    }
    s
}

#[derive(Clone, Debug)]
pub struct NoteLoaded {
    pub note: Note,
    pub file: MemoryFile,
}

/// The notes put before a message, and those that it names besides.
pub fn notes_before(loaded: &[NoteLoaded], more: &[Note]) -> String {
    if loaded.is_empty() && more.is_empty() {
        return String::new();
    }
    let mut body = String::new();
    for NoteLoaded { note, file } in loaded {
        _ = write!(body, "\n\n### {} ({})\n\n", note.name, note.rel);
        let MemoryFile::Shown { shown, cut, total } = file else {
            _ = write!(body, "`{}` has nothing after its frontmatter.", note.rel);
            continue;
        };
        if *cut {
            let (total, cap) = (number(*total), number(MEMORY_CAP));
            _ = write!(body, "(`{}` is {total} characters, over the {cap} that are loaded: read the file for the rest.)\n\n", note.rel);
        }
        body.push_str(&framed(&note.rel, "", shown));
    }
    if !more.is_empty() {
        let named = more.iter().map(|n| format!("`{}`", n.rel)).collect::<Vec<_>>().join(", ");
        _ = write!(body, "\n\nThe message names notes that aren't loaded here too: {named}. Read them if you need them.");
    }
    let intro = "Your notes by topic that this message names a keyword of (or that changed since you were shown them), as they are now, \
                 which replace what you were shown of them before:";
    format!("<{NOTES_TAG}>\n{intro}{body}\n</{NOTES_TAG}>\n\n")
}

/// What changed since a conversation was last told, or all of it when that isn't known.
pub fn memory_update(t: &MemoryFacts, changes: Option<&HashMap<String, MemoryChange>>, notes_changed: bool) -> String {
    let mut body = String::new();
    for (rel, label, tail, missing, file) in labelled(t) {
        match changes.map(|c| c.get(rel)) {
            None => body.push_str(&section(rel, &label, tail, &missing, file)),
            Some(None) => {}
            Some(Some(MemoryChange::Whole(file))) => body.push_str(&section(rel, &label, tail, &missing, file)),
            Some(Some(MemoryChange::Added(added))) => {
                _ = write!(body, "\n\n### {label}: added at its end\n\n{}", framed(rel, " part=\"end\"", added));
            }
        }
    }
    if changes.is_none() || notes_changed {
        body.push_str(&notes_index(&t.notes));
    }
    if body.is_empty() {
        return body;
    }
    let intro = if changes.is_none() {
        format!("Your memory files as they are now (today is {}, in the host's time zone), which replace what you were shown of them before:", t.today)
    } else {
        "Your memory files changed since you were last shown them. What changed, as they are now, which replaces what you were shown of them before:".into()
    };
    format!("<{UPDATE_TAG}>\n{intro}{body}\n</{UPDATE_TAG}>\n\n")
}

pub fn memory_not_loaded(reason: &str) -> String {
    format!("\n\n## Your memory\n\nYour memory isn't loaded: {reason}. Tell the user, so they can fix it.")
}
