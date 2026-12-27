use super::*;
use crate::state::{DialogId, SaveProgressPhase, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point, px,
};

#[gpui_kit::test]
fn constrain_ratio_single_and_group_resize_match_aspect_lock(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Move;
                state.show_transform_controls = true;
                state.constrain_ratio = true;
            });
        });
        window.render_frame(cx);

        // Single-layer resize with constrain_ratio=true and shift=false must keep aspect.
        let (sx_keep, sy_keep) = content.update(cx, |app, cx| {
            assert!(app.begin_transform_drag((2.0, 1.0), 1.0, cx));
            app.update_transform_drag((4.0, 1.0), (4.0, 1.0), false, false, true, cx);
            let drag = app.transform_drag_for_test().expect("single drag active");
            let ratio = (drag.preview.scale_x, drag.preview.scale_y);
            app.finish_transform_drag(cx);
            ratio
        });
        assert!(
            (sx_keep - sy_keep).abs() < 1e-6,
            "constrain_ratio=true without Shift must keep aspect ratio: sx={sx_keep}, sy={sy_keep}"
        );

        // Single-layer resize with constrain_ratio=true and shift=true must break aspect.
        let (sx_free, sy_free) = content.update(cx, |app, cx| {
            let doc_id = app.active_document.as_ref().unwrap().doc_id.clone();
            let layer_id = app.selected_core_ids(cx)[0].clone();
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::TransformLayer {
                    id: layer_id,
                    transform: photrez_core::protocol::TransformPatch {
                        x: 0.0,
                        y: 0.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: Some(false),
                        flip_v: Some(false),
                    },
                },
                true,
                cx,
            )
            .expect("reset transform");
            assert!(app.begin_transform_drag((2.0, 1.0), 1.0, cx));
            app.update_transform_drag((4.0, 1.0), (4.0, 1.0), true, false, true, cx);
            let drag = app.transform_drag_for_test().expect("single drag active");
            let ratio = (drag.preview.scale_x, drag.preview.scale_y);
            app.finish_transform_drag(cx);
            ratio
        });
        assert!(
            (sx_free - sy_free).abs() > 0.2,
            "constrain_ratio=true with Shift must allow free aspect: sx={sx_free}, sy={sy_free}"
        );

        // Group resize with constrain_ratio=false and shift=false must allow free aspect.
        let (gsx, gsy) = content.update(cx, |app, cx| {
            let state = app.state_for_test().clone();
            let ids: Vec<u64> = state.read(cx).layers.iter().take(2).map(|row| row.id).collect();
            state.update(cx, |state, _| {
                state.selected_layers = ids.clone();
                state.selected_layer = ids[0];
                state.constrain_ratio = false;
            });
            let (_, _, gw, gh) = app.group_frame_for_test(cx).expect("group bounds");
            assert!(app.begin_transform_drag((gw, gh), 1.0, cx));
            app.update_transform_drag(
                (gw + 2.0, gh),
                ((gw + 2.0) as f32, gh as f32),
                false,
                false,
                true,
                cx,
            );
            app.finish_transform_drag(cx);
            let (_, layer) = app.selected_layer_for_cursor(cx).expect("selected member");
            (layer.transform.scale_x, layer.transform.scale_y)
        });
        assert!(
            (gsx - gsy).abs() > 0.2,
            "group resize with constrain_ratio=false and Shift=false must be free: sx={gsx}, sy={gsy}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_copies_and_scale_num_fields_accept_full_parity_ranges(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        content.update(cx, |app, cx| {
            app.begin_num_field("print-copies", 1.0, window, cx);
            app.state_for_test().update(cx, |state, _| {
                if let Some(field) = state.num_field.as_mut() {
                    field.edit.set_text_end("250");
                    field.dirty = true;
                }
            });
            app.commit_num_field(cx);
            app.begin_num_field("print-scale", 100.0, window, cx);
            app.state_for_test().update(cx, |state, _| {
                if let Some(field) = state.num_field.as_mut() {
                    field.edit.set_text_end("600");
                    field.dirty = true;
                }
            });
            app.commit_num_field(cx);
        });
        let (copies, scale) = {
            let state = content.read(cx).state_for_test().read(cx);
            (state.print.copies, state.print.scale_percent)
        };
        assert_eq!(copies, 250, "print-copies must allow values up to 999");
        assert_eq!(scale, 600, "print-scale must allow values up to 1000");

        content.update(cx, |app, cx| {
            app.begin_print_size_field("print-width", (10.0, 10.0), 10.0, window, cx);
            app.state_for_test().update(cx, |state, _| {
                if let Some(field) = state.num_field.as_mut() {
                    field.edit.set_text_end("60");
                    field.dirty = true;
                }
            });
            app.commit_num_field(cx);
        });
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_percent,
            600,
            "set_print_size must allow scale up to 1000%"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_scale_to_fit_seeds_displayed_scale_and_preview_drag_captures_outside_column(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.scale_percent = 100;
                state.print.scale_to_fit = true;
            });
        });
        window.render_frame(cx);
        window.click("print-scale", cx);
        window.render_frame(cx);
        let seeded = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .num_field
            .as_ref()
            .map(|field| field.edit.text.clone())
            .expect("print-scale num field opens");
        assert_ne!(
            seeded, "100",
            "opening print-scale while Scale to Fit is active must seed displayed_scale, not stale 100"
        );
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                if let Some(field) = state.num_field.as_mut() {
                    field.edit.set_text_end("");
                    field.dirty = true;
                    field.applied_live = true;
                }
            });
            app.commit_num_field(cx);
        });
        assert!(
            content.read(cx).state_for_test().read(cx).print.scale_to_fit,
            "cancelling an empty print-scale edit must preserve Scale to Fit"
        );
        window.render_frame(cx);

        let doc_bounds = window.find("print-preview-doc").bounds();
        let start = doc_bounds.center();
        let outside_column = point(px(f32::from(start.x) + 500.0), start.y);
        let left_before = content.read(cx).state_for_test().read(cx).print.left_offset_mm;
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: outside_column,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: outside_column,
                ..Default::default()
            }),
            cx,
        );
        let state = content.read(cx).state_for_test().read(cx);
        assert!(
            !state.print.center_on_page && (state.print.left_offset_mm - left_before).abs() > 1.0,
            "dragging print preview outside the left column must keep updating offset via pointer capture"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn drag_outside_page_updates_selection_and_gradient_and_crop_drag_tracks_edge_scroll(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Selection;
            });
        });
        window.render_frame(cx);
        let bounds = window.find("canvas-hitbox").bounds();
        let center = bounds.center();
        let far_outside = point(
            px(f32::from(bounds.origin.x) + f32::from(bounds.size.width) - 2.0),
            px(f32::from(bounds.origin.y) + f32::from(bounds.size.height) - 2.0),
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: far_outside,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let preview = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .selection_drag
            .expect("selection preview must update even when pointer moves outside the page");
        assert!(
            preview.rect[0] >= 0.0
                && preview.rect[1] >= 0.0
                && preview.rect[0] + preview.rect[2] <= 2.0 + 1e-6
                && preview.rect[1] + preview.rect[3] <= 1.0 + 1e-6,
            "selection drag outside page must clamp to document bounds: {:?}",
            preview.rect
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: far_outside,
                ..Default::default()
            }),
            cx,
        );

        // Crop drag near viewport edge must arm edge auto-scroll.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Crop;
                state.crop.rect = Some([0.0, 0.0, 2.0, 1.0]);
            });
        });
        window.render_frame(cx);
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: far_outside,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content.read(cx).edge_scroll_active,
            "crop_drag near viewport edge must start edge auto-scroll"
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: far_outside,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_layer_delete_skips_hidden_layers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            let doc_id = app.active_document.as_ref().unwrap().doc_id.clone();
            let top_id = app.selected_core_ids(cx)[0].clone();
            // Fill the top layer with solid red, then hide it.
            app.sessions
                .get_mut(&doc_id)
                .unwrap()
                .loaded_document_mut()
                .document
                .write_region(&top_id, 0, 0, 2, 1, vec![255, 0, 0, 255, 255, 0, 0, 255])
                .expect("seed top layer pixels");
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::SetVisible {
                    id: top_id.clone(),
                    visible: false,
                },
                true,
                cx,
            )
            .expect("hide top layer");
            // Select both the hidden top layer and the visible Background, then Select All + Delete.
            let all_rows: Vec<u64> = app
                .state_for_test()
                .read(cx)
                .layers
                .iter()
                .map(|row| row.id)
                .collect();
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = all_rows.clone();
                state.selected_layer = all_rows[0];
            });
            app.select_all(cx).expect("select all");
            app.delete_selection(cx).expect("delete visible layer");

            let top_pixels = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .get_layer(&top_id)
                .unwrap()
                .to_row_major();
            assert_eq!(
                &top_pixels[0..4],
                &[255, 0, 0, 255],
                "multi-layer Delete must never clear pixels on a hidden layer"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn ctrl_t_and_ctrl_shift_t_do_not_pierce_text_edit_rename_or_modal(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Brush;
                state.chrome_visible = true;
                state.open_dialog(DialogId::Print);
            });
        });
        window.render_frame(cx);
        window.press("ctrl-t", cx);
        window.press("ctrl-shift-t", cx);
        let (tool, chrome_visible) = {
            let state = content.read(cx).state_for_test().read(cx);
            (state.active_tool, state.chrome_visible)
        };
        assert_eq!(tool, ToolId::Brush, "Ctrl+T must not pierce modal dialogs");
        assert!(chrome_visible, "Ctrl+Shift+T must not pierce modal dialogs");

        // Inline layer rename must also block Ctrl+T and Ctrl+Shift+T.
        content.update(cx, |app, cx| {
            let core_id = app.selected_core_ids(cx)[0].clone();
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = None;
            });
            app.begin_rename_layer(core_id, window, cx);
        });
        window.render_frame(cx);
        window.press("ctrl-t", cx);
        window.press("ctrl-shift-t", cx);
        let (tool, chrome_visible) = {
            let state = content.read(cx).state_for_test().read(cx);
            (state.active_tool, state.chrome_visible)
        };
        assert_eq!(tool, ToolId::Brush, "Ctrl+T must not pierce inline rename");
        assert!(chrome_visible, "Ctrl+Shift+T must not pierce inline rename");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn modern_crop_rotated_nudge_and_ctrl_0_recenter_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Crop;
                state.crop.interaction = crate::crop_geometry::CropInteraction::Modern;
                state.crop.rect = Some([20.0, 30.0, 2.0, 1.0]);
                state.crop.rotation = 30.0;
                state.crop.offset = (0.0, 0.0);
            });
            app.nudge_crop_right(&crate::app::crop::NudgeCropRight, cx);
        });
        let offset = content.read(cx).state_for_test().read(cx).crop.offset;
        let expected = crate::crop_geometry::inverse_rotate_delta((1.0, 0.0), 30.0);
        assert!(
            (offset.0 - expected.0).abs() < 1e-6 && (offset.1 - expected.1).abs() < 1e-6,
            "Modern Crop arrow nudge must apply inverse_rotate_delta: got={offset:?}, expected={expected:?}"
        );

        // Reset offset to (0, 0) while crop.rect is still off-center; Ctrl+0 must recenter rect.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.crop.offset = (0.0, 0.0);
                state.crop.rect = Some([50.0, 60.0, 2.0, 1.0]);
            });
            app.fit_to_screen(cx);
        });
        window.render_frame(cx);
        let rect = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .crop
            .rect
            .expect("crop rect stays present");
        assert!(
            (rect[0] - 0.0).abs() <= 1.0 && (rect[1] - 0.0).abs() <= 1.0,
            "Ctrl+0 in Modern Crop must recenter crop.rect around the fitted document center: {rect:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn double_ctrl_s_while_save_in_flight_is_ignored(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.save_progress.phase = SaveProgressPhase::Encoding;
                state.save_progress.label = "Saving...".to_string();
            });
            app.save_document_as_action(&SaveDocumentAs, cx);
        });
    })
    .expect("test window remains open");
    assert!(
        !cx.did_prompt_for_new_path(),
        "Save As must be ignored while an async save is already Encoding/Writing"
    );
}

#[gpui_kit::test]
fn flush_autosaves_for_quit_cancels_active_token_and_layer_delete_menu_matches_rules(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let cancel_slot = crate::state::CancelSlot::new();
        let cancel_flag = cancel_slot.flag();
        content.update(cx, |app, cx| {
            app.autosave_in_flight = true;
            app.autosave_cancel = Some(cancel_slot.clone());
            app.state_for_test().update(cx, |state, _| {
                state.autosave_cancel = Some(cancel_slot.clone());
            });
            app.flush_autosaves_for_quit(directory.path());
        });
        assert!(
            cancel_flag.load(std::sync::atomic::Ordering::Acquire),
            "flush_autosaves_for_quit must cancel the active autosave token"
        );

        // Add a second layer; selecting all non-Background layers must disable Delete Layer.
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            let all_rows: Vec<u64> = app
                .state_for_test()
                .read(cx)
                .layers
                .iter()
                .map(|row| row.id)
                .collect();
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = all_rows.clone();
                state.selected_layer = all_rows[0];
                state.open_menu = Some(crate::state::MenuId::Layer);
            });
        });
        window.render_frame(cx);
        window.click("menu-layer-delete", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.open_menu,
            Some(crate::state::MenuId::Layer),
            "disabled Layer > Delete Layer must leave the menu open when deleting would leave 0 layers"
        );
        assert_eq!(
            state.layers.len(),
            2,
            "disabled Layer > Delete Layer must not delete any layer"
        );

        // Mark bottom layer as Background and select only it -> Delete Layer must stay disabled.
        content.update(cx, |app, cx| {
            let doc_id = app.active_document.as_ref().unwrap().doc_id.clone();
            let bg_core_id = app
                .state_for_test()
                .read(cx)
                .layers
                .last()
                .and_then(|row| row.core_id.clone())
                .expect("bottom layer core id");
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::SetBackgroundFlag { id: bg_core_id },
                true,
                cx,
            )
            .expect("mark bottom layer as Background");
            let bg_row = app.state_for_test().read(cx).layers.last().unwrap().id;
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = vec![bg_row];
                state.selected_layer = bg_row;
                state.open_menu = Some(crate::state::MenuId::Layer);
            });
        });
        window.render_frame(cx);
        window.click("menu-layer-delete", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.open_menu,
            Some(crate::state::MenuId::Layer),
            "disabled Layer > Delete Layer must leave the menu open when only Background is selected"
        );
        assert_eq!(state.layers.len(), 2);
    })
    .expect("test window remains open");
}
