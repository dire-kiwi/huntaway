use super::*;
use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext};
use huntaway_a11y::{A11yExt as _, Node};

fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

#[test]
fn the_buttons_room_is_what_the_title_bar_area_leaves() {
    // Electron's on Linux, on macOS, and none (a browser, full screen).
    let linux = Overlay::of_area(0., 1304., 48., 1400.);
    assert_eq!((linux.left, linux.right, linux.height), (0., 96., 48.));
    let mac = Overlay::of_area(86., 1354., 48., 1440.);
    assert_eq!((mac.left, mac.right), (86., 0.));
    assert_eq!(Overlay::of_area(0., 0., 0., 1440.), Overlay::default());
    // Fractions of a pixel (a zoomed page) round, and never below none.
    let zoomed = Overlay::of_area(0.4, 1000.3, 43.6, 1000.);
    assert_eq!((zoomed.left, zoomed.right), (0., 0.));
}

#[test]
fn a_bar_moves_the_window_but_for_what_is_drawn_over_it() {
    let bar = (b(0., 0., 100., 48.), true);
    let button = (b(40., 10., 20., 28.), false);
    let parts = [bar, button];
    assert!(movable(&parts, point(px(10.), px(20.))));
    assert!(movable(&parts, point(px(50.), px(5.))));
    assert!(!movable(&parts, point(px(50.), px(20.))));
    assert!(!movable(&parts, point(px(50.), px(60.))));
    let free = areas(&parts);
    assert_eq!(
        free,
        [
            b(0., 0., 100., 10.),
            b(0., 10., 40., 28.),
            b(60., 10., 40., 28.),
            b(0., 38., 100., 10.)
        ]
    );
    // A dialog over everything, then a bar in it: only that bar.
    let over = [
        bar,
        button,
        (b(0., 0., 200., 200.), false),
        (b(0., 0., 200., 40.), true),
    ];
    assert_eq!(areas(&over), [b(0., 0., 200., 40.)]);
    assert!(movable(&over, point(px(50.), px(20.))));
}

#[derive(Default)]
struct FakeWindow {
    overlay: Cell<Overlay>,
    takes_areas: bool,
    areas: RefCell<Vec<Bounds<Pixels>>>,
    did: RefCell<Vec<&'static str>>,
}

impl WindowHost for FakeWindow {
    fn on(&self, _: &Window) -> bool {
        true
    }
    fn overlay(&self, _: &Window) -> Overlay {
        self.overlay.get()
    }
    fn areas(&self, areas: Vec<Bounds<Pixels>>) {
        *self.areas.borrow_mut() = areas;
    }
    fn takes_areas(&self) -> bool {
        self.takes_areas
    }
    fn start_move(&self, _: &mut Window) {
        self.did.borrow_mut().push("move");
    }
    fn double_click(&self, _: &mut Window) {
        self.did.borrow_mut().push("double");
    }
    fn menu(&self, _: Point<Pixels>, _: &mut Window) {
        self.did.borrow_mut().push("menu");
    }
}

/// A page with a top bar: a title to rename, a button at the end, and over it all a dialog's backdrop when `covered`.
struct Page {
    covered: bool,
    /// A page with a bar over it all (the compare view).
    over: bool,
    /// Where the button was laid out.
    button: Rc<Cell<Bounds<Pixels>>>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let at = self.button.clone();
        huntaway_a11y::root(
            div()
                .size_full()
                .relative()
                .child(surface())
                // A control that isn't on the bar, though it's recorded just before it.
                .child(
                    div()
                        .absolute()
                        .top(px(100.))
                        .size(px(20.))
                        .a11y(huntaway_a11y::button("Elsewhere")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(20.))
                        .h(px(48.))
                        .w(px(400.))
                        .child(div().w(px(60.)).h(px(20.)).child(no_drag()))
                        .child(
                            div()
                                .id("go")
                                .ml_auto()
                                .w(px(40.))
                                .h(px(28.))
                                .child(
                                    gpui::canvas(move |b, _, _| at.set(b), |_, _, _, _| {})
                                        .size_full(),
                                )
                                .a11y(huntaway_a11y::button("Go")),
                        )
                        .children(bar_end(20.)),
                )
                .when(self.covered, |d| {
                    d.child(div().absolute().inset_0().occlude())
                })
                .when(self.over, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .child(no_drag())
                            .child(div().h(px(48.)).child(bar())),
                    )
                }),
        )
    }
}

fn page(
    cx: &mut TestAppContext,
    window: Rc<FakeWindow>,
) -> (gpui::Entity<Page>, &mut VisualTestContext) {
    huntaway_a11y::set_enabled(true);
    cx.update(|cx| set_host(cx, window));
    cx.add_window_view(|_, _| Page {
        covered: false,
        over: false,
        button: Rc::default(),
    })
}

fn within(areas: &[Bounds<Pixels>], x: f32, y: f32) -> bool {
    areas.iter().any(|a| a.contains(&point(px(x), px(y))))
}

#[gpui::test]
fn the_buttons_take_room_at_the_end_of_the_bar_only_when_there_are_some(cx: &mut TestAppContext) {
    let fake = Rc::new(FakeWindow::default());
    let (view, cx) = page(cx, fake.clone());
    cx.run_until_parked();
    // 400 wide with 20 of padding: the button ends at 380, as with no host at all.
    assert_eq!(
        view.read_with(cx, |p, _| p.button.get()),
        b(340., 10., 40., 28.)
    );
    fake.overlay.set(Overlay {
        left: 0.,
        right: 96.,
        height: 48.,
    });
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    // The bar's gap is all there is between it and the window's buttons.
    assert_eq!(
        view.read_with(cx, |p, _| p.button.get()),
        b(400. - 96. - 12. - 40., 10., 40., 28.)
    );
}

#[gpui::test]
fn the_areas_leave_out_the_controls_and_what_is_covered(cx: &mut TestAppContext) {
    let fake = Rc::new(FakeWindow {
        takes_areas: true,
        ..Default::default()
    });
    let (view, cx) = page(cx, fake.clone());
    cx.run_until_parked();
    {
        let areas = fake.areas.borrow();
        assert!(within(&areas, 5., 24.), "the bar's start");
        assert!(
            within(&areas, 200., 24.),
            "between the title and the button"
        );
        assert!(within(&areas, 360., 5.), "above the button");
        assert!(!within(&areas, 50., 24.), "the title, marked no_drag");
        assert!(!within(&areas, 360., 24.), "the button");
        assert!(!within(&areas, 200., 60.), "under the bar");
    }
    view.update(cx, |p, cx| {
        p.covered = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(*fake.areas.borrow(), []);
    view.update(cx, |p, cx| {
        (p.covered, p.over) = (false, true);
        cx.notify();
    });
    cx.run_until_parked();
    let areas = fake.areas.borrow();
    for (x, what) in [(50., "the title"), (360., "the button")] {
        assert!(within(&areas, x, 24.), "{what} is behind the page over it");
    }
}

#[gpui::test]
fn a_drag_on_the_bar_moves_the_window_and_a_click_does_not(cx: &mut TestAppContext) {
    let fake = Rc::new(FakeWindow::default());
    let (view, cx) = page(cx, fake.clone());
    cx.run_until_parked();
    let none = Modifiers::default();
    let at = |x: f32, y: f32| point(px(x), px(y));
    let did = || std::mem::take(&mut *fake.did.borrow_mut());

    cx.simulate_mouse_down(at(200., 24.), MouseButton::Left, none);
    cx.simulate_mouse_up(at(200., 24.), MouseButton::Left, none);
    cx.simulate_mouse_move(at(210., 24.), None, none);
    assert!(did().is_empty(), "a click");

    cx.simulate_mouse_down(at(200., 24.), MouseButton::Left, none);
    cx.simulate_mouse_move(at(210., 24.), MouseButton::Left, none);
    cx.simulate_mouse_move(at(220., 24.), MouseButton::Left, none);
    assert_eq!(did(), ["move"], "once for a drag");

    for (x, y, what) in [
        (360., 24., "the button"),
        (50., 24., "the title"),
        (200., 90., "the page"),
    ] {
        cx.simulate_mouse_down(at(x, y), MouseButton::Left, none);
        cx.simulate_mouse_move(at(x + 5., y), MouseButton::Left, none);
        cx.simulate_mouse_up(at(x + 5., y), MouseButton::Left, none);
        cx.simulate_mouse_down(at(x, y), MouseButton::Right, none);
        assert!(did().is_empty(), "{what}");
    }

    cx.simulate_event(MouseDownEvent {
        position: at(200., 24.),
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_mouse_down(at(200., 24.), MouseButton::Right, none);
    assert_eq!(did(), ["double", "menu"]);

    view.update(cx, |p, cx| {
        p.covered = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_mouse_down(at(200., 24.), MouseButton::Left, none);
    cx.simulate_mouse_move(at(210., 24.), MouseButton::Left, none);
    assert!(did().is_empty(), "under a dialog");
}

/// A node at `bounds`, as huntaway-a11y records one.
fn placed(role: Role, bounds: Bounds<Pixels>) -> Placed {
    Placed {
        node: Node::new(role),
        bounds,
        clip: bounds,
        mask: bounds,
        parent: None,
        focused: false,
    }
}

#[test]
fn the_controls_of_a_bar_over_another_page_are_its_own() {
    let bar = b(0., 0., 400., 48.);
    let nodes = [
        // The board's header and its button, under the compare view.
        placed(Role::Button, b(300., 10., 40., 28.)),
        // The view, then its header's close button.
        placed(Role::Generic, b(0., 0., 400., 300.)),
        placed(Role::Text, b(20., 10., 40., 20.)),
        placed(Role::Button, b(350., 10., 28., 28.)),
    ];
    assert_eq!(controls(&nodes, &bar), [b(350., 10., 28., 28.)]);
}
