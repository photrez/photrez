use super::canvas_input::{
    drag_doc, history_cursor, layer_rows, mount_archive_app, page, select_layer, set_tool,
    tab_to_canvas, unlock_background_transform,
};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;

fn new_doc(content: &Entity<App>, cx: &mut gpui_kit::App, width: u32, height: u32) {
    content.update(cx, |app, cx| {
        app.create_document(width, height, cx)
            .expect("blank document");
        app.state_for_test()
            .update(cx, |state, _| state.active_tool = ToolId::Move);
    });
    // A blank document starts on the pinned Background; transform tests need
    // a movable, document-sized layer.
    unlock_background_transform(content, cx);
}

fn transform(content: &Entity<App>, cx: &mut gpui_kit::App) -> (f64, f64, f64, f64, f64) {
    content
        .read(cx)
        .selected_transform_for_test(cx)
        .expect("selected layer")
}

#[gpui_kit::test]
fn dragging_the_se_corner_scales_the_layer_proportionally(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        window.render_frame(cx);
        let before = transform(&content, cx);
        drag_doc(window, (400, 300), (400.0, 300.0), (440.0, 330.0), cx);
        let after = transform(&content, cx);
        assert!(
            after.2 > before.2 + 0.05 && after.3 > before.3 + 0.05,
            "resize must grow both axes: {before:?} -> {after:?}"
        );
        assert!(
            (after.2 - after.3).abs() < 1e-3,
            "the default aspect lock keeps the ratio: {after:?}"
        );
        assert_eq!(after.4, before.4, "resize must not rotate");
    })
    .expect("test window remains open");
}

/// A corner drag paints, in the same render, a preview that covers the frame
/// the user sees, and never changes the canvas size. A queued or stale
/// preview would show the layer at another size for a frame, which reads as
/// the layer jumping bigger and smaller while the pointer moves.
#[gpui_kit::test]
fn corner_drag_preview_matches_the_frame_it_is_drawn_with(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        // Wider than the viewport, so the preview runs at display scale.
        new_doc(&content, cx, 1600, 1200);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (1600, 1200));
        let corner = (1600.0, 1200.0);
        let start =
            super::canvas_input::window_point(bounds, placement, (1600, 1200), corner.0, corner.1);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        // The reported gesture: a straight NE/SW run through the SE corner.
        let mut last = start;
        for step in 0..5 {
            let d = match step {
                0 => 0.0,
                1 => 30.0,
                2 => 60.0,
                3 => 30.0,
                _ => 0.0,
            };
            let position = super::canvas_input::window_point(
                bounds,
                placement,
                (1600, 1200),
                corner.0 + d * 0.5,
                corner.1 - d * 0.5,
            );
            last = position;
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
                cx,
            );
            window.render_frame(cx);
            let app = content.read(cx);
            let active = app.active_document.as_ref().expect("active document");
            assert_eq!(
                active.canvas.dimensions(),
                (1600, 1200),
                "a live preview must never resize the canvas"
            );
            let patch = active
                .canvas
                .preview_patch_rects()
                .into_iter()
                .next()
                .expect("the rendered frame carries the preview pixels");
            let drag = app.transform_drag_for_test().expect("live drag");
            let (fx, fy, fw, fh) =
                super::transform_geometry::layer_aabb(&drag.preview, drag.width, drag.height);
            // The patch covers the frame, clipped to the document.
            let left = (fx.floor() - 1.0).max(0.0);
            let top = (fy.floor() - 1.0).max(0.0);
            let right = (fx + fw).ceil().min(1600.0);
            let bottom = (fy + fh).ceil().min(1200.0);
            assert!(
                f64::from(patch.0) <= left
                    && f64::from(patch.1) <= top
                    && f64::from(patch.0 + patch.2) >= right - 1.0
                    && f64::from(patch.1 + patch.3) >= bottom - 1.0,
                "step {step}: preview {patch:?} must cover the frame ({fx}, {fy}, {fw}, {fh})"
            );
        }
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: last,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn dragging_outside_a_corner_rotates_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        window.render_frame(cx);
        let before = transform(&content, cx);
        assert_eq!(before.4, 0.0);
        drag_doc(window, (400, 300), (200.0, -30.0), (350.0, 150.0), cx);
        let after = transform(&content, cx);
        assert!(
            (after.4 - 90.0).abs() < 1e-3,
            "the rotation drag must land at 90 degrees: {after:?}"
        );
        assert!((after.2 - before.2).abs() < 1e-6);
        assert!((after.3 - before.3).abs() < 1e-6);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn transform_drag_previews_before_commit_and_undo_restores(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let mut before = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut preview = photrez_core::document::content::Transform2D {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
    };
    let mut moved = gpui_kit::Point::default();
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        window.render_frame(cx);
        before = transform(&content, cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        moved = super::canvas_input::window_point(bounds, placement, (200, 150), 100.0, 90.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        preview = content
            .read(cx)
            .transform_drag_for_test()
            .expect("drag is live")
            .preview
            .clone();
        assert!(
            (preview.x - (before.0 + 40.0)).abs() < 1e-3
                && (preview.y - (before.1 + 30.0)).abs() < 1e-3,
            "preview follows the pointer: {preview:?}"
        );
    })
    .expect("test window remains open");
    // The pixel composite runs in the background; park until it installs.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        let (has_live_preview, expected) = {
            let app = content.read(cx);
            let active = app.active_document.as_ref().expect("active document");
            let live_preview = matches!(
                active.canvas.read_region_rgba(0, 0, 200, 150),
                Err(crate::display::canvas_bridge::FrameError::PendingPreviews)
            );
            let loaded = app
                .sessions
                .get(&active.doc_id)
                .expect("active session")
                .loaded_document();
            let mut expected_content = loaded.content_snapshot().to_ptz_content();
            let drag = app.transform_drag_for_test().expect("live drag");
            let layer = expected_content
                .layers
                .iter_mut()
                .find(|layer| layer.id == drag.layer_id)
                .expect("dragged layer");
            assert!(matches!(
                &layer.layer_type,
                photrez_core::document::content::LayerType::Raster
            ));
            layer.transform = preview.clone();
            let expected = photrez_core::render::compositor::composite_layers_with_font_data(
                &expected_content,
                &loaded.document,
                Some(crate::INTER),
            )
            .expect("composite canonical preview");
            (live_preview, expected.pixels)
        };
        assert!(has_live_preview, "the drag uses a live display overlay");
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        let committed = transform(&content, cx);
        assert!((committed.0 - preview.x).abs() < 1e-6);
        assert!((committed.1 - preview.y).abs() < 1e-6);
        let actual = content
            .read(cx)
            .active_document
            .as_ref()
            .expect("active document")
            .canvas
            .read_region_rgba(0, 0, 200, 150)
            .expect("read committed canvas pixels");
        assert_eq!(actual, expected, "commit preserves the displayed preview");
        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo");
        });
        let undone = transform(&content, cx);
        assert!((undone.0 - before.0).abs() < 1e-9);
        assert!((undone.1 - before.1).abs() < 1e-9);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn alt_drag_duplicates_the_layer_and_moves_the_copy(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        window.render_frame(cx);
        assert_eq!(content.read(cx).active_core_layer_count_for_test(), Some(1));
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 100.0, 90.0);
        let alt = gpui_kit::Modifiers {
            alt: true,
            ..Default::default()
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                modifiers: alt,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                modifiers: alt,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                modifiers: alt,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test(),
            Some(2),
            "Alt+drag leaves the original and adds a copy"
        );
        let ids = content.read(cx).active_core_layer_ids_for_test();
        let copy_id = ids.first().expect("copy is first");
        let original_id = ids.get(1).expect("original is below");
        let copy = content
            .read(cx)
            .core_layer_pixels_for_test(copy_id)
            .expect("copy pixels");
        let original = content
            .read(cx)
            .core_layer_pixels_for_test(original_id)
            .expect("original pixels");
        assert_eq!(copy.2, original.2, "the copy inherits the pixels");
        let copy_transform = content.update(cx, |app, cx| {
            app.selected_transform_for_test(cx).expect("copy selected")
        });
        assert!((copy_transform.0 - 40.0).abs() < 1e-3);
        assert!((copy_transform.1 - 30.0).abs() < 1e-3);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn arrow_keys_nudge_the_selected_layer_in_move_mode(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        window.render_frame(cx);
        super::canvas_input::tab_to_canvas(window, cx);
        let before = transform(&content, cx);
        window.press("right", cx);
        let after = transform(&content, cx);
        assert!((after.0 - (before.0 + 1.0)).abs() < 1e-6);
        window.press("shift-down", cx);
        let after_shift = transform(&content, cx);
        assert!((after_shift.1 - (after.1 + 10.0)).abs() < 1e-6);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_snaps_to_the_canvas_edge_and_shows_a_guide(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        // One document pixel stays inside the 9.5 screen-px capture band at fit zoom.
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 61.0, 60.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        let drag = content.read(cx).transform_drag_for_test().expect("drag");
        assert!(
            drag.preview.x.abs() < 0.01,
            "the move snaps back to the canvas left edge: {}",
            drag.preview.x
        );
        assert!(
            content
                .read(cx)
                .snap_guides_for_test()
                .iter()
                .any(|(vertical, position)| *vertical && position.abs() < 1e-6),
            "a vertical guide is published at x=0"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

/// Shift projects a Move drag onto the nearest axis, locking the other one.
#[gpui_kit::test]
fn shift_move_constrains_the_drag_to_the_nearest_axis(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.snap_enabled = false);
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 160.0, 100.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                modifiers: gpui_kit::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
            cx,
        );
        let drag = content.read(cx).transform_drag_for_test().expect("drag");
        assert!(
            (drag.preview.y - drag.start.y).abs() < 1e-6,
            "the vertical component is locked: {} -> {}",
            drag.start.y,
            drag.preview.y
        );
        assert!(
            drag.preview.x > drag.start.x + 90.0,
            "the horizontal component keeps its projection: {} -> {}",
            drag.start.x,
            drag.preview.x
        );
    })
    .expect("test window remains open");
}

/// A short Shift drag keeps its axis even when guide snapping pulls the other one.
#[gpui_kit::test]
fn short_shift_move_keeps_its_axis_through_snapping(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        content.update(cx, |app, cx| {
            app.set_transform_field("num-x", 50.0, cx)
                .expect("x applies");
            app.set_transform_field("num-y", 1.0, cx)
                .expect("y applies");
            app.state_for_test().update(cx, |state, _| {
                state.snap_enabled = true;
                state.snap_to_canvas = true;
            });
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 61.0, 60.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                modifiers: gpui_kit::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
            cx,
        );
        let drag = content.read(cx).transform_drag_for_test().expect("drag");
        assert!(
            (drag.preview.y - drag.start.y).abs() < 1e-6,
            "the snapped canvas edge must not pull the locked axis: {} -> {}",
            drag.start.y,
            drag.preview.y
        );
        assert!(
            (drag.preview.x - drag.start.x - 1.0).abs() < 0.5,
            "the free axis keeps its pointer delta: {} -> {}",
            drag.start.x,
            drag.preview.x
        );
        assert!(
            !content
                .read(cx)
                .snap_guides_for_test()
                .iter()
                .any(|(vertical, _)| !vertical),
            "the discarded horizontal guide is not published"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_selection_drag_moves_every_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Shape);
        });
        window.render_frame(cx);
        drag_doc(window, (400, 300), (50.0, 50.0), (250.0, 200.0), cx);
        content.update(cx, |app, cx| {
            app.duplicate_selected_layer_id(cx)
                .expect("second movable layer");
            app.select_all_layers(cx);
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Move;
                state.snap_enabled = false;
            });
        });
        window.render_frame(cx);
        let before: Vec<(String, f64, f64)> = content.update(cx, |app, _| {
            let doc_id = app.active_doc_id().unwrap();
            let content = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            content
                .layers
                .iter()
                .filter(|layer| layer.is_background != Some(true))
                .map(|layer| (layer.id.clone(), layer.transform.x, layer.transform.y))
                .collect()
        });
        drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 170.0), cx);
        content.update(cx, |app, _| {
            let doc_id = app.active_doc_id().unwrap();
            let content = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            assert_eq!(content.layers.len(), 3);
            for (id, x, y) in before {
                let layer = content.layers.iter().find(|layer| layer.id == id).unwrap();
                assert!(
                    (layer.transform.x - (x + 40.0)).abs() < 1e-3
                        && (layer.transform.y - (y + 20.0)).abs() < 1e-3,
                    "{id} moved to {:?} from {:?}",
                    (layer.transform.x, layer.transform.y),
                    (x, y)
                );
            }
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn transform_drag_publishes_and_clears_the_hud(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 300));
        let start = super::canvas_input::window_point(bounds, placement, (400, 300), 400.0, 300.0);
        let moved = super::canvas_input::window_point(bounds, placement, (400, 300), 440.0, 320.0);
        let modifiers = gpui_kit::Modifiers::default();

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                modifiers,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            let hud = state.hud.expect("resize HUD");
            assert_eq!(hud.mode, crate::state::HudMode::Resize);
            assert!(hud.a > 400.0 && hud.b > 300.0, "W/H follow the preview");
        }
        assert!(window.try_find("transform-hud").is_some());

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).hud.is_none(),
            "release clears the HUD"
        );
        assert!(window.try_find("transform-hud").is_none());
    })
    .expect("test window remains open");
}

fn draw_two_shapes(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
) -> (u64, u64) {
    content.update(cx, |app, cx| {
        app.create_document(200, 150, cx).expect("blank document");
    });
    super::canvas_input::set_tool(content, cx, ToolId::Shape, 1.0);
    window.render_frame(cx);
    drag_doc(window, (200, 150), (10.0, 10.0), (80.0, 80.0), cx);
    // The second press starts outside the selected shape's adaptive rotate
    // ring (31 px for a 70 px frame), so the Shape tool draws again instead
    // of starting a rotation.
    drag_doc(window, (200, 150), (120.0, 10.0), (190.0, 80.0), cx);
    super::canvas_input::set_tool(content, cx, ToolId::Move, 1.0);
    window.render_frame(cx);
    // Newest-first projection: the second drag is row 0, the first is row 1.
    let row = |index: usize| {
        content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .filter(|row| row.name == "Shape")
            .nth(index)
            .map(|row| row.id)
            .unwrap_or_else(|| panic!("shape row {index}"))
    };
    (row(1), row(0))
}

fn selected_rows(content: &Entity<App>, cx: &mut gpui_kit::App) -> Vec<u64> {
    content
        .read(cx)
        .state_for_test()
        .read(cx)
        .selected_layers
        .clone()
}

fn select_rows(content: &Entity<App>, cx: &mut gpui_kit::App, rows: Vec<u64>) {
    let primary = rows.last().copied().unwrap_or(0);
    content.update(cx, |app, cx| {
        app.state_for_test().update(cx, |state, _| {
            state.selected_layer = primary;
            state.selected_layers = rows;
        });
    });
}

#[gpui_kit::test]
fn move_drag_on_empty_canvas_marquees_the_overlapping_layers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (a, b) = draw_two_shapes(window, &content, cx);
        drag_doc(window, (200, 150), (5.0, 5.0), (85.0, 85.0), cx);
        assert_eq!(
            selected_rows(&content, cx),
            vec![a],
            "the marquee replaces the selection with the layers it overlaps"
        );
        assert!(
            !selected_rows(&content, cx).contains(&b),
            "the right-hand box is outside the marquee"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selected_layer,
            a,
            "the marquee syncs the primary row to its selection"
        );
        assert!(
            content.read(cx).move_marquee_for_test().is_none(),
            "release ends the session"
        );
        // Clear the selection so the next press cannot land on a handle.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers.clear();
                state.selected_layer = 0;
            });
        });
        window.render_frame(cx);
        drag_doc(window, (200, 150), (2.0, 2.0), (190.0, 90.0), cx);
        let selected = selected_rows(&content, cx);
        assert_eq!(
            selected.len(),
            2,
            "a wider marquee covers both boxes: selected={selected:?} a={a} b={b}"
        );
        assert!(selected.contains(&a) && selected.contains(&b));
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .multi_bounds
                .is_some(),
            "a multi selection projects the union bounds"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_empty_click_clears_the_layer_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        draw_two_shapes(window, &content, cx);
        let (bounds, placement) = page(window, (200, 150));
        let empty = super::canvas_input::window_point(bounds, placement, (200, 150), 5.0, 140.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            selected_rows(&content, cx).is_empty(),
            "a sub-threshold, non-additive press deselects every row"
        );
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).selected_layer,
            0,
            "native has no null primary"
        );
        assert!(state.read(cx).multi_bounds.is_none());
    })
    .expect("test window remains open");
}

/// A group gesture commits one entry. This fixture uses two unlocked shape
/// layers; the background is not part of the moving set.
#[gpui_kit::test]
fn a_group_move_commits_one_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Shape);
        });
        window.render_frame(cx);
        drag_doc(window, (400, 300), (20.0, 20.0), (120.0, 100.0), cx);
        window.render_frame(cx);
        drag_doc(window, (400, 300), (240.0, 180.0), (340.0, 280.0), cx);
        content.update(cx, |app, cx| {
            app.select_all_layers(cx);
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Move);
        });
        window.render_frame(cx);
        let before = history_cursor(&content, cx);
        drag_doc(window, (400, 300), (300.0, 250.0), (330.0, 270.0), cx);
        assert_eq!(
            history_cursor(&content, cx) - before,
            1,
            "a group move commits one history entry, not one per member"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_layer_move_starts_while_the_transform_controls_are_hidden(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (a, _) = draw_two_shapes(window, &content, cx);
        select_rows(&content, cx, vec![a]);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.show_transform_controls = false;
                state.move_auto_select = false;
            });
        });
        super::canvas_input::set_tool(&content, cx, ToolId::Move, 1.0);
        let before = transform(&content, cx);
        drag_doc(window, (200, 150), (30.0, 30.0), (46.0, 44.0), cx);
        let after = transform(&content, cx);
        assert!(
            (after.0 - before.0).abs() > 1.0 && (after.1 - before.1).abs() > 1.0,
            "hiding the controls still moves the layer: before={before:?} after={after:?}"
        );
    })
    .expect("test window remains open");
}

/// Once the canvas empty click clears the selection, the panel controls that
/// act on the active layer add no history and change nothing.
#[gpui_kit::test]
fn controls_with_no_selection_do_nothing(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        draw_two_shapes(window, &content, cx);
        let (bounds, placement) = page(window, (200, 150));
        let empty = super::canvas_input::window_point(bounds, placement, (200, 150), 5.0, 140.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            selected_rows(&content, cx).is_empty(),
            "the empty click clears the selection"
        );
        let history = history_cursor(&content, cx);
        window.click("layer-action-1", cx);
        window.click("layer-opacity-trigger", cx);
        window.click("layer-blend-cycle", cx);
        window.render_frame(cx);
        assert_eq!(
            history_cursor(&content, cx),
            history,
            "no legacy-active control writes while the selection is empty"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .is_empty(),
            "the panel does not conjure a selection while acting"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shift_drag_marquee_adds_layers_to_the_existing_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (a, b) = draw_two_shapes(window, &content, cx);
        // The primary sits far from the press so the transform rotate band
        // (ROTATE_THRESHOLD_PX) does not claim the empty-canvas press first.
        select_rows(&content, cx, vec![b]);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 5.0, 5.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 185.0, 85.0);
        let modifiers = gpui_kit::Modifiers {
            shift: true,
            ..Default::default()
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        let selected = selected_rows(&content, cx);
        assert_eq!(selected.len(), 2, "an additive marquee unions both ids");
        assert_eq!(
            selected[0], b,
            "an additive marquee keeps the initial ids ahead of the hits"
        );
        assert!(selected.contains(&a));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        assert_eq!(
            selected_rows(&content, cx),
            selected,
            "releasing an additive session keeps the selection"
        );
        let empty = super::canvas_input::window_point(bounds, placement, (200, 150), 5.0, 140.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                modifiers,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: empty,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
        assert_eq!(
            selected_rows(&content, cx),
            selected,
            "an additive press never clears the selection"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cancelling_a_move_marquee_restores_the_initial_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let (a, b) = draw_two_shapes(window, &content, cx);
        // Same rotate-band guard as the additive test: the primary is the
        // far box so the press starts the marquee, not a handle drag.
        select_rows(&content, cx, vec![b]);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 5.0, 5.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 190.0, 90.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let selected = selected_rows(&content, cx);
        assert!(
            selected.len() == 2 && selected.contains(&a) && selected.contains(&b),
            "the drag selects both boxes before cancel: {selected:?}"
        );
        let rect = content
            .read(cx)
            .move_marquee_for_test()
            .expect("the live marquee paints past the drag threshold");
        assert!(
            (rect.0 - 5.0).abs() < 0.5
                && (rect.1 - 5.0).abs() < 0.5
                && (rect.2 - 185.0).abs() < 0.5
                && (rect.3 - 85.0).abs() < 0.5,
            "the overlay rect is the document-space drag box: {rect:?}"
        );
        content.update(cx, |app, cx| app.cancel_canvas_gesture(cx));
        assert_eq!(
            selected_rows(&content, cx),
            vec![b],
            "cancel restores the pre-drag selection"
        );
        assert!(content.read(cx).move_marquee_for_test().is_none());
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert_eq!(
            selected_rows(&content, cx),
            vec![b],
            "the cancelled capture's release must not clear the selection"
        );
    })
    .expect("test window remains open");
}

fn selected_core_id(content: &Entity<App>, cx: &gpui_kit::App) -> String {
    content
        .read(cx)
        .selected_layer_for_cursor(cx)
        .expect("the fixture selects a layer")
        .1
        .id
}

/// Repeating a transform field at the value it already holds must not add a
/// history row.
#[gpui_kit::test]
fn an_unchanged_transform_field_adds_no_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        new_doc(&content, cx, 400, 300);
        // The new document starts on a position-locked Background, which
        // refuses a position edit before the ghost path is reached.
        content.update(cx, |app, cx| app.add_empty_layer(cx));
        let cursor_before = history_cursor(&content, cx);
        let x = transform(&content, cx).0;
        content.update(cx, |app, cx| {
            app.set_transform_field("num-x", x, cx)
                .expect("the field commits");
        });
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a field at its current value must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// Reset on an identity transform changes nothing, so it must not add a
/// history row.
#[gpui_kit::test]
fn resetting_an_identity_transform_adds_no_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        new_doc(&content, cx, 400, 300);
        let cursor_before = history_cursor(&content, cx);
        content.update(cx, |app, cx| {
            app.reset_selected_transform(cx).expect("reset commits");
        });
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a reset with nothing to reset must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// A locked layer must not move from a canvas drag, including the background
/// position lock. The Move bar fields already refuse a locked layer.
#[gpui_kit::test]
fn a_locked_layer_cannot_be_moved_from_the_canvas(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        let core_id = selected_core_id(&content, cx);
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        let before = transform(&content, cx);
        let cursor_before = history_cursor(&content, cx);
        drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 180.0), cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a locked layer must not move from a canvas drag"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a refused drag must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// The background layer carries a position lock. A canvas drag must not move
/// it, or the Background invariant that the stacking order relies on breaks.
#[gpui_kit::test]
fn a_position_locked_layer_cannot_be_moved_from_the_canvas(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Move);
        });
        assert!(
            content
                .read(cx)
                .selected_layer_for_cursor(cx)
                .expect("the blank document selects its Background")
                .1
                .lock_position
                .unwrap_or(false),
            "the blank document's Background carries the position lock"
        );
        window.render_frame(cx);
        let before = transform(&content, cx);
        let cursor_before = history_cursor(&content, cx);
        drag_doc(window, (400, 300), (200.0, 150.0), (240.0, 180.0), cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a position-locked layer must not move from a canvas drag"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a refused drag must not add a history entry"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_background_layer_refuses_resize_rotate_and_numeric_edits(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Move);
        });
        window.render_frame(cx);
        let before = transform(&content, cx);
        let cursor_before = history_cursor(&content, cx);

        content.update(cx, |app, cx| {
            for (id, value) in [
                ("num-x", 10.0),
                ("num-y", 10.0),
                ("num-w", 100.0),
                ("num-h", 100.0),
                ("num-r", 45.0),
            ] {
                app.set_transform_field(id, value, cx)
                    .unwrap_or_else(|error| panic!("{id} refused with {error}"));
            }
        });
        assert_eq!(
            transform(&content, cx),
            before,
            "a Background must refuse numeric transform fields"
        );

        // Resize from the SE corner.
        drag_doc(window, (400, 300), (400.0, 300.0), (440.0, 330.0), cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a Background must refuse a corner resize"
        );

        // Rotate from the band above the top edge.
        drag_doc(window, (400, 300), (200.0, -50.0), (250.0, -40.0), cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a Background must refuse a rotate drag"
        );

        // A refused drag falls through to the marquee; re-select before the nudge.
        let (rows, _) = layer_rows(&content, cx);
        select_layer(&content, cx, rows[0].id);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        window.press("right", cx);
        window.render_frame(cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a Background must refuse the arrow nudge"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "refused transforms add no history"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_background_role_without_stored_locks_refuses_reset_nudge_and_move(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with_legacy_background(),
    );
    cx.update_window(window.into(), |_, window, cx| {
        let (rows, _) = layer_rows(&content, cx);
        let bottom = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("bottom"))
            .expect("the Background row exists")
            .id;
        select_layer(&content, cx, bottom);
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.active_tool = ToolId::Move);
        });
        window.render_frame(cx);
        let before = transform(&content, cx);
        assert_eq!(before.0, 1.0, "the fixture Background starts moved");
        let cursor_before = history_cursor(&content, cx);

        content.update(cx, |app, cx| {
            app.reset_selected_transform(cx)
                .expect("a refusal is not an error");
        });
        assert_eq!(
            transform(&content, cx),
            before,
            "reset must refuse a Background whose locks are not stored"
        );

        tab_to_canvas(window, cx);
        window.press("right", cx);
        window.render_frame(cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "nudge must refuse a Background whose locks are not stored"
        );

        drag_doc(window, (2, 1), (1.5, 0.5), (1.8, 0.5), cx);
        // A refused press falls through to the marquee; read the Background again.
        select_layer(&content, cx, bottom);
        window.render_frame(cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "a canvas move must refuse a Background whose locks are not stored"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "refused transforms add no history"
        );
    })
    .expect("test window remains open");
}

/// A position lock stops X/Y but leaves scale edits available, as core does.
#[gpui_kit::test]
fn a_position_lock_still_allows_size_edits(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        let core_id = selected_core_id(&content, cx);
        content.update(cx, |app, cx| {
            app.toggle_layer_lock(core_id, photrez_core::protocol::LockKind::Position, cx);
        });
        let before = transform(&content, cx);
        drag_doc(window, (400, 300), (0.0, 0.0), (40.0, 30.0), cx);
        let resized = transform(&content, cx);
        assert_eq!(
            (resized.0, resized.1),
            (before.0, before.1),
            "a position lock keeps X/Y through a resize"
        );
        assert!(
            resized.2 < before.2 && resized.3 < before.3,
            "the resize still commits its scale: {before:?} -> {resized:?}"
        );
        content.update(cx, |app, cx| {
            app.set_transform_field("num-w", 200.0, cx)
                .expect("the size field commits");
        });
        let after = transform(&content, cx);
        assert!(
            (after.2 - 0.5).abs() < 1e-9,
            "a position lock keeps the width editable: {before:?} -> {after:?}"
        );
    })
    .expect("test window remains open");
}

/// The arrow-key nudge reads the same transform as the Move bar, so a locked
/// layer must ignore it too.
#[gpui_kit::test]
fn arrow_keys_do_not_move_a_locked_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        let core_id = selected_core_id(&content, cx);
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let before = transform(&content, cx);
        let cursor_before = history_cursor(&content, cx);
        window.press("right", cx);
        window.render_frame(cx);
        assert_eq!(
            transform(&content, cx),
            before,
            "arrow keys must not move a locked layer"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before,
            "a refused nudge must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// During a resize drag the cursor must keep describing the handle even after
/// the pointer leaves the canvas, as it does while the drag stays inside.
#[gpui_kit::test]
fn a_resize_drag_keeps_its_cursor_outside_the_canvas(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 300);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 300));
        let start = super::canvas_input::window_point(bounds, placement, (400, 300), 400.0, 300.0);
        let outside = bounds.origin
            + gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) + 200.0),
                gpui_kit::px(f32::from(bounds.size.height) + 200.0),
            );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: outside,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            crate::input_policy::CursorPolicy::ResizeNwse,
            "the resize cursor survives outside the canvas during the drag"
        );
    })
    .expect("test window remains open");
}

/// The View menu's Snap to Canvas row gates guide collection for the edge drag.
#[gpui_kit::test]
fn turning_off_snap_to_canvas_stops_the_edge_guide(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 200, 150);
        window.render_frame(cx);
        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-snap-canvas", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).snap_to_canvas,
            "the row turns canvas snapping off"
        );
        let (bounds, placement) = page(window, (200, 150));
        let start = super::canvas_input::window_point(bounds, placement, (200, 150), 60.0, 60.0);
        let moved = super::canvas_input::window_point(bounds, placement, (200, 150), 63.0, 60.0);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: moved,
                ..Default::default()
            }),
            cx,
        );
        let drag = content.read(cx).transform_drag_for_test().expect("drag");
        assert!(
            drag.preview.x > 0.01,
            "the move keeps its raw offset without a canvas snap: {}",
            drag.preview.x
        );
        assert!(
            content.read(cx).snap_guides_for_test().is_empty(),
            "no guide is published when canvas snapping is off"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: moved,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
}

/// The View menu's Snap to Layers row gates guide collection for the drag.
#[gpui_kit::test]
fn turning_off_snap_to_layers_stops_the_layer_guide(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
            app.state_for_test()
                .update(cx, |state, _| state.move_auto_select = false);
        });
        super::canvas_input::set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        drag_doc(window, (400, 300), (50.0, 50.0), (100.0, 90.0), cx);
        super::canvas_input::set_tool(&content, cx, ToolId::Move, 1.0);
        content.update(cx, |app, cx| app.add_empty_layer(cx));
        window.render_frame(cx);
        let empty_id = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .first()
            .and_then(|row| row.core_id.clone())
            .expect("the new empty layer is on top");
        let select_empty = |content: &Entity<App>, cx: &mut gpui_kit::App| {
            let row = content
                .read(cx)
                .state_for_test()
                .read(cx)
                .layers
                .iter()
                .find(|row| row.core_id.as_deref() == Some(empty_id.as_str()))
                .map(|row| row.id)
                .expect("the empty layer row");
            content.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layer = row;
                    state.selected_layers = vec![row];
                });
            });
        };
        select_empty(&content, cx);
        window.render_frame(cx);

        let (_, placement) = page(window, (400, 300));
        // Half the 6 screen-pixel snap threshold, in document units.
        let step = 3.0 / (placement.2 / 400.0);
        // Press and move, but keep the drag open: a release clears the guides.
        let drag = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, delta: f32| {
            let (bounds, placement) = page(window, (400, 300));
            let start =
                super::canvas_input::window_point(bounds, placement, (400, 300), 100.0, 200.0);
            let end = super::canvas_input::window_point(
                bounds,
                placement,
                (400, 300),
                100.0 + delta,
                200.0,
            );
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    button: gpui_kit::MouseButton::Left,
                    position: start,
                    ..Default::default()
                }),
                cx,
            );
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: end,
                    ..Default::default()
                }),
                cx,
            );
        };
        let release = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, delta: f32| {
            let (bounds, placement) = page(window, (400, 300));
            let position = super::canvas_input::window_point(
                bounds,
                placement,
                (400, 300),
                100.0 + delta,
                200.0,
            );
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                    button: gpui_kit::MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        };

        // First drag: the layer's left edge lands half a threshold past the shape edge.
        drag(window, cx, 50.0 + step);
        assert_eq!(
            content
                .read(cx)
                .transform_drag_for_test()
                .expect("drag")
                .layer_id,
            empty_id,
            "the drag targets the new empty layer"
        );
        let guides = content.read(cx).snap_guides_for_test().to_vec();
        assert!(
            guides
                .iter()
                .any(|(vertical, position)| *vertical && (*position - 50.0).abs() < 1e-6),
            "a vertical guide is published at the shape edge: {guides:?}"
        );
        release(window, cx, 50.0 + step);
        assert_eq!(
            content.read(cx).input_phase_for_test(),
            crate::input_policy::GesturePhase::Idle,
            "the release finishes the move gesture"
        );
        let snapped = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("selected layer")
            .0;
        assert!(
            (snapped - 50.0).abs() < 0.5,
            "the snapped move is committed: {snapped}"
        );

        window.click("menus.view", cx);
        window.render_frame(cx);
        window.click("menu-view-snap-layers", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).snap_to_layers,
            "the row turns layer snapping off"
        );

        select_empty(&content, cx);
        window.render_frame(cx);
        drag(window, cx, 20.0);
        assert_eq!(
            content
                .read(cx)
                .transform_drag_for_test()
                .expect("drag")
                .layer_id,
            empty_id,
            "the second drag targets the same layer"
        );
        let preview = content
            .read(cx)
            .transform_drag_for_test()
            .expect("drag")
            .preview
            .x;
        assert!(
            (preview - 70.0).abs() < 0.5,
            "the move keeps its raw offset without a layer snap: {preview}"
        );
        assert!(
            content
                .read(cx)
                .snap_guides_for_test()
                .iter()
                .all(|(vertical, _)| !vertical),
            "no vertical guide is published when layer snapping is off"
        );
        release(window, cx, 20.0);
    })
    .expect("test window remains open");
}

/// Active gestures declutter: Move hides the frame, Resize keeps only its
/// handle, and Rotate keeps the pin only when the press landed on it.
#[gpui_kit::test]
fn active_transform_gestures_declutter_the_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        new_doc(&content, cx, 400, 200);
        window.render_frame(cx);

        assert!(
            content.update(cx, |app, cx| app.begin_transform_drag(
                (200.0, 100.0),
                1.0,
                cx
            )),
            "a press inside the layer starts a Move"
        );
        assert!(
            content
                .update(cx, |app, cx| app.transform_frame_for_test(cx))
                .is_none(),
            "Move hides the box, handles and pin"
        );
        content.update(cx, |app, cx| {
            app.finish_transform_drag(cx);
        });

        assert!(
            content.update(cx, |app, cx| app.begin_transform_drag((0.0, 0.0), 1.0, cx)),
            "a press on the NW corner starts a Resize"
        );
        let frame = content
            .update(cx, |app, cx| app.transform_frame_for_test(cx))
            .expect("Resize keeps the frame outline");
        assert_eq!(
            frame.handles_visible,
            [true, false, false, false, false, false, false, false],
            "only the dragged handle paints"
        );
        assert!(!frame.show_pin, "Resize hides the rotate pin");
        content.update(cx, |app, cx| {
            app.finish_transform_drag(cx);
        });

        assert!(
            content.update(cx, |app, cx| app.begin_transform_drag(
                (-40.0, -10.0),
                1.0,
                cx
            )),
            "a press in the outer band starts a Rotate"
        );
        let frame = content
            .update(cx, |app, cx| app.transform_frame_for_test(cx))
            .expect("Rotate keeps the frame");
        assert!(
            !frame.handles_visible.iter().any(|visible| *visible),
            "Rotate hides all eight handles"
        );
        assert!(!frame.show_pin, "a band rotate hides the pin");
        content.update(cx, |app, cx| {
            app.finish_transform_drag(cx);
        });

        assert!(
            content.update(cx, |app, cx| app.begin_transform_drag(
                (200.0, -20.0),
                1.0,
                cx
            )),
            "a press on the pin starts a Rotate"
        );
        let frame = content
            .update(cx, |app, cx| app.transform_frame_for_test(cx))
            .expect("pin Rotate keeps the frame");
        assert!(frame.show_pin, "a pin rotate keeps the pin visible");
        assert!(!frame.handles_visible.iter().any(|visible| *visible));
    })
    .expect("test window remains open");
}

/// Resizing Text scales glyphs in one entry and leaves the transform at unit scale.
#[gpui_kit::test]
fn resizing_a_text_corner_scales_the_font_in_one_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = super::canvas_input::pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        let (_, layer) = content
            .update(cx, |app, cx| app.selected_layer_for_cursor(cx))
            .expect("the committed text layer is selected");
        let before_size = layer
            .text_data
            .as_ref()
            .expect("text data exists")
            .font_size;
        let entries_before = content.read(cx).state_for_test().read(cx).history.len();
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        let corner = (layer.transform.x + frame_w, layer.transform.y + frame_h);
        drag_doc(
            window,
            (w, h),
            (corner.0 as f32, corner.1 as f32),
            (corner.0 as f32 + 30.0, corner.1 as f32 + 30.0),
            cx,
        );
        window.render_frame(cx);

        let (_, after) = content
            .update(cx, |app, cx| app.selected_layer_for_cursor(cx))
            .expect("the text layer is still selected");
        let after_size = after
            .text_data
            .as_ref()
            .expect("text data survives")
            .font_size;
        assert!(
            after_size > before_size,
            "a corner drag grows the glyphs: {before_size} -> {after_size}"
        );
        assert_eq!(
            after.transform.scale_x, 1.0,
            "the transform scale stays unit"
        );
        assert_eq!(after.transform.scale_y, 1.0);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.history.len(),
            entries_before + 1,
            "the font and transform commit together"
        );
        assert_eq!(
            state.history.last().map(|row| row.label.as_str()),
            Some("Set Text Geometry"),
            "one combined core command owns the entry"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn group_drag_snaps_to_target_and_alt_bypasses(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("new doc");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            let rows = app.state_for_test().read(cx).layers.clone();
            let a_id = rows[0].core_id.clone().expect("layer A");
            let b_id = rows[1].core_id.clone().expect("layer B");
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            let patch = |x: f64, y: f64| photrez_core::protocol::TransformPatch {
                x,
                y,
                scale_x: 0.25,
                scale_y: 0.25,
                rotation: 0.0,
                flip_h: Some(false),
                flip_v: Some(false),
            };
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::GroupTransformLayers {
                    patches: vec![
                        photrez_core::protocol::TransformLayerEntry {
                            id: a_id.clone(),
                            transform: patch(20.0, 20.0),
                        },
                        photrez_core::protocol::TransformLayerEntry {
                            id: b_id.clone(),
                            transform: patch(40.0, 40.0),
                        },
                    ],
                },
                true,
                cx,
            )
            .expect("position A and B");
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = vec![rows[0].id, rows[1].id];
                state.selected_layer = rows[0].id;
                state.snap_enabled = true;
                state.snap_to_canvas = true;
                state.snap_to_layers = true;
            });
            // Drag group center (55, 55) left 17px so group left (x=3) snaps to x=0.
            assert!(app.begin_transform_drag((55.0, 55.0), 1.0, cx));
            assert!(app.update_transform_drag((38.0, 55.0), (38.0, 55.0), false, false, false, cx));
            assert!(
                !app.smart_guides_for_test().is_empty(),
                "group drag publishes smart guides on snap"
            );
            assert!(
                app.state_for_test()
                    .read(cx)
                    .hud
                    .as_ref()
                    .is_some_and(|hud| hud.snap),
                "HUD reports snap active"
            );
            let drag = app.group_transform_drag.as_ref().expect("group drag");
            let a_snapped = drag
                .previews
                .iter()
                .find(|(id, _)| id == &a_id)
                .unwrap()
                .1
                .x;
            let b_snapped = drag
                .previews
                .iter()
                .find(|(id, _)| id == &b_id)
                .unwrap()
                .1
                .x;
            assert!(
                (a_snapped - 0.0).abs() < 1e-6,
                "A snapped to 0: {a_snapped}"
            );
            assert!(
                (b_snapped - 20.0).abs() < 1e-6,
                "B moved with group to 20: {b_snapped}"
            );

            // Alt (bypass_snap = true) disables snapping and clears guides.
            assert!(app.update_transform_drag((38.0, 55.0), (38.0, 55.0), false, true, true, cx));
            assert!(
                app.smart_guides_for_test().is_empty(),
                "bypass_snap clears smart guides"
            );
            let drag = app.group_transform_drag.as_ref().expect("group drag");
            let a_free = drag
                .previews
                .iter()
                .find(|(id, _)| id == &a_id)
                .unwrap()
                .1
                .x;
            assert!(
                (a_free - 3.0).abs() < 1e-6,
                "A stays at unsnapped 3: {a_free}"
            );
            app.cancel_transform_drag(cx);
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn multi_select_arrow_nudge_moves_unlocked_layers_in_one_undo(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("new doc");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            let rows = app.state_for_test().read(cx).layers.clone();
            assert!(rows.len() >= 3);
            let a_id = rows[0].core_id.clone().expect("A");
            let b_id = rows[1].core_id.clone().expect("B");
            let bg_id = rows[2].core_id.clone().expect("BG");
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = vec![rows[0].id, rows[1].id, rows[2].id];
                state.selected_layer = rows[0].id;
            });
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            let cursor_before = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            app.nudge_selected_layer(10.0, 5.0, cx)
                .expect("multi-select nudge succeeds");
            let snapshot = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            let pos = |id: &str| {
                let l = snapshot.layers.iter().find(|l| l.id == id).unwrap();
                (l.transform.x, l.transform.y)
            };
            assert_eq!(pos(&a_id), (10.0, 5.0));
            assert_eq!(pos(&b_id), (10.0, 5.0));
            assert_eq!(
                pos(&bg_id),
                (0.0, 0.0),
                "position-locked background stays put"
            );
            let cursor_after = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .document
                .history_cursor();
            assert_eq!(cursor_after, cursor_before + 1, "one atomic history entry");

            app.history_shortcut(false, cx);
            let undone = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            for id in [&a_id, &b_id] {
                let l = undone.layers.iter().find(|l| &l.id == id).unwrap();
                assert_eq!((l.transform.x, l.transform.y), (0.0, 0.0));
            }
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn move_empty_click_never_selects_background(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("new doc");
            app.deselect_all_layers(cx);
            assert!(app.state_for_test().read(cx).selected_layers.is_empty());
            app.begin_move_marquee((10.0, 10.0), (10.0, 10.0), false, cx);
            app.finish_move_marquee(cx);
            assert!(
                app.state_for_test().read(cx).selected_layers.is_empty(),
                "empty click must not select locked Background"
            );
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_reedit_selects_all_and_preserves_custom_name(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("new doc");
            let doc_id = app.active_tab_id_for_test().expect("doc id");
            let data = photrez_core::document::layer_params::TextData {
                content: "Hello world".to_string(),
                ..photrez_core::document::layer_params::TextData::default()
            };
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::AddLayer {
                    id: "txt-1".to_string(),
                    name: "My Custom Title".to_string(),
                    width: 100.0,
                    height: 30.0,
                    index: 0,
                    x: Some(10.0),
                    y: Some(10.0),
                    layer_type: Some(photrez_core::document::content::LayerType::Text),
                    shape_params: None,
                    text_data: Some(data.clone()),
                },
                true,
                cx,
            )
            .expect("add custom text layer");
            app.begin_text_edit_existing_selected("txt-1".to_string(), 10.0, 10.0, data, cx);
            let session = app
                .state_for_test()
                .read(cx)
                .text_edit
                .clone()
                .expect("session");
            assert_eq!(
                session.selection_anchor,
                Some(0),
                "re-editing text must auto-select all"
            );
            app.state_for_test().update(cx, |state, _| {
                if let Some(edit) = state.text_edit.as_mut() {
                    edit.content = "Updated copy".to_string();
                }
            });
            app.commit_text_edit(cx).expect("commit text");
            let snapshot = app
                .sessions
                .get(&doc_id)
                .unwrap()
                .loaded_document()
                .content_snapshot();
            let layer = snapshot.layers.iter().find(|l| l.id == "txt-1").unwrap();
            assert_eq!(
                layer.name, "My Custom Title",
                "re-editing must not overwrite custom layer name"
            );
        });
    })
    .expect("test window remains open");
}
