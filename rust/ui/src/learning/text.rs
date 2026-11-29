//! What the Learn pages share and say (apps/web's `components/learning/learning.ts` and `guide/anchors.ts`): levels and
//! statuses in words and colours, a subject's route, a Docs document's slug, and where on a guide's page a question
//! goes. Pure.

use gpui::Hsla;
use huntaway_client::route::Route;
use huntaway_protocol::contracts::{
    GuideComment, LevelCounts, ObjectiveNeeds, QuestionKind, SubjectStatus,
};
use huntaway_protocol::domain::learning_guide::file_ref_text;
use huntaway_widgets::theme::{self, alpha, tw, white};

/// A subject's page: its project's, or (HE-135) its profile's for a subject of no project; with `guide`, on its Guide
/// tab at that page ("" for its first).
pub fn subject_route(
    project: Option<&str>,
    profile: Option<&str>,
    subject: &str,
    guide: Option<&str>,
) -> Route {
    let guide = guide.map(str::to_owned);
    match project {
        Some(p) => Route::Learn {
            project_id: p.to_owned(),
            subject: Some(subject.to_owned()),
            guide,
        },
        None => Route::ProfileLearn {
            profile: profile.unwrap_or_default().to_owned(),
            subject: Some(subject.to_owned()),
            guide,
        },
    }
}

/// A Docs document a subject refers to: its page on the board (the docs plugin's).
pub fn docs_route(profile_id: &str, slug: &str) -> Route {
    Route::Plugin {
        plugin: "docs".into(),
        path: format!("{profile_id}/d/{slug}"),
    }
}

/// How a status is said, its pill's background and its text colour.
pub fn status_said(s: SubjectStatus) -> (&'static str, Hsla, Hsla) {
    match s {
        SubjectStatus::Learning => (
            "Learning",
            alpha(gpui::rgb(0x60a5fa), 0.15),
            tw::sky_300().into(),
        ),
        SubjectStatus::Paused => ("Paused", white(0.06), theme::muted().into()),
        SubjectStatus::Known => (
            "Known",
            alpha(tw::emerald_500(), 0.15),
            tw::emerald_300().into(),
        ),
    }
}

/// A level's word, its pill's background and text colour, and its bar's colour.
pub fn level_said(level: &str) -> (&'static str, Hsla, Hsla, Hsla) {
    match level {
        "solid" => (
            "solid",
            alpha(tw::emerald_500(), 0.15),
            tw::emerald_300().into(),
            tw::emerald_400().into(),
        ),
        "shaky" => (
            "shaky",
            alpha(tw::amber_500(), 0.15),
            tw::amber_300().into(),
            tw::amber_400().into(),
        ),
        _ => (
            "new",
            white(0.06),
            theme::muted().into(),
            white(0.15),
        ),
    }
}

/// "3 solid · 1 shaky · 2 new", leaving out the levels none are at; "No objectives yet" for none.
pub fn levels_text(l: &LevelCounts) -> String {
    let parts: Vec<String> = [("solid", l.solid), ("shaky", l.shaky), ("new", l.new)]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(w, n)| format!("{n} {w}"))
        .collect();
    if parts.is_empty() {
        "No objectives yet".into()
    } else {
        parts.join(" · ")
    }
}

/// QuizCard.tsx's `KIND_LABEL`.
pub fn kind_label(k: QuestionKind) -> &'static str {
    match k {
        QuestionKind::Pick => "Pick",
        QuestionKind::Find => "Find",
        QuestionKind::Read => "Read",
        QuestionKind::Explain => "Explain",
        QuestionKind::Predict => "Predict",
        QuestionKind::Fix => "Fix",
        QuestionKind::Write => "Write",
    }
}

/// What the rule still wants of an objective, in a sentence.
pub fn needs_text(n: &ObjectiveNeeds) -> String {
    let mut bits = vec![format!(
        "{} more right answer{} without a hint",
        n.answers,
        if n.answers == 1 { "" } else { "s" }
    )];
    if !n.other_than.is_empty() {
        bits.push(format!(
            "of a kind other than {}",
            n.other_than
                .iter()
                .map(|k| kind_label(*k))
                .collect::<Vec<_>>()
                .join(" or ")
        ));
    }
    if n.applied {
        bits.push("one of them applied (Predict, Fix or Write)".into());
    }
    bits.join(", ")
}

/// A Docs document's slug: as given, or out of a link to one of its pages (`…/docs/<profile>/d/<slug>/…`).
pub fn guide_slug(text: &str) -> String {
    let given = text.trim();
    if let Some(i) = given.find("/docs/") {
        let rest = &given[i + 6..];
        if let Some((_, after)) = rest.split_once("/d/") {
            let slug: String = after
                .chars()
                .take_while(|c| !matches!(c, '/' | '?' | '#'))
                .collect();
            if !slug.is_empty() && !rest[..rest.find("/d/").unwrap_or(0)].contains('/') {
                return percent_decode(&slug);
            }
        }
    }
    given.to_owned()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// Text without its white space: what a passage is compared by.
pub fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A top-level block of a page as it's read for placing questions: its text, and its editor's file if it's one.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub text: String,
    pub file: Option<String>,
}

/// The block a question is shown under (anchors.ts's `blockOf`): its editor's for one asked in an editor; else the block
/// with its passage after the words before it, else the first with its passage. `None` for nowhere (or the page).
pub fn block_of(blocks: &[Block], c: &GuideComment) -> Option<usize> {
    if let Some(f) = &c.anchor.file {
        let want = file_ref_text(f);
        return blocks
            .iter()
            .position(|b| b.file.as_deref() == Some(&want));
    }
    let quote = squash(&c.quote);
    if quote.is_empty() {
        return None;
    }
    let texts: Vec<String> = blocks
        .iter()
        .map(|b| {
            if b.file.is_none() {
                squash(&b.text)
            } else {
                String::new()
            }
        })
        .collect();
    let before = squash(c.anchor.before.as_deref().unwrap_or(""));
    let exact = if before.is_empty() {
        None
    } else {
        let both = format!("{before}{quote}");
        texts.iter().position(|t| t.contains(&both))
    };
    exact.or_else(|| texts.iter().position(|t| t.contains(&quote)))
}

/// Each block's questions in the order asked, and those the page has no place for.
pub fn place<'a>(
    blocks: &[Block],
    comments: &'a [GuideComment],
) -> (Vec<Vec<&'a GuideComment>>, Vec<&'a GuideComment>) {
    let mut by = vec![Vec::new(); blocks.len()];
    let mut rest = Vec::new();
    for c in comments {
        match block_of(blocks, c) {
            Some(i) => by[i].push(c),
            None => rest.push(c),
        }
    }
    (by, rest)
}

/// Where a passage is in a text (anchors.ts's `find`): its byte range there, after `before` when that's found too.
pub fn find(text: &str, quote: &str, before: &str) -> Option<std::ops::Range<usize>> {
    let wanted = squash(quote);
    if wanted.is_empty() {
        return None;
    }
    let mut places = Vec::new();
    let mut squashed = String::new();
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            continue;
        }
        places.push((i, c.len_utf8()));
        squashed.push(c);
    }
    let lead = squash(before);
    // Positions in `squashed` are bytes: turn them into indices of `places`.
    let index_of = |byte: usize| squashed[..byte].chars().count();
    let exact = if lead.is_empty() {
        None
    } else {
        squashed
            .find(&format!("{lead}{wanted}"))
            .map(|i| i + lead.len())
    };
    let at = exact.or_else(|| squashed.find(&wanted))?;
    let first = index_of(at);
    let last = first + wanted.chars().count() - 1;
    let (s, _) = *places.get(first)?;
    let (e, l) = *places.get(last)?;
    Some(s..e + l)
}

/// A passage as it's shown over a question: one line of it.
pub fn brief(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max - 1).collect::<String>())
    } else {
        line
    }
}

/// Where a question is, when it's in an editor: its file and lines.
pub fn place_of(
    file: Option<&huntaway_protocol::contracts::GuideFileRef>,
    start: Option<i64>,
    end: Option<i64>,
) -> Option<String> {
    let file = file?;
    let lines = match (start, end) {
        (None, _) => String::new(),
        (Some(s), None) => format!(":{s}"),
        (Some(s), Some(e)) if e == s => format!(":{s}"),
        (Some(s), Some(e)) => format!(":{s}-{e}"),
    };
    Some(format!("{}{lines}", file_ref_text(file)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::contracts::{GuideAnchor, GuideFileRef, GuideRoot};

    fn comment(quote: &str, before: Option<&str>, file: Option<&str>) -> GuideComment {
        GuideComment {
            id: "c".into(),
            subject_id: "s".into(),
            number: 1,
            page: "index".into(),
            quote: quote.into(),
            anchor: GuideAnchor {
                before: before.map(str::to_owned),
                file: file.map(|p| GuideFileRef {
                    root: GuideRoot::Repo,
                    path: p.into(),
                }),
                start: None,
                end: None,
            },
            messages: vec![],
            resolved: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn block(text: &str) -> Block {
        Block {
            text: text.into(),
            file: None,
        }
    }

    /// anchors.test.ts's cases.
    #[test]
    fn questions_are_placed_where_their_passages_are() {
        let blocks = vec![
            block("A chart runs from its first state."),
            block("Each state runs, then the chart moves on."),
            Block {
                text: String::new(),
                file: Some("repo:src/a.ts".into()),
            },
        ];
        assert_eq!(block_of(&blocks, &comment("state", None, None)), Some(0));
        assert_eq!(
            block_of(&blocks, &comment("state", Some("Each"), None)),
            Some(1)
        );
        assert_eq!(
            block_of(&blocks, &comment("chart  moves", None, None)),
            Some(1)
        );
        assert_eq!(
            block_of(&blocks, &comment("", None, Some("src/a.ts"))),
            Some(2)
        );
        assert_eq!(block_of(&blocks, &comment("gone", None, None)), None);
        assert_eq!(block_of(&blocks, &comment("", None, None)), None);
        let comments = vec![comment("state", None, None), comment("nowhere", None, None)];
        let (by, rest) = place(&blocks, &comments);
        assert_eq!(by[0].len(), 1);
        assert_eq!(rest.len(), 1);
    }

    #[test]
    fn passages_are_found_without_white_space() {
        let t = "one two\nthree two";
        assert_eq!(find(t, "two", ""), Some(4..7));
        assert_eq!(find(t, "two", "three"), Some(14..17));
        assert_eq!(find(t, "two three", ""), Some(4..13));
        assert_eq!(find(t, "four", ""), None);
    }

    #[test]
    fn words() {
        let l = LevelCounts {
            new: 2,
            shaky: 1,
            solid: 0,
        };
        assert_eq!(levels_text(&l), "1 shaky · 2 new");
        assert_eq!(
            levels_text(&LevelCounts {
                new: 0,
                shaky: 0,
                solid: 0
            }),
            "No objectives yet"
        );
        assert_eq!(
            guide_slug("https://x/docs/work/d/my%20doc/page"),
            "my doc"
        );
        assert_eq!(guide_slug(" slug "), "slug");
        assert_eq!(brief("a  b\nc", 140), "a b c");
        assert_eq!(brief("abcdef", 4), "abc…");
    }
}
