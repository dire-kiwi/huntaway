//! A subject's quiz: its objectives, the questions its agent asks about them, one at a time as a card in the thread, and
//! the marks. What an agent does that doesn't fit is refused with what to do instead.

use std::collections::HashSet;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

use super::decide::{RULE, is_applied};
use super::{Judged, change, changed, guide, insert_numbered, judge, named, of_thread, on, questions, subject, subjects};
use crate::contract::types::{LearningObjective, LearningSubject, Level, Mark, QuestionKind, QuizCard, QuizQuestion, SubjectStatus, Task};
use crate::error::{Res, invalid};
use crate::permissions::questions::QUESTION_ID;
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{clip, some, uuid};
use crate::platform::time;
use crate::threads::{self, store};

pub const HINT: &str = "Hint";
pub const DONT_KNOW: &str = "I don't know";
/// The card's own options go with a question's.
const MAX_PICK: usize = 7;
const LAST: usize = 10;

fn refuse<T>(why: impl Into<String>) -> Res<T> {
    Err(invalid("quiz", why))
}

/// The number in an id of the quiz's: `O1`, `Q3`, `P2`, or a guide's question's, `C4`.
pub fn number_of(letter: char, id: &str) -> Option<i64> {
    let id = id.trim();
    let digits = id.strip_prefix([letter, letter.to_ascii_lowercase()]).unwrap_or(id);
    let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| digits.parse().ok())?.filter(|n| *n > 0)
}
fn given(text: Option<&String>) -> Option<String> {
    text.and_then(|t| some(t))
}
fn text(given: Option<&Option<String>>) -> Option<Option<String>> {
    given.map(|t| t.as_deref().and_then(some))
}

fn oid(o: &LearningObjective) -> String {
    format!("O{}", o.number)
}
fn qid(q: &QuizQuestion) -> String {
    format!("Q{}", q.number)
}
fn first_line(prompt: &str) -> String {
    clip(prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or(prompt), 120)
}
/// What the board says the thread waits for.
fn attention(q: &QuizQuestion) -> String {
    let kind = if q.r#final { "Final task" } else { q.kind.as_str() };
    format!("{} · {kind}: {}", qid(q), first_line(&q.prompt))
}

impl Judged {
    fn open(&self) -> Option<&QuizQuestion> {
        self.questions.iter().find(|q| q.mark.is_none())
    }
    fn objective(&self, id: &str) -> Option<&LearningObjective> {
        self.objectives.iter().find(|o| o.id == id)
    }
    fn oids<'a>(&self, ids: impl IntoIterator<Item = &'a String>) -> Vec<String> {
        ids.into_iter().filter_map(|id| self.objective(id)).map(oid).collect()
    }
    /// What the rule still wants before the subject is known.
    fn wants(&self) -> String {
        if self.decision.known {
            return "Every core objective is solid and the final task is passed: the subject is known. Finish it with learning_finish.".into();
        }
        if !self.decision.missing.is_empty() {
            let missing = self.oids(&self.decision.missing).join(", ");
            return format!("Core objectives not solid yet: {missing}. Then the final task (quiz_ask with final: true), across the core objectives.");
        }
        if self.objectives.iter().all(|o| !o.core || o.retired) {
            return "The subject has no core objectives yet: register them with learning_set.".into();
        }
        "Every core objective is solid: ask the final task (quiz_ask with final: true), across the core objectives.".into()
    }
    fn objectives_told(&self) -> Vec<Value> {
        let one = |o: &LearningObjective| {
            json!({"id": oid(o), "text": o.text, "core": o.core, "refs": o.refs, "kinds": o.kinds, "check": o.check, "retired": o.retired,
                "level": o.level, "needs": o.needs})
        };
        self.objectives.iter().map(one).collect()
    }
    fn question_told(&self, q: &QuizQuestion) -> Value {
        json!({"id": qid(q), "objectives": self.oids(&q.objectives), "kind": q.kind, "final": q.r#final, "prompt": q.prompt, "options": q.options,
            "starter": q.starter, "language": q.language, "expected": q.expected, "check": q.check, "commit": q.commit, "asked_at": q.asked_at,
            "answer": q.answer, "hinted": q.hinted, "mark": q.mark, "feedback": q.feedback})
    }
    /// The levels now, added to what a tool answers.
    fn levels_told(&self, mut told: Value) -> Value {
        let one = |o: &LearningObjective| json!({"id": oid(o), "level": o.level, "needs": o.needs, "core": o.core, "retired": o.retired});
        told["levels"] = json!(self.decision.counts);
        told["objectives"] = self.objectives.iter().map(one).collect();
        told["known"] = self.decision.known.into();
        told["wants"] = self.wants().into();
        told
    }
}

fn not_a_thread(tool: &str) -> String {
    format!(
        "{tool} is for a learning subject's own thread (made from a Learn page), and this task isn't one. To register a subject's objectives from \
         another task, use learning_set with the subject's name."
    )
}
/// The subject of the thread that uses this tool.
pub fn own_subject(c: &Connection, thread: &Task, tool: &str) -> Res<LearningSubject> {
    on(c)?;
    of_thread(c, thread)?.map_or_else(|| refuse(not_a_thread(tool)), Ok)
}
fn own(c: &Connection, thread: &Task, tool: &str) -> Res<Judged> {
    judge(c, own_subject(c, thread, tool)?)
}

// Its card in the thread.

fn open_card(t: &Tx<'_>, thread: &str, call: &str, q: &QuizQuestion, objectives: Vec<String>, hint: Option<&str>) -> Res<String> {
    let card = QuizCard {
        subject_id: q.subject_id.clone(),
        question_id: q.id.clone(),
        number: q.number,
        kind: q.kind,
        objectives,
        r#final: q.r#final,
        options: q.options.clone(),
        starter: q.starter.clone(),
        language: q.language.clone(),
        hint: hint.map(str::to_owned),
    };
    let asked = hint.map_or_else(|| q.prompt.clone(), |h| format!("{}\n\n**Hint:** {h}", q.prompt));
    let labels = q.options.iter().flatten().map(String::as_str).chain([HINT, DONT_KNOW]);
    let options: Vec<Value> = labels.map(|label| json!({"label": label})).collect();
    let n = threads::open_request(
        t,
        thread,
        json!({
            "type": "question",
            "questions": [{"id": QUESTION_ID, "question": asked, "options": options, "multi_select": false, "allow_other": true}],
            "metadata": {"call_id": call, "quiz": card},
        }),
    )?;
    Ok(store::write_id(n))
}
fn close_card(t: &Tx<'_>, thread: Option<&String>, q: &QuizQuestion, why: &str) -> Res<()> {
    if let (Some(thread), Some(request)) = (thread, &q.request_id) {
        threads::resolve_request(t, thread, request, &json!({"outcome": "cancel", "message": why}))?;
    }
    Ok(())
}
/// A question that is asked: its id, and what the board says of it.
pub struct Asked {
    pub id: String,
    pub attention: String,
}
/// Shows the open question's card again, under what was said since.
fn show_again(t: &Tx<'_>, call: &str, j: &Judged, open: &QuizQuestion, why: &str, hint: Option<&str>, cols: Cols) -> Res<Asked> {
    let thread = j.subject.task_id.as_ref();
    close_card(t, thread, open, why)?;
    let request = open_card(t, thread.map_or("", String::as_str), call, open, j.oids(&open.objectives), hint)?;
    t.update("learning_questions", &open.id, &cols.set("request_id", request))?;
    changed(t, &j.subject, false);
    Ok(Asked { id: qid(open), attention: attention(open) })
}

/// The quiz's card that a request is, if it is one.
pub fn card_of(request: &Value) -> Option<QuizCard> {
    serde_json::from_value(request["metadata"]["quiz"].clone()).ok()
}
/// The user's answer on a card, as the message it is sent as.
pub fn answered(card: &QuizCard, choices: &[String], text: Option<&str>) -> String {
    let n = card.number;
    match answer_of(choices, text) {
        None => format!("Q{n}: a hint, please."),
        Some(a) if a == DONT_KNOW => format!("Q{n}: I don't know."),
        Some(a) if a.contains('\n') => format!("Q{n}, my answer:\n\n{a}"),
        Some(a) => format!("Q{n}, my answer: {a}"),
    }
}
/// None when they ask for a hint.
fn answer_of(choices: &[String], text: Option<&str>) -> Option<String> {
    let has = |what: &str| choices.iter().any(|c| c == what);
    if has(HINT) {
        return None;
    }
    Some(if has(DONT_KNOW) { DONT_KNOW.into() } else { choices.iter().map(String::as_str).chain(text).collect::<Vec<_>>().join("\n") })
}
/// Records what they answered, once it is sent.
pub fn record(t: &Tx<'_>, card: &QuizCard, choices: &[String], text: Option<&str>) -> Res<()> {
    let cols = match answer_of(choices, text) {
        None => Cols::new().set("hinted", true),
        Some(answer) => Cols::new().set("answer", answer).set("answered_at", time::now()),
    };
    if t.update("learning_questions", &card.question_id, &cols)? > 0 {
        changed(t, &subject(t, &card.subject_id)?, false);
    }
    Ok(())
}

/// Opens the unanswered question's card again when the conversation moved on past it.
pub fn reopen(t: &Tx<'_>, thread: &Task, call: &str) -> Res<Option<Asked>> {
    on(t)?;
    let Some(s) = of_thread(t, thread)? else { return Ok(None) };
    let j = judge(t, s)?;
    let Some(open) = j.open().filter(|q| q.answer.is_none()) else { return Ok(None) };
    let mut hint = None;
    if let Some(id) = &open.request_id
        && let Some(request) = store::request(t, &thread.id, id)?
    {
        let write_no = t.one::<i64>("SELECT write_no FROM thread_requests WHERE task_id = ? AND id = ?", [&thread.id, id])?;
        let moved_on = write_no.map(|n| store::moved_on(t, &thread.id, n)).transpose()?.unwrap_or(false);
        if store::is_open(&request) && !moved_on {
            return Ok(Some(Asked { id: qid(open), attention: attention(open) }));
        }
        hint = card_of(&request).and_then(|c| c.hint);
    }
    show_again(t, call, &j, open, "Replaced by a later question", hint.as_deref(), Cols::new()).map(Some)
}

// The tools.

/// `learning_get`.
pub fn brief(c: &Connection, thread: &Task) -> Res<Value> {
    let j = own(c, thread, "learning_get")?;
    let s = &j.subject;
    let ago = |n: usize| &j.questions[j.questions.len().saturating_sub(n)..];
    let marked = j.questions.iter().filter(|q| q.mark.is_some_and(|m| m != Mark::Unanswered)).count();
    let mut prepared: Vec<Prepared> = prepared(c, &s.id)?.into_iter().filter(|p| p.question_id.is_none()).collect();
    prepared.drain(..prepared.len().saturating_sub(LAST));
    let prepared_told =
        |p: &Prepared| json!({"id": p.pid(), "objectives": j.oids(&p.objectives), "kind": p.kind, "final": p.r#final, "prompt": first_line(&p.prompt)});
    let mut resting: Vec<&String> = vec![];
    for o in ago(RULE.rest).iter().flat_map(|q| &q.objectives) {
        if !resting.contains(&o) {
            resting.push(o);
        }
    }
    let (min, max) = RULE.placement;
    let placement = if marked >= min { "done".into() } else { format!("due: {min} to {max} quick questions across the core objectives") };
    let r#final = j.decision.r#final.as_ref().and_then(|id| j.questions.iter().find(|q| q.id == *id)).map(qid);
    let (pages, asked) = guide::brief(c, s)?;
    Ok(json!({
        "subject": {"name": s.name, "scope": s.scope, "project": s.project_id.is_some(), "guide": s.guide, "commit": s.commit, "status": s.status,
            "known_at": s.known_at, "summary": s.summary},
        "objectives": j.objectives_told(),
        "questions": ago(LAST).iter().map(|q| j.question_told(q)).collect::<Vec<_>>(),
        "asked": j.questions.len(),
        "open": j.open().map(qid),
        "prepared": prepared.iter().map(prepared_told).collect::<Vec<_>>(),
        "rule": {
            "levels": j.decision.counts,
            "known": j.decision.known,
            "final_passed": r#final,
            "resting": j.oids(resting),
            "placement": placement,
            "numbers": {"correct": RULE.correct, "kinds": RULE.kinds, "applied": RULE.applied, "apart": RULE.apart, "rest": RULE.rest, "final": RULE.r#final},
        },
        "wants": j.wants(),
        "guide": pages,
        "guide_questions": asked,
    }))
}

#[derive(Debug, Default, Deserialize)]
pub struct Objective {
    id: Option<String>,
    text: Option<String>,
    core: Option<bool>,
    refs: Option<Vec<String>>,
    kinds: Option<Vec<QuestionKind>>,
    #[serde(default, with = "crate::contract::given")]
    check: Option<Option<String>>,
    retired: Option<bool>,
}
impl Objective {
    fn cols(&self) -> Cols {
        let mut cols = Cols::new();
        cols.put_given("text", &given(self.text.as_ref()));
        cols.put_given("core", &self.core);
        if let Some(refs) = &self.refs {
            cols.put_json("refs", &refs.iter().filter_map(|r| some(r)).collect::<Vec<_>>());
        }
        if let Some(kinds) = &self.kinds {
            let mut seen = HashSet::new();
            cols.put_json("kinds", &kinds.iter().filter(|k| seen.insert(k.as_str())).collect::<Vec<_>>());
        }
        cols.put_given("check_command", &text(self.check.as_ref()));
        cols.put_given("retired", &self.retired);
        cols
    }
}
/// What `learning_set` is given.
#[derive(Debug, Default, Deserialize)]
pub struct Set {
    subject: Option<String>,
    #[serde(default, with = "crate::contract::given")]
    guide: Option<Option<String>>,
    #[serde(default, with = "crate::contract::given")]
    commit: Option<Option<String>>,
    #[serde(default)]
    objectives: Vec<Objective>,
}

/// The subject that a task means: its own, or one of its project's, or of no project, by its name.
fn meant(c: &Connection, caller: &Task, name: Option<String>) -> Res<LearningSubject> {
    let own = of_thread(c, caller)?;
    let Some(name) = name else { return own.map_or_else(|| refuse("learning_set needs the subject: its name, as on the Learn page"), Ok) };
    if let Some(own) = own.filter(|s| s.name.to_lowercase() == name.to_lowercase()) {
        return Ok(own);
    }
    let project = caller.project_id.as_deref();
    if let Some(found) = named(c, &caller.profile_id, project, &name)? {
        return Ok(found);
    }
    let all = subjects(c, "s.profile_id = ? AND s.project_id IS ?", rusqlite::params![caller.profile_id, project])?;
    let all: Vec<String> = all.iter().map(|s| format!("\"{}\"", s.name)).collect();
    let all = if all.is_empty() { String::new() } else { format!(" (it has {})", all.join(", ")) };
    let (none, whose) = match project {
        None => (format!("The profile has no subject of no project named \"{name}\""), "the profile's"),
        Some(_) => (format!("The project has no subject named \"{name}\""), "the project's"),
    };
    refuse(format!(
        "{none}{all}. Subjects are made from {whose} Learn page (New subject), which starts the subject's own thread: its agent registers them there."
    ))
}

/// `learning_set`.
pub fn set(t: &Tx<'_>, caller: &Task, input: &Set) -> Res<Value> {
    on(t)?;
    let s = meant(t, caller, given(input.subject.as_ref()))?;
    let before = judge(t, s.clone())?.objectives;
    let mut seen = HashSet::new();
    let mut numbered = vec![];
    for o in &input.objectives {
        let Some(id) = &o.id else { continue };
        let Some(n) = number_of('O', id) else { return refuse(format!("\"{id}\" isn't an objective's id: they're O1, O2…")) };
        if !seen.insert(n) {
            return refuse(format!("O{n} is given twice"));
        }
        numbered.push((Some(n), o));
    }
    let now = time::now();
    let (mut added, mut updated) = (vec![], vec![]);
    for (n, o) in numbered.into_iter().chain(input.objectives.iter().filter(|o| o.id.is_none()).map(|o| (None, o))) {
        let cols = o.cols().set("updated_at", &now);
        if let Some(was) = before.iter().find(|w| Some(w.number) == n) {
            t.update("learning_objectives", &was.id, &cols)?;
            updated.push(oid(was));
            continue;
        }
        if !cols.has("text") {
            let which = n.map_or_else(|| "A new objective".into(), |n| format!("O{n}, a new objective,"));
            return refuse(format!("{which} needs its text"));
        }
        added.push(insert_numbered(t, "learning_objectives", &s.id, n, cols.set("id", uuid()).set("created_at", &now))?);
    }
    added.sort_unstable();
    let mut cols = Cols::new();
    cols.put_given("guide", &text(input.guide.as_ref()));
    cols.put_given("commit_sha", &text(input.commit.as_ref()));
    change(t, &s.id, cols)?;
    changed(t, &s, false);
    let j = judge(t, subject(t, &s.id)?)?;
    let added: Vec<String> = added.iter().map(|n| format!("O{n}")).collect();
    Ok(json!({"subject": j.subject.name, "guide": j.subject.guide, "commit": j.subject.commit, "added": added, "updated": updated,
        "objectives": j.objectives_told()}))
}

/// A question to ask or to prepare, as the agent gives it.
#[derive(Debug, Default, Deserialize)]
pub struct Question {
    /// One prepared before, asked as it was: nothing else is given with it.
    prepared: Option<String>,
    objectives: Option<Vec<String>>,
    kind: Option<QuestionKind>,
    prompt: Option<String>,
    options: Option<Vec<String>>,
    starter: Option<String>,
    language: Option<String>,
    expected: Option<String>,
    check: Option<String>,
    r#final: Option<bool>,
    commit: Option<String>,
}
/// One that is kept, with its answer, until it is asked.
#[derive(Clone, Debug, Default, Deserialize)]
struct Prepared {
    id: String,
    number: i64,
    objectives: Vec<String>,
    kind: QuestionKind,
    r#final: bool,
    prompt: String,
    options: Option<Vec<String>>,
    starter: Option<String>,
    language: Option<String>,
    expected: String,
    check: Option<String>,
    commit: Option<String>,
    question_id: Option<String>,
}
impl Prepared {
    fn pid(&self) -> String {
        format!("P{}", self.number)
    }
    fn cols(&self) -> Cols {
        Cols::new()
            .set("id", uuid())
            .json("objectives", &self.objectives)
            .set("kind", self.kind)
            .set("final", self.r#final)
            .set("prompt", &self.prompt)
            .json("options", &self.options)
            .set("starter", &self.starter)
            .set("language", &self.language)
            .set("expected", &self.expected)
            .set("check_command", &self.check)
            .set("commit_sha", &self.commit)
    }
}
fn prepared(c: &Connection, subject: &str) -> Res<Vec<Prepared>> {
    c.rows(
        "SELECT id, number, objectives, kind, final, prompt, options, starter, language, expected, check_command AS \"check\", commit_sha AS \"commit\",
          question_id FROM learning_prepared WHERE subject_id = ? ORDER BY number",
        [subject],
    )
}

fn objectives_for(j: &Judged, named: &[String], is_final: bool, tool: &str) -> Res<Vec<String>> {
    if named.is_empty() {
        if !is_final {
            return refuse(format!("{tool} needs the objectives the question tests (O1, O2…)"));
        }
        let core: Vec<String> = j.objectives.iter().filter(|o| o.core && !o.retired).map(|o| o.id.clone()).collect();
        return if core.is_empty() { refuse("The subject has no core objectives for a final task: register them with learning_set") } else { Ok(core) };
    }
    let mut found: Vec<String> = vec![];
    for name in named {
        let n = number_of('O', name);
        let Some(o) = j.objectives.iter().find(|o| Some(o.number) == n) else {
            let all: Vec<String> = j.objectives.iter().map(oid).collect();
            let all = if all.is_empty() { "none: register them with learning_set".into() } else { all.join(", ") };
            return refuse(format!("The subject has no objective {name} (it has {all})"));
        };
        if o.retired {
            return refuse(format!("{} is retired", oid(o)));
        }
        if !found.contains(&o.id) {
            found.push(o.id.clone());
        }
    }
    Ok(found)
}
fn checked_options(q: &Question, kind: QuestionKind) -> Res<Option<Vec<String>>> {
    let options: Vec<String> = q.options.iter().flatten().map(|o| o.trim().to_owned()).collect();
    if kind != QuestionKind::Pick {
        return if options.is_empty() { Ok(None) } else { refuse(format!("Only a Pick question has options (this one is {kind})")) };
    }
    let different: HashSet<&String> = options.iter().collect();
    if options.len() < 2 {
        refuse("A Pick question needs its options (two at least)")
    } else if options.len() > MAX_PICK {
        refuse(format!("A Pick question has {MAX_PICK} options at most"))
    } else if options.iter().any(String::is_empty) {
        refuse("Each of a Pick question's options needs its text")
    } else if different.len() != options.len() {
        refuse("A Pick question's options must all be different")
    } else if options.iter().any(|o| o == HINT || o == DONT_KNOW) {
        refuse(format!("\"{HINT}\" and \"{DONT_KNOW}\" are the card's own: a Pick option can't be either"))
    } else if q.starter.is_some() {
        refuse("A Pick question has options, not starter code")
    } else {
        Ok(Some(options))
    }
}
fn checked(j: &Judged, q: &Question, tool: &str) -> Res<Prepared> {
    let is_final = q.r#final.unwrap_or(false);
    let objectives = objectives_for(j, q.objectives.as_deref().unwrap_or_default(), is_final, tool)?;
    let Some(kind) = q.kind else { return refuse(format!("{tool} needs the question's kind")) };
    let Some(prompt) = given(q.prompt.as_ref()) else { return refuse(format!("{tool} needs the question's prompt")) };
    let Some(expected) = given(q.expected.as_ref()) else {
        return refuse(format!("{tool} needs expected: the answer you established from the repository before asking"));
    };
    let options = checked_options(q, kind)?;
    let starter = q.starter.clone().filter(|s| !s.trim().is_empty());
    let language = starter.as_ref().and_then(|_| given(q.language.as_ref()));
    let commit = given(q.commit.as_ref()).or_else(|| j.subject.commit.clone());
    let check = given(q.check.as_ref());
    Ok(Prepared { objectives, kind, r#final: is_final, prompt, options, starter, language, expected, check, commit, ..Prepared::default() })
}
/// The question prepared before that is to be asked now.
fn taken(c: &Connection, j: &Judged, name: &str, q: &Question) -> Res<Prepared> {
    let all = prepared(c, &j.subject.id)?;
    let n = number_of('P', name);
    let Some(p) = all.iter().find(|p| Some(p.number) == n) else {
        let waiting: Vec<String> = all.iter().filter(|p| p.question_id.is_none()).map(Prepared::pid).collect();
        let waiting = if waiting.is_empty() { ": one is prepared with quiz_prepare".into() } else { format!(" (not asked yet: {})", waiting.join(", ")) };
        return refuse(format!("The subject has no prepared question {name}{waiting}"));
    };
    if let Some(asked) = &p.question_id {
        let asked = j.questions.iter().find(|q| q.id == *asked).map(|q| format!(", as {}", qid(q))).unwrap_or_default();
        return refuse(format!("{} was asked already{asked}: a prepared question is asked once", p.pid()));
    }
    let texts = [&q.prompt, &q.expected, &q.starter, &q.language, &q.check];
    if texts.iter().any(|t| t.is_some()) || q.kind.is_some() || q.options.is_some() || q.objectives.is_some() {
        return refuse("With prepared, quiz_ask takes nothing else: the question is asked as it was prepared");
    }
    let tested: Vec<&LearningObjective> = p.objectives.iter().filter_map(|id| j.objective(id)).collect();
    let retired: Vec<String> = tested.iter().filter(|o| o.retired).map(|o| oid(o)).collect();
    if !retired.is_empty() {
        return refuse(format!("{} tests {}, retired since it was prepared: have another prepared", p.pid(), retired.join(", ")));
    }
    if tested.is_empty() {
        return refuse(format!("{} tests no objective the subject has now: have another prepared", p.pid()));
    }
    Ok(Prepared { objectives: tested.iter().map(|o| o.id.clone()).collect(), ..p.clone() })
}

/// `quiz_ask`: the question's card is put in the thread.
pub fn ask(t: &Tx<'_>, thread: &Task, call: &str, input: &Question) -> Res<Asked> {
    let j = own(t, thread, "quiz_ask")?;
    if let Some(open) = j.open() {
        return refuse(format!("{} is still open: mark it with quiz_mark first (unanswered, if the user moved on without answering it)", qid(open)));
    }
    let wanted = match given(input.prepared.as_ref()) {
        None => checked(&j, input, "quiz_ask")?,
        Some(name) => taken(t, &j, &name, input)?,
    };
    let number = insert_numbered(t, "learning_questions", &j.subject.id, None, wanted.cols().set("asked_at", time::now()))?;
    let q = questions(t, "subject_id = ?", &j.subject.id)?.into_iter().find(|q| q.number == number);
    let Some(q) = q else { return refuse("the question is gone") };
    if !wanted.id.is_empty() {
        t.run("UPDATE learning_prepared SET question_id = ? WHERE id = ?", [&q.id, &wanted.id])?;
    }
    if j.subject.status == SubjectStatus::Paused {
        change(t, &j.subject.id, Cols::new().set("status", SubjectStatus::Learning))?;
    }
    let request = open_card(t, &thread.id, call, &q, j.oids(&q.objectives), None)?;
    t.update("learning_questions", &q.id, &Cols::new().set("request_id", request))?;
    changed(t, &j.subject, false);
    Ok(Asked { id: qid(&q), attention: attention(&q) })
}
/// `quiz_prepare`: the id of the question that is kept.
pub fn prepare(t: &Tx<'_>, thread: &Task, input: &Question) -> Res<String> {
    let j = own(t, thread, "quiz_prepare")?;
    let cols = checked(&j, input, "quiz_prepare")?.cols().set("created_at", time::now());
    Ok(format!("P{}", insert_numbered(t, "learning_prepared", &j.subject.id, None, cols)?))
}
/// `quiz_hint`: the card is shown again with it.
pub fn hint(t: &Tx<'_>, thread: &Task, call: &str, given: &str) -> Res<Asked> {
    let j = own(t, thread, "quiz_hint")?;
    let Some(open) = j.open() else { return refuse("No question is open to give a hint for: ask one with quiz_ask") };
    if open.answer.is_some() {
        return refuse(format!("{} is answered already: mark it with quiz_mark", qid(open)));
    }
    let Some(hint) = some(given) else { return refuse("quiz_hint needs the hint: one that doesn't give the answer away") };
    show_again(t, call, &j, open, "A hint was given: answer on the card below", Some(&hint), Cols::new().set("hinted", true))
}

/// What `quiz_mark` is given.
#[derive(Debug, Deserialize)]
pub struct Marked {
    question: Option<String>,
    mark: Mark,
    feedback: Option<String>,
    hinted: Option<bool>,
    answer: Option<String>,
    contested: Option<bool>,
    expected: Option<String>,
}
fn to_mark<'a>(j: &'a Judged, name: Option<&String>, contested: bool) -> Res<&'a QuizQuestion> {
    let Some(name) = given(name) else {
        let none = "No question is open: name the question (Q3) to change a mark the user contested, with contested: true, or ask one with quiz_ask";
        return j.open().map_or_else(|| refuse(none), Ok);
    };
    let n = number_of('Q', &name);
    let Some(q) = j.questions.iter().find(|q| Some(q.number) == n) else { return refuse(format!("The subject has no question {name}")) };
    match q.mark {
        Some(mark) if !contested => {
            refuse(format!("{} isn't open: it's marked {mark} already. To change a mark the user contested, give contested: true", qid(q)))
        }
        _ => Ok(q),
    }
}
/// `quiz_mark`.
pub fn mark(t: &Tx<'_>, thread: &Task, input: &Marked) -> Res<Value> {
    let before = own(t, thread, "quiz_mark")?;
    let contested = input.contested.unwrap_or(false);
    let q = to_mark(&before, input.question.as_ref(), contested)?;
    let expected = given(input.expected.as_ref());
    if expected.is_some() && !contested {
        return refuse("expected is corrected only for a mark the user contested (contested: true)");
    }
    let now = time::now();
    let mut cols = Cols::new()
        .set("mark", input.mark)
        .set("feedback", given(input.feedback.as_ref()).or_else(|| q.feedback.clone()))
        .set("hinted", q.hinted || input.hinted.unwrap_or(false))
        .set("marked_at", &now);
    if let Some(answer) = given(input.answer.as_ref()).filter(|_| q.answer.is_none()) {
        cols = cols.set("answer", answer).set("answered_at", &now);
    }
    cols.put_given("expected", &expected);
    t.update("learning_questions", &q.id, &cols)?;
    changed(t, &before.subject, false);
    close_card(t, before.subject.task_id.as_ref(), q, if input.mark == Mark::Unanswered { UNANSWERED } else { "Answered with a message instead" })?;
    let after = judge(t, before.subject.clone())?;
    let level = |j: &Judged, id: &str| j.objective(id).map_or(Level::New, |o| o.level);
    let moved = q.objectives.iter().filter_map(|id| after.objective(id));
    let moved: Vec<Value> = moved.map(|o| json!({"id": oid(o), "was": level(&before, &o.id), "is": o.level})).collect();
    Ok(after.levels_told(json!({"question": qid(q), "mark": input.mark, "applied": is_applied(q.kind), "moved": moved})))
}
const UNANSWERED: &str = "Not answered";

/// `learning_finish`: the subject is known, or the sitting is over.
pub fn finish(t: &Tx<'_>, thread: &Task, summary: Option<&String>, paused: bool) -> Res<Value> {
    use SubjectStatus::{Known, Paused};
    let j = own(t, thread, "learning_finish")?;
    let summary = given(summary);
    let now = time::now();
    let cols = if paused {
        for q in j.questions.iter().filter(|q| q.mark.is_none()) {
            t.update("learning_questions", &q.id, &Cols::new().set("mark", Mark::Unanswered).set("marked_at", &now))?;
            close_card(t, j.subject.task_id.as_ref(), q, UNANSWERED)?;
        }
        let mut cols = Cols::new().set("status", Paused);
        cols.put_given("summary", &summary);
        cols
    } else {
        if !j.decision.known {
            return refuse(format!("The subject isn't known yet. {}", j.wants()));
        }
        let Some(summary) = summary else {
            return refuse("learning_finish needs the summary: what the user knows, what took several tries, what to learn next");
        };
        Cols::new().set("status", Known).set("known_at", now).set("summary", summary)
    };
    change(t, &j.subject.id, cols)?;
    changed(t, &j.subject, false);
    Ok(judge(t, j.subject)?.levels_told(json!({"status": if paused { Paused } else { Known }})))
}
