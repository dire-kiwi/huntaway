//! What was done on the board and when: prompts, the time they are taken for, and agents' runs
//! (apps/web/src/components/settings/analytics/{analytics,range,useActivity}.ts).

use std::collections::HashMap;
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::board::epoch_ms;
use super::time::{Day, Zone};
use crate::Board;

pub mod context;
pub mod disk;
pub mod tokens;

/// The colours projects have, in the order they come.
pub const PALETTE: [u32; 8] = [0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x008300, 0x9085e9, 0xe66767];
/// That of what is of no project, and of those the palette is out for.
pub const NEUTRAL: u32 = 0x6b6b7b;
/// What stands for a project where a thread is in none.
pub const SCRATCH: &str = "scratch";
pub const MIN: i64 = 60_000;
pub const HOUR: i64 = 60 * MIN;

/// `2h 05m`
pub fn hm(ms: i64) -> String {
    let min = (ms + MIN / 2).div_euclid(MIN);
    if min < 60 { format!("{min}m") } else { format!("{}h {:02}m", min / 60, min % 60) }
}

pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `1,234,567`
pub fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let first = digits.len() % 3;
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && i % 3 == first {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `12%` of `of`; a dash of nothing.
pub fn percent(n: f64, of: f64) -> String {
    // Nothing added up is -0.
    let n = n + 0.0;
    if of == 0.0 { "–".into() } else { format!("{:.0}%", n * 100.0 / of) }
}

/// Which prompts are taken to follow one another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// A longer gap between prompts is a break, in minutes.
    pub idle: i64,
    /// What the first prompt after one counts for.
    pub lead: i64,
}

impl Default for Rules {
    fn default() -> Self {
        Self { idle: 30, lead: 5 }
    }
}

/// The days that are looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Today,
    Yesterday,
    #[default]
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    #[serde(rename = "last_7")]
    Last7,
    #[serde(rename = "last_30")]
    Last30,
    Custom,
}

impl Preset {
    pub const ALL: [(Self, &'static str, &'static str); 9] = [
        (Self::Today, "today", "Today"),
        (Self::Yesterday, "yesterday", "Yesterday"),
        (Self::ThisWeek, "this_week", "This week"),
        (Self::LastWeek, "last_week", "Last week"),
        (Self::ThisMonth, "this_month", "This month"),
        (Self::LastMonth, "last_month", "Last month"),
        (Self::Last7, "last_7", "Last 7 days"),
        (Self::Last30, "last_30", "Last 30 days"),
        (Self::Custom, "custom", "Custom…"),
    ];

    pub fn id(self) -> &'static str {
        Self::ALL.iter().find(|(p, ..)| *p == self).map_or("", |(_, id, _)| id)
    }

    pub fn of(id: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, i, _)| *i == id).map(|(p, ..)| *p)
    }

    /// The days it is on `today`; `custom` is what [`Preset::Custom`] goes from and to, in either order.
    pub fn range(self, today: Day, custom: (Day, Day)) -> Range {
        let (week, month) = (today.monday(), today.plus_months(0));
        let (from, to) = match self {
            Self::Today => (today, today.plus(1)),
            Self::Yesterday => (today.plus(-1), today),
            Self::ThisWeek => (week, week.plus(7)),
            Self::LastWeek => (week.plus(-7), week),
            Self::ThisMonth => (month, today.plus_months(1)),
            Self::LastMonth => (today.plus_months(-1), month),
            Self::Last7 => (today.plus(-6), today.plus(1)),
            Self::Last30 => (today.plus(-29), today.plus(1)),
            Self::Custom => (custom.0.min(custom.1), custom.0.max(custom.1).plus(1)),
        };
        Range { from, to }
    }
}

/// Days, without the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Range {
    pub from: Day,
    pub to: Day,
}

impl Range {
    pub fn days(self) -> impl Iterator<Item = Day> {
        self.from.until(self.to)
    }

    pub fn has(self, day: Day) -> bool {
        self.from <= day && day < self.to
    }

    /// `21 Dec 2026 – 27 Dec 2026`
    pub fn said(self) -> String {
        let (first, last) = (self.from.say("%-d %b %Y"), self.to.plus(-1).say("%-d %b %Y"));
        if first == last { first } else { format!("{first} – {last}") }
    }
}

/// A profile of a host that can be asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub host_name: String,
    pub profile_id: String,
    pub profile: String,
}

/// Those called `profile`, or all.
pub fn targets(board: &Board, profile: Option<&str>) -> Vec<Target> {
    let of = |h: &crate::model::Host| {
        let (host, host_name) = (h.id.clone(), h.name.clone());
        let mine = board.profiles.iter().filter(move |p| p.host_id == host && profile.is_none_or(|name| p.name == name));
        let host = h.id.clone();
        mine.map(move |p| Target { host: host.clone(), host_name: host_name.clone(), profile_id: p.id.clone(), profile: p.name.clone() }).collect::<Vec<_>>()
    };
    board.hosts.iter().filter(|h| h.connected).flat_map(of).collect()
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TaskRow {
    pub id: String,
    pub project_id: Option<String>,
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct EventRow {
    at: String,
    task_id: String,
    kind: String,
    text: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RunRow {
    task_id: String,
    kind: String,
    started_at: String,
    ended_at: Option<String>,
}

/// What `analytics.report` answers with.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Report {
    events: Vec<EventRow>,
    runs: Vec<RunRow>,
    tasks: Vec<TaskRow>,
    projects: Vec<ProjectRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectOf {
    pub id: String,
    pub profile: Option<String>,
    pub name: String,
    pub key: String,
    pub color: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskOf {
    pub id: String,
    pub host: String,
    pub profile: String,
    /// Where it is among [`Names::projects`].
    pub project: usize,
    pub kind: String,
    pub title: String,
    /// `HE-12`, or the title where it has no number.
    pub key: String,
}

impl TaskOf {
    /// What stands for it in a narrow column.
    pub fn short(&self) -> &str {
        if self.kind == "scratch" { "chat" } else { &self.key }
    }
}

/// What the threads and projects of the reports are called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    /// What is in no project first, then those of the reports as they came.
    pub projects: Vec<ProjectOf>,
    pub tasks: HashMap<String, TaskOf>,
}

impl Default for Names {
    fn default() -> Self {
        let none = ProjectOf { id: SCRATCH.into(), profile: None, name: "No project".into(), key: "No project".into(), color: NEUTRAL };
        Self { projects: vec![none], tasks: HashMap::new() }
    }
}

impl Names {
    pub(super) fn add<'a>(&mut self, of: &Target, projects: &[ProjectRow], tasks: impl IntoIterator<Item = &'a TaskRow>) {
        for p in projects {
            let color = PALETTE.get(self.projects.len() - 1).copied().unwrap_or(NEUTRAL);
            let it = ProjectOf { id: p.id.clone(), profile: Some(of.profile.clone()), name: p.name.clone(), key: p.key.clone(), color };
            match self.projects.iter().position(|had| had.id == p.id) {
                Some(at) => self.projects[at] = it,
                None => self.projects.push(it),
            }
        }
        for t in tasks {
            let project = t.project_id.as_ref().and_then(|id| self.projects.iter().position(|p| p.id == *id)).unwrap_or(0);
            let key = match &self.projects[project] {
                p if t.kind != "scratch" && project > 0 => format!("{}-{}", p.key, t.number),
                _ if t.title.is_empty() => "Untitled".into(),
                _ => t.title.clone(),
            };
            let (host, profile) = (of.host.clone(), of.profile.clone());
            self.tasks.insert(t.id.clone(), TaskOf { id: t.id.clone(), host, profile, project, kind: t.kind.clone(), title: t.title.clone(), key });
        }
    }

    /// Where the project of the thread `task` is; what isn't known is in none.
    pub fn project_at(&self, task: &str) -> usize {
        self.tasks.get(task).map_or(0, |t| t.project)
    }

    pub fn project(&self, task: &str) -> &ProjectOf {
        &self.projects[self.project_at(task)]
    }

    /// The projects a report can be narrowed to.
    pub fn choices(&self, profile: Option<&str>) -> impl Iterator<Item = &ProjectOf> {
        self.projects.iter().skip(1).filter(move |p| profile.is_none() || p.profile.as_deref() == profile)
    }

    /// Whether `task` is of `profile` and of `project`, where those are given.
    fn keeps(&self, task: &str, profile: Option<&str>, project: Option<&str>) -> bool {
        profile.is_none_or(|name| self.tasks.get(task).is_some_and(|t| t.profile == name)) && project.is_none_or(|id| self.project(task).id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Prompt,
    Start,
    Merge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at: i64,
    pub task: String,
    pub kind: Kind,
    pub text: String,
}

impl Event {
    pub fn said(&self) -> &str {
        match self.kind {
            Kind::Prompt => &self.text,
            Kind::Start => "Started the task",
            Kind::Merge => "Moved to Ready for merge",
        }
    }
}

/// A time spent on a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub task: String,
    pub start: i64,
    pub end: i64,
    /// It goes on.
    pub running: bool,
}

impl Span {
    pub fn long(&self) -> i64 {
        self.end - self.start
    }

    fn within(&self, from: i64, to: i64) -> Option<Self> {
        let (start, end) = (self.start.max(from), self.end.min(to));
        (end > start).then(|| Self { start, end, ..self.clone() })
    }
}

pub fn sum(spans: &[Span]) -> i64 {
    spans.iter().map(Span::long).sum()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub task: String,
    pub active: i64,
    pub agent: i64,
    pub prompts: usize,
    pub first: Option<i64>,
    pub last: Option<i64>,
}

/// What of the activity is shown, and what it adds up to.
#[derive(Clone, Debug)]
pub struct View {
    pub range: Range,
    pub names: Rc<Names>,
    pub events: Vec<Event>,
    /// The time that is taken for prompting.
    pub spans: Vec<Span>,
    pub runs: Vec<Span>,
    /// By thread, in the order they come.
    pub totals: Vec<Totals>,
}

/// When the reports have to begin, for the first prompt to be told from one after a break.
pub fn padded(from: i64, rules: Rules) -> i64 {
    from - rules.idle * MIN
}

/// The time that each prompt is taken for: since the one before it, on whichever thread that was.
fn active(events: &[Event], rules: Rules, from: i64, to: i64) -> Vec<Span> {
    let mut before = None;
    let mut out = Vec::new();
    for e in events {
        let gap = before.replace(e.at).map_or(i64::MAX, |was| e.at - was);
        let took = if gap <= rules.idle * MIN { gap } else { gap.min(rules.lead * MIN) };
        out.extend(Span { task: e.task.clone(), start: e.at - took, end: e.at, running: false }.within(from, to));
    }
    out
}

fn totals(events: &[Event], spans: &[Span], runs: &[Span]) -> Vec<Totals> {
    let mut all: Vec<Totals> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    let mut at = |id: &str, all: &mut Vec<Totals>| {
        *place.entry(id.to_owned()).or_insert_with(|| {
            all.push(Totals { task: id.to_owned(), ..Totals::default() });
            all.len() - 1
        })
    };
    for s in spans {
        let i = at(&s.task, &mut all);
        all[i].active += s.long();
    }
    for r in runs {
        let i = at(&r.task, &mut all);
        all[i].agent += r.long();
    }
    for e in events {
        let i = at(&e.task, &mut all);
        let t = &mut all[i];
        t.prompts += 1;
        t.first = Some(t.first.map_or(e.at, |was| was.min(e.at)));
        t.last = Some(t.last.map_or(e.at, |was| was.max(e.at)));
    }
    all
}

/// What of the reports is of `profile` and `project`. Every prompt counts for when another began, whoever it is of.
pub fn view(reports: &[(&Target, &Report)], range: Range, rules: Rules, only: (Option<&str>, Option<&str>), zone: &Zone, now: i64) -> View {
    let (from, to) = (zone.starts(range.from), zone.starts(range.to));
    let mut names = Names::default();
    let (mut events, mut runs) = (Vec::new(), Vec::new());
    for (target, r) in reports {
        names.add(target, &r.projects, &r.tasks);
        events.extend(r.events.iter().filter_map(|e| {
            let kind = match e.kind.as_str() {
                "start" => Kind::Start,
                "merge" => Kind::Merge,
                _ => Kind::Prompt,
            };
            Some(Event { at: epoch_ms(&e.at)?, task: e.task_id.clone(), kind, text: e.text.clone() })
        }));
        runs.extend(r.runs.iter().filter(|r| r.kind != "compact").filter_map(|r| {
            let end = r.ended_at.as_deref().map_or(Some(now), epoch_ms)?;
            Span { task: r.task_id.clone(), start: epoch_ms(&r.started_at)?, end, running: r.ended_at.is_none() }.within(from, to)
        }));
    }
    events.sort_by_key(|e| e.at);
    let mut spans = active(&events, rules, from, to);
    let keeps = |task: &str| names.keeps(task, only.0, only.1);
    spans.retain(|s| keeps(&s.task));
    runs.retain(|r| keeps(&r.task));
    events.retain(|e| from <= e.at && e.at < to && keeps(&e.task));
    let totals = totals(&events, &spans, &runs);
    View { range, names: Rc::new(names), events, spans, runs, totals }
}

/// What a day had.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DayOf {
    pub total: i64,
    pub prompts: usize,
    /// By where the project is among [`Names::projects`], in the order they come.
    pub projects: Vec<(usize, i64)>,
}

/// The parts of a day a span is in, one for each.
pub fn by_day(spans: &[Span], zone: &Zone) -> Vec<(Day, Span)> {
    let mut out = Vec::new();
    for s in spans {
        let mut start = s.start;
        while start < s.end {
            let day = zone.day_at(start);
            let end = zone.starts(day.plus(1)).min(s.end).max(start + 1);
            out.push((day, Span { start, end, ..s.clone() }));
            start = end;
        }
    }
    out
}

/// Spans of a thread that touch are one.
pub fn merged(spans: &[Span]) -> Vec<Span> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| s.start);
    let mut out: Vec<Span> = Vec::new();
    for s in sorted {
        match out.last_mut() {
            Some(last) if last.task == s.task && s.start <= last.end => last.end = last.end.max(s.end),
            _ => out.push(s),
        }
    }
    out
}

/// Spans in rows, with none over another.
pub fn lanes(spans: &[Span]) -> Vec<Vec<Span>> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| s.start);
    let mut out: Vec<Vec<Span>> = Vec::new();
    for s in sorted {
        match out.iter_mut().find(|lane| lane.last().is_none_or(|last| last.end <= s.start)) {
            Some(lane) => lane.push(s),
            None => out.push(vec![s]),
        }
    }
    out
}

/// A project of the table, with its threads.
#[derive(Clone, Debug)]
pub struct Group<'a> {
    pub project: usize,
    pub rows: Vec<&'a Totals>,
    pub active: i64,
    pub agent: i64,
    pub prompts: usize,
}

impl View {
    pub fn days(&self, zone: &Zone) -> HashMap<Day, DayOf> {
        let mut all: HashMap<Day, DayOf> = HashMap::new();
        for (day, s) in by_day(&self.spans, zone) {
            let (d, project) = (all.entry(day).or_default(), self.names.project_at(&s.task));
            d.total += s.long();
            match d.projects.iter_mut().find(|(p, _)| *p == project) {
                Some((_, ms)) => *ms += s.long(),
                None => d.projects.push((project, s.long())),
            }
        }
        for e in &self.events {
            all.entry(zone.day_at(e.at)).or_default().prompts += 1;
        }
        all
    }

    /// What is of `day` alone.
    pub fn of_day(&self, day: Day, zone: &Zone) -> Self {
        let range = Range { from: day, to: day.plus(1) };
        let (from, to) = (zone.starts(range.from), zone.starts(range.to));
        let clip = |spans: &[Span]| spans.iter().filter_map(|s| s.within(from, to)).collect::<Vec<_>>();
        let (spans, runs) = (clip(&self.spans), clip(&self.runs));
        let events: Vec<_> = self.events.iter().filter(|e| from <= e.at && e.at < to).cloned().collect();
        let totals = totals(&events, &spans, &runs);
        Self { range, names: self.names.clone(), events, spans, runs, totals }
    }

    /// The threads that were prompted or worked on.
    pub fn tasks(&self) -> usize {
        self.totals.iter().filter(|t| t.prompts > 0 || t.active > 0).count()
    }

    /// By project, those with the most active time first.
    pub fn groups(&self) -> Vec<Group<'_>> {
        let mut all: Vec<Group<'_>> = Vec::new();
        for t in &self.totals {
            let project = self.names.project_at(&t.task);
            let at = all.iter().position(|g| g.project == project).unwrap_or_else(|| {
                all.push(Group { project, rows: Vec::new(), active: 0, agent: 0, prompts: 0 });
                all.len() - 1
            });
            let g = &mut all[at];
            g.rows.push(t);
            (g.active, g.agent, g.prompts) = (g.active + t.active, g.agent + t.agent, g.prompts + t.prompts);
        }
        for g in &mut all {
            g.rows.sort_by_key(|t| std::cmp::Reverse((t.active, t.agent)));
        }
        all.sort_by_key(|g| std::cmp::Reverse((g.active, g.agent)));
        all
    }

    /// Prompts, and active and agent hours, by day and thread.
    pub fn csv(&self, zone: &Zone) -> String {
        let mut rows: Vec<(Day, &str, i64, i64, usize)> = Vec::new();
        let mut place: HashMap<(Day, String), usize> = HashMap::new();
        let (spans, runs) = (by_day(&self.spans, zone), by_day(&self.runs, zone));
        let all = spans.iter().map(|(day, s)| (*day, s.task.as_str(), s.long(), 0, 0));
        let all = all.chain(runs.iter().map(|(day, r)| (*day, r.task.as_str(), 0, r.long(), 0)));
        for (day, task, active, agent, prompts) in all.chain(self.events.iter().map(|e| (zone.day_at(e.at), e.task.as_str(), 0, 0, 1))) {
            let at = *place.entry((day, task.to_owned())).or_insert_with(|| {
                rows.push((day, task, 0, 0, 0));
                rows.len() - 1
            });
            let r = &mut rows[at];
            (r.2, r.3, r.4) = (r.2 + active, r.3 + agent, r.4 + prompts);
        }
        let key = |task: &str| self.names.tasks.get(task).map_or("", |t| t.key.as_str());
        rows.sort_by(|a, b| (a.0, key(a.1)).cmp(&(b.0, key(b.1))));
        let hours = |ms: i64| format!("{:.2}", ms as f64 / HOUR as f64);
        let mut out = String::from("Date,Project,Task,Title,Prompts,Active hours,Agent hours\n");
        for (day, task, active, agent, prompts) in rows {
            let title = self.names.tasks.get(task).map_or("", |t| t.title.as_str());
            let cells = [cell(&self.names.project(task).name), cell(key(task)), cell(title)].join(",");
            out.push_str(&format!("{day},{cells},{prompts},{},{}\n", hours(active), hours(agent)));
        }
        out
    }
}

fn cell(said: &str) -> String {
    // A spreadsheet takes what begins so for a sum to work out.
    let said = if said.starts_with(['=', '+', '-', '@']) { format!("'{said}") } else { said.to_owned() };
    if said.contains([',', '"', '\n', '\r']) { format!("\"{}\"", said.replace('"', "\"\"")) } else { said }
}

/// Lines across a chart: where its top is, and the value of each.
pub fn ticks(max: f64) -> (f64, Vec<f64>) {
    if max <= 0.0 {
        return (1.0, vec![0.0]);
    }
    let pow = 10f64.powf((max / 4.0).log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * pow).find(|st| max / st <= 4.0).unwrap_or(10.0 * pow);
    lines(max, step)
}

/// Those of a chart of hours.
pub fn hour_ticks(max: i64) -> (f64, Vec<f64>) {
    let max = (max as f64 / HOUR as f64).max(1.0);
    lines(max, [0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0].into_iter().find(|s| max / s <= 4.0).unwrap_or(12.0))
}

fn lines(max: f64, step: f64) -> (f64, Vec<f64>) {
    let n = (max / step).ceil();
    (n * step, (0..=n as usize).map(|i| i as f64 * step).collect())
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn target(profile: &str) -> Target {
        Target { host: "h".into(), host_name: "Studio".into(), profile_id: profile.into(), profile: profile.into() }
    }

    pub(crate) fn day(said: &str) -> Day {
        Day::parse(said).unwrap()
    }

    fn week() -> Range {
        Preset::ThisWeek.range(day("2026-12-24"), (day("2026-12-24"), day("2026-12-24")))
    }

    fn report() -> Report {
        let prompt = |at: &str, task: &str| json!({ "at": at, "task_id": task, "kind": "prompt", "text": "Go on" });
        serde_json::from_value(json!({
            "events": [
                prompt("2026-12-22T10:00:00Z", "a"), prompt("2026-12-22T10:20:00Z", "b"), prompt("2026-12-22T12:00:00Z", "a"),
                { "at": "2026-12-23T00:10:00Z", "task_id": "a", "kind": "start", "text": "" },
                prompt("2026-12-23T00:25:00Z", "gone"),
            ],
            "runs": [
                { "task_id": "a", "kind": "agent", "started_at": "2026-12-22T23:00:00Z", "ended_at": "2026-12-23T01:00:00Z" },
                { "task_id": "b", "kind": "agent", "started_at": "2026-12-23T00:30:00Z", "ended_at": null },
                { "task_id": "b", "kind": "compact", "started_at": "2026-12-23T00:30:00Z", "ended_at": "2026-12-23T01:00:00Z" },
            ],
            "tasks": [
                { "id": "a", "project_id": "p", "kind": "task", "number": 7, "title": "Say \"hi\", twice", "status": "done" },
                { "id": "b", "project_id": null, "kind": "scratch", "number": 0, "title": "A chat", "status": "done" },
            ],
            "projects": [{ "id": "p", "name": "Demo", "key": "DE" }],
        }))
        .unwrap()
    }

    fn seen(only: (Option<&str>, Option<&str>)) -> View {
        view(&[(&target("Work"), &report())], week(), Rules::default(), only, &Zone::default(), epoch_ms("2026-12-23T02:00:00Z").unwrap())
    }

    #[test]
    fn a_prompt_is_taken_for_the_time_since_the_one_before() {
        let v = seen((None, None));
        assert_eq!(v.spans.iter().map(|s| (s.task.as_str(), s.long() / MIN)).collect::<Vec<_>>(), [("a", 5), ("b", 20), ("a", 5), ("a", 5), ("gone", 15)]);
        assert_eq!((v.events.len(), v.tasks(), v.runs.len()), (5, 3, 2));
        assert_eq!(v.runs[1].long(), 90 * MIN);
        assert!(v.runs[1].running && !v.runs[0].running);
        // The other thread's prompts still say when one began.
        let demo = seen((Some("Work"), Some("p")));
        assert_eq!((demo.spans.len(), demo.events.len(), sum(&demo.spans)), (3, 3, 15 * MIN));
        assert!(seen((Some("Home"), None)).events.is_empty());
        assert_eq!(seen((None, Some(SCRATCH))).totals.iter().map(|t| t.task.as_str()).collect::<Vec<_>>(), ["b", "gone"]);
    }

    #[test]
    fn threads_are_added_up_by_project_and_day() {
        let v = seen((None, None));
        let groups: Vec<_> = v.groups().iter().map(|g| (v.names.projects[g.project].name.clone(), g.rows.len(), g.active / MIN, g.prompts)).collect();
        assert_eq!(groups, [("No project".into(), 2, 35, 2), ("Demo".into(), 1, 15, 3)]);
        let days = v.days(&Zone::default());
        assert_eq!(days[&day("2026-12-22")], DayOf { total: 30 * MIN, prompts: 3, projects: vec![(1, 10 * MIN), (0, 20 * MIN)] });
        // A run over midnight is in both days.
        let after = v.of_day(day("2026-12-23"), &Zone::default());
        assert_eq!((after.runs[0].long(), after.runs.len(), after.events.len()), (HOUR, 2, 2));
        assert_eq!(by_day(&v.runs, &Zone::default()).len(), 3);
    }

    #[test]
    fn spans_that_touch_are_one_and_those_that_overlap_have_rows() {
        let span = |task: &str, start, end| Span { task: task.into(), start, end, running: false };
        let all = [span("a", 0, 5), span("a", 5, 9), span("b", 8, 12), span("a", 12, 13)];
        assert_eq!(merged(&all), [span("a", 0, 9), span("b", 8, 12), span("a", 12, 13)]);
        assert_eq!(lanes(&merged(&all)), [vec![span("a", 0, 9), span("a", 12, 13)], vec![span("b", 8, 12)]]);
    }

    #[test]
    fn a_table_of_it_can_be_opened_elsewhere() {
        let csv = seen((None, None)).csv(&Zone::default());
        let lines: Vec<_> = csv.lines().collect();
        assert_eq!(lines[0], "Date,Project,Task,Title,Prompts,Active hours,Agent hours");
        assert_eq!(lines[1], "2026-12-22,No project,A chat,A chat,1,0.33,0.00");
        assert_eq!(lines[2], "2026-12-22,Demo,DE-7,\"Say \"\"hi\"\", twice\",2,0.17,1.00");
        assert_eq!((lines.len(), cell("=1+2")), (6, "'=1+2".into()));
    }

    #[test]
    fn days_are_named() {
        let today = day("2026-12-24");
        let of = |p: Preset| p.range(today, (day("2026-12-31"), day("2026-12-02"))).said();
        assert_eq!((of(Preset::Today), of(Preset::ThisWeek)), ("24 Dec 2026".into(), "21 Dec 2026 – 27 Dec 2026".into()));
        assert_eq!((of(Preset::LastMonth), of(Preset::Last7)), ("1 Nov 2026 – 30 Nov 2026".into(), "18 Dec 2026 – 24 Dec 2026".into()));
        assert_eq!(of(Preset::Custom), "2 Dec 2026 – 31 Dec 2026");
        assert!(Preset::ALL.iter().all(|(p, id, _)| Preset::of(id) == Some(*p) && p.id() == *id));
        assert_eq!((hm(59 * MIN), hm(125 * MIN), grouped(1_234_567), grouped(999)), ("59m".into(), "2h 05m".into(), "1,234,567".into(), "999".into()));
    }

    #[test]
    fn a_chart_has_a_few_lines() {
        assert_eq!(ticks(0.0), (1.0, vec![0.0]));
        assert_eq!(ticks(90.0), (100.0, vec![0.0, 25.0, 50.0, 75.0, 100.0]));
        assert_eq!(hour_ticks(5 * HOUR), (6.0, vec![0.0, 2.0, 4.0, 6.0]));
        assert_eq!(hour_ticks(0), (1.0, vec![0.0, 0.5, 1.0]));
    }
}
