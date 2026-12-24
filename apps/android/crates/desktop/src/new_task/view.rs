//! How the New task dialog looks (apps/web/src/components/layout/newTask/Editor.tsx).

use huntaway_client::logic::details::label_id;
use huntaway_client::logic::new_task::{Place, Plan};
use huntaway_client::logic::query::Kind as Label;
use huntaway_client::logic::tokens::{self, Prefix, Token};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, Span, Tx, col, row, spacer, text};

use super::{DESCRIPTION, MOST_ALSO, blocked, create, on_key, pick_start, places, plan, runs_agents, start_word, starts, written};
use crate::attach;
use crate::pick::{self, Pick};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{badges, complete, dictate, form, icons, links};

/// What its files go with and what is dictated is for.
const HERE: attach::Place = attach::Place::NewTask;
const LABELS: [(Label, &Icon, &str); 3] = [
    (Label::Plan, &icons::SCROLL_TEXT, "Its agent writes a plan for you to agree on first"),
    (Label::Artifact, &icons::SPARKLES, "Its agent publishes a page of its own"),
    (Label::Diagram, &icons::WORKFLOW, "Its agent publishes a diagram"),
];

/// What a prefix is typed for, and what its list is called.
fn about(prefix: Prefix) -> (&'static str, &'static str) {
    match prefix {
        Prefix::Slash => ("a type or label", "Type, label or command"),
        Prefix::In => ("where it goes", "Where it goes"),
        Prefix::Model => ("a model (or several, for a task each)", "Model"),
        Prefix::Effort => ("effort", "Effort"),
        Prefix::After => ("a task to wait for", "Depends on"),
        Prefix::From => ("what its worktree starts from", "Starts from"),
        Prefix::Into => ("a task it merges into", "Merges into"),
        Prefix::Style => ("how its agent writes its replies", "Output style"),
    }
}

fn faint(said: String) -> El {
    text(said).font(type_::SMALL).color(theme::faint())
}

/// Which words of the description are read, and which name nothing.
fn marks(p: &Plan) -> Vec<Span> {
    let ink = |t: &Token| if t.value.is_some() { (theme::accent(), 0.16) } else { (theme::amber(), 0.1) };
    let one = |t: &Token| {
        let (ink, by) = ink(t);
        Span { bg: Some(ink.alpha(by)), ..Span::new(t.start, t.end).color(ink) }
    };
    p.tokens.iter().map(one).collect()
}

/// What could be meant by the word that is typed.
fn words(s: &State, p: &Plan) -> Option<El> {
    let (typed, all) = super::offered(s, p)?;
    let lit = s.new_task.at.min(all.len() - 1);
    let lines = all.into_iter().enumerate().map(|(i, it)| {
        let said = if typed.prefix == Prefix::Style { tokens::style_text(&it.value) } else { it.value.clone() };
        let (typed, value) = (typed.clone(), it.value.clone());
        let line = complete::option(format!("new/word/{}", it.value), it.value.clone(), i == lit).px(8.0).py(4.0).radius(6.0);
        let line = if let Some(hint) = it.hint { line.help(hint) } else { line };
        line.child(text(format!("{}{said}", typed.prefix.written())).font(TextStyle::new(12.0, 400.0).mono()).color(theme::accent()))
            .child(text(it.label).font(TextStyle::new(12.5, 400.0)).color(if i == lit { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
            .on_pointer_move(move |s: &mut State, _| s.new_task.at = i)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                super::complete_with(s, &typed, &value);
                tx.focus(DESCRIPTION, false);
            })
    });
    let name = about(typed.prefix).1;
    let list = ui::scroller("new/words").role("listbox").label(name).max_h(230.0).padding(4.0).child(ui::group(name)).children(lines);
    Some(col().key("new/words/box").w_full().child(ui::line()).child(list))
}

fn editor(s: &State, p: &Plan) -> El {
    let n = &s.new_task;
    let of: Vec<String> = p.legend().iter().map(|(prefix, ..)| format!("{} for {}", prefix.written().trim(), about(*prefix).0)).collect();
    let last = of.len().saturating_sub(1);
    let of = of.into_iter().enumerate().map(|(i, one)| if i == last && i > 0 { format!("or {one}") } else { one }).collect::<Vec<_>>();
    let hint = format!("{} Type {}.", p.placeholder(), of.join(", "));
    let clear = Color::TRANSPARENT;
    let field = ui::input(DESCRIPTION, "Description", &hint, &n.description)
        .min_h(150.0)
        .fill(clear)
        .border(0.0, clear)
        .focus_border(clear)
        .return_inserts_newline(true)
        .spans(marks(p))
        .read_only(n.busy())
        .on_edit(|s: &mut State| &mut s.new_task.description)
        .on_input_change(|s: &mut State, _: &mut Tx| s.new_task.changed())
        .on_focus_change(|s: &mut State, on: bool, _: &mut Tx| s.new_task.typing = on)
        .on_input_paste(|s: &mut State, had, _| attach::paste(s, &HERE, had))
        .on_input_key(on_key)
        .chain_on_key_up(|s: &mut State, k: &KeyEvent, _: &mut Tx| dictate::on_key_up(s, k));
    let field = col().key("scroll").w_full().max_h(320.0).scroll(rune::ScrollSpec { stick_bottom: false }).child(field);
    let refs = complete::refs_view(s, &n.on, &n.description, &n.refs, DESCRIPTION, |s| (&mut s.new_task.description, &mut s.new_task.refs));
    let pad = |e: El| e.px(10.0).py(6.0);
    let shape = col()
        .key("editor")
        .w_full()
        .radius(8.0)
        .fill(theme::panel2())
        .border(1.0, if n.files.over { theme::accent() } else { theme::line() })
        .focus_visible_within_ring(1.0, -1.0, theme::accent().alpha(0.5))
        .child(field)
        .children(refs)
        .children(words(s, p))
        .children(complete::mentions(s, &n.on, &n.description.text).map(pad))
        .children(attach::draft(s, &HERE, &n.files).map(pad));
    attach::drops(shape, &HERE)
}

/// What is taken away with a chip.
enum Gone {
    Words(Vec<Token>),
    Model,
    Effort,
}

/// One thing that is read of the description or was picked before.
struct Chip {
    key: String,
    icon: Option<&'static Icon>,
    label: String,
    help: String,
    gone: Option<(Gone, String)>,
}

impl Chip {
    fn new(key: &str, icon: &'static Icon, label: impl Into<String>) -> Self {
        Self { key: format!("reads/{key}"), icon: Some(icon), label: label.into(), help: String::new(), gone: None }
    }

    /// What it is when nothing says otherwise.
    fn default(key: &str, label: String) -> Self {
        Self { icon: None, ..Self::new(key, &icons::X, label) }
    }

    fn help(self, help: impl Into<String>) -> Self {
        Self { help: help.into(), ..self }
    }

    fn goes(self, words: Vec<Token>, how: impl Into<String>) -> Self {
        let gone = (!words.is_empty()).then(|| (Gone::Words(words), how.into()));
        Self { gone, ..self }
    }

    fn view(self, off: bool) -> El {
        let set = self.icon.is_some();
        let away = self.gone.map(|(gone, how)| {
            ui::icon_button(format!("{}/remove", self.key), &how, &icons::X, 18.0).disabled(off).on_press(move |s: &mut State| {
                match &gone {
                    Gone::Words(words) => s.new_task.untoken(words),
                    Gone::Model => s.new_task.picked.model.clear(),
                    Gone::Effort => s.new_task.picked.effort.clear(),
                }
                s.new_task.refocus = true;
            })
        });
        let shape = row()
            .key(self.key)
            .h(24.0)
            .max_w(256.0)
            .items_center()
            .gap(4.0)
            .pl(6.0)
            .pr(if away.is_some() { 3.0 } else { 7.0 })
            .radius(6.0)
            .border(1.0, theme::line())
            .fill(if set { theme::panel2() } else { Color::TRANSPARENT })
            .children(self.icon.map(|i| ui::icon(i, 12.0, theme::accent())))
            .child(text(self.label).font(type_::SMALL).color(if set { theme::fg() } else { theme::faint() }).shrink().truncate())
            .children(away);
        if self.help.is_empty() { shape } else { shape.help(self.help) }
    }
}

/// How the description and what was picked before are read.
fn reads(s: &State, p: &Plan) -> El {
    let n = &s.new_task;
    let of = |prefix: Prefix| p.tokens.iter().filter(move |t| t.prefix == prefix && t.value.is_some());
    let label_of = |t: &Token| LABELS.iter().find(|(l, ..)| t.value.as_deref() == Some(label_id(*l))).map(|(l, ..)| *l);
    let all = |prefix: Prefix| of(prefix).cloned().collect::<Vec<_>>();
    let mut chips = Vec::new();

    let types: Vec<Token> = of(Prefix::Slash).filter(|t| label_of(t).is_none()).cloned().collect();
    let kind = match p.place {
        Place::Group => Chip::new("type", &icons::FOLDER, "Group task").help("Its agent plans the work across the group"),
        _ if p.scratch => Chip::new("type", &icons::NOTEBOOK_PEN, "Scratch").help("Its agent works in a folder of its own"),
        _ => Chip::new("type", &icons::FOLDER_GIT_2, "Task").help("Its agent works on the code"),
    };
    chips.push(kind.goes(types, "Remove the type"));
    for (label, icon, help) in LABELS.iter().filter(|(l, ..)| p.labels.contains(l)) {
        let words = of(Prefix::Slash).filter(|t| label_of(t) == Some(*label)).cloned().collect();
        chips.push(Chip::new(label_id(*label), icon, label.label()).help(*help).goes(words, "Remove the label"));
    }
    let (icon, name) = match p.place {
        Place::Scratch => (&icons::NOTEBOOK_PEN, format!("No project ({})", p.whereto())),
        Place::Group => (&icons::FOLDER, p.whereto()),
        Place::Project(_) => (&icons::FOLDER_GIT_2, p.inside().map(|p| p.name.clone()).unwrap_or_default()),
    };
    chips.push(Chip::new("in", icon, name).goes(all(Prefix::In), "Go back to where it started"));

    let one = p.runs.first().map(|h| (h, p.run_label(h)));
    if p.named {
        let how = if p.fans_out() { "Don't make a task with this model" } else { "Remove the model" };
        let run = |(i, h)| {
            let words = p.tokens.iter().filter(|t| p.names(t, h)).cloned().collect();
            Chip::new(&format!("model/{i}"), &icons::CPU, p.run_label(h)).goes(words, how)
        };
        chips.extend(p.runs.iter().enumerate().map(run));
    } else if let Some((h, label)) = one.filter(|_| !n.picked.model.is_empty()) {
        let foreign = h.model.is_empty();
        let label = if foreign { n.picked.model.clone() } else { label };
        let help = if foreign { "A Claude model, which this agent doesn't run: it uses the default" } else { "" };
        let gone = Some((Gone::Model, "Use the default model".to_owned()));
        chips.push(Chip { gone, ..Chip::new("model", &icons::CPU, label).help(help) });
    } else {
        chips.push(Chip::default("model", p.default_model()));
    }

    let said = all(Prefix::Effort);
    chips.push(match (p.effort.is_empty(), said.is_empty()) {
        (true, _) => Chip::default("effort", p.default_effort()).goes(said, "Remove the effort"),
        (false, false) => Chip::new("effort", &icons::GAUGE, format!("{} effort", p.effort)).goes(said, "Remove the effort"),
        (false, true) => {
            let gone = Some((Gone::Effort, "Use the default effort".to_owned()));
            Chip { gone, ..Chip::new("effort", &icons::GAUGE, format!("{} effort", p.effort)) }
        }
    });
    match (&p.style, &p.inherits_style) {
        (Some(style), own) => {
            let how = own.as_ref().map_or_else(|| "Use Claude Code's output style".to_owned(), |(_, from)| format!("Use the {from}'s output style"));
            let chip = Chip::new("style", &icons::FEATHER, format!("{style} style"));
            chips.push(chip.help("The output style its Claude agent writes its replies in (Claude Code's /output-style)").goes(all(Prefix::Style), how));
        }
        (None, Some((style, from))) if p.takes_style() => chips.push(Chip::default("style", format!("{style} style (the {from}'s)"))),
        _ => {}
    }
    if let Some(from) = p.start_from.as_ref().filter(|_| !p.scratch) {
        let help = p.from_task().map_or_else(
            || format!("Its worktree starts from {from}"),
            |t| format!("Its worktree starts from {from}'s branch ({}), which its pull request targets", t.title),
        );
        chips.push(Chip::new("from", &icons::GIT_BRANCH, format!("from {from}")).help(help).goes(all(Prefix::From), "Start from the base branch"));
    }
    if let Some((key, t)) = p.merges_into() {
        let help = format!("Its work merges into {key}'s branch ({}), which its pull request targets", t.title);
        chips.push(Chip::new("into", &icons::GIT_MERGE, format!("into {key}")).help(help).goes(all(Prefix::Into), "Merge into the base branch"));
    }
    for (key, t) in p.depends_on() {
        let words = of(Prefix::After).filter(|t| t.value.as_ref() == Some(&key)).cloned().collect();
        let help = format!("Its agent starts once {key} ({}) is merged", t.title);
        chips.push(Chip::new(&format!("after/{key}"), &icons::LINK_2, format!("after {key}")).help(help).goes(words, "Don't wait for it"));
    }
    let off = n.busy();
    let chips = chips.into_iter().map(|c| c.view(off));
    row().key("new/reads").role("group").label("Reads as").w_full().flex_wrap().items_center().gap(6.0).child(faint("Reads as".into())).children(chips)
}

/// What can be typed, each with an example.
fn legend(s: &State, p: &Plan) -> El {
    let off = s.new_task.busy();
    let one = |key: String, example: String, what: String, help: String, types: &'static str| {
        ui::tap(format!("new/type/{key}"), help.clone())
            .gap(4.0)
            .help(help)
            .disabled(off)
            .hover_brightness(1.3)
            .child(text(example).font(TextStyle::new(11.5, 400.0).mono()).color(theme::muted()))
            .child(text(what).font(TextStyle::new(11.5, 400.0)).color(theme::faint()))
            .on_press(move |s: &mut State, tx: &mut Tx| start_word(s, types, tx))
    };
    let all = p.legend().into_iter().map(|(prefix, example, what)| {
        let (types, at) = (prefix.written(), prefix.written().trim());
        one(at.to_owned(), format!("{types}{example}"), what.to_owned(), format!("Type {at} for {}", about(prefix).0), types)
    });
    let mentions = one("@".into(), "@".into(), "mentions a task".into(), "Type @ to mention a task or project by its key".into(), "@");
    row().key("new/legend").w_full().flex_wrap().gap(12.0).children(all).child(mentions)
}

fn switches(s: &State, p: &Plan) -> El {
    let n = &s.new_task;
    let alone = p.inside().is_some() && !p.scratch && !p.fans_out() && p.start_from.is_none() && p.merges_into().is_none();
    let on = p.worktree;
    let tree = alone.then(|| form::switch("new/worktree", "Own git worktree", on, true).on_press(move |s: &mut State| s.new_task.worktree = Some(!on)));
    let start = runs_agents(s, p).then(|| form::switch("new/start", "Start agent now", n.picked.start, true).on_press(pick_start));
    let sets = is_set(s);
    let also = (!p.others().is_empty()).then(|| {
        form::switch("new/also", "Also in other projects", sets, true).on_press(move |s: &mut State| {
            s.new_task.sets = !sets;
            if sets {
                s.new_task.also.clear();
            }
        })
    });
    let asana = links::uses_asana(s, &links::Of::New).then(|| {
        let shape = ui::tap("new/asana", "Link Asana task").h(28.0).px(6.0).gap(6.0).radius(6.0).hover(theme::hover()).help("Link the Asana task this is for");
        shape.child(rune::icon(&icons::ASANA, 12.0)).child(faint("Link Asana task".into())).on_press(links::open_new)
    });
    row()
        .key("switches")
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(16.0)
        .children([tree, start, also].into_iter().flatten().map(|el| el.disabled(n.busy())))
        .child(spacer().key("space"))
        .child(
            row()
                .key("adds")
                .items_center()
                .gap(2.0)
                .children(asana)
                .children(dictate::view(s, &HERE, "new"))
                .child(attach::button("new/attach".into(), &HERE)),
        )
}

fn is_set(s: &State) -> bool {
    s.new_task.sets || !s.new_task.also.is_empty()
}

fn linked(s: &State) -> Option<El> {
    let all = &s.new_task.links;
    let one = |(i, l): (usize, &huntaway_client::model::ExternalLink)| {
        let said = if l.title.is_empty() { &l.url } else { &l.title };
        let inside = vec![rune::icon(&icons::ASANA, 11.0), text(said.clone()).font(type_::SMALL).color(theme::muted()).truncate()];
        let open = badges::link(format!("new/link/{i}"), format!("Open {said}"), &l.url, format!("Asana: {said}"), inside);
        let drop = ui::icon_button(format!("new/link/{i}/drop"), &format!("Unlink {said}"), &icons::X, 18.0).on_press(move |s: &mut State| {
            if i < s.new_task.links.len() {
                s.new_task.links.remove(i);
            }
        });
        row().h(24.0).max_w(280.0).items_center().gap(4.0).pl(6.0).pr(3.0).radius(6.0).border(1.0, theme::line()).child(open.shrink()).child(drop)
    };
    let shown = !all.is_empty() && links::uses_asana(s, &links::Of::New);
    shown.then(|| row().key("new/links").w_full().flex_wrap().gap(6.0).children(all.iter().enumerate().map(one)))
}

/// The other projects of a set, and its title.
fn also(s: &State, p: &Plan) -> Option<El> {
    let (n, all) = (&s.new_task, p.others());
    let own = p.inside().filter(|_| is_set(s) && !all.is_empty())?;
    let full = n.also.len() >= MOST_ALSO;
    let one = |p: &&huntaway_client::model::Project| {
        let (on, id) = (n.also.contains(&p.id), p.id.clone());
        let help = if !on && full { format!("A set takes {MOST_ALSO} other projects at most") } else { p.repo_path.clone() };
        let chip = form::chip(format!("new/also/{}", p.id), &format!("{} {}", p.key, p.name), on).help(help).disabled(n.busy() || (!on && full));
        chip.on_press(move |s: &mut State| {
            let also = &mut s.new_task.also;
            if let Some(at) = also.iter().position(|a| *a == id) {
                also.remove(at);
            } else {
                also.push(id.clone());
            }
        })
    };
    let chips = row().key("projects").role("group").label("Also in").w_full().flex_wrap().items_center().gap(6.0);
    let chips = chips.child(faint("Also in".into())).children(all.iter().map(one));
    let picked: Vec<&str> = all.iter().filter(|p| n.also.contains(&p.id)).map(|p| p.name.as_str()).collect();
    let more = (!picked.is_empty()).then(|| {
        let title = form::input("new/set-title", "Set title", "The set's title", &n.title).read_only(n.busy()).on_edit(|s: &mut State| &mut s.new_task.title);
        let pen = crate::pens::shown_name(s).filter(|_| !s.prefs.threads).map_or_else(|| "a pen named after it".to_owned(), |pen| format!("the {pen} pen"));
        let said = format!(
            "Makes a task in {} and in {}, with this title and description, all on one branch and in {pen}. This one leads: only its agent starts, and it works in all of their worktrees.",
            own.name,
            picked.join(", ")
        );
        col().key("set").w_full().gap(6.0).child(title).child(form::note(&said))
    });
    Some(col().key("new/also-in").w_full().gap(8.0).child(chips).children(more))
}

/// What the button that makes it says.
fn verb(s: &State, p: &Plan) -> String {
    let (starts, waits, count) = (starts(s, p), !p.depends_on().is_empty(), p.runs.len());
    let how = match () {
        () if starts && waits => "Create & queue",
        () if starts => "Create & start",
        () if p.many() => return format!("Create {count} {}s", p.noun()),
        () => return format!("Create {}", p.noun()),
    };
    if p.many() { format!("{how} {count}") } else { how.to_owned() }
}

pub fn view(s: &State, height: f32) -> El {
    plan(s, |p| dialog(s, p, height))
}

fn dialog(s: &State, p: &Plan, height: f32) -> El {
    let n = &s.new_task;
    let choices = p.choices();
    let place = (choices.len() > 1).then(|| {
        let choice = places(s, &choices);
        let now = choice.lines.iter().find(|(id, _)| *id == choice.now).map(|(_, label)| label.clone()).unwrap_or_default();
        pick::opener(Pick::Of(choice), "Where it goes", &now).h(32.0).radius(8.0).w_full().disabled(n.busy())
    });
    let (block, waits) = (blocked(s, p), p.waits());
    let wait = waits.map(|why| if n.when_known { format!("{why} It's created once they're in.") } else { why });
    let warn = |(i, why): (usize, String)| {
        let ink = theme::amber();
        text(why).key(format!("new/warning/{i}")).font(TextStyle::new(11.5, 400.0).lh(16.0)).color(ink).w_full().wrap()
    };
    let notes = p.notes().into_iter().enumerate().map(|(i, said)| form::note(&said).key(format!("new/note/{i}")));
    let body = col()
        .w_full()
        .gap(12.0)
        .pr(8.0)
        .children(place)
        .child(editor(s, p))
        .child(reads(s, p))
        .child(legend(s, p))
        .child(switches(s, p))
        .children(linked(s))
        .children(also(s, p))
        .children(notes)
        .children(block.iter().cloned().chain(wait).enumerate().map(warn));
    let page = ui::scroller("new/page").max_h((height - 170.0).max(160.0)).child(body);
    let another = s.prefs.new_task.another;
    let again = form::switch("new/another", "Add another", another, true).on_press(move |s: &mut State| s.prefer(|p| p.new_task.another = !another));
    let created = n.created.as_ref().map(|key| faint(format!("Created {key}")).key("new/created").truncate());
    let look = Look { busy: n.busy(), disabled: n.files.uploading() || !written(s, p) || block.is_some(), ..Look::default() };
    let foot = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(again)
        .children(created)
        .child(spacer().key("space"))
        .child(ui::button("new/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("new/create", &verb(s, p), Kind::Primary, look).help("Ctrl+Enter").on_press(create));
    let error = n.error.as_ref().map(|why| ui::error_text(why).key("new/error"));
    let foot = col().w_full().gap(8.0).children(error).child(foot);
    let title = format!("New {} {} {}", p.noun(), if p.place == Place::Group { "for" } else { "in" }, p.whereto());
    ui::dialog("new-task", &title, 600.0, vec![submits(page)], submits(foot), State::close_over)
}

/// Ctrl+Enter in `el` makes the task.
fn submits(el: El) -> El {
    el.on_key_preview(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
        let submits = k.key == Key::Enter && k.mods.cmd;
        if submits {
            create(s, tx);
        }
        submits
    })
}
