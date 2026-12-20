//! Brush input beyond a single drag: Alt sampling, Shift axis lock, Alt right-drag on the
//! size and hardness, and the hover highlight with its latency measurement.

use super::*;

#[gpui_kit::test]
fn alt_click_with_the_brush_samples_instead_of_painting(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        let history = history_version(&content, cx);
        let (bounds, placement) = page(window, (w, h));
        let start = window_point(bounds, placement, (w, h), 0.5, 0.5);
        let end = window_point(bounds, placement, (w, h), 1.5, 0.5);
        let modifiers = gpui_kit::Modifiers {
            alt: true,
            ..Default::default()
        };
        dispatch_pointer_event(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        assert_eq!(
            pixels(&content, cx).2,
            before,
            "Alt sampling must not paint a stroke"
        );
        assert_eq!(
            history_version(&content, cx),
            history,
            "Alt sampling must not add history"
        );
        let sampled = content
            .read(cx)
            .active_composite_pixel_for_test(1, 0)
            .expect("composite pixel under the pointer");
        let fg = content.read(cx).state_for_test().read(cx).fg_color;
        assert_eq!(fg, sampled, "the sampled colour must become the foreground");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shift_locks_a_brush_stroke_to_the_dominant_axis(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (width, _, before) = pixels(&content, cx);

        let (bounds, placement) = page(window, (100, 100));
        let start = window_point(bounds, placement, (100, 100), 20.0, 50.0);
        let middle = window_point(bounds, placement, (100, 100), 80.0, 58.0);
        let end = window_point(bounds, placement, (100, 100), 90.0, 60.0);
        let modifiers = gpui_kit::Modifiers {
            shift: true,
            ..Default::default()
        };
        dispatch_pointer_event(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        for position in [middle, end] {
            dispatch_pointer_event(
                window,
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(MouseButton::Left),
                    modifiers,
                }),
                cx,
            );
        }
        dispatch_pointer_event(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        let (after_width, _, after) = pixels(&content, cx);
        assert_eq!(after_width, width);
        let pixel = |rgba: &[u8], x: usize, y: usize| {
            let at = (y * width as usize + x) * 4;
            rgba[at..at + 4].to_vec()
        };
        assert_ne!(
            pixel(&after, 70, 50),
            pixel(&before, 70, 50),
            "the stroke must paint along the locked row"
        );
        assert_eq!(
            pixel(&after, 70, 58),
            pixel(&before, 70, 58),
            "the off-axis pointer path must not paint"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eraser_on_the_background_paints_the_background_color(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Eraser;
                state.eraser.size = 8.0;
                state.eraser.hardness = 1.0;
                state.eraser.opacity = 1.0;
                state.eraser.flow = 1.0;
                state.bg_color = [0, 255, 0, 255];
            });
        });
        window.render_frame(cx);
        drag_doc(window, (100, 100), (20.0, 20.0), (80.0, 20.0), cx);
        let (width, _, after) = pixels(&content, cx);
        let at = (20 * width as usize + 50) * 4;
        assert_eq!(
            &after[at..at + 4],
            &[0, 255, 0, 255],
            "background erase paints the swatch, not transparency"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_right_drag_adjusts_the_brush_size_and_hardness(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 10.0);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.brush.hardness = 0.5);
        });
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        let history = history_version(&content, cx);
        let (bounds, placement) = page(window, (w, h));
        let start = window_point(bounds, placement, (w, h), 0.5, 0.5);
        let end = start + point(px(200.0), px(-125.0));
        let modifiers = gpui_kit::Modifiers {
            alt: true,
            ..Default::default()
        };
        dispatch_pointer_event(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: start,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        dispatch_pointer_event(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Right),
                modifiers,
            }),
            cx,
        );
        {
            let state = content.read(cx).state_for_test().read(cx);
            let hud = state.hud.expect("brush adjust HUD");
            assert_eq!(hud.mode, crate::state::HudMode::Brush);
            assert_eq!(hud.a, 20.0);
            assert!((hud.b - 100.0).abs() < 1e-6);
        }
        dispatch_pointer_event(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Right,
                position: end,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        {
            let state = content.read(cx).state_for_test().read(cx);
            assert!(state.hud.is_none(), "release clears the brush HUD");
            assert_eq!(state.brush.size, 20.0, "200px right doubles the size");
            assert!(
                (state.brush.hardness - 1.0).abs() < 1e-6,
                "125px up adds 0.5 hardness"
            );
            assert!(
                state.context_menu.is_none(),
                "no context menu during adjust"
            );
        }
        assert_eq!(pixels(&content, cx).2, before, "adjusting must not paint");
        assert_eq!(
            history_version(&content, cx),
            history,
            "adjusting must not add history"
        );
    })
    .expect("test window remains open");
}

/// Hovering a non-active layer with Move paints the 1 px accent
/// outline; the active layer and empty canvas do
/// not.
#[gpui_kit::test]
fn hovering_a_non_active_layer_paints_the_hover_highlight(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (100, 100), (10.0, 10.0), (60.0, 60.0), cx);
        // A quarter turn keeps the square shape but rotates its frame corners.
        content.update(cx, |app, cx| {
            app.rotate_selected_layers_90(true, cx)
                .expect("the shape rotates");
        });
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        // Make the Background active so the shape is a hover candidate.
        let background = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .find(|row| row.name == "Background")
            .map(|row| row.id)
            .expect("background row");
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = background;
                state.selected_layers = vec![background];
            });
        });
        window.render_frame(cx);

        let (bounds, placement) = page(window, (100, 100));
        let over_shape = window_point(bounds, placement, (100, 100), 30.0, 30.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: over_shape,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let highlight = content
            .update(cx, |app, cx| app.hover_highlight_for_test(cx))
            .expect("the hovered shape paints its outline");
        // The rotated frame quad from `layer_frame_size`, not the bitmap box.
        let expected = [[60.0, 10.0], [60.0, 60.0], [10.0, 60.0], [10.0, 10.0]];
        for (corner, expected) in highlight.iter().zip(expected) {
            assert!(
                (corner[0] - expected[0]).abs() < 1e-4 && (corner[1] - expected[1]).abs() < 1e-4,
                "corner {corner:?} != {expected:?} in highlight={highlight:?}"
            );
        }

        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.move_auto_select = false);
        });
        window.render_frame(cx);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: over_shape,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_none(),
            "Auto-Select off paints no outline for a layer a click would not select"
        );

        // Native shape layers are document-sized, so a point inside the page
        // that misses the drawn rect still hits the layer box; the no-outline
        // case is the canvas pasteboard outside the page.
        let hitbox = window.find("canvas-hitbox").bounds();
        let empty = gpui_kit::point(
            hitbox.origin.x + gpui_kit::px(5.0),
            hitbox.origin.y + gpui_kit::px(5.0),
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: empty,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_none(),
            "empty canvas paints no outline"
        );
    })
    .expect("test window remains open");
}

/// A popover over the canvas owns the pointer and ends the canvas hover.
#[gpui_kit::test]
fn hovering_a_popover_over_the_canvas_ends_the_hover(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (100, 100), (10.0, 10.0), (60.0, 60.0), cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let background = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .find(|row| row.name == "Background")
            .map(|row| row.id)
            .expect("background row");
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = background;
                state.selected_layers = vec![background];
            });
        });
        window.render_frame(cx);

        let (bounds, placement) = page(window, (100, 100));
        let over_shape = window_point(bounds, placement, (100, 100), 30.0, 30.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: over_shape,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_some(),
            "the bare canvas hovers the shape"
        );

        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: over_shape,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .context_menu
                .is_some(),
            "the right-click menu is open over the shape"
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: over_shape,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_none(),
            "the popover above the canvas ends the hover"
        );
    })
    .expect("test window remains open");
}

/// Draws one left-button stroke through document points.
fn stroke_doc(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    from: (f32, f32),
    to: (f32, f32),
    modifiers: gpui_kit::Modifiers,
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    let start = window_point(bounds, placement, doc, from.0, from.1);
    let end = window_point(bounds, placement, doc, to.0, to.1);
    dispatch_pointer_event(
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            modifiers,
            ..Default::default()
        }),
        cx,
    );
    dispatch_pointer_event(
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: end,
            pressed_button: Some(MouseButton::Left),
            modifiers,
        }),
        cx,
    );
    dispatch_pointer_event(
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            modifiers,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

/// Shift-click continues the previous stroke from its end instead of jumping.
#[gpui_kit::test]
fn shift_click_continues_the_previous_brush_stroke(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        // A translated layer proves the anchor is converted into layer space.
        unlock_background_transform(&content, cx);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-x", 100.0, cx)
                .expect("the layer moves");
        });
        set_tool(&content, cx, ToolId::Brush, 8.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.brush.opacity = 1.0;
                state.brush.flow = 1.0;
            });
        });
        window.render_frame(cx);
        let midpoint = content.read(cx).active_composite_pixel_for_test(225, 100);
        stroke_doc(
            window,
            (400, 200),
            (100.0, 100.0),
            (150.0, 100.0),
            gpui_kit::Modifiers::default(),
            cx,
        );
        assert_eq!(
            content.read(cx).active_composite_pixel_for_test(225, 100),
            midpoint,
            "the first stroke stops at its end point"
        );
        stroke_doc(
            window,
            (400, 200),
            (300.0, 100.0),
            (300.0, 100.0),
            gpui_kit::Modifiers {
                shift: true,
                ..Default::default()
            },
            cx,
        );
        assert_ne!(
            content.read(cx).active_composite_pixel_for_test(225, 100),
            midpoint,
            "the shift click interpolates from the last stroke's end"
        );
    })
    .expect("test window remains open");
}

/// Undo retires the anchor: a later shift-click starts a fresh stroke.
#[gpui_kit::test]
fn undo_breaks_the_shift_click_anchor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 8.0);
        window.render_frame(cx);
        stroke_doc(
            window,
            (400, 200),
            (100.0, 100.0),
            (150.0, 100.0),
            gpui_kit::Modifiers::default(),
            cx,
        );
        tab_to_canvas(window, cx);
        window.press("ctrl-z", cx);
        window.render_frame(cx);
        let midpoint = content.read(cx).active_composite_pixel_for_test(225, 100);
        stroke_doc(
            window,
            (400, 200),
            (300.0, 100.0),
            (300.0, 100.0),
            gpui_kit::Modifiers {
                shift: true,
                ..Default::default()
            },
            cx,
        );
        assert_eq!(
            content.read(cx).active_composite_pixel_for_test(225, 100),
            midpoint,
            "the undone stroke leaves no anchor to continue from"
        );
    })
    .expect("test window remains open");
}
