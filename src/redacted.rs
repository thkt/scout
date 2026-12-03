use std::fmt;

#[derive(Clone)]
pub(crate) struct Redacted(Box<str>);

impl Redacted {
    pub(crate) fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.len() == value.len() {
            Some(Self(value.into_boxed_str()))
        } else {
            Some(Self(trimmed.into()))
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

    #[test]
    fn debug_is_redacted() {
        let secret = Redacted::new("super-secret").expect("static literal is non-empty");
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
    }

    #[test]
    fn new_rejects_empty_input() {
        assert!(Redacted::new("").is_none());
    }

    #[test]
    fn new_rejects_whitespace_only_input() {
        assert!(Redacted::new("   ").is_none());
        assert!(Redacted::new("\t\n").is_none());
    }

    #[test]
    fn new_trims_surrounding_whitespace() {
        let secret = Redacted::new("  abc  ").expect("non-empty after trim");
        assert_eq!(secret.expose(), "abc");
    }
}
