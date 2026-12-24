//! The questions that agents ask with the board's `request_user_input`: a card in the thread, whose answer is the
//! user's next message.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::contract::types::{ConflictReason, Question, QuestionOption, Task};
use crate::error::{Res, conflict, invalid, not_found};
use crate::learning::quiz;
use crate::platform::db::Tx;
use crate::platform::row::Rows;
use crate::platform::text::some;
use crate::runs::queue::{Outgoing, reaches_agent};
use crate::tasks::repo;
use crate::threads::{self, readers, store};

pub const APPROVE: &str = "Approve";
pub const DENY: &str = "Deny";
const MAX_OPTIONS: usize = 9;
pub const REPLACED: &str = "Replaced by a later question";
pub const QUESTION_ID: &str = "q";

/// What the tool is given.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Args {
    pub question: String,
    pub options: Option<Vec<QuestionOption>>,
    pub multi_select: Option<bool>,
    pub allow_other: Option<bool>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
    pub allow_other: bool,
}

pub fn card(args: &Args) -> Result<Card, String> {
    let question = some(&args.question).ok_or("request_user_input needs a question")?;
    let mut options: Vec<QuestionOption> = vec![];
    for o in args.options.iter().flatten() {
        let label = some(&o.label).ok_or("each of request_user_input's options needs a label")?;
        if options.iter().any(|x| x.label == label) {
            return Err(format!("request_user_input's options must have different labels (\"{label}\" is there twice)"));
        }
        options.push(QuestionOption { label, description: o.description.as_deref().and_then(some) });
    }
    if options.len() > MAX_OPTIONS {
        return Err(format!("request_user_input takes at most {MAX_OPTIONS} options"));
    }
    Ok(Card { question, options, multi_select: args.multi_select.unwrap_or(false), allow_other: args.allow_other.unwrap_or(true) })
}

/// Puts a question in the thread, once for a call.
pub fn ask(t: &Tx<'_>, task: &str, call: &str, c: &Card) -> Res<()> {
    if store::asked_in(t, task, call)? {
        return Ok(());
    }
    let mut asked = json!({"id": QUESTION_ID, "question": c.question, "multi_select": c.multi_select, "allow_other": c.allow_other});
    if !c.options.is_empty() {
        asked["options"] = json!(c.options);
    }
    let metadata = json!({"question": c.question, "options": c.options, "multi_select": c.multi_select, "allow_other": c.allow_other, "call_id": call});
    threads::open_request(t, task, json!({"type": "question", "questions": [asked], "metadata": metadata})).map(drop)
}

#[derive(Clone, Copy, Debug)]
pub enum How {
    Replied,
    Replaced,
    Expired,
}
/// Closes a thread's open questions without an answer.
pub fn settle(t: &Tx<'_>, task: &str, how: How) -> Res<()> {
    let said = match how {
        How::Replied => "Answered with a message instead",
        How::Replaced => REPLACED,
        How::Expired => "Expired: its run ended before it was answered",
    };
    for (_, open) in readers::open_questions(t, task)? {
        threads::resolve_request(t, task, open["id"].as_str().unwrap_or_default(), &json!({"outcome": "cancel", "message": said}))?;
    }
    Ok(())
}

fn check(q: &Question, choices: &[String], text: Option<&str>) -> Result<(Vec<String>, Option<String>), String> {
    let options = q.options.as_deref().unwrap_or_default();
    let mut picked: Vec<String> = vec![];
    for c in choices.iter().map(|c| c.trim()) {
        if !options.iter().any(|o| o.label == c) {
            return Err(format!("\"{c}\" isn't one of the question's options"));
        }
        if !picked.iter().any(|p| p == c) {
            picked.push(c.into());
        }
    }
    let text = text.and_then(some);
    if text.is_some() && !options.is_empty() && q.allow_other == Some(false) {
        return Err("this question takes one of its options, not an answer of your own".into());
    }
    match picked.len() + usize::from(text.is_some()) {
        0 => Err("pick an option or write an answer".into()),
        1 => Ok((picked, text)),
        _ if q.multi_select == Some(true) => Ok((picked, text)),
        _ => Err("this question takes one answer".into()),
    }
}

/// An answer as the message it is sent as: the question quoted, and what was picked.
fn reply(question: &str, choices: &[String], text: Option<&str>) -> String {
    let quoted: Vec<String> = question.lines().map(|l| format!("> {l}").trim_end().to_owned()).collect();
    let answers: Vec<&str> = choices.iter().map(String::as_str).chain(text).collect();
    let said = match answers[..] {
        [one] => one.to_owned(),
        _ => answers.iter().map(|a| format!("- {}", a.replace('\n', "\n  "))).collect::<Vec<_>>().join("\n"),
    };
    format!("{}\n\n{said}", quoted.join("\n"))
}

pub async fn answer(app: &App, task: &str, id: &str, choices: &[String], text: Option<&str>) -> Res<Task> {
    let answered = || conflict(ConflictReason::NotPending, "this question has been answered already");
    let (asked, message, quiz) = app.tx(|t| {
        repo::need(t, task)?;
        let ours = |r: &Value| r["type"] == "question" && !r["metadata"]["call_id"].is_null() && r["metadata"]["connection"].is_null();
        let asked = store::request(t, task, id)?.filter(ours).ok_or_else(|| not_found("question", id))?;
        if !store::is_open(&asked) {
            return Err(answered());
        }
        let write_no = t.one::<i64>("SELECT write_no FROM thread_requests WHERE task_id = ? AND id = ?", [task, id])?;
        if write_no.map(|n| store::moved_on(t, task, n)).transpose()? == Some(true) {
            return Err(super::moved_on());
        }
        let q: Question = serde_json::from_value(asked["questions"][0].clone())?;
        let (choices, text) = check(&q, choices, text).map_err(|why| invalid("answer", why))?;
        let all: Vec<&String> = choices.iter().chain(&text).collect();
        if !threads::resolve_request(t, task, id, &json!({"outcome": "answer", "answers": {QUESTION_ID: all}}))? {
            return Err(answered());
        }
        let quiz = quiz::card_of(&asked);
        let said = match &quiz {
            Some(card) => quiz::answered(card, &choices, text.as_deref()),
            None => reply(&q.question, &choices, text.as_deref()),
        };
        Ok((asked, said, quiz.map(|card| (card, choices, text))))
    })?;
    let acted = if asked["metadata"]["merge_approval"] == true {
        crate::merge::gate::decide(app, task, choices.iter().any(|c| c.trim() == APPROVE)).await
    } else {
        crate::runs::send(app, task, Outgoing::user(message)).await
    };
    match acted {
        Ok(sent) => {
            app.tx(|t| {
                settle(t, task, How::Replied)?;
                quiz.map_or(Ok(()), |(card, choices, text)| quiz::record(t, &card, &choices, text.as_deref()))
            })?;
            Ok(sent)
        }
        Err(e) => {
            // It can be answered again.
            app.tx(|t| threads::open_request(t, task, asked))?;
            Err(e)
        }
    }
}

/// A message of the user's to a thread, which answers what the agent asked for.
pub async fn send(app: &App, task: &str, text: &str, queue: bool) -> Res<Task> {
    let sent = crate::runs::send(app, task, Outgoing { queue, ..Outgoing::user(text) }).await?;
    if reaches_agent(text) {
        app.tx(|t| settle(t, task, How::Replied))?;
        if !queue {
            super::skip(app, task)?;
        }
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(label: &str) -> QuestionOption {
        QuestionOption { label: label.into(), description: None }
    }

    #[test]
    fn a_card_has_different_options() {
        let args = |labels: &[&str]| Args { question: " Which? ".into(), options: Some(labels.iter().map(|l| option(l)).collect()), ..Args::default() };
        let c = card(&args(&["A ", "B"])).unwrap();
        assert_eq!((c.question.as_str(), c.options[0].label.as_str(), c.allow_other), ("Which?", "A", true));
        assert!(card(&args(&["A", " A"])).unwrap_err().contains("there twice"));
        assert!(card(&args(&["A", " "])).unwrap_err().contains("needs a label"));
        assert!(card(&args(&["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"])).unwrap_err().contains("at most 9"));
    }

    #[test]
    fn an_answer_fits_its_question() {
        let mut q = Question { options: Some(vec![option("A"), option("B")]), ..Question::default() };
        let of = |q: &Question, choices: &[&str], text: Option<&str>| check(q, &choices.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>(), text);
        assert_eq!(of(&q, &["A", " A "], Some(" ")), Ok((vec!["A".into()], None)));
        assert!(of(&q, &["C"], None).is_err() && of(&q, &[], None).is_err() && of(&q, &["A"], Some("and")).is_err());
        q.multi_select = Some(true);
        assert_eq!(of(&q, &["A"], Some("and")), Ok((vec!["A".into()], Some("and".into()))));
        q.allow_other = Some(false);
        assert!(of(&q, &["A"], Some("and")).is_err());
        assert_eq!(reply("One\n\nTwo?", &["A".into()], None), "> One\n>\n> Two?\n\nA");
        assert_eq!(reply("Q", &["A".into()], Some("b\nc")), "> Q\n\n- A\n- b\n  c");
    }
}
