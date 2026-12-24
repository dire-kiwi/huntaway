//! What is left of the plans that logins are on (apps/web/src/components/ui/usageConfigs.ts and settings/Usage.tsx).

use super::analytics::{HOUR, MIN};
use super::board::epoch_ms;
use super::time::Zone;
use crate::Board;
use crate::model::{Config, Usage, UsageLimit};

/// From so much used on, another login is better for new work.
pub const WARN_AT: f64 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Warn,
    Out,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub level: Level,
    pub text: String,
}

/// `42m`, `3h 5m`, or the day; nothing for what isn't a time.
pub fn resets_in(iso: &str, now: i64, zone: &Zone) -> String {
    let Some(ms) = epoch_ms(iso).map(|at| at - now) else { return String::new() };
    match (ms + MIN - 1).div_euclid(MIN) {
        _ if ms <= 0 => "now".into(),
        min if min < 60 => format!("{min}m"),
        min if min < 24 * 60 && min % 60 == 0 => format!("{}h", min / 60),
        min if min < 24 * 60 => format!("{}h {}m", min / 60, min % 60),
        _ => zone.say_ms(now + ms, "%a %H:%M"),
    }
}

/// `resets in 42m`, `resets Sat 15:00`, `has reset`
pub fn resets(iso: &str, now: i64, zone: &Zone) -> String {
    match epoch_ms(iso).map(|at| at - now) {
        None => String::new(),
        Some(ms) if ms <= 0 => "has reset".into(),
        Some(ms) if ms < 24 * HOUR => format!("resets in {}", resets_in(iso, now, zone)),
        Some(_) => format!("resets {}", resets_in(iso, now, zone)),
    }
}

impl UsageLimit {
    pub fn left(&self) -> f64 {
        100.0 - self.percent.clamp(0.0, 100.0)
    }

    pub fn level(&self) -> Option<Level> {
        match self.percent {
            p if p >= 100.0 => Some(Level::Out),
            p if p >= WARN_AT => Some(Level::Warn),
            _ => None,
        }
    }

    /// What it is called in a narrow row.
    pub fn short(&self) -> &str {
        match self.id.as_str() {
            "session" => "Session",
            "weekly" => "Weekly",
            _ => self.label.rsplit(" · ").next().unwrap_or(&self.label),
        }
    }

    /// `Weekly: 62% used, 38% left · resets Sat 15:00 (Sat 26 Dec, 15:00)`
    pub fn said(&self, now: i64, zone: &Zone) -> String {
        let used = self.percent.clamp(0.0, 100.0).round();
        let when = self.resets_at.as_ref().map_or_else(String::new, |at| format!(" · {} ({})", resets(at, now, zone), zone.day_time(at)));
        let warn = if self.level() == Some(Level::Warn) { "\nOver 80%: pick another config for new work if you have one" } else { "" };
        format!("{}: {used}% used, {}% left{when}{warn}", self.label, 100.0 - used)
    }

    /// `Weekly: 38% left, resets Sat 15:00`
    pub fn left_said(&self, now: i64, zone: &Zone) -> String {
        let when = self.resets_at.as_ref().map_or_else(String::new, |at| format!(", {}", resets(at, now, zone)));
        format!("{}: {:.0}% left{when}", self.label, self.left())
    }
}

/// What to know before giving a login more work. Of a proxy's accounts, the one with the most left counts.
pub fn alert(u: &Usage, now: i64, zone: &Zone) -> Option<Alert> {
    let live = |at: &Option<String>| at.as_deref().is_none_or(|at| epoch_ms(at).is_some_and(|at| at > now));
    let when = |at: &Option<String>| at.as_deref().map_or_else(String::new, |at| format!(" · {}", resets(at, now, zone)));
    if u.out_until.is_some() && live(&u.out_until) {
        return Some(Alert { level: Level::Out, text: format!("Out of usage{}", when(&u.out_until)) });
    }
    let worst = |limits: &[UsageLimit]| limits.iter().filter(|l| live(&l.resets_at)).max_by(|a, b| a.percent.total_cmp(&b.percent)).cloned();
    let read: Vec<_> = u.accounts.iter().flatten().filter(|a| !a.limits.is_empty()).map(|a| worst(&a.limits)).collect();
    let worst = if read.is_empty() {
        worst(&u.limits)?
    } else {
        // One that nothing holds back has all of it left.
        read.into_iter().collect::<Option<Vec<_>>>()?.into_iter().min_by(|a, b| a.percent.total_cmp(&b.percent))?
    };
    let level = worst.level()?;
    let amount = if level == Level::Out { "used up".into() } else { format!("{}% used", worst.percent.round()) };
    Some(Alert { level, text: format!("{} {amount}{}", worst.label, when(&worst.resets_at)) })
}

/// The logins that the profile called `name` uses, of which what is left is looked at, with what that is.
pub fn of_profile<'a>(board: &'a Board, name: &str) -> Vec<(&'a Config, &'a Usage)> {
    let mine = |c: &Config| {
        board.profiles.iter().filter(|p| p.name == name && p.host_id == c.host_id).any(|p| {
            let projects = board.projects.iter().filter(|x| x.host_id == p.host_id && x.profile_id == p.id);
            p.claude_config_ids.contains(&c.id) || projects.filter_map(|x| x.claude_config_ids.as_ref()).any(|ids| ids.contains(&c.id))
        })
    };
    let mut all: Vec<_> = board
        .configs
        .iter()
        .filter(|c| c.show_usage && mine(c))
        .filter_map(|c| Some((c, board.usage.iter().find(|u| u.host_id == c.host_id && u.config_id == c.id)?)))
        .collect();
    all.sort_by(|a, b| super::query::by_name(&a.0.name, &b.0.name));
    all
}

/// The hosts with a login of which what is left is looked at.
pub fn hosts(board: &Board) -> Vec<String> {
    let mut all: Vec<String> = board.configs.iter().filter(|c| c.show_usage).map(|c| c.host_id.clone()).collect();
    all.sort();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UsageAccount;

    const NOW: i64 = 1_798_078_260_000;

    fn limit(label: &str, percent: f64, after: i64) -> UsageLimit {
        UsageLimit { label: label.into(), percent, resets_at: Some(super::super::board::iso(NOW + after)), ..UsageLimit::default() }
    }

    fn said(u: &Usage) -> Option<(Level, String)> {
        alert(u, NOW, &Zone::default()).map(|a| (a.level, a.text))
    }

    #[test]
    fn a_login_that_runs_low_is_told_of() {
        let of = |limits: Vec<UsageLimit>| Usage { limits, ..Usage::default() };
        assert_eq!(said(&of(vec![limit("Session", 79.0, HOUR), limit("Weekly", 10.0, HOUR)])), None);
        assert_eq!(said(&of(vec![limit("Session", 84.6, HOUR + 5 * MIN)])), Some((Level::Warn, "Session 85% used · resets in 1h 5m".into())));
        assert_eq!(said(&of(vec![limit("Session", 100.0, 48 * HOUR)])).unwrap().1, "Session used up · resets Sat 02:11");
        assert_eq!(said(&of(vec![limit("Session", 100.0, -1)])), None, "it has reset");
        let out = Usage { out_until: Some(super::super::board::iso(NOW + 30 * MIN)), ..Usage::default() };
        assert_eq!(said(&out), Some((Level::Out, "Out of usage · resets in 30m".into())));
    }

    #[test]
    fn a_proxy_has_what_its_best_account_has() {
        let account = |percent: f64| UsageAccount { name: "a".into(), limits: vec![limit("Weekly", percent, HOUR)], error: None };
        let of = |all: Vec<UsageAccount>| Usage { limits: vec![limit("Weekly", 99.0, HOUR)], accounts: Some(all), ..Usage::default() };
        assert_eq!(said(&of(vec![account(100.0), account(20.0)])), None);
        assert_eq!(said(&of(vec![account(100.0), account(90.0)])).unwrap().1, "Weekly 90% used · resets in 1h");
        assert_eq!(said(&of(vec![UsageAccount::default()])).unwrap().1, "Weekly 99% used · resets in 1h");
    }

    #[test]
    fn a_limit_says_what_is_left() {
        let l = limit("Weekly", 61.6, 3 * 24 * HOUR);
        assert_eq!(l.said(NOW, &Zone::default()), "Weekly: 62% used, 38% left · resets Sun 02:11 (Sun 27 Dec, 02:11)");
        assert_eq!(l.left_said(NOW, &Zone::default()), "Weekly: 38% left, resets Sun 02:11");
        assert_eq!(UsageLimit { label: "Weekly · Opus".into(), ..l }.short(), "Opus");
    }
}
