use super::canvas_input::{drag_doc, page, unlock_background_transform};
use super::*;
use crate::app::cursor::TOOL_OPEN_HAND;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ActiveCursor, CursorStyle};

fn enable_cursor_window(
    cx: &mut gpui_kit::TestAppContext,
    window: gpui_kit::WindowHandle<gpui_kit::base::Root>,
) {
    cx.update_window(window.into(), |_, window, _| {
        window.activate_window();
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.simulate_window_hover(window.into(), true);
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.is_window_active());
        assert!(window.is_window_hovered());
    })
    .expect("test window remains open");
}

fn rotate_cursor(content: &Entity<App>, cx: &gpui_kit::App, direction: u8) -> ActiveCursor {
    let registry = content
        .read(cx)
        .custom_cursors
        .expect("custom cursors register at startup");
    ActiveCursor::Custom(registry.rotate_id(direction))
}

fn tool_cursor(content: &Entity<App>, cx: &gpui_kit::App, index: u8) -> ActiveCursor {
    let registry = content
        .read(cx)
        .custom_cursors
        .expect("custom cursors register at startup");
    ActiveCursor::Custom(registry.tool_id(index).expect("valid tool cursor index"))
}

fn new_doc(content: &Entity<App>, cx: &mut gpui_kit::App, width: u32, height: u32) {
    content.update(cx, |app, cx| {
        app.create_document(width, height, cx)
            .expect("blank document");
        app.state_for_test()
            .update(cx, |state, _| state.active_tool = ToolId::Move);
    });
    unlock_background_transform(content, cx);
}

#[gpui_kit::test]
fn move_rotate_hover_uses_native_custom_cursor_and_space_wins(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-w", 200.0, cx)
                .expect("width edit applies");
            app.set_transform_field("num-h", 150.0, cx)
                .expect("height edit applies");
        });
        window.render_frame(cx);
        let open_hand = tool_cursor(&content, cx, TOOL_OPEN_HAND);
        let (bounds, placement) = page(window, (400, 300));
        let outside = super::canvas_input::window_point(bounds, placement, (400, 300), -10.0, 75.0);
        let corner = super::canvas_input::window_point(bounds, placement, (400, 300), 200.0, 150.0);

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none(),
            "registered custom cursor replaces painted rotate sprite on all platforms"
        );
        let expected_direction = content
            .update(cx, |app, cx| app.rotate_cursor_direction(cx))
            .expect("the rotate hover has a direction");
        assert_eq!(
            test_cx.active_cursor(),
            rotate_cursor(&content, cx, expected_direction),
            "pasteboard rotate hover sets the custom directional rotate cursor"
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::Rotate
        );

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: corner,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::ResizeNwse
        );
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::ResizeUpLeftDownRight),
            "leaving the rotate band switches to the SE resize cursor"
        );

        super::canvas_input::tab_to_canvas(window, cx);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke {
                    modifiers: gpui_kit::Modifiers::default(),
                    key: "space".to_string(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::OpenHand
        );
        assert_eq!(
            test_cx.active_cursor(),
            open_hand,
            "Space wins over handle cursors with the custom open-hand cursor"
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none()
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_menu_over_the_canvas_releases_the_rotate_cursor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-w", 200.0, cx)
                .expect("width edit applies");
            app.set_transform_field("num-h", 150.0, cx)
                .expect("height edit applies");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 300));
        let outside = super::canvas_input::window_point(bounds, placement, (400, 300), -10.0, 75.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        let expected_direction = content
            .update(cx, |app, cx| app.rotate_cursor_direction(cx))
            .expect("rotate hover direction");
        assert_eq!(
            test_cx.active_cursor(),
            rotate_cursor(&content, cx, expected_direction),
            "rotate hover owns the cursor before the menu opens"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::File);
            });
        });
        window.render_frame(cx);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::Arrow),
            "the menu releases the canvas rotate cursor"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_rotate_hover_uses_the_selected_shape_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Shape);
        });
        window.render_frame(cx);
        drag_doc(window, (400, 300), (5.0, 100.0), (100.0, 200.0), cx);

        let (bounds, placement) = page(window, (400, 300));
        let outside = super::canvas_input::window_point(bounds, placement, (400, 300), -5.0, 150.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::Rotate
        );
        let direction = content
            .update(cx, |app, cx| app.rotate_cursor_direction(cx))
            .expect("the rotate hover has a direction");
        assert_eq!(
            test_cx.active_cursor(),
            rotate_cursor(&content, cx, direction),
            "Shape rotate hover sets the custom rotate cursor on all platforms"
        );
        assert!(
            content
                .update(cx, |app, cx| app.rotate_cursor_for_test(cx))
                .is_none(),
            "native custom cursor replaces the painted rotate sprite"
        );

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        let drag = content
            .read(cx)
            .transform_drag_for_test()
            .expect("a handle hit outside the page starts a transform");
        assert!(
            matches!(drag.mode, crate::app::transform_move::TransformMode::Rotate),
            "the outside press rotates"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: outside,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_capture_drag_outside_the_canvas_keeps_the_rotate_hover(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    enable_cursor_window(cx, window);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-w", 200.0, cx)
                .expect("width edit applies");
            app.set_transform_field("num-h", 150.0, cx)
                .expect("height edit applies");
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 300));
        let outside = super::canvas_input::window_point(bounds, placement, (400, 300), -10.0, 75.0);
        let far = super::canvas_input::window_point(bounds, placement, (400, 300), -80.0, 75.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: far,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let direction = content
            .update(cx, |app, cx| app.rotate_cursor_direction(cx))
            .expect("captured drag keeps rotate direction");
        assert_eq!(
            test_cx.active_cursor(),
            rotate_cursor(&content, cx, direction),
            "captured drag keeps the custom rotate cursor outside the canvas"
        );
        window.render_frame(cx);
        assert_eq!(
            test_cx.active_cursor(),
            rotate_cursor(&content, cx, direction),
            "mid-drag repaint keeps the captured rotate cursor via capture re-bind"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: far,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content.read(cx).hover_pos.is_none(),
            "releasing outside the hitbox ends the retained hover"
        );
    })
    .expect("test window remains open");
}
