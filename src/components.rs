//! Ready-made controls for a bound field.
//!
//! These are thin: each one reads its field through the form, writes keystrokes
//! back through the form, and marks itself up so a stylesheet can tell the
//! states apart. Nothing about the staged-edit rules lives here — a consumer who
//! wants a different control writes one against [`StagedForm`] directly, and
//! gets identical behaviour.
//!
//! # Styling
//!
//! There is no styling and no way to inject a design system's components — the
//! React original has slots for that, and Leptos components cannot be swapped
//! out the same way. Instead each control carries the same data attributes the
//! React original used, so a stylesheet drives the whole thing:
//!
//! - `data-field="<key>"` on the wrapper, and `data-field-type` — whatever
//!   `input_type` was given, defaulting to `text`, and always `textarea` on a
//!   [`TextArea`]
//! - `data-editing` on the wrapper, when the form is in edit mode
//! - `data-dirty` on the wrapper, the label and the control, when this field
//!   would be written by a save
//! - `data-error` on the wrapper and the control, when the last save failed on
//!   this field; the control also carries `aria-invalid`
//! - `data-can-edit` on the wrapper, when clicking this control would start
//!   editing
//!
//! Each is present-or-absent, never `="false"`, so `[data-dirty]` selects. No
//! class is added to anything, so a stylesheet's own classes are the only ones
//! present.
//!
//! That is the whole set, and three of React's are missing: `data-editing` on
//! the control itself (it is on the wrapper only), `data-has-icon` (no icons are
//! rendered), and the `emptyText` rendering that replaces a display-mode control
//! with a `<span data-field-empty>`. See the README for what a ported stylesheet
//! has to do about each.

use leptos::prelude::*;

use crate::field::FormModel;
use crate::form::StagedForm;
use crate::mode::FormMode;
use crate::overlay::FieldKey;

/// Renders the attribute only when the condition holds, the way the React
/// original writes `data-dirty={dirty || undefined}`.
fn flag(on: bool) -> Option<&'static str> { on.then_some("") }

/// Whether clicking *this control* would start editing — the form must be able
/// to start, and its trigger must be one that reacts to a click on a field.
/// Under [`EditTrigger::Explicit`](crate::EditTrigger::Explicit) it never is, and
/// a stylesheet must not draw the field as clickable.
fn clicking_here_would_edit<M: FormModel>(form: StagedForm<M>) -> bool {
    form.can_start_editing() && form.edit_trigger().field_click_starts_editing()
}

/// Where a click on the disabled control would start editing, let it through to
/// the wrapper that handles it, and keep the pointer looking like text rather
/// than like a refusal.
///
/// This asks the same question `data-can-edit` is drawn from, not "is the form
/// editing": a read-only form is not editing either, and neither is one whose
/// trigger is [`EditTrigger::Explicit`](crate::EditTrigger::Explicit), and
/// dressing up their controls as clickable would advertise a gesture that does
/// nothing. Those keep the browser's disabled cursor, which is the truth about
/// them.
fn view_mode_style<M: FormModel>(form: StagedForm<M>) -> Option<&'static str> {
    clicking_here_would_edit(form).then_some("cursor: inherit; pointer-events: none")
}

/// A single-line input bound to one field of a form.
///
/// Shows the field's staged text if the user typed into it, and the entity's
/// live value otherwise. In display mode the input is disabled and clicking it
/// starts editing, if the form's [`EditTrigger`](crate::EditTrigger) allows.
///
/// ```ignore
/// <TextInput form=form field="topic" label="Topic" placeholder="Room topic…"/>
/// ```
///
/// # Panics
/// If `field` names no field declared on the form — a wiring mistake that shows
/// up on the first render, with or without an entity bound.
#[component]
pub fn TextInput<M>(
    /// The form this field belongs to.
    form: StagedForm<M>,
    /// Which of the form's fields to render.
    field: FieldKey,
    /// Shown above the input. Omitted entirely if not given.
    #[prop(optional, into)]
    label: Option<String>,
    #[prop(optional, into)] placeholder: Option<String>,
    /// Added to the wrapper's class list.
    #[prop(optional, into)]
    class: Option<String>,
    /// The HTML input type — `"text"`, `"email"`, `"tel"`, `"url"`, `"password"`.
    /// Only affects the browser's keyboard and validation; every one of them
    /// stages a `String`.
    #[prop(optional, into)]
    input_type: Option<&'static str>,
) -> impl IntoView
where
    M: FormModel,
{
    let input_ref = NodeRef::<leptos::html::Input>::new();
    let input_type = input_type.unwrap_or("text");
    let focus_on_edit = focus_when_editing(form, input_ref);

    view! {
        <div
            class=class.unwrap_or_default()
            data-field=field
            data-field-type=input_type
            data-editing=move || flag(form.editing())
            data-dirty=move || flag(form.is_dirty(field))
            data-error=move || flag(form.field_failed(field))
            data-can-edit=move || flag(clicking_here_would_edit(form))
            on:click=move |_| focus_on_edit()
        >
            {label.map(|text| view! { <label for=field data-dirty=move || flag(form.is_dirty(field))>{text}</label> })}
            <input
                node_ref=input_ref
                id=field
                type=input_type
                prop:value=move || form.displayed(field)
                placeholder=placeholder.unwrap_or_default()
                disabled=move || !form.editing()
                style=move || view_mode_style(form)
                data-dirty=move || flag(form.is_dirty(field))
                data-error=move || flag(form.field_failed(field))
                aria-invalid=move || flag(form.field_failed(field))
                on:input=move |ev| form.stage(field, event_target_value(&ev))
            />
        </div>
    }
}

/// A multi-line input bound to one field of a form.
///
/// Identical to [`TextInput`] in every respect but the element rendered.
///
/// # Panics
/// If `field` names no field declared on the form.
#[component]
pub fn TextArea<M>(
    /// The form this field belongs to.
    form: StagedForm<M>,
    /// Which of the form's fields to render.
    field: FieldKey,
    /// Shown above the textarea. Omitted entirely if not given.
    #[prop(optional, into)]
    label: Option<String>,
    #[prop(optional, into)] placeholder: Option<String>,
    /// Added to the wrapper's class list.
    #[prop(optional, into)]
    class: Option<String>,
    /// Visible rows, passed straight to the element.
    #[prop(optional)]
    rows: Option<u32>,
) -> impl IntoView
where
    M: FormModel,
{
    let input_ref = NodeRef::<leptos::html::Textarea>::new();
    let focus_on_edit = focus_when_editing(form, input_ref);

    view! {
        <div
            class=class.unwrap_or_default()
            data-field=field
            data-field-type="textarea"
            data-editing=move || flag(form.editing())
            data-dirty=move || flag(form.is_dirty(field))
            data-error=move || flag(form.field_failed(field))
            data-can-edit=move || flag(clicking_here_would_edit(form))
            on:click=move |_| focus_on_edit()
        >
            {label.map(|text| view! { <label for=field data-dirty=move || flag(form.is_dirty(field))>{text}</label> })}
            <textarea
                node_ref=input_ref
                id=field
                rows=rows
                prop:value=move || form.displayed(field)
                placeholder=placeholder.unwrap_or_default()
                disabled=move || !form.editing()
                style=move || view_mode_style(form)
                data-dirty=move || flag(form.is_dirty(field))
                data-error=move || flag(form.field_failed(field))
                aria-invalid=move || flag(form.field_failed(field))
                on:input=move |ev| form.stage(field, event_target_value(&ev))
            ></textarea>
        </div>
    }
}

/// Click-to-edit, with the clicked control taking focus.
///
/// Returns the click handler. The focus cannot happen in the handler itself:
/// the control is still disabled at that moment, and a disabled element refuses
/// focus. So the click asks for focus and an effect grants it on the next pass,
/// once the form has re-rendered as editing. Asking is per control, which is why
/// clicking one field focuses that one and not the last one on the form.
fn focus_when_editing<M, E>(form: StagedForm<M>, node: NodeRef<E>) -> impl Fn() + Copy + 'static
where
    M: FormModel,
    E: leptos::html::ElementType + 'static,
    E::Output: leptos::wasm_bindgen::JsCast + AsRef<leptos::web_sys::HtmlElement> + Clone + 'static,
{
    let wants_focus = RwSignal::new(false);

    Effect::new(move |_| {
        if !(wants_focus.get() && form.editing()) {
            return;
        }
        if let Some(element) = node.get() {
            let element: &leptos::web_sys::HtmlElement = element.as_ref();
            let _ = element.focus();
            wants_focus.set(false);
        }
    });

    move || {
        if form.field_clicked() {
            wants_focus.set(true);
        }
    }
}

/// A button that commits the form's dirty fields.
///
/// Disabled while there is nothing to write and while a save is already running,
/// so it cannot open a second transaction over the first.
#[component]
pub fn SaveButton<M>(
    form: StagedForm<M>,
    /// Button text when idle. Defaults to "Save".
    #[prop(optional, into)]
    label: Option<String>,
    /// Button text while the save is in flight. Defaults to "Saving…".
    #[prop(optional, into)]
    saving_label: Option<String>,
    #[prop(optional, into)] class: Option<String>,
) -> impl IntoView
where
    M: FormModel,
{
    let label = label.unwrap_or_else(|| "Save".to_owned());
    let saving_label = saving_label.unwrap_or_else(|| "Saving…".to_owned());

    view! {
        <button
            type="button"
            class=class.unwrap_or_default()
            data-saving=move || flag(form.saving())
            disabled=move || form.saving() || !form.has_dirty()
            on:click=move |_| form.submit()
        >
            {move || if form.saving() { saving_label.clone() } else { label.clone() }}
        </button>
    }
}

/// A button that abandons the edit and returns the form to display.
///
/// Renders nothing outside [`FormMode::ReadWrite`]: a read-only form was never
/// editing, and an always-editing form has no display state to return to, so in
/// both cases the button would have nothing to do.
#[component]
pub fn CancelButton<M>(
    form: StagedForm<M>,
    /// Button text. Defaults to "Cancel".
    #[prop(optional, into)]
    label: Option<String>,
    #[prop(optional, into)] class: Option<String>,
) -> impl IntoView
where
    M: FormModel,
{
    let label = label.unwrap_or_else(|| "Cancel".to_owned());
    let class = class.unwrap_or_default();

    view! {
        <Show when=move || form.mode() == FormMode::ReadWrite>
            <button
                type="button"
                class=class.clone()
                disabled=move || form.saving()
                on:click=move |_| {
                    form.stop_editing();
                }
            >
                {label.clone()}
            </button>
        </Show>
    }
}
