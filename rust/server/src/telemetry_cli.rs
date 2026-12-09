//! `huntaway-rs telemetry …` (apps/server/src/cli/telemetry.ts): `init --url http://admin:pass@host:8123[/database]`
//! creates the database and tables (or brings them up to date); `test [--url …]` says whether a login can insert into
//! the tables; `backfill [--data-dir DIR] [--url …] [--dry-run]` sends a host's history from before telemetry was
//! turned on. A password left out of the URL is read from HUNTAWAY_TELEMETRY_PASSWORD. Each returns the exit code.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use huntaway_platform::secrets::Redacted;
use huntaway_platform::telemetry::backfill::collect;
use huntaway_platform::telemetry::clickhouse::{
    ClickHouseError, QueryOptions, Target, ch_time, query, split_url, statements,
};
use huntaway_platform::telemetry::schema::{SCHEMA, TABLES};
use regex::Regex;
use serde_json::{Value, json};

fn fail(command: &str, message: &str) -> i32 {
    eprintln!("huntaway telemetry {command}: {message}");
    1
}

/// The ClickHouse a URL names, with its password from the URL or HUNTAWAY_TELEMETRY_PASSWORD.
fn target_of(command: &str, raw: &str) -> Result<Target, i32> {
    let u = split_url(raw).map_err(|e| fail(command, &e))?;
    let from_env = std::env::var("HUNTAWAY_TELEMETRY_PASSWORD").unwrap_or_default();
    Ok(Target {
        url: u.url,
        database: u.database.unwrap_or_else(|| "huntaway".into()),
        user: u.user,
        password: Redacted::new(
            "telemetry password",
            if u.password.is_empty() {
                from_env
            } else {
                u.password
            },
        ),
    })
}

fn required(command: &str, url: Option<&str>) -> Result<Target, i32> {
    match url {
        Some(u) => target_of(command, u),
        None => Err(fail(command, "give ClickHouse's address with --url")),
    }
}

fn hint(e: &ClickHouseError) -> &'static str {
    if matches!(e.code, Some(60) | Some(81)) {
        " (run `huntaway telemetry init` with an admin login)"
    } else {
        ""
    }
}

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_]\w*$").unwrap());

/// Creates the database and the tables, or brings them up to date (every statement can run again).
pub async fn init(url: Option<&str>) -> i32 {
    let t = match required("init", url) {
        Ok(t) => t,
        Err(code) => return code,
    };
    if !NAME.is_match(&t.database) {
        return fail(
            "init",
            &format!("\"{}\" isn't a ClickHouse database name", t.database),
        );
    }
    let http = huntaway_platform::http::client();
    let run = async {
        query(
            &http,
            &t,
            &format!("CREATE DATABASE IF NOT EXISTS {}", t.database),
            QueryOptions {
                no_database: true,
                ..Default::default()
            },
        )
        .await?;
        for st in statements(SCHEMA) {
            query(&http, &t, &st, QueryOptions::default()).await?;
        }
        query(
            &http,
            &t,
            "SELECT name FROM system.tables WHERE database = currentDatabase() ORDER BY name FORMAT TSV",
            QueryOptions::default(),
        )
        .await
    };
    let have = match run.await {
        Ok(text) => text
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>(),
        Err(e) => return fail("init", &format!("{}{}", e.reason, hint(&e))),
    };
    let missing: Vec<&str> = TABLES
        .iter()
        .copied()
        .filter(|x| !have.iter().any(|h| h == x))
        .collect();
    if !missing.is_empty() {
        return fail(
            "init",
            &format!("these tables still aren't there: {}", missing.join(", ")),
        );
    }
    println!(
        "{}: database {} has {}.",
        t.url,
        t.database,
        TABLES.join(", ")
    );
    println!(
        "Each host writes with a login of its own that can only insert, e.g.:
  CREATE USER huntaway_<host> IDENTIFIED BY '…' HOST IP '192.168.0.0/16';
  GRANT INSERT ON {}.* TO huntaway_<host>;
and is set up on its Settings page (Telemetry), or with --telemetry-url.",
        t.database
    );
    0
}

/// An empty insert into each table, as a host's Test button does into `events`.
pub async fn test(url: Option<&str>) -> i32 {
    let t = match required("test", url) {
        Ok(t) => t,
        Err(code) => return code,
    };
    let http = huntaway_platform::http::client();
    let mut failed = 0;
    for table in TABLES {
        let r = query(
            &http,
            &t,
            &format!("INSERT INTO {table} FORMAT JSONEachRow"),
            QueryOptions {
                body: Some(String::new()),
                ..Default::default()
            },
        )
        .await;
        match r {
            Ok(_) => println!("{table}: ok"),
            Err(e) => {
                failed += 1;
                println!("{table}: {}{}", e.reason, hint(&e));
            }
        }
    }
    if failed > 0 { 1 } else { 0 }
}

/// A host's history from before it sent, for the profiles that send, straight to ClickHouse (not through the outbox).
pub async fn backfill(data_dir: Option<PathBuf>, url: Option<&str>, dry_run: bool) -> i32 {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let data_home =
        std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
    let dir = data_dir
        .or_else(|| std::env::var_os("HUNTAWAY_DATA_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(format!("{data_home}/huntaway-effect")));
    let file = dir.join("board.db");
    if !file.exists() {
        return fail(
            "backfill",
            &format!("no board database in {} (give --data-dir)", dir.display()),
        );
    }
    let host_id = std::fs::read_to_string(dir.join("host_id"))
        .unwrap_or_default()
        .trim()
        .to_string();
    if host_id.is_empty() {
        return fail(
            "backfill",
            &format!(
                "{} has no host_id: is it a board's data folder?",
                dir.display()
            ),
        );
    }
    let name = std::env::var("HUNTAWAY_NAME").unwrap_or_default();
    let host_name = if name.trim().is_empty() {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|h| h.trim().to_string())
            .unwrap_or_else(|_| "host".into())
    } else {
        name.trim().to_string()
    };
    // Read-only, beside the running server.
    let conn = match huntaway_store::open_read_only(&file) {
        Ok(c) => c,
        Err(e) => return fail("backfill", &e.to_string()),
    };
    let setting = |key: &str| {
        huntaway_store::rows::settings::get(&conn, key)
            .ok()
            .flatten()
    };
    // ClickHouse: --url's, else the host's own settings.
    let mut target = match url {
        Some(u) => match target_of("backfill", u) {
            Ok(t) => Some(t),
            Err(code) => return code,
        },
        None => None,
    };
    if target.is_none()
        && let Some(saved) = setting("telemetry_url")
    {
        target = Some(Target {
            url: saved,
            database: setting("telemetry_database").unwrap_or_else(|| "huntaway".into()),
            user: setting("telemetry_user").unwrap_or_default(),
            password: Redacted::new(
                "telemetry password",
                setting("telemetry_password").unwrap_or_default(),
            ),
        });
    }
    if target.is_none() && !dry_run {
        return fail(
            "backfill",
            "this host has no ClickHouse set up (Settings → the host → Telemetry): give one with --url",
        );
    }
    let until = setting("telemetry_since").unwrap_or_else(huntaway_store::columns::now_timestamp);
    let batches = match collect(&conn, &until) {
        Ok(b) => b,
        Err(e) => return fail("backfill", &e.to_string()),
    };
    let http = huntaway_platform::http::client();
    let mut total = 0;
    for b in &batches {
        total += b.rows.len();
        let Some(t) = target.as_ref().filter(|_| !dry_run) else {
            continue;
        };
        let body: Vec<String> = b
            .rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                let ts = r
                    .get("ts")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                r.insert("host_id".into(), json!(host_id));
                r.insert("host_name".into(), json!(host_name));
                r.insert("version".into(), json!(huntaway_platform::config::VERSION));
                r.insert("ts".into(), json!(ch_time(&ts)));
                Value::Object(r).to_string()
            })
            .collect();
        let sent = query(
            &http,
            t,
            &format!("INSERT INTO {} FORMAT JSONEachRow", b.table),
            QueryOptions {
                body: Some(body.join("\n")),
                settings: vec![
                    ("input_format_skip_unknown_fields".into(), "1".into()),
                    ("date_time_input_format".into(), "best_effort".into()),
                    (
                        "insert_deduplication_token".into(),
                        format!("backfill:{host_id}:{}", b.key),
                    ),
                ],
                timeout: Some(Duration::from_secs(120)),
                ..Default::default()
            },
        )
        .await;
        if let Err(e) = sent {
            return fail("backfill", &format!("{}{}", e.reason, hint(&e)));
        }
    }
    let mut kinds: Vec<(String, usize)> = vec![];
    for b in &batches {
        for r in &b.rows {
            let k = match r.get("event") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => "undefined".into(),
            };
            match kinds.iter_mut().find(|(n, _)| *n == k) {
                Some(e) => e.1 += 1,
                None => kinds.push((k, 1)),
            }
        }
    }
    let list = kinds
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "{} {total} rows from before {until}: {}.",
        if dry_run { "Would send" } else { "Sent" },
        if list.is_empty() { "nothing" } else { &list }
    );
    0
}
