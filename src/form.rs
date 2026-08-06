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
    ///
    /// A save already in flight also survives this, because a mode change
    /// cannot call back a transaction on the wire: forgetting it would only let
    /// the next click open a second one over the first.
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
    ///
    /// This is the eager path, not the one correctness rests on. Leptos queues
    /// effects, so it runs a tick after the entity signal moves; every path that
    /// acts on the user's behalf brings the binding up to date from its own
    /// reading first — see [`synchronize_binding`](Self::synchronize_binding).
    /// What is left for this is the case where nobody acts: a remote writer
    /// catching up with staged text, or a selection change the user does not
    /// immediately type into.
    ///
    /// One tick of stale display is left to it deliberately. Between the signal
    /// moving and this running, `displayed` and `is_dirty` still answer from the
    /// previous entity's staged text laid over the new entity's live values, so
    /// a field can show the old text for that tick. Nothing can be WRITTEN in
    /// that window, because a save synchronizes first — though one read path
    /// does gate a control: `has_dirty` can report dirty from the stale mix
    /// and briefly enable the save button, and a click landing there runs a
    /// save that synchronizes, selects nothing, and (on a read-write form)
    /// ends the edit. The window can cost that one no-op action, never a
    /// write. It heals on the rebase below. Synchronizing from the display
    /// paths instead would mean a render mutating the state it renders from.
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
                //
                // Edit mode stays on, and so do the controls, so a user can go on
                // typing at a form with nothing behind it. That text stages
                // against empty live values, shows as dirty, and is discarded
                // when an entity arrives; it can never be written, because
                // `has_dirty` is false with no entity and the save control is
                // dead without it. Deliberate: closing that window would put the
                // mode machine under the control of the binding, and the design
                // keeps the two apart — mode answers what the user asked to do,
                // the binding answers what the form is pointed at.
                let mut unbound = false;
                form.state.update_untracked(|s| unbound = s.unbind());
                if unbound {
                    form.state.notify();
                }
                return;
            };
            let id = view.id();
            let live = form.live_fields(&view);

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

    /// Bring the overlay's binding up to date with the entity signal, and hand
    /// back what the signal says so the caller works from that same reading.
    ///
    /// Every path that acts on the user's behalf starts here, because the
    /// effect above cannot be the point where the form and the entity agree: it
    /// runs a tick late, and an action arriving inside that tick would read a
    /// binding the signal has already left. A save would then send text staged
    /// for the previous entity to the new one, and its completion would try to
    /// acknowledge against an entity the overlay never recorded — retiring
    /// nothing, or retiring an entry the user typed on the entity that replaced
    /// it. Recording the move here, before the action reads anything else, is
    /// what makes the target of the write, the text the snapshot carries and the
    /// entity the overlay is on one consistent reading.
    ///
    /// Untracked, because the callers are event handlers and futures: they want
    /// what the signal says now, and a subscription taken out from a keystroke
    /// would re-run the handler's scope on every remote update.
    ///
    /// What this cannot see is a value the signal held only between two actions
    /// and two effect runs — a host that empties the signal and refills it
    /// within one tick leaves nothing for either reader to observe, and the form
    /// stays where it was. Nothing else observed the gap either: no other entity
    /// was on screen, and the text that survives it was typed for the entity it
    /// lands on.
    ///
    /// Wakes subscribers only when the binding actually moved, the rule the
    /// effect follows too — reading the signal must not re-render a form that is
    /// already where the signal says it is.
    fn synchronize_binding(&self) -> Option<M::View> {
        let current = self.entity().get_untracked();
        let mut moved = false;
        self.state.update_untracked(|s| {
            moved = match &current {
                Some(view) => s.rebase(view.id()),
                None => s.unbind(),
            };
        });
        if moved {
            self.state.notify();
        }
        current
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

    /// Every bound field's live text, in the order the fields were declared —
    /// the shape every rule in `state.rs` that has to see the whole entity takes.
    ///
    /// Whether this subscribes anything is the caller's business, not this
    /// function's: reading a property registers the entity with whatever Leptos
    /// scope is running, so the effect that calls this is subscribed by doing so,
    /// and the save path, which runs without an owner, is not.
    fn live_fields(&self, view: &M::View) -> Vec<(FieldKey, String)> {
        self.binding.with_value(|b| b.fields.iter().map(|f| (f.key(), f.live(view))).collect())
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
        let live = self.live_fields(&view);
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
    /// Which entity is written is fixed when the call is made, not when the
    /// transaction opens. The form reads its entity signal once at the top,
    /// points the overlay at what it finds, and the dirty set, the transaction
    /// and the acknowledgment all come from that one reading — so a save called
    /// after the form was pointed somewhere else writes the entity it is on now,
    /// and carries nothing that was typed into the one it left.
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
        // Before anything is selected or begun: one reading of the entity
        // signal, recorded on the overlay, and reused all the way down. What the
        // transaction targets, what the snapshot carries and what the completion
        // acknowledges against are the same entity because they come from here.
        let view = self.synchronize_binding();
        let target = view.as_ref().map(View::id);
        match self.state.try_update(FormState::begin_save) {
            Some(true) => {}
            // Deliberately not recorded on the form: the save already running
            // owns the error slot, and this call started nothing of its own.
            // The binding it just synchronized stays synchronized — that move
            // is the signal's, not the refused save's.
            Some(false) => return Err(SaveError::plain(SaveErrorKind::Busy, "a save is already in flight")),
            // A disposed form is not a busy one. The message says which of the
            // two happened; the kind cannot, because naming it would mean a new
            // `SaveErrorKind` variant, and that is a change to a public
            // non-exhaustive enum for a case no caller can act on.
            None => return Err(SaveError::plain(SaveErrorKind::Busy, "this form has been disposed, so its state cannot be read")),
        }
        // A completion is an action like any other, so it reads the signal
        // itself before it applies anything. Its three decisions — retire this
        // snapshot, end this edit, show this failure — all ask whether the form
        // is still on the entity the save was for, and asking that of a binding
        // the effect has not caught up with answers about where the form was, a
        // tick ago. The save task and the queued effect both become runnable
        // when the commit resolves, and the save task can win.
        match self.write(view).await {
            Ok(committed) => {
                // The success completion carries live text for the same reason
                // the failure one does: an entry staged mid-flight for a field
                // the commit did not write has no key in `committed`, so the
                // acknowledgment cannot retire it — only a reconcile against
                // the entity as it reads now can, and waiting for the effect's
                // would leave the overlay non-empty past a clean save and one
                // remote write away from going dormant-stale.
                let live = self.synchronize_binding().as_ref().map(|view| self.live_fields(view)).unwrap_or_default();
                self.state.update(|s| s.saved(committed.entity, &committed.fields, &live));
                Ok(())
            }
            Err(error) => {
                // A failure carries the entity's live text as well, because it
                // leaves that entity untouched and tells nobody: an entry staged
                // during the commit, holding the value the commit was going to
                // overwrite, has to be dropped now that nothing overwrote it.
                let live = self.synchronize_binding().as_ref().map(|view| self.live_fields(view)).unwrap_or_default();
                self.state.update(|s| s.failed(target, error.clone(), &live));
                Err(error)
            }
        }
    }

    /// Save without waiting for the result. The form's own state carries the
    /// outcome: [`saving`](Self::saving) while it runs, [`error`](Self::error)
    /// if it fails.
    ///
    /// The binding is synchronized HERE, in the caller's own frame, before the
    /// future is spawned. An async fn's body first runs at its first poll — a
    /// microtask later, after queued effects have had their turn — so without
    /// this read, "the entity is fixed when the call is made" would be true of
    /// the first poll, not the call. `save` synchronizes again at its top,
    /// which is a no-op after this and keeps `save` correct for callers who
    /// await it directly.
    pub fn submit(self) {
        self.synchronize_binding();
        leptos::task::spawn_local(async move {
            let _ = self.save().await;
        });
    }

    /// The transaction itself, with no form-state bookkeeping around it.
    ///
    /// Hands back what it wrote, and to which entity, so the completion can
    /// acknowledge exactly that and leave anything the user typed meanwhile
    /// alone.
    ///
    /// The entity arrives as an argument rather than being read from the signal
    /// here: it is the same reading the save path already recorded on the
    /// overlay, and a second read of a signal the host can set at any moment is
    /// a second chance for the write's target and the overlay's binding to be
    /// two different entities.
    async fn write(self, view: Option<M::View>) -> Result<Committed, SaveError> {
        let (ctx, fields) = self.binding.with_value(|b| (b.ctx.clone(), b.fields.clone()));
        let Some(view) = view else {
            return Err(SaveError::plain(SaveErrorKind::NoEntity, "this form is not bound to an entity"));
        };
        let target = view.id();

        // Settle what to write before opening the transaction. Reading the
        // staged text and the live values together, once, means the dirty set
        // cannot shift underneath the loop that applies it.
        let live = self.live_fields(&view);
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
    /// the entity and stops counting as dirty — except while a save is in
    /// flight, where the entity's current value is the one the commit is about
    /// to overwrite, and typing it back is a request to keep it rather than
    /// agreement with the entity. The entry stays, and the next save puts it
    /// back.
    ///
    /// A form that is not editing refuses the keystroke, and a refused keystroke
    /// wakes nobody — nor does one that stages the text the field already holds,
    /// which is what an input event carrying an unchanged value amounts to.
    ///
    /// The keystroke is staged against the entity the signal names at the moment
    /// it arrives: the binding is synchronized first, so text typed after the
    /// form was pointed somewhere else lands on the entity the user is looking
    /// at, and text typed into the previous one is discarded then and there
    /// rather than a tick later, when the effect would have got to it.
    ///
    /// # Panics
    /// If `key` names no field declared on this form.
    pub fn stage(&self, key: FieldKey, typed: impl Into<String>) {
        // Looked up before the entity is consulted, so a misspelled key fails the
        // same way whether or not the form has an entity bound.
        let field = self.field(key);
        // Untracked for the same reason the synchronization is: a keystroke
        // wants today's value, and reading a property under a tracking scope
        // would subscribe that scope to the entity.
        let live = untrack(|| self.synchronize_binding().as_ref().map(|view| field.live(view)).unwrap_or_default());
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
