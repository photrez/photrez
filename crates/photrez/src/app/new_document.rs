//! New Document dialog: category tabs, preset grid, and the size form.
//! Size lives in pixels; width/height fields carry display text in the chosen unit.

use std::time::{Duration, Instant};

use gpui_kit::{ClipboardItem, Context, KeyDownEvent, Window};

use crate::state::{DialogId, NewDocCategory, NewDocField, NewDocumentSession};
use crate::text_edit::{InputFilter, TextEditOutcome};
use crate::units::DimensionUnit;

use super::App;

/// Native clicks carry no reliable click count, so a second press landing inside
/// this window counts as one double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Text fields in tab order; `AppState::new_document_field_index` must stay in step.
const FIELDS: [NewDocField; 3] = [NewDocField::Name, NewDocField::Width, NewDocField::Height];

impl App {
    /// The focused field, or `None` outside the form; typing follows this, not a stored index.
    fn focused_new_doc_field(&self, window: &Window, cx: &gpui_kit::App) -> Option<NewDocField> {
        let state = self.state.read(cx);
        FIELDS.iter().copied().find(|field| {
            state
                .new_document_field_focus(*field)
                .is_some_and(|handle| handle.is_focused(window))
        })
    }

    /// Point the form at the focused field and commit the one it leaves, like a field click.
    fn follow_new_document_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(focused) = self.focused_new_doc_field(window, cx) else {
            return;
        };
        let current = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .and_then(|session| session.field);
        if current == Some(focused) {
            return;
        }
        if let Some(current) = current {
            self.commit_new_document_dimension(current, cx);
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.new_document.as_mut() {
                session.field = Some(focused);
                match focused {
                    NewDocField::Width => session.width_text.select_all(),
                    NewDocField::Height => session.height_text.select_all(),
                    NewDocField::Name => {}
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn open_new_document(&mut self, cx: &mut Context<Self>) {
        // The startup Recovery prompt owns the window until the user chooses.
        // Opening New Document over it would drop that choice, and any bridge
        // consent stays deferred until the prompt closes.
        if self.state.read(cx).active_dialog == Some(DialogId::Recovery) {
            return;
        }
        // Any route that opens New Document must not lose the consent prompt.
        #[cfg(feature = "agent-bridge")]
        self.record_displaced_consent(cx);
        self.state.update(cx, |state, _| {
            state.open_menu = None;
            state.new_document = Some(NewDocumentSession::default());
            state.open_dialog(DialogId::NewDocument);
        });
        self.pending_new_document_focus = true;
        cx.notify();
    }

    pub(crate) fn close_new_document(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.new_document = None;
            state.active_dialog = None;
        });
        self.maybe_show_pending_bridge_consent(cx);
        cx.notify();
    }

    pub(crate) fn dismiss_new_document_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .is_some_and(|session| session.unit_open || session.background_open);
        if open {
            self.state.update(cx, |state, _| {
                if let Some(session) = state.new_document.as_mut() {
                    session.unit_open = false;
                    session.background_open = false;
                }
            });
            cx.notify();
        }
        open
    }

    pub(crate) fn select_new_doc_category(
        &mut self,
        category: NewDocCategory,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.new_document.as_mut() {
                session.category = category;
            }
        });
        cx.notify();
    }

    pub(crate) fn focus_new_doc_field(
        &mut self,
        field: NewDocField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .and_then(|session| session.field);
        if let Some(current) = current {
            self.commit_new_document_dimension(current, cx);
        }
        self.state.update(cx, |state, _| {
            if let Some(session) = state.new_document.as_mut() {
                session.field = Some(field);
                match field {
                    NewDocField::Width => session.width_text.select_all(),
                    NewDocField::Height => session.height_text.select_all(),
                    NewDocField::Name => {}
                }
                session.unit_open = false;
                session.background_open = false;
            }
        });
        // Focus the field itself, so a pointer click and a Tab leave the same state.
        let handle = self.state.read(cx).new_document_field_focus(field);
        match handle {
            Some(handle) => window.focus(&handle, cx),
            None => window.focus(&self.new_document_focus, cx),
        }
        cx.notify();
    }

    /// Apply a preset and create the document on a second press; returns `true`
    /// when it created one.
    pub(crate) fn click_new_document_preset(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut session) = self.state.read(cx).new_document.clone() else {
            return false;
        };
        let Some(preset) = session.category.presets().get(index).copied() else {
            return false;
        };
        session.apply_preset(&preset);
        let now = Instant::now();
        let double = session
            .last_preset
            .is_some_and(|(last, at)| last == index && now.duration_since(at) <= DOUBLE_CLICK);
        session.last_preset = if double { None } else { Some((index, now)) };
        self.state.update(cx, |state, _| {
            if let Some(current) = state.new_document.as_mut() {
                *current = session;
            }
        });
        if double {
            self.create_new_document(cx);
        } else {
            cx.notify();
        }
        double
    }

    pub(crate) fn blur_new_document_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .and_then(|session| session.field)
        else {
            return;
        };
        self.inline_text_mouse_up(cx);
        self.commit_new_document_dimension(field, cx);
        self.state.update(cx, |state, _| {
            if let Some(session) = state.new_document.as_mut() {
                session.field = None;
            }
        });
        window.focus(&self.new_document_focus, cx);
        cx.notify();
    }

    fn commit_new_document_dimension(&mut self, field: NewDocField, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.new_document.as_mut() {
                session.commit_dimension(field);
            }
        });
    }

    pub(crate) fn create_new_document(&mut self, cx: &mut Context<Self>) {
        self.commit_new_document_dimension(NewDocField::Width, cx);
        self.commit_new_document_dimension(NewDocField::Height, cx);
        let Some(session) = self.state.read(cx).new_document.clone() else {
            return;
        };
        let result = self.create_new_named_document(
            session.name.as_str().to_string(),
            session.width_px,
            session.height_px,
            session.background,
            cx,
        );
        match result {
            Ok(()) => {
                self.state.update(cx, |state, _| state.new_document = None);
                self.maybe_show_pending_bridge_consent(cx);
                self.set_status_error(None, cx);
            }
            Err(error) => self.set_status_error(Some(format!("New: {error}")), cx),
        }
    }

    pub(crate) fn new_document_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        // The platform applies Tab before this handler runs, so the session
        // follows the field that ended up focused.
        self.follow_new_document_focus(window, cx);
        let panel_open = self
            .state
            .read(cx)
            .new_document
            .as_ref()
            .is_some_and(|session| session.unit_open || session.background_open);
        if key == "escape" {
            if panel_open {
                self.dismiss_new_document_panel(cx);
            } else {
                self.close_new_document(cx);
            }
            return true;
        }
        if key == " " || key == "space" {
            if panel_open {
                self.dismiss_new_document_panel(cx);
                return true;
            }
            if self
                .state
                .read(cx)
                .new_document
                .as_ref()
                .is_some_and(|session| session.field.is_none())
            {
                self.create_new_document(cx);
                return true;
            }
        }
        match key {
            "enter" => {
                self.create_new_document(cx);
                true
            }
            _ => {
                let (field, unit) = {
                    let Some(session) = self.state.read(cx).new_document.as_ref() else {
                        return false;
                    };
                    let Some(field) = session.field else {
                        return false;
                    };
                    (field, session.unit)
                };
                let filter = match field {
                    NewDocField::Name => InputFilter::SingleLineText,
                    NewDocField::Width | NewDocField::Height => InputFilter::Numeric {
                        allow_decimal: unit != DimensionUnit::Px,
                        allow_negative: false,
                        max_len: None,
                    },
                };
                let outcome = self.state.update(cx, |state, _| {
                    let Some(session) = state.new_document.as_mut() else {
                        return TextEditOutcome::Ignored;
                    };
                    let buffer = match field {
                        NewDocField::Name => &mut session.name,
                        NewDocField::Width => &mut session.width_text,
                        NewDocField::Height => &mut session.height_text,
                    };
                    buffer.handle_key(event, filter)
                });
                match outcome {
                    TextEditOutcome::Ignored => false,
                    TextEditOutcome::Moved | TextEditOutcome::Changed => {
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        true
                    }
                    TextEditOutcome::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.notify();
                        true
                    }
                    TextEditOutcome::Paste => {
                        if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text())
                        {
                            self.state.update(cx, |state, _| {
                                if let Some(session) = state.new_document.as_mut() {
                                    let buffer = match field {
                                        NewDocField::Name => &mut session.name,
                                        NewDocField::Width => &mut session.width_text,
                                        NewDocField::Height => &mut session.height_text,
                                    };
                                    buffer.insert_filtered(&pasted, filter);
                                }
                            });
                            cx.notify();
                        }
                        true
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn new_document_form_for_test(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<NewDocumentSession> {
        self.state.read(cx).new_document.clone()
    }
}
