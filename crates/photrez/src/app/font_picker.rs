//! The shared font picker: search, keyboard navigation, hover preview with
//! zero history, and persisted Recent/Favorites lists.

use gpui_kit::{ClipboardItem, Context, KeyDownEvent};

use photrez_core::document::layer_params::TextData;

use crate::services::settings::SettingsStore;
use crate::text_edit::{InputFilter, TextEditOutcome};

use super::App;

const RECENT_FONTS_KEY: &str = "photrez.recent_fonts";
const FAVORITE_FONTS_KEY: &str = "photrez.favorite_fonts";
const MAX_RECENT_FONTS: usize = 5;
const MAX_FAVORITE_FONTS: usize = 32;

/// The select ids that mount the rich font picker.
pub(crate) fn is_font_picker(id: &str) -> bool {
    matches!(id, "opt-font-family" | "prop-text-font")
}

/// One row of the picker list: a section caption or a selectable family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FontRow {
    Caption(&'static str),
    Family(String),
}

/// The ordered rows: FAVORITES -> RECENT -> ALL FONTS at rest, ranked results while searching.
pub(crate) fn font_rows(
    families: &[String],
    search: &str,
    favorites: &[String],
    recents: &[String],
) -> Vec<FontRow> {
    let query = search.trim().to_lowercase();
    if !query.is_empty() {
        let mut prefix = Vec::new();
        let mut contains = Vec::new();
        for family in families {
            let lower = family.to_lowercase();
            if lower.starts_with(&query) {
                prefix.push(family.clone());
            } else if lower.contains(&query) {
                contains.push(family.clone());
            }
        }
        prefix.extend(contains);
        return prefix.into_iter().map(FontRow::Family).collect();
    }
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    let pinned: Vec<String> = favorites
        .iter()
        .filter(|name| families.contains(name) && seen.insert((*name).clone()))
        .cloned()
        .collect();
    if !pinned.is_empty() {
        rows.push(FontRow::Caption("fontPicker.favorites"));
        rows.extend(pinned.into_iter().map(FontRow::Family));
    }
    let recent: Vec<String> = recents
        .iter()
        .filter(|name| families.contains(name) && seen.insert((*name).clone()))
        .cloned()
        .collect();
    if !recent.is_empty() {
        rows.push(FontRow::Caption("fontPicker.recent"));
        rows.extend(recent.into_iter().map(FontRow::Family));
    }
    rows.push(FontRow::Caption("fontPicker.allFonts"));
    rows.extend(
        families
            .iter()
            .filter(|name| !seen.contains(*name))
            .cloned()
            .map(FontRow::Family),
    );
    rows
}

/// The rows the picker shows: the favorites filter narrows the at-rest list only.
pub(crate) fn font_picker_rows(
    families: &[String],
    search: &str,
    favorites: &[String],
    recents: &[String],
    favorites_only: bool,
) -> Vec<FontRow> {
    if favorites_only && search.trim().is_empty() {
        let mut rows = vec![FontRow::Caption("fontPicker.favorites")];
        rows.extend(
            favorites
                .iter()
                .filter(|name| families.contains(name))
                .cloned()
                .map(FontRow::Family),
        );
        return rows;
    }
    font_rows(families, search, favorites, recents)
}

/// How many selectable rows the list has.
pub(crate) fn font_row_count(rows: &[FontRow]) -> usize {
    rows.iter()
        .filter(|row| matches!(row, FontRow::Family(_)))
        .count()
}

/// The family under the keyboard cursor.
pub(crate) fn font_cursor_family(rows: &[FontRow], cursor: usize) -> Option<String> {
    rows.iter()
        .filter_map(|row| match row {
            FontRow::Family(family) => Some(family),
            FontRow::Caption(_) => None,
        })
        .nth(cursor)
        .cloned()
}

/// The cursor position of a family in the displayed rows.
pub(crate) fn font_family_index(rows: &[FontRow], family: &str) -> usize {
    rows.iter()
        .filter_map(|row| match row {
            FontRow::Family(name) => Some(name.as_str()),
            FontRow::Caption(_) => None,
        })
        .position(|name| name == family)
        .unwrap_or(0)
}

/// Symbol and dingbat faces render their name in the UI face, not their typeface.
pub(crate) fn is_symbol_font(family: &str) -> bool {
    let name = family.to_lowercase();
    [
        "wingdings",
        "webdings",
        "symbol",
        "bookshelf symbol",
        "marlett",
        "segoe mdl2 assets",
        "segoe fluent icons",
        "segmdl2",
        "holomdl2",
    ]
    .iter()
    .any(|symbol| name.starts_with(symbol))
}

impl App {
    /// Load the persisted Recent/Favorites font lists at startup.
    pub(crate) fn load_font_preferences(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else {
            return;
        };
        let read = |key: &str| -> Vec<String> {
            settings
                .read(key)
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default()
        };
        let recent = read(RECENT_FONTS_KEY);
        let favorites = read(FAVORITE_FONTS_KEY);
        self.state.update(cx, |state, _| {
            state.recent_fonts = recent.into_iter().take(MAX_RECENT_FONTS).collect();
            state.favorite_fonts = favorites.into_iter().take(MAX_FAVORITE_FONTS).collect();
        });
    }

    fn persist_font_lists(&self, cx: &Context<Self>) {
        let Some(settings) = &self.settings else {
            return;
        };
        let state = self.state.read(cx);
        for (key, values) in [
            (RECENT_FONTS_KEY, &state.recent_fonts),
            (FAVORITE_FONTS_KEY, &state.favorite_fonts),
        ] {
            if let Ok(raw) = serde_json::to_string(values) {
                settings.write(key, &raw);
            }
        }
    }

    /// The picker's rows for the current state.
    pub(crate) fn current_font_rows(&self, cx: &Context<Self>) -> Vec<FontRow> {
        let families = super::text::font_families();
        let state = self.state.read(cx);
        font_picker_rows(
            families,
            &state.font_search,
            &state.favorite_fonts,
            &state.recent_fonts,
            state.font_favorites_only,
        )
    }

    /// Step the highlight with wrapping and preview the newly highlighted row.
    pub(crate) fn move_font_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.current_font_rows(cx);
        let count = font_row_count(&rows);
        if count == 0 {
            return;
        }
        let cursor = self.state.read(cx).font_cursor;
        let next = (cursor as isize + delta).rem_euclid(count as isize) as usize;
        self.state.update(cx, |state, _| state.font_cursor = next);
        if let Some(family) = font_cursor_family(&rows, next) {
            self.preview_font_family(family, cx);
        }
        cx.notify();
    }

    /// Preview a family on the selected text layer with no history entry.
    pub(crate) fn preview_font_family(&mut self, family: String, cx: &mut Context<Self>) {
        if self.state.read(cx).font_preview.as_deref() == Some(family.as_str()) {
            return;
        }
        self.state
            .update(cx, |state, _| state.font_preview = Some(family.clone()));
        if let Some(session) = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .filter(|session| session.insert_index.is_some())
            .cloned()
        {
            if self.gpu_viewport.healthy() {
                self.discard_text_preview();
            } else if let Some(insert_index) = session.insert_index {
                let mut draft = session.data.clone();
                draft.content = session.content.clone();
                draft.font_family = family;
                self.refresh_new_text_draft_cpu(
                    &session.layer_id,
                    insert_index,
                    (session.doc_x, session.doc_y),
                    &session.original_data,
                    &draft,
                    cx,
                );
            }
            cx.notify();
            return;
        }
        if let Some((layer_id, committed)) = self.selected_text_target(cx) {
            let mut draft = self
                .text_draft_for_layer(&layer_id, cx)
                .unwrap_or_else(|| committed.clone());
            draft.font_family = family;
            if self.gpu_viewport.healthy() {
                // The GPU frame substitutes the draft; a CPU patch would shadow it.
                self.discard_text_preview();
            } else {
                self.refresh_layer_draft_cpu(&layer_id, &committed, &draft, cx);
            }
        }
        cx.notify();
    }

    /// The live draft for a layer: the typing session when it targets it, else the committed text.
    fn text_draft_for_layer(&self, layer_id: &str, cx: &Context<Self>) -> Option<TextData> {
        if let Some(session) = self
            .state
            .read(cx)
            .text_edit
            .as_ref()
            .filter(|session| session.layer_id == layer_id)
        {
            let mut data = session.data.clone();
            data.content = session.content.clone();
            return Some(data);
        }
        let (_, layer) = self.selected_layer_for_cursor(cx).ok()?;
        (layer.id == layer_id)
            .then(|| layer.text_data.clone())
            .flatten()
    }

    /// Reinstall the CPU text preview after a GPU refusal.
    pub(crate) fn restore_text_cpu_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.color_picker_layer_preview.clone() {
            match preview {
                super::ColorPickerLayerPreview::Text {
                    layer_id,
                    committed,
                    draft,
                } => {
                    self.refresh_layer_draft_cpu(&layer_id, &committed, &draft, cx);
                }
                super::ColorPickerLayerPreview::Shape {
                    layer_id, draft, ..
                } => {
                    self.refresh_shape_draft_cpu(&layer_id, &draft, cx);
                }
            }
            cx.notify();
            return;
        }
        if let Some((layer_id, draft, _)) = self.text_stroke_drag.clone()
            && let Ok((_, layer)) = self.selected_layer_for_cursor(cx)
            && layer.id == layer_id
            && let Some(committed) = layer.text_data
        {
            self.refresh_layer_draft_cpu(&layer_id, &committed, &draft, cx);
            cx.notify();
            return;
        }
        let preview = self.state.read(cx).font_preview.clone();
        if let Some(family) = preview
            && let Some((layer_id, committed)) = self.selected_text_target(cx)
        {
            let mut draft = self
                .text_draft_for_layer(&layer_id, cx)
                .unwrap_or_else(|| committed.clone());
            draft.font_family = family;
            self.refresh_layer_draft_cpu(&layer_id, &committed, &draft, cx);
            return;
        }
        self.refresh_text_preview(cx);
    }

    /// Drop the preview and restore the committed font (or the typing draft).
    pub(crate) fn reset_font_preview(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).font_preview.is_none() {
            return;
        }
        self.state.update(cx, |state, _| state.font_preview = None);
        if self.state.read(cx).text_edit.is_some() && !self.gpu_viewport.healthy() {
            self.refresh_text_preview(cx);
        } else {
            self.discard_text_preview();
        }
        cx.notify();
    }

    /// The selected text layer as `(id, data)` for previewing.
    pub(crate) fn selected_text_target(&self, cx: &Context<Self>) -> Option<(String, TextData)> {
        let (_, layer) = self.selected_layer_for_cursor(cx).ok()?;
        let data = layer.text_data.clone()?;
        Some((layer.id.clone(), data))
    }

    /// Commit the picked family once; Recent follows only a successful apply.
    pub(crate) fn commit_font_family(&mut self, family: String, cx: &mut Context<Self>) {
        self.reset_font_preview(cx);
        self.state.update(cx, |state, _| {
            state.open_select = None;
            state.font_search.clear();
            state.font_cursor = 0;
        });
        match self.set_text_font_family(family.clone(), cx) {
            Ok(()) => {
                self.state.update(cx, |state, _| {
                    state.recent_fonts.retain(|name| name != &family);
                    state.recent_fonts.insert(0, family);
                    state.recent_fonts.truncate(MAX_RECENT_FONTS);
                });
                self.persist_font_lists(cx);
            }
            Err(error) => self.set_status_error(Some(format!("Text: {error}")), cx),
        }
        cx.notify();
    }

    /// Pin or unpin a family from a picker row.
    pub(crate) fn toggle_favorite_font(&mut self, family: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            if let Some(index) = state.favorite_fonts.iter().position(|name| name == &family) {
                state.favorite_fonts.remove(index);
            } else {
                state.favorite_fonts.push(family);
                if state.favorite_fonts.len() > MAX_FAVORITE_FONTS {
                    state.favorite_fonts.remove(0);
                }
            }
        });
        self.persist_font_lists(cx);
        cx.notify();
    }

    /// Keys while open: typed text filters, arrows navigate, Enter commits, Escape reverts.
    pub(crate) fn font_picker_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.state.read(cx).open_select else {
            return false;
        };
        if !is_font_picker(id) {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let control =
            crate::input_policy::secondary(&event.keystroke.modifiers, cfg!(target_os = "macos"));
        match key {
            "escape" => {
                self.reset_font_preview(cx);
                self.close_select(cx);
                cx.notify();
                return true;
            }
            "enter" => {
                let rows = self.current_font_rows(cx);
                if let Some(family) = font_cursor_family(&rows, self.state.read(cx).font_cursor) {
                    self.commit_font_family(family, cx);
                }
                cx.notify();
                return true;
            }
            "up" if !control => {
                self.move_font_cursor(-1, cx);
                cx.notify();
                return true;
            }
            "down" if !control => {
                self.move_font_cursor(1, cx);
                cx.notify();
                return true;
            }
            _ => {}
        }
        let outcome = self.state.update(cx, |state, _| {
            let outcome = state
                .font_search
                .handle_key(event, InputFilter::SingleLineText);
            if matches!(outcome, TextEditOutcome::Changed | TextEditOutcome::Cut(_)) {
                state.font_cursor = 0;
            }
            outcome
        });
        match outcome {
            TextEditOutcome::Ignored => {
                // Control chords must never reach the live text editor behind the picker.
                return control;
            }
            TextEditOutcome::Moved => {}
            TextEditOutcome::Changed => {
                self.reset_font_preview(cx);
            }
            TextEditOutcome::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            TextEditOutcome::Cut(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.reset_font_preview(cx);
            }
            TextEditOutcome::Paste => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let changed = self.state.update(cx, |state, _| {
                        let inserted = state
                            .font_search
                            .insert_filtered(&pasted, InputFilter::SingleLineText);
                        if inserted {
                            state.font_cursor = 0;
                        }
                        inserted
                    });
                    if changed {
                        self.reset_font_preview(cx);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    /// Clear the search query from the picker's × button.
    pub(crate) fn clear_font_search(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.font_search.clear();
            state.font_cursor = 0;
        });
        self.reset_font_preview(cx);
    }

    /// Switch the picker between the full list and pinned favorites.
    pub(crate) fn set_font_filter(&mut self, favorites_only: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state.font_favorites_only = favorites_only;
            state.font_cursor = 0;
        });
        self.reset_font_preview(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn families() -> Vec<String> {
        ["Arial", "Arial Black", "Courier New", "Georgia"]
            .into_iter()
            .map(String::from)
            .collect()
    }

    #[test]
    fn rest_rows_group_favorites_then_recents_then_all() {
        let rows = font_rows(
            &families(),
            "",
            &["Georgia".to_string()],
            &["Arial".to_string()],
        );
        assert_eq!(
            rows,
            vec![
                FontRow::Caption("fontPicker.favorites"),
                FontRow::Family("Georgia".to_string()),
                FontRow::Caption("fontPicker.recent"),
                FontRow::Family("Arial".to_string()),
                FontRow::Caption("fontPicker.allFonts"),
                FontRow::Family("Arial Black".to_string()),
                FontRow::Family("Courier New".to_string()),
            ],
            "pinned first, recent second, no repeats"
        );
        assert_eq!(font_row_count(&rows), 4);
        assert_eq!(
            font_cursor_family(&rows, 1),
            Some("Arial".to_string()),
            "the cursor counts families, not captions"
        );
    }

    #[test]
    fn search_ranks_prefix_matches_before_substrings() {
        let rows = font_rows(&families(), "ari", &[], &[]);
        assert_eq!(
            rows,
            vec![
                FontRow::Family("Arial".to_string()),
                FontRow::Family("Arial Black".to_string()),
            ]
        );
        let rows = font_rows(&families(), "new", &[], &[]);
        assert_eq!(rows, vec![FontRow::Family("Courier New".to_string())]);
        assert!(font_rows(&families(), "zzz", &[], &[]).is_empty());
    }

    #[test]
    fn the_cursor_finds_the_active_family_in_grouped_rows() {
        let rows = font_rows(
            &families(),
            "",
            &["Georgia".to_string()],
            &["Arial".to_string()],
        );
        assert_eq!(font_family_index(&rows, "Georgia"), 0, "pinned row");
        assert_eq!(font_family_index(&rows, "Arial"), 1, "recent row");
        assert_eq!(font_family_index(&rows, "Arial Black"), 2, "all-fonts row");
        assert_eq!(font_family_index(&rows, "Unknown"), 0, "fallback");
    }

    #[test]
    fn symbol_faces_are_flagged() {
        assert!(is_symbol_font("Wingdings"));
        assert!(is_symbol_font("Segoe MDL2 Assets"));
        assert!(is_symbol_font("Bookshelf Symbol 7"));
        assert!(!is_symbol_font("Arial"));
    }
}
