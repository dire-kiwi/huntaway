//! Settings sync, a host's side (apps/server/src/hosts/SettingsSync.ts, SettingsSyncRepo.ts; docs/plan/08-hosts.md;
//! inventory 05 §2.7, §9 Settings sync): the settings that mean the same on every host are kept the same on the hosts
//! that take part, by a hub that passes them between its hosts ([`exchange`]). How two values merge is [`merge`]; what
//! syncs is the server's ([`Fields`]: its settings, profiles, approval rules and agent tools).
//!
//! The host's own tables stay where they are. `observe` compares each field with what its entry last saw there
//! (`seen`): a difference is a change made here, which bumps this host's counter, however it was made. It runs right
//! after a change (the server's observer, on `settings_changed`, `profiles_changed`, `approval_rules` and
//! `agent_tools_changed`), and at the start of every read, merge and resolve, in a transaction of its own. An entry for
//! a profile this host doesn't have is kept (and passed on), and applied when a profile of that name appears.

pub mod exchange;
pub mod merge;

use std::sync::Arc;

use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::{SettingsSyncStatus, SyncEntry, SyncLost};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::setting_version::{self as repo, SettingVersionRow};
use huntaway_store::rows::settings;
use indexmap::IndexMap;
use rusqlite::Connection;
use serde_json::Value;

use merge::{Vv, canon, canon_of, check_entries, merge_entry, parse_json};

/// The setting that switches sync off for this host ("false"); unset, it syncs. It doesn't sync itself.
pub const SETTING: &str = "settings_sync";
/// When this host began to sync, which goes when sync is switched off.
pub const SINCE: &str = "settings_sync_since";

/// Why a pass failed: an error of the contract's, or a defect.
#[derive(Debug, Clone, PartialEq)]
pub enum SyncError {
    Error(RpcError),
    Defect(String),
}

impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        SyncError::Defect(format!("database: {e}"))
    }
}

impl From<huntaway_store::Error> for SyncError {
    fn from(e: huntaway_store::Error) -> Self {
        SyncError::Defect(format!("database: {e}"))
    }
}

/// Why a field's write didn't happen: a value this host can't take (the field stays as it is), or a defect.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    Refused(String),
    Defect(String),
}

impl From<huntaway_store::Error> for WriteError {
    fn from(e: huntaway_store::Error) -> Self {
        WriteError::Defect(format!("database: {e}"))
    }
}

impl From<rusqlite::Error> for WriteError {
    fn from(e: rusqlite::Error) -> Self {
        WriteError::Defect(format!("database: {e}"))
    }
}

impl From<SyncError> for WriteError {
    fn from(e: SyncError) -> Self {
        match e {
            SyncError::Error(e) => WriteError::Defect(format!("{e:?}")),
            SyncError::Defect(d) => WriteError::Defect(d),
        }
    }
}

/// A value refused, with why.
pub fn refuse<A>(reason: impl Into<String>) -> Result<A, WriteError> {
    Err(WriteError::Refused(reason.into()))
}

/// The event that tells the board a field changed: the host's settings, its profiles, a profile's approval rules (by
/// its id), or the agent tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldEvent {
    Settings,
    Profiles,
    Rules(String),
    Tools,
}

/// How a field is read here.
pub type Read = Box<dyn Fn(&Connection) -> Result<Value, SyncError> + Send>;
/// How a field is set here: `Refused` for a value this host can't take.
pub type Write = Box<dyn Fn(&Connection, &Value) -> Result<(), WriteError> + Send>;

/// A setting that syncs, as it is on this host.
pub struct Field {
    pub name: String,
    pub read: Read,
    pub write: Write,
    pub event: FieldEvent,
    /// Null here with no entry means this host lacks it (a skill, a server, a profile another host has), not that it was
    /// removed here: no entry is made for it (HE-46).
    pub absent_unknown: bool,
}

/// What syncs on this host, over its tables.
pub trait Fields: Send + Sync {
    /// The fields that sync: this host's own, and those `known` (the entries' names) name that it lacks but can make.
    fn fields(&self, c: &Connection, known: &[String]) -> Result<Vec<Field>, SyncError>;
    /// Tells the board about fields that changed here, inside the transaction that changed them.
    fn announce(&self, tx: &mut Tx<'_>, changed: &[FieldEvent]) -> Result<(), SyncError>;
}

/// An entry being worked on in a pass, with what this host's tables last had (`seen`).
#[derive(Debug, Clone)]
struct Row {
    entry: SyncEntry,
    seen: Option<String>,
}

/// What a pass over the entries did: whether any entry changed, and which fields changed here.
#[derive(Default)]
struct Pass {
    changed: bool,
    events: Vec<FieldEvent>,
}

/// The clock: now as `toISOString` writes it.
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

fn put(c: &Connection, r: &Row) -> Result<(), SyncError> {
    let e = &r.entry;
    repo::put(
        c,
        &SettingVersionRow {
            name: e.name.clone(),
            value: canon(&e.value),
            vv: canon_of(&e.vv),
            changed_at: e.changed_at.clone(),
            changed_by: e.changed_by.clone(),
            lost: canon_of(&e.lost),
            seen: r.seen.clone(),
            since: e.since.clone(),
        },
    )?;
    Ok(())
}

/// Every entry, by name; one that can't be read is dropped with a warning, as the old server did.
fn rows(c: &Connection) -> Result<IndexMap<String, Row>, SyncError> {
    let mut out = IndexMap::new();
    for r in repo::all(c)? {
        let vv: Option<Vv> = huntaway_protocol::json_text::from_str(&r.vv).ok();
        let lost: Option<Vec<SyncLost>> = huntaway_protocol::json_text::from_str(&r.lost).ok();
        let (Some(vv), Some(lost)) = (vv, lost) else {
            tracing::warn!(
                "settings sync: dropping the entry for {}, which can't be read",
                r.name
            );
            continue;
        };
        out.insert(
            r.name.clone(),
            Row {
                entry: SyncEntry {
                    name: r.name,
                    value: parse_json(&r.value),
                    vv,
                    changed_at: r.changed_at,
                    changed_by: r.changed_by,
                    since: r.since,
                    lost,
                },
                seen: r.seen,
            },
        );
    }
    Ok(out)
}

/// Sets a field here to its entry's value, if it differs, and notes what its tables then have.
fn apply(c: &Connection, f: &Field, r: &mut Row, pass: &mut Pass) -> Result<(), SyncError> {
    let before = canon(&(f.read)(c)?);
    if before != canon(&r.entry.value) {
        match (f.write)(c, &r.entry.value) {
            Ok(()) => {}
            Err(WriteError::Refused(why)) => {
                tracing::warn!("settings sync: {} stays as it is here: {why}", r.entry.name)
            }
            Err(WriteError::Defect(d)) => return Err(SyncError::Defect(d)),
        }
    }
    let after = canon(&(f.read)(c)?);
    if after != before {
        pass.events.push(f.event.clone());
    }
    r.seen = Some(after);
    Ok(())
}

fn off() -> SyncError {
    SyncError::Error(RpcError::Unavailable {
        what: "settings sync".into(),
        reason: "settings sync is off on this host".into(),
    })
}

/// A host's settings sync over its database and fields.
pub struct SettingsSync {
    db: Arc<Db>,
    fields: Arc<dyn Fields>,
    me: String,
    clock: Clock,
}

impl SettingsSync {
    pub fn new(db: Arc<Db>, fields: Arc<dyn Fields>, host_id: &str) -> SettingsSync {
        SettingsSync {
            db,
            fields,
            me: host_id.to_owned(),
            clock: Arc::new(huntaway_store::columns::now_timestamp),
        }
    }

    /// With another clock (a test's).
    pub fn with_clock(mut self, clock: Clock) -> SettingsSync {
        self.clock = clock;
        self
    }

    pub fn host_id(&self) -> &str {
        &self.me
    }

    /// Whether this host syncs its settings: unless `settings_sync` is "false".
    pub fn enabled(&self) -> Result<bool, SyncError> {
        let v = self
            .db
            .read(|c| settings::get(c, SETTING).map_err(SyncError::from))?;
        Ok(v.as_deref() != Some("false"))
    }

    /// A change made on this host: its counter goes up, and what lost to the value before is dropped.
    fn bump(&self, r: &mut Row, value: Value, now: &str) {
        let e = &mut r.entry;
        e.value = value;
        let n = e.vv.get(&self.me).copied().unwrap_or(0) + 1;
        e.vv.insert(self.me.clone(), n);
        e.changed_at = now.to_owned();
        e.changed_by = self.me.clone();
        e.since = String::new();
        e.lost = vec![];
    }

    /// A value this host had before it synced (or set while sync was off): no time, and a vector of this host's counter
    /// alone, so it never counts as having seen what the board has.
    fn before_sync(&self, r: &mut Row, value: Value, since: &str) {
        let e = &mut r.entry;
        e.value = value;
        let n = e.vv.get(&self.me).copied().unwrap_or(0) + 1;
        e.vv = IndexMap::from([(self.me.clone(), n)]);
        e.changed_at = String::new();
        e.changed_by = self.me.clone();
        e.since = since.to_owned();
        e.lost = vec![];
    }

    /// Brings the entries up to date with this host's own tables (inside a transaction): a field that isn't as its
    /// entry last saw it was changed here; one with no entry gets its first, which loses to any host's real change; and
    /// an entry kept for a profile that has appeared since is applied to it.
    fn observe_in(
        &self,
        c: &Connection,
        have: &mut IndexMap<String, Row>,
        pass: &mut Pass,
        incoming: &[String],
    ) -> Result<IndexMap<String, Field>, SyncError> {
        let now = (self.clock)();
        // The first look since sync was switched on: what differs was set while it was off, not just now.
        let kept = settings::get(c, SINCE)?;
        let joining = kept.is_none();
        let since = kept.unwrap_or_else(|| now.clone());
        if joining {
            settings::set(c, SINCE, Some(&since))?;
            // Entries kept from an earlier time it synced that no other host has heard of (only its own counter) are
            // its own values still, and begin again with it.
            for r in have.values_mut() {
                if r.entry.vv.len() == 1 && r.entry.vv.contains_key(&self.me) {
                    let value = r.entry.value.clone();
                    self.before_sync(r, value, &since);
                    put(c, r)?;
                    pass.changed = true;
                }
            }
        }
        let mut known: Vec<String> = have.keys().cloned().collect();
        known.extend(incoming.iter().cloned());
        let mut here: IndexMap<String, Field> = IndexMap::new();
        for f in self.fields.fields(c, &known)? {
            here.insert(f.name.clone(), f);
        }
        for f in here.values() {
            let cur = canon(&(f.read)(c)?);
            match have.get_mut(&f.name) {
                None => {
                    // A skill or server this host doesn't have, which only another's entry names, isn't one it removed.
                    if f.absent_unknown && cur == "null" {
                        continue;
                    }
                    let mut r = Row {
                        entry: SyncEntry {
                            name: f.name.clone(),
                            value: Value::Null,
                            vv: IndexMap::new(),
                            changed_at: String::new(),
                            changed_by: self.me.clone(),
                            since: since.clone(),
                            lost: vec![],
                        },
                        seen: Some(cur.clone()),
                    };
                    self.before_sync(&mut r, parse_json(&cur), &since);
                    put(c, &r)?;
                    have.insert(f.name.clone(), r);
                    pass.changed = true;
                }
                Some(r) => {
                    if r.seen.is_none() {
                        apply(c, f, r, pass)?;
                    } else if r.seen.as_deref() != Some(cur.as_str()) {
                        if joining {
                            self.before_sync(r, parse_json(&cur), &since);
                        } else {
                            self.bump(r, parse_json(&cur), &now);
                        }
                        r.seen = Some(cur.clone());
                    } else if canon(&r.entry.value) != cur {
                        // A value this host couldn't take: try again, in case it's since been updated.
                        apply(c, f, r, pass)?;
                        if r.seen.as_deref() == Some(cur.as_str()) {
                            continue;
                        }
                    } else {
                        continue;
                    }
                    put(c, r)?;
                    pass.changed = true;
                }
            }
        }
        // A profile that's gone (or renamed): its entries are kept, for one of that name.
        for r in have.values_mut() {
            if r.seen.is_some() && !here.contains_key(&r.entry.name) {
                r.seen = None;
                put(c, r)?;
            }
        }
        Ok(here)
    }

    /// Announces what a pass changed here; entries that changed are news too.
    fn done(&self, tx: &mut Tx<'_>, pass: Pass) -> Result<(), SyncError> {
        let mut events = pass.events;
        if pass.changed {
            events.push(FieldEvent::Settings);
        }
        self.fields.announce(tx, &events)
    }

    /// Notes the changes made on this host since the last look. Nothing while sync is off.
    pub fn observe(&self) -> Result<(), SyncError> {
        if !self.enabled()? {
            self.db.tx(|tx| {
                if settings::get(tx, SINCE)?.is_some() {
                    settings::set(tx, SINCE, None)?;
                }
                Ok::<_, SyncError>(())
            })?;
            return Ok(());
        }
        self.db.tx(|tx| {
            let mut pass = Pass::default();
            let mut have = rows(tx)?;
            self.observe_in(tx, &mut have, &mut pass, &[])?;
            // (A change made here was announced by whoever made it: only what was applied is news.)
            pass.changed = false;
            self.done(tx, pass)
        })
    }

    /// This host's entries, up to date with its tables: none while sync is off.
    pub fn entries(&self) -> Result<Vec<SyncEntry>, SyncError> {
        if !self.enabled()? {
            return Ok(vec![]);
        }
        self.observe()?;
        let all = self.db.read(rows)?;
        Ok(all.into_values().map(|r| r.entry).collect())
    }

    /// `settingsSync.get`.
    pub fn status(&self) -> Result<SettingsSyncStatus, SyncError> {
        Ok(SettingsSyncStatus {
            enabled: self.enabled()?,
            host_id: self.me.clone(),
            entries: self.entries()?,
        })
    }

    /// Merges another host's entries into this host's and applies those that changed: how many changed.
    pub fn merge(&self, given: &[SyncEntry]) -> Result<i64, SyncError> {
        if !self.enabled()? {
            return Err(off());
        }
        let incoming = check_entries(given)
            .map_err(|e| SyncError::Error(RpcError::invalid("entries", e.0)))?;
        self.db.tx(|tx| {
            let mut pass = Pass::default();
            let mut have = rows(tx)?;
            let names: Vec<String> = incoming.iter().map(|e| e.name.clone()).collect();
            let here = self.observe_in(tx, &mut have, &mut pass, &names)?;
            pass.changed = false;
            let mut n = 0;
            for e in &incoming {
                let local = have.get(&e.name);
                let Some(merged) = merge_entry(local.map(|r| &r.entry), e) else {
                    continue;
                };
                let mut r = Row {
                    entry: merged,
                    seen: local.and_then(|r| r.seen.clone()),
                };
                if let Some(f) = here.get(&r.entry.name) {
                    apply(tx, f, &mut r, &mut pass)?;
                }
                put(tx, &r)?;
                have.insert(r.entry.name.clone(), r);
                n += 1;
            }
            pass.changed = n > 0;
            self.done(tx, pass)?;
            Ok(n)
        })
    }

    /// Settles a field two hosts changed apart: `value` (one that lost, or any other) becomes its value, or with none the
    /// value that won stays. Either way a change made here, which the other hosts take.
    pub fn resolve(
        &self,
        name: &str,
        value: Option<Value>,
    ) -> Result<SettingsSyncStatus, SyncError> {
        if !self.enabled()? {
            return Err(off());
        }
        self.db.tx(|tx| {
            let mut pass = Pass::default();
            let mut have = rows(tx)?;
            let here = self.observe_in(tx, &mut have, &mut pass, &[])?;
            let Some(r) = have.get_mut(name) else {
                return Err(SyncError::Error(RpcError::invalid(
                    "name",
                    format!("no synced setting {name}"),
                )));
            };
            let now = (self.clock)();
            let value = value.unwrap_or_else(|| r.entry.value.clone());
            self.bump(r, value, &now);
            if let Some(f) = here.get(name) {
                // Checked by setting it here first: a value this host can't take isn't one to send to the others.
                let was = canon(&(f.read)(tx)?);
                if was != canon(&r.entry.value) {
                    match (f.write)(tx, &r.entry.value) {
                        Ok(()) => {}
                        Err(WriteError::Refused(why)) => {
                            return Err(SyncError::Error(RpcError::invalid(
                                "value",
                                format!("{name} {why}"),
                            )));
                        }
                        Err(WriteError::Defect(d)) => return Err(SyncError::Defect(d)),
                    }
                }
                r.entry.value = (f.read)(tx)?;
                let seen = canon(&r.entry.value);
                if was != seen {
                    pass.events.push(f.event.clone());
                }
                r.seen = Some(seen);
            }
            put(tx, r)?;
            pass.changed = true;
            self.done(tx, pass)
        })?;
        self.status()
    }
}
