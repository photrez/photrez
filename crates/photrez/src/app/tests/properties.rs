//! Mounted coverage for the Properties panel's transform rows. They describe the
//! selected layer rather than a specimen, and a typed value commits through the
//! same core command the Move bar's fields use.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use photrez_core::protocol::LockKind;

fn panel_readout(content: &Entity<App>, cx: &gpui_kit::App) -> crate::state::LayerTransformReadout {
    content
        .read(cx)
        .transform_readout(cx)
        .expect("the fixture document has a selected layer")
}

fn session(content: &Entity<App>, cx: &gpui_kit::App) -> Option<crate::state::NumFieldSession> {
    content.read(cx).state_for_test().read(cx).num_field.clone()
}

#[gpui_kit::test]
fn the_properties_transform_rows_describe_and_edit_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);

        window.click("prop-w", cx);
        window.render_frame(cx);
        let opened = session(&content, cx).expect("the size row opens a number session");
        assert_eq!(
            (opened.id, opened.buffer.as_str()),
            ("prop-w", "2"),
            "the row seeds the fixture's own 2 px width, not a painted constant"
        );

        window.press("4", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let held = panel_readout(&content, cx);
        assert_eq!(held.width, 4.0, "the W row scales the layer");
        assert_eq!(
            held.height, 2.0,
            "the held ratio moves the other axis with it"
        );
        assert_eq!(held.x, 0.0, "a size edit leaves the position alone");

        window.click("prop-constrain-ratio", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).constrain_ratio,
            "the link frees the ratio"
        );

        window.click("prop-w", cx);
        window.press("8", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let free = panel_readout(&content, cx);
        assert_eq!(free.width, 8.0, "the W row commits again");
        assert_eq!(free.height, 2.0, "with the ratio free the other axis stays");

        window.click("prop-x", cx);
        window.press("3", cx);
        window.press("5", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let moved = panel_readout(&content, cx);
        assert_eq!(moved.x, 35.0, "the X row submits the position");
        assert_eq!(
            moved.width, 8.0,
            "a position edit leaves the frame size alone"
        );

        window.click("prop-r", cx);
        window.press("3", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let turned = panel_readout(&content, cx);
        assert_eq!(turned.rotation, 30.0, "the R row submits the rotation");
        assert_eq!(turned.x, 35.0, "a rotation edit leaves the position alone");
    })
    .expect("test window remains open");
}

/// Each axis carries its own guard flag: the position lock stops X
/// and Y only, and the rotation row keeps answering.
/// The opacity row follows the layer the same way the transform rows do: the
/// Layers panel's step buttons move the projected value the row prints.
#[gpui_kit::test]
fn the_properties_opacity_row_follows_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("prop-opacity-value").is_some(),
            "the panel carries its opacity readout"
        );

        content.update(cx, |app, cx| {
            app.set_selected_layer_opacity(0.6, cx)
                .expect("the fixture layer accepts an opacity write");
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layer_opacity,
            0.6,
            "the row's source value moves with the layer"
        );
    })
    .expect("test window remains open");
}

/// The panel's opacity track is one of the slider hosts: the pointer's x over
/// the laid-out track maps onto the layer's opacity, and the drag keeps
/// answering while the pointer travels.
#[gpui_kit::test]
fn dragging_the_properties_opacity_track_sets_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);

        let bounds = window.find("prop-opacity-track").bounds();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        assert!(width > 0.0 && height > 0.0, "the track is laid out");
        let mid_y = gpui_kit::px(height * 0.5);

        window.drag(
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.5), mid_y),
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.25), mid_y),
            cx,
        );
        window.render_frame(cx);
        let dropped = content.read(cx).state_for_test().read(cx).layer_opacity;
        assert!(
            (dropped - 0.25).abs() <= 0.03,
            "dragging to a quarter of the track sets 25 % opacity, got {dropped}"
        );

        window.drag(
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.25), mid_y),
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.9), mid_y),
            cx,
        );
        window.render_frame(cx);
        let raised = content.read(cx).state_for_test().read(cx).layer_opacity;
        assert!(
            (raised - 0.9).abs() <= 0.03,
            "a second drag still maps, got {raised}"
        );
    })
    .expect("test window remains open");
}

/// The track answers the keyboard as well: a click focuses it, arrows step one
/// percent, and Home and End go to the ends.
#[gpui_kit::test]
fn the_properties_opacity_track_answers_arrow_keys(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);

        let bounds = window.find("prop-opacity-track").bounds();
        window.click_at(
            "prop-opacity-track",
            gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) * 0.5),
                gpui_kit::px(f32::from(bounds.size.height) * 0.5),
            ),
            cx,
        );
        window.render_frame(cx);
        let middle = content.read(cx).state_for_test().read(cx).layer_opacity;
        assert!(
            (middle - 0.5).abs() <= 0.03,
            "the click that focuses the track maps to 50 %, got {middle}"
        );

        window.press("right", cx);
        window.press("up", cx);
        let raised = content.read(cx).state_for_test().read(cx).layer_opacity;
        assert!(
            raised > middle + 0.015,
            "arrows step the opacity up, got {raised}"
        );

        window.press("home", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layer_opacity,
            0.0,
            "Home empties the layer"
        );
        window.press("end", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layer_opacity,
            1.0,
            "End restores full opacity"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_position_lock_stops_only_the_properties_position_rows(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the fixture layer is selected")
            .1
            .id;
        content.update(cx, |app, cx| {
            app.toggle_layer_lock(core_id, LockKind::Position, cx);
        });
        window.render_frame(cx);
        assert!(
            panel_readout(&content, cx).lock_position,
            "the readout carries the layer's own position lock"
        );

        window.click("prop-x", cx);
        window.render_frame(cx);
        assert!(
            session(&content, cx).is_none(),
            "a locked position row opens no edit"
        );

        window.click("prop-r", cx);
        window.press("4", cx);
        window.press("5", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            panel_readout(&content, cx).rotation,
            45.0,
            "the rotation row is not guarded by the position lock"
        );
    })
    .expect("test window remains open");
}

/// The track is a tab stop in its own right: Tab from the canvas focuses it, and
/// the arrows then step the layer without any pointer having touched it.
#[gpui_kit::test]
fn the_properties_opacity_track_is_reachable_by_tab(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        crate::app::tests::canvas_input::tab_to_canvas(window, cx);

        let mut reached = false;
        for _ in 0..32 {
            window.press("tab", cx);
            window.render_frame(cx);
            if window.find("prop-opacity-track").focused() == Some(true) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab from the canvas must reach the opacity track");

        let before = content.read(cx).state_for_test().read(cx).layer_opacity;
        window.press("left", cx);
        window.press("left", cx);
        let after = content.read(cx).state_for_test().read(cx).layer_opacity;
        assert!(
            after < before - 0.015,
            "arrows step the track that Tab focused, got {before} then {after}"
        );
    })
    .expect("test window remains open");
}

fn opacity_track(content: &Entity<App>, cx: &gpui_kit::App) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    content
        .read(cx)
        .state_for_test()
        .read(cx)
        .bounds
        .opacity_slider
        .get()
        .expect("the opacity track is laid out")
}

fn core_layer_opacity(content: &Entity<App>, cx: &gpui_kit::App, layer_id: &str) -> Option<f64> {
    let app = content.read(cx);
    let doc_id = app.active_document.as_ref()?.doc_id.clone();
    let snapshot = app
        .sessions
        .get(&doc_id)?
        .loaded_document()
        .content_snapshot();
    snapshot
        .layers
        .iter()
        .find(|layer| layer.id == layer_id)
        .map(|layer| layer.opacity)
}

fn dispatch_opacity_pointer(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    pressed: bool,
    cx: &mut gpui_kit::App,
) {
    let position = gpui_kit::point(
        bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
        bounds.origin.y + bounds.size.height / 2.0,
    );
    let event = if pressed {
        gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
            position,
            pressed_button: Some(gpui_kit::MouseButton::Left),
            modifiers: gpui_kit::Modifiers::default(),
        })
    } else {
        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position,
            ..Default::default()
        })
    };
    let _ = window.dispatch_event(event, cx);
}

fn press_opacity(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    cx: &mut gpui_kit::App,
) {
    dispatch_opacity_pointer(window, bounds, fraction, false, cx);
}

fn move_opacity(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    cx: &mut gpui_kit::App,
) {
    dispatch_opacity_pointer(window, bounds, fraction, true, cx);
}

fn release_opacity(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    cx: &mut gpui_kit::App,
) {
    let position = gpui_kit::point(
        bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
        bounds.origin.y + bounds.size.height / 2.0,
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
}

#[gpui_kit::test]
fn dragging_opacity_on_a_locked_layer_changes_nothing(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        let layer_id = content
            .read(cx)
            .active_core_layer_ids_for_test()
            .first()
            .cloned()
            .expect("fixture has a layer");
        content.update(cx, |app, cx| app.toggle_layer_locked(layer_id.clone(), cx));
        window.render_frame(cx);

        let readout_before = content.read(cx).state_for_test().read(cx).layer_opacity;
        let opacity_before = core_layer_opacity(&content, cx, &layer_id);
        let bounds = opacity_track(&content, cx);
        press_opacity(window, bounds, 0.95, cx);
        assert!(
            content.read(cx).slider_dragging,
            "the press must capture the opacity track"
        );
        move_opacity(window, bounds, 0.40, cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layer_opacity,
            readout_before,
            "a locked track does not fade during the drag"
        );
        release_opacity(window, bounds, 0.40, cx);
        window.render_frame(cx);
        assert_eq!(
            core_layer_opacity(&content, cx, &layer_id),
            opacity_before,
            "a locked layer never receives the dragged opacity"
        );

        // The same guard holds when the GPU preview is the active path.
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        press_opacity(window, bounds, 0.95, cx);
        assert!(
            content.read(cx).slider_dragging,
            "the press must capture the opacity track on the GPU path"
        );
        move_opacity(window, bounds, 0.40, cx);
        assert!(
            !content.read(cx).gpu_slider_preview
                && content.read(cx).last_slider_preview_update.is_none(),
            "no GPU preview is armed for a locked layer"
        );
        release_opacity(window, bounds, 0.40, cx);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn an_opacity_drag_commits_every_unlocked_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        let (primary, secondary) = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            let rows: Vec<(u64, String)> = state
                .layers
                .iter()
                .filter_map(|row| row.core_id.clone().map(|core_id| (row.id, core_id)))
                .take(2)
                .collect();
            (rows[0].clone(), rows[1].clone())
        };
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = primary.0;
                state.selected_layers = vec![primary.0];
            });
        });
        window.render_frame(cx);
        let bounds = opacity_track(&content, cx);
        press_opacity(window, bounds, 0.95, cx);
        assert!(
            content.read(cx).slider_dragging,
            "the press must capture the opacity track"
        );
        // A second layer joins mid-drag: the release commits the set, not the primary.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layers.push(secondary.0);
            });
        });
        move_opacity(window, bounds, 0.50, cx);
        release_opacity(window, bounds, 0.50, cx);
        window.render_frame(cx);
        for (_, core_id) in [&primary, &secondary] {
            let opacity = core_layer_opacity(&content, cx, core_id).expect("layer exists");
            assert!(
                (opacity - 0.5).abs() < 0.05,
                "every selected layer takes the drag value, {core_id} stayed at {opacity}"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cancelling_a_slider_gesture_drops_its_preview_state(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::slider::PendingSliderUpdate;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let committed = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("fixture has a selected layer")
            .1
            .opacity;
        let arm = |content: &Entity<App>, cx: &mut gpui_kit::App| {
            content.update(cx, |app, cx| {
                app.gpu_slider_preview = true;
                app.last_slider_preview_update = Some(PendingSliderUpdate::Opacity { value: 0.5 });
                app.slider_preview_next = Some(PendingSliderUpdate::Opacity { value: 0.5 });
                app.pending_slider_update = Some(PendingSliderUpdate::Opacity { value: 0.5 });
                app.slider_preview_job_active = true;
                app.slider_dragging = true;
                app.slider_drag_opacity = true;
                app.crop_straighten_document_id = Some("doc".to_string());
                app.state_for_test()
                    .update(cx, |state, _| state.layer_opacity = 0.25);
            });
        };
        let assert_dropped = |content: &Entity<App>, cx: &gpui_kit::App| {
            let app = content.read(cx);
            assert!(!app.gpu_slider_preview);
            assert!(app.last_slider_preview_update.is_none());
            assert!(app.slider_preview_next.is_none());
            assert!(app.pending_slider_update.is_none());
            assert!(!app.slider_dragging, "the abandoned drag is over");
            assert!(!app.slider_drag_opacity);
            assert!(app.crop_straighten_document_id.is_none());
            assert!(
                !app.slider_preview_job_active,
                "the in-flight job is invalidated"
            );
            assert_eq!(
                app.state_for_test().read(cx).layer_opacity,
                committed,
                "the readout reverts to the committed layer value"
            );
        };

        arm(&content, cx);
        content.update(cx, |app, cx| app.cancel_canvas_gesture(cx));
        assert_dropped(&content, cx);

        arm(&content, cx);
        content.update(cx, |app, cx| app.reset_transient_for_active_document(cx));
        assert_dropped(&content, cx);
    })
    .expect("test window remains open");
}

#[cfg(feature = "agent-bridge")]
#[gpui_kit::test]
fn a_live_write_to_a_drag_target_cancels_the_opacity_drag(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::slider::PendingSliderUpdate;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
            app.add_empty_layer(cx);
            app.add_empty_layer(cx);
        });
        window.render_frame(cx);
        let (primary, secondary, secondary_core) = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            let rows: Vec<(u64, String)> = state
                .layers
                .iter()
                .filter_map(|row| row.core_id.clone().map(|core_id| (row.id, core_id)))
                .take(2)
                .collect();
            (rows[0].0, rows[1].0, rows[1].1.clone())
        };
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = primary;
                state.selected_layers = vec![primary, secondary];
            });
            app.slider_dragging = true;
            app.slider_drag_opacity = true;
            app.last_slider_preview_update = Some(PendingSliderUpdate::Opacity { value: 0.5 });
        });
        content.update(cx, |app, cx| {
            app.cancel_opacity_drag_for(&secondary_core, cx)
        });
        assert!(
            content.read(cx).last_slider_preview_update.is_none(),
            "a write to any drag target cancels the drag"
        );
        assert!(!content.read(cx).slider_dragging);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn locking_the_primary_layer_cancels_the_opacity_drag(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
            app.add_empty_layer(cx);
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        let (primary_row, primary_core) = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            let row = state
                .layers
                .iter()
                .find(|row| row.core_id.is_some())
                .expect("the document has a layer");
            (row.id, row.core_id.clone().expect("core id"))
        };
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selected_layer = primary_row;
                state.selected_layers = vec![primary_row];
            });
        });
        window.render_frame(cx);
        let bounds = opacity_track(&content, cx);
        press_opacity(window, bounds, 0.9, cx);
        move_opacity(window, bounds, 0.4, cx);
        assert!(content.read(cx).slider_dragging, "the drag is live");
        content.update(cx, |app, cx| app.toggle_layer_locked(primary_core, cx));
        assert!(
            !content.read(cx).slider_dragging,
            "locking the primary cancels the drag"
        );
        assert!(content.read(cx).last_slider_preview_update.is_none());
        release_opacity(window, bounds, 0.4, cx);
    })
    .expect("test window remains open");
}
/// A short window clips the Properties column and the wheel scrolls it.
#[gpui_kit::test]
fn properties_panel_scrolls_under_the_wheel(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.simulate_window_resize(
        window.into(),
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(500.)),
    );
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Properties;
            });
        });
        window.render_frame(cx);
        let before = window.find("prop-constrain-ratio").bounds();
        let panel = window.find("inspector-body-properties").bounds();
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position: panel.center(),
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-120.),
                )),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let after = window.find("prop-constrain-ratio").bounds();
        assert!(
            after.origin.y < before.origin.y,
            "the wheel scrolls the Properties column: {before:?} -> {after:?}"
        );
    })
    .expect("test window remains open");
}

/// The Layers panel's opacity trigger refuses a locked layer, like its slider.
#[gpui_kit::test]
fn the_opacity_trigger_refuses_a_locked_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            let core = app.active_core_layer_ids_for_test()[0].clone();
            app.toggle_layer_locked(core, cx);
        });
        window.render_frame(cx);
        let before = content.read(cx).state_for_test().read(cx).layer_opacity;
        let cursor = super::canvas_input::history_cursor(&content, cx);
        window.click("layer-opacity-trigger", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layer_opacity,
            before,
            "a locked layer keeps its opacity"
        );
        assert_eq!(
            super::canvas_input::history_cursor(&content, cx),
            cursor,
            "a locked layer writes no history"
        );
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert!(
                state.status_error.is_none() && state.toasts.is_empty(),
                "a refused step reports nothing: {:?} {:?}",
                state.status_error,
                state.toasts
            );
        }
    })
    .expect("test window remains open");
}

/// Every Transform field spans its whole `prop_row` slot, suffixes included.
#[gpui_kit::test]
fn transform_fields_fill_their_prop_row_slot(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        window.render_frame(cx);
        let width = |id: &str| f32::from(window.find(id.to_string()).bounds().size.width);
        let (x, y, r) = (width("prop-x"), width("prop-y"), width("prop-r"));
        assert!(
            (x - y).abs() < 0.5,
            "the paired fields share the row: {x} vs {y}"
        );
        assert!(
            (r - (2.0 * x + 6.0)).abs() < 2.0,
            "the pair fills the row a single field spans: {x}/{y} vs {r}"
        );
        assert!(x > 60.0, "the field is not shrink-wrapped: {x}");
    })
    .expect("test window remains open");
}
