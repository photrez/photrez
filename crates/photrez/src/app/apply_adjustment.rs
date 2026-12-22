//! Apply Adjustment: bake the non-destructive adjustment riding a layer into
//! its pixels.

use gpui_kit::AppContext as _;
use gpui_kit::Context;

use photrez_core::protocol::{Command, RasterizePixels};

use super::App;

impl App {
    /// Bake the one selected layer's basic adjustment into its raster store.
    /// The panel and the layer context menu reach this. A layer whose
    /// `basicAdjustment` object is absent is a silent no-op, even when its
    /// adjustment flag is set.
    pub(crate) fn apply_basic_adjustment(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let (doc_id, layer) = self.selected_layer(cx)?;
        if layer.locked {
            return Err("the selected layer is locked".to_string());
        }
        let Some(adjustment) = layer.basic_adjustment.clone() else {
            return Ok(());
        };
        let all_zero = adjustment.brightness == 0.0
            && adjustment.contrast == 0.0
            && adjustment.saturation == 0.0;
        if all_zero {
            return self.apply_core_command(
                &doc_id,
                Command::ApplyBasicAdjustment {
                    id: layer.id,
                    pixels: None,
                },
                true,
                cx,
            );
        }
        let loaded = self
            .sessions
            .get(&doc_id)
            .ok_or_else(|| "active session is missing".to_string())?
            .loaded_document();
        let canonical = loaded
            .document
            .get_layer(&layer.id)
            .ok_or_else(|| "the selected layer has no raster store".to_string())?;
        let (width, height, epoch) = (canonical.width, canonical.height, canonical.epoch());
        let state = canonical.current_state();
        let version = loaded.document.history_version();
        let layer_id = layer.id.clone();
        let brightness = adjustment.brightness;
        let contrast = adjustment.contrast;
        let saturation = adjustment.saturation;
        let area = u64::from(width) * u64::from(height);
        if area < super::heavy_ops::HEAVY_PIXELS {
            let rgba = photrez_core::raster::kernel::apply_basic_adjustment(
                &state.grid.to_row_major(),
                brightness,
                contrast,
                saturation,
            );
            return self.apply_core_command(
                &doc_id,
                Command::ApplyBasicAdjustment {
                    id: layer_id,
                    pixels: Some(RasterizePixels {
                        width: f64::from(width),
                        height: f64::from(height),
                        rgba,
                    }),
                },
                true,
                cx,
            );
        }
        let generation = self.begin_heavy_op("Apply Adjustment", cx);
        cx.spawn(async move |this, cx| {
            let rgba = cx
                .background_spawn(async move {
                    let base = state.grid.to_row_major();
                    photrez_core::raster::kernel::apply_basic_adjustment(
                        &base, brightness, contrast, saturation,
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !app.take_heavy_op(generation, cx) {
                    return;
                }
                if app
                    .active_document
                    .as_ref()
                    .map(|active| active.doc_id.as_str())
                    != Some(doc_id.as_str())
                {
                    return;
                }
                let current = app
                    .sessions
                    .get(&doc_id)
                    .map(|session| session.loaded_document().document.history_version());
                if current != Some(version) {
                    return;
                }
                let epoch_ok = app
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| session.loaded_document().document.get_layer(&layer_id))
                    .is_some_and(|layer| layer.epoch() == epoch);
                if !epoch_ok {
                    return;
                }
                let result = app.apply_core_command(
                    &doc_id,
                    Command::ApplyBasicAdjustment {
                        id: layer_id,
                        pixels: Some(RasterizePixels {
                            width: f64::from(width),
                            height: f64::from(height),
                            rgba,
                        }),
                    },
                    true,
                    cx,
                );
                if let Err(error) = result {
                    app.show_action_error(error, cx);
                }
            });
        })
        .detach();
        Ok(())
    }

    pub(crate) fn apply_basic_adjustment_for_view(&mut self, cx: &mut Context<Self>) {
        let result = self.apply_basic_adjustment(cx);
        self.report_layer_op_for_view(result, cx);
    }
}
