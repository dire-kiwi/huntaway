use super::*;
use gpui::{Entity, TestAppContext, Tiling, VisualTestContext};
use huntaway_widgets::window_controls::bar_end;

const CLIENT: Decorations = Decorations::Client {
    tiling: Tiling {
        top: false,
        left: false,
        right: false,
        bottom: false,
    },
};

fn state(decorations: Decorations) -> State {
    State {
        decorations,
        fullscreen: false,
        maximized: false,
        controls: WindowControls::default(),
    }
}

fn room(left: f32, right: f32, height: f32) -> Overlay {
    Overlay {
        left,
        right,
        height,
    }
}

// titleBar.test.ts
#[test]
fn knows_a_tiling_desktop_from_xdg_current_desktops_list() {
    for tiling in ["Hyprland", "sway", "ubuntu:niri", "ubuntu: i3 "] {
        assert!(is_tiling(Some(tiling)), "{tiling}");
    }
    for not in [Some("ubuntu:GNOME"), Some("KDE"), Some(""), None] {
        assert!(!is_tiling(not), "{not:?}");
    }
}

// titleBar.test.ts
#[test]
fn hides_the_title_bar_everywhere_with_buttons_except_on_a_tiling_desktop() {
    let hidden = |t: &TitleBar| {
        let o = t.options(WindowOptions::default());
        assert_eq!(o.window_decorations, Some(WindowDecorations::Client));
        assert!(o.app_owns_titlebar_drag);
        let bar = o.titlebar.expect("its options");
        assert!(bar.appears_transparent);
        assert_eq!(bar.title.as_deref(), Some("Huntaway"));
        bar.traffic_light_position
    };
    let tiling = TitleBar::new("linux", Some("Hyprland"));
    assert_eq!(hidden(&tiling), None);
    assert_eq!(tiling.buttons, Buttons::None);
    assert_eq!(tiling.room(&state(CLIENT)), Overlay::default());

    let gnome = TitleBar::new("linux", Some("GNOME"));
    assert_eq!(hidden(&gnome), None);
    assert_eq!(gnome.room(&state(CLIENT)), room(0., 96., 48.));
    assert_eq!(TitleBar::new("windows", None).buttons, Buttons::Drawn);
    // A tiling desktop's name means nothing off Linux.
    assert_eq!(
        TitleBar::new("windows", Some("Hyprland")).buttons,
        Buttons::Drawn
    );

    let mac = TitleBar::new("macos", None);
    assert_eq!(hidden(&mac), Some(point(px(16.), px(17.))));
    assert_eq!(
        mac.room(&state(Decorations::Server)),
        room(86., 0., 48.),
        "its traffic lights, and their margin either side"
    );
    assert_eq!(
        TitleBar::new("macos", Some("Hyprland")).buttons,
        Buttons::TrafficLights
    );
}

#[test]
fn no_room_is_kept_for_buttons_that_are_not_there() {
    let gnome = TitleBar::new("linux", Some("GNOME"));
    assert_eq!(
        gnome.room(&state(Decorations::Server)),
        Overlay::default(),
        "the window system draws a title bar"
    );
    let full = State {
        fullscreen: true,
        ..state(CLIENT)
    };
    assert_eq!(gnome.room(&full), Overlay::default());
    assert_eq!(TitleBar::new("macos", None).room(&full), Overlay::default());
    let few = State {
        controls: WindowControls {
            minimize: false,
            ..Default::default()
        },
        ..state(CLIENT)
    };
    assert_eq!(
        gnome.room(&few),
        room(0., 64., 48.),
        "what the window system can't do has no button"
    );
}

#[test]
fn the_buttons_are_where_the_desktop_has_them() {
    use WindowButton::*;
    let t = TitleBar::new("linux", Some("pantheon"));
    t.layout.set(Some(WindowButtonLayout {
        left: [Some(Close), None, None],
        right: [Some(Maximize), None, None],
    }));
    assert_eq!(t.drawn(&state(CLIENT)), (vec![Close], vec![Maximize]));
    assert_eq!(t.room(&state(CLIENT)), room(32., 32., 48.));
}

#[test]
fn a_window_is_resized_by_the_edges_that_are_its_own() {
    assert_eq!(edges(&state(CLIENT)).len(), 8);
    assert_eq!(edges(&state(Decorations::Server)), []);
    for (fullscreen, maximized) in [(true, false), (false, true)] {
        let s = State {
            fullscreen,
            maximized,
            ..state(CLIENT)
        };
        assert_eq!(edges(&s), []);
    }
    // Snapped to the left half of the screen.
    let half = Decorations::Client {
        tiling: Tiling {
            top: true,
            left: true,
            bottom: true,
            right: false,
        },
    };
    assert_eq!(edges(&state(half)), [ResizeEdge::Right]);
}

/// A page with a top bar, in a window's frame.
struct Page {
    closed: Rc<Cell<u32>>,
    pressed: Rc<Cell<u32>>,
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let (closed, pressed) = (self.closed.clone(), self.pressed.clone());
        let page = div().size_full().child(
            div()
                .flex()
                .h(px(48.))
                .w_full()
                .px(px(20.))
                .child(
                    div()
                        .id("go")
                        .debug_selector(|| "go".into())
                        .ml_auto()
                        .w(px(40.))
                        .h_full()
                        .on_click(move |_, _, _| pressed.set(pressed.get() + 1)),
                )
                .children(bar_end(20.)),
        );
        let close: Close = Rc::new(move |_, _| closed.set(closed.get() + 1));
        frame(page, close, window, cx)
    }
}

fn page(cx: &mut TestAppContext) -> (Entity<Page>, &mut VisualTestContext) {
    cx.update(|cx| install(TitleBar::new("linux", Some("GNOME")), cx));
    cx.add_window_view(|_, _| Page {
        closed: Rc::default(),
        pressed: Rc::default(),
    })
}

#[gpui::test]
fn the_buttons_are_drawn_where_the_bar_leaves_them_room(cx: &mut TestAppContext) {
    let (view, cx) = page(cx);
    cx.run_until_parked();
    let width = cx.update(|window, _| window.viewport_size().width);
    assert_eq!(cx.debug_bounds("close"), None, "the system's title bar");
    assert_eq!(
        cx.debug_bounds("go").map(|b| b.right()),
        Some(width - px(20.))
    );

    let handle = cx.update(|window, _| window.window_handle());
    cx.simulate_window_decorations_change(handle, CLIENT);
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let at = |id: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(id).expect(id);
    assert_eq!(at("go", cx).right(), width - px(96.));
    for (i, id) in ["close", "maximize", "minimize"].into_iter().enumerate() {
        let b = at(id, cx);
        assert_eq!(b.right(), width - px(32. * i as f32), "{id}");
        assert_eq!((b.size.width, b.size.height), (px(32.), px(48.)), "{id}");
    }
    // They're pressed, and what the page has on its bar too.
    let none = gpui::Modifiers::default();
    for id in ["close", "go"] {
        let middle = at(id, cx).center();
        cx.simulate_click(middle, none);
    }
    view.read_with(cx, |p, _| {
        assert_eq!((p.closed.get(), p.pressed.get()), (1, 1));
    });
}
