use super::*;
use crate::state::{ColorTarget, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};

fn history_count(content: &Entity<App>, cx: &gpui_kit::App) -> usize {
    content.read(cx).state_for_test().read(cx).history.len()
}

#[gpui_kit::test]
fn brush_on_adjusted_layer_prompts_bake_or_wysiwyg_paint_as_is(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
            app.set_selected_adjustment(0, 60.0, cx)
                .expect("brightness +60");
            app.select_canvas_tool(ToolId::Brush, cx);
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [200, 80, 40, 255];
                state.brush.size = 20.0;
                state.brush.hardness = 1.0;
                state.brush.opacity = 1.0;
                state.brush.flow = 1.0;
            });
        });
        window.render_frame(cx);

        let before_history = history_count(&content, cx);
        let bounds = content.read(cx).canvas_bounds.get().expect("canvas bounds");
        let center = point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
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
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::PaintAdjustmentPrompt),
            "first brush stroke on an adjusted layer must open the adjustment confirmation dialog"
        );
        assert_eq!(
            history_count(&content, cx),
            before_history,
            "opening the adjustment prompt must not commit a brush stroke"
        );

        // Choose Paint as-is: next stroke proceeds without re-prompting and uses WYSIWYG inverse color.
        content.update(cx, |app, cx| {
            app.confirm_paint_adjustment_as_is(cx);
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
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
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "remembered Paint as-is must not re-prompt for the same adjustment"
        );
        assert_eq!(
            history_count(&content, cx),
            before_history + 1,
            "stroke after Paint as-is must commit normally"
        );

        // Change adjustment -> prompts again; Apply & Paint bakes adjustment cleanly.
        content.update(cx, |app, cx| {
            app.set_selected_adjustment(0, 30.0, cx)
                .expect("brightness +30");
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
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::PaintAdjustmentPrompt),
            "changed adjustment must prompt again"
        );
        content.update(cx, |app, cx| {
            app.confirm_paint_adjustment_apply(cx);
        });
        window.render_frame(cx);
        let baked_adj = content.update(cx, |app, cx| {
            app.selected_layer(cx).unwrap().1.basic_adjustment
        });
        assert!(
            baked_adj.is_none(),
            "Apply & Paint must bake and clear the live adjustment"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn paint_on_visible_unlocked_text_or_shape_prompts_rasterize_and_respects_locks(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
            let doc_id = app.active_doc_id().unwrap();
            let id = app.next_unused_layer_id(&doc_id).unwrap();
            let data = photrez_core::document::layer_params::TextData {
                content: "Hi".to_string(),
                ..Default::default()
            };
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::AddLayer {
                    id: id.clone(),
                    name: "Hi".to_string(),
                    width: 40.0,
                    height: 20.0,
                    index: 0,
                    x: Some(10.0),
                    y: Some(10.0),
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(data),
                },
                true,
                cx,
            )
            .unwrap();
            app.project_layers_with_selection(Some(&id), cx);
            app.select_canvas_tool(ToolId::Brush, cx);
        });
        window.render_frame(cx);

        // Visible & unlocked text layer: brush down must open rasterize confirmation dialog.
        let bounds = content.read(cx).canvas_bounds.get().expect("canvas bounds");
        let center = point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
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
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: center,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::RasterizeLayerPrompt),
            "painting on a visible unlocked text layer must open the rasterize confirmation dialog"
        );

        // Cancel dialog, lock the text layer, and verify brush does NOT open dialog.
        content.update(cx, |app, cx| {
            app.close_active_dialog(cx);
            let (_, layer) = app.selected_layer(cx).unwrap();
            app.toggle_layer_locked(layer.id, cx);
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
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "locked text layer must be rejected directly without opening the rasterize prompt"
        );

        // Unlock and confirm Rasterize: converts text layer to Raster in 1 history step.
        let before_rasterize_history = history_count(&content, cx);
        content.update(cx, |app, cx| {
            let (_, layer) = app.selected_layer(cx).unwrap();
            app.toggle_layer_locked(layer.id, cx);
        });
        window.render_frame(cx);
        let after_unlock_history = history_count(&content, cx);
        assert_eq!(after_unlock_history, before_rasterize_history + 1);
        content.update(cx, |app, cx| {
            app.fill_foreground_action(&FillForegroundAction, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::RasterizeLayerPrompt),
            "Fill FG on visible unlocked text layer must also open the rasterize prompt"
        );
        content.update(cx, |app, cx| {
            app.confirm_rasterize_prompt(cx);
        });
        window.render_frame(cx);
        assert_eq!(
            content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.layer_type),
            LayerType::Raster,
            "confirming Rasterize must convert the layer to Raster"
        );
        assert_eq!(
            history_count(&content, cx),
            after_unlock_history + 1,
            "rasterizing via prompt must record 1 history entry"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn color_picker_live_canvas_preview_for_shape_and_text_with_clean_cancel_and_one_step_ok(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(64, 64, cx).expect("blank document");
            let doc_id = app.active_doc_id().unwrap();
            let id = app.next_unused_layer_id(&doc_id).unwrap();
            let mut params = photrez_core::document::layer_params::ShapeParams {
                width: 40.0,
                height: 40.0,
                ..Default::default()
            };
            params.fill.kind = photrez_core::document::content::ShapeFillKind::Solid;
            params.fill.color = "#0000ff".to_string();
            params.stroke.enabled = false;
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::AddLayerWithState {
                    id: id.clone(),
                    name: "Shape".to_string(),
                    width: 40.0,
                    height: 40.0,
                    index: 0,
                    transform: photrez_core::document::content::Transform2D {
                        x: 10.0,
                        y: 10.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation: 0.0,
                        flip_h: false,
                        flip_v: false,
                    },
                    opacity: 1.0,
                    blend_mode: photrez_core::document::content::BlendMode::Normal,
                    visible: true,
                    locked: false,
                    layer_type: Some(LayerType::Shape),
                    shape_params: Some(params),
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
            .unwrap();
            app.project_layers_with_selection(Some(&id), cx);
        });
        window.render_frame(cx);

        let before_history = history_count(&content, cx);
        let before_pushes = content.read(cx).preview_pushes.get();

        // Open ColorPicker for ShapeFill and change color via HEX edit: must push live preview with 0 history entries.
        content.update(cx, |app, cx| {
            app.open_color_picker(ColorTarget::ShapeFill, window, cx);
            app.sample_color_picker_pixel([255, 0, 0, 255], cx);
        });
        window.render_frame(cx);

        assert_eq!(
            history_count(&content, cx),
            before_history,
            "live color picker preview must write 0 core history entries"
        );
        assert!(
            content.read(cx).preview_pushes.get() > before_pushes,
            "changing ShapeFill color in Color Picker must push a live canvas preview"
        );

        // Cancel restores original color with 0 history entries.
        content.update(cx, |app, cx| {
            app.close_color_picker(false, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            history_count(&content, cx),
            before_history,
            "canceling Color Picker must record 0 history entries"
        );

        // Re-open, sample red, and click OK: commits exactly 1 history entry.
        content.update(cx, |app, cx| {
            app.open_color_picker(ColorTarget::ShapeFill, window, cx);
            app.sample_color_picker_pixel([255, 0, 0, 255], cx);
            app.commit_color_picker(window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            history_count(&content, cx),
            before_history + 1,
            "committing Color Picker OK must record exactly 1 history entry"
        );
        let fill_hex = content.update(cx, |app, cx| {
            app.selected_layer(cx)
                .unwrap()
                .1
                .shape_params
                .unwrap()
                .fill
                .color
        });
        assert_eq!(fill_hex.to_lowercase(), "#ff0000");
    })
    .expect("window remains open");
}
