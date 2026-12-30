use super::canvas_input::{drag_doc, mount_archive_app, set_tool};
use super::*;
use crate::app::selection::{InvertSelectionAction, ToggleSelectionEditModeAction};
use crate::input_policy::CursorPolicy;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;
use photrez_core::document::content::{SelectionShape, SelectionState};
use photrez_core::document::layer_params::TextData;
use photrez_core::protocol::Command;

const FIXTURE_PNG: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/bounded-raster.layer.png"
);

fn active_doc_and_primary_layer(app: &App, cx: &gpui_kit::App) -> (String, String) {
    let doc_id = app
        .active_tab_id_for_test()
        .expect("active document exists");
    let state = app.state_for_test().read(cx);
    let layer_id = state
        .layers
        .iter()
        .find(|row| row.id == state.selected_layer)
        .and_then(|row| row.core_id.clone())
        .expect("selected layer has core id");
    (doc_id, layer_id)
}

fn layer_pixel(app: &App, doc_id: &str, layer_id: &str, x: u32, y: u32) -> [u8; 4] {
    app.sessions
        .get(doc_id)
        .expect("session exists")
        .loaded_document()
        .document
        .get_layer(layer_id)
        .expect("pixel layer exists")
        .pixel_at(x, y)
}

#[gpui_kit::test]
fn inverted_selection_blocks_ctrl_t_phantom_cursors_and_deselects_on_first_escape(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx)
                .expect("100x100 document created");
            app.select_canvas_tool(ToolId::Selection, cx);
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 40.0,
                    height: 40.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("selection set");
            app.invert_selection_action(&InvertSelectionAction, cx);
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            app.toggle_selection_edit_mode_action(&ToggleSelectionEditModeAction, cx);
            assert!(
                !app.selection_edit_mode_for_test(),
                "Ctrl+T must not arm selection edit mode on an inverted selection"
            );
            assert_eq!(
                app.state_for_test().read(cx).active_tool,
                ToolId::Selection,
                "Ctrl+T on an inverted selection stays in Selection tool"
            );
        });

        // Even if selection_edit_mode were forced, hover over a corner must never show resize/rotate.
        let canvas_bounds = content
            .read(cx)
            .canvas_bounds
            .get()
            .expect("canvas bounds painted");
        let camera = content
            .read(cx)
            .effective_camera()
            .expect("effective camera exists");
        let corner_pos = gpui_kit::point(
            canvas_bounds.origin.x + gpui_kit::px(camera.x + 20.0 * camera.zoom),
            canvas_bounds.origin.y + gpui_kit::px(camera.y + 20.0 * camera.zoom),
        );
        content.update(cx, |app, cx| {
            app.selection_edit_mode = true;
            app.hover_pos = Some(corner_pos);
            let policy = app.canvas_cursor_policy(cx);
            assert!(
                !matches!(
                    policy,
                    CursorPolicy::ResizeNs
                        | CursorPolicy::ResizeEw
                        | CursorPolicy::ResizeNesw
                        | CursorPolicy::ResizeNwse
                        | CursorPolicy::Rotate
                ),
                "inverted selection must never report phantom resize/rotate cursor, got {policy:?}"
            );
            app.selection_edit_mode = false;
        });

        content.update(cx, |app, cx| {
            app.toggle_selection_edit_mode_action(&ToggleSelectionEditModeAction, cx);
        });
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).pixel_selection_present(),
            "Escape must deselect an inverted selection on the first press even after Ctrl+T"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn inverted_selection_zoom_fits_canvas_and_paste_uses_origin(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 80, cx)
                .expect("100x80 document created");
            let doc_id = app.active_tab_id_for_test().expect("active doc");
            let small_pixels = [255u8, 0, 0, 255].repeat(40 * 40);
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .add_layer("small", 40, 40, small_pixels)
                .expect("seed small layer");
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .apply_command((
                    Command::AddLayer {
                        id: "small".to_string(),
                        name: "Small".to_string(),
                        width: 40.0,
                        height: 40.0,
                        index: 1,
                        x: Some(0.0),
                        y: Some(0.0),
                        layer_type: Some(photrez_core::document::content::LayerType::Raster),
                        shape_params: None,
                        text_data: None,
                    },
                    None,
                ))
                .expect("add small layer");
            app.project_layers_with_selection(Some("small"), cx);
            app.set_core_selection_for_test(
                SelectionState {
                    x: 10.0,
                    y: 12.0,
                    width: 20.0,
                    height: 20.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("inverted selection set");
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            app.fit_to_screen(cx);
            let full_fit_zoom = app.active_camera().expect("fit camera").zoom;
            app.zoom_to_selection(cx).expect("zoom_to_selection runs");
            let inverted_zoom = app.active_camera().expect("zoomed camera").zoom;
            assert!(
                (inverted_zoom - full_fit_zoom).abs() < 1e-3,
                "zoom_to_selection on inverted selection should fit whole canvas ({full_fit_zoom}), got {inverted_zoom}"
            );

            app.copy_selection(cx).expect("copy inverted selection");
            app.paste_selection(cx).expect("paste inverted selection");
            let doc_id = app.active_tab_id_for_test().expect("active doc");
            let pasted = app
                .sessions
                .get(&doc_id)
                .expect("session")
                .loaded_document()
                .content_snapshot()
                .layers
                .iter()
                .find(|layer| layer.name == "Pasted Layer")
                .cloned()
                .expect("pasted layer exists");
            assert_eq!(
                (pasted.transform.x, pasted.transform.y),
                (0.0, 0.0),
                "pasting while selection is inverted must anchor at (0, 0), not selection hole origin"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_clips_to_rect_ellipse_rotated_inverted_and_outside_stroke_records_no_history(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 12.0);
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("64x64 document");
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [255, 0, 0, 255];
                state.brush.hardness = 1.0;
                state.brush.opacity = 1.0;
                state.brush.flow = 1.0;
                state.brush.smoothing = 0.0;
            });
        });
        window.render_frame(cx);

        let (doc_id, layer_id) = content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 24.0,
                    height: 24.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("rect selection");
            let (doc_id, layer_id) = active_doc_and_primary_layer(app, cx);

            assert!(app.begin_brush(20.0, 32.0, ToolId::Brush, false, cx));
            let mut frame = {
                let loaded = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document();
                let view = loaded.content_snapshot();
                app.gpu_viewport
                    .frame(&view, &loaded.document)
                    .expect("gpu frame")
            };
            app.preview_stroke_on_gpu_frame(&mut frame);
            let preview_grid = &app
                .stroke_preview
                .as_ref()
                .expect("stroke preview grid")
                .grid;
            assert_eq!(
                preview_grid.pixel_at(16, 32),
                [255, 255, 255, 255],
                "GPU live preview must not paint outside rect selection"
            );
            assert_eq!(
                preview_grid.pixel_at(23, 32),
                [255, 0, 0, 255],
                "GPU live preview must paint inside rect selection"
            );

            app.invert_selection_action(&InvertSelectionAction, cx);
            let mut inverted_frame = {
                let loaded = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document();
                let view = loaded.content_snapshot();
                app.gpu_viewport
                    .frame(&view, &loaded.document)
                    .expect("gpu frame after mid-stroke invert")
            };
            app.preview_stroke_on_gpu_frame(&mut inverted_frame);
            let inverted_grid = &app
                .stroke_preview
                .as_ref()
                .expect("rebuilt stroke preview grid")
                .grid;
            assert_eq!(
                inverted_grid.pixel_at(16, 32),
                [255, 0, 0, 255],
                "mid-stroke selection invert must invalidate GPU preview cache and reveal outer dab"
            );
            assert_eq!(
                inverted_grid.pixel_at(23, 32),
                [255, 255, 255, 255],
                "mid-stroke selection invert must invalidate GPU preview cache and mask inner dab"
            );
            app.invert_selection_action(&InvertSelectionAction, cx);
            app.input.cancel();
            app.stroke_preview = None;
            (doc_id, layer_id)
        });
        window.render_frame(cx);

        drag_doc(window, (64, 64), (14.0, 32.0), (32.0, 32.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 14, 32),
                [255, 255, 255, 255],
                "committed brush stroke must leave pixel outside rect selection untouched"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 32, 32),
                [255, 0, 0, 255],
                "committed brush stroke must paint inside rect selection"
            );
        }

        let history_before = content
            .read(cx)
            .active_core_history_version_for_test()
            .expect("version");
        drag_doc(window, (64, 64), (4.0, 4.0), (6.0, 4.0), cx);
        {
            let app = content.read(cx);
            let history_after = app.active_core_history_version_for_test().expect("version");
            assert_eq!(
                history_after, history_before,
                "stroke completely outside selection must not record a ghost history entry"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 4, 4),
                [255, 255, 255, 255],
                "outside pixel stays white"
            );
            assert!(
                app.state_for_test().read(cx).status_error.is_none(),
                "outside no-op stroke must not raise an error toast"
            );
        }

        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 16.0,
                    y: 16.0,
                    width: 32.0,
                    height: 32.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Ellipse),
                    inverted: None,
                },
                cx,
            )
            .expect("ellipse selection");
            app.state_for_test()
                .update(cx, |s, _| s.fg_color = [0, 255, 0, 255]);
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (17.0, 17.0), (32.0, 32.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 17, 17),
                [255, 255, 255, 255],
                "corner outside ellipse selection must remain untouched"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 32, 32),
                [0, 255, 0, 255],
                "center inside ellipse selection must be painted"
            );
        }

        let before_rotated = {
            let app = content.read(cx);
            layer_pixel(app, &doc_id, &layer_id, 21, 21)
        };
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 24.0,
                    height: 24.0,
                    angle: 45.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("rotated selection");
            app.state_for_test()
                .update(cx, |s, _| s.fg_color = [0, 0, 255, 255]);
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (21.0, 21.0), (32.0, 32.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 21, 21),
                before_rotated,
                "corner outside rotated selection must remain untouched"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 32, 32),
                [0, 0, 255, 255],
                "center inside rotated selection must be painted"
            );
        }

        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 24.0,
                    height: 24.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("inverted selection");
            app.state_for_test()
                .update(cx, |s, _| s.fg_color = [255, 255, 0, 255]);
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (10.0, 32.0), (32.0, 32.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 32, 32),
                [0, 0, 255, 255],
                "hole inside inverted selection must remain untouched"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, &layer_id, 10, 32),
                [255, 255, 0, 255],
                "area outside inverted selection hole must be painted"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eraser_respects_normal_and_inverted_selections(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("64x64 document");
            let doc_id = app.active_tab_id_for_test().expect("active doc");
            let red = [255u8, 0, 0, 255].repeat(64 * 64);
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .add_layer("paint", 64, 64, red)
                .expect("seed raster layer");
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .apply_command((
                    Command::AddLayer {
                        id: "paint".to_string(),
                        name: "Paint".to_string(),
                        width: 64.0,
                        height: 64.0,
                        index: 1,
                        x: Some(0.0),
                        y: Some(0.0),
                        layer_type: Some(photrez_core::document::content::LayerType::Raster),
                        shape_params: None,
                        text_data: None,
                    },
                    None,
                ))
                .expect("add paint layer");
            app.project_layers_with_selection(Some("paint"), cx);
            app.state_for_test().update(cx, |state, _| {
                state.eraser.hardness = 1.0;
                state.eraser.opacity = 1.0;
                state.eraser.flow = 1.0;
                state.eraser.smoothing = 0.0;
            });
        });
        set_tool(&content, cx, ToolId::Eraser, 12.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.eraser.size = 12.0;
                state.eraser.hardness = 1.0;
                state.eraser.opacity = 1.0;
                state.eraser.flow = 1.0;
                state.eraser.smoothing = 0.0;
            });
        });
        window.render_frame(cx);

        let doc_id = content.update(cx, |app, cx| {
            let doc_id = app.active_tab_id_for_test().expect("active doc");
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 24.0,
                    height: 24.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("normal selection");
            doc_id
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (10.0, 32.0), (32.0, 32.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, "paint", 10, 32)[3],
                255,
                "eraser must not erase outside normal selection"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, "paint", 32, 32)[3],
                0,
                "eraser must erase inside normal selection"
            );
        }

        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 20.0,
                    y: 20.0,
                    width: 24.0,
                    height: 24.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("inverted selection");
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (10.0, 24.0), (32.0, 24.0), cx);
        {
            let app = content.read(cx);
            assert_eq!(
                layer_pixel(app, &doc_id, "paint", 10, 24)[3],
                0,
                "eraser must erase outside inverted selection hole"
            );
            assert_eq!(
                layer_pixel(app, &doc_id, "paint", 32, 24)[3],
                255,
                "eraser must preserve pixels inside inverted selection hole"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn num_field_commits_to_previous_document_on_tab_switch(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (doc_a, doc_b) = content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("doc A");
            let doc_a = app.active_tab_id_for_test().expect("doc A id");
            app.add_empty_layer(cx);
            app.create_document(100, 100, cx).expect("doc B");
            let doc_b = app.active_tab_id_for_test().expect("doc B id");
            app.add_empty_layer(cx);
            app.activate_document(&doc_a, cx).expect("switch back to A");
            (doc_a, doc_b)
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            app.begin_num_field("num-x", 0.0, window, cx);
        });
        window.render_frame(cx);
        window.press("4", cx);
        window.press("2", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.activate_document(&doc_b, cx).expect("switch to doc B");
        });
        window.render_frame(cx);

        content.update(cx, |app, _cx| {
            let layer_a_x = app
                .sessions
                .get(&doc_a)
                .expect("session A")
                .loaded_document()
                .content_snapshot()
                .layers[0]
                .transform
                .x;
            let layer_b_x = app
                .sessions
                .get(&doc_b)
                .expect("session B")
                .loaded_document()
                .content_snapshot()
                .layers[0]
                .transform
                .x;
            assert_eq!(
                layer_a_x, 42.0,
                "active numeric field must commit to Document A before switching tabs"
            );
            assert_eq!(
                layer_b_x, 0.0,
                "Document B must not be mutated by Document A's pending numeric field"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn layers_footer_delete_unifies_with_can_delete_selected_layers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with_background(),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (rows, _) = super::canvas_input::layer_rows(&content, cx);
        let bottom = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("bottom"))
            .expect("background row")
            .id;
        let top = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("top"))
            .expect("top row")
            .id;
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = bottom;
                state.selected_layers = vec![bottom, top];
            });
            cx.notify();
        });
        window.render_frame(cx);

        window.click("layer-action-4", cx);
        window.render_frame(cx);
        assert_eq!(
            super::layers_panel::layers_len(&content, cx),
            1,
            "footer Delete must delete non-Background sibling when Background is primary in a multi-selection"
        );
    })
    .expect("test window remains open");

    let directory2 = TestDirectory::new();
    let (window2, content2, _source2) = mount_archive_app(
        cx,
        &directory2,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window2.into(), |_, window, cx| {
        window.render_frame(cx);
        let (rows, _) = super::canvas_input::layer_rows(&content2, cx);
        let all_ids: Vec<u64> = rows.iter().map(|row| row.id).collect();
        content2.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = all_ids[0];
                state.selected_layers = all_ids.clone();
            });
            cx.notify();
        });
        window.render_frame(cx);

        window.click("layer-action-4", cx);
        window.render_frame(cx);
        let state = content2.read(cx).state_for_test().read(cx);
        assert_eq!(state.layers.len(), 2, "all-layers selection cannot delete");
        assert!(
            state.toasts.is_empty(),
            "disabled footer Delete must stay inert without firing a refusal toast"
        );
        assert!(
            state.status_error.is_none(),
            "disabled footer Delete must stay inert without setting status_error"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn double_click_hidden_text_layer_does_not_open_text_editor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let text_id = content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("document");
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            let text_id = "hidden-text-layer".to_string();
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .apply_command((
                    Command::AddLayer {
                        id: text_id.clone(),
                        name: "Hidden Text".to_string(),
                        width: 60.0,
                        height: 24.0,
                        index: 1,
                        x: Some(10.0),
                        y: Some(10.0),
                        layer_type: Some(photrez_core::document::content::LayerType::Text),
                        shape_params: None,
                        text_data: Some(TextData::default()),
                    },
                    None,
                ))
                .expect("add text layer");
            app.project_layers_with_selection(Some(&text_id), cx);
            app.toggle_layer_visibility(text_id.clone(), cx);
            text_id
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            assert!(
                app.text_layer_for_edit(&text_id).is_none(),
                "hidden text layer must not be eligible for text_layer_for_edit"
            );
            app.open_layer_row_double_click(text_id.clone(), window, cx);
            assert!(
                app.state_for_test().read(cx).text_edit.is_none(),
                "double-clicking a hidden text layer must not open the text editor"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn mixed_ptz_and_image_drop_inserts_above_active_layer_of_target_doc(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let project = directory.path().join("dropped.ptz");
    std::fs::write(&project, super::commands::multi_layer_archive_with(false))
        .expect("dropped project written");
    let image = directory.path().join("dropped.png");
    std::fs::copy(FIXTURE_PNG, &image).expect("dropped image copied");

    cx.update_window(window.into(), |_, window, cx| {
        let target_doc = content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("target doc");
            let doc_id = app.active_tab_id_for_test().expect("target doc id");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            // Select the bottom Background layer (index 0) so insert-above-active must land at index 1.
            let rows = app.state_for_test().read(cx).layers.clone();
            let bottom_row_id = rows.last().expect("bottom row").id;
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = bottom_row_id;
                state.selected_layers = vec![bottom_row_id];
            });
            let file_io = app.file_io.clone().expect("file boundary");
            file_io.approve_path(&project).expect("approve project");
            file_io.approve_path(&image).expect("approve image");
            doc_id
        });
        window.render_frame(cx);

        let position = window.find("canvas-hitbox").bounds().center();
        content.update(cx, |app, cx| {
            app.stage_dropped_paths(vec![project.clone(), image.clone()], position);
            app.submit_dropped_paths(cx);
        });
        window.render_frame(cx);

        let layers = content
            .read(cx)
            .sessions
            .get(&target_doc)
            .expect("target session")
            .loaded_document()
            .content_snapshot()
            .layers
            .iter()
            .map(|layer| layer.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(layers.len(), 4, "image was added to target doc");
        assert_eq!(
            layers[2], "dropped.png",
            "dropped image must insert directly above the target document's active bottom layer, got {layers:?}"
        );
        assert_eq!(layers[3], "Background");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn closing_document_prunes_paint_as_is_adjustments(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (doc_a, doc_b) = content.update(cx, |app, cx| {
            app.create_document(32, 32, cx).expect("doc A");
            let doc_a = app.active_tab_id_for_test().expect("doc A id");
            app.create_document(32, 32, cx).expect("doc B");
            let doc_b = app.active_tab_id_for_test().expect("doc B id");
            app.paint_as_is_adjustments
                .insert((doc_a.clone(), "bg".to_string(), 10, 0, 0));
            app.paint_as_is_adjustments
                .insert((doc_b.clone(), "bg".to_string(), 20, 0, 0));
            (doc_a, doc_b)
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            assert!(app.close_document_tab_unchecked(&doc_a, cx));
            assert!(
                !app.paint_as_is_adjustments
                    .iter()
                    .any(|(id, ..)| id == &doc_a),
                "closing doc A must prune its paint_as_is_adjustments entries"
            );
            assert!(
                app.paint_as_is_adjustments
                    .iter()
                    .any(|(id, ..)| id == &doc_b),
                "other documents' paint_as_is_adjustments entries must remain"
            );
        });
    })
    .expect("test window remains open");
}

#[test]
fn empty_inverted_selection_suppresses_ants_and_outer_ring_insets_half_pixel() {
    use crate::display::canvas_bridge::{
        SelectionOverlay, inverted_outer_ants_ring, selection_is_empty_inverted,
    };
    let full_inverted = SelectionOverlay {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 80.0,
        ellipse: false,
        angle: 0.0,
        inverted: true,
        edit_mode: false,
    };
    assert!(
        selection_is_empty_inverted(full_inverted, 100, 80),
        "Ctrl+A then Invert covers 0 pixels and must suppress marching ants"
    );

    let partial_inverted = SelectionOverlay {
        x: 10.0,
        y: 10.0,
        w: 40.0,
        h: 40.0,
        ..full_inverted
    };
    assert!(
        !selection_is_empty_inverted(partial_inverted, 100, 80),
        "partial inverted rect still has selected pixels"
    );

    let ellipse_inverted = SelectionOverlay {
        ellipse: true,
        ..full_inverted
    };
    assert!(
        !selection_is_empty_inverted(ellipse_inverted, 100, 80),
        "inverted full-bounds ellipse still selects the four corners"
    );

    let rotated_inverted = SelectionOverlay {
        angle: 15.0,
        ..full_inverted
    };
    assert!(
        !selection_is_empty_inverted(rotated_inverted, 100, 80),
        "rotated inverted rect is not an axis-aligned full-canvas empty selection"
    );

    let non_inverted = SelectionOverlay {
        inverted: false,
        ..full_inverted
    };
    assert!(
        !selection_is_empty_inverted(non_inverted, 100, 80),
        "Select All without Invert must still paint marching ants"
    );

    let page = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(100.0), gpui_kit::px(50.0)),
        size: gpui_kit::size(gpui_kit::px(200.0), gpui_kit::px(120.0)),
    };
    let ring = inverted_outer_ants_ring(page).expect("outer ring exists");
    assert_eq!(
        ring,
        [
            (100.5, 50.5),
            (299.5, 50.5),
            (299.5, 169.5),
            (100.5, 169.5),
            (100.5, 50.5),
        ],
        "outer marching ants ring must inset 0.5px inside page_bounds"
    );
}

#[gpui_kit::test]
fn inverted_selection_propagates_to_overlay_and_option_bar_wide_and_narrow(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let wide_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("file boundary");
    let (window, content) = open_test_window(cx, 1536.0, move |window, cx| {
        App::new_with_file_io(window, None, None, std::sync::Arc::new(wide_io), cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("doc");
            app.select_canvas_tool(ToolId::Selection, cx);
            app.set_core_selection_for_test(
                SelectionState {
                    x: 10.0,
                    y: 10.0,
                    width: 30.0,
                    height: 30.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("selection");
        });
        window.render_frame(cx);
        let initial_inverted = content.update(cx, |app, cx| {
            app.canvas_overlay(cx)
                .selection
                .expect("selection overlay")
                .inverted
        });
        assert!(
            !initial_inverted,
            "non-inverted selection sets SelectionOverlay.inverted = false"
        );
        assert_eq!(
            window.find("opt-sel-invert").selected(),
            Some(false),
            "inline opt-sel-invert is inactive before invert"
        );

        window.click("opt-sel-invert", cx);
        window.render_frame(cx);
        let after_inverted = content.update(cx, |app, cx| {
            app.canvas_overlay(cx)
                .selection
                .expect("selection overlay")
                .inverted
        });
        assert!(
            after_inverted,
            "inverted selection sets SelectionOverlay.inverted = true"
        );
        assert_eq!(
            window.find("opt-sel-invert").selected(),
            Some(true),
            "inline opt-sel-invert renders active state when inverted"
        );
    })
    .expect("wide test window remains open");

    let directory_narrow = TestDirectory::new();
    let file_io = LocalFileIo::new(
        directory_narrow.path(),
        directory_narrow.path().join("approvals.json"),
    )
    .expect("file boundary");
    let (narrow_window, narrow_content) = open_test_window(cx, 800.0, move |window, cx| {
        App::new_with_file_io(window, None, None, std::sync::Arc::new(file_io), cx)
    });
    cx.update_window(narrow_window.into(), |_, window, cx| {
        narrow_content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("doc");
            app.select_canvas_tool(ToolId::Selection, cx);
            app.set_core_selection_for_test(
                SelectionState {
                    x: 10.0,
                    y: 10.0,
                    width: 30.0,
                    height: 30.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("inverted selection");
        });
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("opt-sel-invert").selected(),
            Some(true),
            "More overflow opt-sel-invert renders active state when inverted"
        );
    })
    .expect("narrow test window remains open");
}
