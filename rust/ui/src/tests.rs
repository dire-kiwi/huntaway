//! The views under GPUI's test platform, on the demo fixture's board: the route the page settles on, a card dragged to
//! another column and within one (where it lands is what the React board gives: checked against the TypeScript server
//! in docs/plan/rust/04-milestones.md's G2.2 note), a click opening a task, the page's keys, and the lasso's picks.

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, px,
};
use huntaway_client::route::Route;
use huntaway_protocol::domain::Status;

use crate::Shell;
use crate::board::TaskBoard;

/// The time the fixture's relative times count from: a minute after it was captured.
const NOW: i64 = 1_795_944_676_190;

fn open(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    cx.update(crate::init);
    let fixture = crate::data::Fixture::parse(crate::DEMO_FIXTURE).unwrap();
    let state = crate::fixture_state(fixture, Some(NOW));
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|_| state);
        Shell::new(app, window, cx)
    });
    // Home moves to the profile's board, which draws its cards.
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    (shell, cx)
}

fn board(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<TaskBoard> {
    shell
        .read_with(cx, |s, _| s.board())
        .expect("the route shows a board")
}

fn id_of(shell: &Entity<Shell>, key: &str, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |s, cx| {
        s.app
            .read(cx)
            .board
            .tasks
            .values()
            .find(|t| t.key == key)
            .map(|t| t.id.clone())
            .unwrap()
    })
}

/// Where task `key`'s card was drawn: its middle, and its bounds.
fn card(
    shell: &Entity<Shell>,
    key: &str,
    cx: &mut VisualTestContext,
) -> (Point<Pixels>, gpui::Bounds<Pixels>) {
    let id = id_of(shell, key, cx);
    let b = board(shell, cx);
    let bounds = b
        .read_with(cx, |b, _| b.places.get(&format!("card:{id}")))
        .unwrap_or_else(|| panic!("{key}'s card was drawn"));
    (bounds.center(), bounds)
}

fn task(shell: &Entity<Shell>, key: &str, cx: &mut VisualTestContext) -> (Status, f64) {
    shell.read_with(cx, |s, cx| {
        let t = s
            .app
            .read(cx)
            .board
            .tasks
            .values()
            .find(|t| t.key == key)
            .cloned()
            .unwrap();
        (t.status, t.position)
    })
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for i in 1..=10 {
        let t = i as f32 / 10.;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::default());
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn home_opens_the_active_profiles_board(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let route = shell.read_with(cx, |s, cx| s.app.read(cx).route());
    assert_eq!(
        route,
        Route::Profile {
            profile: "Default".into()
        }
    );
    board(&shell, cx);
}

#[gpui::test]
fn a_card_dragged_to_another_column_goes_last_in_it(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let (from, _) = card(&shell, "DEMO-1", cx);
    let (_, below) = card(&shell, "DEMO-3", cx);
    // Under In progress's last card.
    let to = point(below.center().x, below.bottom() + px(60.));
    drag(from, to, cx);
    // As the React board moved it on the TypeScript server: In progress, after DEMO-3 (at 1).
    assert_eq!(task(&shell, "DEMO-1", cx), (Status::InProgress, 2.));
}

#[gpui::test]
fn a_card_dragged_above_another_goes_before_it(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    // To do is DEMO-1 (1), S-1 (1), DEMO-2 (2): DEMO-2 let go over DEMO-1's top half goes first, at 0.
    let (from, _) = card(&shell, "DEMO-2", cx);
    let (_, first) = card(&shell, "DEMO-1", cx);
    drag(from, point(first.center().x, first.top() + px(6.)), cx);
    assert_eq!(task(&shell, "DEMO-2", cx), (Status::Todo, 0.));
}

#[gpui::test]
fn clicking_a_card_opens_its_task_over_the_board(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let (at, _) = card(&shell, "DEMO-4", cx);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    let id = id_of(&shell, "DEMO-4", cx);
    let panel = shell.read_with(cx, |s, cx| s.app.read(cx).router.panel());
    assert_eq!(panel.map(|p| p.task_id), Some(id));
    // Escape closes it.
    cx.simulate_keystrokes("escape");
    let panel = shell.read_with(cx, |s, cx| s.app.read(cx).router.panel());
    assert_eq!(panel, None);
}

#[gpui::test]
fn slash_goes_to_the_search_and_its_hits_open_a_task(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let b = board(&shell, cx);
    cx.simulate_keystrokes("/");
    let focused = cx.update(|window, cx| b.read(cx).search.read(cx).is_focused(window));
    assert!(focused, "/ focuses the search field");
    cx.simulate_input("scratch");
    let hits = cx.update(|_, cx| {
        let b = b.read(cx);
        let tasks = b.tasks(cx);
        b.hits(&tasks, cx)
            .0
            .into_iter()
            .map(|h| h.key)
            .collect::<Vec<_>>()
    });
    // The title's first, then a description that has the word.
    assert_eq!(hits, ["S-1", "DEMO-2"]);
    cx.simulate_keystrokes("enter");
    let id = id_of(&shell, "S-1", cx);
    let panel = shell.read_with(cx, |s, cx| s.app.read(cx).router.panel());
    assert_eq!(panel.map(|p| p.task_id), Some(id));
}

#[gpui::test]
fn the_view_switch_and_sort_are_kept_as_the_react_app_keeps_them(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let b = board(&shell, cx);
    cx.update(|_, cx| {
        b.update(cx, |b, cx| {
            b.set_view(crate::model::View::List, cx);
            b.set_sort(crate::model::SortKey::Title, cx);
        })
    });
    let (view, sort) = shell.read_with(cx, |s, cx| {
        let store = &s.app.read(cx).store;
        (store.raw("ia.boardView"), store.raw("ia.board.sort"))
    });
    assert_eq!(view.as_deref(), Some("list"));
    assert_eq!(sort.as_deref(), Some("title"));
}

#[gpui::test]
fn the_lasso_picks_what_it_goes_round_and_escape_lets_them_go(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx);
    let (_, a) = card(&shell, "DEMO-1", cx);
    let (_, c) = card(&shell, "DEMO-2", cx);
    let ctrl = Modifiers {
        control: true,
        ..Default::default()
    };
    // Round To do's three cards, Ctrl + right-drag.
    let corners = [
        point(a.left() - px(4.), a.top() - px(4.)),
        point(a.right() + px(4.), a.top() - px(4.)),
        point(c.right() + px(4.), c.bottom() + px(4.)),
        point(c.left() - px(4.), c.bottom() + px(4.)),
    ];
    cx.simulate_mouse_down(corners[0], MouseButton::Right, ctrl);
    for p in &corners[1..] {
        cx.simulate_mouse_move(*p, MouseButton::Right, ctrl);
    }
    cx.simulate_mouse_up(corners[3], MouseButton::Right, ctrl);
    cx.run_until_parked();
    let picked = shell.read_with(cx, |s, cx| s.app.read(cx).picked.len());
    assert_eq!(picked, 3);
    cx.simulate_keystrokes("escape");
    let picked = shell.read_with(cx, |s, cx| s.app.read(cx).picked.len());
    assert_eq!(picked, 0);
}

/// Every crate's views copy with `huntaway_a11y::clipboard`: GPUI's own stops the page on plain HTTP (clippy.toml says
/// so too, but CI runs no clippy). Tests call GPUI's to look at the clipboard or fill it.
#[test]
fn nothing_copies_with_gpuis_own() {
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("tests.rs") {
                out.push(path);
            }
        }
    }
    let rust = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(rust).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let calls: Vec<_> = files
        .into_iter()
        .filter(|f| {
            let text = std::fs::read_to_string(f).unwrap();
            text.contains(".write_to_clipboard(")
        })
        .collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].ends_with("a11y/src/clipboard.rs"), "{calls:?}");
}
