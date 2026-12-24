//! A subject's guide: the pages its agent publishes, and what the user asks about passages of them.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::pages::{self, PageText, file_ref};
use super::quiz::own_subject;
use super::{change, changed, files, on, subject};
use crate::app::App;
use crate::contract::types::{
    GuideAnchor, GuideComment, GuideFile, GuideFileRef, GuideMessage, GuideMessageBy, GuidePage, LearningGuide, LearningSubject, NewGuideQuestion, Task,
};
use crate::error::{Error, Res, invalid, not_found, unavailable};
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{some, tail, uuid};
use crate::platform::time;
use crate::runs::{self, queue::Outgoing};

const QUOTE_MAX: usize = 2_000;
const BEFORE_MAX: usize = 80;
const QUESTION_MAX: usize = 8_000;

fn no_thread() -> Error {
    unavailable("learning thread", "The subject's thread was deleted, so there is no agent to answer")
}

fn pages_of(c: &Connection, subject: &str) -> Res<Vec<GuidePage>> {
    c.rows("SELECT path, title, content, updated_at FROM learning_guide_pages WHERE subject_id = ? ORDER BY position, path", [subject])
}
fn comments(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<GuideComment>> {
    let sql = "SELECT id, subject_id, number, page, quote, anchor, messages, resolved, created_at, updated_at FROM learning_guide_comments";
    c.rows(&format!("{sql} WHERE {rest} ORDER BY number"), with)
}
fn comments_of(c: &Connection, subject: &str) -> Res<Vec<GuideComment>> {
    comments(c, "subject_id = ?", [subject])
}
fn comment(c: &Connection, id: &str) -> Res<(GuideComment, LearningSubject)> {
    on(c)?;
    let gone = || not_found("question", id);
    let found = comments(c, "id = ?", [id])?.pop().ok_or_else(gone)?;
    let of = subject(c, &found.subject_id).map_err(|_| gone())?;
    Ok((found, of))
}
fn awaits_answer(c: &GuideComment) -> bool {
    !c.resolved && c.messages.last().is_some_and(|m| m.by == GuideMessageBy::User)
}
fn cid(c: &GuideComment) -> String {
    format!("C{}", c.number)
}
fn waiting(c: &Connection, subject: &str) -> Res<Vec<String>> {
    Ok(comments_of(c, subject)?.iter().filter(|c| awaits_answer(c)).map(cid).collect())
}

pub fn get(app: &App, id: &str) -> Res<LearningGuide> {
    app.read(|t| {
        on(t)?;
        let s = subject(t, id)?;
        Ok(LearningGuide { pages: pages_of(t, id)?, comments: comments_of(t, id)?, published_at: s.guide_at, subject_id: s.id })
    })
}

// What the user asks of a passage, which their agent answers under it.

/// A question as its agent is told of it.
fn told(c: &GuideComment, text: &str, again: bool, edited: bool) -> String {
    let place = match &c.anchor.file {
        None => format!("on the page `{}`", c.page),
        Some(file) => {
            let lines = match (c.anchor.start, c.anchor.end) {
                (None, _) => String::new(),
                (Some(start), Some(end)) if end != start => format!(", lines {start} to {end}"),
                (Some(start), _) => format!(", line {start}"),
            };
            format!("in the editor on `{}`{lines}, on the page `{}`", file_ref(file), c.page)
        }
    };
    let quoted = c.quote.split('\n').map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    let about = if c.quote.is_empty() { ":".into() } else { format!(", about:\n\n{quoted}\n") };
    let copy = c.anchor.file.as_ref().filter(|_| edited).map(files::copy_path);
    let copy = copy.map(|at| format!("Their own copy of the file, as they edited it, is `{at}` in your folder.\n\n")).unwrap_or_default();
    let what = if again { "More on" } else { "A question on" };
    let id = cid(c);
    format!(
        "{what} the guide, {id}, {place}{about}\n{text}\n\n{copy}Answer with `guide_answer` (comment {id}): your answer shows under that passage of the guide."
    )
}
async fn tell(app: &App, s: &LearningSubject, c: &GuideComment, text: &str, again: bool) {
    let Some(thread) = &s.task_id else { return };
    let roots = app.read(|t| files::roots(app, t, s)).ok();
    let edited = c.anchor.file.as_ref().zip(roots).is_some_and(|(file, roots)| files::is_edited(&roots, file));
    if let Err(e) = runs::send(app, thread, Outgoing::user(told(c, text, again, edited))).await {
        crate::warn!("learning", "task={thread} the agent wasn't told of {}: {e}", cid(c));
    }
}

fn question(given: &str) -> Res<String> {
    let text = some(given).ok_or_else(|| invalid("text", "write your question"))?;
    if text.chars().count() > QUESTION_MAX {
        return Err(invalid("text", format!("a question is {QUESTION_MAX} characters at most")));
    }
    Ok(text)
}
fn message(by: GuideMessageBy, text: String) -> GuideMessage {
    GuideMessage { by, text, at: time::now() }
}

pub async fn ask(app: &App, id: &str, q: &NewGuideQuestion) -> Res<GuideComment> {
    let (made, s, text) = app.tx(|t| {
        on(t)?;
        let s = subject(t, id)?;
        if s.task_id.is_none() {
            return Err(no_thread());
        }
        let text = question(&q.text)?;
        let quote = q.quote.as_deref().unwrap_or_default().trim();
        if quote.chars().count() > QUOTE_MAX {
            return Err(invalid("quote", "that's a long passage to ask about: select less of it"));
        }
        if !pages_of(t, id)?.iter().any(|p| p.path == q.page) {
            return Err(invalid("page", format!("the guide has no page \"{}\"", q.page)));
        }
        let mut anchor = q.anchor.clone().unwrap_or_default();
        anchor.before = anchor.before.map(|b| tail(&b, BEFORE_MAX).to_owned());
        let n = t.count("UPDATE learning_subjects SET guide_comment_seq = guide_comment_seq + 1 WHERE id = ? RETURNING guide_comment_seq", [id])?;
        let (comment_id, now) = (uuid(), time::now());
        let row = Cols::new()
            .set("id", &comment_id)
            .set("subject_id", id)
            .set("number", n)
            .set("page", &q.page)
            .set("quote", quote)
            .json("anchor", &anchor)
            .json("messages", &[message(GuideMessageBy::User, text.clone())])
            .set("created_at", &now)
            .set("updated_at", &now);
        t.insert("learning_guide_comments", &row)?;
        changed(t, &s, false);
        Ok((comment(t, &comment_id)?.0, s, text))
    })?;
    tell(app, &s, &made, &text, false).await;
    Ok(made)
}
fn write(t: &Tx<'_>, s: &LearningSubject, c: &GuideComment) -> Res<GuideComment> {
    let cols = Cols::new().json("messages", &c.messages).set("resolved", c.resolved).set("updated_at", time::now());
    t.update("learning_guide_comments", &c.id, &cols)?;
    changed(t, s, false);
    Ok(comment(t, &c.id)?.0)
}
pub async fn reply(app: &App, id: &str, given: &str) -> Res<GuideComment> {
    let (after, s, text) = app.tx(|t| {
        let (mut c, s) = comment(t, id)?;
        if s.task_id.is_none() {
            return Err(no_thread());
        }
        let text = question(given)?;
        c.messages.push(message(GuideMessageBy::User, text.clone()));
        c.resolved = false;
        Ok((write(t, &s, &c)?, s, text))
    })?;
    tell(app, &s, &after, &text, true).await;
    Ok(after)
}
pub fn resolve(app: &App, id: &str, resolved: bool) -> Res<GuideComment> {
    app.tx(|t| {
        let (c, s) = comment(t, id)?;
        write(t, &s, &GuideComment { resolved, ..c })
    })
}
pub fn remove_comment(app: &App, id: &str) -> Res<()> {
    app.tx(|t| {
        let (_, s) = comment(t, id)?;
        t.run("DELETE FROM learning_guide_comments WHERE id = ?", [id])?;
        changed(t, &s, false);
        Ok(())
    })
}

// The files its editors show.

pub fn roots(app: &App, id: &str) -> Res<files::Roots> {
    app.read(|t| {
        on(t)?;
        files::roots(app, t, &subject(t, id)?)
    })
}
pub fn file(app: &App, id: &str, file: &GuideFileRef) -> Res<GuideFile> {
    files::read(&roots(app, id)?, file)
}
pub fn save_file(app: &App, id: &str, file: &GuideFileRef, content: &str) -> Res<GuideFile> {
    files::save(&roots(app, id)?, file, content)
}
pub fn reset_file(app: &App, id: &str, file: &GuideFileRef) -> Res<GuideFile> {
    files::reset(&roots(app, id)?, file)
}
/// A ticket for the language server that helps in its editors.
pub fn language_server(app: &App, id: &str, language: &str) -> Res<crate::contract::types::LanguageServerTicket> {
    let files::Roots { repo, work } = roots(app, id)?;
    let work = work.ok_or_else(no_thread)?;
    crate::lsp::open(app, language, repo.as_ref().unwrap_or(&work), &work)
}

// What the thread's agent does with it.

fn refuse<T>(why: impl Into<String>) -> Res<T> {
    Err(invalid("guide", why))
}

/// The Markdown files of a folder and those in it, by their paths there.
fn markdown_in(dir: &std::path::Path, under: &str, into: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = format!("{under}{}", entry.file_name().to_string_lossy());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            markdown_in(&entry.path(), &format!("{name}/"), into);
        } else if name.ends_with(".md") {
            into.push(name);
        }
    }
}

struct Page {
    path: String,
    title: String,
    content: String,
    files: Vec<String>,
}
/// The guide as it is in the thread's folder, once every page and editor of it checks out: with what to look at again.
fn read_pages(dir: &std::path::Path, order: &[String], roots: &files::Roots, warnings: &mut Vec<String>) -> Res<Vec<Page>> {
    let mut errors = vec![];
    let mut all = vec![];
    for path in order {
        let content = std::fs::read(dir.join(format!("{path}.md"))).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let checked = pages::check(path, &content);
        errors.extend(checked.errors);
        warnings.extend(checked.warnings);
        for (line, editor) in &checked.editors {
            let (at, name) = (format!("{path}.md:{line}"), file_ref(&editor.file));
            match files::original(roots, &editor.file) {
                Err(Error::NotFound { .. }) => errors.push(format!("{at}: {name} isn't there")),
                Err(e) => errors.push(format!("{at}: {}", e.text())),
                Ok(text) => {
                    let count = text.split('\n').count();
                    if let Some((start, end)) = editor.lines.filter(|(_, end)| *end > count) {
                        errors.push(format!("{at}: {name} has {count} lines, so lines={start}-{end} isn't in it"));
                    }
                }
            }
        }
        let title = pages::title(&content).unwrap_or_else(|| path.clone());
        all.push(Page { path: path.clone(), title, content, files: checked.editors.iter().map(|(_, e)| file_ref(&e.file)).collect() });
    }
    if errors.is_empty() {
        return Ok(all);
    }
    let errors: Vec<String> = errors.iter().map(|e| format!("- {e}")).collect();
    refuse(format!("Not published. Fix these, then call guide_publish again:\n{}", errors.join("\n")))
}

fn replace_pages(t: &Tx<'_>, subject: &str, new: &[Page], now: &str) -> Res<()> {
    let before = pages_of(t, subject)?;
    t.run("DELETE FROM learning_guide_pages WHERE subject_id = ?", [subject])?;
    for (position, page) in new.iter().enumerate() {
        let same = before.iter().find(|p| p.path == page.path && p.title == page.title && p.content == page.content);
        let row = Cols::new()
            .set("subject_id", subject)
            .set("path", &page.path)
            .set("title", &page.title)
            .set("position", i64::try_from(position).unwrap_or_default())
            .set("content", &page.content)
            .set("updated_at", same.map_or(now, |p| &p.updated_at));
        t.insert("learning_guide_pages", &row)?;
    }
    Ok(())
}
/// Moves the questions of the pages that are gone to where their passages are now.
fn rehome(t: &Tx<'_>, subject: &str, new: &[Page]) -> Res<Vec<Value>> {
    let texts: Vec<PageText<'_>> = new.iter().map(|p| PageText { path: &p.path, content: &p.content, files: &p.files }).collect();
    let mut moved = vec![];
    for c in comments_of(t, subject)?.iter().filter(|c| !new.iter().any(|p| p.path == c.page)) {
        if let Some(to) = pages::home(&c.quote, &c.anchor, &texts) {
            t.run("UPDATE learning_guide_comments SET page = ? WHERE id = ?", [to, &c.id])?;
            moved.push(json!({"comment": cid(c), "from": c.page, "to": to}));
        }
    }
    Ok(moved)
}

pub fn publish(app: &App, thread: &Task, given: &[String]) -> Res<Value> {
    let (s, roots) = app.read(|t| {
        let s = own_subject(t, thread, "guide_publish")?;
        let roots = files::roots(app, t, &s).or_else(|_| refuse("The subject's project is gone"))?;
        Ok((s, roots))
    })?;
    let dir = app.dir.documents(&thread.id).join(pages::DIR);
    let folder = pages::DIR;
    let mut found = vec![];
    markdown_in(&dir, "", &mut found);
    found.sort();
    let paths: Vec<String> = found.iter().filter_map(|f| pages::path_of(f)).collect();
    if paths.is_empty() {
        let how = format!("write each page as a Markdown file in {folder}/ in your folder ({folder}/index.md first), then call guide_publish again");
        return refuse(format!("There are no pages to publish: {how}"));
    }
    let unnamed = found.iter().filter(|f| pages::path_of(f).is_none());
    let mut warnings: Vec<String> = unnamed.map(|f| format!("{folder}/{f} isn't published: a page's name is letters, digits, - and _")).collect();
    let (order, left) = pages::order(&paths, given).or_else(refuse)?;
    if order.len() > pages::MAX_PAGES {
        return refuse(format!("A guide has {} pages at most (this has {})", pages::MAX_PAGES, order.len()));
    }
    if !order.iter().any(|p| p == "index") {
        warnings.push(format!("There is no {folder}/index.md: a guide opens on its index page (the subject in a paragraph, and what the pages are)"));
    }
    let new = read_pages(&dir, &order, &roots, &mut warnings)?;
    let moved = app.tx(|t| {
        let now = time::now();
        replace_pages(t, &s.id, &new, &now)?;
        let moved = rehome(t, &s.id, &new)?;
        change(t, &s.id, Cols::new().set("guide_at", now))?;
        changed(t, &s, false);
        Ok(moved)
    })?;
    let one = |p: &Page| json!({"page": p.path, "title": p.title, "words": pages::words(&p.content), "editors": p.files.len()});
    let mut done = json!({"published": new.len(), "pages": new.iter().map(one).collect::<Vec<_>>()});
    if !left.is_empty() {
        done["not_published"] = left.iter().map(|p| format!("{folder}/{p}.md (not in pages)")).collect();
    }
    if !moved.is_empty() {
        done["questions_moved"] = moved.into();
    }
    done["warnings"] = warnings.into();
    done["note"] = "The user reads it on the subject's page, under Guide. Fix what the warnings say and publish again, or tell the user it's ready.".into();
    Ok(done)
}

/// Puts the agent's answer under the passage that was asked about.
pub fn answer(t: &Tx<'_>, thread: &Task, named: &str, given: &str) -> Res<Value> {
    let s = own_subject(t, thread, "guide_answer")?;
    let numbered = |n: i64| comments(t, "subject_id = ? AND number = ?", rusqlite::params![s.id, n]);
    let Some(mut c) = super::quiz::number_of('C', named).map_or(Ok(vec![]), numbered)?.pop() else {
        let open = waiting(t, &s.id)?;
        let open = if open.is_empty() { String::new() } else { format!(" (waiting for an answer: {})", open.join(", ")) };
        return refuse(format!("The guide has no question {named}{open}"));
    };
    let Some(text) = some(given) else { return refuse("guide_answer needs the answer, as the user reads it under the passage (Markdown)") };
    c.messages.push(message(GuideMessageBy::Agent, text));
    write(t, &s, &c)?;
    let note = "The user sees your answer under that passage of the guide.";
    Ok(json!({"comment": cid(&c), "page": c.page, "waiting": waiting(t, &s.id)?, "note": note}))
}

/// What a sitting starts from: the guide's pages, and the questions on it that wait for an answer.
pub fn brief(c: &Connection, s: &LearningSubject) -> Res<(Value, Vec<Value>)> {
    let folder = pages::DIR;
    let listed: Vec<Value> = pages_of(c, &s.id)?.iter().map(|p| json!({"page": p.path, "title": p.title})).collect();
    let guide = json!({
        "published_at": s.guide_at,
        "pages": listed,
        "folder": format!("{folder}/ in your folder: a page is {folder}/<page>.md, published with guide_publish"),
    });
    let one = |c: &GuideComment| {
        let said: Vec<Value> = c.messages.iter().map(|m| json!({"by": m.by, "text": m.text})).collect();
        let mut one = json!({"id": cid(c), "page": c.page});
        if let GuideAnchor { file: Some(file), start, end, .. } = &c.anchor {
            one["file"] = file_ref(file).into();
            one["lines"] = json!(start.map(|s| [s, end.unwrap_or(s)]));
        }
        one["quote"] = c.quote.clone().into();
        one["said"] = said.into();
        one
    };
    Ok((guide, comments_of(c, &s.id)?.iter().filter(|c| awaits_answer(c)).map(one).collect()))
}
