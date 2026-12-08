//! A day's field (`<input type="date">`), as the custom range's are: the day as Chromium shows it in en-US
//! (`12/01/2026`), typed over (so, or as `2026-12-01`), and a month to pick it from behind its calendar.

use gpui::{
    Anchor, AnyElement, Context, Entity, EventEmitter, IntoElement, KeyDownEvent, ParentElement,
    Render, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::popover::{Measured, float, menu_panel};
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};

use super::model::{
    add_days, add_months, day_key, parse_day, parts_of, start_of_month, start_of_week,
};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A day (`2026-12-01`) as the field shows it.
fn shown(day: &str) -> String {
    let p = parts_of(parse_day(day));
    format!("{:02}/{:02}/{}", p.month, p.day, p.year)
}

/// What's typed as a day (`2026-12-01`): `12/1/2026` or `2026-12-01`; None while it names none.
fn typed(text: &str) -> Option<String> {
    let t = text.trim();
    let (y, m, d) = if let Some((m, rest)) = t.split_once('/') {
        let (d, y) = rest.split_once('/')?;
        (y, m, d)
    } else {
        let (y, rest) = t.split_once('-')?;
        let (m, d) = rest.split_once('-')?;
        (y, m, d)
    };
    // A year half typed isn't one yet.
    if y.len() != 4 {
        return None;
    }
    chrono::NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)
        .map(|d| d.format("%Y-%m-%d").to_string())
}

/// The field's day is now this one.
pub struct Picked(pub String);

pub struct DateField {
    day: String,
    input: Entity<TextInput>,
    /// The month shown, while it's open.
    month: Option<i64>,
    at: Measured,
}

impl EventEmitter<Picked> for DateField {}

impl DateField {
    pub fn new(
        label: &'static str,
        day: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_size = px(12.5);
            style.line_height = px(18.75);
            style.height = Some(px(28.));
            style.padding.left = px(6.);
            style.padding.right = px(26.);
            TextInput::new(window, cx)
                .with_style(style)
                .with_text(&shown(&day))
                .with_placeholder("mm/dd/yyyy")
                .with_a11y_attr("data-type", "date")
                .with_title(label)
        });
        cx.subscribe(&input, |f, input, e: &InputEvent, cx| match e {
            InputEvent::Changed => {
                if let Some(day) = typed(&input.read(cx).text()) {
                    f.set(day, cx);
                }
            }
            // Left as the day it has, whatever was typed.
            InputEvent::Blurred => {
                let text = shown(&f.day);
                input.update(cx, |i, cx| i.set_text(&text, cx));
            }
            _ => {}
        })
        .detach();
        Self {
            day,
            input,
            month: None,
            at: Measured::default(),
        }
    }

    fn set(&mut self, day: String, cx: &mut Context<Self>) {
        if day != self.day {
            self.day = day.clone();
            cx.emit(Picked(day));
            cx.notify();
        }
    }

    fn pick(&mut self, day: String, cx: &mut Context<Self>) {
        self.month = None;
        let text = shown(&day);
        self.input.update(cx, |i, cx| i.set_text(&text, cx));
        self.set(day, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.month = None;
        cx.notify();
    }

    fn step(&mut self, n: i32, cx: &mut Context<Self>) {
        self.month = self.month.map(|m| add_months(m, n));
        cx.notify();
    }

    fn calendar(&self, month: i64, cx: &mut Context<Self>) -> AnyElement {
        let p = parts_of(month);
        let first = start_of_week(month);
        let cell = || {
            div()
                .flex()
                .size(px(28.))
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_size(px(12.))
        };
        let mut rows = vec![
            div()
                .flex()
                .text_color(theme::faint())
                .children(["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(|d| cell().child(d))),
        ];
        for week in 0..6 {
            rows.push(div().flex().children((0..7).map(|i| {
                let t = add_days(first, week * 7 + i);
                let (day, of) = (day_key(t), parts_of(t));
                let on = day == self.day;
                cell()
                    .id(SharedString::from(day.clone()))
                    .cursor_pointer()
                    .text_color(if of.month == p.month {
                        theme::fg()
                    } else {
                        theme::faint()
                    })
                    .map(|d| {
                        if on {
                            d.bg(theme::accent_strong())
                        } else {
                            d.hover(|s| s.bg(theme::raised()))
                        }
                    })
                    .child(of.day.to_string())
                    .on_click({
                        let day = day.clone();
                        cx.listener(move |f, _, _, cx| f.pick(day.clone(), cx))
                    })
                    .a11y(
                        Node::new(Role::Button)
                            .name(day)
                            .pressed(on)
                            .text(of.day.to_string()),
                    )
            })));
        }
        menu_panel()
            .id("date-calendar")
            .occlude()
            .p(px(8.))
            // A press on the field isn't outside: its calendar button closes it itself.
            .on_mouse_down_out(cx.listener(|f, e: &gpui::MouseDownEvent, _, cx| {
                if !f.at.get().is_some_and(|b| b.contains(&e.position)) {
                    f.close(cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .pb(px(4.))
                    .child(div().flex_1().px(px(6.)).text_size(px(12.5)).child(
                        huntaway_a11y::text(format!("{} {}", MONTHS[p.month as usize - 1], p.year)),
                    ))
                    .child(
                        IconButton::new("date-previous", Icon::ChevronLeft, 14.)
                            .title("Previous month")
                            .on_click(cx.listener(|f, _, _, cx| f.step(-1, cx))),
                    )
                    .child(
                        IconButton::new("date-next", Icon::ChevronRight, 14.)
                            .title("Next month")
                            .on_click(cx.listener(|f, _, _, cx| f.step(1, cx))),
                    ),
            )
            .children(rows)
            .into_any_element()
    }
}

impl Render for DateField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let calendar = self.month.zip(self.at.get()).map(|(month, at)| {
            float(
                at,
                Anchor::BottomLeft,
                Anchor::TopLeft,
                (0., 4.),
                8.,
                3,
                self.calendar(month, cx),
            )
            .into_any_element()
        });
        div()
            .relative()
            .w(px(120.5))
            .capture_key_down(cx.listener(|f, e: &KeyDownEvent, _, cx| {
                if f.month.is_some() && e.keystroke.key == "escape" {
                    f.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.at.measure())
            .child(self.input.clone())
            .child(
                div()
                    .id("date-open")
                    .absolute()
                    .right(px(9.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(icon(Icon::Calendar, 12., theme::fg()))
                    .on_click(cx.listener(|f, _, window, cx| {
                        f.input.update(cx, |i, cx| i.focus(window, cx));
                        f.month = match f.month {
                            Some(_) => None,
                            None => Some(start_of_month(parse_day(&f.day))),
                        };
                        cx.notify();
                    }))
                    .a11y(Node::new(Role::Button).name("Show the calendar")),
            )
            .children(calendar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_read_as_typed() {
        assert_eq!(typed("12/1/2026").as_deref(), Some("2026-12-01"));
        assert_eq!(typed(" 2026-12-01 ").as_deref(), Some("2026-12-01"));
        assert_eq!(typed("12/01/20"), None, "a year half typed");
        assert_eq!(typed("02/30/2026"), None);
        assert_eq!(typed(""), None);
        assert_eq!(shown("2026-12-01"), "12/01/2026");
    }
}
