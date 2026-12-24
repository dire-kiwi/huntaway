//! `huntaway telemetry`: sets up and checks the ClickHouse that telemetry goes to, and sends it what came before.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::platform::config::{Args, Config, Flag, SERVE, VERSION, process_env};
use crate::platform::text::{some, trim_path};
use crate::platform::time;
use crate::settings::store::get;
use crate::telemetry::backfill::collect;
use crate::telemetry::clickhouse::{Failed, Query, TABLES, Target, query, split, statements};
use crate::telemetry::{self, SINCE};

pub const FLAGS: &[Flag] = &[
    Flag {
        name: "url",
        env: "HUNTAWAY_TELEMETRY_URL",
        value: true,
        about: "ClickHouse: http://USER[:PASSWORD]@HOST:8123[/DATABASE] (a password left out is read from HUNTAWAY_TELEMETRY_PASSWORD)",
    },
    Flag { name: "data-dir", env: "HUNTAWAY_DATA_DIR", value: true, about: "backfill: the board's data folder (default ~/.local/share/huntaway-effect)" },
    Flag { name: "dry-run", env: "", value: false, about: "backfill: count what would be sent, and send nothing" },
];

fn target(url: &str) -> Result<Target, String> {
    let p = split(url)?;
    let password = if p.password.is_empty() { process_env("HUNTAWAY_TELEMETRY_PASSWORD").unwrap_or_default() } else { p.password };
    Ok(Target { url: p.url, database: p.database.unwrap_or_else(|| "huntaway".into()), user: p.user, password })
}

pub async fn run(own: &[String]) -> Result<(), String> {
    let args = Args::read(FLAGS, own)?;
    let url = args.text("url", &process_env, FLAGS).and_then(|u| some(&u));
    let given = || target(url.as_deref().ok_or("give ClickHouse's address with --url")?);
    let http = reqwest::Client::new();
    match args.rest.first().map(String::as_str) {
        Some("init") => init(&http, &given()?).await,
        Some("test") => test(&http, &given()?).await,
        Some("backfill") => {
            let given = url.is_some().then(given).transpose()?;
            backfill(&http, given, args.text("data-dir", &process_env, FLAGS), args.is_on("dry-run", &process_env, FLAGS)).await
        }
        _ => Err("telemetry takes init, test or backfill".into()),
    }
}

async fn init(http: &reqwest::Client, to: &Target) -> Result<(), String> {
    let database = &to.database;
    if !telemetry::is_name(database) {
        return Err(format!("\"{database}\" isn't a ClickHouse database name"));
    }
    let why = |e: Failed| format!("telemetry init: {}{}", e.why, telemetry::hint(&e));
    let make = format!("CREATE DATABASE IF NOT EXISTS {database}");
    query(http, to, &make, Query { without_database: true, ..Query::default() }).await.map_err(why)?;
    for statement in statements() {
        query(http, to, &statement, Query::default()).await.map_err(why)?;
    }
    let list = "SELECT name FROM system.tables WHERE database = currentDatabase() ORDER BY name FORMAT TSV";
    let there = query(http, to, list, Query::default()).await.map_err(why)?;
    let missing: Vec<&str> = TABLES.into_iter().filter(|t| !there.lines().any(|l| l == *t)).collect();
    if !missing.is_empty() {
        return Err(format!("these tables still aren't there: {}", missing.join(", ")));
    }
    println!("{}: database {database} has {}.", to.url, TABLES.join(", "));
    println!(
        "Each host writes with a login of its own that can only insert, e.g.:
  CREATE USER huntaway_<host> IDENTIFIED BY '…' HOST IP '192.168.0.0/16';
  GRANT INSERT ON {database}.* TO huntaway_<host>;
and is set up on its Settings page (Telemetry), or with --telemetry-url."
    );
    Ok(())
}

async fn test(http: &reqwest::Client, to: &Target) -> Result<(), String> {
    let mut failed = 0;
    for table in TABLES {
        let q = Query { rows: Some(String::new()), ..Query::default() };
        match query(http, to, &format!("INSERT INTO {table} FORMAT JSONEachRow"), q).await {
            Ok(_) => println!("{table}: ok"),
            Err(e) => {
                failed += 1;
                println!("{table}: {}{}", e.why, telemetry::hint(&e));
            }
        }
    }
    if failed == 0 { Ok(()) } else { Err(format!("{failed} of the tables can't be written to")) }
}

async fn backfill(http: &reqwest::Client, given: Option<Target>, dir: Option<String>, is_dry: bool) -> Result<(), String> {
    let config = Config::read(&Args::read(SERVE, &[])?, &[], &process_env)?;
    let dir = trim_path(&dir.map_or(config.data_dir, |d| crate::platform::config::expand(&d, &config.home)));
    let file = format!("{dir}/board.db");
    if !Path::new(&file).exists() {
        return Err(format!("no board database in {dir} (give --data-dir)"));
    }
    let host_id = std::fs::read_to_string(format!("{dir}/host_id")).ok().and_then(|id| some(&id));
    let host_id = host_id.ok_or_else(|| format!("{dir} has no host_id: is it a board's data folder?"))?;
    let hostname = || std::fs::read_to_string("/proc/sys/kernel/hostname").ok().and_then(|n| some(&n));
    let host_name = config.name.or_else(hostname).unwrap_or_else(|| "host".into());

    let wrong = |e: crate::error::Error| e.text();
    let db = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("can't open {file}: {e}"))?;
    let setting = |key: &str| get(&db, key).map_err(wrong);
    let to = match (given, setting("telemetry_url")?) {
        (Some(given), _) => Some(given),
        (None, Some(url)) => Some(Target {
            url,
            database: setting("telemetry_database")?.unwrap_or_else(|| "huntaway".into()),
            user: setting("telemetry_user")?.unwrap_or_default(),
            password: setting("telemetry_password")?.unwrap_or_default(),
        }),
        (None, None) if is_dry => None,
        (None, None) => return Err("this host has no ClickHouse set up (Settings → the host → Telemetry): give one with --url".into()),
    };
    let until = setting(SINCE)?.unwrap_or_else(time::now);
    let (mut total, mut kinds) = (0, BTreeMap::<String, usize>::new());
    for batch in collect(&db, &until).map_err(wrong)? {
        total += batch.rows.len();
        for row in &batch.rows {
            *kinds.entry(row["event"].as_str().unwrap_or_default().to_owned()).or_default() += 1;
        }
        let Some(to) = to.as_ref().filter(|_| !is_dry) else { continue };
        let row = |mut row: serde_json::Value| {
            row["ts"] = telemetry::clickhouse::at(row["ts"].as_str().unwrap_or_default()).into();
            (row["host_id"], row["host_name"], row["version"]) = (host_id.clone().into(), host_name.clone().into(), VERSION.into());
            row["attrs"] = telemetry::words(&row["attrs"]);
            row.to_string()
        };
        let q = Query {
            rows: Some(batch.rows.into_iter().map(row).collect::<Vec<_>>().join("\n")),
            settings: vec![
                ("input_format_skip_unknown_fields", "1".into()),
                ("date_time_input_format", "best_effort".into()),
                ("insert_deduplication_token", format!("backfill:{host_id}:{}", batch.key)),
            ],
            limit: Some(Duration::from_secs(120)),
            ..Query::default()
        };
        query(http, to, "INSERT INTO events FORMAT JSONEachRow", q).await.map_err(|e| format!("{}{}", e.why, telemetry::hint(&e)))?;
    }
    let kinds = kinds.iter().map(|(kind, n)| format!("{n} {kind}")).collect::<Vec<_>>().join(", ");
    println!("{} {total} rows from before {until}: {}.", if is_dry { "Would send" } else { "Sent" }, if kinds.is_empty() { "nothing" } else { &kinds });
    Ok(())
}
