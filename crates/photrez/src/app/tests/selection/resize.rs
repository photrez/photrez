use super::*;

/// A Ctrl+T corner drag previews, then commits one `SetSelection` on release.
#[gpui_kit::test]
fn dragging_a_selection_resize_handle_resizes_the_marquee(cx: &mut gpui_kit::TestAppContext) {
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
        let from = window_point(bounds, page, (400, 200), 300.0, 160.0);
        let to = window_point(bounds, page, (400, 200), 360.0, 200.0);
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
                .selection_resize_preview_for_test()
                .is_some(),
            "the press on a corner handle starts a resize drag"
        );
        assert_eq!(
            content
                .read(cx)
                .core_selection_for_test()
                .expect("selection")
                .width,
            200.0,
            "a press alone does not resize the committed selection"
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
                .width,
            200.0,
            "the live resize stays display-only until the release"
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
        let selection = content
            .read(cx)
            .core_selection_for_test()
            .expect("selection");
        assert!((selection.width - 260.0).abs() < 1.0, "{selection:?}");
        assert!((selection.height - 120.0).abs() < 1.0, "{selection:?}");
        assert!((selection.x - 100.0).abs() < 1e-6, "{selection:?}");
        assert!((selection.y - 80.0).abs() < 1e-6, "{selection:?}");
    })
    .expect("test window remains open");
}

/// A right press on a Ctrl+T handle belongs to the context menu, not a resize.
#[gpui_kit::test]
fn right_click_on_a_selection_handle_opens_the_context_menu(cx: &mut gpui_kit::TestAppContext) {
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
        let at = window_point(bounds, page, (400, 200), 300.0, 160.0);
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: at,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .read(cx)
                .selection_resize_preview_for_test()
                .is_none(),
            "a right press must not start a resize drag"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .context_menu
                .is_some(),
            "a right press on the handle opens the context menu"
        );
    })
    .expect("test window remains open");
}
