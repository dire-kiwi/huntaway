//! ClickHouse over HTTP: a statement, or rows for one, and what it says went wrong.

use std::fmt;
use std::io::Write;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::platform::text::head;
use crate::platform::time;

pub const SCHEMA: &str = include_str!("schema.sql");
pub const TABLES: [&str; 4] = ["events", "agent_events", "logs", "metrics"];
/// What a row's errors in reading are, which sending it again won't mend.
const UNREADABLE: [u32; 13] = [6, 26, 27, 32, 33, 38, 41, 53, 69, 70, 72, 117, 131];
const GZIP_FROM: usize = 1024;

#[derive(Clone, PartialEq)]
pub struct Target {
    pub url: String,
    pub database: String,
    pub user: String,
    pub password: String,
}
impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.url, self.database)
    }
}

/// `http://USER:PASSWORD@HOST:8123/DATABASE`, each part on its own.
#[derive(Clone, PartialEq)]
pub struct Parts {
    pub url: String,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
}
pub fn split(raw: &str) -> Result<Parts, String> {
    let mut url = reqwest::Url::parse(raw.trim()).map_err(|_| format!("not a URL: {raw}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("not an http(s) URL: {raw}"));
    }
    let (user, password, path) = (decoded(url.username()), decoded(url.password().unwrap_or_default()), decoded(url.path()));
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    let database = path.trim_matches('/');
    let database = (!database.is_empty()).then(|| database.to_owned());
    Ok(Parts { url: url.as_str().trim_end_matches('/').to_owned(), user, password, database })
}
fn decoded(s: &str) -> String {
    let (bytes, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while let Some(b) = bytes.get(i) {
        let code = s.get(i + 1..i + 3).filter(|two| *b == b'%' && two.bytes().all(|b| b.is_ascii_hexdigit()));
        out.push(code.and_then(|two| u8::from_str_radix(two, 16).ok()).unwrap_or(*b));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Failed {
    pub why: String,
    /// Its HTTP status: 0 when it didn't answer.
    pub status: u16,
    pub code: Option<u32>,
}
impl Failed {
    pub fn is_of_the_rows(&self) -> bool {
        ([400, 500].contains(&self.status) && self.code.is_some_and(|c| UNREADABLE.contains(&c))) || self.status == 413
    }
    /// Something the user has to put right: its address, its login, its tables.
    pub fn is_of_the_setup(&self) -> bool {
        (400..500).contains(&self.status) && ![408, 429].contains(&self.status) && !self.is_of_the_rows()
    }
}

#[derive(Default)]
pub struct Query<'a> {
    pub rows: Option<String>,
    pub settings: Vec<(&'a str, String)>,
    pub without_database: bool,
    pub limit: Option<Duration>,
}

pub async fn query(http: &reqwest::Client, to: &Target, statement: &str, q: Query<'_>) -> Result<String, Failed> {
    let mut params = q.settings;
    if !q.without_database && !to.database.is_empty() {
        params.push(("database", to.database.clone()));
    }
    let mut request = http.post(format!("{}/", to.url)).timeout(q.limit.unwrap_or(Duration::from_secs(30)));
    if !to.user.is_empty() {
        request = request.header("X-ClickHouse-User", &to.user);
    }
    if !to.password.is_empty() {
        request = request.header("X-ClickHouse-Key", &to.password);
    }
    request = match q.rows {
        None => request.header("Content-Type", "text/plain").body(statement.to_owned()),
        Some(rows) => {
            params.push(("query", statement.to_owned()));
            let request = request.header("Content-Type", "application/x-ndjson");
            if rows.len() < GZIP_FROM { request.body(rows) } else { request.header("Content-Encoding", "gzip").body(gzip(&rows)) }
        }
    };
    let unreachable =
        |e: &reqwest::Error| Failed { why: format!("ClickHouse at {} couldn't be reached: {}", to.url, crate::error::request(e)), ..Failed::default() };
    let answer = request.query(&params).send().await.map_err(|e| unreachable(&e))?;
    let status = answer.status().as_u16();
    let code = answer.headers().get("x-clickhouse-exception-code").and_then(|v| v.to_str().ok()?.parse().ok()).filter(|c| *c > 0);
    let text = answer.text().await.unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(text);
    }
    let said = said(&text);
    Err(Failed { why: if said.is_empty() { format!("HTTP {status}") } else { said }, status, code })
}
fn gzip(text: &str) -> Vec<u8> {
    let mut to = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    // Into memory, which doesn't fail.
    let _ = to.write_all(text.as_bytes());
    to.finish().unwrap_or_default()
}

/// What ClickHouse says went wrong, without its version and its stack.
pub fn said(text: &str) -> String {
    static VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s*\(version [^()]*(?:\([^()]*\))?\)\s*$").ok());
    static CODE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^Code: (\d+)\. DB::Exception: ").ok());
    let without = |text: &str, of: &LazyLock<Option<Regex>>, with: &str| match &**of {
        Some(of) => of.replace(text, with).into_owned(),
        None => text.to_owned(),
    };
    let text = without(&without(text, &VERSION, ""), &CODE, "Code $1: ");
    head(text.split("Stack trace").next().unwrap_or_default().trim(), 1024).to_owned()
}

pub fn statements() -> Vec<String> {
    let plain = SCHEMA.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
    plain.split(";\n").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// A time as ClickHouse reads it.
pub fn at(iso: &str) -> String {
    let text = time::normal(iso).unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into());
    text.replace('T', " ").replace('Z', "")
}
/// From one time to another in milliseconds: 0 when either isn't one.
pub fn between(from: &str, to: &str) -> i64 {
    time::parse(from).zip(time::parse(to)).map_or(0, |(a, b)| (b - a).max(0))
}
