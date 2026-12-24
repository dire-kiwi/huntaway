//! Settings sync: the hosts linked to each other keep their settings, profiles and global tools alike. Each host has an
//! entry for every setting with who changed it when; hosts exchange those, and what is newer elsewhere is written here.

pub mod exchange;
mod fields;
pub mod merge;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::approvals;
use crate::app::App;
use crate::contract::types::{SettingsSyncStatus, SyncEntry, SyncLost};
use crate::error::{Error, Res, invalid, unavailable};
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::row::{Rows, json as to_json};
use crate::platform::time;
use crate::profiles::{self, configs};
use crate::settings::{host, store};
use crate::warn;
use fields::{Field, No, Pass};
use merge::{canon, merged, parse};

/// When this host began to sync, which decides between values from before.
const SINCE: &str = "settings_sync_since";

/// An entry, and what the setting was here when it was last looked at: none while it isn't anything here.
#[derive(Clone, Debug)]
struct Row {
    entry: SyncEntry,
    seen: Option<String>,
}
type Rows_ = BTreeMap<String, Row>;

pub fn is_on(c: &Connection) -> Res<bool> {
    Ok(store::get(c, "settings_sync")?.as_deref() != Some("false"))
}
fn off() -> Error {
    unavailable("settings sync", "settings sync is off on this host")
}

fn rows(c: &Connection) -> Res<Rows_> {
    #[derive(Deserialize)]
    struct Kept {
        name: String,
        changed_at: String,
        changed_by: String,
        since: String,
    }
    let mut out = BTreeMap::new();
    let kept: Vec<Kept> = c.rows("SELECT name, changed_at, changed_by, since FROM setting_versions ORDER BY name", [])?;
    let mut json = c.prepare_cached("SELECT value, vv, lost, seen FROM setting_versions WHERE name = ?")?;
    for k in kept {
        // As text, for a value may be anything.
        let (value, vv, lost, seen): (String, String, String, Option<String>) =
            json.query_row([&k.name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        let (Ok(vv), Ok(lost)) = (json::from_str(&vv), json::from_str::<Vec<SyncLost>>(&lost)) else {
            warn!("settings sync", "dropping the entry for {}, which can't be read", k.name);
            continue;
        };
        let entry = SyncEntry { name: k.name.clone(), value: parse(&value), vv, changed_at: k.changed_at, changed_by: k.changed_by, since: k.since, lost };
        out.insert(k.name, Row { entry, seen });
    }
    Ok(out)
}
fn put(c: &Connection, r: &Row) -> Res<()> {
    let e = &r.entry;
    c.run(
        "INSERT INTO setting_versions (name, value, vv, changed_at, changed_by, lost, seen, since) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
          ON CONFLICT (name) DO UPDATE SET value = excluded.value, vv = excluded.vv, changed_at = excluded.changed_at,
            changed_by = excluded.changed_by, lost = excluded.lost, seen = excluded.seen, since = excluded.since",
        params![e.name, canon(&e.value), to_json(&e.vv), e.changed_at, e.changed_by, to_json(&e.lost), r.seen, e.since],
    )?;
    Ok(())
}

/// One look at the settings here, in one transaction.
struct Look<'a> {
    app: &'a App,
    t: &'a Tx<'a>,
    now: String,
    since: String,
    /// This host has only now begun to sync: what it has is from before, and loses to what the others have.
    joining: bool,
    have: Rows_,
    /// In the order they are written in: a profile's configs before it, say.
    here: Vec<Field>,
    /// Whether an entry changed.
    changed: bool,
    pass: Pass,
}
impl<'a> Look<'a> {
    fn new(app: &'a App, t: &'a Tx<'a>, incoming: &[SyncEntry]) -> Res<Self> {
        let (now, kept) = (time::now(), store::get(t, SINCE)?);
        let have = rows(t)?;
        let names: Vec<String> = have.keys().cloned().chain(incoming.iter().map(|e| e.name.clone())).collect();
        let since = kept.clone().unwrap_or_else(|| now.clone());
        let mut look = Self { app, t, now, since, joining: kept.is_none(), have, here: vec![], changed: false, pass: Pass::default() };
        if look.joining {
            look.join()?;
        }
        look.here = fields::all(t, names.iter())?;
        look.observe()?;
        Ok(look)
    }

    /// What this host alone ever changed counts as from before it synced.
    fn join(&mut self) -> Res<()> {
        store::set(self.t, SINCE, Some(&self.since))?;
        let me = &self.app.identity.host_id;
        let own: Vec<String> = self.have.iter().filter(|(_, r)| r.entry.vv.keys().eq([me])).map(|(name, _)| name.clone()).collect();
        for name in own {
            let Some(mut row) = self.have.remove(&name) else { continue };
            let value = row.entry.value.take();
            self.change(&mut row, value, true);
            self.keep(row)?;
        }
        Ok(())
    }
    /// Has an entry say that this host set this value.
    fn change(&self, row: &mut Row, value: Value, before_sync: bool) {
        let (me, e) = (&self.app.identity.host_id, &mut row.entry);
        let n = e.vv.get(me).unwrap_or(&0) + 1;
        if before_sync {
            e.vv.clear();
        }
        e.vv.insert(me.clone(), n);
        e.value = value;
        e.changed_at = if before_sync { String::new() } else { self.now.clone() };
        e.since = if before_sync { self.since.clone() } else { String::new() };
        e.changed_by.clone_from(me);
        e.lost.clear();
    }
    fn field(&self, name: &str) -> Option<Field> {
        self.here.iter().find(|f| f.name == name).cloned()
    }
    fn keep(&mut self, row: Row) -> Res<()> {
        put(self.t, &row)?;
        self.have.insert(row.entry.name.clone(), row);
        self.changed = true;
        Ok(())
    }
    /// Writes an entry's value here. One that isn't taken stays in the entry alone.
    fn apply(&mut self, field: &Field, row: &mut Row) -> Res<()> {
        let before = canon(&field.read(self.app, self.t)?);
        if before != canon(&row.entry.value) {
            match field.write(self.app, self.t, &row.entry.value, &mut self.pass) {
                Ok(()) => {}
                Err(No::Refused(why)) => warn!("settings sync", "{} stays as it is here: {why}", field.name),
                Err(No::Failed(e)) => return Err(e),
            }
        }
        let after = canon(&field.read(self.app, self.t)?);
        if after != before {
            field.note(&mut self.pass);
        }
        row.seen = Some(after);
        Ok(())
    }

    /// Finds what changed here since the last look.
    fn observe(&mut self) -> Res<()> {
        for field in self.here.clone() {
            let now = canon(&field.read(self.app, self.t)?);
            let row = match self.have.remove(&field.name) {
                None if field.absent_is_unknown() && now == "null" => continue,
                None => {
                    let entry = SyncEntry { name: field.name.clone(), ..SyncEntry::default() };
                    let mut row = Row { entry, seen: Some(now.clone()) };
                    self.change(&mut row, parse(&now), true);
                    row
                }
                Some(mut row) if row.seen.is_none() => {
                    self.apply(&field, &mut row)?;
                    row
                }
                Some(mut row) if row.seen.as_ref() != Some(&now) => {
                    let joining = self.joining;
                    self.change(&mut row, parse(&now), joining);
                    row.seen = Some(now);
                    row
                }
                Some(mut row) => {
                    // It wasn't taken, or not yet.
                    let same = canon(&row.entry.value) == now;
                    if !same {
                        self.apply(&field, &mut row)?;
                    }
                    if same || row.seen.as_ref() == Some(&now) {
                        self.have.insert(field.name.clone(), row);
                        continue;
                    }
                    row
                }
            };
            self.keep(row)?;
        }
        let gone: Vec<String> =
            self.have.iter().filter(|(name, r)| r.seen.is_some() && !self.here.iter().any(|f| f.name == **name)).map(|(n, _)| n.clone()).collect();
        for name in gone {
            if let Some(row) = self.have.get_mut(&name) {
                row.seen = None;
                put(self.t, row)?;
            }
        }
        Ok(())
    }

    fn take(&mut self, incoming: Vec<SyncEntry>) -> Res<usize> {
        let mut taken = 0;
        for came in incoming {
            let row = self.have.get(&came.name);
            let Some(entry) = merged(row.map(|r| &r.entry), &came) else { continue };
            let mut row = Row { entry, seen: row.and_then(|r| r.seen.clone()) };
            if let Some(field) = self.field(&came.name) {
                self.apply(&field, &mut row)?;
            }
            self.keep(row)?;
            taken += 1;
        }
        self.changed = taken > 0;
        Ok(taken)
    }

    /// Tells the clients what changed; what is left to do goes on once this is kept.
    fn done(self) -> Res<Pass> {
        let (app, t) = (self.app, self.t);
        if self.changed || self.pass.settings {
            t.emit(json!({"type": "settings_changed", "settings": host::get(t)?}));
        }
        if self.pass.profiles {
            configs::emit_changed(app, t)?;
        }
        if self.pass.tools {
            t.emit(json!({"type": "agent_tools_changed"}));
        }
        for profile in &self.pass.rules {
            if profiles::get(t, profile)?.is_some() {
                t.emit(json!({"type": "approval_rules", "profile_id": profile, "rules": approvals::view(approvals::saved(t, profile)?)}));
            }
        }
        Ok(self.pass)
    }
}

/// What a look has done to profiles beside the database: their folders, and threads that start with another agent.
async fn after(app: &App, pass: Pass) {
    profiles::settle(app, &pass.made, &pass.deleted);
    for (profile, moves) in pass.moved {
        profiles::repick(app, &profile, moves).await;
    }
}

/// Notes what was changed here.
pub async fn observe(app: &App) -> Res<()> {
    let pass = app.tx(|t| {
        if !is_on(t)? {
            if store::get(t, SINCE)?.is_some() {
                store::set(t, SINCE, None)?;
            }
            return Ok(Pass::default());
        }
        let mut look = Look::new(app, t, &[])?;
        look.changed = false;
        look.done()
    })?;
    after(app, pass).await;
    Ok(())
}
pub async fn entries(app: &App) -> Res<Vec<SyncEntry>> {
    observe(app).await?;
    app.read(|t| if is_on(t)? { Ok(rows(t)?.into_values().map(|r| r.entry).collect()) } else { Ok(vec![]) })
}
/// `settingsSync.get`.
pub async fn status(app: &App) -> Res<SettingsSyncStatus> {
    let entries = entries(app).await?;
    Ok(SettingsSyncStatus { enabled: app.read(|t| is_on(t))?, host_id: app.identity.host_id.clone(), entries })
}
/// `settingsSync.merge`: how many of another host's entries said something new.
pub async fn merge(app: &App, incoming: Vec<SyncEntry>) -> Res<usize> {
    if !app.read(|t| is_on(t))? {
        return Err(off());
    }
    let incoming = merge::checked(incoming)?;
    let (taken, pass) = app.tx(|t| {
        let mut look = Look::new(app, t, &incoming)?;
        let taken = look.take(incoming.clone())?;
        Ok((taken, look.done()?))
    })?;
    after(app, pass).await;
    Ok(taken)
}
/// `settingsSync.resolve`: settles a setting on a value, or on what it is; the values that lost are forgotten.
pub async fn resolve(app: &App, name: &str, value: Option<&Value>) -> Res<SettingsSyncStatus> {
    if !app.read(|t| is_on(t))? {
        return Err(off());
    }
    let pass = app.tx(|t| {
        let mut look = Look::new(app, t, &[])?;
        let mut row = look.have.remove(name).ok_or_else(|| invalid("name", format!("no synced setting {name}")))?;
        let value = value.cloned().unwrap_or_else(|| row.entry.value.clone());
        look.change(&mut row, value, false);
        if let Some(field) = look.field(name) {
            let before = canon(&field.read(app, t)?);
            if before != canon(&row.entry.value) {
                field.write(app, t, &row.entry.value, &mut look.pass).map_err(|no| match no {
                    No::Refused(why) => invalid("value", format!("{name} {why}")),
                    No::Failed(e) => e,
                })?;
            }
            row.entry.value = field.read(app, t)?;
            let now = canon(&row.entry.value);
            if now != before {
                field.note(&mut look.pass);
            }
            row.seen = Some(now);
        }
        look.keep(row)?;
        look.done()
    })?;
    after(app, pass).await;
    status(app).await
}

/// Looks whenever something that is kept alike may have changed.
pub async fn observing(app: App) -> Res<()> {
    loop {
        let mut events = app.events.watch(None).live;
        loop {
            if let Err(e) = observe(&app).await {
                warn!("settings sync", "{e}");
            }
            loop {
                match events.recv().await {
                    Some(e) if exchange::is_synced(&e) => break,
                    Some(_) => {}
                    None => break,
                }
            }
            if events.is_closed() {
                break;
            }
        }
    }
}
