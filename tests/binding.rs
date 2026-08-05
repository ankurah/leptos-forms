//! Binding fields to a real derived model.
//!
//! The thing under test is the dispatch: react-forms asks a property object at
//! runtime whether it has a `replace` method, and this crate answers the same
//! question at compile time instead. So the test that matters is whether
//! `stage_text` and `field_text` *resolve* against every property shape a model
//! can declare — a text CRDT, an optional last-writer-wins register, a required
//! one — with the field's closures written identically for all three.
//!
//! Not tested here: a save reaching storage. That needs a node, a storage
//! engine and a Leptos reactive owner; see the README's rough edges.

use ankurah::Model;
use ankurah_leptos_forms::{FieldText, TextField, TextProperty};
use serde::{Deserialize, Serialize};

#[derive(Model, Debug, Serialize, Deserialize)]
pub struct Room {
    /// A bare `String` declares a text CRDT, which ankurah writes with
    /// `replace`.
    pub name: String,
    /// An `Option<String>` declares a last-writer-wins register, which ankurah
    /// writes with `set` — and which the form's empty-text-is-`None` rule
    /// applies to.
    pub topic: Option<String>,
    /// A register over a required string: written with `set`, and empty text
    /// stays empty text.
    #[active_type(LWW)]
    pub slug: String,
}

/// Every shape binds with the same two closures, and neither one names `replace`
/// or `set`. If ankurah's property types ever stop agreeing on that, this stops
/// compiling — which is the point.
///
/// The turbofish is load-bearing. Annotating only the read closure fixes
/// `M::View`, and a projection cannot be run backwards to recover `M`, so the
/// write closure's parameter would have no type. Naming the model once fixes
/// both. In real code the model is usually already named on the `StagedForm`,
/// and the fields infer from it.
fn room_fields() -> Vec<TextField<Room>> {
    vec![
        TextField::<Room>::new("name", |v: &RoomView| v.name().field_text(), |m, text| m.name().stage_text(text)),
        TextField::<Room>::new("topic", |v: &RoomView| v.topic().field_text(), |m, text| m.topic().stage_text(text)),
        TextField::<Room>::new("slug", |v: &RoomView| v.slug().field_text(), |m, text| m.slug().stage_text(text)),
    ]
}

#[test]
fn a_field_binds_the_same_way_to_a_text_crdt_and_to_either_register() {
    let keys: Vec<_> = room_fields().iter().map(TextField::key).collect();
    assert_eq!(keys, ["name", "topic", "slug"]);
}

#[test]
fn the_declared_order_is_the_order_a_save_would_write_in() {
    // A form writes its fields in the order they were declared, so the list a
    // caller wrote down is the list that reaches the transaction.
    let fields = room_fields();
    assert_eq!(fields.first().map(TextField::key), Some("name"));
    assert_eq!(fields.last().map(TextField::key), Some("slug"));
}
