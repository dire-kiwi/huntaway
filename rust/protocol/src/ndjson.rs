//! Effect's NDJSON serialization (`RpcSerialization.makeNdjson`): one JSON value per line, `\r\n` taken as `\n`, blank
//! lines skipped. A websocket frame or an HTTP body may hold several lines, or part of one; the parser keeps what comes
//! after the last newline for the next call.
//!
//! A line reads as `JSON.parse` reads it ([`crate::json_text`]): a lone UTF-16 surrogate escape (the TypeScript host
//! sends stored text as it is, an emoji cut in half included) as U+FFFD, nesting up to
//! [`MAX_DEPTH`](crate::json_text::MAX_DEPTH) levels. A server's parser ([`Parser::inbound`]) reads what its clients
//! send no deeper than serde_json's 128 levels: a request nested deeper is answered with a `Defect`, as a line that
//! isn't JSON is.

use serde::de::DeserializeOwned;
use serde_json::Value;

/// The longest line a server reads (`MAX_MESSAGE` in apps/server/src/http/websocket.ts): 16 MiB.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

/// The longest message a client reads (`RPC_MAX_MESSAGE`, packages/contracts/src/rpc/serialization.ts): a board's
/// snapshot is one message, and can be more than 16 MiB (16.8 MB on a board of 3,600 tasks). A client's parser is
/// `Parser::new(RPC_MAX_MESSAGE)`.
pub const RPC_MAX_MESSAGE: usize = 512 * 1024 * 1024;

/// Why the parser gave up. Either way it starts again from an empty buffer.
#[derive(Debug, Clone, PartialEq)]
pub enum NdjsonError {
    /// A line longer than the limit: the TS server closes the socket with 1009.
    TooLong { max: usize },
    /// A line that isn't JSON: the TS server answers a `Defect` naming `NdjsonDecodeError`.
    Json(String),
}

impl NdjsonError {
    /// The defect the TS server sends for it (an Error encoded by Effect's `Schema.Defect`).
    pub fn defect(&self) -> Value {
        match self {
            NdjsonError::TooLong { max } => serde_json::json!({
                "name": "MaxBufferSizeExceeded",
                "message": format!("Exceeded the maximum buffer size of {max}"),
            }),
            NdjsonError::Json(reason) => serde_json::json!({
                "name": "NdjsonDecodeError",
                "message": "",
                "cause": { "name": "SyntaxError", "message": reason },
            }),
        }
    }
}

/// A line that doesn't read even leniently, with what could be read of its envelope: the request it answers (a
/// `Chunk`'s or an `Exit`'s `requestId`) and its `_tag`.
#[derive(Debug, Clone, PartialEq)]
pub struct BadLine {
    pub error: String,
    pub request_id: Option<String>,
    pub tag: Option<String>,
}

#[derive(Debug)]
pub struct Parser {
    buffer: Vec<u8>,
    max: usize,
    /// Lines read no deeper than serde_json's limit ([`Parser::inbound`]).
    shallow: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::new(MAX_LINE)
    }
}

impl Parser {
    /// A client's parser: a line reads up to [`MAX_DEPTH`](crate::json_text::MAX_DEPTH) levels deep, as what a
    /// TypeScript server sends of what it stored does.
    pub fn new(max: usize) -> Parser {
        Parser {
            buffer: Vec::new(),
            max,
            shallow: false,
        }
    }

    /// A server's parser for what its clients send: a line reads no deeper than serde_json's 128 levels
    /// ([`json_text::from_str_shallow`](crate::json_text::from_str_shallow)), so a request nested deeper (from anyone:
    /// `POST /api/rpc` reads before any token is checked) is a line that doesn't read, answered with a `Defect`, and
    /// never a value deep enough to overflow a worker's stack in the recursive code that handles it.
    pub fn inbound(max: usize) -> Parser {
        Parser {
            shallow: true,
            ..Parser::new(max)
        }
    }

    /// The complete lines in what came so far, parsed. A line that isn't JSON ends it, as Effect's parser does: the
    /// rest of the buffer is dropped (the server's way, answering one `Defect`).
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Vec<Value>, NdjsonError> {
        let shallow = self.shallow;
        self.lines(bytes, true, |text| read_value(text, shallow))?
            .into_iter()
            .map(|line| line.map_err(|bad| NdjsonError::Json(bad.error)))
            .collect()
    }

    /// The complete lines in what came so far, each parsed or not: a line that isn't JSON is answered in its place and
    /// the lines after it still read (the client's way, which fails only the request a bad line answers). A line
    /// longer than the limit still ends it.
    pub fn decode_lines(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<Result<Value, BadLine>>, NdjsonError> {
        let shallow = self.shallow;
        self.lines(bytes, false, |text| read_value(text, shallow))
    }

    /// The complete lines in what came so far, each read as a `Value` and converted to `T` as
    /// `serde_json::from_value` converts it, as [`decode`](Parser::decode) and a conversion would, but with the
    /// conversion (and the drop of the `Value`) on the stack grown for a deep line
    /// ([`json_text::from_str_as`](crate::json_text::from_str_as)): a line that isn't JSON ends it, one that isn't a
    /// `T` is its error in its place. A client's parser reads up to 1024 levels, and a typed conversion of a value that
    /// deep needs more than a worker's stack.
    pub fn decode_as<T: DeserializeOwned>(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<Result<T, String>>, NdjsonError> {
        let shallow = self.shallow;
        let read = |text: &str| -> serde_json::Result<Result<T, String>> {
            if shallow {
                let value: Value = crate::json_text::from_str_shallow(text)?;
                return Ok(serde_json::from_value(value).map_err(|e| e.to_string()));
            }
            crate::json_text::from_str_then(text, |value| {
                serde_json::from_value(value).map_err(|e| e.to_string())
            })
        };
        self.lines(bytes, true, read)?
            .into_iter()
            .map(|line| line.map_err(|bad| NdjsonError::Json(bad.error)))
            .collect()
    }

    fn lines<R>(
        &mut self,
        bytes: &[u8],
        stop_at_bad: bool,
        read: impl Fn(&str) -> serde_json::Result<R>,
    ) -> Result<Vec<Result<R, BadLine>>, NdjsonError> {
        self.buffer.extend_from_slice(bytes);
        let mut items = Vec::new();
        let mut start = 0;
        while let Some(at) = self.buffer[start..].iter().position(|&b| b == b'\n') {
            let end = start + at;
            if end - start > self.max {
                self.buffer.clear();
                return Err(NdjsonError::TooLong { max: self.max });
            }
            let mut line = &self.buffer[start..end];
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            start = end + 1;
            if line.is_empty() {
                continue;
            }
            match parse_line(line, &read) {
                Ok(v) => items.push(Ok(v)),
                Err(bad) if stop_at_bad => {
                    self.buffer.clear();
                    items.push(Err(bad));
                    return Ok(items);
                }
                Err(bad) => items.push(Err(bad)),
            }
        }
        self.buffer.drain(..start);
        if self.buffer.len() > self.max {
            self.buffer.clear();
            return Err(NdjsonError::TooLong { max: self.max });
        }
        Ok(items)
    }
}

fn read_value(text: &str, shallow: bool) -> serde_json::Result<Value> {
    if shallow {
        crate::json_text::from_str_shallow(text)
    } else {
        crate::json_text::from_str(text)
    }
}

fn parse_line<R>(line: &[u8], read: impl Fn(&str) -> serde_json::Result<R>) -> Result<R, BadLine> {
    let parsed = match std::str::from_utf8(line) {
        Ok(text) => read(text).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    parsed.map_err(|error| BadLine {
        error,
        request_id: top_level_field(line, "requestId"),
        tag: top_level_field(line, "_tag"),
    })
}

/// The value of the top-level object's field `key` in a line that may not be JSON, when it is a string (its text, not
/// unescaped) or a number: a scan that reads only the outermost object's keys, so a `requestId` inside a value doesn't
/// count.
pub fn top_level_field(line: &[u8], key: &str) -> Option<String> {
    let (mut depth, mut i) = (0usize, 0usize);
    // The last string closed at depth 1: where its text starts and ends.
    let mut last: Option<(usize, usize)> = None;
    while i < line.len() {
        match line[i] {
            b'"' => {
                let from = i + 1;
                i += 1;
                while i < line.len() && line[i] != b'"' {
                    i += if line[i] == b'\\' { 2 } else { 1 };
                }
                last = (depth == 1).then_some((from, i.min(line.len())));
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b':' if depth == 1 => {
                if let Some((from, to)) = last.take()
                    && &line[from..to] == key.as_bytes()
                {
                    return scalar_at(line, i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The string's text (without escapes) or the number at `at`, after whitespace.
fn scalar_at(line: &[u8], mut at: usize) -> Option<String> {
    while line.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    let rest = line.get(at..)?;
    let text = if let Some(string) = rest.strip_prefix(b"\"") {
        let end = string.iter().position(|&b| b == b'"' || b == b'\\')?;
        if string[end] != b'"' {
            return None;
        }
        &string[..end]
    } else {
        let end = rest
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b'-'))
            .unwrap_or(rest.len());
        &rest[..end]
    };
    let text = std::str::from_utf8(text).ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_joins_lines() {
        let mut p = Parser::default();
        assert_eq!(
            p.decode(b"{\"a\":1}\n{\"b\"").unwrap(),
            vec![serde_json::json!({"a": 1})]
        );
        assert_eq!(
            p.decode(b":2}\r\n\n").unwrap(),
            vec![serde_json::json!({"b": 2})]
        );
        assert!(p.decode(b"").unwrap().is_empty());
    }

    /// packages/contracts/test/serialization.test.ts: a board's snapshot is one message, past the 16 MiB default.
    #[test]
    fn a_client_reads_a_message_longer_than_16_mib() {
        let size = 17 * 1024 * 1024;
        let line = format!(
            r#"{{"_tag":"Chunk","requestId":"1","values":["{}"]}}"#,
            "x".repeat(size)
        ) + "\n";
        let want =
            serde_json::json!({"_tag": "Chunk", "requestId": "1", "values": ["x".repeat(size)]});
        // Whole, and in pieces as a socket hands it over.
        assert_eq!(
            Parser::new(RPC_MAX_MESSAGE)
                .decode(line.as_bytes())
                .unwrap(),
            vec![want.clone()]
        );
        let mut parser = Parser::new(RPC_MAX_MESSAGE);
        let bytes = line.as_bytes();
        let mut out = vec![];
        for piece in [
            &bytes[..5_000_000],
            &bytes[5_000_000..12_000_000],
            &bytes[12_000_000..],
        ] {
            out.extend(parser.decode(piece).unwrap());
        }
        assert_eq!(out, vec![want]);
        // The server's own limit, Effect's default, turns the same message down.
        assert!(Parser::default().decode(bytes).is_err());
        const { assert!(RPC_MAX_MESSAGE > 17 * 1024 * 1024) };
    }

    #[test]
    fn reads_a_lone_surrogate_and_deep_nesting_as_json_parse_does() {
        let mut p = Parser::new(RPC_MAX_MESSAGE);
        let line =
            "{\"_tag\":\"Chunk\",\"requestId\":\"4\",\"values\":[{\"text\":\"abc\\ud83d\"}]}\n";
        assert_eq!(
            p.decode(line.as_bytes()).unwrap(),
            vec![
                serde_json::json!({"_tag": "Chunk", "requestId": "4", "values": [{"text": "abc\u{fffd}"}]})
            ]
        );
        let deep = format!("{}1{}\n", "[".repeat(500), "]".repeat(500));
        assert_eq!(Parser::default().decode(deep.as_bytes()).unwrap().len(), 1);
    }

    #[test]
    fn a_bad_line_is_answered_in_its_place_with_its_request() {
        let levels = crate::json_text::MAX_DEPTH + 1;
        let too_deep = format!(
            "{{\"_tag\":\"Chunk\",\"requestId\":\"7\",\"values\":[{{\"requestId\":\"1\",\"v\":{}1{}}}]}}",
            "[".repeat(levels),
            "]".repeat(levels)
        );
        let frame = format!(
            "1\n{too_deep}\n{{\"_tag\":\"Exit\",\"requestId\": 9,\"exit\":nope}}\n{{nope\n2\n"
        );
        let lines = Parser::default().decode_lines(frame.as_bytes()).unwrap();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0], Ok(serde_json::json!(1)));
        let bad = |i: usize| lines[i].clone().unwrap_err();
        assert_eq!(
            (bad(1).request_id.as_deref(), bad(1).tag.as_deref()),
            (Some("7"), Some("Chunk"))
        );
        assert!(
            bad(1).error.contains("1028 levels deep"),
            "{}",
            bad(1).error
        );
        assert_eq!(
            (bad(2).request_id.as_deref(), bad(2).tag.as_deref()),
            (Some("9"), Some("Exit"))
        );
        assert_eq!((bad(3).request_id, bad(3).tag), (None, None));
        // The lines after a bad one still read.
        assert_eq!(lines[4], Ok(serde_json::json!(2)));
        // `decode` stops at the first, as Effect's parser does.
        assert!(matches!(
            Parser::default().decode(frame.as_bytes()),
            Err(NdjsonError::Json(_))
        ));
        // A `requestId` only inside a value isn't the line's.
        assert_eq!(
            top_level_field(br#"{"values":[{"requestId":"1"}],"x"#, "requestId"),
            None
        );
    }

    #[test]
    fn a_servers_parser_refuses_a_request_nested_past_serdes_limit() {
        let request = |levels: usize| {
            format!(
                "{{\"_tag\":\"Request\",\"id\":\"1\",\"tag\":\"host.info\",\"payload\":{}1{},\"headers\":[]}}\n",
                r#"{"a":"#.repeat(levels),
                "}".repeat(levels)
            )
        };
        // What serde_json refused before the lenient read (688d36f7): a NdjsonDecodeError's Defect, its message
        // serde_json's.
        for levels in [850, 1024] {
            let Err(NdjsonError::Json(reason)) =
                Parser::inbound(MAX_LINE).decode(request(levels).as_bytes())
            else {
                panic!("{levels} levels read");
            };
            assert!(reason.starts_with("recursion limit exceeded"), "{reason}");
        }
        // Shallower reads, a lone surrogate as U+FFFD; a client's parser reads the deep one.
        let mut p = Parser::inbound(MAX_LINE);
        assert_eq!(p.decode(request(100).as_bytes()).unwrap().len(), 1);
        assert_eq!(
            p.decode(b"\"\\ud83d\"\n").unwrap(),
            vec![serde_json::json!("\u{fffd}")]
        );
        let deep = Parser::new(MAX_LINE)
            .decode(request(1000).as_bytes())
            .unwrap();
        crate::json_text::on_stack_for(1024, move || drop(deep));
    }

    #[test]
    fn decode_as_converts_each_line_on_the_grown_stack() {
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Tagged {
            _tag: String,
        }
        let levels = 1000;
        let frame = format!(
            "{{\"_tag\":\"Chunk\",\"v\":{}1{}}}\n2\n",
            r#"{"a":"#.repeat(levels),
            "}".repeat(levels)
        );
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let read = Parser::new(RPC_MAX_MESSAGE)
                    .decode_as::<Tagged>(frame.as_bytes())
                    .unwrap();
                assert_eq!(read.len(), 2);
                assert_eq!(
                    read[0],
                    Ok(Tagged {
                        _tag: "Chunk".into()
                    })
                );
                assert!(read[1].is_err());
                assert!(matches!(
                    Parser::default().decode_as::<Tagged>(b"{nope\n"),
                    Err(NdjsonError::Json(_))
                ));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn gives_up_on_a_bad_line_and_starts_again() {
        let mut p = Parser::default();
        assert!(matches!(p.decode(b"{nope\n"), Err(NdjsonError::Json(_))));
        assert_eq!(p.decode(b"1\n").unwrap(), vec![serde_json::json!(1)]);
        let mut small = Parser::new(4);
        assert_eq!(
            small.decode(b"123456"),
            Err(NdjsonError::TooLong { max: 4 })
        );
        assert_eq!(small.decode(b"12\n").unwrap(), vec![serde_json::json!(12)]);
    }
}
