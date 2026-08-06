//! Everything a form remembers, with no Leptos and no ankurah I/O in it.
//!
//! This is the whole staged-edit machine: what the user typed, whether the form
//! is editing, and how the last save went. It is kept apart from the Leptos
//! handle in `form.rs` so the rules can be exercised in a plain unit test —
//! there is no signal to own, no reactive runtime to start, and no browser.

use ankurah::proto::EntityId;

use crate::error::SaveError;
use crate::mode::{FormMode, ModeState};
use crate::overlay::{FieldKey, Overlay};

/// The form's memory: staged text, edit mode, and the last save's outcome.
///
/// The three move together, which is why they live in one type. Leaving edit
/// mode discards staged text; typing dismisses a stale error; pointing the form
/// at a different entity discards both.
///
/// Exported for inspection and testing, not as a base for a hand-built form
/// handle: the save-completion rules and the unbind path are crate-internal,
/// and a handle assembled from the public half alone cannot express "the
/// entity signal emptied" — it would reproduce the same-entity-returning
/// defect the internal path exists to close. Write controls against
/// `StagedForm`.
#[derive(Debug, Clone, Default)]
pub struct FormState {
    overlay: Overlay,
    mode: ModeState,
    error: Option<SaveError>,
    saving: bool,
}

impl FormState {
    /// A form in `mode`, holding nothing.
    pub fn new(mode: FormMode) -> Self { Self { overlay: Overlay::new(), mode: ModeState::new(mode), error: None, saving: false } }

    /// Replace the mode, keeping the entity binding.
    ///
    /// A whole-state reset here would also forget which entity the overlay
    /// points at — a fact only the reconcile effect maintains, and a mode
    /// change does not re-run it — and a form that has forgotten its entity
    /// can never acknowledge a commit again: a later save would land, retire
    /// nothing, and leave the form in edit mode.
    ///
    /// A save already in flight stays in flight, for a harder reason than the
    /// binding: a mode change cannot call back a transaction that is on the
    /// wire, so clearing the flag would not stop that save, it would only make
    /// the form forget it — and the next click would open a second transaction
    /// over the first. The save that is running clears the flag when it
    /// completes. So the keystrokes and the error go with the old mode; the
    /// binding and the save in flight stay.
    pub(crate) fn set_mode(&mut self, mode: FormMode) {
        self.overlay.clear();
        self.mode = ModeState::new(mode);
        self.error = None;
    }

    // -- what the form is doing ------------------------------------------------

    /// The mode this form was built in.
    pub fn mode(&self) -> FormMode { self.mode.mode() }

    /// Whether the form is editing right now.
    pub fn editing(&self) -> bool { self.mode.editing() }

    /// Whether an edit gesture could still do something.
    pub fn can_start_editing(&self) -> bool { self.mode.can_start() }

    /// Whether a save is in flight. A second one must not be started.
    pub fn saving(&self) -> bool { self.saving }

    /// How the last save failed, if it did.
    pub fn error(&self) -> Option<&SaveError> { self.error.as_ref() }

    /// Whether the last failure was attributed to this field.
    pub fn field_failed(&self, key: FieldKey) -> bool { self.error.as_ref().and_then(SaveError::field) == Some(key) }

    // -- what a field shows ----------------------------------------------------

    /// What this field should display, given what the entity currently says.
    pub fn displayed(&self, key: FieldKey, live: &str) -> String { self.overlay.displayed(key, live) }

    /// Whether this field would be written on save.
    pub fn is_dirty(&self, key: FieldKey, live: &str) -> bool { self.overlay.is_dirty(key, live) }

    /// What the user typed into this field, if they typed anything and it still
    /// differs from the entity. This is exactly what a save writes.
    pub fn pending(&self, key: FieldKey, live: &str) -> Option<&str> { self.overlay.staged(key).filter(|typed| *typed != live) }

    /// Everything a save would write, in the order the fields were declared.
    ///
    /// This is the whole selection a save makes, settled in one pass over the
    /// declared fields and their live values, so the dirty set cannot shift
    /// underneath the transaction that applies it — and so the list of what was
    /// written survives the commit, for [`saved`](Self::saved) to acknowledge.
    ///
    /// The caller passes every declared field's live value, in declaration
    /// order, and gets back the subset to write in that same order: the order a
    /// form was declared in is the order its properties are written in, which is
    /// the only ordering a consumer can reason about.
    pub(crate) fn pending_writes(&self, live: &[(FieldKey, String)]) -> Vec<(FieldKey, String)> {
        live.iter().filter_map(|(key, value)| self.pending(key, value).map(|typed| (*key, typed.to_owned()))).collect()
    }

    // -- what the user does ----------------------------------------------------

    /// Ask to edit. Returns whether the form actually entered edit mode.
    pub fn start_editing(&mut self) -> bool { self.mode.start() }

    /// Leave edit mode, discarding what the user typed.
    ///
    /// Returns whether the form actually left. A form that was not editing —
    /// read-only, or always-editing — keeps whatever it had, because there is no
    /// transition for the discard to belong to.
    pub fn stop_editing(&mut self) -> bool {
        if !self.mode.stop() {
            return false;
        }
        self.overlay.clear();
        self.error = None;
        true
    }

    /// Record a keystroke, and dismiss any error it might have fixed.
    ///
    /// An error left on screen while the user retypes the field it blamed reads
    /// as a live complaint about text they just changed.
    ///
    /// A form that is not editing refuses the keystroke. React-forms relies on
    /// the `disabled` attribute for this and has no guard underneath; here the
    /// rule is in the state, so a hand-written control that forgets to check
    /// [`editing`](Self::editing) cannot quietly accumulate staged text in a
    /// read-only form and then offer to save it.
    ///
    /// Typing a field back to what the entity says drops the staged entry, so
    /// the field goes back to following the entity — except while a save is in
    /// flight, where the entity's current value is the one the commit is about
    /// to overwrite. Equality with a value on its way out is not the user
    /// agreeing with the entity, and dropping the entry there would throw away
    /// the newest thing they asked for; the form knows a save is running, so it
    /// is the form that tells the overlay which of the two rules applies.
    ///
    /// Returns whether anything moved, so a caller holding this in a signal can
    /// leave its subscribers asleep through a refused keystroke and through one
    /// that stages the text already there.
    pub fn stage(&mut self, key: FieldKey, typed: impl Into<String>, live: &str) -> bool {
        if !self.editing() {
            return false;
        }
        let staged = if self.saving { self.overlay.stage_during_commit(key, typed) } else { self.overlay.stage(key, typed, live) };
        let dismissed = self.error.take().is_some();
        staged || dismissed
    }

    /// Dismiss the error without changing anything else.
    pub fn clear_error(&mut self) { self.error = None; }

    // -- what the entity does --------------------------------------------------

    /// Point the form at an entity, discarding text typed into a different one
    /// and the failure that was raised against it.
    ///
    /// Returns whether the form moved. The error goes on every move, empty
    /// overlay included: a complaint about a save that did not land belongs to
    /// the entity it was attempted on, and leaving that entity behind must not
    /// leave the complaint on screen over a different one.
    pub fn rebase(&mut self, entity: EntityId) -> bool {
        if !self.overlay.rebase(entity) {
            return false;
        }
        self.error = None;
        true
    }

    /// Point the form at nothing, discarding everything that belonged to the
    /// entity it was pointed at: the staged text and the failure raised on it.
    ///
    /// Returns whether anything was discarded. Edit mode is left alone — the
    /// user is still in the middle of an edit gesture, and the entity may be
    /// back on the next tick.
    pub(crate) fn unbind(&mut self) -> bool {
        let discarded = self.overlay.unbind();
        let complained = self.error.take().is_some();
        discarded || complained
    }

    /// Drop staged text the entity has caught up with.
    ///
    /// Call this when the entity changes, passing the live value of every bound
    /// field. Returns whether anything was dropped. Without it a field the
    /// remote agreed with would keep its stale entry and win over the *next*
    /// remote update.
    pub fn reconcile(&mut self, live: &[(FieldKey, String)]) -> bool {
        self.overlay.reconcile(|key| live.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_default())
    }

    // -- what a save does ------------------------------------------------------

    /// Take the form into a save. Returns false if one is already running, in
    /// which case the caller must not start another.
    pub fn begin_save(&mut self) -> bool {
        if self.saving {
            return false;
        }
        self.saving = true;
        self.error = None;
        true
    }

    /// The save landed: acknowledge the text it committed, and nothing else.
    ///
    /// `committed` is the snapshot the transaction carried, and `entity` is what
    /// it was written to. Both are needed because the form does not stand still
    /// while a commit is in flight: the controls stay live, so the user can type
    /// past the snapshot, and the entity signal can move on to something else.
    /// An entry is retired only when its text is still exactly what was written,
    /// on the entity it was written to. Everything newer stays staged and stays
    /// dirty, and the next save carries it.
    ///
    /// Retiring here rather than leaving it to `reconcile` is what keeps the
    /// form from showing itself dirty for the moment between the commit landing
    /// and the entity echoing it back.
    ///
    /// `live` is every bound field's text as the entity reads it now, and this
    /// completion reconciles against it for the same reason the failure one
    /// does: an entry recorded mid-flight for a field the commit DID NOT write
    /// can match the entity, and `acknowledge` cannot retire it — its key is
    /// absent from `committed`. Left behind, it would hold the overlay
    /// non-empty past a clean save (stranding the form in edit mode), and a
    /// remote write landing before the effect's next reconcile would turn it
    /// dormant-stale — displayed over the newcomer and carried by the next
    /// save. Reconciling here, with the completion's own reading, closes both
    /// in the same frame that judged the save.
    ///
    /// A read-write form goes back to display only if nothing survived. Text the
    /// user typed during the save is an edit still in progress, and dropping out
    /// of edit mode would discard it.
    ///
    /// And only if the form is still on the entity that was written. A commit
    /// that comes back after the form has moved has no say in an edit gesture
    /// the user is in the middle of somewhere else: the overlay it would find
    /// empty belongs to the entity that replaced its own, and ending the edit
    /// there would close a form the save never touched. The other two things a
    /// completion does are gated the same way: the retirement above leaves an
    /// entity it was not written to alone, and [`failed`](Self::failed) attaches
    /// nothing to a binding its save does not belong to.
    pub fn saved(&mut self, entity: EntityId, committed: &[(FieldKey, String)], live: &[(FieldKey, String)]) {
        self.saving = false;
        self.error = None;
        self.overlay.acknowledge(entity, committed);
        self.reconcile(live);
        if self.overlay.entity() == Some(entity) && self.overlay.is_empty() {
            self.mode.stop();
        }
    }

    /// The save failed. Staged text is kept, so the user can fix and retry.
    ///
    /// `target` is the entity the save was writing to — nothing, for a save that
    /// found no entity to write to at all. The complaint is put on screen only
    /// while the form is still on that entity, and dropped otherwise: a failure
    /// that comes back after the form has moved describes an entity nobody is
    /// looking at any more, and the move that took it off screen has already
    /// cleared the complaints that belonged to it. Attached anyway, it would
    /// blame the entity that replaced it for a save that never touched it, and
    /// sit there until the form moved again.
    ///
    /// `live` is every bound field's text as the entity reads it now, and the
    /// failure reconciles against it — the same drop a change to the entity
    /// triggers. It has to, because a failed commit leaves the entity exactly as
    /// it was and notifies nobody: an entry staged while the commit was in
    /// flight, holding the value that commit was going to overwrite, would
    /// otherwise survive the save holding text the entity already agrees with.
    /// It shows nothing, reads clean, and then wins over the next writer to
    /// change that field — hiding the new value and handing the following save
    /// text the user never meant to put there. Reconciling here drops it, and
    /// what the user typed is not lost by the drop: the field already holds it.
    pub fn failed(&mut self, target: Option<EntityId>, error: SaveError, live: &[(FieldKey, String)]) {
        self.saving = false;
        self.reconcile(live);
        if self.overlay.entity() == target {
            self.error = Some(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SaveErrorKind;

    fn live(pairs: &[(FieldKey, &str)]) -> Vec<(FieldKey, String)> { pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect() }

    /// A save that came back failing.
    ///
    /// Tests that only need a complaint on the screen raise it on a form nothing
    /// has rebased, and name `None` as the entity the save was writing to, which
    /// is what such a form is pointed at: a failure lands only while the entity
    /// it belongs to is still the one the form is on.
    fn a_failure() -> SaveError { SaveError::plain(SaveErrorKind::Commit, "peer rejected transaction") }

    /// A read-write form the user has already put into edit mode, which is the
    /// only state in which staging a keystroke does anything.
    fn editing_form() -> FormState {
        let mut state = FormState::new(FormMode::ReadWrite);
        assert!(state.start_editing());
        state
    }

    #[test]
    fn a_read_write_form_starts_out_displaying_and_clean() {
        let state = FormState::new(FormMode::ReadWrite);
        assert!(!state.editing());
        assert!(state.can_start_editing());
        assert_eq!(state.displayed("topic", "sorting"), "sorting");
        assert!(!state.is_dirty("topic", "sorting"));
        assert!(!state.saving());
        assert!(state.error().is_none());
    }

    #[test]
    fn typing_shows_the_staged_text_and_marks_the_field_dirty() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");

        assert_eq!(state.displayed("topic", "sorting"), "hashing");
        assert!(state.is_dirty("topic", "sorting"));
        assert_eq!(state.pending("topic", "sorting"), Some("hashing"));
    }

    #[test]
    fn an_untouched_field_keeps_following_the_entity_while_another_is_edited() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");

        assert_eq!(state.displayed("name", "general"), "general");
        assert_eq!(state.displayed("name", "renamed"), "renamed");
        assert!(!state.is_dirty("name", "renamed"));
    }

    #[test]
    fn only_dirty_fields_are_pending_for_a_save() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");

        assert_eq!(state.pending("topic", "sorting"), Some("hashing"));
        assert_eq!(state.pending("name", "general"), None, "never typed into");
        assert_eq!(state.pending("topic", "hashing"), None, "the entity already agrees");
    }

    #[test]
    fn a_save_writes_the_dirty_fields_in_the_order_they_were_declared() {
        // `pending_writes` is the whole selection a save makes: it is handed
        // every declared field's live value in declaration order, and answers
        // with the subset to write, in that order. Staging in a different order
        // than the fields were declared must not reorder the writes, and a field
        // nobody typed into must not appear at all.
        //
        // This lived in `tests/binding.rs`, over a real derived model's field
        // list, until `pending_writes` stopped being public. The real list added
        // nothing: what is under test is the order this function preserves, and
        // it sees only keys and text either way.
        let mut state = FormState::new(FormMode::Write);
        state.stage("slug", "rooms-general", "");
        state.stage("name", "General", "");

        let written = state.pending_writes(&live(&[("name", ""), ("topic", ""), ("slug", "")]));

        assert_eq!(written, vec![("name", "General".to_owned()), ("slug", "rooms-general".to_owned())]);
    }

    #[test]
    fn leaving_edit_mode_discards_what_was_typed() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.stop_editing());
        assert!(!state.editing());
        assert_eq!(state.displayed("topic", "sorting"), "sorting");
        assert!(state.error().is_none(), "a dismissed form has nothing to complain about");
    }

    #[test]
    fn an_always_editing_form_keeps_its_text_when_asked_to_stop() {
        let mut state = FormState::new(FormMode::Write);
        state.stage("topic", "hashing", "sorting");

        assert!(!state.stop_editing(), "there is no display state to return to");
        assert!(state.editing());
        assert_eq!(state.displayed("topic", "sorting"), "hashing");
    }

    #[test]
    fn a_form_that_is_not_editing_refuses_keystrokes() {
        let mut displaying = FormState::new(FormMode::ReadWrite);
        assert!(!displaying.stage("topic", "hashing", "sorting"));
        assert_eq!(displaying.displayed("topic", "sorting"), "sorting");
        assert_eq!(displaying.pending("topic", "sorting"), None);

        let mut read_only = FormState::new(FormMode::Read);
        assert!(!read_only.stage("topic", "hashing", "sorting"));
        assert_eq!(read_only.pending("topic", "sorting"), None, "a read-only form can never offer a save");
    }

    #[test]
    fn a_keystroke_that_changes_nothing_reports_no_change() {
        // What the answer is for: a caller holding this in a signal notifies its
        // subscribers on a true, and every field on the form re-renders. An
        // input event carrying the value already staged must not cost that.
        let mut state = editing_form();
        assert!(state.stage("topic", "hashing", "sorting"), "the first keystroke stages something");
        assert!(!state.stage("topic", "hashing", "sorting"), "the same text again");
        assert!(state.stage("topic", "sorting", "sorting"), "typed back to the entity, so the entry goes");
        assert!(!state.stage("topic", "sorting", "sorting"), "and there is nothing left to remove");
    }

    #[test]
    fn a_keystroke_that_only_dismisses_the_error_still_counts_as_a_change() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.stage("topic", "hashing", "sorting"), "the complaint came off the screen");
        assert!(state.error().is_none());
    }

    #[test]
    fn a_read_only_form_never_edits() {
        let mut state = FormState::new(FormMode::Read);
        assert!(!state.start_editing());
        assert!(!state.editing());
        assert!(!state.can_start_editing());
    }

    #[test]
    fn typing_dismisses_the_previous_failure() {
        let mut state = editing_form();
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));
        assert!(state.error().is_some());

        state.stage("topic", "hashing", "sorting");
        assert!(state.error().is_none());
    }

    #[test]
    fn a_failure_names_the_field_it_belongs_to() {
        let mut state = FormState::new(FormMode::ReadWrite);
        state.failed(None, SaveError::plain(SaveErrorKind::Write, "bad value").on_field("topic"), &live(&[("topic", "sorting")]));

        assert!(state.field_failed("topic"));
        assert!(!state.field_failed("name"));
    }

    #[test]
    fn a_commit_failure_belongs_to_no_field() {
        let mut state = FormState::new(FormMode::ReadWrite);
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));

        assert!(!state.field_failed("topic"));
        assert!(state.error().is_some(), "but the form still reports it");
    }

    #[test]
    fn a_save_in_flight_refuses_a_second_one() {
        let mut state = FormState::new(FormMode::ReadWrite);
        assert!(state.begin_save());
        assert!(state.saving());
        assert!(!state.begin_save());
    }

    #[test]
    fn a_mode_change_does_not_forget_a_save_already_in_flight() {
        // A mode change cannot call back a transaction that is on the wire, so
        // clearing the flag would not stop the save — it would only hide it, and
        // the next click would open a second transaction over the first.
        let mut state = FormState::new(FormMode::ReadWrite);
        assert!(state.begin_save());

        state.set_mode(FormMode::ReadWrite);

        assert!(state.saving(), "the transaction is still out there");
        assert!(!state.begin_save(), "so a second save is still refused");
    }

    #[test]
    fn beginning_a_save_dismisses_the_previous_failure() {
        let mut state = FormState::new(FormMode::ReadWrite);
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));
        state.begin_save();
        assert!(state.error().is_none());
    }

    /// A form editing `entity`, with `topic` staged as "hashing" over an entity
    /// that still reads "sorting", and its save under way. What the transaction
    /// carries is returned alongside, to hand back to `saved`.
    fn saving_form(entity: EntityId) -> (FormState, Vec<(FieldKey, String)>) {
        let mut state = editing_form();
        state.rebase(entity);
        state.stage("topic", "hashing", "sorting");
        state.begin_save();
        let committed = state.pending_writes(&live(&[("topic", "sorting")]));
        assert_eq!(committed, vec![("topic", "hashing".to_owned())]);
        (state, committed)
    }

    #[test]
    fn a_mode_change_does_not_unbind_the_entity() {
        // What this pins: a whole-state reset in the mode setter used to
        // forget which entity the overlay pointed at — a fact only the
        // reconcile effect maintains, and a mode change does not re-run it.
        // A save landing afterwards then acknowledged nothing: committed,
        // but stuck in edit mode with its text still reading as pending.
        let entity = EntityId::new();
        let mut state = editing_form();
        state.rebase(entity);

        state.set_mode(FormMode::ReadWrite);

        assert!(state.start_editing(), "the new mode machine starts fresh");
        state.stage("topic", "hashing", "sorting");
        state.begin_save();
        let committed = state.pending_writes(&live(&[("topic", "sorting")]));
        state.saved(entity, &committed, &live(&[("topic", "hashing")]));

        assert!(!state.editing(), "the save acknowledged and the form returned to display");
        assert_eq!(state.pending("topic", "sorting"), None, "nothing left to write");
    }

    #[test]
    fn a_landed_save_clears_the_staged_text_and_returns_to_display() {
        let entity = EntityId::new();
        let (mut state, committed) = saving_form(entity);

        state.saved(entity, &committed, &live(&[("topic", "hashing")]));

        assert!(!state.saving());
        assert!(!state.editing());
        // Asked with the pre-commit value, as a reader that has not seen the
        // write yet would ask: the entry is retired, so the field reads clean
        // whatever value it is compared against, and the form cannot claim to be
        // dirty over text it just committed.
        assert!(!state.is_dirty("topic", "sorting"));
        assert_eq!(state.pending("topic", "sorting"), None);
    }

    #[test]
    fn a_landed_save_leaves_an_always_editing_form_editing() {
        let entity = EntityId::new();
        let mut state = FormState::new(FormMode::Write);
        state.rebase(entity);
        state.stage("topic", "hashing", "sorting");
        state.begin_save();

        state.saved(entity, &[("topic", "hashing".to_owned())], &live(&[("topic", "hashing")]));

        assert!(state.editing());
        assert!(!state.is_dirty("topic", "sorting"));
    }

    #[test]
    fn text_typed_while_the_commit_was_in_flight_survives_it() {
        // The controls stay live during a save, so this is the ordinary case of
        // a user who keeps typing. The commit carried "hashing"; the field now
        // holds "collation", which no transaction has ever written.
        let entity = EntityId::new();
        let (mut state, committed) = saving_form(entity);
        state.stage("topic", "collation", "sorting");

        state.saved(entity, &committed, &live(&[("topic", "hashing")]));

        assert_eq!(state.displayed("topic", "sorting"), "collation");
        assert_eq!(state.pending("topic", "sorting"), Some("collation"), "the next save carries it");
        assert!(state.editing(), "the edit is still in progress, and leaving edit mode would discard it");
    }

    #[test]
    fn text_typed_back_to_the_live_value_mid_commit_is_kept() {
        // The entity reads "sorting", the user stages "hashing" and saves, and
        // while the commit is in flight they type "sorting" back. Off a save,
        // that equality means the user agrees with the entity and the entry
        // goes. Here it cannot: "sorting" is the value the commit is about to
        // overwrite, so typing it back is the newest thing the user has asked
        // for. Dropped, the form would come out of the save empty — back to
        // display, showing the committed "hashing", with no record that the user
        // had asked for anything else.
        let entity = EntityId::new();
        let (mut state, committed) = saving_form(entity);

        state.stage("topic", "sorting", "sorting");

        state.saved(entity, &committed, &live(&[("topic", "hashing")]));

        // The commit installed "hashing", so what was kept now differs from it.
        assert_eq!(state.displayed("topic", "hashing"), "sorting");
        assert!(state.is_dirty("topic", "hashing"));
        assert_eq!(state.pending("topic", "hashing"), Some("sorting"), "and the next save puts it back");
        assert!(state.editing(), "the edit is still in progress");
    }

    #[test]
    fn a_save_that_landed_on_the_entity_the_form_left_retires_nothing() {
        let (first, second) = (EntityId::new(), EntityId::new());
        let (mut state, committed) = saving_form(first);
        state.rebase(second);
        state.stage("topic", "collation", "sorting");

        state.saved(first, &committed, &live(&[("topic", "sorting")]));

        assert_eq!(state.pending("topic", "sorting"), Some("collation"), "typed into the second entity, and never written");
        assert!(state.editing());
    }

    // -- the orders an action-time rebase produces ------------------------------
    //
    // `StagedForm` reads the entity signal at the moment of the action and
    // rebases before it stages or selects anything, rather than waiting for the
    // reconcile effect a tick later. These pin what that ordering buys, as
    // sequences of state calls: each begins with the rebase the action path
    // performs from its own reading of the signal.

    #[test]
    fn text_staged_for_one_entity_is_never_written_to_the_next() {
        // Staged on the first entity; the host points the signal at the second;
        // the save runs before the effect has caught up. The save rebases from
        // its own reading before it selects, so the selection is empty — the
        // first entity's text has nowhere to go, which is the only safe answer
        // for keystrokes meant for something else. Selecting first, as the form
        // used to, wrote them onto the second entity.
        let (first, second) = (EntityId::new(), EntityId::new());
        let mut state = editing_form();
        state.rebase(first);
        state.stage("topic", "hashing", "sorting");

        state.rebase(second);
        state.begin_save();
        let written = state.pending_writes(&live(&[("topic", "general")]));

        assert!(written.is_empty(), "nothing typed into the first entity may reach the second");
        state.saved(second, &written, &live(&[("topic", "general")]));
        assert_eq!(state.displayed("topic", "general"), "general", "the second entity shows its own value");
    }

    #[test]
    fn a_save_landing_before_the_first_reconcile_acknowledges_by_the_binding_its_action_recorded() {
        let entity = EntityId::new();

        // With no binding recorded, the acknowledgment has nothing to match
        // against — which is what a commit landing before the reconcile effect's
        // first run used to find. Retirement is what ends an edit: the mode exit
        // asks whether the form is still on the entity that was written, and an
        // overlay with no entity recorded cannot answer yes, so the save
        // finishes and leaves the form in edit mode waiting for a gesture that
        // is not coming. The staged text itself no longer survives this — the
        // completion reconciles against the entity, which holds the committed
        // value by then — but a cleared field is not a finished save.
        let mut unrecorded = editing_form();
        unrecorded.stage("topic", "hashing", "sorting");
        unrecorded.begin_save();
        let committed = unrecorded.pending_writes(&live(&[("topic", "sorting")]));
        unrecorded.saved(entity, &committed, &live(&[("topic", "hashing")]));
        assert_eq!(unrecorded.pending("topic", "hashing"), None, "cleared by the reconcile, not by any acknowledgment");
        assert!(unrecorded.editing(), "and the form never left edit mode");

        // The action records the binding itself, so the same commit lands on an
        // overlay that knows which entity it is on, whether or not the effect
        // has ever run.
        let mut recorded = editing_form();
        recorded.rebase(entity);
        recorded.stage("topic", "hashing", "sorting");
        recorded.begin_save();
        let committed = recorded.pending_writes(&live(&[("topic", "sorting")]));
        recorded.saved(entity, &committed, &live(&[("topic", "hashing")]));
        assert_eq!(recorded.pending("topic", "sorting"), None, "the text the commit carried, retired");
        assert!(!recorded.editing(), "and the form returned to display");
    }

    #[test]
    fn a_commit_does_not_retire_the_same_text_staged_on_the_entity_that_replaced_it() {
        // A save on the first entity carrying "hashing" comes back after the
        // host has switched to the second and the user has typed "hashing" there
        // too. The keystroke rebased the overlay when it arrived, so the
        // acknowledgment sees an entity its snapshot was not written to and
        // retires nothing. Without that, the two entries are indistinguishable
        // by text, and the second entity's edit would be retired as if the
        // commit had written it.
        let (first, second) = (EntityId::new(), EntityId::new());
        let (mut state, committed) = saving_form(first);

        state.rebase(second);
        state.stage("topic", "hashing", "general");

        state.saved(first, &committed, &live(&[("topic", "general")]));

        assert_eq!(state.pending("topic", "general"), Some("hashing"), "typed into the second entity, and never written");
        assert!(state.editing(), "the edit on the second entity is still in progress");
    }

    #[test]
    fn a_landed_save_on_a_departed_entity_does_not_end_the_edit_on_the_next_one() {
        // The host moves the signal to the second entity while the first
        // entity's commit is in flight, and the user has not typed there yet —
        // so the overlay the completion finds is empty, and emptiness alone used
        // to mean "the save is done, go back to display". It is not this save's
        // to say: it never touched the second entity, and the user is mid-gesture
        // on it. Emptiness only ends the edit on the entity that was written.
        //
        // The rebase below is the one the completion performs from its own
        // reading of the signal. Left to the effect, it would still be queued
        // when the save task resumed, the recorded entity would still read as
        // the first, and this gate — which compares against exactly that — would
        // pass on a match that was a tick out of date.
        let (first, second) = (EntityId::new(), EntityId::new());
        let (mut state, committed) = saving_form(first);
        state.rebase(second);

        state.saved(first, &committed, &live(&[("topic", "sorting")]));

        assert!(state.editing(), "the edit on the second entity is the user's, not the save's");
        assert_eq!(state.pending("topic", "sorting"), None, "and the second entity's overlay is untouched");
        assert!(state.error().is_none());
        assert!(!state.saving(), "the save is over either way");
    }

    #[test]
    fn a_failure_from_a_save_on_the_entity_the_signal_moved_off_is_dropped() {
        // The failed twin of the sequence above, and the same rebase: the signal
        // goes straight from the first entity to the second while the commit is
        // in flight, with no empty in between, and the completion reads that
        // before it decides anything. The complaint describes a save on an
        // entity that is no longer on screen.
        let (first, second) = (EntityId::new(), EntityId::new());
        let (mut state, _committed) = saving_form(first);
        state.rebase(second);

        state.failed(Some(first), a_failure(), &live(&[("topic", "general")]));

        assert!(state.error().is_none(), "the second entity is not to blame for the first entity's save");
        assert!(state.editing(), "and the user's edit gesture on it is untouched");
        assert!(!state.saving());
    }

    #[test]
    fn a_failure_from_a_save_on_a_departed_entity_is_dropped() {
        // A save on the first entity is in flight when the signal empties —
        // taking that entity's staged text and its binding — and then fills with
        // the second. The failure arrives afterwards. It describes a save on an
        // entity nobody is looking at, and it arrives after the rebase that
        // would have cleared it, so attached it would blame the second entity
        // for a save that never touched it and sit there until the form moved
        // again.
        let (first, second) = (EntityId::new(), EntityId::new());
        let mut state = editing_form();
        state.rebase(first);
        state.stage("topic", "hashing", "sorting");
        state.begin_save();

        state.unbind();
        state.rebase(second);
        state.failed(Some(first), a_failure(), &live(&[("topic", "general")]));

        assert!(state.error().is_none(), "the complaint belongs to the entity the form left");
        assert!(!state.saving(), "the save is over, dropped complaint or not");
    }

    #[test]
    fn a_save_with_nothing_to_write_still_finishes_the_form() {
        // `save()` succeeds without opening a transaction when no field differs,
        // and hands back an empty snapshot. There is nothing to retire, and
        // nothing left staged, so the form goes back to display.
        let entity = EntityId::new();
        let mut state = editing_form();
        state.rebase(entity);
        state.begin_save();

        state.saved(entity, &[], &live(&[("topic", "sorting")]));

        assert!(!state.saving());
        assert!(!state.editing());
    }

    #[test]
    fn a_failed_save_keeps_the_staged_text_for_a_retry() {
        let entity = EntityId::new();
        let mut state = editing_form();
        state.rebase(entity);
        state.stage("topic", "hashing", "sorting");
        state.begin_save();

        state.failed(Some(entity), a_failure(), &live(&[("topic", "sorting")]));

        assert!(!state.saving());
        assert!(state.editing(), "the user is still mid-edit");
        assert_eq!(state.pending("topic", "sorting"), Some("hashing"));
        assert_eq!(state.error().map(SaveError::message), Some("peer rejected transaction"));
    }

    #[test]
    fn a_landed_save_drops_text_the_entity_already_holds() {
        // The commit carries `topic`. While it is in flight the user types into
        // `name` the value the entity already holds there, and that entry is
        // kept — a keystroke during a commit is not measured against a value the
        // commit may be about to change. This commit did not change it: `name`
        // has no key in the snapshot, so the acknowledgment cannot retire the
        // entry, and only a reconcile against the entity as it reads now can.
        // Left behind, it would hold the overlay non-empty past a clean save —
        // the form stranded in edit mode — and one remote write away from
        // displaying text nobody can see over the value that arrived.
        let entity = EntityId::new();
        let (mut state, committed) = saving_form(entity);
        state.stage("name", "general", "general");

        state.saved(entity, &committed, &live(&[("topic", "hashing"), ("name", "general")]));

        assert_eq!(state.pending("name", "general"), None, "the entity already holds it, so there is nothing to ask for");
        assert_eq!(state.pending("topic", "hashing"), None, "and the commit's own text was retired");
        assert_eq!(state.displayed("name", "algorithms"), "algorithms", "so the next writer's value shows through");
        assert!(!state.editing(), "nothing survived the save, so the form returned to display");
    }

    #[test]
    fn a_failed_save_drops_text_the_entity_already_holds() {
        // The entity reads "sorting"; the user stages "hashing" and saves; while
        // the commit is in flight they type "sorting" back, which is kept
        // because the commit was about to overwrite it. Then the commit FAILS:
        // the entity still reads "sorting", so the user has what they asked for
        // and the entry has nothing left to say. Kept, it would be
        // indistinguishable from ordinary agreement — invisible and clean — and
        // it would then win over the next writer to change the field. The
        // failure carries the entity's live text so it can drop it here.
        let entity = EntityId::new();
        let (mut state, _committed) = saving_form(entity);
        state.stage("topic", "sorting", "sorting");

        state.failed(Some(entity), a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.error().is_some(), "the failure is still reported");
        assert_eq!(state.pending("topic", "sorting"), None, "nothing left to write");

        // And the field follows the entity again, so a remote writer's value
        // shows through instead of losing to text nobody can see.
        assert_eq!(state.displayed("topic", "collation"), "collation");
        assert!(!state.is_dirty("topic", "collation"));
        assert_eq!(state.pending("topic", "collation"), None, "and no later save carries the abandoned text");
    }

    #[test]
    fn reconciling_drops_the_fields_the_entity_caught_up_with() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");
        state.stage("name", "algorithms", "general");

        let dropped = state.reconcile(&live(&[("topic", "hashing"), ("name", "general")]));

        assert!(dropped);
        // A remote writer typed the same topic, so the field goes back to
        // following the entity — including the next update, which the stale
        // entry would otherwise have hidden.
        assert_eq!(state.displayed("topic", "collation"), "collation");
        assert_eq!(state.displayed("name", "general"), "algorithms", "still differs");
    }

    #[test]
    fn reconciling_reports_no_change_when_nothing_caught_up() {
        let mut state = editing_form();
        state.stage("topic", "hashing", "sorting");
        assert!(!state.reconcile(&live(&[("topic", "collation")])));
        assert_eq!(state.pending("topic", "collation"), Some("hashing"));
    }

    #[test]
    fn pointing_the_form_at_another_entity_discards_the_staged_text() {
        let (first, second) = (EntityId::new(), EntityId::new());
        let mut state = editing_form();
        state.rebase(first);
        state.stage("topic", "hashing", "sorting");
        state.failed(Some(first), a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.rebase(second));
        assert_eq!(state.displayed("topic", "sorting"), "sorting");
        assert!(state.error().is_none(), "the failure belonged to the entity we left");
    }

    #[test]
    fn pointing_the_form_at_nothing_discards_the_edit_it_was_in_the_middle_of() {
        let entity = EntityId::new();
        let mut state = editing_form();
        state.rebase(entity);
        state.stage("topic", "hashing", "sorting");
        state.failed(Some(entity), a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.unbind());
        assert_eq!(state.displayed("topic", "sorting"), "sorting");
        assert!(state.error().is_none());

        // And the same entity coming back is a fresh binding, not a resumption:
        // without forgetting the id, `rebase` would see no move and the stale
        // text would survive indefinitely.
        assert!(state.rebase(entity));
        assert_eq!(state.displayed("topic", "sorting"), "sorting");
        assert_eq!(state.pending("topic", "sorting"), None);
        assert!(state.error().is_none());
    }

    #[test]
    fn a_failure_does_not_follow_the_form_onto_the_next_entity() {
        // An always-editing form whose save failed, whose staged text the remote
        // then caught up with: the overlay is empty, and the complaint is still
        // about the entity the form is now leaving.
        let mut state = FormState::new(FormMode::Write);
        state.failed(None, a_failure(), &live(&[("topic", "sorting")]));

        assert!(state.rebase(EntityId::new()), "the form moved, empty overlay or not");
        assert!(state.error().is_none());
    }

    #[test]
    fn pointing_the_form_at_the_same_entity_changes_nothing() {
        let entity = EntityId::new();
        let mut state = editing_form();
        state.rebase(entity);
        state.stage("topic", "hashing", "sorting");
        state.failed(Some(entity), a_failure(), &live(&[("topic", "sorting")]));

        assert!(!state.rebase(entity));
        assert_eq!(state.pending("topic", "sorting"), Some("hashing"));
        assert!(state.error().is_some(), "the failure still belongs to this entity");
    }
}
