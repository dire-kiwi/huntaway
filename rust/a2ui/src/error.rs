//! The errors of the macros and the builder: `@a2ui/web_core`'s error classes the TypeScript throws, and the
//! `TypeError`s of coercion and of a macro's own checks.

use std::fmt;

/// An error, by the TypeScript class it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum A2uiError {
    /// A `TypeError`: an argument that doesn't coerce, an unknown or missing one, a bad return value.
    Type(String),
    /// `A2uiValidationError`.
    Validation(String),
    /// `MacroProtocolError` (an `A2uiValidationError`): a version mismatch, a reserved or invalid name.
    Protocol(String),
    /// `A2uiCatalogError`.
    Catalog(String),
    /// `A2uiRecursionError` (an `A2uiValidationError`).
    Recursion(String),
}

impl A2uiError {
    pub fn message(&self) -> &str {
        match self {
            A2uiError::Type(m)
            | A2uiError::Validation(m)
            | A2uiError::Protocol(m)
            | A2uiError::Catalog(m)
            | A2uiError::Recursion(m) => m,
        }
    }

    /// Whether it is an `A2uiValidationError` (or one of its subclasses).
    pub fn is_validation(&self) -> bool {
        matches!(
            self,
            A2uiError::Validation(_) | A2uiError::Protocol(_) | A2uiError::Recursion(_)
        )
    }

    /// The TypeScript class's name: `TypeError`, `A2uiValidationError`, `MacroProtocolError`, `A2uiCatalogError` or
    /// `A2uiRecursionError`.
    pub fn class(&self) -> &'static str {
        match self {
            A2uiError::Type(_) => "TypeError",
            A2uiError::Validation(_) => "A2uiValidationError",
            A2uiError::Protocol(_) => "MacroProtocolError",
            A2uiError::Catalog(_) => "A2uiCatalogError",
            A2uiError::Recursion(_) => "A2uiRecursionError",
        }
    }
}

impl fmt::Display for A2uiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for A2uiError {}

pub(crate) fn type_error(m: impl Into<String>) -> A2uiError {
    A2uiError::Type(m.into())
}
