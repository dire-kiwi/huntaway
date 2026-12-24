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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_a_model_is() {
        assert!(is_claude("Opus") && is_claude("claude-opus-5-6") && !is_claude("gpt-6"));
        assert!(is_codex("gpt-6") && is_codex("o3") && is_codex("Sol") && !is_codex("opus") && !is_codex("other"));
    }
}
