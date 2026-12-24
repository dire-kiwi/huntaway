//! How much context turns held (apps/web/src/components/task/ContextStats.tsx).

use huntaway_client::logic::analytics::context::{Bucket, Context, Source, by_task, cost, histogram, limits, percentile};
use huntaway_client::logic::analytics::tokens::{tokens, usd};
use huntaway_client::logic::analytics::{Names, PALETTE, percent, plural};
use rune::tok::TextStyle;
use rune::{Color, El, col, el, row, spacer, text};

use super::parts::{Table, boxed, cell, dim, empty, left, opens, pale, right, section, swatch, tile, tiles, title, wide, with};
use super::report::open;
use crate::form;
use crate::state::State;
use crate::theme::{self, type_};

fn val(n: Option<f64>) -> String {
    n.map_or_else(|| "–".into(), tokens)
}

/// A task with its project's colour.
pub fn named(names: &Names, id: &str) -> El {
    let t = names.tasks.get(id);
    let short = text(t.map_or("", |t| t.short()).to_owned()).font(type_::KEY).color(theme::faint()).w(68.0).truncate();
    let title = cell(t.map_or("Deleted task", |t| t.title.as_str()));
    row().w(0.0).grow(1.0).gap(8.0).items_center().child(swatch(names.project(id).color)).child(short).child(title)
}

/// `line` as a way to the task `id`.
pub fn goes(names: &Names, id: &str, line: El) -> El {
    match open(names, id).zip(names.tasks.get(id)) {
        Some((go, t)) => opens(line, &t.title).on_press(go),
        None => line,
    }
}

pub fn view(s: &State, c: &Context, width: f32) -> Vec<El> {
    let sizes = || c.turns.iter().map(|t| t.tokens).collect::<Vec<_>>();
    let of = |source: Source| c.compactions.iter().filter(|x| x.source == source).count();
    let by = Source::ALL.map(|source| format!("{} {}", of(source), source.label().to_lowercase())).join(" · ");
    let all = vec![
        tile("Median context", val(percentile(sizes(), 0.5)), format!("at the end of {}", plural(c.turns.len(), "turn"))),
        tile("90th percentile", val(percentile(sizes(), 0.9)), format!("99th: {}", val(percentile(sizes(), 0.99)))),
        tile("Largest", val(percentile(sizes(), 1.0)), "at a turn's end"),
        tile("Compactions", c.compactions.len().to_string(), by),
    ];
    let sizes =
        section("sizes", title("Context at the end of each turn"), [if c.turns.is_empty() { empty("No turns recorded in this range") } else { bars(c) }]);
    let mut out = vec![tiles(all, width), sizes];
    out.extend((!c.turns.is_empty()).then(|| past(c, width)));
    out.push(compactions(s, c, width));
    out.extend(tasks(s, c, width));
    out
}

fn bars(c: &Context) -> El {
    let all = histogram(&c.turns);
    let most = all.iter().map(|b| b.turns).max().unwrap_or(1).max(1);
    let named = |b: &Bucket| b.to.map_or_else(|| format!("{}+", tokens(b.from)), |to| format!("{}–{}", tokens(b.from), tokens(to)));
    let small = |said: String, ink| text(said).font(TextStyle::new(10.5, 400.0)).color(ink);
    let bar = |b: &Bucket| {
        let spent = if b.cost > 0.0 { format!("\n{} spent on them", usd(b.cost)) } else { String::new() };
        let tip = format!("{} tokens\n{} · {}{spent}", named(b), plural(b.turns, "turn"), percent(b.turns as f64, c.turns.len() as f64));
        let block = (b.turns > 0).then(|| {
            let high = (150.0 * b.turns as f32 / most as f32).max(2.0);
            el().w_full().h(high).corners([4.0, 4.0, 0.0, 0.0]).fill(Color::srgb(PALETTE[0]))
        });
        col()
            .key(format!("size/{}", b.from))
            .role("img")
            .label(tip.clone())
            .help(tip)
            .w(0.0)
            .grow(1.0)
            .h(176.0)
            .gap(4.0)
            .items_center()
            .hover(theme::hover())
            .child(spacer())
            .children((b.turns > 0).then(|| small(b.turns.to_string(), theme::muted())))
            .children(block)
    };
    let names = all.iter().map(|b| row().w(0.0).grow(1.0).center().child(small(named(b), theme::faint())));
    let plot = row().w_full().gap(2.0).children(all.iter().map(bar));
    boxed([plot, crate::ui::line(), row().w_full().gap(2.0).pt(4.0).children(names)]).padding(16.0)
}

/// What compacting threads sooner would have come to.
fn past(c: &Context, width: f32) -> El {
    let (turns, spent) = (c.turns.len() as f64, cost(&c.turns));
    let costs = c.turns.iter().any(|t| t.cost.is_some());
    let mut columns = vec![
        wide("Context"),
        right("Turns past it", 130.0).help("Turns that left a bigger context: a compaction at this size would have followed each"),
        right("Tasks", 80.0).help("Tasks with a turn that left a bigger context"),
    ];
    if costs {
        let help = "What the turns that started from a bigger context cost: the ones a compaction would have made cheaper";
        columns.push(right("Cost of turns started past it", 200.0).help(help));
    }
    columns.push(right("Compacted past it", 140.0).help("Idle and /compact compactions of a bigger context"));
    let mut table = Table::new("table", columns);
    for l in limits(&c.turns, &c.compactions) {
        let mut cells = vec![cell(format!("{} tokens", tokens(l.limit))), with(l.turns.to_string(), percent(l.turns as f64, turns)), cell(l.tasks.to_string())];
        cells.extend(costs.then(|| with(usd(l.cost), percent(l.cost, spent))));
        cells.push(cell(l.compactions.to_string()));
        let line = table.line(format!("limit/{}", l.limit), cells);
        table.push(line);
    }
    section("limits", title("If threads were compacted past…"), [table.view(width)])
}

const SOURCES: [(&str, Option<Source>); 4] = [("all", None), ("idle", Some(Source::Idle)), ("user", Some(Source::User)), ("auto", Some(Source::Auto))];

fn compactions(s: &State, c: &Context, width: f32) -> El {
    let only = s.analytics.source;
    let shown: Vec<_> = c.compactions.iter().rev().filter(|x| only.is_none_or(|of| of == x.source)).collect();
    let now = SOURCES.iter().find(|(_, of)| *of == only).map_or("all", |(id, _)| id);
    let all = SOURCES.map(|(id, of)| (id, of.map_or("All", Source::label)));
    let pick = form::segments("analytics/source", "Compactions of", &all, now, |s, id| {
        s.analytics.source = SOURCES.iter().find(|(of, _)| *of == id).and_then(|(_, of)| *of);
    });
    let head = row().gap(6.0).items_center().child(title("Compactions")).child(pale(format!("· {}", shown.len()))).child(row().pl(6.0).child(pick));
    if shown.is_empty() {
        return section("compactions", head, [empty("No compactions in this range")]);
    }
    let columns = vec![left("When", 120.0), wide("Task"), left("Source", 110.0), right("Before → after", 140.0), right("Took", 70.0)];
    let mut table = Table::new("table", columns);
    let most = if s.analytics.all.contains("compactions") { shown.len() } else { 20 };
    for (i, x) in shown.iter().take(most).enumerate() {
        let after = row().gap(4.0).child(cell(val(x.tokens))).child(pale(format!("→ {}", val(x.post))));
        let took = x.took.map_or_else(String::new, |ms| format!("{:.0}s", ms / 1000.0));
        let when = pale(s.zone.say_ms(x.at, "%-d %b, %H:%M"));
        let line = table.line(format!("compaction/{i}"), vec![when, named(&c.names, &x.task), dim(x.source.label()).help(x.source.hint()), after, dim(took)]);
        table.push(goes(&c.names, &x.task, line));
    }
    table.more("compactions", most, shown.len());
    section("compactions", head, [table.view(width)])
}

fn tasks(s: &State, c: &Context, width: f32) -> Option<El> {
    let rows = by_task(&c.turns, &c.compactions);
    if rows.is_empty() {
        return None;
    }
    let costs = c.turns.iter().any(|t| t.cost.is_some());
    let peak = right("Peak", 80.0).help("The biggest context a turn left, or a compaction found");
    let mut columns = vec![wide("Task"), peak, right("Last turn", 90.0), right("Turns", 70.0), right("Compactions", 110.0)];
    columns.extend(costs.then(|| right("Cost", 90.0)));
    let mut table = Table::new("table", columns);
    let some = |n: usize| dim(if n > 0 { n.to_string() } else { String::new() });
    let most = if s.analytics.all.contains("contexts") { rows.len() } else { 15 };
    for r in rows.iter().take(most) {
        let mut cells = vec![named(&c.names, &r.task), cell(tokens(r.peak)), dim(r.last.map_or_else(String::new, tokens)), some(r.turns), some(r.compactions)];
        cells.extend(costs.then(|| dim(if r.cost > 0.0 { usd(r.cost) } else { String::new() })));
        let line = table.line(format!("task/{}", r.task), cells);
        table.push(goes(&c.names, &r.task, line));
    }
    table.more("contexts", most, rows.len());
    Some(section("tasks", title("Largest contexts by task"), [table.view(width)]))
}
