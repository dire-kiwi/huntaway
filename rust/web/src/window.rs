//! HE-140: the desktop app's window, for huntaway-widgets' `window_controls` (apps/web's WindowControls.tsx). window.js
//! has the page's side: where the window's buttons are, and the boxes that move the window as `app-region: drag`
//! elements. In a browser (no desktop bridge, no window controls overlay) it's off, and the page is as it ever was.

use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window};
use huntaway_widgets::window_controls::{self, Overlay, WindowHost};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/window.js")]
extern "C" {
    fn window_in_app() -> bool;
    fn window_area() -> Vec<f32>;
    fn window_follow(changed: &Closure<dyn FnMut()>);
    fn window_areas(boxes: Vec<f32>);
    fn window_opens() -> bool;
    fn window_open(path: &str);
}

struct PageWindow;

impl WindowHost for PageWindow {
    fn on(&self, _: &Window) -> bool {
        window_in_app()
    }

    fn overlay(&self, _: &Window) -> Overlay {
        match window_area()[..] {
            [x, width, height, page] => Overlay::of_area(x, width, height, page),
            _ => Overlay::default(),
        }
    }

    fn takes_areas(&self) -> bool {
        true
    }

    fn areas(&self, areas: Vec<Bounds<Pixels>>) {
        window_areas(
            areas
                .iter()
                .flat_map(|b| [b.origin.x, b.origin.y, b.size.width, b.size.height])
                .map(f32::from)
                .collect(),
        );
    }

    fn opens(&self) -> bool {
        window_opens()
    }

    fn open(&self, at: &str) {
        window_open(at)
    }
}

/// Follows the page's window from now on: every window is drawn again as its buttons move (full screen hides them).
pub fn install(cx: &mut App) {
    window_controls::set_host(cx, Rc::new(PageWindow));
    let app = cx.to_async();
    let changed = Closure::<dyn FnMut()>::new(move || app.update(|cx| cx.refresh_windows()));
    window_follow(&changed);
    changed.forget();
}
