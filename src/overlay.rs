//! The staged-edit overlay: what the user has typed, held apart from the entity.

use std::collections::HashMap;

use ankurah::proto::EntityId;

/// Names one field within a form.
///
/// Ankurah model field names are compile-time constants — the derive macro emits
/// them as string literals, and the property metadata proposed in ankurah#289
/// would too — so a `&'static str` names every field a form can bind.
pub type FieldKey = &'static str;

/// The user's uncommitted keystrokes.
///
/// This exists so a form can show what the user typed without writing it to the
/// entity first. That is the whole reason a Leptos form need not open and commit
/// a transaction per keystroke: the keystroke lands here, and the entity is
/// written once, on save.
///
/// A field has an entry here only while what the user typed differs from what
/// the entity reports. The moment the entity catches up — the save landed, or a
/// remote writer typed the same text — [`reconcile`](Overlay::reconcile) drops
/// the entry and that field goes back to displaying the entity live. Fields the
/// user never touched have no entry at all, so they always display live.
///
/// Exported for inspection and testing, not as a base for a hand-built form
/// handle: the save-completion rules (snapshot acknowledgment, the unbind that
/// makes a returning entity count as a move) are crate-internal, and a handle
/// assembled from the public half alone would reproduce the defects those
/// rules exist to close.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overlay {
    /// The entity the staged text was typed into. Keystrokes meant for one
    /// entity must not leak onto another when the form is pointed elsewhere.
    entity: Option<EntityId>,
    staged: HashMap<FieldKey, String>,
}

impl Overlay {
    /// An overlay holding nothing, bound to no entity yet.
    pub fn new() -> Self { Self::default() }

    /// The entity the staged text was typed into, if anything has been staged.
    pub fn entity(&self) -> Option<EntityId> { self.entity }

    /// Whether the user has typed anything at all.
    ///
    /// Emptiness is not the same as cleanliness: an entry can survive here after
    /// the entity catches up with it, until the next `reconcile`. Ask
    /// [`is_dirty`](Overlay::is_dirty) whether a field actually differs.
    pub fn is_empty(&self) -> bool { self.staged.is_empty() }

    /// The keys the user has typed into, in no particular order.
    ///
    /// Callers that need a stable order (a save, say) should walk their own
    /// registered field list instead and ask about each key.
    pub fn keys(&self) -> impl Iterator<Item = FieldKey> + '_ { self.staged.keys().copied() }

    /// What the user typed into this field, if anything.
    pub fn staged(&self, key: FieldKey) -> Option<&str> { self.staged.get(key).map(String::as_str) }

    /// What the field should show: what the user typed if they typed anything,
    /// otherwise whatever the entity currently says.
    pub fn displayed(&self, key: FieldKey, live: &str) -> String {
        match self.staged.get(key) {
            Some(typed) => typed.clone(),
            None => live.to_owned(),
        }
    }

    /// Whether this field would be written on save: the user typed into it, and
    /// what they typed still differs from what the entity says.
    ///
    /// The comparison is made fresh rather than trusted from the last
    /// `reconcile`, because the entity can change between a remote update
    /// arriving and the form reacting to it.
    pub fn is_dirty(&self, key: FieldKey, live: &str) -> bool { matches!(self.staged.get(key), Some(typed) if typed != live) }

    /// Record a keystroke. Returns whether the overlay actually changed.
    ///
    /// Typing a field back to what the entity already says removes the entry
    /// rather than storing a matching one, so the field resumes tracking the
    /// entity live and stops counting as dirty.
    ///
    /// That rule reads `live` as settled, and it is not while a commit carrying
    /// an earlier value is in flight: the entity is about to change out from
    /// under the comparison. A form staging keystrokes across its own save keeps
    /// the entry through that window instead, rather than dropping what the user
    /// asked for last because it matched a value on its way out.
    pub fn stage(&mut self, key: FieldKey, typed: impl Into<String>, live: &str) -> bool {
        let typed = typed.into();
        if typed == live {
            return self.staged.remove(key).is_some();
        }
        self.record(key, typed)
    }

    /// Record a keystroke made while a commit is in flight, keeping the entry
    /// whatever the entity currently says.
    ///
    /// There is no live value to compare against here, which is the whole point:
    /// the value the entity holds during a commit is the one that commit is
    /// about to overwrite, so a user typing it back is not agreeing with the
    /// entity — they are asking for the value the commit is about to take away,
    /// and that is the newest thing they have said. Removing the entry on that
    /// equality loses it outright: the commit lands, the entity takes the
    /// committed text, and nothing is left to say the user wanted anything else.
    /// Kept, the entry survives [`acknowledge`](Overlay::acknowledge) — which
    /// retires only the snapshot's own text — reads dirty against the value the
    /// commit installed, and the next save puts back what the user asked for.
    ///
    /// Returns whether the overlay changed. Unlike [`stage`](Overlay::stage), a
    /// change here need not be visible yet: an entry holding what the entity
    /// still says displays and reads clean exactly as no entry would, until the
    /// commit lands and moves the live value out from under it.
    ///
    /// If the commit FAILS, the entity is left exactly as it was, and an entry
    /// recorded here that matches the live value must not survive that. Nothing
    /// distinguishes it any more from text the user typed and the entity already
    /// agrees with: it displays live and reads clean, and it would go on to win
    /// over the next writer who changes that field — hiding the new value and
    /// handing the next save text the user never meant to put there. So the
    /// failure completion carries the entity's live text and reconciles, which
    /// drops exactly these entries. Nothing recorded through this call that
    /// MATCHES the live value outlives a save that turned out to write nothing
    /// — text that still differs stays, for the user to fix and retry: the
    /// field already holds what the dropped entries asked for, and the kept
    /// ones are the asks the entity has not met.
    pub(crate) fn stage_during_commit(&mut self, key: FieldKey, typed: impl Into<String>) -> bool { self.record(key, typed.into()) }

    /// Put `typed` under `key`, answering whether that changed anything. Staging
    /// the text a field already holds is what an input event carrying an
    /// unchanged value amounts to, and it moves nothing.
    fn record(&mut self, key: FieldKey, typed: String) -> bool {
        if self.staged.get(key).is_some_and(|already| *already == typed) {
            return false;
        }
        self.staged.insert(key, typed);
        true
    }

    /// Drop the entries the entity has caught up with.
    ///
    /// Call this when the entity changes. A field whose live value now equals
    /// what the user typed no longer needs an overlay entry to display
    /// correctly, and keeping one would make the field ignore the *next* remote
    /// update — the user's stale text would win over a value they already agree
    /// with. Returns whether anything was dropped.
    pub fn reconcile(&mut self, live: impl Fn(FieldKey) -> String) -> bool {
        let before = self.staged.len();
        self.staged.retain(|key, typed| *typed != live(key));
        self.staged.len() != before
    }

    /// Retire the entries a commit has made redundant.
    ///
    /// A save carries a snapshot of the staged text taken before its transaction
    /// opened, and the user goes on typing while it is in flight. So an entry is
    /// retired only when the text it still holds is exactly what was written,
    /// and only when the snapshot went to the entity this overlay is pointed at
    /// — anything typed since the snapshot, and everything on an entity the form
    /// has moved off, stays. Returns whether anything was retired.
    ///
    /// A key missing from `committed` never matches, which is what separates
    /// this from [`reconcile`](Overlay::reconcile): reconcile reads the entity,
    /// where an absent field genuinely holds empty text, and this reads a list
    /// of writes, where an absent field was simply not written.
    pub(crate) fn acknowledge(&mut self, entity: EntityId, committed: &[(FieldKey, String)]) -> bool {
        if self.entity != Some(entity) {
            return false;
        }
        let before = self.staged.len();
        self.staged.retain(|key, typed| !committed.iter().any(|(written, text)| written == key && text.as_str() == typed.as_str()));
        self.staged.len() != before
    }

    /// Point the overlay at an entity, discarding text typed into a different one.
    ///
    /// Returns whether the overlay moved to a different entity — not whether
    /// keystrokes happened to be discarded. Those are not the same question, and
    /// the caller is asking the first one: what it keeps per entity is more than
    /// the staged text, and a form whose overlay was empty has still left the
    /// entity that its error message was about. Re-pointing at the same entity
    /// moves nothing and leaves the staged text alone.
    pub fn rebase(&mut self, entity: EntityId) -> bool {
        if self.entity == Some(entity) {
            return false;
        }
        self.entity = Some(entity);
        self.staged.clear();
        true
    }

    /// Point the overlay at nothing, discarding the keystrokes with the binding.
    ///
    /// A form whose entity signal goes empty has nothing to write to, so the
    /// text typed into the entity that left cannot be saved and must not be
    /// shown. Forgetting the entity as well as the text is what makes that same
    /// entity coming back count as a move: [`rebase`](Overlay::rebase) compares
    /// ids, so an overlay still remembering the old id would see no move and
    /// keep whatever it was holding. Returns whether anything OBSERVABLE was
    /// discarded — keystrokes, not the binding: the forgotten id has no reader
    /// of its own and shows up later, as the next `rebase` reporting a move,
    /// so counting it here would wake subscribers for a change nothing they
    /// can read has undergone.
    pub(crate) fn unbind(&mut self) -> bool {
        self.entity = None;
        let staged = !self.staged.is_empty();
        self.staged.clear();
        staged
    }

    /// Discard every keystroke, staying pointed at the same entity.
    pub fn clear(&mut self) { self.staged.clear(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the entity's live values.
    fn live(pairs: &'static [(FieldKey, &'static str)]) -> impl Fn(FieldKey) -> String {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v).to_owned()).unwrap_or_default()
    }

    #[test]
    fn untouched_field_displays_the_entity() {
        let overlay = Overlay::new();
        assert_eq!(overlay.displayed("name", "Ada"), "Ada");
        assert!(!overlay.is_dirty("name", "Ada"));
    }

    #[test]
    fn typing_overrides_the_entity_and_marks_the_field_dirty() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        assert_eq!(overlay.displayed("name", "Ada"), "Grace");
        assert!(overlay.is_dirty("name", "Ada"));
    }

    #[test]
    fn typing_a_field_back_to_the_entity_value_drops_the_entry() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        overlay.stage("name", "Ada", "Ada");
        assert_eq!(overlay.staged("name"), None);
        assert!(!overlay.is_dirty("name", "Ada"));
        assert!(overlay.is_empty());
    }

    #[test]
    fn typing_the_entity_value_back_during_a_commit_keeps_the_entry() {
        // The entity says "Ada", a commit carrying "Grace" is on the wire, and
        // the user types "Ada" back. The entry has to stay: "Ada" is what the
        // commit is about to overwrite, so it is a request, not agreement.
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");

        assert!(overlay.stage_during_commit("name", "Ada"));
        assert_eq!(overlay.staged("name"), Some("Ada"));
        assert!(!overlay.is_dirty("name", "Ada"), "showing and reading exactly as no entry would, for now");
        assert!(overlay.is_dirty("name", "Grace"), "and dirty the moment the commit installs what it carried");
        assert!(!overlay.stage_during_commit("name", "Ada"), "the same text again moves nothing");
    }

    #[test]
    fn a_field_with_no_entry_follows_remote_updates() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        // `topic` was never typed into, so it displays whatever arrives.
        assert_eq!(overlay.displayed("topic", "old"), "old");
        assert_eq!(overlay.displayed("topic", "new"), "new");
        assert!(!overlay.is_dirty("topic", "new"));
    }

    #[test]
    fn a_field_with_an_entry_ignores_remote_updates_until_they_agree() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        // A remote writer set something else: the user's text still wins.
        assert_eq!(overlay.displayed("name", "Alan"), "Grace");
        assert!(overlay.is_dirty("name", "Alan"));
    }

    #[test]
    fn dirtiness_is_recomputed_against_the_current_entity_value() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        // The remote caught up but `reconcile` has not run yet; the field must
        // already read as clean, because dirtiness is compared fresh.
        assert!(!overlay.is_dirty("name", "Grace"));
        assert_eq!(overlay.staged("name"), Some("Grace"));
    }

    #[test]
    fn reconcile_drops_entries_the_entity_caught_up_with() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        overlay.stage("topic", "hashing", "sorting");

        let dropped = overlay.reconcile(live(&[("name", "Grace"), ("topic", "sorting")]));

        assert!(dropped);
        assert_eq!(overlay.staged("name"), None, "the entity caught up with `name`");
        assert_eq!(overlay.staged("topic"), Some("hashing"), "`topic` still differs");
    }

    #[test]
    fn reconcile_reports_no_change_when_nothing_caught_up() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        assert!(!overlay.reconcile(live(&[("name", "Alan")])));
        assert_eq!(overlay.staged("name"), Some("Grace"));
    }

    #[test]
    fn a_reconciled_field_resumes_tracking_the_entity() {
        let mut overlay = Overlay::new();
        overlay.stage("name", "Grace", "Ada");
        overlay.reconcile(live(&[("name", "Grace")]));
        // The next remote update now shows through, rather than losing to the
        // user's stale text.
        assert_eq!(overlay.displayed("name", "Alan"), "Alan");
        assert!(!overlay.is_dirty("name", "Alan"));
    }

    #[test]
    fn rebasing_onto_another_entity_discards_staged_text() {
        let (first, second) = (EntityId::new(), EntityId::new());
        let mut overlay = Overlay::new();
        overlay.rebase(first);
        overlay.stage("name", "Grace", "Ada");

        assert!(overlay.rebase(second));
        assert!(overlay.is_empty());
        assert_eq!(overlay.entity(), Some(second));
    }

    #[test]
    fn rebasing_reports_the_move_even_when_there_was_nothing_to_discard() {
        // The answer is about the entity, not about the keystrokes: a caller
        // drops everything it holds per entity on a true, and an error message
        // belongs to the entity it was raised against whether or not the user
        // had typed anything.
        let mut overlay = Overlay::new();
        assert!(overlay.rebase(EntityId::new()), "binding for the first time is a move");
        assert!(overlay.rebase(EntityId::new()), "and so is moving on with an empty overlay");
    }

    #[test]
    fn rebasing_onto_the_same_entity_keeps_staged_text() {
        let entity = EntityId::new();
        let mut overlay = Overlay::new();
        overlay.rebase(entity);
        overlay.stage("name", "Grace", "Ada");

        assert!(!overlay.rebase(entity));
        assert_eq!(overlay.staged("name"), Some("Grace"));
    }

    #[test]
    fn acknowledging_a_commit_retires_only_the_text_it_carried() {
        let entity = EntityId::new();
        let mut overlay = Overlay::new();
        overlay.rebase(entity);
        overlay.stage("name", "Grace", "Ada");
        overlay.stage("topic", "hashing", "sorting");
        // The snapshot the transaction carried, taken before it opened. The user
        // typed on into `topic` while it was in flight.
        let committed = [("name", "Grace".to_owned()), ("topic", "hashing".to_owned())];
        overlay.stage("topic", "collation", "sorting");

        assert!(overlay.acknowledge(entity, &committed));
        assert_eq!(overlay.staged("name"), None, "the entity holds it now");
        assert_eq!(overlay.staged("topic"), Some("collation"), "newer than anything committed");
    }

    #[test]
    fn a_commit_to_another_entity_retires_nothing() {
        let (first, second) = (EntityId::new(), EntityId::new());
        let mut overlay = Overlay::new();
        overlay.rebase(second);
        overlay.stage("name", "Grace", "Ada");

        assert!(!overlay.acknowledge(first, &[("name", "Grace".to_owned())]));
        assert_eq!(overlay.staged("name"), Some("Grace"), "typed into the entity the form is on now");
    }

    #[test]
    fn a_field_absent_from_the_commit_is_not_an_empty_one() {
        // The gap `reconcile` would fall into: it reads the entity, where an
        // absent field holds empty text, so an entry staged as "" would match.
        // A commit list is not the entity — an absent field was not written.
        let entity = EntityId::new();
        let mut overlay = Overlay::new();
        overlay.rebase(entity);
        overlay.stage("topic", "", "sorting");

        assert!(!overlay.acknowledge(entity, &[("name", "Grace".to_owned())]));
        assert_eq!(overlay.staged("topic"), Some(""));
    }

    #[test]
    fn unbinding_forgets_the_entity_so_the_same_one_returning_is_a_move() {
        let entity = EntityId::new();
        let mut overlay = Overlay::new();
        overlay.rebase(entity);
        overlay.stage("name", "Grace", "Ada");

        assert!(overlay.unbind());
        assert!(overlay.is_empty());
        assert_eq!(overlay.entity(), None);
        assert!(overlay.rebase(entity), "the same entity coming back is a move again");
        assert!(!Overlay::new().unbind(), "an overlay that was never bound has nothing to discard");

        let mut clean = Overlay::new();
        clean.rebase(entity);
        assert!(!clean.unbind(), "a binding alone is not observable; only discarded keystrokes count");
        assert_eq!(clean.entity(), None, "the binding is still forgotten");
    }

    #[test]
    fn clearing_keeps_the_entity_binding() {
        let entity = EntityId::new();
        let mut overlay = Overlay::new();
        overlay.rebase(entity);
        overlay.stage("name", "Grace", "Ada");

        overlay.clear();

        assert!(overlay.is_empty());
        assert_eq!(overlay.entity(), Some(entity), "still pointed at the same entity");
    }

    #[test]
    fn empty_text_is_a_staged_value_like_any_other() {
        let mut overlay = Overlay::new();
        overlay.stage("topic", "", "sorting");
        assert_eq!(overlay.staged("topic"), Some(""));
        assert!(overlay.is_dirty("topic", "sorting"), "clearing a field is an edit");
        assert_eq!(overlay.displayed("topic", "sorting"), "");
    }
}
