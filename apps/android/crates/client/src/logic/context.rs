//! How full an agent's context is (apps/web/src/components/task/Context.tsx).

use super::kanban::time_ago;
use crate::model::Context;

/// A count of tokens in a few letters: `950`, `9.5k`, `120k`, `1.2M`.
pub fn tokens(n: u64) -> String {
    let trimmed = |x: f64, places: usize| {
        let said = format!("{x:.places$}");
        if said.contains('.') { said.trim_end_matches('0').trim_end_matches('.').to_owned() } else { said }
    };
    let n = n as f64;
    if n < 1000.0 {
        trimmed(n, 0)
    } else if n < 1e6 {
        format!("{}k", trimmed(n / 1000.0, usize::from(n < 10_000.0)))
    } else {
        format!("{}M", trimmed(n / 1e6, 1))
    }
}

pub fn percent(n: u64, of: u64) -> String {
    let p = n as f64 / of.max(1) as f64 * 100.0;
    if p > 0.0 && p < 1.0 { "<1%".into() } else { format!("{}%", p.round()) }
}

/// What fills the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Used,
    Free,
    /// Kept free: the session compacts when it fills up to here.
    Buffer,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Self::Used => "Used",
            Self::Free => "Free space",
            Self::Buffer => "Autocompact buffer",
        }
    }
}

impl Context {
    pub fn parts(&self) -> Vec<(Part, u64)> {
        let mut all = vec![(Part::Used, self.tokens)];
        if let Some(max) = self.max_tokens.filter(|max| *max > 0) {
            let buffer = self.compact_at.map_or(0, |at| max.saturating_sub(at));
            all.push((Part::Free, max.saturating_sub(self.tokens + buffer)));
            all.extend((buffer > 0).then_some((Part::Buffer, buffer)));
        }
        all
    }

    pub fn nearly_full(&self) -> bool {
        self.compact_at.or(self.max_tokens).filter(|limit| *limit > 0).is_some_and(|limit| self.tokens as f64 >= limit as f64 * 0.85)
    }

    pub fn title(&self, now: i64) -> String {
        let first = match self.max_tokens {
            Some(max) => format!("Context: {} of {} tokens ({})", tokens(self.tokens), tokens(max), percent(self.tokens, max)),
            None => format!("Context: {} tokens", tokens(self.tokens)),
        };
        let compacts = self.compact_at.map_or_else(String::new, |at| format!("\nCompacts at {}", tokens(at)));
        format!("{first}{compacts}\nUpdated {}", time_ago(&self.updated_at, now))
    }
}

/// The daily log before the one at `path` (`memory/2026-12-24.md`).
pub fn day_before(path: &str) -> Option<String> {
    let day: jiff::civil::Date = path.strip_prefix("memory/")?.strip_suffix(".md")?.parse().ok()?;
    Some(format!("memory/{}.md", day.yesterday().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_shares_are_short() {
        assert_eq!([999, 1000, 9540, 120_400, 1_200_000, 2_000_000].map(tokens), ["999", "1k", "9.5k", "120k", "1.2M", "2M"]);
        assert_eq!([percent(1, 1000), percent(0, 10), percent(86, 100)], ["<1%", "0%", "86%"]);
    }

    #[test]
    fn the_window_is_used_free_and_kept_for_compacting() {
        let ctx = Context { tokens: 150, max_tokens: Some(200), compact_at: Some(170), ..Context::default() };
        assert_eq!(ctx.parts(), [(Part::Used, 150), (Part::Free, 20), (Part::Buffer, 30)]);
        assert!(ctx.nearly_full());
        assert_eq!(Context { tokens: 5, ..Context::default() }.parts(), [(Part::Used, 5)]);
    }

    #[test]
    fn the_log_before_todays_is_yesterdays() {
        assert_eq!(day_before("memory/2027-01-01.md").as_deref(), Some("memory/2026-12-31.md"));
        assert_eq!(day_before("MEMORY.md"), None);
    }
}
