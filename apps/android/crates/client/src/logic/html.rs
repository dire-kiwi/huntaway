//! A page of HTML as what can be read of it without a browser: its text as Markdown, with the parts that the board's plans
//! are made of (`ia-callout`, `ia-steps` and so on; apps/web/src/components/task/planTheme.css) as blocks of their own.
//! Its styles, scripts, drawings and frames are left out, and [`Page::partial`] says that some were there.

/// What a callout or a badge is about, which is its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Accent,
    Good,
    Warn,
    Bad,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Markdown(String),
    /// Mermaid.
    Diagram(String),
    Callout {
        tone: Tone,
        title: Option<String>,
        inside: Vec<Block>,
    },
    /// `chosen` for one of the ways a plan weighs up.
    Card {
        chosen: Option<bool>,
        inside: Vec<Block>,
    },
    /// Side by side where there is room.
    Columns(Vec<Vec<Block>>),
    Steps(Vec<Step>),
    Fold {
        title: String,
        open: bool,
        inside: Vec<Block>,
    },
    Question {
        asked: String,
        options: Vec<Choice>,
        /// More than one can be picked.
        many: bool,
        inside: Vec<Block>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub size: Option<String>,
    pub inside: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub text: String,
    pub picked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub blocks: Vec<Block>,
    /// It has more than text: what only a browser draws.
    pub partial: bool,
}

#[derive(Debug)]
struct Element {
    tag: String,
    attrs: Vec<(String, String)>,
    inside: Vec<Node>,
}

#[derive(Debug)]
enum Node {
    Text(String),
    Is(Element),
}

const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
/// What is inside these is text, tags and all.
const RAW: [&str; 5] = ["script", "style", "textarea", "title", "xmp"];
const HIDDEN: [&str; 14] =
    ["script", "style", "title", "head", "noscript", "template", "link", "meta", "base", "object", "embed", "select", "datalist", "textarea"];
const DRAWN: [&str; 8] = ["svg", "canvas", "iframe", "video", "audio", "object", "embed", "ia-html"];
const BLOCKS: [&str; 48] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "center",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
    "ia-callout",
    "ia-card",
    "ia-cards",
    "ia-columns",
    "ia-diagram",
    "ia-lede",
    "ia-question",
    "ia-step",
    "ia-steps",
    "ia-html",
];
/// Elements inside each other further than this are taken as beside each other.
const DEEP: usize = 120;

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn title(&self) -> Option<String> {
        self.attr("title").map(squeezed).filter(|t| !t.is_empty())
    }

    fn has_class(&self, class: &str) -> bool {
        self.attr("class").is_some_and(|c| c.split_ascii_whitespace().any(|c| c == class))
    }

    fn is_block(&self) -> bool {
        BLOCKS.contains(&self.tag.as_str())
    }
}

/// Whether `open` ends where `next` begins, as its end tag is often left out.
fn ends_at(open: &str, next: &str) -> bool {
    match open {
        "p" => BLOCKS.contains(&next) && !matches!(next, "body" | "html"),
        "li" => next == "li",
        "dt" | "dd" => matches!(next, "dt" | "dd"),
        "td" | "th" => matches!(next, "td" | "th" | "tr" | "tbody" | "tfoot"),
        "tr" => matches!(next, "tr" | "tbody" | "tfoot"),
        "thead" | "tbody" => matches!(next, "tbody" | "tfoot"),
        "option" => next == "option",
        "head" => next == "body",
        _ => false,
    }
}

/// An element that an end tag of something outside it doesn't close.
fn is_wall(tag: &str) -> bool {
    matches!(tag, "table" | "body" | "html" | "ia-html" | "svg")
}

struct Tree {
    open: Vec<Element>,
}

impl Tree {
    fn put(&mut self, node: Node) {
        if let Some(last) = self.open.last_mut() {
            last.inside.push(node);
        }
    }

    fn close(&mut self) {
        if self.open.len() > 1
            && let Some(done) = self.open.pop()
        {
            self.put(Node::Is(done));
        }
    }

    fn end(&mut self, tag: &str) {
        let near = self.open.iter().skip(1).rev().take_while(|e| e.tag == tag || !is_wall(&e.tag)).position(|e| e.tag == tag);
        for _ in 0..near.map_or(0, |n| n + 1) {
            self.close();
        }
    }

    fn begin(&mut self, element: Element, alone: bool) {
        while let Some(last) = self.open.iter().skip(1).last()
            && ends_at(&last.tag, &element.tag)
        {
            self.close();
        }
        if alone {
            self.put(Node::Is(element));
            return;
        }
        if self.open.len() > DEEP {
            self.close();
        }
        self.open.push(element);
    }
}

fn parse(html: &str) -> Vec<Node> {
    let mut tree = Tree { open: vec![Element { tag: String::new(), attrs: Vec::new(), inside: Vec::new() }] };
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let (text, tag) = rest.split_at(at);
        if !text.is_empty() {
            tree.put(Node::Text(unescaped(text)));
        }
        if let Some(said) = tag.strip_prefix("<!--") {
            rest = said.find("-->").map_or("", |end| &said[end + 3..]);
        } else if tag.starts_with("<!") || tag.starts_with("<?") {
            rest = tag.find('>').map_or("", |end| &tag[end + 1..]);
        } else if let Some(name) = tag.strip_prefix("</") {
            let end = name.find('>').unwrap_or(name.len());
            let name_end = name[..end].find(|c: char| c.is_whitespace() || c == '/').unwrap_or(end);
            tree.end(&name[..name_end].to_ascii_lowercase());
            rest = name.get(end + 1..).unwrap_or_default();
        } else if tag[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let (element, closed, after) = begin_tag(&tag[1..]);
            rest = after;
            let name = element.tag.clone();
            if RAW.contains(&name.as_str()) && !closed {
                let end = end_of_raw(rest, &name);
                let inside = Node::Text(if name == "textarea" || name == "title" { unescaped(&rest[..end]) } else { rest[..end].to_owned() });
                tree.begin(Element { inside: vec![inside], ..element }, true);
                rest = rest[end..].find('>').map_or("", |close| &rest[end + close + 1..]);
            } else {
                let alone = closed && !element.is_block() || VOID.contains(&name.as_str());
                tree.begin(element, alone);
            }
        } else {
            tree.put(Node::Text("<".into()));
            rest = &tag[1..];
        }
    }
    if !rest.is_empty() {
        tree.put(Node::Text(unescaped(rest)));
    }
    while tree.open.len() > 1 {
        tree.close();
    }
    tree.open.pop().map(|root| root.inside).unwrap_or_default()
}

fn end_of_raw(rest: &str, name: &str) -> usize {
    let is_end = |at: usize| rest[at + 2..].get(..name.len()).is_some_and(|n| n.eq_ignore_ascii_case(name));
    rest.match_indices("</").map(|(at, _)| at).find(|at| is_end(*at)).unwrap_or(rest.len())
}

/// A tag from its name on: the element, whether it closes itself, and what is after it.
fn begin_tag(tag: &str) -> (Element, bool, &str) {
    let end = tag.find(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).unwrap_or(tag.len());
    let mut element = Element { tag: tag[..end].to_ascii_lowercase(), attrs: Vec::new(), inside: Vec::new() };
    let mut rest = &tag[end..];
    let mut closed = false;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('>') {
            return (element, closed, after);
        }
        if let Some(after) = rest.strip_prefix('/') {
            (closed, rest) = (true, after);
            continue;
        }
        if rest.is_empty() {
            return (element, closed, rest);
        }
        closed = false;
        let end = rest.char_indices().skip(1).find(|(_, c)| c.is_whitespace() || matches!(c, '/' | '>' | '=')).map_or(rest.len(), |(i, _)| i);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            (value, rest) = match after.chars().next().filter(|c| matches!(c, '"' | '\'')) {
                Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
                None => after.split_at(after.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(after.len())),
            };
        }
        element.attrs.push((name, unescaped(value)));
    }
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        match end.and_then(|end| Some((entity(&rest[1..end])?, end))) {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let n = n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok());
        return n.and_then(char::from_u32).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "bull" => '•',
        "middot" => '·',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "harr" => '↔',
        "check" => '✓',
        "times" => '×',
        "minus" => '−',
        "plusmn" => '±',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "asymp" => '≈',
        "deg" => '°',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "euro" => '€',
        "pound" => '£',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        _ => return None,
    })
}

/// Each run of white space as one space, with none at the ends.
fn squeezed(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(nodes: &[Node]) -> String {
    let one = |node: &Node| match node {
        Node::Text(text) => text.clone(),
        Node::Is(e) if e.tag == "br" => "\n".into(),
        Node::Is(e) => text_of(&e.inside),
    };
    nodes.iter().map(one).collect()
}

/// The spans of a line as Markdown, what is written never taken for its marks.
#[derive(Default)]
struct Line {
    out: String,
    partial: bool,
}

impl Line {
    fn text(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                if !self.out.is_empty() && !self.out.ends_with([' ', '\n']) {
                    self.out.push(' ');
                }
                continue;
            }
            if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '|' | '#' | '$' | '&') {
                self.out.push('\\');
            }
            let first = self.out.is_empty() || self.out.ends_with('\n');
            if first && matches!(c, '-' | '+' | '=') || matches!(c, '.' | ')') && is_number(self.out.rsplit('\n').next().unwrap_or_default()) {
                self.out.push('\\');
            }
            self.out.push(c);
        }
    }

    /// What `inside` says between two `mark`s, the spaces at its ends outside them.
    fn marked(&mut self, mark: &str, inside: &[Node]) {
        let mut within = Self::default();
        within.nodes(inside);
        self.partial |= within.partial;
        let said = within.out.trim();
        if said.is_empty() {
            return;
        }
        if within.starts_apart(inside) {
            self.text(" ");
        }
        let said = format!("{mark}{said}{mark}");
        self.out.push_str(&said);
        if within.out.ends_with(' ') {
            self.out.push(' ');
        }
    }

    fn starts_apart(&self, inside: &[Node]) -> bool {
        text_of(inside).starts_with(|c: char| c.is_ascii_whitespace())
    }

    fn code(&mut self, inside: &[Node]) {
        let said = squeezed(&text_of(inside));
        if !said.is_empty() {
            let fence = "`".repeat(longest_run(&said, '`') + 1);
            let pad = if said.starts_with('`') || said.ends_with('`') { " " } else { "" };
            self.out.push_str(&format!("{fence}{pad}{said}{pad}{fence}"));
        }
    }

    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Text(text) => self.text(text),
                Node::Is(e) => self.element(e),
            }
        }
    }

    fn element(&mut self, e: &Element) {
        self.partial |= DRAWN.contains(&e.tag.as_str());
        match e.tag.as_str() {
            "br" => {
                self.out.truncate(self.out.trim_end_matches(' ').len());
                self.out.push('\n');
            }
            "strong" | "b" => self.marked("**", &e.inside),
            "em" | "i" | "cite" | "var" | "dfn" => self.marked("*", &e.inside),
            "del" | "s" | "strike" => self.marked("~~", &e.inside),
            "code" | "kbd" | "samp" | "ia-badge" => self.code(&e.inside),
            "span" if e.has_class("pill") => self.code(&e.inside),
            "a" => match e.attr("href").map(str::trim).filter(|url| is_link(url)) {
                Some(url) => {
                    let mut within = Self::default();
                    within.nodes(&e.inside);
                    let said = within.out.trim();
                    let said = if said.is_empty() { url } else { said };
                    let to = url.replace('<', "%3C").replace('>', "%3E").replace(char::is_whitespace, "%20");
                    self.out.push_str(&format!("[{said}](<{to}>)"));
                }
                None => self.nodes(&e.inside),
            },
            "img" => {
                self.partial = true;
                self.text(e.attr("alt").unwrap_or_default());
            }
            "input" => match e.attr("type").unwrap_or_default().to_ascii_lowercase().as_str() {
                "checkbox" | "radio" => self.out.push_str(if e.attr("checked").is_some() { "☑ " } else { "☐ " }),
                _ => {}
            },
            tag if HIDDEN.contains(&tag) || DRAWN.contains(&tag) => {}
            _ if e.is_block() => {
                self.text(" ");
                self.nodes(&e.inside);
                self.text(" ");
            }
            _ => self.nodes(&e.inside),
        }
    }

    fn done(self, page: &mut Page) -> String {
        page.partial |= self.partial;
        self.out.trim().to_owned()
    }
}

fn is_number(line: &str) -> bool {
    (1..=9).contains(&line.len()) && line.bytes().all(|b| b.is_ascii_digit())
}

fn longest_run(text: &str, of: char) -> usize {
    text.split(|c| c != of).map(str::len).max().unwrap_or(0)
}

fn is_link(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
}

/// The blocks that are made, the texts beside each other as one.
struct Writer<'a> {
    page: &'a mut Page,
    out: Vec<Block>,
}

impl Writer<'_> {
    fn text(&mut self, said: &str) {
        match self.out.last_mut() {
            _ if said.is_empty() => {}
            Some(Block::Markdown(last)) => {
                last.push_str("\n\n");
                last.push_str(said);
            }
            _ => self.out.push(Block::Markdown(said.to_owned())),
        }
    }

    fn line(&mut self, nodes: &[&Node]) -> String {
        let mut line = Line::default();
        for node in nodes {
            match node {
                Node::Text(text) => line.text(text),
                Node::Is(e) => line.element(e),
            }
        }
        line.done(self.page)
    }

    fn nodes(&mut self, nodes: &[Node]) {
        let mut beside: Vec<&Node> = Vec::new();
        for node in nodes {
            match node {
                Node::Is(e) if e.is_block() || holds_block(e) => {
                    let said = self.line(&beside);
                    self.text(&said);
                    beside.clear();
                    self.element(e);
                }
                _ => beside.push(node),
            }
        }
        let said = self.line(&beside);
        self.text(&said);
    }

    fn within(&mut self, nodes: &[Node]) -> Vec<Block> {
        blocks(nodes, self.page)
    }

    fn element(&mut self, e: &Element) {
        let level = |tag: &str| tag.strip_prefix('h').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=6).contains(n));
        self.page.partial |= DRAWN.contains(&e.tag.as_str());
        match e.tag.as_str() {
            tag if level(tag).is_some() => {
                let said = self.line(&e.inside.iter().collect::<Vec<_>>()).replace('\n', " ");
                if !said.is_empty() {
                    self.text(&format!("{} {said}", "#".repeat(level(tag).unwrap_or(1))));
                }
            }
            "hr" => self.text("---"),
            "pre" | "ia-diagram" => self.code(e),
            "blockquote" => {
                let quoted = flat(self.within(&e.inside));
                self.text(&indented(&quoted, "> ", "> "));
            }
            "ul" | "ol" => {
                let said = self.list(e);
                self.text(&said);
            }
            "table" => self.table(e),
            "dt" | "legend" | "summary" => {
                let mut line = Line::default();
                line.marked("**", &e.inside);
                let said = line.done(self.page);
                self.text(&said);
            }
            "details" => {
                let is_title = |n: &&Node| matches!(n, Node::Is(e) if e.tag == "summary");
                let title = e.inside.iter().find(is_title).map_or_else(|| "Details".into(), |n| squeezed(&text_of(std::slice::from_ref(n))));
                let mut inside = Vec::new();
                for part in e.inside.split(|n| is_title(&n)) {
                    inside.extend(self.within(part));
                }
                self.out.push(Block::Fold { title, open: e.attr("open").is_some(), inside });
            }
            "ia-callout" => self.callout(e),
            "div" | "section" | "aside" if e.has_class("callout") => self.callout(e),
            "ia-card" => {
                let chosen = match e.attr("kind") {
                    Some("chosen") => Some(true),
                    Some("rejected") => Some(false),
                    _ => None,
                };
                self.card(e, chosen);
            }
            "div" | "section" | "article" if e.has_class("card") => self.card(e, None),
            "ia-cards" | "ia-columns" => self.columns(e),
            "div" | "section" if e.has_class("grid2") || e.has_class("grid3") => self.columns(e),
            "ia-steps" => {
                let mut steps = Vec::new();
                for step in elements(&e.inside) {
                    steps.push(Step { size: step.attr("size").map(squeezed), inside: self.within(&step.inside) });
                }
                self.out.push(Block::Steps(steps));
            }
            "ia-question" => self.question(e),
            tag if HIDDEN.contains(&tag) || DRAWN.contains(&tag) => {}
            _ => self.nodes(&e.inside),
        }
    }

    fn code(&mut self, e: &Element) {
        let source = text_of(&e.inside);
        let source = source.strip_prefix('\n').unwrap_or(&source).trim_end();
        let inner = elements(&e.inside).find(|e| e.tag == "code");
        let drawn = e.tag == "ia-diagram" || e.has_class("mermaid") || inner.is_some_and(|c| c.has_class("language-mermaid"));
        if source.trim().is_empty() {
            return;
        }
        if drawn {
            self.out.push(Block::Diagram(source.trim().to_owned()));
            return;
        }
        let class = inner.or(Some(e)).and_then(|e| e.attr("class")).unwrap_or_default();
        let language = class.split_ascii_whitespace().find_map(|c| c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-"))).unwrap_or_default();
        let language: String = language.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '#')).collect();
        let fence = "`".repeat(longest_run(source, '`').max(2) + 1);
        self.text(&format!("{fence}{language}\n{source}\n{fence}"));
    }

    fn list(&mut self, list: &Element) -> String {
        let start = list.attr("start").and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
        let mut out = Vec::new();
        for item in elements(&list.inside).filter(|e| !HIDDEN.contains(&e.tag.as_str())) {
            let mark = if list.tag == "ol" { format!("{}. ", start.saturating_add(out.len() as u32)) } else { "- ".into() };
            let lead = match list.attr("class").unwrap_or_default() {
                c if c.contains("checklist") => {
                    if item.has_class("done") {
                        "✓ "
                    } else {
                        "○ "
                    }
                }
                c if c.contains("pros") => "\\+ ",
                c if c.contains("cons") => "− ",
                _ => "",
            };
            let inside = if item.tag == "li" { self.within(&item.inside) } else { self.within_one(item) };
            let said = format!("{lead}{}", flat(inside));
            out.push(indented(if said.trim().is_empty() { "\u{a0}" } else { &said }, &mark, &" ".repeat(mark.len())));
        }
        out.join("\n")
    }

    /// A list right in a list, without an item of its own.
    fn within_one(&mut self, e: &Element) -> Vec<Block> {
        let mut writer = Writer { page: self.page, out: Vec::new() };
        writer.element(e);
        writer.out
    }

    fn table(&mut self, table: &Element) {
        let mut rows = Vec::new();
        rows_of(&table.inside, &mut rows);
        let caption = elements(&table.inside).find(|e| e.tag == "caption").map(|c| c.inside.iter().collect::<Vec<_>>());
        if let Some(caption) = caption {
            let said = self.line(&caption);
            self.text(&said);
        }
        let mut lines: Vec<Vec<String>> = Vec::new();
        for row in &rows {
            let cells = elements(&row.inside).filter(|c| matches!(c.tag.as_str(), "td" | "th"));
            lines.push(cells.map(|c| self.line(&c.inside.iter().collect::<Vec<_>>()).replace('\n', " ")).collect());
        }
        let wide = lines.iter().map(Vec::len).max().unwrap_or(0);
        if wide == 0 {
            return;
        }
        let headed = rows.first().is_some_and(|r| elements(&r.inside).any(|c| c.tag == "th"));
        if !headed {
            lines.insert(0, Vec::new());
        }
        let line = |cells: &Vec<String>| {
            let all: Vec<&str> = (0..wide).map(|i| cells.get(i).map_or("", String::as_str)).collect();
            format!("| {} |", all.join(" | "))
        };
        let mut out: Vec<String> = lines.iter().map(line).collect();
        out.insert(1, format!("|{}", " --- |".repeat(wide)));
        self.text(&out.join("\n"));
    }

    fn callout(&mut self, e: &Element) {
        let is = |kind: &[&str]| e.attr("kind").map_or_else(|| kind.iter().any(|k| e.has_class(k)), |k| kind.contains(&k));
        let tones =
            [(Tone::Good, ["tip", "decision", "ok"].as_slice()), (Tone::Warn, &["warn", "question"]), (Tone::Bad, &["risk", "bad"]), (Tone::Info, &["info"])];
        let tone = tones.into_iter().find(|(_, kinds)| is(kinds)).map_or(Tone::Accent, |(tone, _)| tone);
        let inside = self.within(&e.inside);
        self.out.push(Block::Callout { tone, title: e.title(), inside });
    }

    fn card(&mut self, e: &Element, chosen: Option<bool>) {
        let inside = self.within(&e.inside);
        self.out.push(Block::Card { chosen, inside });
    }

    fn columns(&mut self, e: &Element) {
        let mut all = Vec::new();
        for one in elements(&e.inside) {
            all.push(self.within_one(one));
        }
        self.out.push(Block::Columns(all));
    }

    fn question(&mut self, e: &Element) {
        let options = |e: &Element| -> Vec<Choice> {
            let picked = |o: &Element| ["selected", "checked", "recommended"].iter().any(|a| o.attr(a).is_some());
            elements(&e.inside).filter(|o| o.tag == "option").map(|o| Choice { text: squeezed(&text_of(&o.inside)), picked: picked(o) }).collect()
        };
        let asked = e.title().or_else(|| e.attr("label").map(squeezed)).unwrap_or_default();
        let many = e.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox"));
        let mut inside = Vec::new();
        for part in e.inside.split(|n| matches!(n, Node::Is(e) if e.tag == "option")) {
            inside.extend(self.within(part));
        }
        self.out.push(Block::Question { asked, options: options(e), many, inside });
    }
}

fn holds_block(e: &Element) -> bool {
    !HIDDEN.contains(&e.tag.as_str()) && !DRAWN.contains(&e.tag.as_str()) && elements(&e.inside).any(|e| e.is_block() || holds_block(e))
}

fn elements(nodes: &[Node]) -> impl Iterator<Item = &Element> {
    nodes.iter().filter_map(|n| if let Node::Is(e) = n { Some(e) } else { None })
}

fn rows_of<'a>(nodes: &'a [Node], rows: &mut Vec<&'a Element>) {
    for e in elements(nodes) {
        match e.tag.as_str() {
            "tr" => rows.push(e),
            "thead" | "tbody" | "tfoot" => rows_of(&e.inside, rows),
            _ => {}
        }
    }
}

/// Blocks where there is only room for text, as in an item of a list.
fn flat(blocks: Vec<Block>) -> String {
    let one = |block: Block| match block {
        Block::Markdown(said) => said,
        Block::Diagram(source) => format!("```mermaid\n{source}\n```"),
        Block::Callout { title, inside, .. } => {
            let title = title.map(|t| format!("**{}**\n\n", plain(&t))).unwrap_or_default();
            indented(&format!("{title}{}", flat(inside)), "> ", "> ")
        }
        Block::Card { inside, .. } => flat(inside),
        Block::Columns(all) => all.into_iter().map(flat).collect::<Vec<_>>().join("\n\n"),
        Block::Steps(steps) => {
            let step = |(i, s): (usize, Step)| indented(&flat(s.inside), &format!("{}. ", i + 1), "   ");
            steps.into_iter().enumerate().map(step).collect::<Vec<_>>().join("\n")
        }
        Block::Fold { title, inside, .. } => format!("**{}**\n\n{}", plain(&title), flat(inside)),
        Block::Question { asked, options, inside, .. } => {
            let options: Vec<String> = options.iter().map(|o| format!("- {}", plain(&o.text))).collect();
            format!("**{}**\n\n{}\n\n{}", plain(&asked), flat(inside), options.join("\n"))
        }
    };
    blocks.into_iter().map(one).collect::<Vec<_>>().join("\n\n")
}

/// `text` as Markdown that says just that.
fn plain(text: &str) -> String {
    let mut line = Line::default();
    line.text(text);
    line.out
}

/// `text` with `first` before its first line and `rest` before the others.
fn indented(text: &str, first: &str, rest: &str) -> String {
    let line = |(i, line): (usize, &str)| format!("{}{line}", if i == 0 { first } else { rest }).trim_end().to_owned();
    text.lines().enumerate().map(line).collect::<Vec<_>>().join("\n")
}

fn blocks(nodes: &[Node], page: &mut Page) -> Vec<Block> {
    let mut writer = Writer { page, out: Vec::new() };
    writer.nodes(nodes);
    writer.out
}

/// What can be read of `html`.
pub fn read(html: &str) -> Page {
    let nodes = parse(html);
    let mut page = Page::default();
    page.blocks = blocks(&nodes, &mut page);
    page
}

/// `html` with each of its `<ia-diagram>`s that `drawn` gives a picture of as that picture.
pub fn with_diagrams(html: &str, drawn: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<ia-diagram") {
        let Some(end) = rest[at..].find("</ia-diagram>") else { break };
        let whole = &rest[at..at + end];
        out.push_str(&rest[..at]);
        let picture = elements(&parse(whole)).next().and_then(|e| drawn(text_of(&e.inside).trim()));
        out.push_str(&picture.map_or_else(|| whole.to_owned(), |picture| format!("<ia-diagram>{picture}")));
        rest = &rest[at + end..];
    }
    out + rest
}

/// Whether `html` is a page with a look of its own, rather than one that is shown in the board's (`isWholePage`).
pub fn is_whole(html: &str) -> bool {
    let mut rest = html.trim_start();
    while let Some(said) = rest.strip_prefix("<!--") {
        let Some((_, after)) = said.split_once("-->") else { return false };
        rest = after.trim_start();
    }
    let begins =
        |with: &str| rest.get(..with.len()).is_some_and(|r| r.eq_ignore_ascii_case(with)) && !rest[with.len()..].starts_with(|c: char| c.is_alphanumeric());
    begins("<!doctype") || begins("<html")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        let page = read(html);
        assert!(page.blocks.len() < 2, "{:?}", page.blocks);
        flat(page.blocks)
    }

    #[test]
    fn text_is_read_as_markdown_that_says_the_same() {
        assert_eq!(
            text("<h1>A  plan</h1>\n<p>It is <b>bold </b>and <i>not</i> <code>a*b</code>.<br>Next</p>"),
            "# A plan\n\nIt is **bold** and *not* `a*b`.\nNext"
        );
        assert_eq!(text("<p>2 * 3 &lt; 7 &amp; [x] #1 _a_ &#x2014; &rarr;"), "2 \\* 3 \\< 7 \\& \\[x\\] \\#1 \\_a\\_ — →");
        assert_eq!(text("1. one"), "1\\. one");
        assert_eq!(text("<p>- not a list"), "\\- not a list");
        assert_eq!(text("<a href='https://a.b/c d'>here</a> <a href=\"javascript:x()\">there</a>"), "[here](<https://a.b/c%20d>) there");
        assert_eq!(text("<p>one<p>two<div>three<span> four</span></div>"), "one\n\ntwo\n\nthree four");
        assert_eq!(text("a < b and <3"), "a \\< b and \\<3");
    }

    #[test]
    fn lists_tables_quotes_and_code_keep_their_shape() {
        assert_eq!(text("<ul><li>one<li><p>two</p><ol start=3><li>deep</ol></ul>"), "- one\n- two\n\n  3. deep");
        assert_eq!(text("<ul class=pros><li>a</ul>"), "- \\+ a");
        assert_eq!(text("<ul class=checklist><li class=done>a<li>b</ul>"), "- ✓ a\n- ○ b");
        assert_eq!(text("<table><tr><th>A<th>B<tr><td>1|2<td>x<br>y<tr><td>3</table>"), "| A | B |\n| --- | --- |\n| 1\\|2 | x y |\n| 3 |  |");
        assert_eq!(text("<blockquote><p>a</p><p>b</p></blockquote>"), "> a\n>\n> b");
        assert_eq!(text("<pre><code class='language-rust'>fn a() {\n  1 &lt; 2\n}\n</code></pre>"), "```rust\nfn a() {\n  1 < 2\n}\n```");
        assert_eq!(text("<pre>```</pre>"), "````\n```\n````");
    }

    #[test]
    fn a_plans_own_parts_are_blocks() {
        let page = read(
            "<ia-lede>Short.</ia-lede><ia-callout kind=risk title='Mind this'><p>It may break.</p></ia-callout>
             <ia-steps><ia-step size=S><h3>First</h3></ia-step><ia-step>Then</ia-step></ia-steps>
             <ia-cards><ia-card kind=chosen>One</ia-card><ia-card kind=rejected>Two</ia-card></ia-cards>
             <ia-diagram><pre>flowchart LR\n A --> B</pre></ia-diagram>
             <details open><summary>More</summary>text</details>
             <ia-question title='Which?'><option checked>This<option>That</ia-question>",
        );
        let said = |text: &str| vec![Block::Markdown(text.into())];
        let card = |chosen: bool, text: &str| vec![Block::Card { chosen: Some(chosen), inside: said(text) }];
        let choice = |text: &str, picked: bool| Choice { text: text.into(), picked };
        let expected = [
            Block::Markdown("Short.".into()),
            Block::Callout { tone: Tone::Bad, title: Some("Mind this".into()), inside: said("It may break.") },
            Block::Steps(vec![Step { size: Some("S".into()), inside: said("### First") }, Step { size: None, inside: said("Then") }]),
            Block::Columns(vec![card(true, "One"), card(false, "Two")]),
            Block::Diagram("flowchart LR\n A --> B".into()),
            Block::Fold { title: "More".into(), open: true, inside: said("text") },
            Block::Question { asked: "Which?".into(), options: vec![choice("This", true), choice("That", false)], many: false, inside: vec![] },
        ];
        assert_eq!(page.blocks, expected);
        assert!(!page.partial);
    }

    #[test]
    fn what_a_browser_draws_is_left_out_and_said() {
        let page = read(
            "<!doctype html><html><head><title>T</title><style>p{}</style></head><body><p>Hi<script>if(1<2)x('</p>')</script><svg><text>no</text></svg></body></html>",
        );
        assert_eq!((page.blocks, page.partial), (vec![Block::Markdown("Hi".into())], true));
        assert!(!read("<p>Only words</p>").partial);
        assert!(is_whole(" <!-- a --> <!DOCTYPE html>") && is_whole("<html lang=en>") && !is_whole("<h1>A") && !is_whole("<!-- never ends"));
    }

    #[test]
    fn a_diagram_is_put_where_its_source_was() {
        let html = "<p>a</p><ia-diagram title=T><pre>A --&gt; B</pre></ia-diagram><ia-diagram><pre>odd</pre></ia-diagram>z";
        let drawn = with_diagrams(html, |source| (source == "A --> B").then(|| "<svg/>".into()));
        assert_eq!(drawn, "<p>a</p><ia-diagram><svg/></ia-diagram><ia-diagram><pre>odd</pre></ia-diagram>z");
        assert_eq!(with_diagrams("<ia-diagram><pre>", |_| None), "<ia-diagram><pre>");
    }

    #[test]
    fn whatever_is_written_is_read() {
        let deep = "<div>".repeat(5000) + "x";
        assert_eq!(text(&deep), "x");
        for odd in [
            "<",
            "</",
            "<a",
            "<a b='",
            "<!--",
            "&",
            "&#99999999;",
            "</p></p>",
            "<table><li>a</table>",
            "<p/>",
            "<é>",
            "&é;aaaaaaaaaa",
            "<script>",
            "<pre></pre>",
            "<ul></ul>",
            "<b> </b>",
        ] {
            read(odd);
        }
    }
}
