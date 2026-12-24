//! What is said to a language server and heard of it, without the socket it goes over
//! (`Session` in apps/web/src/components/learning/guide/MonacoEditor.tsx, and Monaco's own client behind it).

use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use serde::Deserialize;
use serde_json::{Value, json};

use super::editors::{FileRef, language_of};
use super::percent_decoded;

/// Keeps the socket open while nothing else is said.
pub const PING: &str = "ping";

/// `learning.languageServer`: the server that reads a subject's files, and the way to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Ticket {
    pub ticket: String,
    pub name: String,
    pub languages: Vec<String>,
    pub repo_uri: String,
    pub work_uri: String,
}

/// An address as it is compared: servers escape them each in their own way.
fn plain(uri: &str) -> String {
    percent_decoded(uri).unwrap_or_else(|| uri.to_owned())
}

impl Ticket {
    /// The file of the subject at an address.
    pub fn file(&self, uri: &str) -> Option<FileRef> {
        let uri = plain(uri);
        // The subject's folder can be inside the repository.
        [("work", &self.work_uri), ("repo", &self.repo_uri)].into_iter().find_map(|(root, at)| {
            let path = uri.strip_prefix(&plain(at))?.strip_prefix('/')?;
            Some(FileRef { root: root.to_owned(), path: path.to_owned() })
        })
    }

    fn reads(&self, uri: &str) -> Option<&'static str> {
        self.file(uri)?;
        language_of(&plain(uri)).filter(|language| self.languages.iter().any(|l| l == language))
    }
}

/// A place in a text as a server counts it: lines from 0, and UTF-16 units in the line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(default)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

impl Position {
    pub fn of(text: &str, byte: usize) -> Self {
        let before = &text[..text.floor_char_boundary(byte)];
        let start = before.rfind('\n').map_or(0, |at| at + 1);
        Self { line: before.matches('\n').count(), character: before[start..].encode_utf16().count() }
    }

    /// The byte it is at in `text`: the end of the line for one that is behind it.
    pub fn byte(self, text: &str) -> usize {
        let Some(start) = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).nth(self.line) else { return text.len() };
        let line = text[start..].split('\n').next().unwrap_or_default().trim_end_matches('\r');
        let mut units = 0;
        for (at, c) in line.char_indices() {
            if units >= self.character {
                return start + at;
            }
            units += c.len_utf16();
        }
        start + line.len()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

impl Span {
    pub fn bytes(self, text: &str) -> Range<usize> {
        let from = self.start.byte(text);
        from..self.end.byte(text).max(from)
    }
}

/// Something that is wrong with a file, or is to be known of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Problem {
    pub range: Span,
    /// 1 is an error, 2 a warning, 3 and 4 less than those.
    pub severity: Option<u8>,
    pub message: String,
}

impl Problem {
    pub fn is_error(&self) -> bool {
        self.severity.unwrap_or(1) == 1
    }

    pub fn is_warning(&self) -> bool {
        self.severity == Some(2)
    }
}

/// Where something is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: FileRef,
    pub at: Position,
}

/// Something that could be written where the caret is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub label: String,
    pub detail: Option<String>,
    pub insert: String,
    /// What it takes the place of; without it, the word before the caret.
    pub over: Option<Span>,
    /// What is typed has to match this.
    filter: String,
    sort: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The files that are open were said to it: it answers from now on.
    Ready,
    /// What there is to know of the name that was asked about, in Markdown; nothing when there isn't anything.
    Hover(u64, Option<String>),
    /// Where that name is defined, in the subject's own files.
    Defined(u64, Vec<Place>),
    Offers(u64, Vec<Offer>),
    /// All that is wrong now with the file at an address.
    Problems(String, Vec<Problem>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Start,
    Hover,
    Definition,
    Completion,
}

struct Open {
    text: String,
    version: u64,
}

/// One connection with a server. What it has to say is taken with [`Talk::says`].
pub struct Talk {
    ticket: Ticket,
    next: u64,
    asked: HashMap<u64, Asked>,
    is_ready: bool,
    /// The files that are open, by address.
    open: HashMap<String, Open>,
    out: VecDeque<String>,
}

impl Talk {
    pub fn new(ticket: Ticket) -> Self {
        let mut made = Self { ticket, next: 0, asked: HashMap::new(), is_ready: false, open: HashMap::new(), out: VecDeque::new() };
        // Its host adds the folders it is to work in.
        let can = json!({
            "general": { "positionEncodings": ["utf-16"] },
            "textDocument": {
                "synchronization": { "didSave": false },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "definition": { "linkSupport": true },
                "completion": { "contextSupport": true, "completionItem": { "snippetSupport": false, "insertReplaceSupport": false } },
                "publishDiagnostics": {},
            },
            "workspace": { "configuration": true, "workspaceFolders": true },
        });
        made.ask(Asked::Start, "initialize", &json!({ "processId": null, "clientInfo": { "name": "Huntaway" }, "rootUri": null, "capabilities": can }));
        made
    }

    pub fn ticket(&self) -> &Ticket {
        &self.ticket
    }

    /// The next message for the server.
    pub fn says(&mut self) -> Option<String> {
        self.out.pop_front()
    }

    fn ask(&mut self, what: Asked, method: &str, params: &Value) -> u64 {
        self.next += 1;
        self.asked.insert(self.next, what);
        self.out.push_back(json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }).to_string());
        self.next
    }

    fn tell(&mut self, method: &str, params: &Value) {
        self.out.push_back(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
    }

    fn say_open(&mut self, uri: &str) {
        let (Some(language), Some(open)) = (self.ticket.reads(uri), self.open.get(uri)) else { return };
        let of = json!({ "textDocument": { "uri": uri, "languageId": language, "version": open.version, "text": open.text } });
        self.tell("textDocument/didOpen", &of);
    }

    /// Has the server know `text` as what is in the file at `uri`, if that is one it reads.
    pub fn show(&mut self, uri: &str, text: &str) {
        if self.ticket.reads(uri).is_none() {
            return;
        }
        match self.open.get_mut(uri) {
            Some(had) if had.text == text => {}
            Some(had) => {
                text.clone_into(&mut had.text);
                had.version += 1;
                let version = had.version;
                if self.is_ready {
                    // The whole of it, which every server takes, whatever parts it could.
                    let of = json!({ "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": text }] });
                    self.tell("textDocument/didChange", &of);
                }
            }
            None => {
                self.open.insert(uri.to_owned(), Open { text: text.to_owned(), version: 1 });
                if self.is_ready {
                    self.say_open(uri);
                }
            }
        }
    }

    pub fn close(&mut self, uri: &str) {
        if self.open.remove(uri).is_some() && self.is_ready {
            self.tell("textDocument/didClose", &json!({ "textDocument": { "uri": uri } }));
        }
    }

    /// The files that are open.
    pub fn shown(&self) -> Vec<String> {
        self.open.keys().cloned().collect()
    }

    fn about(&mut self, what: Asked, method: &str, uri: &str, byte: usize, more: Value) -> Option<u64> {
        let at = Position::of(&self.open.get(uri).filter(|_| self.is_ready)?.text, byte);
        let mut params = json!({ "textDocument": { "uri": uri }, "position": { "line": at.line, "character": at.character } });
        if !more.is_null() {
            params["context"] = more;
        }
        Some(self.ask(what, method, &params))
    }

    /// Asks what the name at `byte` is. The answer comes with the number this gives.
    pub fn hover(&mut self, uri: &str, byte: usize) -> Option<u64> {
        self.about(Asked::Hover, "textDocument/hover", uri, byte, Value::Null)
    }

    pub fn definition(&mut self, uri: &str, byte: usize) -> Option<u64> {
        self.about(Asked::Definition, "textDocument/definition", uri, byte, Value::Null)
    }

    pub fn completion(&mut self, uri: &str, byte: usize) -> Option<u64> {
        self.about(Asked::Completion, "textDocument/completion", uri, byte, json!({ "triggerKind": 1 }))
    }

    /// Takes a message of the server's.
    pub fn hear(&mut self, said: &str) -> Option<Event> {
        let said: Value = serde_json::from_str(said).ok()?;
        let (id, params) = (&said["id"], &said["params"]);
        if let Some(method) = said["method"].as_str() {
            if !id.is_null() {
                // It is asked for how it is set up, which it isn't here, and for leave, which needs no more than an answer.
                let none =
                    params["items"].as_array().filter(|_| method == "workspace/configuration").map_or(Value::Null, |all| json!(vec![Value::Null; all.len()]));
                self.out.push_back(json!({ "jsonrpc": "2.0", "id": id, "result": none }).to_string());
                return None;
            }
            if method != "textDocument/publishDiagnostics" {
                return None;
            }
            let uri = plain(params["uri"].as_str()?);
            let of = self.open.keys().find(|open| plain(open) == uri)?.clone();
            let problems = params["diagnostics"].as_array()?.iter().filter_map(|p| Problem::deserialize(p).ok()).collect();
            return Some(Event::Problems(of, problems));
        }
        let id = id.as_u64()?;
        let result = &said["result"];
        match self.asked.remove(&id)? {
            Asked::Start => {
                if result.is_null() {
                    return None;
                }
                self.is_ready = true;
                self.tell("initialized", &json!({}));
                let mut open = self.shown();
                open.sort();
                for uri in open {
                    self.say_open(&uri);
                }
                Some(Event::Ready)
            }
            Asked::Hover => Some(Event::Hover(id, hover_said(&result["contents"]))),
            Asked::Definition => Some(Event::Defined(id, self.places(result))),
            Asked::Completion => Some(Event::Offers(id, offers(result))),
        }
    }

    fn places(&self, result: &Value) -> Vec<Place> {
        let one = |given: &Value| {
            let linked = given["targetUri"].as_str();
            let range = if linked.is_some() { &given["targetSelectionRange"] } else { &given["range"] };
            let file = self.ticket.file(linked.or_else(|| given["uri"].as_str())?)?;
            Some(Place { file, at: Span::deserialize(range).unwrap_or_default().start })
        };
        result.as_array().map_or_else(|| one(result).into_iter().collect(), |all| all.iter().filter_map(one).collect())
    }
}

/// What a server says of a name: Markdown, or code with its language, or several of those.
fn hover_said(contents: &Value) -> Option<String> {
    let one = |of: &Value| {
        let said = of.as_str().or_else(|| of["value"].as_str())?.trim();
        let said = match of["language"].as_str() {
            Some(language) if !said.is_empty() => format!("```{language}\n{said}\n```"),
            _ => said.to_owned(),
        };
        Some(said).filter(|s| !s.is_empty())
    };
    match contents.as_array() {
        None => one(contents),
        Some(all) => Some(all.iter().filter_map(one).collect::<Vec<_>>().join("\n\n")).filter(|s| !s.is_empty()),
    }
}

fn offers(result: &Value) -> Vec<Offer> {
    let items = result.as_array().or_else(|| result["items"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let one = |of: &Value| {
        let said = |name: &str| of[name].as_str().map(str::to_owned);
        let label = said("label")?;
        let edit = &of["textEdit"];
        let insert = edit["newText"].as_str().map(str::to_owned).or_else(|| said("insertText")).unwrap_or_else(|| label.clone());
        // Without snippets being offered, one that comes all the same isn't something to write.
        (of["insertTextFormat"].as_u64() != Some(2) || !insert.contains('$')).then(|| Offer {
            detail: said("detail"),
            over: Span::deserialize(&edit["range"]).ok(),
            filter: said("filterText").unwrap_or_else(|| label.clone()),
            sort: said("sortText").unwrap_or_else(|| label.clone()),
            label: label.trim().to_owned(),
            insert,
        })
    };
    let mut all: Vec<Offer> = items.iter().filter_map(one).collect();
    all.sort_by(|a, b| a.sort.cmp(&b.sort));
    all
}

/// The name that ends at `byte`, or is still being written there.
pub fn word_before(text: &str, byte: usize) -> Range<usize> {
    let before = &text[..text.floor_char_boundary(byte)];
    let long: usize = before.chars().rev().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).map(char::len_utf8).sum();
    before.len() - long..before.len()
}

/// The offers that what was written so far can still become, the closest first.
pub fn matching<'a>(offers: &'a [Offer], written: &str) -> Vec<&'a Offer> {
    let wanted = written.to_lowercase();
    let rank = |o: &Offer| {
        let of = o.filter.trim().to_lowercase();
        if o.filter.starts_with(written) {
            return Some(0);
        }
        if of.starts_with(&wanted) {
            return Some(1);
        }
        // All its letters, in their order.
        let mut left = of.chars();
        wanted.chars().all(|c| left.any(|x| x == c)).then_some(2)
    };
    let mut all: Vec<(usize, &Offer)> = offers.iter().filter_map(|o| Some((rank(o)?, o))).collect();
    all.sort_by_key(|(rank, _)| *rank);
    all.into_iter().map(|(_, o)| o).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "file:///home/me/my%20code";
    const FILE: &str = "file:///home/me/my%20code/src/a.ts";

    fn ticket() -> Ticket {
        serde_json::from_value(json!({
            "ticket": "t", "name": "TypeScript", "languages": ["typescript"], "repo_uri": REPO, "work_uri": format!("{REPO}/.work"),
        }))
        .unwrap()
    }

    fn all(talk: &mut Talk) -> Vec<Value> {
        std::iter::from_fn(|| talk.says()).map(|m| serde_json::from_str(&m).unwrap()).collect()
    }

    fn ready() -> Talk {
        let mut talk = Talk::new(ticket());
        assert_eq!(all(&mut talk)[0]["method"], "initialize");
        assert_eq!(talk.hear(r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}"#), Some(Event::Ready));
        assert_eq!(all(&mut talk)[0]["method"], "initialized");
        talk
    }

    #[test]
    fn a_place_is_counted_as_the_server_does() {
        let text = "a\né𝄞x\r\nlast";
        let x = text.find('x').unwrap();
        assert_eq!(Position::of(text, x), Position { line: 1, character: 3 });
        assert_eq!(Position { line: 1, character: 3 }.byte(text), x);
        assert_eq!(Position { line: 1, character: 99 }.byte(text), x + 1, "not into the line's end");
        assert_eq!([Position { line: 9, character: 0 }.byte(text), Position { line: 2, character: 4 }.byte(text)], [text.len(); 2]);
        let back = Span { start: Position { line: 2, character: 2 }, end: Position::default() };
        assert!(back.bytes(text).is_empty());
    }

    #[test]
    fn an_address_is_a_file_of_the_subject() {
        let of = |uri: &str| ticket().file(uri).map(|f| f.said());
        assert_eq!(of(FILE).as_deref(), Some("repo:src/a.ts"));
        assert_eq!(of("file:///home/me/my code/.work/try.ts").as_deref(), Some("work:try.ts"));
        assert_eq!([of("file:///home/me/my%20codes/a.ts"), of("file:///usr/lib/lib.d.ts"), of(REPO)], [None, None, None]);
    }

    #[test]
    fn the_files_are_said_once_it_is_ready_and_again_as_they_change() {
        let mut talk = Talk::new(ticket());
        all(&mut talk);
        talk.show(FILE, "one");
        talk.show("file:///home/me/my%20code/notes.md", "no server reads this");
        talk.show(FILE, "two");
        assert_eq!((all(&mut talk).len(), talk.hover(FILE, 0)), (0, None), "it isn't ready");
        talk.hear(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        let said = all(&mut talk);
        assert_eq!(said.len(), 2);
        assert_eq!(said[1]["params"]["textDocument"], json!({ "uri": FILE, "languageId": "typescript", "version": 2, "text": "two" }));
        talk.show(FILE, "two");
        assert!(all(&mut talk).is_empty(), "nothing changed");
        talk.show(FILE, "three");
        talk.close(FILE);
        talk.close(FILE);
        let said = all(&mut talk);
        assert_eq!(said[0]["params"], json!({ "textDocument": { "uri": FILE, "version": 3 }, "contentChanges": [{ "text": "three" }] }));
        assert_eq!((said.len(), said[1]["method"].as_str()), (2, Some("textDocument/didClose")));
    }

    #[test]
    fn what_it_asks_is_answered() {
        let mut talk = ready();
        for ask in [
            json!({ "id": "c", "method": "workspace/configuration", "params": { "items": [{}, {}] } }),
            json!({ "id": 4, "method": "client/registerCapability", "params": {} }),
            json!({ "method": "window/logMessage", "params": {} }),
        ] {
            assert_eq!(talk.hear(&ask.to_string()), None);
        }
        let said: Vec<Value> = all(&mut talk).into_iter().map(|m| json!([m["id"], m["result"]])).collect();
        assert_eq!(said, [json!(["c", [null, null]]), json!([4, null])]);
        assert_eq!(talk.hear("not json"), None);
    }

    #[test]
    fn a_name_is_told_of_and_found() {
        let mut talk = ready();
        talk.show(FILE, "let a\nlet bé = a");
        all(&mut talk);
        let id = talk.hover(FILE, 14).unwrap();
        assert_eq!(all(&mut talk)[0]["params"]["position"], json!({ "line": 1, "character": 7 }));
        let mut hover = |id: u64, contents: Value| talk.hear(&json!({ "id": id, "result": { "contents": contents } }).to_string());
        assert_eq!(
            hover(id, json!([{ "language": "ts", "value": "let a" }, "It is **a**", ""])),
            Some(Event::Hover(id, Some("```ts\nlet a\n```\n\nIt is **a**".into())))
        );
        assert_eq!(hover(id, json!("again")), None, "it was answered");
        let id = talk.hover(FILE, 0).unwrap();
        assert_eq!(talk.hear(&json!({ "id": id, "result": null }).to_string()), Some(Event::Hover(id, None)));
        let id = talk.definition(FILE, 0).unwrap();
        let at = |line: u8| json!({ "start": { "line": line, "character": 1 }, "end": { "line": line, "character": 2 } });
        let found = json!([
            { "targetUri": "file:///home/me/my code/src/b.ts", "targetRange": at(1), "targetSelectionRange": at(2) },
            { "uri": "file:///usr/lib/lib.d.ts", "range": at(0) },
            { "uri": FILE, "range": at(3) },
        ]);
        let place = |path: &str, line| Place { file: FileRef { root: "repo".into(), path: path.into() }, at: Position { line, character: 1 } };
        assert_eq!(talk.hear(&json!({ "id": id, "result": found }).to_string()), Some(Event::Defined(id, vec![place("src/b.ts", 2), place("src/a.ts", 3)])));
    }

    #[test]
    fn what_is_wrong_is_of_a_file_that_is_open() {
        let mut talk = ready();
        talk.show(FILE, "x");
        let mut wrong = |uri: &str| {
            let of = json!({ "uri": uri, "diagnostics": [{ "range": {}, "message": "No" }, { "range": {}, "severity": 2, "message": "Hm" }] });
            talk.hear(&json!({ "method": "textDocument/publishDiagnostics", "params": of }).to_string())
        };
        let Some(Event::Problems(of, all)) = wrong("file:///home/me/my code/src/a.ts") else { panic!("nothing was heard") };
        assert_eq!((of.as_str(), all[0].is_error(), all[1].is_error(), all[1].is_warning()), (FILE, true, false, true));
        assert_eq!(wrong("file:///home/me/my%20code/src/b.ts"), None);
    }

    #[test]
    fn what_can_be_written_is_offered() {
        let given = json!({ "items": [
            { "label": "forEach", "sortText": "2", "detail": "fn" },
            { "label": "for…of", "sortText": "1", "insertText": "for ($1 of $2)", "insertTextFormat": 2 },
            { "label": " format", "sortText": "0", "textEdit": { "newText": "format()", "range": { "start": { "line": 0, "character": 2 }, "end": { "line": 0, "character": 4 } } } },
        ] });
        let all = offers(&given);
        assert_eq!(all.iter().map(|o| (o.label.as_str(), o.insert.as_str())).collect::<Vec<_>>(), [("format", "format()"), ("forEach", "forEach")]);
        assert_eq!(all[0].over.map(|o| o.end.character), Some(4));
        let of = |written: &str| matching(&all, written).into_iter().map(|o| o.label.as_str()).collect::<Vec<_>>();
        assert_eq!([of(""), of("fore"), of("fE"), of("fmt"), of("zz")], [vec!["format", "forEach"], vec!["forEach"], vec!["forEach"], vec!["format"], vec![]]);
        let text = "list.for_é + 1";
        assert_eq!([&text[word_before(text, 11)], &text[word_before(text, 5)], &text[word_before(text, 999)]], ["for_é", "", "1"]);
    }
}
