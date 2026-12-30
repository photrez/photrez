use super::*;
use gpui_kit::{ActiveCursor, CursorStyle};

fn mount_brush(
    cx: &mut gpui_kit::TestAppContext,
) -> (
    gpui_kit::WindowHandle<gpui_kit::base::Root>,
    Entity<App>,
    TestDirectory,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, _| {
        window.activate_window();
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.simulate_window_hover(window.into(), true);
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.is_window_active());
        assert!(window.is_window_hovered());
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    (window, content, directory)
}

fn move_pointer(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    position: gpui_kit::Point<gpui_kit::Pixels>,
) {
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
}

#[gpui_kit::test]
fn brush_hover_hides_the_pointer_and_tracks_every_move(cx: &mut gpui_kit::TestAppContext) {
    let (window, content, _source) = mount_brush(cx);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        let (bounds, placement) = page(window, (400, 200));
        let first = window_point(bounds, placement, (400, 200), 100.0, 50.0);
        let second = window_point(bounds, placement, (400, 200), 260.0, 140.0);

        move_pointer(window, cx, first);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::Hidden,
            "brush hover hides the OS pointer via ActiveCursor::Hidden"
        );
        window.render_frame(cx);
        let ring = content
            .update(cx, |app, cx| app.brush_cursor_for_test(cx))
            .expect("the brush paints its ring");
        assert!(
            (ring.center[0] - 100.0).abs() < 0.5 && (ring.center[1] - 50.0).abs() < 0.5,
            "the first ring centre follows the pointer: {:?}",
            ring.center
        );

        move_pointer(window, cx, second);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::Hidden,
            "the next move keeps the OS pointer hidden"
        );
        window.render_frame(cx);
        let ring = content
            .update(cx, |app, cx| app.brush_cursor_for_test(cx))
            .expect("the brush paints its ring");
        assert!(
            (ring.center[0] - 260.0).abs() < 0.5 && (ring.center[1] - 140.0).abs() < 0.5,
            "the ring centre follows the second move: {:?}",
            ring.center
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
            "an overlay restores the OS pointer"
        );
        assert!(
            content
                .update(cx, |app, cx| app.brush_cursor_for_test(cx))
                .is_none(),
            "the overlay hides the ring"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = None;
            });
            app.canvas_hover_end(Some(window), cx);
        });
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::Arrow),
            "leaving the canvas restores the OS pointer"
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.brush_cursor_for_test(cx))
                .is_none(),
            "leaving the canvas erases the ring"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_locked_layer_keeps_its_not_allowed_cursor(cx: &mut gpui_kit::TestAppContext) {
    let (window, content, _source) = mount_brush(cx);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the fixture selects a layer")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let position = window_point(bounds, placement, (400, 200), 100.0, 50.0);

        move_pointer(window, cx, position);
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::System(CursorStyle::OperationNotAllowed),
            "the not-allowed cursor stays visible on a locked layer"
        );
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::NotAllowed
        );
        assert!(
            content
                .update(cx, |app, cx| app.brush_ring_for_overlay(cx))
                .is_none(),
            "no brush ring stacks over the not-allowed cursor"
        );
    })
    .expect("test window remains open");
}

/// The native ring scales with unclamped zoom and stores radians.
#[gpui_kit::test]
fn the_native_brush_ring_follows_zoom_and_stores_radians(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-r", 90.0, cx)
                .expect("the fixture layer rotates");
            app.set_camera(
                crate::display::canvas_bridge::Camera::new(0.0, 0.0, 1.0).expect("camera"),
                cx,
            );
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (2, 1));
        move_pointer(
            window,
            cx,
            window_point(bounds, placement, (2, 1), 0.5, 0.25),
        );
        let base = content
            .update(cx, |app, cx| app.brush_ring_for_overlay(cx))
            .expect("the ring is visible");
        assert!(
            (base.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "the ring stores the layer rotation in radians: {}",
            base.rotation
        );
        content.update(cx, |app, cx| {
            app.set_camera(
                crate::display::canvas_bridge::Camera::new(0.0, 0.0, 4.0).expect("camera"),
                cx,
            );
        });
        let zoomed = content
            .update(cx, |app, cx| app.brush_ring_for_overlay(cx))
            .expect("the ring is visible");
        assert!(
            (zoomed.radii[0] / base.radii[0] - 4.0).abs() < 1e-3,
            "400% zoom scales the native ring 4x: {} vs {}",
            zoomed.radii[0],
            base.radii[0]
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bracket_resize_keeps_cursor_hide_mode_disabled_and_ring_alive(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (window, content, _source) = mount_brush(cx);
    let test_cx = cx.clone();
    cx.update_window(window.into(), |_, window, cx| {
        assert_eq!(
            cx.cursor_hide_mode(),
            gpui_kit::CursorHideMode::Never,
            "image editor must disable GPUI typing/action cursor auto-hide"
        );
        let (bounds, placement) = page(window, (400, 200));
        let center = window_point(bounds, placement, (400, 200), 200.0, 100.0);
        move_pointer(window, cx, center);
        window.render_frame(cx);
        let before = content
            .update(cx, |app, cx| app.brush_ring_for_overlay(cx))
            .expect("brush ring visible");
        let _ = window.dispatch_event(
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("]").expect("bracket"),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.render_frame(cx);
        let after = content
            .update(cx, |app, cx| app.brush_ring_for_overlay(cx))
            .expect("brush ring stays visible after bracket resize");
        assert!(
            after.radii[0] > before.radii[0],
            "right bracket grows the brush ring: {} vs {}",
            after.radii[0],
            before.radii[0]
        );
        assert_eq!(
            test_cx.active_cursor(),
            ActiveCursor::Hidden,
            "brush pointer stays hidden across bracket resize and repaint"
        );
    })
    .expect("test window remains open");
}

#[test]
fn painted_brush_ring_segments_scale_with_large_radii() {
    assert_eq!(
        crate::display::canvas_bridge::brush_ring_segments(10.0, 10.0),
        48
    );
    assert!(crate::display::canvas_bridge::brush_ring_segments(300.0, 300.0) > 48);
    assert_eq!(
        crate::display::canvas_bridge::brush_ring_segments(1200.0, 1200.0),
        256
    );
}
