//! Asynchronous document opening behind the live loading overlay.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gpui_kit::{AppContext, Context};

use super::App;
use crate::display::canvas_bridge::CanvasImage;
use crate::services::document::{LoadedDocument, load_document_candidate_with_progress};
use crate::services::file_io::FileIo;

const PROGRESS_POLL: Duration = Duration::from_millis(50);

impl App {
    /// Open one or more projects or rasters sequentially behind the loading overlay.
    pub(crate) fn open_paths_async(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 {
            if let Some(path) = paths.into_iter().next() {
                self.open_path_async(path, cx);
            }
            return;
        }
        if self.state.read(cx).loading.is_some() {
            self.set_status_error(Some("Open: a document is already loading".into()), cx);
            return;
        }
        let file_io = match self.ensure_file_io() {
            Ok(file_io) => file_io,
            Err(error) => {
                self.set_status_error(Some(format!("Open failed: {error}")), cx);
                return;
            }
        };
        let _generation = self.begin_loading(cx);
        cx.spawn(async move |this, cx| {
            let mut errors = Vec::new();
            for path in paths {
                let file_io = Arc::clone(&file_io);
                if is_project_path(&path) {
                    let progress = Arc::new(AtomicU32::new(0));
                    let project_path = path.clone();
                    let prepared = cx
                        .background_spawn(async move {
                            prepare_project(&project_path, file_io.as_ref(), &progress)
                        })
                        .await;
                    let result = this.update(cx, |app, cx| match prepared {
                        Ok((loaded, canvas)) => {
                            app.install_document(loaded, canvas, Some(path), cx)
                        }
                        Err(error) => Err(error),
                    });
                    if let Ok(Err(error)) = result {
                        errors.push(format!("Open failed: {error}"));
                    }
                } else {
                    let decode_path = path.clone();
                    let prepared = cx
                        .background_spawn(async move {
                            let decoded = crate::services::image_files::decode_import(
                                file_io.as_ref(),
                                &decode_path,
                            )
                            .map_err(|error| format!("Open failed ({}): {error}", error.code()))?;
                            prepare_import(decoded, &decode_path)
                        })
                        .await;
                    let result = this.update(cx, |app, cx| match prepared {
                        Ok(loaded) => {
                            app.install_prepared_import(loaded, saveable_import_source(&path), cx)?;
                            if super::recents::is_recent_image_path(&path) {
                                app.record_recent_file(&path, cx);
                            }
                            Ok(())
                        }
                        Err(error) => Err(error),
                    });
                    if let Ok(Err(error)) = result {
                        errors.push(error);
                    }
                }
            }
            let _ = this.update(cx, |app, cx| {
                app.end_loading(cx);
                if errors.is_empty() {
                    app.set_status_error(None, cx);
                } else {
                    app.set_status_error(Some(errors.join("; ")), cx);
                }
            });
        })
        .detach();
    }

    /// Open a project or import a raster without blocking the window. Project
    /// loads report per-layer progress; a raster decode stays indeterminate
    /// until it returns. Startup and OS-drop opens stay synchronous.
    pub(crate) fn open_path_async(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.state.read(cx).loading.is_some() {
            self.set_status_error(Some("Open: a document is already loading".into()), cx);
            return;
        }
        let file_io = match self.ensure_file_io() {
            Ok(file_io) => file_io,
            Err(error) => {
                self.set_status_error(Some(format!("Open failed: {error}")), cx);
                return;
            }
        };
        let generation = self.begin_loading(cx);
        if is_project_path(&path) {
            let progress = Arc::new(AtomicU32::new(0));
            let worker_progress = Arc::clone(&progress);
            let project_path = path.clone();
            cx.spawn(async move |this, cx| {
                let prepared = cx
                    .background_spawn(async move {
                        prepare_project(&project_path, file_io.as_ref(), &worker_progress)
                    })
                    .await;
                let result = this.update(cx, |app, cx| match prepared {
                    Ok((loaded, canvas)) => app.install_document(loaded, canvas, Some(path), cx),
                    Err(error) => Err(error),
                });
                let _ = this.update(cx, |app, cx| {
                    app.end_loading(cx);
                    match result {
                        Ok(Ok(())) => app.set_status_error(None, cx),
                        Ok(Err(error)) => {
                            app.set_status_error(Some(format!("Open failed: {error}")), cx)
                        }
                        Err(_) => {}
                    }
                });
            })
            .detach();
            watch_open_progress(generation, progress, cx);
        } else {
            let decode_path = path.clone();
            cx.spawn(async move |this, cx| {
                let prepared = cx
                    .background_spawn(async move {
                        let decoded = crate::services::image_files::decode_import(
                            file_io.as_ref(),
                            &decode_path,
                        )
                        .map_err(|error| format!("Open failed ({}): {error}", error.code()))?;
                        prepare_import(decoded, &decode_path)
                    })
                    .await;
                let result = this.update(cx, |app, cx| match prepared {
                    Ok(loaded) => {
                        app.install_prepared_import(loaded, saveable_import_source(&path), cx)?;
                        if super::recents::is_recent_image_path(&path) {
                            app.record_recent_file(&path, cx);
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                });
                let _ = this.update(cx, |app, cx| {
                    app.end_loading(cx);
                    match result {
                        Ok(Ok(())) => app.set_status_error(None, cx),
                        Ok(Err(error)) => app.set_status_error(Some(error), cx),
                        Err(_) => {}
                    }
                });
            })
            .detach();
        }
    }
}

/// Poll the background loader's fraction. The loader cannot touch App state
/// from its thread.
fn watch_open_progress(generation: u64, progress: Arc<AtomicU32>, cx: &mut Context<App>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(PROGRESS_POLL).await;
            let stop = this
                .update(cx, |app, cx| {
                    let loading = app.state.read(cx).loading;
                    if app.loading_generation != generation || loading.is_none() {
                        return true;
                    }
                    let fraction = progress.load(Ordering::Relaxed) as f32 / 1000.0;
                    if fraction > 0.0 {
                        app.set_loading_progress(fraction, cx);
                    }
                    false
                })
                .unwrap_or(true);
            if stop {
                break;
            }
        }
    })
    .detach();
}

fn prepare_project(
    path: &Path,
    file_io: &dyn FileIo,
    progress: &AtomicU32,
) -> Result<(LoadedDocument, CanvasImage), String> {
    if !super::is_existing_ptz_file(path) {
        return Err("startup path must be an existing regular .ptz file".to_owned());
    }
    file_io
        .approve_path(path)
        .map_err(|error| format!("path approval failed: {error:?}"))?;
    let mut loaded = load_document_candidate_with_progress(file_io, path, &mut |fraction| {
        let scaled = (fraction.clamp(0.0, 1.0) * 1000.0).round() as u32;
        progress.store(scaled, Ordering::Relaxed);
    })
    .map_err(|error| format!("document load failed: {error:?}"))?;
    prewarm_display_mips(&loaded);
    let rgba = std::mem::take(&mut loaded.display_rgba);
    let canvas = CanvasImage::from_rgba(loaded.display_width, loaded.display_height, rgba)
        .map_err(|error| format!("document presentation failed: {error:?}"))?;
    Ok((loaded, canvas))
}

/// Build the imported document where its decode ran, warming display mips.
pub(crate) fn prepare_import(
    decoded: crate::services::image_files::DecodedImport,
    path: &Path,
) -> Result<LoadedDocument, String> {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("Imported image")
        .to_owned();
    let id = format!(
        "import-{}-{}",
        std::process::id(),
        super::commands::next_import_id()
    );
    let loaded =
        LoadedDocument::imported_image(id, name, decoded.width, decoded.height, decoded.rgba)
            .map_err(|error| format!("import failed: {error:?}"))?;
    prewarm_display_mips(&loaded);
    Ok(loaded)
}

/// Build LOD 1..3 mips off-thread while the loading overlay still owns the window.
pub(super) fn prewarm_display_mips(loaded: &LoadedDocument) {
    for layer in loaded.document.view().layers {
        let Some(pixels) = loaded.document.get_layer(&layer.id) else {
            continue;
        };
        pixels.grid().prewarm_mips();
    }
}

fn is_project_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ptz"))
}

pub(crate) fn saveable_import_source(path: &Path) -> Option<PathBuf> {
    let ext = path.extension().and_then(OsStr::to_str)?;
    if ext.eq_ignore_ascii_case("png")
        || ext.eq_ignore_ascii_case("jpg")
        || ext.eq_ignore_ascii_case("jpeg")
        || ext.eq_ignore_ascii_case("webp")
    {
        Some(path.to_path_buf())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loaded_document_warms_every_display_mip() {
        let loaded = LoadedDocument::imported_image(
            "prewarm-doc".into(),
            "prewarm".into(),
            512,
            512,
            vec![128; 512 * 512 * 4],
        )
        .expect("imported document");
        let layer_id = loaded.document.view().layers[0].id.clone();
        let grid = loaded.document.get_layer(&layer_id).expect("layer").grid();
        assert!(!grid.tile_block(0, 0).expect("tile").mip_initialized(1));

        prewarm_display_mips(&loaded);

        for ty in 0..grid.tiles_h() {
            for tx in 0..grid.tiles_w() {
                let block = grid.tile_block(tx, ty).expect("stored tile");
                for lod in 1..=3 {
                    assert!(block.mip_initialized(lod), "tile ({tx}, {ty}) LOD {lod}");
                }
            }
        }
    }
}
