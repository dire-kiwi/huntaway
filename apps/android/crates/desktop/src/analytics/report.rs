//! Prompts and the time they took, by day, project and task (apps/web/src/components/settings/analytics/Report.tsx).

use std::collections::HashMap;

use huntaway_client::logic::analytics::{DayOf, Event, HOUR, Kind, Names, Span, View, hm, hour_ticks, lanes, merged, plural, sum};
use huntaway_client::logic::time::Day;
use rune::tok::TextStyle;
use rune::{Color, El, col, el, row, text};

use super::parts::{Bar, Bars, Table, boxed, cell, dim, empty, fold, legend, more, opens, pale, right, section, swatch, tile, tiles, title, wide};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui;

/// Opens the task `id` where the board has it.
pub fn open(names: &Names, id: &str) -> Option<impl Fn(&mut State) + use<>> {
    let t = names.tasks.get(id)?;
    let who = TaskRef { host: t.host.clone(), id: t.id.clone() };
    Some(move |s: &mut State| s.open_task(who.clone()))
}

pub fn view(s: &State, v: &View, days: &HashMap<Day, DayOf>, width: f32) -> Vec<El> {
    let count = v.range.days().count();
    let typed = v.events.iter().filter(|e| e.kind == Kind::Prompt).count();
    let on = days.values().filter(|d| d.total > 0).count();
    let mut active = tile("Active time", hm(sum(&v.spans)), if on > 0 { format!("over {}", plural(on, "day")) } else { "no activity".into() });
    active.hero = true;
    let all = vec![
        active,
        tile("Prompts", v.events.len().to_string(), format!("{typed} typed")),
        tile("Tasks", v.tasks().to_string(), "prompted or worked on"),
        tile("Agent time", hm(sum(&v.runs)), plural(v.runs.len(), "run")),
    ];
    let (said, drawn) = if count <= 1 { ("Timeline", timeline(s, v, v.range.from, width)) } else { ("Active time per day", daily(s, v, days, width)) };
    vec![tiles(all, width), section("daily", title(said), [drawn]), tasks(s, v, width), log(s, v, "Prompt log", false)]
}

fn daily(s: &State, v: &View, days: &HashMap<Day, DayOf>, width: f32) -> El {
    let most = days.iter().filter(|(d, _)| v.range.has(**d)).map(|(_, d)| d.total).max().unwrap_or(0);
    let (top, lines) = hour_ticks(most);
    let mut seen = vec![false; v.names.projects.len()];
    let bars = v.range.days().map(|day| {
        let mut of = days.get(&day).map(|d| d.projects.clone()).unwrap_or_default();
        of.sort_unstable();
        let mut tip = vec![day.say("%a %-d %b")];
        for (p, ms) in &of {
            seen[*p] = true;
            tip.push(format!("{}  {}", v.names.projects[*p].name, hm(*ms)));
        }
        match of.len() {
            0 => tip.push("No activity".into()),
            1 => {}
            _ => tip.push(format!("In all  {}", hm(of.iter().map(|(_, ms)| ms).sum()))),
        }
        let parts = of.iter().map(|(p, ms)| (Color::srgb(v.names.projects[*p].color), *ms as f64 / (top * HOUR as f64))).collect();
        Bar { day, parts, tip: tip.join("\n") }
    });
    let bars = bars.collect();
    let shown = v.names.projects.iter().zip(seen).filter(|(_, seen)| *seen).map(|(p, _)| (Color::srgb(p.color), p.name.clone(), "")).collect::<Vec<_>>();
    let ticks = lines.into_iter().map(|h| (h / top, format!("{h}h"))).collect();
    let foot = (!shown.is_empty()).then(|| legend(shown, ""));
    Bars { key: "active", title: "", height: 208.0, ticks, bars, today: Some(s.zone.day_at(s.now)), foot }.view(width)
}

/// `HE-12 Its title · Prompting · 10:00–10:20 · 20m`
pub fn span_tip(s: &State, v: &View, it: &Span, doing: &str) -> String {
    let clock = |ms| s.zone.say_ms(ms, "%H:%M");
    let who = v.names.tasks.get(&it.task).map_or("Deleted".into(), |t| if t.kind == "scratch" { t.key.clone() } else { format!("{} {}", t.key, t.title) });
    format!("{who}\n{doing} · {}–{} · {}", clock(it.start), clock(it.end), hm(it.long()))
}

pub fn ran(it: &Span) -> &'static str {
    if it.running { "Agent running" } else { "Agent ran" }
}

pub fn color_of(v: &View, task: &str) -> Color {
    Color::srgb(v.names.project(task).color)
}

/// The projects that `spans` are of.
pub fn shown<'a>(v: &'a View, spans: impl Iterator<Item = &'a Span>) -> Vec<(Color, String, &'static str)> {
    let mut of: Vec<usize> = spans.map(|s| v.names.project_at(&s.task)).collect();
    of.sort_unstable();
    of.dedup();
    of.into_iter().map(|p| (Color::srgb(v.names.projects[p].color), v.names.projects[p].name.clone(), "")).collect()
}

/// How a day went: when they prompted, and what agents ran.
pub fn timeline(s: &State, v: &View, day: Day, width: f32) -> El {
    let (mine, runs) = (merged(&v.spans), lanes(&v.runs));
    let starts = s.zone.starts(day);
    let times = || mine.iter().chain(&v.runs);
    let (Some(first), Some(last)) = (times().map(|s| s.start).min(), times().map(|s| s.end).max()) else { return empty("No activity on this day") };
    let hour = |ms: i64| (ms - starts) as f32 / HOUR as f32;
    let (from, to) = ((hour(first).floor() - 1.0).max(0.0), (hour(last).ceil() + 1.0).min(24.0));
    let span = (to - from).max(6.0);
    let from = from.min(24.0 - span).max(0.0);
    let room = width - 32.0 - 64.0;
    let x = move |ms: i64| (hour(ms) - from) * room / span;
    let every = if span > 12.0 { 2 } else { 1 };
    let hours: Vec<i8> = (from as i8..=(from + span) as i8).step_by(every).collect();
    let at = move |h: i8| (f32::from(h) - from) * room / span;
    let names = hours.iter().map(|h| {
        let said = text(s.zone.say_ms(s.zone.hour(day, *h), "%H:%M")).font(TextStyle::new(10.5, 400.0)).color(theme::faint());
        row().key(format!("hour/{h}")).absolute(at(*h) - 20.0, 0.0).w(40.0).center().child(said)
    });
    let rules =
        |high: f32| hours.iter().map(move |h| el().key(format!("rule/{h}")).absolute(at(*h), -4.0).size(1.0, high + 8.0).fill(theme::fg().alpha(0.05)).inert());
    let block = |i: usize, it: &Span, y: f32, high: f32, alpha: f32, doing: &str| {
        let tip = span_tip(s, v, it, doing);
        el().key(format!("span/{i}"))
            .role("img")
            .label(tip.clone())
            .help(tip)
            .absolute(x(it.start), y)
            .size((x(it.end) - x(it.start) - 1.0).max(2.0), high)
            .radius(4.0)
            .fill(color_of(v, &it.task).alpha(alpha))
    };
    let ticks = v.events.iter().enumerate().map(|(i, e)| {
        let who = v.names.tasks.get(&e.task).map_or("", |t| t.short());
        let tip = format!("{} · {who}\n{}", s.zone.say_ms(e.at, "%H:%M"), clipped(e.said()));
        el().key(format!("event/{i}")).absolute(x(e.at) - 1.0, 20.0).size(2.0, 8.0).radius(1.0).fill(theme::fg().alpha(0.7)).help(tip)
    });
    let you = el().key("you").w(room).h(28.0).children(rules(28.0));
    let you = you.children(mine.iter().enumerate().map(|(i, it)| block(i, it, 0.0, 20.0, 1.0, "Prompting"))).children(ticks);
    let rows = runs.len().clamp(1, 6);
    let high = rows as f32 * 14.0;
    let agents = el().key("agents").w(room).h(high).children(rules(high));
    let blocks = runs.iter().take(6).enumerate().flat_map(|(n, lane)| lane.iter().map(move |it| (n, it)));
    let agents = agents.children(blocks.enumerate().map(|(i, (n, it))| block(i, it, n as f32 * 14.0, 12.0, 0.6, ran(it))));
    let named = |said: &'static str, it: El| {
        let name = text(said).font(TextStyle::new(11.5, 400.0)).color(theme::muted());
        row().w_full().items_start().child(row().w(64.0).pt(2.0).child(name)).child(it)
    };
    let head = row().w_full().child(el().w(64.0)).child(el().key("hours").w(room).h(16.0).children(names));
    let foot = legend(shown(v, times()), "Ticks mark prompts");
    boxed([head, named("You", you), named("Agents", agents), foot]).key("timeline").padding(16.0).gap(8.0)
}

fn clipped(said: &str) -> String {
    if said.chars().count() > 280 { format!("{}…", said.chars().take(280).collect::<String>()) } else { said.to_owned() }
}

/// By project and task, each project's folding under it.
pub fn tasks(s: &State, v: &View, width: f32) -> El {
    let head = title("By project and task");
    let groups = v.groups();
    if groups.is_empty() {
        return section("tasks", head, [empty("No prompts or agent runs in this range")]);
    }
    let dated = width > 900.0;
    let mut columns = vec![wide("Task"), right("Prompts", 80.0), right("Active", 96.0), right("Agent", 96.0)];
    if dated {
        columns.extend([super::parts::left("First prompt", 132.0), super::parts::left("Last prompt", 132.0)]);
    }
    let mut table = Table::new("table", columns);
    let when = |ms: Option<i64>| pale(ms.map_or_else(String::new, |ms| s.zone.say_ms(ms, "%-d %b, %H:%M")));
    let some = |ms: i64| if ms > 0 { hm(ms) } else { String::new() };
    let mut all = (0, 0, 0);
    for g in &groups {
        let p = &v.names.projects[g.project];
        all = (all.0 + g.prompts, all.1 + g.active, all.2 + g.agent);
        let (key, shut) = (format!("project/{}", p.id), s.analytics.folded.contains(&p.id));
        let name = row()
            .w(0.0)
            .grow(1.0)
            .gap(8.0)
            .items_center()
            .child(fold(!shut))
            .child(swatch(p.color))
            .child(cell(p.name.clone()))
            .child(pale(plural(g.rows.len(), "thread")));
        let line = table.line(key, vec![name, cell(g.prompts.to_string()), cell(hm(g.active)), dim(hm(g.agent)), pale(""), pale("")]);
        let id = p.id.clone();
        table.push(opens(line, &p.name).expanded(!shut).on_press(move |s: &mut State| {
            if !s.analytics.folded.remove(&id) {
                s.analytics.folded.insert(id.clone());
            }
        }));
        for r in g.rows.iter().filter(|_| !shut) {
            let t = v.names.tasks.get(&r.task);
            let named = match t {
                Some(t) if t.title.is_empty() => cell("Untitled"),
                Some(t) => cell(t.title.clone()),
                None => pale("Deleted task"),
            };
            let short = text(t.map_or("", |t| t.short()).to_owned()).font(type_::KEY).color(theme::faint());
            let name = row().w(0.0).grow(1.0).pl(22.0).gap(8.0).items_center().child(short).child(named);
            let prompts = if r.prompts > 0 { r.prompts.to_string() } else { String::new() };
            let line = table.line(format!("task/{}", r.task), vec![name, dim(prompts), cell(some(r.active)), dim(some(r.agent)), when(r.first), when(r.last)]);
            let line = line.fill(theme::bg());
            table.push(match open(&v.names, &r.task).zip(t) {
                Some((open, t)) => opens(line, &t.title).on_press(open),
                None => line,
            });
        }
    }
    let line = table.line("total".into(), vec![cell("Total"), cell(all.0.to_string()), cell(hm(all.1)), cell(hm(all.2)), pale(""), pale("")]);
    table.push(line.fill(theme::panel()));
    section("tasks", head, [table.view(width)])
}

/// What was written, the last first. `whole`: it is there without being asked for.
pub fn log(s: &State, v: &View, named: &str, whole: bool) -> El {
    let open = whole != s.analytics.log;
    let many = format!("· {}", v.events.len());
    let head = ui::tap("log/open", named).expanded(open).gap(6.0).child(fold(open)).child(title(named)).child(pale(many));
    let head = row().w_full().child(head.on_press(|s: &mut State| s.analytics.log = !s.analytics.log));
    let body = open.then(|| if v.events.is_empty() { empty("No prompts") } else { prompts(s, v) });
    section("log", head, body)
}

fn prompts(s: &State, v: &View) -> El {
    let most = if s.analytics.all.contains("log") { v.events.len() } else { 100 };
    let day = |e: &Event| s.zone.day_at(e.at);
    let apart = v.events.first().zip(v.events.last()).is_some_and(|(a, b)| day(a) != day(b));
    let how = if apart { "%-d %b, %H:%M" } else { "%H:%M" };
    let lines = v.events.iter().rev().take(most).enumerate().map(|(i, e)| {
        let t = v.names.tasks.get(&e.task);
        let said = text(clipped(e.said())).font(type_::SMALL).color(if e.kind == Kind::Prompt { theme::muted() } else { theme::faint() }).w_full().max_lines(2);
        let name = t.map_or("Deleted task", |t| t.title.as_str()).to_owned();
        let line = row()
            .key(format!("prompt/{i}"))
            .w_full()
            .items_start()
            .gap(12.0)
            .px(12.0)
            .py(8.0)
            .fill(super::parts::ground())
            .child(text(s.zone.say_ms(e.at, how)).font(TextStyle::new(11.5, 400.0).lh(18.0)).color(theme::faint()).w(if apart { 100.0 } else { 44.0 }))
            .child(row().h(18.0).items_center().child(swatch(v.names.project(&e.task).color)))
            .child(text(t.map_or("", |t| t.short()).to_owned()).font(TextStyle::new(11.5, 400.0).lh(18.0).mono()).color(theme::faint()).w(72.0).truncate())
            .child(col().w(0.0).grow(1.0).child(cell(name.clone()).w_full()).child(said));
        match open(&v.names, &e.task) {
            Some(go) => opens(line, &name).on_press(go),
            None => line,
        }
    });
    let lines = lines.enumerate().flat_map(|(i, line)| [(i > 0).then(ui::line), Some(line)]).flatten().collect::<Vec<_>>();
    let rest = (v.events.len() > most).then(|| more("log", v.events.len()));
    boxed(lines).key("prompts").clip_rounded(8.0).children(rest)
}
