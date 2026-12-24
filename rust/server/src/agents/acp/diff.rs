//! A change to a file as a unified diff, for agents that say what it was and what it is.

const CONTEXT: usize = 3;
/// Past this many pairs of lines the changed part is shown as wholly replaced.
const MAX_CELLS: usize = 4_000_000;

type Op<'a> = (char, &'a str);

fn ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<Op<'a>> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let mut out: Vec<Op<'_>> = a[..start].iter().map(|l| (' ', *l)).collect();
    if x.len() * y.len() > MAX_CELLS {
        out.extend(x.iter().map(|l| ('-', *l)));
        out.extend(y.iter().map(|l| ('+', *l)));
    } else {
        // The longest run of lines in common, from each pair of lines on.
        let wide = y.len() + 1;
        let mut common = vec![0u32; (x.len() + 1) * wide];
        for i in (0..x.len()).rev() {
            for j in (0..y.len()).rev() {
                common[i * wide + j] = if x[i] == y[j] { common[(i + 1) * wide + j + 1] + 1 } else { common[(i + 1) * wide + j].max(common[i * wide + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < x.len() || j < y.len() {
            if i < x.len() && j < y.len() && x[i] == y[j] {
                out.push((' ', x[i]));
                (i, j) = (i + 1, j + 1);
            } else if i < x.len() && (j >= y.len() || common[(i + 1) * wide + j] >= common[i * wide + j + 1]) {
                out.push(('-', x[i]));
                i += 1;
            } else {
                out.push(('+', y[j]));
                j += 1;
            }
        }
    }
    out.extend(a[a.len() - end..].iter().map(|l| (' ', *l)));
    out
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() { vec![] } else { text.strip_suffix('\n').unwrap_or(text).split('\n').collect() }
}

pub fn unified_diff(before: &str, after: &str) -> String {
    let all = ops(&lines(before), &lines(after));
    let mut hunks: Vec<(usize, usize)> = vec![];
    for (k, _) in all.iter().enumerate().filter(|(_, op)| op.0 != ' ') {
        let (from, to) = (k.saturating_sub(CONTEXT), all.len().min(k + CONTEXT + 1));
        match hunks.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => hunks.push((from, to)),
        }
    }
    let count = |of: &[Op<'_>], not: char| of.iter().filter(|op| op.0 != not).count();
    let mut out = String::new();
    for (from, to) in hunks {
        let part = &all[from..to];
        let side = |not: char| {
            let (before, lines) = (count(&all[..from], not), count(part, not));
            format!("{},{lines}", if lines == 0 { before } else { before + 1 })
        };
        out += &format!("@@ -{} +{} @@\n", side('+'), side('-'));
        part.iter().for_each(|(t, line)| out += &format!("{t}{line}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_has_a_hunk_for_each_change() {
        assert_eq!(unified_diff("", "a\nb\n"), "@@ -0,0 +1,2 @@\n+a\n+b\n");
        assert_eq!(unified_diff("same\n", "same\n"), "");
        assert_eq!(unified_diff("one\ntwo\n", "one\n2\n"), "@@ -1,2 +1,2 @@\n one\n-two\n+2\n");
        let before: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
        let mut after = before.clone();
        after[4] = "five".into();
        after.push("21".into());
        let want = "@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n@@ -18,3 +18,4 @@\n 18\n 19\n 20\n+21\n";
        assert_eq!(unified_diff(&before.join("\n"), &after.join("\n")), want);
    }
}
