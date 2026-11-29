//! A unified diff of a file's text before and after an edit (apps/server/src/agents/acp/diff.ts), as Codex reports a
//! file change (`fileChange`'s `diff`): ACP's `diff` tool content gives the whole old and new text. Its hunks have three
//! lines of context. A line-by-line longest common subsequence, which for files too large for that is one hunk
//! replacing the whole text.

const CONTEXT: usize = 3;
/// The most cells the subsequence's table may have (old lines × new lines).
const MAX_CELLS: usize = 4_000_000;

fn lines_of(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return vec![];
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

#[derive(Clone, Copy, PartialEq)]
enum T {
    Same,
    Del,
    Add,
}

fn ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(T, &'a str)> {
    let mut start = 0;
    while start < a.len() && start < b.len() && a[start] == b[start] {
        start += 1;
    }
    let mut end = 0;
    while end < a.len() - start
        && end < b.len() - start
        && a[a.len() - 1 - end] == b[b.len() - 1 - end]
    {
        end += 1;
    }
    let x = &a[start..a.len() - end];
    let y = &b[start..b.len() - end];
    let mut out: Vec<(T, &str)> = a[..start].iter().map(|l| (T::Same, *l)).collect();
    let tail = a[a.len() - end..].iter().map(|l| (T::Same, *l));
    if x.len().saturating_mul(y.len()) > MAX_CELLS {
        out.extend(x.iter().map(|l| (T::Del, *l)));
        out.extend(y.iter().map(|l| (T::Add, *l)));
        out.extend(tail);
        return out;
    }
    let (n, m) = (x.len(), y.len());
    let w = m + 1;
    let mut table = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * w + j] = if x[i] == y[j] {
                table[(i + 1) * w + j + 1] + 1
            } else {
                table[(i + 1) * w + j].max(table[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && x[i] == y[j] {
            out.push((T::Same, x[i]));
            i += 1;
            j += 1;
        } else if i < n && (j >= m || table[(i + 1) * w + j] >= table[i * w + j + 1]) {
            out.push((T::Del, x[i]));
            i += 1;
        } else {
            out.push((T::Add, y[j]));
            j += 1;
        }
    }
    out.extend(tail);
    out
}

/// The unified diff (hunks only, no file header) from `before` to `after`; a new file's (`before` None) is all `+`
/// lines.
pub fn unified_diff(before: Option<&str>, after: &str) -> String {
    let a = lines_of(before.unwrap_or_default());
    let b = lines_of(after);
    let all = ops(&a, &b);
    let changed: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, (t, _))| *t != T::Same)
        .map(|(k, _)| k)
        .collect();
    if changed.is_empty() {
        return String::new();
    }
    // Hunks: runs of changes with their context, those closer than twice the context merged.
    let mut hunks: Vec<(usize, usize)> = vec![];
    for k in changed {
        let from = k.saturating_sub(CONTEXT);
        let to = all.len().min(k + CONTEXT + 1);
        match hunks.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => hunks.push((from, to)),
        }
    }
    let mut out: Vec<String> = vec![];
    let (mut old_at, mut new_at, mut k) = (1usize, 1usize, 0usize);
    let advance = |k: usize, old_at: &mut usize, new_at: &mut usize| {
        let t = all[k].0;
        if t != T::Add {
            *old_at += 1;
        }
        if t != T::Del {
            *new_at += 1;
        }
    };
    for (from, to) in hunks {
        while k < from {
            advance(k, &mut old_at, &mut new_at);
            k += 1;
        }
        let body = &all[from..to];
        let old_count = body.iter().filter(|(t, _)| *t != T::Add).count();
        let new_count = body.iter().filter(|(t, _)| *t != T::Del).count();
        out.push(format!(
            "@@ -{},{old_count} +{},{new_count} @@",
            if old_count == 0 { old_at - 1 } else { old_at },
            if new_count == 0 { new_at - 1 } else { new_at },
        ));
        for (t, line) in body {
            let c = match t {
                T::Same => ' ',
                T::Del => '-',
                T::Add => '+',
            };
            out.push(format!("{c}{line}"));
        }
        while k < to {
            advance(k, &mut old_at, &mut new_at);
            k += 1;
        }
    }
    format!("{}\n", out.join("\n"))
}
