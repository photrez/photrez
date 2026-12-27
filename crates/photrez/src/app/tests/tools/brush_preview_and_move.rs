//! Brush presets and preview patches, and the Move bar's toggles, snap state and
//! auto-select.

use super::*;

#[gpui_kit::test]
fn brush_preset_button_cycles_the_pinned_presets(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("opt-brush-preset", cx);
        window.render_frame(cx);
        window.click("opt-brush-preset-option-1", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.brush.size, 40.0);
            assert!((state.brush.hardness - 0.15).abs() < 1e-6);
        }
        window.click("opt-brush-preset", cx);
        window.render_frame(cx);
        window.click("opt-brush-preset-option-2", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).brush.size, 5.0);

        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        window.click("opt-brush-preset", cx);
        window.render_frame(cx);
        window.click("opt-brush-preset-option-4", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).eraser.size, 30.0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_pointer_moves_push_preview_patches_without_recompositing(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let before = content.read(cx).full_composites_for_test();
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.2, 0.5), (0.8, 0.5), cx);
        let after = content.read(cx).full_composites_for_test();
        assert_eq!(
            after, before,
            "a brush gesture never recomposites the document; moves and commit both patch"
        );
        content.update(cx, |app, cx| {
            app.refresh_active_canvas(cx).expect("composite runs");
        });
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            after + 1,
            "the counter observes a real full composite"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_layer_brush_moves_push_preview_patches_without_recompositing(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test(),
            Some(2),
            "the fixture has two raster layers"
        );
        let composites_before = content.read(cx).full_composites_for_test();
        let previews_before = content.read(cx).preview_pushes_for_test();
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        assert!(
            content.read(cx).preview_pushes_for_test() > previews_before,
            "a move on a multi-layer document pushes a display preview"
        );
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            composites_before,
            "the pointer-up commit patches its dirty region instead of recompositing"
        );
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(false),
            "the base stays current after a multi-layer commit"
        );
    })
    .expect("test window remains open");
}

/// A GPU-healthy drag previews through the frame, not a CPU stack composite.
#[gpui_kit::test]
fn gpu_healthy_brush_moves_skip_the_cpu_preview_composite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        set_tool(&content, cx, ToolId::Brush, 8.0);
        window.render_frame(cx);
        let previews_before = content.read(cx).preview_pushes_for_test();
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.2, 0.5), (0.8, 0.5), cx);
        assert_eq!(
            content.read(cx).preview_pushes_for_test(),
            previews_before,
            "a healthy GPU viewport carries the stroke in its frame, not as CPU preview patches"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_preview_works_on_a_non_topmost_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (rows, _) = layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the fixture has two raster layers");
        window.click(format!("layer-row-{}", rows[1].id), cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .contains(&rows[1].id),
            "the lower layer is the brush target"
        );
        let previews_before = content.read(cx).preview_pushes_for_test();
        drag_doc(window, (2, 1), (0.5, 0.5), (1.5, 0.5), cx);
        assert!(
            content.read(cx).preview_pushes_for_test() > previews_before,
            "a stroke on a layer under an upper layer still previews"
        );
    })
    .expect("test window remains open");
}

/// A GPU-healthy drag merges the live stroke into the frame, incrementally.
#[gpui_kit::test]
fn a_live_stroke_overrides_gpu_frame_tiles_incrementally(cx: &mut gpui_kit::TestAppContext) {
    use photrez_gpu::FrameSource as _;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(300, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert!(
                app.begin_brush(150.0, 100.0, ToolId::Brush, false, cx),
                "the brush starts"
            );
            assert!(
                app.input
                    .active_brush()
                    .is_some_and(|stroke| stroke.buffer.dirty_tile_count() > 0),
                "the first dab seeded a stroke tile"
            );
            let doc_id = app
                .active_document
                .as_ref()
                .expect("document")
                .doc_id
                .clone();
            let layer_id = app
                .active_core_layer_ids_for_test()
                .first()
                .cloned()
                .expect("layer");
            let build = |app: &mut App| {
                let loaded = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document();
                let content = loaded.content_snapshot();
                app.gpu_viewport
                    .frame(&content, &loaded.document)
                    .expect("frame")
            };
            let mut frame = build(app);
            let index = frame
                .index_of(Some(&layer_id))
                .expect("layer on the GPU path");
            let before = frame.tile_block_id(index, 0, 0);
            app.preview_stroke_on_gpu_frame(&mut frame);
            let after = frame.tile_block_id(index, 0, 0);
            assert_ne!(before, after, "the stroke tile overrides the canonical one");
            let mut next = build(app);
            app.preview_stroke_on_gpu_frame(&mut next);
            assert_eq!(
                next.tile_block_id(index, 0, 0),
                after,
                "an unchanged stroke tile keeps its upload identity"
            );
            app.input.cancel();
            app.stroke_preview = None;
        });
    })
    .expect("test window remains open");
}

/// A background paint result is discarded when the document moves meanwhile.
#[gpui_kit::test]
fn a_stale_background_paint_is_discarded(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let (doc_id, layer_id, before) = {
        let mut captured = (String::new(), String::new(), Vec::new());
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2048, 2048, cx).expect("large document");
            });
            set_tool(&content, cx, ToolId::Gradient, 1.0);
            window.render_frame(cx);
            let (doc_id, layer_id) = {
                let app = content.read(cx);
                let doc_id = app
                    .active_document
                    .as_ref()
                    .expect("document")
                    .doc_id
                    .clone();
                let layer_id = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document()
                    .content_snapshot()
                    .layers
                    .last()
                    .map(|layer| layer.id.clone())
                    .expect("bottom layer");
                (doc_id, layer_id)
            };
            let before = content
                .read(cx)
                .sessions
                .get(&doc_id)
                .and_then(|session| {
                    session
                        .loaded_document()
                        .document
                        .get_layer(&layer_id)
                        .map(|layer| layer.to_row_major())
                })
                .expect("pixels");
            content.update(cx, |app, cx| {
                app.apply_gradient((100.0, 100.0), (1500.0, 1500.0), false, cx)
                    .expect("the gradient dispatches");
                // A competing edit to the same layer supersedes the result.
                app.sessions
                    .get_mut(&doc_id)
                    .expect("session")
                    .loaded_document_mut()
                    .document
                    .write_region(&layer_id, 0, 0, 1, 1, vec![1, 2, 3, 255])
                    .expect("a competing edit");
            });
            captured = (doc_id, layer_id, before);
        })
        .expect("test window remains open");
        captured
    };
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        let after = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .and_then(|session| {
                session
                    .loaded_document()
                    .document
                    .get_layer(&layer_id)
                    .map(|layer| layer.to_row_major())
            })
            .expect("pixels");
        assert_eq!(
            &after[..4],
            &[1, 2, 3, 255],
            "only the competing edit is present"
        );
        assert_eq!(
            &after[4..],
            &before[4..],
            "a result for a superseded layer state never lands"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .heavy_op
                .is_none(),
            "the busy label clears"
        );
    })
    .expect("test window remains open");
}

/// A Paste after a large Delete must not discard the pending clear.
#[gpui_kit::test]
fn a_paste_does_not_discard_a_pending_selection_clear(cx: &mut gpui_kit::TestAppContext) {
    use photrez_core::document::content::{SelectionShape, SelectionState};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let (doc_id, layer_id, before) = {
        let mut captured = (String::new(), String::new(), [0u8; 4]);
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2048, 2048, cx).expect("large document");
                app.set_core_selection_for_test(
                    SelectionState {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 64.0,
                        angle: 0.0,
                        shape: Some(SelectionShape::Rect),
                        inverted: None,
                    },
                    cx,
                )
                .expect("core accepts the selection");
                app.copy_selection(cx)
                    .expect("copy populates the clipboard");
                app.state_for_test()
                    .update(cx, |state, _| state.bg_color = [0, 0, 255, 255]);
                let doc_id = app
                    .active_document
                    .as_ref()
                    .expect("document")
                    .doc_id
                    .clone();
                let layer_id = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document()
                    .content_snapshot()
                    .layers
                    .last()
                    .map(|layer| layer.id.clone())
                    .expect("bottom layer");
                let before = app
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| {
                        session
                            .loaded_document()
                            .document
                            .get_layer(&layer_id)
                            .map(|layer| layer.pixel_at(10, 10))
                    })
                    .expect("pixels");
                app.delete_selection(cx).expect("the clear dispatches");
                app.paste_selection(cx).expect("paste lands first");
                captured = (doc_id, layer_id, before);
            });
            window.render_frame(cx);
        })
        .expect("test window remains open");
        captured
    };
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        let after = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .and_then(|session| {
                session
                    .loaded_document()
                    .document
                    .get_layer(&layer_id)
                    .map(|layer| layer.pixel_at(10, 10))
            })
            .expect("pixels");
        assert_ne!(
            after, before,
            "the pending clear lands even though Paste advanced the document"
        );
    })
    .expect("test window remains open");
}

/// A metadata edit keeps the pixel Arc, so the guard must compare it too.
#[gpui_kit::test]
fn a_metadata_edit_discards_a_pending_paint(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let (doc_id, layer_id, before) = {
        let mut captured = (String::new(), String::new(), Vec::new());
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2048, 2048, cx).expect("large document");
                app.add_empty_layer(cx);
            });
            set_tool(&content, cx, ToolId::Gradient, 1.0);
            window.render_frame(cx);
            let (rows, _) = layer_rows(&content, cx);
            content.update(cx, |app, cx| {
                let doc_id = app
                    .active_document
                    .as_ref()
                    .expect("document")
                    .doc_id
                    .clone();
                let row = rows.first().expect("a layer row").clone();
                let layer_id = row.core_id.clone().expect("core id");
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layers = vec![row.id];
                    state.selected_layer = row.id;
                });
                let before = app
                    .sessions
                    .get(&doc_id)
                    .and_then(|session| {
                        session
                            .loaded_document()
                            .document
                            .get_layer(&layer_id)
                            .map(|layer| layer.to_row_major())
                    })
                    .expect("pixels");
                app.apply_gradient((100.0, 100.0), (1500.0, 1500.0), false, cx)
                    .expect("the gradient dispatches");
                app.apply_core_command(
                    &doc_id,
                    photrez_core::protocol::Command::TransformLayer {
                        id: layer_id.clone(),
                        transform: photrez_core::protocol::TransformPatch {
                            x: 5.0,
                            y: 0.0,
                            scale_x: 1.0,
                            scale_y: 1.0,
                            rotation: 0.0,
                            flip_h: None,
                            flip_v: None,
                        },
                    },
                    true,
                    cx,
                )
                .expect("the metadata edit applies");
                captured = (doc_id, layer_id, before);
            });
        })
        .expect("test window remains open");
        captured
    };
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        let after = content
            .read(cx)
            .sessions
            .get(&doc_id)
            .and_then(|session| {
                session
                    .loaded_document()
                    .document
                    .get_layer(&layer_id)
                    .map(|layer| layer.to_row_major())
            })
            .expect("pixels");
        assert_eq!(
            before, after,
            "a paint planned from an older transform never lands"
        );
    })
    .expect("test window remains open");
}

/// A second paint on another layer must not drop the first one's result.
#[gpui_kit::test]
fn two_background_paints_on_different_layers_both_land(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let (first, second, before) = {
        let mut captured = (String::new(), String::new(), Vec::new());
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2048, 2048, cx).expect("large document");
                app.add_empty_layer(cx);
            });
            set_tool(&content, cx, ToolId::Gradient, 1.0);
            window.render_frame(cx);
            let (rows, _) = layer_rows(&content, cx);
            assert!(rows.len() >= 2, "two raster layers");
            content.update(cx, |app, cx| {
                let first = rows[0].core_id.clone().expect("first core id");
                let second = rows[1].core_id.clone().expect("second core id");
                let before = vec![
                    app.core_layer_pixels_for_test(&first).expect("pixels").2,
                    app.core_layer_pixels_for_test(&second).expect("pixels").2,
                ];
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layers = vec![rows[0].id];
                    state.selected_layer = rows[0].id;
                });
                app.apply_gradient((0.0, 0.0), (1000.0, 1000.0), false, cx)
                    .expect("the first gradient dispatches");
                // A second paint starts before the first lands.
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layers = vec![rows[1].id];
                    state.selected_layer = rows[1].id;
                });
                app.apply_gradient((0.0, 0.0), (1000.0, 1000.0), false, cx)
                    .expect("the second gradient dispatches");
                captured = (first, second, before);
            });
        })
        .expect("test window remains open");
        captured
    };
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        let app = content.read(cx);
        let after_first = app.core_layer_pixels_for_test(&first).expect("pixels").2;
        let after_second = app.core_layer_pixels_for_test(&second).expect("pixels").2;
        assert_ne!(before[0], after_first, "the first paint still lands");
        assert_ne!(before[1], after_second, "the second paint lands");
    })
    .expect("test window remains open");
}

/// A zoomed-out drag previews at display scale, not 1:1 document tiles.
#[gpui_kit::test]
fn a_zoomed_out_brush_preview_pushes_display_scale_patches(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(3000, 2000, cx).expect("large document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (3000, 2000));
        let start = window_point(bounds, placement, (3000, 2000), 600.0, 1000.0);
        let end = window_point(bounds, placement, (3000, 2000), 2400.0, 1000.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let scaled = content
            .read(cx)
            .active_document
            .as_ref()
            .expect("active document")
            .canvas
            .scaled_preview_count();
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            scaled > 0,
            "a zoomed-out drag previews with display-scale patches"
        );
    })
    .expect("test window remains open");
}

/// A burst of pointer moves before the next frame pushes at most the first
/// move's preview; the rest coalesce into one frame flush.
#[gpui_kit::test]
fn brush_moves_coalesce_to_one_preview_per_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let before = content.read(cx).preview_pushes_for_test();
        drag_doc(window, (400, 300), (50.0, 150.0), (350.0, 150.0), cx);
        let pushes = content.read(cx).preview_pushes_for_test() - before;
        assert!(
            pushes <= 2,
            "pointer-down plus at most the first move of a frame may preview; got {pushes}"
        );
    })
    .expect("test window remains open");
}

/// Every live preview patch is one whole display tile: overlapping moves
/// replace a tile instead of splitting it into fragments.
#[gpui_kit::test]
fn brush_preview_patches_replace_whole_display_tiles(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(1024, 1024, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let (w, h) = (1024, 1024);
        let tile = content
            .read(cx)
            .active_canvas_tile_size_for_test()
            .expect("active canvas");
        let (bounds, page_rect) = page(window, (w, h));
        let start = window_point(bounds, page_rect, (w, h), 100.0, 500.0);
        let end = window_point(bounds, page_rect, (w, h), 900.0, 500.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        for step in 1..=4 {
            let fraction = step as f32 / 4.0;
            let at = gpui_kit::point(
                start.x + (end.x - start.x) * fraction,
                start.y + (end.y - start.y) * fraction,
            );
            let _ = window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
        }
        let rects = content.read(cx).preview_patch_rects_for_test();
        assert!(!rects.is_empty(), "the stroke previewed");
        for (x, y, rw, rh) in rects {
            assert_eq!(x % tile, 0, "preview x {x} is a display tile edge");
            assert_eq!(y % tile, 0, "preview y {y} is a display tile edge");
            assert!(rw == tile || x + rw == w, "preview width {rw} is one tile");
            assert!(rh == tile || y + rh == h, "preview height {rh} is one tile");
        }
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

/// One stroke on the lower layer of a two-layer document; the pixel the
/// preview shows must equal the composite the commit produces.
fn assert_preview_matches_commit(
    cx: &mut gpui_kit::TestAppContext,
    tool: ToolId,
    blend: Option<photrez_core::document::content::BlendMode>,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, tool, 4.0);
        window.render_frame(cx);
        let (rows, _) = layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the fixture has two raster layers");
        select_layer(&content, cx, rows[1].id);
        window.render_frame(cx);
        if let Some(blend) = blend {
            let doc_id = content
                .read(cx)
                .active_document
                .as_ref()
                .expect("active document")
                .doc_id
                .clone();
            let top = rows[0].core_id.clone().expect("the top layer is core");
            content.update(cx, |app, cx| {
                app.apply_core_command(
                    &doc_id,
                    photrez_core::protocol::Command::SetBlendMode {
                        id: top,
                        mode: blend,
                    },
                    false,
                    cx,
                )
                .expect("the blend mode applies");
            });
            window.render_frame(cx);
            select_layer(&content, cx, rows[1].id);
            window.render_frame(cx);
        }
        let (bounds, placement) = page(window, (2, 1));
        let start = window_point(bounds, placement, (2, 1), 0.5, 0.5);
        let end = window_point(bounds, placement, (2, 1), 1.5, 0.5);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let preview = content
            .read(cx)
            .preview_pixel_for_test(1, 0)
            .expect("the preview covers pixel 1,0");
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        let committed = content
            .read(cx)
            .active_composite_pixel_for_test(1, 0)
            .expect("the committed composite");
        assert_eq!(
            preview, committed,
            "the live preview must show the committed composite"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_preview_matches_the_commit_under_a_blended_layer(cx: &mut gpui_kit::TestAppContext) {
    assert_preview_matches_commit(
        cx,
        ToolId::Brush,
        Some(photrez_core::document::content::BlendMode::Multiply),
    );
}

#[gpui_kit::test]
fn eraser_preview_matches_the_commit_on_a_lower_layer(cx: &mut gpui_kit::TestAppContext) {
    assert_preview_matches_commit(cx, ToolId::Eraser, None);
}

#[gpui_kit::test]
fn brush_preview_matches_the_commit_on_a_transformed_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_tool(&content, cx, ToolId::Brush, 6.0);
        content.update(cx, |app, cx| {
            let doc_id = app
                .active_document
                .as_ref()
                .expect("active document")
                .doc_id
                .clone();
            let layer_id = app
                .selected_layer_for_cursor(cx)
                .expect("selected layer")
                .1
                .id;
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::TransformLayer {
                    id: layer_id,
                    transform: photrez_core::protocol::TransformPatch {
                        x: 20.0,
                        y: 10.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: Some(false),
                        flip_v: Some(false),
                    },
                },
                false,
                cx,
            )
            .expect("the layer transform applies");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (64, 64));
        let start = window_point(bounds, placement, (64, 64), 24.0, 14.0);
        let end = window_point(bounds, placement, (64, 64), 40.0, 14.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let preview = content
            .read(cx)
            .preview_pixel_for_test(32, 14)
            .expect("the preview covers pixel (32, 14)");
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        let committed = content
            .read(cx)
            .active_composite_pixel_for_test(32, 14)
            .expect("the committed composite");
        assert_eq!(
            preview, committed,
            "the live preview must show the committed composite on a moved layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_transformed_single_layer_skips_the_document_space_fast_path(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        crate::app::tests::canvas_input::unlock_background_transform(&content, cx);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-x", 10.0, cx)
                .expect("the transform field commits");
        });
        let doc_id = content
            .read(cx)
            .active_document
            .as_ref()
            .expect("active document")
            .doc_id
            .clone();
        assert!(
            !content.read(cx).can_patch_single_layer(&doc_id),
            "a moved layer's patches are layer-local, not document-space"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_preview_stays_tile_aligned_on_a_scaled_translated_layer(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(512, 512, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_tool(&content, cx, ToolId::Brush, 12.0);
        content.update(cx, |app, cx| {
            let doc_id = app
                .active_document
                .as_ref()
                .expect("active document")
                .doc_id
                .clone();
            let layer_id = app
                .selected_layer_for_cursor(cx)
                .expect("selected layer")
                .1
                .id;
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::TransformLayer {
                    id: layer_id,
                    transform: photrez_core::protocol::TransformPatch {
                        x: 40.0,
                        y: 20.0,
                        scale_x: 1.5,
                        scale_y: 1.5,
                        rotation: 0.0,
                        flip_h: Some(false),
                        flip_v: Some(false),
                    },
                },
                false,
                cx,
            )
            .expect("the layer transform applies");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (512, 512));
        let at = |x: f32, y: f32| window_point(bounds, placement, (512, 512), x, y);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at(100.0, 100.0),
                ..Default::default()
            }),
            cx,
        );
        for (x, y) in [(140.0, 120.0), (120.0, 160.0), (160.0, 180.0)] {
            let _ = window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at(x, y),
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
            // Flush the coalesced preview so every segment reaches the canvas.
            let _ = window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        let tile = content
            .read(cx)
            .active_canvas_tile_size_for_test()
            .expect("active canvas");
        let rects = content.read(cx).preview_patch_rects_for_test();
        assert!(!rects.is_empty(), "the stroke previewed");
        for (x, y, width, height) in rects {
            assert_eq!(x % tile, 0, "preview x {x} is a display tile edge");
            assert_eq!(y % tile, 0, "preview y {y} is a display tile edge");
            assert!(width == tile || x + width == 512);
            assert!(height == tile || y + height == 512);
        }
        let preview = content
            .read(cx)
            .preview_pixel_for_test(130, 130)
            .expect("the preview covers (130, 130)");
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at(160.0, 180.0),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        let committed = content
            .read(cx)
            .active_composite_pixel_for_test(130, 130)
            .expect("the committed composite");
        assert_eq!(
            preview, committed,
            "the preview matches the commit: preview {preview:?} commit {committed:?}"
        );
    })
    .expect("test window remains open");
}

/// A same-size fill can land while a stroke is held. The preview and the
/// commit must rebuild against the current layer, or the seeded tile restores
/// pixels the fill replaced outside the dab.
#[gpui_kit::test]
fn a_layer_change_mid_stroke_keeps_the_new_pixels_outside_the_dab(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        let layer_id = content.read(cx).active_core_layer_ids_for_test()[0].clone();
        let (bounds, placement) = page(window, (100, 100));
        let down = window_point(bounds, placement, (100, 100), 10.0, 10.0);
        let moved = window_point(bounds, placement, (100, 100), 10.0, 60.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: down,
                ..Default::default()
            }),
            cx,
        );
        // A held fill replaces the whole layer while the stroke is live; the
        // dab only covers a small disc around x=10.
        content.update(cx, |app, _| {
            let doc_id = app
                .active_document
                .as_ref()
                .expect("active document")
                .doc_id
                .clone();
            app.sessions
                .get_mut(&doc_id)
                .expect("session")
                .loaded_document_mut()
                .document
                .apply_pixel_patch(
                    &layer_id,
                    vec![photrez_core::raster::tile::TilePatch {
                        x: 0,
                        y: 0,
                        w: 100,
                        h: 100,
                        data: [0, 255, 0, 255].repeat(100 * 100),
                    }],
                )
                .expect("the fill applies");
        });
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: moved,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.read(cx).preview_pixel_for_test(50, 10),
            Some([0, 255, 0, 255]),
            "the live preview shows the fill outside the dab"
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: moved,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let (width, _, pixels) = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("the layer pixels");
        let at = (10 * width as usize + 50) * 4;
        assert_eq!(
            &pixels[at..at + 4],
            &[0, 255, 0, 255],
            "the fill survives outside the dab"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_toggles_are_tab_reachable_and_space_operates_them(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);

        let ids = ["opt-snap", "opt-auto-select", "opt-transform"];
        let mut seen = [false; 3];
        for _ in 0..12 {
            window.press("tab", cx);
            window.render_frame(cx);
            for (index, id) in ids.iter().enumerate() {
                if window.find(*id).focused() == Some(true) {
                    seen[index] = true;
                }
            }
            if seen.iter().all(|reached| *reached) {
                break;
            }
        }
        assert!(
            seen.iter().all(|reached| *reached),
            "Tab must reach every Move toggle: {seen:?}"
        );

        // One cycle of the tab order now carries every inline numeric row too, so
        // coming back round to the snap toggle takes longer than it used to.
        for _ in 0..64 {
            if window.find("opt-snap").focused() == Some(true) {
                break;
            }
            window.press("tab", cx);
            window.render_frame(cx);
        }
        assert_eq!(
            window.find("opt-snap").focused(),
            Some(true),
            "the snap toggle is focused before Space"
        );
        let before = content.read(cx).state_for_test().read(cx).snap_enabled;
        window.press("space", cx);
        let after_press = content.read(cx).state_for_test().read(cx).snap_enabled;
        assert_eq!(after_press, !before, "Space toggles before the next frame");
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).snap_enabled,
            !before,
            "Space operates the focused toggle"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_snap_toggle_updates_snap_state(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).snap_enabled,
            "snapping defaults to on"
        );
        window.click("opt-snap", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).snap_enabled,
            "clicking the snap toggle turns snapping off"
        );
        window.click("opt-snap", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).snap_enabled,
            "clicking again turns snapping back on"
        );
        window.click("opt-auto-select", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).move_auto_select,
            "the auto-select toggle turns auto-select off"
        );
        window.click("opt-auto-select", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).move_auto_select,
            "clicking again turns auto-select back on"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn transform_controls_toggle_gates_direct_manipulation(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Move);
        });
        crate::app::tests::canvas_input::unlock_background_transform(&content, cx);
        window.render_frame(cx);
        let center = (200.0_f32, 150.0_f32);
        let moved = (center.0 + 40.0, center.1 + 30.0);

        window.click("opt-transform", cx);
        window.render_frame(cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .show_transform_controls
        );
        let before = content.read(cx).selected_transform_for_test(cx);
        drag_doc(window, (400, 300), center, moved, cx);
        let after = content.read(cx).selected_transform_for_test(cx);
        assert_ne!(
            after, before,
            "transform controls off still translates the layer"
        );

        window.click("opt-transform", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .show_transform_controls
        );
        // Direct manipulation acts on the selected layer. The drag above was a
        // layer marquee over a canvas whose only layer is the Background,
        // which the marquee deliberately skips, so it cleared the projected
        // selection. Re-select through the layers panel row - the user-visible
        // path - so the two phases vary only the transform-controls toggle:
        // with no layer selected, an on-toggle drag transforms nothing either.
        let (rows, _) = layer_rows(&content, cx);
        let background = rows
            .iter()
            .find(|row| row.core_id.is_some())
            .expect("the blank document projects a Background row");
        window.click(format!("layer-row-{}", background.id), cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .contains(&background.id),
            "the row click selects the layer the gate-on drag will manipulate"
        );
        drag_doc(window, (400, 300), center, moved, cx);
        let after_on = content.read(cx).selected_transform_for_test(cx);
        assert_ne!(
            after_on, before,
            "transform controls on restores drag-to-move on the selected layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_auto_select_click_picks_the_layer_under_the_pointer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let (rows, selected) = layer_rows(&content, cx);
        assert_eq!(rows.len(), 2, "the fixture has two layers");
        assert_eq!(selected, rows[0].id, "the top layer starts selected");

        // Handles are hidden: a visible handle outranks auto-select (own test).
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.show_transform_controls = false);
        });
        drag_doc(window, (2, 1), (1.5, 0.5), (1.5, 0.5), cx);
        let (_, selected) = layer_rows(&content, cx);
        assert_eq!(
            selected, rows[1].id,
            "the click selects the layer under the pointer"
        );

        drag_doc(window, (2, 1), (0.5, 0.5), (0.5, 0.5), cx);
        let (_, selected) = layer_rows(&content, cx);
        assert_eq!(
            selected, rows[0].id,
            "the click selects the top layer again"
        );
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.show_transform_controls = true);
        });

        window.click("opt-auto-select", cx);
        window.render_frame(cx);
        assert!(!content.read(cx).state_for_test().read(cx).move_auto_select);
        drag_doc(window, (2, 1), (1.5, 0.5), (1.5, 0.5), cx);
        let (_, selected) = layer_rows(&content, cx);
        assert_eq!(
            selected, rows[0].id,
            "auto-select off keeps the current selection"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn large_brush_gpu_preview_warms_mips_and_never_clips_under_zero_budget(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(1024, 1024, cx)
                .expect("1024x1024 document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Brush;
                state.brush.size = 600.0;
                state.brush.hardness = 1.0;
                state.fg_color = [255, 0, 0, 255];
            });
            let doc_id = app
                .active_document
                .as_ref()
                .expect("document")
                .doc_id
                .clone();
            let layer_id = app
                .active_core_layer_ids_for_test()
                .first()
                .cloned()
                .expect("layer");

            #[cfg(windows)]
            let mut gpu = photrez_gpu::create_test_device()
                .and_then(|device| photrez_gpu::GpuBackend::new(&device, 1).ok());

            #[cfg(windows)]
            let viewport = photrez_gpu::Viewport {
                texture_width: 256,
                texture_height: 256,
                document_width: 1024,
                document_height: 1024,
                page_x: 0.0,
                page_y: 0.0,
                page_width: 256.0,
                page_height: 256.0,
            };

            #[cfg(windows)]
            if let Some(backend) = gpu.as_mut() {
                let loaded = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document();
                let content_view = loaded.content_snapshot();
                let base_frame = app
                    .gpu_viewport
                    .frame(&content_view, &loaded.document)
                    .expect("base frame");
                let index = base_frame.index_of(Some(&layer_id)).expect("layer index");
                backend.set_upload_budget(std::time::Duration::MAX);
                let _ = backend
                    .compose(&base_frame, viewport, Some(index))
                    .expect("warm blank frame");
            }

            assert!(app.begin_brush(512.0, 512.0, ToolId::Brush, false, cx));
            let mut frame = {
                let loaded = app
                    .sessions
                    .get(&doc_id)
                    .expect("session")
                    .loaded_document();
                let content_view = loaded.content_snapshot();
                app.gpu_viewport
                    .frame(&content_view, &loaded.document)
                    .expect("stroke frame")
            };
            #[cfg(windows)]
            let index = frame.index_of(Some(&layer_id)).expect("layer index");
            #[cfg(not(windows))]
            let _ = layer_id;
            app.preview_stroke_on_gpu_frame(&mut frame);

            let preview = app.stroke_preview.as_ref().expect("stroke preview grid");
            for (tx, ty) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
                let block = preview
                    .grid
                    .tile_block(tx, ty)
                    .expect("dirty large-brush tile");
                assert!(
                    block.mip_initialized(1),
                    "dirty large-brush tile ({tx}, {ty}) must have LOD 1 mip prewarmed"
                );
            }

            #[cfg(windows)]
            if let Some(backend) = gpu.as_mut() {
                backend.set_upload_budget(std::time::Duration::ZERO);
                let presented = backend
                    .compose(&frame, viewport, Some(index))
                    .expect("compose live stroke");
                assert!(
                    !backend.stats().uploads_deferred,
                    "live stroke tiles must not defer and clip mid-dab"
                );
                let rgba = backend
                    .read_presented_rgba(&presented)
                    .expect("readback presented texture");
                for (qx, qy) in [(100usize, 100), (156, 100), (100, 156), (156, 156)] {
                    let offset = (qy * 256 + qx) * 4;
                    assert!(
                        rgba[offset] > 200 && rgba[offset + 1] < 40 && rgba[offset + 3] > 200,
                        "quadrant ({qx}, {qy}) must show red brush dab, got {:?}",
                        &rgba[offset..offset + 4]
                    );
                }
            }
            app.input.cancel();
            app.stroke_preview = None;
        });
        let _ = window;
    })
    .expect("test window remains open");
}
