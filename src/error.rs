//! What a form reports when a save does not land.

use std::fmt;
use std::sync::Arc;

use crate::overlay::FieldKey;

/// Which step of the save failed.
///
/// Non-exhaustive on purpose. Ankurah 0.9 reports most failures as a message
/// with no machine-readable detail; when the structured errors currently on an
/// unmerged branch land, this enum grows the distinctions they make, and callers
/// that already match with a `_` arm keep compiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaveErrorKind {
    /// The form has no entity to write to. Nothing was attempted.
    NoEntity,
    /// A save was already in flight, so this one did not start. Nothing was
    /// attempted, and the running save still owns the form's error slot — this
    /// error is returned to the caller and never displayed.
    Busy,
    /// Ankurah's policy refused to open the entity for writing, so no staged
    /// value was applied.
    AccessDenied,
    /// A staged value could not be written onto its property. The form knows
    /// which field this was, so [`SaveError::field`] is populated.
    Write,
    /// The transaction was refused at commit. Nothing was written.
    Commit,
}

/// A save failure, in the shape a form needs to render it.
///
/// The message is the only thing ankurah 0.9 reliably gives us, so this type
/// exposes behaviour rather than data: read it through [`message`](Self::message),
/// [`field`](Self::field) and [`kind`](Self::kind), and reach the underlying
/// ankurah error through the standard [`std::error::Error::source`]. When
/// ankurah's structured errors land, richer accessors can be added and `kind`
/// can grow variants without moving anything that already exists.
#[derive(Debug, Clone)]
pub struct SaveError {
    kind: SaveErrorKind,
    message: String,
    field: Option<FieldKey>,
    /// The ankurah error underneath, when there was one. Held behind an `Arc`
    /// because ankurah's error types are not `Clone` and a form's error lives in
    /// a Leptos signal, which hands out clones.
    source: Option<Arc<dyn std::error::Error + Send + Sync>>,
}

impl SaveError {
    /// Build an error from an ankurah error raised during the save.
    ///
    /// Public because [`StagedForm::save`](crate::StagedForm::save) hands this
    /// type back: a consumer that wraps the save, or writes its own against the
    /// same form, needs to report failures in the same shape its components
    /// already render.
    pub fn from_source(kind: SaveErrorKind, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self { kind, message: source.to_string(), field: None, source: Some(Arc::new(source)) }
    }

    /// Build an error the form raised on its own, with no ankurah error behind it.
    pub fn plain(kind: SaveErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), field: None, source: None }
    }

    /// Attribute this error to the field the form was writing when it happened.
    pub fn on_field(mut self, field: FieldKey) -> Self {
        self.field = Some(field);
        self
    }

    /// Which step failed.
    pub fn kind(&self) -> SaveErrorKind { self.kind }

    /// What to show the user.
    pub fn message(&self) -> &str { &self.message }

    /// The field this failure belongs to, when the form can tell.
    ///
    /// A failed property write names its field, because the form knows which
    /// one it was applying. A refused commit does not: ankurah 0.9 reports it as
    /// a message with no field in it, and guessing from that message would put
    /// an error marker on a field at random.
    pub fn field(&self) -> Option<FieldKey> { self.field }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.field {
            Some(field) => write!(f, "{}: {}", field, self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|e| &**e as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Underlying;
    impl fmt::Display for Underlying {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("peer rejected transaction") }
    }
    impl std::error::Error for Underlying {}

    #[test]
    fn an_ankurah_error_supplies_the_message_and_stays_reachable() {
        let err = SaveError::from_source(SaveErrorKind::Commit, Underlying);
        assert_eq!(err.message(), "peer rejected transaction");
        assert_eq!(err.kind(), SaveErrorKind::Commit);
        assert!(std::error::Error::source(&err).is_some(), "the ankurah error is reachable");
    }

    #[test]
    fn a_commit_failure_names_no_field() {
        let err = SaveError::from_source(SaveErrorKind::Commit, Underlying);
        assert_eq!(err.field(), None);
        assert_eq!(err.to_string(), "peer rejected transaction");
    }

    #[test]
    fn a_write_failure_names_the_field_it_was_applying() {
        let err = SaveError::from_source(SaveErrorKind::Write, Underlying).on_field("topic");
        assert_eq!(err.field(), Some("topic"));
        assert_eq!(err.to_string(), "topic: peer rejected transaction");
    }

    #[test]
    fn a_form_raised_error_has_no_ankurah_error_under_it() {
        let err = SaveError::plain(SaveErrorKind::NoEntity, "no entity to save");
        assert!(std::error::Error::source(&err).is_none());
        assert_eq!(err.message(), "no entity to save");
    }
}
