//! The page's own stored state (apps/web/src/state/storage.ts, prefs.ts, drafts.ts, auth.ts, activeProfile.ts): the
//! same keys, in the same formats, so switching between the React app and this one keeps a user's token, preferences
//! and drafts. A value that doesn't read as its key's is the default, as there.
//!
//! - A key the React app keeps as a bare string (`ia.boardView` is `board`, not `"board"`) is a [`Bare`].
//! - A key it keeps as JSON (lists, records, drafts) is a [`Json`].
//!
//! The browser's `localStorage` is rust/web's; natively, [`FileStore`] keeps the same keys in one JSON file.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::rc::Rc;

use huntaway_protocol::json_text;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::observable::Observable;

/// Where the keys are kept. Storage may refuse (a browser that blocks it): then a write is lost, and reads are empty.
pub trait KeyValue {
    fn get(&self, key: &str) -> Option<String>;
    /// `None` removes the key.
    fn set(&self, key: &str, value: Option<&str>);
    /// [`KeyValue::set`], saying whether the storage took it (a full one refuses).
    fn try_set(&self, key: &str, value: Option<&str>) -> bool {
        self.set(key, value);
        true
    }
}

/// Keys in memory: the tests', and a page whose storage is blocked.
#[derive(Default)]
pub struct MemoryStore(RefCell<BTreeMap<String, String>>);

impl KeyValue for MemoryStore {
    fn get(&self, key: &str) -> Option<String> {
        self.0.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: Option<&str>) {
        let mut m = self.0.borrow_mut();
        match value {
            Some(v) => m.insert(key.to_owned(), v.to_owned()),
            None => m.remove(key),
        };
    }
}

/// Natively: the keys in one JSON object in a file (`{ "ia.token": "…", "ia.boardView": "list" }`), written on each
/// change.
#[cfg(not(target_family = "wasm"))]
pub struct FileStore {
    path: std::path::PathBuf,
    keys: RefCell<serde_json::Map<String, Value>>,
    /// Whether changes are written: not over a file that's there and couldn't be read or put aside.
    kept: bool,
}

/// `path` with `suffix` after its name.
#[cfg(not(target_family = "wasm"))]
fn beside(path: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    p.into()
}

#[cfg(not(target_family = "wasm"))]
impl FileStore {
    pub fn open(path: impl Into<std::path::PathBuf>) -> FileStore {
        let path = path.into();
        let read = match std::fs::read(&path) {
            Ok(b) => json_text::from_str(&json_text::text_of(&b)).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e.to_string()),
        };
        let (keys, kept) = match read {
            Ok(keys) => (keys, true),
            // The next change would write over it: it's put aside, or (where it can't be) nothing is written.
            Err(why) => {
                let aside = beside(&path, ".broken");
                let moved = std::fs::rename(&path, &aside);
                log::warn!(
                    "{} doesn't read ({why}); {}",
                    path.display(),
                    match &moved {
                        Ok(()) => format!("it is kept as {}", aside.display()),
                        Err(e) => format!("it is left as it is, and nothing is kept ({e})"),
                    }
                );
                (Default::default(), moved.is_ok())
            }
        };
        FileStore {
            path,
            keys: RefCell::new(keys),
            kept,
        }
    }

    /// Writes the keys, whole or not at all: a file cut short by a crash would lose them all.
    fn write(&self) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(&*self.keys.borrow())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let real = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let tmp = beside(&real, ".tmp");
        std::fs::write(&tmp, text)?;
        if let Ok(m) = std::fs::metadata(&real) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, &real)
    }
}

#[cfg(not(target_family = "wasm"))]
impl KeyValue for FileStore {
    fn get(&self, key: &str) -> Option<String> {
        self.keys
            .borrow()
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn set(&self, key: &str, value: Option<&str>) {
        {
            let mut keys = self.keys.borrow_mut();
            match value {
                Some(v) => keys.insert(key.to_owned(), Value::String(v.to_owned())),
                None => keys.remove(key),
            };
        }
        if self.kept
            && let Err(e) = self.write()
        {
            log::warn!("couldn't keep {}: {e}", self.path.display());
        }
    }
}

/// A page's storage with its token keys ([`TOKEN`], [`OPEN_BOARD`]) in memory: the page of another server than its own
/// (`auth::PageServer::Other`), which never reads the token this browser keeps for its own host, nor keeps one over it.
struct TokenInMemory {
    kept: Rc<dyn KeyValue>,
    token: MemoryStore,
}

impl TokenInMemory {
    fn holds(key: &str) -> bool {
        key == TOKEN.0 || key == OPEN_BOARD.0
    }
}

impl KeyValue for TokenInMemory {
    fn get(&self, key: &str) -> Option<String> {
        if Self::holds(key) {
            self.token.get(key)
        } else {
            self.kept.get(key)
        }
    }

    fn set(&self, key: &str, value: Option<&str>) {
        self.try_set(key, value);
    }

    fn try_set(&self, key: &str, value: Option<&str>) -> bool {
        if Self::holds(key) {
            self.token.set(key, value);
            true
        } else {
            self.kept.try_set(key, value)
        }
    }
}

/// The page's storage, and a count of the changes made through it (what reads a key follows it).
#[derive(Clone)]
pub struct Store {
    kv: Rc<dyn KeyValue>,
    pub changes: Observable<u64>,
}

impl Store {
    pub fn new(kv: Rc<dyn KeyValue>) -> Store {
        Store {
            kv,
            changes: Observable::new(0),
        }
    }

    pub fn memory() -> Store {
        Store::new(Rc::new(MemoryStore::default()))
    }

    /// This storage with the token's keys apart, in memory: nothing read from or written to them reaches it.
    pub fn with_token_in_memory(&self) -> Store {
        Store::new(Rc::new(TokenInMemory {
            kept: self.kv.clone(),
            token: MemoryStore::default(),
        }))
    }

    pub fn raw(&self, key: &str) -> Option<String> {
        self.kv.get(key)
    }

    pub fn set_raw(&self, key: &str, value: Option<&str>) {
        self.try_set_raw(key, value);
    }

    /// [`Store::set_raw`], saying whether the storage took it.
    pub fn try_set_raw(&self, key: &str, value: Option<&str>) -> bool {
        let ok = self.kv.try_set(key, value);
        self.changes.update(|n| {
            *n += 1;
            true
        });
        ok
    }

    /// Another tab changed a key (the browser's `storage` event): what reads it reads again.
    pub fn changed_elsewhere(&self) {
        self.changes.update(|n| {
            *n += 1;
            true
        });
    }
}

/// A key kept as a bare string, one of `allowed` when it has a list; `default` when missing or not one of them.
#[derive(Debug, Clone)]
pub struct Bare {
    pub key: String,
    pub allowed: &'static [&'static str],
    pub default: Option<&'static str>,
}

impl Bare {
    pub fn get(&self, store: &Store) -> Option<String> {
        match store.raw(&self.key) {
            Some(v) if self.allowed.is_empty() || self.allowed.contains(&v.as_str()) => Some(v),
            _ => self.default.map(str::to_owned),
        }
    }

    /// `None` removes it.
    pub fn set(&self, store: &Store, value: Option<&str>) {
        store.set_raw(&self.key, value);
    }
}

/// A key kept as JSON, read as `T`; `default` when missing or unreadable.
pub struct Json<T> {
    pub key: String,
    default: fn() -> T,
    _t: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned> Json<T> {
    pub fn get(&self, store: &Store) -> T {
        store
            .raw(&self.key)
            .and_then(|t| json_text::from_str(&t).ok())
            .unwrap_or_else(self.default)
    }

    pub fn set(&self, store: &Store, value: &T) {
        self.try_set(store, value);
    }

    /// [`Json::set`], saying whether the storage took it.
    pub fn try_set(&self, store: &Store, value: &T) -> bool {
        let text = serde_json::to_string(value).unwrap_or_default();
        store.try_set_raw(&self.key, Some(&text))
    }

    pub fn clear(&self, store: &Store) {
        store.set_raw(&self.key, None);
    }

    /// [`Json::clear`], saying whether the storage took it.
    pub fn try_clear(&self, store: &Store) -> bool {
        store.try_set_raw(&self.key, None)
    }
}

const fn bare(
    key: &'static str,
    allowed: &'static [&'static str],
    default: Option<&'static str>,
) -> BareKey {
    BareKey(key, allowed, default)
}

/// A [`Bare`] key as a constant.
#[derive(Debug, Clone, Copy)]
pub struct BareKey(
    pub &'static str,
    pub &'static [&'static str],
    pub Option<&'static str>,
);

impl BareKey {
    pub fn key(self) -> Bare {
        Bare {
            key: self.0.to_owned(),
            allowed: self.1,
            default: self.2,
        }
    }

    /// A key of a family (`ia.board.column.<board>`).
    pub fn of(self, part: &str) -> Bare {
        Bare {
            key: format!("{}{part}", self.0),
            allowed: self.1,
            default: self.2,
        }
    }

    pub fn get(self, store: &Store) -> Option<String> {
        self.key().get(store)
    }

    pub fn set(self, store: &Store, value: Option<&str>) {
        self.key().set(store, value)
    }
}

fn json<T>(key: impl Into<String>, default: fn() -> T) -> Json<T> {
    Json {
        key: key.into(),
        default,
        _t: PhantomData,
    }
}

const FLAG: &[&str] = &["0", "1"];
const OPEN_CLOSED: &[&str] = &["open", "closed"];
const STATUSES: &[&str] = &[
    "backlog",
    "todo",
    "in_progress",
    "needs_attention",
    "in_review",
    "ready_for_merge",
    "done",
];

// ---- auth.ts --------------------------------------------------------------------------------------------------------

/// The board token.
pub const TOKEN: BareKey = bare("ia.token", &[], None);
/// Whether this board handed out its token last time ("1") or not ("0").
pub const OPEN_BOARD: BareKey = bare("ia.openBoard", FLAG, None);

// ---- prefs.ts -------------------------------------------------------------------------------------------------------

/// The profile picked last, whose projects the sidebar lists.
pub const ACTIVE_PROFILE: BareKey = bare("ia.activeProfile", &[], None);
/// The last profile tint shown, applied before profiles load.
pub const TINT: BareKey = bare("ia.tint", &[], None);
/// How the boards show their tasks.
pub const BOARD_VIEW: BareKey = bare(
    "ia.boardView",
    &["board", "list", "triage", "graph"],
    Some("board"),
);
/// How the boards sort their tasks; none is the board's own order.
pub const BOARD_SORT: BareKey = bare("ia.board.sort", &[], None);
/// Whether the kanban board's Backlog column is open; it starts collapsed.
pub const BACKLOG: BareKey = bare("ia.board.backlog", OPEN_CLOSED, Some("closed"));
/// Whether the list view's Archived section is open.
pub const ARCHIVED_SECTION: BareKey = bare("ia.board.archived", OPEN_CLOSED, Some("closed"));
/// The column a board shows in the narrow layout: `.of(board)`.
pub const BOARD_COLUMN: BareKey = bare("ia.board.column.", STATUSES, None);
/// Stacks gathered into one card or spread out.
pub const STACKS: BareKey = bare("ia.board.stacks", &["gathered", "spread"], Some("gathered"));
/// Whether the sidebar's usage panel is open.
pub const USAGE_OPEN: BareKey = bare("ia.usageOpen", FLAG, Some("1"));
/// A profile's open pen tab: `.of(profile)`.
pub const PEN_TAB: BareKey = bare("ia.pen.", &[], None);
/// The browser pane's share of the task view's width (a number as a string).
pub const BROWSER_SHARE: BareKey = bare("ia.browserShare", &[], None);
/// The address a task's browser pane was last on: `.of("<host>:<task>")`.
pub const BROWSER_URL: BareKey = bare("ia.browser:", &[], None);
/// Whether the Code tab's tree shows what git ignores.
pub const CODE_IGNORED: BareKey = bare("ia.code.ignored", FLAG, Some("0"));

pub fn stack_views() -> Json<BTreeMap<String, bool>> {
    json("ia.board.stackViews", BTreeMap::new)
}
pub fn triage_closed() -> Json<Vec<String>> {
    json("ia.triage.closed", || {
        vec!["start".into(), "working".into()]
    })
}
pub fn collapsed_sections() -> Json<Vec<String>> {
    json("ia.sidebar.collapsedSections", Vec::new)
}
pub fn collapsed_groups() -> Json<Vec<String>> {
    json("ia.collapsedGroups", Vec::new)
}
pub fn hidden_projects() -> Json<Vec<String>> {
    json("ia.hiddenProjects", Vec::new)
}
pub fn pinned_projects() -> Json<Vec<String>> {
    json("ia.pinnedProjects", Vec::new)
}
pub fn favorite_projects() -> Json<Vec<String>> {
    json("ia.favoriteProjects", Vec::new)
}
pub fn pen_collapsed(profile: &str) -> Json<Vec<String>> {
    json(format!("ia.pen.collapsed.{profile}"), Vec::new)
}
/// HE-64: where each profile's sidebar was last (a path and query), which switching to it opens.
pub fn profile_places() -> Json<BTreeMap<String, String>> {
    json("ia.profilePlaces", BTreeMap::new)
}

// ---- drafts.ts ------------------------------------------------------------------------------------------------------

/// A file attached to a draft: enough to fetch it again.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttachmentRef {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// A task's composer draft (`ia.composer.draft.<host>:<task>`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ComposerDraft {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AttachmentRef>>,
}

pub fn composer_draft(host_id: &str, task_id: &str) -> Json<Option<ComposerDraft>> {
    json(format!("ia.composer.draft.{host_id}:{task_id}"), || None)
}

/// What has been written for a new task and not created yet (`ia.newTask.draft.<target>`), kept as JSON as the
/// React app's dialog writes it (its `links` and `fanout` included).
pub fn new_task_draft(target: &str) -> Json<Option<Value>> {
    json(format!("ia.newTask.draft.{target}"), || None)
}

/// The project (or group or scratch target) last picked for a new task.
pub const NEW_TASK_PROJECT: BareKey = bare("ia.newTask.project", &[], None);
/// The "Add another" toggle between dialogs.
pub const ADD_ANOTHER: BareKey = bare("ia.newTask.addAnother", FLAG, Some("0"));
/// "Start agent now", per project: `.of(project)`.
pub const START_AGENT: BareKey = bare("ia.startAgent.", FLAG, Some("0"));
/// The model, effort and agent config last picked for a new task in a project: `.of(project)`.
pub const NEW_TASK_MODEL: BareKey = bare("ia.newTask.model.", &[], None);
pub const NEW_TASK_EFFORT: BareKey = bare("ia.newTask.effort.", &[], None);
pub const NEW_TASK_CONFIG: BareKey = bare("ia.newTask.claudeConfig.", &[], None);

// ---- terminalTools.ts -----------------------------------------------------------------------------------------------

/// A terminal tool a page has open for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTool {
    pub host_id: String,
    pub task_id: String,
    pub tool_id: String,
}

/// The terminal tools the browser's tab has open: in its `sessionStorage`.
pub fn open_tools() -> Json<Vec<OpenTool>> {
    json("ia.openTools", Vec::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_in_the_react_apps_formats() {
        let store = Store::memory();
        // Bare strings, as the components that read the keys themselves expect.
        BOARD_VIEW.set(&store, Some("list"));
        assert_eq!(store.raw("ia.boardView").as_deref(), Some("list"));
        assert_eq!(BOARD_VIEW.get(&store).as_deref(), Some("list"));
        // What an older build wrote that isn't one of the values is the default.
        store.set_raw("ia.boardView", Some("\"list\""));
        assert_eq!(BOARD_VIEW.get(&store).as_deref(), Some("board"));
        assert_eq!(BACKLOG.get(&store).as_deref(), Some("closed"));
        assert_eq!(TOKEN.get(&store), None);
        BOARD_COLUMN.of("p1").set(&store, Some("in_review"));
        assert_eq!(
            store.raw("ia.board.column.p1").as_deref(),
            Some("in_review")
        );
        // JSON, with the default for what doesn't read.
        assert_eq!(triage_closed().get(&store), ["start", "working"]);
        pinned_projects().set(&store, &vec!["a".into()]);
        assert_eq!(store.raw("ia.pinnedProjects").as_deref(), Some("[\"a\"]"));
        store.set_raw("ia.hiddenProjects", Some("{nope"));
        assert!(hidden_projects().get(&store).is_empty());
        let draft = composer_draft("h", "t");
        draft.set(
            &store,
            &Some(ComposerDraft {
                text: "hi".into(),
                files: None,
            }),
        );
        assert_eq!(
            store.raw("ia.composer.draft.h:t").as_deref(),
            Some("{\"text\":\"hi\"}")
        );
        assert_eq!(draft.get(&store).unwrap().text, "hi");
        assert!(store.changes.get() >= 4);
    }

    #[test]
    fn a_file_stores_keys_survive_what_json_parse_reads_and_a_broken_file_is_put_aside() {
        let dir =
            std::env::temp_dir().join(format!("huntaway-client-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("storage.json");
        for cut in [&b"cut \\ud83d"[..], b"cut \xff"] {
            let text = [b"{\"ia.token\":\"abc\",\"draft\":\"", cut, b"\"}"].concat();
            std::fs::write(&path, text).unwrap();
            FileStore::open(&path).set("ia.boardView", Some("list"));
            let again = FileStore::open(&path);
            assert_eq!(again.get("ia.token").as_deref(), Some("abc"));
            assert_eq!(again.get("draft").as_deref(), Some("cut \u{fffd}"));
            assert_eq!(again.get("ia.boardView").as_deref(), Some("list"));
        }
        let broken = r#"{"ia.token":"abc","dra"#;
        std::fs::write(&path, broken).unwrap();
        let store = FileStore::open(&path);
        store.set("ia.boardView", Some("list"));
        assert_eq!(
            FileStore::open(&path).get("ia.boardView").as_deref(),
            Some("list")
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("storage.json.broken")).unwrap(),
            broken
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A draft the React app kept with half an emoji in it (`JSON.stringify` writes `\ud83d`).
    #[test]
    fn a_kept_draft_with_half_an_emoji_is_read() {
        let store = Store::new(std::rc::Rc::new(MemoryStore::default()));
        let key = pen_collapsed("p");
        store.set_raw(&key.key, Some(r#"["cut \ud83d"]"#));
        assert_eq!(key.get(&store), ["cut \u{fffd}"]);
    }

    #[test]
    fn a_file_store_keeps_the_keys_across_opens() {
        let dir =
            std::env::temp_dir().join(format!("huntaway-client-store-{}", std::process::id()));
        let path = dir.join("state.json");
        FileStore::open(&path).set("ia.token", Some("abc"));
        assert_eq!(
            FileStore::open(&path).get("ia.token").as_deref(),
            Some("abc")
        );
        FileStore::open(&path).set("ia.token", None);
        assert_eq!(FileStore::open(&path).get("ia.token"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
