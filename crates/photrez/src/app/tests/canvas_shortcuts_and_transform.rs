use super::*;
use crate::app::crop::NudgeCropRight;
use crate::state::{DialogId, SliderTarget, ToolId};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point, px,
};

fn history_count(content: &Entity<App>, cx: &gpui_kit::App) -> usize {
    content.read(cx).state_for_test().read(cx).history.len()
}

#[gpui_kit::test]
fn canvas_shortcuts_work_when_slider_or_panel_focused_and_respect_isolation(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Brush;
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
            app.set_selected_layer_opacity(0.5, cx).unwrap();
        });
        window.render_frame(cx);

        // Focus a mounted slider: tool shortcuts must still work, while arrow keys stay on the slider.
        let slider_focus = content.read(cx).state_for_test().read(cx).focus.sliders
            [SliderTarget::LayerOpacity.index()]
        .clone();
        window.focus(&slider_focus, cx);
        window.render_frame(cx);

        let before_opacity = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.opacity);
        window.press("right", cx);
        window.render_frame(cx);
        let after_opacity = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.opacity);
        assert!(
            after_opacity > before_opacity,
            "arrow key on focused slider must adjust slider value: {before_opacity} -> {after_opacity}"
        );

        window.press("v", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Move,
            "tool shortcut 'v' must work when focus is on an option-bar slider"
        );

        // Focus LayersPanel tab: tool shortcut 'b' must still work.
        let layers_focus = content.read(cx).layers_tab_focus.clone();
        window.focus(&layers_focus, cx);
        window.render_frame(cx);
        window.press("b", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Brush,
            "tool shortcut 'b' must work when focus is in LayersPanel"
        );

        // Modal dialog blocks canvas tool shortcuts.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(DialogId::NewDocument);
            });
        });
        window.render_frame(cx);
        window.press("v", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Brush,
            "modal dialog must block canvas tool shortcuts"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn layer_shortcuts_opacity_reorder_and_flip(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("blank document");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
        });
        window.render_frame(cx);
        let canvas_focus = content.read(cx).canvas_focus_handle.clone();
        window.focus(&canvas_focus, cx);
        window.render_frame(cx);

        // Digit '5' -> 50% opacity; digit '0' -> 100% opacity.
        window.press("5", cx);
        window.render_frame(cx);
        let opacity_50 = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.opacity);
        assert!(
            (opacity_50 - 0.5).abs() < 1e-6,
            "digit '5' must set opacity to 0.5, got {opacity_50}"
        );

        window.press("0", cx);
        window.render_frame(cx);
        let opacity_100 = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.opacity);
        assert!(
            (opacity_100 - 1.0).abs() < 1e-6,
            "digit '0' must set opacity to 1.0, got {opacity_100}"
        );

        let active_id = content.update(cx, |app, cx| app.selected_layer(cx).unwrap().1.id);
        let idx_of = |app: &App, id: &str| {
            let doc_id = app.active_document.as_ref().unwrap().doc_id.clone();
            app.sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot()
                .layers
                .iter()
                .position(|l| l.id == id)
                .unwrap()
        };
        assert_eq!(idx_of(content.read(cx), &active_id), 0);

        let down_chord = if cfg!(target_os = "macos") {
            "cmd-["
        } else {
            "ctrl-["
        };
        let up_chord = if cfg!(target_os = "macos") {
            "cmd-]"
        } else {
            "ctrl-]"
        };
        let bottom_chord = if cfg!(target_os = "macos") {
            "cmd-shift-["
        } else {
            "ctrl-shift-["
        };
        let top_chord = if cfg!(target_os = "macos") {
            "cmd-shift-]"
        } else {
            "ctrl-shift-]"
        };
        let flip_h_chord = if cfg!(target_os = "macos") {
            "cmd-g"
        } else {
            "ctrl-g"
        };
        let flip_v_chord = if cfg!(target_os = "macos") {
            "cmd-shift-g"
        } else {
            "ctrl-shift-g"
        };

        window.press(down_chord, cx);
        window.render_frame(cx);
        assert_eq!(
            idx_of(content.read(cx), &active_id),
            1,
            "secondary-[ must move layer down 1 step"
        );

        window.press(bottom_chord, cx);
        window.render_frame(cx);
        let after_bottom = idx_of(content.read(cx), &active_id);
        let layer_count = content.read(cx).state_for_test().read(cx).layers.len();
        assert_eq!(
            after_bottom,
            layer_count - 2,
            "secondary-shift-[ must move layer just above Background"
        );

        window.press(top_chord, cx);
        window.render_frame(cx);
        assert_eq!(
            idx_of(content.read(cx), &active_id),
            0,
            "secondary-shift-] must move layer to top"
        );

        window.press(down_chord, cx);
        window.press(up_chord, cx);
        window.render_frame(cx);
        assert_eq!(
            idx_of(content.read(cx), &active_id),
            0,
            "secondary-] must move layer up 1 step"
        );

        window.press(flip_h_chord, cx);
        window.render_frame(cx);
        assert!(
            content.update(cx, |app, cx| app
                .selected_layer(cx)
                .unwrap()
                .1
                .transform
                .flip_h),
            "secondary-g must flip layer horizontally"
        );

        window.press(flip_v_chord, cx);
        window.render_frame(cx);
        assert!(
            content.update(cx, |app, cx| app
                .selected_layer(cx)
                .unwrap()
                .1
                .transform
                .flip_v),
            "secondary-shift-g must flip layer vertically"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn text_tool_one_step_undo_clean_escape_style_rollback_and_stroke_batching(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let doc_id = content
            .read(cx)
            .active_document
            .as_ref()
            .unwrap()
            .doc_id
            .clone();
        let initial_history = history_count(&content, cx);
        assert!(!content.read(cx).sessions.get(&doc_id).unwrap().is_dirty());

        // 1. New text via canvas click + typing + style change + Escape => 0 history entries, clean, style reverted.
        let orig_font_size = content.read(cx).state_for_test().read(cx).text_font_size;
        content.update(cx, |app, cx| {
            app.select_canvas_tool(ToolId::Text, cx);
        });
        window.render_frame(cx);
        let bounds = content.read(cx).canvas_bounds.get().expect("canvas bounds");
        let center = point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
        );
        let click_canvas = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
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
        };
        let canvas_focus = content.read(cx).canvas_focus_handle.clone();
        window.focus(&canvas_focus, cx);
        click_canvas(window, cx);
        window.press("t", cx);
        window.press("e", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.set_text_font_size(72.0, cx).unwrap();
            app.cancel_text_edit(cx).unwrap();
        });
        window.render_frame(cx);
        assert_eq!(
            history_count(&content, cx),
            initial_history,
            "Escape on new text must record 0 history entries"
        );
        assert!(
            !content.read(cx).sessions.get(&doc_id).unwrap().is_dirty(),
            "Escape on new text must not mark clean document dirty"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_font_size,
            orig_font_size,
            "Escape must revert style changes made during text edit"
        );

        // 2. New text via canvas click + typing + style change + Commit => exactly 1 history entry.
        window.focus(&canvas_focus, cx);
        click_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.set_text_font_size(64.0, cx).unwrap();
            app.commit_text_edit(cx).unwrap();
        });
        window.render_frame(cx);
        assert_eq!(
            history_count(&content, cx),
            initial_history + 1,
            "Add Text with style edits must commit in exactly 1 history entry"
        );

        // 3. Dragging TextStrokeWidth slider across 5 ticks commits at most 1 history entry on release.
        let before_stroke_history = history_count(&content, cx);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .read(cx)
                .bounds
                .text_stroke_slider
                .set(Some(gpui_kit::Bounds {
                    origin: point(px(0.0), px(0.0)),
                    size: gpui_kit::size(px(100.0), px(20.0)),
                }));
            app.slider_pointer_down_for(SliderTarget::TextStrokeWidth, 10.0, window, cx);
            app.slider_pointer_move_for(SliderTarget::TextStrokeWidth, 25.0, window, cx);
            app.slider_pointer_move_for(SliderTarget::TextStrokeWidth, 40.0, window, cx);
            app.slider_pointer_move_for(SliderTarget::TextStrokeWidth, 55.0, window, cx);
        });
        assert_eq!(
            history_count(&content, cx),
            before_stroke_history,
            "TextStrokeWidth drag ticks must not commit history before pointer_up"
        );
        content.update(cx, |app, cx| {
            app.slider_pointer_up(cx);
        });
        assert_eq!(
            history_count(&content, cx),
            before_stroke_history + 1,
            "TextStrokeWidth release must commit exactly 1 history entry"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn transform_resize_snaps_to_canvas_for_single_and_group(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Move;
                state.show_transform_controls = true;
                state.snap_enabled = true;
                state.snap_to_canvas = true;
                state.snap_to_layers = true;
                state.constrain_ratio = false;
            });
        });
        window.render_frame(cx);

        // Single-layer resize: right edge (x=2.0) dragged slightly off canvas edge (x=1.85) snaps back to 2.0.
        content.update(cx, |app, cx| {
            assert!(app.begin_transform_drag((2.0, 0.5), 10.0, cx));
            app.update_transform_drag((1.85, 0.5), (18.5, 5.0), false, false, false, cx);
            assert!(
                !app.snap_guides_for_test().is_empty(),
                "single-layer resize near canvas edge must show snap guides"
            );
            let hud = app
                .state_for_test()
                .read(cx)
                .hud
                .expect("resize HUD present");
            assert!(hud.snap, "single-layer resize HUD must report snap=true");
            let drag = app.transform_drag_for_test().expect("drag active");
            let right_edge = drag.preview.x + drag.width * drag.preview.scale_x.abs();
            assert!(
                (right_edge - 2.0).abs() < 1e-6,
                "single-layer resize right edge must snap to 2.0, got {right_edge}"
            );
            app.finish_transform_drag(cx);
        });

        // Multi-selection group resize: snapping must also engage and land on the canvas edge.
        content.update(cx, |app, cx| {
            let state = app.state_for_test().clone();
            let ids: Vec<u64> = state
                .read(cx)
                .layers
                .iter()
                .take(2)
                .map(|row| row.id)
                .collect();
            state.update(cx, |state, _| {
                state.selected_layers = ids.clone();
                state.selected_layer = ids[0];
            });
            assert!(app.begin_transform_drag((2.0, 0.5), 10.0, cx));
            app.update_transform_drag((1.85, 0.5), (18.5, 5.0), false, false, false, cx);
            assert!(
                !app.snap_guides_for_test().is_empty(),
                "group resize near canvas edge must show snap guides"
            );
            let hud = app
                .state_for_test()
                .read(cx)
                .hud
                .expect("group resize HUD present");
            assert!(hud.snap, "group resize HUD must report snap=true");
            assert!(
                (hud.a - 2.0).abs() < 1e-6,
                "group resize width must snap back to 2.0, got {}",
                hud.a
            );
            app.finish_transform_drag(cx);
        });
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn move_and_crop_nudge_burst_coalesces_into_one_undo_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Move;
            });
        });
        window.render_frame(cx);
        let start_x = content.read(cx).selected_transform_for_test(cx).unwrap().0;
        let before_history = history_count(&content, cx);

        // 5 rapid nudges must coalesce into 1 history entry.
        content.update(cx, |app, cx| {
            for _ in 0..5 {
                app.nudge_selected_layer(1.0, 0.0, cx).unwrap();
            }
        });
        let moved_x = content.read(cx).selected_transform_for_test(cx).unwrap().0;
        assert_eq!(moved_x, start_x + 5.0);
        assert_eq!(
            history_count(&content, cx),
            before_history + 1,
            "5 rapid Move nudges must coalesce into 1 history entry"
        );
        content.update(cx, |app, cx| app.history_shortcut(false, cx));
        let undone_x = content.read(cx).selected_transform_for_test(cx).unwrap().0;
        assert_eq!(
            undone_x, start_x,
            "1x Undo must restore pre-burst layer position"
        );

        // Crop nudge burst must coalesce into 1 crop history entry.
        content.update(cx, |app, cx| {
            app.select_canvas_tool(ToolId::Crop, cx);
            app.state_for_test().update(cx, |state, _| {
                state.crop.rect = Some([0.0, 0.0, 1.0, 1.0]);
                state.crop.history.clear();
            });
            for _ in 0..5 {
                app.nudge_crop_right(&NudgeCropRight, cx);
            }
        });
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .crop
                .history
                .len(),
            1,
            "5 rapid Crop nudges must coalesce into 1 crop history entry"
        );
    })
    .expect("window remains open");
}

#[gpui_kit::test]
fn alt_drag_move_is_one_undo_step_and_click_or_escape_leaves_no_orphan(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("blank document");
            app.add_empty_layer(cx);
            app.fill_foreground_action(&FillForegroundAction, cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Move;
                state.show_transform_controls = true;
            });
        });
        window.render_frame(cx);

        let bounds = content.read(cx).canvas_bounds.get().expect("canvas bounds");
        let center = point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
        );
        let initial_layers = content.read(cx).state_for_test().read(cx).layers.len();
        let initial_history = history_count(&content, cx);

        // Alt+Click without drag must leave 0 new layers and 0 new history entries.
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: center,
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                },
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: center,
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                },
                click_count: 1,
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            initial_layers,
            "Alt+Click without drag must not leave an orphan duplicate layer"
        );
        assert_eq!(
            history_count(&content, cx),
            initial_history,
            "Alt+Click without drag must record 0 history entries"
        );

        // Alt+Drag moved across canvas must duplicate + move in exactly 1 history entry.
        let moved = point(center.x + px(40.0), center.y);
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: center,
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                },
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: moved,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                },
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: moved,
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                },
                click_count: 1,
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            initial_layers + 1,
            "Alt+Drag must create 1 duplicated layer"
        );
        assert_eq!(
            history_count(&content, cx),
            initial_history + 1,
            "Alt+Drag must commit in exactly 1 history entry"
        );
    })
    .expect("window remains open");
}
