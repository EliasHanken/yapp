//! What's wrong with a manifest, one error per field.

use std::fmt;

use crate::Scope;

/// One problem with one field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    /// Where: a path such as `commands[2].name`, or empty for the whole file.
    pub field: String,
    /// What's wrong there.
    pub problem: Problem,
}

impl FieldError {
    /// An error at `field`.
    pub fn new(field: &str, problem: Problem) -> Self {
        Self {
            field: field.to_owned(),
            problem,
        }
    }
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.problem)
        } else {
            write!(f, "{}: {}", self.field, self.problem)
        }
    }
}

/// What can be wrong with a field. The text is written for the app's developer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("not valid TOML or JSON: {0}")]
    Syntax(String),
    #[error("the file is larger than {max} bytes")]
    FileTooLarge { max: usize },
    #[error("this server reads manifest format 1, not {0}")]
    UnsupportedFormat(i64),
    #[error("missing")]
    Missing,
    #[error("not a field a manifest can have")]
    UnknownField,
    #[error("must be {expected}")]
    WrongType { expected: &'static str },
    #[error("can't be empty")]
    Empty,
    #[error("at most {max} characters")]
    TooLong { max: usize },
    #[error("at most {max} entries")]
    TooMany { max: usize },
    #[error("must be one line without invisible, control or text-direction characters")]
    ControlCharacters,
    #[error("must be from {min} to {max}")]
    OutOfRange { min: i64, max: i64 },
    #[error("{0}")]
    Invalid(&'static str),
    #[error("not a semver version: {0}")]
    BadVersion(String),
    #[error("this server's host API {host} isn't in that range")]
    HostApiUnsupported { host: String },
    #[error("unknown scope {0:?}")]
    UnknownScope(String),
    #[error("unknown event {0:?}")]
    UnknownEvent(String),
    #[error("listed twice")]
    Duplicate,
    #[error("needs the {0} scope")]
    NeedsScope(Scope),
}

/// Everything wrong with a manifest, in the order the fields are read. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestErrors(Vec<FieldError>);

impl ManifestErrors {
    pub(crate) fn new(errors: Vec<FieldError>) -> Self {
        debug_assert!(!errors.is_empty());
        Self(errors)
    }

    pub(crate) fn one(field: &str, problem: Problem) -> Self {
        Self(vec![FieldError::new(field, problem)])
    }

    /// Each error, with its field.
    pub fn errors(&self) -> &[FieldError] {
        &self.0
    }
}

/// One line per error.
impl fmt::Display for ManifestErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ManifestErrors {}
