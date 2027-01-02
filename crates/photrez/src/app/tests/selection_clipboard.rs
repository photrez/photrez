// Clipboard arms over a live selection: copy and paste round-trip the selected pixels,
// cut clears the mask and undo brings the pixels back, delete clears only masked pixels,
// and a paste into a second document adds the clipboard there.

use super::canvas_input::{history_cursor, pixels, set_tool};
use super::selection::{history_rows, set_selection};
use super::*;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn copy_and_paste_round_trips_selected_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (_, _, before) = pixels(&content, cx);
        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        let cursor_before = history_cursor(&content, cx);
        let layers_before = content.read(cx).active_core_layer_count_for_test().unwrap();

        content.update(cx, |app, cx| {
            app.copy_selection(cx).expect("copy succeeds");
        });
        assert_eq!(
            content.read(cx).clipboard_for_test(),
            Some((1, 1, before[0..4].to_vec()))
        );
        assert_eq!(
            pixels(&content, cx).2,
            before,
            "copy must not change the layer"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "copy is not a history entry"
        );

        content.update(cx, |app, cx| {
            app.paste_selection(cx).expect("paste succeeds");
        });
        let layers_after = content.read(cx).active_core_layer_count_for_test().unwrap();
        assert_eq!(layers_after, layers_before + 1);
        let ids = content.read(cx).active_core_layer_ids_for_test();
        let pasted_id = ids
            .iter()
            .find(|id| id.starts_with("native-layer-"))
            .expect("the pasted layer has a generated id")
            .clone();
        let (width, height, pasted) = content
            .read(cx)
            .core_layer_pixels_for_test(&pasted_id)
            .expect("the pasted layer owns pixels");
        assert_eq!((width, height), (1, 1));
        assert_eq!(pasted, before[0..4].to_vec());
        assert_eq!(history_cursor(&content, cx), cursor_before + 1);
        let (labels, current) = history_rows(&content, cx);
        assert_eq!(labels.last().map(String::as_str), Some("Paste"));
        assert_eq!(current, Some(labels.len() - 1));

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            layers_before,
            "undo removes the pasted layer"
        );
        content.update(cx, |app, cx| {
            app.step_history(false, cx).expect("redo succeeds");
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            layers_before + 1,
            "redo restores the pasted layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cut_clears_mask_and_undo_restores_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (_, _, before) = pixels(&content, cx);
        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        let cursor_before = history_cursor(&content, cx);

        content.update(cx, |app, cx| {
            app.cut_selection(cx).expect("cut succeeds");
        });
        let (_, _, cut) = pixels(&content, cx);
        assert_eq!(&cut[0..4], &[0, 0, 0, 0], "the selected pixel is cleared");
        assert_eq!(
            &cut[4..8],
            &before[4..8],
            "pixels outside the selection are untouched"
        );
        assert_eq!(
            content.read(cx).clipboard_for_test(),
            Some((1, 1, before[0..4].to_vec()))
        );
        assert_eq!(history_cursor(&content, cx), cursor_before + 1);
        let (labels, _) = history_rows(&content, cx);
        assert_eq!(labels.last().map(String::as_str), Some("Cut"));

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo succeeds");
        });
        assert_eq!(
            pixels(&content, cx).2,
            before,
            "undo restores the cut pixels exactly"
        );
        content.update(cx, |app, cx| {
            app.step_history(false, cx).expect("redo succeeds");
        });
        assert_eq!(
            pixels(&content, cx).2,
            cut,
            "redo re-applies the cut exactly"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn delete_requires_a_selection_and_clears_only_masked_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (_, _, before) = pixels(&content, cx);
        let cursor_before = history_cursor(&content, cx);

        content.update(cx, |app, cx| {
            let error = app
                .delete_selection(cx)
                .expect_err("delete without a selection is refused");
            assert!(error.contains("no active selection"), "{error}");
        });
        assert_eq!(pixels(&content, cx).2, before);
        assert_eq!(history_cursor(&content, cx), cursor_before);

        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        content.update(cx, |app, cx| {
            app.delete_selection(cx).expect("delete succeeds");
        });
        let (_, _, deleted) = pixels(&content, cx);
        assert_eq!(&deleted[0..4], &[0, 0, 0, 0]);
        assert_eq!(&deleted[4..8], &before[4..8]);
        assert_eq!(
            content.read(cx).clipboard_for_test(),
            None,
            "delete must not fill the clipboard"
        );
        let (labels, _) = history_rows(&content, cx);
        assert_eq!(labels.last().map(String::as_str), Some("Delete Selection"));
        assert_eq!(history_cursor(&content, cx), cursor_before + 1);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cross_document_paste_adds_the_clipboard_to_the_active_document(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (_, _, source_pixels) = pixels(&content, cx);
        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        content.update(cx, |app, cx| {
            app.copy_selection(cx).expect("copy in the source document");
        });
        assert_eq!(
            content.read(cx).clipboard_for_test(),
            Some((1, 1, source_pixels[0..4].to_vec()))
        );

        content.update(cx, |app, cx| {
            app.create_document(4, 4, cx)
                .expect("blank target document");
        });
        window.render_frame(cx);
        let target_layers = content.read(cx).active_core_layer_count_for_test().unwrap();
        content.update(cx, |app, cx| {
            app.paste_selection(cx)
                .expect("the clipboard pastes into the target document");
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            target_layers + 1
        );
        let pasted_id = content
            .read(cx)
            .active_core_layer_ids_for_test()
            .into_iter()
            .find(|id| id.starts_with("native-layer-"))
            .expect("the cross-document paste creates a layer");
        let (width, height, pasted) = content
            .read(cx)
            .core_layer_pixels_for_test(&pasted_id)
            .expect("the pasted layer owns pixels");
        assert_eq!((width, height), (1, 1));
        assert_eq!(pasted, source_pixels[0..4].to_vec());
        let (labels, _) = history_rows(&content, cx);
        assert_eq!(labels.last().map(String::as_str), Some("Paste"));

        content.update(cx, |app, cx| {
            app.activate_document("bounded-raster-doc", cx)
                .expect("the source document is still open");
        });
        window.render_frame(cx);
        assert_eq!(
            pixels(&content, cx).2,
            source_pixels,
            "pasting into another document leaves the source untouched"
        );
        let (source_labels, _) = history_rows(&content, cx);
        assert!(
            !source_labels.iter().any(|label| label == "Paste"),
            "the paste belongs to the target document's history"
        );
    })
    .expect("test window remains open");
}

/// Paste follows the clipboard after Deselect, and the action rows span the panel.
#[gpui_kit::test]
fn selection_overflow_pastes_from_the_clipboard_after_deselect(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    // 1200 px viewport: 591 px content, below the selection's 720 px budget.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        content.update(cx, |app, cx| {
            app.copy_selection(cx).expect("copy arms the clipboard");
            app.deselect(cx).expect("deselect clears the marquee");
        });
        assert!(
            content.read(cx).core_selection_for_test().is_none(),
            "the clipboard outlives the selection"
        );
        window.render_frame(cx);

        window.click("opt-more", cx);
        window.render_frame(cx);

        let layers_before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("fixture layer count");
        window.click("opt-sel-paste", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("fixture layer count"),
            layers_before + 1,
            "Paste stays live with a clipboard and no selection"
        );

        let panel = window.find("opt-more-panel").bounds();
        assert!(
            (f32::from(panel.size.width) - 224.0).abs() < 0.5,
            "the selection action menu is 224px wide: {panel:?}"
        );
        let right = panel.origin.x + panel.size.width;
        for id in [
            "opt-sel-cut",
            "opt-sel-copy",
            "opt-sel-paste",
            "opt-sel-invert",
            "opt-sel-delete",
            "opt-sel-deselect",
        ] {
            let cell = window.find(id).bounds();
            assert!(
                cell.origin.x >= panel.origin.x && cell.origin.x + cell.size.width <= right,
                "{id} stays inside the popover border: {cell:?} in {panel:?}"
            );
            assert!(
                cell.size.width >= gpui_kit::px(196.0),
                "{id} spans the full action-menu row: {cell:?}"
            );
        }

        let source = include_str!("../../views/option_bar/variants.rs");
        assert!(
            source.contains("tools.options.deleteSelection"),
            "the overflow delete row is labelled as clearing the selection"
        );
        assert!(
            source.matches("has_copyable_selection").count() >= 3,
            "cut/copy are gated on the copyable selection, not just a marquee"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_layer_marquee_delete_cut_copy_and_single_undo_redo(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(32, 32, cx).expect("new doc");
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            let rows = app.state_for_test().read(cx).layers.clone();
            let top_id = rows[0].core_id.clone().expect("top");
            let mid_id = rows[1].core_id.clone().expect("mid");
            {
                let doc = &mut app
                    .sessions
                    .get_mut(&doc_id)
                    .unwrap()
                    .loaded_document_mut()
                    .document;
                // Top has red at (0..4, 0..4); mid has green at (4..8, 0..4).
                let mut red = Vec::with_capacity(4 * 4 * 4);
                for _ in 0..16 {
                    red.extend_from_slice(&[255, 0, 0, 255]);
                }
                let mut green = Vec::with_capacity(4 * 4 * 4);
                for _ in 0..16 {
                    green.extend_from_slice(&[0, 255, 0, 255]);
                }
                doc.write_region(&top_id, 0, 0, 4, 4, red).unwrap();
                doc.write_region(&mid_id, 4, 0, 4, 4, green).unwrap();
            }
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = vec![rows[0].id, rows[1].id];
                state.selected_layer = rows[0].id;
            });
            app.set_core_selection_for_test(
                photrez_core::document::content::SelectionState {
                    x: 0.0,
                    y: 0.0,
                    width: 8.0,
                    height: 4.0,
                    angle: 0.0,
                    shape: Some(photrez_core::document::content::SelectionShape::Rect),
                    inverted: Some(false),
                },
                cx,
            )
            .expect("set selection");

            // Copy composites both selected layers inside the marquee.
            app.copy_selection(cx).expect("multi-layer copy");
            let (clip_w, clip_h, clip_px) = app.clipboard_for_test().expect("clipboard");
            assert_eq!((clip_w, clip_h), (8, 4));
            assert_eq!(&clip_px[0..4], &[255, 0, 0, 255], "red from top layer");
            assert_eq!(
                &clip_px[4 * 4..4 * 4 + 4],
                &[0, 255, 0, 255],
                "green from mid layer"
            );

            // Delete clears both layers in ONE atomic undo entry.
            let cursor_before = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            app.delete_selection(cx).expect("multi-layer delete");
            let cursor_after = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            assert_eq!(
                cursor_after,
                cursor_before + 1,
                "one undo entry for multi-layer delete"
            );
            {
                let doc = &app
                    .sessions
                    .get(&doc_id)
                    .unwrap()
                    .loaded_document()
                    .document;
                assert_eq!(
                    doc.get_layer(&top_id).unwrap().read_region(0, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
                assert_eq!(
                    doc.get_layer(&mid_id).unwrap().read_region(4, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
            }

            // Single Undo restores both layers; single Redo re-clears both.
            app.history_shortcut(false, cx);
            {
                let doc = &app
                    .sessions
                    .get(&doc_id)
                    .unwrap()
                    .loaded_document()
                    .document;
                assert_eq!(
                    doc.get_layer(&top_id).unwrap().read_region(0, 0, 1, 1),
                    vec![255, 0, 0, 255]
                );
                assert_eq!(
                    doc.get_layer(&mid_id).unwrap().read_region(4, 0, 1, 1),
                    vec![0, 255, 0, 255]
                );
            }
            app.history_shortcut(true, cx);
            {
                let doc = &app
                    .sessions
                    .get(&doc_id)
                    .unwrap()
                    .loaded_document()
                    .document;
                assert_eq!(
                    doc.get_layer(&top_id).unwrap().read_region(0, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
                assert_eq!(
                    doc.get_layer(&mid_id).unwrap().read_region(4, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
            }

            // Undo back, then Cut: copies merged + clears both in 1 undo step.
            app.history_shortcut(false, cx);
            let cursor_before_cut = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            app.cut_selection(cx).expect("multi-layer cut");
            let cursor_after_cut = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            assert_eq!(cursor_after_cut, cursor_before_cut + 1);
            let (cut_w, cut_h, _) = app.clipboard_for_test().expect("cut clipboard");
            assert_eq!((cut_w, cut_h), (8, 4));
            {
                let doc = &app
                    .sessions
                    .get(&doc_id)
                    .unwrap()
                    .loaded_document()
                    .document;
                assert_eq!(
                    doc.get_layer(&top_id).unwrap().read_region(0, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
                assert_eq!(
                    doc.get_layer(&mid_id).unwrap().read_region(4, 0, 1, 1),
                    vec![0, 0, 0, 0]
                );
            }
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cross_document_layer_copy_paste_preserves_raster_text_shape_background_and_multi_layer(
    cx: &mut gpui_kit::TestAppContext,
) {
    use photrez_core::document::content::{
        BasicAdjustment, BlendMode, LayerType, ShapeFill, ShapeFillKind, ShapeKind, ShapeParams,
        ShapeStroke, TextAlign, TextBoxMode, TextData, TextFontStyle, TextStroke, Transform2D,
    };
    use photrez_core::protocol::{Command, LockKind};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("source doc");
        });
        let source_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("source doc id");

        let shape_params = ShapeParams {
            kind: ShapeKind::Rect,
            width: 30.0,
            height: 20.0,
            fill: ShapeFill {
                kind: ShapeFillKind::Solid,
                color: "#11aa44".to_string(),
                gradient: None,
            },
            stroke: ShapeStroke {
                enabled: false,
                color: "#000000".to_string(),
                width: 1.0,
            },
            radius: 4.0,
            arrow_head: false,
        };
        let text_data = TextData {
            content: "Hello Copy".to_string(),
            font_family: "Inter".to_string(),
            font_size: 24.0,
            font_weight: 600.0,
            font_style: TextFontStyle::Normal,
            underline: Some(false),
            strikethrough: Some(false),
            uppercase: Some(false),
            color: "#ffaa00".to_string(),
            align: TextAlign::Left,
            line_height: 1.2,
            letter_spacing: 0.0,
            box_mode: TextBoxMode::Point,
            box_width: 0.0,
            box_height: 0.0,
            stroke: TextStroke::default(),
        };

        let (raster_id, shape_id, text_id, bg_id) = content.update(cx, |app, cx| {
            let bg_id = app.active_core_layer_ids_for_test()[0].clone();
            let raster_id = "src-raster".to_string();
            let mut red = Vec::with_capacity(8 * 6 * 4);
            for _ in 0..(8 * 6) {
                red.extend_from_slice(&[220, 40, 20, 255]);
            }
            app.seed_layer(&source_doc, &raster_id, 8, 6, red)
                .expect("seed raster");
            app.apply_core_command(
                &source_doc,
                Command::AddLayerWithState {
                    id: raster_id.clone(),
                    name: "Styled Raster".to_string(),
                    width: 8.0,
                    height: 6.0,
                    index: 0,
                    transform: Transform2D {
                        x: 12.0,
                        y: 18.0,
                        scale_x: 1.5,
                        scale_y: 1.25,
                        rotation: 10.0,
                        flip_h: true,
                        flip_v: false,
                    },
                    opacity: 0.65,
                    blend_mode: BlendMode::Multiply,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                    basic_adjustment: Some(BasicAdjustment {
                        brightness: 25.0,
                        contrast: -15.0,
                        saturation: 40.0,
                    }),
                    lock_transparency: Some(true),
                    lock_position: Some(true),
                    lock_rotation: Some(false),
                    mask: None,
                    clipping_mask: None,
                },
                true,
                cx,
            )
            .expect("add raster");

            let shape_id = "src-shape".to_string();
            app.apply_core_command(
                &source_doc,
                Command::AddLayerWithState {
                    id: shape_id.clone(),
                    name: "Green Box".to_string(),
                    width: 30.0,
                    height: 20.0,
                    index: 0,
                    transform: Transform2D {
                        x: 5.0,
                        y: 6.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 0.9,
                    blend_mode: BlendMode::Screen,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Shape),
                    shape_params: Some(shape_params.clone()),
                    text_data: None,
                    basic_adjustment: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    mask: None,
                    clipping_mask: None,
                },
                true,
                cx,
            )
            .expect("add shape");

            let text_id = "src-text".to_string();
            app.apply_core_command(
                &source_doc,
                Command::AddLayerWithState {
                    id: text_id.clone(),
                    name: "Headline".to_string(),
                    width: 80.0,
                    height: 30.0,
                    index: 0,
                    transform: Transform2D {
                        x: 10.0,
                        y: 20.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(text_data.clone()),
                    basic_adjustment: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    mask: None,
                    clipping_mask: None,
                },
                true,
                cx,
            )
            .expect("add text");
            app.project_layers(cx);
            (raster_id, shape_id, text_id, bg_id)
        });

        let source_cursor_before = history_cursor(&content, cx);
        let source_layers_before = content
            .read(cx)
            .sessions
            .get(&source_doc)
            .unwrap()
            .loaded_document()
            .content_snapshot()
            .to_ptz_content()
            .layers;

        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("target doc");
        });
        let target_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("target doc id");

        // 1. Single Raster copy -> paste across docs preserves pixels, adjustment, locks, blend, opacity, transform.
        content.update(cx, |app, cx| {
            app.activate_document(&source_doc, cx).unwrap();
            app.project_layers_with_selection(Some(&raster_id), cx);
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);
        });
        assert_eq!(
            history_cursor(&content, cx),
            source_cursor_before,
            "layer copy must not mutate source history"
        );
        content.update(cx, |app, cx| {
            app.activate_document(&target_doc, cx).unwrap();
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        {
            let target = content
                .read(cx)
                .sessions
                .get(&target_doc)
                .unwrap()
                .loaded_document();
            let pasted = target.content_snapshot().layers[0].as_ref().clone();
            assert_eq!(pasted.name, "Styled Raster");
            assert_eq!(pasted.blend_mode, BlendMode::Multiply);
            assert_eq!(pasted.opacity, 0.65);
            assert_eq!(pasted.transform.x, 12.0);
            assert_eq!(pasted.transform.y, 18.0);
            assert_eq!(pasted.transform.rotation, 10.0);
            assert!(pasted.transform.flip_h);
            assert_eq!(
                pasted.basic_adjustment,
                Some(BasicAdjustment {
                    brightness: 25.0,
                    contrast: -15.0,
                    saturation: 40.0,
                })
            );
            assert_eq!(pasted.has_adjustments, Some(true));
            assert_eq!(pasted.lock_transparency, Some(true));
            assert_eq!(pasted.lock_position, Some(true));
            assert_eq!(pasted.lock_rotation, Some(false));
            let px = target.document.get_layer(&pasted.id).unwrap();
            assert_eq!(px.pixel_at(0, 0), [220, 40, 20, 255]);
        }

        // 2. Background layer pastes as normal unlocked layer (no is_background or Background locks).
        content.update(cx, |app, cx| {
            app.activate_document(&source_doc, cx).unwrap();
            app.project_layers_with_selection(Some(&bg_id), cx);
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);
            app.activate_document(&target_doc, cx).unwrap();
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        {
            let pasted_bg_id = content
                .read(cx)
                .state_for_test()
                .read(cx)
                .paint_target_core_id
                .clone()
                .expect("pasted Background is selected");
            let target = content
                .read(cx)
                .sessions
                .get(&target_doc)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            let pasted_bg = target
                .layers
                .iter()
                .find(|layer| layer.id == pasted_bg_id)
                .expect("pasted Background exists");
            assert_eq!(pasted_bg.name, "Background");
            assert_eq!(pasted_bg.is_background, None);
            assert!(!pasted_bg.locked);
            assert_eq!(pasted_bg.lock_position, None);
            assert_eq!(pasted_bg.lock_rotation, None);
        }

        // 3. Multi-layer copy (Text + Shape + Raster) preserves stack order, parametric params, 1 atomic undo/redo.
        content.update(cx, |app, cx| {
            app.activate_document(&source_doc, cx).unwrap();
            app.project_layers_with_selections(
                &[text_id.clone(), shape_id.clone(), raster_id.clone()],
                cx,
            );
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);
            app.activate_document(&target_doc, cx).unwrap();
            let top_target_id = app.active_core_layer_ids_for_test()[0].clone();
            app.project_layers_with_selection(Some(&top_target_id), cx);
        });
        let target_layers_before = content.read(cx).active_core_layer_count_for_test().unwrap();
        let target_cursor_before = history_cursor(&content, cx);
        content.update(cx, |app, cx| {
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        assert_eq!(
            history_cursor(&content, cx),
            target_cursor_before + 1,
            "multi-layer paste commits in 1 atomic undo entry"
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            target_layers_before + 3
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .len(),
            3,
            "all 3 newly pasted layers are selected"
        );
        let pasted_text_id = {
            let target = content
                .read(cx)
                .sessions
                .get(&target_doc)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            assert_eq!(target.layers[0].layer_type, LayerType::Text);
            assert_eq!(target.layers[0].text_data.as_ref(), Some(&text_data));
            assert_eq!(target.layers[1].layer_type, LayerType::Shape);
            assert_eq!(target.layers[1].shape_params.as_ref(), Some(&shape_params));
            assert_eq!(target.layers[2].layer_type, LayerType::Raster);
            target.layers[0].id.clone()
        };

        // Text layer remains parametric and re-editable in the target document.
        content.update(cx, |app, cx| {
            let mut updated = text_data.clone();
            updated.content = "Edited After Paste".to_string();
            app.apply_core_command(
                &target_doc,
                Command::SetLayerParams {
                    id: pasted_text_id.clone(),
                    shape_params: None,
                    text_data: Some(updated),
                    name: None,
                },
                true,
                cx,
            )
            .expect("pasted text layer stays re-editable");
            app.step_history(true, cx).expect("undo text edit");
            app.step_history(true, cx)
                .expect("single undo removes all 3 pasted layers");
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            target_layers_before,
            "single undo removes every layer from multi-layer paste"
        );
        content.update(cx, |app, cx| {
            app.step_history(false, cx)
                .expect("single redo restores all 3 pasted layers");
        });
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            target_layers_before + 3,
            "single redo restores every layer from multi-layer paste"
        );

        // Source document stays completely untouched.
        let source_layers_after = content
            .read(cx)
            .sessions
            .get(&source_doc)
            .unwrap()
            .loaded_document()
            .content_snapshot()
            .to_ptz_content()
            .layers;
        assert_eq!(source_layers_after, source_layers_before);

        // Locked non-Background layer copy preserves its lock.
        content.update(cx, |app, cx| {
            app.activate_document(&source_doc, cx).unwrap();
            app.apply_core_command(
                &source_doc,
                Command::SetLocked {
                    id: raster_id.clone(),
                    kind: LockKind::Base,
                    locked: true,
                },
                true,
                cx,
            )
            .unwrap();
            app.project_layers_with_selection(Some(&raster_id), cx);
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);
            app.activate_document(&target_doc, cx).unwrap();
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        assert!(
            content
                .read(cx)
                .sessions
                .get(&target_doc)
                .unwrap()
                .loaded_document()
                .content_snapshot()
                .layers[0]
                .locked,
            "copying a locked non-Background layer preserves its lock"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn out_of_bounds_layer_paste_recenters_into_smaller_canvas(cx: &mut gpui_kit::TestAppContext) {
    use photrez_core::document::content::{BlendMode, LayerType, Transform2D};
    use photrez_core::protocol::Command;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(1000, 1000, cx).expect("large doc");
        });
        let large_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("large doc id");
        content.update(cx, |app, cx| {
            app.seed_layer(&large_doc, "far-layer", 40, 20, vec![255; 40 * 20 * 4])
                .expect("seed far layer");
            app.apply_core_command(
                &large_doc,
                Command::AddLayerWithState {
                    id: "far-layer".to_string(),
                    name: "Far".to_string(),
                    width: 40.0,
                    height: 20.0,
                    index: 0,
                    transform: Transform2D {
                        x: 800.0,
                        y: 700.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                    basic_adjustment: None,
                    lock_transparency: None,
                    lock_position: None,
                    lock_rotation: None,
                    mask: None,
                    clipping_mask: None,
                },
                true,
                cx,
            )
            .expect("add far layer");
            app.project_layers_with_selection(Some("far-layer"), cx);
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);
            app.create_document(100, 80, cx).expect("small doc");
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        let small_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("small doc id");
        let pasted = content
            .read(cx)
            .sessions
            .get(&small_doc)
            .unwrap()
            .loaded_document()
            .content_snapshot()
            .layers[0]
            .as_ref()
            .clone();
        assert_eq!(pasted.transform.x, 30.0, "(100 - 40) / 2");
        assert_eq!(pasted.transform.y, 30.0, "(80 - 20) / 2");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn layer_cut_without_selection_removes_unlocked_layer_and_refuses_background_or_locked(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("blank doc");
        });
        let doc_id = content
            .read(cx)
            .active_document_id_for_test()
            .expect("doc id");

        // Sole Background layer: cut_enabled is false, cut_selected_layers refuses cleanly.
        assert!(!content.update(cx, |app, cx| app.cut_enabled(cx)));
        let bg_refusal = content.update(cx, |app, cx| app.cut_selected_layers(cx));
        assert!(bg_refusal.is_err(), "sole Background must refuse cut");
        assert!(content.read(cx).layer_clipboard_for_test().is_none());
        assert_eq!(content.read(cx).active_core_layer_count_for_test(), Some(1));

        // Add an unlocked layer, lock it -> cut refuses cleanly.
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
        });
        let top_id = content.read(cx).active_core_layer_ids_for_test()[0].clone();
        content.update(cx, |app, cx| {
            app.toggle_layer_locked(top_id.clone(), cx);
        });
        assert!(!content.update(cx, |app, cx| app.cut_enabled(cx)));
        let locked_refusal = content.update(cx, |app, cx| app.cut_selected_layers(cx));
        assert!(locked_refusal.is_err(), "locked layer must refuse cut");
        assert_eq!(content.read(cx).active_core_layer_count_for_test(), Some(2));

        // Unlock -> cut copies & deletes in 1 atomic undo step; undo restores it.
        content.update(cx, |app, cx| {
            app.toggle_layer_locked(top_id.clone(), cx);
        });
        assert!(content.update(cx, |app, cx| app.cut_enabled(cx)));
        let cursor_before = history_cursor(&content, cx);
        content.update(cx, |app, cx| {
            app.cut_selection_action(&crate::app::CutSelectionAction, cx);
        });
        assert_eq!(history_cursor(&content, cx), cursor_before + 1);
        assert_eq!(content.read(cx).active_core_layer_count_for_test(), Some(1));
        assert_eq!(
            content
                .read(cx)
                .layer_clipboard_for_test()
                .map(|layers| layers.len()),
            Some(1)
        );
        let (labels, _) = history_rows(&content, cx);
        assert_eq!(labels.last().map(String::as_str), Some("Cut"));

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo cut");
        });
        assert_eq!(
            content
                .read(cx)
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot()
                .layers
                .len(),
            2,
            "undo restores the cut layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_raster_paste_after_target_undo_preserves_every_pixel_store(
    cx: &mut gpui_kit::TestAppContext,
) {
    use photrez_core::document::content::LayerType;
    use photrez_core::protocol::Command;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(32, 32, cx).expect("source doc");
        });
        let source_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("source doc id");
        content.update(cx, |app, cx| {
            app.seed_layer(&source_doc, "r1", 4, 4, [11u8, 22, 33, 255].repeat(16))
                .expect("seed r1");
            app.apply_core_command(
                &source_doc,
                Command::AddLayer {
                    id: "r1".to_string(),
                    name: "R1".to_string(),
                    width: 4.0,
                    height: 4.0,
                    index: 0,
                    x: Some(0.0),
                    y: Some(0.0),
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                true,
                cx,
            )
            .expect("add r1");
            app.seed_layer(&source_doc, "r2", 4, 4, [44u8, 55, 66, 255].repeat(16))
                .expect("seed r2");
            app.apply_core_command(
                &source_doc,
                Command::AddLayer {
                    id: "r2".to_string(),
                    name: "R2".to_string(),
                    width: 4.0,
                    height: 4.0,
                    index: 0,
                    x: Some(2.0),
                    y: Some(2.0),
                    layer_type: Some(LayerType::Raster),
                    shape_params: None,
                    text_data: None,
                },
                true,
                cx,
            )
            .expect("add r2");
            app.project_layers_with_selections(&["r2".to_string(), "r1".to_string()], cx);
            app.copy_selection_action(&crate::app::CopySelectionAction, cx);

            app.create_document(32, 32, cx).expect("target doc");
            app.add_empty_layer(cx);
            app.step_history(true, cx)
                .expect("undo leaves a redo branch so the next edit prunes history");
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        let target_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("target doc id");
        let loaded = content
            .read(cx)
            .sessions
            .get(&target_doc)
            .expect("target session")
            .loaded_document();
        let snap = loaded.content_snapshot();
        assert_eq!(snap.layers.len(), 3);
        let first_pixels = loaded
            .document
            .get_layer(&snap.layers[0].id)
            .expect("first pasted raster keeps pixel store")
            .to_row_major();
        let second_pixels = loaded
            .document
            .get_layer(&snap.layers[1].id)
            .expect("second pasted raster keeps pixel store after redo GC")
            .to_row_major();
        assert_eq!(&first_pixels[0..4], &[44, 55, 66, 255]);
        assert_eq!(&second_pixels[0..4], &[11, 22, 33, 255]);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn layer_copy_captures_active_text_edit_draft_without_mutating_source(
    cx: &mut gpui_kit::TestAppContext,
) {
    use photrez_core::document::content::LayerType;
    use photrez_core::document::layer_params::{
        TextAlign, TextBoxMode, TextData, TextFontStyle, TextStroke,
    };
    use photrez_core::protocol::Command;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(120, 80, cx).expect("source doc");
        });
        let source_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("source doc id");
        let committed_text = TextData {
            content: "Initial".to_string(),
            font_family: "Inter".to_string(),
            font_size: 20.0,
            font_weight: 400.0,
            font_style: TextFontStyle::Normal,
            underline: Some(false),
            strikethrough: Some(false),
            uppercase: Some(false),
            color: "#ffffff".to_string(),
            align: TextAlign::Left,
            line_height: 1.2,
            letter_spacing: 0.0,
            box_mode: TextBoxMode::Point,
            box_width: 0.0,
            box_height: 0.0,
            stroke: TextStroke::default(),
        };
        content.update(cx, |app, cx| {
            app.apply_core_command(
                &source_doc,
                Command::AddLayer {
                    id: "txt-draft".to_string(),
                    name: "Initial".to_string(),
                    width: 60.0,
                    height: 24.0,
                    index: 0,
                    x: Some(10.0),
                    y: Some(10.0),
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(committed_text.clone()),
                },
                true,
                cx,
            )
            .expect("add text layer");
            app.project_layers_with_selection(Some("txt-draft"), cx);
            app.begin_text_edit_existing(
                "txt-draft".to_string(),
                10.0,
                10.0,
                committed_text.clone(),
                cx,
            );
            app.state.update(cx, |state, _| {
                if let Some(session) = state.text_edit.as_mut() {
                    session.content = "Draft Live".to_string();
                }
            });
        });
        let source_cursor = history_cursor(&content, cx);
        content.update(cx, |app, cx| {
            app.copy_selected_layers_action(cx);
        });
        assert_eq!(
            history_cursor(&content, cx),
            source_cursor,
            "copying an active text draft must not add source history"
        );
        let source_committed = content
            .read(cx)
            .sessions
            .get(&source_doc)
            .unwrap()
            .loaded_document()
            .content_snapshot()
            .layers[0]
            .text_data
            .as_ref()
            .map(|data| data.content.clone());
        assert_eq!(source_committed.as_deref(), Some("Initial"));

        content.update(cx, |app, cx| {
            app.create_document(120, 80, cx).expect("target doc");
            app.paste_selection_action(&crate::app::PasteSelectionAction, cx);
        });
        let target_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("target doc id");
        let pasted_text = content
            .read(cx)
            .sessions
            .get(&target_doc)
            .unwrap()
            .loaded_document()
            .content_snapshot()
            .layers[0]
            .text_data
            .as_ref()
            .map(|data| data.content.clone());
        assert_eq!(pasted_text.as_deref(), Some("Draft Live"));
    })
    .expect("test window remains open");
}
