//! Binding one form field to one model property.
//!
//! React binds a field by writing its name in a string and reflecting on the
//! entity at runtime. Rust has no reflection, so a field here carries two
//! closures instead: one that reads the property off the entity's `View`, and
//! one that writes staged text onto the property off the transaction's
//! `Mutable`. The consumer writes both, so the compiler checks that the property
//! exists and that the value has the right type — the things reflection gets
//! wrong at runtime.

use std::sync::Arc;

use ankurah::error::MutationError;
use ankurah::model::Mutable;
use ankurah::property::value::{YrsString, LWW};
use ankurah::property::PropertyError;
use ankurah::{Model, View};

use crate::overlay::FieldKey;

/// Reads the text a field displays off the entity.
type ReadLens<M> = Arc<dyn Fn(&<M as Model>::View) -> String + Send + Sync>;

/// Writes staged text onto the property, inside an open transaction.
type WriteLens<M> = Arc<dyn Fn(&<M as Model>::Mutable, &str) -> Result<(), MutationError> + Send + Sync>;

/// A model a form can be built over.
///
/// The requirements are Leptos's, not this crate's: a form keeps its entity in a
/// signal and its bindings in a stored value, and both demand that what they
/// hold is thread-safe and outlives the scope. Every model the ankurah derive
/// produces already satisfies all of it — this trait exists so the rest of the
/// crate can say `M: FormModel` instead of repeating the same clauses on every
/// struct, impl and component.
///
/// The two associated types restate `Model`'s, which is what carries the bounds
/// to callers: a plain `where Self::View: Clone` on a trait is not elaborated
/// into `M: FormModel`, but a bound written on an associated type declaration
/// is. Nothing ever names `FormView` or `FormMutable` directly; write
/// `M::View` and `M::Mutable` as usual.
pub trait FormModel: Model<View = Self::FormView, Mutable = Self::FormMutable> + 'static {
    /// Always `Self::View`. See the note above.
    type FormView: View + Clone + Send + Sync + 'static;
    /// Always `Self::Mutable`. See the note above.
    type FormMutable: Mutable + 'static;
}

impl<M> FormModel for M
where
    M: Model + 'static,
    M::View: Clone + Send + Sync + 'static,
    M::Mutable: 'static,
{
    type FormView = M::View;
    type FormMutable = M::Mutable;
}

/// How a property accepts staged text.
///
/// A form stages every edit as a `String`, because that is what an `<input>`
/// yields. Which ankurah call puts that string onto the property depends on the
/// property's active type: a text CRDT takes `replace`, a last-writer-wins
/// register takes `set`. React-forms picks between them by asking, at runtime,
/// whether the property object has a `replace` method. Rust decides the same
/// question at compile time: the property's type selects the impl below, so a
/// write closure written as `|m, text| m.topic().stage_text(text)` calls
/// `replace` or `set` according to how the model declared `topic`, and the
/// consumer never names either one.
pub trait TextProperty {
    /// Put `text` onto this property, inside the transaction the property came
    /// from.
    fn stage_text(&self, text: &str) -> Result<(), MutationError>;
}

/// A text CRDT takes the whole string, and ankurah diffs it into the document.
///
/// The generic parameter is the type the property projects to when read; every
/// projection of a text CRDT is written the same way, so all of them are covered
/// here.
impl<Projected> TextProperty for YrsString<Projected> {
    fn stage_text(&self, text: &str) -> Result<(), MutationError> { self.replace(text) }
}

/// A required string register takes the string as given, empty included.
impl TextProperty for LWW<String> {
    fn stage_text(&self, text: &str) -> Result<(), MutationError> { Ok(self.set(&text.to_owned())?) }
}

/// An optional string register reads empty text as "no value".
///
/// DELIBERATE SEMANTIC CHOICE, not boilerplate: this impl cannot round-trip
/// `Some("")`. Clearing the input writes `None`, so a model that means something
/// by an empty-but-present string loses that distinction through this impl. It
/// is here because it matches what both reference points already do — react-forms
/// normalizes `""` to `null` before every write, and the Leptos consumer's room
/// topic maps empty input to `None` by hand — and because an optional string in
/// a form almost always means "the user may leave this blank". A model that
/// needs `Some("")` must write its own closure calling `set` directly rather
/// than going through `stage_text`. See the README's rough edges.
impl TextProperty for LWW<Option<String>> {
    fn stage_text(&self, text: &str) -> Result<(), MutationError> {
        let value = if text.is_empty() { None } else { Some(text.to_owned()) };
        Ok(self.set(&value)?)
    }
}

/// How a property's read value becomes the text a field displays.
///
/// The mirror of [`TextProperty`], for the read closure. It exists so both
/// common shapes of ankurah string getter — `Result<String, _>` for a required
/// property, `Result<Option<String>, _>` for an optional one — reach a field the
/// same way, without the consumer spelling out `.ok().flatten().unwrap_or_default()`
/// at every binding.
pub trait FieldText {
    /// The text to display for this property right now.
    ///
    /// DELIBERATE SEMANTIC CHOICE: a property that fails to read displays as
    /// empty text, and the failure is not reported anywhere. This matches
    /// react-forms, whose display value is `view[name] ?? ""`. It is defensible
    /// for a *display* lens — a property with no readable value has no text to
    /// show — but it does mean a deserialization failure looks exactly like an
    /// empty field. A consumer that needs to tell them apart writes its own read
    /// closure and renders the error itself.
    ///
    /// The field stays editable and savable on top of that, which is the point:
    /// it shows `""`, what the user types is compared against `""` to decide
    /// whether it is dirty, and a save writes the typed text straight over the
    /// property that would not read. So a property holding something undecodable
    /// can be typed back into shape from the form. A field nobody touches is
    /// never part of a save, so an unreadable value nobody has edited is left
    /// exactly as it is.
    fn field_text(self) -> String;
}

impl FieldText for Result<String, PropertyError> {
    fn field_text(self) -> String { self.unwrap_or_default() }
}

impl FieldText for Result<Option<String>, PropertyError> {
    fn field_text(self) -> String { self.ok().flatten().unwrap_or_default() }
}

/// One field of a form: a name, a way to read it, and a way to write it.
///
/// The name is what the overlay stages under and what a field component is
/// pointed at. The two closures are the whole binding — nothing else about the
/// property is recorded, which is deliberate: when ankurah grows property
/// metadata (ankurah#289), a generated field list can be substituted for a
/// hand-written one without any component or form API changing, because
/// components only ever name a field by its key.
pub struct TextField<M: Model> {
    key: FieldKey,
    read: ReadLens<M>,
    write: WriteLens<M>,
}

impl<M: Model> TextField<M> {
    /// Bind `key` to a property.
    ///
    /// ```ignore
    /// TextField::new(
    ///     "topic",
    ///     |view: &RoomView| view.topic().field_text(),
    ///     |mutable, text| mutable.topic().stage_text(text),
    /// )
    /// ```
    ///
    /// The two closures must address the same property. Nothing checks that
    /// they do — it is the one thing this binding cannot verify, and the reason
    /// they are written adjacent to each other in one call.
    ///
    /// The read closure names the view type, and that is what tells the compiler
    /// which model this field belongs to. It takes `&V` with `V: View<Model = M>`
    /// rather than the shorter-looking `&M::View`, because a projection cannot be
    /// run backwards: from `M::View == RoomView` there is no way to recover
    /// `M == Room`, and every write closure would then need its parameter
    /// annotated by hand. Going through `View::Model` runs the other way, so
    /// annotating the read closure alone settles the whole binding.
    pub fn new<V, R, W>(key: FieldKey, read: R, write: W) -> Self
    where
        M: Model<View = V>,
        V: View<Model = M>,
        R: Fn(&V) -> String + Send + Sync + 'static,
        W: Fn(&M::Mutable, &str) -> Result<(), MutationError> + Send + Sync + 'static,
    {
        Self { key, read: Arc::new(read), write: Arc::new(write) }
    }

    /// The name this field stages under.
    pub fn key(&self) -> FieldKey { self.key }

    /// What the entity currently says this field holds.
    ///
    /// Reading a property through an ankurah `View` registers the entity as a
    /// dependency of whatever Leptos scope is running, so calling this inside a
    /// view or an effect is what makes the field follow remote updates. There is
    /// no separate subscription to set up.
    pub fn live(&self, view: &M::View) -> String { (self.read)(view) }

    /// Write `text` onto the property, inside an open transaction.
    ///
    /// The counterpart to [`live`](Self::live), and public for the same reason:
    /// a consumer writing its own save against the same field list needs both
    /// halves of the binding.
    pub fn apply(&self, mutable: &M::Mutable, text: &str) -> Result<(), MutationError> { (self.write)(mutable, text) }
}

/// Cloning a field clones two `Arc`s; the closures are shared, not duplicated.
///
/// Hand-written rather than derived because `derive(Clone)` would demand
/// `M: Clone`, and `M` is a model type that is never cloned here — only its
/// associated `View` and `Mutable` are ever touched.
impl<M: Model> Clone for TextField<M> {
    fn clone(&self) -> Self { Self { key: self.key, read: self.read.clone(), write: self.write.clone() } }
}

impl<M: Model> std::fmt::Debug for TextField<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("TextField").field("key", &self.key).finish() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_required_property_displays_its_value() {
        assert_eq!(Ok("sorting".to_owned()).field_text(), "sorting");
    }

    #[test]
    fn an_optional_property_displays_nothing_when_unset() {
        assert_eq!(Ok(Some("sorting".to_owned())).field_text(), "sorting");
        assert_eq!(Ok(None::<String>).field_text(), "");
    }

    #[test]
    fn a_property_that_will_not_read_displays_as_empty() {
        // The documented deviation, pinned so it cannot change silently: a read
        // failure is indistinguishable from an empty field, exactly as in
        // react-forms, whose display value is `view[name] ?? ""`.
        let missing: Result<String, PropertyError> = Err(PropertyError::Missing);
        assert_eq!(missing.field_text(), "");

        let undecodable: Result<Option<String>, PropertyError> =
            Err(PropertyError::InvalidValue { value: "7".into(), ty: "String".into() });
        assert_eq!(undecodable.field_text(), "");
    }
}
