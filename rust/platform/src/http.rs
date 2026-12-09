//! The server's HTTP clients: every crate makes its own from [`client`] or [`builder`].
//!
//! None uses the environment's proxies (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`), which reqwest does by default: Node's
//! `fetch`, which the TypeScript server asks with, doesn't. A request to this machine or to a linked host would go to the
//! proxy, with the board's token on it, and fail.

use reqwest::{Client, ClientBuilder};

/// A client to set up further.
#[expect(clippy::disallowed_methods, reason = "the one the others come from")]
pub fn builder() -> ClientBuilder {
    Client::builder().no_proxy()
}

/// A client as it comes.
pub fn client() -> Client {
    builder().build().expect("an HTTP client")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// clippy.toml says so too, but CI runs no clippy.
    #[test]
    fn every_client_is_made_here() {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("..")).unwrap() {
            let src = entry.unwrap().path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        let others: Vec<_> = files
            .into_iter()
            .filter(|f| !f.ends_with("platform/src/http.rs"))
            .filter(|f| {
                let text = std::fs::read_to_string(f).unwrap();
                let makes = [
                    "Client::new",
                    "Client::builder",
                    "ClientBuilder::new",
                    "get",
                ]
                .iter()
                .any(|m| text.contains(&format!("reqwest::{m}(")));
                // The desktop app's is a blocking one.
                let blocking = text.contains("reqwest::blocking::Client::builder()")
                    && !text.contains("reqwest::blocking::Client::builder()\n        .no_proxy()");
                makes || blocking || text.contains("reqwest::Client::new)")
            })
            .collect();
        assert!(others.is_empty(), "{others:?}");
    }
}
