//! The file tree with its finder (apps/web/src/components/code/FileTree.tsx): the Code tab's, of the working tree's
//! files, and the Changes tab's, of the files changed alone. Folders open as they're clicked, files with changes marked
//! as the Changes tab lists them, and (the Code tab's eye button) what git ignores, dimmed. `t` goes to the finder.

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement, MouseButton, ParentElement,
    Render, SharedString, Styled, Window, div, prelude::*, px, uniform_list,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputEvent, InputStyle, Keys, TextInput};
use huntaway_protocol::rpc::git::GitFile;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::text::{TextStyles, chromium_rows, sized_text};
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};

use super::tree::{Folder, Row, ancestors, base_name, build_tree, find_files, rows};

/// What the tree lists: `git.files`' answer, or the Changes tab's files.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Listing {
    pub files: Vec<String>,
    /// The project's folder in the repository (`web/`), when it's only part of it.
    pub folder: Option<String>,
    pub truncated: bool,
    /// What git ignores (files, and folders ending in `/`), when asked.
    pub ignored: Option<Vec<String>>,
}

/// A file's change as one letter and its colour (FileTree.tsx's `changeOf`).
pub fn change_of(f: &GitFile) -> (&'static str, &'static str, Hsla) {
    let (x, y) = (f.x.as_str(), f.y.as_str());
    if x == "?" {
        ("U", "untracked", tw::emerald_400().into())
    } else if x == "A" {
        ("A", "added", tw::emerald_400().into())
    } else if x == "U" || y == "U" {
        ("!", "conflicted", tw::red_400().into())
    } else if x == "D" || y == "D" {
        ("D", "deleted", tw::red_400().into())
    } else if x == "R" || y == "R" {
        ("R", "renamed", tw::sky_400().into())
    } else {
        ("M", "modified", tw::amber_300().into())
    }
}

pub use super::{OnFlag, OnPath};

/// The rows shown, and the tree and open folders they were made from.
type Shown = (Rc<Folder>, Rc<BTreeSet<String>>, Rc<Vec<Row>>);

/// What the owner gives the tree each time it's drawn.
pub struct Props {
    pub listing: Rc<Listing>,
    pub changed: Rc<Vec<GitFile>>,
    pub open: Rc<BTreeSet<String>>,
    pub at: Option<String>,
    pub show_ignored: bool,
    /// The eye button: none without.
    pub on_ignored: Option<OnFlag>,
    pub empty: &'static str,
    pub on_open: OnPath,
    pub on_toggle: OnPath,
}

pub struct FileTree {
    filter: Entity<TextInput>,
    query: String,
    pick: usize,
    props: Option<Props>,
    /// The tree built from the listing it was built from, and the rows shown from it.
    built: Option<(Rc<Listing>, bool, Rc<Folder>)>,
    shown: Option<Shown>,
    scroll: gpui::UniformListScrollHandle,
    _subs: Vec<gpui::Subscription>,
}

impl FileTree {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Go to file")
                .with_keys(Keys {
                    escape: huntaway_editor::EnterKey::Emit,
                    ..Keys::field()
                })
                .with_style(InputStyle {
                    font_size: px(12.),
                    line_height: px(18.),
                    padding: gpui::Edges::default(),
                    height: Some(px(18.)),
                    background: None,
                    border: None,
                    focus_border: None,
                    ring: None,
                    radius: px(0.),
                    ..InputStyle::field()
                })
        });
        let sub = cx.subscribe_in(
            &filter,
            window,
            |this, input, e: &InputEvent, window, cx| {
                match e {
                    InputEvent::Changed => {
                        this.query = input.read(cx).text();
                        this.pick = 0;
                        cx.notify();
                    }
                    InputEvent::Submit(_) => {
                        let found = this.found();
                        if let (Some(p), Some(props)) =
                            (found.get(this.shown_pick(&found)), &this.props)
                        {
                            let (p, open) = (p.clone(), props.on_open.clone());
                            input.update(cx, |i, cx| i.set_text("", cx));
                            this.query.clear();
                            open(&p, window, cx);
                        }
                    }
                    InputEvent::Escape => {
                        if this.query.is_empty() {
                            // Back to the view's keys.
                            cx.emit(Leave);
                        } else {
                            input.update(cx, |i, cx| i.set_text("", cx));
                            this.query.clear();
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            },
        );
        Self {
            filter,
            query: String::new(),
            pick: 0,
            props: None,
            built: None,
            shown: None,
            scroll: gpui::UniformListScrollHandle::new(),
            _subs: vec![sub],
        }
    }

    pub fn set_props(&mut self, props: Props) {
        self.props = Some(props);
    }

    /// Focuses the finder (`t`).
    pub fn find(&self, window: &mut Window, cx: &mut App) {
        self.filter.update(cx, |f, cx| f.focus(window, cx));
    }

    fn findable(&self) -> Vec<String> {
        let Some(p) = &self.props else { return vec![] };
        let mut all = p.listing.files.clone();
        if p.show_ignored {
            all.extend(
                p.listing
                    .ignored
                    .iter()
                    .flatten()
                    .filter(|f| !f.ends_with('/'))
                    .cloned(),
            );
        }
        all
    }

    fn found(&self) -> Vec<String> {
        find_files(&self.findable(), &self.query, 100)
    }

    fn shown_pick(&self, found: &[String]) -> usize {
        self.pick.min(found.len().saturating_sub(1))
    }

    fn rows(&mut self) -> Rc<Vec<Row>> {
        let Some(p) = &self.props else {
            return Rc::default();
        };
        let tree = match &self.built {
            Some((l, ig, t)) if Rc::ptr_eq(l, &p.listing) && *ig == p.show_ignored => t.clone(),
            _ => {
                let ignored = if p.show_ignored {
                    p.listing.ignored.clone().unwrap_or_default()
                } else {
                    vec![]
                };
                let t = Rc::new(build_tree(
                    &p.listing.files,
                    p.listing.folder.as_deref(),
                    &ignored,
                ));
                self.built = Some((p.listing.clone(), p.show_ignored, t.clone()));
                t
            }
        };
        if let Some((t, o, r)) = &self.shown
            && Rc::ptr_eq(t, &tree)
            && (Rc::ptr_eq(o, &p.open) || **o == *p.open)
        {
            return r.clone();
        }
        let ignored_files: HashSet<String> = if p.show_ignored {
            p.listing
                .ignored
                .iter()
                .flatten()
                .filter(|f| !f.ends_with('/'))
                .cloned()
                .collect()
        } else {
            HashSet::new()
        };
        let open = p.open.clone();
        let r = Rc::new(rows(&tree, &|f| open.contains(f), &ignored_files));
        self.shown = Some((tree, p.open.clone(), r.clone()));
        r
    }
}

/// The finder gave the keys back (Escape with nothing typed).
pub struct Leave;
impl gpui::EventEmitter<Leave> for FileTree {}

/// A row of the tree (`TreeRow`).
#[allow(clippy::too_many_arguments)]
fn tree_row(
    r: &Row,
    selected: bool,
    mark: Option<(&'static str, &'static str, Hsla)>,
    dot: bool,
    height: f32,
    pad: f32,
    on_open: OnPath,
    on_toggle: OnPath,
    window: &Window,
) -> AnyElement {
    let title = if r.ignored {
        format!("{} (ignored by git)", r.path)
    } else if let Some((_, label, _)) = mark {
        format!("{} ({label})", r.path)
    } else if dot {
        format!("{} (has changes)", r.path)
    } else {
        r.path.clone()
    };
    let mut node = Node::new(Role::Generic)
        .attr("role", "treeitem")
        .name(r.name.clone())
        .title(title.clone())
        .selected(selected);
    if r.folder {
        node = node.expanded(r.open);
    }
    let (folder, path) = (r.folder, r.path.clone());
    let name_color: Hsla = mark.map_or_else(
        || {
            if selected {
                theme::fg().into()
            } else {
                theme::muted().into()
            }
        },
        |m| m.2,
    );
    div()
        .id(SharedString::from(format!("tree:{}:{}", r.folder, r.path)))
        .flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(4.))
        .h(px(height))
        .pt(px(pad))
        .pr(px(8.))
        .pl(px(8. + r.depth as f32 * 12.))
        .text_px(12.5)
        .line_height(px(18.75))
        .when(selected, |d| d.bg(alpha(theme::accent(), 0.2)))
        .when(!selected, |d| d.hover(|s| s.bg(theme::raised())))
        .tooltip(huntaway_widgets::tooltip::text(title))
        .on_click(move |_, window, cx| {
            if folder {
                on_toggle(&path, window, cx)
            } else {
                on_open(&path, window, cx)
            }
        })
        .child(
            div()
                .flex_none()
                .h(px(18.75))
                .flex()
                .items_center()
                .child(if r.folder {
                    icon(
                        if r.open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        13.,
                        theme::faint(),
                    )
                    .into_any_element()
                } else {
                    div()
                        .mx(px(0.5))
                        .child(icon(Icon::FileText, 12., theme::faint()))
                        .into_any_element()
                }),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(name_color)
                .when(r.ignored, |d| d.opacity(0.6))
                .child(huntaway_a11y::text(r.name.clone())),
        )
        .when_some(mark, |d, (letter, _, color)| {
            d.child(
                div()
                    .flex_none()
                    .h(px(18.75))
                    .flex()
                    .items_center()
                    .text_px(10.5)
                    .text_color(color)
                    .child(sized_text(
                        window,
                        letter,
                        theme::SANS,
                        10.5,
                        FontWeight::NORMAL,
                    )),
            )
        })
        .when(dot, |d| {
            d.child(
                div().flex_none().h(px(18.75)).flex().items_center().child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(alpha(tw::amber_300(), 0.7)),
                ),
            )
        })
        .a11y(node)
        .into_any_element()
}

/// Past this many rows the tree is a virtual list of rows 25px tall; up to it, each row is as tall as Chromium makes
/// its 24.75px.
const EXACT_ROWS: usize = 400;

impl Render for FileTree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(p) = self.props.as_ref() else {
            return div().into_any_element();
        };
        let (on_open, on_toggle) = (p.on_open.clone(), p.on_toggle.clone());
        let show_ignored = p.show_ignored;
        let on_ignored = p.on_ignored.clone();
        let (truncated, no_files, empty) =
            (p.listing.truncated, p.listing.files.is_empty(), p.empty);
        let folder_len = p.listing.folder.as_ref().map_or(0, String::len);
        let at = p.at.clone();
        let marks: std::collections::HashMap<String, (&'static str, &'static str, Hsla)> = p
            .changed
            .iter()
            .map(|f| (f.path.clone(), change_of(f)))
            .collect();
        let dots: HashSet<String> = p.changed.iter().flat_map(|f| ancestors(&f.path)).collect();
        let ignored_files: HashSet<String> = if show_ignored {
            p.listing.ignored.iter().flatten().cloned().collect()
        } else {
            HashSet::new()
        };
        let finding = !self.query.trim().is_empty();
        let filter_focused = self.filter.read(cx).is_focused(window);

        // `flex items-center gap-1 p-2`: the finder's box and the eye.
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .p(px(8.))
            .child(
                div()
                    .id("finder")
                    .flex()
                    .flex_none()
                    .w(px(213.))
                    .h(px(28.))
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if filter_focused {
                        alpha(theme::accent(), 0.6)
                    } else {
                        theme::line().into()
                    })
                    .bg(theme::bg())
                    .px(px(8.))
                    .child(icon(Icon::Search, 12., theme::faint()))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .capture_action({
                                let this = cx.entity().downgrade();
                                move |_: &huntaway_editor::Down, _, cx| {
                                    this.update(cx, |t, cx| t.step(1, cx)).ok();
                                    cx.stop_propagation();
                                }
                            })
                            .capture_action({
                                let this = cx.entity().downgrade();
                                move |_: &huntaway_editor::Up, _, cx| {
                                    this.update(cx, |t, cx| t.step(-1, cx)).ok();
                                    cx.stop_propagation();
                                }
                            })
                            .child(self.filter.clone()),
                    )
                    .when(self.query.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(theme::line())
                                .px(px(4.))
                                .text_px(10.)
                                .line_height(px(15.))
                                .text_color(theme::faint())
                                .child(sized_text(
                                    window,
                                    "t",
                                    theme::SANS,
                                    10.,
                                    FontWeight::NORMAL,
                                )),
                        )
                    }),
            )
            .when_some(on_ignored, |d, f| {
                d.child(
                    IconButton::new(
                        "ignored",
                        if show_ignored {
                            Icon::Eye
                        } else {
                            Icon::EyeOff
                        },
                        14.,
                    )
                    .active(show_ignored)
                    .title(if show_ignored {
                        "Hide ignored files"
                    } else {
                        "Show ignored files"
                    })
                    .on_click(move |_, w, cx| f(!show_ignored, w, cx)),
                )
            });

        let body: AnyElement = if finding {
            let found = self.found();
            let pick = self.shown_pick(&found);
            if found.is_empty() {
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No file matches."))
                    .into_any_element()
            } else {
                let this = cx.entity().downgrade();
                let mut col = div().flex().flex_col();
                for (i, p) in found.iter().enumerate() {
                    let name = base_name(p).to_string();
                    let dir =
                        p[folder_len.min(p.len() - name.len())..p.len() - name.len()].to_string();
                    let (path, open, filter) = (p.clone(), on_open.clone(), self.filter.clone());
                    let hover = this.clone();
                    col = col.child(
                        div()
                            .id(SharedString::from(format!("found:{p}")))
                            .flex()
                            .w_full()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.))
                            .px(px(12.))
                            .py(px(2.))
                            .when(i == pick, |d| d.bg(theme::raised()).text_color(theme::fg()))
                            .when(i != pick, |d| d.text_color(theme::muted()))
                            .on_hover(move |h, _, cx| {
                                if *h {
                                    hover
                                        .update(cx, |t, cx| {
                                            t.pick = i;
                                            cx.notify();
                                        })
                                        .ok();
                                }
                            })
                            .on_click(move |_, window, cx| {
                                filter.update(cx, |f, cx| f.set_text("", cx));
                                open(&path, window, cx);
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .when(ignored_files.contains(p), |d| d.opacity(0.6))
                                    .child(huntaway_a11y::text(name)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(dir)),
                            ),
                    );
                }
                col.into_any_element()
            }
        } else {
            let rows = self.rows();
            let draw = move |r: &Row, h: f32, pad: f32, window: &Window| {
                tree_row(
                    r,
                    at.as_deref() == Some(r.path.as_str()),
                    if r.folder {
                        None
                    } else {
                        marks.get(&r.path).copied()
                    },
                    r.folder && dots.contains(&r.path),
                    h,
                    pad,
                    on_open.clone(),
                    on_toggle.clone(),
                    window,
                )
            };
            if rows.len() > EXACT_ROWS {
                let rows = rows.clone();
                uniform_list("tree-rows", rows.len(), move |range, window, _| {
                    range
                        .map(|i| draw(&rows[i], 25., 3., window))
                        .collect::<Vec<_>>()
                })
                .track_scroll(&self.scroll)
                .h_full()
                .into_any_element()
            } else {
                let sizes = chromium_rows(rows.len(), 0., 24.75, 3., 12.5, 1.5);
                div()
                    .flex()
                    .flex_col()
                    .children(
                        rows.iter()
                            .zip(sizes)
                            .map(|(r, (h, pad))| draw(r, h, pad, window)),
                    )
                    .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .size_full()
            .child(head)
            .child(
                div()
                    .id("tree")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .pb(px(8.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .on_mouse_down(MouseButton::Left, |_, _, _| {})
                    .child(huntaway_a11y::open(
                        Node::new(Role::Generic).attr("role", "tree").name("Files"),
                    ))
                    .child(body)
                    .when(truncated, |d| {
                        d.child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(
                                    "Only the first 50,000 files are listed.",
                                )),
                        )
                    })
                    .when(!finding && no_files, |d| {
                        d.child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(empty)),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl FileTree {
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.found().len();
        if n == 0 {
            return;
        }
        let at = self.shown_pick(&self.found()) as isize + by;
        self.pick = at.clamp(0, n as isize - 1) as usize;
        cx.notify();
    }
}
