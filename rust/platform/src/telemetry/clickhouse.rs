//! ClickHouse's HTTP interface (apps/server/src/platform/telemetry/clickhouse.ts), for the exporter and `huntaway
//! telemetry`: a statement in a POST, its data (an insert's rows) in the body with the statement in the URL.

use std::io::Write;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::secrets::Redacted;

/// Where telemetry goes: ClickHouse's HTTP address (no credentials), its database and its login.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub url: String,
    pub database: String,
    pub user: String,
    pub password: Redacted,
}

/// A URL's parts, as `split_url` takes them out of it.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlParts {
    pub url: String,
    pub user: String,
    pub password: String,
    /// None when the URL has no path.
    pub database: Option<String>,
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// A URL's credentials and database taken out of it (`http://user:pass@host:8123/huntaway`), as `--telemetry-url`
/// takes them; or why it isn't one ClickHouse could be at.
pub fn split_url(raw: &str) -> Result<UrlParts, String> {
    let Ok(mut u) = url::Url::parse(raw.trim()) else {
        return Err(format!("not a URL: {raw}"));
    };
    if u.scheme() != "http" && u.scheme() != "https" {
        return Err(format!("not an http(s) URL: {raw}"));
    }
    let user = decode(u.username());
    let password = decode(u.password().unwrap_or_default());
    let path = decode(u.path()).trim_matches('/').to_string();
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_path("/");
    u.set_query(None);
    u.set_fragment(None);
    Ok(UrlParts {
        url: u.to_string().trim_end_matches('/').to_string(),
        user,
        password,
        database: (!path.is_empty()).then_some(path),
    })
}

/// ClickHouse's codes for data it couldn't read into a table's columns.
const PARSE_CODES: [i64; 13] = [6, 26, 27, 32, 33, 38, 41, 53, 69, 70, 72, 117, 131];

/// An error ClickHouse answered with (`status` 0 when it couldn't be reached), its message cleaned and cut to 1 KB.
#[derive(Debug, Clone, PartialEq)]
pub struct ClickHouseError {
    pub reason: String,
    pub status: u16,
    /// ClickHouse's error code (`X-ClickHouse-Exception-Code`), e.g. 516 for a wrong password.
    pub code: Option<i64>,
}

/// ClickHouse refused the rows themselves: they can't be read into the table's columns, or are too big.
pub fn bad_rows(e: &ClickHouseError) -> bool {
    ((e.status == 400 || e.status == 500) && e.code.is_some_and(|c| PARSE_CODES.contains(&c)))
        || e.status == 413
}

/// It is how ClickHouse or the login is set up rather than something that passes: retrying soon won't help.
pub fn setup_error(e: &ClickHouseError) -> bool {
    (400..500).contains(&e.status) && e.status != 408 && e.status != 429 && !bad_rows(e)
}

/// The body is gzipped from this size on.
const GZIP_FROM: usize = 1024;

static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\(version [^()]*(?:\([^()]*\))?\)\s*$").unwrap());
static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Code: (\d+)\. DB::Exception: ").unwrap());
static STACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Stack trace[\s\S]*$").unwrap());

/// ClickHouse's error message, without its stack trace and version, and cut to 1 KB.
pub fn clean_error(text: &str) -> String {
    let t = VERSION.replace(text, "");
    let t = CODE.replace(&t, "Code $1: ");
    let t = STACK.replace(&t, "");
    t.trim().chars().take(1024).collect()
}

/// What a query sends besides its statement.
#[derive(Debug, Clone, Default)]
pub struct QueryOptions {
    /// Data for an INSERT: the statement then goes in the URL. Gzipped when it's large enough to be worth it.
    pub body: Option<String>,
    /// Settings for this query, sent in the URL.
    pub settings: Vec<(String, String)>,
    /// Run without the target's database (to create it).
    pub no_database: bool,
    /// 30 s if not given.
    pub timeout: Option<Duration>,
}

/// Runs a statement and gives ClickHouse's answer.
pub async fn query(
    http: &reqwest::Client,
    target: &Target,
    statement: &str,
    options: QueryOptions,
) -> Result<String, ClickHouseError> {
    let mut params: Vec<(String, String)> = vec![];
    if !options.no_database && !target.database.is_empty() {
        params.push(("database".into(), target.database.clone()));
    }
    params.extend(options.settings.iter().cloned());
    let mut request = http.post(format!("{}/", target.url));
    if !target.user.is_empty() {
        request = request.header("X-ClickHouse-User", &target.user);
    }
    let password = target.password.expose();
    if !password.is_empty() {
        request = request.header("X-ClickHouse-Key", password);
    }
    match options.body {
        None => {
            request = request
                .header("content-type", "text/plain")
                .body(statement.to_string());
        }
        Some(body) => {
            params.push(("query".into(), statement.into()));
            request = request.header("content-type", "application/x-ndjson");
            if body.len() >= GZIP_FROM {
                let mut gz =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                let _ = gz.write_all(body.as_bytes());
                request = request
                    .header("Content-Encoding", "gzip")
                    .body(gz.finish().unwrap_or_default());
            } else {
                request = request.body(body);
            }
        }
    }
    request = request.query(&params);
    let unreachable = |why: String| ClickHouseError {
        reason: format!("ClickHouse at {} couldn't be reached: {why}", target.url),
        status: 0,
        code: None,
    };
    let timeout = options.timeout.unwrap_or(Duration::from_secs(30));
    let response = match tokio::time::timeout(timeout, request.send()).await {
        Err(_) => return Err(unreachable("timed out".into())),
        Ok(Err(e)) => return Err(unreachable(transport_reason(&e))),
        Ok(Ok(r)) => r,
    };
    let status = response.status().as_u16();
    let code = response
        .headers()
        .get("x-clickhouse-exception-code")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|c| *c > 0);
    let text = response.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        let reason = clean_error(&text);
        return Err(ClickHouseError {
            reason: if reason.is_empty() {
                format!("HTTP {status}")
            } else {
                reason
            },
            status,
            code,
        });
    }
    Ok(text)
}

/// A transport failure's words: reqwest's innermost cause (Node's are its own; the TypeScript says the platform's).
fn transport_reason(e: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = e;
    while let Some(inner) = source.source() {
        source = inner;
    }
    source.to_string()
}

/// Splits a .sql text into its statements, leaving out comments.
pub fn statements(sql: &str) -> Vec<String> {
    static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r";\s*(?:\n|$)").unwrap());
    let text: Vec<&str> = sql
        .split('\n')
        .filter(|l| !l.trim().starts_with("--"))
        .collect();
    END.split(&text.join("\n"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A time as V8's `Date` reads an ISO string, or None.
pub fn parse_iso(iso: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(iso.trim())
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc))
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(iso.trim(), "%Y-%m-%dT%H:%M:%S%.f")
                .ok()
                .map(|n| n.and_utc())
        })
}

/// An ISO time as ClickHouse's DateTime64 parses it in JSONEachRow: `2026-11-08 10:00:00.123` (UTC).
pub fn ch_time(iso: &str) -> String {
    match parse_iso(iso) {
        Some(t) => t.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => "1970-01-01 00:00:00.000".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(status: u16, code: Option<i64>) -> ClickHouseError {
        ClickHouseError {
            reason: String::new(),
            status,
            code,
        }
    }

    #[test]
    fn urls_split_into_their_login_and_database_and_errors_are_classed() {
        assert_eq!(
            split_url("http://a%40b:p%3Aw@host:8123/db/"),
            Ok(UrlParts {
                url: "http://host:8123".into(),
                user: "a@b".into(),
                password: "p:w".into(),
                database: Some("db".into()),
            })
        );
        assert_eq!(
            split_url("https://host"),
            Ok(UrlParts {
                url: "https://host".into(),
                user: String::new(),
                password: String::new(),
                database: None,
            })
        );
        assert!(split_url("ftp://x").is_err());
        assert!(setup_error(&e(403, Some(516))));
        assert!(setup_error(&e(404, Some(115))), "an unknown setting");
        assert!(setup_error(&e(400, Some(62))), "a syntax error");
        assert!(bad_rows(&e(400, Some(27))));
        assert!(!setup_error(&e(503, None)) && !bad_rows(&e(503, None)));
        assert!(!setup_error(&e(429, None)));
        assert_eq!(
            statements(super::super::schema::SCHEMA).len(),
            super::super::schema::TABLES.len()
        );
    }

    #[test]
    fn errors_are_cleaned_and_times_are_clickhouses() {
        assert_eq!(
            clean_error(
                "Code: 516. DB::Exception: huntaway_h: Authentication failed. (AUTHENTICATION_FAILED) (version 24.8.4.13 (official build))\n"
            ),
            "Code 516: huntaway_h: Authentication failed. (AUTHENTICATION_FAILED)"
        );
        assert_eq!(clean_error("x\nStack trace:\n0. a"), "x");
        assert_eq!(
            ch_time("2026-11-08T10:00:00.123Z"),
            "2026-11-08 10:00:00.123"
        );
        assert_eq!(ch_time("nope"), "1970-01-01 00:00:00.000");
    }
}
