//! Typed rows of the core tables, with their reads and writes: what each column holds, as the TypeScript server's
//! repositories (`ProfileRepo`, `AgentConfigRepo`, `ProjectRepo`, `TaskRepo`, `PenRepo`, `SettingsRepo`, `HostSettings`,
//! `TaskDocumentRepo`, `PermissionRepo`, `RunRepo`) read and write it.
//!
//! A row type has every column of its table, also those the TypeScript's wire type leaves out (`profiles.asana_token`,
//! `tasks.context_detail`…), so that reading a row and writing it back changes nothing. JSON columns are typed values
//! read leniently (a value that doesn't read is the column's fallback, as `JsonColumn` does) whose objects keep the
//! fields this crate doesn't know (`extra`), so a newer build's fields survive a write from here. Columns the
//! TypeScript reads as open JSON (`Schema.Unknown`) are [`serde_json::Value`].

pub mod agent_config;
pub mod agent_tools;
pub mod approval_log;
pub mod automation;
pub mod checkpoint;
pub mod desktop_op;
pub mod document;
pub mod fanout;
pub mod image;
pub mod json;
pub mod learning;
pub mod link;
pub mod migration;
pub mod pen;
pub mod permission;
pub mod pr_watch;
pub mod profile;
pub mod project;
pub mod push;
pub mod relocation;
pub mod review;
pub mod run;
pub mod setting_version;
pub mod settings;
pub mod sign_in;
pub mod space_teleport;
pub mod task;
pub mod telemetry;
pub mod thread;
pub mod workflow;

/// A TEXT column or JSON string holding one of a fixed set of values, by the TypeScript's `Schema.Literals`.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        impl $name {
            /// Every value, in the TypeScript's order.
            pub const ALL: &[$name] = &[$($name::$variant),+];

            /// The value as stored.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }

            /// The value stored as `text`, if it's one.
            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                let text = value.as_str()?;
                $name::parse(text).ok_or_else(|| {
                    rusqlite::types::FromSqlError::Other(
                        format!("{text:?} isn't a {}", stringify!($name)).into(),
                    )
                })
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(rusqlite::types::ToSqlOutput::from(self.as_str()))
            }
        }
    };
}
pub(crate) use text_enum;

/// The `serde(with)` of an `Option<Option<T>>` field the TypeScript has as `optional(NullOr(…))`: absent (None), null
/// (Some(None)) or a value. Use with `#[serde(default, skip_serializing_if = "Option::is_none", with = "…")]`.
pub mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// The columns of a row type, joined for a SELECT or INSERT.
pub(crate) fn column_list(columns: &[&str]) -> String {
    columns.join(", ")
}

/// `UPDATE <table> SET a = ?2, b = ?3 … WHERE <key> = ?1` for every column but the first, which is the key.
pub(crate) fn update_sql(table: &str, columns: &[&str]) -> String {
    let sets: Vec<String> = columns
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, c)| format!("{c} = ?{}", i + 1))
        .collect();
    format!(
        "UPDATE {table} SET {} WHERE {} = ?1",
        sets.join(", "),
        columns[0]
    )
}

/// `INSERT INTO <table> (a, b …) VALUES (?1, ?2 …)`.
pub(crate) fn insert_sql(table: &str, columns: &[&str]) -> String {
    let marks: Vec<String> = (1..=columns.len()).map(|i| format!("?{i}")).collect();
    format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        column_list(columns),
        marks.join(", ")
    )
}
