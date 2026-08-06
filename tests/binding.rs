//! Binding fields to a real derived model.
//!
//! The thing under test is the dispatch: react-forms asks a property object at
//! runtime whether it has a `replace` method, and this crate answers the same
//! question at compile time instead. So the test that matters is whether
//! `stage_text` and `field_text` *resolve* against every property shape a model
//! can declare — a text CRDT, an optional last-writer-wins register, a required
//! one — with the field's closures written identically for all three.
//!
//! It also compiles a transcription of the README's example, so the API the
//! documented usage rests on cannot change without a failure here. The two
//! copies are kept in step by hand — nothing includes one in the other, and the
//! `#[component]` wrapper the README shows is not compiled anywhere.
//!
//! Not tested here: a save reaching storage. That needs a node, a storage engine
//! and a Leptos reactive owner, and so does anything that would drive
//! `StagedForm`'s signals; see the README's rough edges.

use ankurah::{Context, Model};
use ankurah_leptos_forms::{CancelButton, FieldText, SaveButton, StagedForm, TextField, TextInput, TextProperty};
use leptos::prelude::*;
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
/// Note what is *not* written here: no turbofish, and no type on the write
/// closure's parameter. Annotating the read closure with the view type is
/// enough to settle the model, the mutable type and the property types for the
/// whole binding.
fn room_fields() -> Vec<TextField<Room>> {
    vec![
        TextField::new("name", |v: &RoomView| v.name().field_text(), |m, text| m.name().stage_text(text)),
        TextField::new("topic", |v: &RoomView| v.topic().field_text(), |m, text| m.topic().stage_text(text)),
        TextField::new("slug", |v: &RoomView| v.slug().field_text(), |m, text| m.slug().stage_text(text)),
    ]
}

#[test]
fn a_field_binds_the_same_way_to_a_text_crdt_and_to_either_register() {
    let keys: Vec<_> = room_fields().iter().map(TextField::key).collect();
    assert_eq!(keys, ["name", "topic", "slug"]);
}

/// A copy of the README's example, compiled.
///
/// Never called — building a form allocates in the Leptos arena and installs an
/// effect, so running it needs a reactive owner this test has no reason to start.
/// Compiling it is what is wanted: it pins the API shapes this usage rests on —
/// that a component accepts the form by value in as many places as a view needs,
/// and that naming the model once lets every field's closures infer — so the
/// crate cannot change out from under them without a build failure here.
///
/// What it does not do is check the README. The copy is transcribed by hand and
/// nothing ties the two, so the README can drift from this and this will still
/// build; only a person editing one and then the other keeps them in step.
#[allow(dead_code)]
fn readme_example(ctx: Context, room: RwSignal<Option<RoomView>>) -> impl IntoView {
    let form = StagedForm::new(
        ctx,
        room.into(),
        [
            TextField::new("name", |v: &RoomView| v.name().field_text(), |m, text| m.name().stage_text(text)),
            TextField::new("topic", |v: &RoomView| v.topic().field_text(), |m, text| m.topic().stage_text(text)),
        ],
    );

    view! {
        <div class="roomHeader" on:click=move |_| { form.container_clicked(); }>
            <TextInput form=form field="name" label="Name" />
            <TextInput form=form field="topic" label="Topic" placeholder="Add a topic…" />
            <Show when=move || form.editing()>
                <CancelButton form=form />
                <SaveButton form=form />
            </Show>
            {move || form.error().map(|failed| view! { <p class="formError" role="alert">{failed.message().to_owned()}</p> })}
        </div>
    }
}
