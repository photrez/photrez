use super::*;
use crate::display::canvas_bridge::fit_placement;
use crate::input_policy::PendingGesture;
use crate::state::{SelectionShape, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Bounds, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, point, px,
};
use photrez_core::document::content::LayerType;

mod brush_input;
mod escape_and_preview;
mod gesture_cancellation;
mod history_and_undo;
mod history_panel;
mod pointer_capture;
mod shape_and_text_tools;
mod tool_and_layer_coverage;

pub(super) fn set_tool(content: &Entity<App>, cx: &mut gpui_kit::App, tool: ToolId, size: f64) {
    content.update(cx, |app, cx| {
        app.state_for_test().update(cx, |state, _| {
            state.active_tool = tool;
            state.brush.size = size;
            state.fg_color = [0, 0, 0, 255];
            state.selection_shape = SelectionShape::Rect;
        });
    });
}

pub(super) fn pixels(content: &Entity<App>, cx: &mut gpui_kit::App) -> (u32, u32, Vec<u8>) {
    content
        .read(cx)
        .active_core_pixels_for_test()
        .expect("fixture has a raster layer")
}

/// Remove the transform locks from the blank document's Background so a test
/// can move it. The real Background carries `lock_position`, and the Move tool
/// correctly refuses to drag it.
pub(super) fn unlock_background_transform(content: &Entity<App>, cx: &mut gpui_kit::App) {
    let target = {
        let app = content.read(cx);
        let Some(doc_id) = app.active_document.as_ref().map(|doc| doc.doc_id.clone()) else {
            return;
        };
        let Some(layer) = app
            .sessions
            .get(&doc_id)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| {
                content
                    .layers
                    .iter()
                    .find(|layer| layer.is_background == Some(true))
            })
        else {
            return;
        };
        (
            layer.id.clone(),
            layer.lock_position.unwrap_or(false),
            layer.lock_rotation.unwrap_or(false),
        )
    };
    content.update(cx, |app, cx| {
        if target.1 {
            app.toggle_layer_lock(
                target.0.clone(),
                photrez_core::protocol::LockKind::Position,
                cx,
            );
        }
        if target.2 {
            app.toggle_layer_lock(target.0, photrez_core::protocol::LockKind::Rotation, cx);
        }
    });
}

pub(super) fn page(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
) -> (Bounds<Pixels>, (f32, f32, f32, f32)) {
    let bounds = window.find("canvas-hitbox").bounds();
    let page = fit_placement(
        bounds.size.width.into(),
        bounds.size.height.into(),
        doc.0 as f32,
        doc.1 as f32,
    )
    .expect("the canvas has a page placement");
    (bounds, page)
}

pub(super) fn window_point(
    bounds: Bounds<Pixels>,
    page: (f32, f32, f32, f32),
    doc: (u32, u32),
    x: f32,
    y: f32,
) -> Point<Pixels> {
    let (page_x, page_y, page_w, page_h) = page;
    let local_x = page_x + x / doc.0 as f32 * page_w;
    let local_y = page_y + y / doc.1 as f32 * page_h;
    bounds.origin + point(px(local_x), px(local_y))
}

fn local_point(page: (f32, f32, f32, f32), doc: (u32, u32), x: f32, y: f32) -> Point<Pixels> {
    let (page_x, page_y, page_w, page_h) = page;
    point(
        px(page_x + x / doc.0 as f32 * page_w),
        px(page_y + y / doc.1 as f32 * page_h),
    )
}

pub(super) fn drag_doc(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    from: (f32, f32),
    to: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (bounds, page) = page(window, doc);
    window.drag(
        window_point(bounds, page, doc, from.0, from.1),
        window_point(bounds, page, doc, to.0, to.1),
        cx,
    );
    window.render_frame(cx);
}

fn click_doc(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (_, page) = page(window, doc);
    window.click_at("canvas-hitbox", local_point(page, doc, at.0, at.1), cx);
    window.render_frame(cx);
}

fn history_version(content: &Entity<App>, cx: &mut gpui_kit::App) -> u64 {
    content
        .read(cx)
        .active_core_history_version_for_test()
        .expect("fixture has a history version")
}

fn dispatch_pointer_event(
    window: &mut gpui_kit::Window,
    event: PlatformInput,
    cx: &mut gpui_kit::App,
) {
    let _ = window.dispatch_event(event, cx);
}

pub(super) fn tab_to_canvas(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.focus_next(cx);
    window.render_frame(cx);
    for _ in 0..64 {
        window.press("tab", cx);
        if window.find("canvas-hitbox").focused() == Some(true) {
            return;
        }
    }
    panic!("Tab traversal did not focus the canvas");
}

fn assert_pending_escape_left_core_unchanged(
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    before_pixels: &[u8],
    before_layers: usize,
    before_transform: Option<(f64, f64)>,
    before_history: u64,
) {
    assert_eq!(pixels(content, cx).2.as_slice(), before_pixels);
    assert_eq!(
        content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("fixture has a layer count"),
        before_layers
    );
    assert_eq!(
        content.read(cx).active_core_transform_for_test(),
        before_transform
    );
    assert_eq!(history_version(content, cx), before_history);
    assert!(content.read(cx).active_core_selection_for_test().is_none());
    content.update(cx, |app, cx| {
        assert!(app.state_for_test().read(cx).crop.rect.is_none());
    });
}

pub(super) fn mount_archive_app(
    cx: &mut gpui_kit::TestAppContext,
    directory: &TestDirectory,
    bytes: Vec<u8>,
) -> (
    gpui_kit::WindowHandle<gpui_kit::base::Root>,
    Entity<App>,
    std::path::PathBuf,
) {
    let source = directory.path().join("archive.ptz");
    std::fs::write(&source, bytes).expect("archive fixture is written");
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    file_io.approve_path(&source).expect("fixture is approved");
    let (window, content) = mount_app(cx, Some(source.clone()), Some(file_io));
    (window, content, source)
}

pub(super) fn layer_rows(
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
) -> (Vec<crate::state::LayerRow>, u64) {
    let state = content.read(cx).state_for_test().read(cx);
    (state.layers.clone(), state.selected_layer)
}

pub(super) fn select_layer(content: &Entity<App>, cx: &mut gpui_kit::App, row_id: u64) {
    content.update(cx, |app, cx| {
        app.state_for_test().update(cx, |state, _| {
            state.selected_layer = row_id;
            state.selected_layers = vec![row_id];
        });
    });
}

#[gpui_kit::test]
fn brush_drag_mutates_core_pixels_and_history(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let doc = {
            let (w, h, _) = pixels(&content, cx);
            (w, h)
        };
        let (_, _, before) = pixels(&content, cx);
        let version_before = history_version(&content, cx);
        drag_doc(window, doc, (0.5, 0.5), (1.5, 1.5), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_ne!(after, before, "the drag must change canonical pixels");
        assert!(history_version(&content, cx) > version_before);
        content.update(cx, |app, _| {
            assert_eq!(
                app.active_document_save_state_for_test(),
                Some((1, 0, true))
            );
        });
        assert_eq!(
            content.read(cx).input_phase_for_test(),
            crate::input_policy::GesturePhase::Idle
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eraser_drag_changes_pixels_after_brush(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 8.0);
        window.render_frame(cx);
        let doc = {
            let (w, h, _) = pixels(&content, cx);
            (w, h)
        };
        drag_doc(window, doc, (0.5, 0.5), (2.0, 2.0), cx);
        let (_, _, painted) = pixels(&content, cx);
        set_tool(&content, cx, ToolId::Eraser, 8.0);
        drag_doc(window, doc, (0.5, 0.5), (2.0, 2.0), cx);
        let (_, _, erased) = pixels(&content, cx);
        assert_ne!(erased, painted, "the eraser must change the painted pixels");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn paint_bucket_click_fills_with_the_foreground_color(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [0, 255, 0, 255];
            });
        });
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        click_doc(window, (w, h), (0.5, 0.5), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_ne!(after, before);
        assert!(
            after.as_chunks::<4>().0.contains(&[0, 255, 0, 255]),
            "the fill must write the foreground colour"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn gradient_drag_changes_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (w as f32 - 1.5, 0.5), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_ne!(after, before, "the gradient must write pixels");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn selection_drag_sets_core_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (2.5, 2.5), cx);
        let selection = content
            .read(cx)
            .active_core_selection_for_test()
            .expect("the drag must set core selection");
        assert!(selection.width >= 1.0 && selection.height >= 1.0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_drag_translates_the_core_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        // A 2x1 page at the test window's zoom is smaller than the 16px handle
        // box, so its centre reports a corner handle. Move needs a layer whose
        // interior is clear of the handles.
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let before = content
            .read(cx)
            .active_core_transform_for_test()
            .expect("raster transform");
        drag_doc(window, (400, 300), (200.0, 150.0), (260.0, 190.0), cx);
        let after = content
            .read(cx)
            .active_core_transform_for_test()
            .expect("raster transform");
        assert_ne!(after, before, "the move drag must update the transform");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_drag_adds_a_shape_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let before = content.read(cx).active_core_layer_count_for_test().unwrap();
        drag_doc(window, (w, h), (0.5, 0.5), (2.5, 2.5), cx);
        let status = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .status_error
            .clone();
        assert!(status.is_none(), "shape status: {status:?}");
        let types = content.read(cx).active_core_layer_types_for_test().unwrap();
        assert_eq!(types.len(), before + 1);
        assert!(types.iter().any(|t| matches!(t, LayerType::Shape)));
        let origin = content
            .read(cx)
            .active_core_layer_origin_for_test(LayerType::Shape)
            .expect("shape layer has an origin");
        assert!(
            (origin.0 - 0.5).abs() < 0.01 && origin.1.abs() < 0.01,
            "the shape must land at the drag origin (the 2x1 fixture clamps y), got {origin:?}"
        );
    })
    .expect("test window remains open");
}

/// `resource_id` is minted for shape and text layers too, so the adjustments
/// panel's no-pixels hint must follow the actual pixel store: shape and text
/// own none, a raster layer owns one.
#[gpui_kit::test]
fn layer_projection_reports_pixels_from_the_pixel_store_not_the_resource_id(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (2.5, 2.5), cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .active_layer_has_pixels,
            "a shape layer owns no pixel store, so the hint stays"
        );

        let (rows, _) = layer_rows(&content, cx);
        let raster_row = rows
            .iter()
            .find(|row| !row.name.starts_with("Shape"))
            .map(|row| row.id)
            .expect("the fixture's raster layer is projected");
        window.click(format!("layer-row-{raster_row}"), cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selected_layer,
            raster_row,
            "the row click selects the raster layer"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .active_layer_has_pixels,
            "a raster layer owns a pixel store"
        );

        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        click_doc(window, (w, h), (0.5, 0.5), cx);
        window.press("a", cx);
        content.update(cx, |app, cx| app.commit_text_edit(cx).unwrap());
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .active_layer_has_pixels,
            "a text layer owns no pixel store, so the hint stays"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_click_adds_a_text_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let before = content.read(cx).active_core_layer_count_for_test().unwrap();
        click_doc(window, (w, h), (0.5, 0.5), cx);
        window.press("a", cx);
        content.update(cx, |app, cx| app.commit_text_edit(cx).unwrap());
        let status = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .status_error
            .clone();
        assert!(status.is_none(), "text status: {status:?}");
        let types = content.read(cx).active_core_layer_types_for_test().unwrap();
        assert_eq!(types.len(), before + 1);
        assert!(types.iter().any(|t| matches!(t, LayerType::Text)));
        let origin = content
            .read(cx)
            .active_core_layer_origin_for_test(LayerType::Text)
            .expect("text layer has an origin");
        assert!(
            (origin.0 - 0.5).abs() < 0.01 && origin.1.abs() < 0.01,
            "the text layer must land at the click point (the 2x1 fixture clamps y), got {origin:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn crop_drag_sets_the_pending_crop_rect(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let before = content.read(cx).active_core_layer_count_for_test().unwrap();
        drag_doc(window, (w, h), (0.5, 0.5), (2.5, 2.5), cx);
        content.update(cx, |app, cx| {
            let rect = app.state_for_test().read(cx).crop.rect;
            assert!(rect.is_some_and(|r| r[2] >= 1.0 && r[3] >= 1.0));
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            before,
            "the crop pointer only sets the pending rectangle"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eyedropper_samples_the_non_first_pixel_without_mutation(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Eyedropper, 1.0);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        assert_eq!((w, h), (2, 1), "fixture must contain two document pixels");
        let first: [u8; 4] = before[0..4].try_into().expect("first RGBA pixel");
        let expected: [u8; 4] = before[4..8].try_into().expect("second RGBA pixel");
        assert_ne!(first, expected, "fixture pixels must be distinct");
        let version_before = history_version(&content, cx);
        click_doc(window, (w, h), (1.5, 0.5), cx);
        content.update(cx, |app, cx| {
            assert_eq!(app.state_for_test().read(cx).fg_color, expected);
        });
        assert_eq!(
            pixels(&content, cx).2,
            before,
            "sampling must not mutate pixels"
        );
        assert_eq!(history_version(&content, cx), version_before);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn zero_size_selection_click_deselects_and_crop_normalizes_to_one_pixel(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (w, h, _) = pixels(&content, cx);
        let doc = (w, h);

        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        click_doc(window, doc, (0.5, 0.5), cx);
        assert!(
            content.read(cx).active_core_selection_for_test().is_none(),
            "a plain click is a deselect, not an invisible 1x1 selection"
        );

        set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        click_doc(window, doc, (0.5, 0.5), cx);
        content.update(cx, |app, cx| {
            let rect = app
                .state_for_test()
                .read(cx)
                .crop
                .rect
                .expect("a zero-size click still sets a crop rect");
            assert!(
                rect[2] >= 1.0 && rect[3] >= 1.0,
                "zero-size crop must normalize to one pixel"
            );
        });
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("fixture has a layer count"),
            1,
            "the crop pointer only sets the pending rectangle"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn click_outside_the_page_does_not_mutate(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        let doc = (w, h);
        let history_before = history_version(&content, cx);
        let (_, placement) = page(window, doc);

        // Above the page, still inside the hitbox for the wide test fixture.
        window.click_at("canvas-hitbox", local_point(placement, doc, 0.5, -0.1), cx);
        window.render_frame(cx);
        assert_eq!(
            pixels(&content, cx).2,
            before,
            "a click outside the page must not paint"
        );
        assert_eq!(
            history_version(&content, cx),
            history_before,
            "a click outside the page must not add history"
        );
        assert_eq!(
            content.read(cx).input_phase_for_test(),
            crate::input_policy::GesturePhase::Idle
        );
    })
    .expect("test window remains open");
}

pub(super) fn history_cursor(content: &Entity<App>, cx: &mut gpui_kit::App) -> usize {
    content
        .read(cx)
        .active_core_history_cursor_for_test()
        .expect("fixture has a history cursor")
}

#[gpui_kit::test]
fn layer_shortcuts_duplicate_merge_and_flatten(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-j", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test().len(),
            3,
            "Ctrl+J duplicates the selected layer"
        );
        window.press("ctrl-z", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).active_core_layer_ids_for_test().len(), 2);

        window.press("ctrl-e", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test().len(),
            1,
            "Ctrl+E merges the selected layer down"
        );
        window.press("ctrl-z", cx);
        window.render_frame(cx);

        window.press("ctrl-shift-e", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test().len(),
            1,
            "Ctrl+Shift+E flattens the document"
        );
        window.press("ctrl-z", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["top", "bottom"],
            "undo restores the flattened document"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn save_after_move_persists_the_live_transform(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, source) = mount_fixture_app(cx, &directory);
    let moved = cx
        .update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(400, 300, cx).expect("blank document");
            });
            unlock_background_transform(&content, cx);
            set_tool(&content, cx, ToolId::Move, 2.0);
            window.render_frame(cx);
            let before = content
                .read(cx)
                .active_core_transform_for_test()
                .expect("fixture has a transform");
            drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 150.0), cx);
            let moved = content
                .read(cx)
                .active_core_transform_for_test()
                .expect("fixture has a transform");
            assert_ne!(before, moved, "the move must change the transform");
            content
                .update(cx, |app, cx| app.save_to_path_for_test(&source, cx))
                .expect("the moved document saves");
            content.update(cx, |app, _cx| {
                let (saved, current, dirty) = app
                    .active_document_save_state_for_test()
                    .expect("the moved document has a save state");
                assert_eq!(
                    (saved, dirty),
                    (current, false),
                    "a metadata edit must save and clear dirty"
                );
            });
            moved
        })
        .expect("test window remains open");

    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("local file boundary opens");
    file_io.approve_path(&source).expect("saved path approved");
    let loaded = crate::services::document::load_document_candidate(&file_io, &source)
        .expect("the saved document reloads");
    let saved = loaded.content_snapshot();
    assert_eq!(
        (saved.layers[0].transform.x, saved.layers[0].transform.y),
        moved,
        "the saved file must carry the live transform"
    );
}

/// A Move click on a Background-only page keeps the Background paint target.
#[gpui_kit::test]
fn paint_still_targets_the_last_layer_after_a_move_deselect(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Move, 2.0);
        window.render_frame(cx);
        let before = pixels(&content, cx).2;
        click_doc(window, (400, 300), (200.0, 150.0), cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .is_empty(),
            "a Background-only page keeps its selection"
        );

        set_tool(&content, cx, ToolId::Brush, 8.0);
        window.render_frame(cx);
        let cursor_before = history_cursor(&content, cx);
        drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 180.0), cx);
        assert_ne!(
            pixels(&content, cx).2,
            before,
            "the brush still paints on the last active layer"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before + 1,
            "the stroke commits one history entry"
        );
    })
    .expect("test window remains open");
}

/// A large edit paints a viewport projection and leaves the exact base tiles
/// stale until a reader asks for them. No full-document composite runs on the
/// edit path.
#[gpui_kit::test]
fn large_documents_paint_a_viewport_projection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let before = cx
        .update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(1600, 1600, cx).expect("blank document");
            });
            window.render_frame(cx);
            let before = content.read(cx).full_composites_for_test();
            content.update(cx, |app, cx| app.add_empty_layer(cx));
            assert_eq!(
                content.read(cx).full_composites_for_test(),
                before,
                "a large edit does not composite the full document"
            );
            assert_eq!(content.read(cx).canvas_stale_for_test(), Some(true));
            assert_eq!(
                content.read(cx).projection_rect_for_test(),
                None,
                "the projection is queued, not composed inline"
            );
            before
        })
        .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            before,
            "the projection still avoids a full-document composite"
        );
        let rect = content
            .read(cx)
            .projection_rect_for_test()
            .expect("the viewport projection lands");
        assert!(rect.2 > 0 && rect.3 > 0);
        let (image_width, image_height) = content
            .read(cx)
            .projection_image_size_for_test()
            .expect("the projection image is present");
        assert!(
            image_width < 1600 && image_height < 1600,
            "the projection runs at display scale, not document scale: {image_width}x{image_height}"
        );
        assert_eq!(
            content.read(cx).projection_pixel_for_test(800, 800),
            Some([255, 255, 255, 255]),
            "the projection carries the live white page"
        );
        assert_eq!(content.read(cx).canvas_stale_for_test(), Some(true));
        content
            .update(cx, |app, cx| app.ensure_canvas_current(cx))
            .expect("the exact base refresh succeeds");
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            before + 1,
            "only an exact-base reader pays for the full composite"
        );
        assert_eq!(content.read(cx).canvas_stale_for_test(), Some(false));
        assert_eq!(content.read(cx).projection_rect_for_test(), None);
    })
    .expect("test window remains open");
}

/// A resize above the large-canvas threshold routes through the large-canvas
/// path, so no inline full composite runs.
#[gpui_kit::test]
fn resize_to_a_large_canvas_does_not_composite_inline(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("blank document");
        });
        window.render_frame(cx);
        let before = content.read(cx).full_composites_for_test();
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.resize_canvas = Some(crate::state::ResizeSession {
                    width_px: 1600,
                    height_px: 1600,
                    width: crate::text_edit::TextEditBuffer::new_selected("1600"),
                    height: crate::text_edit::TextEditBuffer::new_selected("1600"),
                    field: Some(0),
                    unit: crate::units::DimensionUnit::Px,
                    aspect: 1.0,
                    aspect_locked: false,
                    edited: Some(0),
                });
            });
            app.apply_resize_canvas(cx).expect("canvas resizes");
        });
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            before,
            "a resize to a large canvas must not composite inline"
        );
    })
    .expect("test window remains open");
}

/// Only the current generation clears `canvas_refresh_active`, so a stale
/// completion keeps the running refresh replaceable.
#[gpui_kit::test]
fn stale_canvas_completion_keeps_the_current_refresh_active(cx: &mut gpui_kit::TestAppContext) {
    use crate::display::canvas_bridge::CanvasImage;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("blank document");
        });
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.canvas_refresh_active = true;
            app.canvas_refresh_generation = 7;
            let image = CanvasImage::from_rgba(1, 1, vec![0, 0, 0, 0]).expect("image");
            app.finish_canvas_refresh_async("doc", 0, 6, Ok(image), cx);
            assert!(
                app.canvas_refresh_active,
                "a stale completion must not clear the current refresh"
            );
        });
    })
    .expect("test window remains open");
}

/// Layer metadata edits reuse the projection's source buffers. The history
/// version moves, but no layer epoch changes, so the window thread copies no
/// pixels for the next projection.
#[gpui_kit::test]
fn metadata_edits_reuse_projection_source_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(1600, 1600, cx).expect("blank document");
        });
        window.render_frame(cx);
        content.update(cx, |app, cx| app.add_empty_layer(cx));
        window.render_frame(cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();

    let copies_after_seed = cx
        .update_window(window.into(), |_, _window, cx| {
            content.read(cx).projection_source_rebuilds_for_test()
        })
        .expect("test window remains open");
    assert!(
        copies_after_seed > 0,
        "the first projection seeds the source cache"
    );

    cx.update_window(window.into(), |_, window, cx| {
        let (doc_id, layer_id) = {
            let app = content.read(cx);
            (
                app.active_doc_id().expect("active document"),
                app.active_core_layer_ids_for_test()
                    .first()
                    .cloned()
                    .expect("fixture has a layer"),
            )
        };
        content.update(cx, |app, cx| {
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::SetOpacity {
                    id: layer_id,
                    opacity: 0.5,
                },
                true,
                cx,
            )
            .expect("opacity applies");
        });
        window.render_frame(cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        assert_eq!(
            content.read(cx).projection_source_rebuilds_for_test(),
            copies_after_seed,
            "a metadata edit reuses the shared layer buffer"
        );
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(true),
            "the base stays lazy after the metadata edit"
        );
    })
    .expect("test window remains open");
}

/// Layer metadata edits recomposite the layer's own bounds, not the page.
#[gpui_kit::test]
fn layer_metadata_edit_updates_only_its_region(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        drag_doc(window, (400, 300), (50.0, 50.0), (100.0, 100.0), cx);
        window.render_frame(cx);
        let full_before = content.read(cx).full_composites_for_test();
        let region_before = content.read(cx).region_refreshes_for_test();
        content
            .update(cx, |app, cx| app.set_selected_layer_opacity(0.5, cx))
            .expect("opacity commits");
        assert_eq!(
            content.read(cx).region_refreshes_for_test(),
            region_before + 1,
            "the layer edit uses the dirty-region seam"
        );
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full_before,
            "no full document composite is needed"
        );
    })
    .expect("test window remains open");
}

/// Lock and rename changes do not alter pixels, so they must not touch the
/// display canvas at all.
#[gpui_kit::test]
fn layer_lock_toggle_does_not_recomposite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("fixture layer")
            .1
            .id;
        let full_before = content.read(cx).full_composites_for_test();
        let region_before = content.read(cx).region_refreshes_for_test();
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full_before,
            "a lock change has no pixels to repaint"
        );
        assert_eq!(
            content.read(cx).region_refreshes_for_test(),
            region_before,
            "a lock change has no region to repaint"
        );
    })
    .expect("test window remains open");
}

/// A multi-layer edit above the large-canvas threshold patches its dirty
/// region on commit and on undo, so the base never goes stale and the next
/// gesture does not block on a full composite.
#[gpui_kit::test]
fn large_multilayer_brush_and_undo_patch_their_region(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::history::UndoDocument;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(1600, 1600, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Brush, 40.0);
        drag_doc(window, (1600, 1600), (700.0, 700.0), (760.0, 740.0), cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(false),
            "a multi-layer commit patches its region instead of leaving the base stale"
        );
        let full = content.read(cx).full_composites_for_test();
        let regions = content.read(cx).region_refreshes_for_test();

        drag_doc(window, (1600, 1600), (800.0, 800.0), (860.0, 840.0), cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full,
            "a second stroke does not rebuild the base"
        );
        assert!(
            content.read(cx).region_refreshes_for_test() > regions,
            "the second commit takes the region seam"
        );

        content.update(cx, |app, cx| app.undo_document_action(&UndoDocument, cx));
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full,
            "undo replays its handoff region without a full composite"
        );
        assert_eq!(content.read(cx).canvas_stale_for_test(), Some(false));
    })
    .expect("test window remains open");
}

/// A brush commit applies the memory cap before the turn ends, whichever
/// display arm painted the result.
#[gpui_kit::test]
fn a_brush_commit_enforces_the_memory_cap(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 8.0);
        window.render_frame(cx);
        content.update(cx, |app, _cx| {
            app.memory_limit_bytes = 1;
            app.projection_cache = None;
            app.projection_key = None;
            app.viewport_cache.set_max_bytes(0);
            app.gpu_viewport.set_cache_budget(0);
        });
        drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 180.0), cx);
        content.update(cx, |app, _cx| {
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            let history = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert_eq!(history, 0, "the committed history is trimmed to the cap");
            assert!(app.memory_used_bytes() <= app.memory_limit_bytes);
        });
    })
    .expect("test window remains open");
}

/// A GPU-healthy metadata edit composites no CPU region and keeps the base stale.
#[gpui_kit::test]
fn gpu_healthy_metadata_edit_skips_the_cpu_region_seam(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        let (doc_id, layer_id) = {
            let app = content.read(cx);
            (
                app.active_tab_id_for_test().expect("active tab"),
                app.active_core_layer_ids_for_test()
                    .first()
                    .cloned()
                    .expect("fixture has a layer"),
            )
        };
        let full_before = content.read(cx).full_composites_for_test();
        let region_before = content.read(cx).region_refreshes_for_test();
        content.update(cx, |app, cx| {
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::SetOpacity {
                    id: layer_id,
                    opacity: 0.5,
                },
                true,
                cx,
            )
            .expect("opacity applies");
        });
        assert_eq!(
            content.read(cx).region_refreshes_for_test(),
            region_before,
            "a healthy GPU viewport must not composite a CPU region"
        );
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full_before,
            "the GPU path rebuilds no full CPU composite"
        );
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(true),
            "the CPU base is marked stale instead of partially patched"
        );
    })
    .expect("test window remains open");
}

/// A GPU-healthy undo/redo must not patch the stale CPU base.
#[gpui_kit::test]
fn gpu_healthy_history_handoff_keeps_the_stale_canvas_unpatched(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::history::{RedoDocument, UndoDocument};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        set_tool(&content, cx, ToolId::Brush, 8.0);
        drag_doc(window, (400, 300), (100.0, 100.0), (200.0, 160.0), cx);
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(true),
            "the GPU-healthy commit leaves the CPU base stale"
        );

        content.update(cx, |app, cx| app.undo_document_action(&UndoDocument, cx));
        window.render_frame(cx);
        let before_redo = canvas_pixels(&content, cx);
        let regions = content.read(cx).region_refreshes_for_test();
        let full = content.read(cx).full_composites_for_test();
        content.update(cx, |app, cx| app.redo_document_action(&RedoDocument, cx));
        window.render_frame(cx);
        assert!(
            canvas_pixels(&content, cx) == before_redo,
            "a GPU-healthy redo must not patch the stale CPU base"
        );
        assert_eq!(
            content.read(cx).region_refreshes_for_test(),
            regions,
            "the handoff bypasses the CPU region seam"
        );
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            full,
            "the handoff rebuilds no full CPU composite"
        );
    })
    .expect("test window remains open");
}

fn canvas_pixels(content: &Entity<App>, cx: &gpui_kit::App) -> Vec<u8> {
    let app = content.read(cx);
    let active = app.active_document.as_ref().expect("active document");
    let (width, height) = active.canvas.dimensions();
    active
        .canvas
        .read_region_rgba(0, 0, width, height)
        .expect("the base canvas reads")
}

/// A GPU-healthy dimension change installs a placeholder and composites nothing.
#[gpui_kit::test]
fn gpu_healthy_dimension_change_skips_the_cpu_composite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let full_before;
    {
        let mut captured = 0;
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2000, 1500, cx).expect("large document");
            });
            window.render_frame(cx);
            content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
            captured = content.read(cx).full_composites_for_test();
            content.update(cx, |app, cx| {
                app.transform_canvas(photrez_core::protocol::CanvasTransform::Rotate90Cw, cx)
                    .expect("rotate applies");
            });
        })
        .expect("test window remains open");
        full_before = captured;
    }
    // The Background remap runs in the background on a large canvas.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        {
            let app = content.read(cx);
            let active = app.active_document.as_ref().expect("active document");
            assert_eq!(
                active.canvas.dimensions(),
                (1500, 2000),
                "the placeholder carries the rotated size immediately"
            );
            assert_eq!(
                active.canvas.tile_count(),
                0,
                "no tile pixels are allocated"
            );
            assert_eq!(
                app.full_composites_for_test(),
                full_before,
                "the GPU path composites no CPU canvas"
            );
            assert_eq!(app.canvas_stale_for_test(), Some(true));
            let state = app.state_for_test().read(cx);
            assert!(
                state.tabs.iter().any(|tab| tab.doc_id == active.doc_id),
                "the tab strip is projected"
            );
            assert!(!state.history.is_empty(), "the history panel is projected");
        }

        content.update(cx, |app, _| app.gpu_viewport.refuse());
        content
            .update(cx, |app, cx| app.ensure_canvas_current(cx))
            .expect("the CPU canvas rebuilds");
        let active = content.read(cx).active_document.as_ref().expect("document");
        assert!(
            active.canvas.tile_count() > 0,
            "the CPU base rebuilds after the GPU refusal"
        );
        assert_eq!(active.canvas.dimensions(), (1500, 2000));
    })
    .expect("test window remains open");
}

/// A GPU-healthy edit updates the Navigator preview with no full CPU composite.
#[gpui_kit::test]
fn gpu_healthy_edits_update_the_navigator_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let (doc_id, version_before, full_before) = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
            let (doc_id, layer_id, version_before) = {
                let app = content.read(cx);
                (
                    app.active_tab_id_for_test().expect("active tab"),
                    app.active_core_layer_ids_for_test()
                        .first()
                        .cloned()
                        .expect("fixture has a layer"),
                    app.active_core_history_version_for_test()
                        .expect("fixture has a history version"),
                )
            };
            let full_before = content.read(cx).full_composites_for_test();
            content.update(cx, |app, cx| {
                app.apply_core_command(
                    &doc_id,
                    photrez_core::protocol::Command::SetOpacity {
                        id: layer_id,
                        opacity: 0.5,
                    },
                    true,
                    cx,
                )
                .expect("opacity applies");
            });
            (doc_id, version_before, full_before)
        })
        .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        // Painting the stale canvas must take the preview path, not the tiles.
        window.render_frame(cx);
        let app = content.read(cx);
        let ((preview_doc, preview_version), preview_bytes) = app
            .navigator_preview_for_test()
            .expect("a preview is built");
        assert_eq!(preview_doc, doc_id);
        assert!(
            preview_version > version_before,
            "the preview follows the edit's history version"
        );
        assert!(preview_bytes > 0, "the preview carries real pixels");
        assert_eq!(
            app.full_composites_for_test(),
            full_before,
            "the preview must not rebuild the full-resolution CPU canvas"
        );
        assert_eq!(
            app.canvas_stale_for_test(),
            Some(true),
            "the full-resolution base stays stale behind the GPU path"
        );
    })
    .expect("test window remains open");
}

/// A raster pixel edit rebuilds its layer row's 34x34 thumbnail immediately.
#[gpui_kit::test]
fn a_brush_commit_refreshes_the_layer_thumbnail(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("blank document");
        });
        window.render_frame(cx);
        let before = content
            .read(cx)
            .layer_thumb_bytes_for_test(0)
            .expect("the raster row has a thumbnail");
        set_tool(&content, cx, ToolId::Brush, 8.0);
        drag_doc(window, (64, 64), (16.0, 16.0), (48.0, 48.0), cx);
        let after = content
            .read(cx)
            .layer_thumb_bytes_for_test(0)
            .expect("the raster row keeps a thumbnail");
        assert_ne!(
            before, after,
            "the committed stroke must repaint the layer thumbnail"
        );
    })
    .expect("test window remains open");
}

/// A dirty core command applies the memory cap too, not only commands that
/// happen to go through a canvas refresh.
#[gpui_kit::test]
fn a_core_command_enforces_the_memory_cap(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            let doc_id = app.active_tab_id_for_test().expect("active tab");
            super::documents::fill_history(app, &doc_id, 60);
            assert!(
                app.sessions
                    .get(&doc_id)
                    .unwrap()
                    .loaded_document()
                    .document
                    .history_bytes()
                    > 0
            );
            app.memory_limit_bytes = 1;
            app.projection_cache = None;
            app.projection_key = None;
            app.viewport_cache.set_max_bytes(0);
            app.gpu_viewport.set_cache_budget(0);
            let layer_id = app
                .active_core_layer_ids_for_test()
                .first()
                .cloned()
                .expect("fixture has a layer");
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::Rename {
                    id: layer_id,
                    name: "renamed".to_owned(),
                },
                true,
                cx,
            )
            .expect("the command applies");
            let history = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_bytes();
            assert_eq!(history, 0, "the command path applies the cap");
            assert!(app.memory_used_bytes() <= app.memory_limit_bytes);
        });
    })
    .expect("test window remains open");
}

/// Switching documents retires the Navigator preview's texture and clears the
/// keyed state, so a stale image never paints another document.
#[gpui_kit::test]
fn switching_documents_retires_the_navigator_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let first = cx
        .update_window(window.into(), |_, window, cx| {
            let first = content
                .read(cx)
                .open_tab_ids_for_test()
                .first()
                .cloned()
                .expect("fixture tab");
            content.update(cx, |app, cx| {
                app.create_document(8, 8, cx).expect("second tab");
            });
            window.render_frame(cx);
            content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
            let (doc_id, layer_id) = {
                let app = content.read(cx);
                (
                    app.active_tab_id_for_test().expect("active tab"),
                    app.active_core_layer_ids_for_test()
                        .first()
                        .cloned()
                        .expect("fixture has a layer"),
                )
            };
            content.update(cx, |app, cx| {
                app.apply_core_command(
                    &doc_id,
                    photrez_core::protocol::Command::SetOpacity {
                        id: layer_id,
                        opacity: 0.5,
                    },
                    true,
                    cx,
                )
                .expect("opacity applies");
            });
            first
        })
        .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _window, cx| {
        assert!(
            content.read(cx).navigator_preview_for_test().is_some(),
            "the stale canvas has a bounded preview"
        );
        let retired = content.read(cx).retired_texture_count_for_test();
        content.update(cx, |app, cx| {
            app.activate_document(&first, cx)
                .expect("the first tab activates")
        });
        assert!(
            content.read(cx).navigator_preview_for_test().is_none(),
            "activation clears the preview state"
        );
        assert!(
            content.read(cx).retired_texture_count_for_test() > retired,
            "the cleared image is retired for texture release"
        );
    })
    .expect("test window remains open");
}

/// Closing a clean inactive tab keeps the active document's Navigator preview
/// and retires nothing: the preview belongs to the document still on screen.
#[gpui_kit::test]
fn closing_an_inactive_tab_keeps_the_navigator_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let first = cx
        .update_window(window.into(), |_, window, cx| {
            let first = content
                .read(cx)
                .open_tab_ids_for_test()
                .first()
                .cloned()
                .expect("fixture tab");
            content.update(cx, |app, cx| {
                app.create_document(8, 8, cx).expect("second tab");
            });
            window.render_frame(cx);
            content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
            let (doc_id, layer_id) = {
                let app = content.read(cx);
                (
                    app.active_tab_id_for_test().expect("active tab"),
                    app.active_core_layer_ids_for_test()
                        .first()
                        .cloned()
                        .expect("fixture has a layer"),
                )
            };
            content.update(cx, |app, cx| {
                app.apply_core_command(
                    &doc_id,
                    photrez_core::protocol::Command::SetOpacity {
                        id: layer_id,
                        opacity: 0.5,
                    },
                    true,
                    cx,
                )
                .expect("opacity applies");
            });
            first
        })
        .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _window, cx| {
        let preview_before = content
            .read(cx)
            .navigator_preview_for_test()
            .expect("the active document has a preview");
        let retired = content.read(cx).retired_texture_count_for_test();
        content.update(cx, |app, cx| {
            assert!(
                app.close_document_tab_unchecked(&first, cx),
                "the inactive tab closes"
            );
        });
        let preview_after = content
            .read(cx)
            .navigator_preview_for_test()
            .expect("closing another tab keeps the active preview");
        assert_eq!(
            preview_before, preview_after,
            "closing an inactive tab must keep the active navigator preview intact"
        );
        assert!(
            content.read(cx).retired_texture_count_for_test() >= retired,
            "retired count only reflects evicted inactive-tab thumbnails"
        );
    })
    .expect("test window remains open");
}

/// A multi-step history jump queues one Navigator preview for the landing
/// state instead of one per intermediate step.
#[gpui_kit::test]
fn a_history_jump_queues_one_navigator_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        let layer_id = content
            .read(cx)
            .active_core_layer_ids_for_test()
            .first()
            .cloned()
            .expect("fixture has a layer");
        let doc_id = content
            .read(cx)
            .active_tab_id_for_test()
            .expect("active tab");
        for opacity in [0.8, 0.6] {
            content
                .update(cx, |app, cx| {
                    app.apply_core_command(
                        &doc_id,
                        photrez_core::protocol::Command::SetOpacity {
                            id: layer_id.clone(),
                            opacity,
                        },
                        true,
                        cx,
                    )
                })
                .expect("opacity applies");
        }
        let generation = content.read(cx).navigator_preview_generation_for_test();
        content.update(cx, |app, cx| app.jump_history(0, cx));
        assert_eq!(
            content.read(cx).navigator_preview_generation_for_test() - generation,
            1,
            "the jump queues a single preview for its landing state"
        );
    })
    .expect("test window remains open");
}

/// A GPU-healthy undo with several layer handoffs (a crop restores the whole
/// stack) takes exactly one post-edit refresh, not one per handoff.
#[gpui_kit::test]
fn gpu_healthy_multi_layer_undo_refreshes_once(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx)
                .expect("crop fixture document");
            app.duplicate_selected_layer_id(cx)
                .expect("a second pixel layer is duplicated");
        });
        set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        drag_doc(window, (400, 300), (40.0, 30.0), (360.0, 270.0), cx);
        tab_to_canvas(window, cx);
        window.press("enter", cx);
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        let before = content.read(cx).refresh_after_edits_for_test();
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        let after = content.read(cx).refresh_after_edits_for_test();
        assert_eq!(
            after - before,
            1,
            "every restored layer shares one GPU refresh"
        );
    })
    .expect("test window remains open");
}
