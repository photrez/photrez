//! Inline layer rename: a focused row field buffers characters and commits
//! `Command::Rename` on Enter or focus loss.

use gpui_kit::{Context, KeyDownEvent, Window};
use photrez_core::protocol::Command;

use crate::state::RenameSession;

use super::App;

impl App {
    pub(crate) fn begin_rename_layer(
        &mut self,
        layer_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .active_document
            .as_ref()
            .and_then(|document| self.sessions.get(&document.doc_id))
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| {
                content
                    .layers
                    .iter()
                    .find(|layer| layer.id == layer_id)
                    .map(|layer| layer.name.clone())
            })
        else {
            return;
        };
        self.state.update(cx, |state, _| {
            state.rename_layer = Some(RenameSession {
                layer_id,
                content: name,
                select_all: true,
            });
        });
        let focus = self.state.read(cx).focus.rename_field.clone();
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_rename_layer(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| state.rename_layer = None);
        cx.notify();
    }

    /// F2 opens the inline rename for the primary selected layer.
    pub(crate) fn workspace_rename_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "f2" {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform {
            return;
        }
        if self.shortcut_input_blocked(cx) || self.state.read(cx).rename_layer.is_some() {
            return;
        }
        let selected = {
            let state = self.state.read(cx);
            state
                .layers
                .iter()
                .find(|row| row.id == state.selected_layer)
                .filter(|row| state.selected_layers.contains(&row.id))
                .and_then(|row| row.core_id.clone())
        };
        if let Some(core_id) = selected {
            self.begin_rename_layer(core_id, window, cx);
        }
    }

    /// Insert text at the end of the buffer, replacing the opening full selection first.
    pub(crate) fn rename_type(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(session) = state.rename_layer.as_mut() {
                if session.select_all {
                    session.content.clear();
                    session.select_all = false;
                }
                session.content.push_str(text);
            }
        });
        cx.notify();
    }

    /// Route one key into the buffer; the opening selection makes the first keystroke replace it.
    pub(crate) fn rename_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.cancel_rename_layer(cx);
                true
            }
            "enter" => {
                self.commit_rename_layer_reporting(cx);
                true
            }
            "space" => {
                if event.keystroke.modifiers.control
                    || event.keystroke.modifiers.alt
                    || event.keystroke.modifiers.platform
                {
                    return false;
                }
                self.rename_type(" ", cx);
                true
            }
            "backspace" => {
                self.state.update(cx, |state, _| {
                    if let Some(session) = state.rename_layer.as_mut() {
                        if session.select_all {
                            session.content.clear();
                            session.select_all = false;
                        } else {
                            session.content.pop();
                        }
                    }
                });
                cx.notify();
                true
            }
            _ => {
                if event.keystroke.modifiers.control
                    || event.keystroke.modifiers.alt
                    || event.keystroke.modifiers.platform
                {
                    return false;
                }
                let text = event
                    .keystroke
                    .key_char
                    .clone()
                    .unwrap_or_else(|| event.keystroke.key.clone());
                if text.chars().count() == 1 && !text.chars().any(char::is_control) {
                    self.rename_type(&text, cx);
                    true
                } else {
                    false
                }
            }
        }
    }

    pub(crate) fn commit_rename_layer(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(session) = self.state.read(cx).rename_layer.clone() else {
            return Ok(());
        };
        let name = session.content.trim().to_string();
        if name.is_empty() {
            return Err("the layer name cannot be empty".to_string());
        }
        let doc_id = self.active_doc_id()?;
        let unchanged = self
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| {
                content
                    .layers
                    .iter()
                    .find(|layer| layer.id == session.layer_id)
            })
            .is_some_and(|layer| layer.name == name);
        self.state.update(cx, |state, _| state.rename_layer = None);
        if unchanged {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::Rename {
                id: session.layer_id,
                name,
            },
            true,
            cx,
        )
    }

    /// Commit and surface the result the way Enter does.
    pub(crate) fn commit_rename_layer_reporting(&mut self, cx: &mut Context<Self>) {
        match self.commit_rename_layer(cx) {
            Ok(()) => self.set_status_error(None, cx),
            Err(error) => self.set_status_error(Some(format!("Rename: {error}")), cx),
        }
    }

    #[cfg(test)]
    pub(crate) fn rename_content_for_test(&self, cx: &gpui_kit::App) -> Option<String> {
        self.state
            .read(cx)
            .rename_layer
            .as_ref()
            .map(|session| session.content.clone())
    }
}
