//! The read/edit/write mode machine.

/// What a form lets the user do with the entity behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormMode {
    /// Display only. The user can never enter edit mode, so nothing is ever
    /// staged and the save controls never appear.
    Read,
    /// Display first, edit on request. The form starts showing the entity and
    /// enters edit mode on whatever gesture [`EditTrigger`] names.
    #[default]
    ReadWrite,
    /// Always editing. There is no display state to return to, so cancelling is
    /// meaningless and the edit trigger is never consulted.
    ///
    /// This still edits an entity that already exists. React-forms uses its
    /// write-only mode for creating one too; this crate does not create entities
    /// at all, because building a new model from staged strings needs more than
    /// the two closures a field carries. See the README's rough edges.
    Write,
}

/// What gesture puts a [`FormMode::ReadWrite`] form into edit mode.
///
/// Ignored in the other two modes, which have no transition to trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditTrigger {
    /// Clicking any bound field starts editing, and that field takes focus.
    #[default]
    Field,
    /// Clicking anywhere in the form starts editing.
    Form,
    /// Nothing implicit starts editing; only a call to
    /// [`StagedForm::start_editing`](crate::StagedForm::start_editing) — an
    /// explicit edit button, typically — does.
    Explicit,
}

impl EditTrigger {
    /// Whether clicking a bound field should start editing.
    ///
    /// True under `Form` as well as `Field`: a field is part of the form, so a
    /// setting that says "clicking anywhere starts editing" must include the
    /// fields themselves.
    pub fn field_click_starts_editing(self) -> bool { matches!(self, Self::Field | Self::Form) }

    /// Whether clicking the form's container, away from any field, should start
    /// editing.
    pub fn container_click_starts_editing(self) -> bool { matches!(self, Self::Form) }
}

/// Whether the form is currently editing, and whether it is allowed to be.
///
/// [`FormMode`] fixes the answer outright in two of the three modes; the
/// requested flag only matters in the third.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeState {
    mode: FormMode,
    /// Whether the user has asked to edit. Only consulted in `ReadWrite`.
    requested: bool,
}

impl Default for ModeState {
    fn default() -> Self { Self::new(FormMode::default()) }
}

impl ModeState {
    /// A form in `mode`, not yet asked to edit.
    pub fn new(mode: FormMode) -> Self { Self { mode, requested: false } }

    /// The mode this form was built in.
    pub fn mode(&self) -> FormMode { self.mode }

    /// Whether the form is editing right now.
    pub fn editing(&self) -> bool {
        match self.mode {
            FormMode::Read => false,
            FormMode::Write => true,
            FormMode::ReadWrite => self.requested,
        }
    }

    /// Whether an edit gesture could ever do anything — false in `Read`, and
    /// false in `Write`, which is already editing. Controls that offer to start
    /// editing use this to decide whether to render at all.
    pub fn can_start(&self) -> bool { self.mode == FormMode::ReadWrite && !self.requested }

    /// Ask to edit. Returns whether the form actually entered edit mode, so a
    /// caller can fire an `on_start_editing` callback exactly once.
    pub fn start(&mut self) -> bool {
        if !self.can_start() {
            return false;
        }
        self.requested = true;
        true
    }

    /// Stop editing. Returns whether the form actually left edit mode; the
    /// caller discards the overlay on a true.
    pub fn stop(&mut self) -> bool {
        if self.mode != FormMode::ReadWrite || !self.requested {
            return false;
        }
        self.requested = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_forms_never_edit() {
        let mut state = ModeState::new(FormMode::Read);
        assert!(!state.editing());
        assert!(!state.can_start());
        assert!(!state.start());
        assert!(!state.editing());
    }

    #[test]
    fn write_only_forms_always_edit() {
        let mut state = ModeState::new(FormMode::Write);
        assert!(state.editing());
        assert!(!state.can_start(), "already editing; nothing to start");
        assert!(!state.stop(), "there is no display state to return to");
        assert!(state.editing());
    }

    #[test]
    fn read_write_forms_start_out_displaying() {
        let state = ModeState::new(FormMode::ReadWrite);
        assert!(!state.editing());
        assert!(state.can_start());
    }

    #[test]
    fn read_write_forms_toggle() {
        let mut state = ModeState::new(FormMode::ReadWrite);
        assert!(state.start());
        assert!(state.editing());
        assert!(state.stop());
        assert!(!state.editing());
    }

    #[test]
    fn a_repeated_gesture_reports_no_transition() {
        let mut state = ModeState::new(FormMode::ReadWrite);
        assert!(state.start());
        assert!(!state.start(), "already editing");
        assert!(state.stop());
        assert!(!state.stop(), "already displaying");
    }

    #[test]
    fn read_write_is_the_default_mode() {
        assert_eq!(ModeState::default().mode(), FormMode::ReadWrite);
        assert_eq!(EditTrigger::default(), EditTrigger::Field);
    }

    #[test]
    fn clicking_a_field_starts_editing_under_both_click_triggers() {
        assert!(EditTrigger::Field.field_click_starts_editing());
        assert!(EditTrigger::Form.field_click_starts_editing());
        assert!(!EditTrigger::Explicit.field_click_starts_editing());
    }

    #[test]
    fn only_the_form_trigger_reacts_to_a_click_away_from_a_field() {
        assert!(!EditTrigger::Field.container_click_starts_editing());
        assert!(EditTrigger::Form.container_click_starts_editing());
        assert!(!EditTrigger::Explicit.container_click_starts_editing());
    }
}
