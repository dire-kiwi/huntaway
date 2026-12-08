//! What the composer works out with nothing drawn (G3.4): the permission modes and their cycle (ModeSelect.tsx), the
//! field's placeholder and the queued message's note (Composer.tsx), the draft after a send or an unqueue
//! (@huntaway/client's `draftAfterSend`, `draftWithQueued`, `afterSend`, `splitAttachments`, `withAttachments`), where
//! what's dictated goes (`insertDictation`), the `/` menu's items (SkillMenu.tsx) and the `@` list's projects and tasks
//! with the keys a text mentions (refCompletion.ts). Each is the TypeScript's, with its cases.

use huntaway_client::board::Board;
use huntaway_client::storage::{AttachmentRef, ComposerDraft};
use huntaway_protocol::domain::{PermissionMode, Status, Task, TaskKind};
use huntaway_widgets::Icon;
use serde_json::Value;

use crate::task::model as task_model;

// ---- permission modes (ModeSelect.tsx, PERMISSION_MODES) ------------------------------------------------------------

/// A permission mode as the menu lists it: its wire id, label and what it does.
pub struct ModeInfo {
    pub mode: PermissionMode,
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

pub const MODES: [ModeInfo; 6] = [
    ModeInfo {
        mode: PermissionMode::Default,
        id: "default",
        label: "Ask",
        description: "Approve each tool call in the thread",
    },
    ModeInfo {
        mode: PermissionMode::AcceptEdits,
        id: "acceptEdits",
        label: "Accept edits",
        description: "Approve file edits automatically, ask for the rest",
    },
    ModeInfo {
        mode: PermissionMode::Auto,
        id: "auto",
        label: "Auto",
        description: "Claude's classifier approves routine actions and blocks risky ones",
    },
    ModeInfo {
        mode: PermissionMode::Plan,
        id: "plan",
        label: "Plan",
        description: "Explore read-only and propose a plan for approval first",
    },
    ModeInfo {
        mode: PermissionMode::DontAsk,
        id: "dontAsk",
        label: "Don't ask",
        description: "Never prompt; deny anything not already allowed",
    },
    ModeInfo {
        mode: PermissionMode::BypassPermissions,
        id: "bypassPermissions",
        label: "Bypass",
        description: "Approve everything without asking",
    },
];

pub fn mode_info(mode: PermissionMode) -> &'static ModeInfo {
    MODES.iter().find(|m| m.mode == mode).unwrap_or(&MODES[0])
}

/// A mode's icon and colour (`MODE_STYLE`).
pub fn mode_style(mode: PermissionMode) -> (Icon, gpui::Rgba) {
    use huntaway_widgets::theme::{self, tw};
    match mode {
        PermissionMode::Default => (Icon::ShieldQuestion, theme::muted()),
        PermissionMode::AcceptEdits => (Icon::Pencil, tw::violet_300()),
        PermissionMode::Auto => (Icon::Sparkles, tw::sky_300()),
        PermissionMode::Plan => (Icon::Map, tw::emerald_300()),
        PermissionMode::DontAsk => (Icon::Ban, tw::amber_300()),
        PermissionMode::BypassPermissions => (Icon::ShieldOff, tw::red_300()),
    }
}

/// The mode Shift+Tab goes to from `mode`, as Claude Code cycles: the riskier ones are picked from the menu.
pub fn next_mode(mode: PermissionMode) -> PermissionMode {
    const CYCLE: [PermissionMode; 4] = [
        PermissionMode::Default,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Plan,
    ];
    match CYCLE.iter().position(|m| *m == mode) {
        Some(i) => CYCLE[(i + 1) % CYCLE.len()],
        None => PermissionMode::Default,
    }
}

/// The task's mode, what it inherits, and where that comes from (`useModeControl`).
pub struct ModeControl {
    pub mode: PermissionMode,
    pub inherited: PermissionMode,
    pub source: &'static str,
    pub overridden: bool,
}

pub fn mode_control(board: &Board, host: &str, task: &Task) -> ModeControl {
    let project = task_model::project_of(board, host, task).and_then(|p| p.permission_mode);
    let host_mode = board
        .host_settings
        .get(host)
        .and_then(|s| s.default_permission_mode);
    let inherited = project.or(host_mode).unwrap_or(PermissionMode::Default);
    let source = if project.is_some() {
        "project default"
    } else if host_mode.is_some() {
        "host default"
    } else {
        "default"
    };
    ModeControl {
        mode: task.permission_mode.unwrap_or(inherited),
        inherited,
        source,
        overridden: task.permission_mode.is_some(),
    }
}

// ---- the field and the queued message (Composer.tsx) ----------------------------------------------------------------

/// Queued in In progress until the tasks it depends on are merged (`dependencyQueued`).
pub fn dependency_queued(t: &Task) -> bool {
    t.waiting && t.status == Status::InProgress && !t.running && t.limit_reset_at.is_none()
}

/// Queued in In progress until its config's usage limit resets (`limitQueued`).
pub fn limit_queued(t: &Task) -> bool {
    t.waiting && t.status == Status::InProgress && !t.running && t.limit_reset_at.is_some()
}

/// Its agent is at work: running, and not idle with only background work left (HA-405).
pub fn working(t: &Task) -> bool {
    t.running && !task_model::background_idle(t)
}

/// Whether the composer can send with nothing typed, to start the agent: a task never run, not the assistant, the pens'
/// threads or a stack's (HE-105).
pub fn can_start_empty(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && t.session_id.is_none()
        && !t.running
        && !task_model::is_assistant(t)
        && !task_model::is_pens_thread(t)
        && !task_model::is_stack_thread(t)
}

/// The field's placeholder: what a message does now. `own` is the thread kind's (the assistant's…); `touch` leaves
/// out the keys; `comments` are the comments on the diff waiting to go with it.
pub fn placeholder(t: &Task, own: Option<&str>, touch: bool, comments: usize) -> String {
    if comments > 0 {
        let (s, it) = if comments == 1 {
            ("", "it")
        } else {
            ("s", "them")
        };
        return format!("Add a message to the comment{s}, or press Enter to send {it}…");
    }
    if working(t) {
        return if t.queued_message.is_some() && !t.steerable {
            "Add to the queued message…".into()
        } else if t.steerable {
            format!(
                "Message the agent: it reads it after its current step{}…",
                if touch {
                    ""
                } else {
                    ", or Alt+Enter to queue it for after its turn"
                }
            )
        } else {
            "Queue a message for when the agent finishes…".into()
        };
    }
    if dependency_queued(t) || limit_queued(t) {
        return "Queue a message for when its agent starts…".into();
    }
    own.map(str::to_owned).unwrap_or_else(|| {
        if can_start_empty(t) {
            "Add extra instructions, or press Enter to start".into()
        } else {
            "Reply to the agent…".into()
        }
    })
}

/// What the queued message's row says of when it goes.
pub fn queued_note(t: &Task) -> &'static str {
    if t.running {
        "Queued: sends when the agent finishes its turn, or press Stop to send it now"
    } else if dependency_queued(t) {
        "Queued: sends when the agent starts, once the tasks it depends on are merged"
    } else if limit_queued(t) {
        "Queued: sends when the agent carries on, once its usage limit resets"
    } else {
        "Queued: sends with the next message"
    }
}

/// "session 1a2b3c4d", or "new session".
pub fn session_label(t: &Task) -> String {
    match &t.session_id {
        Some(s) => format!("session {}", s.chars().take(8).collect::<String>()),
        None => "new session".into(),
    }
}

// ---- drafts and attachments (@huntaway/client's misc.ts and send.ts) ------------------------------------------------

const HEADER: &str = "Attached files:";

/// `text` with the attachments listed after it, as the agent reads them (`withAttachments`).
pub fn with_attachments(text: &str, files: &[AttachmentRef]) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    let list = std::iter::once(HEADER.to_string())
        .chain(files.iter().map(|f| format!("- {}", f.path)))
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        list
    } else {
        format!("{}\n\n{list}", text.trim_end())
    }
}

/// An attachment's line (`- <…>/attachments/<hex id>/<name>`), read back.
fn attachment_line(line: &str) -> Option<AttachmentRef> {
    let path = line.strip_prefix("- ")?;
    let (dir, name) = path.rsplit_once('/')?;
    let (dir, id) = dir.rsplit_once('/')?;
    let ok_id = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
    let ok_name = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    (dir.ends_with("/attachments") && ok_id && ok_name).then(|| AttachmentRef {
        id: id.into(),
        name: name.into(),
        path: path.into(),
    })
}

/// A message with its attachment lists split off (`splitAttachments`): queued messages are joined, so there may be one
/// per message that went into it.
pub fn split_attachments(text: &str) -> (String, Vec<AttachmentRef>) {
    let lines: Vec<&str> = text.trim_end().split('\n').collect();
    let mut files = Vec::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let block: Vec<AttachmentRef> = if lines[i] == HEADER {
            lines[i + 1..]
                .iter()
                .map_while(|l| attachment_line(l))
                .collect()
        } else {
            vec![]
        };
        if block.is_empty() {
            rest.push(lines[i]);
            i += 1;
            continue;
        }
        i += block.len();
        files.extend(block);
        // The blank line between it and the next message.
        if lines.get(i + 1) == Some(&"") {
            i += 1;
        }
        i += 1;
    }
    if files.is_empty() {
        (text.to_string(), files)
    } else {
        (rest.join("\n").trim_end().to_string(), files)
    }
}

/// A composer's text once `sent` has gone: what was typed after it meanwhile, or all of it if what was sent changed
/// (`afterSend`).
pub fn after_send(typed: &str, sent: &str) -> String {
    match typed.strip_prefix(sent) {
        Some(rest) if !sent.is_empty() => rest.trim_start().to_string(),
        _ => typed.to_string(),
    }
}

/// The draft after the message that took `sent` and `files` from it went (`draftAfterSend`).
pub fn draft_after_send(
    draft: &ComposerDraft,
    sent: &str,
    files: &[AttachmentRef],
) -> Option<ComposerDraft> {
    let text = after_send(&draft.text, sent);
    let kept: Vec<AttachmentRef> = draft
        .files
        .iter()
        .flatten()
        .filter(|f| !files.iter().any(|x| x.id == f.id))
        .cloned()
        .collect();
    (!text.trim().is_empty() || !kept.is_empty()).then_some(ComposerDraft {
        text,
        files: Some(kept),
    })
}

/// The draft with a message that was queued put back in front of it, to edit and send again (`draftWithQueued`).
pub fn draft_with_queued(draft: Option<&ComposerDraft>, queued: &str) -> Option<ComposerDraft> {
    let (text, files) = split_attachments(queued.trim());
    if text.is_empty() && files.is_empty() {
        return draft.cloned();
    }
    let own = draft.map_or("", |d| d.text.as_str());
    let text = if own.trim().is_empty() {
        text
    } else if text.is_empty() {
        own.to_string()
    } else {
        format!("{text}\n\n{own}")
    };
    let mut all = files;
    all.extend(draft.and_then(|d| d.files.clone()).unwrap_or_default());
    Some(ComposerDraft {
        text,
        files: Some(all),
    })
}

/// A message with the comments on the diff after what was typed (lineComments.ts's `withComments`).
pub fn with_comments(text: &str, comments: &[crate::changes::comments::Comment]) -> String {
    [
        text.trim().to_string(),
        crate::changes::comments::review_message(comments),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// A draft as the React app stores it: none when there's nothing in it.
pub fn stored(draft: ComposerDraft) -> Option<ComposerDraft> {
    let empty = draft.text.trim().is_empty() && draft.files.as_ref().is_none_or(Vec::is_empty);
    (!empty).then_some(draft)
}

/// Whether a file is shown as a picture (`isImage`).
pub fn is_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// Largest file a host takes (`MAX_ATTACHMENT_BYTES`).
pub const MAX_ATTACHMENT_BYTES: usize = 10 << 20;

/// A pasted file's name, which usually comes as "image.png" (`fileName`): `pasted-<yyyymmdd-hhmmss>.<ext>` at `now_ms`.
pub fn file_name(name: &str, now_ms: i64) -> String {
    if !name.is_empty() && name != "image.png" {
        return name.to_string();
    }
    let ext = name.rsplit_once('.').map_or("png", |(_, e)| e);
    let secs = now_ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil(days);
    format!(
        "pasted-{y:04}{m:02}{d:02}-{:02}{:02}{:02}.{ext}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// The date of a day counted from 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ---- dictation (speech/recorder.ts, Dictation.tsx) ------------------------------------------------------------------

/// The sample rate the host's speech engine takes, the shortest recording worth sending and the longest one.
pub const SPEECH_SAMPLE_RATE: usize = 16_000;
pub const SPEECH_MIN_SECONDS: f64 = 0.3;
pub const SPEECH_MAX_SECONDS: u64 = 300;

/// What a dictation's text makes of a field: put in at the selection (`start..end`, byte offsets), with a space between
/// it and the words either side; and where the caret goes (`insertDictation`).
pub fn insert_dictation(text: &str, start: usize, end: usize, heard: &str) -> (String, usize) {
    let said = heard.trim();
    if said.is_empty() {
        return (text.to_string(), end);
    }
    let (before, after) = (&text[..start], &text[end..]);
    let lead = if before.is_empty() || before.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    let trail = if after.is_empty()
        || after.starts_with(|c: char| c.is_whitespace() || ".,;:!?)".contains(c))
    {
        ""
    } else {
        " "
    };
    (
        format!("{before}{lead}{said}{trail}{after}"),
        before.len() + lead.len() + said.len(),
    )
}

/// "m:ss" of a recording's length.
pub fn elapsed(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// Float samples as 16-bit little-endian PCM (`floatToPcm16`).
pub fn float_to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        let s = s.clamp(-1., 1.);
        let v = if s < 0. { s * 32768. } else { s * 32767. }.round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

// ---- the `/` menu (SkillMenu.tsx) -----------------------------------------------------------------------------------

/// Something the `/` menu offers: a skill, one of the board's own commands, or after `/output-style `, a style.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillItem {
    pub name: String,
    pub description: String,
    /// `/` for Claude Code, `$` for a Codex skill.
    pub prefix: char,
    pub builtin: bool,
    /// What a builtin takes after its name, for the hint.
    pub args: Option<&'static str>,
    /// An output style: `Some(true)` the task's now.
    pub style: Option<bool>,
}

impl SkillItem {
    fn builtin(name: &str, description: String, args: &'static str) -> Self {
        Self {
            name: name.into(),
            description,
            prefix: '/',
            builtin: true,
            args: Some(args),
            style: None,
        }
    }
}

const OUTPUT_STYLE: &str = "output-style";
/// `/rewind`, the composer's own: picking it runs it (`run` in SkillMenu.tsx).
pub const REWIND: &str = "rewind";

impl SkillItem {
    /// Picking it runs it rather than putting it in the message.
    pub fn runs(&self) -> bool {
        self.builtin && self.prefix == '/' && self.name == REWIND
    }
}

/// What the menu asks of the text: `/` (or `$`) and a word at its start, or `/output-style ` and a style's name.
#[derive(Clone, Debug, PartialEq)]
pub enum SkillAsk {
    Command { trigger: char, query: String },
    Style(String),
}

/// What's being typed for the menu, given the agent the host said the task has (None until it has).
pub fn skill_ask(text: &str, agent: Option<&str>) -> Option<SkillAsk> {
    let t = text.trim_start();
    let styles = agent != Some("codex") && agent != Some("acp");
    if styles
        && let Some(rest) = t.strip_prefix("/output-style")
        && rest.starts_with(char::is_whitespace)
    {
        let arg = rest.trim_start();
        if !arg.contains(char::is_whitespace) {
            return Some(SkillAsk::Style(arg.to_lowercase()));
        }
    }
    let mut chars = t.chars();
    let trigger = chars.next().filter(|c| *c == '/' || *c == '$')?;
    let word = chars.as_str();
    if word.contains(char::is_whitespace) {
        return None;
    }
    // `$` is Codex's; until the host says which agent the task has, it loads the list too.
    if trigger == '$' && matches!(agent, Some("claude" | "acp")) {
        return None;
    }
    Some(SkillAsk::Command {
        trigger,
        query: word.to_lowercase(),
    })
}

/// Every command the menu has for `task`, given `tasks.skills`'s answer (`data`, None while it hasn't come).
pub fn skill_items(task: &Task, data: Option<&Value>) -> Vec<SkillItem> {
    let agent = data.and_then(|d| d["agent"].as_str());
    let current = current_style(task, data);
    let mut all = Vec::new();
    if agent != Some("acp") {
        all.push(SkillItem::builtin(
            "compact",
            if task.session_id.is_some() {
                "Summarise the conversation so far to free up context".into()
            } else {
                "Nothing to compact until the agent has started".into()
            },
            "[instructions]",
        ));
    }
    if task.kind == TaskKind::Task {
        all.push(SkillItem::builtin(
            "plan",
            "Publish a plan with docs and go over it with you before the work".into(),
            "[what to plan]",
        ));
    }
    all.push(SkillItem::builtin(
        "new",
        if task.running {
            "Stop the agent first: then start a new conversation with it, keeping this thread"
                .into()
        } else {
            "Start a new conversation with the agent, keeping this thread".into()
        },
        "[first message]",
    ));
    // Only a task with a worktree of its own keeps the checkpoints a rewind goes back to (G3.5). Picking it runs it.
    if crate::review::model::has_turns(task) {
        all.push(SkillItem::builtin(
            REWIND,
            if task.running {
                "Stop the agent first: then go back to before one of your messages, to reword it"
                    .into()
            } else {
                "Go back to before one of your messages, to reword it and send it again".into()
            },
            "",
        ));
    }
    if agent != Some("codex") && agent != Some("acp") {
        all.push(SkillItem::builtin(
            OUTPUT_STYLE,
            format!(
                "How the agent writes its replies{}",
                current
                    .as_ref()
                    .map(|c| format!(" (now {c})"))
                    .unwrap_or_default()
            ),
            "[style]",
        ));
    }
    let prefix = if agent == Some("codex") { '$' } else { '/' };
    let skills: Vec<SkillItem> = data
        .and_then(|d| d["skills"].as_array())
        .into_iter()
        .flatten()
        .map(|s| SkillItem {
            name: s["name"].as_str().unwrap_or_default().into(),
            description: s["description"].as_str().unwrap_or_default().into(),
            prefix,
            builtin: false,
            args: None,
            style: None,
        })
        .filter(|s| !all.iter().any(|b| b.prefix == s.prefix && b.name == s.name))
        .collect();
    all.extend(skills);
    all
}

/// The task's output style, else the one its last run had.
fn current_style(task: &Task, data: Option<&Value>) -> Option<String> {
    match &task.output_style {
        Some(Some(s)) => Some(s.clone()),
        Some(None) => None,
        None => data
            .and_then(|d| d["output_style"].as_str())
            .map(str::to_owned),
    }
}

/// What the menu lists for `ask`: the commands with the query in their names (or the styles), those starting with it
/// first.
pub fn skill_matches(
    task: &Task,
    data: Option<&Value>,
    all: &[SkillItem],
    ask: &SkillAsk,
) -> Vec<SkillItem> {
    let starts_first = |q: &str, items: &mut Vec<SkillItem>| {
        items.sort_by_key(|i| !i.name.to_lowercase().starts_with(q));
    };
    match ask {
        SkillAsk::Style(q) => {
            let current = current_style(task, data);
            let mut items: Vec<SkillItem> = data
                .and_then(|d| d["output_styles"].as_array())
                .into_iter()
                .flatten()
                .map(|s| {
                    let name = s["name"].as_str().unwrap_or_default().to_string();
                    SkillItem {
                        style: Some(current.as_deref() == Some(name.as_str())),
                        description: s["description"].as_str().unwrap_or_default().into(),
                        name,
                        prefix: '/',
                        builtin: false,
                        args: None,
                    }
                })
                .filter(|i| i.name.to_lowercase().contains(q.as_str()))
                .collect();
            starts_first(q, &mut items);
            items
        }
        SkillAsk::Command { trigger, query } => {
            let mut items: Vec<SkillItem> = all
                .iter()
                .filter(|i| {
                    i.name.to_lowercase().contains(query.as_str())
                        && (*trigger == '/' || !i.builtin)
                })
                .cloned()
                .collect();
            starts_first(query, &mut items);
            items
        }
    }
}

/// The command the message starts with, once it's typed out: shown with what it does (the menu's hint).
pub fn skill_hint<'a>(text: &str, all: &'a [SkillItem]) -> Option<&'a SkillItem> {
    let command = text.split_whitespace().next().unwrap_or("");
    (command.chars().count() > 1)
        .then(|| {
            all.iter()
                .find(|i| format!("{}{}", i.prefix, i.name) == command)
        })
        .flatten()
}

/// What picking an item puts in the field.
pub fn skill_pick(item: &SkillItem) -> String {
    if item.style.is_some() {
        format!("/{OUTPUT_STYLE} {}", item.name)
    } else {
        format!("{}{} ", item.prefix, item.name)
    }
}

/// Whether Enter on `item` sends the message as it is: the command (or style) is typed out in full.
pub fn typed_out(text: &str, item: &SkillItem) -> bool {
    let command = text.split_whitespace().next().unwrap_or("");
    if item.style.is_some() {
        text.split_whitespace().nth(1) == Some(item.name.as_str())
    } else {
        command == format!("{}{}", item.prefix, item.name)
    }
}

// ---- `@` projects and tasks (refCompletion.ts) ----------------------------------------------------------------------

/// A project or task the `@` list can put the key of.
#[derive(Clone, Debug, PartialEq)]
pub struct RefItem {
    pub project: bool,
    /// What picking it puts in: its key, qualified off the profile's own board.
    pub value: String,
    pub key: String,
    /// The project's name, or the task's title.
    pub title: String,
    /// A task's project: its key and name.
    pub in_project: Option<(String, String)>,
    pub status: Option<Status>,
    pub own: bool,
    pub profile: String,
    pub updated: String,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The boards `owner`'s agents can use: its own profile's (by name, on every host) and those that let it in
/// (`refBoards`): `(host, profile id, name, own)`.
fn ref_boards(board: &Board, host: &str, profile: &str) -> Vec<(String, String, String, bool)> {
    let Some(name) = board
        .profiles
        .iter()
        .find(|p| &*p.host_id == host && p.id == profile)
        .map(|p| p.name.clone())
    else {
        return vec![];
    };
    board
        .profiles
        .iter()
        .filter(|p| {
            same(&p.name, &name) || p.agent_access.iter().any(|n| n == "*" || same(n, &name))
        })
        .map(|p| {
            (
                p.host_id.to_string(),
                p.id.clone(),
                p.name.clone(),
                same(&p.name, &name),
            )
        })
        .collect()
}

/// A key as `owner`'s agents name it: qualified with its profile when it's on another profile's board.
fn qualify(own: bool, id: &str, name: &str, key: &str) -> String {
    if own {
        return key.into();
    }
    let word = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    format!("{}:{key}", if word { name } else { id })
}

/// The projects and tasks on the boards a task's agent can use (`refItems`).
pub fn ref_items(board: &Board, host: &str, profile: &str) -> Vec<RefItem> {
    let boards = ref_boards(board, host, profile);
    let board_of = |h: &str, p: &str| boards.iter().find(|b| b.0 == h && b.1 == p);
    let mut out = Vec::new();
    let in_boards: Vec<_> = board
        .projects
        .iter()
        .filter(|p| board_of(&p.host_id, &p.profile_id).is_some())
        .collect();
    for p in &in_boards {
        let Some(b) = board_of(&p.host_id, &p.profile_id) else {
            continue;
        };
        out.push(RefItem {
            project: true,
            value: qualify(b.3, &b.1, &b.2, &p.key),
            key: p.key.clone(),
            title: p.name.clone(),
            in_project: None,
            status: None,
            own: b.3,
            profile: b.2.clone(),
            updated: String::new(),
        });
    }
    for t in board.tasks.values() {
        let Some(b) = board_of(&t.host_id, &t.profile_id) else {
            continue;
        };
        if t.kind != TaskKind::Task || (!b.3 && task_model::is_assistant(t)) {
            continue;
        }
        let p = t.project_id.as_deref().and_then(|id| {
            in_boards
                .iter()
                .find(|x| x.host_id == t.host_id && x.id == id)
        });
        if t.project_id.is_some() && p.is_none() {
            continue;
        }
        out.push(RefItem {
            project: false,
            value: qualify(b.3, &b.1, &b.2, &t.key),
            key: t.key.clone(),
            title: t.title.clone(),
            in_project: p.map(|p| (p.key.clone(), p.name.clone())),
            status: Some(t.status),
            own: b.3,
            profile: b.2.clone(),
            updated: t.updated_at.clone(),
        });
    }
    out
}

/// How well `item` matches `q` (lower case): 0 its key exactly, 1 something starting with it, 2 something with it.
fn tier(item: &RefItem, q: &str) -> Option<u8> {
    if q.is_empty() {
        return Some(1);
    }
    let keys = [item.key.to_lowercase(), item.value.to_lowercase()];
    if keys.iter().any(|k| k == q) {
        return Some(0);
    }
    let (pk, pn) = item.in_project.clone().unwrap_or_default();
    let texts: Vec<String> = keys
        .into_iter()
        .chain([item.title.clone(), pk, pn, item.profile.clone()].map(|s| s.to_lowercase()))
        .collect();
    let starts = |s: &String| {
        s.starts_with(q)
            || s.split(|c: char| c.is_whitespace() || "/._:-".contains(c))
                .any(|w| w.starts_with(q))
    };
    if texts.iter().any(starts) {
        return Some(1);
    }
    texts.iter().any(|s| s.contains(q)).then_some(2)
}

/// The items matching what's typed after the `@`, best first, at most 30 (`refMatches`).
pub fn ref_matches(items: &[RefItem], query: &str) -> Vec<RefItem> {
    let q = query.to_lowercase();
    let rank = |i: &RefItem| match (i.project, i.status) {
        (true, _) => 0,
        (_, Some(Status::Done)) => 2,
        _ => 1,
    };
    let mut m: Vec<(u8, &RefItem)> = items
        .iter()
        .filter_map(|i| tier(i, &q).map(|t| (t, i)))
        .collect();
    m.sort_by(|(ta, a), (tb, b)| {
        ta.cmp(tb)
            .then(b.own.cmp(&a.own))
            .then(rank(a).cmp(&rank(b)))
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.key.cmp(&b.key))
    });
    m.into_iter().take(30).map(|(_, i)| i.clone()).collect()
}

fn ref_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

/// `(^|:)[A-Z][A-Z0-9]*(-\d+)?$`: a word that may be a key.
fn key_like(word: &str) -> bool {
    let last = word.rsplit(':').next().unwrap_or(word);
    let (head, num) = match last.split_once('-') {
        Some((h, n)) => (h, Some(n)),
        None => (last, None),
    };
    let mut chars = head.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && num.is_none_or(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The words of `text` that could be keys, without the punctuation that ends them (`refWords`).
fn ref_words(text: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < text.len() {
        let Some(c) = text[i..].chars().next() else {
            break;
        };
        if !ref_char(c) {
            i += c.len_utf8();
            continue;
        }
        let start = i;
        while i < text.len() && ref_char(text[i..].chars().next().unwrap_or(' ')) {
            i += 1;
        }
        let raw = &text[start..i];
        let word = raw.trim_end_matches(['.', ':', '-']);
        let before = start.checked_sub(1).map(|b| bytes[b]);
        let path = before.is_some_and(|b| b"/@#!^\\".contains(&b)) || bytes.get(i) == Some(&b'/');
        if key_like(word) && !path {
            out.push((start, start + word.len(), word));
        }
    }
    out
}

/// Whether `text` has a word that could be a key (`mayMention`).
pub fn may_mention(text: &str) -> bool {
    !ref_words(text).is_empty()
}

/// The items `text` names by key, and where (`refMentions`).
pub fn ref_mentions(text: &str, items: &[RefItem]) -> Vec<(std::ops::Range<usize>, RefItem)> {
    ref_words(text)
        .into_iter()
        .filter_map(|(start, end, w)| {
            let item = items.iter().find(|i| i.value == w)?;
            Some((start..end, item.clone()))
        })
        .collect()
}

/// What a mention's chip says when pointed at (`mentionTitle`).
pub fn mention_title(m: &RefItem) -> String {
    if m.project {
        format!(
            "Project {}: its agent reads the key {}, and can look the project up on the board",
            m.title, m.value
        )
    } else {
        format!(
            "{}{}: its agent reads the key {}, and can look the task up on the board",
            m.title,
            m.in_project
                .as_ref()
                .map(|(_, n)| format!(" ({n})"))
                .unwrap_or_default(),
            m.value
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(path: &str) -> AttachmentRef {
        let (dir, name) = path.rsplit_once('/').unwrap();
        AttachmentRef {
            id: dir.rsplit('/').next().unwrap().into(),
            name: name.into(),
            path: path.into(),
        }
    }

    #[test]
    fn attachments_go_after_the_text_and_split_back_off() {
        let a = r("/d/attachments/ab12/notes.txt");
        let b = r("/d/attachments/cd34/shot.png");
        let text = with_attachments("Look at these  ", &[a.clone(), b.clone()]);
        assert_eq!(
            text,
            "Look at these\n\nAttached files:\n- /d/attachments/ab12/notes.txt\n- /d/attachments/cd34/shot.png"
        );
        assert_eq!(
            split_attachments(&text),
            ("Look at these".into(), vec![a.clone(), b])
        );
        assert_eq!(
            with_attachments(" ", std::slice::from_ref(&a)),
            "Attached files:\n- /d/attachments/ab12/notes.txt"
        );
        // Two queued messages joined, each with its list.
        let joined = format!(
            "{}\n\n{}",
            with_attachments("one", std::slice::from_ref(&a)),
            "two"
        );
        assert_eq!(split_attachments(&joined).0, "one\n\ntwo");
        // A line that isn't an attachment's is text.
        assert_eq!(
            split_attachments("Attached files:\n- not/a/file").1,
            Vec::<AttachmentRef>::new()
        );
        assert_eq!(with_attachments("hi", &[]), "hi");
    }

    #[test]
    fn a_send_takes_only_what_it_sent_off_the_draft() {
        assert_eq!(after_send("Fix it and more", "Fix it"), "and more");
        assert_eq!(after_send("Fixed it", "Fix it"), "Fixed it");
        assert_eq!(after_send("x", ""), "x");
        let a = r("/d/attachments/ab12/a.txt");
        let b = r("/d/attachments/cd34/b.txt");
        let draft = ComposerDraft {
            text: "Fix it".into(),
            files: Some(vec![a.clone(), b.clone()]),
        };
        let after = draft_after_send(&draft, "Fix it", std::slice::from_ref(&a)).unwrap();
        assert_eq!(after.text, "");
        assert_eq!(after.files, Some(vec![b.clone()]));
        assert_eq!(
            draft_after_send(&draft, "Fix it", &[a.clone(), b.clone()]),
            None
        );
        // Unqueued: in front of what's typed.
        let typed = ComposerDraft {
            text: "more".into(),
            files: Some(vec![b.clone()]),
        };
        let queued = with_attachments("first", std::slice::from_ref(&a));
        let back = draft_with_queued(Some(&typed), &queued).unwrap();
        assert_eq!(back.text, "first\n\nmore");
        assert_eq!(back.files, Some(vec![a, b]));
        assert_eq!(draft_with_queued(None, "  ").as_ref(), None);
        assert_eq!(draft_with_queued(None, "q").unwrap().text, "q");
    }

    #[test]
    fn dictation_goes_in_at_the_selection_with_spaces() {
        assert_eq!(
            insert_dictation("", 0, 0, " Hello there. "),
            ("Hello there.".into(), 12)
        );
        assert_eq!(
            insert_dictation("Fix it", 6, 6, "and test it"),
            ("Fix it and test it".into(), 18)
        );
        assert_eq!(
            insert_dictation("Fix  please", 4, 4, "the bug"),
            ("Fix the bug please".into(), 11)
        );
        assert_eq!(
            insert_dictation("Fix the bug.", 4, 11, "it"),
            ("Fix it.".into(), 6)
        );
        assert_eq!(insert_dictation("Fixit", 3, 3, "x"), ("Fix x it".into(), 5));
        assert_eq!(insert_dictation("Fix it", 2, 4, "  "), ("Fix it".into(), 4));
        assert_eq!(elapsed(65_400), "1:05");
        assert_eq!(elapsed(-5), "0:00");
    }

    #[test]
    fn samples_are_written_as_16_bit_pcm() {
        let pcm = float_to_pcm16(&[0., -1., 1., 0.5, 2., -2.]);
        let v: Vec<i16> = pcm
            .chunks(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(v, [0, -32768, 32767, 16384, 32767, -32768]);
    }

    #[test]
    fn a_pasted_picture_is_named_for_when_it_came() {
        assert_eq!(file_name("notes.txt", 0), "notes.txt");
        // 2026-11-30 12:34:56 UTC.
        assert_eq!(
            file_name("image.png", 1_796_042_096_000),
            "pasted-20261130-123456.png"
        );
        assert!(is_image("A.JPG") && !is_image("a.txt"));
    }

    #[test]
    fn the_mode_cycles_through_the_safe_four() {
        assert_eq!(
            next_mode(PermissionMode::Default),
            PermissionMode::AcceptEdits
        );
        assert_eq!(next_mode(PermissionMode::Plan), PermissionMode::Default);
        assert_eq!(
            next_mode(PermissionMode::BypassPermissions),
            PermissionMode::Default
        );
        assert_eq!(mode_info(PermissionMode::DontAsk).label, "Don't ask");
    }

    #[test]
    fn the_menu_reads_what_is_typed() {
        assert_eq!(
            skill_ask("/co", None),
            Some(SkillAsk::Command {
                trigger: '/',
                query: "co".into()
            })
        );
        assert_eq!(skill_ask("/compact now", None), None);
        assert_eq!(skill_ask("$x", Some("claude")), None);
        assert!(skill_ask("$x", Some("codex")).is_some());
        assert_eq!(
            skill_ask("/output-style Ex", None),
            Some(SkillAsk::Style("ex".into()))
        );
        assert_eq!(skill_ask("hello /x", None), None);
    }

    #[test]
    fn key_words_are_found_as_written() {
        assert!(key_like("HA-12") && key_like("HA") && key_like("work:SD-3"));
        assert!(!key_like("Ha") && !key_like("HA-") && !key_like("ha-1"));
        let words: Vec<&str> = ref_words("See HA-12. and in:IA, #HA-3 a/HA b HA/x work:SD-3")
            .into_iter()
            .map(|w| w.2)
            .collect();
        // `in:IA` reads as a key word too (`(^|:)` in KEY_LIKE), as the React app finds it.
        assert_eq!(words, ["HA-12", "in:IA", "work:SD-3"]);
        assert!(may_mention("about DEMO-1") && !may_mention("nothing here"));
    }

    #[test]
    fn keys_are_qualified_off_the_own_board() {
        assert_eq!(qualify(true, "p1", "work", "HA-1"), "HA-1");
        assert_eq!(qualify(false, "p1", "work", "HA-1"), "work:HA-1");
        assert_eq!(qualify(false, "p1", "Ops team", "HA-1"), "p1:HA-1");
    }

    #[test]
    fn matches_rank_the_key_then_starts_then_contains() {
        let item =
            |value: &str, title: &str, project: bool, status: Option<Status>, updated: &str| {
                RefItem {
                    project,
                    value: value.into(),
                    key: value.into(),
                    title: title.into(),
                    in_project: None,
                    status,
                    own: true,
                    profile: "Default".into(),
                    updated: updated.into(),
                }
            };
        let items = vec![
            item("HA-2", "Fix the login", false, Some(Status::Done), "2"),
            item("HA-1", "Login page", false, Some(Status::Todo), "1"),
            item("HA", "Huntaway", true, None, ""),
            item("HA-3", "Relogin", false, Some(Status::Todo), "3"),
        ];
        let keys = |q: &str| -> Vec<String> {
            ref_matches(&items, q)
                .into_iter()
                .map(|i| i.value)
                .collect()
        };
        assert_eq!(keys("ha-1"), ["HA-1"]);
        assert_eq!(keys("login"), ["HA-1", "HA-2", "HA-3"]);
        assert_eq!(keys(""), ["HA", "HA-3", "HA-1", "HA-2"]);
        let m = ref_mentions("See HA-1 and HA-1, HA-9", &items);
        let places: Vec<_> = m.iter().map(|(at, i)| (at.clone(), &*i.value)).collect();
        assert_eq!(places, [(4..8, "HA-1"), (13..17, "HA-1")]);
        assert_eq!(
            mention_title(&items[2]),
            "Project Huntaway: its agent reads the key HA, and can look the project up on the board"
        );
    }
}
