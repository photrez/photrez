use super::*;

/// The Selection tool rotates the committed
/// marquee from its pin. The drag previews without touching core, and the
/// release commits one `SetSelection` carrying the angle.
#[gpui_kit::test]
fn dragging_the_selection_rotate_pin_commits_an_angle(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 100.0, 80.0, 200.0, 80.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-t", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).selection_edit_mode_for_test(),
            "Ctrl+T arms the transform chrome before the pin drag"
        );

        let (bounds, page) = page(window, (400, 200));
        let scale = f64::from(page.2) / 400.0;
        let pin_doc = (200.0, 80.0 - 24.0 / scale);
        let centre = (200.0, 120.0);
        let radius = centre.1 - pin_doc.1;
        let from = window_point(bounds, page, (400, 200), pin_doc.0 as f32, pin_doc.1 as f32);
        let target = (-60.0_f64).to_radians();
        let to_doc = (
            centre.0 + radius * target.cos(),
            centre.1 + radius * target.sin(),
        );
        let to = window_point(bounds, page, (400, 200), to_doc.0 as f32, to_doc.1 as f32);

        // Press on the pin: the drag starts but core keeps the old angle.
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .read(cx)
                .selection_rotation_preview_for_test()
                .is_some(),
            "the press on the pin starts a rotation drag"
        );
        assert_eq!(
            content
                .read(cx)
                .core_selection_for_test()
                .expect("selection")
                .angle,
            0.0,
            "a press alone does not rotate the committed selection"
        );
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content
                .read(cx)
                .core_selection_for_test()
                .expect("selection")
                .angle,
            0.0,
            "the live rotation stays display-only until the release"
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                ..Default::default()
            }),
            cx,
        );
        let angle = content
            .read(cx)
            .core_selection_for_test()
            .expect("selection")
            .angle;
        assert!(
            (angle - 30.0).abs() < 1.0,
            "releasing after a 30 degree drag commits 30 degrees, got {angle}"
        );
    })
    .expect("test window remains open");
}

/// The rotation applies the mouse-up coordinate before the commit (the
/// transform drag's latest-sample rule): a press on the pin whose FIRST
/// sample is the release position must still commit the rotated angle.
#[gpui_kit::test]
fn selection_rotation_applies_the_mouse_up_coordinate(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 100.0, 80.0, 200.0, 80.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-t", cx);
        window.render_frame(cx);

        let (bounds, page) = page(window, (400, 200));
        let scale = f64::from(page.2) / 400.0;
        let pin_doc = (200.0, 80.0 - 24.0 / scale);
        let centre = (200.0, 120.0);
        let radius = centre.1 - pin_doc.1;
        let from = window_point(bounds, page, (400, 200), pin_doc.0 as f32, pin_doc.1 as f32);
        let target = (-60.0_f64).to_radians();
        let to_doc = (
            centre.0 + radius * target.cos(),
            centre.1 + radius * target.sin(),
        );
        let to = window_point(bounds, page, (400, 200), to_doc.0 as f32, to_doc.1 as f32);

        // Press the pin and release at the rotated position with no move in
        // between: the release coordinate is the only rotation sample.
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                ..Default::default()
            }),
            cx,
        );
        let angle = content
            .read(cx)
            .core_selection_for_test()
            .expect("selection")
            .angle;
        assert!(
            (angle - 30.0).abs() < 1.0,
            "the mouse-up coordinate commits the rotated angle, got {angle}"
        );
    })
    .expect("test window remains open");
}

/// Hovering and dragging the selection rotate pin uses the registered custom rotate cursor.
#[gpui_kit::test]
fn rotate_cursor_sprite_follows_the_pointer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, _| {
        window.activate_window();
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.simulate_window_hover(window.into(), true);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.is_window_active());
        assert!(window.is_window_hovered());
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 100.0, 80.0, 200.0, 80.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-t", cx);
        window.render_frame(cx);

        let registry = content
            .read(cx)
            .custom_cursors
            .expect("custom cursors register at startup");
        let (bounds, page) = page(window, (400, 200));
        let scale = f64::from(page.2) / 400.0;
        let pin_doc = (200.0, 80.0 - 24.0 / scale);
        let pin = window_point(bounds, page, (400, 200), pin_doc.0 as f32, pin_doc.1 as f32);
        let away = window_point(bounds, page, (400, 200), 40.0, 180.0);

        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: pin,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            test_cx.active_cursor(),
            gpui_kit::ActiveCursor::Custom(registry.rotate_id(12)),
            "the pin straight above the centre sets rotate bucket 12"
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none(),
            "native custom cursor replaces the painted pin sprite"
        );

        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: away,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none()
        );
        assert_eq!(
            test_cx.active_cursor(),
            gpui_kit::ActiveCursor::System(gpui_kit::CursorStyle::Crosshair),
            "leaving the pin restores the selection crosshair cursor"
        );

        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: pin,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: pin,
                ..Default::default()
            }),
            cx,
        );
        let dragged = window_point(bounds, page, (400, 200), 120.0, 30.0);
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: dragged,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            test_cx.active_cursor(),
            gpui_kit::ActiveCursor::Custom(registry.rotate_id(10)),
            "the rotation drag tracks the custom rotate cursor bucket"
        );
        content.update(cx, |app, cx| {
            app.canvas_modifiers_changed(
                gpui_kit::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                Some(window),
                cx,
            );
        });
        assert_eq!(
            test_cx.active_cursor(),
            gpui_kit::ActiveCursor::Custom(registry.rotate_id(10)),
            "Alt during the rotation keeps the custom rotate cursor"
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none()
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: dragged,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none()
        );
    })
    .expect("test window remains open");
}

/// Ctrl+T handles ask for their own cursors: corners and edges resize, the pin rotates.
#[gpui_kit::test]
fn ctrl_t_handles_map_to_resize_and_rotate_cursors(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 100.0, 80.0, 200.0, 80.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-t", cx);
        window.render_frame(cx);

        let (bounds, page) = page(window, (400, 200));
        let scale = f64::from(page.2) / 400.0;
        let policy_at = |window: &mut gpui_kit::Window,
                         content: &Entity<App>,
                         cx: &mut gpui_kit::App,
                         point: (f32, f32)| {
            let at = window_point(bounds, page, (400, 200), point.0, point.1);
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    ..Default::default()
                }),
                cx,
            );
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx))
        };

        assert_eq!(
            policy_at(window, &content, cx, (300.0, 160.0)),
            crate::input_policy::CursorPolicy::ResizeNwse,
            "the SE corner asks for its diagonal resize cursor"
        );
        let pin = (200.0, (80.0 - 24.0 / scale) as f32);
        assert_eq!(
            policy_at(window, &content, cx, pin),
            crate::input_policy::CursorPolicy::Rotate,
            "the rotate pin asks for the rotate cursor"
        );
    })
    .expect("test window remains open");
}

/// The pin sprite follows the pointer over the pasteboard, not only the page.
#[gpui_kit::test]
fn the_selection_pin_sprite_uses_free_document_coordinates(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, _| {
        window.activate_window();
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.simulate_window_hover(window.into(), true);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.is_window_active());
        assert!(window.is_window_hovered());
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        set_selection(&content, cx, 100.0, 0.0, 200.0, 50.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("ctrl-t", cx);
        window.render_frame(cx);

        let registry = content
            .read(cx)
            .custom_cursors
            .expect("custom cursors register at startup");
        let (bounds, page) = page(window, (400, 200));
        let scale = f64::from(page.2) / 400.0;
        let pin = window_point(bounds, page, (400, 200), 200.0, (-24.0 / scale) as f32);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: pin,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none(),
            "native custom cursor replaces the sprite above the page"
        );
        assert_eq!(
            test_cx.active_cursor(),
            gpui_kit::ActiveCursor::Custom(registry.rotate_id(12)),
            "hovering the pin above the page sets the custom rotate cursor"
        );
    })
    .expect("test window remains open");
}
