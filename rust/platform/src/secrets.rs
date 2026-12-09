//! Secrets by name (apps/server/src/platform/Secrets.ts): values the board makes once and keeps, never shown or
//! logged. Kept in the `settings` table under their name (the VAPID key, the telemetry password), through
//! `huntaway-store`'s `rows::settings`.

use std::fmt;
use std::sync::Arc;

use huntaway_store::rows::settings;

use crate::db::Db;

/// A value that is never shown: its `Debug` and `Display` say only its label (`Redacted`).
#[derive(Clone, PartialEq, Eq)]
pub struct Redacted {
    label: String,
    value: String,
}

impl Redacted {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Redacted {
        Redacted {
            label: label.into(),
            value: value.into(),
        }
    }

    /// The value itself, for the one place that uses it.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<redacted {}>", self.label)
    }
}

impl fmt::Display for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

pub struct Secrets {
    db: Arc<Db>,
}

fn sql(e: huntaway_store::Error) -> rusqlite::Error {
    match e {
        huntaway_store::Error::Sql(e) => e,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    }
}

impl Secrets {
    pub fn new(db: Arc<Db>) -> Secrets {
        Secrets { db }
    }

    /// The secret `name`, if it has been made.
    pub fn get(&self, name: &str) -> rusqlite::Result<Option<Redacted>> {
        self.db.read(|c| {
            Ok(settings::secret(c, name)
                .map_err(sql)?
                .map(|v| Redacted::new(name, v)))
        })
    }

    /// The secret `name`; the first time, `make`'s value, kept. Two first uses at once both get the one kept (the
    /// first to be written wins).
    pub fn get_or_make(
        &self,
        name: &str,
        make: impl FnOnce() -> String,
    ) -> rusqlite::Result<Redacted> {
        if let Some(found) = self.get(name)? {
            return Ok(found);
        }
        let value = make();
        self.db.tx(|tx| {
            settings::secret_or_make(tx, name, || value)
                .map(|v| Redacted::new(name, v))
                .map_err(sql)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Events;

    #[test]
    fn made_once_kept_and_never_shown() {
        let secrets = Secrets::new(Arc::new(Db::memory(Arc::new(Events::new()))));
        assert_eq!(secrets.get("vapid_key").unwrap(), None);
        let made = secrets
            .get_or_make("vapid_key", || "s3cret".into())
            .unwrap();
        assert_eq!(made.expose(), "s3cret");
        let again = secrets.get_or_make("vapid_key", || "other".into()).unwrap();
        assert_eq!(again.expose(), "s3cret");
        assert_eq!(
            format!("{made:?} {made}"),
            "<redacted vapid_key> <redacted vapid_key>"
        );
    }
}
