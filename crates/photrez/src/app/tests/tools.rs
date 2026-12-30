use super::canvas_input::{
    drag_doc, history_cursor, layer_rows, mount_archive_app, page, pixels, select_layer, set_tool,
    tab_to_canvas, unlock_background_transform, window_point,
};
use super::selection::{set_selection, status_error};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use photrez_core::document::content::{LayerType, SelectionShape, SelectionState};
use photrez_core::document::layer_params::{ShapeFillKind, ShapeKind};

mod brush_cursor;
mod brush_preview_and_move;
mod layer_edits;
mod option_bar_live;
mod text_and_shape_persistence;
mod tool_cursors;

pub(super) fn set_state(
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    update: impl FnOnce(&mut crate::state::AppState),
) {
    content.update(cx, |app, cx| {
        app.state_for_test().update(cx, |state, _| update(state));
    });
}

/// The footer's sentence follows paint-block state instead of showing the
/// tool hint while the action is impossible.
#[gpui_kit::test]
fn status_tip_reports_paint_block_reasons(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Brush, 1.0);
        let tip = |cx: &mut gpui_kit::App| content.read(cx).status_tip(cx);
        assert_eq!(tip(cx), crate::i18n::t("status.toolTips.brush"));

        set_state(&content, cx, |s| s.selected_layers.clear());
        assert_eq!(
            tip(cx),
            crate::i18n::t("status.toolTips.noActiveLayer"),
            "an empty layer selection has no active layer even with a primary row"
        );
        set_state(&content, cx, |s| s.selected_layers = vec![s.selected_layer]);

        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("a selected layer")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id.clone(), cx));
        assert_eq!(tip(cx), crate::i18n::t("status.toolTips.layerLocked"));
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));

        set_state(&content, cx, |s| s.layer_flags[0].visible = false);
        assert_eq!(tip(cx), crate::i18n::t("status.toolTips.layerHidden"));
        set_state(&content, cx, |s| s.layer_flags[0].visible = true);

        set_tool(&content, cx, ToolId::Eraser, 1.0);
        set_state(&content, cx, |s| s.layer_flags[0].lock_transparency = true);
        assert_eq!(
            tip(cx),
            crate::i18n::t("status.toolTips.transparencyProtected")
        );
    })
    .expect("test window remains open");
}

/// A live gradient drag replaces the tool hint with the distance/angle
/// readout, using the same decimal precision as the 0.1 build.
#[gpui_kit::test]
fn status_tip_reports_the_gradient_vector(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        content.update(cx, |app, _| {
            app.pending_gesture = Some(crate::input_policy::PendingGesture {
                tool: ToolId::Gradient,
                start: (10.0, 20.0),
                last: (40.0, 60.0),
                start_screen: (0.0, 0.0),
                last_screen: (0.0, 0.0),
                crop_start: None,
                crop_pasteboard: false,
                crop_replacement_started: false,
                crop_modern_create: false,
                crop_modern_drag_started: false,
                crop_modern_preview: None,
                crop_snap_targets: None,
                shift: false,
                alt: false,
            });
        });
        assert_eq!(
            content.read(cx).status_tip(cx),
            crate::i18n::t_args(
                "status.gradientVector",
                &[("distance", "50"), ("angle", "53.1")]
            )
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_cursor_ring_follows_size_hardness_and_tool(cx: &mut gpui_kit::TestAppContext) {
    use photrez_core::raster::brush::tip::get_brush_cursor_radius_scale;
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Brush, 1.0);
        set_state(&content, cx, |state| {
            state.brush.size = 20.0;
            state.brush.hardness = 1.0;
        });
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let over_page = window_point(bounds, placement, (400, 200), 100.0, 50.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: over_page,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        let ring = content
            .update(cx, |app, cx| app.brush_cursor_for_test(cx))
            .expect("the brush paints its cursor ring");
        assert!(
            (ring.center[0] - 100.0).abs() < 0.5 && (ring.center[1] - 50.0).abs() < 0.5,
            "ring centre follows the pointer: {:?}",
            ring.center
        );
        assert!(
            (ring.radii[0] - 10.0).abs() < 1e-6 && (ring.radii[1] - 10.0).abs() < 1e-6,
            "a 20 px hard brush has a 10 px nominal radius: {:?}",
            ring.radii
        );
        assert!(ring.crosshair, "the brush keeps the centre crosshair");

        // Soft edges map the ring to the 20% alpha contour, not the nominal radius.
        set_state(&content, cx, |state| state.brush.hardness = 0.5);
        window.render_frame(cx);
        let soft = content
            .update(cx, |app, cx| app.brush_cursor_for_test(cx))
            .expect("soft brush ring");
        let expected = 10.0 * get_brush_cursor_radius_scale(0.5);
        assert!(
            (soft.radii[0] - expected).abs() < 1e-6,
            "soft ring={:?} expected={expected}",
            soft.radii
        );

        // The eraser owns its own size and drops the crosshair.
        set_tool(&content, cx, ToolId::Eraser, 1.0);
        set_state(&content, cx, |state| {
            state.eraser.size = 32.0;
            state.eraser.hardness = 0.0;
        });
        window.render_frame(cx);
        let eraser = content
            .update(cx, |app, cx| app.brush_cursor_for_test(cx))
            .expect("the eraser paints its cursor ring");
        let expected = 16.0 * get_brush_cursor_radius_scale(0.0);
        assert!(
            (eraser.radii[0] - expected).abs() < 1e-6,
            "eraser ring={:?} expected={expected}",
            eraser.radii
        );
        assert!(!eraser.crosshair, "the eraser paints no crosshair");

        // Other tools never paint the ring.
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.brush_cursor_for_test(cx))
                .is_none(),
            "the Move tool paints no brush ring"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_new_shape_layer_becomes_the_active_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (400, 200), (50.0, 50.0), (150.0, 120.0), cx);
        window.render_frame(cx);
        let selected_name = {
            let state = content.read(cx).state_for_test().read(cx);
            state
                .layers
                .iter()
                .find(|row| row.id == state.selected_layer)
                .map(|row| row.name.clone())
        };
        assert_eq!(
            selected_name.as_deref(),
            Some("Shape"),
            "the shape tool selects the layer it creates"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_shape_tool_keeps_the_selection_frame_on_the_shape_rect(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (400, 200), (50.0, 50.0), (150.0, 120.0), cx);
        window.render_frame(cx);

        let frame = content
            .update(cx, |app, cx| app.transform_frame_for_test(cx))
            .expect("the selected shape keeps its frame under the Shape tool");
        let near = |point: [f64; 2], x: f64, y: f64| {
            (point[0] - x).abs() < 1.0 && (point[1] - y).abs() < 1.0
        };
        assert!(
            frame.corners.iter().any(|point| near(*point, 50.0, 50.0))
                && frame.corners.iter().any(|point| near(*point, 150.0, 50.0))
                && frame.corners.iter().any(|point| near(*point, 150.0, 120.0))
                && frame.corners.iter().any(|point| near(*point, 50.0, 120.0)),
            "the frame follows the drawn rectangle, not the 400x200 canvas: {:?}",
            frame.corners
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn gradient_drag_paints_the_overlay_line(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let from = window_point(bounds, placement, (400, 200), 50.0, 50.0);
        let to = window_point(bounds, placement, (400, 200), 250.0, 150.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let line = content
            .update(cx, |app, cx| app.gradient_line_for_test(cx))
            .expect("the gradient drag paints its guide line");
        assert!(
            (line.start[0] - 50.0).abs() < 0.5
                && (line.start[1] - 50.0).abs() < 0.5
                && (line.end[0] - 250.0).abs() < 0.5
                && (line.end[1] - 150.0).abs() < 0.5,
            "line={line:?}"
        );
        assert!(!line.radial, "the default gradient is linear");
        let badge = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .gradient_badge
            .expect("the drag paints the distance/angle badge");
        assert_eq!(badge.distance, 224.0, "distance={}", badge.distance);
        assert!((badge.angle - 26.6).abs() < 0.05, "angle={}", badge.angle);
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.gradient_line_for_test(cx))
                .is_none(),
            "the committed gradient stops painting the guide line"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .gradient_badge
                .is_none(),
            "the committed gradient clears the badge"
        );
    })
    .expect("test window remains open");
}

/// A gradient on a large layer computes in the background and lands guarded.
#[gpui_kit::test]
fn a_large_gradient_runs_in_the_background_and_applies(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let before = {
        let mut before = Vec::new();
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(2048, 2048, cx).expect("blank document");
            });
            set_tool(&content, cx, ToolId::Gradient, 1.0);
            window.render_frame(cx);
            let (bounds, placement) = page(window, (2048, 2048));
            let from = window_point(bounds, placement, (2048, 2048), 100.0, 100.0);
            let to = window_point(bounds, placement, (2048, 2048), 1500.0, 1500.0);
            let _ = window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: from,
                    ..Default::default()
                }),
                cx,
            );
            let _ = window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: to,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
            let _ = window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: to,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            before = content
                .read(cx)
                .active_core_pixels_for_test()
                .expect("pixels")
                .2;
        })
        .expect("test window remains open");
        before
    };
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _, cx| {
        let after = content
            .read(cx)
            .active_core_pixels_for_test()
            .expect("pixels")
            .2;
        assert_ne!(before, after, "the background gradient wrote its pixels");
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .heavy_op
                .is_none(),
            "the busy label clears when the job lands"
        );
        let labels: Vec<String> = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .history
            .iter()
            .map(|row| row.label.clone())
            .collect();
        assert!(
            labels.iter().any(|label| label == "Gradient"),
            "the commit is labelled: {labels:?}"
        );
    })
    .expect("test window remains open");
}

/// Every canvas overlay paints under one content mask equal to the canvas slot.
#[gpui_kit::test]
fn canvas_overlays_are_clipped_to_the_canvas_bounds(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let canvas = content
            .read(cx)
            .canvas_bounds
            .get()
            .expect("the canvas publishes its bounds");
        let mask = crate::display::canvas_bridge::overlay_mask_probe::take()
            .expect("the overlays painted");
        assert_eq!(mask, canvas, "overlays clip to the canvas, not the window");
    })
    .expect("test window remains open");
}

/// A gradient drag asks for a repaint on every pointer move.
#[gpui_kit::test]
fn a_gradient_drag_repaints_the_overlay(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let any: gpui_kit::AnyWindowHandle = window.into();
    let repaints = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let counter = std::rc::Rc::clone(&repaints);
    let _subscription = cx.update(|cx| {
        cx.observe(&content, move |_, _| {
            counter.set(counter.get() + 1);
        })
    });
    let (from, to) = cx
        .update_window(any, |_, window, cx| {
            content.update(cx, |app, cx| {
                app.create_document(400, 200, cx).expect("blank document");
            });
            set_tool(&content, cx, ToolId::Gradient, 1.0);
            window.render_frame(cx);
            let (bounds, placement) = page(window, (400, 200));
            (
                window_point(bounds, placement, (400, 200), 50.0, 50.0),
                window_point(bounds, placement, (400, 200), 250.0, 150.0),
            )
        })
        .expect("test window remains open");
    cx.update_window(any, |_, window, cx| {
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
    // The down press only starts the gesture; each update flushes its effects.
    repaints.set(0);
    cx.update_window(any, |_, window, cx| {
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("test window remains open");
    assert!(
        repaints.get() > 0,
        "the gradient move must notify the view to repaint the guide"
    );
}

/// Shift snaps the live gradient vector and badge to 45° at the same length.
#[gpui_kit::test]
fn shift_snaps_the_gradient_guide_to_45_degrees(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let from = window_point(bounds, placement, (400, 200), 50.0, 50.0);
        let to = window_point(bounds, placement, (400, 200), 250.0, 150.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                modifiers: gpui_kit::Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }),
            cx,
        );
        window.render_frame(cx);
        let line = content
            .update(cx, |app, cx| app.gradient_line_for_test(cx))
            .expect("the gradient drag paints its guide line");
        assert!(
            (line.end[0] - 208.1).abs() < 0.5 && (line.end[1] - 208.1).abs() < 0.5,
            "the vector snaps to 45° at the same length: {line:?}"
        );
        let badge = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .gradient_badge
            .expect("the badge follows the snapped vector");
        assert!((badge.angle - 45.0).abs() < 0.05, "angle={}", badge.angle);
        assert_eq!(badge.distance, 224.0, "distance={}", badge.distance);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_opacity_scales_the_stroke_alpha(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        set_state(&content, cx, |state| state.brush.opacity = 0.5);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_ne!(after, before, "the half-opacity stroke still paints");
        // Black at 50% over the opaque fixture leaves a lighter pixel than a
        // full-opacity stroke would (0 instead of the channel value).
        assert!(
            after[0] > 0 && after[0] < before[0],
            "opacity 0.5 must blend, before={before:?} after={after:?}"
        );
        assert_eq!(after[3], 255, "the opaque fixture keeps its alpha");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_tolerance_and_contiguity_choose_the_filled_region(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);

        // Exact tolerance, non-contiguous: only the equal-coloured pixel 0.
        set_state(&content, cx, |state| {
            state.fill_tolerance = 0;
            state.fill_contiguous = false;
        });
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        let (_, _, exact) = pixels(&content, cx);
        assert_eq!(&exact[0..4], &[0, 0, 0, 255], "pixel 0 is filled");
        assert_eq!(&exact[4..8], &before[4..8], "pixel 1 keeps its colour");

        content.update(cx, |app, cx| {
            app.step_history(true, cx)
                .expect("undo restores the fixture");
        });
        assert_eq!(pixels(&content, cx).2, before);

        // Full tolerance, non-contiguous: every pixel is in range.
        set_state(&content, cx, |state| {
            state.fill_tolerance = 255;
            state.fill_contiguous = false;
        });
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        let (_, _, all) = pixels(&content, cx);
        assert_eq!(&all[4..8], &[0, 0, 0, 255], "pixel 1 joins the fill");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_honours_the_pixel_selection_mask(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| state.fill_tolerance = 255);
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
        window.render_frame(cx);
        let (w, h, before) = pixels(&content, cx);
        // Clicking outside the mask must not spill into pixel 1.
        drag_doc(window, (w, h), (1.5, 0.5), (1.5, 0.5), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_eq!(
            &after[4..8],
            &before[4..8],
            "the mask keeps the unselected pixel"
        );
    })
    .expect("test window remains open");
}

fn click_doc_canvas(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    let position = window_point(bounds, placement, doc, at.0, at.1);
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

fn set_selected_layer_transform(
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    x: f64,
    y: f64,
    scale: f64,
) {
    content.update(cx, |app, cx| {
        let doc_id = app
            .active_document
            .as_ref()
            .expect("active document")
            .doc_id
            .clone();
        let layer_id = app
            .selected_layer_for_cursor(cx)
            .expect("selected layer")
            .1
            .id;
        app.apply_core_command(
            &doc_id,
            photrez_core::protocol::Command::TransformLayer {
                id: layer_id,
                transform: photrez_core::protocol::TransformPatch {
                    x,
                    y,
                    scale_x: scale,
                    scale_y: scale,
                    rotation: 0.0,
                    flip_h: Some(false),
                    flip_v: Some(false),
                },
            },
            false,
            cx,
        )
        .expect("the layer transform applies");
    });
}

fn patch_selected_layer(
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    width: u32,
    height: u32,
    data: Vec<u8>,
) {
    content.update(cx, |app, cx| {
        let doc_id = app
            .active_document
            .as_ref()
            .expect("active document")
            .doc_id
            .clone();
        let layer_id = app
            .selected_layer_for_cursor(cx)
            .expect("selected layer")
            .1
            .id;
        app.sessions
            .get_mut(&doc_id)
            .expect("session")
            .loaded_document_mut()
            .document
            .apply_pixel_patch(
                &layer_id,
                vec![photrez_core::raster::tile::TilePatch {
                    x: 0,
                    y: 0,
                    w: width as usize,
                    h: height as usize,
                    data,
                }],
            )
            .expect("the pixel patch applies");
    });
}

fn pixel_at(data: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * width + x) * 4) as usize;
    data[at..at + 4].try_into().expect("four channels")
}

#[gpui_kit::test]
fn brush_maps_document_points_through_the_layer_transform(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_tool(&content, cx, ToolId::Brush, 3.0);
        set_selected_layer_transform(&content, cx, 100.0, 50.0, 0.5);
        window.render_frame(cx);
        // Document (110, 60) is layer-local (20, 20) after the move + scale.
        click_doc_canvas(window, (200, 100), (110.0, 60.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_ne!(
            pixel_at(&data, width, 20, 20),
            [0, 0, 0, 0],
            "the dab lands at layer-local (20, 20)"
        );
        assert_eq!(
            pixel_at(&data, width, 110, 60),
            [0, 0, 0, 0],
            "nothing paints at the raw document point"
        );

        set_tool(&content, cx, ToolId::Eraser, 3.0);
        set_state(&content, cx, |state| state.eraser.size = 3.0);
        click_doc_canvas(window, (200, 100), (110.0, 60.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 20, 20),
            [0, 0, 0, 0],
            "the eraser maps the same document point to layer-local (20, 20)"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_seeds_from_the_transformed_layer_point(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_selected_layer_transform(&content, cx, 100.0, 50.0, 0.5);
        let mut split = Vec::with_capacity(200 * 100 * 4);
        for _y in 0..100 {
            for x in 0..200 {
                if x < 100 {
                    split.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    split.extend_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        patch_selected_layer(&content, cx, 200, 100, split);
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [0, 255, 0, 255];
            state.fill_tolerance = 0;
            state.fill_contiguous = true;
        });
        // Document (110, 60) is layer-local (20, 20): inside the red half.
        click_doc_canvas(window, (200, 100), (110.0, 60.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 20, 20),
            [0, 255, 0, 255],
            "the seed hits the red half at layer-local (20, 20)"
        );
        assert_eq!(
            pixel_at(&data, width, 120, 20),
            [0, 0, 255, 255],
            "the blue half is untouched"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_keeps_a_rotated_selection_rect_on_an_identity_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fill_tolerance = 255;
            state.fg_color = [0, 255, 0, 255];
        });
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 40.,
                    y: 40.,
                    width: 20.,
                    height: 20.,
                    angle: 45.,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("selection is accepted");
        });
        window.render_frame(cx);
        click_doc_canvas(window, (100, 100), (50.0, 50.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 50, 50),
            [0, 255, 0, 255],
            "the seed fills inside the selection"
        );
        assert_eq!(
            pixel_at(&data, width, 37, 37),
            [0, 0, 0, 0],
            "an identity layer keeps the stored rect, not its rotated bounding box"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_outside_the_transformed_layer_paints_nothing(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_selected_layer_transform(&content, cx, 100.0, 50.0, 0.5);
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| state.fg_color = [0, 255, 0, 255]);
        let (_, _, before) = pixels(&content, cx);
        let version = content
            .read(cx)
            .active_core_history_version_for_test()
            .expect("history version");
        // Document (10, 10) is layer-local (-180, -80), outside the layer.
        click_doc_canvas(window, (200, 100), (10.0, 10.0), cx);
        let (_, _, after) = pixels(&content, cx);
        assert_eq!(after, before, "a click outside the layer changes no pixel");
        assert_eq!(
            content
                .read(cx)
                .active_core_history_version_for_test()
                .expect("history version"),
            version,
            "a click outside the layer adds no history"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn gradient_endpoints_map_through_the_layer_transform(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_selected_layer_transform(&content, cx, 100.0, 50.0, 0.5);
        window.render_frame(cx);
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [255, 0, 0, 255];
            state.bg_color = [0, 0, 255, 255];
            state.gradient_radial = false;
            state.gradient_reverse = false;
            state.gradient_fg_transparent = false;
        });
        // The endpoints map to layer-local (20, 20) and (120, 20).
        drag_doc(window, (200, 100), (110.0, 60.0), (160.0, 60.0), cx);
        let (width, _, data) = pixels(&content, cx);
        let start = pixel_at(&data, width, 20, 20);
        let near_end = pixel_at(&data, width, 105, 20);
        assert!(
            start[0] > start[2],
            "the mapped start is the foreground red: {start:?}"
        );
        assert!(
            near_end[2] > near_end[0],
            "x=105 is 85% along the mapped gradient, so it is blue: {near_end:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn bucket_fills_a_transparent_layer_and_respects_a_transformed_mask(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 100, cx).expect("blank document");
            app.add_empty_layer(cx);
        });
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [0, 255, 0, 255];
            state.fill_tolerance = 255;
            state.fill_contiguous = true;
        });
        window.render_frame(cx);
        click_doc_canvas(window, (200, 100), (50.0, 50.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 150, 80),
            [0, 255, 0, 255],
            "a transparent layer fills across the whole layer"
        );

        content.update(cx, |app, cx| {
            app.step_history(true, cx).expect("undo the fill");
        });
        set_selected_layer_transform(&content, cx, 100.0, 50.0, 0.5);
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                photrez_core::document::content::SelectionState {
                    x: 110.,
                    y: 60.,
                    width: 20.,
                    height: 20.,
                    angle: 0.,
                    shape: Some(photrez_core::document::content::SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("selection is accepted");
        });
        window.render_frame(cx);
        // The document selection maps to layer-local (20, 20)..(60, 60).
        click_doc_canvas(window, (200, 100), (120.0, 70.0), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 40, 40),
            [0, 255, 0, 255],
            "the fill covers the mapped selection"
        );
        assert_eq!(
            pixel_at(&data, width, 10, 10),
            [0, 0, 0, 0],
            "outside the mapped selection stays transparent"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_kind_option_creates_an_ellipse_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        set_state(&content, cx, |state| state.shape_kind = ShapeKind::Ellipse);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.1, 0.1), (0.9, 0.9), cx);
        assert_eq!(
            content.read(cx).last_shape_kind_for_test(),
            Some(ShapeKind::Ellipse),
            "the shape option must reach the created layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn eyedropper_samples_the_composite_not_the_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (rows, _) = super::canvas_input::layer_rows(&content, cx);
        let bottom = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("bottom"))
            .expect("the bottom row exists")
            .id;
        select_layer(&content, cx, bottom);
        set_tool(&content, cx, ToolId::Eyedropper, 1.0);
        window.render_frame(cx);
        // Pixel (0,0) is blue on the top layer, red on the selected bottom.
        drag_doc(window, (2, 1), (0.5, 0.5), (0.5, 0.5), cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).fg_color,
            [0, 0, 255, 255],
            "the eyedropper reads the visible composite"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn properties_panel_shows_no_image_placeholder_without_a_document(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let doc_id = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .document_id
            .clone()
            .expect("fixture document id");
        window.click(format!("close-tab-{doc_id}"), cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).has_document,
            "closing the last tab leaves no document"
        );
        assert!(
            window.try_find("properties-no-image").is_some(),
            "the Properties panel shows the no-image placeholder"
        );
        let viewport = window.find("inspector-body-properties").bounds();
        let placeholder = window.find("properties-no-image").bounds();
        assert!(viewport.size.height > gpui_kit::px(100.0));
        assert!(
            f32::from(placeholder.center().y - viewport.center().y).abs() <= 1.0,
            "the no-image block must be vertically centered: {placeholder:?} inside {viewport:?}"
        );
        assert!(
            f32::from(placeholder.center().x - viewport.center().x).abs() <= 1.0,
            "the no-image block must be horizontally centered"
        );
        assert!(
            window.try_find("prop-flip-h").is_none(),
            "no layer actions without a document"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn properties_panel_falls_back_to_canvas_properties(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(120, 80, cx).expect("blank document");
            app.delete_selected_layer(cx);
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            1,
            "the Background is the page and stays"
        );
        assert!(
            window.try_find("canvas-size").is_none(),
            "layer properties stay up for the Background"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn properties_panel_multi_selection_distributes_and_aligns(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        // Each press starts outside the selected shape's frame, so it draws a new shape.
        drag_doc(window, (100, 100), (5.0, 5.0), (25.0, 20.0), cx);
        drag_doc(window, (100, 100), (5.0, 40.0), (25.0, 55.0), cx);
        drag_doc(window, (100, 100), (5.0, 75.0), (25.0, 90.0), cx);

        content.update(cx, |app, cx| {
            // The canvas is 100 wide; widen it to 500 so align/distribute have room.
            app.state_for_test().update(cx, |state, _| {
                state.resize_canvas = Some(crate::state::ResizeSession {
                    width_px: 500,
                    height_px: 100,
                    width: crate::text_edit::TextEditBuffer::new_selected("500"),
                    height: crate::text_edit::TextEditBuffer::new_selected("100"),
                    field: Some(0),
                    unit: crate::units::DimensionUnit::Px,
                    aspect: 1.0,
                    aspect_locked: false,
                    edited: Some(0),
                });
            });
            app.apply_resize_canvas(cx).expect("canvas resizes");
            // Layers project newest-first: the first drag is the third row, the last the first.
            for (index, delta) in [(2usize, -5.0), (1, 85.0), (0, 225.0)] {
                let row = {
                    let state = app.state_for_test().read(cx);
                    state
                        .layers
                        .iter()
                        .filter(|row| row.name == "Shape")
                        .nth(index)
                        .map(|row| row.id)
                        .expect("shape row")
                };
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layer = row;
                    state.selected_layers = vec![row];
                });
                app.project_layers(cx);
                if delta != 0.0 {
                    app.nudge_selected_layer(delta, 0.0, cx)
                        .expect("nudge applies");
                }
            }
            let rows: Vec<u64> = {
                let state = app.state_for_test().read(cx);
                state
                    .layers
                    .iter()
                    .filter(|row| row.name == "Shape")
                    .map(|row| row.id)
                    .collect()
            };
            assert_eq!(rows.len(), 3);
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = rows[0];
                state.selected_layers = rows;
            });
            app.project_layers(cx);
        });
        window.render_frame(cx);
        assert!(
            window.try_find("prop-align-left").is_some(),
            "the multi-selection inspector mounts"
        );

        window.click("prop-distribute-h", cx);
        let mut xs: Vec<f64> = content
            .read(cx)
            .core_layer_origins_for_test(LayerType::Shape)
            .into_iter()
            .map(|origin| origin.0)
            .collect();
        xs.sort_by(f64::total_cmp);
        for (actual, expected) in xs.iter().zip([0.0, 115.0, 230.0]) {
            assert!(
                (actual - expected).abs() < 1e-2,
                "free space splits evenly across the shape frames: {xs:?}"
            );
        }

        window.click("prop-align-center-h", cx);
        let mut xs: Vec<f64> = content
            .read(cx)
            .core_layer_origins_for_test(LayerType::Shape)
            .into_iter()
            .map(|origin| origin.0)
            .collect();
        xs.sort_by(f64::total_cmp);
        for actual in &xs {
            assert!(
                (actual - 240.0).abs() < 1e-2,
                "each shape centres by its own frame: {xs:?}"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn selection_bar_shape_select_is_live(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selection_shape,
            crate::state::SelectionShape::Rect
        );
        window.click("opt-select-shape", cx);
        window.render_frame(cx);
        window.click("opt-select-shape-option-1", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selection_shape,
            crate::state::SelectionShape::Ellipse,
            "the ellipse row sets the marquee shape"
        );
        assert_eq!(content.read(cx).state_for_test().read(cx).open_select, None);

        window.click("opt-select-shape", cx);
        window.render_frame(cx);
        window.click("opt-select-shape-option-0", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).selection_shape,
            crate::state::SelectionShape::Rect,
            "the rect row switches back"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn brush_bar_numeric_fields_are_live(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("opt-brush-size", cx);
        window.press("8", cx);
        window.press("0", cx);
        window.press("enter", cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).brush.size, 80.0);
        window.click("opt-brush-hardness", cx);
        window.press("2", cx);
        window.press("5", cx);
        window.press("enter", cx);
        assert!((content.read(cx).state_for_test().read(cx).brush.hardness - 0.25).abs() < 1e-6);
        window.click("opt-brush-flow", cx);
        window.press("5", cx);
        window.press("0", cx);
        window.press("enter", cx);
        assert!((content.read(cx).state_for_test().read(cx).brush.flow - 0.5).abs() < 1e-6);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .brush_preset_index,
            usize::MAX,
            "manual edits clear the preset"
        );

        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        // The overflow panel stays open across a direct state switch.
        window.click("opt-brush-smoothing", cx);
        window.press("3", cx);
        window.press("0", cx);
        window.press("enter", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).eraser.smoothing,
            30.0
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn select_supports_arrow_navigation_and_click_away(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("opt-brush-preset", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            Some("opt-brush-preset")
        );
        window.press("down", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).select_cursor,
            1,
            "ArrowDown moves the highlight"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).open_select, None);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.size,
            40.0,
            "Enter commits the highlighted preset"
        );

        window.click("opt-brush-preset", cx);
        window.render_frame(cx);
        window.click("canvas-hitbox", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            None,
            "clicking the canvas closes the dropdown"
        );
        assert!(
            !content.read(cx).state_for_test().read(cx).more_open,
            "clicking the canvas closes the overflow panel too"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn switching_tools_closes_the_overflow_and_select_popovers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        // Text folds S/TT at 757 content px, so the overflow panel exists.
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).more_open,
            "the overflow panel is open"
        );
        assert!(window.try_find("opt-more-panel").is_some());

        tab_to_canvas(window, cx);
        window.press("v", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(
            !state.more_open,
            "the tool switch closes the overflow panel"
        );
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "no stale overflow panel survives the switch"
        );

        window.press("t", cx);
        window.render_frame(cx);
        window.click("opt-weight", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            Some("opt-weight")
        );
        window.press("v", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            None,
            "the tool switch closes the weight dropdown"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn typography_section_edits_the_selected_text_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.press("ctrl-enter", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("properties-typography").is_some(),
            "a text selection shows the Typography section"
        );
        assert!(
            window.try_find("prop-text-italic").is_some()
                && window.try_find("prop-text-align-center").is_some()
                && window.try_find("prop-text-color").is_some()
                && window.try_find("prop-text-stroke").is_some(),
            "the typography controls are mounted"
        );

        window.click("prop-text-align-center", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(
            data.align,
            photrez_core::document::layer_params::TextAlign::Center
        );

        window.click("prop-text-stroke", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.width, 4.0, "the stroke toggle enables at 4");

        window.click("prop-text-color", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the typography swatch opens the text colour picker"
        );
    })
    .expect("test window remains open");
}

/// A single selected layer under Move keeps its bounding box at rest, like
/// the 0.1 build's editor: the frame stays visible so the layer is always
/// grabbable, and it follows the layer while dragging.
#[gpui_kit::test]
fn move_with_one_selected_layer_paints_the_rest_transform_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let selected = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .selected_layers
            .len();
        assert_eq!(selected, 1, "the fixture selects exactly one layer");
        let frame = content
            .update(cx, |app, cx| app.transform_frame_for_test(cx))
            .expect("Move at rest draws the frame a group selection draws");
        assert_eq!(frame.corners.len(), 4);
        assert_eq!(frame.handles.len(), 8);
    })
    .expect("test window remains open");
}

/// Enter belongs to Crop only and leaves no error line or history entry outside it.
#[gpui_kit::test]
fn enter_outside_crop_is_a_silent_no_op(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let cursor_before = history_cursor(&content, cx);
        let layers_before = content.read(cx).state_for_test().read(cx).layers.len();
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            status_error(&content, cx),
            None,
            "Enter outside Crop must not write an error line"
        );
        assert_eq!(history_cursor(&content, cx), cursor_before);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            layers_before
        );
    })
    .expect("test window remains open");
}

/// Delete clears the pixel selection first, then the selected layer.
#[gpui_kit::test]
fn delete_prefers_the_pixel_selection_then_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        tab_to_canvas(window, cx);
        let layers_before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("fixture layer count");
        window.press("delete", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("fixture layer count"),
            layers_before,
            "a pixel selection deletes pixels, not the layer"
        );

        content.update(cx, |app, cx| {
            app.deselect(cx).expect("deselect");
            app.add_empty_layer(cx);
            let top = app
                .state_for_test()
                .read(cx)
                .layers
                .first()
                .map(|row| row.id)
                .expect("the new layer is on top");
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = top;
                state.selected_layers = vec![top];
            });
        });
        window.render_frame(cx);
        let with_layer = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("fixture layer count");
        assert_eq!(with_layer, layers_before + 1);
        window.press("delete", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("fixture layer count"),
            layers_before,
            "without a pixel selection Delete removes the selected layer"
        );

        // The Background guard survives the new routing.
        content.update(cx, |app, cx| {
            app.add_empty_layer(cx);
            let background = app
                .state_for_test()
                .read(cx)
                .layers
                .iter()
                .find(|row| row.name == "Background")
                .map(|row| row.id)
                .expect("background row");
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = background;
                state.selected_layers = vec![background];
            });
            app.set_status_error(None, cx);
        });
        window.render_frame(cx);
        let guarded = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("fixture layer count");
        window.press("delete", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("fixture layer count"),
            guarded,
            "the Background cannot be deleted"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .toasts
                .iter()
                .any(|toast| toast.message.contains("Background")),
            "the Background refusal is reported as one toast"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers.clear();
            });
            app.set_status_error(None, cx);
        });
        window.render_frame(cx);
        window.press("delete", cx);
        window.render_frame(cx);
        assert_eq!(
            status_error(&content, cx),
            None,
            "Delete with nothing selected is silent"
        );
    })
    .expect("test window remains open");
}

/// Promoted chords fire off-canvas and stand down while a numeric field is open.
#[gpui_kit::test]
fn ctrl_j_duplicates_off_canvas_but_not_while_a_field_is_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("layer-row-0", cx);
        window.render_frame(cx);
        let before = content.read(cx).state_for_test().read(cx).layers.len();
        window.press("ctrl-j", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            before + 1,
            "Ctrl+J works with focus in the Layers panel"
        );

        let after = content.read(cx).state_for_test().read(cx).layers.len();
        window.click("prop-x", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_some(),
            "the numeric field is open"
        );
        window.press("ctrl-j", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            after,
            "Ctrl+J stands down while a numeric field owns the keys"
        );
    })
    .expect("test window remains open");
}

/// Fill Foreground/Background paint the mask; a locked layer refuses.
#[gpui_kit::test]
fn fill_foreground_and_background_respect_the_mask_and_locks(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(4, 4, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [255, 0, 0, 255];
                state.bg_color = [0, 0, 255, 255];
            });
        });
        set_selection(&content, cx, 0.0, 0.0, 2.0, 2.0);
        tab_to_canvas(window, cx);
        let (_, _, before) = pixels(&content, cx);

        window.press("alt-backspace", cx);
        window.render_frame(cx);
        let (_, _, filled) = pixels(&content, cx);
        assert_eq!(&filled[0..4], &[255, 0, 0, 255], "the mask fills with FG");
        for index in [2usize, 8, 10] {
            let at = index * 4;
            assert_eq!(&filled[at..at + 4], &before[at..at + 4], "outside the mask");
        }
        assert_eq!(
            &filled[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4],
            &before[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4],
            "the mask stops at its 2x2 box"
        );

        window.press("ctrl-backspace", cx);
        window.render_frame(cx);
        let (_, _, background) = pixels(&content, cx);
        assert_eq!(
            &background[0..4],
            &[0, 0, 255, 255],
            "the mask fills with BG"
        );

        window.press("alt-delete", cx);
        window.render_frame(cx);
        assert_eq!(
            &pixels(&content, cx).2[0..4],
            &[255, 0, 0, 255],
            "alt-delete fills with FG"
        );
        window.press("ctrl-delete", cx);
        window.render_frame(cx);
        assert_eq!(
            &pixels(&content, cx).2[0..4],
            &[0, 0, 255, 255],
            "ctrl-delete fills with BG"
        );

        let core_id = content
            .read(cx)
            .active_core_layer_ids_for_test()
            .first()
            .cloned()
            .expect("one layer");
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        let locked_before = pixels(&content, cx).2;
        window.press("alt-backspace", cx);
        window.render_frame(cx);
        assert_eq!(
            pixels(&content, cx).2,
            locked_before,
            "a locked layer refuses the fill"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .toasts
                .iter()
                .any(|toast| toast.message.contains("locked")),
            "the refusal is reported as a toast: {:?}",
            content.read(cx).state_for_test().read(cx).toasts
        );
    })
    .expect("test window remains open");
}

/// A rotate handle on the active frame outranks auto-select and hides the lower hover.
#[gpui_kit::test]
fn active_handle_priority_beats_auto_select(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        // A wide shape, then the small active shape; clear the selection between draws.
        drag_doc(window, (100, 100), (5.0, 5.0), (95.0, 95.0), cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers.clear();
            });
        });
        drag_doc(window, (100, 100), (30.0, 30.0), (70.0, 70.0), cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        let (bounds, placement) = page(window, (100, 100));
        // 5px under the shape: on its S handle, over the lower shape.
        let rotate = window_point(bounds, placement, (100, 100), 50.0, 75.0);
        let active_core = {
            let state = content.read(cx).state_for_test().read(cx);
            state
                .layers
                .iter()
                .find(|row| row.id == state.selected_layer)
                .and_then(|row| row.core_id.clone())
                .expect("the active shape has a core id")
        };
        let lower = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .filter(|row| row.name == "Shape")
            .filter_map(|row| row.core_id.clone())
            .find(|id| *id != active_core)
            .expect("the lower shape row");
        assert_eq!(
            content.read(cx).layer_hit_at(50.0, 75.0),
            Some(lower),
            "the rotate point is over the lower shape"
        );
        assert!(
            content.update(cx, |app, cx| app.active_frame_handle_owns((50.0, 75.0), cx)),
            "the point is on the active rotate handle"
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: rotate,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_none(),
            "the active rotate handle owns the hover"
        );

        let shape = content.read(cx).state_for_test().read(cx).selected_layer;
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: rotate,
                ..Default::default()
            }),
            cx,
        );
        let drag = content
            .read(cx)
            .transform_drag_for_test()
            .expect("the rotate handle starts a transform drag");
        assert!(
            matches!(
                drag.mode,
                crate::app::transform_move::TransformMode::Resize(_)
                    | crate::app::transform_move::TransformMode::Rotate
            ),
            "the handle press wins over auto-select: {:?}",
            drag.mode
        );
        let selected = content.read(cx).state_for_test().read(cx).selected_layer;
        assert_eq!(selected, shape, "the active selection is kept");
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: rotate,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        // Shift keeps auto-select live, so the lower outline stays visible.
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: rotate,
                pressed_button: None,
                modifiers: gpui_kit::Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).pointer_modify_for_test(),
            "the hover records the held modifier"
        );
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_some(),
            "a shift-click may select the lower layer, so its outline stays"
        );

        // Releasing Shift without moving refreshes the gate too.
        let _ = window.dispatch_event(
            PlatformInput::ModifiersChanged(gpui_kit::ModifiersChangedEvent {
                modifiers: gpui_kit::Modifiers::default(),
                capslock: Default::default(),
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_none(),
            "the modifier release restores the handle suppression"
        );

        // Auto-Select off: a press outside the live rotate ring starts no rotate.
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.move_auto_select = false);
        });
        window.render_frame(cx);
        let far = window_point(bounds, placement, (100, 100), 50.0, 120.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: far,
                ..Default::default()
            }),
            cx,
        );
        assert!(
            content.read(cx).transform_drag_for_test().is_none(),
            "the fallback drag start uses the live zoom, not the capped one"
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: far,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        content.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.move_auto_select = true);
        });

        // A locked active layer has no draggable handle either.
        content.update(cx, |app, cx| {
            app.toggle_layer_locked(active_core.clone(), cx);
        });
        window.render_frame(cx);
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: rotate,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content
                .update(cx, |app, cx| app.hover_highlight_for_test(cx))
                .is_some(),
            "a locked active layer owns no handle, so the lower outline stays"
        );
    })
    .expect("test window remains open");
}

/// The Move overflow's vertical Reset row still spans the panel.
#[gpui_kit::test]
fn move_overflow_reset_keeps_its_full_width(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        let panel = window.find("opt-more-panel").bounds();
        let reset = window.find("opt-move-reset").bounds();
        assert_eq!(
            reset.size.width,
            panel.size.width - gpui_kit::px(22.0),
            "the reset row fills the panel's 10px inset and 1px border: {reset:?} in {panel:?}"
        );
    })
    .expect("test window remains open");
}

/// A rotated selection fills its exact rotated quad, not just the box.
#[gpui_kit::test]
fn fill_accounts_for_a_rotated_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(10, 10, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [255, 0, 0, 255];
            });
            app.set_core_selection_for_test(
                photrez_core::document::content::SelectionState {
                    x: 4.0,
                    y: 4.0,
                    width: 4.0,
                    height: 2.0,
                    angle: 90.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("core accepts the rotated selection");
        });
        tab_to_canvas(window, cx);
        let (_, _, before) = pixels(&content, cx);
        window.press("alt-backspace", cx);
        window.render_frame(cx);
        let (_, _, filled) = pixels(&content, cx);
        let at = |buffer: &[u8], x: usize, y: usize| {
            let index = (y * 10 + x) * 4;
            buffer[index..index + 4].to_vec()
        };
        // (4,4,4,2) turned 90 degrees spans (5,3)..(7,7).
        assert_eq!(
            at(&filled, 5, 3),
            vec![255, 0, 0, 255],
            "rotated corner fills"
        );
        assert_eq!(
            at(&filled, 6, 6),
            vec![255, 0, 0, 255],
            "rotated centre fills"
        );
        assert_eq!(
            at(&filled, 4, 4),
            at(&before, 4, 4),
            "unrotated corner stays"
        );
        assert_eq!(at(&filled, 7, 4), at(&before, 7, 4), "unrotated edge stays");
    })
    .expect("test window remains open");
}

/// A rotated selection on a rotated, scaled layer fills only its exact quad.
#[gpui_kit::test]
fn fill_trims_the_selection_box_on_a_rotated_scaled_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(40, 40, cx).expect("blank document");
            app.new_layer_action(&crate::app::layers::NewLayerAction, cx);
            app.state_for_test().update(cx, |state, _| {
                state.fg_color = [255, 0, 0, 255];
            });
            app.set_core_selection_for_test(
                photrez_core::document::content::SelectionState {
                    x: 10.0,
                    y: 10.0,
                    width: 20.0,
                    height: 10.0,
                    angle: 30.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("core accepts the rotated selection");
            app.set_transform_field("num-r", 8.0, cx).expect("rotate");
            app.set_transform_field("num-w", 29.6, cx).expect("scale x");
            app.set_transform_field("num-h", 29.6, cx).expect("scale y");
        });
        tab_to_canvas(window, cx);
        let (_, _, before) = pixels(&content, cx);
        window.press("alt-backspace", cx);
        window.render_frame(cx);
        let (_, _, filled) = pixels(&content, cx);
        let painted = filled
            .as_chunks::<4>()
            .0
            .iter()
            .zip(before.as_chunks::<4>().0)
            .filter(|(after, before)| after != before)
            .count() as f64;
        // 20x10 document pixels cover 200 / 0.74^2 layer pixels; the corner box counts ~2x.
        let expected = 200.0 / (0.74 * 0.74);
        assert!(
            (painted - expected).abs() / expected < 0.15,
            "painted {painted}, expected about {expected}"
        );
    })
    .expect("test window remains open");
}

/// Seeds a rotated elliptical selection over one scaled, rotated raster layer.
fn rotated_ellipse_on_a_scaled_layer(content: &Entity<App>, cx: &mut gpui_kit::App) {
    content.update(cx, |app, cx| {
        app.create_document(120, 120, cx).expect("blank document");
        app.new_layer_action(&crate::app::layers::NewLayerAction, cx);
        app.set_core_selection_for_test(
            SelectionState {
                x: 30.0,
                y: 58.5,
                width: 60.0,
                height: 3.0,
                angle: 53.0,
                shape: Some(SelectionShape::Ellipse),
                inverted: None,
            },
            cx,
        )
        .expect("core accepts the elliptical selection");
        app.set_transform_field("num-r", 8.0, cx).expect("rotate");
        app.set_transform_field("num-w", 88.8, cx).expect("scale x");
        app.set_transform_field("num-h", 88.8, cx).expect("scale y");
    });
}

/// Changed layer pixels after one paint, compared with `before`.
fn changed_pixels(content: &Entity<App>, cx: &mut gpui_kit::App, before: &[u8]) -> f64 {
    let (_, _, after) = pixels(content, cx);
    after
        .as_chunks::<4>()
        .0
        .iter()
        .zip(before.as_chunks::<4>().0)
        .filter(|(after, before)| after != before)
        .count() as f64
}

/// The exact rotated ellipse area, in layer pixels of the 74% layer.
fn rotated_ellipse_area() -> f64 {
    std::f64::consts::PI * 30.0 * 1.5 / (0.74 * 0.74)
}

#[gpui_kit::test]
fn fill_trims_a_rotated_ellipse_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        rotated_ellipse_on_a_scaled_layer(&content, cx);
        set_state(&content, cx, |state| state.fg_color = [255, 0, 0, 255]);
        tab_to_canvas(window, cx);
        let (_, _, before) = pixels(&content, cx);
        window.press("alt-backspace", cx);
        window.render_frame(cx);
        let painted = changed_pixels(&content, cx, &before);
        let expected = rotated_ellipse_area();
        assert!(
            (painted - expected).abs() / expected < 0.15,
            "painted {painted}, expected about {expected}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn gradient_trims_a_rotated_ellipse_selection(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        rotated_ellipse_on_a_scaled_layer(&content, cx);
        set_state(&content, cx, |state| {
            state.fg_color = [255, 0, 0, 255];
            state.bg_color = [0, 0, 255, 255];
        });
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (_, _, before) = pixels(&content, cx);
        let (bounds, placement) = page(window, (120, 120));
        let from = window_point(bounds, placement, (120, 120), 20.0, 60.0);
        let to = window_point(bounds, placement, (120, 120), 100.0, 60.0);
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let painted = changed_pixels(&content, cx, &before);
        let expected = rotated_ellipse_area();
        assert!(
            (painted - expected).abs() / expected < 0.15,
            "painted {painted}, expected about {expected}"
        );
    })
    .expect("test window remains open");
}

/// An inverted selection blocks bucket traversal; it does not just trim after.
#[gpui_kit::test]
fn an_inverted_selection_blocks_bucket_traversal(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(5, 3, cx).expect("blank document");
            app.new_layer_action(&crate::app::layers::NewLayerAction, cx);
        });
        let mut red = Vec::new();
        for _ in 0..15 {
            red.extend_from_slice(&[255, 0, 0, 255]);
        }
        patch_selected_layer(&content, cx, 5, 3, red);
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 2.0,
                    y: 0.0,
                    width: 1.0,
                    height: 3.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("core accepts the inverted selection");
        });
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [0, 255, 0, 255];
            state.fill_tolerance = 0;
            state.fill_contiguous = true;
        });
        window.render_frame(cx);
        click_doc_canvas(window, (5, 3), (0.5, 1.5), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 0, 1),
            [0, 255, 0, 255],
            "the seeded side fills"
        );
        assert_eq!(
            pixel_at(&data, width, 4, 1),
            [255, 0, 0, 255],
            "the far side stays behind the selection barrier"
        );
    })
    .expect("test window remains open");
}

/// An inverted ellipse bucket admits a seed that exact coverage selects.
#[gpui_kit::test]
fn an_inverted_ellipse_bucket_admits_a_seed_outside_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(10, 10, cx).expect("blank document");
            app.new_layer_action(&crate::app::layers::NewLayerAction, cx);
        });
        patch_selected_layer(&content, cx, 10, 10, [255, 0, 0, 255].repeat(100));
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 1.0,
                    y: 1.0,
                    width: 8.0,
                    height: 8.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Ellipse),
                    inverted: Some(true),
                },
                cx,
            )
            .expect("core accepts the inverted ellipse");
        });
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [0, 255, 0, 255];
            state.fill_tolerance = 0;
            state.fill_contiguous = true;
        });
        window.render_frame(cx);
        click_doc_canvas(window, (10, 10), (1.5, 1.5), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 1, 1),
            [0, 255, 0, 255],
            "the seed outside the ellipse is selected, so it fills"
        );
        assert_eq!(
            pixel_at(&data, width, 5, 5),
            [255, 0, 0, 255],
            "traversal does not cross the excluded ellipse"
        );
    })
    .expect("test window remains open");
}

/// A non-contiguous bucket seed outside the selection changes nothing.
#[gpui_kit::test]
fn a_bucket_seed_outside_the_selection_changes_nothing(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(10, 10, cx).expect("blank document");
            app.new_layer_action(&crate::app::layers::NewLayerAction, cx);
        });
        patch_selected_layer(&content, cx, 10, 10, [255, 0, 0, 255].repeat(100));
        content.update(cx, |app, cx| {
            app.set_core_selection_for_test(
                SelectionState {
                    x: 4.0,
                    y: 4.0,
                    width: 2.0,
                    height: 2.0,
                    angle: 0.0,
                    shape: Some(SelectionShape::Rect),
                    inverted: None,
                },
                cx,
            )
            .expect("core accepts the selection");
        });
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        set_state(&content, cx, |state| {
            state.fg_color = [0, 255, 0, 255];
            state.fill_tolerance = 0;
            state.fill_contiguous = false;
        });
        window.render_frame(cx);
        click_doc_canvas(window, (10, 10), (0.5, 0.5), cx);
        let (width, _, data) = pixels(&content, cx);
        assert_eq!(
            pixel_at(&data, width, 4, 4),
            [255, 0, 0, 255],
            "an excluded seed does not fill the selected pixels"
        );
    })
    .expect("test window remains open");
}

/// Backspace in an open crop size field edits the buffer and deletes nothing.
#[gpui_kit::test]
fn backspace_in_a_crop_field_edits_the_buffer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Crop;
                state.crop.edit = Some(crate::text_edit::TextEditBuffer::new_end("12"));
            });
        });
        window.render_frame(cx);
        tab_to_canvas(window, cx);
        let layers_before = content.read(cx).state_for_test().read(cx).layers.len();
        window.press("backspace", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).crop.edit.as_deref(),
            Some("1"),
            "the field edits its buffer"
        );
        assert_eq!(
            state.read(cx).layers.len(),
            layers_before,
            "the layer survives"
        );
    })
    .expect("test window remains open");
}

/// The group frame includes a visible locked member; only editable members drag.
#[gpui_kit::test]
fn group_frame_includes_a_locked_member(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (100, 100), (10.0, 10.0), (30.0, 30.0), cx);
        drag_doc(window, (100, 100), (40.0, 40.0), (60.0, 60.0), cx);
        drag_doc(window, (100, 100), (70.0, 70.0), (90.0, 90.0), cx);
        let rows: Vec<_> = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .filter(|row| row.name == "Shape")
            .map(|row| row.id)
            .collect();
        assert_eq!(rows.len(), 3);
        let locked_core = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .find(|row| row.id == rows[2])
            .and_then(|row| row.core_id.clone())
            .expect("third shape core id");
        content.update(cx, |app, cx| {
            app.toggle_layer_locked(locked_core, cx);
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = rows.clone();
                state.selected_layer = rows[0];
            });
        });
        window.render_frame(cx);
        let frame = content
            .update(cx, |app, cx| app.group_frame_for_test(cx))
            .expect("three visible layers form a group frame");
        assert!(
            (frame.0 - 10.0).abs() < 1e-6 && (frame.2 - 80.0).abs() < 1e-6,
            "the displayed frame spans the locked member too: {frame:?}"
        );
    })
    .expect("test window remains open");
}

/// One editable member keeps the displayed group frame and its SE handle.
#[gpui_kit::test]
fn group_frame_stays_aligned_with_one_editable_member(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        drag_doc(window, (100, 100), (10.0, 10.0), (30.0, 30.0), cx);
        drag_doc(window, (100, 100), (70.0, 70.0), (90.0, 90.0), cx);
        let rows: Vec<_> = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .filter(|row| row.name == "Shape")
            .map(|row| row.id)
            .collect();
        assert_eq!(rows.len(), 2);
        let first_core = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .find(|row| row.id == rows[0])
            .and_then(|row| row.core_id.clone())
            .expect("first shape core id");
        content.update(cx, |app, cx| {
            app.toggle_layer_locked(first_core, cx);
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers = rows.clone();
                state.selected_layer = rows[0];
            });
        });
        window.render_frame(cx);
        let frame = content
            .update(cx, |app, cx| app.group_frame_for_test(cx))
            .expect("one editable member keeps the displayed group frame");
        assert!(
            (frame.0 - 10.0).abs() < 1e-6 && (frame.2 - 80.0).abs() < 1e-6,
            "the frame spans both visible members: {frame:?}"
        );
        assert_eq!(
            content.update(cx, |app, cx| app.active_frame_handle_at(
                (frame.0 + frame.2, frame.1 + frame.3),
                1.0,
                cx
            )),
            Some(crate::app::transform_geometry::Handle::Se),
            "the displayed SE corner is the SE handle"
        );
    })
    .expect("test window remains open");
}

/// Releasing Shift without moving restores the raw gradient vector and badge.
#[gpui_kit::test]
fn releasing_shift_unsnaps_the_live_gradient(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Gradient, 1.0);
        window.render_frame(cx);
        let (bounds, placement) = page(window, (400, 200));
        let from = window_point(bounds, placement, (400, 200), 50.0, 50.0);
        let to = window_point(bounds, placement, (400, 200), 250.0, 150.0);
        let shift = gpui_kit::Modifiers {
            shift: true,
            ..Default::default()
        };
        let _ = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                modifiers: shift,
            }),
            cx,
        );
        window.render_frame(cx);
        let snapped = content
            .update(cx, |app, cx| app.gradient_line_for_test(cx))
            .expect("the gradient drag paints its guide line");
        assert!(
            (snapped.end[0] - snapped.end[1]).abs() < 0.5,
            "the shifted vector is 45 degrees: {snapped:?}"
        );
        let _ = window.dispatch_event(
            PlatformInput::ModifiersChanged(gpui_kit::ModifiersChangedEvent {
                modifiers: gpui_kit::Modifiers::default(),
                capslock: Default::default(),
            }),
            cx,
        );
        window.render_frame(cx);
        let raw = content
            .update(cx, |app, cx| app.gradient_line_for_test(cx))
            .expect("the gradient drag keeps its guide line");
        assert!(
            (raw.end[0] - 250.0).abs() < 0.5 && (raw.end[1] - 150.0).abs() < 0.5,
            "releasing Shift restores the raw pointer vector: {raw:?}"
        );
        let badge = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .gradient_badge
            .expect("the badge follows the raw vector");
        assert!((badge.angle - 26.6).abs() < 0.05, "angle={}", badge.angle);
        assert_eq!(badge.distance, 224.0, "distance={}", badge.distance);
    })
    .expect("test window remains open");
}

/// The trigger sits flush after the row, and its panel stays in the canvas column.
#[gpui_kit::test]
fn more_options_sits_flush_after_the_row(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        window.render_frame(cx);
        let more = window.find("opt-more").bounds();
        let row = window.find("option-bar-paint-bucket").bounds();
        assert_eq!(
            more.origin.x,
            row.origin.x + row.size.width + gpui_kit::px(6.0),
            "the trigger follows the row's content with the bar gap: {more:?} vs {row:?}"
        );
        window.click("opt-more", cx);
        window.render_frame(cx);
        let panel = window.find("opt-more-panel").bounds();
        let bar = window.find("option-bar-root").bounds();
        assert!(
            panel.origin.x + panel.size.width <= bar.origin.x + bar.size.width,
            "the panel stays inside the canvas column: {panel:?} in {bar:?}"
        );
    })
    .expect("test window remains open");
}

/// A trigger near the window edge flips its panel to the right edge.
#[gpui_kit::test]
fn more_options_flips_right_when_the_panel_would_leave_the_window(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.simulate_window_resize(
        window.into(),
        gpui_kit::size(gpui_kit::px(700.), gpui_kit::px(600.)),
    );
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.dock_open = false;
            });
            app.project_layers(cx);
        });
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        let more = window.find("opt-more").bounds();
        let panel = window.find("opt-more-panel").bounds();
        assert_eq!(
            panel.origin.x + panel.size.width,
            more.origin.x + more.size.width,
            "the panel flips to the trigger's right edge: {panel:?} vs {more:?}"
        );
    })
    .expect("test window remains open");
}
