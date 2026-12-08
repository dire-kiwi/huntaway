//! The cases of PullRequests.test.ts (HE-67), and what the TypeScript host answered to each page here when asked
//! directly and through a proxy: a page on 127.0.0.1, and a SOCKS5 proxy that sends every connection to it (fakeSocks).

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::*;

/// What a page answers, by its path: None closes the connection without an answer.
fn page(path: &str, port: u16) -> Option<String> {
    let moved = |status: u16, to: &str| {
        Some(format!(
            "HTTP/1.1 {status} X\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n"
        ))
    };
    if let Some(n) = path.strip_prefix("/hop") {
        let n: u32 = n.parse().unwrap();
        return match n {
            1 => moved(302, "/"),
            _ => moved(302, &format!("/hop{}", n - 1)),
        };
    }
    if let Some(status) = path.strip_prefix("/status/") {
        return Some(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\n\r\n"));
    }
    match path.split('?').next().unwrap() {
        "/moved" => moved(302, "/"),
        "/choices" => moved(300, "/"),
        "/bad-location" => moved(302, "http://["),
        "/ftp" => moved(302, "ftp://x/y?a=1&Signature=abc#h"),
        "/signed-in" => moved(302, &format!("http://a:b@127.0.0.1:{port}/")),
        "/reset" => None,
        // The head of a body that never comes.
        "/endless" => Some("HTTP/1.1 200 OK\r\ncontent-length: 1000000000\r\n\r\n".into()),
        _ => Some("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi".into()),
    }
}

struct Site {
    port: u16,
    /// Each request's head.
    asked: Arc<Mutex<Vec<String>>>,
    /// The path of each connection's last request, as the connection closes.
    closed: mpsc::UnboundedReceiver<String>,
}

async fn site() -> Site {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (tx, closed) = mpsc::unbounded_channel();
    let heads = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let (heads, tx) = (heads.clone(), tx.clone());
            tokio::spawn(async move {
                let (mut got, mut path) = (String::new(), String::new());
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = s.read(&mut buf).await {
                    // A TLS hello: it speaks none.
                    if buf[0] == 22 {
                        break;
                    }
                    got.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if !got.ends_with("\r\n\r\n") {
                        continue;
                    }
                    path = got.split(' ').nth(1).unwrap().to_owned();
                    heads.lock().unwrap().push(std::mem::take(&mut got));
                    match page(&path, port) {
                        Some(answer) => s.write_all(answer.as_bytes()).await.unwrap(),
                        None => break,
                    }
                }
                let _ = tx.send(path);
            });
        }
    });
    Site {
        port,
        asked,
        closed,
    }
}

/// A SOCKS5 proxy whose every connection goes to 127.0.0.1:`to`: its address, and the `host:port` of each asked for.
async fn socks(to: u16) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("socks5://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let names = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let names = names.clone();
            tokio::spawn(async move {
                let methods = [s.read_u8().await?, s.read_u8().await?][1];
                s.read_exact(&mut vec![0; methods.into()]).await?;
                s.write_all(&[5, 0]).await?;
                let mut head = [0; 4];
                s.read_exact(&mut head).await?;
                let host = match head[3] {
                    3 => {
                        let mut name = vec![0; s.read_u8().await?.into()];
                        s.read_exact(&mut name).await?;
                        String::from_utf8(name).unwrap()
                    }
                    _ => std::net::Ipv4Addr::from(s.read_u32().await?).to_string(),
                };
                let port = s.read_u16().await?;
                names.lock().unwrap().push(format!("{host}:{port}"));
                s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
                let mut site = TcpStream::connect(("127.0.0.1", to)).await?;
                copy_bidirectional(&mut s, &mut site).await
            });
        }
    });
    (url, asked)
}

fn answered(status: i64) -> PreviewStatus {
    PreviewStatus {
        up: status == 200,
        status: Some(status),
        error: None,
    }
}

fn failed(error: String) -> PreviewStatus {
    PreviewStatus {
        up: false,
        status: None,
        error: Some(error),
    }
}

#[tokio::test]
async fn a_preview_is_up_when_it_answers_200_its_redirects_followed() {
    let site = site().await;
    let base = format!("http://127.0.0.1:{}", site.port);
    for (path, status) in [
        ("/", 200),
        ("/moved", 200),
        ("/hop20", 200),
        ("/status/201", 201),
        ("/status/204", 204),
        // A redirect to nowhere, and one `fetch` doesn't follow.
        ("/status/302", 302),
        ("/choices", 300),
        ("/status/404", 404),
        ("/status/500", 500),
    ] {
        let got = preview_status(None, &format!("{base}{path}")).await;
        assert_eq!(got, answered(status), "{path}");
    }
    let first = site.asked.lock().unwrap()[0].to_lowercase();
    assert!(first.starts_with("get / http/1.1\r\n"), "{first}");
    assert!(first.contains("\r\nuser-agent: node\r\n"), "{first}");
}

#[tokio::test]
async fn one_that_cant_be_asked_says_which_page() {
    let site = site().await;
    let base = format!("http://127.0.0.1:{}", site.port);
    for path in [
        "/hop21",
        "/bad-location",
        "/ftp",
        "/signed-in",
        "/reset",
        "/reset?x=1#f",
    ] {
        let url = format!("{base}{path}");
        assert_eq!(
            preview_status(None, &url).await,
            failed(format!("Transport error (GET {url})"))
        );
    }
    // A port browsers refuse, TLS where there's none, and what isn't a URL.
    for (url, reason) in [
        ("http://127.0.0.1:6000/".to_owned(), "Transport"),
        (format!("https://127.0.0.1:{}/", site.port), "Transport"),
        ("http://".to_owned(), "InvalidUrl"),
        ("http://127.0.0.1:99999/".to_owned(), "InvalidUrl"),
    ] {
        assert_eq!(
            preview_status(None, &url).await,
            failed(format!("{reason} error (GET {url})"))
        );
    }
    assert_eq!(
        preview_status(None, &format!("http://u:p@127.0.0.1:{}/", site.port)).await,
        failed(format!(
            "Transport error (GET http://REDACTED:REDACTED@127.0.0.1:{}/)",
            site.port
        ))
    );
}

#[tokio::test]
async fn a_preview_is_asked_for_through_the_socks_proxy_except_one_on_this_machine() {
    let site = site().await;
    let (via, asked) = socks(site.port).await;
    let proxy = Some(via.as_str());
    for (url, status) in [
        ("http://pr-3.preview.test/", 200),
        ("http://pr-4.preview.test/moved", 200),
        // Every redirect is followed here, and the last one is the answer where there's no following it.
        ("http://preview.test/choices", 200),
        ("http://preview.test/hop20", 200),
        ("http://preview.test/hop21", 302),
        ("http://preview.test/bad-location", 302),
        ("http://u:p@preview.test/", 200),
        ("http://preview.test:6000/", 200),
    ] {
        assert_eq!(preview_status(proxy, url).await, answered(status), "{url}");
    }
    let names = std::mem::take(&mut *asked.lock().unwrap());
    for name in [
        "pr-3.preview.test:80",
        "pr-4.preview.test:80",
        "preview.test:6000",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    assert!(
        !site
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|h| h.to_lowercase().contains("authorization"))
    );
    let here = format!("http://127.0.0.1:{}/", site.port);
    assert_eq!(preview_status(proxy, &here).await, answered(200));
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
    // An error names the page it was redirected to, and the proxy.
    assert_eq!(
        preview_status(proxy, "http://preview.test/ftp").await,
        failed(format!(
            "Transport error (GET ftp://x/y?a=1&Signature=REDACTED), through the SOCKS proxy {via}"
        ))
    );
}

#[tokio::test]
async fn a_body_isnt_read_its_connection_closes() {
    let mut site = site().await;
    let url = format!("http://127.0.0.1:{}/endless", site.port);
    assert_eq!(preview_status(None, &url).await, answered(200));
    assert_eq!(site.closed.recv().await.as_deref(), Some("/endless"));
}

#[tokio::test(start_paused = true)]
async fn a_preview_that_doesnt_answer_in_five_seconds_isnt_up() {
    // It takes the connection and says nothing.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", silent.local_addr().unwrap());
    let from = tokio::time::Instant::now();
    assert_eq!(
        preview_status(None, &url).await,
        failed("timed out after 5 seconds".into())
    );
    assert_eq!(from.elapsed().as_secs(), 5);
    let proxy = format!("socks5://{}", silent.local_addr().unwrap());
    assert_eq!(
        preview_status(Some(&proxy), "http://preview.test/").await,
        failed(format!(
            "timed out after 5 seconds, through the SOCKS proxy {proxy}"
        ))
    );
}

#[test]
fn an_errors_url_shows_no_password_or_signature() {
    for (url, shown) in [
        ("http://x.test/a@b?sig", "http://x.test/a@b?sig"),
        ("http://u@x.test/z", "http://REDACTED:REDACTED@x.test/z"),
        (
            "http://x.test/z?sig=1&SIGNATURE=2&s%69g=4&a=b#q?sig=5",
            "http://x.test/z?sig=REDACTED&SIGNATURE=REDACTED&s%69g=REDACTED&a=b#q?sig=5",
        ),
    ] {
        assert_eq!(redacted(url), shown);
    }
}
