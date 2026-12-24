//! What a starting server says of itself on its output, and how it is put to the person
//! (apps/desktop/src/main/{progress,ServerProcess}.ts).

use serde::Deserialize;
use serde_json::Value;

/// How far the start has come.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub what: String,
    pub more: Option<String>,
    /// Of 1, when there is a measure.
    pub part: Option<f32>,
}

impl Step {
    pub fn new(what: impl Into<String>) -> Self {
        Self { what: what.into(), ..Self::default() }
    }

    pub fn more(self, more: impl Into<String>) -> Self {
        Self { more: Some(more.into()), ..self }
    }
}

/// Why the database couldn't be backed up, which a server that changes it does first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct NoBackup {
    /// `space`, `permissions` or another.
    pub reason: String,
    pub why: String,
    pub dir: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Doing {
    pub step: String,
    #[serde(default)]
    done: Option<f64>,
    #[serde(default)]
    total: Option<f64>,
    /// What a backup is written to, whose size is how far it is.
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// It listens. Its token, unless it was given one.
    Ready(Option<String>),
    Doing(Doing),
    NoBackup(NoBackup),
    /// For a person to read.
    Said(String),
}

pub fn read(line: &str) -> Line {
    let after = |tag: &str| line.find(tag).map(|at| line[at + tag.len()..].trim());
    let parsed = |json: &str| serde_json::from_str::<Value>(json).ok();
    if let Some(ready) = after("HUNTAWAY_READY ").and_then(parsed).filter(|r| r["port"].is_number()) {
        return Line::Ready(ready["token"].as_str().map(str::to_owned));
    }
    if let Some(why) = after("HUNTAWAY_BACKUP_FAILED ").and_then(|json| serde_json::from_str(json).ok()) {
        return Line::NoBackup(why);
    }
    let doing = line.strip_prefix("HUNTAWAY_PROGRESS ").and_then(|json| serde_json::from_str(json).ok());
    doing.map_or_else(|| Line::Said(line.to_owned()), Line::Doing)
}

fn bytes(n: f64, of: f64) -> String {
    match of {
        of if of >= 1e9 => format!("{:.1} GB", n / 1e9),
        of if of >= 1e6 => format!("{} MB", (n / 1e6).round()),
        _ => format!("{} KB", (n / 1e3).round()),
    }
}

impl Doing {
    /// In words, with `written` bytes of its file there.
    pub fn step(&self, written: Option<u64>) -> Step {
        let total = self.total.unwrap_or(0.0);
        let part = |done: f64| (total > 0.0).then_some((done / total) as f32);
        match self.step.as_str() {
            "backup" => {
                let done = written.map_or(self.done.unwrap_or(0.0), |w| w as f64).min(total);
                let more = format!("{} of {}, so that it can go back if the new version is no good", bytes(done, total), bytes(total, total));
                Step { what: "Backing up the database".into(), more: (total > 0.0).then_some(more), part: part(done) }
            }
            "migrate" => {
                let done = self.done.unwrap_or(0.0).min(total);
                let more = (total > 0.0).then(|| format!("{} of {total}", (done + 1.0).min(total)));
                Step { what: "Updating the database".into(), more, part: part(done) }
            }
            "start" => Step::new("Starting the board"),
            _ => Step::new("Starting the server"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_lines_are_told_apart() {
        assert_eq!(read(r#"HUNTAWAY_READY {"port":4100,"token":"abc"}"#), Line::Ready(Some("abc".into())));
        assert_eq!(read(r#"[x] HUNTAWAY_READY {"port":4100,"token":null}"#), Line::Ready(None));
        assert_eq!(read("HUNTAWAY_READY soon"), Line::Said("HUNTAWAY_READY soon".into()));
        let why = NoBackup { reason: "space".into(), why: "the disk is full".into(), dir: "/d".into() };
        assert_eq!(read(r#"HUNTAWAY_BACKUP_FAILED {"reason":"space","why":"the disk is full","dir":"/d"}"#), Line::NoBackup(why));
        let Line::Doing(doing) = read(r#"HUNTAWAY_PROGRESS {"step":"migrate","done":2,"total":8}"#) else { panic!("not a step") };
        assert_eq!(doing.step(None), Step { what: "Updating the database".into(), more: Some("3 of 8".into()), part: Some(0.25) });
        assert_eq!(read(r#"it said HUNTAWAY_PROGRESS {"step":"start"}"#), Line::Said(r#"it said HUNTAWAY_PROGRESS {"step":"start"}"#.into()));
    }

    #[test]
    fn a_backup_is_as_far_as_its_file_is_long() {
        let doing = Doing { step: "backup".into(), total: Some(2e9), ..Doing::default() };
        let step = doing.step(Some(500_000_000));
        assert_eq!(step.more.as_deref(), Some("0.5 GB of 2.0 GB, so that it can go back if the new version is no good"));
        assert_eq!(step.part, Some(0.25));
        assert_eq!(doing.step(Some(3_000_000_000)).part, Some(1.0));
        assert_eq!(Doing { total: None, ..doing }.step(Some(5)), Step::new("Backing up the database"));
        assert_eq!((bytes(1.5e6, 3e6), bytes(1500.0, 9000.0)), ("2 MB".into(), "2 KB".into()));
        assert_eq!(Doing { step: "start".into(), ..Doing::default() }.step(None), Step::new("Starting the board"));
    }
}
