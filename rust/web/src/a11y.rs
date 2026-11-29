//! The accessibility mirror (HE-141, G0.3; docs/plan/rust/02-ui.md, Accessibility): each frame's huntaway-a11y nodes
//! as a DOM over the canvas, for screen readers and for the Playwright checks of `apps/web/tests/ui`. a11y.js has the
//! page's side (the elements, kept by path, and the events sent on to the canvas); this gives it the frames' nodes as
//! JSON and carries what it asks of them ([`Request`]) to their handlers in the window.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp};
use huntaway_a11y::{Request, Role, Tree};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/a11y.js")]
extern "C" {
    fn make_mirror(
        pull: &Closure<dyn FnMut(f64) -> JsValue>,
        request: &Closure<dyn FnMut(String, String, String, u32, u32) -> bool>,
        draw: &Closure<dyn FnMut() -> bool>,
    );
}

/// Where each node of the last frame is in the tree, by the path a11y.js keeps its element by.
fn paths(tree: &Tree) -> Vec<String> {
    let mut paths: Vec<String> = Vec::with_capacity(tree.nodes.len());
    // How many of each tag and role a parent has had so far (index: the parent's, or the top's at the end).
    let mut counts: Vec<std::collections::HashMap<String, usize>> =
        vec![Default::default(); tree.nodes.len() + 1];
    for placed in &tree.nodes {
        let parent = placed.parent.unwrap_or(tree.nodes.len());
        let key = match &placed.node.key {
            Some(k) => format!("k:{k}"),
            None => {
                let kind = format!("{:?}", placed.node.role);
                let n = counts[parent].entry(kind.clone()).or_default();
                *n += 1;
                format!("{kind}{n}")
            }
        };
        let path = match placed.parent {
            Some(p) => format!("{}/{key}", paths[p]),
            None => key,
        };
        paths.push(path);
    }
    paths
}

fn input_type(role: Role, password: bool) -> Option<&'static str> {
    match role {
        Role::TextBox if password => Some("password"),
        Role::TextBox => Some("text"),
        Role::Checkbox => Some("checkbox"),
        Role::Radio => Some("radio"),
        _ => None,
    }
}

/// The frame's nodes as a11y.js reads them.
fn frame_json(tree: &Tree) -> String {
    let paths = paths(tree);
    // Whether each node is inside a scrolled box: its mirror is at its whole box, which the box's mirror clips and
    // scrolls, as a React page's element is in its scrolled box.
    let mut scrolled: Vec<bool> = Vec::with_capacity(tree.nodes.len());
    for placed in &tree.nodes {
        let inside = placed
            .parent
            .is_some_and(|p| scrolled[p] || tree.nodes[p].node.scroll.is_some());
        scrolled.push(inside);
    }
    let nodes: Vec<Value> = tree
        .nodes
        .iter()
        .zip(&paths)
        .enumerate()
        .map(|(i, (placed, path))| {
            let n = &placed.node;
            let (tag, role) = n.role.tag();
            let shows =
                placed.clip.size.width > gpui::px(0.) && placed.clip.size.height > gpui::px(0.);
            let b = if scrolled[i] {
                placed.bounds
            } else if shows {
                placed.clip
            } else {
                gpui::Bounds::new(placed.bounds.origin, gpui::size(gpui::px(0.), gpui::px(0.)))
            };
            let mut v = json!({
                "p": path,
                "u": placed.parent.map_or(-1, |p| p as i64),
                "t": tag,
                "x": f32::from(b.origin.x),
                "y": f32::from(b.origin.y),
                "w": f32::from(b.size.width),
                "h": f32::from(b.size.height),
            });
            let o = v.as_object_mut().expect("an object");
            let mut set = |k: &str, val: Value| {
                o.insert(k.into(), val);
            };
            if let Some(r) = role {
                set("ro", r.into());
            }
            if let Some(s) = &n.scroll {
                let o = s.offset();
                set("sc", json!([-f32::from(o.x), -f32::from(o.y)]));
            }
            if let Some(t) = input_type(n.role, n.password) {
                set("ty", t.into());
            }
            if n.role.is_text_field() {
                set("fd", true.into());
                set("v", n.value.as_deref().unwrap_or("").into());
            }
            if let Some(s) = &n.name {
                set("n", s.as_ref().into());
            }
            if let Some(s) = &n.text {
                set("s", s.as_ref().into());
            }
            if let Some(s) = &n.title {
                set("ti", s.as_ref().into());
            }
            if let Some(s) = &n.placeholder {
                set("ph", s.as_ref().into());
            }
            for (k, val) in [
                ("c", n.checked),
                ("se", n.selected),
                ("ex", n.expanded),
                ("pr", n.pressed),
            ] {
                if let Some(b) = val {
                    set(k, b.into());
                }
            }
            if n.inline {
                set("il", true.into());
            }
            if n.disabled {
                set("d", true.into());
            }
            if placed.focused {
                set("f", true.into());
            }
            if !n.attrs.is_empty() {
                set(
                    "a",
                    n.attrs
                        .iter()
                        .map(|(k, val)| json!([k.as_ref(), val.as_ref()]))
                        .collect(),
                );
            }
            v
        })
        .collect();
    json!({ "frame": tree.frame, "nodes": nodes }).to_string()
}

/// Puts the mirror in the page for the app's first window: nodes are recorded from now on.
pub fn install(cx: &mut App) {
    huntaway_a11y::set_enabled(true);
    let Some(window) = cx.windows().first().copied() else {
        return;
    };
    let app = Rc::new(RefCell::new(cx.to_async()));
    let pull = Closure::<dyn FnMut(f64) -> JsValue>::new(move |seen: f64| {
        huntaway_a11y::with_tree(|tree| {
            if tree.frame as f64 == seen {
                JsValue::NULL
            } else {
                JsValue::from_str(&frame_json(tree))
            }
        })
    });
    // Draws the window's next frame now (after an input, so the mirror has it before a script's next step): false while
    // the app is busy.
    let draw = Closure::<dyn FnMut() -> bool>::new({
        let app = app.clone();
        move || {
            let Ok(mut app) = app.try_borrow_mut() else {
                return false;
            };
            app.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
                .is_ok()
        }
    });
    let request = Closure::<dyn FnMut(String, String, String, u32, u32) -> bool>::new(
        move |path: String, kind: String, text: String, start: u32, end: u32| {
            if kind == "scroll" {
                return scroll(&app, window, &path, start as f32, end as f32);
            }
            let request = match kind.as_str() {
                "focus" => Request::Focus,
                "select" => Request::Select {
                    selection: start as usize..end as usize,
                },
                _ => Request::SetValue {
                    text,
                    selection: start as usize..end as usize,
                },
            };
            deliver(&app, window, &path, &request)
        },
    );
    make_mirror(&pull, &request, &draw);
    pull.forget();
    request.forget();
    draw.forget();
}

/// Scrolls the box of the node at `path` in the last frame to (`x`, `y`), as its mirror was scrolled. False while
/// the app is busy.
fn scroll(
    app: &Rc<RefCell<AsyncApp>>,
    window: AnyWindowHandle,
    path: &str,
    x: f32,
    y: f32,
) -> bool {
    let handle = huntaway_a11y::with_tree(|tree| {
        let paths = paths(tree);
        let at = paths
            .iter()
            .position(|p| p == path.trim_end_matches('\''))?;
        tree.nodes[at].node.scroll.clone()
    });
    let Some(handle) = handle else {
        return true;
    };
    let Ok(mut app) = app.try_borrow_mut() else {
        return false;
    };
    app.update_window(window, |_, window, _| {
        handle.set_offset(gpui::point(gpui::px(-x), gpui::px(-y)));
        window.refresh();
    })
    .is_ok()
}

/// Gives `request` to the handler of the node at `path` in the last frame. False while the app is busy (a11y.js asks
/// again on the next frame); true once it's done, or when there's no such node.
fn deliver(
    app: &Rc<RefCell<AsyncApp>>,
    window: AnyWindowHandle,
    path: &str,
    request: &Request,
) -> bool {
    let handler = huntaway_a11y::with_tree(|tree| {
        let paths = paths(tree);
        let at = paths
            .iter()
            .position(|p| p == path.trim_end_matches('\''))?;
        tree.nodes[at].node.handler.clone()
    });
    let Some(handler) = handler else {
        return true;
    };
    let Ok(mut app) = app.try_borrow_mut() else {
        return false;
    };
    app.update_window(window, |_, window, cx| handler(request, window, cx))
        .is_ok()
}
