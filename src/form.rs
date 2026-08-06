//! The form handle a Leptos component holds.
//!
//! This wraps the rules in `state.rs` in signals, keeps the field bindings, and
//! owns the one transaction a save opens. It deliberately has no subscription
//! machinery: once a consumer installs `ReactiveGraphObserver`, reading an
//! ankurah property registers the entity as a dependency of whatever Leptos
//! scope is running, so a field that reads its property in a view re-renders on
//! remote updates by itself.

use ankurah::proto::EntityId;
use ankurah::{Context, View};
use leptos::prelude::*;

use crate::error::{SaveError, SaveErrorKind};
use crate::field::{FormModel, TextField};
use crate::mode::{EditTrigger, FormMode};
use crate::overlay::FieldKey;
use crate::state::FormState;

/// What the form was built with, and never changes afterwards.
struct Binding<M: FormModel> {
    ctx: Context,
    view: Signal<Option<M::View>>,
    fields: Vec<TextField<M>>,
    trigger: EditTrigger,
}

/// What a save put on the wire, carried from before the transaction opened to
/// after the commit lands.
///
/// The user keeps typing while a commit is in flight — the controls stay live —
/// and may point the form at something else entirely, so the state the save
/// finds when it returns is not the state it left. This is what it wrote, to
/// know what it is entitled to retire.
struct Committed {
    entity: EntityId,
    fields: Vec<(FieldKey, String)>,
}

/// Refuse a field list that names one key twice.
///
/// Two bindings under one key are not two fields. A component asking for the key
/// is handed the first binding and can only ever show and stage that one, while
/// a save walks the whole list and puts the single typed value through every
/// duplicate's write closure — so one thing the user typed lands on two
/// different properties. Nothing downstream can tell that apart from a binding
/// somebody meant, so the form refuses to exist, in the same way and for the
/// same reason as naming a field that was never declared.
fn reject_duplicate_keys(keys: &[FieldKey]) {
    for (position, key) in keys.iter().enumerate() {
        assert!(!keys[..position].contains(key), "this form declares `{key}` twice — every field key must name one property");
    }
}

/// A form over one ankurah entity, staging edits until the user saves.
///
/// This exists so a Leptos app can let the user type into an entity without
/// committing a transaction per keystroke. Keystrokes land in an overlay held
/// here; the entity is written once, from one transaction, when the user saves.
/// Fields the user has not touched keep showing the entity live the whole time.
///
/// Build it in a component body — it installs a Leptos effect, which needs an
/// owner — and hand it to field components:
///
/// ```ignore
/// let form = StagedForm::new(ctx(), room.into(), [
///     TextField::new("topic", |v: &RoomView| v.topic().field_text(), |m, text| m.topic().stage_text(text)),
/// ]);
/// view! { <TextInput form=form field="topic" label="Topic"/> }
/// ```
///
/// Nothing above names the model: annotating each read closure with its view
/// type settles it, here and for every field.
///
/// `StagedForm` is `Copy`, like a Leptos signal, so it can be moved into as many
/// closures as the view needs.
pub struct StagedForm<M: FormModel> {
    binding: StoredValue<Binding<M>>,
    state: RwSignal<FormState>,
}

/// Hand-written so that `M` — a model type nobody ever clones — is not required
/// to be `Clone` or `Copy` itself. Both fields are Leptos handles, which are
/// `Copy` however large the value behind them is.
impl<M: FormModel> Clone for StagedForm<M> {
    fn clone(&self) -> Self { *self }
}
impl<M: FormModel> Copy for StagedForm<M> {}

impl<M: FormModel> StagedForm<M> {
    /// Bind a form to an entity and a list of fields.
    ///
    /// The entity arrives as a signal rather than a value so the form can follow
    /// a selection — pointing it at a different entity discards text typed into
    /// the previous one, which is the only safe thing to do with keystrokes that
    /// were meant for something else.
    ///
    /// Every field the form can ever save is declared here. Components name
    /// fields by key and never introduce new ones, so the save always writes a
    /// list the caller wrote down, in the order they wrote it.
    ///
    /// Defaults to [`FormMode::ReadWrite`] and [`EditTrigger::Field`]; use
    /// [`with_mode`](Self::with_mode) and [`with_edit_trigger`](Self::with_edit_trigger) to change
    /// them.
    ///
    /// # Panics
    /// If two fields are declared under one key, naming the key. A component
    /// asking for that key can only reach the first binding, while a save puts
    /// the one value the user typed through both write closures, onto two
    /// different properties — so the form refuses to be built.
    pub fn new(ctx: Context, view: Signal<Option<M::View>>, fields: impl IntoIterator<Item = TextField<M>>) -> Self {
        let fields: Vec<TextField<M>> = fields.into_iter().collect();
        reject_duplicate_keys(&fields.iter().map(TextField::key).collect::<Vec<_>>());

        let form = Self {
            binding: StoredValue::new(Binding { ctx, view, fields, trigger: EditTrigger::Field }),
            state: RwSignal::new(FormState::new(FormMode::ReadWrite)),
        };
        form.follow_entity();
        form
    }

    /// Set what the form lets the user do. Resets any staged text and any save
    /// error; keeps the form's entity binding, so a save landing afterwards
    /// still acknowledges against the right entity. (A whole-state reset here
    /// once dropped that binding, and a `with_mode` call after the entity had
    /// been followed left every later save unacknowledged — committed, but
    /// stuck in edit mode.)
    pub fn with_mode(self, mode: FormMode) -> Self {
        self.state.update(|state| state.set_mode(mode));
        self
    }

    /// Set what gesture starts editing.
    pub fn with_edit_trigger(self, trigger: EditTrigger) -> Self {
        self.binding.update_value(|b| b.trigger = trigger);
        self
    }

    // -- reacting to the entity ------------------------------------------------

    /// Watch the entity so staged text can be retired when the entity catches up
    /// with it, and discarded when the form is pointed somewhere else — at
    /// another entity, or at nothing.
    ///
    /// The effect reads every bound field, which is what subscribes it: an
    /// ankurah property read registers the entity's broadcast with the running
    /// Leptos scope, so any remote change to the entity re-runs this.
    fn follow_entity(&self) {
        let form = *self;
        Effect::new(move |_| {
            let Some(view) = form.entity().get() else {
                // The form now edits nothing, so the keystrokes have no target
                // and the failure has nothing to be about. Both go, along with
                // the record of which entity they belonged to — otherwise that
                // entity returning would look to `rebase` like a form that never
                // moved, and the stale text would win over the entity's own
                // values for as long as the form lived.
                let mut unbound = false;
                form.state.update_untracked(|s| unbound = s.unbind());
                if unbound {
                    form.state.notify();
                }
                return;
            };
            let id = view.id();
            let live = form.binding.with_value(|b| b.fields.iter().map(|f| (f.key(), f.live(&view))).collect::<Vec<_>>());

            // Decide and apply without notifying, then notify once if anything
            // actually moved. A remote change that touches no staged field must
            // not wake every field component for nothing.
            let (mut rebased, mut reconciled) = (false, false);
            form.state.update_untracked(|s| {
                rebased = s.rebase(id);
                reconciled = s.reconcile(&live);
            });
            if rebased || reconciled {
                form.state.notify();
            }
        });
    }

    // -- what the form is bound to ---------------------------------------------

    /// The entity this form edits.
    pub fn entity(&self) -> Signal<Option<M::View>> { self.binding.with_value(|b| b.view) }

    /// What gesture starts editing.
    pub fn edit_trigger(&self) -> EditTrigger { self.binding.with_value(|b| b.trigger) }

    /// What this form lets the user do.
    pub fn mode(&self) -> FormMode { self.state.with(FormState::mode) }

    /// The field bound to `key`.
    ///
    /// # Panics
    /// If no field with that key was declared, which is a wiring mistake: the
    /// key in a component does not match any key in the list passed to
    /// [`new`](Self::new).
    fn field(&self, key: FieldKey) -> TextField<M> {
        self.binding
            .with_value(|b| b.fields.iter().find(|f| f.key() == key).cloned())
            .unwrap_or_else(|| panic!("this form has no field named `{key}` — add it to the list passed to StagedForm::new"))
    }

    /// What the entity currently says this field holds.
    ///
    /// Registers the entity as a dependency of the running Leptos scope, so a
    /// caller inside a view re-renders when the entity changes.
    ///
    /// # Panics
    /// If `key` names no field declared on this form. The binding is looked up
    /// before the entity is consulted, so a misspelled key fails on the first
    /// render whether or not the form has an entity yet — a form still waiting
    /// for one would otherwise render the mistake quietly and only panic later,
    /// when the entity arrives.
    pub fn live(&self, key: FieldKey) -> String {
        let field = self.field(key);
        match self.entity().get() {
            Some(view) => field.live(&view),
            None => String::new(),
        }
    }

    /// The same, without registering a dependency — for event handlers, which
    /// want today's value and no subscription.
    fn live_untracked(&self, key: FieldKey) -> String { untrack(|| self.live(key)) }

    // -- what a field shows ----------------------------------------------------

    /// What this field should display: what the user typed if they typed
    /// anything, otherwise what the entity says.
    ///
    /// # Panics
    /// If `key` names no field declared on this form.
    pub fn displayed(&self, key: FieldKey) -> String {
        let live = self.live(key);
        self.state.with(|s| s.displayed(key, &live))
    }

    /// Whether this field has staged text that still differs from the entity —
    /// that is, whether a save would write it.
    ///
    /// # Panics
    /// If `key` names no field declared on this form.
    pub fn is_dirty(&self, key: FieldKey) -> bool {
        let live = self.live(key);
        self.state.with(|s| s.is_dirty(key, &live))
    }

    /// Whether any field would be written by a save.
    pub fn has_dirty(&self) -> bool {
        let Some(view) = self.entity().get() else { return false };
        let live = self.binding.with_value(|b| b.fields.iter().map(|f| (f.key(), f.live(&view))).collect::<Vec<_>>());
        self.state.with(|s| live.iter().any(|(key, value)| s.is_dirty(key, value)))
    }

    /// Whether the last failure was attributed to this field.
    pub fn field_failed(&self, key: FieldKey) -> bool { self.state.with(|s| s.field_failed(key)) }

    // -- edit mode -------------------------------------------------------------

    /// Whether the form is editing right now.
    pub fn editing(&self) -> bool { self.state.with(FormState::editing) }

    /// Whether an edit gesture could still do something. A control that offers
    /// to start editing uses this to decide whether to render at all.
    pub fn can_start_editing(&self) -> bool { self.state.with(FormState::can_start_editing) }

    /// Start editing. Returns whether the form actually entered edit mode, so a
    /// caller can run an on-start action — focusing an input, say — exactly once.
    pub fn start_editing(&self) -> bool {
        if !self.state.with_untracked(FormState::can_start_editing) {
            return false;
        }
        self.state.update(|s| {
            s.start_editing();
        });
        true
    }

    /// Stop editing and discard everything the user typed. Returns whether the
    /// form actually left edit mode.
    ///
    /// A form that was not editing is left entirely alone, subscribers included:
    /// a cancel button on a read-only form, or a second click on one already
    /// displaying, must not re-render every field for nothing.
    pub fn stop_editing(&self) -> bool {
        let mut stopped = false;
        self.state.update_untracked(|s| stopped = s.stop_editing());
        if stopped {
            self.state.notify();
        }
        stopped
    }

    /// A click landed on a bound field. Starts editing if the form's trigger
    /// says clicks on fields do that.
    pub fn field_clicked(&self) -> bool { self.edit_trigger().field_click_starts_editing() && self.start_editing() }

    /// A click landed on the form's container, away from any field. Starts
    /// editing only under [`EditTrigger::Form`]. Wire it to whatever element
    /// wraps the form.
    pub fn container_clicked(&self) -> bool { self.edit_trigger().container_click_starts_editing() && self.start_editing() }

    // -- saving ----------------------------------------------------------------

    /// Whether a save is in flight.
    pub fn saving(&self) -> bool { self.state.with(FormState::saving) }

    /// How the last save failed, if it did.
    pub fn error(&self) -> Option<SaveError> { self.state.with(|s| s.error().cloned()) }

    /// Dismiss the error. Typing dismisses it too; this is for an explicit
    /// close button.
    pub fn clear_error(&self) {
        if self.state.with_untracked(|s| s.error().is_some()) {
            self.state.update(FormState::clear_error);
        }
    }

    /// Write every dirty field to the entity in one transaction, and record the
    /// outcome on the form.
    ///
    /// Only dirty fields are written: a field the user never touched, or typed
    /// back to what the entity already said, contributes nothing to the
    /// transaction, so a form does not clobber a property some other writer
    /// changed while it was open.
    ///
    /// The controls stay live throughout: the user can keep typing into a field
    /// whose old text is mid-commit, and can point the form at another entity.
    /// Nothing typed that way is lost — the completion retires only the entries
    /// whose text is still exactly what the transaction carried, on the entity
    /// it carried them to.
    ///
    /// Awaitable, so a caller can act on the result — navigate away, close a
    /// dialog. [`submit`](Self::submit) is the fire-and-forget version, and
    /// spawns this with `leptos::task::spawn_local`. A caller spawning it
    /// itself should use the same one: it hands the future to whatever executor
    /// the app installed, where `wasm_bindgen_futures::spawn_local` goes around
    /// that executor and exists only on wasm, so a form driven that way stops
    /// compiling for the host target this crate's own tests run on.
    ///
    /// That spawner carries NO reactive owner into the future, and the
    /// ownerless run is chosen, not tolerated: the property reads this future
    /// makes to settle its write set cannot subscribe anything (ankurah's
    /// bridge tracks only under an owner), where an owner-carrying spawn from
    /// inside an `Effect` would register the entity's broadcast as that
    /// effect's dependency — a subscription created by a background task.
    /// Reading the form's own stored state from the ownerless future is safe
    /// because leptos's arena is process-wide under the default feature set;
    /// a consumer enabling `sandboxed-arenas` changes that contract, and this
    /// crate does not support it.
    pub async fn save(self) -> Result<(), SaveError> {
        match self.state.try_update(FormState::begin_save) {
            Some(true) => {}
            // Deliberately not recorded on the form: the save already running
            // owns the error slot, and this call changed nothing.
            Some(false) => return Err(SaveError::plain(SaveErrorKind::Busy, "a save is already in flight")),
            // A disposed form is not a busy one. The message says which of the
            // two happened; the kind cannot, because naming it would mean a new
            // `SaveErrorKind` variant, and that is a change to a public
            // non-exhaustive enum for a case no caller can act on.
            None => return Err(SaveError::plain(SaveErrorKind::Busy, "this form has been disposed, so its state cannot be read")),
        }
        match self.write().await {
            Ok(committed) => {
                self.state.update(|s| s.saved(committed.entity, &committed.fields));
                Ok(())
            }
            Err(error) => {
                self.state.update(|s| s.failed(error.clone()));
                Err(error)
            }
        }
    }

    /// Save without waiting for the result. The form's own state carries the
    /// outcome: [`saving`](Self::saving) while it runs, [`error`](Self::error)
    /// if it fails.
    pub fn submit(self) {
        leptos::task::spawn_local(async move {
            let _ = self.save().await;
        });
    }

    /// The transaction itself, with no form-state bookkeeping around it.
    ///
    /// Hands back what it wrote, and to which entity, so the completion can
    /// acknowledge exactly that and leave anything the user typed meanwhile
    /// alone.
    async fn write(self) -> Result<Committed, SaveError> {
        let (ctx, entity, fields) = self.binding.with_value(|b| (b.ctx.clone(), b.view, b.fields.clone()));
        let Some(view) = entity.get_untracked() else {
            return Err(SaveError::plain(SaveErrorKind::NoEntity, "this form is not bound to an entity"));
        };
        let target = view.id();

        // Settle what to write before opening the transaction. Reading the
        // staged text and the live values together, once, means the dirty set
        // cannot shift underneath the loop that applies it.
        let live: Vec<(FieldKey, String)> = fields.iter().map(|f| (f.key(), f.live(&view))).collect();
        let written = self.state.with_untracked(|s| s.pending_writes(&live));
        if written.is_empty() {
            // Nothing differs from the entity, so there is nothing to commit.
            // The caller still gets a success, and the form still tidies up.
            return Ok(Committed { entity: target, fields: written });
        }

        let trx = ctx.begin();
        {
            let mutable = trx.edit::<M>(view.entity()).map_err(|e| SaveError::from_source(SaveErrorKind::AccessDenied, e))?;
            for (key, text) in &written {
                // Every key here came from the declared list, and `new` refused
                // to build a form whose list repeats one, so exactly one field
                // answers to it.
                let field = fields.iter().find(|f| f.key() == *key).expect("a pending write names a declared field");
                field.apply(&*mutable, text).map_err(|e| SaveError::from_source(SaveErrorKind::Write, e).on_field(key))?;
            }
            // `mutable` borrows the transaction; it has to go out of scope
            // before the commit below, which consumes it.
        }
        trx.commit().await.map_err(|e| SaveError::from_source(SaveErrorKind::Commit, e))?;
        Ok(Committed { entity: target, fields: written })
    }

    /// Record what the user typed into a field.
    ///
    /// Typing a field back to what the entity already says removes the staged
    /// entry rather than storing a matching one, so the field resumes following
    /// the entity and stops counting as dirty.
    ///
    /// A form that is not editing refuses the keystroke, and a refused keystroke
    /// wakes nobody — nor does one that stages the text the field already holds,
    /// which is what an input event carrying an unchanged value amounts to.
    ///
    /// # Panics
    /// If `key` names no field declared on this form.
    pub fn stage(&self, key: FieldKey, typed: impl Into<String>) {
        let live = self.live_untracked(key);
        let mut staged = false;
        self.state.update_untracked(|s| staged = s.stage(key, typed, &live));
        if staged {
            self.state.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check `new` runs before it builds anything, which is why it can be
    /// exercised without a context, an entity or a reactive owner.
    #[test]
    fn a_list_of_distinct_keys_is_accepted() { reject_duplicate_keys(&["name", "topic", "slug"]); }

    #[test]
    #[should_panic(expected = "this form declares `topic` twice")]
    fn a_key_declared_twice_is_refused() { reject_duplicate_keys(&["name", "topic", "slug", "topic"]); }
}
