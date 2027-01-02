//! Background pixel jobs with stale-result guards.
//!
//! A job captures immutable layer states and a document version on the UI
//! thread, computes on the background executor, and applies only when the
//! document and layer did not move meanwhile. The busy label never blocks
//! input, and a newer job supersedes an older one by generation.

use super::*;
use crate::input_policy::PaintTarget;
use photrez_core::document::content::{
    PtzDocumentContent, PtzLayer, SelectionShape, SelectionState, Transform2D,
};
use photrez_core::protocol::Command;
use photrez_core::raster::state_node::StateNode;
use std::sync::Arc;

/// At this layer area the pixel work no longer belongs on the window thread.
pub(crate) const HEAVY_PIXELS: u64 = 2_500_000;

/// A cheap paint target: metadata plus the immutable tile state, never a
/// full-layer copy.
pub(crate) struct PaintSnapshot {
    pub doc_id: String,
    pub layer_id: String,
    pub state: Arc<StateNode>,
    pub width: u32,
    pub height: u32,
    pub transform: Transform2D,
    pub lock_transparency: bool,
    /// Identity of the committed selection the kernel was planned from.
    pub selection: Option<u64>,
}

/// A finished background write: the guarded target plus its changed region.
pub(crate) struct PaintOutcome {
    pub doc_id: String,
    pub layer_id: String,
    pub state: Arc<StateNode>,
    pub selection: Option<u64>,
    pub transform: Transform2D,
    pub lock_transparency: bool,
    pub region: (u32, u32, u32, u32),
    pub pixels: Vec<u8>,
}

/// Stable identity of one committed selection, for stale-mask guards.
pub(crate) fn selection_fingerprint(selection: Option<&SelectionState>) -> Option<u64> {
    let selection = selection?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |value: u64| {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(selection.x.to_bits());
    feed(selection.y.to_bits());
    feed(selection.width.to_bits());
    feed(selection.height.to_bits());
    feed(selection.angle.to_bits());
    feed(match selection.shape {
        Some(SelectionShape::Rect) => 1,
        Some(SelectionShape::Ellipse) => 2,
        None => 0,
    });
    feed(u64::from(selection.inverted.unwrap_or(false)));
    Some(hash)
}

/// The live stroke merged over canonical tiles, kept across frames so only
/// changed tiles rebuild.
pub(crate) struct StrokePreviewGrid {
    pub doc_id: String,
    pub layer_id: String,
    pub layer_epoch: u64,
    pub selection: Option<u64>,
    pub grid: photrez_core::raster::state_node::TileGrid,
}

/// The document handed to a background command; its session is out of the registry meanwhile.
pub(crate) struct DocumentJob {
    pub doc_id: String,
}

impl App {
    /// Run one document command on the background executor with its session handed off.
    pub(crate) fn spawn_document_command<F>(
        &mut self,
        doc_id: String,
        label: &'static str,
        command: Command,
        finish: F,
        cx: &mut Context<Self>,
    ) -> Result<(), String>
    where
        F: FnOnce(
                &mut App,
                Result<photrez_core::protocol::CommandResult, String>,
                &mut Context<Self>,
            ) + 'static,
    {
        if self.document_job.is_some() {
            return Err("another document operation is still running".to_string());
        }
        let session = self
            .sessions
            .take(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?;
        let generation = self.begin_heavy_op(label, cx);
        self.document_job = Some(DocumentJob {
            doc_id: doc_id.clone(),
        });
        cx.spawn(async move |this, cx| {
            let (session, result) = cx
                .background_spawn(async move {
                    let mut session = session;
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        session
                            .loaded_document_mut()
                            .document
                            .apply_command((command, None))
                    }));
                    let result = match result {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Err("the operation did not complete".to_string()),
                    };
                    (session, result)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.sessions.restore(session);
                app.document_job = None;
                // Completion is mandatory; only the busy label is generation-scoped.
                let _ = app.take_heavy_op(generation, cx);
                finish(app, result, cx);
            });
        })
        .detach();
        Ok(())
    }

    /// Track a background pixel job and show the newest active label.
    pub(crate) fn begin_heavy_op(&mut self, label: &'static str, cx: &mut Context<Self>) -> u64 {
        self.heavy_op_generation = self.heavy_op_generation.wrapping_add(1);
        let id = self.heavy_op_generation;
        self.heavy_ops_active.push((id, label));
        self.state.update(cx, |state, cx| {
            state.heavy_op = Some(label);
            cx.notify();
        });
        id
    }

    /// Finish one tracked background job, keeping the label while others run.
    pub(crate) fn take_heavy_op(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self
            .heavy_ops_active
            .iter()
            .position(|(id, _)| *id == generation)
        else {
            return false;
        };
        self.heavy_ops_active.remove(pos);
        let next_label = self.heavy_ops_active.last().map(|(_, label)| *label);
        self.state.update(cx, |state, cx| {
            state.heavy_op = next_label;
            cx.notify();
        });
        true
    }

    /// Capture the paint target without materializing its pixels.
    pub(crate) fn capture_paint(
        &self,
        allow_locked: bool,
        cx: &Context<Self>,
    ) -> Result<PaintSnapshot, String> {
        let (doc_id, layer) = self.selected_paint_layer(allow_locked, cx)?;
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        let canonical = loaded
            .document
            .get_layer(&layer.id)
            .ok_or_else(|| "the selected layer has no pixel store".to_string())?;
        Ok(PaintSnapshot {
            doc_id,
            layer_id: layer.id.clone(),
            state: canonical.current_state(),
            width: canonical.width,
            height: canonical.height,
            transform: layer.transform.clone(),
            lock_transparency: layer.lock_transparency.unwrap_or(false),
            selection: selection_fingerprint(loaded.content_snapshot().selection),
        })
    }

    /// Run `work` over a captured layer in the background; its changed region
    /// writes only if the document and layer still match.
    pub(crate) fn spawn_paint<F>(
        &mut self,
        snapshot: PaintSnapshot,
        label: &'static str,
        work: F,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(&PaintSnapshot, &[u8]) -> Option<Vec<u8>> + Send + 'static,
    {
        let generation = self.begin_heavy_op(label, cx);
        let paint_key = (snapshot.doc_id.clone(), snapshot.layer_id.clone());
        self.paint_job_generations.insert(paint_key, generation);
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let base = snapshot.state.grid.to_row_major();
                    let filled = work(&snapshot, &base)?;
                    let width = snapshot.width as usize;
                    let (x, y, region_w, region_h) = super::canvas_input::tight_changed_region(
                        &base,
                        &filled,
                        width,
                        snapshot.height as usize,
                    )?;
                    let mut pixels = Vec::with_capacity(region_w * region_h * 4);
                    for row in y..y + region_h {
                        let start = (row * width + x) * 4;
                        pixels.extend_from_slice(&filled[start..start + region_w * 4]);
                    }
                    Some(PaintOutcome {
                        doc_id: snapshot.doc_id,
                        layer_id: snapshot.layer_id,
                        state: snapshot.state.clone(),
                        selection: snapshot.selection,
                        transform: snapshot.transform.clone(),
                        lock_transparency: snapshot.lock_transparency,
                        region: (x as u32, y as u32, region_w as u32, region_h as u32),
                        pixels,
                    })
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.finish_paint(generation, outcome, label, cx)
            });
        })
        .detach();
    }

    fn finish_paint(
        &mut self,
        generation: u64,
        outcome: Option<PaintOutcome>,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.take_heavy_op(generation, cx) {
            return;
        }
        let Some(outcome) = outcome else {
            self.paint_job_generations
                .retain(|_, active| *active != generation);
            return;
        };
        let paint_key = (outcome.doc_id.clone(), outcome.layer_id.clone());
        if self.paint_job_generations.get(&paint_key).copied() != Some(generation) {
            return;
        }
        self.paint_job_generations.remove(&paint_key);
        if self
            .active_document
            .as_ref()
            .map(|active| active.doc_id.as_str())
            != Some(outcome.doc_id.as_str())
        {
            return;
        }
        let Some(session) = self.sessions.get_mut(&outcome.doc_id) else {
            return;
        };
        let current_selection =
            selection_fingerprint(session.loaded_document().content_snapshot().selection);
        if current_selection != outcome.selection {
            return;
        }
        // A metadata edit keeps the pixel Arc but moves the mapping or lock the kernel captured.
        let current_meta = session
            .loaded_document()
            .content_snapshot()
            .layers
            .iter()
            .find(|layer| layer.id == outcome.layer_id)
            .filter(|layer| layer.visible && !layer.locked)
            .map(|layer| {
                (
                    layer.transform.clone(),
                    layer.lock_transparency.unwrap_or(false),
                )
            });
        if current_meta != Some((outcome.transform.clone(), outcome.lock_transparency)) {
            return;
        }
        let document = &mut session.loaded_document_mut().document;
        // Identity, not just the epoch: a replaced layer restarts at epoch 0.
        let same_state = document
            .get_layer(&outcome.layer_id)
            .is_some_and(|layer| Arc::ptr_eq(&layer.current_state(), &outcome.state));
        if !same_state {
            return;
        }
        if document
            .write_region(
                &outcome.layer_id,
                i64::from(outcome.region.0),
                i64::from(outcome.region.1),
                outcome.region.2 as usize,
                outcome.region.3 as usize,
                outcome.pixels,
            )
            .is_none()
        {
            return;
        }
        let _ = self.sessions.mark_history_dirty(&outcome.doc_id);
        if let Some(session) = self.sessions.get_mut(&outcome.doc_id) {
            session
                .loaded_document_mut()
                .document
                .set_history_label(label);
        }
        let _ = self.refresh_after_edit(cx);
        self.project_history(cx);
        self.refresh_layer_thumbs(&outcome.doc_id);
        cx.notify();
    }

    /// Paint a captured layer through a kernel: synchronously for small
    /// layers, in the background for large ones. `work` maps `(snapshot, base)`
    /// to the full painted buffer.
    pub(crate) fn apply_paint_snapshot<F>(
        &mut self,
        snapshot: PaintSnapshot,
        label: &'static str,
        work: F,
        cx: &mut Context<Self>,
    ) -> Result<(), String>
    where
        F: FnOnce(&PaintSnapshot, &[u8]) -> Option<Vec<u8>> + Send + 'static,
    {
        let area = u64::from(snapshot.width) * u64::from(snapshot.height);
        if area >= HEAVY_PIXELS {
            self.spawn_paint(snapshot, label, work, cx);
            return Ok(());
        }
        let base = snapshot.state.grid.to_row_major();
        let filled = work(&snapshot, &base)
            .ok_or_else(|| format!("{label}: the paint kernel produced nothing"))?;
        self.apply_pixel_region(
            PaintTarget {
                doc_id: snapshot.doc_id,
                layer_id: snapshot.layer_id,
                width: snapshot.width,
                height: snapshot.height,
                base_pixels: base,
            },
            filled,
            label,
            cx,
        )
    }

    /// Owned compositor input for a subset of the document's raster layers.
    pub(crate) fn owned_composite_input(
        document: &photrez_core::pixel::Document,
        ids: &[String],
    ) -> canvas_refresh::ProjectionInput {
        let layers = ids
            .iter()
            .filter_map(|id| {
                let layer = document.get_layer(id)?;
                Some(canvas_refresh::ProjectionLayer {
                    id: id.clone(),
                    width: layer.width,
                    height: layer.height,
                    epoch: layer.epoch(),
                    state: layer.current_state(),
                })
            })
            .collect();
        let masks = ids
            .iter()
            .filter_map(|id| {
                let mask = document.get_mask(id)?;
                Some((id.clone(), mask.current_state()))
            })
            .collect();
        canvas_refresh::ProjectionInput { layers, masks }
    }

    /// Composite a layer subset and commit the captured command: inline for
    /// small documents, on the background executor for large ones, where the
    /// commit lands only if the document version still matches.
    #[allow(clippy::too_many_arguments)] // flat command fields mirror the call sites
    pub(crate) fn composite_and_commit(
        &mut self,
        doc_id: &str,
        content: PtzDocumentContent,
        layers: Vec<PtzLayer>,
        new_id: String,
        mut command: Command,
        select: Option<bool>,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let should_trim = matches!(
            command,
            Command::MergeDown { .. } | Command::MergeSelected { .. }
        );
        let area = content.width.max(0.0) * content.height.max(0.0);
        if area < HEAVY_PIXELS as f64 {
            let composite = self.composite_layers(doc_id, &content, layers)?;
            let composite = if should_trim {
                let (trimmed, tight) = trim_composite_to_tight_bounds(composite);
                set_merge_bounds(&mut command, tight);
                trimmed
            } else {
                composite
            };
            return self.commit_new_layer(
                doc_id,
                &new_id,
                super::layers::LayerSeed::Rgba(composite),
                command,
                select,
                cx,
            );
        }
        let Some(session) = self.sessions.get(doc_id) else {
            return Err("active session is missing".to_string());
        };
        let loaded = session.loaded_document();
        let version = loaded.document.history_version();
        let ids: Vec<String> = layers.iter().map(|layer| layer.id.clone()).collect();
        let input = Self::owned_composite_input(&loaded.document, &ids);
        let mut subset = content;
        subset.layers = layers;
        let doc_id = doc_id.to_string();
        let generation = self.begin_heavy_op(label, cx);
        cx.spawn(async move |this, cx| {
            let composite = cx
                .background_spawn(async move {
                    let composited =
                        photrez_core::render::compositor::composite_layers_with_font_data(
                            &subset,
                            &input,
                            Some(crate::INTER),
                        )
                        .ok()?;
                    if should_trim {
                        let (trimmed, tight) = trim_composite_to_tight_bounds(composited);
                        Some((trimmed, Some(tight)))
                    } else {
                        Some((composited, None))
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.finish_composite_layers(
                    generation, &doc_id, version, &new_id, command, select, composite, cx,
                );
            });
        })
        .detach();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // completion of one captured command
    fn finish_composite_layers(
        &mut self,
        generation: u64,
        doc_id: &str,
        version: u64,
        new_id: &str,
        mut command: Command,
        select: Option<bool>,
        composite: Option<(
            photrez_core::render::compositor::CompositedRgba,
            Option<photrez_core::protocol::MergeBounds>,
        )>,
        cx: &mut Context<Self>,
    ) {
        if !self.take_heavy_op(generation, cx) {
            return;
        }
        let Some((composite, tight_bounds)) = composite else {
            return;
        };
        if let Some(tight) = tight_bounds {
            set_merge_bounds(&mut command, tight);
        }
        if self
            .active_document
            .as_ref()
            .map(|active| active.doc_id.as_str())
            != Some(doc_id)
        {
            return;
        }
        let current = self
            .sessions
            .get(doc_id)
            .map(|session| session.loaded_document().document.history_version());
        if current != Some(version) {
            return;
        }
        if let Err(error) = self.commit_new_layer(
            doc_id,
            new_id,
            super::layers::LayerSeed::Rgba(composite),
            command,
            select,
            cx,
        ) {
            self.show_toast(error, crate::state::ToastSeverity::Warn, cx);
        }
        cx.notify();
    }
}

fn set_merge_bounds(command: &mut Command, tight: photrez_core::protocol::MergeBounds) {
    match command {
        Command::MergeDown { bounds, .. } | Command::MergeSelected { bounds, .. } => {
            *bounds = Some(tight);
        }
        _ => {}
    }
}

pub(crate) fn trim_composite_to_tight_bounds(
    composite: photrez_core::render::compositor::CompositedRgba,
) -> (
    photrez_core::render::compositor::CompositedRgba,
    photrez_core::protocol::MergeBounds,
) {
    let width = composite.width as usize;
    let height = composite.height as usize;
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..height {
        let row_offset = y * width * 4;
        for x in 0..width {
            if composite.pixels[row_offset + x * 4 + 3] != 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return (
            photrez_core::render::compositor::CompositedRgba {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 0],
            },
            photrez_core::protocol::MergeBounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        );
    }
    let trim_w = max_x - min_x + 1;
    let trim_h = max_y - min_y + 1;
    let mut trimmed = vec![0u8; trim_w * trim_h * 4];
    for row in 0..trim_h {
        let src = ((min_y + row) * width + min_x) * 4;
        let dst = row * trim_w * 4;
        trimmed[dst..dst + trim_w * 4].copy_from_slice(&composite.pixels[src..src + trim_w * 4]);
    }
    (
        photrez_core::render::compositor::CompositedRgba {
            width: trim_w as u32,
            height: trim_h as u32,
            pixels: trimmed,
        },
        photrez_core::protocol::MergeBounds {
            x: min_x as f64,
            y: min_y as f64,
            width: trim_w as f64,
            height: trim_h as f64,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::mount_fixture_app;
    use crate::test_support::ScratchDirectory as TestDirectory;

    #[gpui_kit::test]
    fn concurrent_heavy_ops_keep_busy_label_until_all_finish(cx: &mut gpui_kit::TestAppContext) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                let first = app.begin_heavy_op("Apply Adjustment", cx);
                let second = app.begin_heavy_op("Fill", cx);
                assert_eq!(app.state.read(cx).heavy_op, Some("Fill"));

                assert!(app.take_heavy_op(first, cx), "first op must complete");
                assert_eq!(app.state.read(cx).heavy_op, Some("Fill"));

                assert!(app.take_heavy_op(second, cx), "second op must complete");
                assert_eq!(app.state.read(cx).heavy_op, None);
                assert!(!app.take_heavy_op(first, cx), "duplicate take is rejected");
            });
        })
        .expect("test window remains open");
    }

    #[gpui_kit::test]
    fn stale_paint_completion_cannot_commit_over_newer_generation(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                let snapshot = app.capture_paint(true, cx).expect("paint snapshot");
                let doc_id = snapshot.doc_id.clone();
                let layer_id = snapshot.layer_id.clone();
                let version_before = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document()
                    .document
                    .history_version();
                let older = app.begin_heavy_op("Fill", cx);
                let key = (doc_id.clone(), layer_id.clone());
                app.paint_job_generations.insert(key.clone(), older);
                let newer = app.begin_heavy_op("Fill", cx);
                app.paint_job_generations.insert(key.clone(), newer);

                let stale_outcome = PaintOutcome {
                    doc_id: doc_id.clone(),
                    layer_id,
                    state: snapshot.state,
                    selection: snapshot.selection,
                    transform: snapshot.transform,
                    lock_transparency: snapshot.lock_transparency,
                    region: (0, 0, 1, 1),
                    pixels: vec![1, 2, 3, 255],
                };
                app.finish_paint(older, Some(stale_outcome), "Fill", cx);
                let version_after = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document()
                    .document
                    .history_version();
                assert_eq!(version_after, version_before, "stale paint must not commit");
                assert_eq!(
                    app.paint_job_generations.get(&key).copied(),
                    Some(newer),
                    "stale completion must leave newer generation active"
                );
            });
        })
        .expect("test window remains open");
    }

    #[gpui_kit::test]
    fn noop_paint_completion_prunes_matching_generation_only(cx: &mut gpui_kit::TestAppContext) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        cx.update_window(window.into(), |_, _, cx| {
            content.update(cx, |app, cx| {
                let first_key = ("doc-a".to_string(), "layer-1".to_string());
                let second_key = ("doc-a".to_string(), "layer-2".to_string());
                let first_gen = app.begin_heavy_op("Fill", cx);
                app.paint_job_generations
                    .insert(first_key.clone(), first_gen);
                let second_gen = app.begin_heavy_op("Fill", cx);
                app.paint_job_generations
                    .insert(second_key.clone(), second_gen);

                app.finish_paint(first_gen, None, "Fill", cx);
                assert!(
                    !app.paint_job_generations.contains_key(&first_key),
                    "none outcome must prune its matching generation"
                );
                assert_eq!(
                    app.paint_job_generations.get(&second_key).copied(),
                    Some(second_gen),
                    "none outcome must keep unrelated generations"
                );
            });
        })
        .expect("test window remains open");
    }
}
