// apply() command-arm dispatch for DocumentCore. Kept separate from the engine
// so both stay under the size cap; this is a sibling impl DocumentCore block
// (method visibility is per-impl, not per-module).
use super::*;
use crate::document::content::SelectionState;

mod batch;
mod create;
mod metadata;
mod selection;

impl DocumentCore {
    // Selection is engine-local UI state, not an undoable transition: set the
    // engine field directly. No history entry is created.
    pub(crate) fn set_engine_selection(&mut self, sel: Option<SelectionState>) {
        self.selection = sel;
    }

    pub fn apply(
        &mut self,
        (command, expected_version): (Command, Option<DocumentVersion>),
    ) -> Result<CommandResult, ProtocolError> {
        if let Some(expected) = expected_version
            && expected != self.version
        {
            return Err(ProtocolError {
                code: "E_VERSION_MISMATCH".to_string(),
                message: format!("expected version {} got {}", expected, self.version),
            });
        }
        match command {
            cmd @ (Command::AddLayer { .. }
            | Command::AddLayerWithState { .. }
            | Command::DeleteLayer { .. }) => self.apply_create_or_delete_arm(cmd)?,
            cmd @ (Command::SetVisible { .. }
            | Command::SetLocked { .. }
            | Command::Rename { .. }
            | Command::Reorder { .. }
            | Command::SetBackgroundFlag { .. }
            | Command::SetBlendMode { .. }
            | Command::SetLayerParams { .. }
            | Command::SetTextGeometry { .. }
            | Command::SetAdjustment { .. }) => self.apply_metadata_arm(cmd)?,
            cmd @ (Command::GroupTransformLayers { .. }
            | Command::SetLayersVisible { .. }
            | Command::SetLayersLocked { .. }
            | Command::SetLayersOpacity { .. }
            | Command::SetLayersBlendMode { .. }
            | Command::DeleteLayers { .. }
            | Command::DuplicateLayers { .. }) => self.apply_batch_arm(cmd)?,
            cmd @ (Command::SetSelection { .. }
            | Command::ClearSelection
            | Command::SelectAll
            | Command::InvertSelection
            | Command::TransformLayer { .. }
            | Command::SetOpacity { .. }) => self.apply_selection_or_transform_arm(cmd)?,
            // -- Structural command arms (duplicate / merge-down / merge-selected /
            //    flatten / rasterize) --
            // Each arm performs its own begin_forward -> mutate -> finish_forward
            // sequence. Helpers reject E_INVALID before mutation and treat
            // unknown / not-mergeable ids as silent no-ops.
            Command::DuplicateLayer { id, new_id } => self.apply_duplicate(&id, &new_id)?,
            Command::MergeDown {
                id,
                merged_id,
                bounds,
            } => self.apply_merge_down(&id, &merged_id, bounds)?,
            Command::MergeSelected {
                ids,
                merged_id,
                bounds,
            } => self.apply_merge_selected(&ids, &merged_id, bounds)?,
            Command::Flatten { merged_id } => self.apply_flatten(&merged_id)?,
            Command::RasterizeLayer { id, pixels } => self.apply_rasterize(&id, pixels)?,
            Command::ApplyBasicAdjustment { id, pixels } => self.apply_adjustment(&id, pixels)?,
            // -- Canvas-size command arms (Crop Canvas / Apply Crop / Resize Canvas) --
            // Each performs begin_forward -> mutate doc_size + (optional) layers ->
            // finish_forward. Helpers reject E_INVALID before mutation and treat
            // non-positive dims as a silent no-op.
            Command::CropCanvas {
                x,
                y,
                width,
                height,
            } => self.apply_crop_canvas(x, y, width, height)?,
            Command::ApplyCrop {
                x,
                y,
                width,
                height,
                rotation,
                target_width,
                target_height,
                delete_cropped_pixels,
                fill_background,
            } => self.apply_apply_crop(
                x,
                y,
                width,
                height,
                rotation,
                target_width,
                target_height,
                delete_cropped_pixels,
                fill_background,
            )?,
            Command::ResizeCanvas { width, height } => self.apply_resize_canvas(width, height)?,
            Command::TransformCanvas { op } => self.apply_transform_canvas(op)?,
            Command::AddLayerMask { id, default_value } => {
                self.apply_add_layer_mask(&id, default_value)?
            }
            Command::RemoveLayerMask { id } => self.apply_remove_layer_mask(&id)?,
            Command::SetLayerMaskFlags {
                id,
                enabled,
                inverted,
                linked,
            } => self.apply_set_layer_mask_flags(&id, enabled, inverted, linked)?,
            Command::SetClippingMask { id, clipped } => {
                self.apply_set_clipping_mask(&id, clipped)?
            }
            Command::ApplyLayerMask { id, pixels } => self.apply_apply_layer_mask(&id, pixels)?,
            Command::Undo => {
                if self.cursor > 0 {
                    let entry = &self.entries[self.cursor - 1];
                    match &entry.payload {
                        EntryPayload::Native {
                            before,
                            doc_size_before,
                            pixel_deltas,
                            mask_deltas,
                            ..
                        } => {
                            // O(1): the captured set is an Arc; swap it in.
                            self.layers = before.clone();
                            // Restore the document size for canvas arms. Canvas
                            // arms capture their pre-state, so this also undoes a
                            // Some -> None transition. Metadata arms never mutate
                            // dims, so the restore is a no-op for them.
                            self.doc_size = *doc_size_before;
                            // Pixel half of a destructive arm (crop with baking):
                            // replay the entry's `before` states so one undo step
                            // restores metadata AND pixels.
                            let restore = restored_pixel_steps(pixel_deltas, false);
                            self.pending_pixels.extend(restore);
                            for delta in mask_deltas {
                                self.pending_masks
                                    .push((delta.layer_id.clone(), delta.before.clone()));
                            }
                            self.cursor -= 1;
                        }
                        EntryPayload::Pixel { .. } => {
                            // Pixel entries live in this same stream, so the
                            // walker is their executor: step the cursor here and
                            // hand the tiles to the enclosing Document
                            // via `pending_pixels`.
                            if let Some((layer_id, tiles, node)) =
                                self.pixel_step_at(self.cursor - 1, false)
                            {
                                self.pending_pixels.push((layer_id, tiles, node));
                                self.cursor -= 1;
                            }
                        }
                        EntryPayload::MultiPixel { deltas } => {
                            let restore = restored_pixel_steps(deltas, false);
                            self.pending_pixels.extend(restore);
                            self.cursor -= 1;
                        }
                        EntryPayload::Mask {
                            layer_id, before, ..
                        } => {
                            self.pending_masks
                                .push((layer_id.clone(), Some(before.clone())));
                            self.cursor -= 1;
                        }
                    }
                }
            }
            Command::Redo => {
                if self.cursor < self.entries.len() {
                    let entry = &self.entries[self.cursor];
                    match &entry.payload {
                        EntryPayload::Native {
                            after,
                            doc_size_after,
                            pixel_deltas,
                            mask_deltas,
                            ..
                        } => {
                            self.layers = after.clone();
                            self.doc_size = *doc_size_after;
                            // Redo replays the entry's `after` pixel states.
                            let restore = restored_pixel_steps(pixel_deltas, true);
                            self.pending_pixels.extend(restore);
                            for delta in mask_deltas {
                                self.pending_masks
                                    .push((delta.layer_id.clone(), delta.after.clone()));
                            }
                            self.cursor += 1;
                        }
                        EntryPayload::Pixel { .. } => {
                            if let Some((layer_id, tiles, node)) =
                                self.pixel_step_at(self.cursor, true)
                            {
                                self.pending_pixels.push((layer_id, tiles, node));
                                self.cursor += 1;
                            }
                        }
                        EntryPayload::MultiPixel { deltas } => {
                            let restore = restored_pixel_steps(deltas, true);
                            self.pending_pixels.extend(restore);
                            self.cursor += 1;
                        }
                        EntryPayload::Mask {
                            layer_id, after, ..
                        } => {
                            self.pending_masks
                                .push((layer_id.clone(), Some(after.clone())));
                            self.cursor += 1;
                        }
                    }
                }
            }
        }
        self.version += 1;
        Ok(CommandResult {
            document_version: self.version,
            pixel_patches: None,
        })
    }
}

/// Materialize the pixel steps a destructive metadata entry replays.
/// `redo = false` restores the entry's `before` states (undo), `true` the
/// `after` states (redo). Pure over the entry's deltas so both walker arms
/// share one definition.
fn restored_pixel_steps(
    deltas: &[PixelDelta],
    redo: bool,
) -> Vec<(String, Vec<crate::raster::tile::TilePatch>, Arc<StateNode>)> {
    deltas
        .iter()
        .map(|d| {
            let (node, other) = if redo {
                (&d.after, &d.before)
            } else {
                (&d.before, &d.after)
            };
            (
                d.layer_id.clone(),
                state_node_touched_patches(node, other),
                node.clone(),
            )
        })
        .collect()
}
