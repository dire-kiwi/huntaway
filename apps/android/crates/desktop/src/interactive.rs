//! Interactive replies (apps/web/src/components/task/thread/a2ui): what the blocks of a thread's replies drew, in the
//! board's look, with what the person typed and picked in them, and the clicks that go to the agent.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use huntaway_a2ui::message::{Action, Click, Segment, action_message, clicks_of, segments};
use huntaway_a2ui::{Component, Entry, Event, Pressed, Scope, Shown, Surface, Surfaces, View, words};
use huntaway_client::ThreadView;
use huntaway_client::logic::base64;
use rune::tok::TextStyle;
use rune::{El, Icon, Image, ImageCache, SurfaceFit, TextEdit, Tx, col, el, row, text};
use rune_kit::Slider;
use serde_json::{Value, json};

use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, tools};

const OPEN: &str = "<a2ui>";
const GAP: f32 = 10.0;

/// A component as it is drawn: its surface, its id, and the item of the data it is drawn for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    surface: String,
    id: String,
    path: String,
}

impl Place {
    /// The key of what is drawn for it.
    fn key(&self, part: &str) -> String {
        let Self { surface, id, path } = self;
        let at = if path == "/" { "" } else { path };
        format!("reply/{surface}/{id}{at}{}{part}", if part.is_empty() { "" } else { "/" })
    }

    fn scope<'a>(&'a self, of: &'a Surface) -> Scope<'a> {
        Scope { data: &of.data, path: &self.path }
    }
}

/// A field, and the value of the data it shows: once that is another, the field starts over.
struct Field {
    edit: TextEdit,
    of: String,
}

#[derive(Default)]
struct Talk {
    of: Weak<ThreadView>,
    surfaces: Surfaces,
    /// Changes with all that its blocks show.
    version: u64,
    fields: HashMap<Place, Field>,
    /// What the lists of options are narrowed to.
    filters: HashMap<Place, TextEdit>,
    tabs: HashMap<Place, usize>,
    /// The blocks whose source shows.
    sources: Vec<String>,
}

#[derive(Default)]
pub struct Ui {
    talks: RefCell<HashMap<TaskRef, Talk>>,
    /// The pictures that came in the replies themselves, by their address.
    pictures: RefCell<BTreeMap<String, Image>>,
    cache: RefCell<Option<ImageCache>>,
}

impl Ui {
    /// The picture in a `data:` address that can be read, once it is.
    fn picture(&self, s: &State, url: &str) -> Option<Image> {
        let of = url.strip_prefix("data:image/")?;
        if let Some(had) = self.pictures.borrow().get(url) {
            return Some(had.clone());
        }
        let bytes: Arc<[u8]> = base64::decode(of.split_once(";base64,")?.1)?.into();
        let image = self.cache.borrow_mut().get_or_insert_with(|| ImageCache::new(s.wake())).load(bytes);
        self.pictures.borrow_mut().insert(url.to_owned(), image.clone());
        Some(image)
    }
}

/// Where the block of `item` that starts at `offset` is among a thread's entries.
fn block_key(item: &str, offset: usize) -> String {
    format!("{item}@{offset}")
}

/// What a thread's replies drew and its messages clicked, in order.
fn entries(view: &ThreadView) -> Vec<Entry> {
    let mut out = Vec::new();
    for it in &view.items {
        match it.kind_of.as_str() {
            "assistant_message" if it.text.contains(OPEN) => out.extend(segments(&it.text).into_iter().filter_map(|part| match part {
                Segment::Block { source, closed: true, offset } => Some(Entry::Block { key: block_key(&it.id, offset), source }),
                _ => None,
            })),
            "user_message" => {
                let clicks = clicks_of(&it.text).map(|(clicks, _)| clicks).unwrap_or_default();
                out.extend(clicks.into_iter().enumerate().map(|(i, c)| Entry::Action { key: format!("{}#{i}", it.id), surface: c.action.surface }));
            }
            _ => {}
        }
    }
    out
}

impl Talk {
    /// Brings it up to the thread as it is.
    fn follow(&mut self, view: &Arc<ThreadView>) {
        if !view.loaded || std::ptr::eq(self.of.as_ptr(), Arc::as_ptr(view)) {
            return;
        }
        self.of = Arc::downgrade(view);
        self.version += u64::from(self.surfaces.sync(&entries(view)));
    }

    fn component(&self, at: &Place) -> Option<(&Surface, &Component)> {
        let surface = self.surfaces.surface(&at.surface)?;
        Some((surface, surface.component(&at.id)?))
    }

    /// The field that shows a component's value: as it is typed in, or from the data.
    fn field(&mut self, at: &Place) -> Option<&mut TextEdit> {
        let (surface, component) = self.component(at)?;
        let now = at.scope(surface).text(component, "value");
        let field = self.fields.entry(at.clone()).or_insert_with(|| Field { edit: TextEdit::new(now.clone()), of: now.clone() });
        if field.of != now {
            let end = field.edit.text.len();
            field.edit.set_selection(0, end);
            field.edit.insert(&now);
            field.of = now;
        }
        Some(&mut field.edit)
    }

    /// Puts what the person typed or picked where the component's value is.
    fn put(&mut self, at: &Place, value: Value) {
        let bound = self.component(at).and_then(|(surface, component)| at.scope(surface).binding(component, "value"));
        // A value that is bound to nothing is what the agent wrote, and stays that.
        if let Some(path) = bound {
            self.surfaces.set(&at.surface, &path, value);
        }
        self.version += 1;
    }

    /// Takes what was typed in the component's field.
    fn typed(&mut self, at: &Place) {
        let Some(field) = self.fields.get(at) else { return };
        let said = field.edit.text.clone();
        let number = self.component(at).is_some_and(|(_, c)| c.props.get("variant").is_some_and(|v| v == "number"));
        // What isn't a number yet (a lone minus) is kept as it is typed: a check on it says so.
        let value = said
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| number && n.is_finite())
            .map_or_else(|| json!(said), |n| if n.fract() == 0.0 && n.abs() < 9e15 { json!(n as i64) } else { json!(n) });
        self.put(at, value);
        let now = self.component(at).map(|(surface, component)| at.scope(surface).text(component, "value"));
        if let (Some(field), Some(now)) = (self.fields.get_mut(at), now) {
            field.of = now;
        }
    }
}

fn talk_of<'a>(s: &'a mut State, t: &TaskRef) -> &'a mut Talk {
    s.interactive.talks.get_mut().entry(t.clone()).or_default()
}

/// Reads the task's blocks as they are now.
fn with<T>(s: &State, t: &TaskRef, read: impl FnOnce(&Talk) -> T) -> T {
    let mut all = s.interactive.talks.borrow_mut();
    let talk = all.entry(t.clone()).or_default();
    if let Some(view) = s.threads.get(t) {
        talk.follow(view);
    }
    drop(all);
    read(&s.interactive.talks.borrow()[t])
}

/// Changes with what `reply`'s blocks show.
pub fn version(s: &State, t: &TaskRef, reply: &str) -> u64 {
    if !reply.contains(OPEN) {
        return 0;
    }
    let mut h = DefaultHasher::new();
    let older = s.threads.get(t).is_some_and(|v| v.older);
    (with(s, t, |talk| talk.version), older).hash(&mut h);
    // Their sizes come once they are decoded.
    s.interactive.pictures.borrow().values().for_each(|p| p.size().hash(&mut h));
    h.finish() | 1
}

fn faint(said: &str) -> El {
    text(said.to_owned()).font(type_::SMALL.italic()).color(theme::faint())
}

/// A block of the reply `item`.
pub fn block(s: &State, t: &TaskRef, item: &str, source: &str, closed: bool, offset: usize, width: f32) -> El {
    let key = block_key(item, offset);
    let frame = || col().key(format!("a2ui@{offset}")).w_full().py(8.0);
    if !closed {
        return with(s, t, |talk| frame().child(blocked(talk, t, &key, "The block has no closing </a2ui> line: the reply ended before it.", source)));
    }
    let more = s.threads.get(t).is_some_and(|v| v.older);
    let shown = with(s, t, |talk| match talk.surfaces.view(&key)? {
        View::Failed { missing: Some(_), .. } if more => {
            let to = t.clone();
            let load = ui::tap(format!("{key}/older"), "Load earlier messages")
                .hover_brightness(1.4)
                .child(text("Load earlier messages").font(type_::SMALL).color(theme::accent()))
                .on_press(move |s: &mut State| s.older(&to));
            Some(row().w_full().flex_wrap().gap(4.0).child(faint("This changes an interactive reply from earlier in the thread.")).child(load))
        }
        View::Failed { error, .. } => Some(blocked(talk, t, &key, &error, source)),
        View::Drawn { superseded: true, .. } => Some(faint("Interactive reply updated below")),
        View::Drawn { removed: true, .. } => Some(faint("Interactive reply removed")),
        View::Drawn { surfaces, .. } => {
            let one = |shown: &Shown| Some(drawn(s, talk, t, shown, width)?.key(format!("surface/{}", shown.id)));
            Some(col().w_full().gap(8.0).children(surfaces.iter().filter_map(one)))
        }
    });
    frame().child(shown.unwrap_or_else(|| tools::code(source, false)))
}

/// Why a block isn't drawn, with what the agent wrote.
fn blocked(talk: &Talk, t: &TaskRef, key: &str, error: &str, source: &str) -> El {
    let open = talk.sources.iter().any(|k| k == key);
    let (to, of) = (t.clone(), key.to_owned());
    let title = row()
        .gap(6.0)
        .items_center()
        .child(ui::icon(&icons::CIRCLE_ALERT, 13.0, theme::amber()))
        .child(text("This interactive reply couldn't be drawn").font(type_::TOOL).color(theme::fg()));
    let turn = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    let unfold = ui::tap(format!("{key}/source"), "Its source")
        .expanded(open)
        .gap(4.0)
        .hover_brightness(1.4)
        .child(ui::icon(turn, 12.0, theme::faint()))
        .child(text("Its source").font(type_::TOOL).color(theme::faint()))
        .on_press(move |s: &mut State| {
            let talk = talk_of(s, &to);
            let had = talk.sources.len();
            talk.sources.retain(|k| *k != of);
            if talk.sources.len() == had {
                talk.sources.push(of.clone());
            }
            talk.version += 1;
        });
    col()
        .role("note")
        .label("This interactive reply couldn't be drawn")
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(8.0)
        .fill(theme::amber().alpha(0.05))
        .border(1.0, theme::amber().alpha(0.3))
        .child(title)
        .child(text(error.to_owned()).font(type_::TOOL).color(theme::muted()).w_full().wrap_anywhere().selectable(true))
        .child(row().child(unfold))
        .children(open.then(|| tools::code(source, false)))
}

/// A surface, and where the click on it stands.
fn drawn(s: &State, talk: &Talk, t: &TaskRef, shown: &Shown, width: f32) -> Option<El> {
    let surface = talk.surfaces.surface(&shown.id)?;
    let locked = shown.answered || shown.sending;
    let root = Draw { s, talk, t, surface, trigger: None }.one(&Place { surface: shown.id.clone(), id: "root".into(), path: "/".into() }, width)?;
    let body = col().key("body").w_full().child(root);
    let body = if locked { body.opacity(0.55).inert() } else { body };
    let small =
        |said: &str, mark: El| row().gap(4.0).items_center().child(mark).child(text(said.to_owned()).font(TextStyle::new(11.5, 400.0)).color(theme::faint()));
    let stands = match () {
        () if shown.sending => Some(small("Sending to the agent…", ui::spinner(11.0, theme::faint()))),
        () if shown.answered => Some(small("Sent to the agent", ui::icon(&icons::CHECK, 11.0, theme::faint()))),
        () => None,
    };
    Some(col().w_full().gap(4.0).busy(shown.sending).child(body).children(stands))
}

/// What is drawn for the components of a surface.
#[derive(Clone, Copy)]
struct Draw<'a> {
    s: &'a State,
    talk: &'a Talk,
    t: &'a TaskRef,
    surface: &'a Surface,
    /// The dialog that whatever is drawn here opens.
    trigger: Option<&'a Place>,
}

/// Text that reads the same without Markdown, on one line.
fn is_plain(said: &str) -> bool {
    let marked = said.contains(['*', '_', '`', '[', '<', '|', '~', '\n', '#', '!', '>']) || said.contains("://");
    let listed = said.starts_with(['-', '+']) || said.starts_with(|c: char| c.is_ascii_digit()) && said.contains(". ");
    // It may name a task: a letter, a dash and a digit.
    let named = said.split('-').skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_digit()));
    !(marked || listed || named)
}

impl Draw<'_> {
    fn one(&self, at: &Place, width: f32) -> Option<El> {
        let c = self.surface.component(&at.id)?;
        let scope = at.scope(self.surface);
        let said = |name: &str| scope.text(c, name);
        let is = |name: &str, what: &str| c.props.get(name).is_some_and(|v| v == what);
        let problem = scope.problems(c).into_iter().find(|p| !p.warning).map(|p| p.message);
        let el = match c.kind.as_str() {
            "Text" if is("variant", "caption") => text(said("text")).font(type_::SMALL).color(theme::muted()).wrap().selectable(true),
            "Text" => {
                let said = said("text");
                if is_plain(&said) { text(said).font(type_::MESSAGE).color(theme::fg()).wrap().selectable(true) } else { markdown::view(&said, width, false) }
            }
            "Image" => {
                let (url, called) = (said("url"), said("description"));
                self.s.interactive.picture(self.s, &url).map_or_else(|| link(at, &url, "Image", &called), |image| self.image(c, &image, &called, width))
            }
            "Video" => link(at, &said("url"), "Video", ""),
            "AudioPlayer" => link(at, &said("url"), "Audio", &said("description")),
            "Icon" => {
                let name = said("name");
                ui::icon(glyph(&name), 16.0, theme::muted()).label(name)
            }
            "Divider" if is("axis", "vertical") => el().w(1.0).min_h(16.0).self_stretch().fill(theme::line()),
            "Divider" => ui::line(),
            "Row" => self.across(at, c, width),
            "Column" => self.down(at, c, width, GAP),
            "List" if is("direction", "horizontal") => {
                row().key(at.key("")).w_full().child(row().scroll_x().gap(8.0).items_start().children(self.children(at, c, width).into_iter().map(|(_, e)| e)))
            }
            "List" => self.down(at, c, width, 8.0),
            "Card" => {
                let inside = self.child(at, c, "child", width - 26.0);
                col().w_full().padding(12.0).radius(8.0).fill(theme::panel().alpha(0.6)).border(1.0, theme::line()).children(inside)
            }
            "Tabs" => self.tabs(at, c, width),
            "Modal" => {
                let id = c.props.get("trigger")?.as_str()?.to_owned();
                Draw { trigger: Some(at), ..*self }.one(&Place { id, ..at.clone() }, width)?
            }
            "Button" => self.button(at, c, problem.is_some()),
            "TextField" => self.text_field(at, c, problem),
            "CheckBox" => {
                let on = c.props.get("value").and_then(|v| scope.resolve(v)) == Some(Value::Bool(true));
                let (t, to) = (self.t.clone(), at.clone());
                let mark = ui::check_box(at.key(""), &said("label"), on).on_press(move |s: &mut State| talk_of(s, &t).put(&to, json!(!on)));
                row().gap(8.0).flex_wrap().items_center().child(mark).children(problem.map(|p| wrong(&p)))
            }
            "ChoicePicker" => self.choices(at, c, problem),
            "Slider" => self.slider(at, c),
            "DateTimeInput" => self.date(at, c, problem),
            _ => return None,
        };
        Some(if self.trigger.is_some() && c.kind != "Button" && c.kind != "Modal" { self.opens(at, el) } else { el })
    }

    /// A picture that came in the reply itself.
    fn image(&self, c: &Component, image: &Image, called: &str, width: f32) -> El {
        let [w, h] = image.size().map_or([1.0, 1.0], |[w, h]| [w as f32, h as f32]);
        let frame = |w: f32, h: f32, round: f32| row().role("img").label(called.to_owned()).size(w, h).clip_rounded(round);
        let within = |most: f32| {
            let by = (width / w).min(most / h).min(1.0);
            frame(w * by, h * by, 6.0).pixels(image.pixels())
        };
        match c.props.get("variant").and_then(Value::as_str).unwrap_or_default() {
            "icon" => frame(24.0, 24.0, 6.0).pixels_fit(image.pixels(), SurfaceFit::Fill),
            "avatar" => frame(36.0, 36.0, 18.0).pixels_fit(image.pixels(), SurfaceFit::Fill),
            "smallFeature" => within(96.0),
            "mediumFeature" => within(192.0),
            "header" => within(160.0),
            _ => within(320.0),
        }
    }

    /// Whatever isn't a button and opens a dialog.
    fn opens(&self, at: &Place, inside: El) -> El {
        let (t, dialog) = (self.t.clone(), self.trigger.cloned());
        ui::tap(at.key("open"), "Open").hover_brightness(1.2).child(inside.inert()).on_press(move |s: &mut State| {
            if let Some(at) = &dialog {
                s.over = Some(Over::Reply(t.clone(), at.clone()));
            }
        })
    }

    fn child(&self, at: &Place, c: &Component, name: &str, width: f32) -> Option<El> {
        let id = c.props.get(name)?.as_str()?.to_owned();
        self.one(&Place { id, ..at.clone() }, width)
    }

    /// Its children, each with its component.
    fn children(&self, at: &Place, c: &Component, width: f32) -> Vec<(&Component, El)> {
        let Some(children) = c.props.get("children") else { return Vec::new() };
        let all = at.scope(self.surface).children(children);
        let several = all.len();
        let one = |(i, child): (usize, huntaway_a2ui::Child)| {
            let of = self.surface.component(&child.id)?;
            let place = Place { surface: at.surface.clone(), id: child.id, path: child.path.unwrap_or_else(|| at.path.clone()) };
            let drawn = self.one(&place, width)?;
            // What stands in a list keeps its own key; a wrap holds its place among the others.
            Some((of, col().key(format!("{i}:{}", place.id)).min_w(0.0).child(drawn)))
        };
        let mut out = Vec::with_capacity(several);
        out.extend(all.into_iter().enumerate().filter_map(one));
        out
    }

    fn across(&self, at: &Place, c: &Component, width: f32) -> El {
        let weight = |c: &Component| c.props.get("weight").and_then(Value::as_f64).filter(|w| *w > 0.0).map(|w| w as f32);
        let children = self.children(at, c, width).into_iter().map(|(of, e)| {
            let fills = match of.kind.as_str() {
                "Text" => !is_plain(&at.scope(self.surface).text(of, "text")) && of.props.get("variant").is_none_or(|v| v != "caption"),
                "Column" | "Card" | "List" | "Tabs" | "TextField" | "Slider" | "DateTimeInput" => true,
                _ => false,
            };
            match (weight(of), fills) {
                (Some(w), _) => e.flex_basis(0.0).grow(w),
                (None, true) => e.flex_basis(140.0).grow(1.0),
                (None, false) => e.shrink(),
            }
        });
        let line = row().w_full().flex_wrap().gap(8.0).children(children);
        aligned(line, c, "center")
    }

    fn down(&self, at: &Place, c: &Component, width: f32, gap: f32) -> El {
        let own = c.props.get("align").and_then(Value::as_str).unwrap_or("stretch");
        let children = self.children(at, c, width).into_iter().map(|(_, e)| if own == "stretch" { e.w_full() } else { e.max_w_full() });
        aligned(col().w_full().gap(gap).children(children), c, "stretch")
    }

    fn tabs(&self, at: &Place, c: &Component, width: f32) -> El {
        let scope = at.scope(self.surface);
        let all = c.props.get("tabs").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let now = self.talk.tabs.get(at).copied().unwrap_or(0).min(all.len().saturating_sub(1));
        let one = |(i, tab): (usize, &Value)| {
            let title = scope.resolve(&tab["title"]).as_ref().map(words).unwrap_or_default();
            let (on, t, to) = (i == now, self.t.clone(), at.clone());
            ui::tap(at.key(&format!("tab/{i}")), title.clone())
                .role("tab")
                .a11y_selected(on)
                .hover_brightness(1.2)
                .child(
                    col()
                        .child(row().px(10.0).py(6.0).child(text(title).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() })))
                        .child(el().w_full().h(2.0).fill(if on { theme::accent() } else { rune::Color::TRANSPARENT })),
                )
                .on_press(move |s: &mut State| {
                    let talk = talk_of(s, &t);
                    talk.tabs.insert(to.clone(), i);
                    talk.version += 1;
                })
        };
        let list = row().role("tablist").w_full().flex_wrap().gap(4.0).children(all.iter().enumerate().map(one));
        let inside = all.get(now).and_then(|tab| tab["child"].as_str());
        let inside = inside.and_then(|id| self.one(&Place { id: id.to_owned(), ..at.clone() }, width));
        col().w_full().child(list).child(ui::line()).children(inside.map(|e| col().key(format!("panel/{now}")).w_full().pt(8.0).child(e)))
    }

    /// The first icon and the first words in what a button is around.
    fn label(&self, at: &Place, id: &str) -> (Option<&'static Icon>, String) {
        let Some(c) = self.surface.component(id) else { return (None, String::new()) };
        let scope = at.scope(self.surface);
        match c.kind.as_str() {
            "Icon" => (Some(glyph(&scope.text(c, "name"))), String::new()),
            "Text" => (None, scope.text(c, "text").replace("**", "").replace('`', "").trim().to_owned()),
            _ => {
                let inside = ["children", "child"].iter().filter_map(|k| c.props.get(*k)).flat_map(|v| scope.children(v));
                inside.fold((None, String::new()), |(icon, said), child| {
                    let (its, more) = self.label(at, &child.id);
                    (icon.or(its), if said.is_empty() { more } else { said })
                })
            }
        }
    }

    fn button(&self, at: &Place, c: &Component, disabled: bool) -> El {
        let of = c.props.get("child").and_then(Value::as_str).unwrap_or_default();
        let (icon, said) = self.label(at, of);
        let kind = match c.props.get("variant").and_then(Value::as_str) {
            Some("primary") => Kind::Primary,
            Some("borderless") => Kind::Ghost,
            _ => Kind::Secondary,
        };
        let (t, to, dialog) = (self.t.clone(), at.clone(), self.trigger.cloned());
        let button = match icon {
            Some(icon) if said.is_empty() => {
                let name = self.surface.component(of).map(|c| at.scope(self.surface).text(c, "name")).filter(|n| !n.is_empty());
                ui::icon_button(at.key(""), name.as_deref().unwrap_or("Button"), icon, 28.0).disabled(disabled)
            }
            _ => ui::button(at.key(""), &said, kind, Look { icon, disabled, ..Look::default() }),
        };
        let button = if said.is_empty() && icon.is_none() { button.label(at.id.clone()) } else { button };
        button.on_press(move |s: &mut State, tx: &mut Tx| match &dialog {
            Some(at) => s.over = Some(Over::Reply(t.clone(), at.clone())),
            None => press(s, &t, &to, tx),
        })
    }

    fn text_field(&self, at: &Place, c: &Component, problem: Option<String>) -> El {
        let scope = at.scope(self.surface);
        let (label, now) = (scope.text(c, "label"), scope.text(c, "value"));
        let variant = c.props.get("variant").and_then(Value::as_str).unwrap_or("shortText");
        let fresh = TextEdit::new(now.clone());
        let edit = self.talk.fields.get(at).filter(|f| f.of == now).map_or(&fresh, |f| &f.edit);
        let field = ui::input(at.key(""), &label, &scope.text(c, "placeholder"), edit);
        let field = match variant {
            "longText" => field.min_h(74.0),
            "obscured" => field.single_line().secure(),
            _ => field.single_line(),
        };
        labelled(&label, self.edits(at, field), problem)
    }

    /// Lets what is typed in a field go in the data.
    fn edits(&self, at: &Place, field: El) -> El {
        let bound = self.surface.component(&at.id).and_then(|c| at.scope(self.surface).binding(c, "value"));
        if bound.is_none() {
            return field.read_only(true);
        }
        let (t, to, of, on) = (self.t.clone(), at.clone(), self.t.clone(), at.clone());
        field.on_edit_opt(move |s: &mut State| talk_of(s, &t).field(&to)).on_input_change(move |s: &mut State, _: &mut Tx| talk_of(s, &of).typed(&on))
    }

    fn choices(&self, at: &Place, c: &Component, problem: Option<String>) -> El {
        let scope = at.scope(self.surface);
        let is = |name: &str, what: &str| c.props.get(name).is_some_and(|v| v == what);
        let (many, chips, label) = (is("variant", "multipleSelection"), is("displayStyle", "chips"), scope.text(c, "label"));
        let picked: Vec<String> = match c.props.get("value").and_then(|v| scope.resolve(v)) {
            Some(Value::Array(all)) => all.iter().map(words).collect(),
            _ => Vec::new(),
        };
        let narrows = c.props.get("filterable") == Some(&Value::Bool(true));
        let empty = TextEdit::default();
        let filter = self.talk.filters.get(at).unwrap_or(&empty);
        let wanted = filter.text.trim().to_lowercase();
        let options = c.props.get("options").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let options = options.iter().map(|o| {
            let value = words(&o["value"]);
            let label = scope.resolve(&o["label"]).as_ref().map(words).filter(|l| !l.is_empty()).unwrap_or_else(|| value.clone());
            (value, label)
        });
        let one = |(value, said): (String, String)| {
            let on = picked.contains(&value);
            let next = match (many, on) {
                (false, _) => vec![value.clone()],
                (true, true) => picked.iter().filter(|v| **v != value).cloned().collect(),
                (true, false) => picked.iter().cloned().chain([value.clone()]).collect::<Vec<_>>(),
            };
            let key = at.key(&format!("option/{value}"));
            let (t, to) = (self.t.clone(), at.clone());
            let line = match () {
                () if chips => ui::tap(key, said.clone())
                    .a11y_selected(on)
                    .max_w_full()
                    .px(10.0)
                    .py(4.0)
                    .radius(13.0)
                    .fill(if on { theme::accent().alpha(0.15) } else { theme::panel() })
                    .border(1.0, if on { theme::accent().alpha(0.6) } else { theme::line() })
                    .hover_brightness(1.2)
                    .child(text(said).font(type_::TOOL).color(if on { theme::fg() } else { theme::muted() }).shrink().wrap()),
                () if many => ui::check_box(key, &said, on),
                () => radio(key, &said, on),
            };
            line.on_press(move |s: &mut State| talk_of(s, &t).put(&to, json!(next)))
        };
        let shown = options.filter(|(_, said)| wanted.is_empty() || said.to_lowercase().contains(&wanted)).map(one);
        let list = if chips { row().flex_wrap().gap(6.0) } else { col().gap(6.0).items_start() };
        let list = list.w_full().role(if many { "group" } else { "radiogroup" }).label(label.clone()).children(shown);
        let (t, to) = (self.t.clone(), at.clone());
        let (of, on) = (self.t.clone(), at.clone());
        let narrow = narrows.then(|| {
            ui::input(at.key("filter"), "Filter", "Filter", filter)
                .single_line()
                .on_edit_opt(move |s: &mut State| Some(talk_of(s, &t).filters.entry(to.clone()).or_default()))
                .on_input_change(move |s: &mut State, _: &mut Tx| {
                    let _ = &on;
                    talk_of(s, &of).version += 1;
                })
        });
        labelled(&label, col().w_full().gap(6.0).children(narrow).child(list), problem)
    }

    fn slider(&self, at: &Place, c: &Component) -> El {
        let scope = at.scope(self.surface);
        let number = |name: &str, or: f64| c.props.get(name).and_then(|v| scope.resolve(v)).and_then(|v| v.as_f64()).unwrap_or(or);
        let (least, most, steps) = (number("min", 0.0), number("max", 100.0), number("steps", 0.0));
        let (label, now) = (scope.text(c, "label"), number("value", least));
        let (t, to) = (self.t.clone(), at.clone());
        let step = if steps > 0.0 { (most - least) / steps } else { 0.0 };
        let track = Slider::new(at.key(""), now as f32)
            .range(least as f32..=(most.max(least)) as f32)
            .step(step as f32)
            .label(if label.is_empty() { "Value" } else { &label })
            .hide_label()
            .fill()
            .on_change(move |s: &mut State, now: f32, _| {
                // Its steps as the agent counts them, without what a smaller number adds to them.
                let n = if step > 0.0 { least + ((f64::from(now) - least) / step).round() * step } else { f64::from(now) };
                let n = (n * 1e6).round() / 1e6;
                talk_of(s, &t).put(&to, if n.fract() == 0.0 { json!(n as i64) } else { json!(n) });
            })
            .build(&ui::kit());
        let small = |said: String| text(said).font(type_::BUTTON).color(theme::muted());
        let head = row().w_full().justify_between().gap(8.0).child(small(label).shrink().wrap()).child(small(scope.text(c, "value")));
        col().w_full().gap(6.0).child(head).child(track)
    }

    fn date(&self, at: &Place, c: &Component, problem: Option<String>) -> El {
        let scope = at.scope(self.surface);
        let off = |name: &str| c.props.get(name) == Some(&Value::Bool(false));
        let of = When::of(!off("enableDate"), c.props.get("enableTime") == Some(&Value::Bool(true)));
        let (label, now) = (scope.text(c, "label"), scope.text(c, "value"));
        // What the agent wrote is shown as the field takes it; what is typed stays as it is typed.
        let fresh = TextEdit::new(of.shown(&now));
        let edit = self.talk.fields.get(at).filter(|f| f.of == now).map_or(&fresh, |f| &f.edit);
        let field = ui::input(at.key(""), &label, of.hint(), edit).single_line();
        let ends = [("min", "From"), ("max", "To")].into_iter().filter_map(|(name, said)| {
            let end = of.shown(&scope.text(c, name));
            (!end.is_empty()).then(|| format!("{said} {end}"))
        });
        let ends = ends.collect::<Vec<_>>().join(" · ");
        let said = if of.takes(&edit.text) { problem } else { Some(format!("Write it as {}.", of.hint())) };
        let note = (!ends.is_empty()).then(|| text(ends).font(type_::FAINT).color(theme::faint()));
        let field = col().w_full().gap(4.0).child(self.edits(at, field)).children(note);
        labelled(&label, field, said)
    }
}

/// What a date's field takes (`forInput` in dates.ts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Date,
    Time,
    Both,
}

impl When {
    fn of(date: bool, time: bool) -> Self {
        match (date, time) {
            (true, true) => Self::Both,
            (false, true) => Self::Time,
            _ => Self::Date,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Date => "YYYY-MM-DD",
            Self::Time => "HH:MM",
            Self::Both => "YYYY-MM-DDTHH:MM",
        }
    }

    /// A date from the agent (RFC 3339) as the field has it.
    fn shown(self, value: &str) -> String {
        let cut = |said: &str, n: usize| said.chars().take(n).collect::<String>();
        let (date, time) = value.split_once('T').map_or((value, None), |(d, t)| (d, Some(t)));
        match self {
            Self::Time => cut(time.unwrap_or(value), 5),
            Self::Date => cut(value, 10),
            Self::Both if value.is_empty() => String::new(),
            Self::Both => format!("{}T{}", cut(date, 10), time.map_or_else(|| "00:00".into(), |t| cut(t, 5))),
        }
    }

    /// Whether something typed is one, or nothing.
    fn takes(self, said: &str) -> bool {
        let hint = self.hint();
        let fits = said.chars().zip(hint.chars()).all(|(c, h)| if h.is_ascii_alphabetic() && h != 'T' { c.is_ascii_digit() } else { c == h });
        let number = |from: usize| said.get(from..from + 2).and_then(|n| n.parse::<u8>().ok()).unwrap_or(1);
        let (month, day, hour, minute) = match self {
            Self::Date => (number(5), number(8), 0, 0),
            Self::Time => (1, 1, number(0), number(3)),
            Self::Both => (number(5), number(8), number(11), number(14)),
        };
        let real = (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60;
        said.is_empty() || said.len() == hint.len() && fits && real
    }
}

fn aligned(of: El, c: &Component, or: &str) -> El {
    let said = |name: &str| c.props.get(name).and_then(Value::as_str);
    let of = match said("justify").unwrap_or("start") {
        "center" => of.justify_center(),
        "end" => of.justify_end(),
        "spaceBetween" => of.justify_between(),
        "spaceAround" => of.justify_around(),
        "spaceEvenly" => of.justify_evenly(),
        _ => of,
    };
    match said("align").unwrap_or(or) {
        "center" => of.items_center(),
        "end" => of.items_end(),
        "stretch" => of.items_stretch(),
        _ => of.items_start(),
    }
}

fn wrong(what: &str) -> El {
    text(what.to_owned()).role("alert").font(type_::SMALL).color(theme::red()).wrap()
}

fn labelled(label: &str, control: El, problem: Option<String>) -> El {
    let name = (!label.is_empty()).then(|| text(label.to_owned()).font(type_::BUTTON).color(theme::muted()).w_full().wrap());
    col().w_full().gap(6.0).children(name).child(control).children(problem.map(|p| wrong(&p)))
}

/// One of several of which one is picked.
fn radio(key: String, label: &str, on: bool) -> El {
    let ring = row().center().size(15.0, 15.0).radius(7.5).border(if on { 4.5 } else { 1.0 }, if on { theme::accent() } else { theme::line_strong() });
    ui::tap(key, label)
        .role("radio")
        .a11y_selected(on)
        .gap(8.0)
        .child(ring.fill(theme::bg()))
        .child(text(label.to_owned()).font(type_::NAV).color(theme::fg()).shrink().wrap())
}

/// A picture, a film or a sound: the app fetches none, and the browser opens it.
fn link(at: &Place, url: &str, what: &str, label: &str) -> El {
    let said = if label.is_empty() { what } else { label };
    let web = ["http://", "https://"].iter().any(|p| url.get(..p.len()).is_some_and(|u| u.eq_ignore_ascii_case(p)));
    let ink = if web { theme::accent() } else { theme::muted() };
    let of = ui::tap(at.key(""), said)
        .gap(6.0)
        .child(ui::icon(&icons::EXTERNAL_LINK, 13.0, ink))
        .child(text(said.to_owned()).font(type_::NAV).color(ink).shrink().wrap());
    let url = url.to_owned();
    if !web {
        return of.disabled(true);
    }
    of.hover_brightness(1.3).help(url.clone()).on_press(move |_: &mut State, tx: &mut Tx| {
        let _opened = tx.open_url(&url);
    })
}

/// What a press on a component does: it goes to the agent, or opens a link.
fn press(s: &mut State, t: &TaskRef, at: &Place, tx: &mut Tx) {
    let talk = talk_of(s, t);
    if talk.surfaces.is_locked(&at.surface) {
        return;
    }
    let Some((surface, c)) = talk.component(at) else { return };
    let scope = at.scope(surface);
    if scope.problems(c).iter().any(|p| !p.warning) {
        return;
    }
    let child = c.props.get("child").and_then(Value::as_str).and_then(|id| surface.component(id));
    let label = child.and_then(|c| c.props.get("text")?.as_str()).map(str::trim).filter(|l| !l.is_empty()).map(|l| format!("Clicked “{l}”"));
    match c.props.get("action").and_then(|a| scope.press(a)) {
        Some(Pressed::Open(url)) => {
            let _opened = tx.open_url(&url);
        }
        Some(Pressed::Event(Event { name, context, .. })) => {
            let action = Action { surface: at.surface.clone(), name, source: at.id.clone(), context };
            send(s, t, &action, label.as_deref());
        }
        None => {}
    }
}

fn send(s: &mut State, t: &TaskRef, action: &Action, label: Option<&str>) {
    let Some(client) = s.client.clone() else { return };
    let said = action_message(action, label);
    let mark = |s: &mut State, t: &TaskRef, surface: &str, on: bool| {
        let talk = talk_of(s, t);
        talk.surfaces.send(surface, on);
        talk.version += 1;
    };
    mark(s, t, &action.surface, true);
    // Its dialog closes with it: the surface is locked from here on.
    if matches!(&s.over, Some(Over::Reply(of, _)) if of == t) {
        s.over = None;
    }
    let (t, surface) = (t.clone(), action.surface.clone());
    s.when(client.call(&t.host, "tasks.send", json!({ "id": t.id, "text": said })), move |s, answer, _| {
        if let Err(why) = answer {
            mark(s, &t, &surface, false);
            s.say(why.text);
        }
    });
}

/// Opens the dialog of the component `id` of a surface.
pub fn open(s: &mut State, t: &TaskRef, surface: &str, id: &str) {
    s.over = Some(Over::Reply(t.clone(), Place { surface: surface.into(), id: id.into(), path: "/".into() }));
}

/// The dialog that a component of a reply opened.
pub fn dialog(s: &State, t: &TaskRef, at: &Place, (width, height): (f32, f32)) -> Option<El> {
    let wide = (width - 48.0).min(560.0);
    let inside = with(s, t, |talk| {
        let (surface, c) = talk.component(at).filter(|_| !talk.surfaces.is_locked(&at.surface))?;
        Draw { s, talk, t, surface, trigger: None }.child(at, c, "content", wide - 42.0)
    })?;
    let body = ui::scroller("reply/dialog/body").max_h(height * 0.7).child(inside);
    let close = |s: &mut State, tx: &mut Tx| s.close_over(tx);
    let shut = ui::button("reply/dialog/close", "Close", Kind::Secondary, Look::default()).on_press(close);
    Some(ui::dialog("reply/dialog", "From the reply", wide, vec![body], row().w_full().justify_end().child(shut), close))
}

/// A click in the message `id`, as a line that opens to what it sent the agent.
pub fn click(t: &TaskRef, id: &str, click: &Click, open: bool) -> El {
    let said = if click.label.is_empty() { click.action.name.clone() } else { click.label.clone() };
    let (to, of) = (t.clone(), id.to_owned());
    let line = ui::tap(format!("click/{id}"), said.clone())
        .expanded(open)
        .gap(6.0)
        .hover_brightness(1.2)
        .help("What it sent the agent")
        .child(ui::icon(&icons::MOUSE_POINTER_CLICK, 13.0, theme::faint()))
        .child(text(said).font(type_::BUBBLE).color(theme::fg()).shrink().wrap_anywhere())
        .on_press(move |s: &mut State| crate::thread::toggle(s, &to, &of));
    let sent = open.then(|| {
        if click.action.context.is_empty() {
            return text(click.action.name.clone()).font(type_::CODE).color(theme::muted());
        }
        let lines = click.action.context.iter().map(|(k, v)| format!("{k}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_owned)));
        tools::code(&lines.collect::<Vec<_>>().join("\n"), false)
    });
    col().key(format!("clicked/{id}")).max_w_full().gap(6.0).child(line).children(sent)
}

/// The icons of the catalog, in the board's own set.
fn glyph(name: &str) -> &'static Icon {
    match name {
        "accountCircle" => &icons::CIRCLE_USER,
        "add" => &icons::PLUS,
        "arrowBack" => &icons::ARROW_LEFT,
        "arrowForward" => &icons::ARROW_RIGHT,
        "attachFile" => &icons::PAPERCLIP,
        "calendarToday" => &icons::CALENDAR,
        "call" => &icons::PHONE,
        "camera" => &icons::CAMERA,
        "check" => &icons::CHECK,
        "close" => &icons::X,
        "delete" => &icons::TRASH_2,
        "download" => &icons::DOWNLOAD,
        "edit" => &icons::PENCIL,
        "event" => &icons::CALENDAR_DAYS,
        "error" => &icons::CIRCLE_ALERT,
        "fastForward" => &icons::FAST_FORWARD,
        "favorite" => &icons::HEART,
        "favoriteOff" => &icons::HEART_OFF,
        "folder" => &icons::FOLDER,
        "help" => &icons::CIRCLE_HELP,
        "home" => &icons::HOUSE,
        "info" => &icons::INFO,
        "locationOn" => &icons::MAP_PIN,
        "lock" => &icons::LOCK,
        "lockOpen" => &icons::LOCK_OPEN,
        "mail" => &icons::MAIL,
        "menu" => &icons::MENU,
        "moreVert" => &icons::ELLIPSIS_VERTICAL,
        "moreHoriz" => &icons::ELLIPSIS,
        "notificationsOff" => &icons::BELL_OFF,
        "notifications" => &icons::BELL,
        "pause" => &icons::PAUSE,
        "payment" => &icons::CREDIT_CARD,
        "person" => &icons::USER,
        "phone" => &icons::SMARTPHONE,
        "photo" => &icons::IMAGE,
        "play" => &icons::PLAY,
        "print" => &icons::PRINTER,
        "refresh" => &icons::REFRESH_CW,
        "rewind" => &icons::REWIND,
        "search" => &icons::SEARCH,
        "send" => &icons::SEND,
        "settings" => &icons::SETTINGS,
        "share" => &icons::SHARE_2,
        "shoppingCart" => &icons::SHOPPING_CART,
        "skipNext" => &icons::SKIP_FORWARD,
        "skipPrevious" => &icons::SKIP_BACK,
        "star" => &icons::STAR,
        "starHalf" => &icons::STAR_HALF,
        "starOff" => &icons::STAR_OFF,
        "stop" => &icons::SQUARE,
        "upload" => &icons::UPLOAD,
        "visibility" => &icons::EYE,
        "visibilityOff" => &icons::EYE_OFF,
        "volumeDown" => &icons::VOLUME_1,
        "volumeMute" => &icons::VOLUME_X,
        "volumeOff" => &icons::VOLUME_OFF,
        "volumeUp" => &icons::VOLUME_2,
        "warning" => &icons::TRIANGLE_ALERT,
        _ => &icons::CIRCLE,
    }
}
