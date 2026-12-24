//! What tokens went on, and what reviews found (apps/web/src/components/settings/TokenStats.tsx).

use huntaway_client::logic::analytics::tokens::{Cell, DEFAULT, Found, Metric, Purpose, Tokens, Totals, effort_label, runtime_name, tokens, usd};
use huntaway_client::logic::analytics::{PALETTE, Range, percent, plural, ticks};
use huntaway_client::logic::time::Day;
use rune::{Color, El, col, row};

use super::context_page::{goes, named};
use super::parts::{Bar, Bars, Column, Table, cell, dim, empty, left, legend, pale, right, section, swatch, tile, tiles, title, wide, with};
use crate::form;
use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

const POOR: &str =
    "Under 85% of 1M+ input tokens read from the cache: it was written (or missed) more than read, as when a session's cache expired or its prompt changed";
const METRICS: [(&str, Metric); 3] = [("tokens", Metric::Tokens), ("output", Metric::Output), ("cost", Metric::Cost)];

pub fn view(s: &State, t: &Tokens, range: Range, width: f32) -> Vec<El> {
    let metric = s.analytics.metric;
    let now = METRICS.iter().find(|(_, m)| *m == metric).map_or("", |(id, _)| id);
    let pick = form::segments("analytics/metric", "Measure", &METRICS.map(|(id, m)| (id, m.label())), now, |s, id| {
        s.analytics.metric = METRICS.iter().find(|(of, _)| *of == id).map_or(Metric::Tokens, |(_, m)| *m);
    });
    let still = (t.pending > 0).then(|| {
        let said = if t.pending == 1 { "1 finished run is still being counted".into() } else { format!("{} finished runs are still being counted", t.pending) };
        rune::text(said).key("pending").role("status").font(type_::SMALL).color(theme::faint())
    });
    let about = "What Claude Code said it cost. Codex and ACP agents don't say, so their runs count as nothing under Cost.";
    let label = rune::text("Measure").font(type_::SMALL).color(theme::faint());
    let first = row().key("measure").w_full().gap(10.0).items_center().child(label).child(pick).child(crate::settings::help("Cost", about)).children(still);
    let days: Vec<Day> = range.days().collect();
    let by_day = t.by_day(&days, &s.zone);
    let mut out = vec![first, sums(t, width), daily(&days, &by_day, metric, width)];
    out.extend(cache(t, &days, &by_day, width));
    out.push(purposes(t, metric, width));
    out.push(models(t, metric, width));
    out.extend(tasks(s, t, metric, width));
    out.push(reviews(t, width));
    out
}

fn sums(t: &Tokens, width: f32) -> El {
    let all = t.totals();
    let others: Vec<_> = t.by_model(Metric::Tokens).into_iter().filter(|((_, runtime), _)| matches!(runtime.as_str(), "codex" | "acp")).collect();
    let mut names: Vec<_> = others.iter().map(|((_, runtime), _)| runtime_name(runtime)).collect();
    names.dedup();
    names.sort_unstable();
    names.dedup();
    let used: f64 = others.iter().map(|(_, t)| t.all()).sum();
    let cost = if others.is_empty() { "as Claude Code reports it".into() } else { format!("Claude's; {} used {} tokens", names.join(" and "), tokens(used)) };
    let mut models: Vec<_> = t.rows.iter().map(|r| r.model.as_str()).collect();
    models.sort_unstable();
    models.dedup();
    let calls = if all.calls > 0 { format!(", and {}", plural(all.calls, "title or window call")) } else { String::new() };
    let some = !t.rows.is_empty();
    let read = if some { format!("{} of them cache reads", tokens(all.cache_read)) } else { "none counted".into() };
    let wrote = if some { format!("{} input and cache writes", tokens(all.input + all.cache_write)) } else { "–".into() };
    let all = vec![
        tile("All tokens", tokens(all.all()), read),
        tile("Output tokens", tokens(all.output), wrote),
        tile("Cost", usd(all.cost), cost),
        tile("Runs", all.runs.to_string(), format!("on {}{calls}", plural(models.len(), "model"))),
    ];
    tiles(all, width)
}

fn daily(days: &[Day], by_day: &[[Totals; 8]], metric: Metric, width: f32) -> El {
    let value = |of: &[Totals; 8]| Purpose::ALL.map(|p| of[p as usize].value(metric));
    let most = by_day.iter().map(|of| value(of).iter().sum()).fold(0.0, f64::max);
    let head = title(&format!("{} by day", metric.label()));
    if most <= 0.0 {
        return section("daily", head, [empty("Nothing counted in this range")]);
    }
    let (top, lines) = ticks(most);
    let bars = days.iter().zip(by_day).map(|(day, of)| {
        let some: Vec<_> = Purpose::ALL.into_iter().zip(value(of)).filter(|(_, n)| *n > 0.0).collect();
        let mut tip = vec![day.say("%a %-d %b")];
        tip.extend(some.iter().map(|(p, n)| format!("{}  {}", p.label(), metric.say(*n))));
        match some.len() {
            0 => tip.push("Nothing".into()),
            1 => {}
            _ => tip.push(format!("In all  {}", metric.say(some.iter().map(|(_, n)| n).sum()))),
        }
        Bar { day: *day, parts: some.iter().map(|(p, n)| (Color::srgb(p.color()), n / top)).collect(), tip: tip.join("\n") }
    });
    let shown = Purpose::ALL.into_iter().filter(|p| by_day.iter().any(|of| of[*p as usize].value(metric) > 0.0));
    let foot = legend(shown.map(|p| (Color::srgb(p.color()), p.label().to_owned(), p.hint())), "");
    let said = |n: f64| if metric == Metric::Cost { format!("${n}") } else { tokens(n) };
    let ticks = lines.into_iter().map(|n| (n / top, said(n))).collect();
    let chart = Bars { key: "spent", title: "", height: 208.0, ticks, bars: bars.collect(), today: None, foot: Some(foot) };
    section("daily", head, [chart.view(width)])
}

fn cache(t: &Tokens, days: &[Day], by_day: &[[Totals; 8]], width: f32) -> Option<El> {
    let all = t.totals();
    if all.fed() <= 0.0 {
        return None;
    }
    let poor = t.by_task(Metric::Tokens).iter().filter(|u| u.totals.poor()).count();
    let wrote = all.writes_said();
    let mut low = tile("Low hit rate", poor.to_string(), format!("{} under 85%, flagged in the tables", if poor == 1 { "task" } else { "tasks" }));
    low.help = POOR;
    let sums = vec![
        tile("Cache hit rate", all.hit_said(), format!("of {} input tokens read from the cache", tokens(all.fed()))),
        tile("Cache reads", tokens(all.cache_read), format!("{} uncached input", tokens(all.input))),
        tile("Cache writes", tokens(all.cache_write), if wrote.is_empty() { "none".into() } else { wrote }),
        low,
    ];
    let bars = days.iter().zip(by_day).map(|(day, of)| {
        let mut sum = Totals::default();
        of.iter().for_each(|t| sum.add(t));
        let color = if sum.poor() { theme::amber() } else { Color::srgb(PALETTE[0]) };
        let said = sum.hit().map_or_else(|| "Nothing".into(), |_| format!("{} cache hit rate\n{}", sum.hit_said(), sum.cache_said()));
        Bar { day: *day, parts: sum.hit().map(|hit| (color, hit)).into_iter().collect(), tip: format!("{}\n{said}", day.say("%a %-d %b")) }
    });
    let ticks = [0.0, 0.5, 1.0].map(|at| (at, format!("{:.0}%", at * 100.0))).into();
    let chart = Bars { key: "hits", title: "Hit rate by day", height: 112.0, ticks, bars: bars.collect(), today: None, foot: None };
    let chart = (days.len() >= 2).then(|| chart.view(width));
    Some(section("cache", title("Prompt cache"), std::iter::once(tiles(sums, width)).chain(chart)))
}

fn hit(t: &Totals) -> El {
    let poor = t.poor();
    let warn = poor.then(|| ui::icon(&icons::TRIANGLE_ALERT, 11.0, theme::amber()));
    let said = if poor { format!("Low cache hit rate. {POOR}.\n{}", t.cache_said()) } else { t.cache_said() };
    row().gap(4.0).items_center().help(said).children(warn).child(dim(t.hit_said()).color(if poor { theme::amber() } else { theme::muted() }))
}

fn breakdown(first: &'static str) -> Vec<Column> {
    vec![
        wide(first),
        right("Tokens", 84.0).help("Input, cache reads and writes, and output"),
        right("Output", 84.0),
        right("Cost", 84.0),
        right("Cache hit", 92.0).help("Cache hit rate: cache reads, of the input fed in (uncached input, cache reads and writes)"),
        right("Share", 72.0).help("Of what is measured"),
    ]
}

fn amounts(first: El, t: &Totals, metric: Metric, whole: f64) -> Vec<El> {
    let parts = [(t.input, "input"), (t.cache_read, "cache reads"), (t.cache_write, "cache writes"), (t.output, "output")];
    let tip = parts.map(|(n, of)| format!("{} {of}", tokens(n))).join(" · ");
    let out = dim(tokens(t.output));
    let out = if t.reasoning > 0.0 { out.help(format!("{} of it thinking", tokens(t.reasoning))) } else { out };
    let cost = dim(if t.cost > 0.0 { format!("{}{}", usd(t.cost), if t.estimated { "*" } else { "" }) } else { String::new() });
    let cost = if t.estimated { cost.help("Some of it is estimated from what runs cost") } else { cost };
    vec![first, cell(tokens(t.all())).help(tip), out, cost, hit(t), pale(percent(t.value(metric), whole))]
}

fn or_nothing(mut table: Table, some: bool, width: f32) -> El {
    if !some {
        table.push(row().key("none").w_full().center().h(36.0).child(pale("Nothing counted")));
    }
    table.view(width)
}

fn purposes(t: &Tokens, metric: Metric, width: f32) -> El {
    let all = t.by_purpose(metric);
    let whole = all.iter().map(|(_, t)| t.value(metric)).sum();
    let mut table = Table::new("table", breakdown("Spent on"));
    for (p, t) in &all {
        let name = row().shrink().gap(8.0).items_center().help(p.hint()).child(swatch(p.color())).child(with(p.label(), t.uses()));
        let line = table.line(format!("purpose/{}", p.label()), amounts(name, t, metric, whole));
        table.push(line);
    }
    section("purposes", title("What they were spent on"), [or_nothing(table, !all.is_empty(), width)])
}

fn models(t: &Tokens, metric: Metric, width: f32) -> El {
    let all = t.by_model(metric);
    let whole = all.iter().map(|(_, t)| t.value(metric)).sum();
    let mut table = Table::new("table", breakdown("Model"));
    for ((model, runtime), t) in &all {
        let name = with(model.clone(), runtime_name(runtime)).help(format!("{model}, in {}", t.uses()));
        let line = table.line(format!("model/{model}/{runtime}"), amounts(name, t, metric, whole));
        table.push(line);
    }
    section("models", title("Models"), [or_nothing(table, !all.is_empty(), width)])
}

fn tasks(s: &State, t: &Tokens, metric: Metric, width: f32) -> Option<El> {
    let all = t.by_task(metric);
    if all.is_empty() {
        return None;
    }
    let split: [(&str, &[Purpose]); 4] = [
        ("Its agent", &[Purpose::Task, Purpose::Scratch, Purpose::Group]),
        (Purpose::Review.label(), &[Purpose::Review]),
        (Purpose::Summary.label(), &[Purpose::Summary]),
        (Purpose::Compaction.label(), &[Purpose::Compaction]),
    ];
    let mut columns = vec![wide("Task")];
    columns.extend(split.map(|(said, of)| right(said, 96.0).help(of[0].hint())));
    columns.extend([
        right("Total", 84.0),
        right("Cache hit", 92.0).help("Cache hit rate, with its reviews', summaries' and compactions'"),
        left("Model", 150.0),
    ]);
    let mut table = Table::new("table", columns);
    let most = if s.analytics.all.contains("spenders") { all.len() } else { 20 };
    for u in all.iter().take(most) {
        let mut cells = vec![named(&t.names, &u.task)];
        cells.extend(split.map(|(_, of)| dim(u.part(of, metric).map_or_else(String::new, |n| metric.say(n)))));
        let each: Vec<_> = u.models.iter().map(|(m, t)| format!("{m}: {}", metric.say(t.value(metric)))).collect();
        let more = u.models.len().checked_sub(1).filter(|n| *n > 0).map(|n| pale(format!("+{n}")));
        let model = row().shrink().gap(4.0).help(each.join("\n")).child(dim(u.models.first().map_or("", |(m, _)| m.as_str()))).children(more);
        cells.extend([cell(metric.say(u.totals.value(metric))), hit(&u.totals), model]);
        let line = table.line(format!("task/{}", u.task), cells);
        table.push(goes(&t.names, &u.task, line));
    }
    table.more("spenders", most, all.len());
    let about = format!("· {}, with their reviews, summaries and compactions", metric.label().to_lowercase());
    Some(section("tasks", row().gap(6.0).items_center().child(title("Tasks")).child(pale(about)), [table.view(width)]))
}

fn reviews(t: &Tokens, width: f32) -> El {
    let f = t.reviews_found();
    if f.reviews == 0 {
        return section("reviews", title("Reviews"), [empty("No reviews in this range")]);
    }
    let of = |n: usize, all: usize| percent(n as f64, all as f64);
    let mut minor = tile(
        "Noted minor issues",
        of(f.minor_noted, f.reviews),
        format!("{} of {} got {}", f.followed_up, plural(f.minor_tasks, "task"), plural(f.follow_ups, "follow-up")),
    );
    minor.help = "Follow-up tasks the reviewed task's agent created after a review that noted minor issues";
    let sums = vec![
        tile("Reviews", f.reviews.to_string(), format!("of {}, in {}", plural(f.tasks, "task"), plural(t.review_rounds(), "round"))),
        tile("Found serious issues", of(f.with_issues, f.reviews), format!("{} in {}", plural(f.serious, "issue"), plural(f.with_issues, "review"))),
        tile("Passed the first round", of(f.first_passed, f.tasks), format!("{} of {}", f.first_passed, plural(f.tasks, "task"))),
        minor,
    ];
    let small = |said: &'static str, help: &'static str| {
        let it = rune::text(said).role("heading").font(type_::TOOL).color(theme::muted());
        if help.is_empty() { it } else { it.help(help) }
    };
    let part = |key: &str, head: El, table: El| section(key, head, [table]);
    let issues = "Serious issues the reviews found, by the model each reviewed task's agent used and the effort it was set to work at. Per task: serious issues divided by the tasks reviewed.";
    let body = [
        tiles(sums, width),
        part("issues", small("Serious issues by model and effort", issues), by_effort(t, width)),
        part("implementers", small("By the model that did the work", "The model each reviewed task's own agent used most"), implementers(t, width)),
        part("reviewers", small("By reviewer", ""), reviewers(t, width)),
    ];
    col().key("reviews").w_full().gap(12.0).child(title("Reviews")).children(body)
}

fn by_effort(t: &Tokens, width: f32) -> El {
    let all = t.issues();
    let mut columns = vec![wide("Model"), right("All efforts", 120.0)];
    // A column's title is one of the program's own words, and an effort may not be.
    columns.extend(all.efforts.iter().map(|_| right("", 120.0)));
    let mut table = Table::new("table", columns);
    let mut heads = vec![pale("Effort"), pale("")];
    heads.extend(all.efforts.iter().map(|e| {
        let it = pale(effort_label(e));
        if e == DEFAULT { it.help("The agent's own default effort, or one the host doesn't say") } else { it }
    }));
    let line = table.line("efforts".into(), heads);
    table.push(line);
    let one = |c: Option<&Cell>, who: &str, effort: &str| match c {
        None => pale("–"),
        Some(c) => with(c.serious.to_string(), format!("{:.1}/task", c.serious as f64 / c.tasks.max(1) as f64)).help(format!(
            "{who}, {effort}: {} in {} of {}, {} of the reviews found some",
            plural(c.serious, "serious issue"),
            plural(c.reviews, "review"),
            plural(c.tasks, "task"),
            c.with_issues
        )),
    };
    let last = all.rows.len().saturating_sub(1);
    for (i, (model, whole, each)) in all.rows.iter().enumerate() {
        let mut cells = vec![cell(model.clone()), one(Some(whole), model, "all efforts")];
        cells.extend(all.efforts.iter().zip(each).map(|(e, c)| one(c.as_ref(), model, &format!("{} effort", effort_label(e)))));
        let line = table.line(format!("issues/{model}"), cells);
        table.push(if i == last { line.fill(theme::raised().alpha(0.4)) } else { line });
    }
    table.view(width)
}

fn found(first: &'static str, columns: [Column; 3], rows: Vec<(String, Found)>, cells: fn(&Found) -> [El; 3], width: f32) -> El {
    let mut all = vec![wide(first)];
    all.extend(columns);
    all.push(right("Serious", 84.0));
    let mut table = Table::new("table", all);
    for (name, f) in rows {
        let mut of = vec![cell(name.clone())];
        of.extend(cells(&f));
        of.push(dim(f.serious.to_string()));
        let line = table.line(format!("of/{name}"), of);
        table.push(line);
    }
    table.view(width)
}

fn implementers(t: &Tokens, width: f32) -> El {
    let columns = [
        right("Tasks", 80.0),
        right("First pass", 110.0).help("Tasks whose first round of review found no serious issues, if it was before this range too"),
        right("Rounds of fixes", 130.0).help("Rounds of review that found serious issues, per task: all of its rounds, if some were outside this range"),
    ];
    let cells = |f: &Found| {
        let per = if f.tasks > 0 { format!("{:.1}", f.rounds_with_issues as f64 / f.tasks as f64) } else { "–".into() };
        [cell(f.tasks.to_string()), with(percent(f.first_passed as f64, f.tasks as f64), f.first_passed.to_string()), dim(per)]
    };
    found("Model", columns, t.by_implementer(), cells, width)
}

fn reviewers(t: &Tokens, width: f32) -> El {
    let columns = [
        right("Reviews", 80.0),
        right("Found issues", 110.0).help("Reviews that found serious issues"),
        right("Minor listed", 130.0).help("Minor issues listed, by the reviews that list them"),
    ];
    let cells = |f: &Found| {
        let minor = if f.minor_listed > 0 { format!("{} in {}", f.minor, f.minor_listed) } else { "–".into() };
        let noted = format!("{} noted minor issues", plural(f.minor_noted, "review"));
        [cell(f.reviews.to_string()), with(percent(f.with_issues as f64, f.reviews as f64), f.with_issues.to_string()), dim(minor).help(noted)]
    };
    found("Reviewer", columns, t.by_reviewer(), cells, width)
}
