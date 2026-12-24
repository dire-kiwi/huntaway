//! The page of what was done on the board, and what it took (apps/web/src/components/settings/Analytics.tsx).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use huntaway_client::logic::analytics::{
    DayOf, Preset, Range, Report, Rules, SCRATCH, Target, View, context, disk as sizes, hm, padded, targets, tokens as used, view as seen,
};
use huntaway_client::logic::board::{iso, profile_names};
use huntaway_client::logic::time::Day;
use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, Tx, col, row, spacer, text};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::page::Page;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{attach, form, icons, settings};

mod calendar;
mod context_page;
pub mod disk;
mod parts;
mod report;
mod tokens;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Report,
    Calendar,
    Context,
    Tokens,
    Disk,
}

const TABS: [(&str, &str, Tab); 5] = [
    ("report", "Report", Tab::Report),
    ("calendar", "Calendar", Tab::Calendar),
    ("context", "Context", Tab::Context),
    ("tokens", "Tokens", Tab::Tokens),
    ("disk", "Disk", Tab::Disk),
];

/// How it was last looked at.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub tab: Tab,
    pub preset: Preset,
    /// The days of [`Preset::Custom`], as `2026-12-24`.
    pub custom: Option<(String, String)>,
    pub rules: Rules,
    /// The calendar shows a week rather than a month.
    pub week: bool,
}

/// What was made of the last answers, until there are others: they are long.
struct Memo<T, K, V>(RefCell<Option<Made<T, K, V>>>);

/// The answers, what else it is of, and what was made of them.
type Made<T, K, V> = (Vec<Rc<T>>, K, Rc<V>);

impl<T, K, V> Default for Memo<T, K, V> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T, K: PartialEq, V> Memo<T, K, V> {
    /// `None` while the answers aren't all there: then what was there stays.
    fn of(&self, reports: Option<Vec<Rc<T>>>, key: K, make: impl FnOnce(&[Rc<T>]) -> V) -> Option<Rc<V>> {
        let mut had = self.0.borrow_mut();
        let Some(reports) = reports else { return had.as_ref().map(|(.., v)| v.clone()) };
        let same = had.as_ref().filter(|(of, k, _)| *k == key && of.len() == reports.len() && of.iter().zip(&reports).all(|(a, b)| Rc::ptr_eq(a, b)));
        if let Some((.., v)) = same {
            return Some(v.clone());
        }
        let made = Rc::new(make(&reports));
        *had = Some((reports, key, made.clone()));
        Some(made)
    }
}

/// What the reports of prompts and runs come to.
struct Activity {
    view: View,
    days: HashMap<Day, DayOf>,
}

type Only = (Range, Vec<Target>, Option<String>);

#[derive(Default)]
pub struct Ui {
    /// The project that is looked at, by its id.
    project: Option<String>,
    /// The day the calendar is at; today until it is moved.
    anchor: Option<Day>,
    /// The day that is shown whole: today until another is picked, or none.
    pub(self) chosen: Option<Option<Day>>,
    /// The projects that are folded, or unfolded.
    pub(self) folded: HashSet<String>,
    /// The lists that are shown whole.
    pub(self) all: HashSet<&'static str>,
    /// The prompts aren't as they are at first: shown, or not.
    pub log: bool,
    pub(self) source: Option<context::Source>,
    pub(self) metric: used::Metric,
    pub(self) reclaimed: Option<disk::Reclaimed>,
    custom: Option<[TextEdit; 2]>,
    activity: Memo<Report, (Only, Rules, Option<String>), Activity>,
    context: Memo<context::Report, Only, context::Context>,
    tokens: Memo<used::Report, Only, used::Tokens>,
    disk: Memo<sizes::Report, Vec<Target>, sizes::Disk>,
    /// The week that was scrolled to where it begins.
    revealed: Option<Day>,
}

/// What the hosts answered.
struct Asked<T> {
    of: Vec<Target>,
    /// None until each has.
    reports: Option<Vec<Rc<T>>>,
    errors: Vec<String>,
    waits: bool,
}

fn gather<T: DeserializeOwned + 'static>(s: &State, method: &'static str, all: Vec<Target>, payload: impl Fn(&Target) -> Value) -> Asked<T> {
    let (mut of, mut reports, mut errors, mut waits) = (Vec::new(), Vec::new(), Vec::new(), false);
    for t in all {
        match s.read_as::<T>(&t.host, method, payload(&t), None) {
            Got::Asking => waits = true,
            Got::Refused(why) => errors.push(format!("{}: {why}", t.host_name)),
            Got::Is(it) => {
                of.push(t);
                reports.push(it);
            }
        }
    }
    Asked { of, reports: (!waits).then_some(reports), errors, waits: waits || s.reads.renews(method) }
}

/// The days that the page is about.
fn range(s: &State) -> Range {
    let (p, today) = (&s.prefs.analytics, s.zone.day_at(s.now));
    if p.tab != Tab::Calendar {
        let custom = p.custom.as_ref().and_then(|(from, to)| Day::parse(from).zip(Day::parse(to)));
        return p.preset.range(today, custom.unwrap_or((today.plus(-6), today)));
    }
    let at = s.analytics.anchor.unwrap_or(today);
    if p.week { Range { from: at.monday(), to: at.monday().plus(7) } } else { calendar::month(at) }
}

fn pairs<'a, T>(of: &'a [Target], reports: &'a [Rc<T>]) -> Vec<(&'a Target, &'a T)> {
    of.iter().zip(reports.iter().map(Rc::as_ref)).collect()
}

fn activity(s: &State, range: Range, profile: Option<&str>) -> (Option<Rc<Activity>>, Vec<String>, bool) {
    let rules = s.prefs.analytics.rules;
    // Every profile's prompts say how long one was taken for.
    let got = gather::<Report>(s, METHODS[0], targets(&s.board, None), |t| within(s, range, t, true));
    let project = s.analytics.project.clone();
    let key = ((range, got.of.clone(), project.clone()), rules, profile.map(str::to_owned));
    let made = s.analytics.activity.of(got.reports, key, |reports| {
        let view = seen(&pairs(&got.of, reports), range, rules, (profile, project.as_deref()), &s.zone, s.now);
        let days = view.days(&s.zone);
        Activity { view, days }
    });
    (made, got.errors, got.waits)
}

fn of_range<T: DeserializeOwned + 'static, V>(
    s: &State,
    memo: &Memo<T, Only, V>,
    method: &'static str,
    range: Range,
    profile: Option<&str>,
    make: impl Fn(&[(&Target, &T)], Option<&str>) -> V,
) -> (Option<Rc<V>>, Vec<String>, bool) {
    let got = gather::<T>(s, method, targets(&s.board, profile), |t| within(s, range, t, false));
    let project = s.analytics.project.clone();
    let made = memo.of(got.reports, (range, got.of.clone(), project.clone()), |reports| make(&pairs(&got.of, reports), project.as_deref()));
    (made, got.errors, got.waits)
}

fn on_disk(s: &State, profile: Option<&str>) -> (Option<Rc<sizes::Disk>>, Vec<String>, bool) {
    let got = gather::<sizes::Report>(s, disk::METHOD, targets(&s.board, profile), |t| json!({ "profile_id": t.profile_id }));
    let made = s.analytics.disk.of(got.reports, got.of.clone(), |reports| sizes::disk(&pairs(&got.of, reports), profile.is_none()));
    (made, got.errors, got.waits)
}

/// What the tab that is shown asks, for the scenes: of which host and profile, the call and what it is given.
pub fn asked(s: &State) -> Vec<(String, String, &'static str, Value)> {
    let (tab, range) = (s.prefs.analytics.tab, range(s));
    let method = METHODS[match tab {
        Tab::Report | Tab::Calendar => 0,
        Tab::Context => 1,
        Tab::Tokens => 2,
        Tab::Disk => 3,
    }];
    let payload = |t: &Target| if tab == Tab::Disk { json!({ "profile_id": t.profile_id }) } else { within(s, range, t, method == METHODS[0]) };
    targets(&s.board, None).into_iter().map(|t| (t.host.clone(), t.profile_id.clone(), method, payload(&t))).collect()
}

/// A profile, and the time it is asked about.
fn within(s: &State, range: Range, of: &Target, padding: bool) -> Value {
    let from = s.zone.starts(range.from);
    let from = if padding { padded(from, s.prefs.analytics.rules) } else { from };
    json!({ "profile_id": of.profile_id, "from": iso(from), "to": iso(s.zone.starts(range.to)) })
}

const METHODS: [&str; 4] = ["analytics.report", "analytics.contextStats", "analytics.tokenStats", disk::METHOD];

/// Goes to the page, of the profile called `profile` or of all.
pub fn visit(s: &mut State, profile: Option<String>) {
    if !matches!(&s.page, Page::Analytics(had) if *had == profile) {
        s.analytics.project = None;
    }
    s.visit(Page::Analytics(profile));
}

/// The line of the sidebar.
pub fn entry(s: &State) -> El {
    let on = matches!(s.page, Page::Analytics(_));
    let mark = ui::icon(&icons::CHART_COLUMN, 15.0, if on { theme::fg() } else { theme::muted() });
    crate::sidebar::item("analytics".into(), "Analytics", on, mark, None).on_press(|s: &mut State| visit(s, None))
}

/// Shows a week from where something happens in it, once it is there.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !matches!(s.page, Page::Analytics(_)) || s.prefs.analytics.tab != Tab::Calendar || !s.prefs.analytics.week {
        s.analytics.revealed = None;
        return false;
    }
    let range = range(s);
    if s.analytics.revealed == Some(range.from) {
        return false;
    }
    let had = s.analytics.activity.0.borrow().as_ref().filter(|(.., v)| v.view.range == range).map(|(.., v)| v.clone());
    let Some(v) = had else { return false };
    calendar::reveal(s, &v.view, tx);
    s.analytics.revealed = Some(range.from);
    true
}

/// One of a few, side by side.
fn tabs(key: &str, label: &str, all: &[(String, String)], now: &str, then: impl Fn(&mut State, &str) + Clone + 'static) -> El {
    let one = |(id, said): &(String, String)| {
        let (on, id, then) = (id == now, id.clone(), then.clone());
        ui::tap(format!("{key}/{id}"), said.clone())
            .role("tab")
            .a11y_selected(on)
            .h(24.0)
            .px(10.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text(said.clone()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() }))
            .on_press(move |s: &mut State| then(s, &id))
    };
    let all = all.iter().map(one);
    row().key(key.to_owned()).role("tablist").label(label).padding(2.0).gap(2.0).radius(8.0).border(1.0, theme::line()).fill(theme::panel()).children(all)
}

fn select(key: &str, label: &str, width: f32, lines: Vec<(String, String)>, now: &str, then: impl Fn(&mut State, &str) + 'static) -> El {
    form::select(key, label, lines, now, then).w(width).h(28.0).radius(6.0)
}

fn minutes(all: &[i64]) -> Vec<(String, String)> {
    all.iter().map(|m| (m.to_string(), hm(m * 60_000))).collect()
}

/// The two days of [`Preset::Custom`].
fn days(s: &State) -> El {
    let r = range(s);
    let shown = [r.from, r.to.plus(-1)].map(|d| TextEdit::new(d.to_string()));
    let edits = s.analytics.custom.as_ref().unwrap_or(&shown);
    let field = |i: usize, label: &str| {
        let made = shown.clone();
        let bad = Day::parse(&edits[i].text).is_none();
        form::input(format!("analytics/day/{i}"), label, "2026-12-24", &edits[i])
            .w(104.0)
            .h(28.0)
            .border(1.0, if bad { theme::red() } else { theme::line() })
            .on_edit(rune::edit_access(move |s: &mut State| &mut s.analytics.custom.get_or_insert_with(|| made.clone())[i]))
            .on_input_change(|s: &mut State, _: &mut Tx| {
                let Some([from, to]) = &s.analytics.custom else { return };
                if let (Some(from), Some(to)) = (Day::parse(&from.text), Day::parse(&to.text)) {
                    s.prefer(|p| p.analytics.custom = Some((from.to_string(), to.to_string())));
                }
            })
    };
    row().key("days").gap(6.0).items_center().child(field(0, "From")).child(faint("to")).child(field(1, "To"))
}

fn faint(said: impl Into<String>) -> El {
    text(said.into()).font(type_::SMALL).color(theme::faint())
}

fn step(s: &mut State, n: i64) {
    let at = s.analytics.anchor.unwrap_or_else(|| s.zone.day_at(s.now));
    s.analytics.anchor = Some(if s.prefs.analytics.week { at.plus(7 * n) } else { at.plus_months(n) });
    s.analytics.chosen = Some(None);
}

fn when(s: &State) -> Vec<El> {
    let (p, r) = (&s.prefs.analytics, range(s));
    if p.tab != Tab::Calendar {
        let lines = Preset::ALL.map(|(_, id, said)| (id.to_owned(), said.to_owned())).into();
        let pick = select("analytics/preset", "Time range", 140.0, lines, p.preset.id(), |s, id| {
            let of = Preset::of(id).unwrap_or_default();
            s.analytics.custom = None;
            s.prefer(|p| p.analytics.preset = of);
        });
        return vec![pick, if p.preset == Preset::Custom { days(s) } else { faint(r.said()).key("range") }];
    }
    let at = s.analytics.anchor.unwrap_or_else(|| s.zone.day_at(s.now));
    let modes = [("month".to_owned(), "Month".to_owned()), ("week".to_owned(), "Week".to_owned())];
    let mode = tabs("analytics/mode", "Calendar of a", &modes, if p.week { "week" } else { "month" }, |s, id| {
        let week = id == "week";
        // It stays at the day that is looked at.
        if let Some(Some(day)) = s.analytics.chosen {
            s.analytics.anchor = Some(day);
        }
        s.prefer(|p| p.analytics.week = week);
    });
    let said = if p.week { r.said() } else { at.say("%B %Y") };
    vec![
        mode,
        ui::icon_button("analytics/before", "Previous", &icons::CHEVRON_LEFT, 28.0).on_press(|s: &mut State| step(s, -1)),
        ui::button("analytics/today", "Today", Kind::Ghost, Look::default()).on_press(|s: &mut State| (s.analytics.anchor, s.analytics.chosen) = (None, None)),
        ui::icon_button("analytics/after", "Next", &icons::CHEVRON_RIGHT, 28.0).on_press(|s: &mut State| step(s, 1)),
        text(said).key("range").font(TextStyle::new(13.0, 500.0)).color(theme::fg()),
    ]
}

fn rules(s: &State) -> [El; 2] {
    let r = s.prefs.analytics.rules;
    let of = |label: &'static str, help: &'static str, pick: El| row().gap(6.0).items_center().child(faint(label).help(help)).child(pick);
    let number = |id: &str| id.parse::<i64>().unwrap_or_default();
    let idle = select("analytics/idle", "Break after", 92.0, minutes(&[10, 15, 30, 45, 60, 90, 120]), &r.idle.to_string(), move |s, id| {
        s.prefer(|p| p.analytics.rules.idle = number(id));
    });
    let lead = select("analytics/lead", "First prompt", 76.0, minutes(&[0, 2, 5, 10, 15]), &r.lead.to_string(), move |s, id| {
        s.prefer(|p| p.analytics.rules.lead = number(id));
    });
    [of("Break after", "A longer gap between prompts counts as a break", idle), of("First prompt", "Time credited to the first prompt after a break", lead)]
}

const TOKENS: &str = "Tokens are counted from each agent run's output once it ends, for the model that used them (subagents' included), and go to the day the run started. A review or summary thread's tokens count towards the task it's for. Tokens are uncached input, cache reads and writes, and output. Cost is what Claude Code reports; Codex and ACP agents don't say. Runs from before this version are counted from the output the board still keeps (two weeks of it); older runs show only what they cost, marked *. Reviews count each reviewer's verdict in a round once. A task's first round and its rounds of fixes are all of its rounds, those outside the range too, for the tasks reviewed in it; a round found issues if any of its reviewers did. Minor issues are listed by reviews from this version on; earlier ones count as noting minor issues when their summary mentions some. Follow-ups are tasks the reviewed task's agent created after such a review. The cache hit rate is the share of the input fed to models (uncached input, cache reads and writes) that was read from the prompt cache; a thread under 85% on 1M or more is flagged, as its cache was written or missed more than read. Which cache writes went to (1 hour or 5 minutes) is kept from this version on, for Claude: older runs' are unknown, and Codex and ACP agents don't say. What the cache saved isn't shown, as the board doesn't keep models' prices (Claude Code reports only the cost).";
const CONTEXT: &str = "A turn's context is what its agent's session held when the turn ended, which the next prompt starts from: the system prompt, tools and the conversation so far. Compactions are Idle (the board's, after a session sat idle for a while), /compact (sent by someone) and the agent's own (as its context filled up). Turn sizes are recorded from this version on; compactions go back further, from what threads show.";

fn activity_note(s: &State, whole: bool) -> String {
    let r = s.prefs.analytics.rules;
    format!(
        "Active time credits each prompt with the time since your previous prompt on any task{}, so reading an agent's output and writing the next prompt counts toward the task you prompted. Gaps over {} are breaks; the first prompt after one counts {}. Prompts are the messages you send, plus starting a task and moving it to Ready for merge. Agent time is how long agents ran, including reviews.",
        if whole { "" } else { ", in any profile" },
        hm(r.idle * 60_000),
        hm(r.lead * 60_000)
    )
}

pub fn view(s: &State, profile: Option<&str>, width: f32) -> El {
    let names = profile_names(&s.board.profiles);
    let profile = profile.filter(|name| names.contains(name));
    let (p, range) = (&s.prefs.analytics, range(s));
    let inner = (width - 48.0).clamp(320.0, 1152.0);
    let (mut body, mut notes, mut projects, mut csv, mut spare) = (Vec::new(), Vec::new(), Vec::new(), None, Vec::new());
    let list = |names: &huntaway_client::logic::analytics::Names| names.choices(profile).map(|p| (p.id.clone(), p.name.clone())).collect::<Vec<_>>();
    let (errors, waits) = match p.tab {
        Tab::Report | Tab::Calendar => {
            let (got, errors, waits) = activity(s, range, profile);
            notes.push(activity_note(s, profile.is_none()));
            if let Some(a) = got {
                projects = list(&a.view.names);
                if p.tab == Tab::Report {
                    body = report::view(s, &a.view, &a.days, inner);
                } else {
                    let today = s.zone.day_at(s.now);
                    let chosen = s.analytics.chosen.unwrap_or(Some(today)).filter(|d| range.has(*d));
                    let at = s.analytics.anchor.unwrap_or(today);
                    body.push(if p.week {
                        calendar::week_grid(s, &a.view, &a.days, chosen, inner)
                    } else {
                        calendar::month_grid(s, &a.view, &a.days, at, chosen, inner)
                    });
                    body.extend(chosen.map(|day| calendar::day(s, &a.view, day, inner)));
                }
                csv = Some(a);
            }
            (errors, waits)
        }
        Tab::Context => {
            let (got, errors, waits) = of_range(s, &s.analytics.context, METHODS[1], range, profile, context::context);
            notes.push(CONTEXT.into());
            if let Some(c) = got {
                projects = list(&c.names);
                body = context_page::view(s, &c, inner);
            }
            (errors, waits)
        }
        Tab::Tokens => {
            let (got, errors, waits) = of_range(s, &s.analytics.tokens, METHODS[2], range, profile, used::read);
            notes.push(TOKENS.into());
            if let Some(t) = got {
                projects = list(&t.names);
                body = tokens::view(s, &t, range, inner);
            }
            (errors, waits)
        }
        Tab::Disk => {
            let (got, errors, waits) = on_disk(s, profile);
            notes = disk::notes(got.as_deref(), profile.is_none());
            body = disk::view(s, got.as_deref(), inner);
            spare = got.iter().flat_map(|d| d.projects.iter().filter(|p| p.has_done()).cloned()).collect();
            (errors, waits)
        }
    };
    let again = ui::icon_button("analytics/again", if p.tab == Tab::Disk { "Measure again" } else { "Refresh" }, &icons::REFRESH_CW, 28.0)
        .disabled(waits)
        .on_press(|s: &mut State| s.reread(&METHODS));
    let mut bar = row().key("bar").w_full().flex_wrap().items_center().gap(8.0).px(20.0).py(8.0);
    if p.tab == Tab::Disk {
        let took = s.analytics.disk.0.borrow().as_ref().map(|(.., d)| d.took_ms).filter(|_| !waits);
        let said = match took.zip(s.reads.asked(disk::METHOD)) {
            None => "Measuring…".to_owned(),
            Some((ms, at)) => {
                let took = if ms < 1000.0 { format!("{ms:.0} ms") } else { format!("{:.1}s", ms / 1000.0) };
                format!("Measured at {}, in {took}", s.zone.say_ms(at, "%H:%M"))
            }
        };
        let busy = s.analytics.reclaimed.as_ref().is_some_and(|r| r.left > 0);
        let look = Look { icon: Some(&icons::TRASH_2), busy, disabled: waits || spare.is_empty() };
        let go = ui::button("analytics/reclaim", "Reclaim space", Kind::Secondary, look).on_press(move |s: &mut State| disk::ask(s, spare.clone()));
        bar = bar.child(faint(said).key("measured").role("status")).child(spacer()).child(go).child(again);
    } else {
        let mut lines = vec![(String::new(), "All projects".to_owned())];
        lines.extend(projects);
        lines.push((SCRATCH.into(), "In no project".into()));
        let now = s.analytics.project.clone().unwrap_or_default();
        let of = select("analytics/project", "Project", 160.0, lines, &now, |s, id| s.analytics.project = (!id.is_empty()).then(|| id.to_owned()));
        bar = bar.children(when(s)).child(of).child(spacer());
        if matches!(p.tab, Tab::Report | Tab::Calendar) {
            bar = bar.children(rules(s));
        }
        bar = bar.child(again);
        if p.tab == Tab::Report {
            let look = Look { icon: Some(&icons::DOWNLOAD), disabled: csv.is_none(), ..Look::default() };
            let save = ui::button("analytics/csv", "CSV", Kind::Secondary, look).help("Prompts, active and agent hours per day and task");
            bar = bar.child(save.on_press(move |s: &mut State, tx: &mut Tx| {
                let Some(a) = &csv else { return };
                let name = format!("prompt-activity-{}-to-{}.csv", a.view.range.from, a.view.range.to.plus(-1));
                attach::save(&name, a.view.csv(&s.zone).into_bytes().into(), tx);
            }));
        }
    }
    let all = TABS.map(|(id, said, _)| (id.to_owned(), said.to_owned()));
    let now = TABS.iter().find(|(.., of)| *of == p.tab).map_or("", |(id, ..)| id);
    let kinds = tabs("analytics/tab", "Reports", &all, now, |s, id| {
        let of = TABS.iter().find(|(of, ..)| *of == id).map(|(.., tab)| *tab).unwrap_or_default();
        s.prefer(|p| p.analytics.tab = of);
    });
    let head = text("Analytics").role("heading").font(type_::TITLE).color(theme::fg());
    let going = waits.then(|| faint("Loading…").key("loading").role("status"));
    let header = row().key("header").w_full().h(48.0).px(20.0).gap(12.0).items_center().child(head).child(kinds).children(going);
    let whose = (names.len() > 1).then(|| {
        let mut all = vec![(String::new(), "All".to_owned())];
        all.extend(names.iter().map(|name| ((*name).to_owned(), (*name).to_owned())));
        let pick = tabs("analytics/profile", "Profile", &all, profile.unwrap_or(""), |s, name| visit(s, (!name.is_empty()).then(|| name.to_owned())));
        col().w_full().child(row().w_full().px(20.0).py(8.0).child(row().shrink().scroll_x().child(pick))).child(ui::line())
    });
    if body.is_empty() && waits {
        body.push(col().key("asking").w_full().center().py(64.0).child(ui::spinner(20.0, theme::faint())));
    }
    let notes = notes.into_iter().map(|said| text(said).font(TextStyle::new(11.5, 400.0).lh(18.0)).color(theme::faint()).w_full().wrap());
    let inside = col()
        .key("inside")
        .w(inner)
        .py(24.0)
        .gap(24.0)
        .children(errors.into_iter().map(settings::warning))
        .children(body)
        .child(col().key("notes").w_full().gap(2.0).children(notes));
    col()
        .w(width)
        .h_full()
        .fill(theme::bg())
        .child(header)
        .child(ui::line())
        .children(whose)
        .child(bar)
        .child(ui::line())
        .child(ui::scroller("analytics/scroll").w_full().grow(1.0).items_center().child(inside))
}
