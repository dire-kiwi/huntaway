//! A subject's guide on the board (apps/server/src/learning/Guide.ts; HE-137, "The guide"). Its agent writes the pages
//! as Markdown files in its thread's folder (`guide/*.md`) and publishes them (`guide_publish`: read, checked, and kept
//! in the board's tables). The user reads it on the subject's page, in editors on the files it names (with a language
//! server: [`crate::lsp`]), and asks about a passage: the question is kept under it and sent to the subject's agent,
//! whose answer (`guide_answer`) shows there. Everything refuses while the `learning` experiment is off.

use std::collections::VecDeque;
use std::path::Path;

use huntaway_board::{Fail, new_id, now};
use huntaway_protocol::contracts::{
    GUIDE_BEFORE_MAX, GUIDE_QUESTION_MAX, GUIDE_QUOTE_MAX, GuideAnchor, GuideComment, GuideFile,
    GuideFileRef, GuideMessage, GuideMessageBy, GuidePage, LanguageServerTicket, LearningGuide,
    NewGuideQuestion,
};
use huntaway_protocol::domain::learning_guide::{awaits_answer, file_ref_text};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::learning::{
    self as rows, CommentRow, NewComment, NewPage, SubjectColumns, SubjectRow,
};
use serde_json::{Value, json};

use super::guide_text::{
    GUIDE_DIR, MAX_PAGES, PageText, check_page, home_of, order_pages, page_path_of, title_of,
    words_in,
};
use super::quiz::number_of;
use super::text::{GuideQuestion, cid, guide_question_text};
use super::{Caller, Learning, ToolFail, changed, not_a_learning_thread, refuse};
use crate::js;
use crate::lsp::LspDirs;

fn no_thread() -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: "learning thread".into(),
        reason: "The subject's thread was deleted, so there is no agent to answer".into(),
    })
}

/// A question as the wire has it.
pub fn comment_wire(c: &CommentRow) -> GuideComment {
    GuideComment {
        id: c.id.clone(),
        subject_id: c.subject_id.clone(),
        number: c.number,
        page: c.page.clone(),
        quote: c.quote.clone(),
        anchor: serde_json::from_value(c.anchor.clone()).unwrap_or(GuideAnchor {
            before: None,
            file: None,
            start: None,
            end: None,
        }),
        messages: serde_json::from_value(c.messages.clone()).unwrap_or_default(),
        resolved: c.resolved,
        created_at: c.created_at.clone(),
        updated_at: c.updated_at.clone(),
    }
}

fn page_wire(p: rows::PageRow) -> GuidePage {
    GuidePage {
        path: p.path,
        title: p.title,
        content: p.content,
        updated_at: p.updated_at,
    }
}

/// A question as the agent reads it.
fn comment_view(c: &GuideComment) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("id".into(), json!(cid(c.number)));
    m.insert("page".into(), json!(c.page));
    if let Some(file) = &c.anchor.file {
        m.insert("file".into(), json!(file_ref_text(file)));
        m.insert(
            "lines".into(),
            match c.anchor.start {
                None => Value::Null,
                Some(s) => json!([s, c.anchor.end.unwrap_or(s)]),
            },
        );
    }
    m.insert("quote".into(), json!(c.quote));
    m.insert(
        "said".into(),
        Value::Array(
            c.messages
                .iter()
                .map(|x| json!({ "by": x.by, "text": x.text }))
                .collect(),
        ),
    );
    Value::Object(m)
}

/// What the user wrote, trimmed, or why it can't be taken.
fn said(text: &str) -> Result<String, Fail> {
    let t = js::trim(text);
    if t.is_empty() {
        return Err(RpcError::invalid("text", "write your question").into());
    }
    if js::len(t) > GUIDE_QUESTION_MAX as usize {
        return Err(RpcError::invalid(
            "text",
            format!("a question is {GUIDE_QUESTION_MAX} characters at most"),
        )
        .into());
    }
    Ok(t.to_owned())
}

/// The entries under a folder as Node's `readdir(dir, { recursive: true })` lists them (each folder's sorted by bytes,
/// the folders after in the order found), as paths from it with `/` between their parts; none when it isn't there.
fn listed(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    let mut queue: VecDeque<(std::path::PathBuf, String)> =
        VecDeque::from([(dir.to_path_buf(), String::new())]);
    while let Some((at, rel)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for n in names {
            let path = if rel.is_empty() {
                n.clone()
            } else {
                format!("{rel}/{n}")
            };
            let full = at.join(&n);
            out.push(path.clone());
            if std::fs::metadata(&full).is_ok_and(|m| m.is_dir()) {
                queue.push_back((full, path));
            }
        }
    }
    out
}

impl Learning {
    fn load_comment(&self, id: &str) -> Result<(CommentRow, SubjectRow), Fail> {
        self.on()?;
        let not_found = || Fail::Error(RpcError::not_found("question", id));
        let comment = self
            .db
            .read(|c| rows::comment(c, id).map_err(Fail::from))?
            .ok_or_else(not_found)?;
        let subject = self
            .db
            .read(|c| rows::subject(c, &comment.subject_id).map_err(Fail::from))?
            .ok_or_else(not_found)?;
        Ok((comment, subject))
    }

    fn load_on(&self, id: &str) -> Result<SubjectRow, Fail> {
        self.on()?;
        self.load(id)
    }

    /// A subject's guide: its pages, and the questions asked on it.
    pub fn guide(&self, id: &str) -> Result<LearningGuide, Fail> {
        let s = self.load_on(id)?;
        let (pages, comments) = self
            .db
            .read(|c| Ok::<_, Fail>((rows::pages(c, &s.id)?, rows::comments(c, &s.id)?)))?;
        Ok(LearningGuide {
            subject_id: s.id.clone(),
            published_at: s.guide_at.clone(),
            pages: pages.into_iter().map(page_wire).collect(),
            comments: comments.iter().map(comment_wire).collect(),
        })
    }

    /// Sends the subject's agent a question of its guide, as the user's. One that can't be sent waits.
    async fn tell(&self, subject: &SubjectRow, comment: &GuideComment, text: &str, again: bool) {
        let Some(task) = &subject.task_id else { return };
        let edited = match &comment.anchor.file {
            None => false,
            Some(f) => self
                .roots(subject)
                .is_ok_and(|roots| self.edited(&roots, f)),
        };
        let q = GuideQuestion {
            number: comment.number,
            page: &comment.page,
            quote: &comment.quote,
            anchor: &comment.anchor,
        };
        self.send(task, &guide_question_text(&q, text, again, edited))
            .await;
    }

    /// Asks about a passage of a page: kept under it, and sent to the subject's agent to answer.
    pub async fn ask_guide(
        &self,
        id: &str,
        question: &NewGuideQuestion,
    ) -> Result<GuideComment, Fail> {
        let subject = self.load_on(id)?;
        if subject.task_id.is_none() {
            return Err(no_thread());
        }
        let text = said(&question.text)?;
        let quote = js::trim(question.quote.as_deref().unwrap_or("")).to_owned();
        if js::len(&quote) > GUIDE_QUOTE_MAX as usize {
            return Err(RpcError::invalid(
                "quote",
                "that's a long passage to ask about: select less of it",
            )
            .into());
        }
        let pages = self
            .db
            .read(|c| rows::pages(c, &subject.id).map_err(Fail::from))?;
        if !pages.iter().any(|p| p.path == question.page) {
            return Err(RpcError::invalid(
                "page",
                format!("the guide has no page \"{}\"", question.page),
            )
            .into());
        }
        let given = question.anchor.clone().unwrap_or(GuideAnchor {
            before: None,
            file: None,
            start: None,
            end: None,
        });
        let anchor = GuideAnchor {
            before: given
                .before
                .map(|b| js::suffix(&b, GUIDE_BEFORE_MAX as usize).to_owned()),
            ..given
        };
        let at = now();
        let messages = vec![GuideMessage {
            by: GuideMessageBy::User,
            text: text.clone(),
            at: at.clone(),
        }];
        let made = self.db.tx(|tx| {
            let row = rows::insert_comment(
                tx,
                &NewComment {
                    id: new_id(),
                    subject_id: subject.id.clone(),
                    page: question.page.clone(),
                    quote: quote.clone(),
                    anchor: serde_json::to_value(&anchor).unwrap_or_default(),
                    messages: serde_json::to_value(&messages).unwrap_or_default(),
                },
                &at,
            )?
            .ok_or_else(|| Fail::Defect("the question's subject is gone".into()))?;
            changed(tx, &subject, false);
            Ok::<_, Fail>(row)
        })?;
        let made = comment_wire(&made);
        self.tell(&subject, &made, &text, false).await;
        Ok(made)
    }

    /// Writes a question's messages (and whether it's resolved), and gives it as it is then.
    fn write_comment(
        &self,
        subject: &SubjectRow,
        comment: &CommentRow,
        messages: Option<&[GuideMessage]>,
        resolved: Option<bool>,
    ) -> Result<GuideComment, Fail> {
        let at = now();
        let messages = messages.map(|m| serde_json::to_value(m).unwrap_or_default());
        let after = self.db.tx(|tx| {
            rows::update_comment(tx, &comment.id, messages.as_ref(), resolved, &at)?;
            changed(tx, subject, false);
            Ok::<_, Fail>(rows::comment(tx, &comment.id)?)
        })?;
        Ok(comment_wire(after.as_ref().unwrap_or(comment)))
    }

    /// Says more under a question: it's open again, and the agent is sent it.
    pub async fn reply(&self, id: &str, given: &str) -> Result<GuideComment, Fail> {
        let (comment, subject) = self.load_comment(id)?;
        if subject.task_id.is_none() {
            return Err(no_thread());
        }
        let text = said(given)?;
        let mut messages = comment_wire(&comment).messages;
        messages.push(GuideMessage {
            by: GuideMessageBy::User,
            text: text.clone(),
            at: now(),
        });
        let after = self.write_comment(&subject, &comment, Some(&messages), Some(false))?;
        self.tell(&subject, &after, &text, true).await;
        Ok(after)
    }

    pub fn resolve(&self, id: &str, resolved: bool) -> Result<GuideComment, Fail> {
        let (comment, subject) = self.load_comment(id)?;
        self.write_comment(&subject, &comment, None, Some(resolved))
    }

    pub fn remove_comment(&self, id: &str) -> Result<(), Fail> {
        let (comment, subject) = self.load_comment(id)?;
        self.db.tx(|tx| {
            rows::delete_comment(tx, &comment.id)?;
            changed(tx, &subject, false);
            Ok::<_, Fail>(())
        })
    }

    /// A file for one of the guide's editors.
    pub fn file(&self, id: &str, r: &GuideFileRef) -> Result<GuideFile, Fail> {
        let s = self.load_on(id)?;
        self.read_file(&s, r)
    }

    pub fn save_file(&self, id: &str, r: &GuideFileRef, content: &str) -> Result<GuideFile, Fail> {
        let s = self.load_on(id)?;
        self.save_file_copy(&s, r, content)
    }

    pub fn reset_file(&self, id: &str, r: &GuideFileRef) -> Result<GuideFile, Fail> {
        let s = self.load_on(id)?;
        self.reset_file_copy(&s, r)
    }

    /// A ticket for a language server's socket, for `language` in the subject's repository and folder.
    pub async fn language_server(
        &self,
        id: &str,
        language: &str,
    ) -> Result<LanguageServerTicket, Fail> {
        let s = self.load_on(id)?;
        let roots = self.roots(&s)?;
        let Some(work) = roots.work else {
            return Err(no_thread());
        };
        // A subject of no project has no repository: its language server works in the thread's folder alone.
        let dirs = LspDirs {
            repo: roots.repo.unwrap_or_else(|| work.clone()),
            work,
        };
        self.servers
            .open(language, &dirs)
            .await
            .map_err(Fail::Error)
    }

    /// `guide_publish`: the pages in the thread's `guide/` folder, checked, made the subject's guide.
    pub fn publish(&self, caller: &Caller, given: Option<&[String]>) -> Result<Value, ToolFail> {
        self.on()?;
        let Some(subject) = self.of_thread_row(caller)? else {
            return refuse(not_a_learning_thread("guide_publish"));
        };
        let dir = self.data.documents(&caller.id).join(GUIDE_DIR);
        let found: Vec<String> = listed(&dir)
            .into_iter()
            .filter(|f| f.ends_with(".md"))
            .collect();
        let paths: Vec<String> = found.iter().filter_map(|f| page_path_of(f)).collect();
        if paths.is_empty() {
            return refuse(format!(
                "There are no pages to publish: write each page as a Markdown file in {GUIDE_DIR}/ in your folder ({GUIDE_DIR}/index.md first), then call guide_publish again"
            ));
        }
        let mut warnings: Vec<String> = found
            .iter()
            .filter(|f| page_path_of(f).is_none())
            .map(|f| {
                format!(
                    "{GUIDE_DIR}/{f} isn't published: a page's name is letters, digits, - and _"
                )
            })
            .collect();
        let ordered = match order_pages(&paths, given) {
            Ok(o) => o,
            Err(why) => return refuse(why),
        };
        if ordered.pages.len() > MAX_PAGES {
            return refuse(format!(
                "A guide has {MAX_PAGES} pages at most (this has {})",
                ordered.pages.len()
            ));
        }
        if !ordered.pages.iter().any(|p| p == "index") {
            warnings.push(format!(
                "There is no {GUIDE_DIR}/index.md: a guide opens on its index page (the subject in a paragraph, and what the pages are)"
            ));
        }
        let roots = match self.roots(&subject) {
            Ok(r) => r,
            Err(Fail::Error(RpcError::NotFound { .. })) => {
                return refuse("The subject's project is gone");
            }
            Err(e) => return Err(e.into()),
        };
        let mut errors: Vec<String> = vec![];
        struct Page {
            text: PageText,
            title: String,
            words: usize,
            editors: usize,
        }
        let mut pages: Vec<Page> = vec![];
        for page in &ordered.pages {
            let content = std::fs::read(dir.join(format!("{page}.md")))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let check = check_page(page, &content);
            errors.extend(check.errors.iter().cloned());
            warnings.extend(check.warnings.iter().cloned());
            for e in &check.editors {
                let at = format!("{page}.md:{}", e.line);
                let name = file_ref_text(&e.block.file);
                match self.original(&roots, &e.block.file) {
                    Err(Fail::Error(RpcError::NotFound { .. })) => {
                        errors.push(format!("{at}: {name} isn't there"))
                    }
                    Err(Fail::Error(RpcError::Invalid { reason, .. })) => {
                        errors.push(format!("{at}: {reason}"))
                    }
                    Err(e) => return Err(e.into()),
                    Ok(text) => {
                        let count = text.split('\n').count() as i64;
                        if let Some(lines) = &e.block.lines
                            && lines.end > count
                        {
                            errors.push(format!(
                                "{at}: {name} has {count} lines, so lines={}-{} isn't in it",
                                lines.start, lines.end
                            ));
                        }
                    }
                }
            }
            pages.push(Page {
                title: title_of(&content).unwrap_or_else(|| page.clone()),
                words: words_in(&content),
                editors: check.editors.len(),
                text: PageText {
                    path: page.clone(),
                    files: check
                        .editors
                        .iter()
                        .map(|e| file_ref_text(&e.block.file))
                        .collect(),
                    content,
                },
            });
        }
        if !errors.is_empty() {
            let list: Vec<String> = errors.iter().map(|e| format!("- {e}")).collect();
            return refuse(format!(
                "Not published. Fix these, then call guide_publish again:\n{}",
                list.join("\n")
            ));
        }
        let at = now();
        let texts: Vec<PageText> = pages.iter().map(|p| p.text.clone()).collect();
        let moved = self.db.tx(|tx| {
            let given: Vec<NewPage> = pages
                .iter()
                .map(|p| NewPage {
                    path: p.text.path.clone(),
                    title: p.title.clone(),
                    content: p.text.content.clone(),
                })
                .collect();
            rows::replace_pages(tx, &subject.id, &given, &at)?;
            // A question whose page is gone goes where its passage is now, else to the first page.
            let mut rehomed: Vec<Value> = vec![];
            for c in rows::comments(tx, &subject.id)? {
                if texts.iter().any(|p| p.path == c.page) {
                    continue;
                }
                let w = comment_wire(&c);
                let Some(to) = home_of(&w.quote, &w.anchor, &texts) else {
                    continue;
                };
                rows::move_comment(tx, &c.id, &to)?;
                rehomed.push(json!({ "comment": cid(c.number), "from": c.page, "to": to }));
            }
            rows::update_subject(
                tx,
                &subject.id,
                &SubjectColumns {
                    guide_at: Some(Some(at.clone())),
                    ..Default::default()
                },
                &at,
            )?;
            changed(tx, &subject, false);
            Ok::<_, ToolFail>(rehomed)
        })?;
        let mut out = serde_json::Map::new();
        out.insert("published".into(), json!(pages.len()));
        out.insert(
            "pages".into(),
            Value::Array(
                pages
                    .iter()
                    .map(|p| json!({ "page": p.text.path, "title": p.title, "words": p.words, "editors": p.editors }))
                    .collect(),
            ),
        );
        if !ordered.left.is_empty() {
            out.insert(
                "not_published".into(),
                json!(
                    ordered
                        .left
                        .iter()
                        .map(|p| format!("{GUIDE_DIR}/{p}.md (not in pages)"))
                        .collect::<Vec<_>>()
                ),
            );
        }
        if !moved.is_empty() {
            out.insert("questions_moved".into(), Value::Array(moved));
        }
        out.insert("warnings".into(), json!(warnings));
        out.insert(
            "note".into(),
            json!("The user reads it on the subject's page, under Guide. Fix what the warnings say and publish again, or tell the user it's ready."),
        );
        Ok(Value::Object(out))
    }

    fn waiting(&self, subject: &str) -> Result<Vec<String>, ToolFail> {
        Ok(self
            .db
            .read(|c| rows::comments(c, subject))?
            .iter()
            .map(comment_wire)
            .filter(awaits_answer)
            .map(|c| cid(c.number))
            .collect())
    }

    /// `guide_answer`: the agent's answer under a question of the guide.
    pub fn answer(&self, caller: &Caller, comment: &str, answer: &str) -> Result<Value, ToolFail> {
        self.on()?;
        let Some(subject) = self.of_thread_row(caller)? else {
            return refuse(not_a_learning_thread("guide_answer"));
        };
        let found = match number_of('C', comment) {
            Some(n) => self
                .db
                .read(|c| rows::comment_numbered(c, &subject.id, n))?,
            None => None,
        };
        let Some(found) = found else {
            let waiting = self.waiting(&subject.id)?;
            let tail = if waiting.is_empty() {
                String::new()
            } else {
                format!(" (waiting for an answer: {})", waiting.join(", "))
            };
            return refuse(format!("The guide has no question {comment}{tail}"));
        };
        let text = js::trim(answer);
        if text.is_empty() {
            return refuse(
                "guide_answer needs the answer, as the user reads it under the passage (Markdown)",
            );
        }
        let mut messages = comment_wire(&found).messages;
        messages.push(GuideMessage {
            by: GuideMessageBy::Agent,
            text: text.to_owned(),
            at: now(),
        });
        self.write_comment(&subject, &found, Some(&messages), None)?;
        Ok(json!({
            "comment": cid(found.number),
            "page": found.page,
            "waiting": self.waiting(&subject.id)?,
            "note": "The user sees your answer under that passage of the guide.",
        }))
    }

    /// What `learning_get` says of the thread's guide: its pages, and the questions that wait for an answer.
    pub fn guide_brief(&self, caller: &Caller) -> Result<serde_json::Map<String, Value>, ToolFail> {
        self.on()?;
        let Some(subject) = self.of_thread_row(caller)? else {
            return Ok(serde_json::Map::new());
        };
        let (pages, comments) = self.db.read(|c| {
            Ok::<_, Fail>((
                rows::pages(c, &subject.id)?,
                rows::comments(c, &subject.id)?,
            ))
        })?;
        let waiting: Vec<Value> = comments
            .iter()
            .map(comment_wire)
            .filter(awaits_answer)
            .map(|c| comment_view(&c))
            .collect();
        let out = json!({
            "guide": {
                "published_at": subject.guide_at,
                "pages": pages.iter().map(|p| json!({ "page": p.path, "title": p.title })).collect::<Vec<_>>(),
                "folder": format!("{GUIDE_DIR}/ in your folder: a page is {GUIDE_DIR}/<page>.md, published with guide_publish"),
            },
            "guide_questions": waiting,
        });
        Ok(match out {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        })
    }
}
