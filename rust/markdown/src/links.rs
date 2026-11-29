//! What a link in Markdown opens (apps/web/src/components/task/thread/DocLink.tsx, docLinks.ts): a document of the
//! board opens in the board, and one shown as its URL shows the document's slug instead.

/// A document's path on the board, from its `/docs/` on, with its slug and version (`None`: its latest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPath {
    pub path: String,
    pub slug: String,
    pub version: Option<u64>,
}

/// The document `pathname` names, from its first `/docs/<profile>/d/<slug>` on.
fn doc_path_in(pathname: &str) -> Option<DocPath> {
    let mut from = 0;
    while let Some(found) = pathname[from..].find("/docs/") {
        let i = from + found;
        let path = &pathname[i..];
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        // [docs, profile, d, slug, rest…]
        if let (Some(_), Some(&"d"), Some(slug)) = (parts.get(1), parts.get(2), parts.get(3))
            && !slug.is_empty()
        {
            let rest = &parts[4..];
            let version = (rest.first() == Some(&"-")
                && rest.get(1) == Some(&"v")
                && rest.get(2).is_some_and(|n| {
                    (1..=15).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                }))
            .then(|| rest[2].parse().ok())
            .flatten();
            let slug = percent_decode(slug).unwrap_or_else(|| slug.to_string());
            return Some(DocPath {
                path: path.to_string(),
                slug,
                version,
            });
        }
        from = i + 1;
    }
    None
}

/// `decodeURIComponent`: `None` for a malformed escape.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The document a link points at, with its query and fragment, when it's this board's: relative, of `origin` (the
/// page's), or of the host's own address (an agent's links have 127.0.0.1). `None` for any other link.
pub fn board_doc_link(link: &str, origin: &str) -> Option<DocPath> {
    if link.is_empty() {
        return None;
    }
    let base = url::Url::parse(origin)
        .or_else(|_| url::Url::parse("http://localhost"))
        .ok()?;
    let url = base.join(link).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if !(local || url.origin() == base.origin()) || !url.path().starts_with("/docs/") {
        return None;
    }
    let doc = doc_path_in(url.path())?;
    let mut path = doc.path;
    if let Some(q) = url.query() {
        path += "?";
        path += q;
    }
    if let Some(f) = url.fragment() {
        path += "#";
        path += f;
    }
    Some(DocPath { path, ..doc })
}

/// Whether a link's text is its URL (what an autolink shows), which a document's link replaces with its slug.
pub fn shows_url(text: &str) -> bool {
    let t = text.trim();
    let rest = ["https://", "http://", "www.", "/docs/"]
        .iter()
        .find_map(|p| t.strip_prefix(p));
    rest.is_some_and(|r| !r.is_empty() && !r.chars().any(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    // docLinks.test.ts: "a message's link to a document is the board's when it's at the board's address or the host's
    // own".
    #[test]
    fn a_link_to_a_document_is_the_boards() {
        let origin = "https://board.example.com";
        let path = "/docs/p1/d/word-round-trip/";
        for link in [
            format!("http://127.0.0.1:7878{path}"),
            format!("https://board.example.com{path}"),
            format!("http://localhost:7878{path}"),
            path.to_string(),
        ] {
            let found = board_doc_link(&link, origin).unwrap_or_else(|| panic!("{link}"));
            assert_eq!(found.slug, "word-round-trip", "{link}");
            assert_eq!(found.path, path);
        }
        assert_eq!(
            board_doc_link(&format!("http://127.0.0.1:7878{path}-/v/3/p2#h"), origin),
            Some(DocPath {
                path: format!("{path}-/v/3/p2#h"),
                slug: "word-round-trip".into(),
                version: Some(3)
            })
        );
        for link in [
            "",
            "https://docs.example.com/docs/p1/d/x/",
            "http://127.0.0.1:7878/docs/p1",
            "http://127.0.0.1:7878/t/abc",
            "mailto:a@b.c",
        ] {
            assert_eq!(board_doc_link(link, origin), None, "{link}");
        }
    }

    #[test]
    fn a_link_shown_as_its_url() {
        assert!(shows_url("https://x.y/docs/p/d/a"));
        assert!(shows_url(" www.x.y "));
        assert!(shows_url("/docs/p1/d/a"));
        assert!(!shows_url("the plan"));
        assert!(!shows_url("https://"));
        assert!(!shows_url("https://a b"));
    }
}
