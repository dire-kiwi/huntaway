//! How full the agent's context is (apps/web/src/components/task/Context.tsx).

use huntaway_client::logic::context::{Part, percent, tokens};
use huntaway_client::model::{Context, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, col, el, row, text};

use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

fn ink(part: Part) -> Color {
    match part {
        Part::Used => theme::accent(),
        Part::Free => theme::hover(),
        Part::Buffer => theme::fg().alpha(0.22),
    }
}

/// The header's bar and share, which opens what they are of.
pub fn pill(s: &State, t: &TaskRef, task: &Task) -> Option<El> {
    let ctx = task.context.as_ref()?;
    let full = ctx.nearly_full();
    let loud = theme::status(Status::NeedsAttention);
    let bar = ctx.max_tokens.filter(|max| *max > 0).map(|max| {
        let share = (ctx.tokens as f32 / max as f32).clamp(0.0, 1.0);
        let fill = el().h_full().w(36.0 * share).radius(2.0).fill(if full { loud } else { theme::accent() });
        row().w(36.0).h(4.0).radius(2.0).fill(theme::fg().alpha(0.1)).child(fill)
    });
    let said = ctx.max_tokens.map_or_else(|| tokens(ctx.tokens), |max| percent(ctx.tokens, max));
    let who = t.clone();
    Some(
        ui::tap("task/context", "Context")
            .h(26.0)
            .px(8.0)
            .gap(6.0)
            .radius(6.0)
            .border(1.0, theme::line())
            .hover(theme::hover())
            .help(ctx.title(s.now))
            .child(text("Context").font(type_::SMALL).color(theme::muted()))
            .children(bar)
            .child(text(said).font(type_::SMALL).color(if full { loud } else { theme::faint() }))
            .on_press(move |s: &mut State| s.over = Some(Over::Context(who.clone()))),
    )
}

/// The context by what is in it.
pub fn view(s: &State, t: &TaskRef) -> Option<El> {
    const WIDTH: f32 = 560.0;
    let ctx: &Context = s.task(t)?.context.as_ref()?;
    let max = ctx.max_tokens.filter(|max| *max > 0);
    let big = max.map_or_else(|| tokens(ctx.tokens), |max| percent(ctx.tokens, max));
    let of = max.map_or_else(|| "tokens".into(), |max| format!("{} of {} tokens", tokens(ctx.tokens), tokens(max)));
    let head = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(big).font(TextStyle::new(22.0, 600.0)).color(theme::fg()))
        .child(text(of).font(type_::NAV).color(theme::muted()).w(0.0).grow(1.0))
        .children(ctx.model.as_ref().map(|m| text(m.clone()).font(type_::KEY).color(theme::faint())));
    let parts = ctx.parts();
    let inside = WIDTH - 40.0;
    let bar = max.map(|max| {
        let one = |(part, n): &(Part, u64)| el().h_full().w((inside - 4.0) * (*n as f32 / max as f32)).min_w(3.0).fill(ink(*part));
        row().w_full().h(14.0).gap(2.0).radius(4.0).clip_rounded(4.0).children(parts.iter().filter(|(_, n)| *n > 0).map(one))
    });
    let none =
        ui::prose("There's no breakdown yet: Claude Code's agents send one at the end of each turn, Codex's and ACP's only the total.").font(type_::SMALL);
    let line = |(part, n): &(Part, u64)| {
        let share = max.map_or_else(String::new, |max| percent(*n, max));
        let number = |said: String| text(said).font(type_::NAV).color(theme::muted()).w(70.0).align(rune::Align::End);
        let shape = row()
            .key(part.name())
            .w_full()
            .h(28.0)
            .items_center()
            .gap(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
            .child(el().size(10.0, 10.0).radius(2.0).fill(ink(*part)).border(1.0, theme::fg().alpha(0.15)))
            .child(text(part.name()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0))
            .child(number(tokens(*n)))
            .child(number(share));
        if *part == Part::Buffer { shape.help("Kept free: the session compacts when it fills up to here") } else { shape }
    };
    let body = vec![head].into_iter().chain(bar).chain([none, col().w_full().children(parts.iter().map(line))]).collect();
    let foot = row().w_full().justify_end().child(ui::button("context/close", "Close", Kind::Ghost, Look::default()).autofocus().on_press(State::close_over));
    Some(ui::dialog("context", "Context usage", WIDTH, body, foot, State::close_over))
}
