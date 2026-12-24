//! The HTML pages an agent shows in its thread: `html_preview` looks at one in the headless browser, `html_render` keeps it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use regex::bytes::Regex as Bytes;
use serde_json::{Value, json};

use super::cdp::{Done, Page, text};
use super::{page, scratch};
use crate::app::App;
use crate::mcp::{Told, board_content, text_content};
use crate::platform::text::{clip, secs};
use crate::tasks::attachments;

const MAX_IMAGE: u64 = 5 << 20;
const COLUMN: i64 = 760;
const MAX_MESSAGES: usize = 60;
/// How much of a tall page its picture shows.
const TALLEST: i64 = 4000;
const SHOWN: &str =
    "The user sees the page in your thread, in place of this call. Don't mention, point to or describe it in your reply: add only what it doesn't already say.";

/// What the page is looked at in, as the thread would show it; `{{page}}` is where it goes, as an attribute's text.
const FRAME: &str = include_str!("preview.html");
const FRAME_CSP: &str = "frame-src 'none'";
/// Where the frame is served, to this page only: nothing is asked of the network.
const ADDRESS: &str = "https://preview.huntaway.invalid/";
/// Waits for the page to load, say its height and settle, then says what it said.
const SETTLE_AND_READ: &str = "new Promise((done)=>{const res=(settled)=>done({settled,height:window.iaHeight??0,console:window.iaConsole??[]});\
    const late=setTimeout(()=>res(false),10000);const settle=()=>{const tries=Date.now()+2000;\
    const wait=()=>(window.iaHeight!==undefined||Date.now()>tries?requestAnimationFrame(()=>requestAnimationFrame(()=>setTimeout(()=>(clearTimeout(late),res(true)),200))):setTimeout(wait,50));\
    wait()};if(document.readyState==='complete')settle();else addEventListener('load',settle,{once:true})})";

static CSS: LazyLock<Regex> = LazyLock::new(|| {
    let source = r#"(?i)<!--(?s:.*?)(?:-->|$)|<style\b[^>]*(?:>|$)((?s:.*?))(?:</style\s*>|$)|\sstyle\s*=\s*(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$)|([^\s>]+))"#;
    Regex::new(source).expect("the pattern reads")
});
static HEIGHT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)[sld]?vh").expect("the pattern reads"));

/// The first height of the page's styles that follows the viewport's.
pub fn viewport_height(html: &str) -> Option<&str> {
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    CSS.captures_iter(html).filter_map(|c| (1..=4).find_map(|n| c.get(n))).find_map(|css| {
        let css = css.as_str();
        let stands_alone = |m: &regex::Match<'_>| {
            let before = css[..m.start()].chars().next_back();
            let after = css[m.end()..].chars().next();
            !before.is_some_and(|c| in_word(c) || ".+/".contains(c)) && !after.is_some_and(|c| in_word(c) || c == '-')
        };
        HEIGHT.find_iter(css).find(stands_alone).map(|m| m.as_str())
    })
}

static LOCAL_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    let ending = r"\.(?:png|jpg|jpeg|gif|webp|avif|svg|bmp|ico)";
    let quoted = ['"', '\'', '`'].map(|q| format!(r"{q}(/(?:[^/{q}\r\n][^{q}\r\n]*?)?{ending}){q}"));
    let source = format!(r#"(?i){}|url\(\s*(/(?:[^/\s"'`()][^\s"'`()]*?)?{ending})\s*\)"#, quoted.join("|"));
    Regex::new(&source).expect("the pattern reads")
});
const LONGEST_PATH: usize = 4096;
/// Where the page names an image of this computer's.
fn local_images(html: &str) -> Vec<(Range<usize>, &str)> {
    let named = LOCAL_IMAGE.captures_iter(html).filter_map(|c| (1..=4).find_map(|n| c.get(n)));
    named.filter(|m| m.len() <= LONGEST_PATH).map(|m| (m.range(), m.as_str())).collect()
}

static SVG: LazyLock<Bytes> = LazyLock::new(|| {
    let before = r"(?:\s+|<\?.*?\?>|<!--.*?-->|(?i:<!doctype)[^>\[]*(?:\[.*?\])?\s*>)*";
    Bytes::new(&format!(r"(?s-u)\A{before}<svg[\s/>]")).expect("the pattern reads")
});
/// Whether it starts as an image does, whatever its name says.
fn is_image(bytes: &[u8]) -> bool {
    let starts = [b"\x89PNG".as_slice(), b"\xff\xd8\xff", b"GIF8", b"\0\0\x01\0"];
    let at = |from: usize, what: &[u8]| bytes.get(from..).is_some_and(|b| b.starts_with(what));
    starts.iter().any(|s| bytes.starts_with(s))
        || (at(0, b"BM") && at(6, b"\0\0\0\0"))
        || (at(0, b"RIFF") && at(8, b"WEBP"))
        || [b"ftypavif", b"ftypavis", b"ftypmif1"].iter().any(|b| at(4, *b))
        || SVG.is_match(&bytes[..bytes.len().min(4096)])
}

#[expect(clippy::cast_precision_loss, reason = "to one decimal")]
fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
}
/// The image as an address that has all of it; none for what isn't one.
fn read_image(path: &str) -> Result<Option<String>, String> {
    let Ok(about) = std::fs::metadata(path) else { return Ok(None) };
    if !about.is_file() {
        return Ok(None);
    }
    if about.len() > MAX_IMAGE {
        return Err(format!("{path} is {}; each image may be at most {}.", mib(about.len()), mib(MAX_IMAGE)));
    }
    let bytes = std::fs::read(path).unwrap_or_default();
    let ending = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    let mime = match ending.as_str() {
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        _ => attachments::mime(path),
    };
    Ok(is_image(&bytes).then(|| format!("data:{mime};base64,{}", STANDARD.encode(&bytes))))
}

/// A page with its images put in, and those that couldn't be.
#[derive(Debug)]
pub struct Prepared {
    pub html: String,
    pub missing: Vec<String>,
}
pub fn prepare(html: &str) -> Result<Prepared, String> {
    if let Some(unit) = viewport_height(html) {
        return Err(format!(
            "The page uses a viewport height unit ({unit}). Its frame grows to fit the page, so a size that follows the viewport grows it again and again: let the content set the height, or use fixed pixel heights."
        ));
    }
    let (mut read, mut missing, mut page, mut from) = (HashMap::new(), vec![], String::new(), 0);
    for (at, path) in local_images(html) {
        if !read.contains_key(path) {
            let image = read_image(path)?;
            if image.is_none() {
                missing.push(path.to_owned());
            }
            read.insert(path, image);
        }
        if let Some(Some(image)) = read.get(path) {
            page.push_str(&html[from..at.start]);
            page.push_str(image);
            from = at.end;
        }
        if page.len() > attachments::MAX_BYTES {
            break;
        }
    }
    page.push_str(&html[from..]);
    if page.len() > attachments::MAX_BYTES {
        let (size, most) = (mib(page.len() as u64), mib(attachments::MAX_BYTES as u64));
        return Err(format!("With its images put in, the page is {size}; the most is {most}. Use smaller images."));
    }
    Ok(Prepared { html: page, missing })
}

struct Preview {
    height: i64,
    shot: i64,
    png: String,
    console: Vec<String>,
    late: bool,
}
/// Serves the frame, and nothing else, to the page.
async fn answering(page: &Page, body: &str, dialogs: &mut Vec<String>) {
    let mut events = page.events();
    while let Some(e) = events.next().await {
        if e.method == "Fetch.requestPaused" {
            let id = &e.params["requestId"];
            if e.params["request"]["url"] == ADDRESS {
                let headers = json!([
                    {"name": "Content-Type", "value": "text/html; charset=utf-8"},
                    {"name": "Content-Security-Policy", "value": FRAME_CSP},
                ]);
                page.tell("Fetch.fulfillRequest", &json!({"requestId": id, "responseCode": 200, "responseHeaders": headers, "body": body}));
            } else {
                page.tell("Fetch.failRequest", &json!({"requestId": id, "errorReason": "BlockedByClient"}));
            }
        } else if e.method == "Page.javascriptDialogOpening" {
            dialogs.push(format!("[warning] A dialog was dismissed ({}: {}).", text(&e.params, "type"), text(&e.params, "message")));
            page.tell("Page.handleJavaScriptDialog", &json!({"accept": false}));
        }
    }
    std::future::pending::<()>().await;
}
fn console_line(entry: &Value) -> Option<String> {
    Some(clip(&format!("[{}] {}", entry[0].as_str()?, entry[1].as_str()?), 600))
}
async fn look(page: &Page, html: &str, width: i64) -> Done<Preview> {
    let escaped = html.replace('&', "&amp;").replace('"', "&quot;");
    let body = STANDARD.encode(FRAME.replacen("{{page}}", &escaped, 1));
    let mut dialogs = vec![];
    let looking = async {
        page.send("Emulation.setDeviceMetricsOverride", json!({"width": width, "height": 720, "deviceScaleFactor": 1, "mobile": false})).await?;
        page.send("Emulation.setDefaultBackgroundColorOverride", json!({"color": {"r": 11, "g": 11, "b": 14, "a": 1}})).await?;
        page.send("Fetch.enable", json!({"patterns": [{"urlPattern": format!("{ADDRESS}*"), "requestStage": "Request"}]})).await?;
        page::navigate(page, ADDRESS).await?;
        let asked = json!({"expression": SETTLE_AND_READ, "awaitPromise": true, "returnByValue": true});
        let mut said = page.send_within("Runtime.evaluate", asked, secs(15)).await?["result"]["value"].take();
        #[expect(clippy::cast_possible_truncation, reason = "a page's height")]
        let height = said["height"].as_f64().map_or(0, |h| h.ceil() as i64).max(0);
        let shot = height.clamp(1, TALLEST);
        let clip = json!({"x": 0, "y": 0, "width": width, "height": shot, "scale": 1});
        let picture = page.send_within("Page.captureScreenshot", json!({"format": "png", "captureBeyondViewport": true, "clip": clip}), secs(20)).await?;
        let console = said["console"].take().as_array().into_iter().flatten().filter_map(console_line).collect();
        Done::Ok(Preview { height, shot, png: text(&picture, "data").into(), console, late: said["settled"] == false })
    };
    let mut done = tokio::select! {
        done = looking => done,
        () = answering(page, &body, &mut dialogs) => Err("the browser closed".into()),
    }?;
    done.console.extend(dialogs);
    done.console.truncate(MAX_MESSAGES);
    Ok(done)
}
fn says(p: &Preview, width: i64, missing: &[String]) -> String {
    let mut lines = vec![format!("Width {width}px; the page is {}px tall at this width (the frame's height).", p.height)];
    if p.height > p.shot {
        lines[0].push_str(&format!(" The screenshot shows its first {}px.", p.shot));
    }
    if p.late {
        lines.push("The page hadn't finished loading after 10 seconds: the screenshot is of it then.".into());
    }
    if !missing.is_empty() {
        lines.push(format!("These images couldn't be read as images, so they aren't in the page: {}", missing.join(", ")));
    }
    lines.push(if p.console.is_empty() { "Nothing in the console.".into() } else { format!("Console:\n{}", p.console.join("\n")) });
    lines.join("\n")
}

fn file_name(title: &str) -> String {
    let mut name = String::new();
    for c in title.trim().chars() {
        if c.is_ascii_alphanumeric() || "._-".contains(c) {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name.trim_start_matches(['-', '.']).trim_end_matches('-').chars().take(80).collect();
    format!("{}.html", if name.is_empty() { "page" } else { &name })
}

async fn preview(app: &App, args: &Value) -> Result<Value, String> {
    let width = args["width"].as_i64().unwrap_or(COLUMN).clamp(240, 1600);
    let page = prepare(args["html"].as_str().unwrap_or_default())?;
    let shown = scratch(app, async |p: &Page| look(p, &page.html, width).await).await.map_err(|why| format!("The preview failed: {why}"))?;
    let said = says(&shown, width, &page.missing);
    Ok(json!({"content": [{"type": "image", "data": shown.png, "mimeType": "image/png"}, {"type": "text", "text": said}]}))
}
fn render(app: &App, args: &Value) -> Result<Value, String> {
    let page = prepare(args["html"].as_str().unwrap_or_default())?;
    if !page.missing.is_empty() {
        let missing = page.missing.join(", ");
        return Err(format!("These local images couldn't be read as images: {missing}. Give absolute paths to image files, or leave them out."));
    }
    let name = file_name(args["title"].as_str().unwrap_or_default());
    let kept = attachments::save(app, &name, page.html.as_bytes()).map_err(|e| e.text())?;
    Ok(text_content(format!("{SHOWN}\n(Kept as {}.)", Path::new(&kept.path).display()), false))
}
pub async fn run(app: &App, tool: &str, args: &Value) -> Told<Value> {
    let done = if tool == "html_preview" { preview(app, args).await } else { render(app, args) };
    Ok(board_content(done.unwrap_or_else(|why| text_content(why, true))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_that_follow_the_viewport_are_found_in_css_only() {
        let found = |html| viewport_height(html);
        assert_eq!(found("<style>.a{height:100vh}</style>"), Some("100vh"));
        assert_eq!(found("<style media=all>a{min-height: calc(50.5dvh - 2px)}"), Some("50.5dvh"));
        assert_eq!(found("<div style='height:.5svh'>"), Some(".5svh"));
        assert_eq!(found("<div style=height:10vh>"), Some("10vh"));
        assert_eq!(found("<p>Use 100vh</p><script>const a = '100vh'</script>"), None);
        assert_eq!(found("<!-- <style>a{height:1vh}</style> -->"), None);
        assert_eq!(found("<style>.a10vh{} a{b:url(x/10vh)} .h{--a:10vh-x}</style>"), None);
    }

    #[test]
    fn local_images_are_named_in_quotes_or_as_a_url() {
        let html = r#"<img src="/a b/c.png"><img src='//cdn/x.png'>`/d.svg` url( /e.webp ) "/f.png?x" "/.gif" "https://a/b.png""#;
        assert_eq!(local_images(html).iter().map(|(_, p)| *p).collect::<Vec<_>>(), ["/a b/c.png", "/d.svg", "/e.webp", "/.gif"]);
    }

    #[test]
    fn an_image_is_known_by_its_bytes() {
        assert!(is_image(b"\x89PNG\r\n") && is_image(b"RIFF1234WEBPVP8 ") && is_image(b"1234ftypavif") && is_image(b"BM1234\0\0\0\0"));
        assert!(is_image(b"<?xml version='1.0'?>\n<!-- a --><!DOCTYPE svg [<!ENTITY a 'b'>]>\n<svg xmlns=''>"));
        assert!(!is_image(b"<html><svg>") && !is_image(b"root:x:0:0") && !is_image(b""));
    }

    #[test]
    fn images_are_put_in_the_page() {
        let dir = std::env::temp_dir().join(crate::platform::text::uuid());
        std::fs::create_dir_all(&dir).unwrap();
        let (png, not, big) = (dir.join("a.png"), dir.join("b.png"), dir.join("c.png"));
        std::fs::write(&png, b"\x89PNG").unwrap();
        std::fs::write(&not, b"text").unwrap();
        std::fs::File::create(&big).unwrap().set_len(MAX_IMAGE + 1).unwrap();
        let (png, not, big) = (png.display(), not.display(), big.display());
        let done = prepare(&format!("<img src=\"{png}\">é<img src='{not}'><b style='a:url({png})'>")).unwrap();
        assert_eq!(done.html, format!("<img src=\"data:image/png;base64,iVBORw==\">é<img src='{not}'><b style='a:url(data:image/png;base64,iVBORw==)'>"));
        assert_eq!(done.missing, [not.to_string()]);
        assert_eq!(prepare(&format!("'{big}'")).unwrap_err(), format!("{big} is 5.0 MiB; each image may be at most 5.0 MiB."));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_page_is_kept_by_its_title() {
        assert_eq!(file_name(" Sales: Q3 / Q4 (draft) "), "Sales-Q3-Q4-draft.html");
        assert_eq!(file_name("..."), "page.html");
        assert_eq!(file_name(&"é".repeat(9)), "page.html");
    }
}
