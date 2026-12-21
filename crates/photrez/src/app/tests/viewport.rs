use super::canvas_input::tab_to_canvas;
use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    Point, ScrollDelta, ScrollEvent, ScrollSource, point, px,
};
use photrez_core::document::content::{SelectionShape, SelectionState};

use crate::display::canvas_bridge::Camera;

fn set_camera(content: &Entity<App>, cx: &mut gpui_kit::App, camera: Camera) {
    content.update(cx, |app, cx| app.set_camera(camera, cx));
}

fn camera(content: &Entity<App>, cx: &mut gpui_kit::App) -> Camera {
    content
        .read(cx)
        .camera_for_test()
        .expect("the test set a concrete camera")
}

fn canvas_bounds(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> Bounds<gpui_kit::Pixels> {
    window.render_frame(cx);
    window.find("canvas-hitbox").bounds()
}

fn centre(bounds: Bounds<gpui_kit::Pixels>) -> Point<gpui_kit::Pixels> {
    point(
        px(f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.),
        px(f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.),
    )
}

#[gpui_kit::test]
fn ctrl_wheel_zooms_around_the_cursor_and_plain_wheel_pans(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_camera(&content, cx, Camera::new(100., 100., 1.).unwrap());
        let bounds = canvas_bounds(window, cx);
        let anchor = point(
            px(f32::from(bounds.origin.x) + 101.),
            px(f32::from(bounds.origin.y) + 100.),
        );
        let before = camera(&content, cx);
        let doc_x = (101. - before.x) / before.zoom;
        let doc_y = (100. - before.y) / before.zoom;

        dispatch(
            window,
            PlatformInput::Scroll(ScrollEvent {
                position: anchor,
                delta: ScrollDelta::Pixels(point(px(0.), px(1.))),
                modifiers: Modifiers {
                    control: true,
                    ..Default::default()
                },
                source: ScrollSource::Pointer,
                ..Default::default()
            }),
            cx,
        );
        let after = camera(&content, cx);
        assert!((after.zoom - 1.25).abs() < 1e-5, "zoom={}", after.zoom);
        let after_doc_x = (101. - after.x) / after.zoom;
        let after_doc_y = (100. - after.y) / after.zoom;
        assert!((after_doc_x - doc_x).abs() < 1e-4, "anchor X moved");
        assert!((after_doc_y - doc_y).abs() < 1e-4, "anchor Y moved");

        dispatch(
            window,
            PlatformInput::Scroll(ScrollEvent {
                position: anchor,
                delta: ScrollDelta::Pixels(point(px(0.), px(40.))),
                source: ScrollSource::Pointer,
                ..Default::default()
            }),
            cx,
        );
        let panned = camera(&content, cx);
        assert!((panned.x - after.x).abs() < 1e-4);
        assert!(
            (panned.y - (after.y + 40.)).abs() < 1e-4,
            "wheel-down pans the page up: {} vs {}",
            panned.y,
            after.y + 40.
        );
        assert!((panned.zoom - after.zoom).abs() < 1e-6);

        dispatch(
            window,
            PlatformInput::Scroll(ScrollEvent {
                position: anchor,
                delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
                source: ScrollSource::Pointer,
                ..Default::default()
            }),
            cx,
        );
        let wheel_up = camera(&content, cx);
        assert!(
            (wheel_up.y - after.y).abs() < 1e-4,
            "wheel-up reveals the top by moving the page down: {} vs {}",
            wheel_up.y,
            after.y
        );
    })
    .expect("test window remains open");
}

/// Shift+wheel pans x on whichever axis the backend reports.
#[gpui_kit::test]
fn shift_wheel_pans_horizontally_on_the_reported_axis(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_camera(&content, cx, Camera::new(100., 100., 1.).unwrap());
        let bounds = canvas_bounds(window, cx);
        let anchor = centre(bounds);
        fn scroll(
            window: &mut gpui_kit::Window,
            delta: Point<gpui_kit::Pixels>,
            anchor: Point<gpui_kit::Pixels>,
            cx: &mut gpui_kit::App,
        ) {
            dispatch(
                window,
                PlatformInput::Scroll(ScrollEvent {
                    position: anchor,
                    delta: ScrollDelta::Pixels(delta),
                    modifiers: Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                    source: ScrollSource::Pointer,
                    ..Default::default()
                }),
                cx,
            );
        }

        let before = camera(&content, cx);
        scroll(window, point(px(0.), px(30.)), anchor, cx);
        let vertical = camera(&content, cx);
        assert!(
            (vertical.x - (before.x + 30.)).abs() < 1e-4,
            "a Shift+wheel reported on y pans x: {} vs {}",
            vertical.x,
            before.x + 30.
        );
        assert!((vertical.y - before.y).abs() < 1e-4, "y stays put");

        scroll(window, point(px(-20.), px(0.)), anchor, cx);
        let horizontal = camera(&content, cx);
        assert!(
            (horizontal.x - (vertical.x - 20.)).abs() < 1e-4,
            "a Shift+wheel reported on x pans x: {} vs {}",
            horizontal.x,
            vertical.x - 20.
        );
        assert!((horizontal.y - before.y).abs() < 1e-4, "y stays put");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn zoom_shortcuts_fit_actual_size_and_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let bounds = canvas_bounds(window, cx);
        let viewport_w: f32 = bounds.size.width.into();
        let viewport_h: f32 = bounds.size.height.into();
        // The 2x1 fixture fits at the 10x ceiling.
        tab_to_canvas(window, cx);
        window.press("ctrl-=", cx);
        window.render_frame(cx);
        assert!(
            (camera(&content, cx).zoom - 12.5).abs() < 1e-4,
            "ctrl+= must zoom the fitted view by 1.25"
        );
        window.press("ctrl--", cx);
        window.render_frame(cx);
        assert!((camera(&content, cx).zoom - 10.).abs() < 1e-4);

        // Both "-" and "_" zoom out; "_" is
        // Ctrl+Shift+- on a US layout.
        window.press("ctrl-shift--", cx);
        window.render_frame(cx);
        assert!(
            (camera(&content, cx).zoom - 8.).abs() < 1e-4,
            "Ctrl+Shift+- (_) must zoom out like Ctrl+-"
        );
        window.press("ctrl-=", cx);
        window.render_frame(cx);
        assert!((camera(&content, cx).zoom - 10.).abs() < 1e-4);

        window.press("ctrl-1", cx);
        window.render_frame(cx);
        assert!(
            (camera(&content, cx).zoom - 1.).abs() < 1e-6,
            "actual size is 100%"
        );

        window.press("ctrl-=", cx);
        window.press("ctrl-0", cx);
        window.render_frame(cx);
        assert!(
            (camera(&content, cx).zoom - 10.).abs() < 1e-4,
            "Ctrl+0 must return to the fit zoom"
        );

        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 0.,
                    y: 0.,
                    width: 1.,
                    height: 1.,
                    angle: 0.,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("selection is accepted");
        });
        window.press("ctrl-alt-0", cx);
        window.render_frame(cx);
        let zoomed = camera(&content, cx);
        assert!((zoomed.zoom - 10.).abs() < 1e-4, "zoom={}", zoomed.zoom);
        assert!((zoomed.x - (viewport_w - 10.) / 2.).abs() < 1e-3);
        assert!((zoomed.y - (viewport_h - 10.) / 2.).abs() < 1e-3);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn middle_drag_and_space_drag_pan_the_camera(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_camera(&content, cx, Camera::new(0., 0., 1.).unwrap());
        let bounds = canvas_bounds(window, cx);
        let start = centre(bounds);
        let end = point(px(f32::from(start.x) + 15.), px(f32::from(start.y) + 25.));
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Middle,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Middle,
                position: end,
                ..Default::default()
            }),
            cx,
        );
        let panned = camera(&content, cx);
        assert!((panned.x - 15.).abs() < 1e-3, "x={}", panned.x);
        assert!((panned.y - 25.).abs() < 1e-3, "y={}", panned.y);
        assert_eq!(
            content.read(cx).session_viewport_for_test(),
            Some((15., 25., 1.))
        );

        // Space latches the pan cursor and pans a left drag instead of the tool.
        tab_to_canvas(window, cx);
        dispatch(
            window,
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke {
                    modifiers: Modifiers::default(),
                    key: "space".to_string(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        let start = centre(bounds);
        let end = point(px(f32::from(start.x) + 5.), px(f32::from(start.y) + 7.));
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                ..Default::default()
            }),
            cx,
        );
        let space_panned = camera(&content, cx);
        assert!((space_panned.x - 20.).abs() < 1e-3, "x={}", space_panned.x);
        assert!((space_panned.y - 32.).abs() < 1e-3, "y={}", space_panned.y);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn navigator_click_centres_the_camera_on_the_clicked_document_point(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_camera(&content, cx, Camera::new(0., 0., 1.).unwrap());
        let canvas = canvas_bounds(window, cx);
        let viewport_w: f32 = canvas.size.width.into();
        let viewport_h: f32 = canvas.size.height.into();
        // 2x1: scale 88, thumb 176x88, offset (16,0), box centred at 26, top pad 16.
        window.click_at(
            "navigator-hitbox",
            point(px(26. + 16. + 88.), px(16. + 44.)),
            cx,
        );
        window.render_frame(cx);
        let centred = camera(&content, cx);
        assert!((centred.x - (viewport_w / 2. - 1.)).abs() < 1e-3);
        assert!((centred.y - (viewport_h / 2. - 0.5)).abs() < 1e-3);
        assert!((centred.zoom - 1.).abs() < 1e-6);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn edge_proximity_pans_the_camera_during_a_paint_drag(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(800, 600, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = crate::state::ToolId::Brush
            });
            app.set_camera(Camera::new(10., 10., 1.).unwrap(), cx);
        });
        window.render_frame(cx);
        let bounds = canvas_bounds(window, cx);
        let start = point(
            px(f32::from(bounds.origin.x) + 10. + 20.),
            px(f32::from(bounds.origin.y) + 10. + 20.),
        );
        let near_right = point(
            px(f32::from(bounds.origin.x) + 10. + 760.),
            px(f32::from(bounds.origin.y) + 10. + 300.),
        );
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: near_right,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content.read(cx).edge_scroll_active_for_test(),
            "a paint drag inside the edge zone starts the loop"
        );
        let before = camera(&content, cx);
        let moved = content.update(cx, |app, cx| app.edge_scroll_step_for_test(0.1, cx));
        assert!(moved, "the edge tick keeps scrolling");
        let after = camera(&content, cx);
        assert!(
            after.x < before.x,
            "the right edge pans the camera left: {} -> {}",
            before.x,
            after.x
        );

        // A stalled timer must not turn into a teleport when it resumes.
        let before_huge = camera(&content, cx);
        let moved = content.update(cx, |app, cx| app.edge_scroll_step_for_test(10.0, cx));
        assert!(moved, "the clamped tick still scrolls");
        let after_huge = camera(&content, cx);
        assert!(
            (before_huge.x - after_huge.x).abs() < 100.0,
            "a 10 s dt is clamped to one small pan: {} -> {}",
            before_huge.x,
            after_huge.x
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: near_right,
                ..Default::default()
            }),
            cx,
        );
        assert!(!content.read(cx).edge_scroll_active_for_test());
    })
    .expect("test window remains open");
}

/// Navigator clicks map to the document point under them at 260px and 298px.
#[gpui_kit::test]
fn navigator_click_centres_the_clicked_document_point(cx: &mut gpui_kit::TestAppContext) {
    for width in [1366.0_f32, 1536.0] {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app_sized(cx, &directory, width);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let (doc_w, doc_h) = {
                let app = content.read(cx);
                app.active_document
                    .as_ref()
                    .expect("fixture document")
                    .canvas
                    .dimensions()
            };
            let (doc_w, doc_h) = (doc_w as f32, doc_h as f32);
            let layout = crate::display::canvas_bridge::navigator_layout(doc_w, doc_h)
                .expect("the fixture has a navigator layout");
            let nav = content
                .read(cx)
                .navigator_bounds
                .get()
                .expect("the navigator is laid out");
            // The 208px box is centred horizontally; only the top pads vertically.
            let origin_x = f32::from(nav.origin.x) + (f32::from(nav.size.width) - 208.0) / 2.0;
            let origin_y = f32::from(nav.origin.y) + 16.0;
            let viewport_w = content.read(cx).viewport_size().expect("canvas laid out").0;

            let centre = point(
                px(origin_x + layout.offset_x + layout.width / 2.0),
                px(origin_y + layout.offset_y + layout.height / 2.0),
            );
            assert!(
                content.update(cx, |app, cx| app.navigator_pan_to(centre, cx)),
                "width {width}: the centre click is accepted"
            );
            let after_centre = camera(&content, cx);
            let centre_doc_x = (viewport_w / 2.0 - after_centre.x) / after_centre.zoom;
            assert!(
                (centre_doc_x - doc_w / 2.0).abs() < 0.01,
                "width {width}: the centre click maps to {centre_doc_x}, not the document centre {}",
                doc_w / 2.0
            );

            let right_edge = point(
                px(origin_x + layout.offset_x + layout.width - 1.0),
                px(origin_y + layout.offset_y + layout.height / 2.0),
            );
            assert!(
                content.update(cx, |app, cx| app.navigator_pan_to(right_edge, cx)),
                "width {width}: a click on the right edge is accepted"
            );
            let after_edge = camera(&content, cx);
            let edge_doc_x = (viewport_w / 2.0 - after_edge.x) / after_edge.zoom;
            let expected = (layout.width - 1.0) / layout.scale;
            assert!(
                (edge_doc_x - expected).abs() < 0.01,
                "width {width}: the right-edge click maps to {edge_doc_x}, expected {expected}"
            );
        })
        .expect("test window remains open");
    }
}

/// The Navigator preview pans on drag and clamps at the document edge.
#[gpui_kit::test]
fn navigator_drag_pans_and_clamps_at_the_document_edge(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        let viewport_w = content.read(cx).viewport_size().expect("canvas laid out").0;
        set_camera(
            &content,
            cx,
            Camera::new(0.0, 0.0, 1.0).expect("valid camera"),
        );
        window.render_frame(cx);
        let (doc_w, doc_h) = {
            let app = content.read(cx);
            let (w, h) = app
                .active_document
                .as_ref()
                .expect("fixture document")
                .canvas
                .dimensions();
            (w as f32, h as f32)
        };
        let layout = crate::display::canvas_bridge::navigator_layout(doc_w, doc_h)
            .expect("the fixture has a navigator layout");
        let nav = content
            .read(cx)
            .navigator_bounds
            .get()
            .expect("the navigator is laid out");
        let origin_x = f32::from(nav.origin.x) + (f32::from(nav.size.width) - 208.0) / 2.0;
        let origin_y = f32::from(nav.origin.y) + 16.0;
        let centre = point(
            px(origin_x + layout.offset_x + layout.width / 2.0),
            px(origin_y + layout.offset_y + layout.height / 2.0),
        );
        let before = camera(&content, cx);

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: centre,
                ..Default::default()
            }),
            cx,
        );
        // Far past the right edge: the drag clamps instead of dropping.
        let far = point(
            px(origin_x + layout.offset_x + layout.width + 400.0),
            centre.y,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: far,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                modifiers: Default::default(),
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: far,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let after = camera(&content, cx);
        assert!(
            after.x < before.x,
            "dragging right pans the camera left: {before:?} -> {after:?}"
        );
        let expected_x = viewport_w / 2.0 - doc_w * after.zoom;
        assert!(
            (after.x - expected_x).abs() < 0.01,
            "the drag clamps at the document edge: x={} expected {expected_x}",
            after.x
        );
    })
    .expect("test window remains open");
}

/// The Navigator header is a tab strip with Fit and a collapse chevron on the right.
#[gpui_kit::test]
fn navigator_header_is_a_tab_strip(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let section = window.find("navigator").bounds();
        let tab = window.find("navigator-tab").bounds();
        let collapse = window.find("navigator-collapse").bounds();
        let fit = window.find("navigator-fit").bounds();
        assert!(
            (tab.origin.x - section.origin.x).abs() < gpui_kit::px(1.0),
            "the tab is flush left: tab={tab:?} section={section:?}"
        );
        assert!(
            (f32::from(tab.size.height) - 37.0).abs() < 0.01,
            "the tab fills the 38px header minus its 1px border: {tab:?}"
        );
        assert!(
            fit.origin.x > tab.origin.x + tab.size.width,
            "fit is right of the tab"
        );
        assert!(
            collapse.origin.x >= fit.origin.x + fit.size.width,
            "the chevron trails fit"
        );

        window.click("navigator-collapse", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .navigator_collapsed,
            "the chevron collapses the Navigator"
        );
        assert!(
            window.try_find("navigator-fit").is_none(),
            "collapsed hides fit"
        );
        assert!(window.try_find("navigator-tab").is_some(), "the tab stays");

        window.click("navigator-tab", cx);
        window.render_frame(cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .navigator_collapsed,
            "the tab reopens the Navigator"
        );
        assert!(window.try_find("navigator-fit").is_some());
    })
    .expect("test window remains open");
}

/// A press in the Navigator's letterbox padding arms no pan drag.
#[gpui_kit::test]
fn navigator_padding_press_arms_no_pan(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        set_camera(
            &content,
            cx,
            Camera::new(0.0, 0.0, 1.0).expect("valid camera"),
        );
        window.render_frame(cx);
        let nav = content
            .read(cx)
            .navigator_bounds
            .get()
            .expect("the navigator is laid out");
        let before = camera(&content, cx);
        let padding = point(
            px(f32::from(nav.origin.x) + 6.0),
            px(f32::from(nav.origin.y) + f32::from(nav.size.height) - 6.0),
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: padding,
                ..Default::default()
            }),
            cx,
        );
        let centre = point(
            px(f32::from(nav.origin.x) + f32::from(nav.size.width) / 2.0),
            px(f32::from(nav.origin.y) + f32::from(nav.size.height) / 2.0),
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: centre,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                modifiers: Default::default(),
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: centre,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let after = camera(&content, cx);
        assert_eq!(
            (after.x, after.y),
            (before.x, before.y),
            "a rejected press must not arm panning"
        );
    })
    .expect("test window remains open");
}

/// Space pans from anywhere in the shell, even after a dock slider took focus.
#[gpui_kit::test]
fn space_pans_after_a_dock_slider_takes_focus(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
            app.set_camera(Camera::new(0., 0., 1.).unwrap(), cx);
        });
        window.render_frame(cx);
        window.click("prop-opacity-track", cx);
        window.render_frame(cx);
        let space = || gpui_kit::Keystroke {
            modifiers: Modifiers::default(),
            key: "space".to_string(),
            key_char: None,
        };
        dispatch(
            window,
            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: space(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        let bounds = canvas_bounds(window, cx);
        let start = centre(bounds);
        let end = point(px(f32::from(start.x) + 15.), px(f32::from(start.y) + 25.));
        dispatch(
            window,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                ..Default::default()
            }),
            cx,
        );
        dispatch(
            window,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                ..Default::default()
            }),
            cx,
        );
        let panned = camera(&content, cx);
        assert!((panned.x - 15.).abs() < 1e-3, "x={}", panned.x);
        assert!((panned.y - 25.).abs() < 1e-3, "y={}", panned.y);
        dispatch(
            window,
            PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke: space() }),
            cx,
        );
    })
    .expect("test window remains open");
}
