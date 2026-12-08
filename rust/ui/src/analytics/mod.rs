//! The Analytics page (settings/Analytics.tsx, HE-141 G5.4): of a profile (by name) or of every profile, in five tabs:
//! the report of active and agent time, a calendar of it, context sizes, tokens and disk usage. Each tab's report is
//! read from every connected host's profiles (useActivity.ts, gather.ts), one read per profile, merged; the last data
//! is shown while a new range or profile is read. The page's choices are kept under the old `ia.analytics.*` keys, as
//! `{"value": …}`.
//!
//! - [`model`]: the reports merged, active time, the calendar arithmetic (analytics.ts, range.ts).
//! - [`chart`]: the charts' shared pieces: the tooltip, swatches, tiles, legends, dates.
//! - [`context_data`], [`tokens_data`]: the Context and Tokens tabs' data.
//! - `report`, `calendar`, `timeline`, `context`: the Report, Calendar and Context tabs; [`tokens`] and [`disk`] the
//!   Tokens and Disk tabs; [`usage`] the sidebar's usage panel (settings/Usage.tsx).

pub mod chart;
pub mod context_data;
pub mod disk;
pub mod model;
pub mod tokens;
pub mod tokens_data;
pub mod usage;

mod calendar;
mod context;
mod date_field;
mod report;
mod timeline;

use huntaway_a11y::A11yExt as _;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Styled, Task, Window, div, prelude::*, px,
};
use huntaway_client::route::Route;
use huntaway_protocol::rpc::analytics::{AnalyticsReport, ContextReport, TokenReport};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::theme;
use huntaway_widgets::window_controls;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::{AppState, error_text};
use crate::parts::{Weight, text};
use chart::Tip;
use context_data::ContextData;
use date_field::DateField;
use model::{
    Activity, Answered, Custom, Range, Rules, SCRATCH, Target, View, add_days, add_months, day_key,
    hm, iso_of, padded_from, preset_range, start_of_day, start_of_month, start_of_week,
};
use tokens_data::TokenData;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    Report,
    Calendar,
    Context,
    Tokens,
    Disk,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Report, "Report"),
    (Tab::Calendar, "Calendar"),
    (Tab::Context, "Context"),
    (Tab::Tokens, "Tokens"),
    (Tab::Disk, "Disk"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalMode {
    Month,
    Week,
}

/// A tab's report as read: the last data while it's read again, and what was asked for it.
struct Loaded<T> {
    key: Option<String>,
    data: Option<T>,
    loading: bool,
    /// Counts the reads, so an older one finishing late is dropped.
    seq: u64,
    _task: Option<Task<()>>,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Loaded {
            key: None,
            data: None,
            loading: false,
            seq: 0,
            _task: None,
        }
    }
}

/// What the page keeps of a choice (`usePersisted`): `{"value": …}` under its key.
fn kept<T: DeserializeOwned>(app: &AppState, key: &str) -> Option<T> {
    let raw = app.store.raw(key)?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    serde_json::from_value(v.get("value")?.clone()).ok()
}

fn keep<T: Serialize>(app: &AppState, key: &str, value: &T) {
    let v = json!({ "value": value });
    app.store.set_raw(key, Some(&v.to_string()));
}

/// The select's look (`selectClass`): `h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px] text-fg`.
pub fn select_box(s: Select) -> Select {
    s.h(px(28.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(6.))
        .text_size(px(12.5))
        .line_height(px(18.75))
        .text_color(theme::fg())
}

/// A row of buttons, one of them picked (the tabs, the calendar's month and week, the Tokens tab's measures):
/// `rounded-lg border border-line bg-panel p-0.5` round `rounded-md text-[12px]` buttons, `px`/`py` their padding.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &str,
    items: Vec<(T, SharedString)>,
    picked: &T,
    pad: (f32, f32),
    on_pick: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Div {
    segmented_as(id, items, picked, pad, false, on_pick)
}

/// [`segmented`], its items tabs (`role="tab"`, `aria-selected`) when `tabs`.
pub fn segmented_as<T: Clone + PartialEq + 'static>(
    id: &str,
    items: Vec<(T, SharedString)>,
    picked: &T,
    (px_, py_): (f32, f32),
    tabs: bool,
    on_pick: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Div {
    let on_pick = Rc::new(on_pick);
    div()
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .p(px(2.))
        .children(items.into_iter().enumerate().map(|(i, (value, label))| {
            let on = value == *picked;
            let f = on_pick.clone();
            div()
                .id(SharedString::from(format!("{id}-{i}")))
                .flex_none()
                .rounded(px(6.))
                .px(px(px_))
                .py(px(py_))
                .text_size(px(12.))
                .line_height(px(18.))
                .when(on, |d| d.bg(theme::raised()).text_color(theme::fg()))
                .when(!on, |d| {
                    d.text_color(theme::muted())
                        .hover(|s| s.text_color(theme::fg()))
                })
                .on_click(move |_, w, cx| f(&value, w, cx))
                .when(tabs, |d| {
                    d.child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Tab).selected(on),
                    ))
                })
                .child(chart::label(label, 12.))
        }))
}

pub struct Analytics {
    pub app: Entity<AppState>,
    /// The profile shown (by name), or every profile's.
    profile: Option<String>,
    tab: Tab,
    preset: String,
    custom: Custom,
    dates: Option<[Entity<DateField>; 2]>,
    rules: Rules,
    cal_mode: CalMode,
    project: String,
    anchor: i64,
    selected: Option<i64>,
    activity: Loaded<Rc<Activity>>,
    context: Loaded<Rc<ContextData>>,
    tokens: Loaded<Rc<TokenData>>,
    pub tip: Entity<Tip>,
    token_stats: Entity<tokens::TokenStats>,
    disk: Option<(Option<String>, Entity<disk::DiskUsage>)>,
    scroll: ScrollHandle,
    // What the tabs keep of their own (folded projects, the prompt log, the week's scroll).
    pub(crate) collapsed: HashSet<String>,
    pub(crate) log_open: bool,
    pub(crate) log_all: bool,
    pub(crate) day_log_all: bool,
    pub(crate) week_scroll: ScrollHandle,
    pub(crate) week_opened: Option<(i64, usize, f32)>,
    pub(crate) compaction_source: Option<context_data::CompactSource>,
    pub(crate) compactions_all: bool,
    pub(crate) context_tasks_all: bool,
    /// Called once the shown tab's read has answered and been drawn (the web build marks the page for
    /// scripts/ui-compare.mjs, whose steps would otherwise land on a page still loading).
    on_drawn: Option<Box<dyn FnOnce()>>,
}

impl Analytics {
    pub fn new(app: Entity<AppState>, profile: Option<String>, cx: &mut Context<Self>) -> Self {
        let a = app.read(cx);
        let now = a.now();
        let last_week = Custom {
            from: day_key(add_days(now, -6)),
            to: day_key(now),
        };
        let tab = kept(a, "ia.analytics.tab").unwrap_or(Tab::Report);
        let preset = kept::<String>(a, "ia.analytics.preset")
            .filter(|p| model::is_preset(p))
            .unwrap_or_else(|| "this_week".into());
        let custom = kept(a, "ia.analytics.custom").unwrap_or(last_week);
        let rules = kept(a, "ia.analytics.rules").unwrap_or_default();
        let cal_mode = kept(a, "ia.analytics.calMode").unwrap_or(CalMode::Month);
        let tip = cx.new(|_| Tip::default());
        let token_stats = {
            let (app, tip) = (app.clone(), tip.clone());
            cx.new(|cx| tokens::TokenStats::new(app, tip, cx))
        };
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            profile,
            tab,
            preset,
            custom,
            dates: None,
            rules,
            cal_mode,
            project: "all".into(),
            anchor: start_of_day(now),
            selected: Some(start_of_day(now)),
            activity: Loaded::default(),
            context: Loaded::default(),
            tokens: Loaded::default(),
            tip,
            token_stats,
            disk: None,
            scroll: ScrollHandle::new(),
            collapsed: HashSet::new(),
            log_open: false,
            log_all: false,
            day_log_all: false,
            week_scroll: ScrollHandle::new(),
            week_opened: None,
            compaction_source: None,
            compactions_all: false,
            on_drawn: None,
            context_tasks_all: false,
        }
    }

    /// The route moved to another profile's analytics (or every profile's): its projects are its own.
    pub fn set_profile(&mut self, profile: Option<String>, cx: &mut Context<Self>) {
        if self.profile != profile {
            self.profile = profile;
            self.project = "all".into();
            cx.notify();
        }
    }

    fn now(&self, cx: &App) -> i64 {
        self.app.read(cx).now()
    }

    /// The range the tab shows.
    fn range(&self, cx: &App) -> Range {
        if matches!(self.tab, Tab::Report | Tab::Context | Tab::Tokens) {
            return preset_range(&self.preset, &self.custom, self.now(cx));
        }
        if self.cal_mode == CalMode::Week {
            let from = start_of_week(self.anchor);
            return Range {
                from,
                to: add_days(from, 7),
            };
        }
        // The whole grid, including the days of the neighbouring months it shows.
        let month = start_of_month(self.anchor);
        let from = start_of_week(month);
        Range {
            from,
            to: add_days(start_of_week(add_days(add_months(month, 1), -1)), 7),
        }
    }

    fn targets(&self, all: bool, cx: &App) -> Vec<Target> {
        let board = &self.app.read(cx).board;
        model::targets(board, if all { None } else { self.profile.as_deref() })
    }

    /// Reads `method` of each target (the payload `payload` makes), answering what each target answered and the errors.
    fn read<R: DeserializeOwned + 'static>(
        &self,
        method: &'static str,
        targets: Vec<Target>,
        payload: impl Fn(&Target) -> Value,
        cx: &App,
    ) -> impl std::future::Future<Output = (Vec<Answered<R>>, Vec<String>)> + 'static {
        let client = self.app.read(cx).client.clone();
        let calls: Vec<_> = targets
            .into_iter()
            .map(|t| {
                let call = client
                    .as_ref()
                    .map(|c| c.call(&t.host, method, payload(&t)));
                (t, call)
            })
            .collect();
        async move {
            let mut answered = vec![];
            let mut errors = vec![];
            for (target, call) in calls {
                let Some(call) = call else { continue };
                match call.await {
                    Ok(v) => match serde_json::from_value::<R>(v) {
                        Ok(report) => answered.push(Answered { target, report }),
                        Err(e) => errors.push(format!("{}: {e}", target.host_name)),
                    },
                    Err(e) => errors.push(format!("{}: {}", target.host_name, error_text(&e))),
                }
            }
            (answered, errors)
        }
    }

    /// Starts the shown tab's read when what it asks for has changed (or `again`).
    fn ensure_read(&mut self, again: bool, cx: &mut Context<Self>) {
        let range = self.range(cx);
        match self.tab {
            Tab::Report | Tab::Calendar => {
                let targets = self.targets(true, cx);
                let idle = self.rules.idle_min;
                let key = format!("{range:?}{targets:?}{idle}");
                if !again && self.activity.key.as_deref() == Some(&key) {
                    return;
                }
                let rules = self.rules;
                let read = self.read::<AnalyticsReport>(
                    "analytics.report",
                    targets,
                    move |t| {
                        json!({ "profile_id": t.profile_id, "from": iso_of(padded_from(range.from, &rules)), "to": iso_of(range.to) })
                    },
                    cx,
                );
                self.activity.seq += 1;
                let seq = self.activity.seq;
                self.activity.key = Some(key);
                self.activity.loading = true;
                self.activity._task = Some(cx.spawn(async move |this, cx| {
                    let (answered, errors) = read.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.activity.seq != seq {
                            return;
                        }
                        let now = this.now(cx);
                        this.activity.data = Some(Rc::new(model::activity_of(
                            range.from, range.to, &answered, errors, now,
                        )));
                        this.activity.loading = false;
                        cx.notify();
                    });
                }));
            }
            Tab::Context => {
                let targets = self.targets(false, cx);
                let key = format!("{range:?}{targets:?}");
                if !again && self.context.key.as_deref() == Some(&key) {
                    return;
                }
                let read = self.read::<ContextReport>(
                    "analytics.contextStats",
                    targets,
                    move |t| json!({ "profile_id": t.profile_id, "from": iso_of(range.from), "to": iso_of(range.to) }),
                    cx,
                );
                self.context.seq += 1;
                let seq = self.context.seq;
                self.context.key = Some(key);
                self.context.loading = true;
                self.context._task = Some(cx.spawn(async move |this, cx| {
                    let (answered, errors) = read.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.context.seq != seq {
                            return;
                        }
                        this.context.data = Some(Rc::new(context_data::context_of(
                            range.from, range.to, &answered, errors,
                        )));
                        this.context.loading = false;
                        cx.notify();
                    });
                }));
            }
            Tab::Tokens => {
                let targets = self.targets(false, cx);
                let key = format!("{range:?}{targets:?}");
                if !again && self.tokens.key.as_deref() == Some(&key) {
                    return;
                }
                let read = self.read::<TokenReport>(
                    "analytics.tokenStats",
                    targets,
                    move |t| json!({ "profile_id": t.profile_id, "from": iso_of(range.from), "to": iso_of(range.to) }),
                    cx,
                );
                self.tokens.seq += 1;
                let seq = self.tokens.seq;
                self.tokens.key = Some(key);
                self.tokens.loading = true;
                self.tokens._task = Some(cx.spawn(async move |this, cx| {
                    let (answered, errors) = read.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.tokens.seq != seq {
                            return;
                        }
                        this.tokens.data = Some(Rc::new(tokens_data::tokens_of(
                            range.from, range.to, &answered, errors,
                        )));
                        this.tokens.loading = false;
                        cx.notify();
                    });
                }));
            }
            Tab::Disk => {}
        }
    }

    /// Calls `f` once the shown tab's data is drawn.
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// Whether the shown tab has its data (the Disk tab reads its own).
    fn has_data(&self) -> bool {
        match self.tab {
            Tab::Context => self.context.data.is_some(),
            Tab::Tokens => self.tokens.data.is_some(),
            Tab::Disk => true,
            _ => self.activity.data.is_some(),
        }
    }

    fn loading(&self) -> bool {
        match self.tab {
            Tab::Context => self.context.loading,
            Tab::Tokens => self.tokens.loading,
            _ => self.activity.loading,
        }
    }

    /// The shown tab's data's errors and named projects.
    fn named_and_errors(&self) -> Option<(&model::Named, &[String])> {
        match self.tab {
            Tab::Context => self
                .context
                .data
                .as_ref()
                .map(|d| (&d.named, d.errors.as_slice())),
            Tab::Tokens => self
                .tokens
                .data
                .as_ref()
                .map(|d| (&d.named, d.errors.as_slice())),
            _ => self
                .activity
                .data
                .as_ref()
                .map(|d| (&d.named, d.errors.as_slice())),
        }
    }

    fn view(&self) -> Option<View> {
        let data = self.activity.data.as_ref()?;
        Some(model::view_of(
            data,
            &self.rules,
            self.profile.as_deref(),
            &self.project,
        ))
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        keep(self.app.read(cx), "ia.analytics.tab", &tab);
        cx.notify();
    }

    fn switch_cal(&mut self, m: CalMode, cx: &mut Context<Self>) {
        // Show the picked day in the new view.
        if let Some(s) = self.selected {
            self.anchor = s;
        }
        self.cal_mode = m;
        keep(self.app.read(cx), "ia.analytics.calMode", &m);
        cx.notify();
    }

    fn step(&mut self, n: i32, cx: &mut Context<Self>) {
        self.anchor = match self.cal_mode {
            CalMode::Week => add_days(self.anchor, 7 * n as i64),
            CalMode::Month => add_months(self.anchor, n),
        };
        self.selected = None;
        cx.notify();
    }

    pub(crate) fn select_day(&mut self, d: i64, cx: &mut Context<Self>) {
        self.selected = Some(d);
        self.day_log_all = false;
        cx.notify();
    }

    pub(crate) fn open_task(&self, id: &str, cx: &mut Context<Self>) {
        let route = Route::Task {
            task_id: id.to_string(),
        };
        self.app.update(cx, |a, cx| a.go(&route, cx));
    }

    fn export_csv(&self, cx: &mut Context<Self>) {
        let Some(v) = self.view() else { return };
        let range = self.range(cx);
        let name = format!(
            "prompt-activity-{}-to-{}.csv",
            day_key(range.from),
            day_key(range.to - 1)
        );
        let csv = model::to_csv(&v.data, &v.events, &v.spans, &v.runs);
        // The native app has no browser to save it: it asks where.
        if !crate::frames::download(cx, &name, "text/csv", &csv) {
            let home = std::env::home_dir().unwrap_or_default();
            let path = cx.prompt_for_new_path(&home, Some(&name));
            cx.background_spawn(async move {
                if let Ok(Ok(Some(path))) = path.await
                    && let Err(e) = std::fs::write(&path, csv)
                {
                    log::warn!("couldn't save {}: {e}", path.display());
                }
            })
            .detach();
        }
    }

    /// The custom range's two fields, made as it's first shown.
    fn dates(&mut self, window: &mut Window, cx: &mut Context<Self>) -> [Entity<DateField>; 2] {
        if let Some(d) = &self.dates {
            return d.clone();
        }
        let (from, to) = (self.custom.from.clone(), self.custom.to.clone());
        let fields = [
            cx.new(|cx| DateField::new("From", from, window, cx)),
            cx.new(|cx| DateField::new("To", to, window, cx)),
        ];
        for (i, f) in fields.iter().enumerate() {
            cx.subscribe(f, move |p, _, e: &date_field::Picked, cx| {
                let day = e.0.clone();
                if i == 0 {
                    p.custom.from = day;
                } else {
                    p.custom.to = day;
                }
                keep(p.app.read(cx), "ia.analytics.custom", &p.custom);
                cx.notify();
            })
            .detach();
        }
        self.dates = Some(fields.clone());
        fields
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let narrow = huntaway_widgets::narrow(window);
        let this = cx.entity().downgrade();
        let app = self.app.clone();
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                huntaway_a11y::Role::Banner,
            )))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(48.))
            .px(px(if narrow { 12. } else { 20. }))
            .border_b_1()
            .border_color(theme::line())
            .when(narrow, |d| {
                d.child(huntaway_widgets::controls::MenuButton::new(
                    move |_, _, cx| {
                        app.update(cx, |a, cx| {
                            a.drawer_open = true;
                            cx.notify();
                        })
                    },
                ))
            })
            .child(
                text(14., 21.)
                    .flex_none()
                    .semibold()
                    .child("Analytics")
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(1)).text("Analytics"),
                    ),
            )
            .child(
                segmented(
                    "analytics-tab",
                    TABS.iter()
                        .map(|(t, l)| (*t, SharedString::from(*l)))
                        .collect(),
                    &self.tab,
                    (10., 4.),
                    move |t, _, cx| {
                        let t = *t;
                        let _ = this.update(cx, |p, cx| p.set_tab(t, cx));
                    },
                )
                .child(window_controls::no_drag()),
            )
            .when(self.loading() && self.tab != Tab::Disk, |d| {
                d.child(
                    text(11.5, 17.25)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Loading…")),
                )
            })
            .children(window_controls::bar_end(20.))
    }

    fn profile_tabs(&self, names: &[String], window: &Window) -> Option<Div> {
        if names.len() < 2 {
            return None;
        }
        let narrow = huntaway_widgets::narrow(window);
        let app = self.app.clone();
        let items: Vec<(Option<String>, SharedString)> = std::iter::once((None, "All".into()))
            .chain(names.iter().map(|n| (Some(n.clone()), n.clone().into())))
            .collect();
        Some(
            div()
                .flex()
                .items_center()
                .border_b_1()
                .border_color(theme::line())
                .px(px(if narrow { 12. } else { 20. }))
                .py(px(8.))
                .child(
                    segmented_as(
                        "analytics-profile",
                        items,
                        &self.profile,
                        (10., 4.),
                        true,
                        move |p, _, cx| {
                            let route = Route::Analytics { profile: p.clone() };
                            app.update(cx, |a, cx| a.go(&route, cx));
                        },
                    )
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::TabList).name("Profile")),
                ),
        )
    }

    fn filters(&mut self, range: Range, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let ranged = matches!(self.tab, Tab::Report | Tab::Context | Tab::Tokens);
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(20.))
            .py(px(8.));
        if ranged {
            let t = this.clone();
            row = row.child(select_box(
                Select::new(
                    "analytics-preset",
                    self.preset.clone(),
                    model::PRESETS
                        .iter()
                        .map(|(id, l)| SelectOption::new(*id, *l))
                        .collect(),
                )
                .aria_label("Time range")
                .on_change(move |v, _, cx| {
                    let v = v.to_string();
                    let _ = t.update(cx, |p, cx| {
                        p.preset = v;
                        keep(p.app.read(cx), "ia.analytics.preset", &p.preset);
                        cx.notify();
                    });
                }),
            ));
            if self.preset == "custom" {
                let [from, to] = self.dates(window, cx);
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(theme::faint())
                        .child(from)
                        .child(huntaway_a11y::text("to"))
                        .child(to),
                );
            } else {
                row = row.child(
                    text(12., 18.)
                        .text_color(theme::faint())
                        .child(range_label(range)),
                );
            }
        } else {
            let t = this.clone();
            row = row.child(segmented(
                "analytics-cal",
                vec![
                    (CalMode::Month, "Month".into()),
                    (CalMode::Week, "Week".into()),
                ],
                &self.cal_mode,
                (8., 2.),
                move |m, _, cx| {
                    let m = *m;
                    let _ = t.update(cx, |p, cx| p.switch_cal(m, cx));
                },
            ));
            let (t1, t2, t3) = (this.clone(), this.clone(), this.clone());
            row = row
                .child(
                    IconButton::new("analytics-prev", Icon::ChevronLeft, 15.)
                        .title("Previous")
                        .on_click(move |_, _, cx| {
                            let _ = t1.update(cx, |p, cx| p.step(-1, cx));
                        }),
                )
                .child(
                    Button::new("analytics-today")
                        .small()
                        .ghost()
                        .label("Today")
                        .on_click(move |_, _, cx| {
                            let _ = t2.update(cx, |p, cx| {
                                let today = start_of_day(p.now(cx));
                                p.anchor = today;
                                p.selected = Some(today);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    IconButton::new("analytics-next", Icon::ChevronRight, 15.)
                        .title("Next")
                        .on_click(move |_, _, cx| {
                            let _ = t3.update(cx, |p, cx| p.step(1, cx));
                        }),
                )
                .child(text(13., 19.5).child(huntaway_a11y::text(
                    if self.cal_mode == CalMode::Month {
                        chart::month_year(self.anchor)
                    } else {
                        let from = start_of_week(self.anchor);
                        range_label(Range {
                            from,
                            to: add_days(from, 7),
                        })
                    },
                )));
        }
        // The projects of the shown tab's data, the profile's.
        let mut projects = vec![SelectOption::new("all", "All projects")];
        if let Some((named, _)) = self.named_and_errors() {
            projects.extend(
                named
                    .projects
                    .values()
                    .filter(|p| {
                        p.id != SCRATCH
                            && (self.profile.is_none()
                                || p.profile.as_deref() == self.profile.as_deref())
                    })
                    .map(|p| SelectOption::new(p.id.clone(), p.name.clone())),
            );
        }
        projects.push(SelectOption::new(SCRATCH, "In no project"));
        let t = this.clone();
        row = row.child(select_box(
            Select::new("analytics-project", self.project.clone(), projects)
                .aria_label("Project")
                .on_change(move |v, _, cx| {
                    let v = v.to_string();
                    let _ = t.update(cx, |p, cx| {
                        p.project = v;
                        cx.notify();
                    });
                }),
        ));
        let mut right = div().ml_auto().min_w_0().flex().items_center().gap(px(8.));
        if !matches!(self.tab, Tab::Context | Tab::Tokens) {
            let rule =
                |id: &'static str, label: &'static str, value: f64, choices: &[f64], idle: bool| {
                    let t = this.clone();
                    // On a phone the label wraps rather than the row running off the page (a `<label>`'s text).
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(theme::faint())
                        .child(div().min_w_0().child(huntaway_a11y::text(label)))
                        .child(select_box(
                            Select::new(
                                id,
                                format!("{value}"),
                                choices
                                    .iter()
                                    .map(|m| {
                                        SelectOption::new(format!("{m}"), hm((*m * 60_000.) as i64))
                                    })
                                    .collect(),
                            )
                            .on_change(move |v, _, cx| {
                                let n: f64 = v.parse().unwrap_or(0.);
                                let _ = t.update(cx, |p, cx| {
                                    if idle {
                                        p.rules.idle_min = n;
                                    } else {
                                        p.rules.lead_min = n;
                                    }
                                    keep(p.app.read(cx), "ia.analytics.rules", &p.rules);
                                    cx.notify();
                                });
                            }),
                        ))
                };
            right = right
                .child(rule(
                    "analytics-idle",
                    "Break after",
                    self.rules.idle_min,
                    &[10., 15., 30., 45., 60., 90., 120.],
                    true,
                ))
                .child(rule(
                    "analytics-lead",
                    "First prompt",
                    self.rules.lead_min,
                    &[0., 2., 5., 10., 15.],
                    false,
                ));
        }
        let t = this.clone();
        right = right.child(
            IconButton::new("analytics-refresh", Icon::RefreshCw, 14.)
                .title("Refresh")
                .on_click(move |_, _, cx| {
                    let _ = t.update(cx, |p, cx| p.ensure_read(true, cx));
                }),
        );
        if self.tab == Tab::Report {
            let t = this.clone();
            right = right.child(
                Button::new("analytics-csv")
                    .small()
                    .icon(Icon::Download, 13.)
                    .label("CSV")
                    .disabled(self.activity.data.is_none())
                    .title("Prompts, active and agent hours per day and task")
                    .on_click(move |_, _, cx| {
                        let _ = t.update(cx, |p, cx| p.export_csv(cx));
                    }),
            );
        }
        row.child(right)
    }

    fn notes(&self) -> String {
        match self.tab {
            Tab::Tokens => TOKENS_NOTE.to_string(),
            Tab::Context => CONTEXT_NOTE.to_string(),
            _ => format!(
                "Active time credits each prompt with the time since your previous prompt on any task{}, so reading an agent's output and writing the next prompt counts toward the task you prompted. Gaps over {} are breaks; the first prompt after one counts {}. Prompts are the messages you send, plus starting a task and moving it to Ready for merge. Agent time is how long agents ran, including reviews.",
                if self.profile.is_some() {
                    ", in any profile"
                } else {
                    ""
                },
                hm((self.rules.idle_min * 60_000.) as i64),
                hm((self.rules.lead_min * 60_000.) as i64),
            ),
        }
    }

    fn body(
        &mut self,
        range: Range,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = vec![];
        if let Some((_, errors)) = self.named_and_errors() {
            for e in errors {
                out.push(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::alpha(theme::tw::amber_500(), 0.25))
                        .bg(theme::alpha(theme::tw::amber_500(), 0.1))
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(12.5))
                        .text_color(theme::tw::amber_200())
                        .child(huntaway_a11y::text(e.clone()))
                        .into_any_element(),
                );
            }
        }
        match self.tab {
            Tab::Report => {
                if let Some(v) = self.view() {
                    out.extend(report::report(self, &v, window, cx));
                }
            }
            Tab::Calendar => {
                if let Some(v) = self.view() {
                    out.extend(calendar::calendar(self, &v, range, window, cx));
                }
            }
            Tab::Context => {
                if let Some(d) = self.context.data.clone() {
                    out.extend(context::context(self, &d, window, cx));
                }
            }
            Tab::Tokens => {
                let data = self.tokens.data.clone();
                let project = self.project.clone();
                self.token_stats
                    .update(cx, |t, cx| t.set_data(data, project, cx));
                if self.tokens.data.is_some() {
                    out.push(self.token_stats.clone().into_any_element());
                }
            }
            Tab::Disk => {}
        }
        out.push(
            div()
                .text_size(px(11.5))
                .line_height(px(11.5 * 1.625))
                .text_color(theme::faint())
                .child(self.notes())
                .into_any_element(),
        );
        out
    }
}

const TOKENS_NOTE: &str = "Tokens are counted from each agent run's output once it ends, for the model that used them (subagents' included), and go to the day the run started. A review or summary thread's tokens count towards the task it's for. Tokens are uncached input, cache reads and writes, and output. Cost is what Claude Code reports; Codex and ACP agents don't say. Runs from before this version are counted from the output the board still keeps (two weeks of it); older runs show only what they cost, marked *. Reviews count each reviewer's verdict in a round once. A task's first round and its rounds of fixes are all of its rounds, those outside the range too, for the tasks reviewed in it; a round found issues if any of its reviewers did. Minor issues are listed by reviews from this version on; earlier ones count as noting minor issues when their summary mentions some. Follow-ups are tasks the reviewed task's agent created after such a review. The cache hit rate is the share of the input fed to models (uncached input, cache reads and writes) that was read from the prompt cache; a thread under 85% on 1M or more is flagged, as its cache was written or missed more than read. Which cache writes went to (1 hour or 5 minutes) is kept from this version on, for Claude: older runs' are unknown, and Codex and ACP agents don't say. What the cache saved isn't shown, as the board doesn't keep models' prices (Claude Code reports only the cost).";

const CONTEXT_NOTE: &str = "A turn's context is what its agent's session held when the turn ended, which the next prompt starts from: the system prompt, tools and the conversation so far. Compactions are Idle (the board's, after a session sat idle for a while), /compact (sent by someone) and the agent's own (as its context filled up). Turn sizes are recorded from this version on; compactions go back further, from what threads show.";

/// "Nov 21, 2026 – Nov 27, 2026", or one day.
pub fn range_label(r: Range) -> String {
    let last = add_days(r.to, -1);
    if r.from == last {
        chart::day_month_year(r.from)
    } else {
        format!(
            "{} – {}",
            chart::day_month_year(r.from),
            chart::day_month_year(last)
        )
    }
}

impl Render for Analytics {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.app.read(cx).board.clone();
        let names = huntaway_client::page::profile_names(&board);
        // A profile that isn't on the board (renamed, removed or mistyped): every profile's.
        if let Some(p) = &self.profile
            && board.loaded
            && !names.contains(p)
        {
            let app = self.app.clone();
            cx.defer(move |cx| {
                app.update(cx, |a, cx| {
                    let url = huntaway_client::route::href(&Route::Analytics { profile: None });
                    a.router.navigate(&url, true);
                    cx.notify();
                })
            });
        }
        self.ensure_read(false, cx);
        if !self.loading()
            && self.has_data()
            && let Some(drawn) = self.on_drawn.take()
        {
            window.on_next_frame(move |_, _| drawn());
        }
        let range = self.range(cx);
        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.header(window, cx))
            .children(self.profile_tabs(&names, window));
        let root = if self.tab == Tab::Disk {
            let profile = self.profile.clone();
            let disk = match &self.disk {
                Some((p, d)) if *p == profile => d.clone(),
                _ => {
                    let app = self.app.clone();
                    let p = profile.clone();
                    let d = cx.new(|cx| disk::DiskUsage::new(app, p, cx));
                    self.disk = Some((profile, d.clone()));
                    d
                }
            };
            root.child(div().flex_1().min_h_0().child(disk))
        } else {
            let body = self.body(range, window, cx);
            root.child(self.filters(range, window, cx)).child(
                div()
                    .id("analytics-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .mx_auto()
                            .max_w(px(1152.))
                            .flex()
                            .flex_col()
                            .gap(px(24.))
                            .p(px(24.))
                            .children(body),
                    )
                    .a11y(huntaway_a11y::handle_scroller(&self.scroll).key("analytics-body")),
            )
        };
        root.child(self.tip.clone())
    }
}
