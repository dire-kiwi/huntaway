//! Versions, ordered as semver has it (and then by their build).

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
    build: String,
}

fn number(s: &str) -> Option<u64> {
    let plain = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    plain.then(|| s.parse().ok())?
}
fn words(s: &str) -> Option<Vec<String>> {
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    s.split('.').all(word).then(|| s.split('.').map(str::to_owned).collect())
}

impl Version {
    pub fn read(text: &str) -> Option<Self> {
        let (text, build) = text.split_once('+').map_or((text, None), |(a, b)| (a, Some(b)));
        let (core, pre) = text.split_once('-').map_or((text, None), |(a, b)| (a, Some(b)));
        let core: Vec<u64> = core.split('.').map(number).collect::<Option<_>>()?;
        Some(Self { core: core.try_into().ok()?, pre: pre.map_or(Some(vec![]), words)?, build: build.map_or(Some(vec![]), words)?.join(".") })
    }
    /// With spaces around it, or a `v` before it.
    pub fn loose(text: &str) -> Option<Self> {
        Self::read(text.trim().trim_start_matches('v'))
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        if self.build.is_empty() { Ok(()) } else { write!(f, "+{}", self.build) }
    }
}

fn word_order(a: &str, b: &str) -> Ordering {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match (digits(a), digits(b)) {
        (true, true) => {
            let [x, y] = [a, b].map(|s| s.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y)).then_with(|| a.cmp(b))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}
impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let pre = || match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => {
                let differ = self.pre.iter().zip(&other.pre).map(|(a, b)| word_order(a, b)).find(|o| o.is_ne());
                differ.unwrap_or_else(|| self.pre.len().cmp(&other.pre.len()))
            }
        };
        self.core.cmp(&other.core).then_with(pre).then_with(|| self.build.cmp(&other.build))
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// How a version that is written down somewhere compares to one: nothing when it isn't one.
fn against(text: Option<&str>, than: &Version) -> Option<Ordering> {
    text.and_then(Version::read).map(|v| v.cmp(than))
}
pub fn same(text: &str, than: &Version) -> bool {
    against(Some(text), than) == Some(Ordering::Equal)
}
pub fn newer(text: Option<&str>, than: &Version) -> bool {
    against(text, than) == Some(Ordering::Greater)
}
pub fn older(text: Option<&str>, than: &Version) -> bool {
    against(text, than) == Some(Ordering::Less)
}
