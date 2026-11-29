//! Huntaway's telemetry tables in ClickHouse (apps/server/src/platform/telemetry/schema.ts, unchanged, so hosts on
//! either server write the same tables). `schema.sql` is the TypeScript's `SCHEMA` text, byte for byte: `huntaway
//! telemetry init` runs each statement in the database it's given, any number of times.

pub const SCHEMA: &str = include_str!("schema.sql");

/// The tables, which are what the exporter's rows go to.
pub const TABLES: [&str; 4] = ["events", "agent_events", "logs", "metrics"];

pub fn is_table(name: &str) -> bool {
    TABLES.contains(&name)
}
