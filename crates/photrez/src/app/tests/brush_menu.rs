use super::canvas_input::{pixels, set_tool, tab_to_canvas};
use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

fn right_click(
    window: &mut gpui_kit::Window,
    position: gpui_kit::Point<gpui_kit::Pixels>,
    cx: &mut gpui_kit::App,
) {
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Right,
            position,
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Right,
            position,
            ..Default::default()
        }),
        cx,
    );
}

fn click_track(
    window: &mut gpui_kit::Window,
    surface: gpui_kit::Bounds<gpui_kit::Pixels>,
    percent: f32,
    cx: &mut gpui_kit::App,
) {
    window.release_pointer();
    let position = gpui_kit::point(
        surface.origin.x + surface.size.width * percent,
        surface.origin.y + surface.size.height / 2.0,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            ..Default::default()
        }),
        cx,
    );
    window.release_pointer();
}

fn surface_bounds(
    content: &Entity<App>,
    cx: &gpui_kit::App,
    pick: impl Fn(&crate::state::AppState) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let state = content.read(cx).state_for_test().read(cx);
    pick(state).expect("the slider track is painted")
}

#[gpui_kit::test]
fn right_click_with_the_brush_opens_the_live_brush_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        let anchor = content
            .read(cx)
            .brush_menu_for_test(cx)
            .expect("the brush right-click opens its panel");
        assert!((anchor.0 - f32::from(position.x)).abs() < 1.0);
        assert!((anchor.1 - f32::from(position.y)).abs() < 1.0);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .context_menu
                .is_none(),
            "the canvas menu does not open for the brush"
        );
        let _ = window.find("brush-menu");
    })
    .expect("test window remains open");
}

/// The canvas keeps its hover affordances; clicks outside still land.
#[gpui_kit::test]
fn the_menu_does_not_swallow_canvas_or_panel_clicks(cx: &mut gpui_kit::TestAppContext) {
    use super::canvas_input::{page, pixels, window_point};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        content.update(cx, |app, cx| {
            app.create_document(400, 400, cx).expect("blank document");
        });
        window.render_frame(cx);
        let doc = (400, 400);
        let (bounds, placement) = page(window, doc);
        let before = pixels(&content, cx).2;
        let anchor = window_point(bounds, placement, doc, 200.0, 200.0);
        right_click(window, anchor, cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_some(),
            "the right-click opens the menu"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .overlay_owns_canvas(),
            "the brush menu owns the canvas hover cursor"
        );
        let track = surface_bounds(&content, cx, |state| state.bounds.brush_menu_size.get());
        assert!(
            f32::from(track.size.width) > 0.0,
            "the brush menu slider is laid out"
        );

        // A page click away from the panel: the menu closes, nothing paints.
        let away = window_point(bounds, placement, doc, 20.0, 20.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: away,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: away,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_none(),
            "a canvas click closes the menu"
        );
        assert_eq!(
            pixels(&content, cx).2,
            before,
            "the dismissing click does not paint"
        );

        // Reopen, then click the rail: the menu closes and the tool switches.
        right_click(window, anchor, cx);
        window.render_frame(cx);
        window.click("move", cx);
        window.render_frame(cx);
        assert!(content.read(cx).brush_menu_for_test(cx).is_none());
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Move,
            "the click reaches the rail button under the dismissed menu"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn right_click_with_the_move_tool_keeps_the_canvas_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 20.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        assert!(content.read(cx).brush_menu_for_test(cx).is_none());
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .context_menu
                .is_some()
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_menu_sliders_drive_size_hardness_and_strength(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.brush_preset_index = 0);
        });
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        // 50 % of the track: round(1 + 499 * 50/75) = 334 px.
        let size = surface_bounds(&content, cx, |state| state.bounds.brush_menu_size.get());
        click_track(window, size, 0.5, cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.brush.size, 334.0);
            assert_eq!(
                state.brush_preset_index,
                usize::MAX,
                "a slider edit clears the preset"
            );
        }

        let hardness = surface_bounds(&content, cx, |state| state.bounds.brush_menu_hardness.get());
        click_track(window, hardness, 0.5, cx);
        window.render_frame(cx);
        assert!((content.read(cx).state_for_test().read(cx).brush.hardness - 0.5).abs() < 0.03);

        let strength = surface_bounds(&content, cx, |state| state.bounds.brush_menu_strength.get());
        click_track(window, strength, 0.5, cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.opacity,
            0.5
        );
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_some(),
            "a slider drag keeps the panel open"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn dragging_the_size_track_leaves_hardness_and_strength_alone(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.brush_preset_index = 0);
        });
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        let size = surface_bounds(&content, cx, |state| state.bounds.brush_menu_size.get());
        let (hardness_before, strength_before) = {
            let state = content.read(cx).state_for_test().read(cx);
            (state.brush.hardness, state.brush.opacity)
        };
        window.release_pointer();
        let y = size.origin.y + size.size.height / 2.0;
        let at = |fraction: f32| gpui_kit::point(size.origin.x + size.size.width * fraction, y);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at(0.3),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.7),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at(0.7),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(state.brush.size > 20.0, "Size follows its own drag");
        assert_eq!(
            state.brush.hardness, hardness_before,
            "Hardness must not move"
        );
        assert_eq!(
            state.brush.opacity, strength_before,
            "Strength must not move"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_menu_preset_applies_every_value_and_closes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        window.click("brush-menu-preset-1", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.brush.size, 40.0);
            assert!((state.brush.hardness - 0.15).abs() < 1e-9);
            assert_eq!(state.brush.opacity, 1.0);
            assert_eq!(state.brush.flow, 1.0);
            assert_eq!(state.brush.smoothing, 0.0);
            assert_eq!(state.brush_preset_index, 1);
        }
        assert!(content.read(cx).brush_menu_for_test(cx).is_none());
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_menu_reset_restores_the_tool_defaults_and_closes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Eraser, 72.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        window.click("brush-menu-reset", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.eraser.size, 32.0);
            assert_eq!(state.eraser.hardness, 1.0);
            assert_eq!(state.eraser.opacity, 1.0);
            assert_eq!(state.eraser.flow, 1.0);
            assert_eq!(state.eraser.smoothing, 0.0);
            assert_eq!(state.eraser_preset_index, usize::MAX);
        }
        assert!(content.read(cx).brush_menu_for_test(cx).is_none());
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn escape_and_click_away_close_the_brush_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        assert!(content.read(cx).brush_menu_for_test(cx).is_some());

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_none(),
            "Escape closes the panel"
        );

        right_click(window, position, cx);
        window.render_frame(cx);
        window.click_at(
            "canvas-hitbox",
            gpui_kit::point(gpui_kit::px(4.0), gpui_kit::px(4.0)),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_none(),
            "a click outside closes the panel"
        );
    })
    .expect("test window remains open");
}

/// Opening a modal closes the brush menu despite the modal curtain.
#[gpui_kit::test]
fn a_captured_mouse_down_dismisses_the_brush_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        assert!(content.read(cx).brush_menu_for_test(cx).is_some());

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_dialog(crate::state::DialogId::About);
            });
        });
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_none(),
            "opening a modal closes the brush menu before the curtain sees the press"
        );
        window.render_frame(cx);
        window.click_at(
            "dialog-overlay",
            gpui_kit::point(gpui_kit::px(4.0), gpui_kit::px(4.0)),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).brush_menu_for_test(cx).is_none(),
            "the menu stays closed over the modal curtain"
        );
    })
    .expect("test window remains open");
}

/// The brush ring yields while the pointer is over the menu panel.
#[gpui_kit::test]
fn the_brush_ring_hides_over_the_brush_menu(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::MouseMoveEvent;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let position = window.find("canvas-hitbox").bounds().center();
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.brush_cursor_for_test(cx))
                .is_some(),
            "the ring shows over the canvas"
        );

        right_click(window, position, cx);
        window.render_frame(cx);
        let panel = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .bounds
            .brush_menu_panel
            .get()
            .expect("the open menu measured its panel");
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: panel.center(),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.brush_cursor_for_test(cx))
                .is_none(),
            "hovering the menu hides the ring instead of drawing it underneath"
        );
    })
    .expect("test window remains open");
}

/// The menu's Size and Hardness tracks take a click as a focus, and from there
/// the keyboard reaches the same ends the pointer path maps to.
#[gpui_kit::test]
fn the_brush_menu_tracks_answer_arrow_keys(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        let bounds = window.find("brush-menu-size").bounds();
        window.click_at(
            "brush-menu-size",
            gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) * 0.5),
                gpui_kit::px(f32::from(bounds.size.height) * 0.5),
            ),
            cx,
        );
        window.render_frame(cx);
        let middle = content.read(cx).state_for_test().read(cx).brush.size;
        assert!(
            (300.0..=370.0).contains(&middle),
            "halfway along the Size track is the curve's 334 px, got {middle}"
        );

        window.press("home", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            1.0,
            "Home shrinks the brush to its smallest dab"
        );
        window.press("right", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            8.0,
            "one arrow off the low end widens the dab to the curve's next point"
        );
        window.press("end", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            2000.0,
            "End gives the full 2000 px the drag path can set"
        );

        let bounds = window.find("brush-menu-hardness").bounds();
        window.click_at(
            "brush-menu-hardness",
            gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) * 0.5),
                gpui_kit::px(f32::from(bounds.size.height) * 0.5),
            ),
            cx,
        );
        window.render_frame(cx);
        window.press("home", cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).brush.hardness,
            0.0,
            "the hardness track has its own handle and reaches its low end"
        );
        assert_eq!(
            state.read(cx).brush.size,
            2000.0,
            "stepping Hardness leaves the Size the keyboard set"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_brush_menu_value_badge_commits_a_typed_size(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        window.click("brush-menu-size-value", cx);
        window.render_frame(cx);
        window.press("5", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            50.0,
            "the typed size replaces the seeded value and commits on Enter"
        );
    })
    .expect("test window remains open");
}

/// The Eraser's 6 presets make its panel taller than the Brush's; both clamp on screen.
#[gpui_kit::test]
fn the_eraser_menu_clamps_inside_the_window(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Eraser, 72.0);
        window.render_frame(cx);
        let viewport = window.viewport_size();
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);
        let panel = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .bounds
            .brush_menu_panel
            .get()
            .expect("the open eraser menu measured its panel");
        assert!(
            panel.origin.x + panel.size.width <= viewport.width
                && panel.origin.y + panel.size.height <= viewport.height,
            "the 6-preset panel stays inside the viewport: {panel:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn first_drag_on_the_brush_menu_size_track_after_canvas_focus_drags(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.brush_preset_index = 0);
        });
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        let size = surface_bounds(&content, cx, |state| state.bounds.brush_menu_size.get());
        let y = size.origin.y + size.size.height / 2.0;
        let at = |fraction: f32| gpui_kit::point(size.origin.x + size.size.width * fraction, y);
        let brush_size = |content: &Entity<App>, cx: &gpui_kit::App| {
            content.read(cx).state_for_test().read(cx).brush.size
        };

        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at(0.3),
                ..Default::default()
            }),
            cx,
        );
        assert!(
            window.captured_hitbox().is_some(),
            "the first press captures the brush menu slider"
        );
        assert!(
            content.read(cx).slider_dragging,
            "the first press starts the drag"
        );
        let after_press = brush_size(&content, cx);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.7),
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let after_move = brush_size(&content, cx);
        assert!(
            after_move > after_press,
            "the first drag keeps updating, {after_press} -> {after_move}"
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at(0.7),
                ..Default::default()
            }),
            cx,
        );
        assert!(
            window.captured_hitbox().is_none(),
            "release drops the capture"
        );
        assert!(!content.read(cx).slider_dragging, "release ends the drag");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_and_eraser_presets_stay_separate(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        content.update(cx, |app, cx| app.apply_brush_preset(1, cx));
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.brush_preset_index, 1);
            assert_eq!(state.eraser_preset_index, usize::MAX);
        }

        set_tool(&content, cx, ToolId::Eraser, 32.0);
        content.update(cx, |app, cx| app.apply_brush_preset(4, cx));
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.eraser_preset_index, 4);
            assert_eq!(
                state.brush_preset_index, 1,
                "the eraser preset leaves the brush preset alone"
            );
        }

        content.update(cx, |app, cx| app.eraser_full_strength(cx));
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.eraser_preset_index, usize::MAX);
        assert_eq!(state.brush_preset_index, 1);
    })
    .expect("test window remains open");
}

/// A canvas press under an open top menu dismisses the menu and paints nothing.
#[gpui_kit::test]
fn a_canvas_click_under_an_open_menu_dismisses_without_painting(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 20.0);
        window.render_frame(cx);
        let before = pixels(&content, cx);
        window.click("menus.file", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .open_menu
                .is_some(),
            "the File menu is open"
        );
        let bounds = window.find("canvas-hitbox").bounds();
        window.click_at(
            "canvas-hitbox",
            gpui_kit::point(bounds.size.width / 2.0, bounds.size.height / 2.0),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .open_menu
                .is_none(),
            "the canvas press dismisses the menu"
        );
        assert_eq!(
            pixels(&content, cx).2,
            before.2,
            "the dismissing press must not paint a brush dot"
        );
    })
    .expect("test window remains open");
}

/// Escape closes the top menu instead of falling through to a canvas action.
#[gpui_kit::test]
fn escape_closes_the_top_menu(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, _content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        tab_to_canvas(window, cx);
        window.click("menus.file", cx);
        window.render_frame(cx);
        assert!(window.try_find("menu-overlay").is_some());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("menu-overlay").is_none(),
            "Escape closes the open menu"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_menu_renders_preview_and_non_overlapping_slider_tracks(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 161.0);
        window.render_frame(cx);
        let position = window.find("canvas-hitbox").bounds().center();
        right_click(window, position, cx);
        window.render_frame(cx);

        let preview = window.find("brush-menu-preview").bounds();
        assert!(f32::from(preview.size.width) >= 52.0);
        assert!(f32::from(preview.size.height) >= 52.0);

        for (id, value_id) in [
            ("brush-menu-size", "brush-menu-size-value"),
            ("brush-menu-hardness", "brush-menu-hardness-value"),
            ("brush-menu-strength", "brush-menu-strength-value"),
        ] {
            let value_bounds = window.find(value_id).bounds();
            let track_bounds = window.find(id).bounds();
            assert!(
                f32::from(track_bounds.origin.y)
                    >= f32::from(value_bounds.origin.y + value_bounds.size.height),
                "{id} track must sit below its value badge: track={track_bounds:?} value={value_bounds:?}"
            );
        }
    })
    .expect("test window remains open");
}
