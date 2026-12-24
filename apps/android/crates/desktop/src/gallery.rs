//! The images that a project's tasks generated (apps/web/src/components/images/GalleryPage.tsx).

use std::collections::HashMap;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::message::Attached;
use rune::tok::TextStyle;
use rune::{El, col, row, spacer, text};
use serde::Deserialize;
use serde_json::json;

use crate::action::{self, Action};
use crate::confirm::{self, Confirm};
use crate::page::Page;
use crate::reads::Got;
use crate::settings::{faint, help};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{attach, icons};

/// This many are shown at first, and so many more each time.
const SHOWN: usize = 24;
const LEAST: f32 = 210.0;
const GAP: f32 = 16.0;
const ABOUT: &str = "Images this project's tasks generated. Any task's agent (Claude Code, Codex or an ACP agent) can make them, with the Antigravity or Codex (GPT Image) account on the project's host: ask for one in the task. An image is attached to the task that made it, which shows it too; the paperclip takes it off or puts it back.";

/// A picture of the project's gallery (`ProjectImage` in packages/contracts).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Image {
    pub id: String,
    pub name: String,
    pub title: String,
    pub prompt: String,
    /// None once the task that made it was deleted.
    pub task_id: Option<String>,
    pub attached: bool,
    pub created_at: String,
}

impl Image {
    pub fn file(&self) -> Attached {
        Attached { id: self.id.clone(), name: self.name.clone(), path: String::new() }
    }
}

#[derive(Default)]
pub struct Ui {
    more: usize,
    /// Attaching one, by its id.
    acts: HashMap<String, Action>,
}

/// The button that a page of a project has for its images.
pub fn opener(host: &str, id: &str) -> El {
    let page = Page::Gallery { host: host.to_owned(), id: id.to_owned() };
    ui::icon_button("project/images", "Generated images", &icons::IMAGES, 28.0).on_press(move |s: &mut State| s.visit(page.clone()))
}

/// Where a page is: what it is a part of, and what it is called.
pub fn crumb(from: &str, to: impl Fn(&mut State) + 'static, glyph: &'static rune::Icon, title: &str) -> El {
    let back = ui::tap("crumb", from.to_owned())
        .hover_brightness(1.4)
        .max_w(260.0)
        .child(text(from.to_owned()).font(TextStyle::new(12.5, 400.0)).color(theme::muted()).shrink().truncate())
        .on_press(move |s: &mut State| to(s));
    let slash = text("/").font(type_::SMALL).color(theme::faint());
    let name = text(title.to_owned()).role("heading").font(type_::TITLE).color(theme::fg()).shrink().truncate();
    row()
        .key("crumbs")
        .shrink()
        .items_center()
        .gap(12.0)
        .child(back)
        .child(slash)
        .child(row().shrink().items_center().gap(6.0).child(ui::icon(glyph, 15.0, theme::accent())).child(name))
}

/// A page under a line of where it is and what can be done there.
pub fn frame(head: El, right: Vec<El>, body: El, width: f32) -> El {
    let head = row().key("header").w_full().h(48.0).px(20.0).gap(8.0).items_center().child(head).child(spacer().key("space")).children(right);
    col().w(width).h_full().fill(theme::bg()).child(head).child(ui::line().key("line")).child(body.grow(1.0))
}

/// Something that isn't there, in a box of its own.
pub fn nothing(body: El) -> El {
    col().key("nothing").w_full().items_center().padding(24.0).radius(12.0).border(1.0, theme::line()).child(body)
}

pub fn view(s: &State, host: &str, id: &str, width: f32) -> El {
    let project = s.project(host, id);
    let (of, to) = (host.to_owned(), id.to_owned());
    let name = project.map_or("Project", |p| p.name.as_str());
    let head = crumb(name, move |s| crate::projects::show(s, &of, &to), &icons::IMAGES, "Images");
    let head = row().shrink().items_center().gap(6.0).child(head).child(help("Images", ABOUT));
    let wide = (width - 48.0).min(1104.0);
    let body = match project {
        None if s.board.loaded => vec![text("Project not found.").font(type_::BODY).color(theme::muted())],
        None => vec![ui::spinner(16.0, theme::accent())],
        Some(_) => pictures(s, host, id, wide),
    };
    let body = ui::scroller("gallery").items_center().child(col().w(wide).py(24.0).gap(20.0).children(body));
    frame(head, Vec::new(), body, width)
}

fn pictures(s: &State, host: &str, id: &str, width: f32) -> Vec<El> {
    let all = match s.read_as::<Vec<Image>>(host, "images.list", json!({ "project_id": id }), None) {
        Got::Asking => return vec![ui::spinner(16.0, theme::accent())],
        Got::Refused(why) => return vec![ui::error_text(&why)],
        Got::Is(all) => all,
    };
    if all.is_empty() {
        let said = "No images yet. Ask a task's agent to generate one, and it shows up here.";
        return vec![nothing(text(said).font(type_::BODY).color(theme::muted()).wrap())];
    }
    let across = ((width + GAP) / (LEAST + GAP)).floor().max(1.0);
    let side = ((width + GAP) / across - GAP).floor();
    let most = SHOWN * (s.gallery.more + 1);
    let cards = all.iter().take(most).map(|i| card(s, host, i, side));
    let grid = row().key("images").role("list").label("Images").w_full().flex_wrap().gap(GAP).children(cards);
    let more = (all.len() > most).then(|| {
        let title = format!("Show more ({})", all.len() - most);
        row()
            .key("more")
            .w_full()
            .justify_center()
            .child(ui::button("gallery/more", &title, Kind::Secondary, Look::default()).on_press(|s: &mut State| s.gallery.more += 1))
    });
    std::iter::once(grid).chain(more).collect()
}

fn card(s: &State, host: &str, i: &Image, side: f32) -> El {
    let at = i.task_id.as_ref().map(|id| TaskRef { host: host.to_owned(), id: id.clone() });
    let task = at.as_ref().and_then(|t| s.task(t));
    let whose = task.map_or("its task", |t| t.key.as_str());
    let by = match task {
        Some(t) => {
            let to = TaskRef::of(t);
            ui::tap(format!("image/{}/task", i.id), t.key.clone())
                .hover_brightness(1.5)
                .help(t.title.clone())
                .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
                .on_press(move |s: &mut State| s.open_task(to.clone()))
        }
        None => text(if i.task_id.is_some() { "Task" } else { "Deleted task" }).font(TextStyle::new(11.5, 400.0)).color(theme::faint()),
    };
    let when = text(format!("· {}", time_ago(&i.created_at, s.now))).font(TextStyle::new(11.5, 400.0)).color(theme::faint());
    let title = text(i.title.clone()).font(type_::BODY).color(theme::fg()).w_full().truncate().help(i.prompt.clone());
    let words = col().w(0.0).grow(1.0).child(title).child(row().items_center().gap(6.0).child(by).child(when));
    let act = s.gallery.acts.get(&i.id);
    let clip = at.is_some().then(|| {
        let says = if i.attached { format!("Take it off {whose}") } else { format!("Attach it to {whose}") };
        let (host, id, to) = (host.to_owned(), i.id.clone(), !i.attached);
        let mark = ui::icon(&icons::PAPERCLIP, 13.0, if i.attached { theme::accent() } else { theme::muted() });
        let clip = ui::tap(format!("image/{}/attach", i.id), says.clone()).center().size(26.0, 26.0).radius(6.0).hover(theme::hover()).help(says);
        clip.a11y_selected(i.attached).disabled(act.is_some_and(Action::busy)).child(mark).on_press(move |s: &mut State| {
            let at = id.clone();
            action::run(
                s,
                &host,
                "images.attach",
                json!({ "id": id, "attached": to }),
                move |s| s.gallery.acts.entry(at.clone()).or_default(),
                |s, _, _| {
                    s.reread(&["images.list", "images.ofTask"]);
                },
            );
        })
    });
    let (to, id, called) = (host.to_owned(), i.id.clone(), i.title.clone());
    let remove = ui::icon_button(format!("image/{}/remove", i.id), &format!("Remove {}", i.title), &icons::TRASH_2, 26.0).on_press(move |s: &mut State| {
        confirm::ask(
            s,
            Confirm {
                title: format!("Remove “{called}”?"),
                body: "It goes from the gallery and from its task. The thread that generated it still shows it.".into(),
                does: "Remove",
                host: to.clone(),
                method: "images.remove",
                payload: json!({ "id": id }),
                then: Box::new(|s, _| s.reread(&["images.list", "images.ofTask"])),
            },
        );
    });
    let why = act.and_then(|a| a.error.as_deref()).map(|why| faint(why).color(theme::red()));
    let line = row().w_full().items_start().gap(2.0).child(words).children(clip).child(remove);
    col().key(i.id.clone()).role("listitem").w(side).gap(6.0).child(attach::tile(s, host, &i.file(), &i.title, side)).child(line).children(why)
}
