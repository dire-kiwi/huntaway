//! The Analytics page's data (settings/analytics/analytics.ts, range.ts, gather.ts's targets): each host's reports on
//! each of its profiles merged, active time worked out from prompts, and the calendar arithmetic in the browser's time
//! zone. Plain functions, tested below.
//!
//! Prompt analytics for time tracking: each prompt is credited with the time since the previous prompt (on any task),
//! up to the idle gap. A prompt after a longer break is credited a fixed lead-in. So the time spent reading an agent's
//! output and writing the next prompt counts toward the task prompted.

use chrono::{
    DateTime, Datelike, Days, Local, LocalResult, Months, NaiveDate, NaiveDateTime, TimeZone,
    Timelike,
};
use huntaway_protocol::rpc::analytics::{AnalyticsProject, AnalyticsReport, AnalyticsTask};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Categorical slots for projects, validated for CVD separation on the dark panel surface.
pub const PALETTE: [&str; 8] = [
    "#3987e5", "#d95926", "#199e70", "#c98500", "#d55181", "#008300", "#9085e9", "#e66767",
];
/// Tasks in no project and projects past the eighth: they're told apart by their labels.
pub const NEUTRAL: &str = "#6b6b7b";
/// Pseudo-project for threads outside any project: scratch and group tasks.
pub const SCRATCH: &str = "scratch";

pub const MIN: i64 = 60_000;
pub const HOUR: i64 = 60 * MIN;

/// The rules active time is worked out by, kept as `{"value": {"idleMin": …, "leadMin": …}}`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rules {
    /// A gap between prompts longer than this is a break.
    #[serde(rename = "idleMin")]
    pub idle_min: f64,
    /// What a prompt after a break is credited.
    #[serde(rename = "leadMin")]
    pub lead_min: f64,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            idle_min: 30.,
            lead_min: 5.,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AProject {
    pub id: String,
    /// The name of the profile it's in; none for SCRATCH, which is every profile's.
    pub profile: Option<String>,
    pub name: String,
    pub key: String,
    pub color: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ATask {
    pub id: String,
    pub host_id: String,
    /// The name of the profile it's in.
    pub profile: String,
    /// A real project id, or SCRATCH.
    pub project_id: String,
    pub kind: String,
    pub number: i64,
    pub title: String,
    /// As the host reports it.
    pub status: String,
    /// e.g. "IA-35", or the thread's title for one in no project.
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Prompt,
    Start,
    Merge,
}

impl EventKind {
    /// An event's kind; one this board doesn't know counts as a prompt.
    pub fn of(kind: &str) -> Self {
        match kind {
            "start" => EventKind::Start,
            "merge" => EventKind::Merge,
            _ => EventKind::Prompt,
        }
    }
    /// `EVENT_LABEL`.
    pub fn label(self) -> &'static str {
        match self {
            EventKind::Prompt => "",
            EventKind::Start => "Started the task",
            EventKind::Merge => "Moved to Ready for merge",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AEvent {
    pub at: i64,
    pub task_id: String,
    pub kind: EventKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub task_id: String,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunSpan {
    pub task_id: String,
    pub start: i64,
    pub end: i64,
    pub running: bool,
}

/// What a span of time on a task is, for the functions that cut or clip either kind.
pub trait Spanned: Clone {
    fn task_id(&self) -> &str;
    fn start(&self) -> i64;
    fn end(&self) -> i64;
    /// The same span between other times.
    fn between(&self, start: i64, end: i64) -> Self;
}

impl Spanned for Span {
    fn task_id(&self) -> &str {
        &self.task_id
    }
    fn start(&self) -> i64 {
        self.start
    }
    fn end(&self) -> i64 {
        self.end
    }
    fn between(&self, start: i64, end: i64) -> Self {
        Span {
            task_id: self.task_id.clone(),
            start,
            end,
        }
    }
}

impl Spanned for RunSpan {
    fn task_id(&self) -> &str {
        &self.task_id
    }
    fn start(&self) -> i64 {
        self.start
    }
    fn end(&self) -> i64 {
        self.end
    }
    fn between(&self, start: i64, end: i64) -> Self {
        RunSpan {
            task_id: self.task_id.clone(),
            start,
            end,
            running: self.running,
        }
    }
}

/// The tasks and projects a report names, as the page keys them (in the order they came: colours follow it).
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub tasks: IndexMap<String, ATask>,
    pub projects: IndexMap<String, AProject>,
}

impl Default for Named {
    fn default() -> Self {
        let mut projects = IndexMap::new();
        projects.insert(
            SCRATCH.to_string(),
            AProject {
                id: SCRATCH.into(),
                profile: None,
                name: "No project".into(),
                key: "No project".into(),
                color: NEUTRAL,
            },
        );
        Named {
            tasks: IndexMap::new(),
            projects,
        }
    }
}

impl Named {
    /// The project a task is in, or the pseudo-project of none (`projectOf`).
    pub fn project_of(&self, task_id: &str) -> AProject {
        let pid = self
            .tasks
            .get(task_id)
            .map_or(SCRATCH, |t| t.project_id.as_str());
        self.projects
            .get(pid)
            .or_else(|| self.projects.get(SCRATCH))
            .cloned()
            .unwrap_or_else(|| Named::default().projects[SCRATCH].clone())
    }

    pub fn color_of(&self, task_id: &str) -> &'static str {
        self.project_of(task_id).color
    }

    /// Adds the projects and tasks of a host's report on a profile.
    pub fn add(&mut self, target: &Target, projects: &[AnalyticsProject], tasks: &[AnalyticsTask]) {
        let mut slot = self.projects.len() - 1;
        for p in projects {
            // Colour follows the project, in the order projects were created, whatever is shown.
            self.projects.insert(
                p.id.clone(),
                AProject {
                    id: p.id.clone(),
                    profile: Some(target.profile.clone()),
                    name: p.name.clone(),
                    key: p.key.clone(),
                    color: PALETTE.get(slot).copied().unwrap_or(NEUTRAL),
                },
            );
            slot += 1;
        }
        for t in tasks {
            let project_id = t.project_id.clone().unwrap_or_else(|| SCRATCH.into());
            let project = self.projects.get(&project_id);
            let key = match project {
                Some(p) if t.kind != "scratch" && project_id != SCRATCH => {
                    format!("{}-{}", p.key, t.number)
                }
                _ if t.title.is_empty() => "Untitled".into(),
                _ => t.title.clone(),
            };
            self.tasks.insert(
                t.id.clone(),
                ATask {
                    id: t.id.clone(),
                    host_id: target.host.clone(),
                    profile: target.profile.clone(),
                    project_id,
                    kind: t.kind.clone(),
                    number: t.number,
                    title: t.title.clone(),
                    status: t.status.clone(),
                    key,
                },
            );
        }
    }
}

/// A profile on a connected host, which a report is asked of (gather.ts).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub host_name: String,
    pub profile_id: String,
    /// The profile's name: profiles are merged across hosts by name.
    pub profile: String,
}

/// Each connected host's profiles, or only those named `profile` (`targetsAtom`).
pub fn targets(board: &huntaway_client::board::Board, profile: Option<&str>) -> Vec<Target> {
    board
        .hosts
        .iter()
        .filter(|h| h.connected)
        .flat_map(|h| {
            board
                .profiles
                .iter()
                .filter(|p| *p.host_id == *h.id && profile.is_none_or(|n| p.name == n))
                .map(|p| Target {
                    host: h.id.clone(),
                    host_name: h.name.clone(),
                    profile_id: p.id.to_string(),
                    profile: p.name.clone(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What a target answered.
#[derive(Debug, Clone)]
pub struct Answered<R> {
    pub target: Target,
    pub report: R,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    pub from: i64,
    pub to: i64,
    /// Includes prompts from the idle gap before `from`, so the first ones in range are credited right.
    pub events: Vec<AEvent>,
    /// Agent runs (not compactions), clipped to the range.
    pub runs: Vec<RunSpan>,
    pub named: Named,
    /// Hosts that couldn't be asked, and why.
    pub errors: Vec<String>,
}

/// Where an activity report starts: the idle gap before `from`.
pub fn padded_from(from: i64, rules: &Rules) -> i64 {
    from - (rules.idle_min * MIN as f64) as i64
}

/// Every profile's activity in range, from each host's reports (asked from `padded_from`; a run still going ends `now`).
pub fn activity_of(
    from: i64,
    to: i64,
    reports: &[Answered<AnalyticsReport>],
    errors: Vec<String>,
    now: i64,
) -> Activity {
    let mut out = Activity {
        from,
        to,
        events: vec![],
        runs: vec![],
        named: Named::default(),
        errors,
    };
    for r in reports {
        out.named
            .add(&r.target, &r.report.projects, &r.report.tasks);
        for e in &r.report.events {
            out.events.push(AEvent {
                at: millis_of(&e.at).unwrap_or(0),
                task_id: e.task_id.clone(),
                kind: EventKind::of(&e.kind),
                text: e.text.clone(),
            });
        }
        for run in &r.report.runs {
            if run.kind == "compact" {
                continue;
            }
            let start = from.max(millis_of(&run.started_at).unwrap_or(0));
            let end = to.min(run.ended_at.as_deref().and_then(millis_of).unwrap_or(now));
            if end > start {
                out.runs.push(RunSpan {
                    task_id: run.task_id.clone(),
                    start,
                    end,
                    running: run.ended_at.is_none(),
                });
            }
        }
    }
    out.events.sort_by_key(|e| e.at);
    out
}

/// Active time credited to each prompt, clipped to the range.
pub fn active_spans(a: &Activity, rules: &Rules) -> Vec<Span> {
    let idle = rules.idle_min * MIN as f64;
    let lead = rules.lead_min * MIN as f64;
    let mut spans = vec![];
    let mut prev: Option<i64> = None;
    for e in &a.events {
        let gap = prev.map_or(f64::INFINITY, |p| (e.at - p) as f64);
        let credit = if gap <= idle { gap } else { lead.min(gap) };
        prev = Some(e.at);
        let start = a.from.max((e.at as f64 - credit) as i64);
        let end = a.to.min(e.at);
        if end > start {
            spans.push(Span {
                task_id: e.task_id.clone(),
                start,
                end,
            });
        }
    }
    spans
}

/// Joins back-to-back spans on the same task, for calendar blocks.
pub fn merge_spans(spans: &[Span]) -> Vec<Span> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| s.start);
    let mut out: Vec<Span> = vec![];
    for s in sorted {
        match out.last_mut() {
            Some(last) if last.task_id == s.task_id && s.start <= last.end => {
                last.end = last.end.max(s.end);
            }
            _ => out.push(s),
        }
    }
    out
}

/// Puts overlapping spans in separate lanes (DayTimeline.tsx's `lanes`).
pub fn lanes<T: Spanned>(spans: &[T]) -> Vec<Vec<T>> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| s.start());
    let mut out: Vec<Vec<T>> = vec![];
    for s in sorted {
        match out
            .iter_mut()
            .find(|l| l.last().map_or(0, |x| x.end()) <= s.start())
        {
            Some(lane) => lane.push(s),
            None => out.push(vec![s]),
        }
    }
    out
}

/// A span clipped to `[from, to)`, or none when nothing of it is left.
pub fn clip<T: Spanned>(s: &T, from: i64, to: i64) -> Option<T> {
    let start = s.start().max(from);
    let end = s.end().min(to);
    (end > start).then(|| s.between(start, end))
}

// ---- calendar arithmetic, in the browser's zone (chrono's Local: on the web, the browser's own offsets) -------------

fn zoned(t: i64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(t)
        .single()
        .unwrap_or_else(|| Local.timestamp_millis_opt(0).unwrap())
}

/// A local wall-clock time as `Date`'s local setters made it: one that doesn't exist moves on by the gap, one that
/// comes twice is the first.
fn from_local(n: NaiveDateTime) -> i64 {
    match Local.from_local_datetime(&n) {
        LocalResult::Single(t) => t.timestamp_millis(),
        LocalResult::Ambiguous(a, b) => a.timestamp_millis().min(b.timestamp_millis()),
        LocalResult::None => {
            // In a gap: read with the offset before it, which lands as far past the gap's end.
            let before = n - chrono::Duration::hours(24);
            let offset = Local
                .from_local_datetime(&before)
                .earliest()
                .map_or(0, |t| t.offset().local_minus_utc() as i64);
            n.and_utc().timestamp_millis() - offset * 1000
        }
    }
}

/// A time's local wall-clock parts: `month` 1 to 12, `week_day` 0 for Sunday.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub week_day: u32,
}

pub fn parts_of(t: i64) -> Parts {
    let d = zoned(t);
    Parts {
        year: d.year(),
        month: d.month(),
        day: d.day(),
        hour: d.hour(),
        minute: d.minute(),
        week_day: d.weekday().num_days_from_sunday(),
    }
}

fn naive(t: i64) -> NaiveDateTime {
    zoned(t).naive_local()
}

/// Local midnight of the day `t` is in.
pub fn start_of_day(t: i64) -> i64 {
    from_local(naive(t).date().and_hms_opt(0, 0, 0).unwrap())
}

/// Calendar days move by date, not 24h, so daylight saving changes don't shift them.
pub fn add_days(t: i64, n: i64) -> i64 {
    let d = naive(t);
    let moved = if n >= 0 {
        d.checked_add_days(Days::new(n as u64))
    } else {
        d.checked_sub_days(Days::new(n.unsigned_abs()))
    };
    from_local(moved.unwrap_or(d))
}

/// The first of the month `n` months from `t`'s, at `t`'s time of day.
pub fn add_months(t: i64, n: i32) -> i64 {
    let d = naive(t);
    let first = d.with_day(1).unwrap_or(d);
    let moved = if n >= 0 {
        first.checked_add_months(Months::new(n as u32))
    } else {
        first.checked_sub_months(Months::new(n.unsigned_abs()))
    };
    from_local(moved.unwrap_or(first))
}

/// Weeks start on Monday.
pub fn start_of_week(t: i64) -> i64 {
    let d = start_of_day(t);
    add_days(d, -(((parts_of(d).week_day + 6) % 7) as i64))
}

pub fn start_of_month(t: i64) -> i64 {
    let d = naive(start_of_day(t));
    from_local(d.with_day(1).unwrap_or(d))
}

/// Hour `h` of the day `t` is in, on the hour (local).
pub fn at_hour(t: i64, h: u32) -> i64 {
    let d = naive(t).date();
    let n = if h >= 24 {
        (d + chrono::Duration::days((h / 24) as i64))
            .and_hms_opt(h % 24, 0, 0)
            .unwrap()
    } else {
        d.and_hms_opt(h, 0, 0).unwrap()
    };
    from_local(n)
}

/// Local midnight of a date (`month` 1 to 12); days and months past the end roll over, as `new Date(y, m - 1, d)`.
pub fn local_day(year: i32, month: i64, day: i64) -> i64 {
    let months = year as i64 * 12 + (month - 1);
    let (y, m) = (
        months.div_euclid(12) as i32,
        months.rem_euclid(12) as u32 + 1,
    );
    let first = NaiveDate::from_ymd_opt(y, m, 1).unwrap_or_default();
    let date = first + chrono::Duration::days(day - 1);
    from_local(date.and_hms_opt(0, 0, 0).unwrap())
}

/// Local "YYYY-MM-DD".
pub fn day_key(t: i64) -> String {
    let p = parts_of(t);
    format!("{}-{:02}-{:02}", p.year, p.month, p.day)
}

/// Cuts a span at each local midnight.
pub fn split_by_day<T: Spanned>(s: &T) -> Vec<T> {
    let mut out = vec![];
    let mut start = s.start();
    while start < s.end() {
        let next = add_days(start_of_day(start), 1);
        let end = next.min(s.end());
        out.push(s.between(start, end));
        start = end;
    }
    out
}

/// Each day's start from `from` up to `to`.
pub fn days_between(from: i64, to: i64) -> Vec<i64> {
    let mut days = vec![];
    let mut d = from;
    while d < to {
        days.push(d);
        d = add_days(d, 1);
    }
    days
}

// ---- the wire's times --------------------------------------------------------------------------------------------

/// Milliseconds since the epoch of an ISO time.
pub fn millis_of(at: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// The ISO string of a time (`Date#toISOString`): `2026-11-01T09:00:00.000Z`.
pub fn iso_of(t: i64) -> String {
    chrono::Utc
        .timestamp_millis_opt(t)
        .single()
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

// ---- totals ------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TaskTotals {
    pub task_id: String,
    pub active: i64,
    pub agent: i64,
    pub prompts: usize,
    pub first: Option<i64>,
    pub last: Option<i64>,
}

/// Totals per task. `events` and `spans` should already be in range and filtered.
pub fn totals_by_task(
    events: &[AEvent],
    spans: &[Span],
    runs: &[RunSpan],
) -> IndexMap<String, TaskTotals> {
    let mut m: IndexMap<String, TaskTotals> = IndexMap::new();
    fn get<'a>(m: &'a mut IndexMap<String, TaskTotals>, id: &str) -> &'a mut TaskTotals {
        m.entry(id.to_string()).or_insert_with(|| TaskTotals {
            task_id: id.to_string(),
            active: 0,
            agent: 0,
            prompts: 0,
            first: None,
            last: None,
        })
    }
    for s in spans {
        get(&mut m, &s.task_id).active += s.end - s.start;
    }
    for r in runs {
        get(&mut m, &r.task_id).agent += r.end - r.start;
    }
    for e in events {
        let t = get(&mut m, &e.task_id);
        t.prompts += 1;
        t.first = Some(t.first.map_or(e.at, |f| f.min(e.at)));
        t.last = Some(t.last.map_or(e.at, |l| l.max(e.at)));
    }
    m
}

/// `Math.round`: halves up.
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Hours and minutes, e.g. "3h 05m", "42m", "0m".
pub fn hm(ms: i64) -> String {
    let min = js_round(ms as f64 / MIN as f64) as i64;
    if min < 60 {
        return format!("{min}m");
    }
    format!("{}h {:02}m", min / 60, min % 60)
}

/// Decimal hours for timesheets, e.g. "1.25".
pub fn hours(ms: i64) -> String {
    format!("{:.2}", ms as f64 / HOUR as f64)
}

fn csv_cell(v: &str) -> String {
    if v.contains(['"', ',', '\n']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

/// One row per day and task: what a timesheet wants.
pub fn to_csv(a: &Activity, events: &[AEvent], spans: &[Span], runs: &[RunSpan]) -> String {
    struct Row {
        day: String,
        task_id: String,
        active: i64,
        agent: i64,
        prompts: usize,
    }
    let mut rows: IndexMap<String, Row> = IndexMap::new();
    fn row<'a>(rows: &'a mut IndexMap<String, Row>, t: i64, task_id: &str) -> &'a mut Row {
        let k = format!("{} {task_id}", day_key(t));
        rows.entry(k).or_insert_with(|| Row {
            day: day_key(t),
            task_id: task_id.into(),
            active: 0,
            agent: 0,
            prompts: 0,
        })
    }
    for s in spans.iter().flat_map(split_by_day) {
        row(&mut rows, s.start, &s.task_id).active += s.end - s.start;
    }
    for s in runs.iter().flat_map(split_by_day) {
        row(&mut rows, s.start, &s.task_id).agent += s.end - s.start;
    }
    for e in events {
        row(&mut rows, e.at, &e.task_id).prompts += 1;
    }
    let mut lines = vec!["Date,Project,Task,Title,Prompts,Active hours,Agent hours".to_string()];
    let key = |id: &str| {
        a.named
            .tasks
            .get(id)
            .map_or("", |t| t.key.as_str())
            .to_string()
    };
    let mut sorted: Vec<&Row> = rows.values().collect();
    sorted.sort_by(|x, y| {
        x.day
            .cmp(&y.day)
            .then_with(|| key(&x.task_id).cmp(&key(&y.task_id)))
    });
    for r in sorted {
        let t = a.named.tasks.get(&r.task_id);
        let p = a
            .named
            .projects
            .get(t.map_or(SCRATCH, |t| t.project_id.as_str()));
        let cells = [
            r.day.clone(),
            p.map_or(String::new(), |p| p.name.clone()),
            t.map_or(String::new(), |t| t.key.clone()),
            t.map_or(String::new(), |t| t.title.clone()),
            r.prompts.to_string(),
            hours(r.active),
            hours(r.agent),
        ];
        lines.push(
            cells
                .iter()
                .map(|c| csv_cell(c))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\n") + "\n"
}

/// What a range shows once the profile and project filters are applied (useView.ts).
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub data: std::rc::Rc<Activity>,
    /// The range shown: the data's, or a day of it (DayDetail).
    pub from: i64,
    pub to: i64,
    pub spans: Vec<Span>,
    pub events: Vec<AEvent>,
    pub runs: Vec<RunSpan>,
    pub totals: IndexMap<String, TaskTotals>,
}

pub fn view_of(
    data: &std::rc::Rc<Activity>,
    rules: &Rules,
    profile: Option<&str>,
    project: &str,
) -> View {
    // Spans are worked out from every profile's prompts first: a prompt's time is from the previous one, on any task.
    let keep = |id: &str| {
        let t = data.named.tasks.get(id);
        (profile.is_none() || t.map(|t| t.profile.as_str()) == profile)
            && (project == "all" || t.map_or(SCRATCH, |t| t.project_id.as_str()) == project)
    };
    let spans: Vec<Span> = active_spans(data, rules)
        .into_iter()
        .filter(|s| keep(&s.task_id))
        .collect();
    let events: Vec<AEvent> = data
        .events
        .iter()
        .filter(|e| e.at >= data.from && e.at < data.to && keep(&e.task_id))
        .cloned()
        .collect();
    let runs: Vec<RunSpan> = data
        .runs
        .iter()
        .filter(|r| keep(&r.task_id))
        .cloned()
        .collect();
    let totals = totals_by_task(&events, &spans, &runs);
    View {
        data: data.clone(),
        from: data.from,
        to: data.to,
        spans,
        events,
        runs,
        totals,
    }
}

impl View {
    /// The view of one day of it (DayDetail's `dayView`).
    pub fn day(&self, day: i64) -> View {
        let end = add_days(day, 1);
        let spans: Vec<Span> = self
            .spans
            .iter()
            .filter_map(|s| clip(s, day, end))
            .collect();
        let runs: Vec<RunSpan> = self.runs.iter().filter_map(|s| clip(s, day, end)).collect();
        let events: Vec<AEvent> = self
            .events
            .iter()
            .filter(|e| e.at >= day && e.at < end)
            .cloned()
            .collect();
        let totals = totals_by_task(&events, &spans, &runs);
        View {
            data: self.data.clone(),
            from: day,
            to: end,
            spans,
            events,
            runs,
            totals,
        }
    }
}

// ---- range.ts ----------------------------------------------------------------------------------------------------

/// The time ranges the page offers, as kept (`ia.analytics.preset`) and their labels.
pub const PRESETS: [(&str, &str); 9] = [
    ("today", "Today"),
    ("yesterday", "Yesterday"),
    ("this_week", "This week"),
    ("last_week", "Last week"),
    ("this_month", "This month"),
    ("last_month", "Last month"),
    ("last_7", "Last 7 days"),
    ("last_30", "Last 30 days"),
    ("custom", "Custom…"),
];

pub fn is_preset(v: &str) -> bool {
    PRESETS.iter().any(|(id, _)| *id == v)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub from: i64,
    pub to: i64,
}

/// Local midnight of a "YYYY-MM-DD" day.
pub fn parse_day(s: &str) -> i64 {
    let mut it = s.split('-').map(|x| x.parse::<i64>().unwrap_or(0));
    let y = it.next().unwrap_or(1970);
    let m = it.next().filter(|m| *m != 0).unwrap_or(1);
    let d = it.next().filter(|d| *d != 0).unwrap_or(1);
    local_day(y as i32, m, d)
}

/// The custom days kept (`ia.analytics.custom`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Custom {
    pub from: String,
    pub to: String,
}

/// The range preset `p` (or the custom days, both included) covers, on the day `now` is in.
pub fn preset_range(p: &str, custom: &Custom, now: i64) -> Range {
    let today = start_of_day(now);
    let week = start_of_week(today);
    let month = start_of_month(today);
    let r = |from, to| Range { from, to };
    match p {
        "today" => r(today, add_days(today, 1)),
        "yesterday" => r(add_days(today, -1), today),
        "this_week" => r(week, add_days(week, 7)),
        "last_week" => r(add_days(week, -7), week),
        "this_month" => r(month, add_months(month, 1)),
        "last_month" => r(add_months(month, -1), month),
        "last_7" => r(add_days(today, -6), add_days(today, 1)),
        "last_30" => r(add_days(today, -29), add_days(today, 1)),
        _ => {
            let a = parse_day(&custom.from);
            let b = parse_day(&custom.to);
            r(a.min(b), add_days(a.max(b), 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::rpc::analytics::{AnalyticsEvent, AnalyticsRun};

    /// 3 pm on a local date.
    fn afternoon(y: i32, m: i64, d: i64) -> i64 {
        at_hour(local_day(y, m, d), 15)
    }
    fn day(m: i64, d: i64) -> i64 {
        local_day(2026, m, d)
    }

    #[test]
    fn takes_a_time_to_its_day_week_and_month() {
        let t = afternoon(2026, 11, 12);
        let p = parts_of(t);
        assert_eq!(
            (p.year, p.month, p.day, p.hour, p.week_day),
            (2026, 11, 12, 15, 4)
        );
        assert_eq!(start_of_day(t), local_day(2026, 11, 12));
        assert_eq!(start_of_week(t), local_day(2026, 11, 9));
        assert_eq!(
            start_of_week(afternoon(2026, 11, 15)),
            local_day(2026, 11, 9)
        );
        assert_eq!(
            start_of_week(afternoon(2026, 11, 16)),
            local_day(2026, 11, 16)
        );
        assert_eq!(start_of_month(t), local_day(2026, 11, 1));
        assert_eq!(day_key(at_hour(local_day(2026, 3, 5), 23)), "2026-03-05");
    }

    #[test]
    fn moves_by_calendar_days_and_months() {
        assert_eq!(add_days(afternoon(2026, 12, 30), 3), afternoon(2027, 1, 2));
        assert_eq!(add_days(local_day(2026, 3, 1), -1), local_day(2026, 2, 28));
        assert_eq!(add_months(afternoon(2026, 1, 31), 1), afternoon(2026, 2, 1));
        assert_eq!(
            add_months(local_day(2026, 1, 15), -2),
            local_day(2025, 11, 1)
        );
    }

    #[test]
    fn goes_from_each_day_of_a_year_to_the_next() {
        for i in 0..365 {
            let d = local_day(2026, 1, 1 + i);
            let next = local_day(2026, 1, 2 + i);
            let p = parts_of(next);
            assert_eq!(start_of_day(add_days(d, 1)), next);
            assert_eq!(start_of_day(at_hour(next, 12)), next);
            assert_eq!(
                day_key(add_days(d, 1)),
                format!("{}-{:02}-{:02}", p.year, p.month, p.day)
            );
        }
        assert_eq!(day_key(local_day(2026, 1, 366)), "2027-01-01");
    }

    #[test]
    fn reads_a_picked_day() {
        assert_eq!(parse_day("2026-11-02"), local_day(2026, 11, 2));
        assert_eq!(parse_day("2026-13-01"), local_day(2027, 1, 1));
    }

    #[test]
    fn covers_what_each_preset_says() {
        let now = afternoon(2026, 11, 12);
        let custom = Custom {
            from: "2026-11-05".into(),
            to: "2026-11-01".into(),
        };
        let got: Vec<(i64, i64)> = PRESETS
            .iter()
            .map(|(p, _)| {
                let r = preset_range(p, &custom, now);
                (r.from, r.to)
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (day(11, 12), day(11, 13)),
                (day(11, 11), day(11, 12)),
                (day(11, 9), day(11, 16)),
                (day(11, 2), day(11, 9)),
                (day(11, 1), day(12, 1)),
                (day(10, 1), day(11, 1)),
                (day(11, 6), day(11, 13)),
                (day(10, 14), day(11, 13)),
                (day(11, 1), day(11, 6)),
            ]
        );
        let jan = preset_range("last_month", &custom, afternoon(2026, 1, 20));
        assert_eq!(
            (jan.from, jan.to),
            (local_day(2025, 12, 1), local_day(2026, 1, 1))
        );
    }

    #[test]
    fn formats_hours_and_minutes() {
        assert_eq!(hm(0), "0m");
        assert_eq!(hm(29_999), "0m");
        assert_eq!(hm(30_000), "1m");
        assert_eq!(hm(42 * MIN), "42m");
        assert_eq!(hm(3 * HOUR + 5 * MIN), "3h 05m");
        assert_eq!(hours(HOUR + 15 * MIN), "1.25");
    }

    fn target() -> Target {
        Target {
            host: "h".into(),
            host_name: "Host".into(),
            profile_id: "p".into(),
            profile: "Default".into(),
        }
    }

    fn report() -> AnalyticsReport {
        let t = |id: &str, project: Option<&str>, kind: &str, n: i64, title: &str| AnalyticsTask {
            id: id.into(),
            project_id: project.map(Into::into),
            kind: kind.into(),
            number: n,
            title: title.into(),
            status: "todo".into(),
        };
        let e = |at: &str, task: &str, kind: &str| AnalyticsEvent {
            at: at.into(),
            task_id: task.into(),
            kind: kind.into(),
            text: "hi".into(),
        };
        AnalyticsReport {
            events: vec![
                e("2026-11-12T10:20:00.000Z", "a", "prompt"),
                e("2026-11-12T10:00:00.000Z", "a", "start"),
                e("2026-11-12T12:00:00.000Z", "s", "other"),
            ],
            runs: vec![
                AnalyticsRun {
                    task_id: "a".into(),
                    kind: "prompt".into(),
                    started_at: "2026-11-12T10:00:00.000Z".into(),
                    ended_at: Some("2026-11-12T10:30:00.000Z".into()),
                },
                AnalyticsRun {
                    task_id: "a".into(),
                    kind: "compact".into(),
                    started_at: "2026-11-12T10:30:00.000Z".into(),
                    ended_at: None,
                },
                AnalyticsRun {
                    task_id: "s".into(),
                    kind: "prompt".into(),
                    started_at: "2026-11-12T11:50:00.000Z".into(),
                    ended_at: None,
                },
            ],
            tasks: vec![
                t("a", Some("p1"), "task", 3, "A task"),
                t("s", None, "task", 1, ""),
            ],
            projects: vec![AnalyticsProject {
                id: "p1".into(),
                name: "Demo".into(),
                key: "DEMO".into(),
            }],
        }
    }

    #[test]
    fn merges_reports_and_credits_prompts() {
        let at = |s: &str| millis_of(s).unwrap();
        let (from, to) = (at("2026-11-12T00:00:00Z"), at("2026-11-13T00:00:00Z"));
        let now = at("2026-11-12T12:10:00Z");
        let a = activity_of(
            from,
            to,
            &[Answered {
                target: target(),
                report: report(),
            }],
            vec![],
            now,
        );
        assert_eq!(a.named.projects["p1"].color, PALETTE[0]);
        assert_eq!(a.named.tasks["a"].key, "DEMO-3");
        assert_eq!(a.named.tasks["s"].key, "Untitled");
        assert_eq!(
            a.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![EventKind::Start, EventKind::Prompt, EventKind::Prompt]
        );
        // The compaction is left out; the run still going ends now.
        assert_eq!(a.runs.len(), 2);
        assert_eq!(a.runs[1].end, now);
        assert!(a.runs[1].running);
        let spans = active_spans(&a, &Rules::default());
        // The first prompt after nothing is credited the lead-in; the next its gap; one after a break the lead-in.
        assert_eq!(
            spans
                .iter()
                .map(|s| (s.end - s.start) / MIN)
                .collect::<Vec<_>>(),
            vec![5, 20, 5]
        );
        let totals = totals_by_task(&a.events, &spans, &a.runs);
        assert_eq!(totals["a"].active, 25 * MIN);
        assert_eq!(totals["a"].agent, 30 * MIN);
        assert_eq!(totals["a"].prompts, 2);
        let csv = to_csv(&a, &a.events, &spans, &a.runs);
        assert!(csv.starts_with("Date,Project,Task,Title,Prompts,Active hours,Agent hours\n"));
    }

    #[test]
    fn joins_spans_and_puts_overlaps_in_lanes() {
        let s = |t: &str, a: i64, b: i64| Span {
            task_id: t.into(),
            start: a,
            end: b,
        };
        assert_eq!(
            merge_spans(&[s("a", 5, 8), s("a", 0, 5), s("b", 8, 9)]),
            vec![s("a", 0, 8), s("b", 8, 9)]
        );
        let l = lanes(&[s("a", 0, 5), s("b", 2, 6), s("c", 5, 7)]);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], vec![s("a", 0, 5), s("c", 5, 7)]);
    }

    #[test]
    fn writes_iso_times() {
        let t = millis_of("2026-11-01T09:00:00Z").unwrap();
        assert_eq!(iso_of(t), "2026-11-01T09:00:00.000Z");
    }
}
