//! Staged-edit forms over Ankurah entities, for Leptos.
//!
//! # What this is for
//!
//! An Ankurah entity is live: a property read gives you what the entity says
//! right now, and a remote writer can change it while the user is looking at it.
//! That makes the obvious way to build an editable field wrong in two directions
//! at once. Commit on every keystroke and you fill the event log with garbage and
//! race every other writer. Copy the value into a local draft when editing starts
//! and you freeze the whole entity — every other field on the form stops showing
//! remote updates for as long as the user has the form open.
//!
//! A staged-edit form is the middle: the user's keystrokes go into an overlay,
//! and only fields that have an overlay entry stop tracking the entity. Every
//! other field keeps updating live. On save, one transaction writes only the
//! fields whose staged text still differs from the entity — so a form open on
//! five fields and edited on one cannot clobber the other four.
//!
//! # The rules
//!
//! - A field displays its staged text if the user typed into it, and the
//!   entity's live value otherwise.
//! - A field is dirty when it has staged text that still differs from the
//!   entity. Only dirty fields are written on save.
//! - When the entity catches up with staged text — the save landed, or another
//!   writer typed the same thing — that entry is dropped, and the field goes
//!   back to following the entity. A save retires the entries whose text it
//!   committed, and leaves anything the user typed while the commit was in
//!   flight staged and dirty.
//! - Pointing a form at a different entity — or at no entity — discards text
//!   typed into the previous one.
//! - Leaving edit mode discards staged text.
//!
//! # Reactivity
//!
//! There is none here, on purpose. Install `ReactiveGraphObserver` once at
//! startup and an Ankurah property read registers the entity as a dependency of
//! whatever Leptos scope is running. Reading a field in a view is the whole
//! subscription. This crate ports the staged-edit semantics and nothing else.
//!
//! # Shape
//!
//! [`StagedForm`] is the handle; it is `Copy`, like a Leptos signal. Each
//! [`TextField`] binds one key to one property with a read closure and a write
//! closure. [`TextInput`] and [`TextArea`] render a bound field. See the README
//! for a worked example and the rough edges.

mod error;
mod field;
mod form;
mod mode;
mod overlay;
mod state;

pub mod components;

pub use error::{SaveError, SaveErrorKind};
pub use field::{FieldText, FormModel, TextField, TextProperty};
pub use form::StagedForm;
pub use mode::{EditTrigger, FormMode};
pub use overlay::{FieldKey, Overlay};
pub use state::FormState;

pub use components::{CancelButton, SaveButton, TextArea, TextInput};
