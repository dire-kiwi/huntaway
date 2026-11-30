//! For tests (this crate's and tests/self_update.rs): a fake board server and GitHub on 127.0.0.1, and release
//! packages made with `tar`. Never anything real: the tests point `HUNTAWAY_RELEASE_API` and `--server` here.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// What the fake answers.
#[derive(Debug, Clone, Default)]
pub struct Fake {
    /// The board's `admin.status`.
    pub status: Value,
    /// The release's tag (`v1.1.0`), and its assets (name, bytes).
    pub tag: String,
    pub assets: Vec<(String, Vec<u8>)>,
    /// GitHub lists no digests.
    pub no_digest: bool,
    /// GitHub's rate limit is used up.
    pub rate_limited: bool,
    /// Downloads serve these bytes instead of the asset's.
    pub tampered: Option<Vec<u8>>,
    /// Downloads stop half way.
    pub cut: bool,
}

/// A running fake: its address, and the requests it had (`GET /path`).
pub struct FakeServer {
    pub base: String,
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl FakeServer {
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// The sha256 of `bytes`, in hex.
pub fn sha256(bytes: &[u8]) -> String {
    super::hex(&Sha256::digest(bytes))
}

/// Starts the fake on a free port (its thread lives as long as the test process).
pub fn start(fake: Fake) -> FakeServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(vec![]));
    let (b, r) = (base.clone(), requests.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            if reader.read_line(&mut first).is_err() {
                continue;
            }
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let mut parts = first.split_whitespace();
            let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            r.lock().unwrap().push(format!("{method} {path}"));
            let (status, headers, body, declared) = answer(&fake, &b, method, path);
            let mut head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
                declared.unwrap_or(body.len())
            );
            for (k, v) in headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    FakeServer { base, requests }
}

type Answer = (
    &'static str,
    Vec<(&'static str, String)>,
    Vec<u8>,
    Option<usize>,
);

fn answer(fake: &Fake, base: &str, method: &str, path: &str) -> Answer {
    let json_answer = |status, v: Value| {
        (
            status,
            vec![("Content-Type", "application/json".to_owned())],
            v.to_string().into_bytes(),
            None,
        )
    };
    if method == "POST" && path == "/api/rpc" {
        let line = json!({"_tag": "Exit", "requestId": "0", "exit": {"_tag": "Success", "value": fake.status}});
        return ("200 OK", vec![], format!("{line}\n").into_bytes(), None);
    }
    if let Some(tag) = path.split("/releases/tags/").nth(1) {
        if fake.rate_limited {
            return (
                "403 Forbidden",
                vec![
                    ("x-ratelimit-remaining", "0".into()),
                    ("x-ratelimit-reset", "1900000000".into()),
                ],
                b"{\"message\":\"API rate limit exceeded\"}".to_vec(),
                None,
            );
        }
        if tag != fake.tag {
            return json_answer("404 Not Found", json!({"message": "Not Found"}));
        }
        let assets: Vec<Value> = fake
            .assets
            .iter()
            .map(|(name, bytes)| {
                json!({
                    "name": name,
                    "browser_download_url": format!("{base}/download/{name}"),
                    "size": bytes.len(),
                    "digest": if fake.no_digest { Value::Null } else { json!(format!("sha256:{}", sha256(bytes))) },
                })
            })
            .collect();
        return json_answer("200 OK", json!({"tag_name": fake.tag, "assets": assets}));
    }
    if let Some(name) = path.strip_prefix("/download/")
        && let Some((_, bytes)) = fake.assets.iter().find(|(n, _)| n == name)
    {
        let bytes = fake.tampered.clone().unwrap_or_else(|| bytes.clone());
        if fake.cut {
            let half = bytes[..bytes.len() / 2].to_vec();
            return ("200 OK", vec![], half, Some(bytes.len()));
        }
        return ("200 OK", vec![], bytes, None);
    }
    json_answer("404 Not Found", json!({"message": "Not Found"}))
}

/// A release package made in `work`: a tarball of one folder `top` with `exe` at `exe_rel` and `build.json` (saying
/// `version`) and a stand-in `huntaway` beside it. Its bytes.
pub fn package(work: &Path, top: &str, exe_rel: &Path, exe: &Path, version: &str) -> Vec<u8> {
    let dir = work.join(top);
    let at = dir.join(exe_rel);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::copy(exe, &at).unwrap();
    std::fs::write(at.parent().unwrap().join("huntaway"), "#!/bin/sh\n").unwrap();
    std::fs::write(
        at.parent().unwrap().join("build.json"),
        format!("{{ \"version\": \"{version}\", \"commit\": \"test\", \"server\": \"rust\" }}\n"),
    )
    .unwrap();
    let tarball = work.join(format!("{top}.tar.gz"));
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(&tarball)
        .arg("-C")
        .arg(work)
        .arg(top)
        .status()
        .unwrap()
        .success();
    assert!(ok, "tar made the package");
    let bytes = std::fs::read(&tarball).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_file(&tarball).unwrap();
    bytes
}
