//! What the board's learning tools do (apps/server/src/learning/Quiz.ts; HE-128): `learning_get` ([`Learning::brief`]),
//! `learning_set` ([`Learning::set`]), `quiz_ask` ([`Learning::ask`]), `quiz_mark` ([`Learning::mark`]),
//! `learning_finish` ([`Learning::finish`]), HE-134's `quiz_prepare` ([`Learning::prepare`]) and `quiz_hint`
//! ([`Learning::hint`]), each but `set` on the subject of the learning thread that calls it; HE-137's
//! [`Learning::reopen`]; and the answers given on a question's card ([`Learning::answered`], which the questions call).
//! The agent judges answers; what they add up to is `decide`'s. Everything refuses while the experiment is off.

use std::collections::HashMap;

use huntaway_board::{new_id, now};
use huntaway_protocol::contracts::{
    Mark, QUIZ_DONT_KNOW, QUIZ_HINT, QUIZ_METADATA, QuestionKind, QuizCard,
};
use huntaway_protocol::domain::learning::{is_applied, quiz_card_of};
use huntaway_protocol::thread::{
    Question, QuestionOption, QuestionRequest, RequestResolution, ThreadMetadata, ThreadRequest,
};
use huntaway_store::rows::learning::{
    self as rows, NewObjectiveRow, ObjectiveColumns, ObjectiveRow, QuestionColumns, QuestionFields,
    QuestionRow, SubjectColumns, SubjectRow, SubjectsOf,
};
use huntaway_threads::model::legacy_id;
use huntaway_threads::store as thread_store;
use serde::Deserialize;
use serde_json::{Value, json};

use super::decide::RULE;
use super::service::levels_json;
use super::text::{
    CardAnswer, answered_text, hinted_card, marked_card, reasked_card, unanswered_card,
};
use super::{
    Caller, Judged, Learning, ToolFail, changed, kind_of, mark_of, not_a_learning_thread, oid, qid,
    refuse,
};
use crate::js;

/// How many of the last questions `learning_get` gives.
pub const LAST_QUESTIONS: usize = 10;

/// How many of the prepared questions not asked yet `learning_get` gives (the latest).
pub const LAST_PREPARED: usize = 10;

/// The most options a Pick question can have: the card's question has the hint and "I don't know" after them.
pub const MAX_PICK_OPTIONS: usize = huntaway_runs::permissions::questions::MAX_OPTIONS - 2;

/// `O3` (or `o3`, `3`) as its number; None for anything else. So `Q3`, `P3` and (HE-137) `C3`.
pub fn number_of(letter: char, reference: &str) -> Option<i64> {
    let t = js::trim(reference);
    let digits = match t.chars().next() {
        Some(c) if c.eq_ignore_ascii_case(&letter) => &t[c.len_utf8()..],
        _ => t,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // `Number.isSafeInteger(n) && n > 0`.
    let n: f64 = digits.parse().ok()?;
    (n > 0.0 && n <= 9_007_199_254_740_991.0).then_some(n as i64)
}

/// An objective as `learning_set` is given it: by its id to change one, without to add one.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ObjectiveInput {
    pub id: Option<String>,
    pub text: Option<String>,
    pub core: Option<bool>,
    pub refs: Option<Vec<String>>,
    pub kinds: Option<Vec<QuestionKind>>,
    #[serde(default, deserialize_with = "nullable")]
    pub check: Option<Option<String>>,
    pub retired: Option<bool>,
}

/// An optional field that may be null: absent None, null Some(None).
fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SetInput {
    pub subject: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub guide: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    pub commit: Option<Option<String>>,
    pub objectives: Option<Vec<ObjectiveInput>>,
}

/// A question whole, as `quiz_prepare` takes it, and `quiz_ask` when it isn't given a prepared one.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AskInput {
    /// HE-134: a question handed to the board with `quiz_prepare` (`P3`), asked as it was prepared.
    pub prepared: Option<String>,
    pub objectives: Option<Vec<String>>,
    pub kind: Option<QuestionKind>,
    pub prompt: Option<String>,
    pub options: Option<Vec<String>>,
    pub starter: Option<String>,
    pub language: Option<String>,
    pub expected: Option<String>,
    pub check: Option<String>,
    pub r#final: Option<bool>,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MarkInput {
    pub question: Option<String>,
    pub mark: Mark,
    pub feedback: Option<String>,
    pub hinted: Option<bool>,
    pub answer: Option<String>,
    pub contested: Option<bool>,
    pub expected: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FinishInput {
    pub summary: Option<String>,
    pub paused: Option<bool>,
}

/// A question asked (or its card opened again): its `Q<n>`, and what the run needs attention for.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub id: String,
    pub attention: String,
}

fn blank(s: Option<&str>) -> Option<String> {
    js::blank(s)
}

/// A prompt's first line, cut short: what a card's run needs attention for, and how a prepared question is listed.
fn first_line(prompt: &str) -> String {
    let line = prompt
        .split('\n')
        .find(|l| !js::trim(l).is_empty())
        .unwrap_or(prompt);
    if js::len(line) > 120 {
        format!("{}…", js::prefix(line, 119))
    } else {
        line.to_owned()
    }
}

/// What a run that leaves a question's card waiting needs attention for: `Q3 · predict: <its first line>`.
fn attention_of(q: &QuestionRow) -> String {
    let what = if q.r#final {
        "Final task"
    } else {
        q.kind.as_str()
    };
    format!("{} · {what}: {}", qid(q.number), first_line(&q.prompt))
}

fn pid(number: i64) -> String {
    format!("P{number}")
}

/// What the rule still wants, as one sentence for the agent.
fn wants(j: &Judged) -> String {
    let d = &j.decision;
    if d.known {
        return "Every core objective is solid and the final task is passed: the subject is known. Finish it with learning_finish.".into();
    }
    if !d.missing.is_empty() {
        let names: Vec<String> = d.missing.iter().filter_map(|id| j.oid_of(id)).collect();
        return format!(
            "Core objectives not solid yet: {}. Then the final task (quiz_ask with final: true), across the core objectives.",
            names.join(", ")
        );
    }
    if j.objectives.iter().all(|o| !o.core || o.retired) {
        return "The subject has no core objectives yet: register them with learning_set.".into();
    }
    "Every core objective is solid: ask the final task (quiz_ask with final: true), across the core objectives.".into()
}

/// The objectives of a subject, with their levels, as an agent reads them.
fn objectives_view(j: &Judged) -> Vec<Value> {
    j.objectives
        .iter()
        .map(|o| {
            let w = j.objective_wire(o);
            json!({
                "id": oid(o),
                "text": o.text,
                "core": o.core,
                "refs": o.refs,
                "kinds": w.kinds,
                "check": o.check,
                "retired": o.retired,
                "level": w.level,
                "needs": w.needs,
            })
        })
        .collect()
}

/// A question as an agent reads it: its answer key with it (the agent's own).
fn question_view(j: &Judged, q: &QuestionRow) -> Value {
    let objectives: Vec<String> = q.objectives.iter().filter_map(|id| j.oid_of(id)).collect();
    json!({
        "id": qid(q.number),
        "objectives": objectives,
        "kind": kind_of(&q.kind),
        "final": q.r#final,
        "prompt": q.prompt,
        "options": q.options,
        "starter": q.starter,
        "language": q.language,
        "expected": q.expected,
        "check": q.check,
        "commit": q.commit,
        "asked_at": q.asked_at,
        "answer": q.answer,
        "hinted": q.hinted,
        "mark": mark_of(q.mark.as_deref()),
        "feedback": q.feedback,
    })
}

/// The levels now, and what is left: what `quiz_mark` and `learning_finish` answer with.
fn levels_view(j: &Judged) -> serde_json::Map<String, Value> {
    let objectives: Vec<Value> = objectives_view(j)
        .into_iter()
        .map(|o| json!({ "id": o["id"], "level": o["level"], "needs": o["needs"], "core": o["core"], "retired": o["retired"] }))
        .collect();
    let mut m = serde_json::Map::new();
    m.insert("levels".into(), levels_json(&j.decision.counts));
    m.insert("objectives".into(), Value::Array(objectives));
    m.insert("known".into(), json!(j.decision.known));
    m.insert("wants".into(), json!(wants(j)));
    m
}

/// An objective's columns from what `learning_set` was given.
fn columns_of(o: &ObjectiveInput) -> ObjectiveColumns {
    let mut kinds: Vec<String> = vec![];
    for k in o.kinds.iter().flatten() {
        if !kinds.iter().any(|x| x == k.as_str()) {
            kinds.push(k.as_str().to_owned());
        }
    }
    ObjectiveColumns {
        text: blank(o.text.as_deref()),
        core: o.core,
        refs: o.refs.as_ref().map(|r| {
            r.iter()
                .map(|x| js::trim(x).to_owned())
                .filter(|x| !x.is_empty())
                .collect()
        }),
        kinds: o.kinds.as_ref().map(|_| kinds),
        check: o.check.as_ref().map(|c| blank(c.as_deref())),
        retired: o.retired,
    }
}

/// A question checked, as it's recorded.
struct Checked {
    objectives: Vec<ObjectiveRow>,
    fields: QuestionFields,
    prepared: Option<String>,
}

impl Learning {
    /// The subject of the learning thread `caller`, or the refusal for any other task.
    fn subject_of(&self, caller: &Caller, tool: &str) -> Result<SubjectRow, ToolFail> {
        self.on()?;
        match self.of_thread_row(caller)? {
            Some(s) => Ok(s),
            None => refuse(not_a_learning_thread(tool)),
        }
    }

    /// The card's question opened in the thread: its request id.
    fn open_card(
        &self,
        thread: &str,
        call_id: &str,
        q: &QuestionRow,
        objectives: Vec<String>,
        hint: Option<String>,
    ) -> Result<String, ToolFail> {
        let card = QuizCard {
            subject_id: q.subject_id.clone(),
            question_id: q.id.clone(),
            number: q.number,
            kind: kind_of(&q.kind),
            objectives,
            r#final: q.r#final,
            options: q.options.clone(),
            starter: q.starter.clone(),
            language: q.language.clone(),
            hint: hint.clone(),
        };
        // Where a card isn't drawn as the quiz's (the phone), its text says the hint too.
        let question = match &hint {
            None => q.prompt.clone(),
            Some(h) => format!("{}\n\n**Hint:** {h}", q.prompt),
        };
        let options: Vec<QuestionOption> = q
            .options
            .iter()
            .flatten()
            .map(String::as_str)
            .chain([QUIZ_HINT, QUIZ_DONT_KNOW])
            .map(|label| QuestionOption {
                label: label.to_owned(),
                description: None,
            })
            .collect();
        let mut metadata = ThreadMetadata::new();
        metadata.insert("call_id".into(), json!(call_id));
        metadata.insert(
            QUIZ_METADATA.into(),
            serde_json::to_value(&card).unwrap_or_default(),
        );
        let request = ThreadRequest::Question(QuestionRequest {
            id: String::new(),
            tool_call_id: None,
            parent_id: None,
            resolution: None,
            created_at: None,
            metadata: Some(metadata),
            r#type: Default::default(),
            questions: vec![Question {
                id: huntaway_runs::permissions::questions::QUESTION_ID.into(),
                question,
                header: None,
                options: Some(options),
                multi_select: Some(false),
                allow_other: Some(true),
                secret: None,
            }],
        });
        let n = self
            .threads
            .open_request(thread, request)
            .map_err(|e| ToolFail::Defect(e.to_string()))?;
        Ok(legacy_id(n))
    }

    /// Closes a question's card if it's still open (it was marked, or the sitting ended).
    fn close_card(&self, thread: Option<&str>, q: &QuestionRow, resolution: RequestResolution) {
        let (Some(thread), Some(request)) = (thread, q.request_id.as_deref()) else {
            return;
        };
        let stored = self
            .db
            .read(|c| thread_store::request(c, thread, request))
            .ok()
            .flatten();
        if stored.is_none_or(|s| s.request.resolution().is_some()) {
            return;
        }
        let _ = self.threads.resolve_request(thread, request, resolution);
    }

    fn objective_names(j: &Judged, q: &QuestionRow) -> Vec<String> {
        q.objectives.iter().filter_map(|id| j.oid_of(id)).collect()
    }

    fn update_question(
        &self,
        subject: &SubjectRow,
        id: &str,
        columns: &QuestionColumns,
    ) -> Result<(), ToolFail> {
        self.db.tx(|tx| {
            rows::update_question(tx, id, columns)?;
            changed(tx, subject, false);
            Ok::<_, ToolFail>(())
        })
    }

    /// `quiz_hint`: the open question's card opened again with the hint the user asked for.
    pub fn hint(&self, caller: &Caller, call_id: &str, hint: &str) -> Result<Asked, ToolFail> {
        let subject = self.subject_of(caller, "quiz_hint")?;
        let j = self.judge(subject.clone())?;
        let Some(open) = j.open().cloned() else {
            return refuse("No question is open to give a hint for: ask one with quiz_ask");
        };
        if open.answer.is_some() {
            return refuse(format!(
                "{} is answered already: mark it with quiz_mark",
                qid(open.number)
            ));
        }
        let Some(hint) = blank(Some(hint)) else {
            return refuse("quiz_hint needs the hint: one that doesn't give the answer away");
        };
        // The card the user asked on is settled already; one still open (a hint the agent offered) is replaced.
        self.close_card(subject.task_id.as_deref(), &open, hinted_card());
        let request = self.open_card(
            &caller.id,
            call_id,
            &open,
            Self::objective_names(&j, &open),
            Some(hint),
        )?;
        self.update_question(
            &subject,
            &open.id,
            &QuestionColumns {
                hinted: Some(true),
                request_id: Some(Some(request)),
                ..Default::default()
            },
        )?;
        Ok(Asked {
            id: qid(open.number),
            attention: attention_of(&open),
        })
    }

    /// HE-137: after a turn that took in a message that was no answer (a question on the guide), the open question's
    /// card, if it can't be answered any more, is opened again as it was. None when no question waits for an answer.
    pub fn reopen(&self, caller: &Caller, call_id: &str) -> Result<Option<Asked>, ToolFail> {
        self.on()?;
        let Some(subject) = self.of_thread_row(caller)? else {
            return Ok(None);
        };
        let j = self.judge(subject.clone())?;
        let Some(open) = j.open().cloned() else {
            return Ok(None);
        };
        if open.answer.is_some() {
            return Ok(None);
        }
        let stored = match &open.request_id {
            Some(r) => self.db.read(|c| thread_store::request(c, &caller.id, r))?,
            None => None,
        };
        let answerable = match &stored {
            Some(s) if s.request.resolution().is_none() => match s.write_no {
                None => true,
                Some(n) => !self
                    .readers
                    .moved_on(&caller.id, n)
                    .map_err(|e| ToolFail::Defect(e.to_string()))?,
            },
            _ => false,
        };
        let asked = Asked {
            id: qid(open.number),
            attention: attention_of(&open),
        };
        if answerable {
            return Ok(Some(asked));
        }
        let hint = stored.and_then(|s| match &s.request {
            ThreadRequest::Question(q) => quiz_card_of(q.metadata.as_ref()).and_then(|c| c.hint),
            _ => None,
        });
        self.close_card(subject.task_id.as_deref(), &open, reasked_card());
        let request = self.open_card(
            &caller.id,
            call_id,
            &open,
            Self::objective_names(&j, &open),
            hint,
        )?;
        self.update_question(
            &subject,
            &open.id,
            &QuestionColumns {
                request_id: Some(Some(request)),
                ..Default::default()
            },
        )?;
        Ok(Some(asked))
    }

    /// `learning_get`'s record: the thread's subject, its objectives with levels, the last questions, and what the rule
    /// still wants (the guide's part is [`Learning::guide_brief`]).
    pub fn brief(&self, caller: &Caller) -> Result<serde_json::Map<String, Value>, ToolFail> {
        let j = self.judge(self.subject_of(caller, "learning_get")?)?;
        let s = &j.subject;
        let open = j.open();
        let marked = j
            .questions
            .iter()
            .filter(|q| q.mark.as_deref().is_some_and(|m| m != "unanswered"))
            .count();
        // HE-134: what the builder prepared and the thread hasn't asked, without the answer keys.
        let all = self.db.read(|c| rows::prepared(c, &s.id))?;
        let waiting: Vec<_> = all.iter().filter(|p| p.question_id.is_none()).collect();
        let waiting = &waiting[waiting.len().saturating_sub(LAST_PREPARED)..];
        let recent = &j.questions[j.questions.len().saturating_sub(RULE.rest)..];
        let mut resting_ids: Vec<&str> = vec![];
        for q in recent {
            for o in &q.objectives {
                if !resting_ids.contains(&o.as_str()) {
                    resting_ids.push(o);
                }
            }
        }
        let resting: Vec<String> = resting_ids.iter().filter_map(|id| j.oid_of(id)).collect();
        let last = &j.questions[j.questions.len().saturating_sub(LAST_QUESTIONS)..];
        let final_passed = j.decision.r#final.as_ref().map(|f| {
            qid(j
                .questions
                .iter()
                .find(|q| &q.id == f)
                .map_or(0, |q| q.number))
        });
        let placement = if marked as i64 >= RULE.placement.min {
            "done".to_owned()
        } else {
            format!(
                "due: {} to {} quick questions across the core objectives",
                RULE.placement.min, RULE.placement.max
            )
        };
        let out = json!({
            "subject": {
                "name": s.name,
                "scope": s.scope,
                // HE-135: false for a subject of no project, which has no repository.
                "project": s.project_id.is_some(),
                "guide": s.guide,
                "commit": s.commit,
                "status": s.status,
                "known_at": s.known_at,
                "summary": s.summary,
            },
            "objectives": objectives_view(&j),
            "questions": last.iter().map(|q| question_view(&j, q)).collect::<Vec<_>>(),
            "asked": j.questions.len(),
            "open": open.map(|q| qid(q.number)),
            "prepared": waiting.iter().map(|p| json!({
                "id": pid(p.number),
                "objectives": p.fields.objectives.iter().filter_map(|id| j.oid_of(id)).collect::<Vec<_>>(),
                "kind": kind_of(&p.fields.kind),
                "final": p.fields.r#final,
                "prompt": first_line(&p.fields.prompt),
            })).collect::<Vec<_>>(),
            "rule": {
                "levels": levels_json(&j.decision.counts),
                "known": j.decision.known,
                "final_passed": final_passed,
                "resting": resting,
                "placement": placement,
                "numbers": {
                    "correct": RULE.correct, "kinds": RULE.kinds, "applied": RULE.applied,
                    "apart": RULE.apart, "rest": RULE.rest, "final": RULE.r#final,
                },
            },
            "wants": wants(&j),
        });
        Ok(match out {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        })
    }

    /// The subject `learning_set` names: the caller's own (a learning thread), or by name one of its project's, or
    /// (HE-135) for a caller in no project one of its profile's subjects of no project.
    fn named(&self, caller: &Caller, name: Option<String>) -> Result<SubjectRow, ToolFail> {
        let own = self.of_thread_row(caller)?;
        let is_own = match (&name, &own) {
            (None, _) => true,
            (Some(n), Some(o)) => o.name.to_lowercase() == n.to_lowercase(),
            _ => false,
        };
        if is_own {
            return match own {
                Some(o) => Ok(o),
                None => refuse("learning_set needs the subject: its name, as on the Learn page"),
            };
        }
        let name = name.unwrap_or_default();
        let project = caller.project_id.as_deref();
        let found = self
            .db
            .read(|c| rows::by_name(c, &caller.profile_id, project, &name))?;
        if let Some(f) = found {
            return Ok(f);
        }
        let of = match project {
            None => SubjectsOf::Profile {
                id: &caller.profile_id,
                alone: true,
            },
            Some(p) => SubjectsOf::Project(p),
        };
        let all: Vec<String> = self
            .db
            .read(|c| rows::subjects(c, of))?
            .iter()
            .map(|s| format!("\"{}\"", s.name))
            .collect();
        let head = if project.is_none() {
            format!("The profile has no subject of no project named \"{name}\"")
        } else {
            format!("The project has no subject named \"{name}\"")
        };
        let has = if all.is_empty() {
            String::new()
        } else {
            format!(" (it has {})", all.join(", "))
        };
        refuse(format!(
            "{head}{has}. Subjects are made from {} Learn page (New subject), which starts the subject's own thread: its agent registers them there.",
            if project.is_none() {
                "the profile's"
            } else {
                "the project's"
            }
        ))
    }

    /// `learning_set`: changes or adds objectives of a subject, its guide and commit.
    pub fn set(&self, caller: &Caller, input: &SetInput) -> Result<Value, ToolFail> {
        self.on()?;
        let subject = self.named(caller, blank(input.subject.as_deref()))?;
        let at = now();
        let given = input.objectives.clone().unwrap_or_default();
        let (added, updated) = self.db.tx(|tx| {
            // Only the objectives there before the call are changed; the call's new ones with their ids are added
            // first, then those without, numbered after every id taken.
            let before: HashMap<i64, ObjectiveRow> =
                rows::objectives(tx, std::slice::from_ref(&subject.id))?
                    .into_iter()
                    .map(|o| (o.number, o))
                    .collect();
            let mut seen: Vec<i64> = vec![];
            let mut with_ids: Vec<(&ObjectiveInput, i64)> = vec![];
            let mut unnamed: Vec<&ObjectiveInput> = vec![];
            for o in &given {
                let Some(id) = &o.id else {
                    unnamed.push(o);
                    continue;
                };
                let Some(n) = number_of('O', id) else {
                    return refuse(format!("\"{id}\" isn't an objective's id: they're O1, O2…"));
                };
                if seen.contains(&n) {
                    return refuse(format!("O{n} is given twice"));
                }
                seen.push(n);
                with_ids.push((o, n));
            }
            let mut added: Vec<ObjectiveRow> = vec![];
            let mut updated: Vec<String> = vec![];
            let mut add =
                |tx: &huntaway_platform::db::Tx<'_>, o: &ObjectiveInput, n: Option<i64>| {
                    let Some(text) = blank(o.text.as_deref()) else {
                        return refuse(match n {
                            None => "A new objective needs its text".to_owned(),
                            Some(n) => format!("O{n}, a new objective, needs its text"),
                        });
                    };
                    let c = columns_of(o);
                    let row = rows::insert_objective(
                        tx,
                        &NewObjectiveRow {
                            id: new_id(),
                            subject_id: subject.id.clone(),
                            number: n,
                            text,
                            core: c.core.unwrap_or(true),
                            refs: c.refs.unwrap_or_default(),
                            kinds: c.kinds.unwrap_or_default(),
                            check: c.check.flatten(),
                            retired: c.retired.unwrap_or(false),
                        },
                        &at,
                    )?;
                    added.push(row);
                    Ok(())
                };
            for (o, n) in with_ids {
                match before.get(&n) {
                    None => add(tx, o, Some(n))?,
                    Some(was) => {
                        rows::update_objective(tx, &was.id, &columns_of(o), &at)?;
                        updated.push(oid(was));
                    }
                }
            }
            for o in unnamed {
                add(tx, o, None)?;
            }
            rows::update_subject(
                tx,
                &subject.id,
                &SubjectColumns {
                    guide: input.guide.as_ref().map(|g| blank(g.as_deref())),
                    commit: input.commit.as_ref().map(|c| blank(c.as_deref())),
                    ..Default::default()
                },
                &at,
            )?;
            changed(tx, &subject, false);
            added.sort_by_key(|o| o.number);
            Ok::<_, ToolFail>((added.iter().map(oid).collect::<Vec<_>>(), updated))
        })?;
        let now_subject = self
            .db
            .read(|c| rows::subject(c, &subject.id))?
            .unwrap_or(subject);
        let j = self.judge(now_subject)?;
        Ok(json!({
            "subject": j.subject.name,
            "guide": j.subject.guide,
            "commit": j.subject.commit,
            "added": added,
            "updated": updated,
            "objectives": objectives_view(&j),
        }))
    }

    /// The objectives a question is on, by `O<n>`, checked: none retired or unknown.
    fn objectives_for(
        j: &Judged,
        refs: &[String],
        r#final: bool,
        tool: &str,
    ) -> Result<Vec<ObjectiveRow>, ToolFail> {
        let live: Vec<&ObjectiveRow> = j.objectives.iter().filter(|o| !o.retired).collect();
        if refs.is_empty() {
            if !r#final {
                return refuse(format!(
                    "{tool} needs the objectives the question tests (O1, O2…)"
                ));
            }
            let core: Vec<ObjectiveRow> = live.into_iter().filter(|o| o.core).cloned().collect();
            if core.is_empty() {
                return refuse(
                    "The subject has no core objectives for a final task: register them with learning_set",
                );
            }
            return Ok(core);
        }
        let mut found: Vec<ObjectiveRow> = vec![];
        for r in refs {
            let o = number_of('O', r).and_then(|n| j.objectives.iter().find(|x| x.number == n));
            let Some(o) = o else {
                let has = j.objectives.iter().map(oid).collect::<Vec<_>>().join(", ");
                let has = if has.is_empty() {
                    "none: register them with learning_set".to_owned()
                } else {
                    has
                };
                return refuse(format!("The subject has no objective {r} (it has {has})"));
            };
            if o.retired {
                return refuse(format!("{} is retired", oid(o)));
            }
            if !found.iter().any(|f| f.id == o.id) {
                found.push(o.clone());
            }
        }
        Ok(found)
    }

    /// A question given whole (to `quiz_ask` or `quiz_prepare`), checked against its kind and the subject.
    fn checked(j: &Judged, input: &AskInput, tool: &str) -> Result<Checked, ToolFail> {
        let r#final = input.r#final.unwrap_or(false);
        let objectives =
            Self::objectives_for(j, input.objectives.as_deref().unwrap_or(&[]), r#final, tool)?;
        let Some(kind) = input.kind else {
            return refuse(format!("{tool} needs the question's kind"));
        };
        let Some(prompt) = blank(input.prompt.as_deref()) else {
            return refuse(format!("{tool} needs the question's prompt"));
        };
        let Some(expected) = blank(input.expected.as_deref()) else {
            return refuse(format!(
                "{tool} needs expected: the answer you established from the repository before asking"
            ));
        };
        let options: Vec<String> = input
            .options
            .iter()
            .flatten()
            .map(|o| js::trim(o).to_owned())
            .collect();
        if kind == QuestionKind::Pick {
            if options.len() < 2 {
                return refuse("A Pick question needs its options (two at least)");
            }
            if options.len() > MAX_PICK_OPTIONS {
                return refuse(format!(
                    "A Pick question has {MAX_PICK_OPTIONS} options at most"
                ));
            }
            if options.iter().any(String::is_empty) {
                return refuse("Each of a Pick question's options needs its text");
            }
            let mut distinct = options.clone();
            distinct.sort();
            distinct.dedup();
            if distinct.len() != options.len() {
                return refuse("A Pick question's options must all be different");
            }
            if options
                .iter()
                .any(|o| o == QUIZ_HINT || o == QUIZ_DONT_KNOW)
            {
                return refuse(format!(
                    "\"{QUIZ_HINT}\" and \"{QUIZ_DONT_KNOW}\" are the card's own: a Pick option can't be either"
                ));
            }
            if input.starter.is_some() {
                return refuse("A Pick question has options, not starter code");
            }
        } else if !options.is_empty() {
            return refuse(format!(
                "Only a Pick question has options (this one is {kind})"
            ));
        }
        let starter = input.starter.clone().filter(|s| !js::trim(s).is_empty());
        let language = if starter.is_none() {
            None
        } else {
            blank(input.language.as_deref())
        };
        Ok(Checked {
            fields: QuestionFields {
                objectives: objectives.iter().map(|o| o.id.clone()).collect(),
                kind: kind.as_str().to_owned(),
                r#final,
                prompt,
                options: (kind == QuestionKind::Pick).then_some(options),
                starter,
                language,
                expected,
                check: blank(input.check.as_deref()),
                commit: blank(input.commit.as_deref()).or_else(|| j.subject.commit.clone()),
            },
            objectives,
            prepared: None,
        })
    }

    /// HE-134: the prepared question `quiz_ask` names, as it's recorded.
    fn prepared_for(
        &self,
        j: &Judged,
        reference: &str,
        input: &AskInput,
    ) -> Result<Checked, ToolFail> {
        let all = self.db.read(|c| rows::prepared(c, &j.subject.id))?;
        let p = number_of('P', reference).and_then(|n| all.iter().find(|x| x.number == n));
        let Some(p) = p else {
            let waiting: Vec<String> = all
                .iter()
                .filter(|x| x.question_id.is_none())
                .map(|x| pid(x.number))
                .collect();
            let tail = if waiting.is_empty() {
                ": one is prepared with quiz_prepare".to_owned()
            } else {
                format!(" (not asked yet: {})", waiting.join(", "))
            };
            return refuse(format!(
                "The subject has no prepared question {reference}{tail}"
            ));
        };
        if let Some(asked) = &p.question_id {
            let was = j.questions.iter().find(|q| &q.id == asked);
            return refuse(format!(
                "{} was asked already{}: a prepared question is asked once",
                pid(p.number),
                was.map_or(String::new(), |q| format!(", as {}", qid(q.number)))
            ));
        }
        let given = input.kind.is_some()
            || input.prompt.is_some()
            || input.expected.is_some()
            || input.options.is_some()
            || input.starter.is_some()
            || input.language.is_some()
            || input.check.is_some()
            || input.objectives.is_some();
        if given {
            return refuse(
                "With prepared, quiz_ask takes nothing else: the question is asked as it was prepared",
            );
        }
        let objectives: Vec<ObjectiveRow> = p
            .fields
            .objectives
            .iter()
            .filter_map(|id| j.objectives.iter().find(|o| &o.id == id).cloned())
            .collect();
        let retired: Vec<String> = objectives.iter().filter(|o| o.retired).map(oid).collect();
        if !retired.is_empty() {
            return refuse(format!(
                "{} tests {}, retired since it was prepared: have another prepared",
                pid(p.number),
                retired.join(", ")
            ));
        }
        if objectives.is_empty() {
            return refuse(format!(
                "{} tests no objective the subject has now: have another prepared",
                pid(p.number)
            ));
        }
        let mut fields = p.fields.clone();
        fields.objectives = objectives.iter().map(|o| o.id.clone()).collect();
        Ok(Checked {
            objectives,
            fields,
            prepared: Some(p.id.clone()),
        })
    }

    /// `quiz_ask`: records a question on the thread's subject and opens its card in the thread.
    pub fn ask(&self, caller: &Caller, call_id: &str, input: &AskInput) -> Result<Asked, ToolFail> {
        let subject = self.subject_of(caller, "quiz_ask")?;
        let j = self.judge(subject.clone())?;
        if let Some(open) = j.open() {
            return refuse(format!(
                "{} is still open: mark it with quiz_mark first (unanswered, if the user moved on without answering it)",
                qid(open.number)
            ));
        }
        let checked = match blank(input.prepared.as_deref()) {
            None => Self::checked(&j, input, "quiz_ask")?,
            Some(r) => self.prepared_for(&j, &r, input)?,
        };
        let at = now();
        let asked = self.db.tx(|tx| {
            let q = rows::insert_question(tx, &new_id(), &subject.id, &checked.fields, None, &at)?;
            if let Some(p) = &checked.prepared {
                rows::asked_prepared(tx, p, &q.id)?;
            }
            // A paused subject is being learnt again.
            if subject.status == "paused" {
                rows::update_subject(
                    tx,
                    &subject.id,
                    &SubjectColumns {
                        status: Some("learning".into()),
                        ..Default::default()
                    },
                    &at,
                )?;
            }
            changed(tx, &subject, false);
            Ok::<_, ToolFail>(q)
        })?;
        let names = checked.objectives.iter().map(oid).collect();
        let request = self.open_card(&caller.id, call_id, &asked, names, None)?;
        self.db.tx(|tx| {
            rows::update_question(
                tx,
                &asked.id,
                &QuestionColumns {
                    request_id: Some(Some(request)),
                    ..Default::default()
                },
            )
            .map_err(ToolFail::from)
        })?;
        Ok(Asked {
            id: qid(asked.number),
            attention: attention_of(&asked),
        })
    }

    /// HE-134, `quiz_prepare`: keeps a question the subject's builder prepared, with its answer key; its `P<n>`.
    pub fn prepare(&self, caller: &Caller, input: &AskInput) -> Result<String, ToolFail> {
        let subject = self.subject_of(caller, "quiz_prepare")?;
        let checked = Self::checked(&self.judge(subject.clone())?, input, "quiz_prepare")?;
        let at = now();
        let made = self.db.tx(|tx| {
            rows::insert_prepared(tx, &new_id(), &subject.id, &checked.fields, &at)
                .map_err(ToolFail::from)
        })?;
        Ok(pid(made.number))
    }

    /// The question `quiz_mark` marks: the one named, else the open one.
    fn marked_one(
        j: &Judged,
        reference: Option<String>,
        contested: bool,
    ) -> Result<QuestionRow, ToolFail> {
        let Some(r) = reference else {
            return match j.open() {
                Some(q) => Ok(q.clone()),
                None => refuse(
                    "No question is open: name the question (Q3) to change a mark the user contested, with contested: true, or ask one with quiz_ask",
                ),
            };
        };
        let q = number_of('Q', &r).and_then(|n| j.questions.iter().find(|x| x.number == n));
        let Some(q) = q else {
            return refuse(format!("The subject has no question {r}"));
        };
        if q.mark.is_some() && !contested {
            return refuse(format!(
                "{} isn't open: it's marked {} already. To change a mark the user contested, give contested: true",
                qid(q.number),
                q.mark.as_deref().unwrap_or("")
            ));
        }
        Ok(q.clone())
    }

    /// `quiz_mark`: marks the open question (or the one named, contested); the levels now.
    pub fn mark(&self, caller: &Caller, input: &MarkInput) -> Result<Value, ToolFail> {
        let subject = self.subject_of(caller, "quiz_mark")?;
        let before = self.judge(subject.clone())?;
        let contested = input.contested.unwrap_or(false);
        let q = Self::marked_one(&before, blank(input.question.as_deref()), contested)?;
        let at = now();
        let answer = blank(input.answer.as_deref());
        let expected = blank(input.expected.as_deref());
        if expected.is_some() && !contested {
            return refuse(
                "expected is corrected only for a mark the user contested (contested: true)",
            );
        }
        let fresh_answer = answer.filter(|_| q.answer.is_none());
        self.update_question(
            &subject,
            &q.id,
            &QuestionColumns {
                mark: Some(Some(input.mark.as_str().to_owned())),
                feedback: Some(blank(input.feedback.as_deref()).or_else(|| q.feedback.clone())),
                hinted: Some(q.hinted || input.hinted.unwrap_or(false)),
                answered_at: fresh_answer.as_ref().map(|_| Some(at.clone())),
                answer: fresh_answer.map(Some),
                expected,
                marked_at: Some(Some(at.clone())),
                ..Default::default()
            },
        )?;
        let closing = if input.mark == Mark::Unanswered {
            unanswered_card()
        } else {
            marked_card()
        };
        self.close_card(subject.task_id.as_deref(), &q, closing);
        let after = self.judge(subject)?;
        let moved: Vec<Value> = q
            .objectives
            .iter()
            .filter_map(|id| {
                let o = after.objectives.iter().find(|x| &x.id == id)?;
                let was = before.decision.objectives.get(id).map(|d| d.level);
                let is = after.decision.objectives.get(id).map(|d| d.level);
                Some(json!({
                    "id": oid(o),
                    "was": was.unwrap_or(huntaway_protocol::contracts::Level::New),
                    "is": is.unwrap_or(huntaway_protocol::contracts::Level::New),
                }))
            })
            .collect();
        let mut out = serde_json::Map::new();
        out.insert("question".into(), json!(qid(q.number)));
        out.insert("mark".into(), json!(input.mark));
        out.insert("applied".into(), json!(is_applied(kind_of(&q.kind))));
        out.insert("moved".into(), Value::Array(moved));
        out.extend(levels_view(&after));
        Ok(Value::Object(out))
    }

    /// `learning_finish`: the subject known (refused while the rule says it isn't), or, `paused`, the sitting ended.
    pub fn finish(&self, caller: &Caller, input: &FinishInput) -> Result<Value, ToolFail> {
        let subject = self.subject_of(caller, "learning_finish")?;
        let j = self.judge(subject.clone())?;
        let summary = blank(input.summary.as_deref());
        let at = now();
        let status = if input.paused == Some(true) {
            // The sitting ends: an open question counts for nothing, and its card closes.
            let open: Vec<QuestionRow> = j
                .questions
                .iter()
                .filter(|q| q.mark.is_none())
                .cloned()
                .collect();
            self.db.tx(|tx| {
                for q in &open {
                    rows::update_question(
                        tx,
                        &q.id,
                        &QuestionColumns {
                            mark: Some(Some("unanswered".into())),
                            marked_at: Some(Some(at.clone())),
                            ..Default::default()
                        },
                    )?;
                }
                rows::update_subject(
                    tx,
                    &subject.id,
                    &SubjectColumns {
                        status: Some("paused".into()),
                        summary: summary.clone().map(Some),
                        ..Default::default()
                    },
                    &at,
                )?;
                changed(tx, &subject, false);
                Ok::<_, ToolFail>(())
            })?;
            for q in &open {
                self.close_card(subject.task_id.as_deref(), q, unanswered_card());
            }
            "paused"
        } else {
            if !j.decision.known {
                return refuse(format!("The subject isn't known yet. {}", wants(&j)));
            }
            let Some(summary) = summary else {
                return refuse(
                    "learning_finish needs the summary: what the user knows, what took several tries, what to learn next",
                );
            };
            self.db.tx(|tx| {
                rows::update_subject(
                    tx,
                    &subject.id,
                    &SubjectColumns {
                        status: Some("known".into()),
                        known_at: Some(Some(at.clone())),
                        summary: Some(Some(summary)),
                        ..Default::default()
                    },
                    &at,
                )?;
                changed(tx, &subject, false);
                Ok::<_, ToolFail>(())
            })?;
            "known"
        };
        let mut out = serde_json::Map::new();
        out.insert("status".into(), json!(status));
        out.extend(levels_view(&self.judge(subject)?));
        Ok(Value::Object(out))
    }

    /// An answer on a question's card: what the agent is told, and what's recorded once it's sent.
    pub fn answered(
        &self,
        request: &QuestionRequest,
        choices: &[String],
        text: Option<&str>,
    ) -> (String, Option<Recorded>) {
        let card = quiz_card_of(request.metadata.as_ref());
        let q = card.as_ref().and_then(|c| {
            self.db
                .read(|conn| rows::question(conn, &c.question_id))
                .ok()
                .flatten()
        });
        let number = card
            .as_ref()
            .map(|c| c.number)
            .or(q.as_ref().map(|q| q.number))
            .unwrap_or(0);
        let hint = choices.iter().any(|c| c == QUIZ_HINT);
        let dont_know = choices.iter().any(|c| c == QUIZ_DONT_KNOW);
        let answer = if dont_know {
            QUIZ_DONT_KNOW.to_owned()
        } else {
            choices
                .iter()
                .map(String::as_str)
                .chain(text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let given = if hint {
            CardAnswer::Hint
        } else if dont_know {
            CardAnswer::DontKnow
        } else {
            CardAnswer::Answer(&answer)
        };
        let message = answered_text(number, &given);
        let record = q.map(|q| Recorded {
            question: q.id,
            subject: q.subject_id,
            hint,
            answer: if hint { None } else { Some(answer.clone()) },
        });
        (message, record)
    }

    /// Records an answer on a card once its message is sent: hinted when a hint was asked for, else the answer.
    pub fn record(&self, r: &Recorded) {
        let at = now();
        let done = self.db.tx(|tx| {
            let subject = rows::subject(tx, &r.subject)?;
            let columns = match &r.answer {
                None => QuestionColumns {
                    hinted: Some(true),
                    ..Default::default()
                },
                Some(a) => QuestionColumns {
                    answer: Some(Some(a.clone())),
                    answered_at: Some(Some(at.clone())),
                    ..Default::default()
                },
            };
            rows::update_question(tx, &r.question, &columns)?;
            if let Some(s) = &subject {
                changed(tx, s, false);
            }
            Ok::<_, ToolFail>(())
        });
        if let Err(e) = done {
            tracing::error!(
                module = "learning",
                "question={} recording its answer: {e:?}",
                r.question
            );
        }
    }
}

/// The learning area as the questions' quiz answerer (`Questions.onQuizAnswer`).
pub struct QuizAnswers(pub std::sync::Arc<Learning>);

impl huntaway_runs::permissions::questions::QuizAnswerer for QuizAnswers {
    fn answered(
        &self,
        _task: &str,
        request: &QuestionRequest,
        choices: &[String],
        text: Option<&str>,
    ) -> (String, Box<dyn FnOnce() + Send>) {
        let (message, record) = self.0.answered(request, choices, text);
        let learning = self.0.clone();
        (
            message,
            Box::new(move || {
                if let Some(r) = record {
                    learning.record(&r);
                }
            }),
        )
    }
}

/// What an answer on a card records once its message is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub question: String,
    pub subject: String,
    pub hint: bool,
    /// None for a hint asked for.
    pub answer: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_as_the_skill_says_them() {
        assert_eq!(number_of('O', "O3"), Some(3));
        assert_eq!(number_of('O', " o12 "), Some(12));
        assert_eq!(number_of('O', "3"), Some(3));
        assert_eq!(number_of('O', "Q3"), None);
        assert_eq!(number_of('O', "O0"), None);
        assert_eq!(number_of('C', "C"), None);
        assert_eq!(number_of('P', "p007"), Some(7));
    }

    #[test]
    fn a_prompts_first_line() {
        assert_eq!(first_line("\n  \nWhat is it?\nMore"), "What is it?");
        let long = "x".repeat(130);
        assert_eq!(first_line(&long), format!("{}…", "x".repeat(119)));
    }
}
