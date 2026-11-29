//! Effect's NDJSON serialization (`RpcSerialization.makeNdjson`): one JSON value per line, `\r\n` taken as `\n`, blank
//! lines skipped. A websocket frame or an HTTP body may hold several lines, or part of one; the parser keeps what comes
//! after the last newline for the next call.

use serde_json::Value;

/// The longest line a server reads (`MAX_MESSAGE` in apps/server/src/http/websocket.ts): 16 MiB.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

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

#[derive(Debug)]
pub struct Parser {
    buffer: Vec<u8>,
    max: usize,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::new(MAX_LINE)
    }
}

impl Parser {
    pub fn new(max: usize) -> Parser {
        Parser {
            buffer: Vec::new(),
            max,
        }
    }

    /// The complete lines in what came so far, parsed.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Vec<Value>, NdjsonError> {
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
            if !line.is_empty() {
                match serde_json::from_slice(line) {
                    Ok(v) => items.push(v),
                    Err(e) => {
                        self.buffer.clear();
                        return Err(NdjsonError::Json(e.to_string()));
                    }
                }
            }
            start = end + 1;
        }
        self.buffer.drain(..start);
        if self.buffer.len() > self.max {
            self.buffer.clear();
            return Err(NdjsonError::TooLong { max: self.max });
        }
        Ok(items)
    }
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
