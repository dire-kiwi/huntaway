//! Whose a model is, by its name (`packages/shared/src/models.ts`).

pub const CODEX_ALIASES: &[&str] = &["sol", "astra", "terra", "luna"];

pub fn is_claude(model: &str) -> bool {
    let m = model.trim().to_lowercase();
    m.starts_with("claude") || ["fable", "opus", "sonnet", "haiku", "default", "opusplan"].contains(&m.as_str())
}

pub fn is_codex_alias(model: &str) -> bool {
    CODEX_ALIASES.contains(&model.trim().to_lowercase().as_str())
}
pub fn is_codex(model: &str) -> bool {
    let m = model.trim().to_lowercase();
    let o = m.strip_prefix('o').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    m.starts_with("gpt-") || m.starts_with("codex") || o || is_codex_alias(&m)
}

/// A Claude model's id as it is said (`claude-opus-4-8` is Opus 4.8); any other as it is.
pub fn model_name(id: &str) -> String {
    let name = || {
        let mut parts: Vec<&str> = id.strip_prefix("claude-")?.split('-').collect();
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if parts.len() > 2 && parts.last().is_some_and(|p| p.len() == 8 && digits(p)) {
            parts.pop();
        }
        let family = parts.first().filter(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_lowercase()))?;
        let version = &parts[1..];
        let fine = matches!(version, [major] if digits(major)) || matches!(version, [major, minor] if digits(major) && digits(minor) && minor.len() < 3);
        fine.then(|| format!("{}{} {}", family[..1].to_uppercase(), &family[1..], version.join(".")))
    };
    name().unwrap_or_else(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_said_by_its_name() {
        let names = ["claude-opus-4-8", "claude-sonnet-5", "claude-haiku-4-5-20251001", "gpt-6", "claude-x"].map(model_name);
        assert_eq!(names, ["Opus 4.8", "Sonnet 5", "Haiku 4.5", "gpt-6", "claude-x"]);
    }

    #[test]
    fn whose_a_model_is() {
        assert!(is_claude("Opus") && is_claude("claude-opus-5-6") && !is_claude("gpt-6"));
        assert!(is_codex("gpt-6") && is_codex("o3") && is_codex("Sol") && !is_codex("opus") && !is_codex("other"));
    }
}
