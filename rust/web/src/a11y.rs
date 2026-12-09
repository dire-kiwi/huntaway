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
        request: &Closure<dyn FnMut(String, String, String, u32, u32) -> f64>,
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
                let role = placed.node.role;
                // A control or a run of text is kept by what it's called among its siblings, so one that comes in
                // before it (a pill in front of the tabs) doesn't take its element, which a click aimed at it would
                // then reach.
                let named = matches!(
                    role,
                    Role::Text
                        | Role::Button
                        | Role::Link
                        | Role::Tab
                        | Role::MenuItem
                        | Role::MenuItemCheckbox
                        | Role::MenuItemRadio
                        | Role::Option
                        | Role::Checkbox
                        | Role::Radio
                        | Role::Switch
                        | Role::ComboBox
                );
                let kind = match placed.node.label().filter(|_| named) {
                    Some(l) => format!("{role:?}:{}", l.chars().take(40).collect::<String>()),
                    None => format!("{role:?}"),
                };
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
        Role::FileInput => Some("file"),
        Role::ColorInput => Some("color"),
        _ => None,
    }
}

/// The frame's nodes as a11y.js reads them.
fn frame_json(tree: &Tree) -> String {
    let paths = paths(tree);
    // Each node's nearest scroller above it: what's in one is placed in its content, scrolled out of it or not.
    // A scroller's content is at least its own size (a scroller of one axis says nothing of the other).
    let scrolls: Vec<Option<huntaway_a11y::Scroll>> = tree
        .nodes
        .iter()
        .map(|p| {
            p.node.scrolled().map(|mut s| {
                s.width = s.width.max(f32::from(p.bounds.size.width));
                s.height = s.height.max(f32::from(p.bounds.size.height));
                s
            })
        })
        .collect();
    let mut scroller: Vec<Option<usize>> = Vec::with_capacity(tree.nodes.len());
    for placed in &tree.nodes {
        let s = placed.parent.and_then(|p| {
            if scrolls[p].is_some() {
                Some(p)
            } else {
                scroller[p]
            }
        });
        scroller.push(s);
    }
    let nodes: Vec<Value> = tree
        .nodes
        .iter()
        .zip(&paths)
        .enumerate()
        .map(|(i, (placed, path))| {
            let n = &placed.node;
            let (tag, role) = n.role.tag();
            let shown = match scroller[i] {
                Some(s) => {
                    let sp = &tree.nodes[s];
                    let sc = scrolls[s].expect("a scroller");
                    let content = gpui::Bounds::new(
                        sp.bounds.origin - gpui::point(gpui::px(sc.x), gpui::px(sc.y)),
                        gpui::size(gpui::px(sc.width), gpui::px(sc.height)),
                    );
                    placed.bounds.intersect(&content)
                }
                None => placed.clip,
            };
            let shows = shown.size.width > gpui::px(0.) && shown.size.height > gpui::px(0.);
            // A node that doesn't show at all (scrolled out of a list that isn't a scroller, past a dialog's fold) keeps
            // its own box, as the React page's element does (Playwright calls it visible), but takes no pointer events,
            // so it can't stand over what does show there.
            let b = if shows { shown } else { placed.bounds };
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
            if let Some(t) = input_type(n.role, n.password) {
                set("ty", t.into());
            }
            if n.role.is_text_field() {
                set("fd", true.into());
                set("v", n.value.as_deref().unwrap_or("").into());
            }
            if n.role == Role::ColorInput {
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
            if let Some(sl) = &n.selection {
                set("sl", json!([sl.start, sl.end]));
            }
            if let Some(sc) = scrolls[i] {
                set("sc", json!([sc.x, sc.y, sc.width, sc.height, sc.smooth]));
            }
            if !shows {
                set("hid", true.into());
                // The box of what it's drawn inside (its scroller, as its content mask has it), which a press or a
                // page's scroll to it wheels until it shows.
                set(
                    "m",
                    json!([
                        f32::from(placed.mask.origin.x),
                        f32::from(placed.mask.origin.y),
                        f32::from(placed.mask.size.width),
                        f32::from(placed.mask.size.height)
                    ]),
                );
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
    let request = Closure::<dyn FnMut(String, String, String, u32, u32) -> f64>::new(
        move |path: String, kind: String, text: String, start: u32, end: u32| {
            let laid_out = || huntaway_a11y::with_tree(|t| t.frame) as f64;
            // The page's focus went to an element that takes none of GPUI's: GPUI's is nowhere.
            if kind == "blur" {
                let Ok(mut app) = app.try_borrow_mut() else {
                    return -1.;
                };
                let _ = app.update_window(window, |_, window, cx| window.blur(cx));
                return laid_out();
            }
            let request = match kind.as_str() {
                "focus" => Request::Focus,
                "select" => Request::Select {
                    selection: start as usize..end as usize,
                },
                // The file's name, a NUL, and its bytes as a string of chars 0-255.
                "file" => {
                    let (name, data) = text.split_once('\0').unwrap_or((text.as_str(), ""));
                    Request::File {
                        name: name.to_owned(),
                        data: data.chars().map(|c| c as u32 as u8).collect(),
                    }
                }
                "scroll" => Request::Scroll {
                    x: start as f32,
                    y: end as f32,
                },
                _ => Request::SetValue {
                    text,
                    selection: start as usize..end as usize,
                },
            };
            // Taken: the last frame laid out so far, which a11y.js may not have read yet (GPUI can draw after the
            // mirror's tick in the same animation frame). Only a frame after it shows what the request did.
            if deliver(&app, window, &path, &request) {
                laid_out()
            } else {
                -1.
            }
        },
    );
    make_mirror(&pull, &request, &draw);
    pull.forget();
    request.forget();
    draw.forget();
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
