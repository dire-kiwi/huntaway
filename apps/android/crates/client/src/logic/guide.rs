//! The guide's pages, their headings and where their links go (apps/web/src/guide.ts).

pub struct Page {
    pub id: &'static str,
    pub title: &'static str,
    pub text: &'static str,
}

macro_rules! pages {
    ($($id:literal => $title:literal,)*) => {
        &[$(Page { id: $id, title: $title, text: include_str!(concat!("../../../../../../docs/guide/", $id, ".md")) }),*]
    };
}

pub const PAGES: &[Page] = pages! {
    "board" => "Using the board",
    "concepts" => "Concepts",
    "agents" => "Agents",
    "github" => "Pull requests and checks",
    "integrations" => "Asana and automations",
    "workflows" => "Workflows",
    "learning" => "Learning a project, or anything else",
    "assistant" => "The personal assistant",
    "server" => "Running a server",
    "hosts" => "Hosts",
    "spaces" => "Spaces",
    "browser" => "A task's browser",
    "images" => "Generated images",
    "desktop" => "The desktop app and releases",
    "mobile" => "Phones",
};

pub const REPO: &str = "https://github.com/dire-kiwi/huntaway/blob/main/";

pub fn page(id: &str) -> Option<&'static Page> {
    PAGES.iter().find(|p| p.id == id)
}

/// The id of a heading, as GitHub makes it.
pub fn slug(text: &str) -> String {
    let kept = |c: &char| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-');
    text.trim().to_lowercase().chars().filter(kept).map(|c| if c.is_whitespace() { '-' } else { c }).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line<'a> {
    Heading(usize, &'a str),
    Other,
}

/// The lines of a page, with those that begin a part told from the rest.
fn lines(text: &str) -> impl Iterator<Item = (usize, Line<'_>)> {
    let (mut fenced, mut at) = (false, 0);
    text.split_inclusive('\n').map(move |line| {
        let start = at;
        at += line.len();
        let said = line.trim();
        if said.starts_with("```") || said.starts_with("~~~") {
            fenced = !fenced;
        }
        let level = line.bytes().take_while(|b| *b == b'#').count();
        let of = (!fenced && (1..=6).contains(&level) && line[level..].starts_with(' ')).then(|| line[level..].trim().trim_end_matches('#').trim_end());
        (start, of.map_or(Line::Other, |of| Line::Heading(level, of)))
    })
}

/// A heading without its marks.
fn plain(heading: &str) -> String {
    let mut out = String::new();
    let mut rest = heading;
    while let Some(open) = rest.find('[') {
        let Some((label, after)) = rest[open + 1..].split_once("](").and_then(|(label, to)| Some((label, to.split_once(')')?.1))) else { break };
        out.push_str(&rest[..open]);
        out.push_str(label);
        rest = after;
    }
    out.push_str(rest);
    out.replace(['`', '*', '_'], "").trim().to_owned()
}

/// The parts of a page that its list names: what each is called, and its id.
pub fn headings(text: &str) -> Vec<(String, String)> {
    let named = |(_, line)| if let Line::Heading(2, said) = line { Some(plain(said)) } else { None };
    lines(text).filter_map(named).map(|said| (said.clone(), slug(&said))).collect()
}

/// A page in pieces, each but the first with a heading of its own: its id, and its text from that on.
pub fn pieces(text: &str) -> Vec<(String, &str)> {
    let mut starts: Vec<(usize, String)> =
        lines(text).filter_map(|(at, line)| if let Line::Heading(_, said) = line { Some((at, slug(&plain(said)))) } else { None }).collect();
    if starts.first().is_none_or(|(at, _)| *at > 0) {
        starts.insert(0, (0, String::new()));
    }
    let ends: Vec<usize> = starts.iter().skip(1).map(|(at, _)| *at).chain([text.len()]).collect();
    starts.into_iter().zip(ends).map(|((at, id), end)| (id, &text[at..end])).collect()
}

/// `text` with the pages that it names as files, like `hosts.md`, as links to them.
pub fn linked(text: &str) -> String {
    let named = |mut text: String, p: &Page| {
        let file = format!("`{}.md`", p.id);
        if text.contains(&file) {
            text = text.replace(&file, &format!("[{file}]({}.md)", p.id));
        }
        text
    };
    PAGES.iter().fold(text.to_owned(), named)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    Page { page: String, part: Option<String> },
    Web(String),
}

/// Where a link of `page` goes.
pub fn link(href: &str, page: &str) -> To {
    let scheme = href
        .split_once(':')
        .is_some_and(|(s, _)| s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')));
    if scheme {
        return To::Web(href.to_owned());
    }
    let (path, part) = href.split_once('#').map_or((href, None), |(path, part)| (path, Some(part).filter(|p| !p.is_empty())));
    let part = part.map(str::to_owned);
    if path.is_empty() {
        return To::Page { page: page.to_owned(), part };
    }
    let mut at: Vec<&str> = if path.starts_with('/') { Vec::new() } else { vec!["docs", "guide"] };
    for step in path.split('/') {
        match step {
            ".." => drop(at.pop()),
            "" | "." => {}
            _ => at.push(step),
        }
    }
    let file = at.join("/");
    match file.strip_prefix("docs/guide/").and_then(|f| f.strip_suffix(".md")).and_then(self::page) {
        Some(p) => To::Page { page: p.id.to_owned(), part },
        None => To::Web(format!("{REPO}{file}{}", part.map_or_else(String::new, |p| format!("#{p}")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_is_named_as_a_file_is_a_link() {
        assert_eq!(linked("see _Hosts_ in `hosts.md`, not `other.md`"), "see _Hosts_ in [`hosts.md`](hosts.md), not `other.md`");
    }

    #[test]
    fn headings_are_the_parts_of_a_page() {
        let text = "# Top\n\nIntro\n## A `code` and [a link](x.md)\nbody\n```sh\n## not one\n```\n### Deep, er\nmore\n## Last ##\n";
        assert_eq!(headings(text), [("A code and a link".to_owned(), "a-code-and-a-link".to_owned()), ("Last".into(), "last".into())]);
        let pieces = pieces(text);
        assert_eq!(pieces.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["top", "a-code-and-a-link", "deep-er", "last"]);
        assert_eq!(pieces.iter().map(|(_, t)| *t).collect::<String>(), text);
        assert!(pieces[1].1.contains("not one"));
    }

    #[test]
    fn links_go_to_pages_of_the_guide_or_to_github() {
        let to = |page: &str, part: Option<&str>| To::Page { page: page.into(), part: part.map(str::to_owned) };
        assert_eq!((link("agents.md#modes", "board"), link("#here", "board")), (to("agents", Some("modes")), to("board", Some("here"))));
        assert_eq!(link("../plan/README.md#x", "board"), To::Web(format!("{REPO}docs/plan/README.md#x")));
        assert_eq!((link("https://a.b/c", "board"), link("mailto:a@b", "board")), (To::Web("https://a.b/c".into()), To::Web("mailto:a@b".into())));
        assert_eq!(link("nothing.md", "board"), To::Web(format!("{REPO}docs/guide/nothing.md")));
    }

    /// Of the guide itself: no link of it leads to a part that isn't there.
    #[test]
    fn every_link_within_the_guide_leads_somewhere() {
        for p in PAGES {
            for at in p.text.match_indices("](").map(|(at, _)| at + 2) {
                let href = p.text[at..].split(')').next().unwrap();
                if let To::Page { page, part: Some(part) } = link(href, p.id) {
                    assert!(pieces(self::page(&page).unwrap().text).iter().any(|(id, _)| *id == part), "{}: {href}", p.id);
                }
            }
        }
    }
}
