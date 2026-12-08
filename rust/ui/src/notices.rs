//! What the board says over every page (App.tsx): the bar for a request that failed with nobody to catch it
//! (layout/UnhandledErrors.tsx), the sidebar's "New version · Reload" (settings/Server.tsx's `ReloadButton`, uiVersion.ts)
//! and a read-only rehearsal's strip (layout/RehearsalBanner.tsx).
//!
//! The page's own side is the web build's (rust/web's `hooks`): the rejections nobody caught, and the build it loaded
//! and the one its host serves now. Natively there is no served page, so no Reload.

use std::rc::Rc;
use std::time::Duration;

use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{AnyElement, App, Entity, Global, IntoElement, Task, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::session::SessionView;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};

use crate::app::AppState;

/// How long the bar says it (`UnhandledErrors`' "10 seconds").
const SHOWN: Duration = Duration::from_secs(10);
/// How often an open page looks at what its host serves (uiVersion.ts).
const LOOK_EVERY: Duration = Duration::from_secs(5 * 60);

/// What the bar says now, and what takes it away.
struct Unhandled {
    text: String,
    _gone: Task<()>,
}

impl Global for Unhandled {}

/// What the bar says of a failure with this tag and message; None for one it leaves alone (Unauthorized signs out
/// instead).
fn failure_text(tag: &str, message: &str) -> Option<String> {
    match tag {
        "Unauthorized" => None,
        // The connection's own failure: the server didn't answer.
        "RpcClientError" => Some("Couldn't reach the server".into()),
        _ if message.is_empty() => Some(format!("The request failed ({tag})")),
        _ => Some(message.into()),
    }
}

/// A request failed with the tagged error `tag` and nobody caught it: the bar at the bottom of the window says so for a
/// while, rather than leaving the page looking as if it worked. Whether it's shown.
pub fn unhandled(tag: &str, message: &str, cx: &mut App) -> bool {
    let Some(text) = failure_text(tag, message) else {
        return false;
    };
    let gone = cx.spawn(async move |cx| {
        cx.background_executor().timer(SHOWN).await;
        cx.update(dismiss);
    });
    cx.set_global(Unhandled { text, _gone: gone });
    cx.refresh_windows();
    true
}

fn dismiss(cx: &mut App) {
    if cx.has_global::<Unhandled>() {
        // Kept until it's out of the global: the task that calls this may be its own.
        let was = cx.remove_global::<Unhandled>();
        cx.defer(move |_| drop(was));
        cx.refresh_windows();
    }
}

/// The bar, over everything (dialogs too), while there's a failure to say.
pub fn unhandled_errors(cx: &App) -> Option<AnyElement> {
    let text = cx.try_global::<Unhandled>()?.text.clone();
    let bar = div()
        .id("unhandled-error")
        .occlude()
        .max_w(px(576.))
        .flex()
        .items_start()
        .gap(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::alpha(tw::red_500(), 0.3))
        .bg(theme::panel())
        .py(px(8.))
        .pl(px(12.))
        .pr(px(6.))
        .text_size(px(12.5))
        .line_height(px(18.75))
        .text_color(tw::red_300())
        .shadow(theme::shadow_xl(0.4))
        .child(
            div()
                .flex_none()
                .mt(px(2.))
                .child(icon(Icon::CircleAlert, 14., tw::red_300())),
        )
        .child(div().min_w_0().flex_1().child(huntaway_a11y::text(text)))
        .child(
            div().my(px(-4.)).flex_none().child(
                IconButton::new("dismiss-unhandled", Icon::X, 13.)
                    .title("Dismiss")
                    .on_click(|_, _, cx| dismiss(cx)),
            ),
        )
        .a11y(Node::new(Role::Alert));
    Some(
        div()
            .absolute()
            .inset_0()
            .child(huntaway_widgets::popover::layer(
                60,
                div()
                    .size_full()
                    .flex()
                    .items_end()
                    .justify_center()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(bar),
            ))
            .into_any_element(),
    )
}

/// The build a page runs, and how it asks which one its host serves now.
pub struct UiBuild {
    /// The id rust/web/build.sh gave the page that was loaded ("" for a page without one).
    pub loaded: String,
    /// The id of the page the host serves at `/` ("" when it doesn't answer with this UI's).
    pub served: Rc<dyn Fn() -> LocalBoxFuture<'static, String>>,
}

/// Set once the host serves another build than this page runs: it stays so, and nothing looks from then.
struct NewBuild;

impl Global for NewBuild {}

/// Looks at what the host serves: now, every 5 minutes, each time `back` says the window is looked at again, and after
/// connecting to the server again, which may have restarted on a new build (`newUiBuildAtom`).
pub fn follow_build(
    build: UiBuild,
    mut back: mpsc::UnboundedReceiver<()>,
    app: &Entity<AppState>,
    cx: &mut App,
) {
    if build.loaded.is_empty() {
        return;
    }
    let (tx, mut connected) = mpsc::unbounded();
    let mut was = app.read(cx).board.connected;
    let watch = cx.observe(app, move |app, cx| {
        let now = app.read(cx).board.connected;
        if now && !was {
            let _ = tx.unbounded_send(());
        }
        was = now;
    });
    cx.spawn(async move |cx| {
        let _watch = watch;
        loop {
            let served = (build.served)().await;
            if !served.is_empty() && served != build.loaded {
                cx.update(|cx| {
                    cx.set_global(NewBuild);
                    cx.refresh_windows();
                });
                return;
            }
            let mut timer = cx.background_executor().timer(LOOK_EVERY).fuse();
            futures::select_biased! {
                _ = back.next() => {}
                _ = connected.next() => {}
                _ = timer => {}
            }
        }
    })
    .detach();
}

/// The sidebar's prompt once the server has a newer build than this page runs; not during a restart, which reloads the
/// page itself once it's done.
pub fn reload_button(restarting: bool, cx: &App) -> Option<AnyElement> {
    if restarting || !cx.has_global::<NewBuild>() {
        return None;
    }
    let title = "The server has a newer version of the board than this page is running";
    Some(
        div()
            .id("reload-page")
            .mb(px(4.))
            .flex()
            .h(px(32.))
            .w_full()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .bg(theme::alpha(theme::accent(), 0.1))
            .hover(|s| s.bg(theme::alpha(theme::accent(), 0.15)))
            .px(px(10.))
            .cursor_pointer()
            .text_size(px(12.5))
            .text_color(theme::accent())
            .child(icon(Icon::RotateCw, 14., theme::accent()))
            .child(
                div()
                    .truncate()
                    .child(huntaway_a11y::text("New version · Reload")),
            )
            .tooltip(huntaway_widgets::tooltip::text(title))
            .on_click(|_, _, cx| crate::restart::reload(cx))
            .a11y(Node::new(Role::Button).title(title))
            .into_any_element(),
    )
}

/// On a read-only server (a rehearsal of an import, docs/plan/11-migration.md), a strip above the page saying so: the
/// board it's a copy of and when it was imported. Nothing on it can change anything (the server refuses).
pub fn rehearsal_banner(session: &SessionView) -> Option<AnyElement> {
    let info = session.info.as_ref().filter(|i| i.read_only)?;
    let (from, when) = match &info.rehearsal {
        Some(r) => (
            r.from.clone(),
            format!(
                ", imported {}",
                crate::automations::text::locale_string(&r.imported_at)
            ),
        ),
        None => ("an imported board".into(), String::new()),
    };
    let rest =
        format!("{when}: it shows the board as it would be after the switch, and changes nothing.");
    let says = huntaway_widgets::text::with_code(
        &[
            (false, "A read-only rehearsal of "),
            (info.rehearsal.is_some(), &from),
            (false, &rest),
        ],
        theme::fg(),
        theme::fg(),
    );
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::alpha(theme::accent(), 0.4))
            .bg(theme::alpha(theme::accent(), 0.15))
            .px(px(12.))
            .py(px(4.))
            .text_size(px(12.))
            .line_height(px(16.))
            .child(icon(Icon::Eye, 13., theme::accent()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(huntaway_a11y::styled(says)),
            )
            .a11y(Node::new(Role::Status))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::TestAppContext;

    use super::*;

    fn shown(cx: &mut TestAppContext) -> Option<String> {
        cx.update(|cx| cx.try_global::<Unhandled>().map(|u| u.text.clone()))
    }

    #[gpui::test]
    fn a_failure_nobody_caught_is_said_for_ten_seconds(cx: &mut TestAppContext) {
        cx.update(|cx| assert!(unhandled("Unavailable", "", cx)));
        assert_eq!(
            shown(cx).as_deref(),
            Some("The request failed (Unavailable)")
        );
        // Another takes its place, for its own ten seconds.
        cx.executor().advance_clock(SHOWN - Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|cx| assert!(unhandled("RpcClientError", "socket closed", cx)));
        cx.executor().advance_clock(SHOWN - Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(shown(cx).as_deref(), Some("Couldn't reach the server"));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(shown(cx), None);
        // Signed out, the token's page says so instead.
        cx.update(|cx| assert!(!unhandled("Unauthorized", "no", cx)));
        assert_eq!(shown(cx), None);
    }

    #[gpui::test]
    fn another_build_served_offers_a_reload(cx: &mut TestAppContext) {
        let served = Rc::new(RefCell::new("a".to_string()));
        let asked = Rc::new(RefCell::new(0));
        let (back, rx) = mpsc::unbounded();
        let app = cx.update(|cx| {
            let mut state = crate::fixture_state(
                crate::data::Fixture::parse(crate::DEMO_FIXTURE).unwrap(),
                None,
            );
            state.board.connected = false;
            cx.new(|_| state)
        });
        let build = UiBuild {
            loaded: "a".into(),
            served: {
                let (served, asked) = (served.clone(), asked.clone());
                Rc::new(move || {
                    *asked.borrow_mut() += 1;
                    let now = served.borrow().clone();
                    Box::pin(async move { now })
                })
            },
        };
        cx.update(|cx| follow_build(build, rx, &app, cx));
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), 1);
        // A host that is down, or serves another UI, is no new build; nor is the same one after 5 minutes.
        *served.borrow_mut() = String::new();
        back.unbounded_send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), 2);
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), 3);
        assert!(!cx.update(|cx| cx.has_global::<NewBuild>()));
        // Connected again after a restart on a new build.
        *served.borrow_mut() = "b".into();
        app.update(cx, |a, cx| {
            a.board.connected = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), 4);
        cx.update(|cx| {
            assert!(cx.has_global::<NewBuild>());
            assert!(reload_button(false, cx).is_some());
            // A restart under way reloads the page itself.
            assert!(reload_button(true, cx).is_none());
        });
        // It stays so, and nothing looks any more.
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), 4);
    }
}
