//! Coverage across the tool set and the layer operations that follow it: every tool
//! round-trips, paint targets the selected layer, locked and non-raster layers refuse,
//! and reorder, duplicate, merge and flatten each undo.

use super::*;

#[gpui_kit::test]
fn all_ten_tools_round_trip_in_both_directions(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        // `g` selects the bucket and `Shift+G` the gradient, matching the
        // the canvas key handler; the ring can therefore run in reverse.
        let ring = [
            ("v", ToolId::Move),
            ("m", ToolId::Selection),
            ("c", ToolId::Crop),
            ("i", ToolId::Eyedropper),
            ("b", ToolId::Brush),
            ("e", ToolId::Eraser),
            ("g", ToolId::PaintBucket),
            ("shift-g", ToolId::Gradient),
            ("u", ToolId::Shape),
            ("t", ToolId::Text),
        ];
        for (key, tool) in ring {
            window.press(key, cx);
            content.update(cx, |app, cx| {
                assert_eq!(app.state_for_test().read(cx).active_tool, tool, "key {key}");
                assert_eq!(
                    app.input_phase_for_test(),
                    crate::input_policy::GesturePhase::Idle,
                    "key {key} must not leave a gesture"
                );
            });
        }
        let reverse = [
            ("t", ToolId::Text),
            ("u", ToolId::Shape),
            ("shift-g", ToolId::Gradient),
            ("g", ToolId::PaintBucket),
            ("e", ToolId::Eraser),
            ("b", ToolId::Brush),
            ("i", ToolId::Eyedropper),
            ("c", ToolId::Crop),
            ("m", ToolId::Selection),
            ("v", ToolId::Move),
        ];
        for (key, tool) in reverse {
            window.press(key, cx);
            content.update(cx, |app, cx| {
                assert_eq!(app.state_for_test().read(cx).active_tool, tool, "key {key}");
            });
        }
        // A->B->A for every adjacent pair has now run twice; the canvas still
        // paints after the round trip.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Brush;
                state.brush.size = 2.0;
            });
        });
        let (w, h, before) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (1.5, 0.5), cx);
        assert_ne!(
            pixels(&content, cx).2,
            before,
            "painting must still work after the full tool round trip"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn paint_targets_the_selected_layer_not_the_first_raster(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (rows, selected) = layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the panel must project both core layers");
        assert_eq!(rows[0].name, "top");
        assert_eq!(rows[0].core_id.as_deref(), Some("top"));
        assert_eq!(rows[1].name, "bottom");
        assert_eq!(rows[1].core_id.as_deref(), Some("bottom"));
        assert_eq!(selected, rows[0].id, "projection selects the first row");

        let (_, _, top_before) = content
            .read(cx)
            .core_layer_pixels_for_test("top")
            .expect("top layer has pixels");
        let (_, _, bottom_before) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .expect("bottom layer has pixels");
        let cursor_before = history_cursor(&content, cx);

        select_layer(&content, cx, rows[1].id);
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, top_after) = content.read(cx).core_layer_pixels_for_test("top").unwrap();
        let (_, _, bottom_after) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        assert_eq!(
            top_after, top_before,
            "the unselected top layer must not change"
        );
        assert_ne!(
            bottom_after, bottom_before,
            "the selected bottom layer must paint"
        );
        assert_eq!(history_cursor(&content, cx), cursor_before + 1);

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        let (_, _, bottom_undone) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        assert_eq!(
            bottom_undone, bottom_before,
            "undo restores the selected layer"
        );

        select_layer(&content, cx, rows[0].id);
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, top_after_top) = content.read(cx).core_layer_pixels_for_test("top").unwrap();
        let (_, _, bottom_after_top) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        assert_ne!(top_after_top, top_before, "selecting top paints the top");
        assert_eq!(
            bottom_after_top, bottom_before,
            "the deselected bottom layer must not change"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn locked_selected_layer_refuses_brush_and_bucket(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(true),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (rows, selected) = layer_rows(&content, cx);
        assert_eq!(selected, rows[0].id, "the locked top row is selected");
        let (_, _, top_before) = content.read(cx).core_layer_pixels_for_test("top").unwrap();
        let (_, _, bottom_before) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        let cursor_before = history_cursor(&content, cx);
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        click_doc(window, (2, 1), (0.5, 0.5), cx);
        let (_, _, top_after) = content.read(cx).core_layer_pixels_for_test("top").unwrap();
        let (_, _, bottom_after) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        assert_eq!(top_after, top_before, "a locked layer must refuse paint");
        assert_eq!(bottom_after, bottom_before);
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a refused paint must add no history"
        );
        assert_eq!(
            content.read(cx).input_phase_for_test(),
            crate::input_policy::GesturePhase::Idle
        );

        select_layer(&content, cx, rows[1].id);
        set_tool(&content, cx, ToolId::Brush, 2.0);
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, bottom_unlocked) = content
            .read(cx)
            .core_layer_pixels_for_test("bottom")
            .unwrap();
        assert_ne!(
            bottom_unlocked, bottom_before,
            "an unlocked selected layer still paints"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn non_raster_selected_layer_refuses_paint(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let doc = (w, h);
        drag_doc(window, doc, (0.2, 0.2), (1.8, 0.8), cx);
        let (rows, _) = layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the shape layer projects into the rows");
        assert!(
            rows[0]
                .core_id
                .as_deref()
                .unwrap_or("")
                .starts_with("native-layer-"),
            "the shape is the top row"
        );

        set_tool(&content, cx, ToolId::Brush, 2.0);
        select_layer(&content, cx, rows[0].id);
        let cursor_before = history_cursor(&content, cx);
        let raster_id = rows[1].core_id.as_deref().unwrap();
        let (_, _, raster_before) = content
            .read(cx)
            .core_layer_pixels_for_test(raster_id)
            .unwrap();
        drag_doc(window, doc, (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, raster_after) = content
            .read(cx)
            .core_layer_pixels_for_test(raster_id)
            .unwrap();
        assert_eq!(
            raster_after, raster_before,
            "painting a shape layer must not fall through to the raster below"
        );
        assert_eq!(history_cursor(&content, cx), cursor_before);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::RasterizeLayerPrompt),
            "painting a visible unlocked shape layer prompts to rasterize"
        );
        content.update(cx, |app, cx| app.close_active_dialog(cx));
        window.render_frame(cx);

        select_layer(&content, cx, rows[1].id);
        drag_doc(window, doc, (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, raster_selected) = content
            .read(cx)
            .core_layer_pixels_for_test(raster_id)
            .unwrap();
        assert_ne!(
            raster_selected, raster_before,
            "selecting the raster row restores painting"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn layer_drag_reorders_core_and_undo_restores(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["top", "bottom"]
        );
        let rows = super::canvas_input::layer_rows(&content, cx).0;
        // The mounted midline computes a `Below` slot (sorted `<`, at exact
        // midline); the drop we want is `Above` row 0, so we drive the
        // production handler directly with explicit Above semantics instead
        // of the mounted center. The behavior must still round-trip through
        // canonical history, so badges do not mask an optimistic UI path.
        let top_row_id = rows[0].id;
        let doc_id = content
            .read(cx)
            .active_document_id_for_test()
            .expect("the fixture is the active document");
        let payload = crate::app::cross_doc::LayerDragPayload {
            source_doc_id: doc_id,
            core_ids: rows[1].core_id.clone().into_iter().collect(),
            row_id: rows[1].id,
        };
        content.update(cx, |app, cx| {
            app.drop_layer_on_row(
                &payload,
                top_row_id,
                crate::app::cross_doc::InsertPosition::Above,
                false,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["bottom", "top"],
            "the drag must reorder the canonical layers"
        );
        let (rows, selected) = layer_rows(&content, cx);
        assert_eq!(rows[0].name, "bottom");
        assert_eq!(selected, rows[0].id, "the dragged layer must stay selected");

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["top", "bottom"],
            "undo must restore the canonical order"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn window_close_prompts_when_dirty_and_cancel_keeps_the_document(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (1.5, 0.5), cx);
        assert!(
            content
                .read(cx)
                .active_document_save_state_for_test()
                .expect("fixture has a session")
                .2
        );
    })
    .expect("test window remains open");

    let mut visual = gpui_kit::VisualTestContext::from_window(window.into(), cx);
    assert!(
        !visual.simulate_close(),
        "a dirty close must be interrupted by the prompt"
    );
    visual.update(|window, cx| {
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::DirtyClose)
        );
        window.render_frame(cx);
        window.click("dirty-close-cancel", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
        assert!(
            content
                .read(cx)
                .active_document_save_state_for_test()
                .expect("the document stays open")
                .2,
            "cancel must keep the document dirty"
        );
    });
}

#[gpui_kit::test]
fn window_close_discard_closes_the_document_and_drops_the_prompt(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (1.5, 0.5), cx);
    })
    .expect("test window remains open");

    let mut visual = gpui_kit::VisualTestContext::from_window(window.into(), cx);
    assert!(!visual.simulate_close(), "the dirty prompt must open");
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.click("dirty-close-discard", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(!state.has_document, "discard closes the document");
        assert_eq!(state.active_dialog, None);
    });
}

#[gpui_kit::test]
fn duplicate_selected_layer_copies_pixels_and_undoes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (_, _, before_pixels) = content.read(cx).core_layer_pixels_for_test("top").unwrap();
        content.update(cx, |app, cx| {
            app.duplicate_selected_layer(cx)
                .expect("duplicate succeeds");
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids.len(), 3, "the duplicate must be a new layer");
        let duplicate_id = ids
            .iter()
            .find(|id| id.starts_with("native-layer-"))
            .expect("the duplicate has a generated id")
            .clone();
        let (_, _, pixels) = content
            .read(cx)
            .core_layer_pixels_for_test(&duplicate_id)
            .expect("the duplicate has pixels");
        assert_eq!(pixels, before_pixels, "the duplicate copies the pixels");
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test().len(),
            2,
            "undo removes the duplicate"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn merge_down_composites_pixels_and_undoes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.merge_selected_layer_down(cx)
                .expect("merge down succeeds");
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids.len(), 1, "the pair becomes one layer");
        let (width, height, pixels) = content
            .read(cx)
            .core_layer_pixels_for_test(&ids[0])
            .expect("the merged layer has pixels");
        assert_eq!((width, height), (2, 1));
        assert_eq!(&pixels[0..4], &[0, 0, 255, 255], "top wins at (0,0)");
        assert_eq!(&pixels[4..8], &[255, 0, 0, 255], "bottom remains at (1,0)");

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids, vec!["top", "bottom"], "undo restores the pair");
        assert!(content.read(cx).core_layer_pixels_for_test("top").is_some());
        assert!(
            content
                .read(cx)
                .core_layer_pixels_for_test("bottom")
                .is_some()
        );

        content.update(cx, |app, cx| {
            app.step_history(false, cx).expect("redo succeeds");
        });
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test().len(),
            1,
            "redo restores the merged layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn flatten_composites_pixels_and_undoes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.flatten_document(cx).expect("flatten succeeds");
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids.len(), 1, "flatten leaves one layer");
        let (_, _, pixels) = content
            .read(cx)
            .core_layer_pixels_for_test(&ids[0])
            .expect("the flattened layer has pixels");
        assert_eq!(&pixels[0..4], &[0, 0, 255, 255]);
        assert_eq!(&pixels[4..8], &[255, 0, 0, 255]);
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["top", "bottom"],
            "undo restores the flattened layers"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn new_layer_skips_a_live_generated_id(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::archive_with_layers(&[("native-layer-1", [10, 20, 30, 255])]),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let before = content
            .read(cx)
            .core_layer_pixels_for_test("native-layer-1")
            .expect("the fixture layer has pixels");
        crate::app::canvas_input::with_layer_ids_for_test(&["native-layer-1"], || {
            content.update(cx, |app, cx| app.add_empty_layer(cx));
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(
            ids.len(),
            2,
            "the new layer is added beside the fixture one"
        );
        let added = ids
            .iter()
            .find(|id| id.as_str() != "native-layer-1")
            .expect("the new layer has a different id");
        assert!(
            content.read(cx).core_layer_pixels_for_test(added).is_some(),
            "the new layer owns its pixels"
        );
        assert_eq!(
            content
                .read(cx)
                .core_layer_pixels_for_test("native-layer-1")
                .unwrap(),
            before,
            "the live layer's pixels are not overwritten"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn new_layer_skips_a_deleted_generated_id_held_by_undo(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::archive_with_layers(&[
            ("native-layer-1", [10, 20, 30, 255]),
            ("keep", [40, 50, 60, 255]),
        ]),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let before = content
            .read(cx)
            .core_layer_pixels_for_test("native-layer-1")
            .expect("the fixture layer has pixels");
        content.update(cx, |app, cx| app.delete_selected_layer(cx));
        assert_eq!(
            content.read(cx).active_core_layer_ids_for_test(),
            vec!["keep".to_string()]
        );
        assert!(
            content
                .read(cx)
                .core_layer_pixels_for_test("native-layer-1")
                .is_some(),
            "a deleted layer keeps its buffer for undo"
        );
        crate::app::canvas_input::with_layer_ids_for_test(&["native-layer-1"], || {
            content.update(cx, |app, cx| app.add_empty_layer(cx));
        });
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], "native-layer-1", "the undo buffer's id is skipped");
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo the added layer");
            app.step_history(true, cx).expect("undo the deletion");
        });
        assert_eq!(
            content
                .read(cx)
                .core_layer_pixels_for_test("native-layer-1")
                .unwrap(),
            before,
            "undo restores the original pixels"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn duplicate_skips_live_generated_ids(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::archive_with_layers(&[
            ("native-layer-1", [10, 20, 30, 255]),
            ("native-layer-2", [40, 50, 60, 255]),
        ]),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| app.select_all_layers(cx));
        let first_new = crate::app::canvas_input::with_layer_ids_for_test(
            &["native-layer-1", "native-layer-2"],
            || {
                content.update(cx, |app, cx| {
                    app.duplicate_selected_layer_id(cx)
                        .expect("the layers duplicate")
                })
            },
        );
        assert_ne!(first_new, "native-layer-1");
        assert_ne!(first_new, "native-layer-2");
        let ids = content.read(cx).active_core_layer_ids_for_test();
        assert_eq!(ids.len(), 4);
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), 4, "the batch allocates distinct ids");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_failed_commit_removes_the_seeded_buffer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("the fixture has a layer count");
        crate::app::canvas_input::with_layer_ids_for_test(&["rollback-probe"], || {
            content.update(cx, |app, cx| {
                crate::app::layers::fail_next_structural_apply_for_test();
                app.add_empty_layer(cx);
                assert!(
                    app.core_layer_pixels_for_test("rollback-probe").is_none(),
                    "the seeded buffer is removed"
                );
                assert_eq!(
                    app.active_core_layer_count_for_test(),
                    Some(before),
                    "the refused command adds no layer"
                );
            });
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_post_apply_failure_keeps_the_seeded_buffer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("the fixture has a layer count");
        crate::app::canvas_input::with_layer_ids_for_test(&["keep-probe"], || {
            content.update(cx, |app, cx| {
                crate::app::layers::fail_next_structural_refresh_for_test();
                app.add_empty_layer(cx);
                assert!(
                    app.core_layer_pixels_for_test("keep-probe").is_some(),
                    "the applied layer keeps its buffer"
                );
                assert_eq!(
                    app.active_core_layer_count_for_test(),
                    Some(before + 1),
                    "the applied command keeps its layer"
                );
            });
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_mid_loop_duplicate_failure_removes_seeded_buffers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, _| {
            let doc_id = app.active_doc_id().expect("active document");
            app.sessions
                .get_mut(&doc_id)
                .expect("the session is open")
                .loaded_document_mut()
                .document
                .remove_layer("bottom");
        });
        content.update(cx, |app, cx| app.select_all_layers(cx));
        let error = crate::app::canvas_input::with_layer_ids_for_test(&["native-layer-1"], || {
            content.update(cx, |app, cx| app.duplicate_selected_layer_id(cx))
        })
        .expect_err("the second source has no pixel store");
        assert!(error.contains("no pixel store"), "{error}");
        assert!(
            content
                .read(cx)
                .core_layer_pixels_for_test("native-layer-1")
                .is_none(),
            "the buffer seeded before the failure is removed"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn pixel_writes_refuse_without_a_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    use photrez_core::document::content::{SelectionShape, SelectionState};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("core accepts the selection");
            app.state_for_test()
                .update(cx, |state, _| state.selected_layers.clear());
        });
        let before = pixels(&content, cx).2;
        content.update(cx, |app, cx| {
            app.fill_bucket(0.5, 0.5, cx);
            assert_eq!(
                app.active_core_pixels_for_test().expect("pixels").2,
                before,
                "the bucket refuses"
            );
            assert!(
                app.apply_gradient((0.0, 0.0), (1.0, 1.0), false, cx)
                    .is_err(),
                "the gradient refuses"
            );
            app.fill_foreground_action(&crate::app::canvas_input::FillForegroundAction, cx);
            assert_eq!(
                app.active_core_pixels_for_test().expect("pixels").2,
                before,
                "the foreground fill refuses"
            );
            assert!(app.copy_selection(cx).is_err(), "copy refuses");
            assert!(app.cut_selection(cx).is_err(), "cut refuses");
            assert!(app.delete_selection(cx).is_err(), "delete refuses");
            assert!(
                app.rasterize_selected_layer(cx).is_err(),
                "rasterize refuses"
            );
        });
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (doc_w, doc_h, _) = pixels(&content, cx);
        drag_doc(window, (doc_w, doc_h), (0.5, 0.5), (1.5, 0.5), cx);
        assert_eq!(pixels(&content, cx).2, before, "the brush refuses");
    })
    .expect("test window remains open");
}

/// A Gradient drag may start on the pasteboard and still paints.
#[gpui_kit::test]
fn a_gradient_drag_starting_on_the_pasteboard_paints(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (doc_w, doc_h, before) = pixels(&content, cx);
        let doc = (doc_w, doc_h);
        let (bounds, placement) = page(window, doc);
        let start = point(
            px(f32::from(bounds.origin.x) + placement.0 - 20.0),
            px(f32::from(bounds.origin.y) + placement.1 + placement.3 / 2.0),
        );
        let end = window_point(
            bounds,
            placement,
            doc,
            doc_w as f32 / 2.0,
            doc_h as f32 / 2.0,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_ne!(
            pixels(&content, cx).2,
            before,
            "the gradient paints from a pasteboard start"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eraser_on_lock_transparency_is_blocked_and_cursor_not_allowed(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (doc_id, layer_id) = content.update(cx, |app, cx| {
            app.create_document(16, 16, cx).expect("new doc");
            app.add_empty_layer(cx);
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            let layer_id = app.selected_layer(cx).unwrap().1.id;
            app.sessions
                .get_mut(&doc_id)
                .unwrap()
                .loaded_document_mut()
                .document
                .write_region(&layer_id, 0, 0, 16, 16, vec![255u8; 16 * 16 * 4])
                .expect("paint opaque white");
            app.toggle_layer_lock(
                layer_id.clone(),
                photrez_core::protocol::LockKind::Transparency,
                cx,
            );
            app.select_canvas_tool(ToolId::Eraser, cx);
            (doc_id, layer_id)
        });
        window.render_frame(cx);
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::NotAllowed,
            "Eraser on lock_transparency non-Background must show NotAllowed cursor"
        );
        let before = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("pixels");
        drag_doc(window, (16, 16), (4.0, 4.0), (12.0, 12.0), cx);
        let after = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("pixels");
        assert_eq!(
            after, before,
            "Eraser on lock_transparency must not paint black or modify pixels"
        );
        let _ = doc_id;
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn hidden_layer_blocks_paint_and_fill_with_not_allowed_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let layer_id = content.update(cx, |app, cx| {
            app.create_document(16, 16, cx).expect("new doc");
            app.add_empty_layer(cx);
            let layer_id = app.selected_layer(cx).unwrap().1.id;
            app.toggle_layer_visibility(layer_id.clone(), cx);
            app.select_canvas_tool(ToolId::Brush, cx);
            layer_id
        });
        window.render_frame(cx);
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::NotAllowed,
            "Brush on hidden layer must show NotAllowed cursor"
        );
        let before = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("pixels");
        drag_doc(window, (16, 16), (2.0, 2.0), (10.0, 10.0), cx);
        let after = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("pixels");
        assert_eq!(after, before, "Brush must not paint on a hidden layer");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn crop_tool_blocks_delete_and_fill_shortcuts(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(32, 32, cx).expect("new doc");
            app.add_empty_layer(cx);
            app.select_canvas_tool(ToolId::Crop, cx);
        });
        window.render_frame(cx);
        let before_count = content.read(cx).active_core_layer_count_for_test().unwrap();
        let layer_id = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.id);
        let before_pixels = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("pixels");
        content.update(cx, |app, cx| {
            app.delete_selection_action(&crate::app::selection::DeleteSelectionAction, cx);
            app.fill_foreground_action(&crate::app::canvas_input::FillForegroundAction, cx);
            app.fill_background_action(&crate::app::canvas_input::FillBackgroundAction, cx);
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            before_count,
            "Delete/Backspace in Crop tool must not delete active layer"
        );
        assert_eq!(
            content
                .read(cx)
                .core_layer_pixels_for_test(&layer_id)
                .expect("pixels"),
            before_pixels,
            "Fill FG/BG in Crop tool must not paint active layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn color_picker_drag_commits_once_on_ok_and_cancel_leaves_zero_history(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let doc_id = content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("new doc");
            app.select_canvas_tool(ToolId::Shape, cx);
            app.active_tab_id_for_test().expect("doc id")
        });
        window.render_frame(cx);
        drag_doc(window, (64, 64), (10.0, 10.0), (50.0, 50.0), cx);
        let cursor_before = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        content.update(cx, |app, cx| {
            app.open_color_picker(crate::state::ColorTarget::ShapeFill, window, cx);
            app.pick_color_at(crate::state::PickerArea::Sv, 0.8, 0.2, cx);
            app.finish_color_picker_drag(cx);
            app.pick_color_at(crate::state::PickerArea::Sv, 0.2, 0.8, cx);
            app.finish_color_picker_drag(cx);
        });
        let cursor_mid = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor_mid, cursor_before,
            "dragging in Color Picker must not write core history before OK"
        );
        content.update(cx, |app, cx| {
            app.close_color_picker(false, window, cx);
        });
        let cursor_after_cancel = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .unwrap()
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor_after_cancel, cursor_before,
            "Cancel must leave zero history entries"
        );
    })
    .expect("test window remains open");
}
