//! apps/web/tests/unit/tokenStats.test.ts's cases.

use indexmap::IndexMap;

use super::*;
use crate::analytics::model::Named;

fn row(thread: Option<&str>, at: i64, model: &str, output: i64) -> URow {
    URow {
        at,
        run_id: Some(format!("{}-{at}", thread.unwrap_or("null"))),
        call_id: None,
        thread_id: thread.map(str::to_owned),
        run_kind: "prompt".into(),
        model: model.into(),
        runtime: "claude".into(),
        input: 1,
        output,
        cache_read: 10,
        cache_write: 0,
        cache_write_1h: None,
        cache_write_5m: None,
        reasoning: 0,
        cost: Some(output as f64 / 100.),
        estimated: false,
    }
}

fn thread(kind: &str) -> UThread {
    UThread {
        parent_id: None,
        task_type: None,
        group_name: None,
        model: None,
        kind: kind.into(),
    }
}

fn review(task: &str, thread: &str, at: i64, verdict: &str) -> UReview {
    UReview {
        at,
        task_id: task.into(),
        thread_id: thread.into(),
        verdict: verdict.into(),
        serious: if verdict == "issues" { 1 } else { 0 },
        minor: None,
        minor_noted: false,
        reviewer: "Claude · opus".into(),
        model: Some("opus".into()),
        round: 0,
        effort: None,
        task_model: None,
    }
}

// Task C, which has a review thread and a summary thread; and task T on its own.
fn data() -> TokenData {
    let mut threads = IndexMap::new();
    threads.insert(
        "C".into(),
        UThread {
            model: Some("opus".into()),
            ..thread("task")
        },
    );
    threads.insert(
        "R".into(),
        UThread {
            parent_id: Some("C".into()),
            ..thread("review")
        },
    );
    threads.insert(
        "M".into(),
        UThread {
            parent_id: Some("C".into()),
            task_type: Some("summary".into()),
            ..thread("review")
        },
    );
    threads.insert(
        "T".into(),
        UThread {
            model: Some("gpt".into()),
            ..thread("task")
        },
    );
    threads.insert(
        "G".into(),
        UThread {
            group_name: Some("g".into()),
            ..thread("task")
        },
    );
    threads.insert(
        "X".into(),
        UThread {
            task_type: Some("scratch".into()),
            ..thread("task")
        },
    );
    TokenData {
        from: 0,
        to: 100,
        rows: vec![],
        reviews: vec![],
        rounds: vec![],
        follow_ups: vec![],
        named: Named::default(),
        threads,
        pending: 0,
        errors: vec![],
    }
}

#[test]
fn formats_token_counts_up_to_billions() {
    let got: Vec<String> = [950., 12_400., 1_200_000., 3_400_000_000., 12_000_000_000.]
        .into_iter()
        .map(tokens)
        .collect();
    assert_eq!(got, ["950", "12k", "1.2M", "3.4B", "12B"]);
}

#[test]
fn tells_what_tokens_were_spent_on() {
    let d = data();
    let kind = |mut r: URow, k: &str| {
        r.run_kind = k.into();
        r
    };
    assert_eq!(purpose_of(&d, &row(Some("C"), 1, "opus", 1)), Purpose::Task);
    assert_eq!(
        purpose_of(&d, &kind(row(Some("C"), 1, "opus", 1), "compact")),
        Purpose::Compaction
    );
    assert_eq!(
        purpose_of(&d, &kind(row(Some("R"), 1, "opus", 1), "review")),
        Purpose::Review
    );
    assert_eq!(
        purpose_of(&d, &kind(row(Some("M"), 1, "haiku", 1), "review")),
        Purpose::Summary
    );
    assert_eq!(
        purpose_of(&d, &row(Some("G"), 1, "opus", 1)),
        Purpose::Group
    );
    assert_eq!(
        purpose_of(&d, &row(Some("X"), 1, "opus", 1)),
        Purpose::Scratch
    );
}

#[test]
fn totals_count_each_run_once_and_group_by_model() {
    let mut gpt = row(Some("T"), 2, "gpt", 50);
    gpt.cost = None;
    let rows = vec![
        row(Some("C"), 1, "opus", 100),
        row(Some("C"), 1, "haiku", 5),
        gpt,
    ];
    let t = total(&rows);
    assert_eq!(t.runs, 2);
    assert_eq!(t.output, 155);
    assert_eq!(t.cost, 1.05);
    let keys: Vec<String> = group_by(&rows, |r| r.model.clone(), Metric::Output)
        .into_iter()
        .map(|g| g.0)
        .collect();
    assert_eq!(keys, ["opus", "gpt", "haiku"]);
}

#[test]
fn a_tasks_tokens_include_its_threads() {
    let d = data();
    let mut r = row(Some("R"), 3, "gpt", 40);
    r.run_kind = "review".into();
    let rows = vec![
        row(Some("C"), 2, "opus", 100),
        r,
        row(Some("M"), 4, "haiku", 5),
        row(Some("T"), 5, "gpt", 50),
    ];
    let tasks = by_task(&d, &rows, Metric::Output);
    let got: Vec<(String, i64)> = tasks
        .iter()
        .map(|t| (t.task_id.clone(), t.totals.output))
        .collect();
    assert_eq!(got, [("C".to_string(), 145), ("T".to_string(), 50)]);
    let c = &tasks[0];
    assert_eq!(
        [
            c.parts[&Purpose::Task].output,
            c.parts[&Purpose::Review].output,
            c.parts[&Purpose::Summary].output
        ],
        [100, 40, 5]
    );
    let models: Vec<&str> = c.models.iter().map(|m| m.0.as_str()).collect();
    assert_eq!(models, ["opus", "gpt", "haiku"]);
}

#[test]
fn titles_and_window_restarts_are_calls_of_their_own() {
    let d = data();
    let title = |call: &str, thread: &str, at: i64, model: &str, output: i64| {
        let mut r = row(Some(thread), at, model, output);
        r.run_id = None;
        r.call_id = Some(call.into());
        r.run_kind = "title".into();
        r
    };
    let window = |call: &str, at: i64, model: &str, output: i64| {
        let mut r = row(None, at, model, output);
        r.run_id = None;
        r.call_id = Some(call.into());
        r.run_kind = "window".into();
        r
    };
    let rows = vec![
        row(Some("T"), 1, "gpt", 50),
        title("a", "T", 2, "haiku", 3),
        title("b", "T", 3, "haiku", 4),
        title("c", "C", 3, "haiku", 2),
        window("d", 4, "haiku", 1),
        window("d", 4, "gpt-mini", 1),
    ];
    assert_eq!(purpose_of(&d, &rows[1]), Purpose::Title);
    assert_eq!(purpose_of(&d, &rows[4]), Purpose::Window);
    let t = total(&rows);
    // The window restart that used two models is one call.
    assert_eq!((t.runs, t.calls, t.output), (1, 4, 61));
    let tasks: Vec<(String, i64, usize)> = by_task(&d, &rows, Metric::Output)
        .into_iter()
        .map(|u| (u.task_id, u.totals.output, u.totals.calls))
        .collect();
    assert_eq!(tasks, [("T".to_string(), 50, 0)]);
    let groups: Vec<(Purpose, i64, usize, usize)> =
        group_by(&rows, |r| purpose_of(&d, r), Metric::Output)
            .into_iter()
            .map(|(k, t)| (k, t.output, t.runs, t.calls))
            .collect();
    assert_eq!(
        groups,
        [
            (Purpose::Task, 50, 1, 0),
            (Purpose::Title, 9, 0, 3),
            (Purpose::Window, 2, 0, 1)
        ]
    );
    let days = by_day(&d, &rows, &[0]);
    assert_eq!(
        (
            days[0].1[Purpose::Title.index()].output,
            days[0].1[Purpose::Window.index()].output
        ),
        (9, 2)
    );
    // Two calls in the same millisecond, for the same task or for no task, are two calls.
    let same = [
        title("e", "T", 5, "haiku", 1),
        title("f", "T", 5, "haiku", 1),
        window("g", 5, "haiku", 1),
        window("h", 5, "haiku", 1),
    ];
    assert_eq!(total(&same).calls, 4);
}

#[test]
fn days_add_up_each_purpose() {
    let d = data();
    let rows = [
        row(Some("C"), 5, "opus", 1),
        row(Some("R"), 15, "opus", 2),
        row(Some("C"), 25, "opus", 4),
    ];
    let got: Vec<(i64, i64)> = by_day(&d, &rows, &[0, 10, 20])
        .into_iter()
        .map(|(_, p)| {
            (
                p[Purpose::Task.index()].output,
                p[Purpose::Review.index()].output,
            )
        })
        .collect();
    assert_eq!(got, [(1, 0), (0, 2), (4, 0)]);
}

fn round(task: &str, n: i64, verdict: &str) -> URound {
    URound {
        task_id: task.into(),
        round: n,
        at: n,
        verdict: verdict.into(),
        serious: if verdict == "issues" { 1 } else { 0 },
        reviewers: 1,
    }
}

#[test]
fn a_tasks_rounds_are_the_reports_whichever_of_its_reviews_are_in_range() {
    let mut d = data();
    let codex = |mut r: UReview| {
        r.reviewer = "Codex · gpt".into();
        r.model = Some("gpt".into());
        r
    };
    let with_round = |mut r: UReview, n: i64| {
        r.round = n;
        r
    };
    let mut first = review("C", "R", 1, "issues");
    first.serious = 2;
    let mut minor = review("C", "R", 10, "pass");
    minor.minor = Some(2);
    minor.minor_noted = true;
    d.reviews = vec![
        with_round(first, 1),
        with_round(codex(review("C", "R2", 2, "pass")), 1),
        with_round(minor, 2),
        with_round(codex(review("C", "R2", 11, "pass")), 2),
        with_round(review("T", "R3", 5, "pass"), 1),
    ];
    let mut c2 = round("C", 2, "pass");
    c2.reviewers = 2;
    let mut c1 = round("C", 1, "issues");
    c1.serious = 2;
    c1.reviewers = 2;
    d.rounds = vec![c2, c1, round("T", 1, "pass")];
    let fu = |task: &str, by: &str, at: i64| FollowUpRow {
        task_id: task.into(),
        created_by: by.into(),
        at,
    };
    // F0 is before the review that noted minor issues: not one of its follow-ups.
    d.follow_ups = vec![fu("F1", "C", 12), fu("F0", "C", 3), fu("F2", "T", 6)];
    let tasks = reviews_by_task(&d);
    let c = tasks.iter().find(|t| t.task_id == "C").unwrap();
    let rounds: Vec<(i64, &str)> = c
        .rounds
        .iter()
        .map(|r| (r.round, r.verdict.as_str()))
        .collect();
    assert_eq!(rounds, [(1, "issues"), (2, "pass")]);
    assert_eq!(c.follow_ups, 1);
    let all: Vec<&UReview> = d.reviews.iter().collect();
    let s = summarise(&all, &tasks);
    assert_eq!(
        (
            s.reviews,
            s.with_issues,
            s.serious,
            s.minor,
            s.minor_listed,
            s.tasks,
            s.first_passed,
            s.rounds_with_issues,
            s.minor_tasks,
            s.minor_tasks_followed_up,
            s.follow_ups
        ),
        (5, 1, 2, 2, 1, 2, 1, 1, 1, 1, 1)
    );
    let imp: Vec<(String, usize, usize)> = by_implementer(&d, &tasks)
        .into_iter()
        .map(|(m, s)| (m, s.tasks, s.first_passed))
        .collect();
    assert_eq!(imp, [("opus".to_string(), 1, 0), ("gpt".to_string(), 1, 1)]);
    let rev: Vec<(String, usize, usize)> = by_reviewer(&d.reviews)
        .into_iter()
        .map(|(r, s)| (r, s.reviews, s.with_issues))
        .collect();
    assert_eq!(
        rev,
        [
            ("Claude · opus".to_string(), 3, 1),
            ("Codex · gpt".to_string(), 2, 0)
        ]
    );
}

// HA-114 review: a task whose first round (with issues) was before the range, and whose second passed in it, counted
// as passing its first round.
#[test]
fn a_first_round_before_the_range_still_counts_as_the_tasks_first() {
    let mut d = data();
    let mut r = review("C", "R", 10, "pass");
    r.round = 2;
    d.reviews = vec![r];
    d.rounds = vec![round("C", 1, "issues"), round("C", 2, "pass")];
    let all: Vec<&UReview> = d.reviews.iter().collect();
    let s = summarise(&all, &reviews_by_task(&d));
    assert_eq!(
        (s.reviews, s.tasks, s.first_passed, s.rounds_with_issues),
        (1, 1, 0, 1)
    );
}

#[test]
fn serious_issues_by_model_and_effort() {
    let d = data();
    let at = |task: &str, effort: Option<&str>, serious: i64, model: Option<&str>| {
        let mut r = review(task, "R", 1, if serious > 0 { "issues" } else { "pass" });
        r.serious = serious;
        r.effort = effort.map(str::to_owned);
        r.task_model = model.map(str::to_owned);
        r
    };
    let r = issues_by_model_and_effort(
        &d,
        &[
            at("C", Some("high"), 2, Some("sonnet")),
            at("C", Some("high"), 1, Some("sonnet")),
            at("C", Some("low"), 0, Some("sonnet")),
            // The same task after its model changed.
            at("C", Some("high"), 4, Some("opus")),
            at("T", Some("xhigh"), 3, Some("opus")),
            // No model of its own: its task's most used. No effort: the agent's default.
            at("T", None, 1, None),
            at("C", Some("max"), 0, Some("opus")),
        ],
    );
    assert_eq!(r.efforts, ["low", "high", "xhigh", "max", "default"]);
    let models: Vec<(String, i64, usize, usize)> = r
        .models
        .iter()
        .map(|m| (m.model.clone(), m.all.serious, m.all.reviews, m.all.tasks))
        .collect();
    assert_eq!(
        models,
        [
            ("opus".to_string(), 7, 3, 2),
            ("sonnet".to_string(), 3, 3, 1),
            ("gpt".to_string(), 1, 1, 1)
        ]
    );
    let sonnet = r.models.iter().find(|m| m.model == "sonnet").unwrap();
    let cell = |tasks, reviews, with_issues, serious| IssueCell {
        tasks,
        reviews,
        with_issues,
        serious,
    };
    assert_eq!(sonnet.by_effort.len(), 2);
    assert_eq!(sonnet.by_effort["low"], cell(1, 1, 0, 0));
    assert_eq!(sonnet.by_effort["high"], cell(1, 2, 2, 3));
    assert_eq!(r.total.by_effort["high"], cell(1, 3, 3, 7));
    assert_eq!(r.total.by_effort["default"].serious, 1);
    assert_eq!(r.total.all, cell(2, 7, 5, 11));
    let none = issues_by_model_and_effort(&d, &[]);
    assert!(none.efforts.is_empty() && none.models.is_empty());
    assert_eq!(none.total.model, "All models");
    assert_eq!(none.total.all, IssueCell::default());
}

#[test]
fn axis_ticks_are_round_numbers() {
    assert_eq!(ticks(190.), (200., vec![0., 50., 100., 150., 200.]));
    assert_eq!(ticks(2_100_000_000.), (3e9, vec![0., 1e9, 2e9, 3e9]));
    assert_eq!(ticks(0.), (1., vec![0.]));
    assert_eq!(ticks(3.).1, vec![0., 1., 2., 3.]);
}

#[test]
fn cache_hit_rates_and_flags() {
    let mut a = row(Some("C"), 1, "opus", 1);
    (a.input, a.cache_read, a.cache_write) = (10, 880, 110);
    (a.cache_write_1h, a.cache_write_5m) = (Some(100), Some(10));
    // An older run: its writes' cache isn't known.
    let mut b = row(Some("C"), 2, "opus", 1);
    (b.input, b.cache_read, b.cache_write) = (0, 900, 100);
    // Codex doesn't say.
    let mut c = row(Some("T"), 3, "gpt", 1);
    c.runtime = "codex".into();
    (c.input, c.cache_read, c.cache_write) = (50, 950, 0);
    let rows = vec![a, b, c];
    let t = total(&rows);
    assert_eq!(hit_rate(&t), Some(2730. / 3000.));
    assert_eq!(
        (
            t.cache_write_1h,
            t.cache_write_5m,
            t.cache_write_unsplit,
            codex_writes(&t)
        ),
        (100, 10, 100, 0)
    );
    assert_eq!(hit_rate(&total(&[])), None);
    // A task's totals keep them, its threads' added in.
    let tasks = by_task(&data(), &rows, Metric::Tokens);
    let c = tasks.iter().find(|u| u.task_id == "C").unwrap();
    assert_eq!(
        (c.totals.cache_write_1h, c.totals.cache_write_unsplit),
        (100, 100)
    );
    let t = |input, cache_read, cache_write| Totals {
        input,
        cache_read,
        cache_write,
        ..zero()
    };
    // Poor: under 85% on a million tokens or more of input; a short thread's first writes aren't.
    assert!(poor_hit(&t(100_000, 600_000, 400_000)));
    assert!(!poor_hit(&t(10, 60_000, 40_000)));
    assert!(!poor_hit(&t(10_000, 9_500_000, 400_000)));
}

#[test]
fn money_and_numbers_as_the_page_writes_them() {
    assert_eq!(usd(1234.4), "$1,234");
    assert_eq!(usd(12.5), "$12.50");
    assert_eq!(grouped(1_234_567), "1,234,567");
    assert_eq!(js_number(2.5), "2.5");
    assert_eq!(js_number(3.), "3");
}
