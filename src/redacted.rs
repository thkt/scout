use std::fmt;

/// A secret value that hides its contents from `Debug` formatting.
/// Construction returns `None` for empty/whitespace input so callers
/// cannot store an effectively missing credential.
#[derive(Clone)]
pub(crate) struct Redacted(String);

impl Redacted {
    /// Construct a redacted secret. Returns `None` when `s` is empty or
    /// contains only whitespace; otherwise stores the trimmed value.
    pub(crate) fn new(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Self(trimmed.to_owned()))
        }
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [T-RD001] Redacted value hides contents in Debug output
    #[test]
    fn debug_is_redacted() {
        let secret = Redacted::new("super-secret").expect("static literal is non-empty");
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
    }

    /// [T-RD002]
    #[test]
    fn new_rejects_empty_input() {
        assert!(Redacted::new("").is_none());
    }

    /// [T-RD003]
    #[test]
    fn new_rejects_whitespace_only_input() {
        assert!(Redacted::new("   ").is_none());
        assert!(Redacted::new("\t\n").is_none());
    }

    /// [T-RD004]
    #[test]
    fn new_trims_surrounding_whitespace() {
        let secret = Redacted::new("  abc  ").expect("non-empty after trim");
        assert_eq!(secret.expose(), "abc");
    }
}
