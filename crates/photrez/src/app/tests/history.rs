use super::canvas_input::{drag_doc, pixels, set_tool};
use super::*;
use crate::app::history::{RedoDocument, UndoDocument};
use crate::state::{HistoryRow, LayerTab, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{PlatformInput, ScrollDelta, ScrollEvent, point, px};

/// The core history cursor drives the page: undoing a drawn shape restores the
/// white Background composite and the page-sized selection frame, and redo puts
/// the shape back.
#[gpui_kit::test]
fn undo_restores_the_page_and_redo_restores_the_shape(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (400, 200), (50.0, 50.0), (150.0, 120.0), cx);
        window.render_frame(cx);
        let layers_after_draw =
            content.update(cx, |app, cx| app.state_for_test().read(cx).layers.len());
        assert_eq!(layers_after_draw, 2, "the shape adds a second layer");

        content.update(cx, |app, cx| {
            app.undo_document_action(&UndoDocument, cx);
        });
        window.render_frame(cx);
        let (selected, layers) = content.update(cx, |app, cx| {
            let state = app.state_for_test().read(cx);
            (
                state
                    .layers
                    .iter()
                    .find(|row| row.id == state.selected_layer)
                    .map(|row| row.name.clone()),
                state.layers.len(),
            )
        });
        assert_eq!(layers, 1, "undo removes the drawn shape");
        assert_eq!(
            selected.as_deref(),
            Some("Background"),
            "undo keeps the remaining layer selected"
        );
        let (width, height, rgba) = pixels(&content, cx);
        let center = ((height / 2 * width + width / 2) as usize) * 4;
        assert_eq!(
            &rgba[center..center + 4],
            [255, 255, 255, 255],
            "the page repaints the white Background after undo"
        );

        content.update(cx, |app, cx| {
            app.redo_document_action(&RedoDocument, cx);
        });
        window.render_frame(cx);
        let restored = content.update(cx, |app, cx| app.state_for_test().read(cx).layers.len());
        assert_eq!(restored, 2, "redo restores the shape layer");
    })
    .expect("test window remains open");
}

/// Undoing a canvas rotate refits the camera instead of keeping the old view.
#[gpui_kit::test]
fn undoing_a_canvas_rotate_refits_the_camera(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.transform_canvas(photrez_core::protocol::CanvasTransform::Rotate90Cw, cx)
                .expect("rotate applies");
        });
        window.render_frame(cx);
        content.update(cx, |app, _| {
            if let Some(document) = app.active_document.as_mut() {
                document.camera = crate::display::canvas_bridge::Camera::new(10.0, 20.0, 1.0);
            }
        });
        content.update(cx, |app, cx| {
            app.undo_document_action(&UndoDocument, cx);
        });
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .active_document
                .as_ref()
                .expect("active document")
                .camera
                .is_none(),
            "a dimension-changing undo refits the camera"
        );
    })
    .expect("test window remains open");
}

/// History rows fill the wide dock and a long list scrolls under the wheel.
#[gpui_kit::test]
fn history_fills_the_wide_dock_and_scrolls(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1536.0);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.layer_tab = LayerTab::History;
                state.history = (0..40)
                    .map(|index| HistoryRow {
                        label: format!("Step {index}"),
                        applied: index == 0,
                        current: index == 0,
                    })
                    .collect();
            });
        });
        window.render_frame(cx);

        let root = window.find("history-root").bounds();
        assert_eq!(
            root.size.width,
            px(298.0),
            "history fills the 1536px layer column, not the 260px baseline"
        );
        let row = window.find("history-row-0").bounds();
        assert_eq!(
            row.size.width,
            root.size.width - px(6.0),
            "rows span the panel minus the scrollbar gutter"
        );

        let last = window.find("history-row-39").bounds();
        let _ = window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: root.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(-160.))),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let scrolled = window.find("history-row-39").bounds();
        assert!(
            scrolled.origin.y < last.origin.y,
            "the wheel scrolls a long history list: {last:?} -> {scrolled:?}"
        );
    })
    .expect("test window remains open");
}

/// Jumping across multiple history entries refreshes display and layers once.
#[gpui_kit::test]
fn jump_history_batches_multiple_steps_into_one_refresh(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(128, 128, cx).expect("blank document");
            for _ in 0..5 {
                app.add_empty_layer(cx);
            }
        });
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).layers.len(), 6);

        let before_refreshes = content.read(cx).refresh_after_edits.get();
        let before_composites = content.read(cx).full_composites.get();
        content.update(cx, |app, cx| app.jump_history(0, cx));
        window.render_frame(cx);

        assert_eq!(content.read(cx).state_for_test().read(cx).layers.len(), 1);
        assert_eq!(
            content.read(cx).refresh_after_edits.get() - before_refreshes,
            1,
            "5-step undo jump must trigger a single display refresh"
        );
        assert!(
            content.read(cx).full_composites.get() - before_composites <= 1,
            "5-step undo jump must perform at most one full composite"
        );

        let before_redo = content.read(cx).refresh_after_edits.get();
        content.update(cx, |app, cx| app.jump_history(5, cx));
        window.render_frame(cx);

        assert_eq!(content.read(cx).state_for_test().read(cx).layers.len(), 6);
        assert_eq!(
            content.read(cx).refresh_after_edits.get() - before_redo,
            1,
            "5-step redo jump must trigger a single display refresh"
        );
    })
    .expect("test window remains open");
}
