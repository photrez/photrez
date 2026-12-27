//! Structural layer operations that need pixels: composite or copy the source,
//! seed the new layer, then apply the metadata history entry. Removed-layer
//! buffers are kept so undo can re-link them.

use gpui_kit::Context;
use photrez_core::document::content::{BlendMode, LayerType, PtzDocumentContent, PtzLayer};
use photrez_core::protocol::{Command, LockKind};
use photrez_core::render::compositor::{CompositedRgba, composite_layers_with_font_data};
use std::sync::Arc;

use super::App;
use super::canvas_input::next_layer_id;

/// What a new layer starts with: explicit RGBA bytes or a blank sparse grid.
pub(crate) enum LayerSeed {
    Rgba(CompositedRgba),
    Empty { width: u32, height: u32 },
}

#[cfg(test)]
thread_local! {
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block"
    )]
    static FAIL_NEXT_STRUCTURAL_APPLY: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "the initializer already uses a const block"
    )]
    static FAIL_NEXT_STRUCTURAL_REFRESH: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn fail_next_structural_apply_for_test() {
    FAIL_NEXT_STRUCTURAL_APPLY.with(|flag| flag.set(true));
}

#[cfg(test)]
pub(crate) fn fail_next_structural_refresh_for_test() {
    FAIL_NEXT_STRUCTURAL_REFRESH.with(|flag| flag.set(true));
}

/// A structural apply failure plus whether the command reached the document.
/// A seeded buffer may roll back only when the command was refused: once it
/// applied, the layer belongs to `document.view()` and its history.
#[derive(Debug)]
pub(crate) struct ApplyFailure {
    message: String,
    command_applied: bool,
}

impl ApplyFailure {
    pub(crate) fn rejected(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            command_applied: false,
        }
    }

    pub(crate) fn after_apply(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            command_applied: true,
        }
    }

    pub(crate) fn command_applied(&self) -> bool {
        self.command_applied
    }

    pub(crate) fn into_message(self) -> String {
        self.message
    }
}

/// Test-only fault injection: one queued failure for the next structural
/// command apply, so rollback after a seeded buffer is reachable.
pub(crate) fn injected_structural_failure() -> Option<String> {
    #[cfg(test)]
    {
        FAIL_NEXT_STRUCTURAL_APPLY.with(|flag| {
            flag.replace(false)
                .then(|| "injected structural apply failure".to_string())
        })
    }
    #[cfg(not(test))]
    {
        None
    }
}

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct DuplicateLayerAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct NewLayerAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SelectAllLayersAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct MergeLayerDownAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FlattenDocumentAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct StampVisibleAction;

#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct SetLayerOpacityDigit(pub u8);

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct MoveLayerUpAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct MoveLayerDownAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct MoveLayerToTopAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct MoveLayerToBottomAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FlipLayerHorizontalAction;

#[derive(Clone, PartialEq, Debug, Default, gpui_kit::Action)]
#[action(namespace = photrez, no_json)]
pub(crate) struct FlipLayerVerticalAction;

fn next_new_layer_name(names: &[String]) -> String {
    let mut highest = 0u32;
    for name in names {
        if let Some(number) = name
            .strip_prefix("Layer ")
            .and_then(|rest| rest.parse::<u32>().ok())
        {
            highest = highest.max(number);
        }
    }
    format!("Layer {}", highest + 1)
}

impl App {
    pub(crate) fn duplicate_layer_action(
        &mut self,
        _: &DuplicateLayerAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.duplicate_selected_layer(cx);
        self.report_layer_op(result, cx);
    }

    pub(crate) fn merge_layer_down_action(
        &mut self,
        _: &MergeLayerDownAction,
        cx: &mut Context<Self>,
    ) {
        let result = if self.selected_layer_count(cx) > 1 {
            self.merge_selected_layers(cx)
        } else {
            self.merge_selected_layer_down(cx)
        };
        self.report_layer_op(result, cx);
    }

    pub(crate) fn stamp_visible_action(&mut self, _: &StampVisibleAction, cx: &mut Context<Self>) {
        let result = self.stamp_visible(cx);
        self.report_layer_op(result, cx);
    }

    pub(crate) fn new_layer_action(&mut self, _: &NewLayerAction, cx: &mut Context<Self>) {
        self.add_empty_layer(cx);
    }

    pub(crate) fn select_all_layers_action(
        &mut self,
        _: &SelectAllLayersAction,
        cx: &mut Context<Self>,
    ) {
        self.select_all_layers(cx);
    }

    pub(crate) fn set_layer_opacity_digit_action(
        &mut self,
        action: &SetLayerOpacityDigit,
        cx: &mut Context<Self>,
    ) {
        let opacity = if action.0 == 0 {
            1.0
        } else {
            f64::from(action.0) / 10.0
        };
        let Ok((_, layer)) = self.selected_layer(cx) else {
            return;
        };
        if layer.locked || (layer.opacity - opacity).abs() < 1e-6 {
            return;
        }
        let result = self.set_selected_layer_opacity(opacity, cx);
        self.report_layer_op(result, cx);
    }

    fn move_active_layer_to(
        &mut self,
        target: fn(usize, usize, bool) -> Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Ok((doc_id, layer)) = self.selected_layer(cx) else {
            return;
        };
        if layer.is_background == Some(true) {
            return;
        }
        let Some(session) = self.sessions.get(&doc_id) else {
            return;
        };
        let snapshot = session.loaded_document().content_snapshot();
        let len = snapshot.layers.len();
        let Some(from_index) = snapshot.layers.iter().position(|item| item.id == layer.id) else {
            return;
        };
        let has_background = snapshot
            .layers
            .last()
            .is_some_and(|item| item.is_background == Some(true));
        let Some(to_index) = target(from_index, len, has_background) else {
            return;
        };
        if to_index == from_index {
            return;
        }
        let result = self.apply_core_command(
            &doc_id,
            Command::Reorder {
                id: layer.id,
                to: to_index,
            },
            true,
            cx,
        );
        self.report_layer_op(result, cx);
    }

    pub(crate) fn move_layer_up_action(&mut self, _: &MoveLayerUpAction, cx: &mut Context<Self>) {
        self.move_active_layer_to(|from, _, _| from.checked_sub(1), cx);
    }

    pub(crate) fn move_layer_down_action(
        &mut self,
        _: &MoveLayerDownAction,
        cx: &mut Context<Self>,
    ) {
        self.move_active_layer_to(
            |from, len, has_bg| {
                let max = if has_bg {
                    len.saturating_sub(2)
                } else {
                    len.saturating_sub(1)
                };
                (from < max).then_some(from + 1)
            },
            cx,
        );
    }

    pub(crate) fn move_layer_to_top_action(
        &mut self,
        _: &MoveLayerToTopAction,
        cx: &mut Context<Self>,
    ) {
        self.move_active_layer_to(|from, _, _| (from > 0).then_some(0), cx);
    }

    pub(crate) fn move_layer_to_bottom_action(
        &mut self,
        _: &MoveLayerToBottomAction,
        cx: &mut Context<Self>,
    ) {
        self.move_active_layer_to(
            |from, len, has_bg| {
                let max = if has_bg {
                    len.saturating_sub(2)
                } else {
                    len.saturating_sub(1)
                };
                (from < max).then_some(max)
            },
            cx,
        );
    }

    pub(crate) fn flip_layer_horizontal_action(
        &mut self,
        _: &FlipLayerHorizontalAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.flip_selected_layer(true, cx);
        self.report_layer_op(result, cx);
    }

    pub(crate) fn flip_layer_vertical_action(
        &mut self,
        _: &FlipLayerVerticalAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.flip_selected_layer(false, cx);
        self.report_layer_op(result, cx);
    }

    /// Composite every visible layer into a new top raster layer, keeping the sources.
    pub(crate) fn stamp_visible(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.commit_text_edit(cx)?;
        let (doc_id, content) = {
            let doc_id = self.active_doc_id()?;
            let content = self.content(&doc_id)?;
            (doc_id, content)
        };
        let visible: Vec<PtzLayer> = content
            .layers
            .iter()
            .filter(|layer| layer.visible)
            .cloned()
            .collect();
        if visible.is_empty() {
            return Err("there are no visible layers to stamp".to_string());
        }
        let new_id = self.next_unused_layer_id(&doc_id)?;
        let command = Command::AddLayer {
            id: new_id.clone(),
            name: "Stamp Visible".to_string(),
            width: content.width,
            height: content.height,
            index: 0,
            x: None,
            y: None,
            layer_type: Some(LayerType::Raster),
            shape_params: None,
            text_data: None,
        };
        self.composite_and_commit(
            &doc_id,
            content,
            visible,
            new_id,
            command,
            Some(true),
            "Stamp Visible",
            cx,
        )?;
        cx.notify();
        Ok(())
    }

    pub(crate) fn flatten_document_action(
        &mut self,
        _: &FlattenDocumentAction,
        cx: &mut Context<Self>,
    ) {
        let result = self.flatten_document(cx);
        self.report_layer_op(result, cx);
    }

    fn report_layer_op(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.set_status_error(None, cx),
            // A refusal posts one toast; the status bar is not a second copy.
            Err(error) => self.show_toast(error, crate::state::ToastSeverity::Warn, cx),
        }
        cx.notify();
    }

    pub(crate) fn report_layer_op_for_view(
        &mut self,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.report_layer_op(result, cx);
    }

    pub(crate) fn duplicate_selected_layer(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.duplicate_selected_layer_id(cx).map(|_| ())
    }

    /// A layer id that neither the live stack nor an undo-resident pixel
    /// buffer holds, so seeding cannot overwrite pixels or history.
    pub(crate) fn next_unused_layer_id(&self, doc_id: &str) -> Result<String, String> {
        self.next_unused_layer_ids(doc_id, 1)?
            .pop()
            .ok_or_else(|| "no layer id was allocated".to_string())
    }

    /// The batch form of [`Self::next_unused_layer_id`]: every id is distinct
    /// from the document's ids and from the rest of the batch.
    pub(crate) fn next_unused_layer_ids(
        &self,
        doc_id: &str,
        count: usize,
    ) -> Result<Vec<String>, String> {
        let document = &self
            .sessions
            .get(doc_id)
            .ok_or_else(|| "the document is not open".to_string())?
            .loaded_document()
            .document;
        let mut reserved = std::collections::HashSet::with_capacity(count);
        let mut ids = Vec::with_capacity(count);
        while ids.len() < count {
            let id = next_layer_id();
            if reserved.contains(&id)
                || document.get_layer(&id).is_some()
                || document.view().layers.iter().any(|layer| layer.id == id)
            {
                continue;
            }
            reserved.insert(id.clone());
            ids.push(id);
        }
        Ok(ids)
    }

    /// Duplicate and return the new layer id, selecting the duplicate.
    pub(crate) fn duplicate_selected_layer_id(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let ids: Vec<String> = self.selected_core_ids(cx);
        let ids: Vec<String> = if ids.is_empty() {
            let (_, layer) = self.selected_layer(cx)?;
            vec![layer.id]
        } else {
            ids
        };
        let (doc_id, content) = self.active_content()?;
        let new_ids = self.next_unused_layer_ids(&doc_id, ids.len())?;
        let layers = content.layers;
        let mut seeded: Vec<String> = Vec::new();
        let outcome = (|| -> Result<(), ApplyFailure> {
            for (src_id, new_id) in ids.iter().zip(new_ids.iter()) {
                let Some(layer) = layers.iter().find(|l| &l.id == src_id).cloned() else {
                    continue;
                };
                if !matches!(layer.layer_type, LayerType::Raster) {
                    continue;
                }
                let canonical = self
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().document.get_layer(&layer.id))
                    .ok_or_else(|| ApplyFailure::rejected("a selected layer has no pixel store"))?;
                self.seed_layer_state(
                    &doc_id,
                    new_id,
                    canonical.width,
                    canonical.height,
                    canonical.current_state(),
                )
                .map_err(ApplyFailure::rejected)?;
                seeded.push(new_id.clone());
            }
            self.apply_structural(
                &doc_id,
                Command::DuplicateLayers {
                    ids,
                    new_ids: new_ids.clone(),
                },
                cx,
            )
        })();
        if let Err(error) = outcome {
            if !error.command_applied()
                && let Some(session) = self.sessions.get_mut(&doc_id)
            {
                for id in &seeded {
                    session.loaded_document_mut().document.remove_layer(id);
                }
            }
            return Err(error.into_message());
        }
        self.state.update(cx, |state, _| {
            let new_rows: Vec<u64> = new_ids
                .iter()
                .filter_map(|new_id| {
                    state
                        .layers
                        .iter()
                        .find(|row| row.core_id.as_deref() == Some(new_id.as_str()))
                        .map(|row| row.id)
                })
                .collect();
            if !new_rows.is_empty() {
                state.selected_layer = new_rows[0];
                state.selected_layers = new_rows;
            }
        });
        let Some(first) = new_ids.into_iter().next() else {
            return Err("the duplicate selection was empty".to_string());
        };
        cx.notify();
        Ok(first)
    }

    pub(crate) fn reset_selected_transform(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer_for_cursor(cx)?;
        let blocked = layer.locked
            || (crate::app::transform_geometry::effective_lock_position(&layer)
                && (layer.transform.x != 0.0 || layer.transform.y != 0.0))
            || (crate::app::transform_geometry::effective_lock_rotation(&layer)
                && layer.transform.rotation != 0.0);
        if blocked {
            return Ok(());
        }
        let unchanged = layer.transform.x == 0.0
            && layer.transform.y == 0.0
            && layer.transform.scale_x == 1.0
            && layer.transform.scale_y == 1.0
            && layer.transform.rotation == 0.0
            && !layer.transform.flip_h
            && !layer.transform.flip_v;
        if unchanged {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::TransformLayer {
                id: layer.id,
                transform: photrez_core::protocol::TransformPatch {
                    x: 0.0,
                    y: 0.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: Some(false),
                    flip_v: Some(false),
                },
            },
            true,
            cx,
        )
    }

    /// Rasterize a parametric layer to a plain raster (`RasterizeLayer`): the host
    /// renders the bitmap because the store keeps parametric layers metadata-only.
    /// The Layer menu and the layer context menu are the entry points.
    pub(crate) fn rasterize_selected_layer(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        use photrez_core::protocol::RasterizePixels;
        self.commit_text_edit(cx)?;
        let (doc_id, layer) = self.selected_layer(cx)?;
        if layer.locked {
            return Err("the selected layer is locked".to_string());
        }
        let rendered = match layer.layer_type {
            // The compositor paints empty text as a transparent 1x1 bitmap;
            // the text rasterizer rejects empty ink, so materialize the same
            // bitmap here as the agent paths do.
            LayerType::Text => match layer.text_data.as_ref() {
                Some(data) if data.content.is_empty() => Some((1, 1, vec![0, 0, 0, 0])),
                Some(data) => {
                    photrez_core::render::rasterize_text_preview(data, Some(crate::INTER))
                }
                None => None,
            },
            LayerType::Shape => layer
                .shape_params
                .as_ref()
                .and_then(photrez_core::render::rasterize_shape_preview),
            _ => None,
        };
        // Unrenderable parametric content (decorated text outside the core
        // subset) refuses with a typed error instead of an unpaintable Raster layer.
        let Some((width, height, rgba)) = rendered else {
            return Err("rasterize: the layer's content cannot be rendered to pixels".to_string());
        };
        self.apply_core_command(
            &doc_id,
            Command::RasterizeLayer {
                id: layer.id,
                pixels: Some(RasterizePixels {
                    width: f64::from(width),
                    height: f64::from(height),
                    rgba,
                }),
            },
            true,
            cx,
        )
    }

    pub(crate) fn selected_layer_count(&self, cx: &Context<Self>) -> usize {
        self.state.read(cx).selected_layers.len()
    }

    /// Select every non-Background layer row (Ctrl+Alt+A / Layer menu).
    pub(crate) fn select_all_layers(&mut self, cx: &mut Context<Self>) {
        self.cancel_layer_backed_color_picker(cx);
        self.state.update(cx, |state, _| {
            let selectable: Vec<u64> = state
                .layers
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    !state
                        .layer_flags
                        .get(*index)
                        .is_some_and(|flags| flags.is_background)
                })
                .map(|(_, row)| row.id)
                .collect();
            state.selected_layers = selectable;
            state.selected_layer = state.selected_layers.first().copied().unwrap_or(0);
        });
        self.commit_text_edit_if_selection_left(cx);
        if !self.state.read(cx).layers.is_empty() {
            self.project_layers(cx);
            self.clear_brush_anchor();
        }
        cx.notify();
    }

    /// Clear the row selection from the panel's empty area, keeping the paint target.
    pub(crate) fn deselect_all_layers(&mut self, cx: &mut Context<Self>) {
        self.cancel_layer_backed_color_picker(cx);
        if self.state.read(cx).selected_layers.is_empty() {
            return;
        }
        self.state.update(cx, |state, _| {
            let paint_target = state
                .layers
                .iter()
                .find(|row| row.id == state.selected_layer)
                .and_then(|row| row.core_id.clone());
            state.paint_target_core_id = paint_target.or(state.paint_target_core_id.clone());
            state.selected_layers.clear();
            state.selected_layer = 0;
            state.multi_bounds = None;
        });
        self.commit_text_edit_if_selection_left(cx);
        cx.notify();
    }

    /// Merge every selected layer into one raster at the highest selected
    /// position (`Command::MergeSelected`), seeding the composited pixels.
    pub(crate) fn merge_selected_layers(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.commit_text_edit(cx)?;
        let (doc_id, content, selected) = {
            let (doc_id, _) = self.selected_layer(cx)?;
            let content = self.content(&doc_id)?;
            let state = self.state.read(cx);
            let ids: Vec<String> = state
                .layers
                .iter()
                .filter(|row| state.selected_layers.contains(&row.id))
                .filter_map(|row| row.core_id.clone())
                .collect();
            let selected: Vec<PtzLayer> = content
                .layers
                .iter()
                .filter(|layer| ids.contains(&layer.id))
                .cloned()
                .collect();
            (doc_id, content, selected)
        };
        if selected.len() < 2 {
            return Err("select at least two layers to merge".to_string());
        }
        let new_id = self.next_unused_layer_id(&doc_id)?;
        let ids: Vec<String> = selected.iter().map(|layer| layer.id.clone()).collect();
        self.composite_and_commit(
            &doc_id,
            content,
            selected,
            new_id.clone(),
            Command::MergeSelected {
                ids,
                merged_id: new_id,
                bounds: None,
            },
            Some(true),
            "Merge Layers",
            cx,
        )?;
        cx.notify();
        Ok(())
    }

    /// Merge the selected layer into the one directly below it.
    pub(crate) fn merge_selected_layer_down(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.commit_text_edit(cx)?;
        let (doc_id, selected) = self.selected_layer(cx)?;
        let content = self.content(&doc_id)?;
        let index = content
            .layers
            .iter()
            .position(|layer| layer.id == selected.id)
            .ok_or_else(|| "the selected layer is missing".to_string())?;
        let below = content
            .layers
            .get(index + 1)
            .ok_or_else(|| "the selected layer has no layer below it".to_string())?
            .clone();
        let new_id = self.next_unused_layer_id(&doc_id)?;
        self.composite_and_commit(
            &doc_id,
            content,
            vec![selected.clone(), below],
            new_id.clone(),
            Command::MergeDown {
                id: selected.id,
                merged_id: new_id,
                bounds: None,
            },
            None,
            "Merge Down",
            cx,
        )
    }

    /// Flatten every layer into one background raster.
    pub(crate) fn flatten_document(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.commit_text_edit(cx)?;
        let doc_id = self.active_doc_id()?;
        let content = self.content(&doc_id)?;
        if content.layers.len() < 2 {
            return Err("there is nothing to flatten".to_string());
        }
        let new_id = self.next_unused_layer_id(&doc_id)?;
        let layers = content.layers.clone();
        self.composite_and_commit(
            &doc_id,
            content,
            layers,
            new_id.clone(),
            Command::Flatten { merged_id: new_id },
            None,
            "Flatten Image",
            cx,
        )
    }

    fn content(&self, doc_id: &str) -> Result<PtzDocumentContent, String> {
        self.sessions
            .get(doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| content.to_ptz_content())
            .ok_or_else(|| "loaded content is missing".to_string())
    }

    pub(crate) fn composite_layers(
        &self,
        doc_id: &str,
        content: &PtzDocumentContent,
        layers: Vec<PtzLayer>,
    ) -> Result<CompositedRgba, String> {
        let mut subset = content.clone();
        subset.layers = layers;
        let loaded = self
            .sessions
            .get(doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        composite_layers_with_font_data(&subset, &loaded.document, Some(crate::INTER))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn seed_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> Result<(), String> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .add_layer(layer_id, width, height, pixels)
            .map_err(|error| format!("cannot seed the new layer: {error}"))
    }

    /// Seed a layer by sharing an immutable tile state; the next edit COWs it.
    pub(crate) fn seed_layer_state(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        width: u32,
        height: u32,
        state: Arc<photrez_core::raster::state_node::StateNode>,
    ) -> Result<(), String> {
        self.sessions
            .get_mut(doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document_mut()
            .document
            .add_layer_state(layer_id, width, height, state);
        Ok(())
    }

    fn apply_structural(
        &mut self,
        doc_id: &str,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Result<(), ApplyFailure> {
        if let Some(error) = injected_structural_failure() {
            return Err(ApplyFailure::rejected(error));
        }

        let applied = self
            .sessions
            .get_mut(doc_id)
            .ok_or_else(|| ApplyFailure::rejected("active session is missing"))?
            .loaded_document_mut()
            .document
            .apply_command((command, None));
        if let Err(error) = applied {
            return Err(ApplyFailure::rejected(error.to_string()));
        }
        #[cfg(test)]
        if FAIL_NEXT_STRUCTURAL_REFRESH.with(|flag| flag.replace(false)) {
            return Err(ApplyFailure::after_apply("injected post-apply failure"));
        }
        self.sessions
            .mark_history_dirty(doc_id)
            .map_err(|error| ApplyFailure::after_apply(format!("dirty state failed: {error:?}")))?;
        self.project_layers(cx);
        self.refresh_after_edit(cx)
            .map_err(ApplyFailure::after_apply)?;
        cx.notify();
        Ok(())
    }

    pub(crate) fn commit_new_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        seed: LayerSeed,
        command: Command,
        select: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match seed {
            LayerSeed::Rgba(composite) => {
                self.seed_layer(
                    doc_id,
                    layer_id,
                    composite.width,
                    composite.height,
                    composite.pixels,
                )?;
                if let Some(pixels) = self
                    .sessions
                    .get(doc_id)
                    .and_then(|session| session.loaded_document().document.get_layer(layer_id))
                {
                    pixels.grid().prewarm_mips();
                }
            }
            // Zero tiles: a large blank layer allocates no pixel bytes.
            LayerSeed::Empty { width, height } => self
                .sessions
                .get_mut(doc_id)
                .ok_or_else(|| "active session is missing".to_string())?
                .loaded_document_mut()
                .document
                .add_empty_layer(layer_id, width, height),
        }
        self.finish_new_layer(doc_id, layer_id, command, select, cx)
    }

    fn finish_new_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        command: Command,
        select: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Err(error) = self.apply_structural(doc_id, command, cx) {
            // A refused command leaves no layer behind, so neither may its
            // seeded buffer: undo would otherwise restore unreachable pixels.
            // Once the command applied, the layer is in the document and stays.
            if !error.command_applied()
                && let Some(session) = self.sessions.get_mut(doc_id)
            {
                session
                    .loaded_document_mut()
                    .document
                    .remove_layer(layer_id);
            }
            return Err(error.into_message());
        }
        if select.is_some() {
            self.clear_brush_anchor();
            self.project_layers_with_selection(Some(layer_id), cx);
        }
        Ok(())
    }
}

impl App {
    fn layer_by_core_id(&self, core_id: &str) -> Result<(String, PtzLayer), String> {
        let doc_id = self.active_doc_id()?;
        let content = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document()
            .content_snapshot();
        let layer = content
            .layers
            .iter()
            .find(|layer| layer.id == core_id)
            .ok_or_else(|| "the layer is missing from the document".to_string())?
            .as_ref()
            .clone();
        Ok((doc_id, layer))
    }

    /// The tid group a row action applies to: the whole selection when the clicked
    /// core id belongs to a selected row, otherwise the row alone. The clicked row
    /// leads, so shared values come from it.
    fn tid_group_for_core(&self, core_id: &str, cx: &Context<Self>) -> Option<Vec<String>> {
        let state = self.state.read(cx);
        let clicked_row_id = state
            .layers
            .iter()
            .find(|row| row.core_id.as_deref() == Some(core_id))
            .map(|row| row.id)?;
        if !state.selected_layers.contains(&clicked_row_id) {
            return Some(vec![core_id.to_string()]);
        }
        let mut out = Vec::with_capacity(state.selected_layers.len());
        out.push(core_id.to_string());
        for row in state.layers.iter() {
            if row.id == clicked_row_id || !state.selected_layers.contains(&row.id) {
                continue;
            }
            if let Some(core) = row.core_id.clone()
                && core != out[0]
            {
                out.push(core);
            }
        }
        Some(out)
    }

    pub(crate) fn toggle_layer_visibility(&mut self, core_id: String, cx: &mut Context<Self>) {
        let result = (|| {
            let ids = self
                .tid_group_for_core(&core_id, cx)
                .ok_or_else(|| "the layer is no longer projected".to_string())?;
            let (doc_id, clicked) = self.layer_by_core_id(&ids[0])?;
            let visible = !clicked.visible;
            self.apply_core_command(
                &doc_id,
                Command::SetLayersVisible { ids, visible },
                true,
                cx,
            )
        })();
        self.report_layer_op(result, cx);
    }

    /// Toggle the base lock; a multi selection flips as one history entry.
    pub(crate) fn toggle_layer_locked(&mut self, core_id: String, cx: &mut Context<Self>) {
        let result = (|| {
            let ids = self
                .tid_group_for_core(&core_id, cx)
                .ok_or_else(|| "the layer is no longer projected".to_string())?;
            let (doc_id, clicked) = self.layer_by_core_id(&ids[0])?;
            let locked = !clicked.locked;
            self.apply_core_command(
                &doc_id,
                Command::SetLayersLocked {
                    ids,
                    kind: LockKind::Base,
                    locked,
                },
                true,
                cx,
            )
        })();
        self.report_layer_op(result, cx);
    }

    pub(crate) fn toggle_layer_lock(
        &mut self,
        core_id: String,
        kind: LockKind,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let ids = self
                .tid_group_for_core(&core_id, cx)
                .ok_or_else(|| "the layer is no longer projected".to_string())?;
            let (doc_id, layer) = self.layer_by_core_id(&ids[0])?;
            let locked = match kind {
                LockKind::Base => !layer.locked,
                LockKind::Transparency => !layer.lock_transparency.unwrap_or(false),
                LockKind::Position => !layer.lock_position.unwrap_or(false),
                LockKind::Rotation => !layer.lock_rotation.unwrap_or(false),
            };
            self.apply_core_command(
                &doc_id,
                Command::SetLayersLocked { ids, kind, locked },
                true,
                cx,
            )
        })();
        self.report_layer_op(result, cx);
    }

    /// Insertion index directly above the active selected layer (0 when none selected).
    pub(crate) fn insert_index_above_active(&self, doc_id: &str, cx: &Context<Self>) -> usize {
        let state = self.state.read(cx);
        if state.selected_layers.is_empty() {
            return 0;
        }
        let active_core_id = state
            .layers
            .iter()
            .find(|row| row.id == state.selected_layer)
            .and_then(|row| row.core_id.as_deref());
        let Some(active_core_id) = active_core_id else {
            return 0;
        };
        self.sessions
            .get(doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| {
                content
                    .layers
                    .iter()
                    .position(|layer| layer.id == active_core_id)
            })
            .unwrap_or(0)
    }

    pub(crate) fn add_empty_layer(&mut self, cx: &mut Context<Self>) {
        let result = (|| {
            let (doc_w, doc_h) = self.active_document_size()?;
            let width = doc_w.max(1.0) as u32;
            let height = doc_h.max(1.0) as u32;
            let doc_id = self.active_doc_id()?;
            let names: Vec<String> = self
                .content(&doc_id)?
                .layers
                .iter()
                .map(|layer| layer.name.clone())
                .collect();
            let name = next_new_layer_name(&names);
            let id = self.next_unused_layer_id(&doc_id)?;
            let insert_index = self.insert_index_above_active(&doc_id, cx);
            self.commit_new_layer(
                &doc_id,
                &id,
                LayerSeed::Empty { width, height },
                Command::AddLayer {
                    id: id.clone(),
                    name,
                    width: doc_w,
                    height: doc_h,
                    index: insert_index,
                    x: None,
                    y: None,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                Some(false),
                cx,
            )?;
            self.commit_text_edit_if_selection_left(cx);
            Ok(())
        })();
        self.report_layer_op(result, cx);
    }

    pub(crate) fn delete_selected_layer(&mut self, cx: &mut Context<Self>) {
        let result = (|| {
            let ids = self.selected_core_ids(cx);
            if ids.is_empty() {
                return Err(crate::i18n::t("adjustments.noLayerSelected"));
            }
            let (doc_id, _) = self.selected_layer(cx)?;
            let snapshot = self
                .sessions
                .get(&doc_id)
                .map(|session| session.loaded_document().content_snapshot());
            let total_layers = snapshot.as_ref().map(|c| c.layers.len()).unwrap_or(0);
            let backgrounds = snapshot
                .map(|content| {
                    content
                        .layers
                        .iter()
                        .filter(|layer| layer.is_background == Some(true))
                        .map(|layer| layer.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let targets: Vec<String> = ids
                .iter()
                .filter(|id| !backgrounds.contains(id))
                .cloned()
                .collect();
            if targets.is_empty() {
                return Err(crate::i18n::t("layers.cannotDeleteBackground"));
            }
            if total_layers <= 1 || targets.len() >= total_layers {
                return Err("cannot delete the last remaining layer".to_string());
            }
            self.apply_core_command(&doc_id, Command::DeleteLayers { ids: targets }, true, cx)
        })();
        self.report_layer_op(result, cx);
    }

    /// Set opacity outright for unlocked selected layers; locked members answer
    /// nothing and no command is sent when none remain.
    pub(crate) fn set_selected_layer_opacity(
        &mut self,
        opacity: f64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer(cx)?;
        // The primary controls the readout; skip it when locked.
        if layer.locked {
            return Ok(());
        }
        let opacity = opacity.clamp(0.0, 1.0);
        let ids = self.unlocked_selected_core_ids(cx, &doc_id, &layer.id);
        if ids.is_empty() {
            return Ok(());
        }
        self.apply_core_command(
            &doc_id,
            Command::SetLayersOpacity { ids, opacity },
            true,
            cx,
        )
    }

    /// Selected ids that accept an opacity write: unlocked members, primary as fallback.
    pub(crate) fn unlocked_selected_core_ids(
        &self,
        cx: &Context<Self>,
        doc_id: &str,
        primary: &str,
    ) -> Vec<String> {
        let ids = self.selected_core_ids(cx);
        let ids = if ids.is_empty() {
            vec![primary.to_string()]
        } else {
            ids
        };
        self.sessions
            .get(doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .map(|content| {
                content
                    .layers
                    .iter()
                    .filter(|layer| ids.contains(&layer.id) && !layer.locked)
                    .map(|layer| layer.id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or(ids)
    }

    /// Set blend mode on unlocked selected layers; locked members are skipped.
    pub(crate) fn set_selected_blend(&mut self, index: usize, cx: &mut Context<Self>) {
        let result = (|| {
            let mode = BLEND_MODES
                .get(index)
                .cloned()
                .ok_or_else(|| "unknown blend mode".to_string())?;
            let (doc_id, layer) = self.selected_layer(cx)?;
            if layer.locked {
                return Ok(());
            }
            let ids = self.unlocked_selected_core_ids(cx, &doc_id, &layer.id);
            if ids.is_empty() {
                return Ok(());
            }
            self.apply_core_command(&doc_id, Command::SetLayersBlendMode { ids, mode }, true, cx)
        })();
        self.report_layer_op(result, cx);
    }
}

pub(crate) fn blend_label(mode: &BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "Normal",
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
        BlendMode::Overlay => "Overlay",
        BlendMode::Darken => "Darken",
        BlendMode::Lighten => "Lighten",
        BlendMode::ColorDodge => "Color Dodge",
        BlendMode::ColorBurn => "Color Burn",
        BlendMode::SoftLight => "Soft Light",
        BlendMode::HardLight => "Hard Light",
        BlendMode::Difference => "Difference",
        BlendMode::Exclusion => "Exclusion",
    }
}

/// The engine's blend modes in the order the dropdown lists them.
pub(crate) const BLEND_MODES: [BlendMode; 12] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::SoftLight,
    BlendMode::HardLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
];
