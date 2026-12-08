//! Where a language server works is the host's to say, not its client's (apps/server/src/lsp/initialize.ts): a
//! client's `initialize` request is given the repository as its root, the repository and the thread's folder as its
//! workspace folders, and the board's options for the server, before the server reads it. Pure.

use serde_json::{Map, Value, json};

/// Where a language server works: its root, the folders of its workspace, and its `initializationOptions`.
#[derive(Debug, Clone, PartialEq)]
pub struct Roots {
    /// The repository's path, and its `file://` address.
    pub repo: String,
    pub repo_uri: String,
    /// The thread's folder's address.
    pub work_uri: String,
    /// None: the client's own are kept.
    pub options: Option<Value>,
}

/// A client's message with `roots` written into it when it's the `initialize` request; any other, and one that isn't
/// JSON, as it is.
pub fn rooted(message: &str, roots: &Roots) -> String {
    // Cheap for every other message: the request's method is near its start.
    if !message.contains("\"initialize\"") {
        return message.to_owned();
    }
    let Ok(Value::Object(mut parsed)) = huntaway_protocol::json_text::from_str::<Value>(message)
    else {
        return message.to_owned();
    };
    if parsed.get("method").and_then(Value::as_str) != Some("initialize") {
        return message.to_owned();
    }
    // `{...params, rootUri, rootPath, workspaceFolders, initializationOptions?}`: a key already there keeps its place.
    let mut params = match parsed.get("params") {
        Some(Value::Object(p)) => p.clone(),
        _ => Map::new(),
    };
    params.insert("rootUri".into(), json!(roots.repo_uri));
    params.insert("rootPath".into(), json!(roots.repo));
    params.insert(
        "workspaceFolders".into(),
        json!([
            { "uri": roots.repo_uri, "name": "repository" },
            { "uri": roots.work_uri, "name": "folder" },
        ]),
    );
    if let Some(o) = &roots.options {
        params.insert("initializationOptions".into(), o.clone());
    }
    parsed.insert("params".into(), Value::Object(params));
    serde_json::to_string(&Value::Object(parsed)).unwrap_or_else(|_| message.to_owned())
}

#[cfg(test)]
mod tests {
    //! framing.test.ts's "a client's initialize request".
    use super::*;

    fn roots(options: Option<Value>) -> Roots {
        Roots {
            repo: "/r".into(),
            repo_uri: "file:///r".into(),
            work_uri: "file:///w".into(),
            options,
        }
    }

    #[test]
    fn is_given_the_hosts_folders_and_options() {
        let sent = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{"x":1}}}"#;
        let got: Value = serde_json::from_str(&rooted(
            sent,
            &roots(Some(json!({"cargo":{"targetDir":"/w/t"}}))),
        ))
        .unwrap();
        assert_eq!(
            got,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "processId": null, "capabilities": { "x": 1 }, "rootUri": "file:///r", "rootPath": "/r",
                    "workspaceFolders": [{ "uri": "file:///r", "name": "repository" }, { "uri": "file:///w", "name": "folder" }],
                    "initializationOptions": { "cargo": { "targetDir": "/w/t" } },
                },
            })
        );
        let kept: Value = serde_json::from_str(&rooted(
            r#"{"id":1,"method":"initialize","params":{"initializationOptions":{"a":1}}}"#,
            &roots(None),
        ))
        .unwrap();
        assert_eq!(kept["params"]["initializationOptions"], json!({"a": 1}));
        assert_eq!(kept["params"]["rootPath"], json!("/r"));
    }

    #[test]
    fn leaves_every_other_message_as_it_is() {
        for other in [
            r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
            r#"{"id":2,"method":"textDocument/hover","params":{"text":"initialize"}}"#,
            "not json initialize",
        ] {
            assert_eq!(rooted(other, &roots(None)), other);
        }
    }
}
