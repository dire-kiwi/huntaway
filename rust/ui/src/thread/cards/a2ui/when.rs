//! An interactive reply's DateTimeInput (`<input type="date">`, `time` or `datetime-local`): its value typed as the
//! browser's own inputs have it (`2026-01-06`, `14:05`, `2026-01-06T14:05`; half typed is none), or picked behind its
//! button from a month and the hours and minutes. Days outside its `min` and `max` can't be picked.

use chrono::{Datelike as _, Local, Months, NaiveDate, NaiveTime, Timelike as _};
use gpui::{Anchor, AnyElement, Context, KeyDownEvent, Window, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputStyle, TextInput};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::popover::{Measured, float, menu_panel};
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon, tooltip};
use serde_json::{Map, Value, json};

use super::{Holds, ThreadView, id, t};

/// What a field's value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Date,
    Time,
    Both,
}

impl Kind {
    pub fn of(props: &Map<String, Value>) -> Kind {
        let date = props.get("enableDate").and_then(Value::as_bool) != Some(false);
        let time = props.get("enableTime").and_then(Value::as_bool) == Some(true);
        match (date, time) {
            (true, true) => Kind::Both,
            (false, true) => Kind::Time,
            _ => Kind::Date,
        }
    }

    /// What the field shows for a value (dates.ts' `forInput`).
    pub fn for_input(self, value: &str) -> String {
        let at = value.find('T');
        let take = |s: &str, n: usize| s.chars().take(n).collect::<String>();
        match (self, at) {
            (Kind::Time, _) => take(at.map_or(value, |i| &value[i + 1..]), 5),
            (Kind::Date, _) => take(value, 10),
            (Kind::Both, None) if value.is_empty() => String::new(),
            (Kind::Both, None) => format!("{}T00:00", take(value, 10)),
            (Kind::Both, Some(_)) => take(value, 16),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Kind::Date => "yyyy-mm-dd",
            Kind::Time => "hh:mm",
            Kind::Both => "yyyy-mm-ddThh:mm",
        }
    }

    /// The day and time `text` names, as far as it does.
    fn parts(self, text: &str) -> (Option<NaiveDate>, Option<NaiveTime>) {
        let text = text.trim();
        let (day, time) = match self {
            Kind::Date => (text, ""),
            Kind::Time => ("", text),
            Kind::Both => text.split_once(['T', ' ']).unwrap_or((text, "")),
        };
        let exact = |s: &str, n: usize| s.len() == n;
        (
            Some(day)
                .filter(|d| exact(d, 10))
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
            Some(time)
                .filter(|t| exact(t, 5))
                .and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok()),
        )
    }

    fn write(self, day: Option<NaiveDate>, time: Option<NaiveTime>) -> Option<String> {
        let day = day.map(|d| d.format("%Y-%m-%d").to_string());
        let time = time.map(|t| t.format("%H:%M").to_string());
        match self {
            Kind::Date => day,
            Kind::Time => time,
            Kind::Both => Some(format!("{}T{}", day?, time?)),
        }
    }

    /// The value what's typed is: nothing until it's a whole one.
    pub fn typed(self, text: &str) -> String {
        let (day, time) = self.parts(text);
        self.write(day, time).unwrap_or_default()
    }

    /// `value` on another day, at the time it has (midnight, if it has none).
    fn on_day(self, value: &str, day: NaiveDate) -> String {
        let time = self.parts(value).1.unwrap_or_default();
        self.write(Some(day), Some(time)).unwrap_or_default()
    }

    /// `value` with another hour or minute, on the day it has (`today`, if it has none).
    fn at(self, value: &str, hour: Option<u32>, minute: Option<u32>, today: NaiveDate) -> String {
        let (day, time) = self.parts(value);
        let was = time.unwrap_or_default();
        let time = NaiveTime::from_hms_opt(
            hour.unwrap_or_else(|| was.hour()),
            minute.unwrap_or_else(|| was.minute()),
            0,
        );
        self.write(Some(day.unwrap_or(today)), time)
            .unwrap_or_default()
    }
}

/// The picker open: its field, the first of the month it shows, and where its hours and minutes are scrolled.
pub(super) struct Picker {
    name: String,
    month: NaiveDate,
    hours: gpui::ScrollHandle,
    minutes: gpui::ScrollHandle,
}

/// A field as it's drawn.
struct Field<'a> {
    name: &'a str,
    sid: &'a str,
    path: Option<String>,
    kind: Kind,
    value: String,
    min: Option<NaiveDate>,
    max: Option<NaiveDate>,
}

fn first_of(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
}

/// The days a month's page shows: whole weeks from a Sunday.
fn page(month: NaiveDate) -> Vec<NaiveDate> {
    let before = u64::from(month.weekday().num_days_from_sunday());
    let from = month
        .checked_sub_days(chrono::Days::new(before))
        .unwrap_or(month);
    let next = month.checked_add_months(Months::new(1)).unwrap_or(month);
    let days: Vec<NaiveDate> = from.iter_days().take(42).collect();
    let weeks = days.chunks(7).take_while(|w| w[0] < next).count();
    days[..weeks * 7].to_vec()
}

impl ThreadView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn a2ui_when(
        &mut self,
        name: &str,
        sid: &str,
        path: Option<String>,
        kind: Kind,
        props: [String; 3],
        label: String,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let [value, min, max] = props;
        let value = kind.for_input(&value);
        let input = self.a2ui_input(
            name,
            sid,
            path.clone(),
            Holds::When(kind),
            &value,
            locked,
            window,
            cx,
            move |w, cx| {
                let mut style = InputStyle::field();
                style.padding.right = px(30.);
                TextInput::new(w, cx)
                    .with_style(style)
                    .with_placeholder(kind.hint())
                    .with_label(label)
            },
        );
        let day = |v: &str| Kind::Date.parts(&Kind::Date.for_input(v)).0;
        let field = Field {
            name,
            sid,
            path,
            kind,
            min: day(&min),
            max: day(&max),
            value,
        };
        let at = self
            .cards
            .a2ui
            .when_at
            .entry(name.to_owned())
            .or_default()
            .clone();
        if locked
            && self
                .cards
                .a2ui
                .picker
                .as_ref()
                .is_some_and(|p| p.name == name)
        {
            self.cards.a2ui.picker = None;
        }
        let open = self
            .cards
            .a2ui
            .picker
            .as_ref()
            .is_some_and(|p| p.name == name);
        let panel = at.get().filter(|_| open).map(|b| {
            let panel = self.when_panel(&field, &at, cx);
            float(
                b,
                Anchor::BottomLeft,
                Anchor::TopLeft,
                (0., 4.),
                8.,
                3,
                panel,
            )
        });
        let title = match kind {
            Kind::Date => "Show date picker",
            Kind::Time => "Show time picker",
            Kind::Both => "Show local date and time picker",
        };
        let (what, start) = (name.to_owned(), kind.parts(&field.value));
        div()
            .relative()
            .capture_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| {
                if open && e.keystroke.key == "escape" {
                    v.cards.a2ui.picker = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(at.measure())
            .child(input)
            .child(
                div()
                    .id(id(format!("{name}:open")))
                    .absolute()
                    .right(px(8.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .when(!locked, |d| {
                        d.cursor_pointer()
                            .tooltip(tooltip::text(title))
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.open_picker(&what, start, open, window, cx)
                            }))
                    })
                    .child(icon(
                        if kind == Kind::Time {
                            Icon::Clock
                        } else {
                            Icon::Calendar
                        },
                        13.,
                        theme::muted(),
                    ))
                    .a11y(Node::new(Role::Button).name(title).expanded(open)),
            )
            .children(panel)
            .into_any_element()
    }

    fn open_picker(
        &mut self,
        name: &str,
        (day, time): (Option<NaiveDate>, Option<NaiveTime>),
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The keyboard is the field's, so Escape closes it.
        if let Some(input) = self.cards.inputs.get(name).cloned() {
            input.update(cx, |i, cx| i.focus(window, cx));
        }
        self.cards.a2ui.picker = (!open).then(|| {
            let time = time.unwrap_or_default();
            let picker = Picker {
                name: name.to_owned(),
                month: first_of(day.unwrap_or_else(|| Local::now().date_naive())),
                hours: gpui::ScrollHandle::new(),
                minutes: gpui::ScrollHandle::new(),
            };
            picker.hours.scroll_to_item(time.hour() as usize);
            picker.minutes.scroll_to_item(time.minute() as usize);
            picker
        });
        cx.notify();
    }

    /// A value picked: into the field and the data. `close`: that's all there is to pick.
    fn picked(
        &mut self,
        name: &str,
        to: &(String, Option<String>),
        value: &str,
        close: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self.cards.inputs.get(name).cloned() {
            input.update(cx, |i, cx| i.set_text(value, cx));
        }
        if let (sid, Some(path)) = to {
            self.a2ui_set(sid, path, json!(value), cx);
        }
        if close {
            self.cards.a2ui.picker = None;
        }
        cx.notify();
    }

    fn when_panel(&self, f: &Field, at: &Measured, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.cards.a2ui.picker else {
            return div().into_any_element();
        };
        let at = at.clone();
        menu_panel()
            .id("when-picker")
            .occlude()
            .p(px(8.))
            .flex_row()
            .gap(px(8.))
            // A press on the field isn't outside: its button closes it itself.
            .on_mouse_down_out(cx.listener(move |v, e: &gpui::MouseDownEvent, _, cx| {
                if !at.get().is_some_and(|b| b.contains(&e.position)) {
                    v.cards.a2ui.picker = None;
                    cx.notify();
                }
            }))
            .when(f.kind != Kind::Time, |d| d.child(self.month(f, picker, cx)))
            .when(f.kind != Kind::Date, |d| {
                d.child(self.times(f, "hour", 24, &picker.hours, cx))
                    .child(self.times(f, "minute", 60, &picker.minutes, cx))
            })
            .a11y(Node::new(Role::Dialog).name("Pick a time"))
            .into_any_element()
    }

    fn month(&self, f: &Field, picker: &Picker, cx: &mut Context<Self>) -> AnyElement {
        let month = picker.month;
        let (picked, today) = (f.kind.parts(&f.value).0, Local::now().date_naive());
        let to = (f.sid.to_owned(), f.path.clone());
        let step = |to: Option<NaiveDate>| {
            cx.listener(move |v, _: &gpui::ClickEvent, _, cx| {
                if let (Some(p), Some(to)) = (v.cards.a2ui.picker.as_mut(), to) {
                    p.month = to;
                    cx.notify();
                }
            })
        };
        let cell = || {
            t(12., 18.)
                .flex()
                .size(px(28.))
                .items_center()
                .justify_center()
                .rounded(px(6.))
        };
        let weeks = page(month)
            .chunks(7)
            .map(|week| {
                div().flex().children(week.iter().map(|&day| {
                    let on = picked == Some(day);
                    let can = f.min.is_none_or(|m| day >= m) && f.max.is_none_or(|m| day <= m);
                    let key = day.format("%Y-%m-%d").to_string();
                    let (name, to) = (f.name.to_owned(), to.clone());
                    let (value, close) = (f.kind.on_day(&f.value, day), f.kind == Kind::Date);
                    cell()
                        .id(id(format!("day:{key}")))
                        .text_color(if can && first_of(day) == month {
                            theme::fg()
                        } else {
                            theme::faint()
                        })
                        .when(today == day, |d| {
                            d.border_1().border_color(theme::line_strong())
                        })
                        .when(!can, |d| d.opacity(0.4))
                        .when(on, |d| d.bg(theme::accent_strong()))
                        .when(can, |d| {
                            d.cursor_pointer()
                                .when(!on, |d| d.hover(|s| s.bg(theme::raised())))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.picked(&name, &to, &value, close, cx)
                                }))
                        })
                        .child(day.day().to_string())
                        .a11y(
                            Node::new(Role::Button)
                                .name(key)
                                .pressed(on)
                                .disabled(!can)
                                .text(day.day().to_string()),
                        )
                }))
            })
            .collect::<Vec<_>>();
        let foot = |what: &'static str, value: String, close: bool| {
            let (name, to) = (f.name.to_owned(), to.clone());
            t(12., 18.)
                .id(what)
                .rounded(px(4.))
                .px(px(6.))
                .py(px(2.))
                .cursor_pointer()
                .text_color(theme::muted())
                .hover(|s| s.text_color(theme::fg()))
                .on_click(cx.listener(move |v, _, _, cx| v.picked(&name, &to, &value, close, cx)))
                .child(huntaway_a11y::text(what))
                .a11y(Node::new(Role::Button))
        };
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .pb(px(4.))
                    .child(
                        t(12.5, 18.75)
                            .flex_1()
                            .px(px(6.))
                            .child(huntaway_a11y::text(month.format("%B %Y").to_string())),
                    )
                    .child(
                        IconButton::new("when-previous", Icon::ChevronLeft, 14.)
                            .title("Previous month")
                            .on_click(step(month.checked_sub_months(Months::new(1)))),
                    )
                    .child(
                        IconButton::new("when-next", Icon::ChevronRight, 14.)
                            .title("Next month")
                            .on_click(step(month.checked_add_months(Months::new(1)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .text_color(theme::faint())
                    .children(["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"].map(|d| cell().child(d))),
            )
            .children(weeks)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(px(4.))
                    .child(foot("Clear", String::new(), true))
                    .child(foot(
                        "Today",
                        f.kind.on_day(&f.value, today),
                        f.kind == Kind::Date,
                    )),
            )
            .into_any_element()
    }

    /// The hours, or the minutes, to pick from.
    fn times(
        &self,
        f: &Field,
        what: &'static str,
        count: u32,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let time = f.kind.parts(&f.value).1;
        let hour = what == "hour";
        let today = Local::now().date_naive();
        let to = (f.sid.to_owned(), f.path.clone());
        let on = time.map(|t| if hour { t.hour() } else { t.minute() });
        div()
            .id(what)
            .h(px(228.))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children((0..count).map(|n| {
                let picked = on == Some(n);
                let value = f
                    .kind
                    .at(&f.value, hour.then_some(n), (!hour).then_some(n), today);
                let (name, to) = (f.name.to_owned(), to.clone());
                t(12., 18.)
                    .id(id(format!("{what}:{n}")))
                    .flex()
                    .flex_none()
                    .h(px(28.))
                    .w(px(36.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .map(|d| {
                        if picked {
                            d.bg(theme::accent_strong())
                        } else {
                            d.hover(|s| s.bg(theme::raised()))
                        }
                    })
                    .on_click(
                        cx.listener(move |v, _, _, cx| v.picked(&name, &to, &value, false, cx)),
                    )
                    .child(format!("{n:02}"))
                    .a11y(
                        Node::new(Role::Button)
                            .name(format!("{what} {n:02}"))
                            .pressed(picked)
                            .text(format!("{n:02}")),
                    )
            }))
            .a11y(huntaway_a11y::handle_scroller(scroll).key(what))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn shows_a_value_as_the_input_takes_it() {
        assert_eq!(Kind::Date.for_input("2026-03-14T00:00:00Z"), "2026-03-14");
        assert_eq!(Kind::Time.for_input("2026-03-14T09:30:00Z"), "09:30");
        assert_eq!(Kind::Both.for_input("2026-03-14"), "2026-03-14T00:00");
        assert_eq!(Kind::Both.for_input(""), "");
    }

    #[test]
    fn half_a_date_is_none() {
        assert_eq!(Kind::Date.typed("2026-03-14"), "2026-03-14");
        assert_eq!(Kind::Date.typed("2026-03-1"), "");
        assert_eq!(Kind::Date.typed("2026-02-30"), "");
        assert_eq!(Kind::Time.typed("25:00"), "");
        assert_eq!(Kind::Both.typed("2026-03-14"), "");
        assert_eq!(Kind::Both.typed("2026-03-14 09:30"), "2026-03-14T09:30");
    }

    #[test]
    fn picks_a_day_and_a_time() {
        let d = day("2026-03-20");
        assert_eq!(Kind::Date.on_day("", d), "2026-03-20");
        assert_eq!(Kind::Both.on_day("2026-03-14T09:30", d), "2026-03-20T09:30");
        assert_eq!(Kind::Both.on_day("", d), "2026-03-20T00:00");
        assert_eq!(Kind::Time.at("09:30", Some(14), None, d), "14:30");
        assert_eq!(Kind::Both.at("", None, Some(5), d), "2026-03-20T00:05");
    }

    #[test]
    fn a_months_page_is_whole_weeks() {
        let p = page(day("2026-03-01"));
        assert_eq!((p[0], p.len()), (day("2026-03-01"), 35));
        let p = page(day("2026-02-01"));
        assert_eq!((p[0], p.len()), (day("2026-02-01"), 28));
        let p = page(day("2026-08-01"));
        assert_eq!((p[0], p.len()), (day("2026-07-26"), 42));
    }
}
