//! The board as the TypeScript server sends it: `board.watch`'s snapshot and `plugins.list`, in the wire format
//! (packages/contracts). Only the fields the board screen reads are kept; the rest are ignored.

use serde::Deserialize;

/// What the board screen is drawn from: the snapshot `board.watch` sends first, and the plugins (for the sidebar).
/// fixtures/demo-board.json is one of these, captured from the demo board (`scripts/test-server.sh --demo`).
#[derive(Clone, Debug, Deserialize)]
pub struct Fixture {
    pub snapshot: Snapshot,
    #[serde(default)]
    pub plugins: Vec<Plugin>,
}

impl Fixture {
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        Ok(serde_json::from_str(json)?)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Snapshot {
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub configs: Vec<Config>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
}

/// A Claude or Codex login a task runs under: which agent's mark its card shows.
#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub id: String,
    #[serde(default)]
    pub agent: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    #[serde(default)]
    pub archived_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Backlog,
    Todo,
    InProgress,
    NeedsAttention,
    InReview,
    ReadyForMerge,
    Done,
}

impl Status {
    /// The board's columns, in order (Ready for merge is a label in the header instead).
    pub const COLUMNS: [Status; 6] = [
        Status::Backlog,
        Status::Todo,
        Status::InProgress,
        Status::NeedsAttention,
        Status::InReview,
        Status::Done,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Status::Backlog => "Backlog",
            Status::Todo => "To do",
            Status::InProgress => "In progress",
            Status::NeedsAttention => "Needs attention",
            Status::InReview => "In review",
            Status::ReadyForMerge => "Ready for merge",
            Status::Done => "Done",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Status::Backlog => "backlog",
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::NeedsAttention => "needs_attention",
            Status::InReview => "in_review",
            Status::ReadyForMerge => "ready_for_merge",
            Status::Done => "done",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Todo {
    pub text: String,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Review {
    pub state: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Task {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub task_type: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub number: u32,
    pub key: String,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub position: f64,
    pub title: String,
    pub status: Status,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub done_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    #[serde(default)]
    pub attention_reason: Option<String>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub run_started_at: Option<String>,
    #[serde(default)]
    pub todos: Option<Vec<Todo>>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default)]
    pub claude_config_id: Option<String>,
}

impl Task {
    fn is_type(&self, t: &str) -> bool {
        self.kind == "task" && self.task_type.as_deref() == Some(t)
    }

    pub fn is_scratch(&self) -> bool {
        self.is_type("scratch")
    }

    /// Off the board's columns: the assistant and its routines, the pens' threads, a learning subject's and a stack's, and
    /// a task under another (a routine's run, a stack's thread).
    pub fn off_board(&self) -> bool {
        self.kind != "task"
            || self.parent_id.is_some()
            || ["assistant", "routine", "pens", "pen", "learning", "stack"]
                .iter()
                .any(|t| self.is_type(t))
    }

    /// In review with nothing left to run: the sidebar's purple count.
    pub fn ready_to_check(&self) -> bool {
        self.status == Status::InReview
            && !self.running
            && self.review.as_ref().is_none_or(|r| r.state == "passed")
    }

    /// Done more than two days ago: under the Done column's "archived" button rather than in it.
    pub fn is_archived(&self, now_ms: i64) -> bool {
        self.status == Status::Done
            && parse_time(self.done_at.as_deref().unwrap_or(&self.updated_at))
                .is_some_and(|at| now_ms - at > 2 * 86_400_000)
    }

    /// The key's prefix: the project's key, or the task's kind's letter.
    pub fn key_prefix<'a>(&self, project: Option<&'a Project>) -> &'a str {
        match project {
            Some(p) => &p.key,
            None if self.project_id.is_some() => "T",
            None if self.group_name.is_some() => "G",
            None if self.is_scratch() => "S",
            None => "T",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct PluginNav {
    pub title: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub nav: Option<PluginNav>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Milliseconds since the epoch of an ISO 8601 time in UTC as the server writes them (`2026-11-29T09:30:16.190Z`).
pub fn parse_time(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        std::str::from_utf8(b.get(from..from + len)?)
            .ok()?
            .parse()
            .ok()
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let ms = if b.get(19) == Some(&b'.') {
        let digits = b[20..].iter().take_while(|c| c.is_ascii_digit()).count();
        let frac: i64 = num(20, digits.min(3))?;
        frac * 10_i64.pow(3 - digits.min(3) as u32)
    } else {
        0
    };
    // Days from 1970-01-01 to y-mo-d (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + s * 1000 + ms)
}

/// How long ago `at` was, as the web UI's `timeAgo`: "just now", "5m ago", "3h ago", "2d ago".
pub fn time_ago(at: &str, now_ms: i64) -> String {
    let s = parse_time(at).map_or(0, |t| (now_ms - t).max(0) / 1000);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// How long, as the web UI's `duration`: "45s", "3m 12s", "1h 04m", "2d 3h".
pub fn duration(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        3600..86_400 => format!("{}h {:02}m", s / 3600, (s / 60) % 60),
        _ => format!("{}d {}h", s / 86_400, (s / 3600) % 24),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_servers_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_time("2026-11-29T09:30:16.190Z"),
            Some(1_795_944_616_190)
        );
        assert_eq!(parse_time("2000-03-01T00:00:01.5Z"), Some(951_868_801_500));
        assert_eq!(parse_time("nonsense"), None);
    }

    #[test]
    fn says_how_long_ago() {
        let at = "2026-11-29T09:30:16.190Z";
        let t = parse_time(at).unwrap();
        assert_eq!(time_ago(at, t + 59_000), "just now");
        assert_eq!(time_ago(at, t + 5 * 60_000), "5m ago");
        assert_eq!(time_ago(at, t + 3 * 3_600_000), "3h ago");
        assert_eq!(time_ago(at, t + 2 * 86_400_000), "2d ago");
        assert_eq!(duration(3_723_000), "1h 02m");
    }

    #[test]
    fn reads_the_demo_fixture() {
        let fixture = Fixture::parse(crate::DEMO_FIXTURE).unwrap();
        assert_eq!(fixture.snapshot.profiles[0].name, "Default");
        assert_eq!(fixture.snapshot.tasks.len(), 12);
        assert!(fixture.plugins.iter().any(|p| p.id == "docs"));
    }
}
