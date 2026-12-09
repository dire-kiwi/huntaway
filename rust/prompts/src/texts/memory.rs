//! What the assistant (and its routine threads) is told about its memory: memory.ts.

use std::collections::HashMap;

use serde::Deserialize;

use crate::js;

pub const USER_FILE: &str = "USER.md";
pub const MEMORY_FILE: &str = "MEMORY.md";
/// The folder of daily logs.
pub const LOG_DIR: &str = "memory";
/// How many characters of each file a run is told.
pub const MEMORY_CAP: i64 = 8000;
/// And how many bytes.
pub const MEMORY_CAP_BYTES: i64 = 16 * 1024;
/// The tag a memory update is wrapped in.
pub const UPDATE_TAG: &str = "memory-update";
/// The tag notes put before a message are wrapped in (HE-36).
pub const NOTES_TAG: &str = "memory-notes";

/// What a note by topic is about, as Claude Code's memories say.
pub const NOTE_TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];

/// A note by topic (`memory/<topic>.md` with keywords in its frontmatter).
#[derive(Clone, Debug, Deserialize)]
pub struct Note {
    pub rel: String,
    pub name: String,
    pub description: String,
    /// One of [`NOTE_TYPES`], or None.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub keywords: Vec<String>,
}

/// `n` with commas between thousands.
pub fn format_number(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// A memory file as it is read: missing, empty, or `shown` (cut from `total` characters when `cut`).
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "_tag")]
pub enum MemoryFile {
    Missing,
    Empty,
    Shown {
        shown: String,
        cut: bool,
        total: i64,
    },
}

/// A daily log: its path and the file.
#[derive(Clone, Debug, Deserialize)]
pub struct MemoryLog {
    pub rel: String,
    pub file: MemoryFile,
}

/// The assistant's memory as a run is told it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFacts {
    /// The workspace.
    pub dir: String,
    /// The host's date with its weekday: `2026-11-12 (Thursday)`.
    pub today: String,
    pub user: MemoryFile,
    pub memory: MemoryFile,
    pub yesterday_log: MemoryLog,
    pub today_log: MemoryLog,
    /// The notes by topic, by path.
    pub notes: Vec<Note>,
}

/// What changed in a file since the conversation was last told it.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "_tag")]
pub enum MemoryChange {
    Whole { file: MemoryFile },
    Added { added: String },
}

/// The files of `t` in the order they're told: path, heading, whether its end is shown, what's said when it's missing,
/// the file.
fn files(t: &MemoryFacts) -> [(String, String, bool, String, &MemoryFile); 4] {
    [
        (
            USER_FILE.to_string(),
            USER_FILE.to_string(),
            false,
            format!("`{USER_FILE}` isn't there: make it when you learn something about the user."),
            &t.user,
        ),
        (
            MEMORY_FILE.to_string(),
            MEMORY_FILE.to_string(),
            false,
            format!("`{MEMORY_FILE}` isn't there: make it when there's something to keep."),
            &t.memory,
        ),
        (
            t.yesterday_log.rel.clone(),
            format!("Yesterday's log ({})", t.yesterday_log.rel),
            true,
            "There's no log for yesterday.".to_string(),
            &t.yesterday_log.file,
        ),
        (
            t.today_log.rel.clone(),
            format!("Today's log ({})", t.today_log.rel),
            true,
            "There's no log for today yet.".to_string(),
            &t.today_log.file,
        ),
    ]
}

fn section(rel: &str, label: &str, tail: bool, missing: &str, f: &MemoryFile) -> String {
    let mut s = format!("\n\n### {label}\n\n");
    let (shown, cut, total) = match f {
        MemoryFile::Missing => return s + missing,
        MemoryFile::Empty => return s + &format!("`{rel}` is empty."),
        MemoryFile::Shown { shown, cut, total } => (shown, *cut, *total),
    };
    let cap_text = format_number(MEMORY_CAP);
    let cap_kb = MEMORY_CAP_BYTES / 1024;
    let total = format_number(total);
    if cut {
        s += &if tail {
            format!(
                "(`{rel}` is {total} characters, over the {cap_text} (or {cap_kb} KB) that are loaded: this is its end, and the start is left out.)\n\n"
            )
        } else {
            format!(
                concat!(
                    "(`{rel}` is {total} characters, over the {cap_text} (or {cap_kb} KB) that are loaded: the rest is ",
                    "cut off below. Make it shorter, moving details to other files.)\n\n"
                ),
                rel = rel,
                total = total,
                cap_text = cap_text,
                cap_kb = cap_kb
            )
        };
    }
    s + &format!(
        "<memory-file path=\"{rel}\">\n{}\n</memory-file>",
        js::trim_end(shown)
    )
}

/// What the assistant is told about its memory, with its files as they are when the run starts (memory.ts `memory`).
pub fn memory(t: &MemoryFacts) -> String {
    let cap_text = format_number(MEMORY_CAP);
    let types = NOTE_TYPES
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut s = format!(
        concat!(
            "\n\n## Your memory\n\n",
            "You remember things between conversations by keeping them in files in your workspace ({dir}), which the board reads ",
            "at the start of every run and puts below. When they change during a conversation (your own edits, the user's in ",
            "the Memory tab, a routine's), a later message starts with a `<{update}>` saying what they say now, which ",
            "replaces what's below of them:\n",
            "- `{user}`: who the user is and their preferences.\n",
            "- `{mem}`: lasting facts, decisions and things to keep in mind.\n",
            "- `{log}/YYYY-MM-DD.md`: a log for each day (today is {today}, in the host's time zone). Today's and yesterday's are ",
            "below; read older ones when you need them.\n",
            "- `{log}/<topic>.md`: notes by topic, for what's too long or too seldom needed to keep in `{mem}`. ",
            "Only their paths, names and descriptions are below, not what they say. When the user's message names one of a ",
            "note's keywords, the board puts the note before the message, in a `<{notes}>`. When its topic comes up any ",
            "other way (in your own work, a routine, or in words that aren't its keywords), read the note at its path before you ",
            "answer or act on it: don't go on its line below alone.\n\n",
            "When the user tells you something worth remembering, or asks you to remember something, write it to `{user}` ",
            "(about them) or `{mem}` (anything else) straight away, as a short line under a fitting heading: change a line ",
            "that it updates rather than adding one that contradicts it. When they ask you to forget something, remove it from ",
            "these files and the daily logs, and say what you removed. Before you end a turn in which something worth keeping ",
            "happened, add a line or two to today's log (making it if it isn't there): what was asked, what you did, and ",
            "what's still pending. Keep `{user}` and `{mem}` under {cap} characters each, since only that much of ",
            "them is loaded: keep details in other files in the workspace and a line here that points to them. Don't keep ",
            "passwords, tokens or other secrets in your memory. To keep a topic as a note, start its file in ",
            "`{log}/` with frontmatter between `---` lines: `name`, a one-line `description` of what it's about, ",
            "`keywords` (a list of words the user would use for it: whole words in any case, and `invoic*` for any word that ",
            "starts so) and a `type` ({types}) under `metadata`; a file there with no ",
            "keywords isn't a note. The user can read and edit these files in the board's Memory tab. ",
            "After each of your turns the board keeps a history of the workspace, in a git repository of its own outside it: ",
            "the files that `.gitignore` lists and files over 1 MB are left out of it, so keep downloads and the like in a ",
            "folder it lists."
        ),
        dir = t.dir,
        update = UPDATE_TAG,
        user = USER_FILE,
        mem = MEMORY_FILE,
        log = LOG_DIR,
        today = t.today,
        notes = NOTES_TAG,
        cap = cap_text,
        types = types,
    );
    for (rel, label, tail, missing, f) in files(t) {
        s += &section(&rel, &label, tail, &missing, f);
    }
    s + &notes_index(&t.notes)
}

/// The notes' section: a line for each, with its path, type, name and description (HE-36).
pub fn notes_index(notes: &[Note]) -> String {
    let mut s = "\n\n### Notes by topic\n\n".to_string();
    if notes.is_empty() {
        return s + &format!("There are no notes by topic in `{LOG_DIR}/` yet.");
    }
    s += &format!(
        "Read a note at its path when its topic comes up, unless it's in a `<{NOTES_TAG}>` already:"
    );
    for n in notes {
        let kind = n
            .kind
            .as_ref()
            .map(|k| format!(" ({k})"))
            .unwrap_or_default();
        let description = if n.description.is_empty() {
            String::new()
        } else {
            format!(" — {}", n.description)
        };
        s += &format!("\n- `{}`{kind}: {}{description}", n.rel, n.name);
    }
    s
}

/// A note put before a message: its body as the board read it, or cut (HE-36).
#[derive(Clone, Debug, Deserialize)]
pub struct NoteLoaded {
    pub note: Note,
    pub file: MemoryFile,
}

/// What a run is told of its notes before its message: the notes `loaded`, and the others its message named that
/// aren't (`more`). "" for none.
pub fn notes_before(loaded: &[NoteLoaded], more: &[Note]) -> String {
    if loaded.is_empty() && more.is_empty() {
        return String::new();
    }
    let cap_text = format_number(MEMORY_CAP);
    let mut body = String::new();
    for NoteLoaded { note, file } in loaded {
        body += &format!("\n\n### {} ({})\n\n", note.name, note.rel);
        let MemoryFile::Shown { shown, cut, total } = file else {
            body += &format!("`{}` has nothing after its frontmatter.", note.rel);
            continue;
        };
        if *cut {
            body += &format!(
                "(`{}` is {} characters, over the {cap_text} that are loaded: read the file for the rest.)\n\n",
                note.rel,
                format_number(*total)
            );
        }
        body += &format!(
            "<memory-file path=\"{}\">\n{}\n</memory-file>",
            note.rel,
            js::trim_end(shown)
        );
    }
    if !more.is_empty() {
        let names = more
            .iter()
            .map(|n| format!("`{}`", n.rel))
            .collect::<Vec<_>>()
            .join(", ");
        body += &format!(
            "\n\nThe message names notes that aren't loaded here too: {names}. Read them if you need them."
        );
    }
    let intro = concat!(
        "Your notes by topic that this message names a keyword of (or that changed since you were shown them), as they are now, ",
        "which replace what you were shown of them before:"
    );
    format!("<{NOTES_TAG}>\n{intro}{body}\n</{NOTES_TAG}>\n\n")
}

/// What a later run of a conversation is told before its message: all of `t` (`changes` None), or the files `changes`
/// names (by path) as they changed, and the notes' list when `notes_changed`. "" when nothing did.
pub fn memory_update(
    t: &MemoryFacts,
    changes: Option<&HashMap<String, MemoryChange>>,
    notes_changed: bool,
) -> String {
    let mut body = String::new();
    for (rel, label, tail, missing, f) in files(t) {
        let Some(changes) = changes else {
            body += &section(&rel, &label, tail, &missing, f);
            continue;
        };
        match changes.get(&rel) {
            None => {}
            Some(MemoryChange::Whole { file }) => {
                body += &section(&rel, &label, tail, &missing, file)
            }
            Some(MemoryChange::Added { added }) => {
                body += &format!(
                    "\n\n### {label}: added at its end\n\n<memory-file path=\"{rel}\" part=\"end\">\n{}\n</memory-file>",
                    js::trim_end(added)
                )
            }
        }
    }
    if changes.is_none() || notes_changed {
        body += &notes_index(&t.notes);
    }
    if body.is_empty() {
        return String::new();
    }
    let intro = match changes {
        None => format!(
            "Your memory files as they are now (today is {}, in the host's time zone), which replace what you were shown of them before:",
            t.today
        ),
        Some(_) => "Your memory files changed since you were last shown them. What changed, as they are now, which replaces what you were shown of them before:".to_string(),
    };
    format!("<{UPDATE_TAG}>\n{intro}{body}\n</{UPDATE_TAG}>\n\n")
}

/// What the assistant is told when its memory can't be loaded (`reason`).
pub fn memory_not_loaded(reason: &str) -> String {
    format!(
        "\n\n## Your memory\n\nYour memory isn't loaded: {reason}. Tell the user, so they can fix it."
    )
}
