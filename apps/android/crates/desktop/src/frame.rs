//! Pages that need a browser. Rune draws no HTML, so a page is opened in the system's browser, in the frame that the web
//! board draws it in: its scripts run in a sandbox of their own, and reach no server (`pageDocument` in
//! apps/web/src/components/task/thread/htmlPage.tsx, htmlFrame.ts).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use huntaway_client::{CallError, Pending};
use rune::task;

use crate::state::State;

/// `FRAME_CSP` in packages/shared/src/misc.ts.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' data: blob: https://cdnjs.cloudflare.com \
https://cdn.jsdelivr.net https://unpkg.com; style-src 'unsafe-inline' data: https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com \
https://fonts.googleapis.com; font-src data: https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com https://fonts.gstatic.com; \
img-src data: blob:; media-src data: blob:; connect-src data: blob:; worker-src data: blob:; frame-src 'none'; form-action 'none'; base-uri 'none'; \
require-trusted-types-for 'script'";
/// The colours and fonts a page can use (`HTML_RENDER_THEME`), and its ground.
const STYLE: &str = r#":root{color-scheme:dark;--bg:#0b0b0e;--panel:#111116;--panel-2:#16161d;--raised:#1c1c25;--line:#24242e;--line-strong:#33333f;--fg:#e6e6ec;--heading:#f4f4f8;--muted:#9a9aab;--faint:#6b6b7b;--accent:#7c7cf8;--accent-bg:#1d1d3c;--ok:#6fd49a;--ok-bg:#173527;--warn:#f2c46b;--warn-bg:#3a2e14;--danger:#ff8f97;--danger-bg:#3d1c20;--info:#8fb8f5;--info-bg:#1b2a45;--chart-1:#7c7cf8;--chart-2:#2dd4bf;--chart-3:#fbbf24;--chart-4:#f472b6;--chart-5:#a3e635;--chart-6:#60a5fa;--radius:8px;--font-sans:"Inter",ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif;--font-mono:"JetBrains Mono",ui-monospace,"SFMono-Regular",Menlo,monospace}
html{background:transparent;color:var(--fg);font:14px/1.55 var(--font-sans);-webkit-font-smoothing:antialiased}body{margin:0;position:relative;display:flow-root}code,kbd,pre,samp{font-family:var(--font-mono)}"#;
/// Takes WebRTC away, which the policy doesn't cover, lets a page's own scripts and workers past the trusted types, and
/// hands a link that is clicked to the page around it, which opens it in a tab.
const INSIDE: &str = r##"(()=>{for(const n of["RTCPeerConnection","webkitRTCPeerConnection"])Reflect.deleteProperty(window,n);
window.trustedTypes?.createPolicy("default",{createHTML:(s)=>s,createScript:(s)=>s,createScriptURL:(s)=>s});
const blobs=new Map(),make=URL.createObjectURL.bind(URL),drop=URL.revokeObjectURL.bind(URL);
URL.createObjectURL=(o)=>{const u=make(o);if(o instanceof Blob)blobs.set(u,o);return u};URL.revokeObjectURL=(u)=>{blobs.delete(u);drop(u)};
const policy='self.trustedTypes?.createPolicy("default",{createHTML:(s)=>s,createScript:(s)=>s,createScriptURL:(s)=>s});',PageWorker=Worker;
window.Worker=class extends PageWorker{constructor(url,options){const h=String(url),m=options?.type==="module",b=m?undefined:blobs.get(h);
const own=b?make(b):!m&&/^data:/i.test(h)?h:null;
const script=`${policy}\nimportScripts(decodeURIComponent("${own===null?"":encodeURIComponent(own)}"));`;
super(own?make(new Blob([script],{type:"text/javascript"})):url,options)}};
const ask=(u)=>{try{parent.postMessage({iaOpen:new URL(u,document.baseURI).href},"*")}catch{}};
addEventListener("click",(e)=>{if(e.defaultPrevented)return;const a=e.target instanceof Element?e.target.closest("a[href], area[href]"):null;
const h=a?.getAttribute("href")?.trim()??"";if(!h||h.startsWith("#")||/^javascript:/i.test(h))return;e.preventDefault();ask(h)});
window.open=(u)=>{if(u)ask(String(u));return null}})()"##;
const AROUND: &str = r#"addEventListener("message",(e)=>{const u=e.source===document.querySelector("iframe").contentWindow?e.data?.iaOpen:null;
if(typeof u==="string"&&/^(https?|mailto):/i.test(u)&&navigator.userActivation?.isActive)window.open(u,"_blank","noopener,noreferrer")})"#;
/// How long a page that was opened stays in the folder.
const KEEP: Duration = Duration::from_secs(24 * 3600);

/// Whether a page is drawn in the board's look, or in its own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    Board,
    #[expect(dead_code, reason = "documents and mails, which come with their tabs")]
    Own,
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The page around `html`, that shows it in a sandbox over the whole tab.
fn whole(title: &str, html: &str, ground: Ground) -> String {
    let style = if ground == Ground::Board {
        format!("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><style>{STYLE}</style>")
    } else {
        String::new()
    };
    let page = format!("<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\"><script>{INSIDE}</script>{style}\n{html}");
    let back = if ground == Ground::Board { "#0b0b0e" } else { "#fff" };
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{}</title><style>html,body{{margin:0;height:100%;background:{back}}}iframe{{display:block;width:100%;height:100%;border:0}}</style>\
         <iframe sandbox=\"allow-scripts allow-forms\" referrerpolicy=\"no-referrer\" title=\"{0}\" srcdoc=\"{}\"></iframe><script>{AROUND}</script>",
        escaped(title),
        escaped(&page)
    )
}

/// The folder the pages go in, this person's alone.
fn folder() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("huntaway-pages-{}", std::process::id()));
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    match make.create(&dir) {
        Err(why) if why.kind() != std::io::ErrorKind::AlreadyExists => return Err(why),
        // Somebody else's folder of this name isn't used.
        _ if std::fs::symlink_metadata(&dir)?.is_dir() => {}
        _ => return Err(std::io::Error::other("the folder for pages isn't one")),
    }
    Ok(dir)
}

fn put(dir: &Path, name: &str, page: &str) -> std::io::Result<PathBuf> {
    for old in std::fs::read_dir(dir)?.flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|at| SystemTime::now().duration_since(at).ok());
        if age.is_some_and(|age| age > KEEP) {
            let _gone = std::fs::remove_file(old.path());
        }
    }
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' }).take(80).collect();
    let path = dir.join(format!("{safe}.html"));
    let mut file = std::fs::File::create(&path)?;
    file.write_all(page.as_bytes())?;
    Ok(path)
}

/// Opens `html` in the browser. `name` is a file's name: the same page opened again takes its place.
pub fn open(s: &mut State, name: &str, title: &str, html: &str, ground: Ground) {
    let (page, name) = (whole(title, html, ground), name.to_owned());
    let (tx, pending) = Pending::channel();
    let wake = s.wake();
    let started = task::spawn("page", move || {
        let put = folder().and_then(|dir| put(&dir, &name, &page));
        let _taken = tx.send(put.map_err(|why| CallError { tag: "Unavailable".into(), text: why.to_string() }));
        wake();
    });
    if let Err(why) = started {
        return s.say(format!("Couldn't open the page: {why}"));
    }
    s.when(pending, |s, put, tx| {
        let opened = put.map_err(|why| why.text).and_then(|path| tx.open_path(path).map_err(|why| why.to_string()));
        if let Err(why) = opened {
            s.say(format!("Couldn't open the page: {why}"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_stays_in_its_sandbox() {
        let page = whole("A \"plan\"", "<p title=\"x\">Hi</p></iframe><script>parent.evil()</script>", Ground::Board);
        assert!(page.contains("<title>A &quot;plan&quot;</title>") && page.contains("sandbox=\"allow-scripts allow-forms\""));
        assert_eq!(page.matches("</iframe>").count(), 1, "what the page says can't end its frame");
        assert!(!page.contains("<script>parent.evil()"));
        assert!(page.contains("connect-src data: blob:"));
    }

    #[test]
    fn pages_go_in_one_folder_by_their_names() {
        let dir = std::env::temp_dir().join(format!("huntaway-frame-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = put(&dir, "../../a b", "one").unwrap();
        assert_eq!((at.parent(), at.file_name().unwrap().to_str()), (Some(dir.as_path()), Some("------a-b.html")));
        put(&dir, "../../a b", "two").unwrap();
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "two");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
