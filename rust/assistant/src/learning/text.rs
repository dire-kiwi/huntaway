//! What a learning subject's thread is sent (apps/server/src/learning/text.ts): its start message, the answers given on
//! its question cards (HE-128), and the questions asked on its guide (HE-137); and how the cards are closed.

use huntaway_protocol::contracts::{GuideAnchor, GuideFileRef};
use huntaway_protocol::domain::learning_guide::file_ref_text;
use huntaway_protocol::thread::{RequestResolution, RequestResolutionOutcome};

/// What the start message says of a subject.
pub struct StartFacts<'a> {
    pub name: &'a str,
    pub scope: &'a str,
    /// A Docs document it refers to (its slug), if the user gave one.
    pub guide: Option<&'a str>,
    /// Whether it's a part of a project (HE-135).
    pub project: bool,
}

pub fn start_message(s: &StartFacts) -> String {
    let mut out = format!("Start the subject \"{}\".", s.name);
    if !s.scope.is_empty() {
        out += &format!("\n\nWhat it should cover, and what for: {}", s.scope);
    }
    if !s.project {
        out += "\n\nIt isn't a part of a project: there is no repository for it. Teach it from sources you find and read.";
    }
    out += "\n\nIt has no guide yet: propose its outline and objectives, then write one and publish it with `guide_publish`.";
    if let Some(g) = s.guide {
        out += &format!(
            "\n\nThe Docs document `{g}` is about it: read it first, and work from it where it's still true{}.",
            if s.project { " of the code" } else { "" }
        );
    }
    out
}

// ---- questions on the guide (HE-137) -------------------------------------------------------------------------------

/// `C3`: a guide's question as the user and the agent say it.
pub fn cid(number: i64) -> String {
    format!("C{number}")
}

/// A passage as it's quoted to the agent: each line after `> `.
fn quoted(text: &str) -> String {
    text.split('\n')
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where a question is, in words: the page, and the file and lines of an editor's selection.
fn where_of(page: &str, anchor: &GuideAnchor) -> String {
    let Some(file) = &anchor.file else {
        return format!("on the page `{page}`");
    };
    let lines = match (anchor.start, anchor.end) {
        (None, _) => String::new(),
        (Some(s), None) => format!(", line {s}"),
        (Some(s), Some(e)) if e == s => format!(", line {s}"),
        (Some(s), Some(e)) => format!(", lines {s} to {e}"),
    };
    format!(
        "in the editor on `{}`{lines}, on the page `{page}`",
        file_ref_text(file)
    )
}

/// Where the user's own copy of a file is, in the thread's folder (`edits/repo/<path>`).
pub fn edit_path(root: &str, path: &str) -> String {
    format!("edits/{root}/{path}")
}

/// A question on the guide as the message tells it: its number, page, passage and anchor.
pub struct GuideQuestion<'a> {
    pub number: i64,
    pub page: &'a str,
    pub quote: &'a str,
    pub anchor: &'a GuideAnchor,
}

/// The message a question on the guide sends the agent, as the user's. `text` is the question, or what the user said
/// under it since; `edited`: the user has their own copy of the editor's file.
pub fn guide_question_text(c: &GuideQuestion, text: &str, again: bool, edited: bool) -> String {
    let mut out = format!(
        "{} the guide, {}, {}",
        if again { "More on" } else { "A question on" },
        cid(c.number),
        where_of(c.page, c.anchor)
    );
    if c.quote.is_empty() {
        out += ":";
    } else {
        out += &format!(", about:\n\n{}\n", quoted(c.quote));
    }
    out += &format!("\n{text}\n\n");
    if edited && let Some(GuideFileRef { root, path }) = &c.anchor.file {
        out += &format!(
            "Their own copy of the file, as they edited it, is `{}` in your folder.\n\n",
            edit_path(root.as_str(), path)
        );
    }
    out += &format!(
        "Answer with `guide_answer` (comment {}): your answer shows under that passage of the guide.",
        cid(c.number)
    );
    out
}

// ---- the question card (HE-128) ----------------------------------------------------------------------------------

/// What the user did on a question's card.
pub enum CardAnswer<'a> {
    Hint,
    DontKnow,
    Answer(&'a str),
}

/// The message an answer on a question's card sends the agent, as the user's.
pub fn answered_text(number: i64, given: &CardAnswer) -> String {
    match given {
        CardAnswer::Hint => format!("Q{number}: a hint, please."),
        CardAnswer::DontKnow => format!("Q{number}: I don't know."),
        CardAnswer::Answer(a) if a.contains('\n') => format!("Q{number}, my answer:\n\n{a}"),
        CardAnswer::Answer(a) => format!("Q{number}, my answer: {a}"),
    }
}

fn cancelled(message: &str) -> RequestResolution {
    RequestResolution {
        outcome: RequestResolutionOutcome::Cancel,
        always: None,
        message: Some(message.to_owned()),
        permission_mode: None,
        answers: None,
    }
}

/// How a question's card is closed once it's marked (the user answered in a message instead).
pub fn marked_card() -> RequestResolution {
    cancelled("Answered with a message instead")
}

/// How a question's card still open is closed when the agent gives a hint: the card opens again with it.
pub fn hinted_card() -> RequestResolution {
    cancelled("A hint was given: answer on the card below")
}

/// HE-137: how a card the conversation moved past is closed when it's opened again under what was said since.
pub fn reasked_card() -> RequestResolution {
    cancelled("Replaced by a later question")
}

/// How a question's card is closed when the sitting ended (or it was marked unanswered) before it was answered.
pub fn unanswered_card() -> RequestResolution {
    cancelled("Not answered")
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::contracts::GuideRoot;

    #[test]
    fn a_start_message() {
        assert_eq!(
            start_message(&StartFacts {
                name: "Charts",
                scope: "",
                guide: Some("charts-guide"),
                project: true
            }),
            "Start the subject \"Charts\".\n\nIt has no guide yet: propose its outline and objectives, then write one and publish it with `guide_publish`.\n\nThe Docs document `charts-guide` is about it: read it first, and work from it where it's still true of the code."
        );
        assert!(
            start_message(&StartFacts {
                name: "Rockets",
                scope: "the pump",
                guide: None,
                project: false
            })
            .contains(
                "What it should cover, and what for: the pump\n\nIt isn't a part of a project"
            )
        );
    }

    #[test]
    fn a_question_on_the_guide() {
        let anchor = GuideAnchor {
            before: None,
            file: Some(GuideFileRef {
                root: GuideRoot::Repo,
                path: "src/a.ts".into(),
            }),
            start: Some(3),
            end: Some(5),
        };
        let q = GuideQuestion {
            number: 3,
            page: "checks",
            quote: "one\ntwo",
            anchor: &anchor,
        };
        assert_eq!(
            guide_question_text(&q, "Why?", false, true),
            "A question on the guide, C3, in the editor on `repo:src/a.ts`, lines 3 to 5, on the page `checks`, about:\n\n> one\n> two\n\nWhy?\n\nTheir own copy of the file, as they edited it, is `edits/repo/src/a.ts` in your folder.\n\nAnswer with `guide_answer` (comment C3): your answer shows under that passage of the guide."
        );
    }

    #[test]
    fn a_cards_answers() {
        assert_eq!(
            answered_text(3, &CardAnswer::Answer("B")),
            "Q3, my answer: B"
        );
        assert_eq!(
            answered_text(3, &CardAnswer::Answer("a\nb")),
            "Q3, my answer:\n\na\nb"
        );
        assert_eq!(answered_text(3, &CardAnswer::DontKnow), "Q3: I don't know.");
        assert_eq!(answered_text(3, &CardAnswer::Hint), "Q3: a hint, please.");
    }
}
