//! What a unified diff says, by file and by line.

/// What became of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Change {
    Added,
    Deleted,
    Renamed,
    #[default]
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Where a stretch of the file begins (`@@ … @@`).
    Hunk,
    Both,
    Old,
    New,
    /// Something git says of the lines, as that the file has no newline at its end.
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub side: Side,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// What it was called before it was renamed.
    pub from: Option<String>,
    pub change: Change,
    pub binary: bool,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
}

/// Git quotes a path with bytes it doesn't print.
fn path_of(said: &str) -> String {
    let bare = said.split('\t').next().unwrap_or(said);
    let Some(quoted) = bare.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return bare.strip_prefix("a/").or_else(|| bare.strip_prefix("b/")).unwrap_or(bare).to_owned();
    };
    let (mut out, bytes) = (Vec::new(), quoted.as_bytes());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let octal = bytes.get(i + 1..i + 4).filter(|d| d.iter().all(u8::is_ascii_digit)).and_then(|d| std::str::from_utf8(d).ok());
        if let Some(byte) = octal.and_then(|d| u8::from_str_radix(d, 8).ok()) {
            out.push(byte);
            i += 4;
            continue;
        }
        out.push(match bytes[i + 1] {
            b'n' => b'\n',
            b't' => b'\t',
            other => other,
        });
        i += 2;
    }
    let whole = String::from_utf8_lossy(&out).into_owned();
    whole.strip_prefix("a/").or_else(|| whole.strip_prefix("b/")).unwrap_or(&whole).to_owned()
}

/// Where a hunk begins in the old file and in the new, and how many lines of each it holds.
fn hunk(said: &str) -> Option<[u32; 4]> {
    let mut parts = said.strip_prefix("@@ -")?.split([' ', '+']);
    let pair = |part: Option<&str>| {
        let (at, count) = part?.split_once(',').map_or((part?, "1"), |(a, b)| (a, b));
        Some((at.parse().ok()?, count.parse().ok()?))
    };
    let (old, olds) = pair(parts.next())?;
    let (new, news) = pair(parts.find(|p| !p.is_empty()))?;
    Some([old, olds, new, news])
}

/// The files of `patch`, in its order.
pub fn parse(patch: &str) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    // The lines to come in each file, and what is left of the hunk: a line that looks like a header may be one of its own.
    let (mut at, mut left) = ([0_u32; 2], [0_u32; 2]);
    for line in patch.split_terminator('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if left != [0, 0]
            && let Some(file) = files.last_mut()
        {
            let (side, text) = match line.as_bytes().first() {
                Some(b'+') => (Side::New, &line[1..]),
                Some(b'-') => (Side::Old, &line[1..]),
                Some(b'\\') => {
                    file.lines.push(Line { side: Side::Note, old: None, new: None, text: line[1..].trim().to_owned() });
                    continue;
                }
                Some(b' ') => (Side::Both, &line[1..]),
                _ => (Side::Both, line),
            };
            let (old, new) = (side != Side::New, side != Side::Old);
            file.lines.push(Line { side, old: old.then_some(at[0]), new: new.then_some(at[1]), text: text.to_owned() });
            file.added += usize::from(side == Side::New);
            file.removed += usize::from(side == Side::Old);
            for (i, moves) in [old, new].into_iter().enumerate() {
                at[i] += u32::from(moves);
                left[i] = left[i].saturating_sub(u32::from(moves));
            }
            continue;
        }
        if let Some(both) = line.strip_prefix("diff --git ") {
            // The names of a file of no lines are only here. They are the same but where `rename` says so.
            let quoted = both.find(" \"b/").map(|i| &both[i + 1..]);
            let name = quoted.or_else(|| both.split_once(" b/").map(|(_, b)| b)).unwrap_or(both);
            files.push(File { path: path_of(name), ..File::default() });
            continue;
        }
        if files.is_empty() || (line.starts_with("--- ") && files.last().is_some_and(|f| !f.lines.is_empty())) {
            // A patch without git's own headers.
            if !line.starts_with("--- ") {
                continue;
            }
            files.push(File::default());
        }
        let Some(file) = files.last_mut() else { continue };
        if let Some([old, olds, new, news]) = hunk(line) {
            (at, left) = ([old, new], [olds, news]);
            file.lines.push(Line { side: Side::Hunk, old: None, new: None, text: line.to_owned() });
        } else if let Some(p) = line.strip_prefix("--- ") {
            if p == "/dev/null" {
                file.change = Change::Added
            } else if file.path.is_empty() {
                file.path = path_of(p)
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            if p == "/dev/null" { file.change = Change::Deleted } else { file.path = path_of(p) }
        } else if line.starts_with("new file mode") {
            file.change = Change::Added;
        } else if line.starts_with("deleted file mode") {
            file.change = Change::Deleted;
        } else if let Some(p) = line.strip_prefix("rename from ") {
            (file.change, file.from) = (Change::Renamed, Some(path_of(p)));
        } else if let Some(p) = line.strip_prefix("rename to ") {
            file.path = path_of(p);
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
        } else if let Some(note) = line.strip_prefix('\\') {
            file.lines.push(Line { side: Side::Note, old: None, new: None, text: note.trim().to_owned() });
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_told_by_file_and_line() {
        let patch = "diff --git a/one.rs b/one.rs\nindex 1..2 100644\n--- a/one.rs\n+++ b/one.rs\n@@ -3,3 +3,4 @@ fn one() {\n same\n--- gone\n+++ came\n+more\n end\n\\ No newline at end of file\n\
                     diff --git a/old b/new name\nsimilarity index 100%\nrename from old\nrename to new name\n\
                     diff --git a/pic.png b/pic.png\nnew file mode 100644\nBinary files /dev/null and b/pic.png differ\n\
                     diff --git \"a/caf\\303\\251\" \"b/caf\\303\\251\"\ndeleted file mode 100644\n--- \"a/caf\\303\\251\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
        let files = parse(patch);
        let said: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.change, f.added, f.removed, f.binary)).collect();
        assert_eq!(
            said,
            [
                ("one.rs", Change::Modified, 2, 1, false),
                ("new name", Change::Renamed, 0, 0, false),
                ("pic.png", Change::Added, 0, 0, true),
                ("café", Change::Deleted, 0, 1, false),
            ]
        );
        assert_eq!(files[1].from.as_deref(), Some("old"));
        let lines: Vec<_> = files[0].lines.iter().map(|l| (l.side, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            lines[1..],
            [
                (Side::Both, Some(3), Some(3), "same"),
                (Side::Old, Some(4), None, "-- gone"),
                (Side::New, None, Some(4), "++ came"),
                (Side::New, None, Some(5), "more"),
                (Side::Both, Some(5), Some(6), "end"),
                (Side::Note, None, None, "No newline at end of file"),
            ]
        );
    }
}
